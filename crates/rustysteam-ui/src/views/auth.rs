//! Signing in: with a QR code, or with a password and Steam Guard.

use crate::state::{LoginStep, State};
use crate::theme::{self, BAD, GOOD, WARNING};
use crate::widgets;
use eframe::egui::{
    self, Color32, ColorImage, Key, ScrollArea, Sense, TextureHandle, TextureOptions, Ui, Vec2,
    vec2,
};
use qrcode::{Color, QrCode};
use rustysteam_app::backend::Command;
use rustysteam_auth::GuardKind;
use std::time::Duration;

const WIDTH: f32 = 400.0;
const QR_SIDE: f32 = 216.0;
/// Light border required around a QR code, in modules.
const QUIET: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Method {
    #[default]
    Qr,
    Password,
}

pub struct AuthView {
    method: Method,
    /// A code is requested without a click, but only once after each visit.
    requested: bool,
    remember: bool,
    account: String,
    password: String,
    code: String,
    /// The picture of the QR code and the address it was made from.
    qr: Option<(String, TextureHandle)>,
}

impl Default for AuthView {
    fn default() -> Self {
        Self {
            method: Method::default(),
            requested: false,
            remember: true,
            account: String::new(),
            password: String::new(),
            code: String::new(),
            qr: None,
        }
    }
}

