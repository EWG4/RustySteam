//! Talking to Steam's content system on behalf of a logged-on account.

use crate::chunk::ChunkId;
use crate::compression::zip_entry;
use crate::crypto::DepotKey;
use crate::engine::ChunkSource;
use crate::error::{CdnError, Result};
use crate::manifest::Manifest;
use crate::servers::{Lease, ServerPool};
use bytes::{Bytes, BytesMut};
use rustysteam_proto::messages::steammessages_clientserver_2::{
    CMsgClientGetDepotDecryptionKey, CMsgClientGetDepotDecryptionKeyResponse,
};
use rustysteam_proto::messages::steammessages_contentsystem_steamclient::{
    CContentServerDirectory_GetCDNAuthToken_Request,
    CContentServerDirectory_GetManifestRequestCode_Request,
    CContentServerDirectory_GetServersForSteamPipe_Request,
};
use rustysteam_proto::{CmSession, ConnectionTrait, Entitlements, ProtoError};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::task::spawn_blocking;
use tracing::{debug, warn};

const MAX_SERVERS: u32 = 20;
const MANIFEST_ATTEMPTS: u32 = 5;
/// Chunks are at most 1 MiB before compression; this leaves room for incompressible data.
const MAX_CHUNK_BYTES: usize = 33 << 20;
const MAX_MANIFEST_BYTES: usize = 256 << 20;
const MAX_UNPACKED_MANIFEST: usize = 1 << 30;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest silence in the middle of a transfer.
const READ_TIMEOUT: Duration = Duration::from_secs(20);
const RESULT_OK: i32 = 1;

/// Content access for one session. Cheap to clone.
#[derive(Clone)]
pub struct ContentClient {
    inner: Arc<Inner>,
}

struct Inner {
    session: CmSession,
    owned: Arc<Entitlements>,
    http: reqwest::Client,
    servers: Arc<ServerPool>,
    keys: Mutex<HashMap<u32, Arc<DepotKey>>>,
    /// Access tokens some servers ask for, by depot and host.
    tokens: Mutex<HashMap<(u32, String), String>>,
}

impl ContentClient {
    /// Fetches the list of content servers near the account's region.
    pub async fn connect(session: CmSession, owned: Arc<Entitlements>) -> Result<Self> {
        let response = session
            .connection()
            .service_method(CContentServerDirectory_GetServersForSteamPipe_Request {
                cell_id: Some(session.cell_id()),
                max_servers: Some(MAX_SERVERS),
                ..Default::default()
            })
            .await
            .map_err(ProtoError::from)?;
        let servers = Arc::new(ServerPool::new(&response.servers)?);
        let http = reqwest::Client::builder()
            .user_agent(concat!("rustysteam/", env!("CARGO_PKG_VERSION")))
            .https_only(true)
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .build()?;
        Ok(Self {
            inner: Arc::new(Inner {
                session,
                owned,
                http,
                servers,
                keys: Mutex::default(),
                tokens: Mutex::default(),
            }),
        })
    }

    /// Requests the decryption key of a depot.
    ///
    /// Refused locally unless the account holds a license, and Steam checks again on its side.
    pub async fn depot_key(&self, app_id: u32, depot_id: u32) -> Result<Arc<DepotKey>> {
        if !self.inner.owned.owns_depot(depot_id) {
            return Err(CdnError::NotOwned { depot_id });
        }
        let mut keys = self.inner.keys.lock().await;
        if let Some(key) = keys.get(&depot_id) {
            return Ok(Arc::clone(key));
        }
        let response: CMsgClientGetDepotDecryptionKeyResponse = self
            .inner
            .session
            .connection()
            .job(CMsgClientGetDepotDecryptionKey {
                depot_id: Some(depot_id),
                app_id: Some(app_id),
                ..Default::default()
            })
            .await
            .map_err(ProtoError::from)?;
        let denied = CdnError::KeyDenied {
            depot_id,
            code: response.eresult(),
        };
        if response.eresult() != RESULT_OK {
            return Err(denied);
        }
        let key = DepotKey::from_slice(response.depot_encryption_key()).ok_or(denied)?;
        let key = Arc::new(key);
        keys.insert(depot_id, Arc::clone(&key));
        Ok(key)
    }

    /// Downloads and decodes a manifest.
    pub async fn manifest(
        &self,
        app_id: u32,
        depot_id: u32,
        manifest_id: u64,
        branch: &str,
    ) -> Result<Manifest> {
        let key = self.depot_key(app_id, depot_id).await?;
        let mut attempt = 1;
        let packed = loop {
            match self
                .fetch_manifest(app_id, depot_id, manifest_id, branch)
                .await
            {
                Ok(data) => break data,
                Err(error) if error.is_transient() && attempt < MANIFEST_ATTEMPTS => {
                    warn!(depot_id, %error, attempt, "could not fetch manifest, retrying");
                    tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                    attempt += 1;
                }
                Err(error) => return Err(error),
            }
        };
        let manifest = spawn_blocking(move || {
            Manifest::parse(&zip_entry(&packed, MAX_UNPACKED_MANIFEST)?, &key)
        })
        .await??;
        if manifest.depot_id != depot_id || manifest.id != manifest_id {
            return Err(CdnError::Manifest("server sent a different manifest"));
        }
        if manifest.skipped_links > 0 {
            warn!(
                depot_id,
                count = manifest.skipped_links,
                "symbolic links are not created"
            );
        }
        debug!(depot_id, files = manifest.files.len(), "manifest loaded");
        Ok(manifest)
    }

