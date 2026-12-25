use super::app_page::{AppPageView, quick_menu};
use super::{format_age, format_bytes, format_playtime};
use crate::images::{Images, app_artwork};
use crate::state::{Dialog, State};
use crate::theme::{self, MUTED, PLAY, RADIUS, TEXT};
use crate::widgets::{self, Icon};
use eframe::egui::{self, Color32, Rect, ScrollArea, Sense, Ui, pos2, vec2};
use rustysteam_app::settings::FIRST_OWN_ID;
use rustysteam_library::AppKind;
use rustysteam_store::{Artwork, ArtworkKind};
use std::cmp::Reverse;
use std::collections::BTreeMap;

const LIST_WIDTH: f32 = 268.0;
const ROW_HEIGHT: f32 = 34.0;

/// A game that is installed, owned, or both.
struct Entry {
    app_id: u32,
    name: String,
    tool: bool,
    installed: bool,
    managed: bool,
    steam: bool,
    update: bool,
    size: u64,
    last_played: u64,
    minutes: u64,
    cover: Option<String>,
    hero: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Filter {
    #[default]
    All,
    Installed,
    Managed,
    Steam,
    Favorites,
    Own,
    Tools,
    Hidden,
}

impl Filter {
    const ALL: [(Self, &str, &str); 8] = [
        (Self::All, "All", "Every game on your account"),
        (Self::Installed, "Installed", "Ready to play"),
        (
            Self::Managed,
            "Standalone",
            "Installed and managed by RustySteam",
        ),
        (
            Self::Steam,
            "Steam",
            "Installed by the official Steam client",
        ),
        (
            Self::Favorites,
            "Favorites",
            "Games you have marked with a star",
        ),
        (Self::Own, "Non-Steam", "Programs you have added yourself"),
        (Self::Tools, "Tools", "Servers, SDKs and other tools"),
        (Self::Hidden, "Hidden", "Games you have hidden"),
    ];

