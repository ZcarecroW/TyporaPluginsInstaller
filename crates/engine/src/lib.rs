//! The session and the command registry (layer 1: no egui, no window, no file system).
//!
//! The settings are the app's document. Every change to them is a command with a stable id; the
//! window, the CLI and any automation front end all go through [`Session::execute`], so whatever
//! the settings dialog can do, a script can do too, and nothing changes the settings without the
//! undo history knowing.
//!
//! What the app *does* (install the plugin system, repair the loader, restart Typora) is not a
//! settings change and does not live here: those are operations on the system, in the
//! `pluginkeeper-typora` crate, which the window and the CLI call the same way.
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod commands;
mod history;

use std::path::PathBuf;

use pluginkeeper_core::Document;
pub use pluginkeeper_core::FormatError;
use serde_json::Value;

pub use commands::{CommandSpec, catalog, find};
use history::History;

/// The settings file's name, in the app's folder under `%APPDATA%`.
pub const SETTINGS_FILE: &str = "settings.json";
/// The app's folder under `%APPDATA%` and `%LOCALAPPDATA%`.
pub const APP_FOLDER: &str = "Plugin Keeper for Typora";

/// Where the settings are saved: `%APPDATA%\Plugin Keeper for Typora\settings.json`. `appdata`
/// is the value of `%APPDATA%`; without it, the current folder.
pub fn settings_file(appdata: Option<PathBuf>) -> PathBuf {
    appdata.unwrap_or_default().join(APP_FOLDER).join(SETTINGS_FILE)
}

/// Why a command did not run.
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum CommandError {
    #[error("unknown command `{0}`")]
    Unknown(String),
    #[error("`{command}` is not available: {why}")]
    Disabled { command: &'static str, why: &'static str },
    #[error("`{command}` needs the parameter `{name}` ({expected})")]
    BadParam { command: &'static str, name: &'static str, expected: &'static str },
}

/// The settings with their history.
pub struct Session {
    document: Document,
    history: History,
    /// Counts every change; the UI compares it to know when something moved.
    revision: u64,
    saved_revision: u64,
}

impl Default for Session {
    fn default() -> Self {
        Self::new(Document::default())
    }
}

impl Session {
    pub fn new(document: Document) -> Self {
        Self { document, history: History::default(), revision: 0, saved_revision: 0 }
    }

    /// Opens file bytes as a new session.
    pub fn load(bytes: &[u8]) -> Result<Self, FormatError> {
        pluginkeeper_core::read(bytes).map(Self::new)
    }

    /// The settings as file bytes. Call [`Session::mark_saved`] once they are safely on disk.
    pub fn save(&self) -> Result<Vec<u8>, FormatError> {
        pluginkeeper_core::write(&self.document, env!("CARGO_PKG_VERSION"))
    }

    pub fn mark_saved(&mut self) {
        self.saved_revision = self.revision;
    }

    pub fn document(&self) -> &Document {
        &self.document
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether there are changes that are not on disk.
    pub fn is_dirty(&self) -> bool {
        self.revision != self.saved_revision
    }

    /// Whether `id` would run now. Menus and buttons grey out by this.
    pub fn enabled(&self, id: &str) -> bool {
        find(id).is_some_and(|spec| (spec.enabled)(self).is_ok())
    }

    /// Runs a command. `params` is a JSON object, or `Null` for defaults: a command never opens a
    /// dialog and never asks. The answer is a JSON value that says what happened, for scripts.
    pub fn execute(&mut self, id: &str, params: &Value) -> Result<Value, CommandError> {
        let spec = find(id).ok_or_else(|| CommandError::Unknown(id.to_owned()))?;
        if let Err(why) = (spec.enabled)(self) {
            return Err(CommandError::Disabled { command: spec.id, why });
        }
        (spec.run)(self, params)
    }

    /// Changes the settings as one undo step. An error restores them; a change that changed
    /// nothing leaves no step. Inside a gesture the gesture is the step.
    pub fn edit<T>(&mut self, change: impl FnOnce(&mut Document) -> Result<T, CommandError>) -> Result<T, CommandError> {
        let before = self.document.clone();
        match change(&mut self.document) {
            Ok(answer) => {
                if self.document != before {
                    self.history.record(before);
                    self.revision += 1;
                }
                Ok(answer)
            }
            Err(error) => {
                self.document = before;
                Err(error)
            }
        }
    }

    /// Starts a gesture (a run of typing): every edit until [`Session::commit_gesture`] is one
    /// undo step, and [`Session::cancel_gesture`] takes all of them back.
    pub fn begin_gesture(&mut self) {
        self.commit_gesture();
        self.history.begin_gesture(&self.document);
    }

    /// Ends the gesture and keeps its changes as one undo step.
    pub fn commit_gesture(&mut self) {
        self.history.commit_gesture(&self.document);
    }

    /// Ends the gesture and restores the settings as they were when it began (Escape).
    pub fn cancel_gesture(&mut self) {
        if let Some(start) = self.history.cancel_gesture()
            && start != self.document
        {
            self.replace(start);
        }
    }

    pub fn in_gesture(&self) -> bool {
        self.history.in_gesture()
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    pub(crate) fn undo(&mut self) -> bool {
        self.commit_gesture();
        match self.history.undo(&self.document) {
            Some(previous) => {
                self.replace(previous);
                true
            }
            None => false,
        }
    }

    pub(crate) fn redo(&mut self) -> bool {
        self.commit_gesture();
        match self.history.redo(&self.document) {
            Some(next) => {
                self.replace(next);
                true
            }
            None => false,
        }
    }

    fn replace(&mut self, document: Document) {
        self.document = document;
        self.revision += 1;
    }

    /// A summary of the session for scripts and tests.
    pub fn inspect(&self) -> Value {
        serde_json::json!({
            "settings": self.document,
            "dirty": self.is_dirty(),
            "canUndo": self.can_undo(),
            "canRedo": self.can_redo(),
        })
    }
}
