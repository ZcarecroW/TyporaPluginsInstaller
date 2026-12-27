//! Finding Typora: its folder, its version and its `window.html`.

use std::path::{Path, PathBuf};

use pluginkeeper_winsys::process::file_version;
use pluginkeeper_winsys::registry::{self, Hive, View};
use pluginkeeper_winsys::update::{program_files, program_files_x86};

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
/// The uninstall key Typora's installer (Inno Setup) writes: its app id plus `_is1`.
const TYPORA_KEY: &str = "{37771A20-7167-44C0-B322-FD3E54C56156}_is1";
pub const TYPORA_EXE: &str = "Typora.exe";
/// Where `window.html` lies under Typora's folder, newest layout first.
const WINDOW_HTML: [&str; 3] = [r"resources\app\window.html", r"resources\appsrc\window.html", r"resources\window.html"];

/// How Typora was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoundBy {
    /// The folder the user set.
    Setting,
    /// The record Typora's installer left for "Installed apps".
    Installer,
    /// A folder where Typora usually lives.
    KnownFolder,
}

/// One Typora installation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Typora {
    pub folder: PathBuf,
    pub exe: PathBuf,
    /// What `Typora.exe` says, else what the installer recorded. The file is right also in the
    /// middle of an update, when the record still names the old version, and for a copy that no
    /// installer recorded.
    pub version: Option<String>,
    pub window_html: Option<PathBuf>,
    pub found_by: FoundBy,
    /// Installed for all users by an installer that records it machine-wide.
    pub machine_wide: bool,
}

/// Finds Typora: in `setting` when the user named a folder, else where its installer recorded
/// it, else in the usual folders.
pub fn find(setting: Option<&Path>) -> Option<Typora> {
    if let Some(folder) = setting {
        return at(folder, FoundBy::Setting, None, false);
    }
    recorded().or_else(|| known_folders().into_iter().find_map(|folder| at(&folder, FoundBy::KnownFolder, None, false)))
}

/// Finds Typora for a step that runs with administrator rights: only an installation the
/// installer recorded machine-wide, in a folder under Program Files, where nobody but an
/// administrator can change files. Never a folder the user named.
pub fn find_trusted() -> Option<Typora> {
    let program_files = program_files()?;
    let program_files_x86 = program_files_x86();
    let under = |folder: &Path| [Some(&program_files), program_files_x86.as_ref()].into_iter().flatten().any(|root| starts_with_ci(folder, root));
    let typora = recorded().filter(|typora| typora.machine_wide).or_else(|| at(&program_files.join("Typora"), FoundBy::KnownFolder, None, true))?;
    under(&typora.folder).then_some(typora)
}

fn starts_with_ci(path: &Path, root: &Path) -> bool {
    let (path, root) = (path.to_string_lossy().to_lowercase(), root.to_string_lossy().to_lowercase());
    let root = root.trim_end_matches('\\');
    path == root || path.starts_with(&format!("{root}\\"))
}

/// Typora in `folder`, if `Typora.exe` is there. `recorded` is the version its installer wrote down.
fn at(folder: &Path, found_by: FoundBy, recorded: Option<String>, machine_wide: bool) -> Option<Typora> {
    let exe = folder.join(TYPORA_EXE);
    if !exe.is_file() {
        return None;
    }
    let version = file_version(&exe).or(recorded);
    let window_html = WINDOW_HTML.iter().map(|relative| folder.join(relative)).find(|path| path.is_file());
    Some(Typora { folder: folder.to_owned(), exe, version, window_html, found_by, machine_wide })
}

/// The installation Typora's installer recorded: its own key first, then any entry named Typora.
fn recorded() -> Option<Typora> {
    let places = [(Hive::LocalMachine, View::Native, true), (Hive::LocalMachine, View::Wow32, true), (Hive::CurrentUser, View::Native, false)];
    for (hive, view, machine_wide) in places {
        let mut keys = vec![TYPORA_KEY.to_owned()];
        keys.extend(registry::subkeys(hive, UNINSTALL, view).into_iter().filter(|key| key != TYPORA_KEY));
        for key in keys {
            let path = format!(r"{UNINSTALL}\{key}");
            let Some(name) = registry::read_string(hive, &path, "DisplayName", view) else { continue };
            // Exactly Typora, not a program whose name merely mentions it (like this one).
            if !(name == "Typora" || name.starts_with("Typora ")) {
                continue;
            }
            let Some(location) = registry::read_string(hive, &path, "InstallLocation", view) else { continue };
            let version = registry::read_string(hive, &path, "DisplayVersion", view);
            let folder = PathBuf::from(location.trim().trim_matches('"').trim_end_matches('\\'));
            if let Some(typora) = at(&folder, FoundBy::Installer, version, machine_wide) {
                return Some(typora);
            }
        }
    }
    None
}

/// Where Typora usually lives when no installer record is found.
fn known_folders() -> Vec<PathBuf> {
    let env = |name: &str| std::env::var_os(name).map(PathBuf::from);
    [
        program_files().map(|folder| folder.join("Typora")),
        program_files_x86().map(|folder| folder.join("Typora")),
        env("LOCALAPPDATA").map(|folder| folder.join(r"Programs\Typora")),
        env("USERPROFILE").map(|folder| folder.join(r"scoop\apps\typora\current")),
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_counts_only_under_its_root() {
        let root = Path::new(r"C:\Program Files");
        assert!(starts_with_ci(Path::new(r"c:\program files\Typora"), root));
        assert!(!starts_with_ci(Path::new(r"C:\Program Files Evil\Typora"), root));
        assert!(starts_with_ci(Path::new(r"C:\Program Files"), Path::new(r"C:\Program Files\")));
    }

    #[test]
    fn a_folder_without_typora_is_not_typora() {
        let empty = std::env::temp_dir();
        assert_eq!(find(Some(&empty)), None);
    }
}
