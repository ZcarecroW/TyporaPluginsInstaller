//! Other programs' processes: finding a program's running processes, asking its windows to
//! close the way the close button does, starting it, and the version in its file.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE};
use windows::core::{BOOL, PCWSTR, PWSTR, w};

use crate::util::{from_wide, os_from_wide, wide};

/// A running process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    /// The program's full path, where Windows tells it.
    pub exe: Option<PathBuf>,
    /// When the process started (100 ns since 1601), where Windows tells it.
    pub started: Option<u64>,
}

/// A handle closed when dropped.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this guard and closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// The running processes whose executable is called `file_name` (`Typora.exe`, any case).
pub fn named(file_name: &str) -> Vec<Process> {
    // SAFETY: no preconditions; the handle is closed by the guard.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else { return Vec::new() };
    let snapshot = Owned(snapshot);
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut found = Vec::new();
    // SAFETY: an open snapshot and an entry whose size field is set.
    let mut more = unsafe { Process32FirstW(snapshot.0, &mut entry) }.is_ok();
    while more {
        if from_wide(&entry.szExeFile).eq_ignore_ascii_case(file_name) {
            let (exe, started) = details(entry.th32ProcessID);
            found.push(Process { pid: entry.th32ProcessID, exe, started });
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot.0, &mut entry) }.is_ok();
    }
    found
}

/// The full path and start time of a process, where it may be asked.
pub(crate) fn details(pid: u32) -> (Option<PathBuf>, Option<u64>) {
    // SAFETY: no preconditions; the handle is closed by the guard.
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else { return (None, None) };
    let handle = Owned(handle);
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: an open handle; the buffer is writable for `len` units.
    let exe = unsafe { QueryFullProcessImageNameW(handle.0, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut len) }
        .ok()
        .map(|()| PathBuf::from(os_from_wide(buffer.get(..len as usize).unwrap_or_default())));
    let (mut created, mut exited, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: an open handle and four writable FILETIMEs.
    let started = unsafe { GetProcessTimes(handle.0, &mut created, &mut exited, &mut kernel, &mut user) }
        .ok()
        .map(|()| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime));
    (exe, started)
}

/// The processes of the program at `exe` (compared by full path, any case).
pub fn of_program(exe: &Path) -> Vec<Process> {
    let Some(name) = exe.file_name().and_then(|name| name.to_str()) else { return Vec::new() };
    named(name)
        .into_iter()
        .filter(|process| process.exe.as_deref().is_none_or(|path| path.as_os_str().eq_ignore_ascii_case(exe.as_os_str())))
        .collect()
}

/// The version a program's file carries, as `1.14.18` (a fourth number only when it is not zero).
/// `None` for a file without version information. It says what is really there, also for a
/// program no installer recorded, and while an installer is still at work.
pub fn file_version(exe: &Path) -> Option<String> {
    /// Far more than any program carries (a few KB).
    const MAX_BYTES: u32 = 1024 * 1024;
    let path = wide(exe.as_os_str());
    // SAFETY: a NUL-terminated path; the call only measures.
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(path.as_ptr()), None) };
    if size == 0 || size > MAX_BYTES {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    // SAFETY: the buffer is writable for `size` bytes, which is what is passed.
    unsafe { GetFileVersionInfoW(PCWSTR(path.as_ptr()), None, size, data.as_mut_ptr().cast()) }.ok()?;
    let mut fixed: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut len = 0u32;
    // SAFETY: `data` holds the block the call above wrote; the out pointers are writable.
    let found = unsafe { VerQueryValueW(data.as_ptr().cast(), w!("\\"), &mut fixed, &mut len) };
    if !found.as_bool() || fixed.is_null() || (len as usize) < size_of::<VS_FIXEDFILEINFO>() {
        return None;
    }
    // SAFETY: Windows returned a pointer into `data`, which is still alive, to at least
    // `size_of::<VS_FIXEDFILEINFO>()` bytes; an unaligned read makes no claim on its address.
    let info = unsafe { fixed.cast::<VS_FIXEDFILEINFO>().read_unaligned() };
    let (high, low) = (info.dwFileVersionMS, info.dwFileVersionLS);
    let (major, minor, patch, build) = (high >> 16, high & 0xffff, low >> 16, low & 0xffff);
    if (major, minor, patch, build) == (0, 0, 0, 0) {
        return None;
    }
    Some(if build == 0 { format!("{major}.{minor}.{patch}") } else { format!("{major}.{minor}.{patch}.{build}") })
}

struct Search {
    pids: Vec<u32>,
    windows: Vec<HWND>,
}

unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the address of the `Search` that `close_windows` passed and keeps alive.
    let search = unsafe { &mut *(data.0 as *mut Search) };
    let mut pid = 0u32;
    // SAFETY: a window handle from the enumeration and a writable u32.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    // SAFETY: a plain query about a window from the enumeration.
    if search.pids.contains(&pid) && unsafe { IsWindowVisible(hwnd) }.as_bool() {
        search.windows.push(hwnd);
    }
    BOOL(1)
}

/// Asks every visible top-level window of the processes `pids` to close, as its close button
/// would. A program with unsaved work asks the user first. Returns how many windows were asked.
pub fn close_windows(pids: &[u32]) -> usize {
    let mut search = Search { pids: pids.to_vec(), windows: Vec::new() };
    // SAFETY: the callback matches the expected signature and gets the address of `search`,
    // which lives until the call returns.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&raw mut search as isize)) };
    for hwnd in &search.windows {
        // SAFETY: posting a message takes a window handle by value and tolerates a stale one.
        let _ = unsafe { PostMessageW(Some(*hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
    search.windows.len()
}

/// Waits until none of the processes of `exe` runs any more. `false`: some still ran after `limit`.
pub fn wait_until_gone(exe: &Path, limit: Duration) -> bool {
    let started = Instant::now();
    loop {
        if of_program(exe).is_empty() {
            return true;
        }
        if started.elapsed() >= limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Starts a program with the caller's rights, in its own folder, and does not wait for it.
pub fn start(exe: &Path) -> Result<(), String> {
    let mut command = std::process::Command::new(exe);
    if let Some(folder) = exe.parent() {
        command.current_dir(folder);
    }
    command.spawn().map(drop).map_err(|error| format!("{} could not be started: {error}", exe.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_file_tells_its_version_and_other_files_none() {
        let explorer = file_version(&crate::util::windows_dir().join("explorer.exe")).expect("explorer.exe has a version");
        // Windows tells programs without a manifest for it (this test) that its own files are 6.2.
        assert!((3..=4).contains(&explorer.split('.').count()) && explorer.split('.').all(|part| part.parse::<u16>().is_ok()), "{explorer}");
        assert_eq!(file_version(&crate::util::windows_dir().join("win.ini")), None);
        assert_eq!(file_version(Path::new(r"C:\no\such\file.exe")), None);
    }

    #[test]
    fn this_process_is_found_by_name_with_its_path() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_str().unwrap().to_owned();
        let found = named(&name.to_uppercase());
        let me = found.iter().find(|process| process.pid == std::process::id()).expect("this process");
        assert_eq!(me.exe.as_deref().map(|path| path.as_os_str().to_ascii_lowercase()), Some(exe.as_os_str().to_ascii_lowercase()));
        assert!(me.started.is_some_and(|started| started > 0));
        assert!(of_program(&exe).iter().any(|process| process.pid == std::process::id()));
        assert!(named("no-such-program-pluginkeeper.exe").is_empty());
    }
}
