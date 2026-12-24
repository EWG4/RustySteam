//! How authentication requests reach Steam.
//!
//! `steam-vent` 0.5 only exposes password logins and has no QR flow, so this crate calls the
//! `IAuthenticationService` Web API directly. It is the same service with the same protobuf
//! messages that the CM offers.

use crate::error::{AuthError, Result, result};
use rustysteam_proto::framing::encode_web_request;
use rustysteam_proto::messages::{RpcMessage, RpcMethod};
use std::future::Future;
use std::time::Duration;

const API_ROOT: &str = "https://api.steampowered.com";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// Whether the endpoint only reads data. Steam insists on `GET` for those.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

/// Carries one encoded request to Steam and returns the encoded response.
///
/// `method` is the RPC name, such as `Authentication.PollAuthSessionStatus#1`.
pub trait AuthTransport: Send + Sync {
    fn send(
        &self,
        method: &'static str,
        access: Access,
        request: String,
    ) -> impl Future<Output = Result<Vec<u8>>> + Send;
}

/// Encodes `request`, sends it and decodes the matching response type.
pub(crate) async fn call<T: AuthTransport, R: RpcMethod>(
    transport: &T,
    access: Access,
    request: R,
) -> Result<R::Response> {
    let encoded = encode_web_request(&request)?;
    let body = transport.send(R::METHOD_NAME, access, encoded).await?;
    Ok(<R::Response as RpcMessage>::parse(&mut body.as_slice())?)
}

/// The public Steam Web API over HTTPS.
#[derive(Debug, Clone)]
pub struct WebApiTransport {
    client: reqwest::Client,
}

impl WebApiTransport {
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(concat!("rustysteam/", env!("CARGO_PKG_VERSION")))
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .build()?;
        Ok(Self { client })
    }
}

/// `Authentication.PollAuthSessionStatus#1` to its Web API address.
fn endpoint(method: &str) -> Option<String> {
    let (service, rest) = method.split_once('.')?;
    let (name, version) = rest.split_once('#')?;
    Some(format!("{API_ROOT}/I{service}Service/{name}/v{version}/"))
}

impl AuthTransport for WebApiTransport {
    async fn send(&self, method: &'static str, access: Access, request: String) -> Result<Vec<u8>> {
        let url = endpoint(method).ok_or(AuthError::Response("unknown RPC method name"))?;
        let parameters = [("input_protobuf_encoded", request)];
        let request = match access {
            Access::Read => self.client.get(url).query(&parameters),
            Access::Write => self.client.post(url).form(&parameters),
        };
        // Drop the address from errors: for reads it contains the request.
        let response = request.send().await.map_err(reqwest::Error::without_url)?;

        let code = response
            .headers()
            .get("x-eresult")
            .and_then(|value| value.to_str().ok()?.parse::<i32>().ok());
        match code {
            Some(result::OK) => {}
            Some(code) => return Err(AuthError::Steam { code }),
            None => {
                response
                    .error_for_status_ref()
                    .map_err(reqwest::Error::without_url)?;
            }
        }
        let body = response
            .bytes()
            .await
            .map_err(reqwest::Error::without_url)?;
        Ok(body.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpc_names_map_to_endpoints() {
        assert_eq!(
            endpoint("Authentication.PollAuthSessionStatus#1").as_deref(),
            Some("https://api.steampowered.com/IAuthenticationService/PollAuthSessionStatus/v1/")
        );
        assert_eq!(endpoint("nonsense"), None);
    }
}
