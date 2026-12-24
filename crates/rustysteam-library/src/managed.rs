//! Library folders that RustySteam installs games into.
//!
//! In a library folder of the official client, games go to `steamapps/common` like the client's
//! own, and `steamapps/rustysteam` holds the index. The client learns about them from the
//! `appmanifest` files written by [`ManagedLibrary::register`], which it reads when it starts.
//!
//! Any other folder gets a library that is independent of the official client:
//!
//! ```text
//! RustySteamLibrary/
//!   rustysteam_library.json   what is installed
//!   files/<app>.json          the files of each game with their checksums
//!   games/<folder>/           the games
//! ```
//!
//! The index is replaced atomically and the previous version is kept as a backup. Files are only
//! ever deleted below the folder of a game listed in the index, see [`game_folder`].

use crate::error::{LibraryError, Result};
use crate::launch::LaunchOption;
use crate::manifest::{AppManifest, InstalledDepot, Registration, is_plain_name};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use thiserror::Error;
use tracing::warn;

/// Name of every library folder.
pub const LIBRARY_FOLDER: &str = "RustySteamLibrary";
const INDEX: &str = "rustysteam_library.json";
const GAMES: &str = "games";
const STEAMAPPS: &str = "steamapps";
const COMMON: &str = "common";
/// Folder in `steamapps` for the index of games installed by RustySteam.
const STEAM_DATA: &str = "rustysteam";
const FILES: &str = "files";
const FORMAT_VERSION: u32 = 1;
/// Folder inside a game's folder where downloads are assembled.
const STAGING: &str = ".rustysteam";
/// Kept free besides the game itself.
const SPARE_BYTES: u64 = 256 << 20;

/// Why something is not done.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum Refusal {
    #[error("not a RustySteam library folder: {}", .0.display())]
    NotALibrary(PathBuf),
    #[error("the game has no usable folder name")]
    BadFolderName,
    #[error("the game's folder is a link or lies outside the library: {}", .0.display())]
    OutsideLibrary(PathBuf),
    #[error("the folder already exists and was not created by RustySteam: {}", .0.display())]
    FolderInUse(PathBuf),
    #[error("this game is in another library: {}", .0.display())]
    InOtherLibrary(PathBuf),
    #[error("not enough space: {} MB are needed and {} MB are free", needed / 1_000_000, free / 1_000_000)]
    NoSpace { needed: u64, free: u64 },
    #[error("this game is not managed by RustySteam")]
    NotManaged,
    #[error("files of the game are in use; close it and try again")]
    InUse,
    #[error("Steam is updating this game; wait until it is done")]
    SteamIsBusy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameState {
    /// Files are missing or belong to different builds.
    Incomplete,
    Installed,
}

/// A game in a library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedGame {
    pub name: String,
    /// Folder below `games`.
    pub install_dir: String,
    pub state: GameState,
    pub build_id: u32,
    pub size: u64,
    pub depots: Vec<InstalledDepot>,
    pub language: String,
    /// Unix time.
    pub installed_at: u64,
    #[serde(default)]
    pub last_played: u64,
    /// Time played through RustySteam.
    #[serde(default)]
    pub seconds_played: u64,
    #[serde(default)]
    pub launch: Vec<LaunchOption>,
    /// The publisher declares Valve Anti-Cheat.
    #[serde(default)]
    pub uses_vac: bool,
    /// Name of the chosen beta, if any.
    #[serde(default)]
    pub branch: Option<String>,
    /// Depots that belong to other apps, such as shared components.
    #[serde(default)]
    pub shared_depots: BTreeSet<u32>,
    /// DLC that was left out.
    #[serde(default)]
    pub without_dlc: BTreeSet<u32>,
}

/// A file that belongs to a game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackedFile {
    /// Relative to the game's folder.
    pub path: PathBuf,
    pub size: u64,
    /// Hexadecimal.
    pub sha1: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Index {
    version: u32,
    games: BTreeMap<u32, ManagedGame>,
    /// Folders of removed games that still hold files of the user.
    #[serde(default)]
    leftovers: BTreeSet<String>,
    /// Apps that were installed, changed or removed without the official client knowing.
    #[serde(default)]
    unregistered: BTreeSet<u32>,
}

/// What removing a game would do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovalPlan {
    pub app_id: u32,
    pub name: String,
    /// Canonical path of the folder.
    pub path: PathBuf,
    /// Size of the game's own files that are present.
    pub bytes: u64,
    /// Files that the game or the user has added: saves, settings, mods.
    pub extra_files: usize,
    pub extra_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Removed {
    pub bytes: u64,
    /// Added files that were left in place.
    pub kept: usize,
}

