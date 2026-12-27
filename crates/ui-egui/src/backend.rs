//! Everything the window needs from the system, behind one type, so the frame never blocks.
//!
//! The [`Backend`] owns two threads: a worker for the slow jobs (downloads, the elevated steps,
//! restarting Typora) and a watcher that takes Typora's pulse every two seconds and looks at
//! everything again when something moved. Requests return at once; answers arrive as
//! [`Outcome`]s on a later frame. A headless backend answers nothing, which is what the UI tests
//! and the offscreen renderer use.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pluginkeeper_core::release::{Release, Version};
use pluginkeeper_typora::elevated::{self, Route, TaskState};
use pluginkeeper_typora::restart::Restarted;
use pluginkeeper_typora::status::{self, Pulse, Status};
use pluginkeeper_typora::window_html::HookStatus;
use pluginkeeper_typora::{files, net, restart, window_html};
use pluginkeeper_winsys::{autostart, elevate, tasks, toast, update};

use crate::{APP_ID, APP_NAME};

/// This app's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The name of the autostart entry.
pub const AUTOSTART_NAME: &str = "Plugin Keeper for Typora";
/// How often the watcher takes Typora's pulse.
const PULSE_EVERY: Duration = Duration::from_secs(2);
/// A full look at least this often, even when nothing seemed to move.
const PROBE_EVERY: Duration = Duration::from_secs(60);
/// How long a repair through the task may take before it counts as failed.
const TASK_WAIT: Duration = Duration::from_secs(30);
/// How long the UAC prompt and the step behind it may take.
const PROMPT_WAIT: Duration = Duration::from_secs(300);

/// The `window.html` a step works on, and the Typora version it belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub window_html: PathBuf,
    pub typora_version: String,
}

/// A slow job for the worker.
enum Job {
    Tasks,
    CheckCore,
    InstallCore(Release),
    Repair(Route, Target),
    Setup,
    Remove(Route, Option<Target>),
    Restore { name: String, route: Route, target: Target },
    RestartTypora(PathBuf),
    CheckApp,
    InstallApp,
    Changelog,
    Autostart(bool),
    Notify { title: String, text: String, buttons: Vec<(String, String)>, tag: String },
}

impl Job {
    fn name(&self) -> &'static str {
        match self {
            Job::Tasks => "tasks",
            Job::CheckCore => "checkCore",
            Job::InstallCore(_) => "installCore",
            Job::Repair(..) => "repair",
            Job::Setup => "setup",
            Job::Remove(..) => "remove",
            Job::Restore { .. } => "restore",
            Job::RestartTypora(_) => "restartTypora",
            Job::CheckApp => "checkApp",
            Job::InstallApp => "installApp",
            Job::Changelog => "changelog",
            Job::Autostart(_) => "autostart",
            Job::Notify { .. } => "notify",
        }
    }
}

/// How a step that changes Typora's files went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Done {
    pub message: String,
    /// Whether anything changed (a repair may find the loader already there).
    pub changed: bool,
}

fn done(message: impl Into<String>, changed: bool) -> Done {
    Done { message: message.into(), changed }
}

/// What the backend learned.
#[derive(Debug)]
pub enum Outcome {
    Status(Box<Status>),
    Tasks(TaskState),
    CoreChecked(Result<Release, String>),
    CoreInstalled(Result<Version, String>),
    Repaired(Result<Done, String>),
    SetUp(Result<Done, String>),
    Removed(Result<Done, String>),
    Restored(Result<Done, String>),
    TyporaRestarted(Result<Restarted, String>),
    AppChecked(Result<Release, String>),
    AppInstallStarted(Result<(), String>),
    Changelog(Result<String, String>),
    Autostart(Result<bool, String>),
    /// A click on a notification: the button's argument, or `open`.
    NotificationClicked(String),
}

struct Real {
    jobs: Sender<Job>,
    answers: Receiver<Outcome>,
    /// Ask the watcher for a full look now.
    probe_now: Arc<AtomicBool>,
    /// The Typora folder the user set, for the watcher.
    typora_folder: Arc<Mutex<Option<PathBuf>>>,
    /// Set while a job runs.
    busy: Arc<AtomicBool>,
}

pub struct Backend {
    real: Option<Real>,
    /// For tests: the names of the jobs a headless backend was given.
    recorder: Option<Arc<Mutex<Vec<&'static str>>>>,
}

impl Backend {
    /// A backend that does nothing (tests, offscreen rendering).
    pub fn headless() -> Self {
        Self { real: None, recorder: None }
    }

