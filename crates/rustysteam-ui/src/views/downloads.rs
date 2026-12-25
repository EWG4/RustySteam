use super::{format_age, format_bytes, format_duration};
use crate::images::{Images, app_artwork};
use crate::state::{State, Tab};
use crate::theme::{self, BAD, GOOD, MUTED, PLAY, RAISED, WARNING};
use crate::widgets::{self, Icon};
use eframe::egui::{self, Color32, ScrollArea, Sense, Shape, Stroke, Ui, pos2, vec2};
use rustysteam_app::backend::{Command, DownloadStatus, DownloadUpdate};
use rustysteam_cdn::Phase;
use rustysteam_cdn::engine::MAX_CONCURRENCY;
use rustysteam_store::{Artwork, ArtworkKind};

const MEGABYTE: u64 = 1_000_000;

pub fn show(ui: &mut Ui, state: &mut State, images: &mut Images) {
    ui.horizontal(|ui| {
        ui.heading("Downloads");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            limits(ui, state);
        });
    });
    ui.add_space(6.0);
    all_at_once(ui, state);
    if state.downloads.is_empty() && state.settings.history.is_empty() {
        let hint = "Open a game you own and choose Install.";
        widgets::empty_state(ui, Icon::Download, "No downloads", hint);
        ui.vertical_centered(|ui| {
            if ui.button("Go to the library").clicked() {
                state.go_to = Some(Tab::Library);
            }
        });
        return;
    }

    // Taken out so that the cards can change the rest of the state.
    let mut downloads = std::mem::take(&mut state.downloads);
    let mut removed = None;
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        let waiting = |item: &DownloadUpdate| item.status == DownloadStatus::Waiting;
        for item in downloads.iter().filter(|item| !waiting(item)) {
            if card(ui, state, images, item, None) {
                removed = Some(item.app_id);
            }
        }
        let queue: Vec<_> = downloads.iter().filter(|item| waiting(item)).collect();
        if !queue.is_empty() {
            ui.add_space(4.0);
            ui.label(theme::title(format!("Up next ({})", queue.len()), 17.0));
            for (index, item) in queue.iter().enumerate() {
                card(ui, state, images, item, Some((index, queue.len())));
            }
        }
        history(ui, state);
    });
    downloads.retain(|item| Some(item.app_id) != removed);
    state.downloads = downloads;
}

/// Buttons for everything that is running or could be updated.
fn all_at_once(ui: &mut Ui, state: &mut State) {
    let running = state.downloads.iter();
    let running = running.filter(|item| item.status == DownloadStatus::Running);
    let running: Vec<_> = running
        .map(|item| (item.app_id, item.progress.phase == Phase::Paused))
        .collect();
    let outdated = state.outdated();
    if running.is_empty() && outdated.is_empty() {
        return;
    }
    ui.horizontal(|ui| {
        if !outdated.is_empty() {
            let label = format!("Update all ({})", outdated.len());
            let button =
                widgets::icon_button(ui, Icon::Download, &label, theme::accent_fill(), 34.0);
            if button.clicked() {
                for app_id in outdated {
                    state.enqueue(app_id, None);
                }
            }
        }
        for (paused, icon, label) in [
            (true, Icon::Pause, "Pause all"),
            (false, Icon::Play, "Resume all"),
        ] {
            let affected = || running.iter().filter(|(_, is_paused)| *is_paused != paused);
            if affected().next().is_some()
                && widgets::icon_button(ui, icon, label, RAISED, 34.0).clicked()
            {
                for (app_id, _) in affected() {
                    let app_id = *app_id;
                    state.send(Command::PauseDownload { app_id, paused });
                }
            }
        }
    });
    ui.add_space(4.0);
}

/// Parallel transfers and bandwidth.
pub fn limits(ui: &mut Ui, state: &mut State) {
    let settings = &mut state.settings;
    let mut megabytes = settings.bandwidth / MEGABYTE;
    let limit = egui::DragValue::new(&mut megabytes)
        .range(0..=1000)
        .speed(0.5)
        .custom_formatter(|value, _| match value as u64 {
            0 => "Unlimited".to_owned(),
            value => format!("{value} MB/s"),
        });
    let hint = "Bandwidth limit. Drag, or click to type. 0 means unlimited.";
    let mut changed = ui.add(limit).on_hover_text(hint).changed();
    ui.label(theme::muted("Limit"));
    let slider = egui::Slider::new(&mut settings.concurrency, 1..=MAX_CONCURRENCY);
    let hint = "How many pieces are downloaded at the same time";
    changed |= ui.add(slider).on_hover_text(hint).changed();
    ui.label(theme::muted("Parallel transfers"));
    if changed {
        settings.bandwidth = megabytes * MEGABYTE;
        let (concurrency, bandwidth) = (settings.concurrency, settings.bandwidth);
        state.settings_changed = true;
        state.send(Command::SetLimits {
            concurrency,
            bandwidth,
        });
    }
}

