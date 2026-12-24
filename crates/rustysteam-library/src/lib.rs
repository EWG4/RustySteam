//! Games on this computer.
//!
//! * [`managed`]: RustySteam's own libraries: install, update, repair and remove.
//! * [`launch`]: starts games, and recognizes those that need the official client.
//! * [`components`]: installers of shared components that games bring along.
//! * [`metadata`]: names and types of owned apps, cached between runs.
//! * [`account`]: country, wallet, playtime and achievements of the signed-in user.
//! * [`discovery`] and [`manifest`]: find games installed by the official client. Its files are
//!   only ever read.

pub mod account;
pub mod components;
pub mod discovery;
pub mod error;
pub mod launch;
pub mod managed;
pub mod manifest;
pub mod metadata;

pub use discovery::{InstalledApp, Library, LibraryFolder, find_steam_root, library_folders};
pub use error::{LibraryError, Result};
pub use launch::{Compatibility, LaunchOption};
pub use managed::{Libraries, ManagedGame, ManagedLibrary, Refusal};
pub use manifest::{AppManifest, InstalledDepot};
pub use metadata::{AppKind, AppMetadata, Branch, MetadataCache};
pub use rustysteam_proto::AppInfo;
