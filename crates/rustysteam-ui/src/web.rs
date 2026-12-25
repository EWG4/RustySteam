//! Steam's own pages inside the window, for what only the website offers.
//!
//! The page is drawn by the browser component of the operating system (WebView2 on Windows,
//! WebKit on macOS). It only exists while a page is open, keeps nothing afterwards and has no
//! access to the application. Pages on which money is spent are handed to the user's browser.

use eframe::egui;
use rustysteam_auth::SecretString;

/// A page to be shown, with what is needed to sign in to it.
pub struct WebRequest {
    pub url: String,
    pub login: Option<(u64, SecretString)>,
}

/// The host and path of an encrypted address.
#[cfg(any(windows, target_os = "macos", test))]
fn parts(url: &str) -> Option<(String, &str)> {
    let rest = url.strip_prefix("https://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = rest[..end].to_ascii_lowercase();
    let plain = !host.is_empty() && !host.contains(['@', ':', '\\']);
    plain.then(|| (host, &rest[end..]))
}

/// Whether this is where something is paid.
#[cfg(any(windows, target_os = "macos", test))]
fn is_payment(url: &str) -> bool {
    let Some((host, path)) = parts(url) else {
        return false;
    };
    host == "checkout.steampowered.com"
        || (host == "store.steampowered.com"
            && ["/cart", "/checkout", "/steamaccount/addfunds", "/paypal"]
                .iter()
                .any(|start| path.starts_with(start)))
}

#[cfg(any(windows, target_os = "macos", test))]
const BLANK: &str = "about:blank";

/// Encrypted pages only, and none for payments.
#[cfg(any(windows, target_os = "macos", test))]
fn may_show(url: &str) -> bool {
    url == BLANK || (parts(url).is_some() && !is_payment(url))
}

/// What the toolbar of a page was used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebEvent {
    Close,
    /// Continue in the user's own browser.
    Browser,
    /// Continue in the official client.
    Steam,
}

#[cfg(any(windows, target_os = "macos"))]
pub use native::WebPanel;

#[cfg(any(windows, target_os = "macos"))]
mod native {
    use super::{BLANK, WebEvent, WebRequest, egui, is_payment, may_show, parts};
    use crate::theme;
    use crate::widgets::{self, Icon};
    use anyhow::{Context as _, Result};
    use rustysteam_auth::ExposeSecret;
    use std::path::Path;
    use std::sync::{Arc, Mutex, PoisonError};
    use wry::cookie::Cookie;
    use wry::dpi::{PhysicalPosition, PhysicalSize};
    use wry::raw_window_handle::HasWindowHandle;
    use wry::{NewWindowResponse, PageLoadEvent, WebContext, WebView, WebViewBuilder};

    /// Hosts on which Steam recognizes the account by its cookie.
    const LOGIN_HOSTS: &[&str] = &[
        "store.steampowered.com",
        "help.steampowered.com",
        "steamcommunity.com",
    ];

    #[derive(Default)]
    struct Shared {
        url: String,
        loading: bool,
        /// Whether a real page has been shown.
        started: bool,
        /// An address that the page wanted to open in a new window.
        popup: Option<String>,
        /// An address that belongs in the user's browser.
        payment: Option<String>,
    }

    pub struct WebPanel {
        view: WebView,
        _context: WebContext,
        shared: Arc<Mutex<Shared>>,
        bounds: Option<egui::Rect>,
        visible: bool,
    }

    impl WebPanel {
        pub const SUPPORTED: bool = true;

        pub fn open(
            window: &impl HasWindowHandle,
            context: &egui::Context,
            folder: &Path,
            request: &WebRequest,
        ) -> Result<Self> {
            let shared = Arc::new(Mutex::new(Shared {
                url: request.url.clone(),
                loading: true,
                ..Shared::default()
            }));
            let change = {
                let (shared, context) = (Arc::clone(&shared), context.clone());
                move |change: &dyn Fn(&mut Shared)| {
                    change(&mut shared.lock().unwrap_or_else(PoisonError::into_inner));
                    context.request_repaint();
                }
            };
            let (navigation, popup, load) = (change.clone(), change.clone(), change);
            let mut web_context = WebContext::new(Some(folder.to_owned()));
            let view = WebViewBuilder::new_with_web_context(&mut web_context)
                .with_incognito(true)
                .with_visible(false)
                .with_background_color((15, 20, 28, 255))
                .with_url(BLANK)
                .with_navigation_handler(move |url| {
                    if is_payment(&url) {
                        navigation(&|shared| shared.payment = Some(url.clone()));
                    }
                    may_show(&url)
                })
                .with_new_window_req_handler(move |url, _| {
                    popup(&|shared| shared.popup = Some(url.clone()));
                    NewWindowResponse::Deny
                })
                .with_download_started_handler(|_, _| false)
                .with_on_page_load_handler(move |event, url| {
                    load(&|shared| {
                        shared.loading = matches!(event, PageLoadEvent::Started);
                        shared.url.clone_from(&url);
                        shared.started |= url != BLANK;
                    });
                })
                .build_as_child(window)
                .context("could not show a web page")?;
            let mut panel = Self {
                view,
                _context: web_context,
                shared,
                bounds: None,
                visible: false,
            };
            panel.navigate(request)?;
            Ok(panel)
        }

