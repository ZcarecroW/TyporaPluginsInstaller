#![forbid(unsafe_code)]

//! `pluginkeeper-cli`: everything Plugin Keeper does, without a window, for scripts and agents.
//!
//! Conventions: results as JSON on stdout (pretty, or one line with `--compact`), `error: …` on
//! stderr; exit 0 on success, 1 when the step failed, 2 on a usage error.
//!
//! The steps that change Typora's `window.html` (`repair`, `remove`, `install` on a Typora under
//! Program Files) need administrator rights: run them from an elevated terminal, or let the app
//! do them (it uses its scheduled task or the UAC prompt). The CLI never asks for rights itself.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use clap::{Parser, Subcommand};
use pluginkeeper_engine::{Session, commands};
use pluginkeeper_typora::files::{self, LinkState, Paths};
use pluginkeeper_typora::status::{self, Status};
use pluginkeeper_typora::window_html::{self, HookStatus};
use pluginkeeper_typora::{backups_folder, elevated, net, restart};
use pluginkeeper_winsys::files::write_atomic;
use serde_json::{Value, json};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Parser)]
#[command(name = "pluginkeeper-cli", version, about = "Install, update and repair Typora's community plugin system from scripts")]
struct Cli {
    /// Print JSON on one line.
    #[arg(long, global = true)]
    compact: bool,
    /// Typora's folder, when it is not where its installer puts it.
    #[arg(long, global = true)]
    typora: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Where everything stands: Typora, the loader, the plugin system, plugins, backups, tasks.
    Status,
    /// The newest releases of the plugin system and of Plugin Keeper (asks GitHub).
    Check,
    /// Downloads the newest plugin system and puts it in place; writes the loader if this
    /// process may (an elevated terminal, or Typora installed for the user only).
    Install,
    /// Writes the loader into Typora's window.html (needs administrator rights for a Typora
    /// under Program Files).
    Repair,
    /// Takes the loader out of window.html and removes the plugin folder's link. Plugins and
    /// their settings stay.
    Remove,
    /// Closes Typora the way its close button does and starts it again.
    RestartTypora,
    /// The installed community plugins.
    Plugins,
    /// The backups of window.html.
    Backups,
    /// The settings and every settings command with its parameters.
    Commands,
    /// Runs one settings command on the app's settings file (the running app picks it up).
    Run {
        /// Command id, as listed by `commands`.
        id: String,
        /// Parameters as a JSON object.
        #[arg(long, default_value = "null")]
        params: String,
    },
}

#[derive(Debug, thiserror::Error)]
enum CliError {
    #[error("{0}")]
    Failed(String),
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("{path}: {source}")]
    Format { path: PathBuf, source: pluginkeeper_engine::FormatError },
    #[error("--params is not JSON: {0}")]
    Params(serde_json::Error),
    #[error(transparent)]
    Command(#[from] pluginkeeper_engine::CommandError),
}

impl From<String> for CliError {
    fn from(text: String) -> Self {
        CliError::Failed(text)
    }
}

