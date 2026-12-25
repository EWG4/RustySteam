//! Everything about one game: play, install, update, verify or buy it.

use super::community::HubSection;
use super::{format_age, format_bytes, format_playtime};
use crate::images::{Images, app_artwork};
use crate::state::{Dialog, Remote, State, Tab};
use crate::theme::{self, BAD, PLAY, RADIUS, RAISED, TEXT};
use crate::widgets::{self, Icon};
use eframe::egui::{self, Color32, Rect, ScrollArea, Sense, Ui, pos2, vec2};
use rustysteam_app::backend::{Action, Command, WebPage};
use rustysteam_app::settings::FIRST_OWN_ID;
use rustysteam_library::account::Achievement;
use rustysteam_library::{Compatibility, desktop};
use rustysteam_store::{AppPage, Artwork, ArtworkKind, Score, StoreItem};

const FACTS_WIDTH: f32 = 262.0;
const BUTTON: f32 = 46.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
enum Part {
    #[default]
    Overview,
    Achievements,
    Reviews,
    Related,
    Notes,
}

#[derive(Default)]
pub struct AppPageView {
    app_id: u32,
    part: Part,
    /// Index of the screenshot shown in large.
    screenshot: usize,
}

impl AppPageView {
    pub fn show(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images, app_id: u32) {
        if self.app_id != app_id {
            *self = Self {
                app_id,
                ..Self::default()
            };
        }
        // Taken out so that the page can be displayed while the state is changed.
        let remote = state.store_pages.remove(&app_id);
        let page = match &remote {
            Some(Remote::Ready(page)) => Some(page.as_ref()),
            _ => None,
        };
        if let Some(page) = page {
            state.load_extras(app_id, &page.dlc);
        }
        if widgets::icon_button(ui, Icon::Back, "Back", RAISED, 34.0)
            .on_hover_text("Alt+Left")
            .clicked()
        {
            state.go_back = true;
        }
        ScrollArea::vertical()
            .id_salt(app_id)
            .auto_shrink(false)
            .show(ui, |ui| {
                banner(ui, state, images, app_id, page);
                actions(ui, state, app_id, page);
                ui.add_space(6.0);
                self.parts(ui, state, app_id, page);
                ui.add_space(6.0);
                let shown = widgets::entrance(ui, egui::Id::unique("part"), (app_id, self.part));
                ui.multiply_opacity(shown);
                if ui.available_width() > 700.0 {
                    ui.horizontal_top(|ui| {
                        let width = ui.available_width() - FACTS_WIDTH - 24.0;
                        ui.vertical(|ui| {
                            ui.set_width(width);
                            self.part(ui, state, images, app_id, &remote);
                        });
                        ui.add_space(8.0);
                        ui.vertical(|ui| facts(ui, state, app_id, page));
                    });
                } else {
                    self.part(ui, state, images, app_id, &remote);
                    facts(ui, state, app_id, page);
                }
            });
        if let Some(remote) = remote {
            state.store_pages.insert(app_id, remote);
        }
    }

    /// The choice between the parts of the page, as far as there is something in them.
    fn parts(&mut self, ui: &mut Ui, state: &State, app_id: u32, page: Option<&AppPage>) {
        ui.horizontal_wrapped(|ui| {
            let achievements = state.progress.get(&app_id);
            let related = state.extras.get(&app_id).and_then(Option::as_ref);
            let related = related.map_or(0, |extras| extras.dlc.len() + extras.similar.len());
            for (part, label, shown) in [
                (Part::Overview, "Overview", true),
                (Part::Achievements, "Achievements", achievements.is_some()),
                (Part::Reviews, "Reviews", page.is_some()),
                (Part::Related, "DLC and similar", related > 0),
                (Part::Notes, "My notes", true),
            ] {
                if shown && widgets::chip(ui, self.part == part, label, "") {
                    self.part = part;
                }
            }
        });
    }

