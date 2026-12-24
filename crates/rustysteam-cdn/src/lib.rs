//! SteamPipe content client.
//!
//! The pieces, in the order a download uses them:
//!
//! 1. [`depots`]: which depots of an app apply to this machine and which manifest is current.
//! 2. [`client`]: content servers, ownership-gated depot keys, manifests and raw chunks.
//! 3. [`manifest`]: decoding and validating the file list.
//! 4. [`chunk`], [`crypto`], [`compression`]: turning a raw chunk into verified file data.
//! 5. [`engine`]: concurrency, retries, pause and progress, on top of the [`state`] machine
//!    and the resumable [`storage`].
//!
//! Network I/O runs on the async runtime. Decryption, decompression, hashing and file access
//! run on blocking worker threads, bounded by the number of CPU cores.
//!
//! Depot keys are requested from Steam for the logged-on account, only for content the account
//! holds a license for. They live in memory for the duration of a session and can be neither
//! exported nor supplied from outside.

pub mod chunk;
pub mod client;
pub mod compression;
pub mod crypto;
pub mod depots;
pub mod engine;
pub mod error;
pub mod manifest;
pub mod progress;
pub mod servers;
pub mod state;
pub mod storage;

pub use chunk::ChunkId;
pub use client::ContentClient;
pub use depots::{DepotInfo, Platform};
pub use engine::{ChunkSource, Controls, DownloadJob, Summary, download};
pub use error::{CdnError, Result};
pub use manifest::Manifest;
pub use progress::{Phase, Progress};
