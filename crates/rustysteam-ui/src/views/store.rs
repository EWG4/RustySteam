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
    wishlist: bool,
}

impl StoreView {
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
                state.wishlist = Some(Remote::Loading);
                state.send(Command::LoadWishlist);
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
        let item = &items[self.featured];
        let size = vec2(ui.available_width(), 300.0);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let response = widgets::clickable(response, &item.name);
        let artwork = [
            crate::images::app_artwork(item.id, rustysteam_store::ArtworkKind::Hero, None),
            Artwork::Url(item.image.clone(), 460),
        ];
        images.paint(ui, rect, &artwork, RADIUS, Color32::WHITE, "");
        let shade = Rect::from_min_max(pos2(rect.left(), rect.top() + 100.0), rect.max);
        widgets::fade(ui.painter(), shade, theme::BACKGROUND);
        widgets::highlight(ui, &response, rect);

        let left = rect.left() + 28.0;
        let at = pos2(left, rect.bottom() - 124.0);
        widgets::badge(ui.painter(), at, title, theme::ACCENT_FILL);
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
        if step > 0 {
            self.featured = (self.featured + step) % items.len();
        } else if response.clicked() {
            state.show_app(item.id);
        }
        ui.add_space(10.0);
    }
}

fn loading(ui: &mut Ui) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.35);
        ui.add(egui::Spinner::new().size(36.0).color(theme::ACCENT));
    });
}

fn shelf(ui: &mut Ui, state: &mut State, images: &mut Images, title: &str, items: &[StoreItem]) {
    tiles(ui, state, images, title, items, SHELF_LENGTH);
}

fn tiles(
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
    images.paint(ui, picture, &artwork, corners, Color32::WHITE, "");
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
}
