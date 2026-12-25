//! Building blocks shared by the pages.

use crate::theme::{self, MUTED, RADIUS, RAISED, TEXT};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Id, Mesh, Painter, Pos2, Rect, Response,
    Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use rustysteam_store::Price;

/// Simple line icons, drawn so that they do not depend on a font.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Library,
    Store,
    Download,
    Friends,
    Search,
    Play,
    Pause,
    Back,
    Next,
    Up,
    Down,
    Stop,
}

impl Icon {
    pub fn paint(self, painter: &Painter, center: Pos2, size: f32, color: Color32) {
        // Coordinates run from -1 to 1.
        let at = |x: f32, y: f32| center + vec2(x, y) * (size / 2.0);
        let unit = size / 2.0;
        let stroke = Stroke::new((size / 10.0).max(1.5), color);
        let line = |points: &[(f32, f32)]| {
            let points = points.iter().map(|(x, y)| at(*x, *y)).collect();
            painter.add(Shape::line(points, stroke));
        };
        let solid = |points: &[(f32, f32)]| {
            let points = points.iter().map(|(x, y)| at(*x, *y)).collect();
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
        };
        match self {
            Self::Library => {
                for (x, y) in [(-0.5, -0.5), (0.5, -0.5), (-0.5, 0.5), (0.5, 0.5)] {
                    let tile = Rect::from_center_size(at(x, y), Vec2::splat(unit * 0.72));
                    painter.rect_filled(tile, 2.0, color);
                }
            }
            Self::Store => {
                line(&[
                    (-0.75, -0.3),
                    (0.75, -0.3),
                    (0.62, 0.85),
                    (-0.62, 0.85),
                    (-0.75, -0.3),
                ]);
                line(&[(-0.38, -0.3), (-0.3, -0.8), (0.3, -0.8), (0.38, -0.3)]);
            }
            Self::Download => {
                line(&[(0.0, -0.85), (0.0, 0.35)]);
                line(&[(-0.45, -0.08), (0.0, 0.37), (0.45, -0.08)]);
                line(&[(-0.8, 0.45), (-0.8, 0.85), (0.8, 0.85), (0.8, 0.45)]);
            }
            Self::Friends => {
                painter.circle_stroke(at(0.0, -0.4), unit * 0.36, stroke);
                line(&[
                    (-0.75, 0.8),
                    (-0.55, 0.35),
                    (0.0, 0.2),
                    (0.55, 0.35),
                    (0.75, 0.8),
                ]);
            }
            Self::Search => {
                painter.circle_stroke(at(-0.15, -0.15), unit * 0.55, stroke);
                line(&[(0.26, 0.26), (0.8, 0.8)]);
            }
            Self::Play => solid(&[(-0.5, -0.8), (0.8, 0.0), (-0.5, 0.8)]),
            Self::Pause => {
                for x in [-0.4, 0.4] {
                    let bar = Rect::from_center_size(at(x, 0.0), vec2(0.36, 1.5) * unit);
                    painter.rect_filled(bar, 1.0, color);
                }
            }
            Self::Back => line(&[(0.3, -0.7), (-0.4, 0.0), (0.3, 0.7)]),
            Self::Next => line(&[(-0.3, -0.7), (0.4, 0.0), (-0.3, 0.7)]),
            Self::Up => line(&[(-0.7, 0.35), (0.0, -0.4), (0.7, 0.35)]),
            Self::Down => line(&[(-0.7, -0.35), (0.0, 0.4), (0.7, -0.35)]),
            Self::Stop => {
                painter.rect_filled(
                    Rect::from_center_size(center, Vec2::splat(size * 0.75)),
                    2.0,
                    color,
                );
            }
        }
    }
}

