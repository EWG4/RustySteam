use std::path::PathBuf;
use thiserror::Error;

pub type Result<T, E = CdnError> = std::result::Result<T, E>;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum CdnError {
    #[error("Steam request failed: {0}")]
    Protocol(#[from] rustysteam_proto::ProtoError),

    #[error("the account has no license for depot {depot_id}")]
    NotOwned { depot_id: u32 },

    #[error("Steam denied access to depot {depot_id} (result code {code})")]
    KeyDenied { depot_id: u32, code: i32 },

    #[error("no usable content server")]
    NoServers,

    #[error("content server request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("content server answered with status {0}")]
    Status(u16),

    #[error("the response is larger than expected")]
    TooLarge,

    #[error("invalid manifest: {0}")]
    Manifest(&'static str),

    #[error("the manifest contains an unsafe path")]
    UnsafePath,

    #[error("decryption failed")]
    Decrypt,

    #[error("decompression failed: {0}")]
    Decompress(String),

    #[error("the content does not match its checksum")]
    Checksum,

    #[error("{} is still damaged after downloading it again", .0.display())]
    FileCorrupt(PathBuf),

    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("invalid chunk state transition")]
    State,

    #[error("the download was cancelled")]
    Cancelled,

    #[error("a background task failed")]
    Task(#[from] tokio::task::JoinError),
}

impl CdnError {
    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |source| CdnError::Io { path, source }
    }

    /// Whether another attempt, usually with another server, may succeed.
    pub fn is_transient(&self) -> bool {
        match self {
            CdnError::Http(_)
            | CdnError::Decrypt
            | CdnError::Decompress(_)
            | CdnError::Checksum
            | CdnError::TooLarge => true,
            // Servers differ in what they have cached, so even a 404 is worth a second opinion.
            CdnError::Status(_) => true,
            CdnError::Protocol(error) => !error.is_auth_rejection(),
            _ => false,
        }
    }
}
