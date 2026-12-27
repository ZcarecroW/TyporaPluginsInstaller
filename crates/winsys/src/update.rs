//! Updates of this app from its GitHub releases: which version is the newest, fetching and
//! checking its installer, and handing over to it.
//!
//! What an update is trusted on: the release and its files come over HTTPS from github.com, with
//! Windows checking the certificates. The installer must have the SHA-256 that the release's
//! `SHA256SUMS.txt` gives for it. It is saved in the installation folder, where only
//! administrators can write, so nothing else can swap it before Windows Installer runs it. An
//! update is as trustworthy as the GitHub repository it comes from, as a manual download is.
//!
//! The download and the installation run in the elevated "update" task (see `tasks`): the app
//! itself has the user's ordinary rights and cannot write to its installation folder. Only a copy
//! installed with the MSI updates itself; a portable copy hears about new versions.

use std::ffi::c_void;
use std::io::{self, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime};

use pluginkeeper_core::release::{self, Release, SUMS, THIS_APP, Version};
use sha2::{Digest, Sha256};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::core::GUID;

use crate::files;
use crate::http::{self, Get};
use crate::util::windows_dir;

/// The folder the MSI installs into, under Program Files.
pub const APP_FOLDER: &str = "Plugin Keeper for Typora";
/// The installation folder's subfolder for downloaded installers and the update helper.
const UPDATES: &str = "updates";
/// The update helper: a copy of the app's own executable, run from [`UPDATES`].
const HELPER: &str = "pluginkeeper-updater.exe";
const MAX_RELEASE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_SUMS_BYTES: u64 = 64 * 1024;
const MAX_INSTALLER_BYTES: u64 = 256 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);

/// The `User-Agent` for every request: the product and its version, nothing about the user.
pub fn user_agent(current: &str) -> String {
    format!("PluginKeeperForTypora/{current}")
}

/// Asks GitHub for this app's newest release. `current` is this app's version, for the user agent.
pub fn check(current: &str) -> Result<Release, String> {
    let body = http::fetch(&THIS_APP.latest_api(), &user_agent(current), http::GITHUB_API, MAX_RELEASE_BYTES, TIMEOUT)?;
    release::parse_release(&body, THIS_APP, &[SUMS], |version| vec![release::installer_name(version)])
}

/// Program Files, asked from Windows. Never from the environment: `%ProgramFiles%` and its
/// kind are variables that the user, and any program running as the user, can set for the
/// processes that a scheduled task starts with administrator rights.
pub fn program_files() -> Option<PathBuf> {
    known_folder(&FOLDERID_ProgramFiles)
}

/// Program Files for 32-bit programs, asked from Windows (see [`program_files`]).
pub fn program_files_x86() -> Option<PathBuf> {
    known_folder(&FOLDERID_ProgramFilesX86)
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: a known folder id and no token; the returned string is freed below.
    let path = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }.ok()?;
    // SAFETY: Windows returned a valid NUL-terminated string.
    let folder = unsafe { path.to_string() }.ok();
    // SAFETY: the string was allocated by the call above and is freed once.
    unsafe { CoTaskMemFree(Some(path.0 as *const c_void)) };
    folder.map(PathBuf::from)
}

/// The folder this copy of the app was installed to by the MSI, or `None` for a portable copy
/// (or one run from anywhere else). Only an installed copy updates itself and may register
/// tasks that run with administrator rights.
pub fn installed_folder() -> Option<PathBuf> {
    let folder = std::env::current_exe().ok()?.parent()?.to_owned();
    let expected = program_files()?.join(APP_FOLDER);
    folder.as_os_str().eq_ignore_ascii_case(expected.as_os_str()).then_some(folder)
}

/// The installation folder, when this is the update helper in the installation's `updates`
/// folder (it runs from a copy there while the installer replaces the program).
pub fn helper_installation() -> Option<PathBuf> {
    let folder = std::env::current_exe().ok()?.parent()?.parent()?.to_owned();
    let expected = program_files()?.join(APP_FOLDER);
    folder.as_os_str().eq_ignore_ascii_case(expected.as_os_str()).then_some(folder)
}

