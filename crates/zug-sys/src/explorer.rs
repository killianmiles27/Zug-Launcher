//! SYS-21 Toggle Hidden Files / File Extensions.
//!
//! Both are per-user DWORDs under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced`:
//!
//! | Value | Show | Hide |
//! |---|---|---|
//! | `Hidden` (hidden files/folders) | `1` | `2` |
//! | `HideFileExt` (known file extensions) | `0` | `1` |
//!
//! Toggling reads the DWORD (`Hidden` defaults to `2`/hidden,
//! `HideFileExt` defaults to `1`/hidden when the value is absent) and
//! writes the opposite side, then calls `SHChangeNotify` so Explorer
//! refreshes its open folders.
//!
//! [`crate::exec`] gates every call through
//! [`zug_platform::skip_if_dry_run`] first, so lab/tests only ever see
//! the recorded [`crate::catalog::plan_effects`] rows.

/// Registry subkey for the Explorer visibility values.
pub const ADVANCED_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";

/// Yields the other `Hidden` side (`1` shown ⇄ `2` hidden).
pub fn next_hidden(shown: bool) -> i32 {
    if shown {
        2
    } else {
        1
    }
}

/// Yields the other `HideFileExt` side (`0` shown ⇄ `1` hidden).
pub fn next_hide_ext(shown: bool) -> i32 {
    if shown {
        1
    } else {
        0
    }
}

/// Whether a stored `Hidden` DWORD means "hidden files shown".
pub fn hidden_shown(stored: i32) -> bool {
    stored == 1
}

/// Whether a stored `HideFileExt` DWORD means "extensions shown".
pub fn extensions_shown(stored: i32) -> bool {
    stored == 0
}

// ---------------------------------------------------------------------------
// Native (Windows, gated by the caller in `exec`).
// ---------------------------------------------------------------------------

#[cfg(not(windows))]
fn unsupported() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Unsupported, "Windows only")
}

/// Reads one DWORD value (absent value → `default`).
#[cfg(windows)]
fn read_dword(key: windows::Win32::System::Registry::HKEY, name: &str, default: i32) -> i32 {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{RegQueryValueExW, REG_DWORD, REG_VALUE_TYPE};
    let name_wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut data: u32 = 0;
    let mut len = u32::try_from(std::mem::size_of::<u32>()).expect("4 fits in u32");
    let mut value_type = REG_VALUE_TYPE(0);
    // SAFETY: `key` is open, `name_wide` is NUL-terminated and alive,
    // and `data`/`len`/`value_type` are valid out-storage for a DWORD.
    let queried = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name_wide.as_ptr()),
            None,
            Some(&mut value_type as *mut REG_VALUE_TYPE),
            Some(&mut data as *mut u32 as *mut u8),
            Some(&mut len as *mut u32),
        )
    };
    if queried.0 != 0 || value_type != REG_DWORD || len != 4 {
        return default;
    }
    i32::try_from(data).unwrap_or(default)
}

/// Writes one DWORD value.
#[cfg(windows)]
fn write_dword(
    key: windows::Win32::System::Registry::HKEY,
    name: &str,
    value: i32,
) -> std::io::Result<()> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{RegSetValueExW, REG_DWORD};
    let name_wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let data = u32::try_from(value).unwrap_or(0).to_le_bytes();
    // SAFETY: `key` is open, `name_wide` is NUL-terminated and alive,
    // and `data` is exactly 4 bytes for REG_DWORD.
    unsafe {
        RegSetValueExW(
            key,
            PCWSTR(name_wide.as_ptr()),
            None,
            REG_DWORD,
            Some(&data),
        )
    }
    .ok()
    .map_err(std::io::Error::other)
}

