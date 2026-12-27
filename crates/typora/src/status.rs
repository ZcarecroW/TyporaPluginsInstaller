//! One look at everything: Typora, the loader in its `window.html`, the plugin system's files,
//! the installed plugins, the tasks and the backups.
//!
//! [`probe`] reads files and the registry (a few milliseconds); asking the Task Scheduler
//! takes longer, so it is a separate [`elevated::task_state`] call. [`Pulse`] is the cheap part
//! that a watcher looks at every few seconds to know when a full look is due.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use pluginkeeper_winsys::process;

use crate::backups::{self, Backup};
use crate::files::{self, Installed, LinkState, Paths, Plugin};
use crate::locate::{self, Typora};
use crate::window_html::{self, HookStatus};
use crate::{backups_folder, elevated};

/// Everything the window shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub typora: Option<Typora>,
    /// Typora's running processes (pid, start time).
    pub running: Vec<(u32, Option<u64>)>,
    pub hook: HookStatus,
    /// Whether this process may write `window.html` itself.
    pub writable: bool,
    pub paths: Option<Paths>,
    pub link: LinkState,
    /// The folder Typora loads the plugin system from, when it exists.
    pub root: Option<PathBuf>,
    pub installed: Option<Installed>,
    pub plugins: Vec<Plugin>,
    pub backups: Vec<Backup>,
    pub backups_folder: Option<PathBuf>,
    /// Whether this copy of the app is the one the MSI installed.
    pub installed_copy: bool,
}

impl Status {
    /// Whether Typora runs now.
    pub fn typora_running(&self) -> bool {
        !self.running.is_empty()
    }

    /// When the earliest running Typora process started.
    pub fn typora_started(&self) -> Option<u64> {
        self.running.iter().filter_map(|(_, started)| *started).min()
    }

    /// Whether the plugin system's files are installed.
    pub fn is_installed(&self) -> bool {
        self.installed.is_some()
    }

    /// Whether Typora loads the plugin system at its next start.
    pub fn active(&self) -> bool {
        self.is_installed() && self.hook.loads() && self.installed.as_ref().is_some_and(|installed| installed.core_present)
    }
}

/// Looks at everything except the tasks. `typora_folder` is the user's setting, if any.
pub fn probe(typora_folder: Option<&Path>) -> Status {
    let typora = locate::find(typora_folder);
    let window_html = typora.as_ref().and_then(|typora| typora.window_html.clone());
    let running = typora
        .as_ref()
        .map(|typora| process::of_program(&typora.exe).into_iter().map(|process| (process.pid, process.started)).collect())
        .unwrap_or_default();
    let paths = Paths::for_user();
    let link = paths.as_ref().map_or(LinkState::Missing, files::link_state);
    let root = paths.as_ref().and_then(files::root);
    let installed = root.as_deref().and_then(files::installed);
    let plugins = root.as_deref().map(files::plugins).unwrap_or_default();
    let backups_folder = backups_folder();
    Status {
        hook: window_html::status(window_html.as_deref()),
        writable: window_html.as_deref().is_some_and(window_html::writable),
        backups: backups_folder.as_deref().map(backups::list).unwrap_or_default(),
        installed_copy: pluginkeeper_winsys::update::installed_folder().is_some(),
        typora,
        running,
        paths,
        link,
        root,
        installed,
        plugins,
        backups_folder,
    }
}

/// The cheap signs of change: Typora's processes, and the modification times of
/// `window.html`, of the plugin folder's `loader.json` and of the list of plugins switched on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pulse {
    pub running: Vec<u32>,
    pub window_html: Option<(SystemTime, u64)>,
    pub loader: Option<(SystemTime, u64)>,
    pub plugins: Option<SystemTime>,
    /// `settings\plugins.json`: which plugins are switched on.
    pub enabled: Option<(SystemTime, u64)>,
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

/// Takes the pulse for the Typora and plugin folder a [`Status`] found.
pub fn pulse(status: &Status) -> Pulse {
    let mut running: Vec<u32> =
        status.typora.as_ref().map(|typora| process::of_program(&typora.exe).into_iter().map(|process| process.pid).collect()).unwrap_or_default();
    running.sort_unstable();
    let link = status.paths.as_ref().map(|paths| paths.link.clone());
    Pulse {
        running,
        window_html: status.typora.as_ref().and_then(|typora| typora.window_html.as_deref()).and_then(stamp),
        loader: link.as_ref().and_then(|link| stamp(&link.join("loader.json"))),
        plugins: link.as_ref().and_then(|link| std::fs::metadata(link.join("plugins")).and_then(|metadata| metadata.modified()).ok()),
        enabled: link.as_ref().and_then(|link| stamp(&link.join("settings").join("plugins.json"))),
    }
}

/// The tasks, for completeness of the `status` command.
pub fn tasks() -> elevated::TaskState {
    elevated::task_state()
}
