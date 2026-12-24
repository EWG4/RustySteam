//! Choosing between content servers.

use crate::error::{CdnError, Result};
use rustysteam_proto::messages::steammessages_contentsystem_steamclient::CContentServerDirectory_ServerInfo;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Load added per failure. Steam's own load values are mostly between 0 and 100.
const FAILURE_PENALTY: f32 = 200.0;
const MAX_PENALTY: f32 = 2_000.0;
/// Load added per request in progress, which spreads requests over similar servers.
const REQUEST_WEIGHT: f32 = 10.0;

#[derive(Debug)]
struct Server {
    host: Arc<str>,
    load: f32,
    penalty: f32,
    active: u32,
}

impl Server {
    fn score(&self) -> f32 {
        self.load + self.penalty + self.active as f32 * REQUEST_WEIGHT
    }
}

/// The servers offered by Steam, ranked by load and by how well they have been working.
#[derive(Debug)]
pub struct ServerPool {
    servers: Mutex<Vec<Server>>,
}

impl ServerPool {
    /// Keeps the servers that speak HTTPS and may serve `app_id`-independent content.
    pub fn new(offered: &[CContentServerDirectory_ServerInfo]) -> Result<Self> {
        let servers: Vec<_> = offered
            .iter()
            .filter(|server| {
                matches!(server.type_(), "CDN" | "SteamCache")
                    && matches!(server.https_support(), "mandatory" | "optional")
                    && !server.steam_china_only()
                    && !server.use_as_proxy()
                    && server.allowed_app_ids.is_empty()
                    && is_host(server.vhost())
            })
            .map(|server| Server {
                host: server.vhost().into(),
                load: finite(server.weighted_load()),
                penalty: 0.0,
                active: 0,
            })
            .collect();
        if servers.is_empty() {
            return Err(CdnError::NoServers);
        }
        Ok(Self {
            servers: Mutex::new(servers),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Server>> {
        self.servers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reserves the server that currently looks best.
    pub fn acquire(self: &Arc<Self>) -> Result<Lease> {
        let mut servers = self.lock();
        let best = servers
            .iter_mut()
            .min_by(|a, b| a.score().total_cmp(&b.score()))
            .ok_or(CdnError::NoServers)?;
        best.active += 1;
        Ok(Lease {
            host: Arc::clone(&best.host),
            pool: Arc::clone(self),
        })
    }

    fn update(&self, host: &str, change: impl FnOnce(&mut Server)) {
        if let Some(server) = self.lock().iter_mut().find(|server| &*server.host == host) {
            change(server);
        }
    }
}

/// A request in progress on one server. Dropping it ends the reservation.
#[derive(Debug)]
pub struct Lease {
    host: Arc<str>,
    pool: Arc<ServerPool>,
}

impl Lease {
    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn succeeded(self) {
        self.pool.update(&self.host, |server| server.penalty *= 0.5);
    }

    pub fn failed(self) {
        self.pool.update(&self.host, |server| {
            server.penalty = (server.penalty + FAILURE_PENALTY).min(MAX_PENALTY);
        });
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.pool.update(&self.host, |server| {
            server.active = server.active.saturating_sub(1);
        });
    }
}

fn finite(load: f32) -> f32 {
    if load.is_finite() { load.max(0.0) } else { 0.0 }
}

/// The host is inserted into URLs, so it must not contain anything but a name and a port.
fn is_host(host: &str) -> bool {
    !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(host: &str, load: f32) -> CContentServerDirectory_ServerInfo {
        CContentServerDirectory_ServerInfo {
            type_: Some("CDN".into()),
            https_support: Some("mandatory".into()),
            vhost: Some(host.into()),
            weighted_load: Some(load),
            ..Default::default()
        }
    }

    #[test]
    fn prefers_idle_servers_and_spreads_requests() -> Result<()> {
        let pool = Arc::new(ServerPool::new(&[server("a", 0.0), server("b", 5.0)])?);
        let first = pool.acquire()?;
        let second = pool.acquire()?;
        assert_eq!((first.host(), second.host()), ("a", "b"));
        drop(first);
        assert_eq!(pool.acquire()?.host(), "a");
        Ok(())
    }

    #[test]
    fn failing_servers_are_avoided_until_they_recover() -> Result<()> {
        let pool = Arc::new(ServerPool::new(&[server("a", 0.0), server("b", 150.0)])?);
        pool.acquire()?.failed();
        assert_eq!(pool.acquire()?.host(), "b");
        // Failures on the other side bring the first one back into play.
        pool.acquire()?.failed();
        let retry = pool.acquire()?;
        assert_eq!(retry.host(), "a");
        retry.succeeded();
        assert_eq!(pool.acquire()?.host(), "a");
        Ok(())
    }

    #[test]
    fn unsuitable_servers_are_filtered() {
        let mut plain_http = server("a", 0.0);
        plain_http.https_support = Some("none".into());
        let mut restricted = server("b", 0.0);
        restricted.allowed_app_ids = vec![440];
        let mut peer = server("c", 0.0);
        peer.type_ = Some("OpenCache".into());
        let evil = server("evil.example/path?", 0.0);
        assert!(matches!(
            ServerPool::new(&[plain_http, restricted, peer, evil]),
            Err(CdnError::NoServers)
        ));
    }
}
