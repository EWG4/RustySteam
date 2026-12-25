//! The Steam store, read-only: offers, search, app pages and artwork.
//!
//! Uses the same public JSON endpoints as the store website. They need no account and are not
//! formally documented, so every field is optional when decoding. Buying is deliberately not
//! implemented; that belongs on Steam's own pages.

pub mod artwork;
pub mod client;
pub mod error;
pub mod model;

pub use artwork::{Artwork, ArtworkCache, ArtworkKind, Picture};
pub use client::StoreClient;
pub use error::{Result, StoreError};
pub use model::{
    AppPage, Extras, Listing, NewsItem, Price, Requirements, Review, Score, Shelf, StoreItem,
    Storefront, Tag,
};
