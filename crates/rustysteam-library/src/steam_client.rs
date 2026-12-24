//! Closing and starting the official client, which only notices new games when it starts.

use crate::error::{LibraryError, Result};
use rustysteam_proto::kv;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};
use tracing::info;

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(90);
const CHECK_INTERVAL: Duration = Duration::from_millis(500);

/// Whether the official client is running. `None` where that is not known.
pub fn is_running() -> Option<bool> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let system = std::env::var_os("SystemRoot")?;
        let output = Command::new(Path::new(&system).join(r"System32\tasklist.exe"))
            .args(["/FI", "IMAGENAME eq steam.exe", "/FO", "CSV", "/NH"])
            .stdin(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()
            .filter(|output| output.status.success())?;
        let list = String::from_utf8_lossy(&output.stdout).to_lowercase();
        Some(list.contains("\"steam.exe\""))
    }
    #[cfg(not(windows))]
    None
}

/// Whether the official client is running a game right now.
pub fn is_playing() -> bool {
    #[cfg(windows)]
    {
        windows_registry::CURRENT_USER
            .open(r"Software\Valve\Steam")
            .and_then(|key| key.get_u32("RunningAppID"))
            .is_ok_and(|app| app != 0)
    }
    #[cfg(not(windows))]
    false
}

/// Whether the client signs in by itself after a restart. Otherwise it must not be restarted.
pub fn stays_signed_in(steam_root: &Path) -> bool {
    #[cfg(windows)]
    {
        let account = windows_registry::CURRENT_USER
            .open(r"Software\Valve\Steam")
            .and_then(|key| key.get_string("AutoLoginUser"));
        let users = std::fs::read(steam_root.join("config").join("loginusers.vdf"));
        match (account, users) {
            (Ok(account), Ok(users)) => is_remembered(&String::from_utf8_lossy(&users), &account),
            _ => false,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = steam_root;
        false
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn is_remembered(users: &str, account: &str) -> bool {
    let Ok(document) = kv::parse_text(users) else {
        return false;
    };
    let mut users = document
        .object("users")
        .into_iter()
        .flat_map(|users| users.iter())
        .filter_map(|(_, user)| user.as_object());
    !account.is_empty()
        && users.any(|user| {
            user.text("AccountName")
                .is_some_and(|name| name.eq_ignore_ascii_case(account))
                && user.text("RememberPassword") == Some("1")
        })
}

fn run(steam_root: &Path, argument: &str) -> io::Result<()> {
    let program = steam_root.join("steam.exe");
    Command::new(program)
        .arg(argument)
        .current_dir(steam_root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

/// Asks the client to close, the way its own menu does, and waits for that. It is never killed.
pub fn shut_down(steam_root: &Path) -> Result<()> {
    info!("closing the official client");
    run(steam_root, "-shutdown").map_err(LibraryError::io(steam_root))?;
    let started = Instant::now();
    while is_running() != Some(false) {
        if started.elapsed() > SHUTDOWN_TIMEOUT {
            return Err(LibraryError::SteamStillRunning);
        }
        sleep(CHECK_INTERVAL);
    }
    Ok(())
}

/// Starts the client in the notification area.
pub fn start(steam_root: &Path) -> Result<()> {
    info!("starting the official client");
    run(steam_root, "-silent").map_err(LibraryError::io(steam_root))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_remembered_account_stays_signed_in() {
        let users = r#""users" {
            "1" { "AccountName" "first" "RememberPassword" "1" }
            "2" { "AccountName" "second" "RememberPassword" "0" } }"#;
        assert!(is_remembered(users, "First"));
        assert!(!is_remembered(users, "second"));
        assert!(!is_remembered(users, "third"));
        assert!(!is_remembered(users, ""));
        assert!(!is_remembered("{", "first"));
    }
}
