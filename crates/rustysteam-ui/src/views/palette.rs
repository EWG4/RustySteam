//! A search across games, friends, pages and actions, reached with Ctrl+K.

use crate::images::{Images, app_artwork};
use crate::state::{Dialog, State, Tab};
use crate::theme::{self, MUTED, RAISED, TEXT};
use crate::widgets::{self, Icon};
use eframe::egui::{
    self, Align2, Area, Color32, Context, Id, Key, Modifiers, Order, Rect, ScrollArea, Sense, pos2,
    vec2,
};
use rustysteam_app::settings::FIRST_OWN_ID;
use rustysteam_store::ArtworkKind;

const WIDTH: f32 = 620.0;
const ROW: f32 = 46.0;
const MAX_RESULTS: usize = 40;

#[derive(Clone, PartialEq)]
pub enum Target {
    App(u32),
    Friend(u64),
    Tab(Tab),
    /// A section of the community, by name.
    Section(&'static str),
    AddGame,
    AddFriend,
    Shortcuts,
    SearchStore(String),
}

struct Entry {
    title: String,
    detail: &'static str,
    target: Target,
}

#[derive(Default)]
pub struct Palette {
    open: bool,
    term: String,
    selected: usize,
}

/// How well a name fits, lower being better. `None` if it does not.
fn rank(name: &str, term: &str) -> Option<usize> {
    let name = name.to_lowercase();
    if name.starts_with(term) {
        return Some(0);
    }
    if name
        .split([' ', '-', ':'])
        .any(|word| word.starts_with(term))
    {
        return Some(1);
    }
    if name.contains(term) {
        return Some(2);
    }
    // The first letters of the words, such as `hl2`.
    let initials: String = name
        .split([' ', '-', ':', '\''])
        .filter_map(|word| word.chars().next())
        .collect();
    (term.chars().count() > 1 && initials.starts_with(term)).then_some(3)
}

fn entries(state: &State, term: &str) -> Vec<Entry> {
    let entry = |title: &str, detail, target| Entry {
        title: title.to_owned(),
        detail,
        target,
    };
    let mut all: Vec<Entry> = Tab::ALL
        .into_iter()
        .map(|tab| entry(tab.label(), "Page", Target::Tab(tab)))
        .collect();
    for (label, section) in [
        ("Profile", "profile"),
        ("Notifications", "notifications"),
        ("Inventory", "inventory"),
        ("Trade offers", "trade"),
        ("Community Market", "market"),
        ("Points Shop", "points"),
        ("Cloud saves", "cloud"),
        ("Steam Family", "family"),
    ] {
        all.push(entry(label, "Page", Target::Section(section)));
    }
    all.push(entry("Add a non-Steam game", "Action", Target::AddGame));
    all.push(entry("Add a friend", "Action", Target::AddFriend));
    all.push(entry("Keyboard shortcuts", "Help", Target::Shortcuts));
    let own = state.settings.own_games.iter();
    let own = own.map(|game| entry(&game.name, "Game", Target::App(game.id)));
    all.extend(own);
    let owned = state.owned.iter().filter(|app| app.kind.is_launchable());
    let owned = owned.map(|app| entry(&app.name, "Game", Target::App(app.id)));
    all.extend(owned);
    let friends = state.friends.iter();
    let friends = friends.map(|friend| {
        entry(
            &friend.display_name(),
            "Friend",
            Target::Friend(friend.steam_id),
        )
    });
    all.extend(friends);
    let played = |target: &Target| match target {
        Target::App(id) => state
            .playtimes
            .get(id)
            .map_or(0, |played| played.last_played),
        _ => 0,
    };
    if term.is_empty() {
        // What was played last is what is wanted most often.
        all.sort_by_key(|entry| std::cmp::Reverse(played(&entry.target)));
        all.truncate(MAX_RESULTS);
        return all;
    }
    let mut found: Vec<_> = all
        .into_iter()
        .filter_map(|entry| Some((rank(&entry.title, term)?, entry)))
        .collect();
    found.sort_by_key(|(rank, entry)| (*rank, std::cmp::Reverse(played(&entry.target))));
    let mut found: Vec<_> = found.into_iter().map(|(_, entry)| entry).collect();
    found.truncate(MAX_RESULTS);
    found.push(Entry {
        title: format!("Search the store for “{term}”"),
        detail: "Store",
        target: Target::SearchStore(term.to_owned()),
    });
    found
}

impl Palette {
    pub fn toggle(&mut self) {
        self.open = !self.open;
        self.term.clear();
        self.selected = 0;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Returns where to go once something was chosen.
    pub fn show(
        &mut self,
        context: &Context,
        state: &State,
        images: &mut Images,
    ) -> Option<Target> {
        if !self.open {
            return None;
        }
        let (up, down, enter, escape) = context.input_mut(|input| {
            (
                input.consume_key(Modifiers::NONE, Key::ArrowUp),
                input.consume_key(Modifiers::NONE, Key::ArrowDown),
                input.consume_key(Modifiers::NONE, Key::Enter),
                input.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if escape {
            self.open = false;
            return None;
        }
        let entries = entries(state, &self.term.trim().to_lowercase());
        if down {
            self.selected += 1;
        }
        if up {
            self.selected = self.selected.saturating_sub(1);
        }
        self.selected = self.selected.min(entries.len().saturating_sub(1));
        let moved = up || down;
        let mut chosen = enter
            .then(|| entries.get(self.selected))
            .flatten()
            .map(|entry| entry.target.clone());

        let screen = context.content_rect();
        let backdrop = Area::new(Id::unique("palette backdrop"))
            .order(Order::Foreground)
            .fixed_pos(screen.min)
            .show(context, |ui| {
                let (rect, response) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, Color32::from_black_alpha(130));
                response
            });
        let clicked_beside = backdrop.inner.clicked();
        let area = Area::new(Id::unique("palette"))
            .order(Order::Tooltip)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 90.0));
        area.show(context, |ui| {
            let stroke = egui::Stroke::new(1.0, theme::accent().gamma_multiply(0.5));
            theme::card().stroke(stroke).show(ui, |ui| {
                ui.set_width(WIDTH);
                let hint = "Games, friends, pages…";
                let field = widgets::search_field(ui, &mut self.term, hint, WIDTH);
                field.request_focus();
                if field.changed() {
                    self.selected = 0;
                }
                ui.add_space(4.0);
                ScrollArea::vertical().max_height(ROW * 8.5).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (index, entry) in entries.iter().enumerate() {
                        let size = vec2(ui.available_width(), ROW);
                        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                        let response = widgets::clickable(response, &entry.title);
                        if index == self.selected {
                            ui.painter().rect_filled(rect, 8.0, RAISED);
                            if moved {
                                response.scroll_to_me(None);
                            }
                        } else if response.hovered() {
                            ui.painter().rect_filled(rect, 8.0, theme::HOVERED);
                        }
                        let picture =
                            Rect::from_min_size(rect.min + vec2(8.0, 7.0), vec2(68.0, 32.0));
                        paint_picture(ui, images, &entry.target, picture);
                        let at = pos2(picture.right() + 14.0, rect.center().y - 10.0);
                        let width = rect.right() - at.x - 90.0;
                        widgets::text_line(ui, at, width, &entry.title, theme::strong(15.0), TEXT);
                        let at = pos2(rect.right() - 14.0, rect.center().y);
                        let font = theme::body(12.5);
                        ui.painter()
                            .text(at, Align2::RIGHT_CENTER, entry.detail, font, MUTED);
                        if response.clicked() {
                            chosen = Some(entry.target.clone());
                        }
                    }
                });
            });
        });
        if chosen.is_some() || clicked_beside {
            self.open = false;
        }
        chosen
    }
}

