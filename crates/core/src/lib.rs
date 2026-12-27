//! Plugin Keeper for Typora's settings and the pure logic behind the app (layer 0: no UI, no
//! threads, no file system).
//!
//! - The [`Document`]: the settings, saved as one small JSON file in a versioned envelope.
//! - [`hook`]: finding, writing and removing the loader tag in Typora's `window.html`.
//! - [`release`]: versions and GitHub releases of the plugin system and of this app.
//! - [`plugins`]: the plugin system's own files (`loader.json`, manifests, enabled plugins).
//! - [`markdown`]: the small part of Markdown the changelog uses, as blocks to draw.

pub mod hook;
pub mod markdown;
pub mod plugins;
pub mod release;

use serde::{Deserialize, Serialize};

/// The `format` field of the settings file.
pub const FORMAT: &str = "pluginkeeper";
/// The newest file version this build writes and reads.
pub const FORMAT_VERSION: u32 = 1;
/// Upper bound on the settings file. Files are untrusted input: refuse before allocating.
pub const MAX_FILE_BYTES: usize = 1024 * 1024;
/// The fewest and most hours between two update checks.
pub const CHECK_HOURS: std::ops::RangeInclusive<u32> = 1..=168;

/// What to do when a new version is out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateMode {
    /// Install it without asking.
    #[default]
    Install,
    /// Say so and wait for a click.
    Notify,
    /// Do not look.
    Off,
}

impl UpdateMode {
    pub fn as_str(self) -> &'static str {
        match self {
            UpdateMode::Install => "install",
            UpdateMode::Notify => "notify",
            UpdateMode::Off => "off",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [UpdateMode::Install, UpdateMode::Notify, UpdateMode::Off].into_iter().find(|mode| mode.as_str() == text)
    }
}

/// What to do when a Typora update has taken the loader out of `window.html`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RepairMode {
    /// Put it back at once.
    #[default]
    Auto,
    /// Say so and wait for a click.
    Notify,
    /// Do nothing.
    Off,
}

impl RepairMode {
    pub fn as_str(self) -> &'static str {
        match self {
            RepairMode::Auto => "auto",
            RepairMode::Notify => "notify",
            RepairMode::Off => "off",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [RepairMode::Auto, RepairMode::Notify, RepairMode::Off].into_iter().find(|mode| mode.as_str() == text)
    }
}

/// What the app does when Typora starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OnTyporaStart {
    /// Open the window only when something needs the user (a failed repair, an update waiting
    /// for a click, a restart that would load a new version).
    #[default]
    WhenNeeded,
    /// Open the window every time.
    Always,
    /// Never open the window; say what needs saying in a Windows notification.
    Notify,
}

impl OnTyporaStart {
    pub fn as_str(self) -> &'static str {
        match self {
            OnTyporaStart::WhenNeeded => "whenNeeded",
            OnTyporaStart::Always => "always",
            OnTyporaStart::Notify => "notify",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [OnTyporaStart::WhenNeeded, OnTyporaStart::Always, OnTyporaStart::Notify].into_iter().find(|mode| mode.as_str() == text)
    }
}

/// The settings: everything that is saved and undone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Document {
    /// Start in the notification area at sign-in, to watch for Typora.
    pub start_with_windows: bool,
    /// New versions of the community plugin system.
    pub core_updates: UpdateMode,
    /// Putting the loader back after a Typora update.
    pub repair: RepairMode,
    /// New versions of this app.
    pub app_updates: UpdateMode,
    pub on_typora_start: OnTyporaStart,
    /// Say in a Windows notification when Typora must restart to load a change, with a button
    /// that restarts it.
    pub restart_notice: bool,
    /// Hours between two update checks (see [`CHECK_HOURS`]).
    pub check_hours: u32,
    /// Typora's folder when it is not where the installer puts it. `None`: find it.
    pub typora_folder: Option<String>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            start_with_windows: true,
            core_updates: UpdateMode::Install,
            repair: RepairMode::Auto,
            app_updates: UpdateMode::Install,
            on_typora_start: OnTyporaStart::WhenNeeded,
            restart_notice: true,
            check_hours: 6,
            typora_folder: None,
        }
    }
}

