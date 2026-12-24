//! Everything about one game: play, install, update, verify or buy it.

use super::community::HubSection;
use super::{format_age, format_bytes, format_playtime};
use crate::images::{Images, app_artwork};
use crate::state::{Dialog, Remote, State, Tab};
use crate::theme::{self, ACCENT_FILL, BAD, PLAY, RADIUS, RAISED, TEXT};
use crate::widgets::{self, Icon};
use eframe::egui::{self, Color32, Rect, ScrollArea, Sense, Ui, pos2, vec2};
use rustysteam_app::backend::{Command, WebPage};
use rustysteam_library::Compatibility;
use rustysteam_store::{AppPage, Artwork, ArtworkKind};

const FACTS_WIDTH: f32 = 262.0;
const BUTTON: f32 = 46.0;

#[derive(Default)]
pub struct AppPageView {
    /// App and index of the screenshot shown in large.
    screenshot: (u32, usize),
}

impl AppPageView {
    pub fn show(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images, app_id: u32) {
        if self.screenshot.0 != app_id {
            self.screenshot = (app_id, 0);
        }
        // Taken out so that the page can be displayed while the state is changed.
        let remote = state.store_pages.remove(&app_id);
        let page = match &remote {
            Some(Remote::Ready(page)) => Some(page.as_ref()),
            _ => None,
        };
        let escape =
            state.dialog.is_none() && ui.input(|input| input.key_pressed(egui::Key::Escape));
        if widgets::icon_button(ui, Icon::Back, "Back", RAISED, 34.0).clicked() || escape {
            state.open_app = None;
        }
        ScrollArea::vertical()
            .id_salt(app_id)
            .auto_shrink(false)
            .show(ui, |ui| {
                banner(ui, state, images, app_id, page);
                actions(ui, state, app_id, page);
                ui.add_space(10.0);
                if ui.available_width() > 700.0 {
                    ui.horizontal_top(|ui| {
                        let width = ui.available_width() - FACTS_WIDTH - 24.0;
                        ui.vertical(|ui| {
                            ui.set_width(width);
                            self.about(ui, state, images, app_id, &remote);
                        });
                        ui.add_space(8.0);
                        ui.vertical(|ui| facts(ui, state, app_id, page));
                    });
                } else {
                    self.about(ui, state, images, app_id, &remote);
                    facts(ui, state, app_id, page);
                }
            });
        if let Some(remote) = remote {
            state.store_pages.insert(app_id, remote);
        }
    }

    fn about(
        &mut self,
        ui: &mut Ui,
        state: &mut State,
        images: &mut Images,
        app_id: u32,
        remote: &Option<Remote<Box<AppPage>>>,
    ) {
        achievements(ui, state, images, app_id);
        match remote {
            Some(Remote::Ready(page)) => {
                if !page.description.is_empty() {
                    let text = egui::RichText::new(&page.description).size(15.5);
                    ui.add(egui::Label::new(text).wrap());
                    ui.add_space(8.0);
                }
                self.screenshots(ui, images, page);
            }
            Some(Remote::Loading) => {
                ui.add(egui::Spinner::new().size(28.0).color(theme::ACCENT));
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
        let Some(current) = page.screenshots.get(self.screenshot.1) else {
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
                    let selected = self.screenshot.1 == index;
                    let tint = if selected || response.hovered() {
                        Color32::WHITE
                    } else {
                        Color32::from_gray(150)
                    };
                    let artwork = [Artwork::Url(shot.thumbnail.clone(), 300)];
                    images.paint(ui, rect, &artwork, 6, tint, "");
                    if response.clicked() {
                        self.screenshot.1 = index;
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
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 250.0), Sense::hover());
    images.paint(ui, rect, &artwork, RADIUS, Color32::WHITE, "");
    let shade = Rect::from_min_max(pos2(rect.left(), rect.top() + 90.0), rect.max);
    widgets::fade(ui.painter(), shade, theme::BACKGROUND);
    let at = pos2(rect.left() + 20.0, rect.bottom() - 54.0);
    let width = rect.width() - 40.0;
    widgets::text_line(ui, at, width, &name, theme::strong(32.0), TEXT);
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
            let button = widgets::icon_button(ui, Icon::Download, &text, ACCENT_FILL, BUTTON);
            if button.on_hover_text("Show the download").clicked() {
                state.go_to = Some(Tab::Downloads);
            }
        } else if installed.is_some() {
            if widgets::icon_button(ui, Icon::Play, "Play", PLAY, BUTTON).clicked() {
                state.play(app_id);
            }
            if state.has_update(app_id) {
                let update =
                    widgets::icon_button(ui, Icon::Download, "Update", ACCENT_FILL, BUTTON);
                if update.clicked() {
                    state.download(app_id, None);
                }
            }
        } else if state.is_incomplete(app_id) {
            let hint = "Continues where the installation stopped";
            let button = widgets::icon_button(ui, Icon::Download, "Continue", ACCENT_FILL, BUTTON);
            if button.on_hover_text(hint).clicked() {
                state.download(app_id, None);
            }
        } else if owned {
            let hint = "Downloads into a RustySteam library. The Steam client is not needed.";
            let button = widgets::icon_button(ui, Icon::Download, "Install", ACCENT_FILL, BUTTON);
            if button.on_hover_text(hint).clicked() {
                state.ask_where_to_install(app_id);
            }
        } else {
            buy(ui, state, app_id, page);
        }
        if owned || installed.is_some() || state.is_incomplete(app_id) {
            badge(ui, state, app_id);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            more(ui, state, app_id, page);
            let favorite = state.settings.favorites.contains(&app_id);
            if widgets::star(ui, favorite) {
                if !state.settings.favorites.remove(&app_id) {
                    state.settings.favorites.insert(app_id);
                }
                state.settings_changed = true;
                state.library_revision += 1;
            }
        });
    });
}

