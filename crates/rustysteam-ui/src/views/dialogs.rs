//! Questions that must be answered before anything else.

use super::{format_bytes, readable_path};
use crate::state::{Dialog, State};
use crate::theme::{self, ACCENT_FILL, BAD, WARNING};
use eframe::egui::{self, Color32, Context, Id, Modal, RichText, Ui, vec2};
use rustysteam_app::backend::Command;
use rustysteam_library::Compatibility;

const WIDTH: f32 = 480.0;

pub fn show(context: &Context, state: &mut State) {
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
        return !matches!(buttons(ui, "OK", ACCENT_FILL, true), Answer::Open);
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
             components that some games expect, such as Visual C++ or DirectX, are not installed.",
        )
        .size(12.5),
    );
    match buttons(ui, "Install", ACCENT_FILL, chosen.is_some()) {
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
            .add(steam.fill(ACCENT_FILL).min_size(vec2(120.0, 36.0)))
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
    match buttons(ui, "Save", ACCENT_FILL, true) {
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
