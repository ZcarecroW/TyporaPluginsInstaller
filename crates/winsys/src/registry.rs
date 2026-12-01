//! Reading and writing a few registry values: where installers record programs, and the
//! current user's own keys (autostart, notification registration).

use std::ffi::OsStr;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_SAM_FLAGS, REG_SZ, RRF_RT_REG_EXPAND_SZ,
    RRF_RT_REG_SZ, RegCloseKey, RegDeleteKeyValueW, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, RegSetKeyValueW,
};
use windows::core::{PCWSTR, PWSTR};

use crate::util::{from_wide, wide};

/// The longest value read, in UTF-16 units.
const MAX_VALUE_CHARS: usize = 32 * 1024;

/// A registry hive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hive {
    LocalMachine,
    CurrentUser,
}

/// Which view of the registry: 64-bit programs' keys or 32-bit programs' (`WOW6432Node`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Native,
    Wow32,
}

impl Hive {
    fn key(self) -> HKEY {
        match self {
            Hive::LocalMachine => HKEY_LOCAL_MACHINE,
            Hive::CurrentUser => HKEY_CURRENT_USER,
        }
    }
}

fn access(view: View) -> REG_SAM_FLAGS {
    KEY_READ
        | match view {
            View::Native => KEY_WOW64_64KEY,
            View::Wow32 => KEY_WOW64_32KEY,
        }
}

/// An open key, closed when dropped.
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the key was opened by `open` and is closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn open(hive: Hive, path: &str, view: View) -> Option<Key> {
    let path = wide(OsStr::new(path));
    let mut key = HKEY::default();
    // SAFETY: `path` is NUL-terminated and outlives the call; `key` is a valid out pointer.
    let status = unsafe { RegOpenKeyExW(hive.key(), PCWSTR(path.as_ptr()), None, access(view), &mut key) };
    (status == ERROR_SUCCESS).then_some(Key(key))
}

/// A string value (`REG_SZ` or `REG_EXPAND_SZ`, not expanded). `None` when the key or the value
/// is missing or is not a string.
pub fn read_string(hive: Hive, path: &str, name: &str, view: View) -> Option<String> {
    let key = open(hive, path, view)?;
    let name = wide(OsStr::new(name));
    let mut bytes = 0u32;
    // SAFETY: an open key and a NUL-terminated name; with no buffer the call only measures.
    let status =
        unsafe { RegGetValueW(key.0, PCWSTR::null(), PCWSTR(name.as_ptr()), RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ, None, None, Some(&mut bytes)) };
    if status != ERROR_SUCCESS || bytes as usize > MAX_VALUE_CHARS * 2 {
        return None;
    }
    let mut buffer = vec![0u16; (bytes as usize).div_ceil(2) + 1];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: the buffer is writable for `size` bytes, which is what is passed.
    let status = unsafe {
        RegGetValueW(
            key.0,
            PCWSTR::null(),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    (status == ERROR_SUCCESS).then(|| from_wide(&buffer))
}

/// The names of the subkeys of a key.
pub fn subkeys(hive: Hive, path: &str, view: View) -> Vec<String> {
    let Some(key) = open(hive, path, view) else { return Vec::new() };
    let mut names = Vec::new();
    for index in 0..10_000u32 {
        let mut buffer = [0u16; 256];
        let mut len = buffer.len() as u32;
        // SAFETY: an open key; the buffer is writable for `len` UTF-16 units.
        let status = unsafe { RegEnumKeyExW(key.0, index, Some(PWSTR(buffer.as_mut_ptr())), &mut len, None, None, None, None) };
        if status == ERROR_NO_MORE_ITEMS || status != ERROR_SUCCESS {
            break;
        }
        names.push(String::from_utf16_lossy(buffer.get(..len as usize).unwrap_or_default()));
    }
    names
}

/// Writes a string value under the current user's key `path`, creating the key.
pub fn set_user_string(path: &str, name: &str, value: &str) -> Result<(), String> {
    let (path_w, name_w, value_w) = (wide(OsStr::new(path)), wide(OsStr::new(name)), wide(OsStr::new(value)));
    let bytes = u32::try_from(value_w.len() * 2).map_err(|_| "the value is too long".to_owned())?;
    // SAFETY: the strings are NUL-terminated and outlive the call; the data pointer is valid for `bytes` bytes.
    let status = unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(path_w.as_ptr()), PCWSTR(name_w.as_ptr()), REG_SZ.0, Some(value_w.as_ptr().cast()), bytes)
    };
    if status == ERROR_SUCCESS { Ok(()) } else { Err(format!("the registry value {path}\\{name} could not be written ({})", status.0)) }
}

/// Removes a value under the current user's key `path`. Succeeds if it was not there.
pub fn delete_user_value(path: &str, name: &str) -> Result<(), String> {
    let (path_w, name_w) = (wide(OsStr::new(path)), wide(OsStr::new(name)));
    // SAFETY: both strings are NUL-terminated and outlive the call.
    let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(path_w.as_ptr()), PCWSTR(name_w.as_ptr())) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("the registry value {path}\\{name} could not be removed ({})", status.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key every Windows has, read through both views.
    #[test]
    fn reads_values_and_subkeys_that_every_windows_has() {
        let path = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        let product = read_string(Hive::LocalMachine, path, "ProductName", View::Native).expect("ProductName");
        assert!(product.contains("Windows"), "{product}");
        assert_eq!(read_string(Hive::LocalMachine, path, "NoSuchValue-PluginKeeper", View::Native), None);
        assert!(!subkeys(Hive::LocalMachine, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall", View::Native).is_empty());
    }

    #[test]
    fn user_values_are_written_read_and_removed() {
        let path = r"Software\PluginKeeperTest";
        set_user_string(path, "probe", "ä value").unwrap();
        assert_eq!(read_string(Hive::CurrentUser, path, "probe", View::Native).as_deref(), Some("ä value"));
        delete_user_value(path, "probe").unwrap();
        delete_user_value(path, "probe").unwrap();
        assert_eq!(read_string(Hive::CurrentUser, path, "probe", View::Native), None);
        let path_w = wide(OsStr::new(path));
        // SAFETY: a NUL-terminated path; removes the empty test key.
        let _ = unsafe { windows::Win32::System::Registry::RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(path_w.as_ptr())) };
    }
}
