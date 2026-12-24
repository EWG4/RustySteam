//! Running games as child processes.

use super::{Event, Installs, Internal, UiSender, lock, unix_time};
use rustysteam_library::LaunchOption;
use rustysteam_library::launch::{self, Compatibility};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::process::Child;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::task::spawn_blocking;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

const CHECK_INTERVAL: Duration = Duration::from_millis(500);

pub struct PlayRequest {
    pub app_id: u32,
    pub program: Program,
    /// Arguments the user has added.
    pub arguments: String,
}

pub enum Program {
    /// A game from Steam.
    Game {
        folder: PathBuf,
        option: LaunchOption,
        uses_vac: bool,
    },
    /// Something the user has added to the library.
    Own(PathBuf),
}

/// Games that were started and have not ended yet.
#[derive(Clone)]
pub struct Sessions {
    running: Arc<Mutex<HashMap<u32, CancellationToken>>>,
    ui: UiSender,
    installs: Installs,
    internal: mpsc::Sender<Internal>,
    /// Ends the observation, not the games.
    cancel: CancellationToken,
}

impl Sessions {
    pub fn new(
        ui: UiSender,
        installs: Installs,
        internal: mpsc::Sender<Internal>,
        cancel: CancellationToken,
    ) -> Self {
        Self {
            running: Arc::default(),
            ui,
            installs,
            internal,
            cancel,
        }
    }

    pub fn start(&self, request: PlayRequest) {
        let app_id = request.app_id;
        let stop = CancellationToken::new();
        {
            let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
            if running.contains_key(&app_id) {
                return;
            }
            running.insert(app_id, stop.clone());
        }
        let sessions = self.clone();
        tokio::spawn(async move {
            match spawn_blocking(move || spawn(&request, launch::steam_is_ready())).await {
                Ok(Ok(child)) => {
                    info!(app_id, "game started");
                    sessions.report().await;
                    sessions.observe(app_id, child, stop).await;
                }
                Ok(Err(Obstacle::SteamNotReady)) => {
                    sessions.ui.send(Event::SteamNotReady { app_id }).await;
                }
                Ok(Err(Obstacle::Other(reason))) => sessions.ui.notice(reason).await,
                Err(error) => warn!(app_id, %error, "starting failed"),
            }
            sessions
                .running
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&app_id);
            sessions.report().await;
        });
    }

    pub fn are_running(&self) -> bool {
        let running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        !running.is_empty()
    }

    /// Ends a game without asking it to save.
    pub fn stop(&self, app_id: u32) {
        let running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(stop) = running.get(&app_id) {
            stop.cancel();
        }
    }

    async fn report(&self) {
        let running: BTreeSet<_> = {
            let running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
            running.keys().copied().collect()
        };
        self.ui.send(Event::Running(running)).await;
    }

    async fn observe(&self, app_id: u32, mut child: Child, stop: CancellationToken) {
        let started = Instant::now();
        let mut ticker = tokio::time::interval(CHECK_INTERVAL);
        loop {
            tokio::select! {
                _ = self.cancel.cancelled() => break,
                _ = stop.cancelled() => {
                    if let Err(error) = child.kill() {
                        warn!(app_id, %error, "could not stop the game");
                    }
                    let _ = child.try_wait();
                    break;
                }
                _ = ticker.tick() => {
                    if !matches!(child.try_wait(), Ok(None)) {
                        break;
                    }
                }
            }
        }
        let seconds = started.elapsed().as_secs();
        info!(app_id, seconds, "game ended");
        self.ui.send(Event::Played { app_id, seconds }).await;
        let installs = Arc::clone(&self.installs);
        let save = move || {
            let mut libraries = lock(&installs);
            match libraries.of(app_id) {
                Ok(library) => library.played(app_id, seconds, unix_time()),
                // Installed by the official client, which keeps its own statistics.
                Err(_) => Ok(()),
            }
        };
        if let Ok(Err(error)) = spawn_blocking(save).await {
            warn!(app_id, %error, "could not save the time played");
        }
        let _ = self.internal.send(Internal::LibraryChanged).await;
    }
}

/// Why a game was not started.
#[derive(Debug, PartialEq, Eq)]
enum Obstacle {
    /// It needs the official client, which is closed or not signed in.
    SteamNotReady,
    Other(String),
}

fn spawn(request: &PlayRequest, steam_is_ready: Option<bool>) -> Result<Child, Obstacle> {
    let (folder, option, uses_vac) = match &request.program {
        Program::Own(program) => {
            return launch::start_program(request.app_id, program, &request.arguments)
                .map_err(|error| Obstacle::Other(error.to_string()));
        }
        Program::Game {
            folder,
            option,
            uses_vac,
        } => (folder, option, *uses_vac),
    };
    let needs = launch::compatibility(folder, uses_vac).map_err(|error| {
        Obstacle::Other(format!("Could not look through the game's files: {error}"))
    })?;
    let uses_steamworks = match needs {
        Compatibility::AntiCheat(service) => {
            let reason = format!("This game uses {service} and must be started by Steam");
            return Err(Obstacle::Other(reason));
        }
        Compatibility::Steam(_) if steam_is_ready == Some(false) => {
            return Err(Obstacle::SteamNotReady);
        }
        Compatibility::Steam(_) => true,
        Compatibility::Direct => false,
    };
    launch::start(
        request.app_id,
        folder,
        option,
        &request.arguments,
        uses_steamworks,
    )
    .map_err(|error| Obstacle::Other(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn own_programs_are_started_without_steam() {
        // This test itself is a program that everybody has.
        let request = PlayRequest {
            app_id: 1 << 31,
            program: Program::Own(std::env::current_exe().unwrap()),
            arguments: "--list".into(),
        };
        let mut child = spawn(&request, Some(false)).unwrap();
        assert!(child.wait().unwrap().success());
        let program = Program::Own("missing/program".into());
        let request = PlayRequest { program, ..request };
        assert!(matches!(
            spawn(&request, Some(false)),
            Err(Obstacle::Other(_))
        ));
    }

    #[test]
    fn games_that_need_steam_are_not_started() {
        let dir = tempfile::tempdir().unwrap();
        let request = PlayRequest {
            app_id: 1,
            program: Program::Game {
                folder: dir.path().to_owned(),
                option: LaunchOption {
                    executable: "missing.exe".into(),
                    arguments: String::new(),
                    working_dir: String::new(),
                    description: String::new(),
                },
                uses_vac: false,
            },
            arguments: String::new(),
        };
        let refused = |request: &PlayRequest, ready, text: &str| match spawn(request, Some(ready)) {
            Err(Obstacle::Other(reason)) => reason.contains(text),
            _ => false,
        };
        assert!(
            refused(&request, false, "could not launch"),
            "Steam is not needed"
        );
        fs::write(dir.path().join("steam_api64.dll"), b"").unwrap();
        assert_eq!(
            spawn(&request, Some(false)).unwrap_err(),
            Obstacle::SteamNotReady
        );
        assert!(refused(&request, true, "could not launch"));
        fs::create_dir(dir.path().join("BattlEye")).unwrap();
        assert!(refused(&request, true, "BattlEye"));
    }
}
