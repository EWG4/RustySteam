use super::{BROWSER_NOTE, format_bytes, readable_path};
use crate::pick::{self, Purpose};
use crate::state::{LoginStep, State};
use crate::theme::{self, BAD, GOOD, WARNING};
use crate::widgets;
use eframe::egui::{self, Color32, RichText, ScrollArea, Sense, Ui, vec2};
use rustysteam_app::backend::{Command, WebPage};
use rustysteam_app::logging::LogLine;
use rustysteam_friends::ConnectionState;
use rustysteam_library::desktop;
use rustysteam_library::managed::{LIBRARY_FOLDER, library_root};
use std::fmt::Write as _;
use std::path::PathBuf;
use tracing::Level;

/// Steam's names for content languages.
const LANGUAGES: &[&str] = &[
    "english",
    "arabic",
    "german",
    "french",
    "italian",
    "spanish",
    "latam",
    "portuguese",
    "brazilian",
    "russian",
    "polish",
    "czech",
    "ukrainian",
    "turkish",
    "japanese",
    "koreana",
    "schinese",
    "tchinese",
];

#[derive(Default)]
pub struct SettingsView {
    new_folder: String,
}

/// Turns the list of games of the official client on or off.
pub fn set_detection(state: &mut State, detect: bool) {
    state.settings.detect_steam = detect;
    state.settings_changed = true;
    state.send(Command::DetectSteam(detect));
}

impl SettingsView {
    pub fn show(&mut self, ui: &mut Ui, state: &mut State) {
        ui.heading("Settings");
        ui.add_space(6.0);
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            section(ui, "Library folders", |ui| self.libraries(ui, state));
            section(ui, "Downloads", |ui| downloads(ui, state));
            section(ui, "Interface and system", |ui| interface(ui, state));
            section(ui, "Account and security", |ui| account(ui, state));
            section(ui, "Diagnostics", |ui| diagnostics(ui, state));
            ui.label(theme::muted(concat!(
                "RustySteam ",
                env!("CARGO_PKG_VERSION"),
                ". Unofficial software, not affiliated with or endorsed by Valve Corporation."
            )));
        });
    }

    fn libraries(&mut self, ui: &mut Ui, state: &mut State) {
        let suggested = state
            .storage
            .library_for(0, state.settings.default_library.as_deref());
        let suggested = suggested.map(|library| library.root.clone());
        let mut folders = state.settings.library_folders.clone();
        let mut removed = None;
        for library in state.storage.libraries.clone() {
            ui.horizontal(|ui| {
                let is_default = suggested.as_ref() == Some(&library.root);
                let hint = "New games are installed here unless you choose another library";
                let radio = ui.radio(is_default, readable_path(&library.root));
                if radio.on_hover_text(hint).clicked() {
                    state.settings.default_library = Some(library.root.clone());
                    state.settings_changed = true;
                }
                ui.label(theme::muted(format!("{} free", format_bytes(library.free))));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let hint = "Only takes it off this list. No files are deleted.";
                    let remove = ui.add_enabled(folders.len() > 1, egui::Button::new("Remove"));
                    if remove.on_hover_text(hint).clicked() {
                        removed = Some(library.root.clone());
                    }
                    if ui.button("Open").clicked() {
                        state.send(Command::OpenFolder(library.root.clone()));
                    }
                });
            });
        }
        if let Some(root) = removed {
            folders.retain(|folder| library_root(folder) != root);
            set_folders(state, folders.clone());
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let input = egui::TextEdit::singleline(&mut self.new_folder)
                .hint_text(if cfg!(windows) {
                    r"D:\Games"
                } else {
                    "/home/me/games"
                })
                .margin(egui::Margin::symmetric(10, 7))
                .desired_width(360.0);
            ui.add(input);
            let folder = PathBuf::from(self.new_folder.trim());
            let hint = format!(
                "Games go to steamapps/common if it is one of Steam's library folders. Otherwise a \
                 folder named {LIBRARY_FOLDER} is created in it."
            );
            let button = ui.add_enabled(folder.is_absolute(), egui::Button::new("Add library"));
            if button.on_hover_text(hint).clicked() {
                if folder.is_dir() {
                    state.add_library(folder);
                    self.new_folder.clear();
                } else {
                    state.notice("This folder does not exist");
                }
            }
            if pick::SUPPORTED && ui.button("Browse…").clicked() {
                state.pick(ui.ctx(), Purpose::Library);
            }
        });
        ui.add_space(6.0);
        let mut detect = state.settings.detect_steam;
        let hint = "Reads the official client's list of games.";
        let label = "Also show games installed by the official Steam client";
        if widgets::toggle(ui, &mut detect, label, hint) {
            set_detection(state, detect);
        }
        let mut restart = state.settings.restart_steam;
        let hint = "Steam only finds new games when it starts. It is never restarted while a game \
                    is running, or if it would ask you to sign in again.";
        let label = "Restart Steam after games were installed or removed in its library";
        if widgets::toggle(ui, &mut restart, label, hint) {
            state.settings.restart_steam = restart;
            state.settings_changed = true;
            state.send(Command::RestartSteam(restart));
        }
    }
}

