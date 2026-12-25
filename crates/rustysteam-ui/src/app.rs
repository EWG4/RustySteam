//! The window: navigation, status bar, dialogs and what connects them to the backend.

use crate::Place;
use crate::demo;
use crate::images::Images;
use crate::state::{Dialog, LoginStep, State, Tab};
use crate::theme;
use crate::tray::{Tray, TrayEvent};
use crate::views::palette::{self, Palette, Target};
use crate::views::{self, format_bytes};
use crate::web::{WebEvent, WebPanel};
use crate::widgets;
use anyhow::Result;
use eframe::egui::{self, Align2, Margin, Sense, Vec2, ViewportCommand, vec2};
use rustysteam_app::backend::{Backend, Command, DownloadStatus, WebPage};
use rustysteam_app::logging::LogBuffer;
use rustysteam_app::settings::{self, Settings};
use rustysteam_friends::{ConnectionState, EndReason, PersonaState};
use std::path::PathBuf;
use std::time::Duration;
use tracing::warn;

const NOTICE_SECONDS: f64 = 9.0;

pub struct RustySteamApp {
    backend: Backend,
    state: State,
    images: Images,
    tab: Tab,
    settings_path: PathBuf,
    /// Shows sample data and changes nothing.
    demo: bool,
    tray: Option<Tray>,
    quitting: bool,
    applied: Option<(f32, bool, usize)>,
    /// Where the user has been, and what they went back from.
    visited: (Vec<Spot>, Vec<Spot>),
    spot: Spot,
    palette: Palette,
    auth: views::auth::AuthView,
    library: views::library::LibraryView,
    store: views::store::StoreView,
    community: views::community::CommunityView,
    /// One of Steam's pages, while it is open.
    web: Option<WebPanel>,
    app_page: views::app_page::AppPageView,
    friends: views::friends::FriendsView,
    settings: views::settings::SettingsView,
}

/// A page, and the game that is open on it.
type Spot = (Tab, Option<u32>);

/// How many places can be returned to.
const MAX_VISITED: usize = 50;

/// Redraws the window when the backend has news.
fn waker(context: &egui::Context) -> rustysteam_app::backend::Waker {
    let context = context.clone();
    std::sync::Arc::new(move || context.request_repaint())
}

impl RustySteamApp {
    pub fn new(context: &egui::Context, logs: LogBuffer, demo: bool) -> Result<Self> {
        theme::apply(context);
        let settings_path = settings::settings_path();
        let settings = if demo {
            demo::settings()
        } else {
            Settings::load(&settings_path)
        };
        let backend = Backend::start(&settings, waker(context), !demo)?;
        let mut state = State::new(settings, logs);
        if demo {
            demo::fill(&mut state);
        }
        Ok(Self {
            backend,
            state,
            images: Images::default(),
            tab: Tab::default(),
            settings_path,
            demo,
            tray: Tray::new(context)
                .inspect_err(|error| warn!(error = format!("{error:#}"), "no tray icon"))
                .ok(),
            quitting: false,
            applied: None,
            visited: Default::default(),
            spot: Default::default(),
            palette: Default::default(),
            auth: Default::default(),
            library: Default::default(),
            store: Default::default(),
            community: Default::default(),
            web: None,
            app_page: Default::default(),
            friends: Default::default(),
            settings: Default::default(),
        })
    }

    /// Goes to a place that was named on the command line.
    pub fn go(&mut self, place: Place) {
        if let Some(tab) = place.tab {
            self.open_tab(tab);
        }
        if let Some(section) = place.section {
            self.open_tab(Tab::Community);
            if !self.community.go(&mut self.state, &section, place.app) {
                self.state
                    .notice(format!("There is no section “{section}”"));
            }
        } else if let Some(app_id) = place.app {
            self.state.show_app(app_id);
        }
        if let Some(app_id) = place.play {
            self.state.pending_play = Some(app_id);
            self.state.play_pending();
        }
        if let Some(page) = place.page {
            self.state.open_web(page);
        }
    }

