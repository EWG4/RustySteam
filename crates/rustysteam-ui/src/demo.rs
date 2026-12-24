//! Sample data for `--demo`: shows the interface without an account, for screenshots that
//! contain nothing personal. The store works for real; everything else is ignored.

use crate::state::State;
use rustysteam_app::backend::{Command, DownloadStatus, DownloadUpdate, Event};
use rustysteam_app::settings::Settings;
use rustysteam_app::storage::{LibraryInfo, LocalGame, Storage};
use rustysteam_cdn::{Phase, Progress};
use rustysteam_friends::{
    ChatMessage, ConnectionState, Friend, FriendsEvent, PersonaState, Relationship,
};
use rustysteam_library::account::{AccountInfo, Playtime, Progress as Achieved};
use rustysteam_library::managed::GameState;
use rustysteam_library::{AppInfo, AppMetadata, Compatibility, LaunchOption, ManagedGame};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const GAMES: &[(u32, &str)] = &[
    (620, "Portal 2"),
    (220, "Half-Life 2"),
    (400, "Portal"),
    (413150, "Stardew Valley"),
    (105600, "Terraria"),
    (367520, "Hollow Knight"),
    (504230, "Celeste"),
    (1145360, "Hades"),
    (322330, "Don't Starve Together"),
    (548430, "Deep Rock Galactic"),
    (427520, "Factorio"),
    (294100, "RimWorld"),
    (264710, "Subnautica"),
    (588650, "Dead Cells"),
];

pub fn settings() -> Settings {
    let mut settings = Settings::default();
    settings.library_folders.clear();
    settings.favorites.extend([620, 413150]);
    settings
}

/// Whether a command may be passed on: only what reads the public store.
pub fn is_allowed(command: &Command) -> bool {
    matches!(
        command,
        Command::LoadStorefront
            | Command::SearchStore(_)
            | Command::LoadStorePage(_)
            | Command::LoadCategories
            | Command::Browse(_)
            | Command::LoadNews(_)
            | Command::LoadListings(_)
    )
}

/// Whether an event may be shown: only answers to those commands.
pub fn is_welcome(event: &Event) -> bool {
    matches!(
        event,
        Event::Storefront(_)
            | Event::SearchResults { .. }
            | Event::StorePage { .. }
            | Event::Categories(_)
            | Event::BrowseResults { .. }
            | Event::News(_)
            | Event::Listings(_)
    )
}

fn app(id: u32, name: &str) -> Option<AppMetadata> {
    let text = format!(
        r#""appinfo" {{ "common" {{ "name" "{name}" "type" "Game" }}
            "depots" {{ "branches" {{ "public" {{ "buildid" "2" }} }} }} }}"#
    );
    let info = AppInfo::from_buffer(id, 0, text.as_bytes()).ok()?;
    Some(AppMetadata::from_app_info(&info))
}

fn storage() -> Storage {
    let root = PathBuf::from(r"D:\Games\RustySteamLibrary");
    let mut storage = Storage {
        libraries: vec![LibraryInfo {
            root: root.clone(),
            free: 412_000_000_000,
        }],
        games: BTreeMap::new(),
    };
    for (index, (id, name)) in GAMES.iter().enumerate().take(6) {
        let install_dir = name.replace([':', '\''], "");
        let game = ManagedGame {
            name: (*name).to_owned(),
            install_dir: install_dir.clone(),
            state: GameState::Installed,
            build_id: if index == 3 { 1 } else { 2 },
            size: 1_700_000_000 * (index as u64 + 1),
            depots: Vec::new(),
            language: "english".into(),
            installed_at: 0,
            last_played: 0,
            seconds_played: 0,
            launch: vec![LaunchOption {
                executable: "game.exe".into(),
                arguments: String::new(),
                working_dir: String::new(),
                description: String::new(),
            }],
            uses_vac: false,
            branch: None,
        };
        let path = root.join("games").join(install_dir);
        let library = root.clone();
        storage.games.insert(
            *id,
            LocalGame {
                game,
                path,
                library,
            },
        );
    }
    storage
}

fn friend(steam_id: u64, name: &str, state: PersonaState, game: &str) -> Friend {
    Friend {
        steam_id,
        relationship: Relationship::Friend,
        name: name.into(),
        state,
        game_id: u64::from(!game.is_empty()),
        game_name: game.into(),
        avatar: None,
    }
}

