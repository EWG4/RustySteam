use super::format_age;
use super::groups::GroupsView;
use crate::images::Images;
use crate::state::{Dialog, State};
use crate::theme::{self, GOOD, IN_GAME, MUTED, RAISED, SURFACE, TEXT, WARNING};
use crate::widgets::{self, Icon};
use eframe::egui::{
    self, Align, Color32, Key, Layout, Margin, Pos2, Rect, ScrollArea, Sense, Stroke, Ui, Vec2,
    pos2, vec2,
};
use rustysteam_app::backend::Command;
use rustysteam_friends::{
    ChatMessage, ConnectionState, Friend, FriendsCommand, PersonaState, Relationship,
};
use rustysteam_store::Artwork;
use std::collections::HashMap;
use std::time::Duration;

/// How long "is typing" is shown after the last sign of it.
const TYPING_SECONDS: f64 = 10.0;
/// Steam's limit for a chat message.
const MAX_MESSAGE: usize = 4500;
const LIST_WIDTH: f32 = 280.0;

/// What the user can appear as.
pub const PERSONAS: [PersonaState; 5] = [
    PersonaState::Online,
    PersonaState::Away,
    PersonaState::Busy,
    PersonaState::Invisible,
    PersonaState::Offline,
];

#[derive(Default)]
pub struct FriendsView {
    drafts: HashMap<u64, String>,
    search: String,
    in_groups: bool,
    groups: GroupsView,
}