fn set_folders(state: &mut State, folders: Vec<PathBuf>) {
    state.settings.library_folders.clone_from(&folders);
    state.settings_changed = true;
    state.send(Command::SetLibraryFolders(folders));
}

fn section(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui)) {
    theme::card().inner_margin(20).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(theme::title(title, 18.0));
        ui.add_space(4.0);
        content(ui);
    });
    ui.add_space(8.0);
}

fn downloads(ui: &mut Ui, state: &mut State) {
    ui.horizontal(|ui| {
        ui.label("Game language");
        egui::ComboBox::from_id_salt("language")
            .selected_text(state.settings.language.as_str())
            .show_ui(ui, |ui| {
                for language in LANGUAGES {
                    let choice = (*language).to_owned();
                    state.settings_changed |= ui
                        .selectable_value(&mut state.settings.language, choice, *language)
                        .changed();
                }
            });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            super::downloads::limits(ui, state);
        });
    });
    ui.add_space(4.0);
    let hint = "Downloads installers such as Visual C++ into the game's folder. They are only run \
                when you ask for it.";
    let label = "Also download shared components that games ask for";
    let with_components = &mut state.settings.with_components;
    state.settings_changed |= widgets::toggle(ui, with_components, label, hint);
    let hint = "Otherwise, games with a new version are marked and you decide.";
    let label = "Install new versions of games by themselves";
    let auto_update = &mut state.settings.auto_update;
    state.settings_changed |= widgets::toggle(ui, auto_update, label, hint);
    let hint = "Deletes downloaded covers and screenshots. They are fetched again when needed.";
    if ui
        .button("Clear picture cache")
        .on_hover_text(hint)
        .clicked()
    {
        state.send(Command::ClearCache);
    }
}

fn interface(ui: &mut Ui, state: &mut State) {
    let settings = &mut state.settings;
    let background = if cfg!(target_os = "linux") {
        "Minimize instead of quitting when the window is closed"
    } else {
        "Keep running in the tray when the window is closed"
    };
    let mut changed = widgets::toggle(ui, &mut settings.run_in_background, background, "");
    changed |= widgets::toggle(ui, &mut settings.animations, "Animations", "");
    let mut autostart = None;
    if desktop::SUPPORTED {
        let hint = "Starts in the tray, without a window.";
        let label = "Start together with the computer";
        if widgets::toggle(ui, &mut settings.autostart, label, hint) {
            autostart = Some(settings.autostart);
            changed = true;
        }
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label("Colour");
        for (index, (name, color, fill)) in theme::ACCENTS.into_iter().enumerate() {
            let (rect, response) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
            let response = widgets::clickable(response, name).on_hover_text(name);
            let grow = widgets::glow(ui, &response) * 2.0;
            ui.painter().circle_filled(rect.center(), 11.0 + grow, fill);
            if settings.accent == index {
                let ring = egui::Stroke::new(2.5, color);
                ui.painter().circle_stroke(rect.center(), 15.0, ring);
            }
            if response.clicked() {
                settings.accent = index;
                changed = true;
            }
        }
    });
    ui.horizontal(|ui| {
        ui.label("Size of the interface");
        for scale in [0.85, 1.0, 1.15, 1.3, 1.5] {
            let selected = (settings.scale - scale).abs() < 0.01;
            let label = format!("{:.0} %", scale * 100.0);
            if ui.selectable_label(selected, label).clicked() {
                settings.scale = scale;
                changed = true;
            }
        }
    });
    state.settings_changed |= changed;
    if let Some(on) = autostart {
        state.send(Command::SetAutostart(on));
    }
    ui.add_space(4.0);
    if ui.button("Keyboard shortcuts").clicked() {
        state.dialog = Some(crate::state::Dialog::Shortcuts);
    }
}