fn main() -> ExitCode {
    // clap exits with 2 on a usage error and 0 for --help and --version.
    let cli = Cli::parse();
    let compact = cli.compact;
    match execute(cli) {
        Ok(value) => {
            let text = if compact { serde_json::to_string(&value) } else { serde_json::to_string_pretty(&value) };
            let _ = writeln!(std::io::stdout(), "{}", text.unwrap_or_else(|_| "null".to_owned()));
            ExitCode::SUCCESS
        }
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn execute(cli: Cli) -> Result<Value, CliError> {
    let settings_path = pluginkeeper_engine::settings_file(std::env::var_os("APPDATA").map(PathBuf::from));
    // No settings yet are the defaults. Settings that cannot be read are not: changing one would
    // write the defaults over all the others.
    let settings = match load(&settings_path) {
        Ok(settings) => settings,
        Err(CliError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => Session::default(),
        Err(error) if matches!(cli.command, Command::Run { .. }) => return Err(error),
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "warning: going on without the settings: {error}");
            Session::default()
        }
    };
    let folder = cli.typora.clone().or_else(|| settings.document().typora_folder.clone().map(PathBuf::from));
    let look = || status::probe(folder.as_deref());
    match cli.command {
        Command::Status => Ok(status_json(&look(), true)),
        Command::Check => {
            let core = net::latest(VERSION)
                .map(|release| json!({ "version": release.version.to_string(), "published": release.published, "page": release.page }));
            let app =
                pluginkeeper_winsys::update::check(VERSION).map(|release| json!({ "version": release.version.to_string(), "page": release.page }));
            let installed = look().installed.map(|installed| installed.loader.core_version.to_string());
            Ok(json!({
                "pluginSystem": { "installed": installed, "newest": core.as_ref().ok(), "error": core.as_ref().err() },
                "pluginKeeper": { "running": VERSION, "newest": app.as_ref().ok(), "error": app.as_ref().err() },
            }))
        }
        Command::Install => {
            let release = net::latest(VERSION)?;
            let archive = net::archive(&release, VERSION, &AtomicBool::new(false))?;
            let paths = Paths::for_user().ok_or_else(|| "APPDATA or USERPROFILE is not set".to_owned())?;
            let root = files::ensure_link(&paths)?;
            let version = files::install_archive(&archive, &root)?;
            let now = look();
            let loader = match (&now.hook, now.writable) {
                (hook, _) if hook.loads() => json!("in place"),
                (HookStatus::Missing, true) => json!(write_loader(&now)?),
                (HookStatus::Missing, false) => {
                    json!("missing: run `pluginkeeper-cli repair` from an elevated terminal, or click Repair in Plugin Keeper")
                }
                (other, _) => json!(format!("{other:?}")),
            };
            Ok(json!({ "installed": version.to_string(), "folder": root, "loader": loader, "typoraRunning": now.typora_running() }))
        }
        Command::Repair => {
            let now = look();
            Ok(json!({ "result": write_loader(&now)? }))
        }
        Command::Remove => {
            let now = look();
            let path =
                now.typora.as_ref().and_then(|typora| typora.window_html.clone()).ok_or_else(|| "Typora's window.html was not found".to_owned())?;
            let changed = window_html::remove_loader(&path).map_err(|error| format!("{error} (run this from an elevated terminal)"))?;
            let unlinked = Paths::for_user().map(|paths| files::remove_link(&paths)).transpose()?.unwrap_or(false);
            Ok(json!({ "loaderRemoved": changed.changed, "linkRemoved": unlinked }))
        }
        Command::RestartTypora => {
            let now = look();
            let typora = now.typora.ok_or_else(|| "Typora was not found".to_owned())?;
            let outcome = restart::restart(&typora.exe)?;
            Ok(json!({ "outcome": format!("{outcome:?}") }))
        }
        Command::Plugins => Ok(plugins_json(&look())),
        Command::Backups => {
            let now = look();
            Ok(json!({
                "folder": now.backups_folder,
                "backups": now.backups.iter().map(|backup| json!({ "name": backup.name, "typoraVersion": backup.typora_version, "size": backup.size })).collect::<Vec<_>>(),
            }))
        }
        Command::Commands => Ok(json!({ "settings": settings.document(), "file": settings_path, "commands": commands::list(&settings) })),
        Command::Run { id, params } => {
            let params: Value = serde_json::from_str(&params).map_err(CliError::Params)?;
            let mut session = settings;
            let result = session.execute(&id, &params)?;
            save(&session, &settings_path)?;
            Ok(json!({ "result": result, "settings": session.document() }))
        }
    }
}

/// Writes the loader directly (this process must be allowed to write window.html).
fn write_loader(status: &Status) -> Result<String, CliError> {
    if !status.is_installed() {
        return Err(CliError::Failed("the plugin system is not installed; run `pluginkeeper-cli install` first".to_owned()));
    }
    let typora = status.typora.as_ref().ok_or_else(|| "Typora was not found".to_owned())?;
    let path = typora.window_html.as_deref().ok_or_else(|| "Typora's window.html was not found".to_owned())?;
    let backups = backups_folder().ok_or_else(|| "there is no folder for backups".to_owned())?;
    let changed = window_html::add_loader(path, &backups, typora.version.as_deref().unwrap_or("unknown"))
        .map_err(|error| format!("{error} (writing window.html under Program Files needs an elevated terminal)"))?;
    Ok(if changed.changed { "written".to_owned() } else { "already in place".to_owned() })
}

fn status_json(status: &Status, with_tasks: bool) -> Value {
    let tasks = with_tasks.then(elevated::task_state);
    json!({
        "typora": status.typora.as_ref().map(|typora| json!({
            "folder": typora.folder, "version": typora.version, "windowHtml": typora.window_html,
            "foundBy": format!("{:?}", typora.found_by), "running": status.typora_running(),
        })),
        "loader": match &status.hook {
            HookStatus::Present => json!("present"),
            HookStatus::Duplicated => json!("present twice"),
            HookStatus::Missing => json!("missing"),
            HookStatus::NoFile => json!("no window.html"),
            HookStatus::Unreadable(why) => json!(format!("unreadable: {why}")),
        },
        "windowHtmlWritable": status.writable,
        "pluginFolder": {
            "link": status.paths.as_ref().map(|paths| &paths.link),
            "state": match &status.link {
                LinkState::Linked(target) => json!({ "linkedTo": target }),
                LinkState::Folder => json!("folder"),
                LinkState::Missing => json!("missing"),
                LinkState::Broken(target) => json!({ "brokenLinkTo": target }),
            },
        },
        "pluginSystem": status.installed.as_ref().map(|installed| json!({
            "version": installed.loader.core_version.to_string(), "debug": installed.loader.debug,
            "complete": installed.core_present, "versionsOnDisk": installed.versions.iter().map(ToString::to_string).collect::<Vec<_>>(),
        })),
        "active": status.active(),
        "plugins": status.plugins.len(),
        "backups": status.backups.len(),
        "installedCopy": status.installed_copy,
        "tasks": tasks.map(|tasks| json!({ "repair": tasks.repair, "update": tasks.update, "start": tasks.start })),
    })
}

fn plugins_json(status: &Status) -> Value {
    status
        .plugins
        .iter()
        .map(|plugin| {
            let manifest = &plugin.manifest;
            json!({ "id": manifest.id, "name": manifest.name, "version": manifest.version, "author": manifest.author, "enabled": plugin.enabled, "repo": manifest.repo })
        })
        .collect()
}

fn load(path: &Path) -> Result<Session, CliError> {
    let bytes = std::fs::read(path).map_err(|source| CliError::Io { path: path.to_owned(), source })?;
    Session::load(&bytes).map_err(|source| CliError::Format { path: path.to_owned(), source })
}

fn save(session: &Session, path: &Path) -> Result<(), CliError> {
    let bytes = session.save().map_err(|source| CliError::Format { path: path.to_owned(), source })?;
    // The running app reads the file as soon as it changes: never half of it.
    write_atomic(path, &bytes).map_err(|source| CliError::Io { path: path.to_owned(), source })
}
