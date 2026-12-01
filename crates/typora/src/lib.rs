//! Everything Plugin Keeper does to Typora and the community plugin system (layer 2, Windows
//! only, no UI). The window and the CLI call the same functions.
//!
//! - [`locate`]: finding Typora, its version and its `window.html`.
//! - [`window_html`]: the loader tag in `window.html`, with [`backups`] of the original.
//! - [`files`]: the plugin system's folder, its link, what is installed, unpacking a release.
//! - [`net`]: the plugin system's newest release, its archive and its changelog.
//! - [`elevated`]: the steps that need administrator rights, and the scheduled tasks that run
//!   them without a prompt.
//! - [`status`]: one look at all of it, for the window and `pluginkeeper-cli status`.
//! - [`restart`]: closing Typora the way its close button does, and starting it again.

pub mod backups;
pub mod elevated;
pub mod files;
pub mod locate;
pub mod net;
pub mod restart;
pub mod status;
pub mod window_html;

use std::path::PathBuf;

/// The folder under `%LOCALAPPDATA%` for this app's own files (log, backups of a portable copy).
pub const LOCAL_FOLDER: &str = "Plugin Keeper for Typora";

/// `%LOCALAPPDATA%\Plugin Keeper for Typora`.
pub fn local_folder() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join(LOCAL_FOLDER))
}

/// Where backups of `window.html` are kept: in the installation folder for a copy installed
/// with the MSI (only administrators can write there, so a backup cannot be swapped before it
/// is restored with administrator rights), else in `%LOCALAPPDATA%`.
pub fn backups_folder() -> Option<PathBuf> {
    match pluginkeeper_winsys::update::installed_folder() {
        Some(folder) => Some(folder.join("backups")),
        None => local_folder().map(|folder| folder.join("backups")),
    }
}
