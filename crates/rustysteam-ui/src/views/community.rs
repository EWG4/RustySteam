//! Steam's community as screens of the application. What only the website can do is a button that
//! opens the page inside the window.

use super::{BROWSER_NOTE, PAYMENT_NOTE, format_age, format_bytes};
use crate::images::Images;
use crate::state::{Remote, State};
use crate::theme::{self, GOOD, MUTED, RADIUS, RAISED, SURFACE, TEXT, WARNING};
use crate::web::WebPanel;
use crate::widgets::{self, Icon};
use eframe::egui::{
    self, Align, Color32, Label, Layout, Rect, RichText, ScrollArea, Sense, Ui, Vec2, pos2, vec2,
};
use rustysteam_app::backend::{Action, Answer, Query, WebPage};
use rustysteam_community::account::{Item, REWARD_KINDS, TradeOffer};
use rustysteam_community::files::{FileKind, FileOrder, PublishedFile};
use rustysteam_community::market;
use rustysteam_store::Artwork;
use std::rc::Rc;

const MENU_WIDTH: f32 = 190.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
enum Section {
    #[default]
    Profile,
    Notifications,
    Inventory,
    Trades,
    Market,
    Points,
    Hub,
    Screenshots,
    Cloud,
    Family,
}

impl Section {
    const ALL: [(Self, &str); 10] = [
        (Self::Profile, "Profile"),
        (Self::Notifications, "Notifications"),
        (Self::Inventory, "Inventory"),
        (Self::Trades, "Trade offers"),
        (Self::Market, "Market"),
        (Self::Points, "Points Shop"),
        (Self::Hub, "Game hubs"),
        (Self::Screenshots, "My screenshots"),
        (Self::Cloud, "Cloud saves"),
        (Self::Family, "Steam Family"),
    ];

    fn needs_account(self) -> bool {
        !matches!(self, Self::Market | Self::Hub)
    }
}

/// What there is about a game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HubSection {
    #[default]
    Workshop,
    Guides,
    Discussions,
    Screenshots,
    Artwork,
}

impl HubSection {
    const ALL: [(Self, &str); 5] = [
        (Self::Workshop, "Workshop"),
        (Self::Guides, "Guides"),
        (Self::Discussions, "Discussions"),
        (Self::Screenshots, "Screenshots"),
        (Self::Artwork, "Artwork"),
    ];

    fn kind(self) -> Option<FileKind> {
        Some(match self {
            Self::Workshop => FileKind::Workshop,
            Self::Guides => FileKind::Guide,
            Self::Screenshots => FileKind::Screenshot,
            Self::Artwork => FileKind::Artwork,
            Self::Discussions => return None,
        })
    }
}

/// Games whose items can be traded, with the part of the inventory they are in.
const INVENTORIES: &[(u32, u64, &str)] = &[
    (753, 6, "Steam"),
    (730, 2, "Counter-Strike 2"),
    (440, 2, "Team Fortress 2"),
    (570, 2, "Dota 2"),
    (252490, 2, "Rust"),
    (578080, 2, "PUBG"),
];

/// What is shown instead of a list.
#[derive(Clone, PartialEq)]
enum Detail {
    File { id: u64, guide: bool },
    Thread { path: String, page: u32 },
}

pub struct CommunityView {
    section: Section,
    hub_app: Option<u32>,
    hub_section: HubSection,
    hub_search: String,
    /// The term that was searched for last.
    hub_term: String,
    order: FileOrder,
    own_only: bool,
    page: u32,
    detail: Option<Detail>,
    picker: String,
    inventory: usize,
    /// Starts of the parts of the inventory that were opened.
    inventory_parts: Vec<Option<u64>>,
    item: Option<Item>,
    market_search: String,
    market_term: String,
    market_app: Option<u32>,
    reward_kind: Option<u32>,
    reward_parts: Vec<Option<String>>,
    cloud_app: Option<u32>,
    family_search: String,
}

impl Default for CommunityView {
    fn default() -> Self {
        Self {
            section: Section::default(),
            hub_app: None,
            hub_section: HubSection::default(),
            hub_search: String::new(),
            hub_term: String::new(),
            order: FileOrder::default(),
            own_only: false,
            page: 1,
            detail: None,
            picker: String::new(),
            inventory: 0,
            inventory_parts: vec![None],
            item: None,
            market_search: String::new(),
            market_term: String::new(),
            market_app: None,
            reward_kind: None,
            reward_parts: vec![None],
            cloud_app: None,
            family_search: String::new(),
        }
    }
}

impl CommunityView {
    /// Opens a section by its name, or that of a game. Returns whether it exists.
    pub fn go(&mut self, state: &mut State, name: &str, app_id: Option<u32>) -> bool {
        let matches = |label: &str| {
            let label = label.to_lowercase();
            label.split(' ').any(|word| word == name)
        };
        if let Some(app_id) = app_id {
            let found = HubSection::ALL.iter().find(|(_, label)| matches(label));
            if let Some((section, _)) = found {
                state.hub = Some((app_id, *section));
            }
            return found.is_some();
        }
        let found = Section::ALL.iter().find(|(_, label)| matches(label));
        if let Some((section, _)) = found {
            self.open_section(*section);
        }
        found.is_some()
    }

    fn open_section(&mut self, section: Section) {
        self.section = section;
        self.page = 1;
        self.detail = None;
        self.item = None;
    }