/// The folder of a game, checked to be a real folder directly below the games folder.
///
/// Everything that deletes goes through this. `games` and the result are canonical, so neither
/// `..` nor a symbolic link or junction can lead elsewhere.
pub fn game_folder(games: &Path, install_dir: &str) -> Result<PathBuf> {
    if !is_plain_name(install_dir) || install_dir.ends_with(['.', ' ']) {
        return Err(Refusal::BadFolderName.into());
    }
    let games = fs::canonicalize(games).map_err(LibraryError::io(games))?;
    let folder = games.join(install_dir);
    let meta = fs::symlink_metadata(&folder).map_err(LibraryError::io(&folder))?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(Refusal::OutsideLibrary(folder).into());
    }
    let canonical = fs::canonicalize(&folder).map_err(LibraryError::io(&folder))?;
    if canonical == games || canonical.parent() != Some(games.as_path()) {
        return Err(Refusal::OutsideLibrary(canonical).into());
    }
    Ok(canonical)
}

/// Free space on the drive of a folder, or 0 if that is unknown.
pub fn free_space(path: &Path) -> u64 {
    fs4::available_space(path).unwrap_or_default()
}

/// Whether `size` bytes fit. `present` is what is there already and will be reused.
fn check_space(size: u64, present: u64, free: u64) -> Result<(), Refusal> {
    let needed = size.saturating_sub(present).saturating_add(SPARE_BYTES);
    if needed > free {
        return Err(Refusal::NoSpace { needed, free });
    }
    Ok(())
}

/// All files below `folder`, relative to it, with their sizes. Links are not followed.
fn files_below(folder: &Path) -> Vec<(PathBuf, u64)> {
    let mut found = Vec::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(relative) = pending.pop() {
        for entry in fs::read_dir(folder.join(&relative))
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = relative.join(entry.file_name());
            match entry.metadata() {
                Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => pending.push(path),
                Ok(meta) => found.push((path, meta.len())),
                Err(_) => {}
            }
        }
    }
    found
}

/// Removes empty folders below and including `folder`. Returns whether it is gone.
fn remove_empty_folders(folder: &Path) -> bool {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        // `file_type` does not follow links.
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            remove_empty_folders(&entry.path());
        }
    }
    // Fails, as intended, for folders that are not empty.
    fs::remove_dir(folder).is_ok()
}

/// For comparing paths the way the file system does.
fn identity(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

fn backup_path(path: &Path) -> PathBuf {
    path.with_extension("json.bak")
}

/// Replaces a JSON file so that a crash leaves either the old or the new version.
fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let temporary = path.with_extension("json.tmp");
    let write = || -> io::Result<()> {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(&serde_json::to_vec_pretty(value)?)?;
        file.sync_all()?;
        drop(file);
        // A damaged file must not replace a good backup.
        let readable = fs::read(path)
            .is_ok_and(|old| serde_json::from_slice::<serde::de::IgnoredAny>(&old).is_ok());
        if readable {
            fs::copy(path, backup_path(path))?;
        }
        fs::rename(&temporary, path)
    };
    write().map_err(LibraryError::io(path))
}

/// Reads a JSON file, or its backup if it is damaged.
fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let read = |path: &Path| -> io::Result<T> { Ok(serde_json::from_slice(&fs::read(path)?)?) };
    match read(path) {
        Ok(value) => Ok(Some(value)),
        Err(error) => match read(&backup_path(path)) {
            Ok(value) => {
                warn!(path = %path.display(), %error, "using the backup of a damaged file");
                Ok(Some(value))
            }
            Err(_) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(LibraryError::io(path)(error)),
        },
    }
}

/// The library folder of the official client that a path belongs to: the folder itself, its
/// `steamapps` or `steamapps/common`.
fn steam_library(path: &Path) -> Option<&Path> {
    let is_named = |path: &Path, name: &str| {
        path.file_name()
            .is_some_and(|found| found.eq_ignore_ascii_case(name))
    };
    let root = if is_named(path, STEAMAPPS) {
        path.parent()?
    } else {
        match path.parent() {
            Some(parent) if is_named(path, COMMON) && is_named(parent, STEAMAPPS) => {
                parent.parent()?
            }
            _ => path,
        }
    };
    root.join(STEAMAPPS).is_dir().then_some(root)
}

/// Root of the library that [`ManagedLibrary::open`] uses for a folder.
pub fn library_root(parent: &Path) -> PathBuf {
    if parent
        .file_name()
        .is_some_and(|name| name == LIBRARY_FOLDER)
    {
        return parent.to_owned();
    }
    let own = parent.join(LIBRARY_FOLDER);
    // A library from before RustySteam used Steam's folders keeps working.
    if own.join(INDEX).exists() {
        return own;
    }
    steam_library(parent).map_or(own, Path::to_owned)
}

#[derive(Debug)]
pub struct ManagedLibrary {
    root: PathBuf,
    /// Holds the index and the lists of files.
    data: PathBuf,
    games: PathBuf,
    /// `steamapps`, if this is a library folder of the official client.
    steamapps: Option<PathBuf>,
    index: Index,
}

