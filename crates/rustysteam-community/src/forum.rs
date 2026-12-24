//! Discussions, read from their public pages. Steam offers no other access to them.

use crate::error::{CommunityError, Result};
use crate::text::tidy;
use crate::web::WebClient;
use scraper::{ElementRef, Html, Node, Selector};

const COMMUNITY: &str = "https://steamcommunity.com";
const MAX_PAGE: usize = 8 << 20;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Topic {
    /// Path below steamcommunity.com.
    pub path: String,
    pub title: String,
    pub author: String,
    pub replies: u32,
    pub last_post: u64,
    pub pinned: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Post {
    pub author: String,
    /// Address of the author's picture.
    pub avatar: String,
    pub time: u64,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Thread {
    pub title: String,
    /// The first one started the topic, if this is the first page.
    pub posts: Vec<Post>,
    pub replies: u32,
    pub pages: u32,
}

fn all<'a>(root: ElementRef<'a>, selector: &str) -> Vec<ElementRef<'a>> {
    // The selectors are constants; one that is not valid finds nothing.
    let selector = Selector::parse(selector);
    selector.map_or_else(|_| Vec::new(), |selector| root.select(&selector).collect())
}

fn first<'a>(root: ElementRef<'a>, selector: &str) -> Option<ElementRef<'a>> {
    all(root, selector).into_iter().next()
}

/// The readable text of an element, with its line breaks.
fn text(element: ElementRef<'_>) -> String {
    let mut text = String::new();
    collect(element, &mut text);
    tidy(&text)
}

fn collect(element: ElementRef<'_>, text: &mut String) {
    for child in element.children() {
        match child.value() {
            Node::Text(part) => {
                // Line breaks in the source mean nothing.
                let part = part.replace(['\n', '\r', '\t'], " ");
                text.push_str(&part);
            }
            Node::Element(tag) => {
                let Some(child) = ElementRef::wrap(child) else {
                    continue;
                };
                match tag.name() {
                    "br" => text.push('\n'),
                    "script" | "style" => {}
                    // Emoticons have their name here.
                    "img" => text.push_str(tag.attr("alt").unwrap_or_default()),
                    "li" => {
                        text.push_str("\n• ");
                        collect(child, text);
                    }
                    "div" | "p" | "blockquote" | "ul" | "ol" | "table" | "tr" => {
                        text.push('\n');
                        collect(child, text);
                        text.push('\n');
                    }
                    _ => collect(child, text),
                }
            }
            _ => {}
        }
    }
}

/// HTML as plain text.
pub(crate) fn plain(html: &str) -> String {
    text(Html::parse_fragment(html).root_element())
}

