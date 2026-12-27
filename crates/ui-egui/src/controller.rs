//! The app without its window: the settings, what the backend found, and the decisions that
//! keep the plugin system working: when to look for updates, when to install them, when to put
//! the loader back after a Typora update, and when to tell the user.
//!
//! The window draws from a [`Controller`] and acts through its methods and [`Controller::run`].
//! The notification-area icon and the upkeep thread of the desktop binary use the same
//! controller, so everything here also happens while the window is hidden and draws no frames.
//! Nothing in this file knows about egui.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use pluginkeeper_core::markdown::{self, Block};
use pluginkeeper_core::release::{Release, Version};
use pluginkeeper_core::{OnTyporaStart, RepairMode, UpdateMode};
use pluginkeeper_engine::Session;
use pluginkeeper_typora::elevated::{self, Route, TaskState};
use pluginkeeper_typora::restart::Restarted;
use pluginkeeper_typora::status::Status;
use pluginkeeper_typora::window_html::HookStatus;
use pluginkeeper_winsys::files;
use serde_json::Value;

use crate::backend::{Backend, Done, Outcome, Target, VERSION};
use crate::i18n::{tr, trf};

/// The first update checks come this long after the start, when the network has settled.
const FIRST_CHECK: Duration = Duration::from_secs(30);
/// After a failed look for updates, the next one comes after these waits, one per failure in a
/// row (the last repeats), never later than the regular interval. Right after signing in the
/// network is often not up yet: waiting the full interval then left updates unseen for hours.
/// A failed installation of the plugin system by itself is repeated on the same schedule.
const RETRY_AFTER: [Duration; 4] = [Duration::from_secs(60), Duration::from_secs(5 * 60), Duration::from_secs(15 * 60), Duration::from_secs(60 * 60)];
/// When Typora starts, the plugin system is looked up again if the last look is older than this.
const CHECK_ON_TYPORA_START_AFTER: Duration = Duration::from_secs(60 * 60);
/// An update of this app that failed to install is not tried again by itself for this long: every
/// try closes the app and starts it again.
const APP_RETRY_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
/// The update task closes this app when it has the installer. An app that is still running this
/// long after the task was started was not updated.
const APP_UPDATE_WAIT: Duration = Duration::from_secs(10 * 60);
/// Tries to read the settings at the start while another program holds the file, and the wait
/// between two of them.
const READ_TRIES: u32 = 4;
const READ_WAIT: Duration = Duration::from_millis(50);
/// Lines kept in the activity log.
const LOG_LINES: usize = 300;

/// Something that is fetched on request.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Loadable<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
}

/// Where a release of the plugin system or of this app stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Update {
    /// Not looked yet.
    #[default]
    Unknown,
    Checking,
    /// The installed version is the newest, as found at that time.
    UpToDate(Release, SystemTime),
    /// A newer version (or, for the plugin system when it is not installed, the version to install).
    Available(Release),
    Installing(Release),
    Failed(String),
}

impl Update {
    pub fn release(&self) -> Option<&Release> {
        match self {
            Update::UpToDate(release, _) | Update::Available(release) | Update::Installing(release) => Some(release),
            Update::Unknown | Update::Checking | Update::Failed(_) => None,
        }
    }

    pub fn available(&self) -> Option<&Release> {
        match self {
            Update::Available(release) => Some(release),
            _ => None,
        }
    }

    pub fn busy(&self) -> bool {
        matches!(self, Update::Checking | Update::Installing(_))
    }
}

/// What the backend works on right now, for the window to say so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Work {
    InstallingCore(Version),
    Repairing,
    SettingUp,
    Removing,
    Restoring,
    RestartingTypora,
    StartingAppUpdate,
}

/// How serious a log line is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warning,
    Error,
}

/// One line of the activity log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    pub time: SystemTime,
    pub level: Level,
    pub text: String,
}

/// What the window and the tray show.
#[derive(Default)]
pub struct Live {
    pub status: Option<Status>,
    pub tasks: Option<TaskState>,
    pub core: Update,
    pub app: Update,
    pub changelog: Loadable<Result<Vec<Block>, String>>,
    pub work: Option<Work>,
    /// Messages for the window's toasts: (text, is an error).
    pub notices: Vec<(String, bool)>,
    pub log: VecDeque<LogLine>,
    /// Whether the app starts at sign-in, as Windows has it.
    pub autostart: Option<bool>,
    /// The last thing that failed and is not resolved yet.
    pub failure: Option<String>,
    /// When the plugin system's releases were last looked at.
    pub checked_core: Option<SystemTime>,
    /// When the plugin system's releases are looked at again after a failed look.
    pub core_retry: Option<SystemTime>,
    /// When this app's releases are looked at again after a failed look.
    pub app_retry: Option<SystemTime>,
}