    pub fn show(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images) {
        if let Some((app_id, section)) = state.hub.take() {
            self.section = Section::Hub;
            self.open_hub(app_id, section);
            state.look_up_names(vec![app_id]);
        }
        egui::Panel::left("community sections")
            .exact_size(MENU_WIDTH)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new())
            .show(ui, |ui| self.menu(ui, state));
        let frame = egui::Frame::new().inner_margin(egui::Margin {
            left: 18,
            ..egui::Margin::ZERO
        });
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            if self.section.needs_account() && !state.is_signed_in() {
                let hint = "Sign in to see what belongs to your account.";
                widgets::empty_state(ui, Icon::Friends, "You are not signed in", hint);
                return;
            }
            let shown = widgets::entrance(ui, egui::Id::unique("section"), self.section);
            ui.multiply_opacity(shown);
            match self.section {
                Section::Profile => profile(ui, state, images),
                Section::Notifications => notifications(ui, state, images),
                Section::Inventory => self.inventory(ui, state, images),
                Section::Trades => trades(ui, state, images),
                Section::Market => self.market(ui, state, images),
                Section::Points => self.points(ui, state, images),
                Section::Hub => self.hub(ui, state, images),
                Section::Screenshots => self.screenshots(ui, state, images),
                Section::Cloud => self.cloud(ui, state, images),
                Section::Family => self.family(ui, state, images),
            }
        });
    }

    fn menu(&mut self, ui: &mut Ui, state: &State) {
        ui.spacing_mut().item_spacing.y = 3.0;
        for (section, label) in Section::ALL {
            let count = match section {
                Section::Notifications => state.unread_notifications(),
                _ => 0,
            };
            if menu_item(ui, label, self.section == section, count) {
                self.open_section(section);
            }
        }
    }

    // --- Inventory and trading ------------------------------------------------------------------

    fn inventory(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images) {
        header(ui, "Inventory", |ui| {
            website(ui, state, "Trade on the website", WebPage::Inventory);
        });
        ui.horizontal_wrapped(|ui| {
            for (index, (_, _, name)) in INVENTORIES.iter().enumerate() {
                let hint = "Items of this game";
                if widgets::chip(ui, self.inventory == index, name, hint) {
                    self.inventory = index;
                    self.inventory_parts = vec![None];
                    self.item = None;
                }
            }
        });
        ui.add_space(4.0);
        let Some((app_id, context, _)) = INVENTORIES.get(self.inventory).copied() else {
            return;
        };
        if let Some(item) = self.item.clone() {
            egui::Panel::right("item")
                .exact_size(270.0)
                .resizable(false)
                .show_separator_line(false)
                .frame(theme::card())
                .show(ui, |ui| {
                    if !item_details(ui, state, images, &item) {
                        self.item = None;
                    }
                });
        }
        let start = self.inventory_parts.last().copied().flatten();
        let query = Query::Inventory {
            app_id,
            context,
            start,
        };
        let Some(answer) = remote(ui, state, &query) else {
            return;
        };
        let Answer::Inventory(inventory) = answer.as_ref() else {
            return;
        };
        if inventory.items.is_empty() {
            let hint = "There is nothing from this game in your inventory.";
            widgets::empty_state(ui, Icon::Library, "No items", hint);
            return;
        }
        let parts = self.inventory_parts.len();
        ui.horizontal(|ui| {
            ui.label(theme::muted(format!("{} items", inventory.total)));
            let more = inventory.next.is_some();
            if let Some(forward) = pager(ui, parts as u32, None, parts > 1, more) {
                if forward {
                    self.inventory_parts.push(inventory.next);
                } else {
                    self.inventory_parts.pop();
                }
            }
        });
        let mut clicked = None;
        ScrollArea::vertical()
            .id_salt(("inventory", app_id, start))
            .auto_shrink(false)
            .show(ui, |ui| {
                let height = |width: f32| width + 42.0;
                widgets::tile_grid(
                    ui,
                    inventory.items.len(),
                    108.0,
                    height,
                    |ui, index, rect| {
                        let item = &inventory.items[index];
                        let amount = match item.amount {
                            1 => item.kind.clone(),
                            amount => format!("{amount} ×  {}", item.kind),
                        };
                        let tile = Tile {
                            id: item.asset_id,
                            picture: &item.picture,
                            title: &item.name,
                            detail: &amount,
                            color: color(&item.color),
                            contain: true,
                        };
                        if tile.show(ui, images, rect) {
                            clicked = Some(item.clone());
                        }
                    },
                );
            });
        if clicked.is_some() {
            self.item = clicked;
        }
    }

    // --- Market ---------------------------------------------------------------------------------

    fn market(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images) {
        header(ui, "Community Market", |ui| {
            website(ui, state, "My listings and orders", WebPage::Market);
        });
        ui.horizontal(|ui| {
            let hint = "Search for items, then press Enter";
            let field = widgets::search_field(ui, &mut self.market_search, hint, 320.0);
            if field.lost_focus() && self.market_search != self.market_term {
                self.market_term = self.market_search.clone();
            }
            let games = [(None, "All games")].into_iter().chain(
                INVENTORIES
                    .iter()
                    .map(|(app_id, _, name)| (Some(*app_id), *name)),
            );
            let chosen = games.clone().find(|(app, _)| *app == self.market_app);
            egui::ComboBox::from_id_salt("market game")
                .selected_text(chosen.map_or("All games", |(_, name)| name))
                .show_ui(ui, |ui| {
                    for (app_id, name) in games {
                        ui.selectable_value(&mut self.market_app, app_id, name);
                    }
                });
            ui.label(theme::muted("Prices in US dollars"));
        });
        ui.add_space(4.0);
        let query = Query::Market {
            term: self.market_term.clone(),
            app_id: self.market_app,
        };
        let Some(answer) = remote(ui, state, &query) else {
            return;
        };
        let Answer::Market(items) = answer.as_ref() else {
            return;
        };
        if items.len() >= market::MAX_RESULTS && !self.market_term.trim().is_empty() {
            let text = "These are the first 100 results. A longer name finds the others.";
            ui.label(theme::muted(text).size(12.5));
        }
        if items.is_empty() {
            widgets::empty_state(ui, Icon::Search, "Nothing found", "Try another name.");
            return;
        }
        ScrollArea::vertical()
            .id_salt("market")
            .auto_shrink(false)
            .show(ui, |ui| {
                for item in items {
                    let open = row(
                        ui,
                        images,
                        &item.picture,
                        &item.name,
                        color(&item.color),
                        &format!("{}  ·  {}", item.app_name, item.kind),
                        |ui| {
                            ui.label(theme::title(&item.price, 16.0));
                            ui.label(theme::muted(format!("{} offers", item.offers)));
                        },
                    );
                    if open.on_hover_text("Shows the item's page").clicked() {
                        state.open_web(WebPage::MarketItem {
                            app_id: item.app_id,
                            hash_name: item.hash_name.clone(),
                        });
                    }
                }
            });
    }

    // --- Points Shop ----------------------------------------------------------------------------

    fn points(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images) {
        let points = match state.ask(&Query::Points) {
            Remote::Ready(answer) => match answer.as_ref() {
                Answer::Points(points) => Some(*points),
                _ => None,
            },
            _ => None,
        };
        header(ui, "Points Shop", |ui| {
            website(ui, state, "Spend points", WebPage::Points);
            if let Some(points) = points {
                let text = format!("{} points", grouped(points));
                ui.label(theme::title(text, 16.0).color(theme::accent()));
            }
        });
        ui.horizontal_wrapped(|ui| {
            let kinds = REWARD_KINDS.iter().map(|(kind, name)| (Some(*kind), *name));
            for (kind, name) in [(None, "Everything")].into_iter().chain(kinds) {
                if widgets::chip(ui, self.reward_kind == kind, name, "Show these items") {
                    self.reward_kind = kind;
                    self.reward_parts = vec![None];
                }
            }
        });
        ui.add_space(4.0);
        let query = Query::Rewards {
            kind: self.reward_kind,
            app_id: None,
            cursor: self.reward_parts.last().cloned().flatten(),
        };
        let Some(answer) = remote(ui, state, &query) else {
            return;
        };
        let Answer::Rewards(rewards) = answer.as_ref() else {
            return;
        };
        let parts = self.reward_parts.len();
        let more = rewards.next.is_some();
        if let Some(forward) = pager(ui, parts as u32, None, parts > 1, more) {
            if forward {
                self.reward_parts.push(rewards.next.clone());
            } else {
                self.reward_parts.pop();
            }
        }
        ScrollArea::vertical()
            .id_salt(("rewards", self.reward_kind, parts))
            .auto_shrink(false)
            .show(ui, |ui| {
                let height = |width: f32| width * 0.7 + 46.0;
                widgets::tile_grid(ui, rewards.items.len(), 164.0, height, |ui, index, rect| {
                    let reward = &rewards.items[index];
                    let cost = format!("{} points", grouped(reward.cost));
                    let tile = Tile {
                        id: reward.id.into(),
                        picture: &reward.picture,
                        title: &reward.name,
                        detail: &cost,
                        color: TEXT,
                        contain: true,
                    };
                    if tile.show(ui, images, rect) {
                        state.open_web(WebPage::Reward {
                            app_id: reward.app_id,
                            id: reward.id,
                        });
                    }
                });
            });
    }

    // --- Game hubs ------------------------------------------------------------------------------

    fn open_hub(&mut self, app_id: u32, section: HubSection) {
        self.hub_app = Some(app_id);
        self.hub_section = section;
        self.hub_search.clear();
        self.hub_term.clear();
        self.own_only = false;
        self.page = 1;
        self.detail = None;
    }

    fn hub(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images) {
        let Some(app_id) = self.hub_app else {
            self.pick_game(ui, state, images);
            return;
        };
        if let Some(detail) = self.detail.clone() {
            if widgets::icon_button(ui, Icon::Back, "Back", RAISED, 32.0).clicked() {
                self.detail = None;
            }
            match detail {
                Detail::File { id, guide } => file(ui, state, images, app_id, id, guide),
                Detail::Thread { path, page } => {
                    if let Some(page) = thread(ui, state, images, &path, page) {
                        self.detail = Some(Detail::Thread { path, page });
                    }
                }
            }
            return;
        }
        header(ui, &state.name_of(app_id), |ui| {
            website(ui, state, "Post on the website", WebPage::Hub(app_id));
            if ui.button("Other game").clicked() {
                self.hub_app = None;
            }
        });
        ui.horizontal(|ui| {
            for (section, label) in HubSection::ALL {
                if widgets::chip(ui, self.hub_section == section, label, "From the community") {
                    self.open_hub(app_id, section);
                }
            }
        });
        match self.hub_section.kind() {
            Some(kind) => self.files(ui, state, images, app_id, kind),
            None => self.topics(ui, state, app_id),
        }
    }

    fn pick_game(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images) {
        header(ui, "Game hubs", |_| {});
        let hint = "Find a game";
        widgets::search_field(ui, &mut self.picker, hint, 320.0);
        let term = self.picker.trim().to_lowercase();
        let mut games: Vec<_> = state
            .owned
            .iter()
            .filter(|app| app.kind.is_launchable() && app.name.to_lowercase().contains(&term))
            .map(|app| {
                let played = state.playtimes.get(&app.id);
                let played = played.map_or(0, |played| played.last_played);
                (std::cmp::Reverse(played), app.id, app.name.clone())
            })
            .collect();
        games.sort();
        if games.is_empty() {
            let hint = "Open a game's page and choose Community hub under More.";
            widgets::empty_state(ui, Icon::Search, "No game found", hint);
            return;
        }
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let height = |width: f32| width * 215.0 / 460.0 + 30.0;
            widgets::tile_grid(ui, games.len(), 180.0, height, |ui, index, rect| {
                let (_, id, name) = &games[index];
                let picture = rect.with_max_y(rect.bottom() - 30.0);
                let response = widgets::tile(ui, ui.scope_id().with(id), rect, name);
                let header = rustysteam_store::ArtworkKind::Header;
                let hero = state.owned_app(*id).and_then(|app| app.hero.clone());
                let artwork = [
                    crate::images::app_artwork(*id, header, None),
                    crate::images::app_artwork(
                        *id,
                        rustysteam_store::ArtworkKind::Hero,
                        hero.as_deref(),
                    ),
                ];
                images.paint(ui, picture, &artwork, RADIUS, Color32::WHITE, name);
                widgets::highlight(ui, &response, picture);
                let at = pos2(rect.left(), picture.bottom() + 6.0);
                widgets::text_line(ui, at, rect.width(), name, theme::strong(13.5), TEXT);
                if response.clicked() {
                    self.open_hub(*id, HubSection::Workshop);
                }
            });
        });
    }

    fn files(
        &mut self,
        ui: &mut Ui,
        state: &mut State,
        images: &mut Images,
        app_id: u32,
        kind: FileKind,
    ) {
        ui.horizontal(|ui| {
            let hint = "Search, then press Enter";
            let field = widgets::search_field(ui, &mut self.hub_search, hint, 260.0);
            if field.lost_focus() && self.hub_search != self.hub_term {
                self.hub_term = self.hub_search.clone();
                self.page = 1;
            }
            for (order, label) in [
                (FileOrder::Popular, "Popular"),
                (FileOrder::TopRated, "Top rated"),
                (FileOrder::Newest, "Newest"),
            ] {
                let selected = !self.own_only && self.order == order;
                if ui.selectable_label(selected, label).clicked() {
                    self.order = order;
                    self.own_only = false;
                    self.page = 1;
                }
            }
            if kind == FileKind::Workshop
                && ui.selectable_label(self.own_only, "Subscribed").clicked()
            {
                self.own_only = true;
                self.page = 1;
            }
        });
        let page = self.page;
        let query = if self.own_only {
            Query::Subscriptions { app_id, page }
        } else {
            Query::Files {
                app_id,
                kind,
                order: self.order,
                search: self.hub_term.clone(),
                page,
            }
        };
        let Some(answer) = remote(ui, state, &query) else {
            return;
        };
        let Answer::Files(list) = answer.as_ref() else {
            return;
        };
        if list.files.is_empty() {
            let hint = "The community has not shared anything here, or nothing matches.";
            widgets::empty_state(ui, Icon::Search, "Nothing here", hint);
            return;
        }
        ui.horizontal(|ui| {
            ui.label(theme::muted(format!(
                "{} entries",
                grouped(list.total.into())
            )));
            let pages = list.pages();
            if let Some(forward) = pager(ui, page, Some(pages), page > 1, page < pages) {
                turn(&mut self.page, forward);
            }
        });
        let opened = file_grid(ui, images, &list.files, (kind as u8, page));
        if let Some(id) = opened {
            let guide = kind == FileKind::Guide;
            self.detail = Some(Detail::File { id, guide });
        }
    }

    fn topics(&mut self, ui: &mut Ui, state: &mut State, app_id: u32) {
        let query = Query::Topics {
            app_id,
            page: self.page,
        };
        let Some(answer) = remote(ui, state, &query) else {
            return;
        };
        let Answer::Topics(topics) = answer.as_ref() else {
            return;
        };
        if let Some(forward) = pager(ui, self.page, None, self.page > 1, topics.len() >= 10) {
            turn(&mut self.page, forward);
        }
        if topics.is_empty() {
            let hint = "This game has no discussions, or they are not public.";
            widgets::empty_state(ui, Icon::Friends, "No topics", hint);
            return;
        }
        ScrollArea::vertical()
            .id_salt(("topics", self.page))
            .auto_shrink(false)
            .show(ui, |ui| {
                for topic in topics {
                    let size = vec2(ui.available_width(), 52.0);
                    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                    let response = widgets::clickable(response, &topic.title);
                    let fill = if response.hovered() { RAISED } else { SURFACE };
                    ui.painter().rect_filled(rect, 8.0, fill);
                    let width = rect.width() - 190.0;
                    let at = rect.min + vec2(14.0, 8.0);
                    let color = if topic.pinned { theme::accent() } else { TEXT };
                    let font = theme::strong(14.5);
                    widgets::text_line(ui, at, width, &topic.title, font, color);
                    let at = rect.min + vec2(14.0, 28.0);
                    let author = format!("by {}", topic.author);
                    widgets::text_line(ui, at, width, &author, theme::body(12.5), MUTED);
                    let at = pos2(rect.right() - 160.0, rect.top() + 8.0);
                    let replies = format!("{} replies", grouped(topic.replies.into()));
                    widgets::text_line(ui, at, 150.0, &replies, theme::body(13.0), TEXT);
                    let at = pos2(rect.right() - 160.0, rect.top() + 28.0);
                    let age = format_age(topic.last_post);
                    widgets::text_line(ui, at, 150.0, &age, theme::body(12.5), MUTED);
                    if response.clicked() {
                        self.detail = Some(Detail::Thread {
                            path: topic.path.clone(),
                            page: 1,
                        });
                    }
                }
            });
    }

    // --- Screenshots, cloud and family ----------------------------------------------------------

    fn screenshots(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images) {
        header(ui, "My screenshots", |ui| {
            website(ui, state, "Manage on the website", WebPage::Screenshots);
        });
        if let Some(Detail::File { id, .. }) = self.detail.clone() {
            if widgets::icon_button(ui, Icon::Back, "Back", RAISED, 32.0).clicked() {
                self.detail = None;
            }
            file(ui, state, images, 0, id, false);
            return;
        }
        let query = Query::Screenshots { page: self.page };
        let Some(answer) = remote(ui, state, &query) else {
            return;
        };
        let Answer::Files(list) = answer.as_ref() else {
            return;
        };
        if list.files.is_empty() {
            let hint = "Screenshots appear here once they have been uploaded to Steam.";
            widgets::empty_state(ui, Icon::Library, "No uploaded screenshots", hint);
            return;
        }
        let (page, pages) = (self.page, list.pages());
        if let Some(forward) = pager(ui, page, Some(pages), page > 1, page < pages) {
            turn(&mut self.page, forward);
        }
        if let Some(id) = file_grid(ui, images, &list.files, (99, page)) {
            self.detail = Some(Detail::File { id, guide: false });
        }
    }

    fn cloud(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images) {
        header(ui, "Cloud saves", |ui| {
            website(ui, state, "Manage on the website", WebPage::Cloud);
        });
        if let Some(app_id) = self.cloud_app {
            self.cloud_files(ui, state, app_id);
            return;
        }
        let hint = "Saves that your games have stored at Steam. RustySteam can copy them to this \
                    computer. It never changes them.";
        ui.add(Label::new(theme::muted(hint)).wrap());
        let Some(answer) = remote(ui, state, &Query::CloudApps) else {
            return;
        };
        let Answer::CloudApps(apps) = answer.as_ref() else {
            return;
        };
        if apps.is_empty() {
            let hint = "None of your games has stored anything.";
            widgets::empty_state(ui, Icon::Library, "No cloud saves", hint);
            return;
        }
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for app in apps {
                let name = app.name.clone();
                let picture = format!(
                    "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{}/header.jpg",
                    app.id
                );
                let detail = format!("{} files", app.files);
                let open = row(ui, images, &picture, &name, TEXT, &detail, |ui| {
                    ui.label(format_bytes(app.size));
                });
                if open.clicked() {
                    self.cloud_app = Some(app.id);
                }
            }
        });
    }

    fn cloud_files(&mut self, ui: &mut Ui, state: &mut State, app_id: u32) {
        let query = Query::CloudFiles(app_id);
        let name = state.name_of(app_id);
        ui.horizontal(|ui| {
            if widgets::icon_button(ui, Icon::Back, "Back", RAISED, 32.0).clicked() {
                self.cloud_app = None;
            }
            ui.label(theme::title(&name, 17.0));
            let folder = super::backup_folder(&name);
            let copy = egui::Button::new("Copy to this computer").fill(theme::accent_fill());
            let hint = format!("Into a new folder: {}", folder.display());
            if ui.add(copy).on_hover_text(hint).clicked() {
                state.act(Action::CopyCloudFiles { app_id, folder });
                state.notice("Copying the cloud saves");
            }
        });
        let Some(answer) = remote(ui, state, &query) else {
            return;
        };
        let Answer::CloudFiles(files) = answer.as_ref() else {
            return;
        };
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for file in files {
                ui.horizontal(|ui| {
                    ui.add(Label::new(&file.name).truncate());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let size = format_bytes(file.size);
                        ui.label(theme::muted(format!("{size}  ·  {}", file.written)));
                    });
                });
            }
        });
    }

    fn family(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images) {
        header(ui, "Steam Family", |ui| {
            website(ui, state, "Manage the family", WebPage::Family);
        });
        let Some(answer) = remote(ui, state, &Query::Family) else {
            return;
        };
        let Answer::Family(family) = answer.as_ref() else {
            return;
        };
        let Some(family) = family else {
            let hint = "Members of a Steam Family share their games.";
            widgets::empty_state(ui, Icon::Friends, "You are not in a Steam Family", hint);
            return;
        };
        ui.label(theme::title(&family.name, 18.0));
        ui.horizontal_wrapped(|ui| {
            for member in &family.members {
                let name = person(state, member.steam_id);
                let text = format!("{name}  ·  {}", member.role);
                widgets::outlined(ui, &text, theme::accent())
                    .on_hover_text(format!("Joined {}", format_age(member.joined)));
            }
            if family.free_spots > 0 {
                ui.label(theme::muted(format!("{} free places", family.free_spots)));
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(theme::title(
                format!("Shared games ({})", family.apps.len()),
                16.0,
            ));
            widgets::search_field(ui, &mut self.family_search, "Find a game", 240.0);
        });
        let hint = "Shared games are started by the official client, which checks that nobody else \
                    is playing them.";
        ui.label(theme::muted(hint).size(12.5));
        let term = self.family_search.trim().to_lowercase();
        let apps: Vec<_> = family
            .apps
            .iter()
            .filter(|app| app.name.to_lowercase().contains(&term))
            .collect();
        ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            58.0,
            apps.len(),
            |ui, range| {
                for app in &apps[range] {
                    let owners: Vec<_> =
                        app.owners.iter().map(|owner| person(state, *owner)).collect();
                    let mut detail = format!("from {}", owners.join(", "));
                    if !app.available {
                        detail += "  ·  cannot be shared";
                    }
                    let picture = format!(
                        "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{}/header.jpg",
                        app.id
                    );
                    let color = if app.available { TEXT } else { MUTED };
                    if row(ui, images, &picture, &app.name, color, &detail, |_| {}).clicked() {
                        state.show_app(app.id);
                    }
                }
            },
        );
    }
}