/// Text without surrounding and repeated spaces.
fn line(element: Option<ElementRef<'_>>) -> String {
    let text = element.map(text).unwrap_or_default();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn number(text: &str) -> u32 {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    digits.parse().unwrap_or_default()
}

fn time(element: Option<ElementRef<'_>>) -> u64 {
    let stamp = element.and_then(|element| element.attr("data-timestamp"));
    stamp
        .and_then(|stamp| stamp.parse().ok())
        .unwrap_or_default()
}

fn parse_topics(page: &str) -> Vec<Topic> {
    let page = Html::parse_document(page);
    let topics = all(page.root_element(), ".forum_topic").into_iter();
    topics
        .filter_map(|topic| {
            let link = first(topic, "a.forum_topic_overlay")?.attr("href")?;
            Some(Topic {
                path: link.strip_prefix(COMMUNITY)?.to_owned(),
                title: line(first(topic, ".forum_topic_name")),
                author: line(first(topic, ".forum_topic_op")),
                replies: number(&line(first(topic, ".forum_topic_reply_count"))),
                last_post: time(first(topic, ".forum_topic_lastpost")),
                pinned: topic.value().classes().any(|class| class == "sticky"),
            })
        })
        .collect()
}

fn parse_thread(page: &str) -> Option<Thread> {
    const PER_PAGE: u32 = 15;
    let page = Html::parse_document(page);
    let root = page.root_element();
    let start = first(root, ".forum_op")?;
    let post = |element, author, content| Post {
        author: line(first(element, author)),
        avatar: first(element, ".playerAvatar > a img, .playerAvatar > img")
            .and_then(|picture| picture.attr("src"))
            .unwrap_or_default()
            .to_owned(),
        time: time(first(element, "[data-timestamp]")),
        text: first(element, content).map(text).unwrap_or_default(),
    };
    let mut posts = vec![post(start, ".forum_op_author", ".content")];
    let comments = all(root, ".commentthread_comments .commentthread_comment");
    let comments = comments.into_iter().map(|comment| {
        post(
            comment,
            ".commentthread_author_link",
            ".commentthread_comment_text",
        )
    });
    posts.extend(comments);
    let replies = number(&line(first(root, "[id$='_pagetotal']")));
    Some(Thread {
        title: line(first(start, ".topic")),
        posts,
        replies,
        pages: replies.div_ceil(PER_PAGE).max(1),
    })
}

/// Topics in the discussions of an app, the most recently answered first.
pub async fn topics(web: &WebClient, app_id: u32, page: u32) -> Result<Vec<Topic>> {
    let url = format!("{COMMUNITY}/app/{app_id}/discussions/");
    let page = page.max(1).to_string();
    let query = [("fp", page.as_str()), ("l", "english")];
    let body = web.get(&url, &query, MAX_PAGE).await?;
    let parse = move || {
        let page = String::from_utf8_lossy(&body);
        let topics = parse_topics(&page);
        // Steam asks first, depending on the preferences of the visitor.
        if topics.is_empty() && page.contains("mature_content") {
            return Err(CommunityError::NeedsConsent);
        }
        Ok(topics)
    };
    tokio::task::spawn_blocking(parse).await?
}

/// Whether `path` is that of a topic.
pub fn is_topic_path(path: &str) -> bool {
    let parts: Vec<_> = path.trim_matches('/').split('/').collect();
    matches!(parts[..], ["app", app, "discussions", forum, topic]
    if [app, forum, topic].iter().all(|part| {
        !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
    }))
}

/// A page of a topic.
pub async fn thread(web: &WebClient, path: &str, page: u32) -> Result<Thread> {
    if !is_topic_path(path) {
        return Err(CommunityError::Response("not a topic"));
    }
    let page = page.max(1).to_string();
    let query = [("ctp", page.as_str()), ("l", "english")];
    let body = web
        .get(&format!("{COMMUNITY}{path}"), &query, MAX_PAGE)
        .await?;
    let parse = move || parse_thread(&String::from_utf8_lossy(&body));
    let thread = tokio::task::spawn_blocking(parse).await?;
    thread.ok_or(CommunityError::Response("this topic cannot be read"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics_are_read() {
        let page = r#"<div class="forum_topic  unread sticky">
            <a class="forum_topic_overlay" href="https://steamcommunity.com/app/620/discussions/0/5/"></a>
            <div class="forum_topic_reply_count"><img src="x"> 1,948 </div>
            <div class="forum_topic_lastpost" data-timestamp="99">now</div>
            <div class="forum_topic_name "><span class="sticky_label">PINNED:</span>
                How   high? </div>
            <div class="forum_topic_op"> Somebody </div></div>
            <div class="forum_topic"><a class="forum_topic_overlay" href="https://evil.example/"></a></div>"#;
        let topics = parse_topics(page);
        assert_eq!(topics.len(), 1);
        assert!(is_topic_path(&topics[0].path));
        assert_eq!(topics[0].title, "PINNED: How high?");
        assert_eq!(topics[0].author, "Somebody");
        assert_eq!((topics[0].replies, topics[0].last_post), (1948, 99));
        assert!(topics[0].pinned);
    }

    #[test]
    fn threads_are_read() {
        let page = r##"<div class="forum_op">
              <div class="playerAvatar"><div><img src="frame"></div><a><img src="face"></a></div>
              <a class="forum_op_author">Ann</a><span data-timestamp="5"></span>
              <div class="topic"> Title </div><div class="content">one<br>two <b>bold</b>
              <ul><li>a</li><li>b</li></ul><img alt=":smile:"><script>x</script></div></div>
            <span id="t_pagetotal">31</span>
            <div class="commentthread_comments"><div class="commentthread_comment">
              <a class="commentthread_author_link">Bo</a>
              <div class="commentthread_comment_text">Hi</div></div></div>"##;
        let thread = parse_thread(page).unwrap();
        assert_eq!(
            (thread.title.as_str(), thread.replies, thread.pages),
            ("Title", 31, 3)
        );
        assert_eq!(thread.posts.len(), 2);
        assert_eq!(
            (
                thread.posts[0].author.as_str(),
                thread.posts[0].avatar.as_str()
            ),
            ("Ann", "face")
        );
        assert_eq!(thread.posts[0].text, "one\ntwo bold\n\n• a\n• b\n:smile:");
        assert_eq!(
            (
                thread.posts[1].author.as_str(),
                thread.posts[1].text.as_str()
            ),
            ("Bo", "Hi")
        );
        assert!(parse_thread("<p>Error</p>").is_none());
    }

    #[test]
    fn only_topics_are_opened() {
        assert!(is_topic_path("/app/620/discussions/0/832745563399304383/"));
        for path in [
            "/app/620/",
            "/app/620/discussions/0/../x/",
            "/login/home/?goto=1",
        ] {
            assert!(!is_topic_path(path), "{path}");
        }
    }

    #[tokio::test]
    #[ignore = "reads Steam's website"]
    async fn the_real_forum_is_understood() -> Result<()> {
        let web = WebClient::new()?;
        let topics = topics(&web, 620, 1).await?;
        println!("{} topics, first {:?}", topics.len(), topics.first());
        assert!(topics.len() >= 10);
        let topic = topics.iter().max_by_key(|topic| topic.replies).unwrap();
        let thread = thread(&web, &topic.path, 2).await?;
        println!("{} pages, {:?}", thread.pages, thread.posts.last());
        assert!(thread.posts.len() > 2 && thread.posts.iter().all(|post| !post.author.is_empty()));
        Ok(())
    }
}
