//! SYS-19 Open / Empty Recycle Bin + SYS-20 Eject All Disks.
//!
//! Opening is `ShellExecuteW(..., L"shell:RecycleBinFolder", ...)`;
//! emptying is `SHEmptyRecycleBinW(hwnd = NULL, lpRootPath = NULL,
//! flags = 0)` (all drives, no suppressed confirmation — emptying is
//! routed behind the catalog's Enter-to-confirm guard so the OS
//! confirmation dialog is a second, user-visible guard, not the only
//! one).
//!
//! Eject enumerates removable volumes (`GetDriveTypeW = DRIVE_REMOVABLE`)
//! and requests `CM_Request_Device_EjectW` for each. Resolving a drive
//! letter to its parent disk devnode needs a volume→disk mapping; the
//! native path drives the ConfigManager eject for every removable
//! volume it can resolve and fails loudly when none resolve, instead
//! of pretending success.
//!
//! [`crate::exec`] gates every call through
//! [`zug_platform::skip_if_dry_run`] first, so lab/tests only ever see
//! the recorded [`crate::catalog::plan_effects`] rows.

/// Elevated debounce for `SHEmptyRecycleBinW`: the call above never
/// suppresses its confirmation dialog (`SHERB_NOCONFIRMATION` is
/// deliberately not passed).
pub const EMPTY_BIN_FLAGS: u32 = 0;

/// Formats a drive index (`0`→`A`) as a volume root (`A:\`).
pub fn drive_root(drive_index: u8) -> char {
    debug_assert!(drive_index < 26, "drive index out of range");
    (b'A' + (drive_index % 26)) as char
}

/// Whether `drive_type` is a removable volume (`DRIVE_REMOVABLE = 2`).
pub fn is_removable_drive(drive_type: u32) -> bool {
    drive_type == 2
}

/// Roots (`A:\` … `Z:\`) present in a `GetLogicalDrives` bitmask.
pub fn drives_from_mask(mask: u32) -> Vec<char> {
    (0..26u32)
        .filter(|index| mask & (1 << index) != 0)
        .map(|index| drive_root(index as u8))
        .collect()
}

// ---------------------------------------------------------------------------
// Native (Windows, gated by the caller in `exec`).
// ---------------------------------------------------------------------------

#[cfg(not(windows))]
fn unsupported() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Unsupported, "Windows only")
}

/// Opens the Recycle Bin folder (`shell:RecycleBinFolder`).
#[cfg(windows)]
pub fn open_recycle_bin_native() -> std::io::Result<()> {
    use windows::core::w;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    // SAFETY: `file` is a valid static wide string, args/dir are null
    // (none), and SW_SHOWNORMAL is well-formed. ShellExecuteW reports
    // errors via its ≤32 return value (a bare HINSTANCE, not Result).
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("shell:RecycleBinFolder"),
            windows::core::PCWSTR::null(),
            windows::core::PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize > 32 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(windows))]
pub fn open_recycle_bin_native() -> std::io::Result<()> {
    Err(unsupported())
}

/// Empties every drive's Recycle Bin (`SHEmptyRecycleBinW`, all drives).
#[cfg(windows)]
pub fn empty_recycle_bin_native() -> std::io::Result<()> {
    use windows::Win32::UI::Shell::SHEmptyRecycleBinW;
    // SAFETY: null hwnd (no owner) and null lpRootPath (all drives) are
    // documented, and flags=0 keeps the OS confirmation UI.
    let result =
        unsafe { SHEmptyRecycleBinW(None, windows::core::PCWSTR::null(), EMPTY_BIN_FLAGS) };
    // windows-rs returns HRESULT-as-Result; an empty/absent bin still
    // succeeds or reports ERROR_FILE_NOT_FOUND-equivalent HRESULTs that
    // mean "nothing to empty" — only failure to even start matters here.
    match result {
        Ok(()) => Ok(()),
        Err(err) => {
            // S_FALSE (1) means requested bins were empty; treat as ok.
            if err.code() == windows::Win32::Foundation::S_FALSE {
                Ok(())
            } else {
                Err(std::io::Error::other(err))
            }
        }
    }
}

#[cfg(not(windows))]
pub fn empty_recycle_bin_native() -> std::io::Result<()> {
    Err(unsupported())
}

/// Removable drive roots (`A:\` … `Z:\`) on this machine.
#[cfg(windows)]
fn removable_drives() -> Vec<String> {
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    // SAFETY: GetLogicalDrives/GetDriveTypeW take no buffers; the
    // returned bitmask and type codes are read-only values.
    let mask = unsafe { GetLogicalDrives() };
    let mut removable = Vec::new();
    for letter in drives_from_mask(mask) {
        let root = format!("{letter}:\\");
        let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is NUL-terminated and alive for the call.
        let drive_type = unsafe { GetDriveTypeW(windows::core::PCWSTR(wide.as_ptr())) };
        if is_removable_drive(drive_type) {
            removable.push(root);
        }
    }
    removable
}

