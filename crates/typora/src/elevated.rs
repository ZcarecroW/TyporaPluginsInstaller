//! The steps that need administrator rights, and how they are reached.
//!
//! Typora's `window.html` lies under Program Files, where only administrators may write. The
//! steps that change it run in this app's own executable, started elevated with one fixed
//! argument (`--elevated-repair` and friends): either through the UAC prompt, or, once set up,
//! through a scheduled task that runs exactly that command without a prompt.
//!
//! An elevated step takes nothing from the caller but the fixed argument (and, for restoring,
//! the name of a backup, which it checks). It finds Typora by itself, only where an installer
//! put it under Program Files ([`locate::find_trusted`]); it writes only `window.html` there and
//! backups in the app's installation folder; and it puts the loader in only while the user's
//! plugin system is installed.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use pluginkeeper_winsys::elevate::borrowed_account;
use pluginkeeper_winsys::tasks::{self, RunLevel, TaskSpec};
use pluginkeeper_winsys::time;
use pluginkeeper_winsys::update::{helper_installation, installed_folder};

use crate::files::{self, Paths};
use crate::{backups, backups_folder, local_folder, locate, window_html};

/// Puts the loader back into `window.html` (no prompt once set up).
pub const TASK_REPAIR: &str = "Plugin Keeper for Typora - Repair Typora";
/// Downloads and installs a new version of this app.
pub const TASK_UPDATE: &str = "Plugin Keeper for Typora - Update";
/// Starts the app as the user, not elevated (after an update).
pub const TASK_START: &str = "Plugin Keeper for Typora - Start";

pub const ARG_REPAIR: &str = "--elevated-repair";
pub const ARG_UPDATE: &str = "--elevated-update";
/// Repairs and registers the tasks: the one UAC prompt of the first setup.
pub const ARG_SETUP: &str = "--elevated-setup";
pub const ARG_UNHOOK: &str = "--elevated-unhook";
/// Followed by a backup's file name.
pub const ARG_RESTORE: &str = "--elevated-restore";
/// Starts the app hidden in the notification area.
pub const ARG_BACKGROUND: &str = "--background";

/// Exit codes of the elevated steps.
pub const EXIT_DONE: u32 = 0;
pub const EXIT_FAILED: u32 = 1;
pub const EXIT_NOTHING_TO_DO: u32 = 3;
/// The setup registered the tasks; `window.html` was right already.
pub const EXIT_ONLY_TASKS: u32 = 4;
/// The setup repaired Typora, but the tasks were not registered: the UAC prompt was answered with
/// another account, and they would belong to that one.
pub const EXIT_OTHER_ACCOUNT: u32 = 5;

/// Which of the tasks exist.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TaskState {
    pub repair: bool,
    pub update: bool,
    pub start: bool,
}

impl TaskState {
    pub fn all(self) -> bool {
        self.repair && self.update && self.start
    }

    pub fn any(self) -> bool {
        self.repair || self.update || self.start
    }
}

/// Asks the Task Scheduler which tasks exist (a few tenths of a second).
pub fn task_state() -> TaskState {
    TaskState { repair: tasks::exists(TASK_REPAIR), update: tasks::exists(TASK_UPDATE), start: tasks::exists(TASK_START) }
}

/// Registers the three tasks for the executable `exe`. Needs administrator rights, and is only
/// done for a copy installed under Program Files.
pub fn register_tasks(exe: &Path) -> Result<(), String> {
    let specs = [
        TaskSpec {
            name: TASK_REPAIR,
            description: "Puts the community plugin system's loader back into Typora's window.html after a Typora update. Started by Plugin Keeper for Typora.",
            exe,
            args: ARG_REPAIR,
            run_level: RunLevel::Highest,
        },
        TaskSpec {
            name: TASK_UPDATE,
            description: "Installs a new version of Plugin Keeper for Typora from its GitHub releases. Started by Plugin Keeper for Typora.",
            exe,
            args: ARG_UPDATE,
            run_level: RunLevel::Highest,
        },
        TaskSpec {
            name: TASK_START,
            description: "Starts Plugin Keeper for Typora in the notification area after it was updated.",
            exe,
            args: ARG_BACKGROUND,
            run_level: RunLevel::Least,
        },
    ];
    for spec in &specs {
        tasks::register(spec).map_err(|error| format!("The task \"{}\" could not be registered: {error}", spec.name))?;
    }
    Ok(())
}

/// Removes the tasks. Returns what could not be removed.
pub fn unregister_tasks() -> Vec<String> {
    [TASK_REPAIR, TASK_UPDATE, TASK_START].into_iter().filter_map(|name| tasks::delete(name).err()).collect()
}

/// The log of the elevated steps: in the installation folder for an installed copy (only
/// administrators write there), else in `%LOCALAPPDATA%`.
pub fn log_file() -> Option<PathBuf> {
    // The update helper runs from the installation's `updates` folder and logs beside the others.
    installed_folder().or_else(helper_installation).map(|folder| folder.join("logs")).or_else(local_folder).map(|folder| folder.join("elevated.log"))
}

