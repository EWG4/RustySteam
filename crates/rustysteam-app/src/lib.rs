//! Everything behind the window, independent of how the window is drawn.
//!
//! An interface starts a [`backend::Backend`], sends it [`backend::Command`]s and displays the
//! [`backend::Event`]s that come back. [`settings`] and [`logging`] are shared as well.

pub mod backend;
pub mod logging;
pub mod settings;
pub mod storage;
