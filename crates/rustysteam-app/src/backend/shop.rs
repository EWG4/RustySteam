//! Store pages and artwork. All functions start a task and return at once.

use super::{Browse, Event, UiSender};
use rustysteam_library::launch::open_steam_page;
use rustysteam_store::{Artwork, ArtworkCache, Picture, StoreClient};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::spawn_blocking;
use tracing::{debug, error, warn};

const PARALLEL_PICTURES: usize = 8;

pub fn storefront(store: StoreClient, ui: UiSender) {
    tokio::spawn(async move {
        let result = store.storefront().await.map_err(|error| {
            warn!(%error, "could not load the store");
            error.to_string()
        });
        ui.send(Event::Storefront(result)).await;
    });
}

pub fn search(store: StoreClient, term: String, ui: UiSender) {
    tokio::spawn(async move {
        let result = store.search(&term).await.map_err(|error| {
            warn!(%error, "store search failed");
            error.to_string()
        });
        ui.send(Event::SearchResults { term, result }).await;
    });
}

pub fn page(store: StoreClient, app_id: u32, ui: UiSender) {
    tokio::spawn(async move {
        let result = store.page(app_id).await.map(Box::new).map_err(|error| {
            // Common for tools and withdrawn games, which have no page.
            debug!(app_id, %error, "no store page");
            error.to_string()
        });
        ui.send(Event::StorePage { app_id, result }).await;
    });
}

pub fn extras(store: StoreClient, app_id: u32, dlc: Vec<u32>, ui: UiSender) {
    tokio::spawn(async move {
        let extras = Box::new(store.extras(app_id, &dlc).await);
        ui.send(Event::Extras { app_id, extras }).await;
    });
}

pub fn categories(store: StoreClient, ui: UiSender) {
    tokio::spawn(async move {
        match store.tags().await {
            Ok(tags) => ui.send(Event::Categories(tags)).await,
            Err(error) => warn!(%error, "could not load categories"),
        }
    });
}

pub fn browse(store: StoreClient, query: Browse, ui: UiSender) {
    tokio::spawn(async move {
        let result = store.browse(query.tag, query.discounted).await;
        let result = result.map_err(|error| {
            warn!(%error, "could not browse the store");
            error.to_string()
        });
        ui.send(Event::BrowseResults { query, result }).await;
    });
}

pub fn wishlist(store: StoreClient, steam_id: u64, ui: UiSender) {
    tokio::spawn(async move {
        let result = store.wishlist(steam_id).await.map_err(|error| {
            warn!(%error, "could not load the wishlist");
            error.to_string()
        });
        ui.send(Event::Wishlist(result)).await;
    });
}

/// Announcements per app.
const NEWS_COUNT: u32 = 3;

pub fn news(store: StoreClient, apps: Vec<u32>, ui: UiSender) {
    tokio::spawn(async move {
        for app_id in apps {
            match store.news(app_id, NEWS_COUNT).await {
                Ok(news) => ui.send(Event::News(news)).await,
                Err(error) => debug!(app_id, %error, "could not load news"),
            }
        }
    });
}

pub fn listings(store: StoreClient, apps: Vec<u32>, ui: UiSender) {
    tokio::spawn(async move {
        match store.listings(&apps).await {
            Ok(listings) => ui.send(Event::Listings(listings)).await,
            Err(error) => warn!(%error, "could not look up artwork"),
        }
    });
}

/// Opens a page in the user's web browser.
pub fn open_page(url: String, ui: UiSender) {
    tokio::spawn(async move {
        match spawn_blocking(move || open_steam_page(&url)).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => ui.notice(error.to_string()).await,
            Err(error) => error!(%error, "could not open a web page"),
        }
    });
}

/// Loads the requested artwork until the window is gone.
pub async fn load_artwork(
    store: StoreClient,
    folder: PathBuf,
    steam_root: Option<PathBuf>,
    mut requests: mpsc::Receiver<Artwork>,
    pictures: mpsc::Sender<(Artwork, Option<Picture>)>,
    ui: UiSender,
) {
    let cache = spawn_blocking(move || {
        let cache = ArtworkCache::new(store, folder, steam_root.as_deref());
        cache.trim();
        cache
    });
    let cache = match cache.await {
        Ok(cache) => cache,
        Err(error) => {
            error!(%error, "could not open the artwork cache");
            return;
        }
    };
    let slots = Arc::new(Semaphore::new(PARALLEL_PICTURES));
    while let Some(artwork) = requests.recv().await {
        let Ok(slot) = Arc::clone(&slots).acquire_owned().await else {
            return;
        };
        let (cache, pictures, ui) = (cache.clone(), pictures.clone(), ui.clone());
        tokio::spawn(async move {
            let _slot = slot;
            let picture = cache
                .load(&artwork)
                .await
                .inspect_err(|error| debug!(?artwork, %error, "no artwork"))
                .ok();
            if pictures.send((artwork, picture)).await.is_ok() {
                (ui.wake)();
            }
        });
    }
}