impl FriendsView {
    pub fn show(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images) {
        if state.open_chat.is_some() {
            // Somebody was chosen elsewhere.
            self.in_groups = false;
        }
        ui.horizontal(|ui| {
            ui.heading("Friends");
            if state.is_signed_in() {
                for (groups, label, hint) in [
                    (false, "People", "One-to-one chats"),
                    (true, "Groups", "Group chats"),
                ] {
                    if widgets::chip(ui, self.in_groups == groups, label, hint) {
                        self.in_groups = groups;
                    }
                }
                let online = state.friends.iter().filter(|f| f.state.is_online()).count();
                ui.label(theme::muted(format!("{online} online")));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let add = widgets::icon_button(
                        ui,
                        Icon::Friends,
                        "Add a friend",
                        theme::accent_fill(),
                        34.0,
                    );
                    if add.clicked() {
                        state.dialog = Some(Dialog::AddFriend {
                            text: String::new(),
                            asked: None,
                        });
                    }
                    persona_choice(ui, state);
                    ui.label(theme::muted("Show me as"));
                });
            }
        });
        ui.add_space(6.0);
        if !state.is_signed_in() {
            let hint = "Sign in to chat with your friends.";
            widgets::empty_state(ui, Icon::Friends, "You are not signed in", hint);
            ui.vertical_centered(|ui| {
                if widgets::wide_button(ui, "Sign in", vec2(140.0, 40.0)).clicked() {
                    state.guest = false;
                }
            });
            return;
        }
        if self.in_groups {
            // Nobody reads the open one-to-one chat meanwhile.
            state.open_chat = None;
            self.groups.show(ui, state, images);
            return;
        }
        egui::Panel::left("friends list")
            .exact_size(LIST_WIDTH)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new())
            .show(ui, |ui| {
                widgets::search_field(ui, &mut self.search, "Find a friend", LIST_WIDTH - 16.0);
                ui.add_space(4.0);
                self.list(ui, state, images);
            });
        let frame = theme::card().outer_margin(Margin {
            left: 12,
            ..Margin::ZERO
        });
        egui::CentralPanel::default()
            .frame(frame)
            .show(ui, |ui| match state.open_chat {
                Some(friend) => self.chat(ui, state, images, friend),
                None => {
                    let hint = "Your conversation will open here.";
                    widgets::empty_state(ui, Icon::Friends, "Pick a friend", hint);
                }
            });
    }

    fn list(&self, ui: &mut Ui, state: &mut State, images: &mut Images) {
        let search = self.search.trim().to_lowercase();
        let shown: Vec<_> = state
            .friends
            .iter()
            .filter(|friend| friend.name.to_lowercase().contains(&search))
            .collect();
        if shown.is_empty() {
            ui.label(theme::muted(if !search.is_empty() {
                "No friend with that name."
            } else if state.connection == ConnectionState::Online {
                "No friends to show."
            } else {
                "Not connected."
            }));
            return;
        }
        let mut opened = None;
        let mut asked = None;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for group in Group::ALL {
                let members: Vec<_> = shown
                    .iter()
                    .filter(|friend| Group::of(friend) == group)
                    .collect();
                if members.is_empty() {
                    continue;
                }
                let title = format!("{} ({})", group.label(), members.len());
                egui::CollapsingHeader::new(theme::muted(title).size(13.0))
                    .id_salt(group.label())
                    .default_open(true)
                    .show_unindented(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for friend in members {
                            let chat = state.conversations.get(&friend.steam_id);
                            let unread = chat.map_or(0, |chat| chat.unread);
                            let selected = state.open_chat == Some(friend.steam_id);
                            let row = friend_row(ui, images, friend, selected, unread);
                            if row.clicked() {
                                opened = Some(friend.steam_id);
                            }
                            row.context_menu(|ui| {
                                ui.set_min_width(170.0);
                                asked = asked.take().or_else(|| friend_menu(ui, friend));
                            });
                        }
                    });
            }
        });
        if opened.is_some() {
            state.open_chat = opened;
        }
        match asked {
            Some(Asked::Chat(id)) => state.open_chat = Some(id),
            Some(Asked::Dialog(dialog)) => state.dialog = Some(dialog),
            Some(Asked::Accept(person)) => {
                state.send(Command::Friends(FriendsCommand::Accept { person }));
            }
            None => {}
        }
    }

    fn chat(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images, friend: u64) {
        let entry = state
            .friends
            .iter()
            .find(|entry| entry.steam_id == friend)
            .cloned();
        let entry = entry.as_ref();
        let name = entry.map_or_else(|| friend.to_string(), Friend::display_name);
        ui.horizontal(|ui| {
            if let Some(entry) = entry {
                let (area, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                avatar(ui, images, entry, area.center(), 21.0, SURFACE);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(theme::title(&name, 17.0));
                    let (color, status) = status(entry);
                    ui.label(egui::RichText::new(status).color(color).size(13.0));
                });
            } else {
                ui.label(theme::title(&name, 17.0));
            }
            let relationship = entry.map(|entry| entry.relationship);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Profile").clicked() {
                    state.dialog = Some(Dialog::Person(friend));
                }
                if relationship == Some(Relationship::RequestReceived) {
                    if ui.button("Decline").clicked() {
                        let person = friend;
                        state.send(Command::Friends(FriendsCommand::Remove { person }));
                    }
                    let accept = egui::Button::new("Accept").fill(theme::accent_fill());
                    if ui.add(accept).clicked() {
                        let person = friend;
                        state.send(Command::Friends(FriendsCommand::Accept { person }));
                    }
                }
            });
        });
        ui.separator();

        let online = state.connection == ConnectionState::Online;
        if online && state.history_loaded.insert(friend) {
            state.send(Command::Friends(FriendsCommand::LoadHistory { friend }));
        }
        let draft = self.drafts.entry(friend).or_default();
        if let Some(unsent) = state.unsent.remove(&friend) {
            // Do not overwrite what has been typed since.
            if !draft.is_empty() {
                draft.insert(0, ' ');
            }
            draft.insert_str(0, &unsent);
        }

        egui::Panel::bottom("message")
            .frame(egui::Frame::new())
            .show_separator_line(false)
            .show(ui, |ui| {
                let now = ui.input(|input| input.time);
                let typing = state
                    .typing
                    .get(&friend)
                    .is_some_and(|since| now - since < TYPING_SECONDS);
                if typing {
                    ui.label(theme::muted(format!("{name} is typing…")));
                    ui.ctx().request_repaint_after(Duration::from_secs(1));
                }
                ui.add_space(4.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ready = online && !draft.trim().is_empty();
                    let send = egui::Button::new(theme::title("Send", 14.5))
                        .fill(theme::accent_fill())
                        .min_size(vec2(80.0, 40.0));
                    let clicked = ui.add_enabled(ready, send).clicked();
                    let hint = if online {
                        "Write a message"
                    } else {
                        "Not connected"
                    };
                    let input = egui::TextEdit::singleline(draft)
                        .hint_text(hint)
                        .char_limit(MAX_MESSAGE)
                        .margin(Margin::symmetric(14, 10))
                        .desired_width(f32::INFINITY);
                    let input = ui.add(input);
                    let told = state.told_typing.get(&friend).copied();
                    if input.changed()
                        && ready
                        && told.is_none_or(|told| now - told > TYPING_SECONDS / 2.0)
                    {
                        state.told_typing.insert(friend, now);
                        state.send(Command::Friends(FriendsCommand::Typing { friend }));
                    }
                    let entered =
                        input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
                    if ready && (clicked || entered) {
                        let text = std::mem::take(draft).trim().to_owned();
                        state.send(Command::Friends(FriendsCommand::Send { friend, text }));
                    }
                    if entered {
                        input.request_focus();
                    }
                });
            });

        let chat = state.conversations.entry(friend).or_default();
        chat.unread = 0;
        ScrollArea::vertical()
            .id_salt(friend)
            .auto_shrink(false)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for message in chat.messages() {
                    bubble(ui, message);
                }
            });
    }
}

