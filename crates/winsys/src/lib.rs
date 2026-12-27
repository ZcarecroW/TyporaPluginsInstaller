//! Plugin Keeper's view of Windows (layer 1, Windows only, no UI): the registry, processes,
//! files that other programs hold, scheduled tasks, the UAC prompt, notifications, HTTPS through WinHTTP, the local time, the
//! app's own window and process, and its self-update.
//!
//! Nothing here knows about Typora; that is `pluginkeeper-typora`, one layer up.

pub mod autostart;
pub mod elevate;
pub mod files;
pub mod fonts;
pub mod http;
pub mod process;
pub mod registry;
pub mod shell;
pub mod tasks;
pub mod time;
pub mod toast;
pub mod update;
pub mod window;

mod util;