/// Makes a painted area behave like a button for keyboards and screen readers.
pub fn clickable(response: Response, label: &str) -> Response {
    let enabled = response.enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Slows down towards the end.
fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// From 0 to 1 while the pointer or the keyboard is on something, and back.
pub fn glow(ui: &Ui, response: &Response) -> f32 {
    let on = response.enabled() && (response.hovered() || response.has_focus());
    let id = response.id.with("glow");
    ui.ctx().animate_bool_with_easing(id, on, ease)
}

/// From 0 to 1 after `key` has changed, for content that has just appeared.
pub fn entrance(ui: &Ui, id: Id, key: impl std::hash::Hash + std::fmt::Debug) -> f32 {
    const SECONDS: f64 = 0.24;
    if !theme::motion() {
        return 1.0;
    }
    let key = Id::unique(key);
    let now = ui.input(|input| input.time);
    let since = ui.data_mut(|data| {
        let known: &mut (Id, f64) = data.get_temp_mut_or_insert_with(id, || (key, now));
        if known.0 != key {
            *known = (key, now);
        }
        known.1
    });
    let t = ((now - since) / SECONDS) as f32;
    if t < 1.0 {
        ui.ctx().request_repaint();
    }
    // Never quite empty, which would look like flickering.
    0.2 + 0.8 * ease(t)
}

/// A place where something is still being loaded, with light passing over it.
pub fn skeleton(ui: &Ui, rect: Rect, radius: impl Into<CornerRadius>) {
    let mut color = RAISED;
    if theme::motion() && ui.is_rect_visible(rect) {
        let time = ui.input(|input| input.time);
        let place = f64::from(rect.center().x + rect.center().y) / 420.0;
        let wave = ((time * 2.6 - place).sin() * 0.5 + 0.5) as f32;
        color = theme::SURFACE.lerp_to_gamma(theme::HOVERED, 0.15 + wave * 0.55);
        let pause = std::time::Duration::from_millis(33);
        ui.ctx().request_repaint_after(pause);
    }
    ui.painter().rect_filled(rect, radius, color);
}

/// Placeholders for a grid that is still being loaded.
pub fn skeleton_grid(ui: &mut Ui, min_width: f32, height: impl Fn(f32) -> f32) {
    const COUNT: usize = 24;
    tile_grid(ui, COUNT, min_width, height, |ui, _, rect| {
        skeleton(ui, rect, RADIUS);
    });
}

/// A switch with a label. Returns whether it was changed.
pub fn toggle(ui: &mut Ui, on: &mut bool, label: &str, hint: &str) -> bool {
    let width = ui.available_width().min(620.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 36.0), Sense::click());
    let enabled = response.enabled();
    let state = *on;
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, state, label));
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if response.clicked() {
        *on = !*on;
    }
    let hover = glow(ui, &response);
    let on_part = ui
        .ctx()
        .animate_bool_with_easing(response.id.with("on"), *on, ease);
    let track = Rect::from_center_size(pos2(rect.left() + 21.0, rect.center().y), vec2(42.0, 22.0));
    let off = theme::HOVERED.lerp_to_gamma(Color32::WHITE, hover * 0.1);
    let fill = off.lerp_to_gamma(theme::accent_fill(), on_part);
    ui.painter().rect_filled(track, 11.0, fill);
    let knob = pos2(track.left() + 11.0 + on_part * 20.0, track.center().y);
    ui.painter()
        .circle_filled(knob, 7.5 + hover, Color32::WHITE);
    focus_ring(ui, &response, track, 11.0);
    ui.painter().text(
        pos2(track.right() + 12.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        theme::body(14.5),
        TEXT,
    );
    let changed = response.clicked();
    if !hint.is_empty() {
        response.on_hover_text(hint);
    }
    changed
}

/// A filled button with an icon.
pub fn icon_button(ui: &mut Ui, icon: Icon, label: &str, fill: Color32, height: f32) -> Response {
    let font = theme::strong(if height > 40.0 { 17.0 } else { 14.5 });
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::WHITE);
    let icon_size = height * 0.36;
    let padding = height * 0.45;
    let gap = if label.is_empty() { 0.0 } else { 10.0 };
    let width = padding * 2.0 + icon_size + gap + text.size().x;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let response = clickable(response, label);
    let fill = if !ui.is_enabled() {
        RAISED
    } else {
        fill.lerp_to_gamma(Color32::WHITE, glow(ui, &response) * 0.14)
    };
    let pressed = response.is_pointer_button_down_on();
    let shape = if pressed { rect.shrink(1.5) } else { rect };
    ui.painter().rect_filled(shape, 8.0, fill);
    focus_ring(ui, &response, rect, 8.0);
    let icon_center = pos2(rect.left() + padding + icon_size / 2.0, rect.center().y);
    let color = if ui.is_enabled() {
        Color32::WHITE
    } else {
        MUTED
    };
    icon.paint(ui.painter(), icon_center, icon_size, color);
    let text_at = pos2(
        icon_center.x + icon_size / 2.0 + gap,
        rect.center().y - text.size().y / 2.0,
    );
    ui.painter()
        .galley_with_override_text_color(text_at, text, color);
    response
}

