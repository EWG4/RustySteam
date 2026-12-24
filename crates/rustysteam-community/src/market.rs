//! The Community Market, read from its public pages. Buying and selling happen on the website.

use crate::error::{CommunityError, Result};
use crate::web::WebClient;
use serde::Deserialize;

const MARKET: &str = "https://steamcommunity.com/market";
/// The search page carries a lot besides the results.
const MAX_PAGE: usize = 24 << 20;
const MAX_ANSWER: usize = 1 << 20;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MarketItem {
    pub app_id: u32,
    pub app_name: String,
    /// Identifies the item on the market.
    pub hash_name: String,
    pub name: String,
    pub kind: String,
    /// Six hexadecimal digits, or empty.
    pub color: String,
    pub picture: String,
    /// Formatted, in US dollars.
    pub price: String,
    pub offers: u64,
}

impl MarketItem {
    /// Path of the item's page on the market.
    pub fn path(&self) -> String {
        path(self.app_id, &self.hash_name)
    }
}

/// Path of an item's page, with everything that has a meaning in addresses encoded.
pub fn path(app_id: u32, hash_name: &str) -> String {
    let mut path = format!("listings/{app_id}/");
    for byte in hash_name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            path.push(byte.into());
        } else {
            path.push_str(&format!("%{byte:02X}"));
        }
    }
    path
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Quote {
    #[serde(default)]
    pub lowest_price: Option<String>,
    #[serde(default)]
    pub median_price: Option<String>,
    /// Sold within 24 hours.
    #[serde(default)]
    pub volume: Option<String>,
}

#[derive(Deserialize)]
struct RawItem {
    #[serde(rename = "strHash")]
    hash_name: String,
    #[serde(rename = "cSellOrders", default)]
    offers: u64,
    #[serde(rename = "strMinSellSubtotal", default)]
    price: String,
    asset_description: RawDescription,
    #[serde(default)]
    app: RawApp,
}

#[derive(Deserialize, Default)]
struct RawApp {
    #[serde(rename = "strName", default)]
    name: String,
}

#[derive(Deserialize)]
struct RawDescription {
    appid: u32,
    #[serde(default)]
    icon_url: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    name_color: String,
    #[serde(rename = "type", default)]
    kind: String,
}

impl From<RawItem> for MarketItem {
    fn from(raw: RawItem) -> Self {
        let description = raw.asset_description;
        Self {
            app_id: description.appid,
            app_name: raw.app.name,
            hash_name: raw.hash_name,
            name: description.name,
            kind: description.kind,
            color: description.name_color,
            picture: format!(
                "https://community.akamai.steamstatic.com/economy/image/{}/256fx256f",
                description.icon_url
            ),
            price: raw.price,
            offers: raw.offers,
        }
    }
}

/// Undoes one level of escaping, as in a JSON string.
fn unescape(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            plain.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => plain.push('\n'),
            Some('t') => plain.push('\t'),
            Some('r') => plain.push('\r'),
            Some('u') => {
                let code: String = chars.by_ref().take(4).collect();
                let code = u32::from_str_radix(&code, 16).ok().and_then(char::from_u32);
                plain.push(code.unwrap_or(char::REPLACEMENT_CHARACTER));
            }
            Some(other) => plain.push(other),
            None => {}
        }
    }
    plain
}

/// Finds the results in the data that the page brings for its scripts. That data is JSON inside
/// of JavaScript strings, escaped once or more.
fn results(page: &str) -> Vec<MarketItem> {
    const START: &str = "\"strHash\"";
    let mut items: Vec<MarketItem> = Vec::new();
    let mut rest = page;
    while let Some(at) = rest.find("strHash") {
        // Backslashes before the quotation mark tell how often the text is escaped.
        let before = rest[..at].trim_end_matches('"');
        let slashes = before.len() - before.trim_end_matches('\\').len();
        let levels = usize::BITS - slashes.leading_zeros();
        let Some(open) = rest[..at].rfind('{') else {
            break;
        };
        let end = rest[at + 7..]
            .find("strHash")
            .map_or(rest.len(), |next| at + 7 + next);
        let mut object = rest[open..end].to_owned();
        for _ in 0..levels {
            object = unescape(&object);
        }
        rest = &rest[at + 7..];
        if !object.contains(START) {
            continue;
        }
        let first = serde_json::Deserializer::from_str(&object)
            .into_iter::<RawItem>()
            .next();
        if let Some(Ok(raw)) = first {
            let item = MarketItem::from(raw);
            let known = |other: &MarketItem| {
                other.app_id == item.app_id && other.hash_name == item.hash_name
            };
            if !items.iter().any(known) {
                items.push(item);
            }
        }
    }
    items
}

/// The most results Steam returns. There are no further pages.
pub const MAX_RESULTS: usize = 100;

/// Searches the market, optionally only for items of one app. Without either, returns what is
/// popular at the moment.
pub async fn search(web: &WebClient, term: &str, app_id: Option<u32>) -> Result<Vec<MarketItem>> {
    let count = MAX_RESULTS.to_string();
    let app_id = app_id.map(|id| id.to_string());
    let term = term.trim();
    let mut query = vec![("l", "english")];
    let mut url = format!("{MARKET}/");
    if !term.is_empty() || app_id.is_some() {
        url.push_str("search");
        query.extend([("q", term), ("count", &count)]);
        if let Some(app_id) = &app_id {
            query.push(("appid", app_id));
        }
    }
    let body = web.get(&url, &query, MAX_PAGE).await?;
    let read = move || results(&String::from_utf8_lossy(&body));
    Ok(tokio::task::spawn_blocking(read).await?)
}

/// Current prices of an item in US dollars.
pub async fn quote(web: &WebClient, app_id: u32, hash_name: &str) -> Result<Quote> {
    let app_id = app_id.to_string();
    let query = [
        ("appid", app_id.as_str()),
        ("currency", "1"),
        ("market_hash_name", hash_name),
    ];
    let url = format!("{MARKET}/priceoverview/");
    let body = web.get(&url, &query, MAX_ANSWER).await?;
    serde_json::from_slice(&body).map_err(|_| CommunityError::Response("no price is known"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_are_found_however_often_they_are_escaped() {
        let item = r#"{"strHash":"A \"B\" Case","cSellOrders":12,"strMinSellSubtotal":"$0.25","asset_description":{"appid":730,"icon_url":"x","name":"Case","type":"Base"},"app":{"strName":"CS"}}"#;
        let once = serde_json::to_string(&format!("[{item},{item}]")).unwrap();
        let twice = serde_json::to_string(&once).unwrap();
        for page in [item.to_owned(), once, twice] {
            let found = results(&format!("<script>x = {page};</script>"));
            assert_eq!(found.len(), 1, "{page}");
            assert_eq!(found[0].hash_name, "A \"B\" Case");
            assert_eq!((found[0].price.as_str(), found[0].offers), ("$0.25", 12));
            assert_eq!(found[0].path(), "listings/730/A%20%22B%22%20Case");
        }
        assert!(results("strHash nothing here").is_empty());
    }

    #[tokio::test]
    #[ignore = "reads Steam's website"]
    async fn the_real_market_is_understood() -> Result<()> {
        let web = WebClient::new()?;
        let items = search(&web, "case", Some(730)).await?;
        println!("{} items, first {:?}", items.len(), items.first());
        assert!(items.len() >= 5);
        let popular = search(&web, "", None).await?;
        println!("{} popular items", popular.len());
        assert!(popular.len() >= 5);
        let quote = quote(&web, 730, &items[0].hash_name).await?;
        assert!(quote.lowest_price.is_some());
        Ok(())
    }
}
