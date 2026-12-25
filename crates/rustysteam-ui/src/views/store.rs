use crate::images::Images;
use crate::state::{Remote, State};
use crate::theme::{self, MUTED, RADIUS, SURFACE, TEXT};
use crate::widgets::{self, Icon};
use eframe::egui::{self, Color32, Rect, ScrollArea, Sense, Ui, pos2, vec2};
use rustysteam_app::backend::{Browse, Command, WebPage};
use rustysteam_store::{Artwork, StoreItem, Storefront};
use std::time::Duration;

/// Pause in typing after which the search starts.
const SEARCH_DELAY: f64 = 0.4;
const SHELF_LENGTH: usize = 12;

#[derive(Default)]
pub struct StoreView {
    term: String,
    edited_at: f64,
    featured: usize,
    /// The offer shown before, and when it was replaced.
    previous: (usize, f64),
    wishlist: bool,
}

/// How long an offer stays before the next one is shown.
const BANNER_SECONDS: f64 = 7.0;
/// How long one offer takes to replace another.
const BANNER_FADE: f64 = 0.45;

impl StoreView {
    pub fn search_for(&mut self, term: String) {
        self.term = term;
        self.edited_at = 0.0;
        self.wishlist = false;
    }

    pub fn show(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images) {
        if state.storefront.is_none() {
            state.load_storefront();
            state.send(Command::LoadCategories);
        }
        ui.horizontal(|ui| {
            ui.heading("Store");
            if let Some(country) = &state.account.country {
                ui.label(theme::muted(format!("Prices for {country}")));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let hint = "Shows games you have bought on the website";
                if ui.button("Refresh licenses").on_hover_text(hint).clicked() {
                    state.refresh_licenses();
                }
                let cart = ui.button("Cart").on_hover_text(super::PAYMENT_NOTE);
                if cart.clicked() {
                    state.open_web(WebPage::Cart);
                }
                let field = widgets::search_field(ui, &mut self.term, "Search the store", 280.0);
                let now = ui.input(|input| input.time);
                if field.changed() {
                    self.edited_at = now;
                }
                self.search(ui, state, now);
            });
        });
        self.filters(ui, state);
        ui.add_space(4.0);

        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            // Taken out so that tiles can change the state while the items are displayed.
            if let Some((term, results)) = state.search.take() {
                match &results {
                    Remote::Ready(items) if items.is_empty() => {
                        let headline = format!("No results for “{term}”");
                        widgets::empty_state(ui, Icon::Search, &headline, "Try another name.");
                    }
                    Remote::Ready(items) => shelf(ui, state, images, "Results", items),
                    Remote::Loading => loading(ui),
                    Remote::Failed(error) => {
                        widgets::empty_state(ui, Icon::Search, "The search failed", error);
                    }
                }
                state.search = Some((term, results));
                return;
            }
            if self.wishlist {
                let wishlist = state.wishlist.take();
                match &wishlist {
                    Some(Remote::Ready(items)) if items.is_empty() => {
                        let hint = "Steam only shares it if your profile allows that.";
                        let headline = "Your wishlist is empty or private";
                        widgets::empty_state(ui, Icon::Store, headline, hint);
                    }
                    Some(Remote::Ready(items)) => {
                        tiles(ui, state, images, "Wishlist", items, usize::MAX);
                    }
                    Some(Remote::Failed(error)) => {
                        let headline = "The wishlist could not be loaded";
                        widgets::empty_state(ui, Icon::Store, headline, error);
                    }
                    Some(Remote::Loading) | None => loading(ui),
                }
                state.wishlist = wishlist;
                return;
            }
            if let Some((query, results)) = state.browse.take() {
                let title = query
                    .tag
                    .and_then(|tag| state.categories.iter().find(|known| known.id == tag))
                    .map_or_else(|| "On sale".to_owned(), |tag| tag.name.clone());
                match &results {
                    Remote::Ready(items) if items.is_empty() => {
                        let hint = "Try another category.";
                        widgets::empty_state(ui, Icon::Store, "Nothing found", hint);
                    }
                    Remote::Ready(items) => {
                        tiles(ui, state, images, &title, items, usize::MAX);
                    }
                    Remote::Loading => loading(ui),
                    Remote::Failed(error) => {
                        let headline = "The category could not be loaded";
                        widgets::empty_state(ui, Icon::Store, headline, error);
                    }
                }
                state.browse = Some((query, results));
                return;
            }
            let Some(front) = state.storefront.take() else {
                return;
            };
            let mut retry = false;
            match &front {
                Remote::Ready(front) => self.front(ui, state, images, front),
                Remote::Loading => loading(ui),
                Remote::Failed(error) => {
                    widgets::empty_state(ui, Icon::Store, "The store could not be loaded", error);
                    ui.vertical_centered(|ui| retry = ui.button("Try again").clicked());
                }
            }
            state.storefront = Some(front);
            if retry {
                state.load_storefront();
            }
        });
    }

    /// Featured, wishlist, offers and categories.
    fn filters(&mut self, ui: &mut Ui, state: &mut State) {
        /// Categories that are always visible; the others are in a menu.
        const SHOWN: usize = 7;
        let mut query = state.browse.as_ref().map(|(query, _)| *query);
        let before = query;
        ui.horizontal(|ui| {
            let front = !self.wishlist && query.is_none();
            if widgets::chip(ui, front, "Featured", "The front page") {
                self.wishlist = false;
                query = None;
            }
            if state.is_signed_in() && widgets::chip(ui, self.wishlist, "Wishlist", "Your wishlist")
            {
                self.wishlist = true;
                query = None;
                state.load_wishlist();
            }
            let discounted = query.is_some_and(|query| query.discounted);
            if widgets::chip(ui, discounted, "On sale", "Only discounted games") {
                let tag = query.and_then(|query| query.tag);
                query = Some(Browse {
                    tag,
                    discounted: !discounted,
                });
                self.wishlist = false;
            }
            let mut choose = |tag: u32, chosen: bool| {
                query = Some(Browse {
                    tag: (!chosen).then_some(tag),
                    discounted,
                });
                self.wishlist = false;
            };
            let current = before.and_then(|query| query.tag);
            for tag in state.categories.iter().take(SHOWN) {
                let chosen = current == Some(tag.id);
                if widgets::chip(ui, chosen, &tag.name, "Best sellers in this category") {
                    choose(tag.id, chosen);
                }
            }
            if state.categories.len() > SHOWN {
                ui.menu_button("More", |ui| {
                    ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                        for tag in &state.categories[SHOWN..] {
                            let chosen = current == Some(tag.id);
                            if ui.selectable_label(chosen, &tag.name).clicked() {
                                choose(tag.id, chosen);
                                ui.close();
                            }
                        }
                    });
                });
            }
        });
        if query != before {
            // A search would hide what was chosen.
            self.term.clear();
            state.browse(query.unwrap_or_default());
        }
    }

    fn search(&self, ui: &Ui, state: &mut State, now: f64) {
        let term = self.term.trim();
        if term.is_empty() {
            state.search = None;
            return;
        }
        if state.search.as_ref().is_some_and(|(done, _)| done == term) {
            return;
        }
        let left = self.edited_at + SEARCH_DELAY - now;
        if left > 0.0 {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(left));
            return;
        }
        state.search = Some((term.to_owned(), Remote::Loading));
        state.send(Command::SearchStore(term.to_owned()));
    }

    fn front(&mut self, ui: &mut Ui, state: &mut State, images: &mut Images, front: &Storefront) {
        if let Some(first) = front.shelves.first() {
            self.banner(ui, state, images, first.title, &first.items);
        }
        for row in &front.shelves {
            shelf(ui, state, images, row.title, &row.items);
        }
    }

    /// Shows one offer at a time in large.
    fn banner(
        &mut self,
        ui: &mut Ui,
        state: &mut State,
        images: &mut Images,
        title: &str,
        items: &[StoreItem],
    ) {
        if items.is_empty() {
            return;
        }
        self.featured %= items.len();
        let now = ui.input(|input| input.time);
        let item = &items[self.featured];
        let size = vec2(ui.available_width(), 300.0);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let response = widgets::clickable(response, &item.name);
        let mut paint = |item: &StoreItem, tint: Color32| {
            let hero = rustysteam_store::ArtworkKind::Hero;
            let artwork = [
                crate::images::app_artwork(item.id, hero, None),
                Artwork::Url(item.image.clone(), 460),
            ];
            images.paint(ui, rect, &artwork, RADIUS, tint, "");
        };
        let since = now - self.previous.1;
        let shown = (since / BANNER_FADE).clamp(0.0, 1.0) as f32;
        match items.get(self.previous.0) {
            Some(previous) if shown < 1.0 && theme::motion() => {
                paint(previous, Color32::WHITE);
                paint(item, Color32::WHITE.gamma_multiply(shown));
                ui.ctx().request_repaint();
            }
            _ => paint(item, Color32::WHITE),
        }
        let shade = Rect::from_min_max(pos2(rect.left(), rect.top() + 100.0), rect.max);
        widgets::fade(ui.painter(), shade, theme::BACKGROUND);
        widgets::highlight(ui, &response, rect);

        let left = rect.left() + 28.0;
        let at = pos2(left, rect.bottom() - 124.0);
        widgets::badge(ui.painter(), at, title, theme::accent_fill());
        let at = pos2(left, rect.bottom() - 98.0);
        let width = rect.width() - 180.0;
        widgets::text_line(ui, at, width, &item.name, theme::strong(32.0), TEXT);
        if let Some(price) = &item.price {
            widgets::price(ui, pos2(left, rect.bottom() - 46.0), price, 17.0);
        }

        let mut step = 0;
        for (offset, icon, label, by) in [
            (88.0, Icon::Back, "Previous", items.len() - 1),
            (40.0, Icon::Next, "Next", 1),
        ] {
            let center = rect.right_bottom() - vec2(offset, 40.0);
            let id = ui.scope_id().with(label);
            if widgets::round_button(ui, id, center, icon, label, theme::RAISED) {
                step = by;
            }
        }
        // One dot for each offer.
        for index in 0..items.len() {
            let offset = (items.len() - 1 - index) as f32 * 14.0;
            let center = pos2(rect.right() - 26.0 - offset, rect.top() + 22.0);
            let id = ui.scope_id().with(("offer", index));
            let chosen = ui.ctx().animate_bool(id, index == self.featured);
            let color = Color32::from_white_alpha(90).lerp_to_gamma(Color32::WHITE, chosen);
            ui.painter()
                .circle_filled(center, 3.0 + chosen * 1.5, color);
        }
        if response.contains_pointer() || !theme::motion() {
            // Nothing changes while somebody looks at it.
            self.previous.1 = self.previous.1.max(now - BANNER_FADE);
        } else if since >= BANNER_SECONDS {
            step = 1;
        } else {
            let left = Duration::from_secs_f64(BANNER_SECONDS - since);
            ui.ctx().request_repaint_after(left);
        }
        if step > 0 {
            self.previous = (self.featured, now);
            self.featured = (self.featured + step) % items.len();
            ui.ctx().request_repaint();
        } else if response.clicked() {
            state.show_app(item.id);
        }
        ui.add_space(10.0);
    }
}