    fn part(
        &mut self,
        ui: &mut Ui,
        state: &mut State,
        images: &mut Images,
        app_id: u32,
        remote: &Option<Remote<Box<AppPage>>>,
    ) {
        match self.part {
            Part::Overview if app_id >= FIRST_OWN_ID => {
                let hint = "You have added this program yourself. It runs without Steam.";
                ui.label(theme::muted(hint));
            }
            Part::Overview => self.overview(ui, state, images, app_id, remote),
            Part::Achievements => all_achievements(ui, state, images, app_id),
            Part::Reviews => reviews(ui, state, images, app_id),
            Part::Related => related(ui, state, images, app_id),
            Part::Notes => notes(ui, state, app_id),
        }
    }

    fn overview(
        &mut self,
        ui: &mut Ui,
        state: &mut State,
        images: &mut Images,
        app_id: u32,
        remote: &Option<Remote<Box<AppPage>>>,
    ) {
        if achievements(ui, state, images, app_id) {
            self.part = Part::Achievements;
        }
        match remote {
            Some(Remote::Ready(page)) => {
                if !page.description.is_empty() {
                    let text = egui::RichText::new(&page.description).size(15.5);
                    ui.add(egui::Label::new(text).wrap());
                    ui.add_space(8.0);
                }
                self.screenshots(ui, images, page);
                requirements(ui, page);
            }
            Some(Remote::Loading) => {
                let width = ui.available_width();
                for (width, height) in [(width, 18.0), (width * 0.7, 18.0), (width, width * 0.5)] {
                    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
                    widgets::skeleton(ui, rect, 6);
                }
            }
            _ => {
                ui.label(theme::muted("The store has no information about this app."));
            }
        }
        let news = state.news.iter().filter(|item| item.app_id == app_id);
        let news: Vec<_> = news.take(3).cloned().collect();
        if !news.is_empty() {
            ui.add_space(8.0);
            ui.label(theme::title("News", 17.0));
            super::news_cards(ui, state, images, &news);
        }
    }

    fn screenshots(&mut self, ui: &mut Ui, images: &mut Images, page: &AppPage) {
        let Some(current) = page.screenshots.get(self.screenshot) else {
            return;
        };
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(width, width * 9.0 / 16.0), Sense::hover());
        // The thumbnail is usually there already and bridges the time until the rest is.
        images.paint_preview(
            ui,
            rect,
            &Artwork::Url(current.full.clone(), 1280),
            &Artwork::Url(current.thumbnail.clone(), 300),
            RADIUS,
        );
        ui.add_space(4.0);
        ScrollArea::horizontal().id_salt("shots").show(ui, |ui| {
            ui.horizontal(|ui| {
                for (index, shot) in page.screenshots.iter().enumerate() {
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(144.0, 81.0), Sense::click());
                    let label = format!("Screenshot {}", index + 1);
                    let response = widgets::clickable(response, &label);
                    let selected = self.screenshot == index;
                    let tint = if selected || response.hovered() {
                        Color32::WHITE
                    } else {
                        Color32::from_gray(150)
                    };
                    let artwork = [Artwork::Url(shot.thumbnail.clone(), 300)];
                    images.paint(ui, rect, &artwork, 6, tint, "");
                    if response.clicked() {
                        self.screenshot = index;
                    }
                }
            });
            ui.add_space(10.0);
        });
    }
}

