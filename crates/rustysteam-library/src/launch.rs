//! Starting games as child processes, and finding out which ones that works for.
//!
//! Nothing here emulates, patches or bypasses Steamworks, DRM or an anti-cheat service. Games
//! that need the official client are recognized, and the user is told.

use crate::error::{LibraryError, Result};
use rustysteam_proto::AppInfo;
use rustysteam_proto::kv::Object;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// One of the ways the publisher has configured for starting an app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchOption {
    /// Relative to the install folder.
    pub executable: String,
    #[serde(default)]
    pub arguments: String,
    #[serde(default)]
    pub working_dir: String,
    #[serde(default)]
    pub description: String,
}

/// The launch options of an app for an operating system (`windows`, `linux`, `macos`) and
/// architecture (`32`, `64`), the preferred one first.
pub fn launch_options(app: &AppInfo, os: &str, architecture: &str) -> Vec<LaunchOption> {
    let Some(entries) = app.data.path(&["config", "launch"]) else {
        return Vec::new();
    };
    let mut options: Vec<_> = entries
        .numbered()
        .filter_map(|(index, entry)| {
            let entry = entry.as_object()?;
            let rank = rank(entry, os, architecture)?;
            let text = |key| entry.text(key).unwrap_or_default().to_owned();
            let option = LaunchOption {
                executable: text("executable"),
                arguments: text("arguments"),
                working_dir: text("workingdir"),
                description: text("description"),
            };
            relative(&option.executable)?;
            Some((rank, index, option))
        })
        .collect();
    options.sort_by_key(|(rank, index, _)| (*rank, *index));
    options.into_iter().map(|(_, _, option)| option).collect()
}

/// `None` if the option is for another system or a private branch; lower is better.
fn rank(entry: &Object, os: &str, architecture: &str) -> Option<u32> {
    let config = |key| {
        let value = entry.object("config").and_then(|config| config.text(key));
        value.filter(|text| !text.is_empty())
    };
    if config("betakey").is_some()
        || config("oslist").is_some_and(|list| !list.split(',').any(|name| name.trim() == os))
        || config("osarch").is_some_and(|needed| needed != architecture)
    {
        return None;
    }
    Some(match entry.text("type").unwrap_or_default() {
        "" | "default" | "none" => 0,
        "option1" | "option2" | "option3" => 1,
        // Editors, servers, manuals, VR and so on.
        _ => 2,
    })
}

/// Whether the publisher has declared Valve Anti-Cheat for the app.
pub fn declares_vac(app: &AppInfo) -> bool {
    let category = app.data.path(&["common", "category"]);
    category.is_some_and(|category| category.text("category_8") == Some("1"))
}

/// What a game needs in order to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Compatibility {
    /// Nothing was found that needs the official client.
    Direct,
    /// Uses Steamworks or Steam's DRM. The file says so.
    Steam(PathBuf),
    /// Uses an anti-cheat service, so it must be started by the official client.
    AntiCheat(String),
}

const STEAMWORKS: &[&str] = &[
    "steam_api.dll",
    "steam_api64.dll",
    "libsteam_api.so",
    "libsteam_api.dylib",
];
/// Parts of file names and the service they belong to.
const ANTI_CHEAT: &[(&str, &str)] = &[
    ("easyanticheat", "Easy Anti-Cheat"),
    ("start_protected_game", "Easy Anti-Cheat"),
    ("battleye", "BattlEye"),
    ("beservice", "BattlEye"),
    ("beclient", "BattlEye"),
    ("punkbuster", "PunkBuster"),
    ("gameguard", "nProtect GameGuard"),
    ("xigncode", "XIGNCODE3"),
];
const SEARCH_DEPTH: usize = 8;