impl ManagedLibrary {
    /// Opens the library in `parent`, or in `parent` itself if that is a library folder. It is
    /// created if it does not exist.
    pub fn open(parent: &Path) -> Result<Self> {
        let root = library_root(parent);
        let is_own = root.file_name().is_some_and(|name| name == LIBRARY_FOLDER);
        let steamapps = (!is_own).then(|| root.join(STEAMAPPS));
        let (data, games) = match &steamapps {
            Some(steamapps) => (steamapps.join(STEAM_DATA), steamapps.join(COMMON)),
            None => (root.clone(), root.join(GAMES)),
        };
        for folder in [games.clone(), data.join(FILES)] {
            fs::create_dir_all(&folder).map_err(LibraryError::io(folder))?;
        }
        let index = read_json::<Index>(&data.join(INDEX))?.unwrap_or_default();
        if index.version > FORMAT_VERSION {
            return Err(LibraryError::NewerLibrary(root));
        }
        Ok(Self {
            root,
            data,
            games,
            steamapps,
            index,
        })
    }

    fn steam_manifest_path(&self, app_id: u32) -> Option<PathBuf> {
        let steamapps = self.steamapps.as_ref()?;
        Some(steamapps.join(format!("appmanifest_{app_id}.acf")))
    }

    /// The official client's record of an app.
    fn steam_manifest(&self, app_id: u32) -> Option<AppManifest> {
        let bytes = fs::read(self.steam_manifest_path(app_id)?).ok()?;
        AppManifest::parse(&String::from_utf8_lossy(&bytes)).ok()
    }

    /// Takes over what the official client has done with games in its library since the last time.
    pub fn refresh(&mut self) -> Result<()> {
        if self.steamapps.is_none() {
            return Ok(());
        }
        let mut changed = false;
        for app_id in self.index.games.keys().copied().collect::<Vec<_>>() {
            if self.index.unregistered.contains(&app_id) {
                continue;
            }
            let manifest = self.steam_manifest(app_id);
            let Some(game) = self.index.games.get_mut(&app_id) else {
                continue;
            };
            if game.state != GameState::Installed {
                continue;
            }
            match manifest {
                Some(app) if app.is_installed() && !app.is_busy() => {
                    if app.build_id != game.build_id && app.install_dir == game.install_dir {
                        game.build_id = app.build_id;
                        game.size = app.size_on_disk;
                        game.depots = app.depots;
                        changed = true;
                    }
                }
                Some(_) => {}
                None if fs::symlink_metadata(self.games.join(&game.install_dir)).is_err() => {
                    self.index.games.remove(&app_id);
                    changed = true;
                }
                None => {}
            }
        }
        if changed { self.save() } else { Ok(()) }
    }

    /// Whether the official client has to be told about changes, see [`Self::register`].
    pub fn needs_registration(&self) -> bool {
        self.index.unregistered.iter().any(|id| {
            let game = self.index.games.get(id);
            game.is_none_or(|game| game.state == GameState::Installed)
        })
    }

    /// Writes the official client's records of games that RustySteam has installed or removed in
    /// its library. The client must be closed, as it overwrites them otherwise.
    pub fn register(&mut self, owner: Option<u64>) -> Result<()> {
        for app_id in self.index.unregistered.clone() {
            let Some(path) = self.steam_manifest_path(app_id) else {
                break;
            };
            match self.index.games.get(&app_id) {
                Some(game) if game.state == GameState::Installed => {
                    let own = |depot: &&InstalledDepot| !game.shared_depots.contains(&depot.id);
                    let old = self.steam_manifest(app_id);
                    let old_text = fs::read_to_string(&path).unwrap_or_default();
                    let auto_update = rustysteam_proto::kv::parse_text(&old_text)
                        .ok()
                        .and_then(|old| old.object("AppState")?.parsed("AutoUpdateBehavior"));
                    let text = Registration {
                        app_id,
                        name: &game.name,
                        install_dir: &game.install_dir,
                        build_id: game.build_id,
                        size: game.size,
                        depots: game.depots.iter().filter(own).copied().collect(),
                        language: &game.language,
                        branch: game.branch.as_deref(),
                        without_dlc: game.without_dlc.iter().copied().collect(),
                        updated_at: game.installed_at,
                        last_played: old.map_or(0, |old| old.last_played).max(game.last_played),
                        owner,
                        auto_update: auto_update.unwrap_or_default(),
                    }
                    .to_text();
                    let temporary = path.with_extension("acf.rustysteam");
                    fs::write(&temporary, text)
                        .and_then(|()| fs::rename(&temporary, &path))
                        .map_err(LibraryError::io(&path))?;
                }
                // Told once it is complete.
                Some(_) => continue,
                None => match fs::remove_file(&path) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => {
                        return Err(LibraryError::io(path)(error));
                    }
                    _ => {}
                },
            }
            self.index.unregistered.remove(&app_id);
            self.save()?;
        }
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn games(&self) -> &BTreeMap<u32, ManagedGame> {
        &self.index.games
    }

    fn games_folder(&self) -> PathBuf {
        self.games.clone()
    }

    /// Where a game is or will be.
    pub fn path_of(&self, game: &ManagedGame) -> PathBuf {
        self.games_folder().join(&game.install_dir)
    }

    fn files_path(&self, app_id: u32) -> PathBuf {
        self.data.join(FILES).join(format!("{app_id}.json"))
    }

    pub fn tracked_files(&self, app_id: u32) -> Result<Vec<TrackedFile>> {
        Ok(read_json(&self.files_path(app_id))?.unwrap_or_default())
    }