// --- Pages without a state of their own ---------------------------------------------------------

fn profile(ui: &mut Ui, state: &mut State, images: &mut Images) {
    header(ui, "Profile", |ui| {
        website(ui, state, "Edit profile", WebPage::Profile);
        website(ui, state, "All badges", WebPage::Badges);
    });
    let Some(answer) = remote(ui, state, &Query::Profile) else {
        return;
    };
    let Answer::Profile(profile) = answer.as_ref() else {
        return;
    };
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        let size = vec2(ui.available_width(), 210.0);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let background = profile.background.iter();
        let background: Vec<_> = background
            .map(|url| Artwork::Url(url.clone(), 1280))
            .collect();
        images.paint(ui, rect, &background, RADIUS, Color32::from_gray(150), "");
        let shade = rect.with_min_y(rect.top() + 60.0);
        widgets::fade(ui.painter(), shade, theme::BACKGROUND);
        let face = Rect::from_min_size(rect.left_bottom() + vec2(24.0, -124.0), Vec2::splat(104.0));
        if let Some(hash) = &profile.avatar {
            let url = format!("https://avatars.steamstatic.com/{hash}_full.jpg");
            let picture = [Artwork::Url(url, 184), Artwork::Avatar(hash.clone())];
            images.paint(ui, face, &picture, 8, Color32::WHITE, "");
        } else {
            let radius = face.width() / 2.0;
            let name = &profile.name;
            widgets::initial(
                ui.painter(),
                face.center(),
                radius,
                name,
                theme::accent_fill(),
            );
        }
        if let Some(frame) = &profile.avatar_frame {
            let frame = [Artwork::Url(frame.clone(), 224)];
            images.paint_over(ui, face.expand(11.0), &frame);
        }
        let left = face.right() + 24.0;
        let width = rect.right() - left - 20.0;
        let at = pos2(left, face.top() + 8.0);
        widgets::text_line(ui, at, width, &profile.name, theme::strong(30.0), TEXT);
        let mut facts = vec![format!("Level {}", profile.level)];
        if profile.created > 0 {
            facts.push(format!("Joined {}", format_age(profile.created)));
        }
        facts.push(
            if profile.public {
                "Public profile"
            } else {
                "Private profile"
            }
            .to_owned(),
        );
        let at = pos2(left, face.top() + 54.0);
        widgets::text_line(ui, at, width, &facts.join("  ·  "), theme::body(15.0), TEXT);
        ui.add_space(10.0);
        let owned = state.owned.iter().filter(|app| app.kind.is_launchable());
        let minutes: u64 = state.playtimes.values().map(|p| u64::from(p.minutes)).sum();
        let recent: u64 = state
            .playtimes
            .values()
            .map(|played| u64::from(played.minutes_two_weeks))
            .sum();
        let unlocked: u32 = state.progress.values().map(|p| p.unlocked).sum();
        let perfect = state.progress.values();
        let perfect = perfect
            .filter(|p| p.total > 0 && p.unlocked == p.total)
            .count();
        let figures = [
            ("Games", grouped(owned.count() as u64)),
            ("Hours played", grouped(minutes / 60)),
            ("Last two weeks", format!("{} h", recent / 60)),
            ("Achievements", grouped(unlocked.into())),
            ("Perfect games", grouped(perfect as u64)),
            ("Friends", grouped(state.friends.len() as u64)),
        ];
        let height = |_: f32| 78.0;
        widgets::tile_grid(ui, figures.len(), 140.0, height, |ui, index, rect| {
            let (label, value) = &figures[index];
            ui.painter().rect_filled(rect, RADIUS, SURFACE);
            let at = rect.min + vec2(16.0, 12.0);
            widgets::text_line(
                ui,
                at,
                rect.width() - 24.0,
                value,
                theme::strong(24.0),
                TEXT,
            );
            let at = rect.min + vec2(16.0, 48.0);
            widgets::text_line(ui, at, rect.width() - 24.0, label, theme::body(13.0), MUTED);
        });
        if let Some(badge) = profile.badges.first() {
            ui.add_space(6.0);
            ui.label(theme::title("Featured badge", 16.0));
            let name = match badge.app_id {
                0 => "Steam badge".to_owned(),
                app_id => state.name_of(app_id),
            };
            ui.label(format!("{name}, level {}", badge.level));
        }
    });
}