fn buy(ui: &mut Ui, state: &mut State, app_id: u32, page: Option<&AppPage>) {
    let label = match page {
        Some(page) if page.is_free => "Get it on Steam",
        Some(page) if page.coming_soon => "View on Steam",
        _ => "Buy on Steam",
    };
    let button = widgets::icon_button(ui, Icon::Store, label, ACCENT_FILL, BUTTON);
    if button.on_hover_text(super::PAYMENT_NOTE).clicked() {
        state.open_web(WebPage::App(app_id));
    }
    let hint = "After buying, this makes the game appear in your library";
    if ui
        .add(egui::Button::new("Refresh licenses").min_size(vec2(0.0, BUTTON - 6.0)))
        .on_hover_text(hint)
        .clicked()
    {
        state.refresh_licenses();
    }
    let Some(page) = page else { return };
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

fn more(ui: &mut Ui, state: &mut State, app_id: u32, page: Option<&AppPage>) {
    let installed = state.installed(app_id);
    let busy = state.active_download(app_id).is_some() || state.running.contains(&app_id);
    let managed = state.storage.games.contains_key(&app_id);
    let button = egui::Button::new("More").min_size(vec2(72.0, 40.0));
    egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
        ui.set_min_width(190.0);
        if let Some(installed) = installed {
            if installed.managed {
                let hint = "Checks every file and downloads damaged parts again";
                let verify = ui.add_enabled(!busy, egui::Button::new("Verify files"));
                if verify.on_hover_text(hint).clicked() {
                    state.download(app_id, None);
                    ui.close();
                }
            }
            if ui.button("Open install folder").clicked() {
                state.send(Command::OpenFolder(installed.path.clone()));
                ui.close();
            }
            if installed.managed {
                let hint = "Installers of Visual C++, DirectX and the like";
                if ui.button("Components…").on_hover_text(hint).clicked() {
                    state.dialog = Some(Dialog::Components { app_id });
                    let folder = installed.path.clone();
                    state.send(Command::FindInstallers { app_id, folder });
                    ui.close();
                }
            }
            if ui.button("Launch options…").clicked() {
                state.edit_launch_options(app_id);
                ui.close();
            }
            let hint = "Hands over to the official client, if it is installed";
            if ui
                .button("Start through Steam")
                .on_hover_text(hint)
                .clicked()
            {
                state.send(Command::PlayInSteam(app_id));
                ui.close();
            }
        }
        if state.owned_app(app_id).is_some() {
            let versions = ui.add_enabled(!busy, egui::Button::new("Version and DLC…"));
            if versions.clicked() {
                let settings = &state.settings;
                state.dialog = Some(Dialog::Versions {
                    app_id,
                    branch: settings.branches.get(&app_id).cloned(),
                    without_dlc: settings
                        .without_dlc
                        .get(&app_id)
                        .cloned()
                        .unwrap_or_default(),
                });
                ui.close();
            }
            ui.menu_button("Collections", |ui| collections(ui, state, app_id));
        }
        if managed {
            let uninstall = ui.add_enabled(!busy, egui::Button::new("Uninstall…"));
            if uninstall.clicked() {
                state.send(Command::PlanRemoval(app_id));
                ui.close();
            }
        }
        if managed || page.is_some() {
            ui.separator();
        }
        for (label, section) in [
            ("Workshop", HubSection::Workshop),
            ("Guides", HubSection::Guides),
            ("Discussions", HubSection::Discussions),
            ("Screenshots", HubSection::Screenshots),
        ] {
            if ui.button(label).clicked() {
                state.show_hub(app_id, section);
                ui.close();
            }
        }
        let hint = super::BROWSER_NOTE;
        if ui.button("Store page").on_hover_text(hint).clicked() {
            state.open_web(WebPage::App(app_id));
            ui.close();
        }
    });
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

fn achievements(ui: &mut Ui, state: &State, images: &mut Images, app_id: u32) {
    let Some(progress) = state.progress.get(&app_id) else {
        return;
    };
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(theme::title("Achievements", 16.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(format!("{} of {}", progress.unlocked, progress.total));
            });
        });
        let fraction = progress.unlocked as f32 / progress.total.max(1) as f32;
        widgets::progress(ui, fraction, theme::ACCENT, 8.0);
        let rarest = state.achievements.get(&app_id).map(Vec::as_slice);
        ui.horizontal_wrapped(|ui| {
            for entry in rarest.unwrap_or_default() {
                let (rect, response) = ui.allocate_exact_size(vec2(46.0, 46.0), Sense::hover());
                let artwork = [Artwork::Url(entry.icon.clone(), 64)];
                images.paint(ui, rect, &artwork, 7, Color32::WHITE, "");
                response.on_hover_ui(|ui| {
                    ui.label(theme::title(&entry.name, 14.5));
                    ui.label(&entry.description);
                    ui.label(theme::muted(format!(
                        "{} % of players",
                        entry.players_percent
                    )));
                });
            }
        });
    });
    ui.add_space(8.0);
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