    fn save(&mut self) -> Result<()> {
        self.index.version = FORMAT_VERSION;
        write_json(&self.data.join(INDEX), &self.index)
    }

    /// Prepares installing, updating or repairing a game and returns its folder.
    ///
    /// A repair, i.e. the same depots again, leaves the game playable meanwhile.
    pub fn begin(
        &mut self,
        app_id: u32,
        game: &ManagedGame,
        files: &[TrackedFile],
    ) -> Result<PathBuf> {
        let name = &game.install_dir;
        if !is_plain_name(name) || name.ends_with(['.', ' ']) {
            return Err(Refusal::BadFolderName.into());
        }
        let target = self.path_of(game);
        let folder = identity(Path::new(name));
        let shared = |(id, other): (&u32, &ManagedGame)| {
            *id != app_id && identity(Path::new(&other.install_dir)) == folder
        };
        if self.index.games.iter().any(shared) {
            return Err(Refusal::FolderInUse(target).into());
        }
        if self.steam_manifest(app_id).is_some_and(|app| app.is_busy()) {
            return Err(Refusal::SteamIsBusy.into());
        }
        let known = self.index.games.get(&app_id).cloned();
        let ours = known
            .as_ref()
            .is_some_and(|known| known.install_dir == *name)
            || self.index.leftovers.contains(name);
        if fs::symlink_metadata(&target).is_ok() {
            if !ours {
                return Err(Refusal::FolderInUse(target).into());
            }
            game_folder(&self.games_folder(), name)?;
        }
        let present = files_below(&target).iter().map(|(_, size)| size).sum();
        check_space(game.size, present, free_space(&self.root))?;

        let repair = known.as_ref().is_some_and(|known| {
            known.state == GameState::Installed && known.depots == game.depots
        });
        if !repair {
            // Files of both builds are tracked until the new one is complete.
            let mut all = files.to_vec();
            let listed: HashSet<_> = files.iter().map(|file| identity(&file.path)).collect();
            let old = self.tracked_files(app_id)?.into_iter();
            all.extend(old.filter(|file| !listed.contains(&identity(&file.path))));
            write_json(&self.files_path(app_id), &all)?;
            let mut record = game.clone();
            record.state = GameState::Incomplete;
            if let Some(known) = known {
                record.last_played = known.last_played;
                record.seconds_played = known.seconds_played;
            }
            self.index.games.insert(app_id, record);
            self.save()?;
        }
        fs::create_dir_all(&target).map_err(LibraryError::io(&target))?;
        game_folder(&self.games_folder(), name)
    }

    /// Marks a game as installed once all its files are verified, and removes files that the
    /// previous build had and this one does not.
    pub fn finish(&mut self, app_id: u32, game: &ManagedGame, files: &[TrackedFile]) -> Result<()> {
        let folder = game_folder(&self.games_folder(), &game.install_dir)?;
        let current: HashSet<_> = files.iter().map(|file| identity(&file.path)).collect();
        let old = self.tracked_files(app_id)?;
        let dropped: Vec<_> = old
            .iter()
            .filter(|file| !current.contains(&identity(&file.path)))
            .collect();
        for file in dropped {
            delete_tracked(&folder, &file.path)?;
        }
        write_json(&self.files_path(app_id), &files)?;
        let record = self
            .index
            .games
            .get_mut(&app_id)
            .ok_or(Refusal::NotManaged)?;
        let (last_played, seconds_played) = (record.last_played, record.seconds_played);
        *record = ManagedGame {
            state: GameState::Installed,
            last_played,
            seconds_played,
            ..game.clone()
        };
        self.index.leftovers.remove(&game.install_dir);
        let is_known = self.steam_manifest(app_id).is_some_and(|app| {
            app.is_installed()
                && app.build_id == game.build_id
                && app.install_dir == game.install_dir
        });
        if self.steamapps.is_some() && !is_known {
            self.index.unregistered.insert(app_id);
        }
        self.save()
    }

    /// Adds a finished session to the statistics.
    pub fn played(&mut self, app_id: u32, seconds: u64, ended_at: u64) -> Result<()> {
        if let Some(game) = self.index.games.get_mut(&app_id) {
            game.seconds_played += seconds;
            game.last_played = ended_at;
            self.save()?;
        }
        Ok(())
    }

    /// Says what [`Self::uninstall`] would delete.
    pub fn removal_plan(&self, app_id: u32) -> Result<RemovalPlan> {
        let game = self.index.games.get(&app_id).ok_or(Refusal::NotManaged)?;
        let target = self.path_of(game);
        let mut plan = RemovalPlan {
            app_id,
            name: game.name.clone(),
            path: target.clone(),
            bytes: 0,
            extra_files: 0,
            extra_bytes: 0,
        };
        if fs::symlink_metadata(&target).is_err() {
            return Ok(plan);
        }
        plan.path = game_folder(&self.games_folder(), &game.install_dir)?;
        let tracked = self.tracked_files(app_id)?;
        let tracked: HashSet<_> = tracked.iter().map(|file| identity(&file.path)).collect();
        for (path, size) in files_below(&plan.path) {
            if path.starts_with(STAGING) || tracked.contains(&identity(&path)) {
                plan.bytes += size;
            } else {
                plan.extra_files += 1;
                plan.extra_bytes += size;
            }
        }
        Ok(plan)
    }

