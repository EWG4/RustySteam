//! Protocol foundation for `rustysteam`.
//!
//! This crate wraps [`steam-vent`](https://crates.io/crates/steam-vent) and its generated
//! protobuf types, and adds what the higher level crates share:
//!
//! * [`kv`]: Valve KeyValues parsing, both the text (`.vdf`, `.acf`, PICS app info) and the
//!   binary (PICS package info) flavour.
//! * [`framing`]: length-prefixed manifest sections and Web API protobuf envelopes.
//! * [`redact`]: wrappers and scrubbing that keep credentials out of logs.
//! * `session` and `pics` (feature `cm`, on by default): live Connection Manager sessions.
//!
//! No Valve SDK code or binaries are used or required.

pub mod error;
pub mod framing;
pub mod kv;
pub mod redact;

#[cfg(feature = "cm")]
pub mod pics;
#[cfg(feature = "cm")]
pub mod raw;
#[cfg(feature = "cm")]
pub mod session;

pub use error::{ProtoError, Result};
pub use redact::Redacted;
pub use steam_vent_proto as messages;
pub use steam_vent_proto::protobuf;
pub use steamid_ng::SteamID;

#[cfg(feature = "cm")]
pub use pics::{AppInfo, Entitlements, PackageInfo};
#[cfg(feature = "cm")]
pub use session::{CmSession, Logon, SessionStreams};
#[cfg(feature = "cm")]
pub use steam_vent::{ConnectionTrait, NetworkError, ServerList};
