use thiserror::Error;

pub type Result<T, E = AuthError> = std::result::Result<T, E>;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum AuthError {
    #[error("could not reach Steam: {0}")]
    Http(#[from] reqwest::Error),

    #[error("Steam refused the request: {}", describe(*code))]
    Steam { code: i32 },

    #[error("Steam sent an unexpected response: {0}")]
    Response(&'static str),

    #[error("could not decode Steam's response: {0}")]
    Protocol(#[from] rustysteam_proto::ProtoError),

    #[error("could not encrypt the password: {0}")]
    Encryption(#[from] rsa::Error),

    #[error("the login request expired; start again")]
    Expired,

    #[error("the login was cancelled")]
    Cancelled,

    #[error("the token is malformed: {0}")]
    Token(&'static str),

    #[error("the credential store failed: {0}")]
    Keyring(#[from] keyring::Error),

    #[error("the stored session is unreadable: {0}")]
    Stored(#[from] serde_json::Error),

    #[error("a background task failed")]
    Task(#[from] tokio::task::JoinError),
}

impl From<rustysteam_proto::protobuf::Error> for AuthError {
    fn from(error: rustysteam_proto::protobuf::Error) -> Self {
        AuthError::Protocol(error.into())
    }
}

/// The `EResult` codes the login flow has to tell apart.
pub(crate) mod result {
    pub const OK: i32 = 1;
    pub const INVALID_PASSWORD: i32 = 5;
    pub const FILE_NOT_FOUND: i32 = 9;
    pub const ACCESS_DENIED: i32 = 15;
    pub const SERVICE_UNAVAILABLE: i32 = 20;
    pub const REVOKED: i32 = 26;
    pub const EXPIRED: i32 = 27;
    pub const DUPLICATE_REQUEST: i32 = 29;
    pub const INVALID_AUTH_CODE: i32 = 65;
    pub const EXPIRED_AUTH_CODE: i32 = 71;
    pub const RATE_LIMITED: i32 = 84;
    pub const LOGIN_THROTTLED: i32 = 87;
    pub const TWO_FACTOR_MISMATCH: i32 = 88;
}

fn describe(code: i32) -> String {
    let text = match code {
        result::INVALID_PASSWORD => "wrong account name or password",
        result::ACCESS_DENIED => "access denied",
        result::SERVICE_UNAVAILABLE => "the service is unavailable",
        result::REVOKED => "the token was revoked",
        result::EXPIRED => "the token expired",
        result::RATE_LIMITED | result::LOGIN_THROTTLED => {
            "too many login attempts, wait before trying again"
        }
        _ => return format!("result code {code}"),
    };
    text.to_owned()
}
