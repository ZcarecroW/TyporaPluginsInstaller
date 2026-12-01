//! Restarting Typora so that it loads a new plugin system: its windows are asked to close the
//! way their close button does (Typora asks about unsaved documents), and once it has ended it
//! is started again. Typora's own "restore last session" setting decides what reopens.

use std::path::Path;
use std::time::Duration;

use pluginkeeper_winsys::process;

/// How long Typora gets to close (including the time the user needs for an unsaved document).
const CLOSE_WAIT: Duration = Duration::from_secs(60);

/// How a restart went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Restarted {
    /// Typora closed and was started again.
    Restarted,
    /// Typora was not running; it was started.
    Started,
    /// Typora is still open: the user kept a window open (an unsaved document, a cancelled close).
    StillOpen,
}

/// Whether Typora at `exe` is running.
pub fn running(exe: &Path) -> bool {
    !process::of_program(exe).is_empty()
}

/// Closes Typora and starts it again. Blocks while Typora closes; call it off the UI thread.
pub fn restart(exe: &Path) -> Result<Restarted, String> {
    let pids: Vec<u32> = process::of_program(exe).into_iter().map(|process| process.pid).collect();
    if pids.is_empty() {
        process::start(exe)?;
        return Ok(Restarted::Started);
    }
    process::close_windows(&pids);
    if !process::wait_until_gone(exe, CLOSE_WAIT) {
        return Ok(Restarted::StillOpen);
    }
    process::start(exe)?;
    Ok(Restarted::Restarted)
}
