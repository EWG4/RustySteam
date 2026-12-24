//! Names and types of owned apps.
//!
//! Product info is fetched once and cached as JSON, one file per account. The cache holds no
//! secrets, only what the store page of each app shows as well.

use crate::error::{LibraryError, Result};
use crate::launch::{LaunchOption, declares_vac, launch_options};
use rustysteam_proto::kv::Object;
use rustysteam_proto::{AppInfo, CmSession, Entitlements};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use tracing::{debug, warn};

const FORMAT_VERSION: u32 = 5;
/// Product info can be large, so it is reduced to [`AppMetadata`] in portions of this size.
const BATCH: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppKind {
    Game,
    Application,
    Tool,
    Demo,
    Dlc,
    Music,
    Other,
}

impl AppKind {
    fn parse(text: &str) -> Self {
        match text.to_ascii_lowercase().as_str() {
            "game" => AppKind::Game,
            "application" => AppKind::Application,
            "tool" => AppKind::Tool,
            "demo" | "beta" => AppKind::Demo,
            "dlc" => AppKind::Dlc,
            "music" => AppKind::Music,
            _ => AppKind::Other,
        }
    }

    /// Whether the app belongs in a list of things to start.
    pub fn is_launchable(self) -> bool {
        matches!(
            self,
            AppKind::Game | AppKind::Application | AppKind::Tool | AppKind::Demo
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppMetadata {
    pub id: u32,
    pub name: String,
    pub kind: AppKind,
    /// `windows`, `macos`, `linux`; empty when the publisher did not say.
    pub platforms: Vec<String>,
    pub change_number: u32,
    /// Address of the upright cover below the app's artwork folder, for apps that have it in
    /// a place of its own.
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub hero: Option<String>,
    #[serde(default)]
    pub logo: Option<String>,
    /// How to start the app on this system.
    #[serde(default)]
    pub launch: Vec<LaunchOption>,
    #[serde(default)]
    pub uses_vac: bool,
    /// Current build of the public branch.
    #[serde(default)]
    pub build_id: Option<u32>,
    /// Other builds that can be chosen.
    #[serde(default)]
    pub branches: Vec<Branch>,
    /// DLC with files of its own.
    #[serde(default)]
    pub dlc: Vec<u32>,
}

/// A version of an app next to the public one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Branch {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub build_id: u32,
    /// Only for people who know the password.
    #[serde(default)]
    pub locked: bool,
}

impl AppMetadata {
    pub fn from_app_info(info: &AppInfo) -> Self {
        let common = info.data.object("common");
        let text = |key| common.and_then(|common| common.text(key));
        let artwork = |kind| {
            common
                .and_then(|common| common.path(&["library_assets_full", kind, "image"]))
                .and_then(|image| image.text("english"))
                .map(str::to_owned)
        };
        Self {
            id: info.id,
            name: text("name").map_or_else(|| format!("App {}", info.id), str::to_owned),
            kind: text("type").map_or(AppKind::Other, AppKind::parse),
            platforms: text("oslist")
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|platform| !platform.is_empty())
                .map(str::to_owned)
                .collect(),
            change_number: info.change_number,
            cover: artwork("library_capsule"),
            hero: artwork("library_hero"),
            logo: artwork("library_logo"),
            launch: launch_options(info, std::env::consts::OS, architecture()),
            uses_vac: declares_vac(info),
            build_id: build_of(info, PUBLIC),
            branches: branches(info),
            dlc: dlc(info),
        }
    }
}

/// The architecture this program was built for, in Steam's words.
pub fn architecture() -> &'static str {
    if cfg!(target_pointer_width = "64") {
        "64"
    } else {
        "32"
    }
}

const PUBLIC: &str = "public";

/// The current build of a branch.
pub fn build_of(info: &AppInfo, branch: &str) -> Option<u32> {
    info.data
        .path(&["depots", "branches", branch])?
        .parsed("buildid")
}

fn branches(info: &AppInfo) -> Vec<Branch> {
    let Some(branches) = info.data.path(&["depots", "branches"]) else {
        return Vec::new();
    };
    let branches = branches.iter().filter_map(|(name, value)| {
        let entry = value.as_object()?;
        Some(Branch {
            name: name.to_owned(),
            description: entry.text("description").unwrap_or_default().to_owned(),
            build_id: entry.parsed("buildid")?,
            locked: entry.text("pwdrequired") == Some("1"),
        })
    });
    branches.filter(|branch| branch.name != PUBLIC).collect()
}

fn dlc(info: &AppInfo) -> Vec<u32> {
    let depots = info.data.object("depots").into_iter();
    let depots = depots.flat_map(Object::numbered);
    let dlc = depots.filter_map(|(_, depot)| depot.as_object()?.parsed("dlcappid"));
    let dlc: BTreeSet<u32> = dlc.collect();
    dlc.into_iter().collect()
}

