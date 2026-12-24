//! Downloads an app that Steam offers without an account, by default the Steamworks SDK
//! redistributables (app 1007, about 70 MB per platform).
//!
//! `cargo run --release -p rustysteam-cdn --example anonymous_download -- <folder> [app id] [os]`

use rustysteam_cdn::depots::PUBLIC_BRANCH;
use rustysteam_cdn::{ContentClient, Controls, DownloadJob, Platform, Progress, download};
use rustysteam_proto::session::discover_servers;
use rustysteam_proto::{CmSession, Logon};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let target = PathBuf::from(args.next().unwrap_or_else(|| "download".into()));
    let app_id = args.next().map_or(Ok(1007), |id| id.parse())?;
    let mut platform = Platform::current("english");
    if let Some(os) = args.next() {
        platform.os = os;
    }

    let servers = discover_servers().await?;
    let (session, _streams) = CmSession::connect(&servers, Logon::Anonymous).await?;
    let owned = Arc::new(session.entitlements().await?);
    let client = ContentClient::connect(session.clone(), Arc::clone(&owned)).await?;

    let apps = session.app_info(&[app_id]).await?;
    let app = apps.first().ok_or_else(|| anyhow::anyhow!("unknown app"))?;
    for depot in platform.select(app, &owned, PUBLIC_BRANCH) {
        let manifest = client
            .manifest(app_id, depot.id, depot.manifest_id, PUBLIC_BRANCH)
            .await?;
        println!(
            "depot {}: {} files, {} bytes",
            depot.id,
            manifest.files.len(),
            manifest.total_size()
        );
        let job = DownloadJob {
            manifest: Arc::new(manifest),
            key: client.depot_key(app_id, depot.id).await?,
            target: target.clone(),
        };
        let started = Instant::now();
        let (_controls, controls) = watch::channel(Controls::default());
        let (progress, _) = watch::channel(Progress::default());
        let source = Arc::new(client.chunks(app_id, depot.id));
        let summary = download(job, source, controls, progress, CancellationToken::new()).await?;
        println!("  {summary:?} in {:.1?}", started.elapsed());
    }
    session.log_off().await;
    Ok(())
}
