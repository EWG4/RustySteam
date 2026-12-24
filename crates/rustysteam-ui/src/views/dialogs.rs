//! Questions that must be answered before anything else.

use super::{format_bytes, readable_path};
use crate::images::Images;
use crate::pick::{self, Purpose};
use crate::state::{Dialog, Remote, State, Tab};
use crate::theme::{self, BAD, WARNING};
use crate::widgets;
use eframe::egui::{self, Color32, Context, Id, Modal, RichText, Ui, vec2};
use rustysteam_app::backend::{Answer as Found, Command, Query, WebPage};
use rustysteam_app::settings::{Collection, FIRST_OWN_ID, OwnGame};
use rustysteam_friends::{Friend, FriendsCommand, Relationship};
use rustysteam_library::Compatibility;
use rustysteam_store::Artwork;
use std::collections::BTreeSet;

const WIDTH: f32 = 480.0;

pub fn show(context: &Context, state: &mut State, images: &mut Images) {
    let Some(mut dialog) = state.dialog.take() else {
        return;
    };
    let frame = theme::card().inner_margin(24);
    let response = Modal::new(Id::unique("dialog"))
        .frame(frame)
        .show(context, |ui| {
            ui.set_width(WIDTH);
            match &mut dialog {
                Dialog::Install { app_id, library } => install(ui, state, *app_id, library),
                Dialog::Uninstall {
                    plan,
                    include_extra,
                } => uninstall(ui, state, plan, include_extra),
                Dialog::NeedsSteam { app_id } => needs_steam(ui, state, *app_id),
                Dialog::LaunchOptions {
                    app_id,
                    program,
                    arguments,
                } => launch_options(ui, state, *app_id, program, arguments),
                Dialog::Versions {
                    app_id,
                    branch,
                    without_dlc,
                } => versions(ui, state, *app_id, branch, without_dlc),
                Dialog::Components { app_id } => components(ui, state, *app_id),
                Dialog::NewCollection { app_id, name } => new_collection(ui, state, *app_id, name),
                Dialog::OwnGame(game) => own_game(ui, state, game),
                Dialog::AddFriend { text, asked } => add_friend(ui, state, images, text, asked),
                Dialog::Person(id) => person(ui, state, images, *id),
                Dialog::RemoveFriend(id) => remove_friend(ui, state, *id),
                Dialog::Shortcuts => shortcuts(ui),
            }
        });
    // An answer may have opened another dialog.
    if !response.inner && !response.should_close() && state.dialog.is_none() {
        state.dialog = Some(dialog);
    }
}

fn text(ui: &mut Ui, text: impl Into<RichText>) {
    ui.add(egui::Label::new(text.into()).wrap());
}

enum Answer {
    Open,
    Cancel,
    Confirm,
}

/// Cancel and one action, at the right.
fn buttons(ui: &mut Ui, action: &str, fill: Color32, enabled: bool) -> Answer {
    let mut answer = Answer::Open;
    ui.add_space(8.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let button = egui::Button::new(RichText::new(action).color(Color32::WHITE))
            .fill(fill)
            .min_size(vec2(96.0, 36.0));
        if ui.add_enabled(enabled, button).clicked() {
            answer = Answer::Confirm;
        }
        let cancel = egui::Button::new("Cancel").min_size(vec2(84.0, 36.0));
        if ui.add(cancel).clicked() {
            answer = Answer::Cancel;
        }
    });
    answer
}

