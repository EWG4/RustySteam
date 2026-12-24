//! Where sessions are kept between runs.

use crate::error::Result;
use crate::session::StoredSession;
use keyring::{Entry, Error as KeyringError};
use secrecy::{ExposeSecret, SecretString};
use std::sync::{Arc, Mutex, PoisonError};
use tracing::warn;
use zeroize::Zeroizing;

/// Storage for one signed-in account.
///
/// Implementations may block; [`crate::SessionVault`] calls them on a worker thread.
pub trait TokenStore: Send + Sync + 'static {
    /// Whether sessions survive a restart.
    fn is_persistent(&self) -> bool;
    fn load(&self) -> Result<Option<StoredSession>>;
    fn save(&self, session: &StoredSession) -> Result<()>;
    fn clear(&self) -> Result<()>;
    /// Steam Guard machine token, which spares the user repeated codes for `account`.
    fn load_guard(&self, account: &str) -> Result<Option<SecretString>>;
    fn save_guard(&self, account: &str, guard: &SecretString) -> Result<()>;
}

/// The operating system's credential store.
#[derive(Debug, Clone)]
pub struct KeyringStore {
    service: String,
}

impl KeyringStore {
    const SESSION: &'static str = "session";

    /// Fails when the platform has no usable credential store.
    pub fn open(service: impl Into<String>) -> Result<Self> {
        let store = Self {
            service: service.into(),
        };
        // Reading is enough to find out whether, say, a Secret Service daemon is running.
        store.read(Self::SESSION)?;
        Ok(store)
    }

    fn entry(&self, name: &str) -> Result<Entry> {
        Ok(Entry::new(&self.service, name)?)
    }

    fn read(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        match self.entry(name)?.get_secret() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn guard_name(account: &str) -> String {
        format!("guard:{}", account.to_lowercase())
    }
}

impl TokenStore for KeyringStore {
    fn is_persistent(&self) -> bool {
        true
    }

    fn load(&self) -> Result<Option<StoredSession>> {
        self.read(Self::SESSION)?
            .map(|bytes| StoredSession::from_bytes(&bytes))
            .transpose()
    }

    fn save(&self, session: &StoredSession) -> Result<()> {
        self.entry(Self::SESSION)?
            .set_secret(&session.to_bytes()?)?;
        Ok(())
    }

    fn clear(&self) -> Result<()> {
        match self.entry(Self::SESSION)?.delete_credential() {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    fn load_guard(&self, account: &str) -> Result<Option<SecretString>> {
        Ok(self
            .read(&Self::guard_name(account))?
            .and_then(|bytes| std::str::from_utf8(&bytes).ok().map(SecretString::from)))
    }

    fn save_guard(&self, account: &str, guard: &SecretString) -> Result<()> {
        self.entry(&Self::guard_name(account))?
            .set_secret(guard.expose_secret().as_bytes())?;
        Ok(())
    }
}

/// Keeps the session until the process exits.
#[derive(Debug, Default)]
pub struct MemoryStore {
    session: Mutex<Option<StoredSession>>,
    guard: Mutex<Option<(String, SecretString)>>,
}

impl TokenStore for MemoryStore {
    fn is_persistent(&self) -> bool {
        false
    }

    fn load(&self) -> Result<Option<StoredSession>> {
        Ok(lock(&self.session).clone())
    }

    fn save(&self, session: &StoredSession) -> Result<()> {
        *lock(&self.session) = Some(session.clone());
        Ok(())
    }

    fn clear(&self) -> Result<()> {
        *lock(&self.session) = None;
        Ok(())
    }

    fn load_guard(&self, account: &str) -> Result<Option<SecretString>> {
        Ok(lock(&self.guard)
            .as_ref()
            .filter(|(owner, _)| owner.eq_ignore_ascii_case(account))
            .map(|(_, guard)| guard.clone()))
    }

    fn save_guard(&self, account: &str, guard: &SecretString) -> Result<()> {
        *lock(&self.guard) = Some((account.to_owned(), guard.clone()));
        Ok(())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The OS credential store, or memory when there is none.
pub fn default_store(service: &str) -> Arc<dyn TokenStore> {
    match KeyringStore::open(service) {
        Ok(store) => Arc::new(store),
        Err(error) => {
            warn!(%error, "no credential store available, the login will not be remembered");
            Arc::new(MemoryStore::default())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::session;

    fn exercise(store: &dyn TokenStore) -> Result<()> {
        store.clear()?;
        assert!(store.load()?.is_none());
        store.save(&session(2_000_000_000))?;
        assert_eq!(store.load()?.unwrap().account(), "tester");
        store.clear()?;
        store.clear()?;
        assert!(store.load()?.is_none());
        Ok(())
    }

    #[test]
    fn memory_store_round_trips() -> Result<()> {
        let store = MemoryStore::default();
        exercise(&store)?;
        store.save_guard("Tester", &"guard".into())?;
        assert!(store.load_guard("tester")?.is_some());
        assert!(store.load_guard("other")?.is_none());
        Ok(())
    }

    #[test]
    #[ignore = "writes to and cleans up the real OS credential store"]
    fn keyring_store_round_trips() -> Result<()> {
        exercise(&KeyringStore::open("rustysteam-test")?)
    }
}