fn notifications(ui: &mut Ui, state: &mut State, images: &mut Images) {
    header(ui, "Notifications", |ui| {
        if ui.button("Mark all as read").clicked() {
            state.act(Action::MarkNotificationsRead);
        }
        if ui.button("Refresh").clicked() {
            state.ask_again(&Query::Notifications);
        }
        website(ui, state, "On the website", WebPage::Notifications);
    });
    let Some(answer) = remote(ui, state, &Query::Notifications) else {
        return;
    };
    let Answer::Notifications(found) = answer.as_ref() else {
        return;
    };
    ui.horizontal_wrapped(|ui| {
        for (count, label) in [
            (found.friend_invites, "friend requests"),
            (found.gifts, "gifts"),
            (found.confirmations, "confirmations in the mobile app"),
        ] {
            if count > 0 {
                widgets::outlined(ui, &format!("{count} {label}"), WARNING);
            }
        }
    });
    if found.list.is_empty() {
        let hint = "New messages from Steam will appear here.";
        widgets::empty_state(ui, Icon::Friends, "No notifications", hint);
        return;
    }
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        for entry in &found.list {
            let picture = entry.app_id.map_or_else(String::new, |app_id| {
                format!(
                    "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{app_id}/header.jpg"
                )
            });
            let mut detail = entry.app_id.map_or_else(String::new, |id| state.name_of(id));
            if !entry.text.is_empty() {
                if !detail.is_empty() {
                    detail += "  ·  ";
                }
                detail += &entry.text.replace('\n', " ");
            }
            let color = if entry.read { MUTED } else { TEXT };
            let open = row(ui, images, &picture, &entry.title, color, &detail, |ui| {
                ui.label(theme::muted(format_age(entry.time)));
                if !entry.read {
                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 4.5, theme::accent());
                }
            });
            if let Some(app_id) = entry.app_id
                && open.clicked()
            {
                state.show_app(app_id);
            }
        }
    });
}