/// All of these return whether the dialog is done.
fn install(
    ui: &mut Ui,
    state: &mut State,
    app_id: u32,
    chosen: &mut Option<std::path::PathBuf>,
) -> bool {
    ui.label(theme::title(
        format!("Install {}", state.name_of(app_id)),
        19.0,
    ));
    if state.storage.libraries.is_empty() {
        text(ui, "There is no library folder. Add one in the settings.");
        return !matches!(buttons(ui, "OK", theme::accent_fill(), true), Answer::Open);
    }
    ui.label(theme::muted("Choose a library:"));
    for library in &state.storage.libraries {
        let label = format!(
            "{}\n{} free",
            readable_path(&library.root),
            format_bytes(library.free)
        );
        ui.radio_value(chosen, Some(library.root.clone()), label);
    }
    ui.add_space(4.0);
    text(
        ui,
        theme::muted(
            "The size is checked against the free space before anything is written. Extra \
             components that some games expect, such as Visual C++, are downloaded with the game. You \
             can run their installers later under More.",
        )
        .size(12.5),
    );
    match buttons(ui, "Install", theme::accent_fill(), chosen.is_some()) {
        Answer::Open => false,
        Answer::Cancel => true,
        Answer::Confirm => {
            state.download(app_id, chosen.clone());
            true
        }
    }
}

fn uninstall(
    ui: &mut Ui,
    state: &mut State,
    plan: &rustysteam_library::managed::RemovalPlan,
    include_extra: &mut bool,
) -> bool {
    ui.label(theme::title(format!("Uninstall {}?", plan.name), 19.0));
    text(
        ui,
        "This permanently deletes the game's files in this folder:",
    );
    egui::Frame::new()
        .fill(theme::SIDEBAR)
        .corner_radius(8)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            text(ui, RichText::new(readable_path(&plan.path)).monospace());
        });
    let extra = if *include_extra { plan.extra_bytes } else { 0 };
    ui.label(format!(
        "{} will be freed.",
        format_bytes(plan.bytes + extra)
    ));
    if plan.extra_files > 0 {
        let label = format!(
            "Also delete {} files added later ({}): saves, settings, mods",
            plan.extra_files,
            format_bytes(plan.extra_bytes)
        );
        ui.checkbox(include_extra, label);
    }
    match buttons(ui, "Uninstall", BAD.gamma_multiply(0.7), true) {
        Answer::Open => false,
        Answer::Cancel => true,
        Answer::Confirm => {
            state.send(Command::Uninstall {
                app_id: plan.app_id,
                include_extra: *include_extra,
            });
            true
        }
    }
}

fn needs_steam(ui: &mut Ui, state: &mut State, app_id: u32) -> bool {
    let name = state.name_of(app_id);
    ui.label(theme::title(format!("{name} requires Steam"), 19.0));
    let needs = state.needs(app_id);
    let anti_cheat = matches!(needs, Some(Compatibility::AntiCheat(_)));
    if let Some(Compatibility::AntiCheat(service)) = &needs {
        text(
            ui,
            format!("It uses {service}. RustySteam does not start such games itself."),
        );
        let warning = "The Steam client does not know about games installed by RustySteam. If you \
                       start it there, Steam may want to install its own copy.";
        text(ui, RichText::new(warning).color(WARNING));
    } else {
        text(
            ui,
            "This game only runs while the official Steam client is open and signed in to the \
             account that owns it. Open Steam, wait until it is signed in, then press Play again.",
        );
    }
    ui.add_space(8.0);
    let mut done = false;
    ui.horizontal(|ui| {
        let (label, command) = if anti_cheat {
            ("Start through Steam", Command::PlayInSteam(app_id))
        } else {
            ("Open Steam", Command::OpenSteam)
        };
        let steam = egui::Button::new(RichText::new(label).color(Color32::WHITE));
        if ui
            .add(steam.fill(theme::accent_fill()).min_size(vec2(120.0, 36.0)))
            .clicked()
        {
            state.send(command);
            done = true;
        }
        let cancel = egui::Button::new("Cancel").min_size(vec2(84.0, 36.0));
        done |= ui.add(cancel).clicked();
    });
    done
}