/// The one object that holds the app's state.
pub struct Controller {
    pub session: Session,
    pub backend: Backend,
    pub live: Live,
    /// Whether the window is shown. The window says so in every frame; the upkeep thread of the
    /// desktop binary while it is hidden.
    pub window_visible: bool,
    /// Why Typora must restart to load a change made while it ran, if it must.
    pub restart_reason: Option<String>,
    /// When that change was made: a Typora started later has loaded it.
    changed_at: SystemTime,
    /// The user took the loader out of Typora in this run (Remove, or a restored backup): that
    /// it is missing is no surprise then.
    pub loader_taken_out: bool,
    /// Where the settings are saved. `None`: nowhere (tests, offscreen rendering).
    config: Option<PathBuf>,
    /// The revision the file and the system last saw.
    synced: Option<u64>,
    /// The settings file's modification time after this app last wrote or read it.
    written: Option<SystemTime>,
    /// The settings file is there but could not be read (another program holds it): nothing is
    /// saved, and nothing done by the settings, until it can be.
    unread: bool,
    checked_file: Option<Instant>,
    /// The autostart setting last handed to Windows.
    autostart_applied: Option<bool>,
    /// The Typora folder last handed to the watcher.
    folder_applied: Option<Option<String>>,
    next_core_check: Instant,
    next_app_check: Instant,
    /// Failed looks for updates in a row (see [`RETRY_AFTER`]).
    core_failures: u32,
    app_failures: u32,
    /// An automatic repair was tried since the loader went missing; it is tried once.
    auto_repair_tried: bool,
    /// Install the plugin system as soon as its release is known (the user clicked Install).
    install_core_wanted: bool,
    /// The installation of the plugin system that runs now was asked for by a click.
    core_by_click: bool,
    /// Failed installations of the plugin system in a row, and when the next one may start by itself.
    core_install_failures: u32,
    next_core_install: Option<Instant>,
    /// When the update task for this app was started, and whether by a click.
    app_update_started: Option<(Instant, bool)>,
    /// When this app may next update itself without a click.
    next_app_install: Option<Instant>,
    /// The version of this app whose installation failed, and until when it is left to the user.
    app_blocked: Option<(Version, SystemTime)>,
    /// The newest release known when the changelog was last asked for, and whether an answer is due.
    changelog_for: Option<Version>,
    changelog_asked: bool,
    /// The window should be shown (Typora started and something needs the user, or a click on a
    /// notification). The desktop binary takes it.
    show_requested: bool,
}

impl Controller {
    /// A controller with this backend that touches no file (tests).
    pub fn with_backend(backend: Backend) -> Self {
        Self { backend, ..Self::headless() }
    }

    /// As if the longest wait had passed: scheduled update checks and repeated installations are
    /// due now, and an update of this app that still runs has run too long (tests).
    pub fn checks_due_now(&mut self) {
        self.next_core_check = Instant::now();
        self.next_app_check = Instant::now();
        self.next_core_install = None;
        self.next_app_install = None;
        self.app_update_started = self.app_update_started.and_then(|(started, by_click)| Some((started.checked_sub(APP_UPDATE_WAIT)?, by_click)));
    }

    /// A controller that touches no file and runs nothing (tests, offscreen rendering).
    pub fn headless() -> Self {
        Self {
            session: Session::default(),
            backend: Backend::headless(),
            live: Live::default(),
            window_visible: true,
            restart_reason: None,
            changed_at: SystemTime::UNIX_EPOCH,
            loader_taken_out: false,
            config: None,
            synced: None,
            written: None,
            unread: false,
            checked_file: None,
            autostart_applied: None,
            folder_applied: None,
            next_core_check: Instant::now() + FIRST_CHECK,
            next_app_check: Instant::now() + FIRST_CHECK * 2,
            core_failures: 0,
            app_failures: 0,
            auto_repair_tried: false,
            install_core_wanted: false,
            core_by_click: false,
            core_install_failures: 0,
            next_core_install: None,
            app_update_started: None,
            next_app_install: None,
            app_blocked: None,
            changelog_for: None,
            changelog_asked: false,
            show_requested: false,
        }
    }

    /// Loads the settings from `config` (a missing file is the defaults) and starts working.
    pub fn open(config: PathBuf, backend: Backend) -> Self {
        let mut live = Live::default();
        let mut unread = false;
        let session = match read_settings(&config) {
            Ok(bytes) => Session::load(&bytes).unwrap_or_else(|error| {
                // Keep the damaged file for the user and start fresh rather than refuse to start.
                let aside = config.with_extension("broken.json");
                match files::rename(&config, &aside) {
                    Ok(()) => live.notices.push((format!("The settings could not be read ({error}). They were moved to {}.", aside.display()), true)),
                    Err(_) => unread = true,
                }
                Session::default()
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Session::default(),
            Err(error) => {
                // Not the same as no settings: saving the defaults now would replace the user's.
                log::warn!("pluginkeeper: the settings cannot be read yet: {error}");
                unread = true;
                Session::default()
            }
        };
        let written = if unread { None } else { modified(&config) };
        let mut controller = Self { session, backend, live, config: Some(config), written, unread, ..Self::headless() };
        controller.backend.query_tasks();
        controller.sync();
        controller
    }

    /// Tells how the last installation of an update of this app went (from the file its elevated
    /// helper left): a version that failed is not tried again by itself for a day.
    pub fn app_installation(&mut self, version: Version, succeeded: bool, when: SystemTime) {
        self.app_blocked = when.checked_add(APP_RETRY_AFTER).filter(|_| !succeeded).map(|until| (version, until));
    }

    /// Whether the user has to start the update of this app to `version`, because installing it
    /// by itself failed a short while ago.
    fn app_update_blocked(&self, version: Version) -> bool {
        self.app_blocked.is_some_and(|(failed, until)| failed == version && SystemTime::now() < until)
    }

    /// Runs a settings command. A failure becomes a notice; a panic inside a command is caught.
    pub fn run(&mut self, id: &str, params: Value) -> Option<Value> {
        let session = &mut self.session;
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| session.execute(id, &params)));
        let answer = match outcome {
            Ok(Ok(answer)) => Some(answer),
            Ok(Err(error)) => {
                self.live.notices.push((error.to_string(), true));
                None
            }
            Err(_) => {
                log::error!("pluginkeeper: command {id} panicked");
                self.live.notices.push((format!("Something went wrong in {id}."), true));
                None
            }
        };
        self.sync();
        if self.unread && answer.is_some() {
            self.live.notices.push((
                tr("The settings file cannot be read right now, so this change is not saved. It may be in use by another program.").to_owned(),
                true,
            ));
        }
        answer
    }