fn trades(ui: &mut Ui, state: &mut State, images: &mut Images) {
    header(ui, "Trade offers", |ui| {
        website(ui, state, "Answer on the website", WebPage::TradeOffers);
        if ui.button("Refresh").clicked() {
            state.ask_again(&Query::TradeOffers);
        }
    });
    let Some(answer) = remote(ui, state, &Query::TradeOffers) else {
        return;
    };
    let Answer::TradeOffers(offers) = answer.as_ref() else {
        return;
    };
    if offers.is_empty() {
        let hint = "Offers that wait for an answer will appear here.";
        widgets::empty_state(ui, Icon::Friends, "No open trade offers", hint);
        return;
    }
    let hint = "Accepting needs a confirmation in the Steam app, so it happens on the website.";
    ui.label(theme::muted(hint));
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        for offer in offers {
            trade(ui, state, images, offer);
        }
    });
}

fn trade(ui: &mut Ui, state: &State, images: &mut Images, offer: &TradeOffer) {
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let partner = person(state, offer.partner);
        let title = if offer.sent {
            format!("To {partner}")
        } else {
            format!("From {partner}")
        };
        ui.horizontal(|ui| {
            ui.label(theme::title(title, 16.0));
            widgets::outlined(ui, offer.state, theme::accent());
            ui.label(theme::muted(format_age(offer.created)));
        });
        if !offer.message.is_empty() {
            ui.add(Label::new(theme::muted(&offer.message)).wrap());
        }
        for (label, items) in [("You give", &offer.give), ("You receive", &offer.receive)] {
            ui.label(theme::muted(format!("{label} ({})", items.len())));
            ui.horizontal_wrapped(|ui| {
                for item in items {
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
                    ui.painter().rect_filled(rect, 6.0, RAISED);
                    let picture = [Artwork::Url(item.picture.clone(), 128)];
                    images.paint_over(ui, rect.shrink(4.0), &picture);
                    response.on_hover_text(&item.name);
                }
            });
        }
    });
}

