//! Finding Steam and what is installed.

use crate::error::{LibraryError, Result};
use crate::manifest::AppManifest;
use rustysteam_proto::kv;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use tracing::{debug, warn};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryFolder {
    pub path: PathBuf,
    pub label: String,
}

impl LibraryFolder {
    fn steamapps(&self) -> PathBuf {
        self.path.join("steamapps")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledApp {
    pub manifest: AppManifest,
    pub install_path: PathBuf,
}

/// A snapshot of everything installed locally.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Library {
    pub folders: Vec<LibraryFolder>,
    /// Sorted by name, each app once.
    pub apps: Vec<InstalledApp>,
}

impl Library {
    /// Reads all library folders below a Steam installation.
    ///
    /// Folders on disconnected drives and unreadable manifests are logged and skipped.
    pub fn scan(steam_root: &Path) -> Result<Self> {
        Ok(Self::scan_folders(library_folders(steam_root)?))
    }

    /// Like [`Self::scan`], for library folders that are known already.
    pub fn scan_folders(folders: Vec<LibraryFolder>) -> Self {
        let mut apps = Vec::new();
        for folder in &folders {
            let steamapps = folder.steamapps();
            let entries = match fs::read_dir(&steamapps) {
                Ok(entries) => entries,
                Err(error) => {
                    warn!(path = %steamapps.display(), %error, "skipping library folder");
                    continue;
                }
            };
            for entry in entries.flatten() {
                if !is_manifest_name(&entry.file_name().to_string_lossy()) {
                    continue;
                }
                let path = entry.path();
                match read_text(&path).and_then(|text| AppManifest::parse(&text)) {
                    Ok(manifest) => apps.push(InstalledApp {
                        install_path: steamapps.join("common").join(&manifest.install_dir),
                        manifest,
                    }),
                    Err(error) => warn!(path = %path.display(), %error, "skipping manifest"),
                }
            }
        }
        // Moving or removing an app can leave a stale manifest in another folder.
        apps.sort_by_key(|app: &InstalledApp| (app.manifest.app_id, !app.manifest.is_installed()));
        apps.dedup_by_key(|app| app.manifest.app_id);
        apps.sort_by_cached_key(|app| app.manifest.name.to_lowercase());
        debug!(
            folders = folders.len(),
            apps = apps.len(),
            "scanned library"
        );
        Self { folders, apps }
    }

