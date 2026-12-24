//! A signed-in account and its refresh token.

use crate::error::{AuthError, Result};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

const FORMAT_VERSION: u32 = 1;

/// The parts of Steam's JWT payload this client looks at. The signature is Steam's to check.
#[derive(Debug, Deserialize)]
struct Claims {
    sub: String,
    exp: u64,
    #[serde(default)]
    aud: Vec<String>,
}

fn claims(token: &str) -> Result<Claims> {
    let mut parts = token.split('.');
    let payload = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(_), Some(payload), Some(_), None) => payload,
        _ => return Err(AuthError::Token("expected three parts")),
    };
    let json = Zeroizing::new(
        BASE64_URL_SAFE_NO_PAD
            .decode(payload)
            .map_err(|_| AuthError::Token("payload is not base64url"))?,
    );
    serde_json::from_slice(&json).map_err(|_| AuthError::Token("payload is not a token"))
}

/// What is needed to log on again without the user.
#[derive(Clone)]
pub struct StoredSession {
    account: String,
    steam_id: u64,
    refresh_token: SecretString,
    expires_at: SystemTime,
}

/// On-disk layout. Kept apart from [`StoredSession`] so that secrets are not `Serialize`.
#[derive(Serialize, Deserialize)]
struct Record<'a> {
    version: u32,
    account: std::borrow::Cow<'a, str>,
    refresh_token: Zeroizing<String>,
}

impl StoredSession {
    /// Checks that `refresh_token` is a Steam client token and reads its Steam ID and expiry.
    pub fn new(account: String, refresh_token: SecretString) -> Result<Self> {
        if account.is_empty() {
            return Err(AuthError::Token("account name is missing"));
        }
        let claims = claims(refresh_token.expose_secret())?;
        if !claims.aud.iter().any(|audience| audience == "client") {
            return Err(AuthError::Token("not valid for client logons"));
        }
        Ok(Self {
            account,
            steam_id: claims
                .sub
                .parse()
                .map_err(|_| AuthError::Token("subject is not a Steam ID"))?,
            expires_at: UNIX_EPOCH
                .checked_add(Duration::from_secs(claims.exp))
                .ok_or(AuthError::Token("expiry is out of range"))?,
            refresh_token,
        })
    }

    pub fn account(&self) -> &str {
        &self.account
    }

    pub fn steam_id(&self) -> u64 {
        self.steam_id
    }

    pub fn refresh_token(&self) -> &SecretString {
        &self.refresh_token
    }

    /// `None` once the token has expired.
    pub fn remaining(&self, now: SystemTime) -> Option<Duration> {
        self.expires_at
            .duration_since(now)
            .ok()
            .filter(|left| !left.is_zero())
    }

    pub(crate) fn to_bytes(&self) -> Result<Zeroizing<Vec<u8>>> {
        let record = Record {
            version: FORMAT_VERSION,
            account: self.account.as_str().into(),
            refresh_token: Zeroizing::new(self.refresh_token.expose_secret().to_owned()),
        };
        Ok(Zeroizing::new(serde_json::to_vec(&record)?))
    }

    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let record: Record<'_> = serde_json::from_slice(bytes)?;
        if record.version != FORMAT_VERSION {
            return Err(AuthError::Token("stored by an incompatible version"));
        }
        let token = SecretString::from(record.refresh_token.as_str());
        Self::new(record.account.into_owned(), token)
    }
}

impl fmt::Debug for StoredSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredSession")
            .field("refresh_token", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An unsigned token with the given lifetime.
    pub(crate) fn token(steam_id: &str, exp: u64, audience: &str) -> SecretString {
        let encode = |text: String| BASE64_URL_SAFE_NO_PAD.encode(text);
        SecretString::from(format!(
            "{}.{}.{}",
            encode(r#"{"typ":"JWT","alg":"EdDSA"}"#.into()),
            encode(format!(
                r#"{{"iss":"steam","sub":"{steam_id}","aud":["{audience}","renew"],"exp":{exp}}}"#
            )),
            encode("signature".into()),
        ))
    }

    pub(crate) fn session(exp: u64) -> StoredSession {
        StoredSession::new("tester".into(), token("76561197960265729", exp, "client")).unwrap()
    }

    #[test]
    fn round_trips_through_bytes() -> Result<()> {
        let original = session(2_000_000_000);
        let restored = StoredSession::from_bytes(&original.to_bytes()?)?;
        assert_eq!(restored.account(), "tester");
        assert_eq!(restored.steam_id(), 76561197960265729);
        assert_eq!(restored.expires_at, original.expires_at);
        assert_eq!(
            restored.refresh_token().expose_secret(),
            original.refresh_token().expose_secret()
        );
        Ok(())
    }

    #[test]
    fn debug_output_has_no_secrets() {
        let session = session(2_000_000_000);
        let text = format!("{session:?}");
        assert!(!text.contains(session.refresh_token().expose_secret()));
        assert!(!text.contains("tester"));
    }

    #[test]
    fn unusable_tokens_are_rejected() {
        let build = |token: SecretString| StoredSession::new("tester".into(), token);
        assert!(build("garbage".into()).is_err());
        assert!(build("a.!!!.c".into()).is_err());
        assert!(build("a.e30.c".into()).is_err());
        assert!(build(token("not a number", 1, "client")).is_err());
        assert!(build(token("1", 1, "web")).is_err());
        assert!(StoredSession::new(String::new(), token("1", 1, "client")).is_err());
    }

    #[test]
    fn corrupt_or_foreign_records_are_rejected() {
        for bytes in [
            &b""[..],
            b"{}",
            br#"{"version":99,"account":"a","refresh_token":"a.b.c"}"#,
            br#"{"version":1,"account":"a","refresh_token":"a.b.c"}"#,
        ] {
            assert!(StoredSession::from_bytes(bytes).is_err());
        }
    }

    #[test]
    fn expiry_is_tracked() {
        let session = session(1_000);
        let at = |secs| UNIX_EPOCH + Duration::from_secs(secs);
        assert_eq!(session.remaining(at(400)), Some(Duration::from_secs(600)));
        assert_eq!(session.remaining(at(1_000)), None);
        assert_eq!(session.remaining(at(5_000)), None);
    }
}