/// Round button on top of a picture.
pub fn round_button(ui: &Ui, id: Id, center: Pos2, icon: Icon, label: &str, fill: Color32) -> bool {
    let radius = 20.0;
    let rect = Rect::from_center_size(center, Vec2::splat(radius * 2.0));
    let response = clickable(ui.interact(rect, id, Sense::click()), label).on_hover_text(label);
    let hover = glow(ui, &response);
    let fill = fill.lerp_to_gamma(Color32::WHITE, hover * 0.14);
    let shown = entrance(ui, id.with("entrance"), "shown");
    ui.painter()
        .circle_filled(center, (radius + hover * 2.0) * (0.7 + shown * 0.3), fill);
    focus_ring(ui, &response, rect, radius);
    icon.paint(ui.painter(), center, 15.0, Color32::WHITE);
    response.clicked()
}

fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: f32) {
    if response.has_focus() {
        let stroke = Stroke::new(2.0, TEXT);
        ui.painter()
            .rect_stroke(rect, radius, stroke, StrokeKind::Outside);
    }
}

/// Toggle in the shape of a pill.
pub fn chip(ui: &mut Ui, selected: bool, label: &str, hint: &str) -> bool {
    let fill = if selected {
        theme::accent_fill()
    } else {
        RAISED
    };
    let button = egui::Button::new(egui::RichText::new(label).color(TEXT))
        .fill(fill)
        .corner_radius(16);
    ui.add(button).on_hover_text(hint).clicked()
}

/// Text field with a magnifier. Returns the field's response.
pub fn search_field(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response {
    let frame = egui::Frame::new()
        .fill(theme::SURFACE)
        .stroke(Stroke::new(1.0, RAISED))
        .corner_radius(18)
        .inner_margin(egui::Margin::symmetric(14, 3));
    let size = vec2(width, 38.0);
    // Always from left to right, also inside a right-aligned header.
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        frame
            .show(ui, |ui| {
                let (icon, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                Icon::Search.paint(ui.painter(), icon.center(), 15.0, MUTED);
                let input = egui::TextEdit::singleline(text)
                    .hint_text(hint)
                    .frame(egui::Frame::NONE)
                    .align(egui::Align2::LEFT_CENTER)
                    .desired_width(width - 54.0);
                ui.add(input)
            })
            .inner
    })
    .inner
}

/// A filled button with centred text and a fixed size.
pub fn wide_button(ui: &mut Ui, label: &str, size: Vec2) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = clickable(response, label);
    let fill = theme::accent_fill().lerp_to_gamma(Color32::WHITE, glow(ui, &response) * 0.14);
    ui.painter().rect_filled(rect, 8.0, fill);
    focus_ring(ui, &response, rect, 8.0);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        theme::strong(15.0),
        Color32::WHITE,
    );
    response
}

/// Lays out `count` tiles of equal size and calls `paint` for the visible ones.
///
/// Tiles are at least `min_width` wide. `height` turns the actual width into a height.
pub fn tile_grid(
    ui: &mut Ui,
    count: usize,
    min_width: f32,
    height: impl Fn(f32) -> f32,
    mut paint: impl FnMut(&mut Ui, usize, Rect),
) {
    const GAP: f32 = 16.0;
    let available = ui.available_width();
    let columns = (((available + GAP) / (min_width + GAP)).floor() as usize).max(1);
    let width = (available - GAP * (columns - 1) as f32) / columns as f32;
    let size = vec2(width, height(width));
    for start in (0..count).step_by(columns) {
        let (row, _) = ui.allocate_exact_size(vec2(available, size.y), Sense::hover());
        if ui.is_rect_visible(row) {
            for column in 0..columns.min(count - start) {
                let left = row.left() + column as f32 * (width + GAP);
                let rect = Rect::from_min_size(pos2(left, row.top()), size);
                paint(ui, start + column, rect);
            }
        }
        ui.add_space(GAP - ui.spacing().item_spacing.y);
    }
}