    fn admits(self, entry: &Entry, favorite: bool, hidden: bool) -> bool {
        if hidden != (self == Self::Hidden) {
            return false;
        }
        match self {
            Self::Hidden => true,
            Self::Own => entry.app_id >= FIRST_OWN_ID,
            Self::All => !entry.tool,
            Self::Installed => entry.installed,
            Self::Managed => entry.managed,
            Self::Steam => entry.steam,
            Self::Favorites => favorite,
            Self::Tools => entry.tool,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Order {
    #[default]
    Name,
    Recent,
    Playtime,
    Size,
}

impl Order {
    const ALL: [(Self, &str); 4] = [
        (Self::Name, "Name"),
        (Self::Recent, "Last played"),
        (Self::Playtime, "Playtime"),
        (Self::Size, "Size on disk"),
    ];

    fn label(self) -> &'static str {
        let found = Self::ALL.iter().find(|(order, _)| *order == self);
        found.map_or("", |(_, label)| label)
    }
}

#[derive(Default)]
pub struct LibraryView {
    search: String,
    filter: Filter,
    order: Order,
    /// Name of the collection that is shown.
    collection: Option<String>,
    as_list: bool,
    entries: Vec<Entry>,
    /// The state from which `entries` was built.
    built_for: Option<(u64, usize, String, Filter, Order, Option<String>)>,
}

impl LibraryView {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        state: &mut State,
        images: &mut Images,
        page: &mut AppPageView,
    ) {
        self.rebuild(state);
        egui::Panel::left("games")
            .exact_size(LIST_WIDTH)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new())
            .show(ui, |ui| self.sidebar(ui, state, images));
        let frame = egui::Frame::new().inner_margin(egui::Margin {
            left: 18,
            ..egui::Margin::ZERO
        });
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            let shown = widgets::entrance(ui, egui::Id::unique("library page"), state.open_app);
            ui.multiply_opacity(shown);
            match state.open_app {
                Some(app_id) => page.show(ui, state, images, app_id),
                None => self.overview(ui, state, images),
            }
        });
    }

    fn sidebar(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images) {
        widgets::search_field(ui, &mut self.search, "Search your games", LIST_WIDTH - 6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (filter, label, hint) in Filter::ALL {
                let settings = &state.settings;
                // Only offered once there is something in them.
                let empty = match filter {
                    Filter::Own => settings.own_games.is_empty(),
                    Filter::Hidden => settings.hidden.is_empty(),
                    _ => false,
                };
                if empty && self.filter != filter {
                    continue;
                }
                if widgets::chip(ui, self.filter == filter, label, hint) {
                    self.filter = filter;
                    state.open_app = None;
                }
            }
        });
        self.collections(ui, state);
        ui.horizontal(|ui| {
            ui.label(theme::muted(format!("{} games", self.entries.len())).size(13.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                egui::ComboBox::from_id_salt("order")
                    .selected_text(self.order.label())
                    .width(112.0)
                    .show_ui(ui, |ui| {
                        for (order, label) in Order::ALL {
                            ui.selectable_value(&mut self.order, order, label);
                        }
                    });
            });
        });
        let entries = &self.entries;
        // Has to be known before the visible rows are worked out.
        ui.spacing_mut().item_spacing.y = 0.0;
        ScrollArea::vertical()
            .id_salt("game list")
            .auto_shrink(false)
            .show_rows(ui, ROW_HEIGHT, entries.len(), |ui, range| {
                for entry in &entries[range] {
                    row(ui, state, images, entry);
                }
            });
    }

    /// Lets the user pick a collection, or fetch those of the official client.
    fn collections(&mut self, ui: &mut Ui, state: &mut State) {
        let known = |name: &String| {
            let mut collections = state.settings.collections.iter();
            collections.any(|collection| collection.name == *name)
        };
        self.collection = self.collection.take().filter(known);
        let shown = self.collection.as_deref().unwrap_or("All collections");
        egui::ComboBox::from_id_salt("collection")
            .selected_text(shown.to_owned())
            .width(LIST_WIDTH - 24.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.collection, None, "All collections");
                for collection in &state.settings.collections {
                    let label = format!("{} ({})", collection.name, collection.apps.len());
                    let choice = Some(collection.name.clone());
                    ui.selectable_value(&mut self.collection, choice, label);
                }
                if state.is_signed_in() {
                    ui.separator();
                    let hint = "Copies the collections you have made in the official client";
                    if ui.button("Import from Steam").on_hover_text(hint).clicked() {
                        state.import_collections();
                        ui.close();
                    }
                }
                if let Some(name) = self.collection.clone() {
                    let hint = "The games stay where they are";
                    let label = format!("Delete “{name}”");
                    if ui.button(label).on_hover_text(hint).clicked() {
                        let collections = &mut state.settings.collections;
                        collections.retain(|collection| collection.name != name);
                        state.settings_changed = true;
                        self.collection = None;
                        ui.close();
                    }
                }
            });
    }

    fn overview(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images) {
        ui.horizontal(|ui| {
            ui.heading(if self.search.trim().is_empty() {
                "Library"
            } else {
                "Search results"
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let hint = "Looks for newly bought games and scans the libraries again";
                if ui.button("Refresh licenses").on_hover_text(hint).clicked() {
                    state.refresh_licenses();
                }
                let label = if self.as_list {
                    "Show as grid"
                } else {
                    "Show as list"
                };
                if ui.button(label).clicked() {
                    self.as_list = !self.as_list;
                }
                let hint = "Any program on this computer. You can also drag it into the window.";
                if ui.button("Add a game").on_hover_text(hint).clicked() {
                    state.dialog = Some(Dialog::OwnGame(Default::default()));
                }
            });
        });
        ui.add_space(4.0);
        if self.filter == Filter::Steam && !state.settings.detect_steam {
            detect_steam(ui, state);
            return;
        }
        ScrollArea::vertical()
            .id_salt("overview")
            .auto_shrink(false)
            .show(ui, |ui| {
                if self.search.trim().is_empty()
                    && self.filter == Filter::All
                    && self.collection.is_none()
                {
                    self.continue_playing(ui, state, images);
                    self.recent(ui, state, images);
                    news(ui, state, images);
                    ui.label(theme::title("All games", 17.0));
                }
                if self.entries.is_empty() {
                    let (headline, hint) = self.nothing(state);
                    widgets::empty_state(ui, Icon::Library, headline, hint);
                    return;
                }
                if self.as_list {
                    for entry in &self.entries {
                        detail_row(ui, state, images, entry);
                    }
                    return;
                }
                let text_height = 48.0;
                let height = |width: f32| width * 1.5 + text_height;
                widgets::tile_grid(ui, self.entries.len(), 146.0, height, |ui, index, rect| {
                    cover_tile(ui, state, images, &self.entries[index], rect, text_height);
                });
            });
    }

    fn nothing(&self, state: &State) -> (&'static str, &'static str) {
        if !self.search.trim().is_empty() {
            return ("Nothing found", "Try another name or filter.");
        }
        match self.filter {
            Filter::All if state.is_signed_in() => (
                "Your library is empty",
                "Your games will appear here once they are loaded.",
            ),
            Filter::All => ("Your library is empty", "Sign in to see the games you own."),
            Filter::Favorites => ("No favorites yet", "Mark a game with the star on its page."),
            Filter::Managed => (
                "Nothing installed by RustySteam yet",
                "Open a game you own and choose Install.",
            ),
            _ => ("Nothing here", "No game matches this filter."),
        }
    }

    /// A banner for the game that was played last.
    fn continue_playing(&self, ui: &mut Ui, state: &mut State, images: &mut Images) {
        let played = self.entries.iter().filter(|entry| entry.last_played > 0);
        let latest = played.max_by_key(|entry| (entry.installed, entry.last_played));
        let Some(entry) = latest else { return };
        let size = vec2(ui.available_width(), 220.0);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let artwork = [
            app_artwork(entry.app_id, ArtworkKind::Hero, entry.hero.as_deref()),
            app_artwork(entry.app_id, ArtworkKind::Header, None),
        ];
        let look = (Color32::WHITE, 0.0);
        paint_entry(ui, images, entry, rect, &artwork, RADIUS, look);
        let shade = Rect::from_min_max(pos2(rect.left(), rect.top() + 50.0), rect.max);
        widgets::fade(ui.painter(), shade, theme::BACKGROUND);
        let left = rect.left() + 22.0;
        let line = |top: f32, text: &str, font, color| {
            let at = pos2(left, rect.bottom() - top);
            widgets::text_line(ui, at, rect.width() - 44.0, text, font, color);
        };
        let mut played = format!("Last played {}", format_age(entry.last_played));
        if entry.minutes > 0 {
            played += &format!("  ·  {}", format_playtime(entry.minutes));
        }
        line(126.0, &entry.name, theme::strong(28.0), TEXT);
        line(88.0, &played, theme::body(14.0), TEXT);
        let buttons = Rect::from_min_size(pos2(left, rect.bottom() - 58.0), vec2(420.0, 42.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(buttons), |ui| {
            ui.horizontal(|ui| {
                if entry.installed
                    && widgets::icon_button(ui, Icon::Play, "Play", PLAY, 42.0).clicked()
                {
                    state.play(entry.app_id);
                }
                let details = egui::Button::new("Details").min_size(vec2(96.0, 42.0));
                if ui.add(details).clicked() {
                    state.show_app(entry.app_id);
                }
            });
        });
        ui.add_space(8.0);
    }

    /// A row of the games that were played last, after the one in the banner.
    fn recent(&self, ui: &mut Ui, state: &mut State, images: &mut Images) {
        const TILE: f32 = 210.0;
        let mut recent: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| entry.last_played > 0)
            .collect();
        // Below this, the grid shows the same.
        if recent.len() < 4 {
            return;
        }
        recent.sort_by_key(|entry| Reverse(entry.last_played));
        ui.label(theme::title("Recently played", 17.0));
        let count = (((ui.available_width() + 16.0) / (TILE + 16.0)) as usize).max(1);
        let recent = &recent[..recent.len().min(count)];
        ui.push_id("recent", |ui| {
            let height = |width: f32| width * 215.0 / 460.0 + 46.0;
            widgets::tile_grid(ui, recent.len(), TILE, height, |ui, index, rect| {
                let entry = recent[index];
                let id = ui.scope_id().with(entry.app_id);
                let response = widgets::tile(ui, id, rect, &entry.name);
                let picture = rect.with_max_y(rect.bottom() - 46.0);
                let [_, hero, header] = artwork(entry);
                let zoom = widgets::glow(ui, &response) * 0.06;
                let look = (Color32::WHITE, zoom);
                paint_entry(ui, images, entry, picture, &[header, hero], RADIUS, look);
                widgets::highlight(ui, &response, picture);
                let at = pos2(rect.left(), picture.bottom() + 6.0);
                let width = rect.width();
                widgets::text_line(ui, at, width, &entry.name, theme::strong(13.5), TEXT);
                let at = at + vec2(0.0, 19.0);
                let age = format_age(entry.last_played);
                widgets::text_line(ui, at, width, &age, theme::body(12.0), MUTED);
                if response.clicked() {
                    state.show_app(entry.app_id);
                }
                response.context_menu(|ui| quick_menu(ui, state, entry.app_id));
            });
        });
        ui.add_space(8.0);
    }

    fn rebuild(&mut self, state: &State) {
        let search = self.search.trim().to_lowercase();
        let favorites = state.settings.favorites.len();
        let key = (
            state.library_revision,
            favorites,
            search,
            self.filter,
            self.order,
            self.collection.clone(),
        );
        if self.built_for.as_ref() == Some(&key) {
            return;
        }
        let mut entries = entries(state);
        let collections = state.settings.collections.iter();
        let collection = self.collection.as_ref();
        let collection = collection.and_then(|name| {
            let mut collections = collections.clone();
            collections.find(|collection| collection.name == *name)
        });
        entries.retain(|entry| {
            let favorite = state.settings.favorites.contains(&entry.app_id);
            let hidden = state.settings.hidden.contains(&entry.app_id);
            let collected = collection.is_none_or(|found| found.apps.contains(&entry.app_id));
            collected
                && self.filter.admits(entry, favorite, hidden)
                && entry.name.to_lowercase().contains(&key.2)
        });
        entries.sort_by_cached_key(|entry| entry.name.to_lowercase());
        // Stable, so equal entries stay in alphabetical order.
        match self.order {
            Order::Name => {}
            Order::Recent => entries.sort_by_key(|entry| Reverse(entry.last_played)),
            Order::Playtime => entries.sort_by_key(|entry| Reverse(entry.minutes)),
            Order::Size => entries.sort_by_key(|entry| Reverse(entry.size)),
        }
        self.entries = entries;
        self.built_for = Some(key);
    }
}

