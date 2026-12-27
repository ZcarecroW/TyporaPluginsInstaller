//! Handing things to Explorer: opening a folder, showing a file in its folder, opening a web
//! page in the default browser. Explorer opens them with the user's own rights.

use std::os::windows::process::CommandExt as _;
use std::path::Path;

use crate::util::windows_dir;

/// Opens a folder, a file or an `https://` address.
pub fn open(target: &str) {
    let Some(argument) = quoted(target) else {
        log::warn!("not opening an address with quotation marks: {target}");
        return;
    };
    if let Err(error) = std::process::Command::new(windows_dir().join("explorer.exe")).raw_arg(argument).spawn() {
        log::warn!("could not open {target}: {error}");
    }
}

/// `target` as one argument for Explorer, which takes a comma outside quotes for the end of an
/// argument (`/select,<path>`). Rust quotes only for white space.
/// `None` for a target with a quotation mark, which no path has: it could smuggle in arguments.
fn quoted(target: &str) -> Option<String> {
    (!target.contains('"')).then(|| format!("\"{target}\""))
}

/// Opens the folder that holds `path`, with `path` selected.
pub fn show_in_folder(path: &Path) {
    // Explorer reads `/select,"<path>"` itself; Rust's own quoting would wrap the whole argument.
    let mut select = std::ffi::OsString::from("/select,\"");
    select.push(path.as_os_str());
    select.push("\"");
    if let Err(error) = std::process::Command::new(windows_dir().join("explorer.exe")).raw_arg(select).spawn() {
        log::warn!("could not show {}: {error}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_gets_every_target_in_quotes_and_none_that_breaks_out_of_them() {
        assert_eq!(quoted(r"D:\Tools,Notes\Typora").as_deref(), Some(r#""D:\Tools,Notes\Typora""#));
        assert_eq!(quoted(r#"https://example.org/" /select,"C:\x"#), None);
    }
}
