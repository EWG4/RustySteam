//! Steam's markup as plain text.

/// Removes BBCode such as `[b]` or `[url=…]` and keeps what is readable.
pub fn from_bbcode(source: &str) -> String {
    let mut text = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(start) = rest.find('[') {
        text.push_str(&rest[..start]);
        let tail = &rest[start..];
        let Some(end) = tail.find(']') else {
            rest = tail;
            break;
        };
        let tag = &tail[1..end];
        rest = &tail[end + 1..];
        let name = tag.trim_start_matches('/');
        let name = name.split(['=', ' ']).next().unwrap_or(name);
        match (name.to_ascii_lowercase().as_str(), tag.starts_with('/')) {
            // The content of these is the address of a picture or video.
            ("img" | "previewyoutube" | "previewimg" | "previewicon", false) => {
                let close = rest.find("[/").and_then(|at| {
                    let after = rest[at..].find(']')?;
                    Some(at + after + 1)
                });
                rest = close.map_or(rest, |close| &rest[close..]);
            }
            ("*", _) => text.push_str("\n• "),
            ("h1" | "h2" | "h3" | "tr" | "list" | "olist" | "quote" | "p" | "table", _) => {
                text.push('\n');
            }
            ("td" | "th", true) => text.push_str("  "),
            ("hr", false) => text.push_str("\n———\n"),
            (
                "b" | "i" | "u" | "strike" | "url" | "spoiler" | "code" | "noparse" | "td" | "th"
                | "img" | "hr" | "expand" | "dynamiclink" | "center" | "previewyoutube"
                | "previewimg" | "previewicon" | "c" | "color" | "size" | "emoticon" | "sticker"
                | "mention",
                _,
            ) => {}
            // Not markup, but somebody's brackets.
            _ => {
                text.push('[');
                text.push_str(tag);
                text.push(']');
            }
        }
    }
    text.push_str(rest);
    tidy(&text)
}

/// At most one empty line in a row, and no spaces around lines.
pub fn tidy(text: &str) -> String {
    let mut tidy = String::with_capacity(text.len());
    let mut empty = 0;
    for line in text.lines().map(str::trim) {
        if line.is_empty() {
            empty += 1;
            continue;
        }
        if !tidy.is_empty() {
            tidy.push_str(if empty > 0 { "\n\n" } else { "\n" });
        }
        empty = 0;
        tidy.push_str(line);
    }
    tidy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_becomes_readable() {
        let source = "[h1]Title[/h1][b]Bold[/b] and [url=https://x.example]a link[/url]\n\n\n\n\
                      [list][*]one[*]two[/list][img]https://x.example/a.png[/img][code]a[0][/code]";
        assert_eq!(
            from_bbcode(source),
            "Title\nBold and a link\n\n• one\n• two\na[0]"
        );
        assert_eq!(from_bbcode("open [b"), "open [b");
        assert_eq!(from_bbcode("[img]never closed"), "never closed");
    }
}
