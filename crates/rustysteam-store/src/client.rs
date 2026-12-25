//! Requests to the store.

use crate::error::{Result, StoreError};
use crate::model::{
    self, AppPage, Extras, Listing, NewsItem, RawItem, RawShelf, RawStorefront, Shelf, StoreItem,
    Storefront, Tag,
};
use std::collections::HashSet;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;
use tracing::{debug, warn};

const STORE: &str = "https://store.steampowered.com";
const API: &str = "https://api.steampowered.com";
/// Used where a country is mandatory and the account's is not known.
const DEFAULT_COUNTRY: &str = "US";
/// Apps per request.
const BATCH: usize = 50;
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_BODY: usize = 8 << 20;

/// Access to the public store. Cheap to clone.
#[derive(Debug, Clone)]
pub struct StoreClient {
    http: reqwest::Client,
    /// Shared by all clones. Decides currency and availability.
    country: Arc<RwLock<Option<String>>>,
}

impl StoreClient {
    pub fn new() -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("rustysteam/", env!("CARGO_PKG_VERSION")))
            .https_only(true)
            .timeout(TIMEOUT)
            .build()?;
        Ok(Self {
            http,
            country: Arc::default(),
        })
    }

    /// Shows prices for this country from now on. `None` leaves the choice to the store, which
    /// then goes by the network address.
    pub fn set_country(&self, country: Option<String>) {
        let valid =
            |code: &String| code.len() == 2 && code.bytes().all(|b| b.is_ascii_alphabetic());
        *self.country.write().unwrap_or_else(PoisonError::into_inner) = country.filter(valid);
    }

    fn country(&self) -> Option<String> {
        self.country
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Offers, top sellers, new and upcoming releases.
    pub async fn storefront(&self) -> Result<Storefront> {
        let body = self.api("featuredcategories", &[("l", "english")]).await?;
        let raw: RawStorefront = serde_json::from_slice(&body)?;
        let mut shelves: Vec<_> = [
            ("Special offers", raw.specials),
            ("Top sellers", raw.top_sellers),
            ("New releases", raw.new_releases),
            ("Coming soon", raw.coming_soon),
        ]
        .into_iter()
        .map(|(title, shelf)| Shelf {
            title,
            items: distinct(shelf.items),
        })
        .filter(|shelf| !shelf.items.is_empty())
        .collect();
        let items = shelves.iter_mut().flat_map(|shelf| &mut shelf.items);
        self.complete(items.collect()).await;
        Ok(Storefront { shelves })
    }

    pub async fn search(&self, term: &str) -> Result<Vec<StoreItem>> {
        let country = self.country();
        let country = country.as_deref().unwrap_or(DEFAULT_COUNTRY);
        // The prices that come with the results are ignored, `complete` looks them up.
        let query = [("term", term), ("l", "english"), ("cc", country)];
        let url = format!("{STORE}/api/storesearch/");
        let body = self.get(&url, &query).await?;
        let raw: RawShelf = serde_json::from_slice(&body)?;
        let mut items = distinct(raw.items);
        self.complete(items.iter_mut().collect()).await;
        Ok(items)
    }

    pub async fn page(&self, app_id: u32) -> Result<AppPage> {
        let id = app_id.to_string();
        let query = [("appids", id.as_str()), ("l", "english")];
        let body = self.api("appdetails", &query).await?;
        model::page(app_id, &body)?.ok_or(StoreError::NotFound(app_id))
    }

    /// Reviews, players, DLC and similar apps. Whatever cannot be loaded is left out.
    pub async fn extras(&self, app_id: u32, dlc: &[u32]) -> Extras {
        /// How many DLC and similar apps are looked up.
        const RELATED: usize = 12;
        let id = app_id.to_string();
        let reviews = async {
            let url = format!("{STORE}/ajaxappreviews/{id}");
            let query = [
                ("use_review_quality", "1"),
                ("review_type", "all"),
                ("language", "english"),
                ("json", "1"),
            ];
            let body = self.get(&url, &query).await?;
            Ok::<_, StoreError>(model::reviews(&body)?)
        };
        let players = async {
            let url = format!("{API}/ISteamUserStats/GetNumberOfCurrentPlayers/v1/");
            let body = self.get(&url, &[("appid", &id)]).await?;
            Ok::<_, StoreError>(model::players(&body)?)
        };
        let similar = async {
            let url = format!("{STORE}/recommended/morelike/app/{id}/");
            let body = self.get(&url, &[("l", "english")]).await?;
            let mut ids = model::ids_in(&String::from_utf8_lossy(&body));
            ids.retain(|other| *other != app_id);
            ids.truncate(RELATED);
            self.items(&ids).await
        };
        let dlc = &dlc[..dlc.len().min(RELATED)];
        let (reviews, players, similar, dlc) =
            tokio::join!(reviews, players, similar, self.items(dlc));
        let missing = |error: StoreError| debug!(app_id, %error, "a part of the page is missing");
        let (score, reviews) = reviews
            .inspect_err(|e| debug!(app_id, %e, "no reviews"))
            .unwrap_or_default();
        Extras {
            score,
            reviews,
            players: players.map_err(missing).ok().flatten(),
            dlc: dlc.map_err(missing).unwrap_or_default(),
            similar: similar.map_err(missing).unwrap_or_default(),
        }
    }

    /// Items are still useful without prices, so failures are only logged.
    async fn add_prices(&self, items: Vec<&mut StoreItem>) {
        if items.is_empty() {
            return;
        }
        let ids: HashSet<_> = items.iter().map(|item| item.id.to_string()).collect();
        let ids = ids.into_iter().collect::<Vec<_>>().join(",");
        let query = [("appids", ids.as_str()), ("filters", "price_overview")];
        let prices = match self.api("appdetails", &query).await {
            Ok(body) => model::prices(&body).map_err(StoreError::from),
            Err(error) => Err(error),
        };
        match prices {
            Ok(prices) => {
                for item in items {
                    item.price = prices.get(&item.id).cloned();
                }
            }
            Err(error) => warn!(%error, "could not load prices"),
        }
    }

    /// Popular tags, which serve as categories.
    pub async fn tags(&self) -> Result<Vec<Tag>> {
        let url = format!("{STORE}/tagdata/populartags/english");
        Ok(model::tags(&self.get(&url, &[]).await?)?)
    }

    /// Best-selling apps with a tag, or everything if it is `None`.
    pub async fn browse(&self, tag: Option<u32>, discounted: bool) -> Result<Vec<StoreItem>> {
        let tag = tag.map(|tag| tag.to_string());
        let country = self.country();
        let mut query = vec![
            ("filter", "topsellers"),
            ("infinite", "1"),
            ("start", "0"),
            ("count", "50"),
            ("l", "english"),
        ];
        query.extend(tag.as_deref().map(|tag| ("tags", tag)));
        query.extend(country.as_deref().map(|country| ("cc", country)));
        if discounted {
            query.push(("specials", "1"));
        }
        let url = format!("{STORE}/search/results/");
        let ids = model::result_ids(&self.get(&url, &query).await?)?;
        self.items(&ids).await
    }

    /// The wishlist of an account, by rank. Empty if its owner keeps it private.
    pub async fn wishlist(&self, steam_id: u64) -> Result<Vec<StoreItem>> {
        let steam_id = steam_id.to_string();
        let url = format!("{API}/IWishlistService/GetWishlist/v1/");
        let body = self.get(&url, &[("steamid", &steam_id)]).await?;
        self.items(&model::wishlist(&body)?).await
    }

    /// The latest announcements of an app.
    pub async fn news(&self, app_id: u32, count: u32) -> Result<Vec<NewsItem>> {
        let (id, count) = (app_id.to_string(), count.to_string());
        let query = [
            ("clan_accountid", "0"),
            ("appid", id.as_str()),
            ("offset", "0"),
            ("count", count.as_str()),
            ("l", "english"),
        ];
        let url = format!("{STORE}/events/ajaxgetpartnereventspageable/");
        Ok(model::news(app_id, &self.get(&url, &query).await?)?)
    }

    /// Names, pictures and prices of the given apps, in the same order.
    async fn items(&self, ids: &[u32]) -> Result<Vec<StoreItem>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut items: Vec<_> = self
            .listings(ids)
            .await?
            .into_iter()
            .map(|l| l.item)
            .collect();
        let rank = |id| ids.iter().position(|other| *other == id);
        items.sort_by_key(|item| rank(item.id));
        if self.country().is_none() {
            self.add_prices(items.iter_mut().collect()).await;
        }
        Ok(items)
    }

    pub async fn listings(&self, ids: &[u32]) -> Result<Vec<Listing>> {
        let country = self.country();
        let country = country.as_deref().unwrap_or(DEFAULT_COUNTRY);
        let mut listings = Vec::with_capacity(ids.len());
        for batch in ids.chunks(BATCH) {
            let ids: Vec<_> = batch
                .iter()
                .map(|id| serde_json::json!({ "appid": id }))
                .collect();
            let input = serde_json::json!({
                "ids": ids,
                "context": { "language": "english", "country_code": country.to_uppercase() },
                "data_request": { "include_assets": true },
            });
            let url = format!("{API}/IStoreBrowseService/GetItems/v1/");
            let body = self
                .get(&url, &[("input_json", &input.to_string())])
                .await?;
            listings.extend(model::listings(&body)?);
        }
        Ok(listings)
    }

    /// Fills in prices, and pictures that are sharper than those of the lists.
    async fn complete(&self, mut items: Vec<&mut StoreItem>) {
        let mut ids: Vec<_> = items.iter().map(|item| item.id).collect();
        ids.sort_unstable();
        ids.dedup();
        let has_country = self.country().is_some();
        match self.listings(&ids).await {
            Ok(listings) => {
                for item in &mut items {
                    if let Some(found) = listings.iter().find(|entry| entry.item.id == item.id) {
                        item.image.clone_from(&found.item.image);
                        if has_country {
                            item.price.clone_from(&found.item.price);
                        }
                    }
                }
            }
            Err(error) => warn!(%error, "could not load store items"),
        }
        if !has_country {
            self.add_prices(items).await;
        }
    }

    /// The older interface below `/api`.
    async fn api(&self, path: &str, query: &[(&str, &str)]) -> Result<Vec<u8>> {
        let country = self.country();
        let mut query = query.to_vec();
        query.extend(country.as_deref().map(|country| ("cc", country)));
        self.get(&format!("{STORE}/api/{path}"), &query).await
    }

    async fn get(&self, url: &str, query: &[(&str, &str)]) -> Result<Vec<u8>> {
        read(self.http.get(url).query(query), MAX_BODY).await
    }

    /// Downloads a picture from Steam's own servers.
    pub(crate) async fn picture(&self, url: &str) -> Result<Vec<u8>> {
        if !is_steam_picture(url) {
            return Err(StoreError::NoPicture);
        }
        read(self.http.get(url), MAX_BODY).await
    }
}

