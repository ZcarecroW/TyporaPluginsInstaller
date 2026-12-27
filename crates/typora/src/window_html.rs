//! Typora's `window.html` on disk: reading it, writing the loader into it and out of it, and
//! keeping a copy of the original before the first change.
//!
//! The file is read as UTF-8 and written back as UTF-8, with a byte order mark only if it had
//! one: anything else gives Typora a white window. A file that is not UTF-8 is not touched.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use pluginkeeper_core::hook::{self, HookState};
use pluginkeeper_winsys::files::rename;

use crate::backups;

/// The largest `window.html` read. Typora 1.14's is about 90 KB.
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const BOM: &[u8] = b"\xEF\xBB\xBF";

/// What `window.html` says about the loader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HookStatus {
    Present,
    /// More than once: Typora works, a repair writes it once.
    Duplicated,
    Missing,
    /// Typora or its `window.html` was not found.
    NoFile,
    /// The file could not be read, or is not what this app expects.
    Unreadable(String),
}

impl HookStatus {
    /// Whether Typora loads the plugin system at its next start.
    pub fn loads(&self) -> bool {
        matches!(self, HookStatus::Present | HookStatus::Duplicated)
    }
}

/// The file's text and whether it started with a byte order mark.
pub struct Html {
    pub text: String,
    pub bom: bool,
}

/// Reads `window.html`.
pub fn read(path: &Path) -> Result<Html, String> {
    let size = std::fs::metadata(path).map_err(|error| format!("{} could not be read: {error}", path.display()))?.len();
    if size > MAX_BYTES {
        return Err(format!("{} is unexpectedly large ({size} bytes)", path.display()));
    }
    let bytes = std::fs::read(path).map_err(|error| format!("{} could not be read: {error}", path.display()))?;
    let (bom, body) = match bytes.strip_prefix(BOM) {
        Some(body) => (true, body),
        None => (false, bytes.as_slice()),
    };
    let text = String::from_utf8(body.to_vec()).map_err(|_| format!("{} is not UTF-8; it was left alone", path.display()))?;
    Ok(Html { text, bom })
}

/// What `window.html` at `path` says about the loader.
pub fn status(path: Option<&Path>) -> HookStatus {
    let Some(path) = path else { return HookStatus::NoFile };
    match read(path) {
        Ok(html) if hook::user_data_url(&html.text).is_none() => {
            HookStatus::Unreadable("window.html does not name Typora's user-data folder; this Typora version is not supported".to_owned())
        }
        Ok(html) => match hook::state(&html.text) {
            HookState::Present => HookStatus::Present,
            HookState::Duplicated => HookStatus::Duplicated,
            HookState::Missing => HookStatus::Missing,
        },
        Err(error) => HookStatus::Unreadable(error),
    }
}

/// Whether this process may change `path` (without changing it).
pub fn writable(path: &Path) -> bool {
    std::fs::OpenOptions::new().append(true).open(path).is_ok()
}

/// What a change did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changed {
    /// Whether the file changed (it may have been right already).
    pub changed: bool,
    /// The copy of the original made before the change, if one was made now.
    pub backup: Option<PathBuf>,
}

/// Writes the loader into `window.html`, once. Before the first change to a file without the
/// loader, the file is copied into `backups` (labelled with `typora_version`).
pub fn add_loader(path: &Path, backups: &Path, typora_version: &str) -> Result<Changed, String> {
    let html = read(path)?;
    let hooked = hook::insert(&html.text).map_err(|error| error.to_string())?;
    if hooked == html.text {
        return Ok(Changed { changed: false, backup: None });
    }
    let backup = if hook::state(&html.text) == HookState::Missing { backups::create(backups, &html.text, html.bom, typora_version)? } else { None };
    write(path, &hooked, html.bom)?;
    Ok(Changed { changed: true, backup })
}

/// Takes the loader out of `window.html`.
pub fn remove_loader(path: &Path) -> Result<Changed, String> {
    let html = read(path)?;
    let plain = hook::remove(&html.text);
    if plain == html.text {
        return Ok(Changed { changed: false, backup: None });
    }
    write(path, &plain, html.bom)?;
    Ok(Changed { changed: true, backup: None })
}

/// Writes through a temporary file beside `path`, so Typora never sees half a file.
pub fn write(path: &Path, text: &str, bom: bool) -> Result<(), String> {
    let staged = path.with_extension("html.pluginkeeper-new");
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&staged)?;
        if bom {
            file.write_all(BOM)?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        rename(&staged, path)
    })();
    result.map_err(|error| {
        let _ = std::fs::remove_file(&staged);
        format!("{} could not be written: {error}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGINAL: &str = "<html><head><link href=\"typora://app/userData/x.css\"></head><body><script></script></body></html>";

    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("pluginkeeper-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn the_loader_goes_in_once_with_one_backup_and_comes_out_again() {
        let folder = scratch("hook");
        let (html, backups) = (folder.join("window.html"), folder.join("backups"));
        std::fs::write(&html, [BOM, ORIGINAL.as_bytes()].concat()).unwrap();
        assert_eq!(status(Some(&html)), HookStatus::Missing);

        let first = add_loader(&html, &backups, "1.14.18").unwrap();
        assert!(first.changed && first.backup.is_some());
        assert_eq!(status(Some(&html)), HookStatus::Present);
        // The byte order mark stays; the backup is the original byte for byte.
        let written = std::fs::read(&html).unwrap();
        assert!(written.starts_with(BOM));
        assert_eq!(std::fs::read(first.backup.unwrap()).unwrap(), [BOM, ORIGINAL.as_bytes()].concat());

        let again = add_loader(&html, &backups, "1.14.18").unwrap();
        assert_eq!(again, Changed { changed: false, backup: None });
        assert_eq!(backups::list(&backups).len(), 1);

        assert!(remove_loader(&html).unwrap().changed);
        assert_eq!(std::fs::read(&html).unwrap(), [BOM, ORIGINAL.as_bytes()].concat());
        // The original once more: no second backup of the same content.
        add_loader(&html, &backups, "1.14.18").unwrap();
        assert_eq!(backups::list(&backups).len(), 1);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_file_that_is_not_utf8_is_left_alone() {
        let folder = scratch("latin1");
        let html = folder.join("window.html");
        std::fs::write(&html, b"<body>caf\xe9 typora://app/userData</body>").unwrap();
        assert!(matches!(status(Some(&html)), HookStatus::Unreadable(_)));
        assert!(add_loader(&html, &folder.join("backups"), "1").is_err());
        assert_eq!(std::fs::read(&html).unwrap(), b"<body>caf\xe9 typora://app/userData</body>");
        assert_eq!(status(None), HookStatus::NoFile);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