fn account(ui: &mut Ui, state: &mut State) {
    let LoginStep::SignedIn { account } = &state.login else {
        ui.label(theme::muted("You are not signed in."));
        if ui.button("Sign in").clicked() {
            state.guest = false;
            state.go_to = Some(crate::state::Tab::Library);
        }
        return;
    };
    let account = account.clone();
    egui::Grid::new("session")
        .num_columns(2)
        .spacing([24.0, 6.0])
        .show(ui, |ui| {
            let mut fact = |label: &str, value: &str| {
                ui.label(theme::muted(label));
                ui.label(value);
                ui.end_row();
            };
            fact("Account", &account);
            let connection = match state.connection {
                ConnectionState::Online => "Connected to Steam",
                _ => "Not connected",
            };
            fact("Session", connection);
            if let Some(country) = &state.account.country {
                fact("Store country", country);
            }
            let storage = if state.remembers_login {
                "Credential store of the operating system"
            } else {
                "Memory only"
            };
            fact("Login token", storage);
        });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let hint = "Deletes the saved login token from this computer";
        let label = "Clear saved session and sign out";
        if ui.button(label).on_hover_text(hint).clicked() {
            state.send(Command::SignOut);
        }
        let label = "Manage authorized devices";
        if ui.button(label).on_hover_text(BROWSER_NOTE).clicked() {
            state.open_web(WebPage::Devices);
        }
    });
}

fn diagnostics(ui: &mut Ui, state: &mut State) {
    let lines = state.logs.snapshot();
    ui.horizontal(|ui| {
        let hint = "Tokens and passwords are removed. Check the text before you publish it.";
        if ui.button("Copy diagnostics").on_hover_text(hint).clicked() {
            ui.ctx().copy_text(report(state, &lines));
            state.notice("Diagnostics copied");
        }
        ui.label(theme::muted("Credentials are never written to this log."));
    });
    log(ui, &lines);
}

/// System and log, without anything that identifies the account.
fn report(state: &State, lines: &[LogLine]) -> String {
    let mut text = format!(
        "RustySteam {} on {} ({})\nLibraries: {}, managed games: {}, Steam detection: {}\n\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        state.storage.libraries.len(),
        state.storage.games.len(),
        state.settings.detect_steam,
    );
    for line in lines {
        let (time, level, target) = (line.time, line.level, line.target);
        // Writing to a string cannot fail.
        let _ = writeln!(text, "{time:9.3} {level:5} {target}: {}", line.text);
    }
    text
}

fn log(ui: &mut Ui, lines: &[LogLine]) {
    let height = ui.text_style_height(&egui::TextStyle::Monospace);
    egui::Frame::new()
        .fill(theme::SIDEBAR)
        .corner_radius(8)
        .inner_margin(10)
        .show(ui, |ui| {
            ScrollArea::both()
                .id_salt("log")
                .max_height(220.0)
                .auto_shrink([false, true])
                .stick_to_bottom(true)
                .show_rows(ui, height, lines.len(), |ui, range| {
                    for line in &lines[range] {
                        let color = match line.level {
                            Level::ERROR => BAD,
                            Level::WARN => WARNING,
                            Level::INFO => GOOD,
                            _ => Color32::GRAY,
                        };
                        ui.horizontal(|ui| {
                            ui.monospace(format!("{:9.3}", line.time));
                            let level = RichText::new(format!("{:5}", line.level));
                            ui.label(level.monospace().color(color));
                            let text = format!("{}: {}", line.target, line.text);
                            ui.add(egui::Label::new(RichText::new(text).monospace()).extend());
                        });
                    }
                });
        });
}