/// Click handling and highlighting for a tile whose picture covers `rect`.
pub fn tile(ui: &Ui, id: Id, rect: Rect, label: &str) -> Response {
    clickable(ui.interact(rect, id, Sense::click()), label)
}

pub fn highlight(ui: &Ui, response: &Response, rect: Rect) {
    let shown = glow(ui, response);
    if shown > 0.0 {
        for (distance, strength) in [(5.0, 0.10), (3.0, 0.20)] {
            let stroke = Stroke::new(2.0, theme::accent().gamma_multiply(shown * strength));
            let radius = f32::from(RADIUS) + distance;
            ui.painter()
                .rect_stroke(rect.expand(distance), radius, stroke, StrokeKind::Middle);
        }
        let stroke = Stroke::new(2.0, theme::accent().gamma_multiply(shown));
        ui.painter()
            .rect_stroke(rect, RADIUS, stroke, StrokeKind::Outside);
    }
}

/// One line of text, shortened with an ellipsis if necessary.
pub fn text_line(ui: &Ui, at: Pos2, width: f32, text: &str, font: egui::FontId, color: Color32) {
    theme::notice_script(text);
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    ui.painter().galley(at, galley, color);
}

/// Darkens a picture towards the bottom so that text on it is readable.
pub fn fade(painter: &Painter, rect: Rect, color: Color32) {
    let clear = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 0);
    let mut mesh = Mesh::default();
    for (corner, color) in [
        (rect.left_top(), clear),
        (rect.right_top(), clear),
        (rect.right_bottom(), color),
        (rect.left_bottom(), color),
    ] {
        mesh.colored_vertex(corner, color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(mesh);
}

/// Paints a small label with a background, its left top corner at `at`. Returns its size.
pub fn badge(painter: &Painter, at: Pos2, text: &str, fill: Color32) -> Vec2 {
    let galley = painter.layout_no_wrap(text.to_owned(), theme::strong(12.5), Color32::WHITE);
    let size = galley.size() + vec2(12.0, 4.0);
    painter.rect_filled(Rect::from_min_size(at, size), 5.0, fill);
    painter.galley(at + vec2(6.0, 2.0), galley, Color32::WHITE);
    size
}

/// Paints discount, old and new price in a row that starts at `at`.
pub fn price(ui: &Ui, at: Pos2, price: &Price, size: f32) {
    let painter = ui.painter();
    let mut at = at;
    if price.discount > 0 {
        let text = format!("-{}%", price.discount);
        at.x += badge(painter, at, &text, theme::PLAY).x + 8.0;
    }
    let baseline = at.y + 11.0;
    if let Some(original) = &price.original {
        let area = painter.text(
            pos2(at.x, baseline),
            Align2::LEFT_CENTER,
            original,
            theme::body(size - 1.5),
            MUTED,
        );
        painter.hline(
            area.x_range(),
            area.center().y + 1.0,
            Stroke::new(1.0, MUTED),
        );
        at.x = area.right() + 8.0;
    }
    painter.text(
        pos2(at.x, baseline),
        Align2::LEFT_CENTER,
        &price.current,
        theme::strong(size),
        TEXT,
    );
}

/// A centred message for pages without content.
pub fn empty_state(ui: &mut Ui, icon: Icon, headline: &str, hint: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.28).max(24.0));
        let (area, _) = ui.allocate_exact_size(Vec2::splat(72.0), Sense::hover());
        ui.painter()
            .circle_filled(area.center(), 36.0, theme::SURFACE);
        icon.paint(ui.painter(), area.center(), 30.0, theme::accent());
        ui.add_space(6.0);
        ui.label(theme::title(headline, 20.0));
        ui.label(theme::muted(hint));
    });
}

/// Rounded only at the top, for pictures above text.
pub fn top_corners() -> CornerRadius {
    CornerRadius {
        nw: RADIUS,
        ne: RADIUS,
        sw: 0,
        se: 0,
    }
}

