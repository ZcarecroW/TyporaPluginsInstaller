//! Copies of Typora's original `window.html`, made before the loader first goes in, so that a
//! Typora that stays white can be put back the way its installer left it.
//!
//! A copy is named after the Typora version it came from: `window-1.14.18-20261130-234500.html`.
//! It fits only that version; restoring is refused for another one.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// How many copies are kept; the oldest go first.
const KEEP: usize = 10;
const PREFIX: &str = "window-";
const SUFFIX: &str = ".html";
/// The largest copy read back.
const MAX_BYTES: u64 = 8 * 1024 * 1024;

/// One copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    pub path: PathBuf,
    /// The file name, which also names it for restoring.
    pub name: String,
    /// The Typora version it came from.
    pub typora_version: String,
    pub created: Option<SystemTime>,
    pub size: u64,
}

/// The Typora version and the time stamp in a copy's name, if the name is one of ours.
fn parse_name(name: &str) -> Option<(&str, &str)> {
    let inner = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    // The stamp is the last two dash-separated parts: date and time.
    let (rest, time) = inner.rsplit_once('-')?;
    let (version, date) = rest.rsplit_once('-')?;
    let digits = |text: &str, len: usize| text.len() == len && text.bytes().all(|b| b.is_ascii_digit());
    let version_ok = !version.is_empty() && version.len() <= 32 && version.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.');
    (version_ok && digits(date, 8) && digits(time, 6)).then_some((version, date))
}

/// The copies in `folder`, newest first.
pub fn list(folder: &Path) -> Vec<Backup> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut found: Vec<Backup> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_owned();
            let (version, _) = parse_name(&name)?;
            let metadata = entry.metadata().ok();
            Some(Backup {
                path: entry.path(),
                typora_version: version.to_owned(),
                created: metadata.as_ref().and_then(|metadata| metadata.modified().ok()),
                size: metadata.map_or(0, |metadata| metadata.len()),
                name,
            })
        })
        .collect();
    // The stamp at the end of the name (`yyyymmdd-hhmmss`) sorts by time.
    let stamp = |name: &str| name.strip_suffix(SUFFIX).and_then(|inner| inner.get(inner.len().saturating_sub(15)..)).unwrap_or_default().to_owned();
    found.sort_by(|a, b| stamp(&b.name).cmp(&stamp(&a.name)).then(b.name.cmp(&a.name)));
    found
}

/// Keeps a copy of `text` (with a byte order mark when `bom`), unless one with the same content
/// is already there. Returns the new copy's path.
pub fn create(folder: &Path, text: &str, bom: bool, typora_version: &str) -> Result<Option<PathBuf>, String> {
    let bytes = [if bom { &b"\xEF\xBB\xBF"[..] } else { &[] }, text.as_bytes()].concat();
    for backup in list(folder) {
        if backup.size == bytes.len() as u64 && std::fs::read(&backup.path).is_ok_and(|existing| existing == bytes) {
            return Ok(None);
        }
    }
    std::fs::create_dir_all(folder).map_err(|error| format!("The backup folder {} could not be made: {error}", folder.display()))?;
    let version: String = typora_version.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '.').take(32).collect();
    let version = if version.is_empty() { "unknown".to_owned() } else { version };
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut path = folder.join(format!("{PREFIX}{version}-{stamp}{SUFFIX}"));
    // Two copies within one second: the second waits its turn under the next second's name.
    let mut tries = 0;
    while path.exists() && tries < 5 {
        tries += 1;
        let later = chrono::Local::now() + chrono::Duration::seconds(tries);
        path = folder.join(format!("{PREFIX}{version}-{}{SUFFIX}", later.format("%Y%m%d-%H%M%S")));
    }
    std::fs::write(&path, &bytes).map_err(|error| format!("The backup {} could not be written: {error}", path.display()))?;
    for old in list(folder).into_iter().skip(KEEP) {
        let _ = std::fs::remove_file(old.path);
    }
    Ok(Some(path))
}

/// Puts the copy called `name` back as `window_html`. `name` must be a copy's plain file name in
/// `folder`, made for `typora_version`.
pub fn restore(folder: &Path, name: &str, window_html: &Path, typora_version: &str) -> Result<(), String> {
    let (version, _) = parse_name(name).ok_or_else(|| format!("{name} is not a backup of window.html"))?;
    if name.contains(['\\', '/', ':']) {
        return Err(format!("{name} is not a backup of window.html"));
    }
    if version != typora_version {
        return Err(format!("This backup belongs to Typora {version}; Typora {typora_version} is installed. Restoring it could break Typora."));
    }
    let source = folder.join(name);
    let size = std::fs::metadata(&source).map_err(|error| format!("{name} could not be read: {error}"))?.len();
    if size > MAX_BYTES {
        return Err(format!("{name} is unexpectedly large"));
    }
    let bytes = std::fs::read(&source).map_err(|error| format!("{name} could not be read: {error}"))?;
    let (bom, body) = match bytes.strip_prefix(b"\xEF\xBB\xBF") {
        Some(body) => (true, body),
        None => (false, bytes.as_slice()),
    };
    let text = std::str::from_utf8(body).map_err(|_| format!("{name} is not UTF-8"))?;
    crate::window_html::write(window_html, text, bom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_ours_only_when_they_have_a_version_and_a_stamp() {
        assert_eq!(parse_name("window-1.14.18-20261130-234500.html"), Some(("1.14.18", "20261130")));
        for other in
            ["window.html", "window-1.14.18.html", "window--20261130-234500.html", "window-1/2-20261130-234500.html", "x-1-20261130-234500.html"]
        {
            assert_eq!(parse_name(other), None, "{other}");
        }
    }

    #[test]
    fn restoring_refuses_other_versions_and_paths() {
        let folder = std::env::temp_dir().join(format!("pluginkeeper-test-restore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let made = create(&folder, "<html>original</html>", false, "1.14.18").unwrap().unwrap();
        let name = made.file_name().unwrap().to_str().unwrap().to_owned();
        let target = folder.join("window.html");
        assert!(restore(&folder, &name, &target, "1.15.0").is_err());
        assert!(restore(&folder, r"..\window-1.14.18-20261130-234500.html", &target, "1.14.18").is_err());
        restore(&folder, &name, &target, "1.14.18").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "<html>original</html>");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