/// Returns `false` when it is to be closed.
fn item_details(ui: &mut Ui, state: &mut State, images: &mut Images, item: &Item) -> bool {
    let mut open = true;
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(ui.available_width()), Sense::hover());
        ui.painter().rect_filled(rect, 8.0, RAISED);
        images.paint_over(
            ui,
            rect.shrink(12.0),
            &[Artwork::Url(item.picture.clone(), 256)],
        );
        let name = theme::title(&item.name, 17.0).color(color(&item.color));
        ui.add(Label::new(name).wrap());
        ui.add(Label::new(theme::muted(&item.kind)).wrap());
        ui.horizontal_wrapped(|ui| {
            for (yes, label) in [(item.tradable, "Tradable"), (item.marketable, "Marketable")] {
                if yes {
                    widgets::outlined(ui, label, GOOD);
                }
            }
        });
        if item.marketable {
            let query = Query::Quote {
                app_id: item.app_id,
                hash_name: item.market_name.clone(),
            };
            if let Remote::Ready(answer) = state.ask(&query)
                && let Answer::Quote(quote) = answer.as_ref()
                && let Some(price) = &quote.lowest_price
            {
                ui.label(theme::title(format!("From {price}"), 16.0));
                if let Some(volume) = &quote.volume {
                    ui.label(theme::muted(format!("{volume} sold within a day")));
                }
            }
            if ui.button("Show on the market").clicked() {
                state.open_web(WebPage::MarketItem {
                    app_id: item.app_id,
                    hash_name: item.market_name.clone(),
                });
            }
        }
        if !item.description.is_empty() {
            ui.add(Label::new(RichText::new(&item.description).size(13.0)).wrap());
        }
        open = !ui.button("Close").clicked();
    });
    open
}

fn file(ui: &mut Ui, state: &mut State, images: &mut Images, app_id: u32, id: u64, guide: bool) {
    let Some(answer) = remote(ui, state, &Query::File(id)) else {
        return;
    };
    let Answer::File(file) = answer.as_ref() else {
        return;
    };
    for text in [&file.title, &file.description, &file.summary] {
        theme::notice_script(text);
    }
    ui.horizontal(|ui| {
        if app_id != 0 && !guide && file.subscribers > 0 {
            subscribe_button(ui, state, app_id, id);
        }
        website(ui, state, "Comment on the website", WebPage::File(id));
    });
    ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.add(Label::new(theme::title(&file.title, 22.0)).wrap());
            let mut facts = vec![format!(
                "Updated {}",
                format_age(file.updated.max(file.created))
            )];
            for (count, label) in [
                (file.subscribers, "subscribers"),
                (file.favorites, "favorites"),
                (file.votes_up, "likes"),
                (file.views, "views"),
            ] {
                if count > 0 {
                    facts.push(format!("{} {label}", grouped(count.into())));
                }
            }
            if file.size > 0 && !guide {
                facts.push(format_bytes(file.size));
            }
            ui.add(Label::new(theme::muted(facts.join("  ·  "))).wrap());
            if !file.tags.is_empty() {
                ui.add(Label::new(theme::muted(file.tags.join(", ")).size(12.5)).wrap());
            }
            let picture = if file.picture.is_empty() {
                &file.preview
            } else {
                &file.picture
            };
            if !picture.is_empty() {
                let width = ui.available_width().min(if guide { 320.0 } else { 900.0 });
                let size = vec2(width, width * 9.0 / 16.0);
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                ui.painter().rect_filled(rect, RADIUS, SURFACE);
                images.paint_over(ui, rect, &[Artwork::Url(picture.clone(), 1280)]);
            }
            let text = if file.description.is_empty() {
                &file.summary
            } else {
                &file.description
            };
            ui.add_space(4.0);
            ui.add(Label::new(RichText::new(text).size(14.5)).wrap());
            if guide {
                guide_text(ui, state, id);
            }
        });
}