    fn save_settings(&mut self) {
        if std::mem::take(&mut self.state.settings_changed)
            && !self.demo
            && let Err(error) = self.state.settings.save(&self.settings_path)
        {
            warn!(error = format!("{error:#}"), "could not save settings");
            self.state.notice(format!("{error:#}"));
        }
    }

    fn send_commands(&mut self) {
        for command in self.state.take_commands() {
            if self.demo && !demo::is_allowed(&command) {
                continue;
            }
            if !self.backend.send(command) {
                self.state
                    .notice("The application is busy, please try again");
            }
        }
    }

    fn open_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.state.open_app = None;
        self.web = None;
    }

    fn show_window(context: &egui::Context) {
        context.send_viewport_cmd(ViewportCommand::Visible(true));
        context.send_viewport_cmd(ViewportCommand::Minimized(false));
        context.send_viewport_cmd(ViewportCommand::Focus);
    }

    /// Hides the window instead of closing it, if that is wanted.
    fn handle_closing(&mut self, context: &egui::Context) {
        let closing = context.input(|input| input.viewport().close_requested());
        if closing && !self.quitting && !self.demo && self.state.settings.run_in_background {
            context.send_viewport_cmd(ViewportCommand::CancelClose);
            // Without a tray icon, the window must stay reachable.
            context.send_viewport_cmd(match self.tray {
                Some(_) => ViewportCommand::Visible(false),
                None => ViewportCommand::Minimized(true),
            });
            // Frees its memory.
            self.web = None;
            self.state.open_chat = None;
        }
    }

    /// Size and animations, when they have been changed.
    fn apply_appearance(&mut self, context: &egui::Context) {
        let settings = &self.state.settings;
        let wanted = (settings.scale, settings.animations, settings.accent);
        if self.applied != Some(wanted) {
            self.applied = Some(wanted);
            context.set_zoom_factor(wanted.0);
            theme::set_appearance(context, wanted.2, wanted.1);
        }
    }

    /// Remembers where the user was, for going back.
    fn track(&mut self) {
        let spot = (self.tab, self.state.open_app);
        if spot != self.spot {
            let (back, forward) = &mut self.visited;
            if back.len() == MAX_VISITED {
                back.remove(0);
            }
            back.push(self.spot);
            forward.clear();
            self.spot = spot;
        }
    }

    /// Returns to the previous place, or to the one that was left by that.
    fn travel(&mut self, forward: bool) {
        if self.web.take().is_some() && !forward {
            return;
        }
        let (back, ahead) = &mut self.visited;
        let (from, to) = if forward {
            (ahead, back)
        } else {
            (back, ahead)
        };
        if let Some(spot) = from.pop() {
            to.push(self.spot);
            self.spot = spot;
            self.tab = spot.0;
            self.state.open_app = None;
            if let Some(app_id) = spot.1 {
                self.state.show_app(app_id);
            }
        } else if !forward {
            self.state.open_app = None;
            self.spot = (self.tab, None);
        }
    }

    fn shortcuts(&mut self, context: &egui::Context) {
        use egui::{Key, Modifiers, PointerButton};
        if self.state.dialog.is_some() {
            return;
        }
        let pressed = |modifiers, key| context.input_mut(|input| input.consume_key(modifiers, key));
        if pressed(Modifiers::COMMAND, Key::K) {
            self.palette.toggle();
        }
        if self.palette.is_open() {
            return;
        }
        let digits = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
        ];
        for (tab, key) in Tab::ALL.into_iter().zip(digits) {
            if pressed(Modifiers::COMMAND, key) {
                self.open_tab(tab);
            }
        }
        if pressed(Modifiers::COMMAND, Key::Comma) {
            self.open_tab(Tab::Settings);
        }
        if pressed(Modifiers::NONE, Key::F1) {
            self.state.dialog = Some(Dialog::Shortcuts);
        }
        if pressed(Modifiers::NONE, Key::F11) {
            let full = context.input(|input| input.viewport().fullscreen.unwrap_or(false));
            context.send_viewport_cmd(ViewportCommand::Fullscreen(!full));
        }
        let typing = context.egui_wants_keyboard_input();
        let button = |button| context.input(|input| input.pointer.button_pressed(button));
        if pressed(Modifiers::ALT, Key::ArrowLeft)
            || button(PointerButton::Extra1)
            || (!typing && self.state.open_app.is_some() && pressed(Modifiers::NONE, Key::Escape))
        {
            self.travel(false);
        }
        if pressed(Modifiers::ALT, Key::ArrowRight) || button(PointerButton::Extra2) {
            self.travel(true);
        }
    }

    fn go_to(&mut self, target: Target) {
        self.state.dialog = palette::dialog(&target);
        match target {
            Target::App(app_id) => {
                self.open_tab(Tab::Library);
                self.state.show_app(app_id);
            }
            Target::Friend(id) => {
                self.open_tab(Tab::Friends);
                self.state.open_chat = Some(id);
            }
            Target::Tab(tab) => self.open_tab(tab),
            Target::Section(name) => {
                self.open_tab(Tab::Community);
                self.community.go(&mut self.state, name, None);
            }
            Target::SearchStore(term) => {
                self.open_tab(Tab::Store);
                self.store.search_for(term);
            }
            Target::AddGame | Target::AddFriend | Target::Shortcuts => {}
        }
    }

    /// Programs that are dragged into the window.
    fn take_dropped(&mut self, context: &egui::Context) {
        let dropped = context.input(|input| input.raw.dropped_files.clone());
        let mut programs = dropped.iter().map(|file| file.path().to_owned());
        if let Some(program) = programs.find(|path| path.is_file()) {
            self.state.offer_program(program);
        }
        let hovering = context.input(|input| !input.raw.hovered_files.is_empty());
        if hovering {
            let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("drop"));
            let painter = context.layer_painter(layer);
            let screen = context.content_rect();
            painter.rect_filled(screen, 0.0, egui::Color32::from_black_alpha(170));
            let text = "Drop a program to add it to your library";
            painter.text(
                screen.center(),
                Align2::CENTER_CENTER,
                text,
                theme::strong(24.0),
                theme::TEXT,
            );
        }
    }

    fn navigation(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            let (mark, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
            widgets::logo(ui.painter(), mark);
            ui.label(theme::title("RustySteam", 17.0));
            ui.add_space(10.0);
            for tab in Tab::ALL {
                let count = match tab {
                    Tab::Downloads => {
                        let downloads = self.state.downloads.iter();
                        downloads.filter(|item| item.status.is_active()).count()
                    }
                    Tab::Friends => self.state.unread_messages(),
                    Tab::Community => self.state.unread_notifications(),
                    _ => 0,
                };
                if widgets::tab(ui, tab.label(), self.tab == tab, count) {
                    self.open_tab(tab);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.account(ui);
                ui.add_space(4.0);
                let find = widgets::icon_button(ui, widgets::Icon::Search, "", theme::RAISED, 34.0);
                let hint = "Find games, friends and pages (Ctrl+K)";
                if find.on_hover_text(hint).clicked() {
                    self.palette.toggle();
                }
            });
        });
    }

    fn account(&mut self, ui: &mut egui::Ui) {
        let LoginStep::SignedIn { account } = &self.state.login else {
            if self.state.guest && widgets::wide_button(ui, "Sign in", vec2(96.0, 34.0)).clicked() {
                self.state.guest = false;
            }
            return;
        };
        let name = account.clone();
        let persona = self.state.settings.persona();
        let text = theme::title(&name, 14.0);
        let menu = ui.menu_button(text, |ui| {
            ui.set_min_width(190.0);
            ui.label(theme::muted("Show me as"));
            for choice in views::friends::PERSONAS {
                if ui
                    .selectable_label(persona == choice, choice.label())
                    .clicked()
                {
                    self.state.settings.set_persona(choice);
                    self.state.settings_changed = true;
                    self.state.send(Command::SetPersona(choice));
                    ui.close();
                }
            }
            ui.separator();
            if let Some(wallet) = self.state.account.wallet.clone()
                && ui
                    .button(format!("Wallet: {wallet}"))
                    .on_hover_text(views::PAYMENT_NOTE)
                    .clicked()
            {
                self.state.open_web(WebPage::Wallet);
                ui.close();
            }
            if ui.button("Switch account").clicked() || ui.button("Sign out").clicked() {
                self.state.send(Command::SignOut);
                ui.close();
            }
        });
        menu.response.on_hover_text("Account");
        let (avatar, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
        widgets::initial(
            ui.painter(),
            avatar.center(),
            15.0,
            &name,
            theme::accent_fill(),
        );
        let dot = match persona {
            PersonaState::Offline | PersonaState::Invisible => theme::MUTED,
            PersonaState::Online => theme::GOOD,
            _ => theme::WARNING,
        };
        let ring = egui::Stroke::new(2.0, theme::SIDEBAR);
        ui.painter()
            .circle(avatar.center() + Vec2::splat(11.0), 5.0, dot, ring);
        ui.add_space(6.0);
        self.connection(ui);
    }

    fn connection(&mut self, ui: &mut egui::Ui) {
        let (color, text, can_retry) = match self.state.connection {
            ConnectionState::Online => (theme::GOOD, "Connected".to_owned(), false),
            ConnectionState::Connecting { .. } => (theme::WARNING, "Connecting…".to_owned(), false),
            ConnectionState::Backoff { delay, .. } => {
                let seconds = delay.as_secs().max(1);
                (theme::WARNING, format!("Reconnecting in {seconds} s"), true)
            }
            ConnectionState::Ended(EndReason::Replaced) => {
                (theme::BAD, "Signed in elsewhere".to_owned(), true)
            }
            ConnectionState::Ended(EndReason::Rejected) => {
                (theme::BAD, "Login rejected".to_owned(), true)
            }
            ConnectionState::Offline => (theme::MUTED, "Offline".to_owned(), true),
        };
        if can_retry && ui.button("Reconnect").clicked() {
            self.state.send(Command::Reconnect);
        }
        ui.label(egui::RichText::new(text).color(theme::MUTED).size(13.0));
        let (dot, _) = ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
        ui.painter().circle_filled(dot.center(), 4.5, color);
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            let active = self.state.downloads.iter().find(|item| {
                !matches!(item.status, DownloadStatus::Waiting) && item.status.is_active()
            });
            let waiting = self.state.downloads.iter();
            let waiting = waiting
                .filter(|item| item.status == DownloadStatus::Waiting)
                .count();
            match active {
                Some(item) => {
                    let progress = &item.progress;
                    let (bar, response) = ui.allocate_exact_size(vec2(160.0, 6.0), Sense::click());
                    ui.painter().rect_filled(bar, 3.0, theme::RAISED);
                    let done = bar.with_max_x(bar.left() + bar.width() * progress.fraction());
                    ui.painter().rect_filled(done, 3.0, theme::accent());
                    let mut text = format!("{}  {:.0} %", item.name, progress.fraction() * 100.0);
                    if progress.speed > 0 {
                        text += &format!("  ·  {}/s", format_bytes(progress.speed));
                    }
                    if waiting > 0 {
                        text += &format!("  ·  {waiting} waiting");
                    }
                    let label =
                        egui::Label::new(theme::muted(text).size(12.5)).sense(Sense::click());
                    if ui.add(label).clicked() || response.clicked() {
                        self.open_tab(Tab::Downloads);
                    }
                }
                None => {
                    ui.label(theme::muted("No active downloads").size(12.5));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.state.is_signed_in() {
                    let friends = self.state.friends.iter();
                    let online = friends.filter(|friend| friend.state.is_online()).count();
                    let noun = if online == 1 { "friend" } else { "friends" };
                    let text = theme::muted(format!("{online} {noun} online")).size(12.5);
                    if ui
                        .add(egui::Label::new(text).sense(Sense::click()))
                        .clicked()
                    {
                        self.open_tab(Tab::Friends);
                    }
                }
                if self.demo {
                    ui.label(
                        egui::RichText::new("Sample data")
                            .color(theme::WARNING)
                            .size(12.5),
                    );
                }
            });
        });
    }

    fn notices(&mut self, context: &egui::Context) {
        if self.state.notices.is_empty() {
            return;
        }
        let now = context.input(|input| input.time);
        for (_, since) in &mut self.state.notices {
            since.get_or_insert(now);
        }
        self.state
            .notices
            .retain(|(_, since)| since.is_none_or(|since| now - since < NOTICE_SECONDS));
        context.request_repaint_after(Duration::from_secs(1));
        let mut dismissed = None;
        egui::Area::new(egui::Id::unique("notices"))
            .anchor(Align2::RIGHT_BOTTOM, vec2(-20.0, -48.0))
            .order(egui::Order::Tooltip)
            .show(context, |ui| {
                for (index, (text, since)) in self.state.notices.iter().enumerate() {
                    // Comes and goes smoothly.
                    let age = since.map_or(0.0, |since| now - since);
                    let left = NOTICE_SECONDS - age;
                    let shown = (age.min(left) / 0.25).clamp(0.0, 1.0) as f32;
                    let shown = if theme::motion() { shown } else { 1.0 };
                    ui.set_opacity(shown);
                    if shown < 1.0 {
                        context.request_repaint();
                    }
                    let stroke = egui::Stroke::new(1.0, theme::accent_fill());
                    let frame = theme::card().fill(theme::RAISED).stroke(stroke);
                    frame.show(ui, |ui| {
                        ui.set_max_width(380.0);
                        ui.horizontal(|ui| {
                            if ui.button("OK").clicked() {
                                dismissed = Some(index);
                            }
                            ui.add(egui::Label::new(text).wrap());
                        });
                    });
                }
            });
        if let Some(index) = dismissed {
            self.state.notices.remove(index);
        }
    }

    /// Opens the page that was asked for, or hands it to the user's browser.
    fn open_web(&mut self, context: &egui::Context, frame: &eframe::Frame) {
        let Some(request) = self.state.web.take() else {
            return;
        };
        let result = match &mut self.web {
            Some(panel) => panel.navigate(&request),
            None => {
                let folder = settings::cache_dir().join("web");
                WebPanel::open(frame, context, &folder, &request)
                    .map(|panel| self.web = Some(panel))
            }
        };
        if let Err(error) = result {
            warn!(error = format!("{error:#}"), "could not show a page");
            self.web = None;
            self.state.send(Command::OpenAddress(request.url));
        }
    }

    /// Returns the panel unless it was closed.
    fn show_web(&mut self, ui: &mut egui::Ui, mut panel: WebPanel) -> Option<WebPanel> {
        let event = panel.show(ui);
        if self.state.dialog.is_some() || self.palette.is_open() {
            panel.set_visible(false);
        }
        if let Some(address) = panel.take_payment() {
            self.state.notice("Payments continue in your own browser");
            self.state.send(Command::OpenAddress(address));
        }
        match event {
            None => return Some(panel),
            Some(WebEvent::Close) => {}
            Some(WebEvent::Browser) => self.state.send(Command::OpenAddress(panel.url())),
            Some(WebEvent::Steam) => self.state.send(Command::OpenInSteam(panel.url())),
        }
        None
    }

    fn content(&mut self, ui: &mut egui::Ui) {
        let (state, images) = (&mut self.state, &mut self.images);
        let needs_account = matches!(self.tab, Tab::Library | Tab::Friends | Tab::Store);
        if !state.is_signed_in() && !state.guest && needs_account {
            self.auth.show(ui, state);
            return;
        }
        // The library fades its own content, so that the list of games stays.
        let key = (
            self.tab,
            state.open_app.filter(|_| self.tab != Tab::Library),
        );
        let shown = widgets::entrance(ui, egui::Id::unique("page"), key);
        ui.multiply_opacity(shown);
        match (state.open_app, self.tab) {
            (_, Tab::Library) => self.library.show(ui, state, images, &mut self.app_page),
            (Some(app_id), _) => self.app_page.show(ui, state, images, app_id),
            (None, Tab::Store) => self.store.show(ui, state, images),
            (None, Tab::Community) => self.community.show(ui, state, images),
            (None, Tab::Downloads) => views::downloads::show(ui, state, images),
            (None, Tab::Friends) => self.friends.show(ui, state, images),
            (None, Tab::Settings) => self.settings.show(ui, state),
        }
    }
}

