//! The local time as text, for the logs, the window and the names of backups.
//!
//! The one place that knows about time zones. Windows says which zone it is in; the zone's rules
//! are compiled into the program (`jiff`), because Windows has no zone files.

use std::time::SystemTime;

/// `time` in the local time zone, written as `format` says (`strftime`: `%Y-%m-%d %H:%M:%S`).
/// Empty for a time no calendar has, or a format that cannot be written.
pub fn local(time: SystemTime, format: &str) -> String {
    let Ok(stamp) = jiff::Timestamp::try_from(time) else { return String::new() };
    jiff::fmt::strtime::format(format, &stamp.to_zoned_datetime(jiff::tz::TimeZone::system())).unwrap_or_default()
}

/// The time now, for a line in a log file: `2026-12-27 03:20:00`.
pub fn log_stamp() -> String {
    local(SystemTime::now(), "%Y-%m-%d %H:%M:%S")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn times_are_written_in_the_zone_windows_is_in_and_odd_input_does_not_panic() {
        // What Windows itself says the local time is.
        let output = std::process::Command::new(crate::util::system32_dir().join(r"WindowsPowerShell\v1.0\powershell.exe"))
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[DateTimeOffset]::FromUnixTimeSeconds(1790000000).LocalDateTime.ToString('yyyyMMdd-HHmmss')",
            ])
            .output()
            .expect("powershell runs");
        let windows = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        assert_eq!(local(SystemTime::UNIX_EPOCH + Duration::from_secs(1_790_000_000), "%Y%m%d-%H%M%S"), windows);
        assert_eq!(log_stamp().len(), 19);
        assert_eq!(local(SystemTime::now(), "%"), "");
    }
}
