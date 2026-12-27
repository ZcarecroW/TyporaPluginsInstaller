//! Replacing files and folders on a machine where other programs look at them too.
//!
//! A virus scanner, the search indexer or a backup opens a file the moment it is written. While
//! it does, Windows refuses to rename it ("access denied", "in use by another process"), usually
//! for a few hundredths of a second. So a rename that meets this waits and tries again.

use std::io::{self, Write as _};
use std::path::Path;
use std::time::Duration;

/// The waits between two tries, about a third of a second in all: the settings are saved on the
/// window's own thread, which must not stand still for longer.
const PAUSES: [Duration; 4] = [Duration::from_millis(20), Duration::from_millis(40), Duration::from_millis(80), Duration::from_millis(160)];

/// Whether another program holds the file or folder just now. Access denied can also mean "no
/// rights", which then costs the waits above once.
pub fn is_held(error: &io::Error) -> bool {
    /// ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
    const HELD: [i32; 3] = [5, 32, 33];
    error.raw_os_error().is_some_and(|code| HELD.contains(&code))
}

/// Does `step`, and again after a short wait while another program is in the way.
pub fn patiently<T>(mut step: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for pause in PAUSES {
        match step() {
            Err(error) if is_held(&error) => std::thread::sleep(pause),
            other => return other,
        }
    }
    step()
}

/// Renames a file (over an existing one) or a folder.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    patiently(|| std::fs::rename(from, to))
}

/// Writes `bytes` through a temporary file beside `path`, making the folder if needed: whoever
/// reads the file sees the old content or the new, never half of it.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut name = std::ffi::OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(format!(".{}.tmp", std::process::id()));
    let staged = path.with_file_name(name);
    let result = (|| {
        let mut file = std::fs::File::create(&staged)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        rename(&staged, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    result
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::OpenOptionsExt as _;

    use super::*;

    #[test]
    fn a_file_another_program_holds_for_a_moment_is_still_replaced() {
        let folder = std::env::temp_dir().join(format!("pluginkeeper-test-files-{}", std::process::id()));
        let path = folder.join("settings.json");
        write_atomic(&path, b"old").unwrap();
        // Shares reading only: while it is open, the file cannot be replaced.
        let hold = || std::fs::OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
        let held = hold();
        let scanner = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            drop(held);
        });
        write_atomic(&path, b"new").unwrap();
        scanner.join().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");

        // One that keeps holding it: the old content stays and nothing is left lying about.
        let held = hold();
        assert!(is_held(&write_atomic(&path, b"newer").unwrap_err()));
        drop(held);
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
