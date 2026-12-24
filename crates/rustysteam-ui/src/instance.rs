//! Only one copy runs at a time: two would sign each other out. A second one asks the first to
//! show its window and ends.

use anyhow::{Context as _, Result};
use fs4::FileExt;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

const CHECK_INTERVAL: Duration = Duration::from_millis(700);

/// What a second copy was started with.
static REQUEST: Mutex<Option<String>> = Mutex::new(None);
const MAX_REQUEST: u64 = 4096;

/// Held for as long as the program runs.
pub struct Instance {
    _lock: File,
    request: PathBuf,
}

impl Instance {
    /// `None` if another copy is running, which is then asked to come forward and gets `request`.
    pub fn acquire(folder: &Path, request: &str) -> Result<Option<Self>> {
        fs::create_dir_all(folder).context("could not create the data folder")?;
        let file = folder.join("show-window");
        let lock = File::create(folder.join("running.lock")).context("could not create a file")?;
        if FileExt::try_lock(&lock).is_err() {
            // Renamed, so that the other copy never sees half of it.
            let temporary = folder.join("show-window.tmp");
            fs::write(&temporary, request)
                .and_then(|()| fs::rename(&temporary, &file))
                .context("could not reach the running copy")?;
            return Ok(None);
        }
        let _ = fs::remove_file(&file);
        Ok(Some(Self {
            _lock: lock,
            request: file,
        }))
    }

    /// Calls `wake` whenever another copy was started.
    pub fn watch(&self, wake: impl Fn() + Send + 'static) {
        let request = self.request.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(CHECK_INTERVAL);
                let Ok(file) = File::open(&request) else {
                    continue;
                };
                let mut text = String::new();
                let _ = file.take(MAX_REQUEST).read_to_string(&mut text);
                if fs::remove_file(&request).is_ok() {
                    *REQUEST.lock().unwrap_or_else(PoisonError::into_inner) = Some(text);
                    wake();
                }
            }
        });
    }
}

/// What another copy has asked for since the last call.
pub fn take_request() -> Option<String> {
    REQUEST
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_second_copy_calls_the_first() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let first = Instance::acquire(dir.path(), "")?.unwrap();
        assert!(!first.request.exists());
        assert!(Instance::acquire(dir.path(), "--app\n620")?.is_none());
        assert_eq!(fs::read_to_string(&first.request)?, "--app\n620");
        drop(first);
        assert!(Instance::acquire(dir.path(), "")?.is_some());
        Ok(())
    }
}
