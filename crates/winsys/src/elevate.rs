//! Running this app's own executable with administrator rights, through the UAC prompt.
//!
//! Only for the few steps that change files under Program Files and that the user starts:
//! the first setup, removing the plugin system's loader, restoring a backup. Everything else
//! runs with the user's own rights.

use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Threading::{GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject};
use windows::Win32::UI::Shell::{SEE_MASK_NO_CONSOLE, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{PCWSTR, w};

use crate::util::wide;

/// Why an elevated step did not finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElevateError {
    /// The user said no in the UAC prompt.
    Cancelled,
    /// It did not finish in time.
    TimedOut,
    Failed(String),
}

impl std::fmt::Display for ElevateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ElevateError::Cancelled => write!(f, "The administrator prompt was declined."),
            ElevateError::TimedOut => write!(f, "The step with administrator rights did not finish in time."),
            ElevateError::Failed(why) => write!(f, "{why}"),
        }
    }
}

/// Whether this process runs with administrator rights.
pub fn is_elevated() -> bool {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo handle of this process and a writable handle.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0u32;
    // SAFETY: an open token; the buffer is the size passed.
    let asked =
        unsafe { GetTokenInformation(token, TokenElevation, Some((&raw mut elevation).cast()), size_of::<TOKEN_ELEVATION>() as u32, &mut size) };
    // SAFETY: the token was opened above and is closed once.
    let _ = unsafe { CloseHandle(token) };
    asked.is_ok() && elevation.TokenIsElevated != 0
}

/// Runs `exe` with `args` elevated (the UAC prompt appears) and waits up to `limit` for it.
/// Returns its exit code.
pub fn run(exe: &Path, args: &str, limit: Duration) -> Result<u32, ElevateError> {
    let (file, parameters) = (wide(exe.as_os_str()), wide(OsStr::new(args)));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NO_CONSOLE,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: `info` is fully initialised and its strings outlive the call.
    if let Err(error) = unsafe { ShellExecuteExW(&mut info) } {
        if error.code() == ERROR_CANCELLED.to_hresult() {
            return Err(ElevateError::Cancelled);
        }
        return Err(ElevateError::Failed(format!("The step with administrator rights could not be started: {}", error.message())));
    }
    let process = info.hProcess;
    if process.is_invalid() {
        return Err(ElevateError::Failed("Windows did not hand back the elevated process.".to_owned()));
    }
    let millis = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: a process handle this call owns; it is closed below.
    let waited = unsafe { WaitForSingleObject(process, millis) };
    let mut code = 0u32;
    // SAFETY: as above, with a writable u32.
    let read = unsafe { GetExitCodeProcess(process, &mut code) };
    // SAFETY: the handle is closed once.
    let _ = unsafe { CloseHandle(process) };
    match waited {
        WAIT_OBJECT_0 if read.is_ok() => Ok(code),
        WAIT_TIMEOUT => Err(ElevateError::TimedOut),
        _ => Err(ElevateError::Failed("The elevated step ended in an unknown way.".to_owned())),
    }
}