    pub fn app(&self, app_id: u32) -> Option<&InstalledApp> {
        self.apps.iter().find(|app| app.manifest.app_id == app_id)
    }
}

fn is_manifest_name(name: &str) -> bool {
    name.strip_prefix("appmanifest_")
        .and_then(|rest| rest.strip_suffix(".acf"))
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

/// Manifests occasionally contain names in a legacy encoding, hence the lossy conversion.
fn read_text(path: &Path) -> Result<String> {
    let bytes = fs::read(path).map_err(LibraryError::io(path))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The library folders listed in `libraryfolders.vdf`. The installation itself always counts.
pub fn library_folders(steam_root: &Path) -> Result<Vec<LibraryFolder>> {
    let path = steam_root.join("steamapps").join("libraryfolders.vdf");
    let mut folders = match fs::exists(&path) {
        Ok(true) => parse_library_folders(&read_text(&path)?)
            .map_err(|source| LibraryError::Parse { path, source })?,
        _ => Vec::new(),
    };
    if !folders
        .iter()
        .any(|folder| same_path(&folder.path, steam_root))
    {
        folders.insert(
            0,
            LibraryFolder {
                path: steam_root.to_owned(),
                label: String::new(),
            },
        );
    }
    let mut seen = HashSet::new();
    folders.retain(|folder| seen.insert(normalized(&folder.path)));
    Ok(folders)
}

/// Parses `libraryfolders.vdf`, both the current layout and the one used before 2021, where
/// each folder was a plain string.
pub fn parse_library_folders(text: &str) -> rustysteam_proto::Result<Vec<LibraryFolder>> {
    let document = kv::parse_text(text)?;
    let root = document
        .object("libraryfolders")
        .ok_or_else(|| rustysteam_proto::ProtoError::MissingData("libraryfolders".into()))?;
    Ok(root
        .numbered()
        .filter_map(|(_, value)| match value {
            kv::Value::Text(path) => Some(LibraryFolder {
                path: path.into(),
                label: String::new(),
            }),
            kv::Value::Object(folder) => Some(LibraryFolder {
                path: folder.text("path")?.into(),
                label: folder.text("label").unwrap_or_default().to_owned(),
            }),
        })
        .collect())
}

/// Comparison key: Windows paths differ in case and separators between Steam's own files.
fn normalized(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    } else {
        text.trim_end_matches('/').to_owned()
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    normalized(a) == normalized(b)
}

/// Locates the Steam installation of the current user.
pub fn find_steam_root() -> Result<PathBuf> {
    candidates()
        .into_iter()
        .find(|path| path.join("steamapps").is_dir())
        .ok_or(LibraryError::SteamNotFound)
}

#[cfg(windows)]
fn candidates() -> Vec<PathBuf> {
    let from_registry = windows_registry::CURRENT_USER
        .open(r"Software\Valve\Steam")
        .and_then(|key| key.get_string("SteamPath"))
        .ok()
        // Stored with forward slashes.
        .map(|path| PathBuf::from(path.replace('/', "\\")));
    let from_environment = ["ProgramFiles(x86)", "ProgramFiles"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(|dir| PathBuf::from(dir).join("Steam"));
    from_registry.into_iter().chain(from_environment).collect()
}

#[cfg(not(windows))]
fn candidates() -> Vec<PathBuf> {
    let Some(dirs) = directories::BaseDirs::new() else {
        return Vec::new();
    };
    let relative: &[&str] = if cfg!(target_os = "macos") {
        &["Library/Application Support/Steam"]
    } else {
        &[
            ".steam/steam",
            ".local/share/Steam",
            ".var/app/com.valvesoftware.Steam/.local/share/Steam",
            "snap/steam/common/.local/share/Steam",
        ]
    };
    relative
        .iter()
        .map(|path| dirs.home_dir().join(path))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_current_and_legacy_layouts() -> rustysteam_proto::Result<()> {
        let current = parse_library_folders(
            r#""libraryfolders" {
                "0" { "path" "C:\\Program Files (x86)\\Steam" "label" "" "apps" { "228980" "1" } }
                "1" { "path" "D:\\SteamLibrary" "label" "Fast" }
            }"#,
        )?;
        assert_eq!(current.len(), 2);
        assert_eq!(current[0].path, Path::new(r"C:\Program Files (x86)\Steam"));
        assert_eq!(current[1].label, "Fast");

        let legacy = parse_library_folders(
            r#""LibraryFolders" { "TimeNextStatsReport" "1" "ContentStatsID" "2" "1" "D:\\Games" }"#,
        )?;
        assert_eq!(legacy.len(), 1);
        assert_eq!(legacy[0].path, Path::new(r"D:\Games"));
        Ok(())
    }

    #[test]
    fn scans_a_library_and_skips_what_is_broken() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Steam");
        let second = dir.path().join("Second");
        fs::create_dir_all(root.join("steamapps")).unwrap();
        fs::create_dir_all(second.join("steamapps")).unwrap();
        let escape = |path: &Path| path.to_string_lossy().replace('\\', "\\\\");
        fs::write(
            root.join("steamapps/libraryfolders.vdf"),
            format!(
                r#""libraryfolders" {{ "0" {{ "path" "{}" }} "1" {{ "path" "{}" }} "2" {{ "path" "{}" }} }}"#,
                escape(&root),
                escape(&second),
                escape(&dir.path().join("unplugged")),
            ),
        )
        .unwrap();
        let manifest = |id: u32, name: &str| {
            format!(
                r#""AppState" {{ "appid" "{id}" "name" "{name}" "installdir" "{name}" "StateFlags" "4" }}"#
            )
        };
        fs::write(
            root.join("steamapps/appmanifest_20.acf"),
            manifest(20, "zeta"),
        )
        .unwrap();
        fs::write(
            second.join("steamapps/appmanifest_10.acf"),
            manifest(10, "Alpha"),
        )
        .unwrap();
        fs::write(
            root.join("steamapps/appmanifest_10.acf"),
            manifest(10, "Alpha").replace(r#""StateFlags" "4""#, r#""StateFlags" "2""#),
        )
        .unwrap();
        fs::write(second.join("steamapps/appmanifest_11.acf"), "{ broken").unwrap();
        fs::write(second.join("steamapps/appmanifest_12.acf.tmp"), "").unwrap();

        let library = Library::scan(&root)?;
        assert_eq!(library.folders.len(), 3);
        let names: Vec<_> = library
            .apps
            .iter()
            .map(|app| app.manifest.name.as_str())
            .collect();
        assert_eq!(names, ["Alpha", "zeta"]);
        assert_eq!(
            library.app(10).unwrap().install_path,
            second.join("steamapps").join("common").join("Alpha")
        );
        Ok(())
    }

    #[test]
    fn works_without_a_folder_list() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("steamapps")).unwrap();
        let library = Library::scan(dir.path())?;
        assert_eq!(library.folders.len(), 1);
        assert!(library.apps.is_empty());
        Ok(())
    }
}