#[derive(Debug, Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    apps: BTreeMap<u32, AppMetadata>,
}

/// Metadata of all apps an account owns.
#[derive(Debug)]
pub struct MetadataCache {
    path: PathBuf,
    apps: BTreeMap<u32, AppMetadata>,
}

impl MetadataCache {
    /// Opens the cache of an account. A missing, damaged or outdated file counts as empty.
    pub fn open(cache_dir: &Path, steam_id: u64) -> Self {
        let path = cache_dir.join(format!("apps-{steam_id}.json"));
        let apps = match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<CacheFile>(&bytes) {
                Ok(file) if file.version == FORMAT_VERSION => file.apps,
                Ok(_) => BTreeMap::new(),
                Err(error) => {
                    warn!(%error, "ignoring a damaged metadata cache");
                    BTreeMap::new()
                }
            },
            Err(_) => BTreeMap::new(),
        };
        Self { path, apps }
    }

    pub fn apps(&self) -> impl Iterator<Item = &AppMetadata> {
        self.apps.values()
    }

    /// Brings the cache in line with what the account owns: fetches missing apps and drops
    /// those no longer owned. With `refetch`, known apps are looked up again as well.
    pub async fn sync(
        &mut self,
        session: &CmSession,
        owned: &Entitlements,
        refetch: bool,
    ) -> Result<()> {
        self.apps.retain(|id, _| owned.owns_app(*id));
        let wanted: Vec<u32> = owned
            .apps()
            .filter(|id| refetch || !self.apps.contains_key(id))
            .collect();
        debug!(count = wanted.len(), "fetching app metadata");
        for batch in wanted.chunks(BATCH) {
            for info in session.app_info(batch).await? {
                self.apps.insert(info.id, AppMetadata::from_app_info(&info));
            }
        }
        Ok(())
    }

    /// Looks up some of the known apps again, to notice new builds.
    pub async fn refresh(&mut self, session: &CmSession, ids: &[u32]) -> Result<()> {
        for batch in ids.chunks(BATCH) {
            for info in session.app_info(batch).await? {
                self.apps.insert(info.id, AppMetadata::from_app_info(&info));
            }
        }
        Ok(())
    }

    /// Writes the cache through a temporary file, so a crash cannot leave half a file.
    pub fn save(&self) -> Result<()> {
        let file = CacheFile {
            version: FORMAT_VERSION,
            apps: self.apps.clone(),
        };
        let json = serde_json::to_vec(&file)?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(LibraryError::io(parent))?;
        }
        let temporary = self.path.with_extension("json.tmp");
        fs::write(&temporary, json).map_err(LibraryError::io(&temporary))?;
        fs::rename(&temporary, &self.path).map_err(LibraryError::io(&self.path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> AppInfo {
        AppInfo::from_buffer(
            440,
            7,
            br#""appinfo" { "appid" "440" "common" { "name" "Team Fortress 2" "type" "Game" "oslist" "windows,linux"
                "library_assets_full" { "library_capsule" { "image" { "english" "ab/c.jpg" } } } } }"#,
        )
        .unwrap()
    }

    #[test]
    fn metadata_is_extracted() {
        let app = AppMetadata::from_app_info(&info());
        assert_eq!(app.name, "Team Fortress 2");
        assert_eq!(app.kind, AppKind::Game);
        assert_eq!(app.platforms, ["windows", "linux"]);
        assert_eq!((app.cover.as_deref(), app.hero), (Some("ab/c.jpg"), None));

        let bare = AppInfo::from_buffer(5, 0, br#""appinfo" { "appid" "5" }"#).unwrap();
        let bare = AppMetadata::from_app_info(&bare);
        assert_eq!((bare.name.as_str(), bare.kind), ("App 5", AppKind::Other));
        assert!(!bare.kind.is_launchable());
    }

    #[test]
    fn cache_survives_reopening_and_damage() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let mut cache = MetadataCache::open(dir.path(), 1);
        assert_eq!(cache.apps().count(), 0);
        cache.apps.insert(440, AppMetadata::from_app_info(&info()));
        cache.save()?;

        let reopened = MetadataCache::open(dir.path(), 1);
        assert_eq!(reopened.apps().next().unwrap().name, "Team Fortress 2");
        assert_eq!(MetadataCache::open(dir.path(), 2).apps().count(), 0);

        fs::write(&cache.path, b"{ not json").unwrap();
        assert_eq!(MetadataCache::open(dir.path(), 1).apps().count(), 0);
        Ok(())
    }
}