fn launch_options(
    ui: &mut Ui,
    state: &mut State,
    app_id: u32,
    program: &mut String,
    arguments: &mut String,
) -> bool {
    ui.label(theme::title("Launch options", 19.0));
    ui.label(theme::muted(state.name_of(app_id)));
    let local = state.storage.games.get(&app_id);
    let mut choices = local.map(|local| local.game.launch.clone());
    if choices.as_ref().is_none_or(Vec::is_empty) {
        choices = state.owned_app(app_id).map(|app| app.launch.clone());
    }
    let choices = choices.unwrap_or_default();
    let label = ui.label("Program, relative to the game's folder");
    let hint = choices
        .first()
        .map_or("bin/game.exe", |option| option.executable.as_str());
    ui.add(field(program, hint)).labelled_by(label.id);
    if choices.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            for option in &choices {
                let label = match option.description.as_str() {
                    "" => &option.executable,
                    description => description,
                };
                if ui.small_button(label).clicked() {
                    program.clone_from(&option.executable);
                    arguments.clone_from(&option.arguments);
                }
            }
        });
    }
    ui.label(theme::muted("Leave this empty to use what the publisher has chosen.").size(12.5));
    let label = ui.label("Additional arguments");
    ui.add(field(arguments, "-windowed")).labelled_by(label.id);
    match buttons(ui, "Save", theme::accent_fill(), true) {
        Answer::Open => false,
        Answer::Cancel => true,
        Answer::Confirm => {
            for (map, text) in [
                (&mut state.settings.programs, &*program),
                (&mut state.settings.launch_options, &*arguments),
            ] {
                match text.trim() {
                    "" => map.remove(&app_id),
                    text => map.insert(app_id, text.to_owned()),
                };
            }
            state.settings_changed = true;
            true
        }
    }
}

fn field<'a>(text: &'a mut String, hint: &str) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(text)
        .hint_text(hint.to_owned())
        .margin(egui::Margin::symmetric(10, 8))
        .desired_width(f32::INFINITY)
}

fn versions(
    ui: &mut Ui,
    state: &mut State,
    app_id: u32,
    branch: &mut Option<String>,
    without_dlc: &mut BTreeSet<u32>,
) -> bool {
    ui.label(theme::title("Version and DLC", 19.0));
    ui.label(theme::muted(state.name_of(app_id)));
    let Some(app) = state.owned_app(app_id).cloned() else {
        text(ui, "Your account does not own this game.");
        return !matches!(buttons(ui, "OK", theme::accent_fill(), true), Answer::Open);
    };
    egui::ScrollArea::vertical()
        .max_height(360.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(theme::title("Version", 15.0));
            ui.radio_value(branch, None, "Public version");
            for entry in &app.branches {
                let mut label = entry.name.clone();
                if !entry.description.is_empty() {
                    label += &format!(": {}", entry.description);
                }
                let choice = egui::RadioButton::new(branch.as_ref() == Some(&entry.name), label);
                let response = ui.add_enabled(!entry.locked, choice);
                let response =
                    response.on_disabled_hover_text("Needs a password from the publisher");
                if response.clicked() {
                    *branch = Some(entry.name.clone());
                }
            }
            if app.branches.is_empty() {
                ui.label(theme::muted("There are no betas."));
            }
            ui.add_space(6.0);
            ui.label(theme::title("DLC", 15.0));
            let owned: Vec<_> = app
                .dlc
                .iter()
                .filter(|id| state.owned_app(**id).is_some())
                .copied()
                .collect();
            for id in &owned {
                let mut wanted = !without_dlc.contains(id);
                if ui.checkbox(&mut wanted, state.name_of(*id)).changed() {
                    if wanted {
                        without_dlc.remove(id);
                    } else {
                        without_dlc.insert(*id);
                    }
                }
            }
            if owned.is_empty() {
                ui.label(theme::muted("You own no DLC with files of its own."));
            }
        });
    let installed = state
        .installed(app_id)
        .is_some_and(|installed| installed.managed);
    let action = if installed { "Save and update" } else { "Save" };
    match buttons(ui, action, theme::accent_fill(), true) {
        Answer::Open => false,
        Answer::Cancel => true,
        Answer::Confirm => {
            match branch.take() {
                Some(name) => state.settings.branches.insert(app_id, name),
                None => state.settings.branches.remove(&app_id),
            };
            if without_dlc.is_empty() {
                state.settings.without_dlc.remove(&app_id);
            } else {
                let chosen = std::mem::take(without_dlc);
                state.settings.without_dlc.insert(app_id, chosen);
            }
            state.settings_changed = true;
            state.library_revision += 1;
            if installed {
                state.download(app_id, None);
            }
            true
        }
    }
}

