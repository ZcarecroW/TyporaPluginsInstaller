//! The command catalog: the one list of every change the settings can undergo.
//!
//! Buttons, shortcuts, the CLI and automation all name commands by these ids. Ids are stable
//! API: rename a label freely, never an id. To add a setting, add one spec with its `run`
//! function: the CLI, automation and the hostile-parameter sweep then reach it with no further
//! wiring.
//!
//! A command called without parameters uses a default: a switch flips, a choice goes back to
//! its default value. It never asks.

use pluginkeeper_core::{CHECK_HOURS, OnTyporaStart, RepairMode, UpdateMode};
use serde_json::{Value, json};

use crate::{CommandError, Session};

pub const UNDO: &str = "edit.undo";
pub const REDO: &str = "edit.redo";
pub const SET_START_WITH_WINDOWS: &str = "settings.setStartWithWindows";
pub const SET_CORE_UPDATES: &str = "settings.setCoreUpdates";
pub const SET_REPAIR: &str = "settings.setRepair";
pub const SET_APP_UPDATES: &str = "settings.setAppUpdates";
pub const SET_ON_TYPORA_START: &str = "settings.setOnTyporaStart";
pub const SET_RESTART_NOTICE: &str = "settings.setRestartNotice";
pub const SET_CHECK_HOURS: &str = "settings.setCheckHours";
pub const SET_TYPORA_FOLDER: &str = "settings.setTyporaFolder";
pub const RESET: &str = "settings.reset";

pub type Run = fn(&mut Session, &Value) -> Result<Value, CommandError>;
/// `Err` says why the command cannot run now, in a sentence a user can read.
pub type Enabled = fn(&Session) -> Result<(), &'static str>;

/// Everything the UI, the CLI and the documentation need to know about a command.
#[derive(Clone, Copy)]
pub struct CommandSpec {
    pub id: &'static str,
    /// English label; it is also the translation key.
    pub label: &'static str,
    /// Menu placement, for example `["Edit"]`. Empty: not in the menus.
    pub menu: &'static [&'static str],
    /// Default shortcut (`"Ctrl+Shift+Z"`).
    pub shortcut: Option<&'static str>,
    /// The parameters, for people and automation clients. `?` marks an optional one.
    pub params: &'static str,
    pub enabled: Enabled,
    pub run: Run,
}

const CATALOG: &[CommandSpec] = &[
    CommandSpec { id: UNDO, label: "Undo", menu: &["Edit"], shortcut: Some("Ctrl+Z"), params: "{}", enabled: can_undo, run: undo },
    CommandSpec { id: REDO, label: "Redo", menu: &["Edit"], shortcut: Some("Ctrl+Y"), params: "{}", enabled: can_redo, run: redo },
    CommandSpec {
        id: SET_START_WITH_WINDOWS,
        label: "Start with Windows",
        menu: &[],
        shortcut: None,
        params: "{on?: bool} (none: flip)",
        enabled: always,
        run: set_start_with_windows,
    },
    CommandSpec {
        id: SET_CORE_UPDATES,
        label: "Plugin system updates",
        menu: &[],
        shortcut: None,
        params: "{mode?: install|notify|off} (none: install)",
        enabled: always,
        run: set_core_updates,
    },
    CommandSpec {
        id: SET_REPAIR,
        label: "Repair after Typora updates",
        menu: &[],
        shortcut: None,
        params: "{mode?: auto|notify|off} (none: auto)",
        enabled: always,
        run: set_repair,
    },
    CommandSpec {
        id: SET_APP_UPDATES,
        label: "Plugin Keeper updates",
        menu: &[],
        shortcut: None,
        params: "{mode?: install|notify|off} (none: install)",
        enabled: always,
        run: set_app_updates,
    },
    CommandSpec {
        id: SET_ON_TYPORA_START,
        label: "When Typora starts",
        menu: &[],
        shortcut: None,
        params: "{mode?: whenNeeded|always|notify} (none: whenNeeded)",
        enabled: always,
        run: set_on_typora_start,
    },
    CommandSpec {
        id: SET_RESTART_NOTICE,
        label: "Offer to restart Typora",
        menu: &[],
        shortcut: None,
        params: "{on?: bool} (none: flip)",
        enabled: always,
        run: set_restart_notice,
    },
    CommandSpec {
        id: SET_CHECK_HOURS,
        label: "Hours between update checks",
        menu: &[],
        shortcut: None,
        params: "{hours: 1..168}",
        enabled: always,
        run: set_check_hours,
    },
    CommandSpec {
        id: SET_TYPORA_FOLDER,
        label: "Typora's folder",
        menu: &[],
        shortcut: None,
        params: "{folder?: path} (none: find it automatically)",
        enabled: always,
        run: set_typora_folder,
    },
    CommandSpec { id: RESET, label: "Reset all settings", menu: &[], shortcut: None, params: "{}", enabled: always, run: reset },
];