    /// Adds a line to the activity log (and to the log file).
    pub fn log(&mut self, level: Level, text: impl Into<String>) {
        let text = text.into();
        match level {
            Level::Info => log::info!("pluginkeeper: {text}"),
            Level::Warning => log::warn!("pluginkeeper: {text}"),
            Level::Error => log::error!("pluginkeeper: {text}"),
        }
        self.live.log.push_back(LogLine { time: SystemTime::now(), level, text });
        while self.live.log.len() > LOG_LINES {
            self.live.log.pop_front();
        }
    }

    /// Saves the settings and brings Windows in line with them, if they changed.
    pub fn sync(&mut self) {
        if self.unread || self.session.in_gesture() || self.synced == Some(self.session.revision()) {
            return;
        }
        self.synced = Some(self.session.revision());
        let document = self.session.document().clone();
        if self.autostart_applied != Some(document.start_with_windows) && !self.backend.is_headless() {
            self.backend.set_autostart(document.start_with_windows);
        }
        self.autostart_applied = Some(document.start_with_windows);
        if self.folder_applied.as_ref() != Some(&document.typora_folder) {
            self.backend.set_typora_folder(document.typora_folder.clone().map(PathBuf::from));
            self.folder_applied = Some(document.typora_folder.clone());
        }
        if let Some(config) = self.config.clone() {
            match self
                .session
                .save()
                .map_err(|error| error.to_string())
                .and_then(|bytes| files::write_atomic(&config, &bytes).map_err(|error| error.to_string()))
            {
                Ok(()) => {
                    self.session.mark_saved();
                    self.written = modified(&config);
                }
                Err(error) => self.live.notices.push((format!("The settings could not be saved: {error}"), true)),
            }
        }
    }

    /// Takes over settings that another program (the CLI) wrote since this app last touched the
    /// file. Looks at the file at most every two seconds.
    fn reload_if_changed(&mut self) {
        const EVERY: Duration = Duration::from_secs(2);
        let Some(config) = self.config.clone() else { return };
        if self.session.in_gesture() || self.checked_file.is_some_and(|checked| checked.elapsed() < EVERY) {
            return;
        }
        self.checked_file = Some(Instant::now());
        let now = modified(&config);
        if !self.unread && (now.is_none() || now == self.written) {
            return;
        }
        // Only a file that was read counts as seen: one that another program holds is looked at
        // again the next time.
        let bytes = match std::fs::read(&config) {
            Ok(bytes) => bytes,
            Err(error) if self.unread && error.kind() == std::io::ErrorKind::NotFound => {
                self.unread = false;
                return;
            }
            Err(_) => return,
        };
        self.written = now;
        let Ok(session) = Session::load(&bytes) else { return };
        let quiet = std::mem::take(&mut self.unread) && self.session.revision() == 0;
        if session.document() != self.session.document() {
            self.session = session;
            self.synced = None;
            if !quiet {
                self.live.notices.push((tr("The settings were changed outside the app and have been reloaded.").to_owned(), false));
            }
        }
    }

    /// Takes in what the backend learned and moves things on. Once per frame, and every few
    /// seconds while the window is hidden.
    pub fn tick(&mut self) {
        self.reload_if_changed();
        self.sync();
        for outcome in self.backend.poll() {
            self.take(outcome);
        }
        self.upkeep();
    }

    // --- What the user (or the tray) asks for ----------------------------------------------

    /// Looks for new versions of the plugin system and of this app now.
    pub fn check_now(&mut self) {
        if self.backend.check_core() {
            self.live.core = Update::Checking;
        }
        if self.backend.check_app() {
            self.live.app = Update::Checking;
        }
        self.backend.refresh();
        self.backend.query_tasks();
    }