    /// A headless backend that writes down the jobs it is given (by name), for tests of the
    /// controller's decisions.
    pub fn recording() -> (Self, Arc<Mutex<Vec<&'static str>>>) {
        let jobs = Arc::new(Mutex::new(Vec::new()));
        (Self { real: None, recorder: Some(jobs.clone()) }, jobs)
    }

    /// Starts the worker and the watcher. `wake` asks for a frame when an answer arrived.
    pub fn start(wake: impl Fn() + Send + Sync + Clone + 'static, typora_folder: Option<PathBuf>) -> Self {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let (answers_tx, answers) = mpsc::channel::<Outcome>();
        let probe_now = Arc::new(AtomicBool::new(true));
        let shared_folder = Arc::new(Mutex::new(typora_folder));
        let busy = Arc::new(AtomicBool::new(false));
        {
            let (answers, wake, busy) = (answers_tx.clone(), wake.clone(), busy.clone());
            let spawned = std::thread::Builder::new().name("pluginkeeper-worker".to_owned()).spawn(move || worker(&inbox, &answers, &wake, &busy));
            if let Err(error) = spawned {
                log::error!("pluginkeeper: the worker thread could not start: {error}");
            }
        }
        {
            let (answers, probe_now, folder) = (answers_tx, probe_now.clone(), shared_folder.clone());
            let spawned =
                std::thread::Builder::new().name("pluginkeeper-watcher".to_owned()).spawn(move || watcher(&answers, &wake, &probe_now, &folder));
            if let Err(error) = spawned {
                log::error!("pluginkeeper: the watcher thread could not start: {error}");
            }
        }
        Self { real: Some(Real { jobs, answers, probe_now, typora_folder: shared_folder, busy }), recorder: None }
    }

    pub fn is_headless(&self) -> bool {
        self.real.is_none() && self.recorder.is_none()
    }

    /// Whether a job runs now.
    pub fn busy(&self) -> bool {
        self.real.as_ref().is_some_and(|real| real.busy.load(Ordering::Relaxed))
    }

    fn send(&self, job: Job) -> bool {
        if let Some(recorder) = &self.recorder {
            recorder.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(job.name());
            return true;
        }
        self.real.as_ref().is_some_and(|real| real.jobs.send(job).is_ok())
    }

    /// Asks for a full look at everything now.
    pub fn refresh(&self) {
        if let Some(real) = &self.real {
            real.probe_now.store(true, Ordering::Relaxed);
        }
    }

    /// Tells the watcher where Typora is when the user set its folder.
    pub fn set_typora_folder(&self, folder: Option<PathBuf>) {
        if let Some(real) = &self.real {
            *real.typora_folder.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = folder;
            real.probe_now.store(true, Ordering::Relaxed);
        }
    }

    pub fn query_tasks(&self) -> bool {
        self.send(Job::Tasks)
    }

    pub fn check_core(&self) -> bool {
        self.send(Job::CheckCore)
    }

    pub fn install_core(&self, release: Release) -> bool {
        self.send(Job::InstallCore(release))
    }

    pub fn repair(&self, route: Route, target: Target) -> bool {
        self.send(Job::Repair(route, target))
    }

    pub fn setup(&self) -> bool {
        self.send(Job::Setup)
    }

    pub fn remove(&self, route: Route, target: Option<Target>) -> bool {
        self.send(Job::Remove(route, target))
    }

    pub fn restore(&self, name: String, route: Route, target: Target) -> bool {
        self.send(Job::Restore { name, route, target })
    }

    pub fn restart_typora(&self, exe: PathBuf) -> bool {
        self.send(Job::RestartTypora(exe))
    }

    pub fn check_app(&self) -> bool {
        self.send(Job::CheckApp)
    }

    pub fn install_app(&self) -> bool {
        self.send(Job::InstallApp)
    }

    pub fn load_changelog(&self) -> bool {
        self.send(Job::Changelog)
    }

    pub fn set_autostart(&self, on: bool) -> bool {
        self.send(Job::Autostart(on))
    }

    /// Shows a Windows notification; a click comes back as [`Outcome::NotificationClicked`].
    pub fn notify(&self, title: &str, text: &str, buttons: &[(&str, &str)], tag: &str) -> bool {
        let buttons = buttons.iter().map(|(argument, label)| ((*argument).to_owned(), (*label).to_owned())).collect();
        self.send(Job::Notify { title: title.to_owned(), text: text.to_owned(), buttons, tag: tag.to_owned() })
    }

    /// What arrived since the last call.
    pub fn poll(&self) -> Vec<Outcome> {
        self.real.as_ref().map(|real| real.answers.try_iter().collect()).unwrap_or_default()
    }
}

