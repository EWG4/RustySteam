//! Signing in to Steam.
//!
//! * [`flow`]: QR code and credential logins, including Steam Guard prompts.
//! * [`session`]: the resulting [`StoredSession`] and its token claims.
//! * [`store`]: persistence in the operating system's credential store.
//! * [`tokens`]: renewing the login and signing in to web pages, over an open session.
//! * [`vault`]: loading and clearing the stored session.
//!
//! Passwords are encrypted with Steam's public key, sent once and never stored. Refresh tokens
//! are only ever written to the OS credential store (Credential Manager on Windows, which is
//! protected by DPAPI, Keychain on macOS, Secret Service on Linux). Without one they stay in
//! memory: there is no plaintext fallback.

pub mod error;
pub mod flow;
pub mod session;
pub mod store;
pub mod tokens;
pub mod transport;
pub mod vault;

pub use error::{AuthError, Result};
pub use flow::{AuthEvent, Authenticator, GuardKind, GuardPrompt};
pub use secrecy::{ExposeSecret, SecretString};
pub use session::StoredSession;
pub use store::{KeyringStore, MemoryStore, TokenStore};
pub use transport::{AuthTransport, WebApiTransport};
pub use vault::SessionVault;
