use thiserror::Error;

pub type Result<T, E = StoreError> = std::result::Result<T, E>;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum StoreError {
    #[error("could not reach the store: {0}")]
    Http(#[from] reqwest::Error),

    #[error("the store has no page for app {0}")]
    NotFound(u32),

    #[error("the response is larger than expected")]
    TooLarge,

    #[error("unexpected response: {0}")]
    Decode(#[from] serde_json::Error),

    #[error("could not decode the picture: {0}")]
    Picture(#[from] image::ImageError),

    #[error("no picture available")]
    NoPicture,

    #[error("a background task failed")]
    Task(#[from] tokio::task::JoinError),
}