/// Returns whether the entry is to be removed. `place` is set for waiting downloads.
fn card(
    ui: &mut Ui,
    state: &mut State,
    images: &mut Images,
    item: &DownloadUpdate,
    place: Option<(usize, usize)>,
) -> bool {
    let mut remove = false;
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            let size = if place.is_some() {
                vec2(107.0, 50.0)
            } else {
                vec2(172.0, 80.0)
            };
            let (picture, response) = ui.allocate_exact_size(size, Sense::click());
            images.paint(
                ui,
                picture,
                &artwork(state, item.app_id),
                6,
                Color32::WHITE,
                &item.name,
            );
            if widgets::clickable(response, &item.name).clicked() {
                state.show_app(item.app_id);
                state.go_to = None;
            }
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(theme::title(&item.name, 17.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        remove = buttons(ui, state, item, place);
                    });
                });
                status(ui, state, item);
            });
        });
        if item.status == DownloadStatus::Running {
            graph(ui, state, item);
        }
    });
    remove
}

fn artwork(state: &State, app_id: u32) -> Vec<Artwork> {
    let hero = state.owned_app(app_id).and_then(|app| app.hero.as_deref());
    vec![
        app_artwork(app_id, ArtworkKind::Header, None),
        app_artwork(app_id, ArtworkKind::Hero, hero),
    ]
}

fn buttons(
    ui: &mut Ui,
    state: &mut State,
    item: &DownloadUpdate,
    place: Option<(usize, usize)>,
) -> bool {
    let app_id = item.app_id;
    if item.status.is_active() {
        let hint = "What has been downloaded is kept";
        if ui.button("Cancel").on_hover_text(hint).clicked() {
            state.send(Command::StopDownload { app_id });
        }
        if let Some((index, count)) = place {
            for (icon, label, earlier, enabled) in [
                (Icon::Down, "Later", false, index + 1 < count),
                (Icon::Up, "Earlier", true, index > 0),
            ] {
                ui.add_enabled_ui(enabled, |ui| {
                    let button = widgets::icon_button(ui, icon, "", RAISED, 32.0);
                    if button.on_hover_text(label).clicked() {
                        state.send(Command::ShiftDownload { app_id, earlier });
                    }
                });
            }
            return false;
        }
        let running = item.status == DownloadStatus::Running;
        let paused = running && item.progress.phase == Phase::Paused;
        ui.add_enabled_ui(running, |ui| {
            let (icon, label, fill) = if paused {
                (Icon::Play, "Resume", theme::accent_fill())
            } else {
                (Icon::Pause, "Pause", RAISED)
            };
            if widgets::icon_button(ui, icon, label, fill, 34.0).clicked() {
                let paused = !paused;
                state.send(Command::PauseDownload { app_id, paused });
            }
        });
        return false;
    }
    let remove = ui.button("Remove from list").clicked();
    if matches!(item.status, DownloadStatus::Finished { .. }) {
        if widgets::icon_button(ui, Icon::Play, "Play", PLAY, 34.0).clicked() {
            state.play(app_id);
        }
    } else if widgets::icon_button(ui, Icon::Download, "Continue", theme::accent_fill(), 34.0)
        .clicked()
    {
        state.download(app_id, None);
    }
    remove
}