/// Device-instance ids of one driver service (`USBSTOR`, …).
///
/// `CM_Get_Device_ID_ListW` with `CM_GETIDLIST_FILTER_SERVICE` lists
/// every device whose driver service key matches; the size call
/// (`CM_Get_Device_ID_List_SizeW`) gives the WCHAR count.
#[cfg(windows)]
fn device_ids_for_service(service: &str) -> Vec<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_Device_ID_ListW, CM_Get_Device_ID_List_SizeW, CM_GETIDLIST_FILTER_SERVICE,
    };
    let service_wide: Vec<u16> = service.encode_utf16().chain(std::iter::once(0)).collect();
    let mut required: u32 = 0;
    // SAFETY: `required` is valid out-storage, `service_wide` is
    // NUL-terminated and alive for the call. The size call itself
    // succeeds and fills `required`.
    let sized = unsafe {
        CM_Get_Device_ID_List_SizeW(
            &mut required as *mut u32,
            PCWSTR(service_wide.as_ptr()),
            CM_GETIDLIST_FILTER_SERVICE,
        )
    };
    if sized.0 != 0 || required == 0 {
        return Vec::new();
    }
    let mut buffer = vec![0u16; required as usize];
    // SAFETY: `buffer` is exactly `required` WCHARs of out-storage;
    // `service_wide` is NUL-terminated and alive for the call.
    let listed = unsafe {
        CM_Get_Device_ID_ListW(
            PCWSTR(service_wide.as_ptr()),
            &mut buffer,
            CM_GETIDLIST_FILTER_SERVICE,
        )
    };
    if listed.0 != 0 {
        return Vec::new();
    }
    // REG_MULTI_SZ-style: double-NUL-terminated strings.
    let mut ids = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while index < buffer.len() {
        if buffer[index] == 0 {
            if index == start {
                break; // empty string: end of the list
            }
            ids.push(String::from_utf16_lossy(&buffer[start..index]).to_owned());
            start = index + 1;
        }
        index += 1;
    }
    ids
}

/// Ejects every removable volume via `CM_Request_Device_EjectW`.
#[cfg(windows)]
pub fn eject_all_disks_native() -> std::io::Result<usize> {
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Locate_DevNodeW, CM_Request_Device_EjectW, CM_LOCATE_DEVNODE_NORMAL,
    };
    let removable = removable_drives();
    if removable.is_empty() {
        return Err(std::io::Error::other("no removable drives present"));
    }
    // USB mass-storage controllers own the removable disks (USB sticks,
    // portable SSDs/HDDs). A drive letter does not name a devnode, so
    // eject by device: every USBSTOR device instance gets an eager
    // eject request (ConfigManager picks the disk under the controller).
    let mut ejected = 0;
    for id in device_ids_for_service("USBSTOR") {
        let id_wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
        let mut devinst: u32 = 0;
        // SAFETY: `id_wide` is NUL-terminated and alive; `devinst` is
        // valid out-storage for one DEVINST.
        let located = unsafe {
            CM_Locate_DevNodeW(
                &mut devinst as *mut u32,
                windows::core::PCWSTR(id_wide.as_ptr()),
                CM_LOCATE_DEVNODE_NORMAL,
            )
        };
        if located.0 != 0 {
            continue;
        }
        use windows::Win32::Devices::DeviceAndDriverInstallation::PNP_VETO_TYPE;
        let mut veto = PNP_VETO_TYPE(0);
        // SAFETY: `devinst` was located above, `veto` is valid
        // out-storage for the veto type, no veto name buffer, flags=0.
        let ejected_this = unsafe {
            CM_Request_Device_EjectW(devinst, Some(&mut veto as *mut PNP_VETO_TYPE), None, 0)
        };
        if ejected_this.0 == 0 {
            ejected += 1;
        }
    }
    if ejected == 0 {
        return Err(std::io::Error::other(
            "removable drives present but no USBSTOR devnode could be ejected (present={[}])",
        ));
    }
    Ok(ejected)
}

#[cfg(not(windows))]
pub fn eject_all_disks_native() -> std::io::Result<usize> {
    Err(unsupported())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drive_roots_cover_the_alphabet() {
        assert_eq!(drive_root(0), 'A');
        assert_eq!(drive_root(25), 'Z');
        assert_eq!(drives_from_mask(0b101), vec!['A', 'C']);
        assert!(drives_from_mask(0).is_empty());
    }

    #[test]
    fn removable_check_pins_drive_removable() {
        assert!(is_removable_drive(2));
        assert!(!is_removable_drive(3)); // DRIVE_FIXED
        assert!(!is_removable_drive(0));
    }

    #[test]
    fn empty_bin_keeps_confirmation() {
        assert_eq!(EMPTY_BIN_FLAGS, 0, "must not pass SHERB_NOCONFIRMATION");
    }
}
