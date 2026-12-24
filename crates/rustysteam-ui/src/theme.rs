//! Colours, fonts and the overall style.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, RichText,
    Stroke, TextStyle, vec2,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub const BACKGROUND: Color32 = Color32::from_rgb(15, 20, 28);
pub const SIDEBAR: Color32 = Color32::from_rgb(11, 15, 21);
pub const SURFACE: Color32 = Color32::from_rgb(24, 31, 42);
pub const RAISED: Color32 = Color32::from_rgb(35, 45, 60);
pub const HOVERED: Color32 = Color32::from_rgb(46, 58, 77);
pub const TEXT: Color32 = Color32::from_rgb(232, 237, 244);
pub const MUTED: Color32 = Color32::from_rgb(152, 165, 184);
pub const PLAY: Color32 = Color32::from_rgb(45, 134, 74);
pub const GOOD: Color32 = Color32::from_rgb(104, 200, 136);
pub const WARNING: Color32 = Color32::from_rgb(232, 178, 88);
pub const BAD: Color32 = Color32::from_rgb(240, 120, 112);
pub const IN_GAME: Color32 = Color32::from_rgb(166, 210, 84);

pub const RADIUS: u8 = 10;

/// Colours to choose from: name, highlights, and the fill behind white text.
pub const ACCENTS: [(&str, Color32, Color32); 6] = [
    (
        "Blue",
        Color32::from_rgb(72, 176, 240),
        Color32::from_rgb(26, 112, 170),
    ),
    (
        "Violet",
        Color32::from_rgb(172, 146, 250),
        Color32::from_rgb(102, 78, 188),
    ),
    (
        "Teal",
        Color32::from_rgb(70, 204, 190),
        Color32::from_rgb(18, 118, 110),
    ),
    (
        "Orange",
        Color32::from_rgb(246, 158, 92),
        Color32::from_rgb(172, 82, 26),
    ),
    (
        "Pink",
        Color32::from_rgb(242, 134, 186),
        Color32::from_rgb(168, 56, 110),
    ),
    (
        "Green",
        Color32::from_rgb(126, 206, 116),
        Color32::from_rgb(48, 120, 48),
    ),
];

static ACCENT: AtomicUsize = AtomicUsize::new(0);
static MOTION: AtomicBool = AtomicBool::new(true);

/// The colour of highlights.
pub fn accent() -> Color32 {
    ACCENTS[ACCENT.load(Ordering::Relaxed) % ACCENTS.len()].1
}

/// Fill behind white text.
pub fn accent_fill() -> Color32 {
    ACCENTS[ACCENT.load(Ordering::Relaxed) % ACCENTS.len()].2
}

/// Whether things may move.
pub fn motion() -> bool {
    MOTION.load(Ordering::Relaxed)
}

/// Applies the colour and whether things may move.
pub fn set_appearance(context: &egui::Context, accent: usize, motion: bool) {
    ACCENT.store(accent, Ordering::Relaxed);
    MOTION.store(motion, Ordering::Relaxed);
    context.all_styles_mut(|style| {
        style.animation_time = if motion { 0.14 } else { 0.0 };
        colors(&mut style.visuals);
    });
}

fn colors(visuals: &mut egui::Visuals) {
    visuals.selection.bg_fill = accent_fill();
    visuals.widgets.active.bg_fill = accent_fill();
    visuals.widgets.active.weak_bg_fill = accent_fill();
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, accent());
}

/// Family for headings and names.
fn strong_family() -> FontFamily {
    FontFamily::Name("strong".into())
}

pub fn strong(size: f32) -> FontId {
    FontId::new(size, strong_family())
}

pub fn body(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn title(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(strong(size)).color(TEXT)
}

pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).color(MUTED)
}

/// A padded surface that groups related things.
pub fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(SURFACE)
        .corner_radius(RADIUS)
        .inner_margin(Margin::same(16))
}

/// Fonts of the operating system. They are only read, never distributed; without them the
/// built-in font is used.
const REGULAR: &[&str] = &[
    r"C:\Windows\Fonts\segoeui.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/System/Library/Fonts/Supplemental/Arial.ttf",
];
const STRONG: &[&str] = &[
    r"C:\Windows\Fonts\seguisb.ttf",
    r"C:\Windows\Fonts\segoeuib.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
    "/usr/share/fonts/noto/NotoSans-Bold.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
];

fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let mut add = |name: &str, candidates: &[&str]| {
        let data = candidates.iter().find_map(|path| std::fs::read(path).ok());
        if let Some(data) = data {
            let data = Arc::new(FontData::from_owned(data));
            fonts.font_data.insert(name.to_owned(), data);
            return true;
        }
        false
    };
    let has_regular = add("system", REGULAR);
    let has_strong = add("system strong", STRONG);
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    if has_regular {
        proportional.insert(0, "system".to_owned());
    }
    let mut strong = proportional.clone();
    if has_strong {
        strong.insert(0, "system strong".to_owned());
    }
    fonts.families.insert(strong_family(), strong);
    fonts
}

/// Fonts for Chinese, Japanese and Korean. They are large, so they are only loaded once such text
/// has turned up.
const EAST_ASIAN: &[&str] = &[
    r"C:\Windows\Fonts\msyh.ttc",
    r"C:\Windows\Fonts\malgun.ttf",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/System/Library/Fonts/PingFang.ttc",
    "/System/Library/Fonts/AppleSDGothicNeo.ttc",
];

static NEEDS_EAST_ASIAN: AtomicBool = AtomicBool::new(false);
static HAS_EAST_ASIAN: AtomicBool = AtomicBool::new(false);

fn is_east_asian(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(c, '\u{1100}'..='\u{11ff}' | '\u{2e80}'..='\u{9fff}' | '\u{ac00}'..='\u{d7ff}'
            | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}')
    })
}

/// To be called with text that somebody else has written.
pub fn notice_script(text: &str) {
    if !HAS_EAST_ASIAN.load(Ordering::Relaxed) && is_east_asian(text) {
        NEEDS_EAST_ASIAN.store(true, Ordering::Relaxed);
    }
}

/// Loads further fonts if they are needed by now. Call once per frame.
pub fn update_fonts(context: &egui::Context) {
    if !NEEDS_EAST_ASIAN.swap(false, Ordering::Relaxed)
        || HAS_EAST_ASIAN.swap(true, Ordering::Relaxed)
    {
        return;
    }
    let mut fonts = fonts();
    for path in EAST_ASIAN {
        if let Ok(data) = std::fs::read(path) {
            let data = Arc::new(FontData::from_owned(data));
            fonts.font_data.insert((*path).to_owned(), data);
            for family in fonts.families.values_mut() {
                family.push((*path).to_owned());
            }
        }
    }
    context.set_fonts(fonts);
}

pub fn apply(context: &egui::Context) {
    context.set_fonts(fonts());
    context.set_theme(egui::Theme::Dark);
    context.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, body(12.0)),
            (TextStyle::Body, body(14.5)),
            (TextStyle::Button, body(14.5)),
            (TextStyle::Heading, strong(24.0)),
            (TextStyle::Monospace, FontId::monospace(12.5)),
        ]
        .into();
        style.spacing.item_spacing = vec2(10.0, 8.0);
        style.spacing.button_padding = vec2(14.0, 7.0);
        style.spacing.interact_size.y = 32.0;
        style.spacing.scroll = egui::style::ScrollStyle {
            // Keeps the bar from covering content.
            floating_allocated_width: 12.0,
            ..egui::style::ScrollStyle::floating()
        };

        let visuals = &mut style.visuals;
        visuals.panel_fill = BACKGROUND;
        visuals.window_fill = SURFACE;
        visuals.extreme_bg_color = SIDEBAR;
        visuals.override_text_color = None;
        visuals.weak_text_color = Some(MUTED);
        visuals.selection.bg_fill = accent_fill();
        visuals.selection.stroke = Stroke::new(1.0, TEXT);
        let radius = CornerRadius::same(8);
        let widgets = &mut visuals.widgets;
        for (widget, fill) in [
            (&mut widgets.noninteractive, SURFACE),
            (&mut widgets.inactive, RAISED),
            (&mut widgets.hovered, HOVERED),
            (&mut widgets.active, accent_fill()),
            (&mut widgets.open, RAISED),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.corner_radius = radius;
            widget.fg_stroke = Stroke::new(1.0, TEXT);
            widget.bg_stroke = Stroke::NONE;
            widget.expansion = 0.0;
        }
        // The boxes of check marks; buttons use the weak fill.
        widgets.inactive.bg_fill = Color32::from_rgb(66, 82, 106);
        widgets.noninteractive.bg_stroke = Stroke::new(1.0, RAISED);
        widgets.hovered.bg_stroke = Stroke::new(1.0, accent());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_are_told_apart() {
        for text in ["星露谷", "도움", "ヘルプ", "mixed 中"] {
            assert!(is_east_asian(text), "{text}");
        }
        for text in ["Stardew", "Моя", "مرحبا", "“quotes” … ·"] {
            assert!(!is_east_asian(text), "{text}");
        }
    }
}