async fn read(request: reqwest::RequestBuilder, limit: usize) -> Result<Vec<u8>> {
    // Addresses can contain the account's ID, so they are kept out of errors.
    let strip = reqwest::Error::without_url;
    let response = request.send().await.map_err(strip)?;
    let mut response = response.error_for_status().map_err(strip)?;
    let mut body = Vec::new();
    while let Some(part) = response.chunk().await.map_err(strip)? {
        if body.len() + part.len() > limit {
            return Err(StoreError::TooLarge);
        }
        body.extend_from_slice(&part);
    }
    Ok(body)
}

fn distinct(items: Vec<RawItem>) -> Vec<StoreItem> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter_map(RawItem::into_item)
        .filter(|item| seen.insert(item.id))
        .collect()
}

/// Picture addresses come from responses, so they must not lead anywhere else.
fn is_steam_picture(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str().is_some_and(|host| {
                host.ends_with(".steamstatic.com") || host.ends_with(".steamusercontent.com")
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_only_come_from_steam() {
        assert!(is_steam_picture("https://avatars.steamstatic.com/a.jpg"));
        assert!(is_steam_picture(
            "https://images.steamusercontent.com/ugc/1/A/"
        ));
        for url in [
            "http://avatars.steamstatic.com/a.jpg",
            "https://steamstatic.com.evil.example/a.jpg",
            "https://evilsteamstatic.com/a.jpg",
            "https://evil.example/?.steamstatic.com",
            "file:///etc/passwd",
            "",
        ] {
            assert!(!is_steam_picture(url), "{url}");
        }
    }
}