/// Name of a page in the navigation, underlined when it is open.
pub fn tab(ui: &mut Ui, label: &str, selected: bool, count: usize) -> bool {
    let font = theme::strong(15.0);
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let badge_width = if count > 0 { 30.0 } else { 0.0 };
    let size = vec2(text.size().x + badge_width + 20.0, 40.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = clickable(response, label);
    let color = if selected {
        TEXT
    } else {
        MUTED.lerp_to_gamma(TEXT, glow(ui, &response))
    };
    let at = pos2(rect.left() + 10.0, rect.center().y - text.size().y / 2.0);
    let badge_at = pos2(at.x + text.size().x + 6.0, rect.center().y - 10.0);
    ui.painter().galley(at, text, color);
    if count > 0 {
        let count = count.min(99).to_string();
        badge(ui.painter(), badge_at, &count, theme::accent_fill());
    }
    if selected {
        // One line for all tabs, which glides to the selected one.
        let glide = |name: &str, target: f32| {
            let time = if theme::motion() { 0.18 } else { 0.0 };
            let id = Id::unique(("selected tab", name));
            ui.ctx().animate_value_with_time(id, target, time)
        };
        let left = glide("left", rect.left() + 10.0);
        let right = glide("right", rect.right() - 10.0);
        let line = Rect::from_min_max(pos2(left, rect.bottom() - 3.0), pos2(right, rect.bottom()));
        ui.painter().rect_filled(line, 1.5, theme::accent());
    }
    focus_ring(ui, &response, rect, 6.0);
    response.clicked()
}

/// A bar that fills the rest of the line.
pub fn progress(ui: &mut Ui, fraction: f32, color: Color32, height: f32) {
    let size = vec2(ui.available_width(), height);
    let (track, response) = ui.allocate_exact_size(size, Sense::hover());
    let time = if theme::motion() { 0.4 } else { 0.0 };
    let shown = ui
        .ctx()
        .animate_value_with_time(response.id, fraction.clamp(0.0, 1.0), time);
    ui.painter().rect_filled(track, height / 2.0, RAISED);
    let filled = track.with_max_x(track.left() + track.width() * shown);
    ui.painter().rect_filled(filled, height / 2.0, color);
}

/// Text in a coloured outline.
pub fn outlined(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let text = ui
        .painter()
        .layout_no_wrap(text.to_owned(), theme::strong(12.5), color);
    let size = text.size() + vec2(20.0, 10.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let radius = size.y / 2.0;
    ui.painter()
        .rect_filled(rect, radius, color.gamma_multiply(0.12));
    let stroke = Stroke::new(1.0, color.gamma_multiply(0.6));
    ui.painter()
        .rect_stroke(rect, radius, stroke, StrokeKind::Inside);
    ui.painter().galley(rect.min + vec2(10.0, 5.0), text, color);
    response
}

/// The first letter of a name in a circle.
pub fn initial(painter: &Painter, center: Pos2, radius: f32, name: &str, fill: Color32) {
    painter.circle_filled(center, radius, fill);
    let letter = name.chars().next();
    painter.text(
        center,
        Align2::CENTER_CENTER,
        letter
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default(),
        theme::strong(radius * 0.95),
        Color32::WHITE,
    );
}

/// A picture for something that has none: its first letter on a coloured surface.
pub fn emblem(ui: &Ui, rect: Rect, radius: impl Into<CornerRadius>, name: &str) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    // Always the same colour for a name.
    let sum: usize = name.bytes().map(usize::from).sum();
    let color = theme::ACCENTS[sum % theme::ACCENTS.len()].2;
    let color = color.lerp_to_gamma(theme::BACKGROUND, 0.25);
    ui.painter().rect_filled(rect, radius, color);
    let letter = name.chars().next().map(|c| c.to_uppercase().to_string());
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        letter.unwrap_or_default(),
        theme::strong(rect.size().min_elem() * 0.55),
        Color32::from_white_alpha(220),
    );
}