/// Adds a line to the elevated steps' log.
pub fn log(line: &str) {
    let Some(path) = log_file() else { return };
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    // Started afresh when it has grown past a quarter megabyte.
    let grown = std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() > 256 * 1024);
    let file = std::fs::OpenOptions::new().create(true).append(!grown).write(true).truncate(grown).open(&path);
    if let Ok(mut file) = file {
        let _ = writeln!(file, "{} {line}", time::log_stamp());
    }
}

/// The outcome of an elevated step, as a sentence and an exit code.
pub struct Outcome {
    pub code: u32,
    pub message: String,
}

fn done(message: String) -> Outcome {
    log(&message);
    Outcome { code: EXIT_DONE, message }
}

fn nothing(message: String) -> Outcome {
    log(&message);
    Outcome { code: EXIT_NOTHING_TO_DO, message }
}

fn failed(message: String) -> Outcome {
    log(&format!("failed: {message}"));
    Outcome { code: EXIT_FAILED, message }
}

/// `--elevated-repair`: puts the loader into the trusted Typora's `window.html`, once, if the
/// user's plugin system is installed.
///
/// Whose plugin system that is cannot be seen when a user without administrator rights had
/// somebody else type a password into the UAC prompt: this process is that other account then,
/// with other folders. The app asks for a repair only while the plugin system is installed, and
/// an administrator has just agreed to it, so the loader goes in. (A task never runs like that.)
pub fn repair() -> Outcome {
    let Some(typora) = locate::find_trusted() else { return nothing("Repair: no Typora installed under Program Files was found.".to_owned()) };
    let Some(path) = typora.window_html.clone() else { return failed(format!("Repair: Typora in {} has no window.html.", typora.folder.display())) };
    let installed = Paths::for_user().and_then(|paths| files::root(&paths)).and_then(|root| files::installed(&root));
    if installed.is_none() && borrowed_account().is_none() {
        return nothing("Repair: the plugin system is not installed for this user; window.html was left alone.".to_owned());
    }
    let Some(backups) = backups_folder() else { return failed("Repair: there is no folder for backups.".to_owned()) };
    let version = backups::label(typora.version.as_deref().unwrap_or_default());
    match window_html::add_loader(&path, &backups, &version) {
        Ok(changed) if changed.changed => done(format!("Repair: the loader was written into {} (Typora {version}).", path.display())),
        Ok(_) => nothing(format!("Repair: {} already loads the plugin system.", path.display())),
        Err(error) => failed(format!("Repair: {error}")),
    }
}

/// `--elevated-unhook`: takes the loader out of the trusted Typora's `window.html`.
pub fn unhook() -> Outcome {
    let Some(path) = locate::find_trusted().and_then(|typora| typora.window_html) else {
        return nothing("Remove: no Typora installed under Program Files was found.".to_owned());
    };
    match window_html::remove_loader(&path) {
        Ok(changed) if changed.changed => done(format!("Remove: the loader was taken out of {}.", path.display())),
        Ok(_) => nothing(format!("Remove: {} did not load the plugin system.", path.display())),
        Err(error) => failed(format!("Remove: {error}")),
    }
}

/// `--elevated-restore <name>`: puts a backup back as the trusted Typora's `window.html`.
pub fn restore(name: &str) -> Outcome {
    let Some(typora) = locate::find_trusted() else { return failed("Restore: no Typora installed under Program Files was found.".to_owned()) };
    let Some(path) = typora.window_html.clone() else { return failed("Restore: Typora has no window.html.".to_owned()) };
    let Some(folder) = backups_folder() else { return failed("Restore: there is no backup folder.".to_owned()) };
    let version = typora.version.clone().unwrap_or_default();
    match backups::restore(&folder, name, &path, &version) {
        Ok(()) => done(format!("Restore: {name} was put back as {}.", path.display())),
        Err(error) => failed(format!("Restore: {error}")),
    }
}

/// `--elevated-setup`: the first setup's one prompt. Repairs, and for an installed copy
/// registers the tasks so later repairs and updates need no prompt.
pub fn setup() -> Outcome {
    let repaired = repair();
    if repaired.code == EXIT_FAILED {
        return repaired;
    }
    let Some(folder) = installed_folder() else {
        log("Setup: silent repairs need the installed version of Plugin Keeper; this copy asks each time.");
        return repaired;
    };
    if let Some(account) = borrowed_account() {
        let message =
            format!("{} The tasks were not registered: the prompt was answered as {account}, not as the user who is signed in.", repaired.message);
        log(&message);
        return Outcome { code: EXIT_OTHER_ACCOUNT, message };
    }
    match register_tasks(&folder.join("pluginkeeper.exe")) {
        Ok(()) => {
            let message = format!("{} Later repairs and updates run without a prompt.", repaired.message);
            log(&message);
            Outcome { code: if repaired.code == EXIT_DONE { EXIT_DONE } else { EXIT_ONLY_TASKS }, message }
        }
        Err(error) => failed(error),
    }
}

/// How this process can change `window.html` right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// The user may write the file (Typora installed for the user only).
    Direct,
    /// Through the repair task, without a prompt.
    Task,
    /// Through the UAC prompt.
    Prompt,
}

/// How a repair of `window_html` can run, given which tasks exist.
pub fn route(window_html: &Path, tasks: TaskState) -> Route {
    if window_html::writable(window_html) {
        Route::Direct
    } else if tasks.repair && installed_folder().is_some() {
        Route::Task
    } else {
        Route::Prompt
    }
}