fn status(ui: &mut Ui, state: &State, item: &DownloadUpdate) {
    let progress = &item.progress;
    let (color, text) = match &item.status {
        DownloadStatus::Waiting if state.is_signed_in() => (MUTED, "Waiting".to_owned()),
        DownloadStatus::Waiting => (MUTED, "Waiting until you are signed in".to_owned()),
        DownloadStatus::Starting => (MUTED, "Fetching the file list".to_owned()),
        DownloadStatus::Retrying { attempt, delay } => {
            let delay = format_duration(*delay);
            (
                WARNING,
                format!("Connection problem. Attempt {attempt} starts in {delay}"),
            )
        }
        DownloadStatus::Failed(reason) => (BAD, reason.clone()),
        DownloadStatus::Finished { path } => (
            GOOD,
            format!("Verified and ready to play: {}", super::readable_path(path)),
        ),
        DownloadStatus::Stopped => (MUTED, "Stopped. Continue at any time.".to_owned()),
        DownloadStatus::Running => {
            let mut parts = vec![format!(
                "{} of {}",
                format_bytes(progress.bytes_done),
                format_bytes(progress.bytes_total)
            )];
            match progress.phase {
                Phase::Preparing => parts.push("checking existing files".into()),
                Phase::Paused => parts.push("paused".into()),
                Phase::Verifying => parts.push("verifying".into()),
                Phase::Downloading => {
                    if let Some(eta) = progress.eta {
                        parts.push(format!("{} left", format_duration(eta)));
                    }
                    parts.push(format!("{} transfers", progress.active));
                }
                Phase::Finished => {}
            }
            (MUTED, parts.join("  ·  "))
        }
    };
    let finished = matches!(item.status, DownloadStatus::Finished { .. });
    if progress.bytes_done > 0 && !finished {
        let paused = progress.phase == Phase::Paused || item.status == DownloadStatus::Stopped;
        let color = if paused { MUTED } else { theme::accent() };
        ui.horizontal(|ui| {
            let percent = format!("{:.0} %", progress.fraction() * 100.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(theme::title(percent, 14.0));
                widgets::progress(ui, progress.fraction(), color, 8.0);
            });
        });
    }
    ui.add(egui::Label::new(egui::RichText::new(text).color(color)).wrap());
    let mut ids = format!("App {}", item.app_id);
    if let Some(depot) = item.depot_id {
        ids += &format!("  ·  Depot {depot}");
    }
    if let Some(build) = item.build_id {
        ids += &format!("  ·  Build {build}");
    }
    ui.label(theme::muted(ids).size(12.0));
}

/// Current speeds, and how they have developed.
fn graph(ui: &mut Ui, state: &State, item: &DownloadUpdate) {
    ui.horizontal(|ui| {
        for (label, speed, color) in [
            ("Network", item.progress.speed, theme::accent()),
            ("Disk", item.progress.disk_speed, GOOD),
        ] {
            // Fixed width, so that nothing moves while the figures change.
            ui.allocate_ui(vec2(112.0, 40.0), |ui| {
                ui.set_width(112.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(egui::RichText::new(label).color(color).size(12.0));
                    let speed = format!("{:.1} MB/s", speed as f64 / MEGABYTE as f64);
                    ui.label(egui::RichText::new(speed).monospace().size(15.0));
                });
            });
        }
        let size = vec2(ui.available_width(), 44.0);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        ui.painter().rect_filled(rect, 6.0, theme::SIDEBAR);
        let Some(samples) = state.speeds.get(&item.app_id) else {
            return;
        };
        let peak = samples.iter().map(|(net, disk)| *net.max(disk)).max();
        let peak = peak.unwrap_or_default().max(1) as f32;
        let area = rect.shrink(5.0);
        let step = area.width() / samples.len().saturating_sub(1).max(1) as f32;
        // The area below the line, fading towards the bottom.
        let mut mesh = egui::Mesh::default();
        let strong = theme::accent().gamma_multiply(0.35);
        for (index, sample) in samples.iter().enumerate() {
            let x = area.left() + index as f32 * step;
            let top = area.bottom() - sample.0 as f32 / peak * area.height();
            mesh.colored_vertex(pos2(x, top), strong);
            mesh.colored_vertex(pos2(x, area.bottom()), Color32::TRANSPARENT);
            if index > 0 {
                let last = index as u32 * 2 + 1;
                mesh.add_triangle(last - 3, last - 2, last - 1);
                mesh.add_triangle(last - 2, last - 1, last);
            }
        }
        ui.painter().add(mesh);
        let curve = |value: fn(&(u64, u64)) -> u64, color| {
            let points = samples.iter().enumerate().map(|(index, sample)| {
                let height = value(sample) as f32 / peak * area.height();
                pos2(area.left() + index as f32 * step, area.bottom() - height)
            });
            ui.painter()
                .add(Shape::line(points.collect(), Stroke::new(1.6, color)));
        };
        curve(|sample| sample.1, GOOD.gamma_multiply(0.7));
        curve(|sample| sample.0, theme::accent());
    });
}

fn history(ui: &mut Ui, state: &mut State) {
    if state.settings.history.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(theme::title("Completed", 17.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Clear history").clicked() {
                state.settings.history.clear();
                state.settings_changed = true;
            }
        });
    });
    let mut opened = None;
    for entry in &state.settings.history {
        ui.horizontal(|ui| {
            let name = egui::Label::new(&entry.name).sense(Sense::click());
            if ui.add(name).clicked() {
                opened = Some(entry.app_id);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let when = format_age(entry.finished_at);
                ui.label(theme::muted(format!(
                    "{}  ·  {when}",
                    format_bytes(entry.size)
                )));
            });
        });
    }
    if let Some(app_id) = opened {
        state.show_app(app_id);
    }
}
