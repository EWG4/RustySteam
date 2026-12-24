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
    Http(#[from] reqwest::Error),

    #[error("Steam's website answered with status {0}")]
    Status(u16),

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
