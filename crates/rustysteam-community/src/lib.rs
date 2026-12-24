//! Steam's community, as far as it can be shown without a browser.
//!
//! * [`account`]: profile, inventory, trade offers, notifications, families and points.
//! * [`files`]: workshop items, guides, screenshots and artwork.
//! * [`market`] and [`forum`]: public web pages of the Community Market and the discussions.
//! * [`groups`]: group chats.
//! * [`cloud`]: files in the Steam Cloud, and collections made in the official client.
//!
//! Almost everything here only reads. What changes something is named after it, and is only
//! called when the user asks for it. Nothing here buys, sells or trades.

pub mod account;
pub mod cloud;
pub mod error;
pub mod files;
pub mod forum;
pub mod groups;
pub mod market;
pub mod text;
mod web;

pub use error::{CommunityError, Result};
pub use web::{WebClient, WebLogin};