/// Looks through the files of a game. Links are not followed.
pub fn compatibility(folder: &Path, uses_vac: bool) -> io::Result<Compatibility> {
    if uses_vac {
        return Ok(Compatibility::AntiCheat("Valve Anti-Cheat".to_owned()));
    }
    let mut steam = None;
    let mut pending = vec![(PathBuf::new(), 0)];
    while let Some((relative, depth)) = pending.pop() {
        for entry in fs::read_dir(folder.join(&relative))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let path = relative.join(entry.file_name());
            if let Some((_, service)) = ANTI_CHEAT.iter().find(|(part, _)| name.contains(part)) {
                return Ok(Compatibility::AntiCheat((*service).to_owned()));
            }
            let kind = entry.file_type()?;
            if kind.is_dir() {
                if depth < SEARCH_DEPTH {
                    pending.push((path, depth + 1));
                }
            } else if steam.is_none()
                && (STEAMWORKS.contains(&name.as_str())
                    || (name.ends_with(".exe") && has_steam_wrapper(&entry.path())))
            {
                steam = Some(path);
            }
        }
    }
    Ok(steam.map_or(Compatibility::Direct, Compatibility::Steam))
}

/// Whether a Windows program carries the section that Steam's DRM wrapper adds.
fn has_steam_wrapper(path: &Path) -> bool {
    let read = || -> io::Result<bool> {
        let mut file = File::open(path)?;
        let mut dos = [0; 64];
        file.read_exact(&mut dos)?;
        let offset = u32::from_le_bytes([dos[60], dos[61], dos[62], dos[63]]);
        file.seek(SeekFrom::Start(offset.into()))?;
        let mut header = [0; 24];
        file.read_exact(&mut header)?;
        if !dos.starts_with(b"MZ") || !header.starts_with(b"PE\0\0") {
            return Ok(false);
        }
        let sections = u16::from_le_bytes([header[6], header[7]]);
        let optional = u16::from_le_bytes([header[20], header[21]]);
        file.seek(SeekFrom::Current(optional.into()))?;
        for _ in 0..sections {
            let mut section = [0; 40];
            file.read_exact(&mut section)?;
            if section.starts_with(b".bind\0") {
                return Ok(true);
            }
        }
        Ok(false)
    };
    read().unwrap_or(false)
}

/// Turns a path from a launch option into one below the install folder.
pub(crate) fn relative(text: &str) -> Option<PathBuf> {
    let mut path = PathBuf::new();
    for part in text
        .split(['/', '\\'])
        .filter(|part| !matches!(*part, "" | "."))
    {
        let mut parts = Path::new(part).components();
        match (parts.next(), parts.next()) {
            (Some(Component::Normal(name)), None) if !part.contains(':') => path.push(name),
            _ => return None,
        }
    }
    (path != PathBuf::new()).then_some(path)
}

/// Resolves `text` and checks that it stays in `root`, also through links.
pub(crate) fn resolve(root: &Path, text: &str) -> io::Result<PathBuf> {
    let outside = || {
        let message = "the program must be inside the game's folder";
        io::Error::new(io::ErrorKind::InvalidInput, message)
    };
    let path = root.join(relative(text).ok_or_else(outside)?);
    if !fs::canonicalize(&path)?.starts_with(fs::canonicalize(root)?) {
        return Err(outside());
    }
    Ok(path)
}

/// Splits a command line at spaces. Double quotes keep words together.
fn split_arguments(text: &str) -> Vec<String> {
    let mut arguments = Vec::new();
    let mut current = None::<String>;
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                current.get_or_insert_default();
            }
            c if c.is_whitespace() && !quoted => arguments.extend(current.take()),
            c => current.get_or_insert_default().push(c),
        }
    }
    arguments.extend(current);
    arguments
}

/// Whether the official client is running and signed in. `None` where that is not known.
pub fn steam_is_ready() -> Option<bool> {
    #[cfg(windows)]
    {
        let key = windows_registry::CURRENT_USER.open(r"Software\Valve\Steam\ActiveProcess");
        // Steam resets both when it is closed.
        let is_set = |name| {
            let value = key.as_ref().ok().and_then(|key| key.get_u32(name).ok());
            value.is_some_and(|value| value != 0)
        };
        Some(is_set("pid") && is_set("ActiveUser"))
    }
    #[cfg(not(windows))]
    None
}

