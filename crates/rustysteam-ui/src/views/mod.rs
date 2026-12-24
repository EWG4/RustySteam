//! The content of each tab.

pub mod app_page;
pub mod auth;
pub mod community;
pub mod dialogs;
pub mod downloads;
pub mod friends;
pub mod groups;
pub mod library;
pub mod palette;
pub mod settings;
pub mod store;

use crate::images::Images;
use crate::state::State;
use crate::theme::{self, MUTED, RADIUS, SURFACE, TEXT};
use crate::widgets;
use eframe::egui::{Color32, Rect, Ui, pos2, vec2};
use rustysteam_app::backend::WebPage;
use rustysteam_store::{Artwork, NewsItem};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const PAYMENT_NOTE: &str = "Opens the official Steam website in your default browser. \
                                RustySteam never handles payment details.";
pub const BROWSER_NOTE: &str = "Opens the official Steam website in your default browser.";

/// Without the prefix that Windows puts in front of canonical paths.
pub fn readable_path(path: &Path) -> String {
    let text = path.display().to_string();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => rest.to_owned(),
        _ => text,
    }
}

/// Where cloud saves of a game are copied to. The name says when, so that nothing is overwritten.
pub fn backup_folder(game: &str) -> PathBuf {
    let plain = |c: char| {
        if c.is_alphanumeric() || " -_".contains(c) {
            c
        } else {
            '_'
        }
    };
    let name: String = game.chars().map(plain).collect();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let folder = rustysteam_app::settings::data_dir().join("cloud-saves");
    // A minute is precise enough, and keeps the text from changing all the time.
    folder.join(format!("{} {}", name.trim(), now / 60))
}

/// `12 h 5 min`, or minutes only for short times.
pub fn format_playtime(minutes: u64) -> String {
    match minutes {
        0..60 => format!("{minutes} min"),
        _ => format!("{} h {} min", minutes / 60, minutes % 60),
    }
}

/// Announcements side by side. They open in the browser.
pub fn news_cards(ui: &mut Ui, state: &mut State, images: &mut Images, news: &[NewsItem]) {
    const PICTURE: f32 = 92.0;
    let height = |_: f32| 192.0;
    ui.push_id("news", |ui| {
        widgets::tile_grid(ui, news.len(), 250.0, height, |ui, index, rect| {
            let item = &news[index];
            let response = widgets::tile(ui, ui.scope_id().with(&item.url), rect, &item.title);
            ui.painter().rect_filled(rect, RADIUS, SURFACE);
            let picture = rect.with_max_y(rect.top() + PICTURE);
            let mut artwork = Vec::new();
            artwork.extend(item.image.clone().map(|url| Artwork::Url(url, 460)));
            let header = rustysteam_store::ArtworkKind::Header;
            artwork.push(crate::images::app_artwork(item.app_id, header, None));
            let corners = widgets::top_corners();
            images.paint(ui, picture, &artwork, corners, Color32::WHITE, "");
            widgets::highlight(ui, &response, rect);
            let inner = Rect::from_min_max(
                pos2(rect.left() + 12.0, picture.bottom() + 8.0),
                rect.max - vec2(12.0, 11.0),
            );
            let name = format!(
                "{}  ·  {}",
                state.name_of(item.app_id),
                format_age(item.time)
            );
            let at = inner.min;
            widgets::text_line(ui, at, inner.width(), &name, theme::body(12.0), MUTED);
            let at = at + vec2(0.0, 18.0);
            widgets::text_line(
                ui,
                at,
                inner.width(),
                &item.title,
                theme::strong(14.0),
                TEXT,
            );
            let text = ui.painter().layout(
                item.excerpt.clone(),
                theme::body(12.5),
                MUTED,
                inner.width(),
            );
            let painter = ui.painter().with_clip_rect(inner.intersect(ui.clip_rect()));
            painter.galley(at + vec2(0.0, 22.0), text, MUTED);
            if response.on_hover_text(BROWSER_NOTE).clicked() {
                state.open_web(WebPage::News(item.url.clone()));
            }
        });
    });
}

/// `1.5 GB`, in the decimal units Steam uses as well.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 || value >= 99.95 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// `1 h 02 min`, `3 min 20 s`, `45 s`.
pub fn format_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, seconds) => format!("{seconds} s"),
        (0, minutes, seconds) => format!("{minutes} min {seconds:02} s"),
        (hours, minutes, _) => format!("{hours} h {minutes:02} min"),
    }
}