/// Why a file could not be read.
#[derive(Debug, thiserror::Error)]
pub enum FormatError {
    #[error("the file is larger than {MAX_FILE_BYTES} bytes")]
    TooLarge,
    #[error("the file is not a {FORMAT} settings file")]
    WrongFormat,
    #[error("the file was written by a newer version (file version {0}, this build reads up to {FORMAT_VERSION})")]
    Newer(u32),
    #[error("the file is damaged: {0}")]
    Damaged(String),
}

/// The saved form: an envelope that names the format and version around the settings.
#[derive(Serialize, Deserialize)]
struct Envelope {
    format: String,
    version: u32,
    /// The app version that wrote the file, for bug reports.
    #[serde(default)]
    saved_by: String,
    document: serde_json::Value,
}

/// The settings as file bytes.
pub fn write(document: &Document, saved_by: &str) -> Result<Vec<u8>, FormatError> {
    let document = serde_json::to_value(document).map_err(|error| FormatError::Damaged(error.to_string()))?;
    let envelope = Envelope { format: FORMAT.to_owned(), version: FORMAT_VERSION, saved_by: saved_by.to_owned(), document };
    serde_json::to_vec_pretty(&envelope).map_err(|error| FormatError::Damaged(error.to_string()))
}

/// Reads file bytes. Every limit is checked before the data is trusted; values out of range
/// are brought back in.
pub fn read(bytes: &[u8]) -> Result<Document, FormatError> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(FormatError::TooLarge);
    }
    // Notepad and older PowerShells put a byte order mark in front.
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| FormatError::WrongFormat)?;
    if envelope.format != FORMAT {
        return Err(FormatError::WrongFormat);
    }
    if envelope.version > FORMAT_VERSION {
        return Err(FormatError::Newer(envelope.version));
    }
    let mut document: Document = serde_json::from_value(envelope.document).map_err(|error| FormatError::Damaged(error.to_string()))?;
    document.check_hours = document.check_hours.clamp(*CHECK_HOURS.start(), *CHECK_HOURS.end());
    document.typora_folder = document.typora_folder.filter(|folder| !folder.trim().is_empty() && folder.len() < 1024);
    Ok(document)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_settings_read_back_equal() {
        let document = Document {
            start_with_windows: false,
            core_updates: UpdateMode::Notify,
            repair: RepairMode::Off,
            on_typora_start: OnTyporaStart::Always,
            check_hours: 24,
            typora_folder: Some(r"D:\Apps\Typora".to_owned()),
            ..Document::default()
        };
        let bytes = write(&document, "test").unwrap();
        assert_eq!(read(&bytes).unwrap(), document);
        assert_eq!(read(&[b"\xEF\xBB\xBF", bytes.as_slice()].concat()).unwrap(), document, "saved by an editor that adds a byte order mark");
    }

    #[test]
    fn hostile_files_are_refused_or_repaired_without_panicking() {
        for bytes in [&b""[..], b"{", b"[]", b"{\"format\":\"other\",\"version\":1,\"document\":{}}", b"\xff\xfe\x00"] {
            assert!(read(bytes).is_err());
        }
        let newer = format!("{{\"format\":\"{FORMAT}\",\"version\":{},\"document\":{{}}}}", FORMAT_VERSION + 1);
        assert!(matches!(read(newer.as_bytes()), Err(FormatError::Newer(_))));
        // Out-of-range values are brought back in range; missing ones take the defaults.
        let odd = format!("{{\"format\":\"{FORMAT}\",\"version\":1,\"document\":{{\"checkHours\":0,\"typoraFolder\":\"  \"}}}}");
        let document = read(odd.as_bytes()).unwrap();
        assert_eq!(document.check_hours, *CHECK_HOURS.start());
        assert_eq!(document.typora_folder, None);
        assert_eq!(document.repair, RepairMode::Auto);
    }

    #[test]
    fn mode_names_read_back() {
        for mode in [UpdateMode::Install, UpdateMode::Notify, UpdateMode::Off] {
            assert_eq!(UpdateMode::parse(mode.as_str()), Some(mode));
        }
        for mode in [RepairMode::Auto, RepairMode::Notify, RepairMode::Off] {
            assert_eq!(RepairMode::parse(mode.as_str()), Some(mode));
        }
        for mode in [OnTyporaStart::WhenNeeded, OnTyporaStart::Always, OnTyporaStart::Notify] {
            assert_eq!(OnTyporaStart::parse(mode.as_str()), Some(mode));
        }
    }
}