fn entries(state: &State) -> Vec<Entry> {
    let new = |app_id: u32, name: &str| {
        let listing = state.listings.get(&app_id);
        Entry {
            app_id,
            name: name.to_owned(),
            tool: false,
            installed: false,
            managed: false,
            steam: false,
            update: state.has_update(app_id),
            size: 0,
            last_played: 0,
            minutes: 0,
            cover: listing.and_then(|listing| listing.cover.clone()),
            hero: listing.and_then(|listing| listing.hero.clone()),
        }
    };
    let mut entries = BTreeMap::new();
    for app in state.owned.iter().filter(|app| app.kind.is_launchable()) {
        let mut entry = new(app.id, &app.name);
        entry.tool = app.kind == AppKind::Tool;
        entry.cover.clone_from(&app.cover);
        entry.hero.clone_from(&app.hero);
        entries.insert(app.id, entry);
    }
    for app in &state.library.apps {
        let manifest = &app.manifest;
        let id = manifest.app_id;
        let entry = entries.entry(id).or_insert_with(|| new(id, &manifest.name));
        entry.steam = manifest.is_installed();
        entry.installed = entry.steam;
        entry.size = manifest.size_on_disk;
        entry.last_played = manifest.last_played;
    }
    for (id, local) in &state.storage.games {
        let game = &local.game;
        let entry = entries.entry(*id).or_insert_with(|| new(*id, &game.name));
        entry.managed = true;
        entry.installed |= state.storage.installed(*id).is_some();
        entry.size = game.size;
        entry.last_played = entry.last_played.max(game.last_played);
        entry.minutes = game.seconds_played / 60;
    }
    for (id, played) in &state.playtimes {
        if let Some(entry) = entries.get_mut(id) {
            entry.minutes = entry.minutes.max(played.minutes.into());
            entry.last_played = entry.last_played.max(played.last_played);
        }
    }
    for own in &state.settings.own_games {
        let mut entry = new(own.id, &own.name);
        entry.installed = true;
        entry.last_played = own.last_played;
        entry.minutes = own.seconds_played / 60;
        entries.insert(own.id, entry);
    }
    entries.into_values().collect()
}

