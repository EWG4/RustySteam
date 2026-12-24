//! Group chats.

use super::community::{own_id, person};
use super::format_age;
use crate::images::Images;
use crate::state::{Remote, State};
use crate::theme::{self, MUTED, RAISED, SURFACE, TEXT};
use crate::widgets::{self, Icon};
use eframe::egui::{self, Align, Key, Label, Layout, Margin, ScrollArea, Sense, Ui, pos2, vec2};
use rustysteam_app::backend::{Action, Answer, Query, WebPage};
use rustysteam_community::groups::Group;
use rustysteam_friends::ConnectionState;
use std::time::Duration;

const LIST_WIDTH: f32 = 280.0;
const MAX_MESSAGE: usize = 4500;
/// Steam does not announce new messages here, so an open room is asked regularly.
const REFRESH_SECONDS: f64 = 5.0;

#[derive(Default)]
pub struct GroupsView {
    /// Group and room.
    open: Option<(u64, u64)>,
    draft: String,
    asked_at: f64,
}

impl GroupsView {
    pub fn show(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images) {
        // Tells the own account apart from the other members.
        state.ask(&Query::Profile);
        let groups = match state.ask(&Query::Groups) {
            Remote::Ready(answer) => answer,
            Remote::Loading => {
                ui.add(egui::Spinner::new().size(30.0).color(theme::accent()));
                return;
            }
            Remote::Failed(error) => {
                widgets::empty_state(ui, Icon::Friends, "The groups could not be loaded", &error);
                ui.vertical_centered(|ui| {
                    if ui.button("Try again").clicked() {
                        state.answers.remove(&Query::Groups);
                    }
                });
                return;
            }
        };
        let Answer::Groups(groups) = groups.as_ref() else {
            return;
        };
        if groups.is_empty() {
            let hint = "Groups that you join in Steam will appear here.";
            widgets::empty_state(ui, Icon::Friends, "No group chats", hint);
            return;
        }
        egui::Panel::left("groups")
            .exact_size(LIST_WIDTH)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new())
            .show(ui, |ui| {
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    for group in groups {
                        let title = format!("{}  ({} online)", title(state, group), group.online);
                        ui.add(Label::new(theme::title(title, 14.5)).truncate());
                        for room in &group.rooms {
                            let id = (group.id, room.id);
                            if room_row(ui, &room.name, room.last_message, self.open == Some(id)) {
                                self.open = Some(id);
                                self.draft.clear();
                                self.asked_at = 0.0;
                            }
                        }
                        ui.add_space(8.0);
                    }
                });
            });
        let frame = theme::card().outer_margin(Margin {
            left: 12,
            ..Margin::ZERO
        });
        egui::CentralPanel::default()
            .frame(frame)
            .show(ui, |ui| match self.open {
                Some((group, room)) => {
                    let known = groups.iter().find(|entry| entry.id == group);
                    let rooms = known
                        .map(|entry| entry.rooms.as_slice())
                        .unwrap_or_default();
                    let room_name = rooms.iter().find(|entry| entry.id == room);
                    let title = format!(
                        "{}  ·  {}",
                        known.map(|entry| title(state, entry)).unwrap_or_default(),
                        room_name.map_or("", |entry| entry.name.as_str())
                    );
                    self.room(ui, state, images, group, room, &title);
                }
                None => {
                    let hint = "Its messages will open here.";
                    widgets::empty_state(ui, Icon::Friends, "Pick a room", hint);
                }
            });
    }

    fn room(
        &mut self,
        ui: &mut Ui,
        state: &mut State,
        _: &mut Images,
        group: u64,
        room: u64,
        title: &str,
    ) {
        ui.horizontal(|ui| {
            ui.add(Label::new(theme::title(title, 17.0)).truncate());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let hint = "Steam's own chat, inside this window. It also has voice chat.";
                if ui.button("Voice chat").on_hover_text(hint).clicked() {
                    state.open_web(WebPage::Chat);
                }
            });
        });
        ui.separator();
        let query = Query::GroupHistory { group, room };
        let now = ui.input(|input| input.time);
        if now - self.asked_at > REFRESH_SECONDS {
            self.asked_at = now;
            state.ask_again(&query);
        }
        ui.ctx()
            .request_repaint_after(Duration::from_secs_f64(REFRESH_SECONDS));
        let online = state.connection == ConnectionState::Online;
        egui::Panel::bottom("group message")
            .frame(egui::Frame::new())
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ready = online && !self.draft.trim().is_empty();
                    let send = egui::Button::new(theme::title("Send", 14.5))
                        .fill(theme::accent_fill())
                        .min_size(vec2(80.0, 40.0));
                    let clicked = ui.add_enabled(ready, send).clicked();
                    let input = egui::TextEdit::singleline(&mut self.draft)
                        .hint_text(if online {
                            "Write to the group"
                        } else {
                            "Not connected"
                        })
                        .char_limit(MAX_MESSAGE)
                        .margin(Margin::symmetric(14, 10))
                        .desired_width(f32::INFINITY);
                    let input = ui.add(input);
                    let entered =
                        input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
                    if ready && (clicked || entered) {
                        let text = std::mem::take(&mut self.draft).trim().to_owned();
                        state.act(Action::SendToGroup { group, room, text });
                    }
                    if entered {
                        input.request_focus();
                    }
                });
            });
        let Some(Remote::Ready(answer)) = state.answers.get(&query).cloned() else {
            ui.add(egui::Spinner::new().size(26.0).color(theme::accent()));
            return;
        };
        let Answer::GroupHistory(messages) = answer.as_ref() else {
            return;
        };
        ScrollArea::vertical()
            .id_salt((group, room))
            .auto_shrink(false)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if messages.is_empty() {
                    ui.label(theme::muted("No messages yet."));
                }
                let mut previous = 0;
                for message in messages {
                    if message.sender != previous {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let name = person(state, message.sender);
                            ui.label(theme::title(name, 14.0).color(theme::accent()));
                            ui.label(theme::muted(format_age(message.time)).size(12.0));
                        });
                        previous = message.sender;
                    }
                    theme::notice_script(&message.text);
                    ui.add(Label::new(&message.text).wrap());
                }
            });
    }
}

/// Groups that somebody has started with friends often have no name.
fn title(state: &State, group: &Group) -> String {
    if !group.name.is_empty() {
        return group.name.clone();
    }
    let own = own_id(state);
    let others = group.members.iter().filter(|id| Some(**id) != own);
    let members = others.take(3);
    let names: Vec<_> = members.map(|member| person(state, *member)).collect();
    if names.is_empty() {
        "Unnamed group".to_owned()
    } else {
        names.join(", ")
    }
}

fn room_row(ui: &mut Ui, name: &str, last_message: u64, selected: bool) -> bool {
    let size = vec2(ui.available_width() - 8.0, 36.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = widgets::clickable(response, name);
    let fill = match (selected, response.hovered()) {
        (true, _) => RAISED,
        (false, true) => SURFACE,
        (false, false) => theme::BACKGROUND,
    };
    ui.painter().rect_filled(rect, 8.0, fill);
    let at = pos2(rect.left() + 14.0, rect.center().y - 9.0);
    let text = format!("# {name}");
    widgets::text_line(ui, at, rect.width() - 130.0, &text, theme::body(14.0), TEXT);
    if last_message > 0 {
        let at = pos2(rect.right() - 108.0, rect.center().y - 8.0);
        let age = format_age(last_message);
        widgets::text_line(ui, at, 104.0, &age, theme::body(12.0), MUTED);
    }
    response.clicked()
}