fn download(app_id: u32, name: &str, status: DownloadStatus, done: u64) -> DownloadUpdate {
    let running = status == DownloadStatus::Running;
    DownloadUpdate {
        app_id,
        name: name.into(),
        build_id: running.then_some(2),
        depot_id: running.then_some(app_id + 1),
        status,
        progress: Progress {
            phase: Phase::Downloading,
            bytes_done: done,
            bytes_total: 8_000_000_000,
            speed: if running { 41_500_000 } else { 0 },
            disk_speed: if running { 63_200_000 } else { 0 },
            eta: running.then_some(Duration::from_secs(130)),
            active: 8,
            ..Progress::default()
        },
    }
}

pub fn fill(state: &mut State) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let owned = GAMES.iter().filter_map(|(id, name)| app(*id, name));
    let playtimes = GAMES.iter().enumerate().map(|(index, (id, _))| {
        let index = index as u32;
        let played = Playtime {
            minutes: (index * 7919) % 5200,
            minutes_two_weeks: if index < 3 { 95 * (index + 1) } else { 0 },
            last_played: now - u64::from(index) * 90_000 - 7_000,
        };
        (*id, played)
    });
    let achieved = |unlocked, total| Achieved { unlocked, total };
    let mut events = vec![
        Event::SignedIn {
            account: "demo_user".into(),
        },
        Event::Connection(ConnectionState::Online),
        Event::Account(AccountInfo {
            country: Some("US".into()),
            wallet: Some("$12.50".into()),
        }),
        Event::Owned(owned.collect()),
        Event::Storage(storage()),
        Event::Playtimes(playtimes.collect()),
        Event::Progress(HashMap::from([
            (620, achieved(34, 51)),
            (367520, achieved(21, 63)),
        ])),
        Event::Compatibility(HashMap::from([
            (105600, Compatibility::Direct),
            (413150, Compatibility::Direct),
            (620, Compatibility::Steam("bin/steam_api.dll".into())),
        ])),
        Event::Friends(FriendsEvent::Roster(vec![
            friend(1, "Alice", PersonaState::Online, "Portal 2"),
            friend(2, "Bruno", PersonaState::Online, ""),
            friend(3, "Chen", PersonaState::Away, ""),
            friend(4, "Dana", PersonaState::Offline, ""),
        ])),
        Event::Download(download(
            548430,
            "Deep Rock Galactic",
            DownloadStatus::Running,
            0,
        )),
        Event::Download(download(427520, "Factorio", DownloadStatus::Waiting, 0)),
        Event::Download(download(264710, "Subnautica", DownloadStatus::Waiting, 0)),
    ];
    for (outgoing, text, age) in [
        (false, "Hey, are you up for some co-op tonight?", 900),
        (true, "Sure, around eight?", 700),
        (false, "Perfect. I'll set up the server.", 60),
    ] {
        events.push(Event::Friends(FriendsEvent::Message(ChatMessage {
            friend: 2,
            outgoing,
            text: text.into(),
            timestamp: (now - age) as u32,
            ordinal: 0,
        })));
    }
    for step in 1..=60_u64 {
        let mut update = download(548430, "Deep Rock Galactic", DownloadStatus::Running, 0);
        update.progress.bytes_done = 2_400_000_000 + step * 20_000_000;
        update.progress.speed = 34_000_000 + (step * 7_919 % 17) * 900_000;
        update.progress.disk_speed = 52_000_000 + (step * 104_729 % 13) * 1_500_000;
        events.push(Event::Download(update));
    }
    for event in events {
        state.apply(event, 0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustysteam_app::logging::LogBuffer;

    #[test]
    fn sample_data_is_complete_and_harmless() {
        let mut state = State::new(settings(), LogBuffer::default());
        fill(&mut state);
        assert!(state.is_signed_in() && state.has_update(413150));
        assert_eq!(state.owned.len(), GAMES.len());
        assert_eq!(state.unread_messages(), 2);
        assert!(!is_allowed(&Command::SignOut));
        assert!(!is_allowed(&Command::PlayInSteam(620)));
    }
}