fn detect_steam(ui: &mut Ui, state: &mut State) {
    widgets::empty_state(
        ui,
        Icon::Library,
        "Steam detection is off",
        "RustySteam can also list games that the official client has installed.",
    );
    ui.vertical_centered(|ui| {
        if widgets::wide_button(ui, "Turn on", vec2(140.0, 40.0)).clicked() {
            super::settings::set_detection(state, true);
        }
    });
}

/// The latest announcements about recently played games.
fn news(ui: &mut Ui, state: &mut State, images: &mut Images) {
    const COUNT: usize = 3;
    if state.news.is_empty() {
        return;
    }
    let news: Vec<_> = state.news.iter().take(COUNT).cloned().collect();
    ui.label(theme::title("News from your games", 17.0));
    super::news_cards(ui, state, images, &news);
    ui.add_space(8.0);
}

/// Own programs have none, which is found out without asking Steam.
fn artwork(entry: &Entry) -> [Artwork; 3] {
    if entry.app_id >= FIRST_OWN_ID {
        return [const { Artwork::Avatar(String::new()) }; 3];
    }
    [
        app_artwork(entry.app_id, ArtworkKind::Cover, entry.cover.as_deref()),
        app_artwork(entry.app_id, ArtworkKind::Hero, entry.hero.as_deref()),
        app_artwork(entry.app_id, ArtworkKind::Header, None),
    ]
}