fn guide_text(ui: &mut Ui, state: &mut State, id: u64) {
    let Some(answer) = remote(ui, state, &Query::Guide(id)) else {
        return;
    };
    let Answer::Guide(sections) = answer.as_ref() else {
        return;
    };
    for (title, text) in sections {
        theme::notice_script(title);
        theme::notice_script(text);
        ui.add_space(10.0);
        ui.add(Label::new(theme::title(title, 18.0)).wrap());
        ui.add(Label::new(RichText::new(text).size(14.5)).wrap());
    }
}

fn subscribe_button(ui: &mut Ui, state: &mut State, app_id: u32, id: u64) {
    let query = Query::IsSubscribed { app_id, id };
    let Remote::Ready(answer) = state.ask(&query) else {
        return;
    };
    let Answer::IsSubscribed(subscribed) = *answer else {
        return;
    };
    let (label, fill) = if subscribed {
        ("Unsubscribe", RAISED)
    } else {
        ("Subscribe", theme::accent_fill())
    };
    let hint = "The game downloads subscribed items through the official client";
    let button = egui::Button::new(theme::title(label, 14.5)).fill(fill);
    if ui.add(button).on_hover_text(hint).clicked() {
        let on = !subscribed;
        state.act(Action::Subscribe { app_id, id, on });
    }
}

/// Returns the page to go to.
fn thread(
    ui: &mut Ui,
    state: &mut State,
    images: &mut Images,
    path: &str,
    page: u32,
) -> Option<u32> {
    let query = Query::Thread {
        path: path.to_owned(),
        page,
    };
    let answer = remote(ui, state, &query)?;
    let Answer::Thread(thread) = answer.as_ref() else {
        return None;
    };
    ui.add(Label::new(theme::title(&thread.title, 20.0)).wrap());
    let mut target = None;
    ui.horizontal(|ui| {
        website(
            ui,
            state,
            "Reply on the website",
            WebPage::Topic(path.to_owned()),
        );
        ui.label(theme::muted(format!(
            "{} replies",
            grouped(thread.replies.into())
        )));
        let pages = thread.pages;
        if let Some(forward) = pager(ui, page, Some(pages), page > 1, page < pages) {
            target = Some(if forward { page + 1 } else { page - 1 });
        }
    });
    ScrollArea::vertical()
        .id_salt((path, page))
        .auto_shrink(false)
        .show(ui, |ui| {
            for post in &thread.posts {
                theme::notice_script(&post.text);
                theme::notice_script(&post.author);
                theme::card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
                        let picture = [Artwork::Url(post.avatar.clone(), 64)];
                        images.paint(ui, rect, &picture, 6, Color32::WHITE, "");
                        ui.label(theme::title(&post.author, 14.5));
                        if post.time > 0 {
                            ui.label(theme::muted(format_age(post.time)).size(12.5));
                        }
                    });
                    ui.add(Label::new(&post.text).wrap());
                });
            }
        });
    target
}

// --- Building blocks ----------------------------------------------------------------------------

/// Shows that something is loading or has failed, or returns it.
fn remote(ui: &mut Ui, state: &mut State, query: &Query) -> Option<Rc<Answer>> {
    match state.ask(query) {
        Remote::Ready(answer) => Some(answer),
        Remote::Loading => {
            const ROWS: usize = 8;
            for _ in 0..ROWS {
                let size = vec2(ui.available_width(), 58.0);
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                widgets::skeleton(ui, rect, 8);
            }
            None
        }
        Remote::Failed(error) => {
            let headline = "This could not be loaded";
            widgets::empty_state(ui, Icon::Search, headline, &error);
            ui.vertical_centered(|ui| {
                if ui.button("Try again").clicked() {
                    state.answers.remove(query);
                }
            });
            None
        }
    }
}

fn header(ui: &mut Ui, title: &str, actions: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.add(Label::new(RichText::new(title).heading()).truncate());
        ui.with_layout(Layout::right_to_left(Align::Center), actions);
    });
    ui.add_space(4.0);
}

/// A button for something that only Steam's website offers.
fn website(ui: &mut Ui, state: &mut State, label: &str, page: WebPage) {
    let hint = if page.is_payment() {
        PAYMENT_NOTE
    } else if WebPanel::SUPPORTED {
        "Opens Steam's own page inside this window"
    } else {
        BROWSER_NOTE
    };
    if ui.button(label).on_hover_text(hint).clicked() {
        state.open_web(page);
    }
}

fn turn(page: &mut u32, forward: bool) {
    *page = if forward {
        *page + 1
    } else {
        page.saturating_sub(1).max(1)
    };
}

/// Returns `Some(true)` for the next and `Some(false)` for the previous page.
fn pager(ui: &mut Ui, page: u32, pages: Option<u32>, back: bool, more: bool) -> Option<bool> {
    let mut turned = None;
    if !back && !more {
        return None;
    }
    ui.horizontal(|ui| {
        ui.add_enabled_ui(back, |ui| {
            let button = widgets::icon_button(ui, Icon::Back, "", RAISED, 28.0);
            if button.on_hover_text("Previous page").clicked() {
                turned = Some(false);
            }
        });
        ui.label(match pages {
            Some(pages) => format!("Page {page} of {pages}"),
            None => format!("Page {page}"),
        });
        ui.add_enabled_ui(more, |ui| {
            let button = widgets::icon_button(ui, Icon::Next, "", RAISED, 28.0);
            if button.on_hover_text("Next page").clicked() {
                turned = Some(true);
            }
        });
    });
    turned
}

fn menu_item(ui: &mut Ui, label: &str, selected: bool, count: usize) -> bool {
    let size = vec2(ui.available_width(), 36.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = widgets::clickable(response, label);
    let fill = if selected {
        RAISED
    } else {
        SURFACE.gamma_multiply(widgets::glow(ui, &response))
    };
    ui.painter().rect_filled(rect, 8.0, fill);
    let color = if selected { TEXT } else { MUTED };
    let at = pos2(rect.left() + 14.0, rect.center().y - 10.0);
    widgets::text_line(
        ui,
        at,
        rect.width() - 50.0,
        label,
        theme::strong(14.5),
        color,
    );
    if count > 0 {
        let at = pos2(rect.right() - 34.0, rect.center().y - 10.0);
        let count = count.min(99).to_string();
        widgets::badge(ui.painter(), at, &count, theme::accent_fill());
    }
    response.clicked()
}

struct Tile<'a> {
    id: u64,
    picture: &'a str,
    title: &'a str,
    detail: &'a str,
    color: Color32,
    /// Shows the whole picture instead of filling the tile with it.
    contain: bool,
}