/// The watcher: Typora's pulse every two seconds, a full look when it moved.
fn watcher(answers: &Sender<Outcome>, wake: &(impl Fn() + Send + Sync), probe_now: &AtomicBool, folder: &Mutex<Option<PathBuf>>) {
    let mut last: Option<(Status, Pulse)> = None;
    let mut probed = Instant::now();
    loop {
        let asked = probe_now.swap(false, Ordering::Relaxed);
        let moved = last.as_ref().is_none_or(|(status, pulse)| status::pulse(status) != *pulse);
        if asked || moved || probed.elapsed() >= PROBE_EVERY {
            let folder = folder.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
            let status = status::probe(folder.as_deref());
            let pulse = status::pulse(&status);
            probed = Instant::now();
            let changed = last.as_ref().is_none_or(|(before, _)| *before != status);
            last = Some((status.clone(), pulse));
            if changed {
                if answers.send(Outcome::Status(Box::new(status))).is_err() {
                    return;
                }
                wake();
            }
        }
        std::thread::sleep(PULSE_EVERY);
    }
}

fn worker(inbox: &Receiver<Job>, answers: &Sender<Outcome>, wake: &(impl Fn() + Send + Sync + Clone + 'static), busy: &AtomicBool) {
    loop {
        let job = match inbox.recv_timeout(Duration::from_secs(3600)) {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        busy.store(true, Ordering::Relaxed);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(job, answers, wake)));
        busy.store(false, Ordering::Relaxed);
        let outcome = outcome.unwrap_or_else(|_| {
            log::error!("pluginkeeper: a background job panicked");
            Some(Outcome::Repaired(Err("Something went wrong in the background.".to_owned())))
        });
        if let Some(outcome) = outcome
            && answers.send(outcome).is_err()
        {
            return;
        }
        wake();
    }
}

fn run(job: Job, answers: &Sender<Outcome>, wake: &(impl Fn() + Send + Sync + Clone + 'static)) -> Option<Outcome> {
    Some(match job {
        Job::Tasks => Outcome::Tasks(elevated::task_state()),
        Job::CheckCore => Outcome::CoreChecked(net::latest(VERSION)),
        Job::InstallCore(release) => Outcome::CoreInstalled(install_core(&release)),
        Job::Repair(route, target) => Outcome::Repaired(repair(route, &target)),
        Job::Setup => Outcome::SetUp(prompt(elevated::ARG_SETUP)),
        Job::Remove(route, target) => Outcome::Removed(remove(route, target.as_ref())),
        Job::Restore { name, route, target } => Outcome::Restored(restore(&name, route, &target)),
        Job::RestartTypora(exe) => Outcome::TyporaRestarted(restart::restart(&exe)),
        Job::CheckApp => Outcome::AppChecked(update::check(VERSION)),
        Job::InstallApp => Outcome::AppInstallStarted(tasks::run(elevated::TASK_UPDATE)),
        Job::Changelog => Outcome::Changelog(net::changelog(VERSION)),
        Job::Autostart(on) => Outcome::Autostart(set_autostart(on)),
        Job::Notify { title, text, buttons, tag } => {
            let buttons: Vec<(&str, &str)> = buttons.iter().map(|(argument, label)| (argument.as_str(), label.as_str())).collect();
            let (answers, wake) = (answers.clone(), wake.clone());
            let shown = toast::show(APP_ID, &toast::Toast { title: &title, text: &text, buttons: &buttons, tag: &tag }, move |argument| {
                let _ = answers.send(Outcome::NotificationClicked(argument.to_owned()));
                wake();
            });
            if let Err(error) = shown {
                log::warn!("pluginkeeper: {error}");
            }
            return None;
        }
    })
}

/// Downloads a release and puts it in place, making the plugin folder's link first if needed.
fn install_core(release: &Release) -> Result<Version, String> {
    let paths = files::Paths::for_user().ok_or("The user's folders (APPDATA, USERPROFILE) are not known.")?;
    let archive = net::archive(release, VERSION, &AtomicBool::new(false))?;
    let root = files::ensure_link(&paths)?;
    files::install_archive(&archive, &root)
}

/// The path of this app's executable, for the elevated steps.
fn own_exe() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|error| format!("This program's own path is not known: {error}"))
}

/// Runs an elevated step through the UAC prompt and reads its exit code.
fn prompt(args: &str) -> Result<Done, String> {
    let code = elevate::run(&own_exe()?, args, PROMPT_WAIT).map_err(|error| error.to_string())?;
    step_result(code)
}