/// Starts a game's own program. `extra` are the arguments the user has added.
///
/// With `uses_steamworks`, the game is told its app ID through the environment, like the
/// official client does. The unmodified Steamworks library then connects to the running client,
/// which decides whether the signed-in account may play. Nothing works without that client.
pub fn start(
    app_id: u32,
    root: &Path,
    option: &LaunchOption,
    extra: &str,
    uses_steamworks: bool,
) -> Result<Child> {
    let spawn = || {
        let program = resolve(root, &option.executable)?;
        let directory = if relative(&option.working_dir).is_some() {
            resolve(root, &option.working_dir)?
        } else {
            root.to_owned()
        };
        let mut command = Command::new(program);
        if uses_steamworks {
            command
                .env("SteamAppId", app_id.to_string())
                .env("SteamGameId", app_id.to_string());
        }
        command
            .args(split_arguments(&option.arguments))
            .args(split_arguments(extra))
            .current_dir(directory)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    };
    spawn().map_err(|source| LibraryError::Launch { app_id, source })
}

/// Starts a program that the user has added to the library.
pub fn start_program(id: u32, program: &Path, arguments: &str) -> Result<Child> {
    let mut command = Command::new(program);
    if let Some(folder) = program.parent() {
        command.current_dir(folder);
    }
    command
        .args(split_arguments(arguments))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|source| LibraryError::Launch { app_id: id, source })
}

/// Asks the official client to start an app.
pub fn start_in_steam(app_id: u32) -> Result<()> {
    open::that_detached(format!("steam://rungameid/{app_id}"))
        .map_err(|source| LibraryError::Launch { app_id, source })
}

/// Opens the official client.
pub fn open_steam() -> Result<()> {
    open::that_detached("steam://open/main")
        .map_err(|source| LibraryError::Launch { app_id: 0, source })
}

/// Opens one of Steam's web pages in the user's browser. Other addresses are refused.
pub fn open_steam_page(url: &str) -> Result<()> {
    let allowed = is_steam_page(url);
    let result = if allowed {
        open::that_detached(url)
    } else {
        Err(io::ErrorKind::InvalidInput.into())
    };
    result.map_err(LibraryError::Browser)
}

/// Shows one of Steam's web pages in the official client.
pub fn open_page_in_steam(url: &str) -> Result<()> {
    let result = if is_steam_page(url) {
        open::that_detached(format!("steam://openurl/{url}"))
    } else {
        Err(io::ErrorKind::InvalidInput.into())
    };
    result.map_err(LibraryError::Browser)
}

fn is_steam_page(url: &str) -> bool {
    [
        "https://store.steampowered.com/",
        "https://checkout.steampowered.com/",
        "https://help.steampowered.com/",
        "https://steamcommunity.com/",
    ]
    .iter()
    .any(|site| url.starts_with(site))
        && !url.contains(|c: char| c.is_whitespace() || c.is_control() || c == '"')
}