fn paint_picture(ui: &egui::Ui, images: &mut Images, target: &Target, rect: Rect) {
    let icon = match target {
        Target::App(id) if *id < FIRST_OWN_ID => {
            let header = [app_artwork(*id, ArtworkKind::Header, None)];
            images.paint(ui, rect, &header, 5, Color32::WHITE, "");
            return;
        }
        Target::App(_) | Target::AddGame => Icon::Play,
        Target::Friend(_) | Target::AddFriend => Icon::Friends,
        Target::SearchStore(_) => Icon::Search,
        Target::Tab(Tab::Store) => Icon::Store,
        Target::Tab(Tab::Downloads) => Icon::Download,
        Target::Tab(_) | Target::Section(_) | Target::Shortcuts => Icon::Library,
    };
    icon.paint(ui.painter(), rect.center(), 18.0, theme::accent());
}

/// Dialogs that can be opened from here.
pub fn dialog(target: &Target) -> Option<Dialog> {
    Some(match target {
        Target::AddGame => Dialog::OwnGame(Default::default()),
        Target::AddFriend => Dialog::AddFriend {
            text: String::new(),
            asked: None,
        },
        Target::Shortcuts => Dialog::Shortcuts,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn better_matches_come_first() {
        assert_eq!(rank("Portal 2", "por"), Some(0));
        assert_eq!(rank("Half-Life 2", "life"), Some(1));
        assert_eq!(rank("Terraria", "rar"), Some(2));
        assert_eq!(rank("Half-Life 2", "hl2"), Some(3));
        assert_eq!(rank("Portal 2", "x"), None);
        let state = State::new(Default::default(), Default::default());
        let found = entries(&state, "invent");
        assert!(found[0].target == Target::Section("inventory"));
        assert!(matches!(
            found.last().map(|entry| &entry.target),
            Some(Target::SearchStore(term)) if term == "invent"
        ));
    }
}
