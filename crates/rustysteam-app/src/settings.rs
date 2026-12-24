//! User preferences, stored as JSON. Never contains credentials.

use anyhow::{Context, Result};
use directories::ProjectDirs;
use rustysteam_friends::PersonaState;
use rustysteam_library::{find_steam_root, library_folders};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use tracing::warn;

const MAX_HISTORY: usize = 50;

/// Games that belong together.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collection {
    pub name: String,
    pub apps: BTreeSet<u32>,
}

/// A download that was completed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub app_id: u32,
    pub name: String,
    pub size: u64,
    /// Unix time.
    pub finished_at: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Folders that hold a RustySteam library.
    pub library_folders: Vec<PathBuf>,
    /// The library that is suggested for new games.
    pub default_library: Option<PathBuf>,
    /// Also list games that the official client has installed.
    pub detect_steam: bool,
    /// Restart the official client when games were installed or removed in its library.
    pub restart_steam: bool,
    /// Parallel chunk transfers.
    pub concurrency: usize,
    /// Bytes per second, 0 for no limit.
    pub bandwidth: u64,
    /// Content language, by Steam's name for it.
    pub language: String,
    persona: u32,
    /// Programs to start instead of the publisher's choice, relative to the game's folder.
    pub programs: BTreeMap<u32, String>,
    /// Arguments the user has added.
    pub launch_options: BTreeMap<u32, String>,
    pub favorites: BTreeSet<u32>,
    pub collections: Vec<Collection>,
    /// Betas that are used instead of the public version.
    pub branches: BTreeMap<u32, String>,
    /// DLC that is not to be installed, by game.
    pub without_dlc: BTreeMap<u32, BTreeSet<u32>>,
    /// Fetch installers of shared components together with games.
    pub with_components: bool,
    pub history: Vec<HistoryEntry>,
    /// Keep downloads and chat running after the window has been closed.
    pub run_in_background: bool,
    pub animations: bool,
    /// Size of the interface, 1 being normal.
    pub scale: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            library_folders: default_library_folders(),
            default_library: None,
            detect_steam: false,
            restart_steam: true,
            concurrency: 8,
            bandwidth: 0,
            language: "english".to_owned(),
            persona: PersonaState::Online.code(),
            programs: BTreeMap::new(),
            launch_options: BTreeMap::new(),
            favorites: BTreeSet::new(),
            collections: Vec::new(),
            branches: BTreeMap::new(),
            without_dlc: BTreeMap::new(),
            with_components: true,
            history: Vec::new(),
            run_in_background: true,
            animations: true,
            scale: 1.0,
        }
    }
}

impl Settings {
    pub fn persona(&self) -> PersonaState {
        PersonaState::from_code(self.persona)
    }

    pub fn set_persona(&mut self, state: PersonaState) {
        self.persona = state.code();
    }

    /// Adds to the history, newest first.
    pub fn remember_download(&mut self, entry: HistoryEntry) {
        self.history.insert(0, entry);
        self.history.truncate(MAX_HISTORY);
    }

    /// Falls back to the defaults when there is no usable file.
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = fs::read(path) else {
            return Self::default();
        };
        let mut settings: Self = serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            warn!(%error, "ignoring unreadable settings");
            Self::default()
        });
        if settings.library_folders.is_empty() {
            settings.library_folders = default_library_folders();
        }
        settings.scale = settings.scale.clamp(0.75, 2.0);
        settings
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).context("could not create the settings folder")?;
        }
        let temporary = path.with_extension("json.tmp");
        fs::write(&temporary, serde_json::to_vec_pretty(self)?)
            .and_then(|()| fs::rename(&temporary, path))
            .context("could not write the settings")
    }
}

fn project_dirs() -> Option<ProjectDirs> {
    ProjectDirs::from("", "", "rustysteam")
}

/// Local data that is not a preference.
pub fn data_dir() -> PathBuf {
    project_dirs().map_or_else(
        || PathBuf::from("rustysteam-data"),
        |dirs| dirs.data_local_dir().to_owned(),
    )
}

/// Where Steam installs games, or a folder of our own without Steam.
fn default_library_folders() -> Vec<PathBuf> {
    let folders = find_steam_root().and_then(|root| library_folders(&root));
    let mut folders: Vec<_> = folders
        .unwrap_or_default()
        .into_iter()
        .map(|folder| folder.path)
        .filter(|path| path.join("steamapps").is_dir())
        .collect();
    if folders.is_empty() {
        folders.push(data_dir());
    }
    folders
}

pub fn settings_path() -> PathBuf {
    project_dirs().map_or_else(
        || PathBuf::from("rustysteam-settings.json"),
        |dirs| dirs.config_dir().join("settings.json"),
    )
}

pub fn cache_dir() -> PathBuf {
    project_dirs().map_or_else(
        || std::env::temp_dir().join("rustysteam"),
        |dirs| dirs.cache_dir().to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_tolerate_damage() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("nested").join("settings.json");
        assert_eq!(Settings::load(&path), Settings::default());

        let mut settings = Settings {
            concurrency: 3,
            library_folders: vec!["games".into()],
            ..Settings::default()
        };
        settings.set_persona(PersonaState::Invisible);
        settings.save(&path)?;
        assert_eq!(Settings::load(&path), settings);

        fs::write(&path, r#"{"concurrency": 5, "unknown": 1, "scale": 90}"#)?;
        let loaded = Settings::load(&path);
        assert_eq!((loaded.concurrency, loaded.scale), (5, 2.0));
        assert_eq!(loaded.library_folders, Settings::default().library_folders);
        fs::write(&path, "{")?;
        assert_eq!(Settings::load(&path), Settings::default());
        Ok(())
    }

    #[test]
    fn history_is_bounded() {
        let mut settings = Settings::default();
        for app_id in 0..60 {
            settings.remember_download(HistoryEntry {
                app_id,
                name: String::new(),
                size: 0,
                finished_at: 0,
            });
        }
        assert_eq!(
            (settings.history.len(), settings.history[0].app_id),
            (MAX_HISTORY, 59)
        );
    }
}