fn components(ui: &mut Ui, state: &mut State, app_id: u32) -> bool {
    ui.label(theme::title("Additional components", 19.0));
    ui.label(theme::muted(state.name_of(app_id)));
    text(
        ui,
        "These installers came with the game. Run one if the game does not start or reports a \
         missing file. Windows will ask for permission.",
    );
    let folder = state.installed(app_id).map(|installed| installed.path);
    match (state.installers.get(&app_id).cloned(), folder) {
        (Some(installers), Some(folder)) => {
            for installer in installers {
                ui.horizontal(|ui| {
                    ui.label(&installer.name);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let hint = installer.program.display().to_string();
                        if ui.button("Run").on_hover_text(hint).clicked() {
                            state.send(Command::OpenInstaller {
                                folder: folder.clone(),
                                installer: installer.clone(),
                            });
                        }
                    });
                });
            }
        }
        _ => {
            ui.spinner();
        }
    }
    ui.add_space(8.0);
    ui.button("Close").clicked()
}

fn new_collection(ui: &mut Ui, state: &mut State, app_id: u32, name: &mut String) -> bool {
    ui.label(theme::title("New collection", 19.0));
    ui.add(field(name, "Name").char_limit(60));
    let title = name.trim().to_owned();
    let taken = state.settings.collections.iter();
    let taken = taken.clone().any(|collection| collection.name == title);
    if taken {
        ui.colored_label(WARNING, "There is a collection with this name already.");
    }
    match buttons(
        ui,
        "Create",
        theme::accent_fill(),
        !title.is_empty() && !taken,
    ) {
        Answer::Open => false,
        Answer::Cancel => true,
        Answer::Confirm => {
            state.settings.collections.push(Collection {
                name: title,
                apps: [app_id].into(),
            });
            state.settings_changed = true;
            state.library_revision += 1;
            true
        }
    }
}

fn own_game(ui: &mut Ui, state: &mut State, game: &mut OwnGame) -> bool {
    let is_new = game.id < FIRST_OWN_ID;
    ui.label(theme::title(
        if is_new { "Add a game" } else { "Edit" },
        19.0,
    ));
    text(
        ui,
        theme::muted(
            "Any program on this computer can be in your library, with playtime, notes and \
             collections. Steam is not needed.",
        ),
    );
    let label = ui.label("Name");
    ui.add(field(&mut game.name, "My game").char_limit(120))
        .labelled_by(label.id);
    let label = ui.label("Program");
    let mut path = readable_path(&game.program);
    ui.horizontal(|ui| {
        let width = if pick::SUPPORTED {
            WIDTH - 110.0
        } else {
            WIDTH
        };
        let hint = if cfg!(windows) {
            r"D:\Games\game.exe"
        } else {
            "/home/me/games/game"
        };
        let input = field(&mut path, hint).desired_width(width - 20.0);
        if ui.add(input).labelled_by(label.id).changed() {
            game.program = path.trim().trim_matches('"').into();
        }
        if pick::SUPPORTED && ui.button("Browse…").clicked() {
            state.pick(ui.ctx(), Purpose::Program);
        }
    });
    let label = ui.label("Arguments");
    ui.add(field(&mut game.arguments, "-windowed"))
        .labelled_by(label.id);
    let exists = game.program.is_absolute() && game.program.is_file();
    if !exists && !game.program.as_os_str().is_empty() {
        ui.colored_label(WARNING, "There is no such file.");
    }
    let ready = exists && !game.name.trim().is_empty();
    let action = if is_new { "Add" } else { "Save" };
    match buttons(ui, action, theme::accent_fill(), ready) {
        Answer::Open => false,
        Answer::Cancel => true,
        Answer::Confirm => {
            game.name = game.name.trim().to_owned();
            state.save_own_game(std::mem::take(game));
            true
        }
    }
}

