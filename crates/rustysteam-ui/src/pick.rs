//! Choosing files and folders with the dialogs of the system.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// Whether there are such dialogs. Elsewhere paths have to be typed.
pub const SUPPORTED: bool = cfg!(any(windows, target_os = "macos"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// A program to add to the library.
    Program,
    /// A folder for games.
    Library,
}

/// A dialog that is open.
pub struct Picking {
    purpose: Purpose,
    answer: Receiver<Option<PathBuf>>,
}

#[cfg(any(windows, target_os = "macos"))]
fn ask(purpose: Purpose) -> Option<PathBuf> {
    let dialog = rfd::FileDialog::new();
    match purpose {
        Purpose::Program => {
            let dialog = dialog.set_title("Choose a game or program");
            let dialog = if cfg!(windows) {
                dialog.add_filter("Programs", &["exe", "bat", "cmd"])
            } else {
                dialog
            };
            dialog.pick_file()
        }
        Purpose::Library => dialog.set_title("Choose a folder for games").pick_folder(),
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn ask(_: Purpose) -> Option<PathBuf> {
    None
}

impl Picking {
    pub fn start(purpose: Purpose, wake: impl FnOnce() + Send + 'static) -> Self {
        let (sender, answer) = mpsc::channel();
        let run = move || {
            // Nobody waits any more if the window is gone.
            let _ = sender.send(ask(purpose));
            wake();
        };
        if cfg!(target_os = "macos") {
            // Dialogs only work on the main thread there.
            run();
        } else {
            std::thread::spawn(run);
        }
        Self { purpose, answer }
    }

    /// `None` while the dialog is open, then what was chosen, if anything.
    pub fn poll(&self) -> Option<(Purpose, Option<PathBuf>)> {
        match self.answer.try_recv() {
            Ok(path) => Some((self.purpose, path)),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some((self.purpose, None)),
        }
    }
}