fn banner(ui: &mut Ui, state: &State, images: &mut Images, app_id: u32, page: Option<&AppPage>) {
    let name = page.map_or_else(|| state.name_of(app_id), |page| page.name.clone());
    let owned = state.owned_app(app_id).and_then(|app| app.hero.as_deref());
    let listed = state.listings.get(&app_id);
    let hero = owned.or_else(|| listed.and_then(|listing| listing.hero.as_deref()));
    let mut artwork = vec![app_artwork(app_id, ArtworkKind::Hero, hero)];
    if let Some(page) = page {
        artwork.push(Artwork::Url(page.header.clone(), 460));
    }
    artwork.push(app_artwork(app_id, ArtworkKind::Header, None));
    let height = (ui.available_width() * 0.3).clamp(230.0, 310.0);
    let size = vec2(ui.available_width(), height);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    if app_id >= FIRST_OWN_ID {
        widgets::emblem(ui, rect, RADIUS, &name);
    } else {
        images.paint(ui, rect, &artwork, RADIUS, Color32::WHITE, "");
    }
    let shade = rect.with_min_y(rect.top() + height * 0.35);
    widgets::fade(ui.painter(), shade, theme::BACKGROUND);
    let logo = state.owned_app(app_id).and_then(|app| app.logo.as_deref());
    let area = Rect::from_min_max(
        pos2(rect.left() + 24.0, rect.bottom() - height * 0.6),
        pos2(
            rect.left() + (rect.width() * 0.5).min(400.0),
            rect.bottom() - 20.0,
        ),
    );
    let logo = [app_artwork(app_id, ArtworkKind::Logo, logo)];
    let has_logo =
        app_id < FIRST_OWN_ID && images.paint_aligned(ui, area, &logo, egui::Align2::LEFT_BOTTOM);
    if !has_logo {
        let at = pos2(rect.left() + 20.0, rect.bottom() - 54.0);
        let width = rect.width() - 40.0;
        widgets::text_line(ui, at, width, &name, theme::strong(32.0), TEXT);
    }
}

fn actions(ui: &mut Ui, state: &mut State, app_id: u32, page: Option<&AppPage>) {
    let installed = state.installed(app_id);
    let owned = state.owned_app(app_id).is_some();
    ui.horizontal(|ui| {
        ui.add_space(20.0);
        if state.running.contains(&app_id) {
            let hint = "Ends the game at once. Progress that was not saved is lost.";
            let stop =
                widgets::icon_button(ui, Icon::Stop, "Stop", BAD.gamma_multiply(0.75), BUTTON);
            if stop.on_hover_text(hint).clicked() {
                state.send(Command::StopGame(app_id));
            }
        } else if let Some(item) = state.active_download(app_id) {
            let text = format!("{:.0} %", item.progress.fraction() * 100.0);
            let button =
                widgets::icon_button(ui, Icon::Download, &text, theme::accent_fill(), BUTTON);
            if button.on_hover_text("Show the download").clicked() {
                state.go_to = Some(Tab::Downloads);
            }
        } else if installed.is_some() {
            if widgets::icon_button(ui, Icon::Play, "Play", PLAY, BUTTON).clicked() {
                state.play(app_id);
            }
            if state.has_update(app_id) {
                let update = widgets::icon_button(
                    ui,
                    Icon::Download,
                    "Update",
                    theme::accent_fill(),
                    BUTTON,
                );
                if update.clicked() {
                    state.download(app_id, None);
                }
            }
        } else if state.is_incomplete(app_id) {
            let hint = "Continues where the installation stopped";
            let button =
                widgets::icon_button(ui, Icon::Download, "Continue", theme::accent_fill(), BUTTON);
            if button.on_hover_text(hint).clicked() {
                state.download(app_id, None);
            }
        } else if owned {
            let hint = "Downloads into a RustySteam library. The Steam client is not needed.";
            let button =
                widgets::icon_button(ui, Icon::Download, "Install", theme::accent_fill(), BUTTON);
            if button.on_hover_text(hint).clicked() {
                state.ask_where_to_install(app_id);
            }
        } else {
            buy(ui, state, app_id, page);
        }
        if app_id >= FIRST_OWN_ID {
            widgets::outlined(ui, "Your own program", theme::GOOD);
        } else if owned || installed.is_some() || state.is_incomplete(app_id) {
            badge(ui, state, app_id);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            more(ui, state, app_id);
            let favorite = state.settings.favorites.contains(&app_id);
            if widgets::star(ui, favorite) {
                state.toggle_favorite(app_id);
            }
        });
    });
}

