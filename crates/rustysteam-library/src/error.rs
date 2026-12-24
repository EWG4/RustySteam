use std::path::PathBuf;
use thiserror::Error;

pub type Result<T, E = LibraryError> = std::result::Result<T, E>;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum LibraryError {
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("{}: {source}", path.display())]
    Parse {
        path: PathBuf,
        source: rustysteam_proto::ProtoError,
    },

    #[error("invalid app manifest: {0}")]
    Manifest(&'static str),

    #[error(transparent)]
    Refused(#[from] crate::managed::Refusal),

    #[error("this library was written by a newer version of RustySteam: {}", .0.display())]
    NewerLibrary(PathBuf),

    #[error("Steam did not close")]
    SteamStillRunning,

    #[error("no Steam installation found")]
    SteamNotFound,

    #[error("Steam request failed: {0}")]
    Protocol(#[from] rustysteam_proto::ProtoError),

    #[error("could not open the web browser: {0}")]
    Browser(std::io::Error),

    #[error("could not encode the metadata cache: {0}")]
    Cache(#[from] serde_json::Error),

    #[error("could not launch app {app_id}: {source}")]
    Launch { app_id: u32, source: std::io::Error },

    #[error("the desktop could not be changed: {0}")]
    Desktop(std::io::Error),
}

#[cfg(test)]
impl From<std::io::Error> for LibraryError {
    fn from(source: std::io::Error) -> Self {
        Self::io("test")(source)
    }
}

impl LibraryError {
    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |source| LibraryError::Io { path, source }
    }
}
