//! Resolves everything an anonymous session may access and caches the metadata in the
//! given folder. Needs network access but no account.
//!
//! `cargo run -p rustysteam-library --example owned_apps -- <cache folder>`

use rustysteam_library::MetadataCache;
use rustysteam_proto::session::discover_servers;
use rustysteam_proto::{CmSession, Logon};
use std::path::PathBuf;
use std::time::Instant;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let folder = PathBuf::from(std::env::args().nth(1).ok_or("cache folder is missing")?);
    let servers = discover_servers().await?;
    let (session, _streams) = CmSession::connect(&servers, Logon::Anonymous).await?;
    let owned = session.entitlements().await?;

    let started = Instant::now();
    let mut cache = MetadataCache::open(&folder, 0);
    let cached = cache.apps().count();
    cache.sync(&session, &owned, false).await?;
    cache.save()?;
    println!(
        "{} apps licensed, {cached} were cached, {} known after {:.1?}",
        owned.apps().count(),
        cache.apps().count(),
        started.elapsed()
    );
    session.log_off().await;
    Ok(())
}