fn buy(ui: &mut Ui, state: &mut State, app_id: u32, page: Option<&AppPage>) {
    if let Some(page) = page.filter(|page| page.is_free && !page.coming_soon)
        && state.is_signed_in()
    {
        let hint = "Adds this free game to your account, so that you can install it";
        let button = widgets::icon_button(
            ui,
            Icon::Download,
            "Add to library",
            theme::accent_fill(),
            BUTTON,
        );
        if button.on_hover_text(hint).clicked() {
            state.act(Action::AddFreeApp(page.id));
        }
        ui.label(theme::title("Free", 18.0));
        return;
    }
    let label = match page {
        Some(page) if page.is_free => "Get it on Steam",
        Some(page) if page.coming_soon => "View on Steam",
        _ => "Buy on Steam",
    };
    let button = widgets::icon_button(ui, Icon::Store, label, theme::accent_fill(), BUTTON);
    if button.on_hover_text(super::PAYMENT_NOTE).clicked() {
        state.open_web(WebPage::App(app_id));
    }
    let Some(page) = page else { return };
    if let Some(wished) = state.is_wished(app_id) {
        let label = if wished {
            "On your wishlist"
        } else {
            "Add to wishlist"
        };
        let button = egui::Button::new(label).selected(wished);
        if ui.add(button.min_size(vec2(0.0, BUTTON - 6.0))).clicked() {
            let item = StoreItem {
                id: app_id,
                name: page.name.clone(),
                image: page.header.clone(),
                price: page.price.clone(),
            };
            state.wish(item, !wished);
        }
    }
    let (rect, _) = ui.allocate_exact_size(vec2(190.0, BUTTON), Sense::hover());
    let at = pos2(rect.left() + 6.0, rect.center().y - 11.0);
    match &page.price {
        Some(price) => widgets::price(ui, at, price, 18.0),
        None if page.is_free => {
            widgets::text_line(ui, at, 180.0, "Free", theme::strong(18.0), TEXT);
        }
        None => {}
    }
}

/// Says whether the game runs without the official client.
fn badge(ui: &mut Ui, state: &State, app_id: u32) {
    let (text, color, hint) = match state.needs(app_id) {
        Some(Compatibility::Direct) => (
            "Direct launch".to_owned(),
            theme::GOOD,
            "Nothing was found that needs the Steam client.".to_owned(),
        ),
        Some(Compatibility::Steam(file)) => (
            "Requires Steam".to_owned(),
            theme::WARNING,
            format!(
                "The game contains {}. It runs while the official Steam client is open.",
                file.display()
            ),
        ),
        Some(Compatibility::AntiCheat(service)) => (
            format!("Requires Steam · {service}"),
            theme::WARNING,
            "Games with an anti-cheat service must be started by the official client.".to_owned(),
        ),
        None => (
            "Checked after installing".to_owned(),
            theme::MUTED,
            "Whether the game runs without Steam can be seen from its files.".to_owned(),
        ),
    };
    widgets::outlined(ui, &text, color).on_hover_text(hint);
}

fn more(ui: &mut Ui, state: &mut State, app_id: u32) {
    let button = egui::Button::new("More").min_size(vec2(72.0, 40.0));
    egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
        menu(ui, state, app_id);
    });
}

/// An entry of a menu. The menu closes when it is chosen.
fn entry(ui: &mut Ui, enabled: bool, label: &str, hint: &str) -> bool {
    let response = ui.add_enabled(enabled, egui::Button::new(label));
    let response = if hint.is_empty() {
        response
    } else {
        response.on_hover_text(hint)
    };
    if response.clicked() {
        ui.close();
    }
    response.clicked()
}

/// What a right click on a game offers.
pub fn quick_menu(ui: &mut Ui, state: &mut State, app_id: u32) {
    ui.set_min_width(200.0);
    if state.running.contains(&app_id) {
        if entry(ui, true, "Stop", "Progress that was not saved is lost") {
            state.send(Command::StopGame(app_id));
        }
    } else if state.installed(app_id).is_some() {
        if entry(ui, true, "Play", "") {
            state.play(app_id);
        }
    } else if state.owned_app(app_id).is_some()
        && state.active_download(app_id).is_none()
        && entry(ui, true, "Install…", "")
    {
        state.ask_where_to_install(app_id);
    }
    if state.open_app != Some(app_id) && entry(ui, true, "Show page", "") {
        state.show_app(app_id);
    }
    let favorite = state.settings.favorites.contains(&app_id);
    let label = if favorite {
        "Remove from favorites"
    } else {
        "Add to favorites"
    };
    if entry(ui, true, label, "") {
        state.toggle_favorite(app_id);
    }
    ui.separator();
    menu(ui, state, app_id);
}