/// Paints the first of `candidates`, or an emblem for own programs.
fn paint_entry(
    ui: &Ui,
    images: &mut Images,
    entry: &Entry,
    rect: Rect,
    candidates: &[Artwork],
    radius: u8,
    (tint, zoom): (Color32, f32),
) {
    if entry.app_id >= FIRST_OWN_ID {
        widgets::emblem(ui, rect, radius, &entry.name);
        return;
    }
    // Small pictures have the name next to them.
    let fallback = if rect.width() > 120.0 {
        &entry.name
    } else {
        ""
    };
    images.paint_zoomed(ui, rect, candidates, radius, tint, fallback, zoom);
}

/// Games that are not installed are shown dimmed.
fn tint(entry: &Entry, highlighted: bool) -> Color32 {
    if entry.installed || highlighted {
        Color32::WHITE
    } else {
        Color32::from_gray(135)
    }
}

fn detail(entry: &Entry) -> String {
    match (entry.installed, entry.size) {
        _ if entry.managed && !entry.installed => "Incomplete".to_owned(),
        (false, _) => "Not installed".to_owned(),
        _ if entry.update => "Update available".to_owned(),
        _ if entry.app_id >= FIRST_OWN_ID => "Your own program".to_owned(),
        (true, 0) => "Installed".to_owned(),
        (true, size) => format_bytes(size),
    }
}

