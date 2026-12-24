//! New tokens from an existing login.
//!
//! These requests must travel over the logged-on CM session. The public Web API does not accept
//! refresh tokens of desktop clients for this purpose: it refuses them with result code 63, and
//! Steam then revokes the login altogether.

use crate::error::{AuthError, Result};
use crate::session::StoredSession;
use rustysteam_proto::messages::steammessages_auth_steamclient::{
    CAuthentication_AccessToken_GenerateForApp_Request as Request,
    CAuthentication_AccessToken_GenerateForApp_Response as Response, ETokenRenewalType,
};
use rustysteam_proto::{CmSession, ConnectionTrait, ProtoError};
use secrecy::{ExposeSecret, SecretString};
use std::time::{Duration, SystemTime};

/// Steam's client tokens last for about 200 days. Renewal is attempted once fewer are left.
const RENEW_WITHIN: Duration = Duration::from_secs(60 * 24 * 60 * 60);

pub fn needs_renewal(session: &StoredSession, now: SystemTime) -> bool {
    session
        .remaining(now)
        .is_some_and(|remaining| remaining <= RENEW_WITHIN)
}

/// Asks for a new refresh token. `None` means that the current one is to be kept.
pub async fn renew(cm: &CmSession, session: &StoredSession) -> Result<Option<StoredSession>> {
    let renewal = ETokenRenewalType::k_ETokenRenewalType_Allow;
    renewed(session, generate(cm, session, renewal).await?)
}

/// A short-lived token with which Steam's web pages recognize the account.
pub async fn web_token(cm: &CmSession, session: &StoredSession) -> Result<SecretString> {
    let renewal = ETokenRenewalType::k_ETokenRenewalType_None;
    access_token(generate(cm, session, renewal).await?)
}

async fn generate(
    cm: &CmSession,
    session: &StoredSession,
    renewal: ETokenRenewalType,
) -> Result<Response> {
    let request = Request {
        refresh_token: Some(session.refresh_token().expose_secret().to_owned()),
        steamid: Some(session.steam_id()),
        renewal_type: Some(renewal.into()),
        ..Default::default()
    };
    let response = cm.connection().service_method(request).await;
    Ok(response.map_err(ProtoError::from)?)
}

fn renewed(session: &StoredSession, mut response: Response) -> Result<Option<StoredSession>> {
    let token = response.take_refresh_token();
    if token.is_empty() {
        return Ok(None);
    }
    StoredSession::new(session.account().to_owned(), token.into()).map(Some)
}

fn access_token(mut response: Response) -> Result<SecretString> {
    let token = response.take_access_token();
    if token.is_empty() {
        return Err(AuthError::Response("no access token"));
    }
    Ok(token.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::{session, token};
    use std::time::UNIX_EPOCH;

    #[test]
    fn only_tokens_close_to_expiry_are_renewed() {
        let session = session(2_000_000_000);
        let before = |left| UNIX_EPOCH + Duration::from_secs(2_000_000_000) - left;
        assert!(!needs_renewal(&session, before(RENEW_WITHIN * 2)));
        assert!(needs_renewal(&session, before(RENEW_WITHIN / 2)));
        assert!(!needs_renewal(&session, before(Duration::ZERO)), "expired");
    }

    #[test]
    fn answers_are_checked() -> Result<()> {
        let session = session(2_000_000_000);
        assert!(renewed(&session, Response::default())?.is_none());
        let new = token("76561197960265729", 3_000_000_000, "client");
        let response = Response {
            refresh_token: Some(new.expose_secret().into()),
            access_token: Some("abc".into()),
            ..Default::default()
        };
        let stored = renewed(&session, response.clone())?.unwrap();
        assert_eq!(stored.refresh_token().expose_secret(), new.expose_secret());
        assert_eq!(access_token(response)?.expose_secret(), "abc");
        assert!(access_token(Response::default()).is_err());
        Ok(())
    }
}