fn menu(ui: &mut Ui, state: &mut State, app_id: u32) {
    ui.set_min_width(200.0);
    installed_entries(ui, state, app_id);
    if state.owned_app(app_id).is_some() || app_id >= FIRST_OWN_ID {
        ui.menu_button("Collections", |ui| collections(ui, state, app_id));
        let hidden = state.settings.hidden.contains(&app_id);
        let label = if hidden {
            "Show in library"
        } else {
            "Hide in library"
        };
        if entry(
            ui,
            true,
            label,
            "Hidden games are under the filter “Hidden”",
        ) {
            state.toggle_hidden(app_id);
        }
    }
    let busy = state.active_download(app_id).is_some() || state.running.contains(&app_id);
    if state.storage.games.contains_key(&app_id) && entry(ui, !busy, "Uninstall…", "") {
        state.send(Command::PlanRemoval(app_id));
    }
    if let Some(own) = state.settings.own_game(app_id).cloned() {
        if entry(ui, !busy, "Edit…", "") {
            state.dialog = Some(Dialog::OwnGame(own));
        }
        let hint = "Only takes it off the list. No files are deleted.";
        if entry(ui, !busy, "Remove from library", hint) {
            state.forget_own_game(app_id);
        }
        return;
    }
    ui.separator();
    for (label, section) in [
        ("Workshop", HubSection::Workshop),
        ("Guides", HubSection::Guides),
        ("Discussions", HubSection::Discussions),
        ("Screenshots", HubSection::Screenshots),
    ] {
        if entry(ui, true, label, "") {
            state.show_hub(app_id, section);
        }
    }
    if entry(ui, true, "Store page", super::BROWSER_NOTE) {
        state.open_web(WebPage::App(app_id));
    }
}

/// What can be done with the files of a game.
fn installed_entries(ui: &mut Ui, state: &mut State, app_id: u32) {
    let busy = state.active_download(app_id).is_some() || state.running.contains(&app_id);
    let own = state
        .settings
        .own_game(app_id)
        .map(|own| own.program.clone());
    if let Some(installed) = state.installed(app_id) {
        let hint = "Checks every file and downloads damaged parts again";
        if installed.managed && entry(ui, !busy, "Verify files", hint) {
            state.download(app_id, None);
        }
        if entry(ui, true, "Open install folder", "") {
            state.send(Command::OpenFolder(installed.path.clone()));
        }
        let hint = "Starts the game through RustySteam";
        if desktop::SUPPORTED && entry(ui, true, "Create desktop shortcut", hint) {
            let icon = own.clone().or_else(|| {
                let option = state.launch_option(app_id)?;
                let program = installed.path.join(option.executable);
                program.is_file().then_some(program)
            });
            let name = state.name_of(app_id);
            state.send(Command::CreateShortcut { app_id, name, icon });
        }
        if own.is_some() {
            return;
        }
        let hint = "Installers of Visual C++, DirectX and the like";
        if installed.managed && entry(ui, true, "Components…", hint) {
            state.dialog = Some(Dialog::Components { app_id });
            let folder = installed.path.clone();
            state.send(Command::FindInstallers { app_id, folder });
        }
        if entry(ui, true, "Launch options…", "") {
            state.edit_launch_options(app_id);
        }
        let hint = "Hands over to the official client, if it is installed";
        if entry(ui, true, "Start through Steam", hint) {
            state.send(Command::PlayInSteam(app_id));
        }
    }
    if state.owned_app(app_id).is_some() && entry(ui, !busy, "Version and DLC…", "") {
        let settings = &state.settings;
        let without_dlc = settings.without_dlc.get(&app_id).cloned();
        state.dialog = Some(Dialog::Versions {
            app_id,
            branch: settings.branches.get(&app_id).cloned(),
            without_dlc: without_dlc.unwrap_or_default(),
        });
    }
}

