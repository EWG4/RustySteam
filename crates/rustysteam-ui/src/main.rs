//! RustySteam, a desktop client for Steam.
//!
//! The window runs on the main thread and never blocks. Everything else happens on the
//! `rustysteam-app` runtime; the two sides exchange commands and events over bounded channels.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod demo;
mod images;
mod instance;
mod pick;
mod state;
mod theme;
mod tray;
mod views;
mod web;
mod widgets;

use anyhow::{Context, Result, bail};
use app::RustySteamApp;
use eframe::egui;
use instance::Instance;
use rustysteam_app::backend::WebPage;
use state::Tab;

const USAGE: &str = "\
Usage: rustysteam [OPTIONS]

Options:
  --tab <library|store|community|downloads|friends|settings>
                    Tab to open
  --section <name>  Section of the community: profile, notifications, inventory, offers,
                    market, points, hubs, screenshots, cloud or family. Together with --app:
                    workshop, guides, discussions, screenshots or artwork
  --app <id>        Open the page of a game
  --play <id>       Start a game
  --hidden          Start without showing the window
  --page <name>     Open one of Steam's pages in the window: profile, badges, inventory,
                    trades, market, points, notifications, chat, family, cloud or community
  --demo            Show sample data without signing in
  --log-json        Write log lines to stderr as JSON
  -h, --help        Show this text

If RustySteam is running already, it opens the place that was asked for.
RUST_LOG sets the log filter, for example RUST_LOG=rustysteam_cdn=debug.";

/// Where in the application to go.
#[derive(Default)]
pub struct Place {
    pub tab: Option<Tab>,
    pub section: Option<String>,
    pub app: Option<u32>,
    /// A game to start.
    pub play: Option<u32>,
    pub page: Option<WebPage>,
}

/// Reads what another copy has passed on. Anything that is not understood is ignored.
pub fn read_place(lines: &str) -> Option<Place> {
    let arguments = Arguments::parse(lines.lines().map(str::to_owned));
    arguments.ok().flatten().map(|arguments| arguments.place)
}

#[derive(Default)]
struct Arguments {
    log_json: bool,
    demo: bool,
    hidden: bool,
    place: Place,
}

impl Arguments {
    /// `None` means that help was requested.
    fn parse(mut arguments: impl Iterator<Item = String>) -> Result<Option<Self>> {
        let mut parsed = Self::default();
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "-h" | "--help" => return Ok(None),
                "--app" => {
                    let id = arguments.next().context("--app needs a value")?;
                    parsed.place.app = Some(id.parse().context("the app ID must be a number")?);
                }
                "--play" => {
                    let id = arguments.next().context("--play needs a value")?;
                    parsed.place.play = Some(id.parse().context("the app ID must be a number")?);
                }
                "--hidden" => parsed.hidden = true,
                "--demo" => parsed.demo = true,
                "--log-json" => parsed.log_json = true,
                "--tab" => {
                    let name = arguments.next().context("--tab needs a value")?;
                    parsed.place.tab = Some(Tab::from_name(&name).context("unknown tab")?);
                }
                "--section" => {
                    let name = arguments.next().context("--section needs a value")?;
                    parsed.place.section = Some(name);
                }
                "--page" => {
                    let name = arguments.next().context("--page needs a value")?;
                    parsed.place.page = Some(WebPage::from_name(&name).context("unknown page")?);
                }
                other => bail!("unknown option {other}\n\n{USAGE}"),
            }
        }
        Ok(Some(parsed))
    }
}

fn main() -> Result<()> {
    let passed_on: Vec<_> = std::env::args().skip(1).collect();
    let Some(arguments) = Arguments::parse(passed_on.iter().cloned())? else {
        println!("{USAGE}");
        return Ok(());
    };
    let logs = rustysteam_app::logging::init(arguments.log_json);
    let instance = if arguments.demo {
        None
    } else {
        match Instance::acquire(&rustysteam_app::settings::data_dir(), &passed_on.join("\n"))? {
            Some(instance) => Some(instance),
            // The running copy shows its window.
            None => return Ok(()),
        }
    };
    // Borrowed below: moving it into the closure would release the lock right after starting.
    let instance = &instance;
    let size = widgets::LOGO_SIZE as u32;
    let icon = egui::IconData {
        rgba: widgets::logo_pixels(),
        width: size,
        height: size,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RustySteam")
            // There must be a tray icon to bring it back.
            .with_visible(!(arguments.hidden && cfg!(any(windows, target_os = "macos"))))
            .with_icon(icon)
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([940.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        "rustysteam",
        options,
        Box::new(move |context| {
            if let Some(instance) = instance {
                let window = context.egui_ctx.clone();
                instance.watch(move || window.request_repaint());
            }
            let mut app = RustySteamApp::new(&context.egui_ctx, logs, arguments.demo)?;
            app.go(arguments.place);
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| anyhow::anyhow!("could not open the window: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Result<Option<Arguments>> {
        Arguments::parse(arguments.iter().map(|argument| argument.to_string()))
    }

    #[test]
    fn arguments_are_parsed() -> Result<()> {
        let parsed =
            parse(&["--tab", "downloads", "--log-json", "--demo", "--app", "620"])?.unwrap();
        assert!(parsed.log_json && parsed.demo);
        assert_eq!(
            (parsed.place.tab, parsed.place.app),
            (Some(Tab::Downloads), Some(620))
        );
        assert_eq!(read_place("--play\n7").unwrap().play, Some(7));
        assert!(parse(&["--hidden"])?.unwrap().hidden);
        let place = read_place(
            "--section
market
--page
badges",
        )
        .unwrap();
        assert_eq!(place.section.as_deref(), Some("market"));
        assert_eq!(place.page, Some(WebPage::Badges));
        assert!(
            read_place(
                "--page
https://evil.example"
            )
            .is_none()
        );
        assert!(parse(&["--help"])?.is_none());
        for bad in [
            &["--tab"][..],
            &["--tab", "x"],
            &["--password"],
            &["--app", "x"],
        ] {
            assert!(parse(bad).is_err());
        }
        Ok(())
    }
}