fn add_friend(
    ui: &mut Ui,
    state: &mut State,
    images: &mut Images,
    entered: &mut String,
    asked: &mut Option<String>,
) -> bool {
    ui.label(theme::title("Add a friend", 19.0));
    // Says what the own friend code is.
    state.ask(&Query::Profile);
    if let Some(own) = super::community::own_id(state) {
        ui.horizontal(|ui| {
            // The lower half of the Steam ID.
            let code = (own as u32).to_string();
            ui.label(theme::muted("Your friend code"));
            ui.label(theme::title(&code, 15.0));
            if ui.small_button("Copy").clicked() {
                ui.ctx().copy_text(code);
                state.notice("Friend code copied");
            }
        });
    }
    let label = ui.label("Friend code, Steam ID or address of the profile");
    let response = ui.add(field(entered, "12345678")).labelled_by(label.id);
    let entry = entered.trim().to_owned();
    let look = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
    ui.horizontal(|ui| {
        let find = egui::Button::new("Find").min_size(vec2(84.0, 34.0));
        if ui.add_enabled(!entry.is_empty(), find).clicked() || (look && !entry.is_empty()) {
            *asked = Some(entry);
        }
    });
    if let Some(entry) = asked {
        match state.ask(&Query::FindPerson(entry.clone())) {
            Remote::Loading => {
                ui.spinner();
            }
            Remote::Failed(error) => {
                ui.colored_label(WARNING, error);
            }
            Remote::Ready(answer) => {
                if let Found::Person(id) = answer.as_ref() {
                    card(ui, state, images, *id);
                    let known = state.friends.iter().any(|friend| friend.steam_id == *id);
                    let own = super::community::own_id(state) == Some(*id);
                    let send = egui::Button::new(
                        RichText::new("Send friend request").color(Color32::WHITE),
                    );
                    let send = send.fill(theme::accent_fill()).min_size(vec2(160.0, 36.0));
                    if ui.add_enabled(!known && !own, send).clicked() {
                        let person = *id;
                        state.send(Command::Friends(FriendsCommand::Add { person }));
                        return true;
                    }
                }
            }
        }
    }
    ui.add_space(8.0);
    ui.button("Close").clicked()
}

