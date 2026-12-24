//! Logs on anonymously and prints product info. Needs network access but no account.
//!
//! `cargo run -p rustysteam-proto --example anonymous -- [app id]`

use rustysteam_proto::session::discover_servers;
use rustysteam_proto::{CmSession, Logon};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let app_id = match std::env::args().nth(1) {
        Some(id) => id.parse()?,
        None => 1007,
    };
    let servers = discover_servers().await?;
    let (session, _streams) = CmSession::connect(&servers, Logon::Anonymous).await?;
    session.ping().await?;
    println!("logged on, cell {}", session.cell_id());

    let entitlements = session.entitlements().await?;
    println!("anonymous access to {} apps", entitlements.apps().count());

    for app in session.app_info(&[app_id]).await? {
        println!(
            "app {} (change {}): {:#?}",
            app.id, app.change_number, app.data
        );
    }
    session.log_off().await;
    Ok(())
}