/// Toggles whether something is a favorite. Returns whether it was clicked.
pub fn star(ui: &mut Ui, selected: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::click());
    let label = if selected {
        "Remove from favorites"
    } else {
        "Add to favorites"
    };
    let response = clickable(response, label).on_hover_text(label);
    let hover = glow(ui, &response);
    let fill = RAISED.lerp_to_gamma(theme::HOVERED, hover);
    ui.painter().rect_filled(rect, 8.0, fill);
    let chosen = ui.ctx().animate_bool(response.id.with("chosen"), selected);
    // Grows for a moment while it changes.
    let scale = 1.0 + hover * 0.08 + (chosen * std::f32::consts::PI).sin() * 0.35;
    let point = |index: usize| {
        let radius = if index.is_multiple_of(2) { 10.0 } else { 4.4 } * scale;
        let angle = std::f32::consts::PI * (index as f32 / 5.0 - 0.5);
        rect.center() + vec2(angle.cos(), angle.sin()) * radius
    };
    if selected {
        // Not convex, so it is put together from triangles.
        let mut mesh = Mesh::default();
        mesh.colored_vertex(rect.center(), theme::WARNING);
        for index in 0..10 {
            mesh.colored_vertex(point(index), theme::WARNING);
            mesh.add_triangle(0, index as u32 + 1, (index as u32 + 1) % 10 + 1);
        }
        ui.painter().add(mesh);
    } else {
        let points = (0..10).map(point).collect();
        ui.painter()
            .add(Shape::closed_line(points, Stroke::new(1.6, TEXT)));
    }
    focus_ring(ui, &response, rect, 8.0);
    response.clicked()
}

/// RustySteam's own mark: a gear with a play symbol.
pub fn logo(painter: &Painter, area: Rect) {
    let size = [LOGO_SIZE; 2];
    let id = Id::unique("logo");
    let context = painter.ctx();
    let known = context.data(|data| data.get_temp::<egui::TextureHandle>(id));
    let texture = known.unwrap_or_else(|| {
        let picture = egui::ColorImage::from_rgba_unmultiplied(size, &logo_pixels());
        let texture = context.load_texture("logo", picture, egui::TextureOptions::LINEAR);
        context.data_mut(|data| data.insert_temp(id, texture.clone()));
        texture
    });
    let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    painter.image(texture.id(), area, uv, Color32::WHITE);
}

pub const LOGO_SIZE: usize = 64;

/// The mark as RGBA, also for the window and the tray.
pub fn logo_pixels() -> Vec<u8> {
    /// Samples per pixel and axis, for smooth edges.
    const SAMPLES: usize = 4;
    const GEAR: [f32; 3] = [222.0, 98.0, 48.0];
    const SYMBOL: [f32; 3] = [255.0, 244.0, 234.0];
    let mut pixels = Vec::with_capacity(LOGO_SIZE * LOGO_SIZE * 4);
    for index in 0..LOGO_SIZE * LOGO_SIZE {
        let mut color = [0.0; 3];
        let mut covered = 0.0;
        for sample in 0..SAMPLES * SAMPLES {
            let position = |pixel: usize, sample: usize| {
                let pixel = pixel as f32 + (sample as f32 + 0.5) / SAMPLES as f32;
                pixel / LOGO_SIZE as f32 * 2.0 - 1.0
            };
            let x = position(index % LOGO_SIZE, sample % SAMPLES);
            let y = position(index / LOGO_SIZE, sample / SAMPLES);
            let tooth = (y.atan2(x) * 10.0).cos() > 0.0;
            if x.hypot(y) > if tooth { 0.98 } else { 0.84 } {
                continue;
            }
            let symbol = x > -0.28 && y.abs() < (0.5 - x) * 0.6;
            let source = if symbol { SYMBOL } else { GEAR };
            for (sum, part) in color.iter_mut().zip(source) {
                *sum += part;
            }
            covered += 1.0;
        }
        let alpha = covered / (SAMPLES * SAMPLES) as f32 * 255.0;
        pixels.extend(color.map(|sum| (sum / f32::max(covered, 1.0)) as u8));
        pixels.push(alpha as u8);
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_logo_is_round_with_a_light_symbol() {
        let pixels = logo_pixels();
        assert_eq!(pixels.len(), LOGO_SIZE * LOGO_SIZE * 4);
        assert_eq!(pixels[3], 0, "transparent corner");
        let center = (LOGO_SIZE / 2 * LOGO_SIZE + LOGO_SIZE / 2) * 4;
        assert_eq!(pixels[center..center + 4], [255, 244, 234, 255]);
    }
}