fn collections(ui: &mut Ui, state: &mut State, app_id: u32) {
    ui.set_min_width(180.0);
    for collection in &mut state.settings.collections {
        let mut inside = collection.apps.contains(&app_id);
        if ui.checkbox(&mut inside, &collection.name).changed() {
            if inside {
                collection.apps.insert(app_id);
            } else {
                collection.apps.remove(&app_id);
            }
            state.settings_changed = true;
            state.library_revision += 1;
        }
    }
    if ui.button("New collection…").clicked() {
        let name = String::new();
        state.dialog = Some(Dialog::NewCollection { app_id, name });
        ui.close();
    }
}

fn achievement_progress(ui: &mut Ui, state: &State, app_id: u32) {
    let Some(progress) = state.progress.get(&app_id) else {
        return;
    };
    ui.horizontal(|ui| {
        ui.label(theme::title("Achievements", 16.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(format!("{} of {}", progress.unlocked, progress.total));
        });
    });
    let fraction = progress.unlocked as f32 / progress.total.max(1) as f32;
    let color = if progress.unlocked == progress.total {
        theme::WARNING
    } else {
        theme::accent()
    };
    widgets::progress(ui, fraction, color, 8.0);
}

/// The latest ones, small. Returns whether all of them are to be shown.
fn achievements(ui: &mut Ui, state: &State, images: &mut Images, app_id: u32) -> bool {
    if !state.progress.contains_key(&app_id) {
        return false;
    }
    let mut show_all = false;
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        achievement_progress(ui, state, app_id);
        let known = state.achievements.get(&app_id).map(Vec::as_slice);
        ui.horizontal(|ui| {
            let count = ((ui.available_width() - 70.0) / 56.0).max(1.0) as usize;
            for entry in known.unwrap_or_default().iter().take(count) {
                let (rect, response) = ui.allocate_exact_size(vec2(46.0, 46.0), Sense::hover());
                let artwork = [Artwork::Url(entry.icon.clone(), 64)];
                images.paint(ui, rect, &artwork, 7, Color32::WHITE, "");
                response.on_hover_ui(|ui| {
                    ui.label(theme::title(&entry.name, 14.5));
                    ui.label(explain(entry));
                });
            }
            if known.is_some() {
                show_all = ui.button("All").clicked();
            }
        });
    });
    ui.add_space(8.0);
    show_all
}

fn explain(entry: &Achievement) -> &str {
    if entry.hidden && entry.unlocked.is_none() {
        "Hidden until you unlock it"
    } else {
        &entry.description
    }
}

fn all_achievements(ui: &mut Ui, state: &State, images: &mut Images, app_id: u32) {
    achievement_progress(ui, state, app_id);
    ui.add_space(4.0);
    let Some(list) = state.achievements.get(&app_id) else {
        widgets::skeleton_grid(ui, 260.0, |_| 72.0);
        return;
    };
    let height = |_: f32| 72.0;
    widgets::tile_grid(ui, list.len(), 260.0, height, |ui, index, rect| {
        let entry = &list[index];
        ui.painter().rect_filled(rect, RADIUS, theme::SURFACE);
        let icon = Rect::from_min_size(rect.min + vec2(12.0, 12.0), vec2(48.0, 48.0));
        let artwork = [Artwork::Url(entry.icon.clone(), 64)];
        let tint = match entry.unlocked {
            Some(_) => Color32::WHITE,
            None => Color32::from_gray(150),
        };
        images.paint(ui, icon, &artwork, 7, tint, "");
        let left = icon.right() + 12.0;
        let width = rect.right() - left - 10.0;
        let color = if entry.unlocked.is_some() {
            TEXT
        } else {
            theme::MUTED
        };
        let at = pos2(left, rect.top() + 9.0);
        widgets::text_line(ui, at, width, &entry.name, theme::strong(14.0), color);
        let at = pos2(left, rect.top() + 28.0);
        let font = theme::body(12.5);
        widgets::text_line(ui, at, width, explain(entry), font.clone(), theme::MUTED);
        let share = format!("{} % of players", entry.players_percent);
        let (text, color) = match entry.unlocked {
            Some(time) => (format!("{}  ·  {share}", format_age(time)), theme::GOOD),
            None => (share, theme::MUTED),
        };
        let at = pos2(left, rect.top() + 46.0);
        widgets::text_line(ui, at, width, &text, font, color);
        let id = ui.scope_id().with(index);
        ui.interact(rect, id, Sense::hover())
            .on_hover_text(explain(entry));
    });
}