impl AuthView {
    pub fn show(&mut self, ui: &mut Ui, state: &mut State) {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.03).max(8.0));
                let (mark, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
                widgets::logo(ui.painter(), mark);
                ui.label(theme::title("Sign in to RustySteam", 24.0));
                ui.label(theme::muted(
                    "Use your Steam account. The Steam client is not needed.",
                ));
                ui.add_space(8.0);
                theme::card().inner_margin(24).show(ui, |ui| {
                    ui.set_width(WIDTH);
                    self.card(ui, state);
                });
                ui.add_space(6.0);
                if ui
                    .button("Continue without signing in")
                    .on_hover_text("Browse the store and play games that are installed already")
                    .clicked()
                {
                    self.cancel(state);
                    state.guest = true;
                }
                ui.add_space(6.0);
                ui.label(
                    theme::muted("Unofficial software, not affiliated with Valve Corporation.")
                        .size(12.0),
                );
            });
        });
    }

    fn cancel(&mut self, state: &mut State) {
        if matches!(
            state.login,
            LoginStep::Busy | LoginStep::Qr { .. } | LoginStep::Guard { .. }
        ) {
            state.send(Command::CancelLogin);
            state.login = LoginStep::SignedOut;
        }
        self.requested = false;
        self.code.clear();
    }

    fn card(&mut self, ui: &mut Ui, state: &mut State) {
        let half = vec2((WIDTH - 10.0) / 2.0, 38.0);
        ui.horizontal(|ui| {
            for (method, label) in [(Method::Qr, "QR code"), (Method::Password, "Password")] {
                let selected = self.method == method;
                let fill = if selected {
                    theme::accent_fill()
                } else {
                    theme::RAISED
                };
                let button = egui::Button::new(theme::title(label, 14.5))
                    .fill(fill)
                    .min_size(half);
                if ui.add(button).clicked() && !selected {
                    self.cancel(state);
                    state.login_error = None;
                    self.method = method;
                }
            }
        });
        ui.add_space(10.0);
        if let Some(error) = &state.login_error {
            ui.add(egui::Label::new(egui::RichText::new(error).color(BAD)).wrap());
            ui.add_space(4.0);
        }
        // Taken out so that the arms can change the state.
        match std::mem::take(&mut state.login) {
            LoginStep::Guard { prompt, rejected } => {
                state.login = LoginStep::Guard {
                    prompt: prompt.clone(),
                    rejected,
                };
                self.guard(ui, state, &prompt, rejected);
            }
            LoginStep::Qr {
                url,
                scanned,
                since,
            } => {
                self.qr(ui, &url, scanned, since);
                state.login = LoginStep::Qr {
                    url,
                    scanned,
                    since,
                };
                self.remember_box(ui, state, false);
                ui.vertical_centered(|ui| {
                    if ui.button("Get a new code").clicked() {
                        self.cancel(state);
                    }
                });
            }
            step @ (LoginStep::Starting | LoginStep::Busy) => {
                let starting = matches!(step, LoginStep::Starting);
                state.login = step;
                ui.vertical_centered(|ui| {
                    ui.add_space(60.0);
                    ui.add(egui::Spinner::new().size(34.0).color(theme::accent()));
                    ui.label(theme::muted(if starting {
                        "Looking for a saved login"
                    } else {
                        "Contacting Steam"
                    }));
                    ui.add_space(50.0);
                    if !starting && ui.button("Cancel").clicked() {
                        self.cancel(state);
                        self.requested = true;
                    }
                });
            }
            step @ (LoginStep::SignedOut | LoginStep::SignedIn { .. }) => {
                state.login = step;
                match self.method {
                    Method::Qr => self.start_qr(ui, state),
                    Method::Password => self.password_form(ui, state),
                }
            }
        }
    }

    fn start_qr(&mut self, ui: &mut Ui, state: &mut State) {
        // After an error the user decides when to try again.
        let automatic = !self.requested && state.login_error.is_none();
        self.requested = true;
        ui.vertical_centered(|ui| {
            ui.label(theme::muted(
                "Scan a code with the Steam app on your phone.",
            ));
            ui.add_space(6.0);
        });
        let size = vec2(ui.available_width(), 40.0);
        if widgets::wide_button(ui, "Show QR code", size).clicked() || automatic {
            state.login_error = None;
            state.login = LoginStep::Busy;
            let remember = self.remember;
            state.send(Command::LoginWithQr { remember });
        }
        self.remember_box(ui, state, true);
    }

    fn remember_box(&mut self, ui: &mut Ui, state: &State, editable: bool) {
        ui.add_space(4.0);
        if !state.remembers_login {
            let text = "This system has no secure credential store, so the login is not saved.";
            ui.add(egui::Label::new(egui::RichText::new(text).color(WARNING)).wrap());
            return;
        }
        ui.add_enabled_ui(editable, |ui| {
            let hint = "Keeps a login token in the credential store of your system. \
                        The password is never saved.";
            ui.checkbox(&mut self.remember, "Remember me")
                .on_hover_text(hint)
                .on_disabled_hover_text("Get a new code to change this");
        });
    }

    fn qr(&mut self, ui: &mut Ui, url: &str, scanned: bool, since: f64) {
        if self
            .qr
            .as_ref()
            .is_none_or(|(made_from, _)| made_from != url)
        {
            self.qr = picture(url).map(|picture| {
                let options = TextureOptions::NEAREST;
                (
                    url.to_owned(),
                    ui.ctx().load_texture("qr", picture, options),
                )
            });
        }
        ui.vertical_centered(|ui| {
            let Some((_, texture)) = &self.qr else {
                ui.colored_label(BAD, "The code could not be displayed.");
                return;
            };
            let tint = if scanned {
                Color32::from_gray(90)
            } else {
                Color32::WHITE
            };
            let picture = egui::Image::from_texture((texture.id(), Vec2::splat(QR_SIDE)))
                .corner_radius(10)
                .tint(tint);
            ui.add(picture);
            ui.add_space(4.0);
            if scanned {
                ui.colored_label(GOOD, "Scanned. Now approve the login in the Steam app.");
                return;
            }
            ui.label("Open the Steam app, tap Steam Guard and scan this code.");
            let age = (ui.input(|input| input.time) - since).max(0.0) as u64;
            let text = format!("Code issued {age} s ago. Steam replaces it when it expires.");
            ui.label(theme::muted(text).size(12.0));
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        });
    }

    fn guard(
        &mut self,
        ui: &mut Ui,
        state: &mut State,
        prompt: &rustysteam_auth::GuardPrompt,
        rejected: bool,
    ) {
        ui.label(theme::title("Steam Guard", 17.0));
        if prompt.remote_approval {
            ui.add(
                egui::Label::new("Approve the login in the Steam app or through the emailed link.")
                    .wrap(),
            );
        }
        if let Some(kind) = prompt.code {
            let source = match kind {
                GuardKind::DeviceCode => "Enter the code from the Steam app.".to_owned(),
                GuardKind::EmailCode if prompt.hint.is_empty() => {
                    "Enter the code Steam has emailed you.".to_owned()
                }
                GuardKind::EmailCode => {
                    format!("Enter the code Steam has emailed you ({}).", prompt.hint)
                }
            };
            ui.label(source);
            if rejected {
                ui.colored_label(BAD, "That code was not accepted. Try again.");
            }
            let input = field(&mut self.code).char_limit(10).hint_text("Code");
            let mut submitted = entered(ui, input);
            ui.add_space(4.0);
            let size = vec2(ui.available_width(), 40.0);
            submitted |= widgets::wide_button(ui, "Submit", size).clicked();
            if submitted && !self.code.trim().is_empty() {
                let code = std::mem::take(&mut self.code).trim().to_uppercase();
                state.send(Command::GuardCode(code.into()));
            }
        }
        ui.add_space(4.0);
        if ui.button("Cancel").clicked() {
            self.cancel(state);
        }
    }

    fn password_form(&mut self, ui: &mut Ui, state: &mut State) {
        let password_id = ui.make_persistent_id("password");
        let label = ui.label(theme::muted("Account name"));
        ui.add(field(&mut self.account)).labelled_by(label.id);
        let label = ui.label(theme::muted("Password"));
        let input = field(&mut self.password).id(password_id).password(true);
        let response = ui.add(input).labelled_by(label.id);
        let mut submitted =
            response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        self.remember_box(ui, state, true);
        ui.add_space(4.0);
        let size = vec2(ui.available_width(), 40.0);
        submitted |= widgets::wide_button(ui, "Sign in", size).clicked();
        let note = "The password is encrypted, sent to Steam once and never stored.";
        ui.label(theme::muted(note).size(12.0));
        if !submitted || self.account.trim().is_empty() || self.password.is_empty() {
            return;
        }
        let password = std::mem::take(&mut self.password);
        // The widget's undo history holds copies of the text.
        if let Some(mut edit) = egui::text_edit::TextEditState::load(ui.ctx(), password_id) {
            edit.clear_undoer();
            edit.store(ui.ctx(), password_id);
        }
        state.login_error = None;
        state.login = LoginStep::Busy;
        state.send(Command::LoginWithPassword {
            account: self.account.trim().to_owned(),
            password: password.into(),
            remember: self.remember,
        });
    }
}

fn field(text: &mut String) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text)
        .desired_width(f32::INFINITY)
        .margin(egui::Margin::symmetric(12, 9))
}

/// Shows a text field and returns whether Enter was pressed in it.
fn entered(ui: &mut Ui, input: egui::TextEdit<'_>) -> bool {
    ui.add(input).lost_focus() && ui.input(|input| input.key_pressed(Key::Enter))
}

/// One pixel per module.
fn picture(url: &str) -> Option<ColorImage> {
    let code = QrCode::new(url).ok()?;
    let width = code.width();
    let side = width + 2 * QUIET;
    let mut picture = ColorImage::filled([side, side], Color32::WHITE);
    for (index, color) in code.to_colors().into_iter().enumerate() {
        if color == Color::Dark {
            picture[(index % width + QUIET, index / width + QUIET)] = Color32::BLACK;
        }
    }
    Some(picture)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_have_a_light_border() {
        let picture = picture("https://s.team/q/1/2").unwrap();
        assert_eq!(picture[(QUIET - 1, QUIET)], Color32::WHITE);
        assert_eq!(picture[(QUIET, QUIET)], Color32::BLACK, "corner mark");
    }
}
