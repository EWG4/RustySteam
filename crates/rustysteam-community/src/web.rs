use crate::error::{CommunityError, Result};
use reqwest::StatusCode;
use reqwest::header::{COOKIE, HeaderValue};
use secrecy::{ExposeSecret, SecretString};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(25);

/// What Steam's website recognizes the account by. Comes over the connection to Steam and is only
/// valid for a short time.
#[derive(Clone)]
pub struct WebLogin {
    pub steam_id: u64,
    pub token: SecretString,
}

impl std::fmt::Debug for WebLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WebLogin([REDACTED])")
    }
}

/// Reads pages of Steam's website. Cheap to clone.
#[derive(Debug, Clone)]
pub struct WebClient {
    pub(crate) http: reqwest::Client,
}

impl WebClient {
    pub fn new() -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("rustysteam/", env!("CARGO_PKG_VERSION")))
            // A redirect must not carry the login elsewhere.
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let same = attempt.previous().last().and_then(|url| url.host_str())
                    == attempt.url().host_str();
                if same && attempt.previous().len() < 5 {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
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

    /// Like [`Self::get`], signed in. `url` must be on the store.
    pub(crate) async fn get_own(
        &self,
        login: &WebLogin,
        url: &str,
        query: &[(&str, &str)],
        limit: usize,
    ) -> Result<Vec<u8>> {
        if !url.starts_with("https://store.steampowered.com/") {
            return Err(CommunityError::Response("a login is only sent to Steam"));
        }
        let cookie = format!(
            "steamLoginSecure={}%7C%7C{}",
            login.steam_id,
            login.token.expose_secret()
        );
        let mut cookie = HeaderValue::from_str(&cookie)
            .map_err(|_| CommunityError::Response("the login cannot be sent"))?;
        cookie.set_sensitive(true);
        let request = self.http.get(url).query(query).header(COOKIE, cookie);
        read(request.send().await?, limit).await
    }

    /// Asks Steam's Web API for something that belongs to the account.
    pub(crate) async fn api(
        &self,
        login: &WebLogin,
        method: &str,
        query: &[(&str, &str)],
        limit: usize,
    ) -> Result<Vec<u8>> {
        let url = format!("https://api.steampowered.com/{method}/");
        let token = [("access_token", login.token.expose_secret())];
        let request = self.http.get(url).query(query).query(&token);
        read(request.send().await?, limit).await
    }
}

pub(crate) async fn read(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        return Err(CommunityError::TooOften);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn login() -> WebLogin {
        WebLogin {
            steam_id: 1,
            token: "very-secret".into(),
        }
    }

    #[tokio::test]
    async fn logins_stay_with_steam_and_out_of_messages() {
        assert!(!format!("{:?}", login()).contains("very-secret"));
        let web = WebClient::new().unwrap();
        let url = "https://evil.example/account/";
        let error = web.get_own(&login(), url, &[], 10).await.unwrap_err();
        assert!(matches!(error, CommunityError::Response(_)));
        // Nothing answers at this address, which leads to an error about the request.
        let request = web
            .http
            .get("https://127.0.0.1:1/?access_token=very-secret");
        let error = CommunityError::from(request.send().await.unwrap_err());
        assert!(!format!("{error} {error:?}").contains("very-secret"));
    }
}