/// Opens the Advanced key once (`read` during the toggle, `write` when
/// storing the new values).
#[cfg(windows)]
fn open_advanced(write: bool) -> std::io::Result<windows::Win32::System::Registry::HKEY> {
    use windows::Win32::System::Registry::{
        RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE,
    };
    let subkey: Vec<u16> = ADVANCED_SUBKEY
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut key = HKEY::default();
    // SAFETY: `subkey` is NUL-terminated and alive; `key` is valid
    // out-storage for the opened key.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            windows::core::PCWSTR(subkey.as_ptr()),
            None,
            if write {
                KEY_SET_VALUE
            } else {
                KEY_QUERY_VALUE
            },
            &mut key,
        )
    };
    if opened.0 != 0 {
        return Err(std::io::Error::other("Explorer\\Advanced key not found"));
    }
    Ok(key)
}

/// Toggles `Hidden` (`1` shown ⇄ `2` hidden), returning the new
/// shown/hidden state.
#[cfg(windows)]
pub fn toggle_hidden_files_native() -> std::io::Result<bool> {
    use windows::Win32::System::Registry::RegCloseKey;
    let key = open_advanced(false)?;
    let stored = read_dword(key, "Hidden", 2);
    // SAFETY: `key` was returned by RegOpenKeyExW, closed exactly once.
    unsafe {
        let _ = RegCloseKey(key);
    }
    let next = next_hidden(hidden_shown(stored));
    let key = open_advanced(true)?;
    let result = write_dword(key, "Hidden", next);
    // SAFETY: `key` was returned by RegOpenKeyExW, closed exactly once.
    unsafe {
        let _ = RegCloseKey(key);
    }
    result?;
    notify_explorer();
    Ok(hidden_shown(next))
}

/// Toggles `HideFileExt` (`0` shown ⇄ `1` hidden), returning the new
/// shown/hidden state.
#[cfg(windows)]
pub fn toggle_file_extensions_native() -> std::io::Result<bool> {
    use windows::Win32::System::Registry::RegCloseKey;
    let key = open_advanced(false)?;
    let stored = read_dword(key, "HideFileExt", 1);
    // SAFETY: `key` was returned by RegOpenKeyExW, closed exactly once.
    unsafe {
        let _ = RegCloseKey(key);
    }
    let next = next_hide_ext(extensions_shown(stored));
    let key = open_advanced(true)?;
    let result = write_dword(key, "HideFileExt", next);
    // SAFETY: `key` was returned by RegOpenKeyExW, closed exactly once.
    unsafe {
        let _ = RegCloseKey(key);
    }
    result?;
    notify_explorer();
    Ok(extensions_shown(next))
}

/// `SHChangeNotify` refresh so open Explorer folders re-read the
/// Advanced visibility values (best effort; failure is ignored — the
/// next Explorer open always re-reads them).
#[cfg(windows)]
fn notify_explorer() {
    use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
    // SAFETY: SHCNE_ASSOCCHANGED with null pidl/psz is the documented
    // "shell data changed, re-read" notice; the pointers are null.
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
}

#[cfg(not(windows))]
pub fn toggle_hidden_files_native() -> std::io::Result<bool> {
    Err(unsupported())
}

#[cfg(not(windows))]
pub fn toggle_file_extensions_native() -> std::io::Result<bool> {
    Err(unsupported())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_sides_are_one_and_two() {
        assert!(hidden_shown(1));
        assert!(!hidden_shown(2));
        assert_eq!(next_hidden(true), 2);
        assert_eq!(next_hidden(false), 1);
    }

    #[test]
    fn extensions_sides_are_zero_and_one() {
        assert!(extensions_shown(0));
        assert!(!extensions_shown(1));
        assert_eq!(next_hide_ext(true), 1);
        assert_eq!(next_hide_ext(false), 0);
    }

    #[test]
    fn toggles_are_involutions() {
        for shown in [false, true] {
            assert_eq!(hidden_shown(next_hidden(shown)), !shown);
            assert_eq!(
                extensions_shown(next_hide_ext(extensions_shown(next_hide_ext(shown)))),
                shown
            );
        }
    }
}