/// Writes through to a file and hashes what passes.
struct Hashing<W> {
    inner: W,
    hasher: Sha256,
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(bytes)?;
        self.hasher.update(bytes.get(..written).unwrap_or_default());
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Downloads the release's installer into `folder\updates` and checks it against the release's
/// checksum list. Returns the installer's path; a file that does not match is deleted.
pub fn download(release: &Release, folder: &Path, current: &str, cancel: &AtomicBool) -> Result<PathBuf, String> {
    let installer = release.asset(&release::installer_name(release.version)).ok_or("The release has no installer.")?;
    let sums = release.asset(SUMS).ok_or("The release has no checksum list.")?;
    let agent = user_agent(current);
    let sums = http::fetch(&sums.url, &agent, &[], MAX_SUMS_BYTES, TIMEOUT)?;
    let sums = String::from_utf8_lossy(&sums);
    let expected = release::expected_sha256(&sums, &installer.name).ok_or("The release's checksum list does not name the installer.")?;

    let updates = folder.join(UPDATES);
    std::fs::create_dir_all(&updates).map_err(|error| format!("The folder {} could not be made: {error}", updates.display()))?;
    let target = updates.join(&installer.name);
    let partial = updates.join(format!("{}.part", installer.name));
    // Nobody else may write or delete the file while it is written.
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .share_mode(0)
        .open(&partial)
        .map_err(|error| format!("The installer could not be saved: {error}"))?;
    let mut sink = Hashing { inner: io::BufWriter::new(file), hasher: Sha256::new() };
    let request = Get { url: &installer.url, agent: &agent, headers: &[], limit: MAX_INSTALLER_BYTES, timeout: TIMEOUT };
    let fetched = http::get(&request, &mut sink, cancel, &mut |_, _| {}).and_then(|_| {
        sink.flush().map_err(|error| format!("The installer could not be saved: {error}"))?;
        Ok(())
    });
    let Hashing { inner, hasher } = sink;
    drop(inner);
    let outcome = fetched.and_then(|()| {
        if hasher.finalize().as_slice() == expected {
            Ok(())
        } else {
            Err("The downloaded installer does not match the release's checksum. It was deleted.".to_owned())
        }
    });
    if let Err(error) = outcome {
        let _ = std::fs::remove_file(&partial);
        return Err(error);
    }
    files::rename(&partial, &target).map_err(|error| format!("The installer could not be saved: {error}"))?;
    Ok(target)
}

/// Hands over to the update helper: a copy of this executable, run from `folder\updates`, that
/// asks the running app to close, runs the installer and starts the new version. The caller
/// exits right after.
pub fn start_helper(installer: &Path, folder: &Path) -> Result<(), String> {
    let helper = folder.join(UPDATES).join(HELPER);
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    std::fs::copy(&exe, &helper).map_err(|error| format!("The update helper could not be prepared: {error}"))?;
    std::process::Command::new(&helper)
        .arg("--apply-update")
        .arg(installer)
        .spawn()
        .map(drop)
        .map_err(|error| format!("The update helper could not be started: {error}"))
}

/// For the update helper: whether `installer` is an installer in the helper's own folder, so
/// the helper runs nothing it was not meant to.
pub fn is_staged_installer(installer: &Path) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let msi = installer.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("msi"));
    let beside = |a: Option<&Path>, b: Option<&Path>| a.zip(b).is_some_and(|(a, b)| a.as_os_str().eq_ignore_ascii_case(b.as_os_str()));
    msi && beside(installer.parent(), exe.parent())
}

/// Runs Windows Installer on `installer` without any window and waits. Returns its exit code;
/// see [`installer_succeeded`]. The log goes to `log`.
pub fn run_installer(installer: &Path, log: &Path) -> Result<u32, String> {
    let msiexec = windows_dir().join("System32").join("msiexec.exe");
    let status = std::process::Command::new(msiexec)
        .arg("/i")
        .arg(installer)
        .args(["/qn", "/norestart", "/l*v"])
        .arg(log)
        .status()
        .map_err(|error| format!("Windows Installer could not be started: {error}"))?;
    Ok(status.code().map_or(u32::MAX, |code| code as u32))
}

/// Whether a Windows Installer exit code means the update is in place (0; or 1641 and 3010:
/// done, a restart finishes it).
pub fn installer_succeeded(code: u32) -> bool {
    matches!(code, 0 | 1641 | 3010)
}

/// The installer log the helper writes.
pub fn installer_log(folder: &Path) -> PathBuf {
    folder.join(UPDATES).join("install.log")
}

/// The file in which the helper leaves the outcome of the last installation, for the app to report.
pub fn outcome_file(folder: &Path) -> PathBuf {
    folder.join(UPDATES).join("outcome.txt")
}

/// Removes the installers of earlier updates and what a broken download left, once `installed` is
/// in place. That one stays: Windows Installer asks for it when it has to repair the app. Files
/// in use (the helper itself), the log and the outcome stay too. Needs administrator rights, like
/// everything that changes the installation folder, so the update helper does it.
pub fn clean_up(folder: &Path, installed: &Path) {
    let Ok(entries) = std::fs::read_dir(folder.join(UPDATES)) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let ours = path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("msi") || extension.eq_ignore_ascii_case("part"));
        if ours && path.file_name() != installed.file_name() && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// How the last installation of an update went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastInstallation {
    pub version: Version,
    /// Windows Installer's exit code; see [`installer_succeeded`].
    pub code: u32,
    pub when: SystemTime,
}

/// What the last installation left behind.
pub fn read_outcome(folder: &Path) -> Option<LastInstallation> {
    let file = outcome_file(folder);
    let text = std::fs::read_to_string(&file).ok()?;
    let (version, code) = text.trim().split_once(' ')?;
    let when = std::fs::metadata(&file).ok()?.modified().ok()?;
    Some(LastInstallation { version: Version::parse(version)?, code: code.parse().ok()?, when })
}

/// Records the outcome of an installation (by the elevated helper).
pub fn write_outcome(folder: &Path, version: Version, code: u32) {
    let _ = std::fs::write(outcome_file(folder), format!("{version} {code}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn after_an_update_only_the_installers_of_earlier_ones_go() {
        let folder = std::env::temp_dir().join(format!("pluginkeeper-test-updates-{}", std::process::id()));
        let updates = folder.join(UPDATES);
        std::fs::create_dir_all(&updates).unwrap();
        let new = updates.join("pluginkeeper-0.3.0-windows-x64.msi");
        for name in ["pluginkeeper-0.2.0-windows-x64.msi", "pluginkeeper-0.2.1-windows-x64.msi", "pluginkeeper-0.2.9-windows-x64.msi.part", HELPER] {
            std::fs::write(updates.join(name), "x").unwrap();
        }
        std::fs::write(&new, "x").unwrap();
        write_outcome(&folder, Version::new(0, 3, 0), 1603);
        clean_up(&folder, &new);
        let mut left: Vec<String> =
            std::fs::read_dir(&updates).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["outcome.txt", "pluginkeeper-0.3.0-windows-x64.msi", HELPER]);
        // What the helper wrote down is what the app reads after its next start.
        let last = read_outcome(&folder).unwrap();
        assert_eq!((last.version, last.code, installer_succeeded(last.code)), (Version::new(0, 3, 0), 1603, false));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