    /// Permanently deletes the files of a game. Files that were added to its folder are only
    /// deleted with `include_extra`.
    pub fn uninstall(&mut self, app_id: u32, include_extra: bool) -> Result<Removed> {
        if self.steam_manifest(app_id).is_some_and(|app| app.is_busy()) {
            return Err(Refusal::SteamIsBusy.into());
        }
        let plan = self.removal_plan(app_id)?;
        let game = self
            .index
            .games
            .get_mut(&app_id)
            .ok_or(Refusal::NotManaged)?;
        let install_dir = game.install_dir.clone();
        let mut removed = Removed {
            bytes: plan.bytes,
            kept: 0,
        };
        if fs::symlink_metadata(&plan.path).is_ok() {
            // Checked again right before deleting.
            let folder = game_folder(&self.games_folder(), &install_dir)?;
            check_unused(&folder, app_id)?;
            // An interrupted removal must not look like a playable game.
            if let Some(game) = self.index.games.get_mut(&app_id) {
                game.state = GameState::Incomplete;
            }
            self.save()?;
            if include_extra {
                // Does not follow links.
                fs::remove_dir_all(&folder).map_err(LibraryError::io(&folder))?;
                removed.bytes += plan.extra_bytes;
            } else {
                for file in self.tracked_files(app_id)? {
                    delete_tracked(&folder, &file.path)?;
                }
                let staging = folder.join(STAGING);
                match fs::symlink_metadata(&staging) {
                    Ok(meta) if meta.is_dir() => {
                        fs::remove_dir_all(&staging).map_err(LibraryError::io(&staging))?;
                    }
                    _ => {}
                }
                if !remove_empty_folders(&folder) {
                    removed.kept = plan.extra_files;
                    self.index.leftovers.insert(install_dir.clone());
                }
            }
        }
        if removed.kept == 0 && !self.path_exists(&install_dir) {
            self.index.leftovers.remove(&install_dir);
        }
        self.index.games.remove(&app_id);
        let manifest = self.steam_manifest_path(app_id);
        if manifest.is_some_and(|path| path.exists()) {
            self.index.unregistered.insert(app_id);
        } else {
            self.index.unregistered.remove(&app_id);
        }
        self.save()?;
        let list = self.files_path(app_id);
        for path in [backup_path(&list), list] {
            match fs::remove_file(&path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    warn!(path = %path.display(), %error, "could not delete a file list");
                }
                _ => {}
            }
        }
        Ok(removed)
    }

    fn path_exists(&self, install_dir: &str) -> bool {
        fs::symlink_metadata(self.games_folder().join(install_dir)).is_ok()
    }
}

/// Windows refuses to rename a folder while files in it are open, which shows that a game is
/// running before anything has been deleted.
fn check_unused(folder: &Path, app_id: u32) -> Result<()> {
    let probe = folder.with_file_name(format!(".in-use-{app_id}"));
    fs::rename(folder, &probe).map_err(|error| {
        warn!(app_id, %error, "the game's folder cannot be moved");
        LibraryError::from(Refusal::InUse)
    })?;
    fs::rename(&probe, folder).map_err(LibraryError::io(folder))
}