impl Tile<'_> {
    fn show(&self, ui: &mut Ui, images: &mut Images, rect: Rect) -> bool {
        const TEXT_HEIGHT: f32 = 42.0;
        let response = widgets::tile(ui, ui.scope_id().with(self.id), rect, self.title);
        ui.painter().rect_filled(rect, RADIUS, SURFACE);
        let area = rect.with_max_y(rect.bottom() - TEXT_HEIGHT);
        let picture = [Artwork::Url(self.picture.to_owned(), 320)];
        if self.contain {
            images.paint_over(ui, area.shrink(8.0), &picture);
        } else {
            let corners = widgets::top_corners();
            let zoom = widgets::glow(ui, &response) * 0.07;
            images.paint_zoomed(ui, area, &picture, corners, Color32::WHITE, "", zoom);
        }
        widgets::highlight(ui, &response, rect);
        let width = rect.width() - 16.0;
        let at = pos2(rect.left() + 8.0, area.bottom() + 3.0);
        widgets::text_line(ui, at, width, self.title, theme::strong(13.0), self.color);
        let at = pos2(rect.left() + 8.0, area.bottom() + 21.0);
        widgets::text_line(ui, at, width, self.detail, theme::body(12.0), MUTED);
        response.on_hover_text(self.title).clicked()
    }
}

/// Returns the file that was clicked.
fn file_grid(
    ui: &mut Ui,
    images: &mut Images,
    files: &[PublishedFile],
    salt: (u8, u32),
) -> Option<u64> {
    let mut opened = None;
    ScrollArea::vertical()
        .id_salt(salt)
        .auto_shrink(false)
        .show(ui, |ui| {
            let height = |width: f32| width * 9.0 / 16.0 + 42.0;
            widgets::tile_grid(ui, files.len(), 200.0, height, |ui, index, rect| {
                let file = &files[index];
                let detail = match (file.subscribers, file.votes_up) {
                    (0, 0) => format_age(file.created),
                    (0, likes) => format!("{} likes", grouped(likes.into())),
                    (subscribers, _) => format!("{} subscribers", grouped(subscribers.into())),
                };
                let tile = Tile {
                    id: file.id,
                    picture: &file.preview,
                    title: &file.title,
                    detail: &detail,
                    color: TEXT,
                    contain: false,
                };
                if tile.show(ui, images, rect) {
                    opened = Some(file.id);
                }
            });
        });
    opened
}

/// A line with a picture, two texts and something at the end.
fn row(
    ui: &mut Ui,
    images: &mut Images,
    picture: &str,
    title: &str,
    title_color: Color32,
    detail: &str,
    end: impl FnOnce(&mut Ui),
) -> egui::Response {
    let size = vec2(ui.available_width(), 58.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = widgets::clickable(response, title);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let fill = SURFACE.lerp_to_gamma(RAISED, widgets::glow(ui, &response));
    ui.painter().rect_filled(rect, 8.0, fill);
    let mut left = rect.left() + 14.0;
    if !picture.is_empty() {
        let area = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(90.0, 42.0));
        images.paint_over(ui, area, &[Artwork::Url(picture.to_owned(), 184)]);
        left = area.right() + 14.0;
    }
    const END: f32 = 210.0;
    let width = rect.right() - left - END;
    let at = pos2(left, rect.top() + 10.0);
    widgets::text_line(ui, at, width, title, theme::strong(14.5), title_color);
    let at = pos2(left, rect.top() + 31.0);
    widgets::text_line(ui, at, width, detail, theme::body(12.5), MUTED);
    let area = rect.with_min_x(rect.right() - END).shrink2(vec2(14.0, 4.0));
    let layout = Layout::right_to_left(Align::Center);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area).layout(layout));
    end(&mut child);
    response
}

/// Steam ID of the signed-in account, once its profile has been loaded.
pub fn own_id(state: &State) -> Option<u64> {
    match state.answers.get(&Query::Profile)? {
        Remote::Ready(answer) => match answer.as_ref() {
            Answer::Profile(profile) => Some(profile.steam_id),
            _ => None,
        },
        _ => None,
    }
}

/// Name of a friend, or what is known about somebody else.
pub fn person(state: &State, steam_id: u64) -> String {
    let friend = state
        .friends
        .iter()
        .find(|friend| friend.steam_id == steam_id);
    if let Some(friend) = friend {
        return friend.display_name();
    }
    if own_id(state) == Some(steam_id) {
        return "You".to_owned();
    }
    format!("Member {}", steam_id % 10_000)
}

/// `1,234,567`.
pub fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// Colours of items, lightened where they would be hard to read.
fn color(hex: &str) -> Color32 {
    let Some(value) = (hex.len() == 6)
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
    else {
        return TEXT;
    };
    let [_, red, green, blue] = value.to_be_bytes();
    let color = Color32::from_rgb(red, green, blue);
    if u32::from(red) + u32::from(green) + u32::from(blue) < 330 {
        color.lerp_to_gamma(Color32::WHITE, 0.45)
    } else {
        color
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_colours_are_readable() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(color("b0c3d9"), Color32::from_rgb(0xb0, 0xc3, 0xd9));
        assert_eq!(color("nonsense"), TEXT);
        assert_ne!(color("000000"), Color32::BLACK);
    }

    #[test]
    fn sections_are_found_by_name() {
        let mut state = State::new(Default::default(), Default::default());
        let mut view = CommunityView::default();
        for (name, section) in [
            ("points", Section::Points),
            ("hubs", Section::Hub),
            ("cloud", Section::Cloud),
            ("family", Section::Family),
            ("offers", Section::Trades),
        ] {
            assert!(view.go(&mut state, name, None), "{name}");
            assert!(view.section == section);
        }
        assert!(view.go(&mut state, "guides", Some(620)));
        assert_eq!(state.hub, Some((620, HubSection::Guides)));
        assert!(!view.go(&mut state, "nothing", None));
    }

    #[test]
    fn pages_do_not_go_below_one() {
        let mut page = 1;
        turn(&mut page, false);
        assert_eq!(page, 1);
        turn(&mut page, true);
        assert_eq!(page, 2);
    }
}