fn reviews(ui: &mut Ui, state: &State, images: &mut Images, app_id: u32) {
    let Some(Some(extras)) = state.extras.get(&app_id) else {
        for _ in 0..4 {
            let size = vec2(ui.available_width(), 110.0);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            widgets::skeleton(ui, rect, RADIUS);
        }
        return;
    };
    let Some(score) = &extras.score else {
        let hint = "Nobody has reviewed this in English.";
        widgets::empty_state(ui, Icon::Search, "No reviews", hint);
        return;
    };
    ui.horizontal(|ui| {
        ui.label(theme::title(&score.label, 20.0).color(score_color(score)));
        ui.label(theme::muted(format!(
            "{} % of {} reviews are positive",
            score.positive_percent,
            super::community::grouped(score.total.into())
        )));
    });
    widgets::progress(
        ui,
        f32::from(score.positive_percent) / 100.0,
        score_color(score),
        8.0,
    );
    ui.add_space(6.0);
    for review in &extras.reviews {
        theme::notice_script(&review.text);
        theme::notice_script(&review.author);
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
                let avatar = [Artwork::Avatar(review.avatar.clone())];
                images.paint(ui, rect, &avatar, 6, Color32::WHITE, "");
                ui.label(theme::title(&review.author, 14.5));
                let (label, color) = if review.positive {
                    ("Recommended", theme::GOOD)
                } else {
                    ("Not recommended", BAD)
                };
                widgets::outlined(ui, label, color);
                let mut facts = vec![format!("{} played", format_playtime(review.minutes.into()))];
                facts.push(format_age(review.time));
                if review.helpful > 0 {
                    let helpful = super::community::grouped(review.helpful.into());
                    facts.push(format!("helpful to {helpful}"));
                }
                ui.label(theme::muted(facts.join("  ·  ")).size(12.5));
            });
            const LENGTH: usize = 700;
            let mut text: String = review.text.chars().take(LENGTH).collect();
            if review.text.chars().count() > LENGTH {
                text.push('…');
            }
            ui.add(egui::Label::new(text).wrap());
        });
    }
}

fn score_color(score: &Score) -> Color32 {
    match score.positive_percent {
        70.. => theme::GOOD,
        40.. => theme::WARNING,
        _ => BAD,
    }
}

fn related(ui: &mut Ui, state: &mut State, images: &mut Images, app_id: u32) {
    // Taken out so that tiles can change the state.
    let extras = state.extras.remove(&app_id);
    if let Some(Some(extras)) = &extras {
        for (title, items) in [("DLC", &extras.dlc), ("Similar games", &extras.similar)] {
            if !items.is_empty() {
                super::store::tiles(ui, state, images, title, items, usize::MAX);
            }
        }
    }
    if let Some(extras) = extras {
        state.extras.insert(app_id, extras);
    }
}

fn notes(ui: &mut Ui, state: &mut State, app_id: u32) {
    ui.label(theme::muted(
        "Only on this computer. They are saved while you type.",
    ));
    let mut text = state
        .settings
        .notes
        .get(&app_id)
        .cloned()
        .unwrap_or_default();
    let input = egui::TextEdit::multiline(&mut text)
        .hint_text("Where was I? What did I want to try next?")
        .margin(egui::Margin::same(12))
        .desired_rows(12)
        .char_limit(20_000)
        .desired_width(f32::INFINITY);
    if ui.add(input).changed() {
        if text.trim().is_empty() {
            state.settings.notes.remove(&app_id);
        } else {
            state.settings.notes.insert(app_id, text);
        }
        state.settings_changed = true;
    }
}