/// Deletes one file of a game. `folder` must come from [`game_folder`].
fn delete_tracked(folder: &Path, relative: &Path) -> Result<()> {
    let plain = relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    let path = folder.join(relative);
    let (true, Some(parent)) = (plain && relative.file_name().is_some(), path.parent()) else {
        return Err(Refusal::OutsideLibrary(path).into());
    };
    match fs::canonicalize(parent) {
        // A folder inside the game may have been replaced by a link.
        Ok(parent) if !parent.starts_with(folder) => {
            return Err(Refusal::OutsideLibrary(path).into());
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(LibraryError::io(parent)(error)),
    }
    match fs::remove_file(&path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(LibraryError::io(path)(error)),
        _ => Ok(()),
    }
}

/// All libraries of the user.
#[derive(Debug, Default)]
pub struct Libraries {
    list: Vec<ManagedLibrary>,
}

impl Libraries {
    /// Opens the libraries in these folders. The errors belong to those that are not available,
    /// such as on a drive that is not connected.
    pub fn open(folders: &[PathBuf]) -> (Self, Vec<LibraryError>) {
        let mut errors = Vec::new();
        let mut libraries = Self::default();
        for folder in folders {
            match ManagedLibrary::open(folder) {
                Ok(library) => libraries.insert(library),
                Err(error) => errors.push(error),
            }
        }
        (libraries, errors)
    }

    fn insert(&mut self, library: ManagedLibrary) {
        if !self.list.iter().any(|known| known.root == library.root) {
            self.list.push(library);
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &ManagedLibrary> {
        self.list.iter()
    }

    /// See [`ManagedLibrary::refresh`].
    pub fn refresh(&mut self) {
        for library in &mut self.list {
            if let Err(error) = library.refresh() {
                warn!(root = %library.root.display(), %error, "could not refresh a library");
            }
        }
    }

    /// See [`ManagedLibrary::needs_registration`].
    pub fn need_registration(&self) -> bool {
        self.list.iter().any(ManagedLibrary::needs_registration)
    }

    /// See [`ManagedLibrary::register`].
    pub fn register(&mut self, owner: Option<u64>) -> Result<()> {
        self.list
            .iter_mut()
            .try_for_each(|library| library.register(owner))
    }

    pub fn find(&self, app_id: u32) -> Option<(&ManagedLibrary, &ManagedGame)> {
        self.list
            .iter()
            .find_map(|library| Some((library, library.index.games.get(&app_id)?)))
    }

    /// The library that holds a game.
    pub fn of(&mut self, app_id: u32) -> Result<&mut ManagedLibrary> {
        self.list
            .iter_mut()
            .find(|library| library.index.games.contains_key(&app_id))
            .ok_or_else(|| Refusal::NotManaged.into())
    }

    /// The library at `root`, for installing `app_id`.
    pub fn target(&mut self, root: &Path, app_id: u32) -> Result<&mut ManagedLibrary> {
        if let Some((library, _)) = self.find(app_id)
            && library.root != root
        {
            return Err(Refusal::InOtherLibrary(library.root.clone()).into());
        }
        self.list
            .iter_mut()
            .find(|library| library.root == root)
            .ok_or_else(|| Refusal::NotALibrary(root.to_owned()).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: u32 = 10;

    struct Fixture {
        dir: tempfile::TempDir,
        library: ManagedLibrary,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let library = ManagedLibrary::open(dir.path()).unwrap();
            Self { dir, library }
        }

        fn reopen(&mut self) {
            self.library = ManagedLibrary::open(self.dir.path()).unwrap();
        }

        /// Installs a game with these files.
        fn install(&mut self, build_id: u32, names: &[&str]) -> PathBuf {
            let (game, files) = (game(build_id), files(names));
            let folder = self.library.begin(APP, &game, &files).unwrap();
            for name in names {
                write(&folder, name);
            }
            self.library.finish(APP, &game, &files).unwrap();
            folder
        }
    }

    fn game(build_id: u32) -> ManagedGame {
        ManagedGame {
            name: "Game".into(),
            install_dir: "Game".into(),
            state: GameState::Installed,
            build_id,
            size: 3,
            depots: vec![InstalledDepot {
                id: 11,
                manifest: u64::from(build_id),
                size: 3,
                dlc_app: None,
            }],
            language: "english".into(),
            installed_at: 5,
            last_played: 0,
            seconds_played: 0,
            launch: Vec::new(),
            uses_vac: false,
            branch: None,
            shared_depots: BTreeSet::new(),
            without_dlc: BTreeSet::new(),
        }
    }

    /// A library folder like the official client's.
    fn steam_fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("steamapps/common")).unwrap();
        let library = ManagedLibrary::open(&dir.path().join("steamapps/common")).unwrap();
        Fixture { dir, library }
    }

    #[test]
    fn steam_folders_are_recognized() {
        let fixture = steam_fixture();
        let root = fixture.dir.path();
        for path in [
            root.to_owned(),
            root.join("steamapps"),
            root.join("steamapps").join("common"),
        ] {
            assert_eq!(library_root(&path), root);
        }
        let game = root.join("steamapps/common/Game");
        assert_eq!(library_root(&game), game.join(LIBRARY_FOLDER));
        // An older library in the same place stays as it is.
        let common = root.join("steamapps").join("common");
        write(&common, "RustySteamLibrary/rustysteam_library.json");
        assert_eq!(library_root(&common), common.join(LIBRARY_FOLDER));
    }

    #[test]
    fn steam_learns_about_games_in_its_folder() {
        let mut fixture = steam_fixture();
        let folder = fixture.install(1, &["game.exe"]);
        let steamapps = fixture.dir.path().join("steamapps");
        let expected = fs::canonicalize(steamapps.join("common").join("Game")).unwrap();
        assert_eq!(folder, expected);
        let record = steamapps.join("appmanifest_10.acf");
        assert!(fixture.library.needs_registration() && !record.exists());
        fixture.library.register(Some(7)).unwrap();
        assert!(!fixture.library.needs_registration());
        let app = fixture.library.steam_manifest(APP).unwrap();
        assert!(app.is_installed());
        assert_eq!((app.build_id, app.depots.len()), (1, 1));

        // A repair changes nothing for Steam, an update does.
        fixture.install(1, &["game.exe"]);
        assert!(!fixture.library.needs_registration());
        fixture.install(2, &["game.exe"]);
        assert!(fixture.library.needs_registration());
        fixture.library.register(None).unwrap();
        assert_eq!(fixture.library.steam_manifest(APP).unwrap().build_id, 2);

        fixture.library.uninstall(APP, false).unwrap();
        assert!(fixture.library.needs_registration() && record.exists());
        fixture.library.register(None).unwrap();
        assert!(!record.exists() && !fixture.library.needs_registration());
    }

    #[test]
    fn changes_by_steam_are_taken_over() {
        let mut fixture = steam_fixture();
        let folder = fixture.install(1, &["game.exe"]);
        fixture.library.register(None).unwrap();
        let record = fixture.library.steam_manifest_path(APP).unwrap();
        let text = fs::read_to_string(&record).unwrap();
        fs::write(
            &record,
            text.replace("\"buildid\"\t\t\"1\"", "\"buildid\"\t\t\"9\""),
        )
        .unwrap();
        fixture.library.refresh().unwrap();
        assert_eq!(fixture.library.games()[&APP].build_id, 9);

        let busy = text.replace("\"StateFlags\"\t\t\"4\"", "\"StateFlags\"\t\t\"1026\"");
        fs::write(&record, busy).unwrap();
        let begun = fixture.library.begin(APP, &game(3), &files(&["game.exe"]));
        assert_eq!(refusal(begun), Refusal::SteamIsBusy);
        assert_eq!(
            refusal(fixture.library.uninstall(APP, false)),
            Refusal::SteamIsBusy
        );
        assert!(folder.join("game.exe").exists());

        fs::remove_file(&record).unwrap();
        fs::remove_dir_all(&folder).unwrap();
        fixture.library.refresh().unwrap();
        assert!(fixture.library.games().is_empty(), "removed in Steam");
    }

    #[test]
    fn a_game_of_steam_is_not_overwritten() {
        let mut fixture = steam_fixture();
        let common = fixture.dir.path().join("steamapps/common");
        write(&common.join("Game"), "game.exe");
        let begun = fixture.library.begin(APP, &game(1), &files(&["game.exe"]));
        assert!(matches!(refusal(begun), Refusal::FolderInUse(_)));
    }

    fn files(names: &[&str]) -> Vec<TrackedFile> {
        let file = |name: &&str| TrackedFile {
            path: name.into(),
            size: 1,
            sha1: "00".into(),
        };
        names.iter().map(file).collect()
    }

    fn write(folder: &Path, name: &str) {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }

    fn refusal<T: std::fmt::Debug>(result: Result<T>) -> Refusal {
        match result {
            Err(LibraryError::Refused(refusal)) => refusal,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    /// Links to a folder. Returns `false` where that is not permitted.
    fn link(target: &Path, link: &Path) -> bool {
        #[cfg(unix)]
        return std::os::unix::fs::symlink(target, link).is_ok();
        #[cfg(windows)]
        return std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([link, target])
            .output()
            .is_ok_and(|output| output.status.success());
    }

    #[test]
    fn only_folders_directly_below_games_qualify() {
        let dir = tempfile::tempdir().unwrap();
        let games = dir.path().join("games");
        fs::create_dir_all(games.join("Good/inner")).unwrap();
        fs::create_dir_all(dir.path().join("outside")).unwrap();
        let good = game_folder(&games, "Good").unwrap();
        assert_eq!(good, fs::canonicalize(games.join("Good")).unwrap());
        let absolute = dir.path().join("outside");
        for bad in [
            "",
            ".",
            "..",
            "../outside",
            r"..\outside",
            "Good/inner",
            "Good.",
            "C:",
            absolute.to_str().unwrap(),
        ] {
            assert_eq!(
                refusal(game_folder(&games, bad)),
                Refusal::BadFolderName,
                "{bad}"
            );
        }
        assert!(game_folder(&games, "missing").is_err());
        fs::write(games.join("file"), b"").unwrap();
        assert!(matches!(
            refusal(game_folder(&games, "file")),
            Refusal::OutsideLibrary(_)
        ));
        if link(&absolute, &games.join("escape")) {
            assert!(matches!(
                refusal(game_folder(&games, "escape")),
                Refusal::OutsideLibrary(_)
            ));
        }
    }

    #[test]
    fn games_survive_a_restart_until_removed() -> Result<()> {
        let mut fixture = Fixture::new();
        let folder = fixture.install(1, &["game.exe", "data/a.pak"]);
        fixture.library.played(APP, 60, 99)?;
        fixture.reopen();
        let game = &fixture.library.games()[&APP];
        assert_eq!(
            (game.state, game.seconds_played, game.last_played),
            (GameState::Installed, 60, 99)
        );
        let plan = fixture.library.removal_plan(APP)?;
        assert_eq!(
            (plan.path, plan.bytes, plan.extra_files),
            (folder.clone(), 2, 0)
        );
        assert_eq!(
            fixture.library.uninstall(APP, false)?,
            Removed { bytes: 2, kept: 0 }
        );
        assert!(!folder.exists());
        assert!(fixture.library.games_folder().exists());
        fixture.reopen();
        assert!(fixture.library.games().is_empty());
        assert_eq!(
            refusal(fixture.library.uninstall(APP, false)),
            Refusal::NotManaged
        );
        Ok(())
    }

    #[test]
    fn added_files_are_kept_unless_asked_otherwise() -> Result<()> {
        let mut fixture = Fixture::new();
        let folder = fixture.install(1, &["game.exe"]);
        write(&folder, "saves/1.sav");
        assert_eq!(
            fixture.library.uninstall(APP, false)?,
            Removed { bytes: 1, kept: 1 }
        );
        assert!(folder.join("saves/1.sav").exists() && !folder.join("game.exe").exists());
        // Its own leftovers do not prevent installing the game again.
        fixture.reopen();
        fixture.install(1, &["game.exe"]);
        assert_eq!(
            fixture.library.uninstall(APP, true)?,
            Removed { bytes: 2, kept: 0 }
        );
        assert!(!folder.exists());
        Ok(())
    }

    #[test]
    fn updates_drop_old_files_and_repairs_stay_playable() -> Result<()> {
        let mut fixture = Fixture::new();
        let folder = fixture.install(1, &["game.exe", "old.dll"]);
        write(&folder, "mod.txt");
        let new = files(&["game.exe", "new.dll"]);
        fixture.library.begin(APP, &game(2), &new)?;
        assert_eq!(fixture.library.games()[&APP].state, GameState::Incomplete);
        assert_eq!(fixture.library.tracked_files(APP)?.len(), 3, "both builds");
        fixture.library.finish(APP, &game(2), &new)?;
        assert!(!folder.join("old.dll").exists() && folder.join("mod.txt").exists());
        assert_eq!(fixture.library.games()[&APP].build_id, 2);
        fixture.library.begin(APP, &game(2), &new)?;
        assert_eq!(fixture.library.games()[&APP].state, GameState::Installed);
        Ok(())
    }

    #[test]
    fn foreign_folders_are_refused() {
        let mut fixture = Fixture::new();
        let folder = fixture.library.games_folder().join("Game");
        fs::create_dir(&folder).unwrap();
        let begin = |library: &mut ManagedLibrary, app, game: &ManagedGame| {
            refusal(library.begin(app, game, &[]))
        };
        assert_eq!(
            begin(&mut fixture.library, APP, &game(1)),
            Refusal::FolderInUse(folder.clone())
        );
        fs::remove_dir(&folder).unwrap();
        fixture.install(1, &["game.exe"]);
        assert!(matches!(
            begin(&mut fixture.library, 99, &game(1)),
            Refusal::FolderInUse(_)
        ));
        let huge = ManagedGame {
            size: u64::MAX / 2,
            ..game(1)
        };
        assert!(matches!(
            begin(&mut fixture.library, APP, &huge),
            Refusal::NoSpace { .. }
        ));
        assert!(check_space(1_000, 0, SPARE_BYTES + 999).is_err());
        assert!(check_space(1_000, 1, SPARE_BYTES + 999).is_ok());
    }

    #[test]
    fn links_cannot_lead_deletion_outside() {
        let mut fixture = Fixture::new();
        let folder = fixture.install(1, &["data/a.pak"]);
        let outside = fixture.dir.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("a.pak"), b"precious").unwrap();
        fs::remove_dir_all(folder.join("data")).unwrap();
        if link(&outside, &folder.join("data")) {
            assert!(matches!(
                refusal(fixture.library.uninstall(APP, false)),
                Refusal::OutsideLibrary(_)
            ));
            fixture.library.uninstall(APP, true).unwrap();
        }
        assert!(outside.join("a.pak").exists());
        assert!(delete_tracked(&folder, Path::new("../outside/a.pak")).is_err());
        assert!(outside.join("a.pak").exists());
    }

    #[test]
    fn a_damaged_index_is_recovered_from_its_backup() -> Result<()> {
        let mut fixture = Fixture::new();
        fixture.install(1, &["game.exe"]);
        fixture.library.played(APP, 1, 1)?;
        let index = fixture.library.root().join(INDEX);
        fs::write(&index, b"{ torn")?;
        fixture.reopen();
        assert_eq!(fixture.library.games()[&APP].state, GameState::Installed);
        // Without any readable copy nothing is overwritten.
        fs::write(&index, b"{ torn")?;
        fs::write(backup_path(&index), b"")?;
        assert!(ManagedLibrary::open(fixture.dir.path()).is_err());
        assert_eq!(fs::read(&index)?, b"{ torn");
        Ok(())
    }

    #[test]
    fn a_game_is_in_one_library_only() {
        let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let folders = [
            one.path().to_owned(),
            two.path().to_owned(),
            one.path().join(LIBRARY_FOLDER),
        ];
        let (mut libraries, errors) = Libraries::open(&folders);
        assert!(errors.is_empty());
        assert_eq!(libraries.iter().count(), 2, "the same folder counts once");
        let roots: Vec<_> = libraries
            .iter()
            .map(|library| library.root.clone())
            .collect();
        libraries
            .target(&roots[0], APP)
            .unwrap()
            .begin(APP, &game(1), &[])
            .unwrap();
        assert!(matches!(
            refusal(libraries.target(&roots[1], APP)),
            Refusal::InOtherLibrary(_)
        ));
        assert!(matches!(
            refusal(libraries.target(one.path(), 5)),
            Refusal::NotALibrary(_)
        ));
    }
}
