//! Plugin Keeper's egui shell (layer 3). The only crate that may depend on egui.
//!
//! - `theme`: every colour and size, as tokens. Nothing else holds a literal colour.
//! - `widgets`: the house controls, painted from tokens.
//! - `icons`: the interface icons (Nucleo), drawn sharp at every display scaling.
//! - `window`: the app-drawn title bar's drag, caption buttons and resize edges.
//! - `menus`: the menu catalog and the shortcuts.
//! - `i18n`: `tr("English text")`.
//! - `controller`: the app without a window: settings, what was found, the decisions.
//! - `backend`: the worker and the watcher behind the window.
//! - `app`: the window's state and frame; `overview`, `dock` and `dialogs` are its parts.
#![forbid(unsafe_code)]
#![cfg(windows)]

pub mod app;
pub mod backend;
pub mod controller;
pub mod dialogs;
pub mod dock;
pub mod i18n;
pub mod icons;
pub mod menus;
pub mod overview;
pub mod theme;
pub mod widgets;
pub mod window;

pub use app::{App, Services, UiState};
pub use backend::Backend;
pub use controller::Controller;

/// Reverse-DNS id: the settings folder of the window, the notifications, the window class.
pub const APP_ID: &str = "dev.zcarecrow.pluginkeeper";
/// The name users see.
pub const APP_NAME: &str = "Plugin Keeper for Typora";
