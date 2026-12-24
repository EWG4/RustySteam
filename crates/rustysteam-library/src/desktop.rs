//! What connects this program with the desktop: starting with the system, and shortcuts to games.
//! Only on Windows.

use crate::error::{LibraryError, Result};
use std::io;
use std::path::Path;

pub const SUPPORTED: bool = cfg!(windows);

#[cfg(windows)]
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const NAME: &str = "RustySteam";

/// Starts `program` with `arguments` whenever the user signs in to the computer, or no longer.
pub fn set_autostart(program: &Path, arguments: &str, on: bool) -> Result<()> {
    #[cfg(windows)]
    {
        let set = || {
            let key = windows_registry::CURRENT_USER.create(RUN)?;
            if on {
                key.set_string(NAME, format!("\"{}\" {arguments}", program.display()))
            } else if key.get_string(NAME).is_ok() {
                key.remove_value(NAME)
            } else {
                Ok(())
            }
        };
        set().map_err(|error| LibraryError::Desktop(io::Error::other(error)))
    }
    #[cfg(not(windows))]
    {
        let _ = (program, arguments, on);
        Err(LibraryError::Desktop(io::ErrorKind::Unsupported.into()))
    }
}

/// A name that is allowed for a file.
fn file_name(name: &str) -> String {
    let allowed = |c: &char| !c.is_control() && !r#"<>:"/\|?*"#.contains(*c);
    let name: String = name.chars().filter(allowed).take(100).collect();
    let name = name.trim().trim_end_matches('.').to_owned();
    if name.is_empty() {
        "Game".to_owned()
    } else {
        name
    }
}

/// Puts a shortcut on the desktop. `icon` is a program or picture to take the icon from.
pub fn create_shortcut(
    name: &str,
    program: &Path,
    arguments: &str,
    icon: Option<&Path>,
) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        /// Without a console window.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // Everything variable is passed in the environment, so nothing in it is run as code.
        const SCRIPT: &str = "$ErrorActionPreference = 'Stop'; \
            $folder = [Environment]::GetFolderPath('Desktop'); \
            $shell = New-Object -ComObject WScript.Shell; \
            $link = $shell.CreateShortcut((Join-Path $folder ($env:RS_NAME + '.lnk'))); \
            $link.TargetPath = $env:RS_PROGRAM; \
            $link.Arguments = $env:RS_ARGUMENTS; \
            $link.IconLocation = $env:RS_ICON; \
            $link.Save()";
        let status = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
            .env("RS_NAME", file_name(name))
            .env("RS_PROGRAM", program)
            .env("RS_ARGUMENTS", arguments)
            .env("RS_ICON", icon.unwrap_or(program))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        match status {
            Ok(status) if status.success() => Ok(()),
            Ok(_) => Err(LibraryError::Desktop(io::Error::other(
                "Windows did not create it",
            ))),
            Err(error) => Err(LibraryError::Desktop(error)),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (file_name(name), program, arguments, icon);
        Err(LibraryError::Desktop(io::ErrorKind::Unsupported.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_games_become_names_of_files() {
        assert_eq!(
            file_name("Half-Life 2: Episode One"),
            "Half-Life 2 Episode One"
        );
        assert_eq!(file_name(r"..\..\x"), "....x");
        assert_eq!(file_name("???"), "Game");
    }
}