    /// Installs (or updates) the plugin system because the user asked for it; looks up the newest
    /// release first if needed.
    pub fn install_core(&mut self) {
        let release = match &self.live.core {
            Update::Available(release) | Update::UpToDate(release, _) => release.clone(),
            Update::Installing(_) => return,
            Update::Unknown | Update::Checking | Update::Failed(_) => {
                self.install_core_wanted = true;
                if self.backend.check_core() {
                    self.live.core = Update::Checking;
                }
                return;
            }
        };
        self.start_core_installation(release, true);
    }

    fn start_core_installation(&mut self, release: Release, by_click: bool) {
        if self.backend.install_core(release.clone()) {
            self.core_by_click = by_click;
            self.log(Level::Info, trf("Installing the plugin system {version}…", &[("version", &release.version)]));
            self.live.work = Some(Work::InstallingCore(release.version));
            self.live.core = Update::Installing(release);
        }
    }

    /// The `window.html` the steps work on, if Typora was found.
    fn target(&self) -> Option<Target> {
        let typora = self.live.status.as_ref()?.typora.as_ref()?;
        Some(Target { window_html: typora.window_html.clone()?, typora_version: typora.version.clone().unwrap_or_else(|| "unknown".to_owned()) })
    }

    /// How a change to `window.html` can be made now.
    pub fn route(&self) -> Option<Route> {
        let target = self.target()?;
        Some(elevated::route(&target.window_html, self.live.tasks.unwrap_or_default()))
    }

    /// Puts the loader back into `window.html` (the user clicked: a UAC prompt is fine). When
    /// that prompt is needed anyway and this copy may register the silent-repair tasks, the same
    /// prompt sets them up, so it is the last one.
    pub fn repair(&mut self) {
        let (Some(target), Some(route)) = (self.target(), self.route()) else {
            self.live.notices.push((tr("Typora's window.html was not found.").to_owned(), true));
            return;
        };
        let installed_copy = self.live.status.as_ref().is_some_and(|status| status.installed_copy);
        if route == Route::Prompt && installed_copy && !self.live.tasks.is_some_and(TaskState::all) {
            self.setup();
            return;
        }
        if self.backend.repair(route, target) {
            self.live.work = Some(Work::Repairing);
        }
    }

    /// The first setup's one UAC prompt: repair, and register the tasks for silent repairs.
    pub fn setup(&mut self) {
        if self.backend.setup() {
            self.live.work = Some(Work::SettingUp);
        }
    }

    /// Takes the plugin system out of Typora (the files and plugins stay).
    pub fn remove(&mut self) {
        let route = self.route().unwrap_or(Route::Direct);
        if self.backend.remove(route, self.target()) {
            self.live.work = Some(Work::Removing);
        }
    }

    /// Puts a backup of `window.html` back.
    pub fn restore(&mut self, name: &str) {
        let (Some(target), Some(route)) = (self.target(), self.route()) else { return };
        if self.backend.restore(name.to_owned(), route, target) {
            self.live.work = Some(Work::Restoring);
        }
    }

    /// Closes Typora the way its close button does and starts it again.
    pub fn restart_typora(&mut self) {
        let Some(exe) = self.live.status.as_ref().and_then(|status| status.typora.as_ref()).map(|typora| typora.exe.clone()) else { return };
        if self.live.work.is_none() && self.backend.restart_typora(exe) {
            self.live.work = Some(Work::RestartingTypora);
        }
    }

    /// Whether this copy can install its own updates: installed with the MSI, and the elevated
    /// update task is set up.
    pub fn updates_itself(&self) -> bool {
        self.live.status.as_ref().is_some_and(|status| status.installed_copy) && self.live.tasks.is_some_and(|tasks| tasks.update)
    }

    /// Starts the elevated update task because the user asked for it: it downloads the new
    /// version, closes this app, installs, and starts the new version.
    pub fn install_app_update(&mut self) {
        self.start_app_update(true);
    }

    fn start_app_update(&mut self, by_click: bool) {
        let Some(release) = self.live.app.available().cloned().filter(|_| self.updates_itself()) else { return };
        if self.backend.install_app() {
            self.live.work = Some(Work::StartingAppUpdate);
            self.live.app = Update::Installing(release);
            self.app_update_started = Some((Instant::now(), by_click));
            self.next_app_install = Some(Instant::now() + self.check_interval());
            self.log(Level::Info, tr("Installing the new version of Plugin Keeper. The app closes and starts again."));
        }
    }

    /// The update of this app did not happen: it is on offer again.
    fn app_update_failed(&mut self, why: String) {
        let by_click = self.app_update_started.take().is_some_and(|(_, by_click)| by_click);
        if let Update::Installing(release) = &self.live.app {
            self.live.app = Update::Available(release.clone());
        }
        if by_click {
            self.fail(why);
        } else {
            // It is tried again by itself; nothing for the user to do.
            self.log(Level::Warning, why);
        }
    }