/// Every command.
pub fn catalog() -> &'static [CommandSpec] {
    CATALOG
}

pub fn find(id: &str) -> Option<&'static CommandSpec> {
    CATALOG.iter().find(|spec| spec.id == id)
}

/// The catalog as JSON, for `pluginkeeper-cli commands` and automation clients.
pub fn list(session: &Session) -> Value {
    CATALOG
        .iter()
        .map(|spec| {
            let enabled = (spec.enabled)(session);
            json!({
                "id": spec.id, "label": spec.label, "menu": spec.menu, "shortcut": spec.shortcut, "params": spec.params,
                "enabled": enabled.is_ok(), "why": enabled.err(),
            })
        })
        .collect()
}

fn always(_: &Session) -> Result<(), &'static str> {
    Ok(())
}

fn can_undo(session: &Session) -> Result<(), &'static str> {
    if session.can_undo() { Ok(()) } else { Err("There is nothing to undo.") }
}

fn can_redo(session: &Session) -> Result<(), &'static str> {
    if session.can_redo() { Ok(()) } else { Err("There is nothing to redo.") }
}

fn undo(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    Ok(json!({ "undone": session.undo() }))
}

fn redo(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    Ok(json!({ "redone": session.redo() }))
}

/// `on` as given, or the opposite of `current` when there is none.
fn switch(params: &Value, command: &'static str, current: bool) -> Result<bool, CommandError> {
    match params.get("on") {
        None | Some(Value::Null) => Ok(!current),
        Some(value) => value.as_bool().ok_or(CommandError::BadParam { command, name: "on", expected: "true or false" }),
    }
}

/// `mode` read by `parse`, or `default` when there is none.
fn mode<T>(params: &Value, command: &'static str, expected: &'static str, default: T, parse: fn(&str) -> Option<T>) -> Result<T, CommandError> {
    match params.get("mode") {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value.as_str().and_then(parse).ok_or(CommandError::BadParam { command, name: "mode", expected }),
    }
}

fn set_start_with_windows(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let on = switch(params, SET_START_WITH_WINDOWS, session.document().start_with_windows)?;
    session.edit(|document| {
        document.start_with_windows = on;
        Ok(json!({ "on": on }))
    })
}

fn set_restart_notice(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let on = switch(params, SET_RESTART_NOTICE, session.document().restart_notice)?;
    session.edit(|document| {
        document.restart_notice = on;
        Ok(json!({ "on": on }))
    })
}

fn set_core_updates(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let chosen = mode(params, SET_CORE_UPDATES, "install, notify or off", UpdateMode::Install, UpdateMode::parse)?;
    session.edit(|document| {
        document.core_updates = chosen;
        Ok(json!({ "mode": chosen.as_str() }))
    })
}

fn set_app_updates(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let chosen = mode(params, SET_APP_UPDATES, "install, notify or off", UpdateMode::Install, UpdateMode::parse)?;
    session.edit(|document| {
        document.app_updates = chosen;
        Ok(json!({ "mode": chosen.as_str() }))
    })
}

fn set_repair(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let chosen = mode(params, SET_REPAIR, "auto, notify or off", RepairMode::Auto, RepairMode::parse)?;
    session.edit(|document| {
        document.repair = chosen;
        Ok(json!({ "mode": chosen.as_str() }))
    })
}

fn set_on_typora_start(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let chosen = mode(params, SET_ON_TYPORA_START, "whenNeeded, always or notify", OnTyporaStart::WhenNeeded, OnTyporaStart::parse)?;
    session.edit(|document| {
        document.on_typora_start = chosen;
        Ok(json!({ "mode": chosen.as_str() }))
    })
}

fn set_check_hours(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let hours = params
        .get("hours")
        .and_then(Value::as_u64)
        .and_then(|hours| u32::try_from(hours).ok())
        .filter(|hours| CHECK_HOURS.contains(hours))
        .ok_or(CommandError::BadParam { command: SET_CHECK_HOURS, name: "hours", expected: "a whole number from 1 to 168" })?;
    session.edit(|document| {
        document.check_hours = hours;
        Ok(json!({ "hours": hours }))
    })
}

fn set_typora_folder(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let folder = match params.get("folder") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let text = value.as_str().filter(|text| text.len() < 1024).ok_or(CommandError::BadParam {
                command: SET_TYPORA_FOLDER,
                name: "folder",
                expected: "a folder path, or null to find Typora automatically",
            })?;
            Some(text.trim().to_owned()).filter(|text| !text.is_empty())
        }
    };
    session.edit(|document| {
        document.typora_folder = folder.clone();
        Ok(json!({ "folder": folder }))
    })
}

fn reset(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    session.edit(|document| {
        *document = pluginkeeper_core::Document::default();
        Ok(Value::Null)
    })
}
