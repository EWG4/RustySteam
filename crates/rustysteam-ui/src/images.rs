//! Artwork as textures: requested when first drawn, dropped when not drawn for a while.

use crate::theme;
use eframe::egui::{
    self, Align2, Color32, ColorImage, CornerRadius, Rect, TextureHandle, TextureOptions, Ui, pos2,
    vec2,
};
use rustysteam_app::backend::Backend;
use rustysteam_store::{Artwork, ArtworkKind, Picture};
use std::collections::HashMap;

/// Texture memory to stay below, if what is visible permits.
const BUDGET: usize = 96 << 20;

enum Slot {
    Loading,
    Missing,
    Ready(TextureHandle),
}

struct Entry {
    slot: Slot,
    last_used: u64,
}

#[derive(Default)]
pub struct Images {
    entries: HashMap<Artwork, Entry>,
    queue: Vec<Artwork>,
    frame: u64,
}

impl Images {
    /// Takes over finished pictures and passes on new requests. Call once per frame.
    pub fn update(&mut self, context: &egui::Context, backend: &mut Backend) {
        while let Ok((artwork, picture)) = backend.pictures.try_recv() {
            self.insert(context, artwork, picture);
        }
        let mut queue = std::mem::take(&mut self.queue).into_iter();
        for artwork in queue.by_ref() {
            if !backend.request_picture(artwork.clone()) {
                // Forgotten, so that it is requested again if it is still visible then.
                self.entries.remove(&artwork);
                break;
            }
        }
        for artwork in queue {
            self.entries.remove(&artwork);
        }
        self.evict();
        self.frame += 1;
    }

    /// `false` if there are requests to pass on.
    pub fn is_idle(&self) -> bool {
        self.queue.is_empty()
    }

    fn insert(&mut self, context: &egui::Context, artwork: Artwork, picture: Option<Picture>) {
        let slot = match picture {
            Some(picture) => {
                let size = [picture.width, picture.height];
                let image = ColorImage::from_rgba_unmultiplied(size, &picture.rgba);
                Slot::Ready(context.load_texture("artwork", image, TextureOptions::LINEAR))
            }
            None => Slot::Missing,
        };
        let last_used = self.frame;
        self.entries.insert(artwork, Entry { slot, last_used });
    }

    fn evict(&mut self) {
        let size = |entry: &Entry| match &entry.slot {
            Slot::Ready(texture) => texture.byte_size(),
            _ => 0,
        };
        let mut total: usize = self.entries.values().map(size).sum();
        if total <= BUDGET {
            return;
        }
        let mut unused: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.last_used + 1 < self.frame && size(entry) > 0)
            .map(|(artwork, entry)| (entry.last_used, size(entry), artwork.clone()))
            .collect();
        unused.sort_by_key(|(last_used, ..)| *last_used);
        for (_, size, artwork) in unused {
            if total <= BUDGET {
                break;
            }
            self.entries.remove(&artwork);
            total -= size;
        }
    }

    /// The texture, or `None` while loading. `Err` if there is no such picture.
    fn get(&mut self, artwork: &Artwork) -> Result<Option<TextureHandle>, ()> {
        let frame = self.frame;
        if let Some(entry) = self.entries.get_mut(artwork) {
            entry.last_used = frame;
            return match &entry.slot {
                Slot::Ready(texture) => Ok(Some(texture.clone())),
                Slot::Loading => Ok(None),
                Slot::Missing => Err(()),
            };
        }
        let entry = Entry {
            slot: Slot::Loading,
            last_used: frame,
        };
        self.entries.insert(artwork.clone(), entry);
        self.queue.push(artwork.clone());
        Ok(None)
    }

    /// Fills `rect` with the first of `candidates` that exists, cropped to fit. Until then, or
    /// without any, shows `fallback` on a plain surface.
    pub fn paint(
        &mut self,
        ui: &Ui,
        rect: Rect,
        candidates: &[Artwork],
        radius: impl Into<CornerRadius>,
        tint: Color32,
        fallback: &str,
    ) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        let radius = radius.into();
        for artwork in candidates {
            match self.get(artwork) {
                Ok(Some(texture)) => {
                    let uv = crop(texture.resolution_vec2(), rect.size());
                    egui::Image::from_texture(&texture)
                        .uv(uv)
                        .corner_radius(radius)
                        .tint(tint)
                        .paint_at(ui, rect);
                    return;
                }
                Ok(None) => break,
                Err(()) => {}
            }
        }
        ui.painter().rect_filled(rect, radius, theme::RAISED);
        if !fallback.is_empty() {
            let size = (rect.height() * 0.12).clamp(12.0, 18.0);
            let galley = ui.painter().layout(
                fallback.to_owned(),
                theme::strong(size),
                theme::MUTED,
                rect.width() - 16.0,
            );
            let position = Align2::CENTER_CENTER.align_size_within_rect(galley.size(), rect);
            let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
            painter.galley(position.min, galley, theme::MUTED);
        }
    }

    /// Paints the first of `candidates` that exists in full, centred in `rect`, on what is there.
    pub fn paint_over(&mut self, ui: &Ui, rect: Rect, candidates: &[Artwork]) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        for artwork in candidates {
            match self.get(artwork) {
                Ok(Some(texture)) => {
                    let size = texture.resolution_vec2();
                    let scale = (rect.width() / size.x).min(rect.height() / size.y);
                    let area = Rect::from_center_size(rect.center(), size * scale);
                    egui::Image::from_texture(&texture).paint_at(ui, area);
                    return;
                }
                Ok(None) => return,
                Err(()) => {}
            }
        }
    }

    /// Like [`Self::paint`], showing `preview` until `artwork` has been loaded.
    pub fn paint_preview(
        &mut self,
        ui: &Ui,
        rect: Rect,
        artwork: &Artwork,
        preview: &Artwork,
        radius: u8,
    ) {
        let shown = match self.get(artwork) {
            Ok(Some(_)) => artwork,
            _ => preview,
        };
        let shown = std::slice::from_ref(shown);
        self.paint(ui, rect, shown, radius, Color32::WHITE, "");
    }
}

/// The central part of a picture that has the proportions of `target`.
fn crop(picture: egui::Vec2, target: egui::Vec2) -> Rect {
    let scale = (target.x / picture.x).max(target.y / picture.y);
    let visible = vec2(
        target.x / (picture.x * scale),
        target.y / (picture.y * scale),
    );
    Rect::from_center_size(pos2(0.5, 0.5), visible)
}

pub fn app_artwork(id: u32, kind: ArtworkKind, path: Option<&str>) -> Artwork {
    Artwork::App {
        id,
        kind,
        path: path.map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_cropped_in_the_middle() {
        let uv = crop(vec2(200.0, 100.0), vec2(50.0, 50.0));
        assert_eq!((uv.min, uv.max), (pos2(0.25, 0.0), pos2(0.75, 1.0)));
        let uv = crop(vec2(300.0, 450.0), vec2(100.0, 150.0));
        assert_eq!((uv.min, uv.max), (pos2(0.0, 0.0), pos2(1.0, 1.0)));
    }
}