        /// Shows another page.
        pub fn navigate(&mut self, request: &WebRequest) -> Result<()> {
            if let Some((steam_id, token)) = &request.login {
                let value = format!("{steam_id}%7C%7C{}", token.expose_secret());
                for host in LOGIN_HOSTS {
                    let cookie = Cookie::build(("steamLoginSecure", value.as_str()))
                        .domain(*host)
                        .path("/")
                        .secure(true)
                        .http_only(true)
                        .build();
                    self.view.set_cookie(&cookie)?;
                }
            }
            self.view.load_url(&request.url)?;
            Ok(())
        }

        pub fn url(&self) -> String {
            let shared = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
            shared.url.clone()
        }

        /// An address on which something is to be paid. Returned once.
        pub fn take_payment(&self) -> Option<String> {
            let mut shared = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
            shared.payment.take()
        }

        /// The toolbar, and below it the page.
        pub fn show(&mut self, ui: &mut egui::Ui) -> Option<WebEvent> {
            let (url, loading, popup) = {
                let mut shared = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
                (shared.url.clone(), shared.loading, shared.popup.take())
            };
            if let Some(popup) = popup.filter(|url| may_show(url)) {
                let _ = self.view.load_url(&popup);
            }
            let mut event = None;
            let left = {
                let shared = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
                shared.started && shared.url == BLANK
            };
            if left {
                // Went back to before the first page.
                return Some(WebEvent::Close);
            }
            ui.horizontal(|ui| {
                if widgets::icon_button(ui, Icon::Back, "Back", theme::RAISED, 34.0).clicked() {
                    // Without anything to go back to, this leaves the page.
                    match self.view.can_go_back() {
                        Ok(true) => drop(self.view.go_back()),
                        _ => event = Some(WebEvent::Close),
                    }
                }
                if ui.button("Reload").clicked() {
                    let _ = self.view.reload();
                }
                if loading {
                    ui.add(egui::Spinner::new().size(16.0).color(theme::accent()));
                }
                let host = parts(&url).map(|(host, _)| host).unwrap_or_default();
                ui.label(theme::muted(host)).on_hover_text(&url);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Close").clicked() {
                        event = Some(WebEvent::Close);
                    }
                    let hint = "Continue in your own browser";
                    if ui.button("Open in browser").on_hover_text(hint).clicked() {
                        event = Some(WebEvent::Browser);
                    }
                    let hint = "Continue in the official client, if it is installed";
                    if ui.button("Open in Steam").on_hover_text(hint).clicked() {
                        event = Some(WebEvent::Steam);
                    }
                });
            });
            ui.add_space(4.0);
            let area = ui.available_rect_before_wrap();
            ui.painter().rect_filled(area, 0.0, theme::SIDEBAR);
            self.place(area, ui.ctx().pixels_per_point());
            // Menus and dialogs of the application are drawn below the page.
            self.set_visible(!egui::Popup::is_any_open(ui.ctx()));
            event
        }

        fn place(&mut self, area: egui::Rect, scale: f32) {
            if self.bounds == Some(area * scale) {
                return;
            }
            self.bounds = Some(area * scale);
            let position = area.min * scale;
            let size = area.size() * scale;
            let bounds = wry::Rect {
                position: PhysicalPosition::new(position.x as i32, position.y as i32).into(),
                size: PhysicalSize::new(size.x.max(1.0) as u32, size.y.max(1.0) as u32).into(),
            };
            let _ = self.view.set_bounds(bounds);
        }

        pub fn set_visible(&mut self, visible: bool) {
            if self.visible != visible {
                self.visible = visible;
                let _ = self.view.set_visible(visible);
            }
        }
    }
}

/// Where there is no such component, pages open in the user's browser.
#[cfg(not(any(windows, target_os = "macos")))]
pub struct WebPanel;

#[cfg(not(any(windows, target_os = "macos")))]
impl WebPanel {
    pub const SUPPORTED: bool = false;

    pub fn open<W>(
        _: &W,
        _: &egui::Context,
        _: &std::path::Path,
        request: &WebRequest,
    ) -> anyhow::Result<Self> {
        let _ = (&request.url, &request.login);
        anyhow::bail!("not supported on this system")
    }

    pub fn navigate(&mut self, _: &WebRequest) -> anyhow::Result<()> {
        Ok(())
    }

    pub fn url(&self) -> String {
        String::new()
    }

    pub fn take_payment(&self) -> Option<String> {
        None
    }

    pub fn show(&mut self, _: &mut egui::Ui) -> Option<WebEvent> {
        [WebEvent::Close, WebEvent::Browser, WebEvent::Steam]
            .first()
            .copied()
    }

    pub fn set_visible(&mut self, _: bool) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_encrypted_pages_without_payments_are_shown() {
        for url in [
            "about:blank",
            "https://steamcommunity.com/market/",
            "https://store.steampowered.com/points/shop/",
            "https://help.steampowered.com",
        ] {
            assert!(may_show(url), "{url}");
        }
        for url in [
            "http://steamcommunity.com/",
            "steam://run/1",
            "file:///C:/",
            "javascript:1",
            "https://user@steamcommunity.com/",
            "https://checkout.steampowered.com/checkout/",
            "https://store.steampowered.com/cart/",
            "https://store.steampowered.com/steamaccount/addfunds",
        ] {
            assert!(!may_show(url), "{url}");
        }
    }
}