/// A line of the sidebar.
fn row(ui: &mut Ui, state: &mut State, images: &mut Images, entry: &Entry) {
    let size = vec2(ui.available_width(), ROW_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = widgets::clickable(response, &entry.name);
    let selected = state.open_app == Some(entry.app_id);
    let highlighted = response.hovered() || response.has_focus();
    if selected || highlighted {
        let fill = if selected {
            theme::RAISED
        } else {
            theme::SURFACE
        };
        ui.painter()
            .rect_filled(rect.shrink2(vec2(0.0, 1.0)), 7.0, fill);
    }
    let picture = Rect::from_min_size(rect.min + vec2(6.0, 5.0), vec2(40.0, 24.0));
    let [_, hero, header] = artwork(entry);
    let look = (tint(entry, selected), 0.0);
    paint_entry(ui, images, entry, picture, &[header, hero], 4, look);
    let running = state.running.contains(&entry.app_id);
    let color = match entry.installed {
        _ if running => theme::IN_GAME,
        true => TEXT,
        false => MUTED,
    };
    let at = pos2(picture.right() + 10.0, rect.center().y - 9.0);
    let mark = if entry.update || running { 18.0 } else { 0.0 };
    let width = rect.right() - at.x - 6.0 - mark;
    widgets::text_line(ui, at, width, &entry.name, theme::body(14.0), color);
    if mark > 0.0 {
        let color = if running {
            theme::IN_GAME
        } else {
            theme::accent()
        };
        let center = pos2(rect.right() - 12.0, rect.center().y);
        ui.painter().circle_filled(center, 4.0, color);
    }
    if response.clicked() {
        state.show_app(entry.app_id);
    }
    if response.double_clicked() && entry.installed && !running {
        state.play(entry.app_id);
    }
    response.context_menu(|ui| quick_menu(ui, state, entry.app_id));
}

/// A line of the list that can replace the grid.
fn detail_row(ui: &mut Ui, state: &mut State, images: &mut Images, entry: &Entry) {
    let size = vec2(ui.available_width(), 58.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let response = widgets::clickable(response, &entry.name);
    let highlighted = response.hovered() || response.has_focus();
    let fill = if highlighted {
        theme::RAISED
    } else {
        theme::SURFACE
    };
    ui.painter().rect_filled(rect, 8.0, fill);
    let picture = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(90.0, 42.0));
    let [_, hero, header] = artwork(entry);
    let look = (tint(entry, highlighted), 0.0);
    paint_entry(ui, images, entry, picture, &[header, hero], 5, look);
    let left = picture.right() + 14.0;
    let columns = rect.width() * 0.5;
    let name_at = pos2(left, rect.top() + 11.0);
    let width = columns - 60.0;
    widgets::text_line(ui, name_at, width, &entry.name, theme::strong(15.0), TEXT);
    let at = pos2(left, rect.top() + 31.0);
    widgets::text_line(ui, at, width, &detail(entry), theme::body(12.5), MUTED);
    let played = match entry.last_played {
        0 => "Never played".to_owned(),
        time => format!("Played {}", format_age(time)),
    };
    let at = pos2(rect.left() + columns + 60.0, rect.center().y - 9.0);
    widgets::text_line(ui, at, columns * 0.42, &played, theme::body(13.0), MUTED);
    if entry.minutes > 0 {
        let at = pos2(rect.left() + columns * 1.5 + 60.0, rect.center().y - 9.0);
        let time = format_playtime(entry.minutes);
        widgets::text_line(ui, at, columns * 0.4, &time, theme::body(13.0), MUTED);
    }
    if response.clicked() {
        state.show_app(entry.app_id);
    }
    response.context_menu(|ui| quick_menu(ui, state, entry.app_id));
}

fn cover_tile(
    ui: &mut Ui,
    state: &mut State,
    images: &mut Images,
    entry: &Entry,
    rect: Rect,
    text_height: f32,
) {
    let cover = rect.with_max_y(rect.bottom() - text_height);
    let id = ui.scope_id().with(("cover", entry.app_id));
    let response = widgets::tile(ui, id, rect, &entry.name);
    // Rises a little under the pointer.
    let glow = widgets::glow(ui, &response);
    let raised = cover.translate(vec2(0.0, -glow * 5.0));
    let color = tint(entry, response.hovered());
    let zoom = glow * 0.07;
    let look = (color, zoom);
    paint_entry(ui, images, entry, raised, &artwork(entry), RADIUS, look);
    widgets::highlight(ui, &response, raised);

    let width = rect.width();
    let name_at = pos2(rect.left(), cover.bottom() + 6.0);
    widgets::text_line(ui, name_at, width, &entry.name, theme::strong(14.0), TEXT);
    let at = pos2(rect.left(), cover.bottom() + 25.0);
    let color = if entry.update { theme::accent() } else { MUTED };
    widgets::text_line(ui, at, width, &detail(entry), theme::body(12.5), color);

    // The button must be registered after the tile to be on top of it.
    if entry.installed && ui.rect_contains_pointer(cover) {
        let center = raised.right_bottom() - vec2(30.0, 30.0);
        if widgets::round_button(ui, id.with("play"), center, Icon::Play, "Play", PLAY) {
            state.play(entry.app_id);
            return;
        }
    }
    if response.clicked() {
        state.show_app(entry.app_id);
    }
    response.context_menu(|ui| quick_menu(ui, state, entry.app_id));
}
