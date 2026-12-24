//! Error type shared by the protocol layer.

use thiserror::Error;

pub type Result<T, E = ProtoError> = std::result::Result<T, E>;

/// Anything that can go wrong while talking to, or decoding data from, Steam.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ProtoError {
    #[error("KeyValues syntax error on line {line}: {reason}")]
    KvText { line: usize, reason: &'static str },

    #[error("malformed binary KeyValues at offset {offset}: {reason}")]
    KvBinary { offset: usize, reason: &'static str },

    #[error("malformed frame: {0}")]
    Frame(&'static str),

    #[error("could not decode protobuf message: {0}")]
    Protobuf(#[from] steam_vent_proto::protobuf::Error),

    #[error("invalid base64 payload: {0}")]
    Base64(#[from] base64::DecodeError),

    #[error("Steam answered with result code {code}")]
    Steam { code: i32 },

    #[error("timed out while {0}")]
    Timeout(&'static str),

    #[error("the session closed while {0}")]
    Closed(&'static str),

    #[error("Steam did not return data for {0}")]
    MissingData(String),

    #[cfg(feature = "cm")]
    #[error("server discovery failed: {0}")]
    Discovery(#[from] steam_vent::ServerDiscoveryError),

    #[cfg(feature = "cm")]
    #[error("could not log on: {0}")]
    Connection(#[from] steam_vent::ConnectionError),

    #[cfg(feature = "cm")]
    #[error("CM request failed: {0}")]
    Network(#[from] steam_vent::NetworkError),
}

impl ProtoError {
    /// `true` when Steam rejected the credentials themselves, so that retrying with the same
    /// token is pointless and the user has to sign in again.
    pub fn is_auth_rejection(&self) -> bool {
        #[cfg(feature = "cm")]
        {
            use steam_vent::{ConnectionError, EResult, LoginError};
            if let ProtoError::Connection(err) = self {
                return match err {
                    ConnectionError::AccessToken(_) => true,
                    ConnectionError::LoginError(login) => matches!(
                        login,
                        LoginError::InvalidCredentials
                            | LoginError::InvalidSteamId
                            | LoginError::SteamGuardRequired
                            | LoginError::UnavailableAccount
                            | LoginError::Unknown(
                                EResult::AccessDenied
                                    | EResult::Expired
                                    | EResult::Revoked
                                    | EResult::Banned
                            )
                    ),
                    _ => false,
                };
            }
        }
        false
    }
}
