use crate::error::{CommunityError, Result};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(25);

/// Reads public pages of steamcommunity.com. Never sends a login. Cheap to clone.
#[derive(Debug, Clone)]
pub struct WebClient {
    pub(crate) http: reqwest::Client,
}

impl WebClient {
    pub fn new() -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("rustysteam/", env!("CARGO_PKG_VERSION")))
            .https_only(true)
            .timeout(TIMEOUT)
            .build()?;
        Ok(Self { http })
    }

    /// The body of a page, at most `limit` bytes of it.
    pub(crate) async fn get(
        &self,
        url: &str,
        query: &[(&str, &str)],
        limit: usize,
    ) -> Result<Vec<u8>> {
        read(self.http.get(url).query(query).send().await?, limit).await
    }
}

pub(crate) async fn read(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    if !response.status().is_success() {
        return Err(CommunityError::Status(response.status().as_u16()));
    }
    let mut body = Vec::new();
    while let Some(part) = response.chunk().await? {
        if body.len() + part.len() > limit {
            return Err(CommunityError::TooLarge);
        }
        body.extend_from_slice(&part);
    }
    Ok(body)
}
