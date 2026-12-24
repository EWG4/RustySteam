//! What the store shows, reduced to what this client displays.

use serde::{Deserialize, Deserializer};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Price {
    /// Formatted for the visitor's country, e.g. `14,99€`.
    pub current: String,
    /// Set together with `discount`.
    pub original: Option<String>,
    /// Percent off, 0 to 100.
    pub discount: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreItem {
    pub id: u32,
    pub name: String,
    pub image: String,
    /// `None` when free, not yet released or unknown.
    pub price: Option<Price>,
}

/// A titled row of apps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shelf {
    pub title: &'static str,
    pub items: Vec<StoreItem>,
}

/// The landing page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Storefront {
    pub shelves: Vec<Shelf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screenshot {
    pub thumbnail: String,
    pub full: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPage {
    pub id: u32,
    pub name: String,
    pub header: String,
    pub description: String,
    pub is_free: bool,
    pub price: Option<Price>,
    pub developers: Vec<String>,
    pub publishers: Vec<String>,
    pub genres: Vec<String>,
    pub features: Vec<String>,
    pub release_date: String,
    pub coming_soon: bool,
    pub metacritic: Option<u32>,
    pub screenshots: Vec<Screenshot>,
    /// What the computer needs, for this system. One line per part.
    pub requirements: Requirements,
    pub languages: String,
    /// Apps that extend this one.
    pub dlc: Vec<u32>,
    pub controller: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Requirements {
    pub minimum: Vec<String>,
    pub recommended: Vec<String>,
}

/// What players say about an app, and what goes with it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extras {
    /// `None` without any reviews.
    pub score: Option<Score>,
    pub reviews: Vec<Review>,
    /// People in the game right now.
    pub players: Option<u32>,
    pub dlc: Vec<StoreItem>,
    pub similar: Vec<StoreItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Score {
    /// In Steam's words, such as `Very Positive`.
    pub label: String,
    pub total: u32,
    pub positive_percent: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub author: String,
    /// Hash of the picture.
    pub avatar: String,
    pub text: String,
    pub positive: bool,
    /// Minutes played when it was written.
    pub minutes: u32,
    pub time: u64,
    pub helpful: u32,
}

/// The store sends `[]` or `false` where an object is missing, so a value that does not fit
/// counts as absent instead of spoiling the whole page.
fn lenient<'de, D: Deserializer<'de>, T: Default + for<'a> Deserialize<'a>>(
    input: D,
) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(input)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// Times are sometimes numbers and sometimes text.
fn number<'de, D: Deserializer<'de>>(input: D) -> Result<u64, D::Error> {
    Ok(match serde_json::Value::deserialize(input)? {
        serde_json::Value::Number(number) => number.as_u64().unwrap_or_default(),
        serde_json::Value::String(text) => text.parse().unwrap_or_default(),
        _ => 0,
    })
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct RawItem {
    #[serde(deserialize_with = "lenient")]
    pub id: u32,
    #[serde(deserialize_with = "lenient")]
    pub name: String,
    #[serde(deserialize_with = "lenient")]
    header_image: String,
    #[serde(deserialize_with = "lenient")]
    large_capsule_image: String,
    #[serde(deserialize_with = "lenient")]
    tiny_image: String,
}

impl RawItem {
    pub fn into_item(self) -> Option<StoreItem> {
        if self.id == 0 || self.name.is_empty() {
            return None;
        }
        let image = [self.header_image, self.large_capsule_image]
            .into_iter()
            .find(|image| !image.is_empty())
            .unwrap_or_else(|| search_picture(self.id, self.tiny_image));
        Some(StoreItem {
            id: self.id,
            name: self.name,
            image,
            price: None,
        })
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct RawShelf {
    pub items: Vec<RawItem>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct RawStorefront {
    #[serde(deserialize_with = "lenient")]
    pub specials: RawShelf,
    #[serde(deserialize_with = "lenient")]
    pub top_sellers: RawShelf,
    #[serde(deserialize_with = "lenient")]
    pub new_releases: RawShelf,
    #[serde(deserialize_with = "lenient")]
    pub coming_soon: RawShelf,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct RawPrice {
    discount_percent: u32,
    initial_formatted: String,
    final_formatted: String,
}

impl RawPrice {
    fn into_price(self) -> Option<Price> {
        if self.final_formatted.is_empty() {
            return None;
        }
        let discount = self.discount_percent.min(100) as u8;
        Some(Price {
            current: self.final_formatted,
            original: Some(self.initial_formatted).filter(|text| discount > 0 && !text.is_empty()),
            discount,
        })
    }
}

/// Search results only come with a tiny picture. For most apps there is a sharper one in the
/// same folder. Newer apps have a folder per picture, so there the tiny one has to do.
fn search_picture(id: u32, tiny: String) -> String {
    if tiny.contains(&format!("/apps/{id}/capsule_231x87")) {
        tiny.replace("capsule_231x87", "header")
    } else {
        tiny
    }
}

/// `{"620": {"success": true, "data": …}}`
#[derive(Deserialize)]
pub(crate) struct Envelope<T: Default + for<'a> Deserialize<'a>> {
    #[serde(default)]
    pub success: bool,
    #[serde(default, deserialize_with = "lenient")]
    pub data: T,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct RawPriceOnly {
    price_overview: Option<RawPrice>,
}

pub(crate) fn prices(body: &[u8]) -> serde_json::Result<HashMap<u32, Price>> {
    let raw: HashMap<u32, Envelope<RawPriceOnly>> = serde_json::from_slice(body)?;
    Ok(raw
        .into_iter()
        .filter_map(|(id, entry)| Some((id, entry.data.price_overview?.into_price()?)))
        .collect())
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Described {
    description: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawScreenshot {
    path_thumbnail: String,
    path_full: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawRelease {
    coming_soon: bool,
    date: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawScore {
    score: u32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawRequirements {
    minimum: String,
    recommended: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct RawPage {
    name: String,
    header_image: String,
    short_description: String,
    is_free: bool,
    #[serde(deserialize_with = "lenient")]
    price_overview: Option<RawPrice>,
    #[serde(deserialize_with = "lenient")]
    developers: Vec<String>,
    #[serde(deserialize_with = "lenient")]
    publishers: Vec<String>,
    #[serde(deserialize_with = "lenient")]
    genres: Vec<Described>,
    #[serde(deserialize_with = "lenient")]
    categories: Vec<Described>,
    #[serde(deserialize_with = "lenient")]
    release_date: RawRelease,
    #[serde(deserialize_with = "lenient")]
    metacritic: Option<RawScore>,
    #[serde(deserialize_with = "lenient")]
    screenshots: Vec<RawScreenshot>,
    #[serde(deserialize_with = "lenient")]
    pc_requirements: RawRequirements,
    #[serde(deserialize_with = "lenient")]
    mac_requirements: RawRequirements,
    #[serde(deserialize_with = "lenient")]
    linux_requirements: RawRequirements,
    #[serde(deserialize_with = "lenient")]
    supported_languages: String,
    #[serde(deserialize_with = "lenient")]
    dlc: Vec<u32>,
    #[serde(deserialize_with = "lenient")]
    controller_support: String,
}

pub(crate) fn page(id: u32, body: &[u8]) -> serde_json::Result<Option<AppPage>> {
    let mut raw: HashMap<u32, Envelope<RawPage>> = serde_json::from_slice(body)?;
    let Some(entry) = raw.remove(&id).filter(|entry| entry.success) else {
        return Ok(None);
    };
    let raw = entry.data;
    if raw.name.is_empty() {
        return Ok(None);
    }
    let texts = |list: Vec<Described>| {
        let mut texts: Vec<String> = list.into_iter().map(|entry| entry.description).collect();
        // Some features are listed several times.
        let mut seen = std::collections::HashSet::new();
        texts.retain(|text| seen.insert(text.clone()));
        texts
    };
    let requirements = if cfg!(target_os = "macos") {
        raw.mac_requirements
    } else if cfg!(target_os = "linux") {
        raw.linux_requirements
    } else {
        raw.pc_requirements
    };
    Ok(Some(AppPage {
        id,
        name: plain_text(&raw.name),
        header: raw.header_image,
        description: plain_text(&raw.short_description),
        is_free: raw.is_free,
        price: raw.price_overview.and_then(RawPrice::into_price),
        developers: raw.developers,
        publishers: raw.publishers,
        genres: texts(raw.genres),
        features: texts(raw.categories),
        release_date: raw.release_date.date,
        coming_soon: raw.release_date.coming_soon,
        metacritic: raw.metacritic.map(|score| score.score),
        screenshots: raw
            .screenshots
            .into_iter()
            .map(|shot| Screenshot {
                thumbnail: shot.path_thumbnail,
                full: shot.path_full,
            })
            .collect(),
        requirements: Requirements {
            minimum: lines(&requirements.minimum),
            recommended: lines(&requirements.recommended),
        },
        // An asterisk refers to a note after a line break.
        languages: plain_text(
            raw.supported_languages
                .split("<br>")
                .next()
                .unwrap_or_default(),
        )
        .replace('*', ""),
        dlc: raw.dlc,
        controller: !raw.controller_support.is_empty(),
    }))
}

/// The entries of an HTML list, without the heading above it.
fn lines(html: &str) -> Vec<String> {
    let separated = html
        .replace("<br", "\n<br")
        .replace("<li", "\n<li")
        .replace("<ul", "\n<ul");
    let lines = separated.lines().map(plain_text);
    lines
        .filter(|line| !line.is_empty() && line != "Minimum:" && line != "Recommended:")
        .collect()
}

/// Reviews with their summary, from the interface that the store's own pages use.
pub(crate) fn reviews(body: &[u8]) -> serde_json::Result<(Option<Score>, Vec<Review>)> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Raw {
        #[serde(deserialize_with = "lenient")]
        query_summary: Summary,
        #[serde(deserialize_with = "lenient")]
        reviews: Vec<RawReview>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Summary {
        review_score_desc: String,
        total_positive: u32,
        total_reviews: u32,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct RawReview {
        #[serde(deserialize_with = "lenient")]
        author: Author,
        review: String,
        voted_up: bool,
        #[serde(deserialize_with = "number")]
        votes_up: u64,
        #[serde(deserialize_with = "number")]
        timestamp_created: u64,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Author {
        personaname: String,
        avatar: String,
        playtime_at_review: u32,
        playtime_forever: u32,
    }
    let raw: Raw = serde_json::from_slice(body)?;
    let summary = raw.query_summary;
    let score = (summary.total_reviews > 0).then(|| {
        let positive = u64::from(summary.total_positive) * 100;
        Score {
            label: summary.review_score_desc,
            total: summary.total_reviews,
            positive_percent: (positive / u64::from(summary.total_reviews)).min(100) as u8,
        }
    });
    let reviews = raw.reviews.into_iter().filter_map(|entry| {
        let text = without_bbcode(&entry.review);
        (!text.is_empty()).then(|| Review {
            author: entry.author.personaname,
            avatar: entry.author.avatar,
            text,
            positive: entry.voted_up,
            minutes: match entry.author.playtime_at_review {
                0 => entry.author.playtime_forever,
                minutes => minutes,
            },
            time: entry.timestamp_created,
            // The number is sometimes the result of an underflow at Steam.
            helpful: u32::try_from(entry.votes_up).unwrap_or_default(),
        })
    });
    Ok((score, reviews.collect()))
}

/// Players at this moment.
pub(crate) fn players(body: &[u8]) -> serde_json::Result<Option<u32>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Raw {
        #[serde(deserialize_with = "lenient")]
        response: Count,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Count {
        player_count: Option<u32>,
    }
    Ok(serde_json::from_slice::<Raw>(body)?.response.player_count)
}

/// Removes tags and resolves the entities the store uses.
fn plain_text(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => text.push(c),
            _ => {}
        }
    }
    // `&amp;` last, or `&amp;lt;` would be decoded twice.
    for (entity, plain) in [
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&amp;", "&"),
    ] {
        text = text.replace(entity, plain);
    }
    text.trim().to_owned()
}

/// Names, pictures and prices of several apps, from `IStoreBrowseService/GetItems`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub item: StoreItem,
    /// Addresses below the app's artwork folder.
    pub cover: Option<String>,
    pub hero: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawListings {
    #[serde(deserialize_with = "lenient")]
    response: RawListingItems,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawListingItems {
    #[serde(deserialize_with = "lenient")]
    store_items: Vec<RawListing>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawListing {
    appid: u32,
    name: String,
    #[serde(deserialize_with = "lenient")]
    assets: RawAssets,
    #[serde(deserialize_with = "lenient")]
    best_purchase_option: Option<RawOffer>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawAssets {
    asset_url_format: String,
    header: Option<String>,
    library_capsule: Option<String>,
    library_hero: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawOffer {
    formatted_final_price: String,
    formatted_original_price: Option<String>,
    discount_pct: u32,
}

const ASSETS: &str = "https://shared.akamai.steamstatic.com/store_item_assets/";

pub(crate) fn listings(body: &[u8]) -> serde_json::Result<Vec<Listing>> {
    let raw: RawListings = serde_json::from_slice(body)?;
    let listing = |raw: RawListing| {
        if raw.appid == 0 || raw.name.is_empty() {
            return None;
        }
        let header = raw.assets.header.as_deref().unwrap_or("header.jpg");
        let image = raw.assets.asset_url_format.replace("${FILENAME}", header);
        let offer = raw.best_purchase_option;
        Some(Listing {
            item: StoreItem {
                id: raw.appid,
                name: raw.name,
                image: format!("{ASSETS}{image}"),
                price: offer
                    .filter(|offer| !offer.formatted_final_price.is_empty())
                    .map(|offer| Price {
                        current: offer.formatted_final_price,
                        original: offer.formatted_original_price,
                        discount: offer.discount_pct.min(100) as u8,
                    }),
            },
            cover: raw.assets.library_capsule,
            hero: raw.assets.library_hero,
        })
    };
    let items = raw.response.store_items;
    Ok(items.into_iter().filter_map(listing).collect())
}

/// App IDs in the order in which a page names them. Only this attribute of the HTML is read.
pub(crate) fn ids_in(html: &str) -> Vec<u32> {
    let mut ids = Vec::new();
    for part in html.split("data-ds-appid=\"").skip(1) {
        // Bundles list several apps separated by commas.
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(id) = digits.parse()
            && !ids.contains(&id)
        {
            ids.push(id);
        }
    }
    ids
}

/// App IDs of a search result page.
pub(crate) fn result_ids(body: &[u8]) -> serde_json::Result<Vec<u32>> {
    #[derive(Deserialize)]
    struct Page {
        #[serde(default)]
        results_html: String,
    }
    let page: Page = serde_json::from_slice(body)?;
    Ok(ids_in(&page.results_html))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub id: u32,
    pub name: String,
}

pub(crate) fn tags(body: &[u8]) -> serde_json::Result<Vec<Tag>> {
    #[derive(Deserialize)]
    struct RawTag {
        tagid: u32,
        name: String,
    }
    let raw: Vec<RawTag> = serde_json::from_slice(body)?;
    Ok(raw
        .into_iter()
        .map(|tag| Tag {
            id: tag.tagid,
            name: plain_text(&tag.name),
        })
        .collect())
}

pub(crate) fn wishlist(body: &[u8]) -> serde_json::Result<Vec<u32>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Raw {
        #[serde(deserialize_with = "lenient")]
        response: Items,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Items {
        items: Vec<Entry>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Entry {
        appid: u32,
        /// 0 stands for "not ranked".
        priority: u32,
    }
    let mut items = serde_json::from_slice::<Raw>(body)?.response.items;
    items.sort_by_key(|entry| (entry.priority == 0, entry.priority));
    Ok(items.into_iter().map(|entry| entry.appid).collect())
}

/// An announcement of a game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewsItem {
    pub app_id: u32,
    pub title: String,
    pub excerpt: String,
    pub image: Option<String>,
    pub time: u64,
    pub url: String,
}

pub(crate) fn news(app_id: u32, body: &[u8]) -> serde_json::Result<Vec<NewsItem>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Raw {
        #[serde(deserialize_with = "lenient")]
        events: Vec<RawEvent>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct RawEvent {
        gid: String,
        event_name: String,
        #[serde(deserialize_with = "number")]
        rtime32_start_time: u64,
        jsondata: String,
        #[serde(deserialize_with = "lenient")]
        announcement_body: RawBody,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct RawBody {
        clanid: String,
        body: String,
        #[serde(deserialize_with = "number")]
        posttime: u64,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Extra {
        #[serde(deserialize_with = "lenient")]
        localized_title_image: Vec<Option<String>>,
        #[serde(deserialize_with = "lenient")]
        localized_capsule_image: Vec<Option<String>>,
    }
    let raw: Raw = serde_json::from_slice(body)?;
    let is_plain = |text: &str| {
        !text.is_empty()
            && !text.contains("..")
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    let item = |event: RawEvent| {
        if event.event_name.is_empty() || !is_plain(&event.gid) {
            return None;
        }
        let extra: Extra = serde_json::from_str(&event.jsondata).unwrap_or_default();
        let clan = &event.announcement_body.clanid;
        let image = extra
            .localized_capsule_image
            .into_iter()
            .chain(extra.localized_title_image)
            .flatten()
            .find(|name| is_plain(name) && is_plain(clan))
            .map(|name| format!("https://clan.akamai.steamstatic.com/images/{clan}/{name}"));
        Some(NewsItem {
            app_id,
            title: plain_text(&event.event_name),
            excerpt: excerpt(&event.announcement_body.body),
            image,
            time: match event.rtime32_start_time {
                0 => event.announcement_body.posttime,
                time => time,
            },
            url: format!(
                "https://store.steampowered.com/news/app/{app_id}/view/{}",
                event.gid
            ),
        })
    };
    Ok(raw.events.into_iter().filter_map(item).collect())
}

/// Text without anything in square brackets.
fn without_bbcode(body: &str) -> String {
    let mut text = String::new();
    let mut depth = 0usize;
    for c in body.chars() {
        match c {
            '[' => depth += 1,
            ']' if depth > 0 => {
                depth -= 1;
                text.push(' ');
            }
            c if depth == 0 => text.push(c),
            _ => {}
        }
    }
    plain_text(&text)
}

/// The first sentences of an announcement.
fn excerpt(body: &str) -> String {
    const LENGTH: usize = 220;
    let text = without_bbcode(body);
    // Pictures are written as an address with a placeholder.
    let words = text
        .split_whitespace()
        .filter(|word| !word.contains("{STEAM_") && !word.contains("://"));
    let text = words.collect::<Vec<_>>().join(" ");
    if text.chars().count() <= LENGTH {
        return text;
    }
    let mut short: String = text.chars().take(LENGTH).collect();
    short.push('…');
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_tolerate_missing_and_odd_fields() -> serde_json::Result<()> {
        let body = br#"{"620": {"success": true, "data": {
            "name": "Portal 2", "short_description": "&quot;Test&quot; <b>&amp;</b> co",
            "is_free": false, "metacritic": {"score": 95}, "genres": [{"id": "1", "description": "Action"}],
            "price_overview": {"discount_percent": 80, "initial_formatted": "$9.99", "final_formatted": "$1.99"},
            "release_date": [], "publishers": false
        }}}"#;
        let page = page(620, body)?.unwrap();
        assert_eq!(page.description, "\"Test\" & co");
        assert_eq!(page.genres, ["Action"]);
        assert_eq!(page.metacritic, Some(95));
        let price = page.price.unwrap();
        assert_eq!(
            (price.discount, price.original.as_deref()),
            (80, Some("$9.99"))
        );
        assert!(page.publishers.is_empty() && page.release_date.is_empty());
        Ok(())
    }

    #[test]
    fn requirements_are_listed_by_line() {
        let html = "<strong>Minimum:</strong><br><ul class=\"bb_ul\"><li><strong>Memory:</strong> \
                    2 GB RAM<br></li><li><strong>Storage:</strong> 500 MB</li></ul>";
        assert_eq!(lines(html), ["Memory: 2 GB RAM", "Storage: 500 MB"]);
        assert!(lines("").is_empty());
    }

    #[test]
    fn reviews_are_summed_up() -> serde_json::Result<()> {
        let (score, found) = reviews(
            br#"{"query_summary": {"review_score_desc": "Very Positive", "total_positive": 9, "total_reviews": 10},
                "reviews": [{"author": {"personaname": "A", "playtime_forever": 90}, "review": "[b]Good[/b]",
                  "voted_up": true, "votes_up": 18446744073709551615, "timestamp_created": 5}, {"review": ""}]}"#,
        )?;
        assert_eq!(score.unwrap().positive_percent, 90);
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].text.as_str(), found[0].minutes, found[0].helpful),
            ("Good", 90, 0)
        );
        assert!(reviews(b"{}")?.0.is_none());
        assert_eq!(players(br#"{"response": {"player_count": 7}}"#)?, Some(7));
        Ok(())
    }

    #[test]
    fn unknown_apps_have_no_page() -> serde_json::Result<()> {
        assert!(page(1, br#"{"1": {"success": false}}"#)?.is_none());
        assert!(page(1, b"{}")?.is_none());
        Ok(())
    }

    #[test]
    fn price_lists_skip_free_apps() -> serde_json::Result<()> {
        // Free apps have an empty array instead of an object.
        let prices = prices(
            br#"{"10": {"success": true, "data": []}, "11": {"success": false},
                "12": {"success": true, "data": {"price_overview": {"final_formatted": "5"}}}}"#,
        )?;
        assert_eq!(prices.len(), 1);
        assert_eq!((prices[&12].discount, &prices[&12].original), (0, &None));
        Ok(())
    }

    #[test]
    fn items_need_an_id_and_a_name() -> serde_json::Result<()> {
        let raw: RawShelf = serde_json::from_str(
            r#"{"items": [{"id": 1, "name": "A", "header_image": "h"}, {"id": 2}, {"name": "B"},
                {"id": 3, "name": "C", "tiny_image": "x/apps/3/capsule_231x87.jpg", "header_image": null},
                {"id": 4, "name": "D", "tiny_image": "x/apps/4/5efba8/capsule_231x87.jpg"}]}"#,
        )?;
        let items: Vec<_> = raw
            .items
            .into_iter()
            .filter_map(RawItem::into_item)
            .collect();
        let images: Vec<_> = items.iter().map(|item| item.image.as_str()).collect();
        assert_eq!(
            images,
            [
                "h",
                "x/apps/3/header.jpg",
                "x/apps/4/5efba8/capsule_231x87.jpg"
            ]
        );
        Ok(())
    }

    #[test]
    fn listings_carry_artwork_and_prices() -> serde_json::Result<()> {
        let listings = listings(
            br#"{"response": {"store_items": [
                {"appid": 10, "name": "A", "best_purchase_option": {"formatted_final_price": "424,00", "discount_pct": 75,
                  "formatted_original_price": "1 699,00"},
                 "assets": {"asset_url_format": "steam/apps/10/${FILENAME}?t=1", "header": "ab/header.jpg", "library_capsule": "cd/x.jpg"}},
                {"appid": 11, "name": "Free"}, {"appid": 12, "success": 2}]}}"#,
        )?;
        assert_eq!(listings.len(), 2);
        let first = &listings[0];
        assert!(
            first
                .item
                .image
                .ends_with("/steam/apps/10/ab/header.jpg?t=1")
        );
        assert_eq!(first.cover.as_deref(), Some("cd/x.jpg"));
        assert_eq!(first.item.price.as_ref().unwrap().discount, 75);
        assert!(listings[1].item.price.is_none());
        Ok(())
    }

    #[test]
    fn search_pages_yield_distinct_ids() -> serde_json::Result<()> {
        let body = br#"{"results_html": "<a data-ds-appid=\"10\"></a><a data-ds-appid=\"11,12\"><a data-ds-appid=\"10\"><a data-ds-appid=\"x\">"}"#;
        assert_eq!(result_ids(body)?, [10, 11]);
        assert!(result_ids(b"{}")?.is_empty());
        Ok(())
    }

    #[test]
    fn wishlists_are_ranked() -> serde_json::Result<()> {
        let body = br#"{"response": {"items": [{"appid": 1, "priority": 0}, {"appid": 2, "priority": 2}, {"appid": 3, "priority": 1}]}}"#;
        assert_eq!(wishlist(body)?, [3, 2, 1]);
        assert!(wishlist(br#"{"response": {}}"#)?.is_empty());
        Ok(())
    }

    #[test]
    fn news_lose_their_markup() -> serde_json::Result<()> {
        let body = br#"{"events": [{"gid": "7", "event_name": "Update", "rtime32_start_time": "5",
            "jsondata": "{\"localized_title_image\":[null,\"a.png\"]}",
            "announcement_body": {"clanid": "9", "body": "[h1]Hello[/h1] [img]{STEAM_CLAN_IMAGE}/9/b.png[/img] &amp; bye"}},
            {"gid": "../x", "event_name": "Bad"}]}"#;
        let news = news(10, body)?;
        assert_eq!(news.len(), 1);
        assert_eq!((news[0].excerpt.as_str(), news[0].time), ("Hello & bye", 5));
        assert_eq!(
            news[0].image.as_deref(),
            Some("https://clan.akamai.steamstatic.com/images/9/a.png")
        );
        assert_eq!(
            news[0].url,
            "https://store.steampowered.com/news/app/10/view/7"
        );
        Ok(())
    }
}