/// Shows a folder in the system's file manager.
pub fn open_folder(path: &Path) -> Result<()> {
    if !path.is_dir() {
        return Err(LibraryError::io(path)(io::ErrorKind::NotFound.into()));
    }
    open::that_detached(path).map_err(LibraryError::io(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn option(executable: &str) -> LaunchOption {
        LaunchOption {
            executable: executable.into(),
            arguments: String::new(),
            working_dir: String::new(),
            description: String::new(),
        }
    }

    #[test]
    fn launch_options_fit_the_system() {
        let text = br#""appinfo" {
            "common" { "category" { "category_8" "1" } }
            "config" { "launch" {
                "0" { "executable" "server.exe" "type" "server" "config" { "oslist" "windows" } }
                "1" { "executable" "game.sh" "config" { "oslist" "linux" } }
                "2" { "executable" "bin\\game.exe" "arguments" "-x" "workingdir" "bin" "type" "default"
                      "config" { "oslist" "windows" "osarch" "64" } }
                "3" { "executable" "beta.exe" "config" { "betakey" "test" } }
                "4" { "executable" "..\\evil.exe" }
                "5" { "executable" "link2ea://launchgame/1" }
            } } }"#;
        let app = AppInfo::from_buffer(1, 0, text).unwrap();
        let names = |os, architecture| -> Vec<_> {
            let options = launch_options(&app, os, architecture).into_iter();
            options.map(|option| option.executable).collect()
        };
        assert_eq!(names("windows", "64"), [r"bin\game.exe", "server.exe"]);
        assert_eq!(names("windows", "32"), ["server.exe"]);
        assert_eq!(names("linux", "64"), ["game.sh"]);
        assert!(declares_vac(&app));
    }

    #[test]
    fn needs_are_recognized_from_files() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::create_dir_all(root.join("bin/x64"))?;
        fs::write(root.join("game.exe"), b"MZ")?;
        assert_eq!(compatibility(root, false)?, Compatibility::Direct);
        assert!(matches!(
            compatibility(root, true)?,
            Compatibility::AntiCheat(_)
        ));

        let mut wrapped = vec![0; 64];
        wrapped[..2].copy_from_slice(b"MZ");
        wrapped[60] = 64;
        wrapped.extend(b"PE\0\0\x64\x86\x01\0");
        wrapped.resize(64 + 24, 0);
        wrapped.extend(b".bind\0\0\0");
        wrapped.resize(64 + 24 + 40, 0);
        fs::write(root.join("game.exe"), wrapped)?;
        assert_eq!(
            compatibility(root, false)?,
            Compatibility::Steam("game.exe".into())
        );

        fs::write(root.join("game.exe"), b"MZ")?;
        fs::write(root.join("bin/x64/Steam_API64.dll"), b"")?;
        assert!(matches!(
            compatibility(root, false)?,
            Compatibility::Steam(_)
        ));
        fs::create_dir(root.join("EasyAntiCheat"))?;
        assert_eq!(
            compatibility(root, false)?,
            Compatibility::AntiCheat("Easy Anti-Cheat".into())
        );
        Ok(())
    }

    #[test]
    fn programs_must_stay_inside_the_game() {
        let dir = tempfile::tempdir().unwrap();
        for path in [
            "../evil.exe",
            r"a\..\..\evil.exe",
            r"C:\evil.exe",
            "",
            "missing.exe",
        ] {
            assert!(
                start(1, dir.path(), &option(path), "", false).is_err(),
                "{path}"
            );
        }
        assert_eq!(
            relative(r".\bin/game.exe"),
            Some(Path::new("bin").join("game.exe"))
        );
    }

    #[test]
    fn programs_are_started_with_their_arguments() {
        let words = split_arguments(r#" -a "b c"  --name="x y" "" "#);
        assert_eq!(words, ["-a", "b c", "--name=x y", ""]);

        let dir = tempfile::tempdir().unwrap();
        let (source, name) = if cfg!(windows) {
            (r"C:\Windows\System32\cmd.exe", "game.exe")
        } else {
            ("/bin/sh", "game")
        };
        fs::copy(source, dir.path().join(name)).unwrap();
        let arguments = if cfg!(windows) { "/c exit" } else { "-c" };
        let extra = if cfg!(windows) { "7" } else { r#""exit 7""# };
        let option = LaunchOption {
            arguments: arguments.into(),
            ..option(name)
        };
        let run = |option: &LaunchOption, extra: &str, uses_steamworks| {
            let child = start(41, dir.path(), option, extra, uses_steamworks);
            child.unwrap().wait().unwrap().code()
        };
        assert_eq!(run(&option, extra, false), Some(7));

        // Only games with Steamworks are told their app ID.
        let extra = if cfg!(windows) {
            "%SteamAppId%"
        } else {
            r#""exit $SteamAppId""#
        };
        assert_eq!(run(&option, extra, true), Some(41));
        assert_ne!(run(&option, extra, false), Some(41));
    }

    #[test]
    fn only_steam_pages_are_opened() {
        assert!(is_steam_page("https://store.steampowered.com/app/620/"));
        for url in [
            "https://store.steampowered.com.evil.example/",
            "http://store.steampowered.com/",
            "file:///C:/Windows",
            "https://steamcommunity.com/ --flag",
        ] {
            assert!(!is_steam_page(url), "{url}");
        }
    }
}
