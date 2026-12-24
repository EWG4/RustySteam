//! The stored session's life cycle: load, save, forget.

use crate::error::{AuthError, Result};
use crate::flow::Login;
use crate::session::StoredSession;
use crate::store::TokenStore;
use secrecy::SecretString;
use std::sync::Arc;
use std::time::SystemTime;
use tokio::task::spawn_blocking;
use tracing::{info, warn};

/// Async access to a [`TokenStore`].
#[derive(Clone)]
pub struct SessionVault {
    store: Arc<dyn TokenStore>,
}

impl SessionVault {
    pub fn new(store: Arc<dyn TokenStore>) -> Self {
        Self { store }
    }

    /// Whether logins survive a restart.
    pub fn is_persistent(&self) -> bool {
        self.store.is_persistent()
    }

    async fn run<R: Send + 'static>(
        &self,
        work: impl FnOnce(&dyn TokenStore) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        let store = Arc::clone(&self.store);
        spawn_blocking(move || work(store.as_ref())).await?
    }

    /// Persists a finished login.
    pub async fn remember(&self, login: &Login) -> Result<()> {
        let session = login.session.clone();
        let guard = login.guard_data.clone();
        self.run(move |store| {
            if let Some(guard) = guard
                && let Err(error) = store.save_guard(session.account(), &guard)
            {
                // Only costs the user another Steam Guard prompt.
                warn!(%error, "could not store the Steam Guard machine token");
            }
            store.save(&session)
        })
        .await
    }

    /// Removes the session. The Steam Guard machine token is kept, as Steam itself does.
    pub async fn forget(&self) -> Result<()> {
        self.run(|store| store.clear()).await
    }

    pub async fn guard_data(&self, account: &str) -> Result<Option<SecretString>> {
        let account = account.to_owned();
        self.run(move |store| store.load_guard(&account)).await
    }

    /// Replaces the session after its token has been renewed.
    pub async fn replace(&self, session: StoredSession) -> Result<()> {
        self.run(move |store| store.save(&session)).await
    }

    /// Loads the session. Returns `None` when the user has to log in: nothing is stored, it
    /// has expired, or it is unreadable.
    pub async fn resume(&self, now: SystemTime) -> Result<Option<StoredSession>> {
        let session = match self.run(|store| store.load()).await {
            Ok(Some(session)) => session,
            Ok(None) => return Ok(None),
            Err(error @ (AuthError::Token(_) | AuthError::Stored(_))) => {
                warn!(%error, "discarding the stored session");
                self.forget().await?;
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        if session.remaining(now).is_none() {
            info!("the stored session has expired");
            self.forget().await?;
            return Ok(None);
        }
        Ok(Some(session))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::session;
    use crate::store::MemoryStore;
    use std::time::{Duration, UNIX_EPOCH};

    #[tokio::test]
    async fn valid_sessions_are_kept_and_expired_ones_cleared() -> Result<()> {
        let vault = SessionVault::new(Arc::new(MemoryStore::default()));
        let at = |secs| UNIX_EPOCH + Duration::from_secs(secs);
        assert!(vault.resume(at(0)).await?.is_none());
        vault.replace(session(1_000)).await?;
        assert!(vault.resume(at(999)).await?.is_some());
        assert!(vault.resume(at(1_000)).await?.is_none());
        assert!(vault.store.load()?.is_none());
        Ok(())
    }
}