fn requirements(ui: &mut Ui, page: &AppPage) {
    let needs = &page.requirements;
    if needs.minimum.is_empty() && needs.recommended.is_empty() {
        return;
    }
    ui.add_space(8.0);
    egui::CollapsingHeader::new(theme::title("System requirements", 16.0)).show(ui, |ui| {
        for (title, lines) in [
            ("Minimum", &needs.minimum),
            ("Recommended", &needs.recommended),
        ] {
            if lines.is_empty() {
                continue;
            }
            ui.label(theme::title(title, 14.5));
            for line in lines {
                ui.add(egui::Label::new(theme::muted(line)).wrap());
            }
            ui.add_space(4.0);
        }
    });
}

fn facts(ui: &mut Ui, state: &mut State, app_id: u32, page: Option<&AppPage>) {
    theme::card().show(ui, |ui| {
        ui.set_width(FACTS_WIDTH - 32.0);
        let fact = |ui: &mut Ui, label: &str, value: &str| {
            if !value.is_empty() {
                ui.label(theme::muted(label).small());
                ui.add(egui::Label::new(value).wrap());
                ui.add_space(3.0);
            }
        };
        let local = state.storage.games.get(&app_id).map(|local| &local.game);
        let steam = state.library.app(app_id).map(|app| &app.manifest);
        let played = state.playtimes.get(&app_id).copied().unwrap_or_default();
        let own = local.map_or(0, |game| game.seconds_played / 60);
        let minutes = u64::from(played.minutes).max(own);
        if minutes > 0 {
            fact(ui, "Time played", &format_playtime(minutes));
        }
        if played.minutes_two_weeks > 0 {
            let text = format_playtime(played.minutes_two_weeks.into());
            fact(ui, "Last two weeks", &text);
        }
        let last = [
            played.last_played,
            local.map_or(0, |game| game.last_played),
            steam.map_or(0, |manifest| manifest.last_played),
        ];
        match last.into_iter().max() {
            Some(time) if time > 0 => fact(ui, "Last played", &format_age(time)),
            _ => {}
        }
        if let Some(own) = state.settings.own_game(app_id) {
            if own.seconds_played > 0 {
                fact(ui, "Time played", &format_playtime(own.seconds_played / 60));
            }
            if own.last_played > 0 {
                fact(ui, "Last played", &format_age(own.last_played));
            }
            fact(ui, "Program", &own.program.display().to_string());
            fact(ui, "Arguments", &own.arguments);
            return;
        }
        if let Some(Some(extras)) = state.extras.get(&app_id) {
            if let Some(score) = &extras.score {
                ui.label(theme::muted("Reviews").small());
                let text = format!("{} ({} %)", score.label, score.positive_percent);
                ui.colored_label(score_color(score), text);
                ui.add_space(3.0);
            }
            if let Some(players) = extras.players {
                fact(
                    ui,
                    "Playing now",
                    &super::community::grouped(players.into()),
                );
            }
        }
        if let Some(page) = page {
            if let Some(score) = page.metacritic {
                fact(ui, "Metacritic", &format!("{score} of 100"));
            }
            fact(ui, "Genre", &page.genres.join(", "));
            fact(ui, "Release", &page.release_date);
            fact(ui, "Developer", &page.developers.join(", "));
            fact(ui, "Publisher", &page.publishers.join(", "));
            let features: Vec<_> = page.features.iter().take(8).cloned().collect();
            fact(ui, "Features", &features.join(", "));
            if page.controller {
                fact(ui, "Controller", "Supported");
            }
            fact(ui, "Languages", &page.languages);
        }
        if let Some(installed) = state.installed(app_id) {
            fact(ui, "Size on disk", &format_bytes(installed.size));
            let by = if installed.managed {
                "RustySteam"
            } else {
                "Steam"
            };
            fact(ui, "Managed by", by);
            fact(ui, "Folder", &installed.path.display().to_string());
        }
        if let Some(game) = local {
            fact(ui, "Build", &game.build_id.to_string());
        }
        fact(ui, "App ID", &app_id.to_string());
    });
}
