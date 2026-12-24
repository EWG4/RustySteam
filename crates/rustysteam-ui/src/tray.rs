//! The icon next to the clock, on systems where it needs no further libraries.

use anyhow::Result;
use eframe::egui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    expect(dead_code, reason = "there is no icon to click on")
)]
pub enum TrayEvent {
    Show,
    Quit,
}

#[cfg(any(windows, target_os = "macos"))]
pub use native::Tray;

#[cfg(any(windows, target_os = "macos"))]
mod native {
    use super::{Result, TrayEvent, egui};
    use crate::widgets::{LOGO_SIZE, logo_pixels};
    use std::sync::{Arc, mpsc};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };

    pub struct Tray {
        _icon: TrayIcon,
        events: mpsc::Receiver<TrayEvent>,
    }

    impl Tray {
        pub fn new(context: &egui::Context) -> Result<Self> {
            let show = MenuItem::new("Open RustySteam", true, None);
            let quit = MenuItem::new("Quit", true, None);
            let menu = Menu::new();
            menu.append_items(&[&show, &quit])?;
            let size = LOGO_SIZE as u32;
            let icon = TrayIconBuilder::new()
                .with_tooltip("RustySteam")
                .with_icon(Icon::from_rgba(logo_pixels(), size, size)?)
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .build()?;

            let (sender, events) = mpsc::channel();
            let (menu_sender, menu_context) = (sender.clone(), context.clone());
            let (show, quit) = (show.id().clone(), quit.id().clone());
            MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
                let event = match event.id {
                    id if id == show => TrayEvent::Show,
                    id if id == quit => TrayEvent::Quit,
                    _ => return,
                };
                let _ = menu_sender.send(event);
                menu_context.request_repaint();
            })));
            let context = context.clone();
            TrayIconEvent::set_event_handler(Some(move |event| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    let _ = sender.send(TrayEvent::Show);
                    context.request_repaint();
                }
            }));
            Ok(Self {
                _icon: icon,
                events,
            })
        }

        pub fn poll(&self) -> Option<TrayEvent> {
            self.events.try_recv().ok()
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub struct Tray;

#[cfg(not(any(windows, target_os = "macos")))]
impl Tray {
    pub fn new(_: &egui::Context) -> Result<Self> {
        anyhow::bail!("not supported on this system")
    }

    pub fn poll(&self) -> Option<TrayEvent> {
        None
    }
}
