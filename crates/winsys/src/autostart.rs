//! Starting the app at sign-in, in the notification area, through the current user's `Run` key.
//!
//! The app watches for Typora with the user's ordinary rights, so a `Run` value is enough: no
//! scheduled task, no administrator rights, and Windows' "Startup apps" page can switch it off.

use std::path::Path;

use crate::registry::{self, Hive, View};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The command line Windows runs at sign-in for `name`, if any.
pub fn command(name: &str) -> Option<String> {
    registry::read_string(Hive::CurrentUser, RUN_KEY, name, View::Native)
}

/// Starts `exe` with `args` at sign-in.
pub fn enable(name: &str, exe: &Path, args: &str) -> Result<(), String> {
    registry::set_user_string(RUN_KEY, name, &command_line(exe, args))
}

/// Stops starting at sign-in. Succeeds if it was not set.
pub fn disable(name: &str) -> Result<(), String> {
    registry::delete_user_value(RUN_KEY, name)
}

/// Whether the value starts exactly `exe` with `args`.
pub fn is_enabled_for(name: &str, exe: &Path, args: &str) -> bool {
    command(name).is_some_and(|command| command.eq_ignore_ascii_case(&command_line(exe, args)))
}

fn command_line(exe: &Path, args: &str) -> String {
    let args = args.trim();
    if args.is_empty() { format!("\"{}\"", exe.display()) } else { format!("\"{}\" {args}", exe.display()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_quotes_the_program() {
        assert_eq!(command_line(Path::new(r"C:\Program Files\A\a.exe"), "--background"), r#""C:\Program Files\A\a.exe" --background"#);
        assert_eq!(command_line(Path::new(r"C:\a.exe"), " "), r#""C:\a.exe""#);
    }
}
