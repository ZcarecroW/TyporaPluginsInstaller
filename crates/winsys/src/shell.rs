//! Handing things to Explorer: opening a folder, showing a file in its folder, opening a web
//! page in the default browser. Explorer opens them with the user's own rights.

use std::path::Path;

use crate::util::windows_dir;

/// Opens a folder, a file or an `https://` address.
pub fn open(target: &str) {
    if let Err(error) = std::process::Command::new(windows_dir().join("explorer.exe")).arg(target).spawn() {
        log::warn!("could not open {target}: {error}");
    }
}

/// Opens the folder that holds `path`, with `path` selected.
pub fn show_in_folder(path: &Path) {
    use std::os::windows::process::CommandExt as _;
    // Explorer reads `/select,"<path>"` itself; Rust's own quoting would wrap the whole argument.
    let mut select = std::ffi::OsString::from("/select,\"");
    select.push(path.as_os_str());
    select.push("\"");
    if let Err(error) = std::process::Command::new(windows_dir().join("explorer.exe")).raw_arg(select).spawn() {
        log::warn!("could not show {}: {error}", path.display());
    }
}