    /// Fetches the changelog when it is shown for the first time, and again when a newer release
    /// of the plugin system is known. Called while it is shown, so an answer that failed waits for
    /// [`Controller::reload_changelog`].
    pub fn load_changelog(&mut self) {
        let newest = self.live.core.release().map(|release| release.version);
        let outdated = matches!(self.live.changelog, Loadable::Ready(Ok(_))) && newest > self.changelog_for;
        if (self.live.changelog == Loadable::Idle || outdated) && !self.changelog_asked && self.backend.load_changelog() {
            self.changelog_asked = true;
            self.changelog_for = newest;
            // An older changelog stays in view until the new one is there.
            if !outdated {
                self.live.changelog = Loadable::Loading;
            }
        }
    }

    /// Fetches the changelog again after it could not be loaded.
    pub fn reload_changelog(&mut self) {
        self.live.changelog = Loadable::Idle;
        self.load_changelog();
    }

    /// Whether the desktop binary should show the window, and forgets the request.
    pub fn take_show_request(&mut self) -> bool {
        std::mem::take(&mut self.show_requested)
    }

    // --- What the backend reports ----------------------------------------------------------

    /// Takes in one thing the backend learned. `tick` calls it for everything that arrived; tests
    /// call it to play the system's part.
    pub fn take(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Status(status) => self.take_status(*status),
            Outcome::Tasks(tasks) => self.live.tasks = Some(tasks),
            Outcome::CoreChecked(result) => self.core_checked(result),
            Outcome::CoreInstalled(result) => self.core_installed(result),
            Outcome::Repaired(result) => {
                self.loader_taken_out &= result.is_err();
                self.finished(result, tr("Repair"), tr("The plugin system's loader was put back into Typora."));
            }
            Outcome::SetUp(result) => {
                self.loader_taken_out &= result.is_err();
                self.finished(result, tr("Setup"), tr("The plugin system's loader was put into Typora."));
                self.backend.query_tasks();
            }
            Outcome::Removed(result) => {
                self.loader_taken_out |= result.is_ok();
                self.finished(result, tr("Removal"), tr("The plugin system was taken out of Typora."));
            }
            Outcome::Restored(result) => {
                self.loader_taken_out |= result.is_ok();
                self.finished(result, tr("Restore"), tr("Typora's original window.html was put back."));
            }
            Outcome::TyporaRestarted(result) => {
                self.live.work = None;
                match result {
                    Ok(Restarted::Restarted | Restarted::Started) => {
                        self.restart_reason = None;
                        self.log(Level::Info, tr("Typora was restarted."));
                    }
                    Ok(Restarted::StillOpen) => {
                        let text = tr("Typora is still open. If it asked about unsaved documents, save them and restart Typora yourself.");
                        self.log(Level::Warning, text);
                        self.live.notices.push((text.to_owned(), true));
                    }
                    Err(error) => self.fail(error),
                }
                self.backend.refresh();
            }
            Outcome::AppChecked(result) => {
                if result.is_ok() {
                    self.app_failures = 0;
                    self.live.app_retry = None;
                }
                self.live.app = match result {
                    Ok(release) if release.version > own_version() => {
                        self.log(Level::Info, trf("Plugin Keeper {version} is available.", &[("version", &release.version)]));
                        Update::Available(release)
                    }
                    Ok(release) => Update::UpToDate(release, SystemTime::now()),
                    Err(error) => {
                        self.app_failures = self.app_failures.saturating_add(1);
                        let wait = self.retry_delay(self.app_failures);
                        self.next_app_check = Instant::now() + wait;
                        self.live.app_retry = (self.session.document().app_updates != UpdateMode::Off).then(|| SystemTime::now() + wait);
                        let minutes = wait.as_secs().div_ceil(60);
                        self.log(
                            Level::Warning,
                            trf(
                                "Could not look for a new Plugin Keeper: {error} Trying again in {minutes} min.",
                                &[("error", &error), ("minutes", &minutes)],
                            ),
                        );
                        Update::Failed(error)
                    }
                };
            }
            Outcome::AppInstallStarted(result) => {
                self.live.work = None;
                if let Err(error) = result {
                    self.app_update_failed(trf("The update of Plugin Keeper could not start: {error}", &[("error", &error)]));
                }
            }
            Outcome::Changelog(result) => {
                self.changelog_asked = false;
                match (result, &self.live.changelog) {
                    // A newer one could not be fetched: the one that is there is better than none.
                    (Err(error), Loadable::Ready(Ok(_))) => {
                        self.log(Level::Warning, trf("The changelog could not be loaded: {error}", &[("error", &error)]))
                    }
                    (result, _) => self.live.changelog = Loadable::Ready(result.map(|text| markdown::parse(&text))),
                }
            }
            Outcome::Autostart(result) => match result {
                Ok(on) => self.live.autostart = Some(on),
                Err(error) => self.fail(error),
            },
            Outcome::NotificationClicked(argument) => match argument.as_str() {
                "restart" => self.restart_typora(),
                "repair" => self.repair(),
                "install-core" => self.install_core(),
                "later" => {}
                _ => self.show_requested = true,
            },
        }
    }

    fn fail(&mut self, error: String) {
        self.log(Level::Error, error.clone());
        self.live.notices.push((error.clone(), true));
        self.live.failure = Some(error);
        if !self.window_visible {
            self.backend.notify(tr("Plugin Keeper for Typora"), self.live.failure.as_deref().unwrap_or_default(), &[("open", tr("Open"))], "failure");
        }
    }

    /// A step that changed `window.html` or the link finished.
    fn finished(&mut self, result: Result<Done, String>, step: &str, change: &str) {
        self.live.work = None;
        match result {
            Ok(Done { message, changed }) => {
                self.log(Level::Info, format!("{step}: {message}"));
                self.live.notices.push((message, false));
                self.live.failure = None;
                if changed {
                    self.after_change(change);
                }
            }
            Err(error) => self.fail(format!("{step}: {error}")),
        }
        self.backend.refresh();
    }

    /// Something Typora loads at start changed. If Typora runs, it must restart to load it.
    fn after_change(&mut self, what: &str) {
        let running = self.live.status.as_ref().is_some_and(Status::typora_running);
        if !running {
            return;
        }
        self.restart_reason = Some(what.to_owned());
        self.changed_at = SystemTime::now();
        if self.session.document().restart_notice && !self.window_visible {
            self.backend.notify(what, tr("Restart Typora to use it."), &[("restart", tr("Restart Typora")), ("later", tr("Later"))], "restart");
        }
    }

    fn take_status(&mut self, status: Status) {
        let before = self.live.status.take();
        let was_running = before.as_ref().map(Status::typora_running);
        let running = status.typora_running();
        let loaded_before = before.as_ref().map(|before| before.hook.loads());
        if status.hook.loads() || !status.is_installed() {
            self.auto_repair_tried = false;
        }
        if status.hook.loads() && self.live.work.is_none() {
            self.loader_taken_out = false;
        }
        let own_work = self.loader_taken_out || matches!(self.live.work, Some(Work::Removing | Work::Restoring));
        if loaded_before == Some(true) && status.hook == HookStatus::Missing && status.is_installed() && !own_work {
            self.log(Level::Warning, tr("Typora no longer loads the plugin system: a Typora update replaced its window.html."));
        }
        if let (Some(before), Some(now)) = (before.as_ref().and_then(|status| status.installed.as_ref()), status.installed.as_ref())
            && before.loader.core_version != now.loader.core_version
        {
            self.log(Level::Info, trf("The plugin system is now {version}.", &[("version", &now.loader.core_version)]));
            self.refresh_core_state(&status);
        }
        self.live.status = Some(status);
        match (was_running, running) {
            (Some(false), true) => self.typora_started(),
            (Some(true), false) => {
                self.log(Level::Info, tr("Typora was closed."));
                self.restart_reason = None;
            }
            // Closed and opened again between two looks: other processes, started since.
            (Some(true), true) if before.as_ref().is_some_and(|before| replaced(before, self.live.status.as_ref())) => {
                let started = self.live.status.as_ref().and_then(Status::typora_started);
                if started.is_some_and(|started| started >= filetime(self.changed_at)) {
                    self.restart_reason = None;
                }
                self.typora_started();
            }
            _ => {}
        }
        if before.is_none() {
            self.refresh_core_state_from_live();
        }
    }

    fn refresh_core_state_from_live(&mut self) {
        if let Some(status) = self.live.status.clone() {
            self.refresh_core_state(&status);
        }
    }

    /// Compares the known newest release with what is installed now.
    fn refresh_core_state(&mut self, status: &Status) {
        let Some(release) = self.live.core.release().cloned() else { return };
        if matches!(self.live.core, Update::Installing(_)) {
            return;
        }
        self.live.core = match status.installed.as_ref() {
            Some(installed) if installed.loader.core_version >= release.version => Update::UpToDate(release, SystemTime::now()),
            _ => Update::Available(release),
        };
    }

    fn core_checked(&mut self, result: Result<Release, String>) {
        self.live.checked_core = Some(SystemTime::now());
        match result {
            Ok(release) => {
                self.core_failures = 0;
                self.live.core_retry = None;
                let installed = self.live.status.as_ref().and_then(|status| status.installed.as_ref()).map(|installed| installed.loader.core_version);
                self.live.core = match installed {
                    Some(version) if version >= release.version => Update::UpToDate(release, SystemTime::now()),
                    Some(_) => {
                        self.log(Level::Info, trf("The plugin system {version} is available.", &[("version", &release.version)]));
                        Update::Available(release)
                    }
                    None => Update::Available(release),
                };
                if std::mem::take(&mut self.install_core_wanted) {
                    self.install_core();
                }
            }
            Err(error) => {
                self.core_failures = self.core_failures.saturating_add(1);
                let wait = self.retry_delay(self.core_failures);
                self.next_core_check = Instant::now() + wait;
                self.live.core_retry = (self.session.document().core_updates != UpdateMode::Off).then(|| SystemTime::now() + wait);
                let minutes = wait.as_secs().div_ceil(60);
                self.log(
                    Level::Warning,
                    trf(
                        "Could not look for a new plugin system: {error} Trying again in {minutes} min.",
                        &[("error", &error), ("minutes", &minutes)],
                    ),
                );
                if std::mem::take(&mut self.install_core_wanted) {
                    self.fail(trf("The plugin system could not be downloaded: {error}", &[("error", &error)]));
                }
                self.live.core = Update::Failed(error);
            }
        }
    }

    fn core_installed(&mut self, result: Result<Version, String>) {
        self.live.work = None;
        let by_click = std::mem::take(&mut self.core_by_click);
        let release = self.live.core.release().cloned();
        match result {
            Ok(version) => {
                let text = trf("The plugin system {version} is installed.", &[("version", &version)]);
                self.log(Level::Info, text.clone());
                self.live.notices.push((text, false));
                self.live.failure = None;
                self.core_install_failures = 0;
                self.next_core_install = None;
                if let Some(release) = release {
                    self.live.core = Update::UpToDate(release, SystemTime::now());
                }
                let loads = self.live.status.as_ref().is_some_and(|status| status.hook.loads());
                if loads {
                    self.after_change(&trf("The plugin system {version} is ready.", &[("version", &version)]));
                } else if by_click && self.target().is_some() {
                    // A first installation: the loader goes in now. This may ask for
                    // administrator rights; the user clicked Install. An update that came by
                    // itself leaves a missing loader to the repair setting (see `upkeep`).
                    self.repair();
                }
            }
            Err(error) => {
                if let Some(release) = release {
                    self.live.core = Update::Available(release);
                }
                self.core_install_failures = self.core_install_failures.saturating_add(1);
                self.next_core_install = Some(Instant::now() + self.retry_delay(self.core_install_failures));
                let text = trf("The plugin system could not be installed: {error}", &[("error", &error)]);
                if by_click || self.core_install_failures == 1 {
                    self.fail(text);
                } else {
                    // It failed again by itself: the user has been told.
                    self.log(Level::Warning, text.clone());
                    self.live.failure = Some(text);
                }
            }
        }
        self.backend.refresh();
    }

    fn typora_started(&mut self) {
        self.log(Level::Info, tr("Typora was started."));
        let stale = self.live.checked_core.is_none_or(|checked| checked.elapsed().unwrap_or_default() > CHECK_ON_TYPORA_START_AFTER);
        if stale && self.session.document().core_updates != UpdateMode::Off && self.backend.check_core() {
            self.live.core = Update::Checking;
        }
        let attention = self.attention();
        match self.session.document().on_typora_start {
            OnTyporaStart::Always => self.show_requested = true,
            OnTyporaStart::WhenNeeded if attention.is_some() => self.show_requested = true,
            OnTyporaStart::Notify => {
                if let Some(text) = attention
                    && !self.window_visible
                {
                    self.backend.notify(tr("Plugin Keeper for Typora"), &text, &[("open", tr("Open"))], "attention");
                }
            }
            OnTyporaStart::WhenNeeded => {}
        }
    }

    /// The one thing that needs the user now, if anything: what Plugin Keeper cannot settle by
    /// itself. A restart that would load a change is not on this list: it has its own notice.
    pub fn attention(&self) -> Option<String> {
        let status = self.live.status.as_ref()?;
        let document = self.session.document();
        if let Some(failure) = &self.live.failure {
            return Some(failure.clone());
        }
        if status.typora.is_none() {
            return Some(tr("Typora was not found. Choose its folder in the settings.").to_owned());
        }
        if status.is_installed() && !status.hook.loads() && !self.loader_taken_out {
            let automatic = document.repair == RepairMode::Auto && self.route().is_some_and(|route| route != Route::Prompt);
            if !automatic || self.auto_repair_tried {
                return Some(tr("Typora no longer loads the plugin system. Repair puts it back.").to_owned());
            }
        }
        if let Some(release) = self.live.core.available()
            && status.is_installed()
            && document.core_updates != UpdateMode::Install
        {
            return Some(trf("The plugin system {version} is available.", &[("version", &release.version)]));
        }
        if let Some(release) = self.live.app.available()
            && (document.app_updates != UpdateMode::Install || !self.updates_itself() || self.app_update_blocked(release.version))
        {
            return Some(trf("Plugin Keeper {version} is available.", &[("version", &release.version)]));
        }
        None
    }

    // --- Upkeep ----------------------------------------------------------------------------

    /// How long to wait before the next look for updates after `failures` failed ones in a row.
    fn retry_delay(&self, failures: u32) -> Duration {
        let index = usize::try_from(failures.saturating_sub(1)).unwrap_or(usize::MAX).min(RETRY_AFTER.len() - 1);
        RETRY_AFTER.get(index).copied().unwrap_or(FIRST_CHECK).min(self.check_interval())
    }

    /// The regular time between two looks for updates, from the settings.
    fn check_interval(&self) -> Duration {
        Duration::from_secs(u64::from(self.session.document().check_hours) * 60 * 60)
    }

    /// Checks on schedule and moves things on as far as the settings allow. Runs once per
    /// frame: it reads what it needs and copies nothing big.
    fn upkeep(&mut self) {
        let document = self.session.document();
        let (core_updates, repair, app_updates) = (document.core_updates, document.repair, document.app_updates);
        let interval = self.check_interval();
        let now = Instant::now();
        if self.app_update_started.is_some_and(|(started, _)| now.saturating_duration_since(started) >= APP_UPDATE_WAIT) {
            let log = elevated::log_file().map_or_else(|| tr("not available").to_owned(), |path| path.display().to_string());
            self.app_update_failed(trf("The update of Plugin Keeper did not finish. Its log: {log}", &[("log", &log)]));
        }
        if core_updates != UpdateMode::Off && now >= self.next_core_check {
            self.next_core_check = now + interval;
            if self.backend.check_core() {
                self.live.core = Update::Checking;
            }
        }
        if app_updates != UpdateMode::Off && now >= self.next_app_check && self.app_update_started.is_none() {
            self.next_app_check = now + interval;
            if self.backend.check_app() {
                self.live.app = Update::Checking;
            }
        }
        let Some(status) = self.live.status.as_ref() else { return };
        let (installed, loader_missing) = (status.is_installed(), status.hook == HookStatus::Missing);
        if self.live.work.is_some() || self.backend.busy() {
            return;
        }
        // A new plugin system: installed at once. Typora keeps running the version it loaded.
        if core_updates == UpdateMode::Install
            && installed
            && self.next_core_install.is_none_or(|next| now >= next)
            && let Some(release) = self.live.core.available().cloned()
        {
            self.log(Level::Info, trf("Updating the plugin system to {version}.", &[("version", &release.version)]));
            self.start_core_installation(release, false);
            return;
        }
        // The loader went missing (a Typora update): put back once, without a prompt.
        if installed && loader_missing && repair == RepairMode::Auto && !self.auto_repair_tried {
            self.auto_repair_tried = true;
            match (self.route(), self.target()) {
                (Some(Route::Prompt), _) => {
                    self.log(Level::Warning, tr("Putting the loader back needs administrator rights: click Repair, or set up silent repairs."));
                    if !self.window_visible {
                        self.backend.notify(
                            tr("Typora was updated"),
                            tr("The plugin system is no longer loaded. Repair puts it back (asks for administrator rights)."),
                            &[("repair", tr("Repair")), ("open", tr("Open"))],
                            "repair",
                        );
                    }
                }
                (Some(route), Some(target)) => {
                    self.log(Level::Info, tr("Putting the plugin system's loader back into Typora."));
                    if self.backend.repair(route, target) {
                        self.live.work = Some(Work::Repairing);
                    }
                }
                _ => {}
            }
            return;
        }
        // A new Plugin Keeper: installed while the window is hidden, so nobody loses the window.
        if app_updates == UpdateMode::Install
            && self.updates_itself()
            && !self.window_visible
            && self.next_app_install.is_none_or(|next| now >= next)
            && self.live.app.available().is_some_and(|release| !self.app_update_blocked(release.version))
        {
            self.start_app_update(false);
        }
    }

    /// A one-line summary for the status bar and the tray tooltip: (tone, text).
    pub fn summary(&self) -> (Summary, String) {
        let Some(status) = &self.live.status else { return (Summary::Neutral, tr("Looking at Typora…").to_owned()) };
        if status.typora.is_none() {
            return (Summary::Warn, tr("Typora not found").to_owned());
        }
        let Some(installed) = &status.installed else { return (Summary::Neutral, tr("Plugin system not installed").to_owned()) };
        if !status.hook.loads() {
            return (Summary::Warn, tr("Typora does not load the plugin system").to_owned());
        }
        if !installed.core_present {
            return (Summary::Bad, trf("The files of the plugin system {version} are incomplete", &[("version", &installed.loader.core_version)]));
        }
        if self.restart_reason.is_some() {
            return (Summary::Info, tr("Restart Typora to load the change").to_owned());
        }
        (Summary::Good, trf("Plugin system {version} active", &[("version", &installed.loader.core_version)]))
    }
}

