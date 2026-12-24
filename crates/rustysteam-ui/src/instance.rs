//! Only one copy runs at a time: two would sign each other out. A second one asks the first to
//! show its window and ends.

use anyhow::{Context as _, Result};
use fs4::FileExt;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const CHECK_INTERVAL: Duration = Duration::from_millis(700);

static SHOW: AtomicBool = AtomicBool::new(false);

/// Held for as long as the program runs.
pub struct Instance {
    _lock: File,
    request: PathBuf,
}

impl Instance {
    /// `None` if another copy is running, which is then asked to come forward.
    pub fn acquire(folder: &Path) -> Result<Option<Self>> {
        fs::create_dir_all(folder).context("could not create the data folder")?;
        let request = folder.join("show-window");
        let lock = File::create(folder.join("running.lock")).context("could not create a file")?;
        if FileExt::try_lock(&lock).is_err() {
            File::create(request).context("could not reach the running copy")?;
            return Ok(None);
        }
        let _ = fs::remove_file(&request);
        Ok(Some(Self {
            _lock: lock,
            request,
        }))
    }

    /// Calls `wake` whenever another copy was started.
    pub fn watch(&self, wake: impl Fn() + Send + 'static) {
        let request = self.request.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(CHECK_INTERVAL);
                if fs::remove_file(&request).is_ok() {
                    SHOW.store(true, Ordering::Relaxed);
                    wake();
                }
            }
        });
    }
}

pub fn was_asked_to_show() -> bool {
    SHOW.swap(false, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_second_copy_calls_the_first() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let first = Instance::acquire(dir.path())?.unwrap();
        assert!(!first.request.exists());
        assert!(Instance::acquire(dir.path())?.is_none());
        assert!(first.request.exists());
        drop(first);
        assert!(Instance::acquire(dir.path())?.is_some());
        Ok(())
    }
}