/// What an elevated step's exit code means. Only a changed `window.html` counts as a change:
/// that is what Typora must restart for.
fn step_result(code: u32) -> Result<Done, String> {
    match code {
        elevated::EXIT_DONE => Ok(done("Done.", true)),
        elevated::EXIT_NOTHING_TO_DO => Ok(done("Nothing needed to change.", false)),
        elevated::EXIT_ONLY_TASKS => Ok(done("Silent repairs and updates are set up.", false)),
        elevated::EXIT_OTHER_ACCOUNT => {
            Ok(done("Done. Silent repairs were not set up: they need an account that is an administrator itself. Repairs will ask each time.", true))
        }
        code => Err(format!("The step with administrator rights failed (code {code}). Its log: {}", log_hint())),
    }
}

fn log_hint() -> String {
    elevated::log_file().map_or_else(|| "not available".to_owned(), |path| path.display().to_string())
}

/// Puts the loader into `window.html` by the given route.
fn repair(route: Route, target: &Target) -> Result<Done, String> {
    match route {
        Route::Direct => {
            let backups = pluginkeeper_typora::backups_folder().ok_or("There is no folder for backups.")?;
            let changed = window_html::add_loader(&target.window_html, &backups, &target.typora_version)?;
            Ok(if changed.changed {
                done("The loader was written into window.html.", true)
            } else {
                done("window.html already loads the plugin system.", false)
            })
        }
        Route::Task => {
            // Exactly once: a loader that is there twice loads too, and is repaired as well.
            let right = || window_html::status(Some(&target.window_html)) == HookStatus::Present;
            if right() {
                return Ok(done("window.html already loads the plugin system.", false));
            }
            tasks::run(elevated::TASK_REPAIR)?;
            // The task runs on its own; its work shows in window.html.
            let started = Instant::now();
            while started.elapsed() < TASK_WAIT {
                std::thread::sleep(Duration::from_millis(500));
                if right() {
                    return Ok(done("The loader was put back without a prompt.", true));
                }
            }
            Err(format!("The repair task did not put the loader back. Its log: {}", log_hint()))
        }
        Route::Prompt => prompt(elevated::ARG_REPAIR),
    }
}

/// Takes the loader out and removes the link: Typora starts without the plugin system. The files,
/// the plugins and their settings stay.
fn remove(route: Route, target: Option<&Target>) -> Result<Done, String> {
    match (route, target) {
        (Route::Direct, Some(target)) => {
            window_html::remove_loader(&target.window_html)?;
        }
        (Route::Direct, None) => {}
        (Route::Task | Route::Prompt, _) => {
            prompt(elevated::ARG_UNHOOK)?;
        }
    }
    if let Some(paths) = files::Paths::for_user() {
        files::remove_link(&paths)?;
    }
    Ok(done("The plugin system was removed from Typora. Your plugins and their settings are kept.", true))
}

fn restore(name: &str, route: Route, target: &Target) -> Result<Done, String> {
    match route {
        Route::Direct => {
            let folder = pluginkeeper_typora::backups_folder().ok_or("There is no backup folder.")?;
            pluginkeeper_typora::backups::restore(&folder, name, &target.window_html, &target.typora_version)?;
            Ok(done(format!("{name} was put back."), true))
        }
        Route::Task | Route::Prompt => prompt(&format!("{} {name}", elevated::ARG_RESTORE)).map(|_| done(format!("{name} was put back."), true)),
    }
}

/// Starts (or stops starting) the app at sign-in, hidden in the notification area. Returns what
/// is in effect afterwards.
fn set_autostart(on: bool) -> Result<bool, String> {
    if on {
        let exe = own_exe()?;
        autostart::enable(AUTOSTART_NAME, &exe, elevated::ARG_BACKGROUND)?;
    } else {
        autostart::disable(AUTOSTART_NAME)?;
    }
    Ok(autostart::command(AUTOSTART_NAME).is_some())
}

/// Registers the app's name for its notifications (once at start).
pub fn register_notifications(icon_png: Option<&std::path::Path>) {
    if let Err(error) = toast::register(APP_ID, APP_NAME, icon_png) {
        log::warn!("pluginkeeper: notifications are not registered: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_step_that_changed_typora_counts_as_a_change() {
        let changed = |code| step_result(code).map(|done| done.changed);
        assert_eq!(changed(elevated::EXIT_DONE), Ok(true));
        assert_eq!(changed(elevated::EXIT_NOTHING_TO_DO), Ok(false));
        assert_eq!(changed(elevated::EXIT_ONLY_TASKS), Ok(false), "registering the tasks needs no restart of Typora");
        assert!(changed(elevated::EXIT_FAILED).is_err());
        assert!(changed(0xC000_0005).is_err(), "a step that crashed");
    }
}
