//! What the interface knows about the RustySteam libraries.

use rustysteam_library::launch::{self, Compatibility};
use rustysteam_library::managed::{GameState, free_space};
use rustysteam_library::{Libraries, Library, ManagedGame};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryInfo {
    pub root: PathBuf,
    /// Free bytes on its drive.
    pub free: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalGame {
    pub game: ManagedGame,
    pub path: PathBuf,
    /// Root of the library it is in.
    pub library: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Storage {
    pub libraries: Vec<LibraryInfo>,
    pub games: BTreeMap<u32, LocalGame>,
}

impl Storage {
    pub(crate) fn read(libraries: &Libraries) -> Self {
        let mut storage = Self::default();
        for library in libraries.iter() {
            storage.libraries.push(LibraryInfo {
                root: library.root().to_owned(),
                free: free_space(library.root()),
            });
            for (id, game) in library.games() {
                storage.games.entry(*id).or_insert_with(|| LocalGame {
                    game: game.clone(),
                    path: library.path_of(game),
                    library: library.root().to_owned(),
                });
            }
        }
        storage
    }

    /// A game that is ready to be played.
    pub fn installed(&self, app_id: u32) -> Option<&LocalGame> {
        self.games
            .get(&app_id)
            .filter(|local| local.game.state == GameState::Installed)
    }

    /// Where to install an app: where it is already, else in the preferred library, else in the
    /// one with the most space.
    pub fn library_for(&self, app_id: u32, preferred: Option<&Path>) -> Option<&LibraryInfo> {
        let current = self.games.get(&app_id).map(|local| local.library.as_path());
        let find = |root: Option<&Path>| {
            let mut libraries = self.libraries.iter();
            libraries.find(|library| Some(library.root.as_path()) == root)
        };
        find(current)
            .or_else(|| find(preferred))
            .or_else(|| self.libraries.iter().max_by_key(|library| library.free))
    }
}

/// Remembers what was found out about each folder, as looking through it takes a while.
#[derive(Debug, Default)]
pub(crate) struct Inspector {
    known: HashMap<(PathBuf, u32), Compatibility>,
}

impl Inspector {
    /// What each installed game needs in order to run.
    pub(crate) fn inspect(
        &mut self,
        storage: &Storage,
        library: &Library,
    ) -> HashMap<u32, Compatibility> {
        let managed = storage.games.iter().filter_map(|(id, local)| {
            let ready = local.game.state == GameState::Installed;
            let game = &local.game;
            ready.then_some((*id, &local.path, game.build_id, game.uses_vac))
        });
        let steam = library.apps.iter().filter_map(|app| {
            let manifest = &app.manifest;
            let entry = (manifest.app_id, &app.install_path, manifest.build_id, false);
            manifest.is_installed().then_some(entry)
        });
        let mut found = HashMap::new();
        // Managed games come last because they take precedence.
        for (id, path, build, uses_vac) in steam.chain(managed) {
            let key = (path.clone(), build);
            let result = match self.known.get(&key) {
                Some(known) => known.clone(),
                None => match launch::compatibility(path, uses_vac) {
                    Ok(result) => {
                        self.known.insert(key, result.clone());
                        result
                    }
                    Err(_) => continue,
                },
            };
            found.insert(id, result);
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libraries_are_chosen_in_order() {
        let library = |root: &str, free| LibraryInfo {
            root: root.into(),
            free,
        };
        let game = ManagedGame {
            name: "Game".into(),
            install_dir: "Game".into(),
            state: GameState::Incomplete,
            build_id: 1,
            size: 0,
            depots: Vec::new(),
            language: String::new(),
            installed_at: 0,
            last_played: 0,
            seconds_played: 0,
            launch: Vec::new(),
            uses_vac: false,
            branch: None,
            shared_depots: Default::default(),
            without_dlc: Default::default(),
        };
        let local = LocalGame {
            game,
            path: "c/games/Game".into(),
            library: "c".into(),
        };
        let storage = Storage {
            libraries: vec![library("a", 1), library("b", 9), library("c", 3)],
            games: BTreeMap::from([(5, local)]),
        };
        let choose = |id, preferred: Option<&str>| {
            let library = storage.library_for(id, preferred.map(Path::new));
            library.map(|library| library.root.to_str().unwrap())
        };
        assert_eq!(choose(1, None), Some("b"));
        assert_eq!(choose(1, Some("a")), Some("a"));
        assert_eq!(choose(1, Some("unplugged")), Some("b"));
        assert_eq!(choose(5, Some("a")), Some("c"), "a game stays where it is");
        assert!(storage.installed(5).is_none());
        assert_eq!(Storage::default().library_for(1, None), None);
    }
}