/// What was chosen in the menu of a friend.
enum Asked {
    Chat(u64),
    Accept(u64),
    Dialog(Dialog),
}

fn friend_menu(ui: &mut Ui, friend: &Friend) -> Option<Asked> {
    let id = friend.steam_id;
    let mut asked = None;
    let mut entry = |label: &str, choice: Asked| {
        if ui.button(label).clicked() {
            asked = Some(choice);
            ui.close();
        }
    };
    match friend.relationship {
        Relationship::Friend => entry("Chat", Asked::Chat(id)),
        Relationship::RequestReceived => entry("Accept request", Asked::Accept(id)),
        Relationship::RequestSent => {}
    }
    entry("Profile", Asked::Dialog(Dialog::Person(id)));
    let label = match friend.relationship {
        Relationship::Friend => "Remove friend…",
        Relationship::RequestReceived => "Decline request…",
        Relationship::RequestSent => "Withdraw request…",
    };
    entry(label, Asked::Dialog(Dialog::RemoveFriend(id)));
    asked
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Requests,
    InGame,
    Online,
    Offline,
}

impl Group {
    const ALL: [Self; 4] = [Self::Requests, Self::InGame, Self::Online, Self::Offline];

    fn of(friend: &Friend) -> Self {
        if friend.relationship != Relationship::Friend {
            Self::Requests
        } else if friend.is_in_game() {
            Self::InGame
        } else if friend.state.is_online() {
            Self::Online
        } else {
            Self::Offline
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Requests => "Requests",
            Self::InGame => "In game",
            Self::Online => "Online",
            Self::Offline => "Offline",
        }
    }
}

fn bubble(ui: &mut Ui, message: &ChatMessage) {
    theme::notice_script(&message.text);
    const PADDING: Vec2 = vec2(12.0, 8.0);
    let available = ui.available_width();
    let text = egui::RichText::new(&message.text).color(Color32::WHITE);
    let text = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Wrap),
        available * 0.7,
        egui::TextStyle::Body,
    );
    let color = Color32::from_white_alpha(190);
    let age = format_age(message.timestamp.into());
    let age = ui.painter().layout_no_wrap(age, theme::body(11.5), color);
    let size = vec2(
        text.size().x.max(age.size().x),
        text.size().y + age.size().y + 2.0,
    ) + PADDING * 2.0;

    let (row, _) = ui.allocate_exact_size(vec2(available, size.y), Sense::hover());
    let (left, fill) = if message.outgoing {
        (row.right() - size.x, theme::accent_fill())
    } else {
        (row.left(), RAISED)
    };
    let rect = Rect::from_min_size(pos2(left, row.top()), size);
    ui.painter().rect_filled(rect, 12.0, fill);
    let text_rect = Rect::from_min_size(rect.min + PADDING, text.size());
    let age_at = pos2(text_rect.left(), text_rect.bottom() + 2.0);
    ui.painter().galley(age_at, age, color);
    // A label, so that the text can be selected. It is placed in a region of its own because
    // the space has been allocated above.
    ui.new_child(egui::UiBuilder::new().max_rect(text_rect))
        .label(text);
}