fn loading(ui: &mut Ui) {
    ui.add_space(6.0);
    let height = |width: f32| width * 215.0 / 460.0 + 66.0;
    widgets::skeleton_grid(ui, 220.0, height);
}

fn shelf(ui: &mut Ui, state: &mut State, images: &mut Images, title: &str, items: &[StoreItem]) {
    tiles(ui, state, images, title, items, SHELF_LENGTH);
}

pub fn tiles(
    ui: &mut Ui,
    state: &mut State,
    images: &mut Images,
    title: &str,
    items: &[StoreItem],
    limit: usize,
) {
    ui.add_space(6.0);
    ui.label(theme::title(title, 19.0));
    ui.add_space(2.0);
    const TEXT_HEIGHT: f32 = 66.0;
    let height = |width: f32| width * 215.0 / 460.0 + TEXT_HEIGHT;
    let count = items.len().min(limit);
    // Titles of shelves differ, but the same app can be on several of them.
    ui.push_id(title, |ui| {
        widgets::tile_grid(ui, count, 220.0, height, |ui, index, rect| {
            store_tile(ui, state, images, &items[index], rect, TEXT_HEIGHT);
        });
    });
}

fn store_tile(
    ui: &mut Ui,
    state: &mut State,
    images: &mut Images,
    item: &StoreItem,
    rect: Rect,
    text_height: f32,
) {
    let response = widgets::tile(ui, ui.scope_id().with(item.id), rect, &item.name);
    ui.painter().rect_filled(rect, RADIUS, SURFACE);
    let picture = rect.with_max_y(rect.bottom() - text_height);
    let artwork = [Artwork::Url(item.image.clone(), 460)];
    let corners = widgets::top_corners();
    let zoom = widgets::glow(ui, &response) * 0.07;
    images.paint_zoomed(ui, picture, &artwork, corners, Color32::WHITE, "", zoom);
    widgets::highlight(ui, &response, rect);

    let left = rect.left() + 12.0;
    let width = rect.width() - 24.0;
    let name_at = pos2(left, picture.bottom() + 9.0);
    widgets::text_line(ui, name_at, width, &item.name, theme::strong(14.5), TEXT);
    let below = pos2(left, picture.bottom() + 34.0);
    let in_library = state.owned_app(item.id).is_some() || state.library.app(item.id).is_some();
    match &item.price {
        _ if in_library => {
            widgets::text_line(
                ui,
                below,
                width,
                "In your library",
                theme::body(13.0),
                theme::GOOD,
            );
        }
        Some(price) => widgets::price(ui, below, price, 14.5),
        None => widgets::text_line(ui, below, width, "See details", theme::body(13.0), MUTED),
    }
    if response.clicked() {
        state.show_app(item.id);
    }
    response.context_menu(|ui| {
        ui.set_min_width(180.0);
        if ui.button("Show page").clicked() {
            state.show_app(item.id);
            ui.close();
        }
        if !in_library && state.is_signed_in() {
            let wished = state.is_wished(item.id).unwrap_or(false);
            let label = if wished {
                "Remove from wishlist"
            } else {
                "Add to wishlist"
            };
            if ui.button(label).clicked() {
                state.wish(item.clone(), !wished);
                ui.close();
            }
        }
        let hint = super::PAYMENT_NOTE;
        if ui.button("Open on Steam").on_hover_text(hint).clicked() {
            state.open_web(WebPage::App(item.id));
            ui.close();
        }
    });
}