    async fn fetch_manifest(
        &self,
        app_id: u32,
        depot_id: u32,
        manifest_id: u64,
        branch: &str,
    ) -> Result<Bytes> {
        // The code is only valid for a few minutes, so each attempt gets a new one.
        let code = self
            .inner
            .session
            .connection()
            .service_method(CContentServerDirectory_GetManifestRequestCode_Request {
                app_id: Some(app_id),
                depot_id: Some(depot_id),
                manifest_id: Some(manifest_id),
                app_branch: Some(branch.to_owned()),
                ..Default::default()
            })
            .await
            .map_err(ProtoError::from)?
            .manifest_request_code();
        if code == 0 {
            return Err(CdnError::KeyDenied { depot_id, code: 0 });
        }
        let path = format!("depot/{depot_id}/manifest/{manifest_id}/5/{code}");
        self.get(app_id, depot_id, &path, MAX_MANIFEST_BYTES).await
    }

    /// Chunks of a depot, for use with [`crate::download`].
    pub fn chunks(&self, app_id: u32, depot_id: u32) -> DepotChunks {
        DepotChunks {
            client: self.clone(),
            app_id,
            depot_id,
        }
    }

    /// Requests `path` from the best server, keeping score of how it goes.
    async fn get(&self, app_id: u32, depot_id: u32, path: &str, limit: usize) -> Result<Bytes> {
        let lease = self.inner.servers.acquire()?;
        let result = self.get_from(&lease, app_id, depot_id, path, limit).await;
        match &result {
            Ok(_) => lease.succeeded(),
            Err(error) => {
                debug!(host = lease.host(), %error, "content request failed");
                lease.failed();
            }
        }
        result
    }

    async fn get_from(
        &self,
        lease: &Lease,
        app_id: u32,
        depot_id: u32,
        path: &str,
        limit: usize,
    ) -> Result<Bytes> {
        let slot = (depot_id, lease.host().to_owned());
        let token = self.inner.tokens.lock().await.get(&slot).cloned();
        match self.request(lease, path, token.as_deref(), limit).await {
            Err(CdnError::Status(401 | 403)) => {}
            result => return result,
        }
        // Missing or expired token.
        let token = self.access_token(app_id, depot_id, lease.host()).await?;
        let result = self.request(lease, path, Some(&token), limit).await;
        if result.is_ok() {
            self.inner.tokens.lock().await.insert(slot, token);
        }
        result
    }

    async fn access_token(&self, app_id: u32, depot_id: u32, host: &str) -> Result<String> {
        debug!(depot_id, host, "content server wants an access token");
        let mut response = self
            .inner
            .session
            .connection()
            .service_method(CContentServerDirectory_GetCDNAuthToken_Request {
                app_id: Some(app_id),
                depot_id: Some(depot_id),
                host_name: Some(host.to_owned()),
                ..Default::default()
            })
            .await
            .map_err(ProtoError::from)?;
        Ok(response.take_token())
    }

    /// `token` is a complete query string, including the question mark.
    async fn request(
        &self,
        lease: &Lease,
        path: &str,
        token: Option<&str>,
        limit: usize,
    ) -> Result<Bytes> {
        let url = format!(
            "https://{}/{path}{}",
            lease.host(),
            token.unwrap_or_default()
        );
        // Addresses can contain tokens, so they are kept out of errors.
        let strip = reqwest::Error::without_url;
        let mut response = self.inner.http.get(url).send().await.map_err(strip)?;
        if !response.status().is_success() {
            return Err(CdnError::Status(response.status().as_u16()));
        }
        let announced = response.content_length().unwrap_or_default();
        if announced > limit as u64 {
            return Err(CdnError::TooLarge);
        }
        let mut body = BytesMut::with_capacity(announced as usize);
        while let Some(part) = response.chunk().await.map_err(strip)? {
            if body.len() + part.len() > limit {
                return Err(CdnError::TooLarge);
            }
            body.extend_from_slice(&part);
        }
        Ok(body.freeze())
    }
}

/// [`ChunkSource`] backed by Steam's content servers.
#[derive(Clone)]
pub struct DepotChunks {
    client: ContentClient,
    app_id: u32,
    depot_id: u32,
}

impl ChunkSource for DepotChunks {
    async fn fetch(&self, id: ChunkId) -> Result<Bytes> {
        let path = format!("depot/{}/chunk/{id}", self.depot_id);
        self.client
            .get(self.app_id, self.depot_id, &path, MAX_CHUNK_BYTES)
            .await
    }
}
