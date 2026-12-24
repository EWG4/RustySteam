//! Components that games bring along, such as Visual C++ and DirectX.
//!
//! Publishers describe their installers in `installscript.vdf` files. RustySteam lists them and
//! opens the ones the user picks; the system then asks for permission. Nothing is run by itself,
//! and changes to the registry that a script asks for are not made.

use crate::error::{LibraryError, Result};
use crate::launch::{relative, resolve};
use rustysteam_proto::kv;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use tracing::debug;

const MAX_SCRIPT: u64 = 1 << 20;
const DEPTH: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Installer {
    pub name: String,
    /// Relative to the game's folder.
    pub program: PathBuf,
}

/// The installers that the scripts in a game's folder mention and that exist.
pub fn installers(folder: &Path) -> Vec<Installer> {
    let mut found = BTreeSet::new();
    for script in scripts(folder) {
        let text = match fs::read(&script) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(_) => continue,
        };
        match kv::parse_text(&text) {
            Ok(document) => found.extend(
                parse(&document)
                    .into_iter()
                    .filter(|installer| resolve_program(folder, installer).is_ok()),
            ),
            Err(error) => debug!(script = %script.display(), %error, "not an install script"),
        }
    }
    found.into_iter().collect()
}

/// Files that can be install scripts: at the top, and below `_CommonRedist`.
fn scripts(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![(folder.to_owned(), 0)];
    while let Some((directory, depth)) = pending.pop() {
        for entry in fs::read_dir(&directory).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if depth < DEPTH && (depth > 0 || name == "_commonredist") {
                    pending.push((entry.path(), depth + 1));
                }
            } else if kind.is_file()
                && name.ends_with(".vdf")
                && entry.metadata().is_ok_and(|meta| meta.len() <= MAX_SCRIPT)
            {
                found.push(entry.path());
            }
        }
    }
    found
}

fn parse(document: &kv::Object) -> Vec<Installer> {
    let Some(processes) = document.path(&["InstallScript", "Run Process"]) else {
        return Vec::new();
    };
    let mut installers = Vec::new();
    for (name, entry) in processes.iter() {
        let Some(entry) = entry.as_object() else {
            continue;
        };
        for (key, value) in entry.iter() {
            if !key.to_lowercase().starts_with("process") {
                continue;
            }
            let program = value.as_str().unwrap_or_default();
            let inside = program
                .get(..12)
                .filter(|start| start.eq_ignore_ascii_case("%INSTALLDIR%"))
                .and_then(|_| relative(&program[12..]));
            if let Some(program) = inside {
                installers.push(Installer {
                    name: title(name, &program),
                    program,
                });
            }
        }
    }
    installers
}

/// `Visual C++ 2022 (x64)` instead of `VC_redist.x64.exe`.
fn title(name: &str, program: &Path) -> String {
    let path = program.to_string_lossy().to_lowercase().replace('\\', "/");
    let known = [
        ("vcredist", "Visual C++"),
        ("directx", "DirectX"),
        ("dotnet", ".NET"),
        ("physx", "PhysX"),
        ("openal", "OpenAL"),
        ("xna", "XNA"),
    ];
    let Some((folder, component)) = known.iter().find(|(part, _)| path.contains(part)) else {
        return name.to_owned();
    };
    let mut parts = path.split('/').skip_while(|part| !part.contains(folder));
    let version = parts.nth(1).filter(|version| !version.contains(".exe"));
    let mut title = (*component).to_owned();
    if let Some(version) = version {
        title = format!("{title} {version}");
    }
    if path.contains("x64") {
        title += " (x64)";
    } else if path.contains("x86") {
        title += " (x86)";
    }
    title
}

fn resolve_program(folder: &Path, installer: &Installer) -> std::io::Result<PathBuf> {
    resolve(folder, &installer.program.to_string_lossy())
}

/// Opens an installer, as if it had been double-clicked.
pub fn open_installer(folder: &Path, installer: &Installer) -> Result<()> {
    let program =
        resolve_program(folder, installer).map_err(LibraryError::io(&installer.program))?;
    open::that_detached(&program).map_err(LibraryError::io(program))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installers_are_found_in_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let redist = dir.path().join("_CommonRedist/vcredist/2022");
        fs::create_dir_all(&redist).unwrap();
        fs::write(redist.join("VC_redist.x64.exe"), b"").unwrap();
        fs::write(
            redist.join("installscript.vdf"),
            r#""InstallScript" { "Run Process" {
                "x64 2022" { "process 1" "%INSTALLDIR%\\_CommonRedist\\vcredist\\2022\\VC_redist.x64.exe" "command 1" "/quiet" }
                "missing" { "process 1" "%INSTALLDIR%\\gone.exe" }
                "outside" { "process 1" "%INSTALLDIR%\\..\\evil.exe" }
                "elsewhere" { "process 1" "C:\\Windows\\regedit.exe" }
            } }"#,
        )
        .unwrap();
        fs::write(dir.path().join("other.vdf"), "not a script {").unwrap();
        let found = installers(dir.path());
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].name, "Visual C++ 2022 (x64)");
        assert!(resolve_program(dir.path(), &found[0]).is_ok());
    }
}