/// Age of a Unix timestamp. Relative times avoid having to know the time zone.
pub fn format_age(timestamp: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let age = now.saturating_sub(timestamp);
    let (count, unit) = match age {
        0..60 => return "just now".to_owned(),
        60..3_600 => (age / 60, "minute"),
        3_600..86_400 => (age / 3_600, "hour"),
        86_400..31_536_000 => (age / 86_400, "day"),
        _ => (age / 31_536_000, "year"),
    };
    format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws every page and dialog with sample data. Nothing is clicked.
    #[test]
    fn everything_can_be_drawn() {
        use crate::state::{Dialog, Tab};
        use eframe::egui;
        let context = egui::Context::default();
        crate::theme::apply(&context);
        let mut state = State::new(crate::demo::settings(), Default::default());
        crate::demo::fill(&mut state);
        let own = state.settings.own_games[0].clone();
        let mut images = Images::default();
        let mut frame = |draw: &mut dyn FnMut(&mut Ui, &mut Images)| {
            let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 820.0));
            for step in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(f64::from(step)),
                    ..Default::default()
                };
                let mut output = context.run_ui(input, |ui| draw(ui, &mut images));
                assert!(!output.shapes.is_empty());
                output.textures_delta.clear();
            }
        };
        let mut page = app_page::AppPageView::default();
        let mut library = library::LibraryView::default();
        for app in [None, Some(620), Some(own.id)] {
            state.open_app = app;
            frame(&mut |ui, images| library.show(ui, &mut state, images, &mut page));
        }
        state.open_app = None;
        let mut store = store::StoreView::default();
        frame(&mut |ui, images| store.show(ui, &mut state, images));
        let mut friends = friends::FriendsView::default();
        for chat in [None, Some(2)] {
            state.open_chat = chat;
            frame(&mut |ui, images| friends.show(ui, &mut state, images));
        }
        frame(&mut |ui, images| downloads::show(ui, &mut state, images));
        let mut settings = settings::SettingsView::default();
        frame(&mut |ui, _| settings.show(ui, &mut state));
        for name in [
            "profile",
            "notifications",
            "inventory",
            "offers",
            "market",
            "points",
            "hubs",
            "screenshots",
            "cloud",
            "family",
        ] {
            let mut view = community::CommunityView::default();
            assert!(view.go(&mut state, name, None), "{name}");
            frame(&mut |ui, images| view.show(ui, &mut state, images));
        }
        let added = Dialog::AddFriend {
            text: "1".into(),
            asked: Some("1".into()),
        };
        let versions = Dialog::Versions {
            app_id: 620,
            branch: None,
            without_dlc: Default::default(),
        };
        let install = Dialog::Install {
            app_id: 504230,
            library: None,
        };
        for dialog in [
            Dialog::OwnGame(own),
            added,
            versions,
            install,
            Dialog::Person(1),
            Dialog::RemoveFriend(1),
            Dialog::Shortcuts,
            Dialog::NeedsSteam { app_id: 620 },
        ] {
            state.dialog = Some(dialog);
            frame(&mut |ui, images| dialogs::show(ui.ctx(), &mut state, images));
            assert!(state.dialog.is_some(), "it stays until it is answered");
        }
        let mut palette = palette::Palette::default();
        palette.toggle();
        frame(&mut |ui, images| {
            assert!(palette.show(ui.ctx(), &state, images).is_none());
        });
        assert!(Tab::ALL.len() == 6 && palette.is_open());
    }

    #[test]
    fn numbers_are_readable() {
        for (bytes, text) in [
            (0, "0 B"),
            (999, "999 B"),
            (1_000, "1.0 KB"),
            (999_999, "1.0 MB"),
            (24_251_776, "24.3 MB"),
            (150_000_000, "150 MB"),
            (u64::MAX, "18446744 TB"),
        ] {
            assert_eq!(format_bytes(bytes), text);
        }
        for (seconds, text) in [(5, "5 s"), (200, "3 min 20 s"), (3_720, "1 h 02 min")] {
            assert_eq!(format_duration(Duration::from_secs(seconds)), text);
        }
        assert_eq!(format_age(u64::MAX), "just now");
        assert_eq!(format_playtime(59), "59 min");
        assert_eq!(format_playtime(125), "2 h 5 min");
        assert_eq!(readable_path(Path::new(r"\\?\C:\a")), r"C:\a");
    }
}