/// Picture, name and level of somebody.
fn card(ui: &mut Ui, state: &mut State, images: &mut Images, id: u64) {
    let profile = match state.ask(&Query::Person(id)) {
        Remote::Loading => {
            let size = vec2(ui.available_width(), 88.0);
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            widgets::skeleton(ui, rect, theme::RADIUS);
            return;
        }
        Remote::Failed(error) => {
            ui.colored_label(WARNING, error);
            return;
        }
        Remote::Ready(answer) => answer,
    };
    let Found::Profile(profile) = profile.as_ref() else {
        return;
    };
    theme::notice_script(&profile.name);
    let size = vec2(ui.available_width(), 96.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let background = profile.background.clone();
    let background: Vec<_> = background
        .map(|url| Artwork::Url(url, 1280))
        .into_iter()
        .collect();
    images.paint(
        ui,
        rect,
        &background,
        theme::RADIUS,
        Color32::from_gray(110),
        "",
    );
    let face = egui::Rect::from_min_size(rect.min + vec2(14.0, 14.0), vec2(68.0, 68.0));
    match &profile.avatar {
        Some(hash) => {
            let url = format!("https://avatars.steamstatic.com/{hash}_full.jpg");
            images.paint(ui, face, &[Artwork::Url(url, 184)], 8, Color32::WHITE, "");
        }
        None => widgets::initial(
            ui.painter(),
            face.center(),
            34.0,
            &profile.name,
            theme::accent_fill(),
        ),
    }
    let at = egui::pos2(face.right() + 16.0, face.top() + 8.0);
    let width = rect.right() - at.x - 12.0;
    widgets::text_line(
        ui,
        at,
        width,
        &profile.name,
        theme::strong(20.0),
        theme::TEXT,
    );
    let mut facts = vec![
        if profile.public {
            "Public profile"
        } else {
            "Private profile"
        }
        .to_owned(),
    ];
    if profile.created > 0 {
        let joined = super::format_age(profile.created);
        facts.push(format!("Joined {joined}"));
    }
    let at = at + vec2(0.0, 32.0);
    let facts = facts.join("  ·  ");
    widgets::text_line(ui, at, width, &facts, theme::body(13.5), theme::TEXT);
}

fn person(ui: &mut Ui, state: &mut State, images: &mut Images, id: u64) -> bool {
    card(ui, state, images, id);
    ui.add_space(4.0);
    let mut done = false;
    let friend = state.friends.iter().find(|friend| friend.steam_id == id);
    let relationship = friend.map(|friend| friend.relationship);
    if let Some(friend) = friend
        && friend.is_in_game()
    {
        let game = if friend.game_name.is_empty() {
            "In game".to_owned()
        } else {
            format!("Playing {}", friend.game_name)
        };
        ui.colored_label(theme::IN_GAME, game);
    }
    ui.horizontal(|ui| {
        if relationship == Some(Relationship::Friend) && ui.button("Chat").clicked() {
            state.chat_with(id);
            state.go_to = Some(Tab::Friends);
            done = true;
        }
        if ui.button("Full profile").clicked() {
            state.open_web(WebPage::Person(id));
            done = true;
        }
        if relationship.is_some() && ui.button("Remove…").clicked() {
            state.dialog = Some(Dialog::RemoveFriend(id));
        }
        done |= ui.button("Close").clicked();
    });
    done
}

fn remove_friend(ui: &mut Ui, state: &mut State, id: u64) -> bool {
    let friend = state.friends.iter().find(|friend| friend.steam_id == id);
    let name = friend.map_or_else(|| id.to_string(), Friend::display_name);
    let asked = friend.is_some_and(|friend| friend.relationship != Relationship::Friend);
    let (title, action) = if asked {
        (
            format!("Decline or withdraw the request of {name}?"),
            "Remove request",
        )
    } else {
        (format!("Remove {name} from your friends?"), "Remove friend")
    };
    ui.add(egui::Label::new(theme::title(title, 19.0)).wrap());
    if !asked {
        text(
            ui,
            "You would have to send a new request to become friends again.",
        );
    }
    match buttons(ui, action, BAD.gamma_multiply(0.7), true) {
        Answer::Open => false,
        Answer::Cancel => true,
        Answer::Confirm => {
            state.send(Command::Friends(FriendsCommand::Remove { person: id }));
            true
        }
    }
}

fn shortcuts(ui: &mut Ui) -> bool {
    ui.label(theme::title("Keyboard and mouse", 19.0));
    egui::Grid::new("shortcuts")
        .num_columns(2)
        .spacing([28.0, 8.0])
        .show(ui, |ui| {
            for (keys, meaning) in [
                ("Ctrl + K", "Find games, friends and pages"),
                ("Ctrl + 1 … 6", "Switch between the pages"),
                ("Alt + ←, mouse button 4, Esc", "Back"),
                ("Alt + →, mouse button 5", "Forward"),
                ("Ctrl + ,", "Settings"),
                ("Ctrl + + or -, Ctrl + 0", "Larger, smaller or normal size"),
                ("F11", "Full screen"),
                ("Right click", "Actions for a game or friend"),
                ("Drag a program into the window", "Add it to the library"),
                ("F1", "This list"),
            ] {
                ui.label(theme::title(keys, 14.0));
                ui.label(meaning);
                ui.end_row();
            }
        });
    ui.add_space(8.0);
    ui.button("Close").clicked()
}