fn friend_row(
    ui: &mut Ui,
    images: &mut Images,
    friend: &Friend,
    selected: bool,
    unread: usize,
) -> egui::Response {
    let size = vec2(ui.available_width(), 54.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let name = friend.display_name();
    let response = widgets::clickable(response, &name);
    let fill = if selected {
        RAISED
    } else {
        theme::BACKGROUND.lerp_to_gamma(SURFACE, widgets::glow(ui, &response))
    };
    ui.painter().rect_filled(rect, 8.0, fill);
    let center = pos2(rect.left() + 28.0, rect.center().y);
    avatar(ui, images, friend, center, 19.0, fill);
    let left = rect.left() + 58.0;
    let width = rect.right() - left - if unread > 0 { 42.0 } else { 8.0 };
    let (color, status) = status(friend);
    let dimmed = friend.relationship == Relationship::Friend && !friend.state.is_online();
    let name_color = if dimmed { MUTED } else { TEXT };
    let at = pos2(left, rect.top() + 8.0);
    widgets::text_line(ui, at, width, &name, theme::strong(14.5), name_color);
    let at = pos2(left, rect.top() + 28.0);
    widgets::text_line(ui, at, width, &status, theme::body(12.5), color);
    if unread > 0 {
        let at = pos2(rect.right() - 34.0, rect.center().y - 10.0);
        widgets::badge(
            ui.painter(),
            at,
            &unread.min(99).to_string(),
            theme::accent_fill(),
        );
    }
    response
}

/// A round picture with a dot for the status. `behind` is the colour it is painted on.
fn avatar(
    ui: &Ui,
    images: &mut Images,
    friend: &Friend,
    center: Pos2,
    radius: f32,
    behind: Color32,
) {
    let rect = Rect::from_center_size(center, Vec2::splat(radius * 2.0));
    let round = radius as u8;
    match &friend.avatar {
        Some(hash) => {
            let artwork = [Artwork::Avatar(hash.clone())];
            images.paint(ui, rect, &artwork, round, Color32::WHITE, "");
        }
        None => {
            // One of a few colours, always the same for a person.
            const COLORS: [Color32; 5] = [
                Color32::from_rgb(38, 92, 130),
                Color32::from_rgb(98, 72, 132),
                Color32::from_rgb(38, 106, 92),
                Color32::from_rgb(140, 78, 56),
                Color32::from_rgb(120, 58, 88),
            ];
            let color = COLORS[(friend.steam_id % COLORS.len() as u64) as usize];
            widgets::initial(ui.painter(), center, radius, &friend.display_name(), color);
        }
    }
    let dot = center + Vec2::splat(radius * 0.72);
    let ring = Stroke::new(2.5, behind);
    ui.painter().circle(dot, 6.0, status(friend).0, ring);
}

fn persona_choice(ui: &mut Ui, state: &mut State) {
    let current = state.settings.persona();
    let mut chosen = current;
    egui::ComboBox::from_id_salt("persona")
        .selected_text(current.label())
        .show_ui(ui, |ui| {
            for choice in PERSONAS {
                ui.selectable_value(&mut chosen, choice, choice.label());
            }
        });
    if chosen != current {
        state.settings.set_persona(chosen);
        state.settings_changed = true;
        state.send(Command::SetPersona(chosen));
    }
}

fn status(friend: &Friend) -> (Color32, String) {
    match friend.relationship {
        Relationship::RequestReceived => (WARNING, "Wants to be your friend".into()),
        Relationship::RequestSent => (MUTED, "Request sent".into()),
        Relationship::Friend if friend.is_in_game() => (
            IN_GAME,
            if friend.game_name.is_empty() {
                "In game".into()
            } else {
                friend.game_name.clone()
            },
        ),
        Relationship::Friend => match friend.state {
            PersonaState::Offline | PersonaState::Invisible => (MUTED, "Offline".into()),
            PersonaState::Away | PersonaState::Snooze | PersonaState::Busy => {
                (WARNING, friend.state.label().into())
            }
            _ => (GOOD, friend.state.label().into()),
        },
    }
}