/// The tone of [`Controller::summary`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Summary {
    Neutral,
    Good,
    Info,
    Warn,
    Bad,
}

/// This build's version.
pub fn own_version() -> Version {
    Version::parse(VERSION).unwrap_or(Version::new(0, 0, 0))
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|metadata| metadata.modified()).ok()
}

/// The settings file's bytes; waits a moment for a program that holds the file (a virus scanner
/// right after the sign-in).
fn read_settings(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut tries = 1;
    loop {
        match std::fs::read(path) {
            Err(error) if files::is_held(&error) && tries < READ_TRIES => {
                tries += 1;
                std::thread::sleep(READ_WAIT);
            }
            other => return other,
        }
    }
}

/// Whether none of the Typora processes of `before` runs any more.
fn replaced(before: &Status, now: Option<&Status>) -> bool {
    now.is_some_and(|now| before.running.iter().all(|process| !now.running.contains(process)))
}

/// `time` as Windows counts it for processes: steps of 100 ns since 1601.
pub fn filetime(time: SystemTime) -> u64 {
    /// Seconds from 1601 to 1970.
    const EPOCH: u64 = 11_644_473_600;
    let since = time.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    u64::try_from((u128::from(EPOCH) * 1_000_000_000 + since.as_nanos()) / 100).unwrap_or(u64::MAX)
}
