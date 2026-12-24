use rustysteam_proto::{NetworkError, ProtoError};
use std::path::PathBuf;
use thiserror::Error;

pub type Result<T, E = CommunityError> = std::result::Result<T, E>;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum CommunityError {
    #[error("Steam request failed: {0}")]
    Protocol(#[from] ProtoError),

    #[error("could not reach Steam's website: {0}")]
    Http(reqwest::Error),

    #[error("Steam limits how often this can be asked. Wait a minute and try again")]
    TooOften,

    #[error("Steam's website answered with status {0}")]
    Status(u16),

    #[error("Steam wants you to confirm that you want to see this. Open the page on the website")]
    NeedsConsent,

    #[error("the response is larger than expected")]
    TooLarge,

    #[error("unexpected response: {0}")]
    Response(&'static str),

    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("a background task failed")]
    Task(#[from] tokio::task::JoinError),
}

impl From<NetworkError> for CommunityError {
    fn from(error: NetworkError) -> Self {
        Self::Protocol(error.into())
    }
}

/// Addresses can contain a token, so they are never part of a message.
impl From<reqwest::Error> for CommunityError {
    fn from(error: reqwest::Error) -> Self {
        Self::Http(error.without_url())
    }
}