impl eframe::App for RustySteamApp {
    /// Also called while the window is hidden, so the event queue cannot fill up.
    fn logic(&mut self, context: &egui::Context, _: &mut eframe::Frame) {
        let now = context.input(|input| input.time);
        while let Ok(event) = self.backend.events.try_recv() {
            if self.demo && !demo::is_welcome(&event) {
                continue;
            }
            self.state.apply(event, now);
        }
        self.images.update(context, &mut self.backend);
        self.send_commands();
        self.save_settings();
        let clicked = self.tray.as_ref().and_then(Tray::poll);
        match clicked {
            Some(TrayEvent::Show) => Self::show_window(context),
            Some(TrayEvent::Quit) => {
                self.quitting = true;
                // A hidden window does not process being closed.
                Self::show_window(context);
                context.send_viewport_cmd(ViewportCommand::Close);
            }
            None => {}
        }
        if let Some(request) = crate::instance::take_request() {
            Self::show_window(context);
            if let Some(place) = crate::read_place(&request) {
                self.go(place);
            }
        }
        self.state.take_picked();
        if std::mem::take(&mut self.state.attention)
            && !context.input(|input| input.viewport().focused.unwrap_or(true))
        {
            let kind = egui::UserAttentionType::Informational;
            context.send_viewport_cmd(ViewportCommand::RequestUserAttention(kind));
        }
        self.handle_closing(context);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.apply_appearance(ui.ctx());
        theme::update_fonts(ui.ctx());
        self.shortcuts(ui.ctx());
        self.open_web(ui.ctx(), frame);
        let bar = |vertical| {
            egui::Frame::new()
                .fill(theme::SIDEBAR)
                .inner_margin(Margin::symmetric(18, vertical))
        };
        egui::Panel::top("navigation")
            .exact_size(56.0)
            .show_separator_line(false)
            .frame(bar(8))
            .show(ui, |ui| self.navigation(ui));
        egui::Panel::bottom("status")
            .exact_size(30.0)
            .show_separator_line(false)
            .frame(bar(4))
            .show(ui, |ui| self.status_bar(ui));
        let frame = egui::Frame::new()
            .fill(theme::BACKGROUND)
            .inner_margin(Margin::symmetric(22, 18));
        egui::CentralPanel::default()
            .frame(frame)
            .show(ui, |ui| match self.web.take() {
                Some(panel) => self.web = self.show_web(ui, panel),
                None => self.content(ui),
            });
        views::dialogs::show(ui.ctx(), &mut self.state, &mut self.images);
        let context = ui.ctx().clone();
        if let Some(target) = self.palette.show(&context, &self.state, &mut self.images) {
            self.go_to(target);
        }
        self.take_dropped(&context);
        self.notices(ui.ctx());

        if let Some(tab) = self.state.go_to.take() {
            self.open_tab(tab);
        }
        if std::mem::take(&mut self.state.go_back) {
            self.travel(false);
        } else {
            self.track();
        }
        // An open chat only counts as read while it is visible.
        if self.tab != Tab::Friends {
            self.state.open_chat = None;
        }
        self.send_commands();
        if !self.images.is_idle() {
            // Requests are passed on at the start of the next frame.
            ui.ctx().request_repaint();
        }
        self.save_settings();
    }
}
