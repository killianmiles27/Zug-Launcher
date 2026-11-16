//! Safe, dry-run aware Windows login registration helpers.
use crate::{applied, skip_if_dry_run};
use std::io;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "ZugLauncher";

fn validate(path: &str) -> io::Result<()> {
    if path.is_empty() || path.contains(['\0', '"']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid executable path",
        ));
    }
    Ok(())
}

/// Enable or remove the current-user Run entry. The executable is quoted for spaces.
pub fn set_run_entry(path: &str, enabled: bool) -> io::Result<()> {
    validate(path)?;
    let api = if enabled {
        "RegSetValueExW"
    } else {
        "RegDeleteValueW"
    };
    let detail = format!("HKCU\\{RUN_KEY} value={NAME} command=\"{path}\" enabled={enabled}");
    if skip_if_dry_run(api, detail.clone()) {
        return Ok(());
    }
    #[cfg(windows)]
    {
        use windows::{
            core::w,
            Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::Registry::*},
        };
        let mut key = HKEY::default();
        // SAFETY: the constant subkey is terminated and key is valid output storage.
        unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
                None,
                KEY_SET_VALUE,
                &mut key,
            )
        }
        .ok()
        .map_err(io::Error::other)?;
        let result = if enabled {
            let value: Vec<u8> = format!("\"{path}\"\0")
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            // SAFETY: key is open, name is terminated and bytes contain a terminated UTF-16 string.
            unsafe { RegSetValueExW(key, w!("ZugLauncher"), None, REG_SZ, Some(&value)) }
        } else {
            // SAFETY: key is open and the value name is terminated.
            unsafe { RegDeleteValueW(key, w!("ZugLauncher")) }
        };
        // SAFETY: key was successfully opened above and is closed once.
        unsafe {
            let _ = RegCloseKey(key);
        }
        if result != ERROR_FILE_NOT_FOUND || enabled {
            result.ok().map_err(io::Error::other)?;
        }
        applied().record(api, detail);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (api, detail);
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }
}

/// Returns whether the Run entry exists; lab always returns false without reading the registry.
pub fn run_entry_enabled() -> io::Result<bool> {
    let detail = format!("HKCU\\{RUN_KEY} value={NAME}");
    if skip_if_dry_run("RegQueryValueExW", detail.clone()) {
        return Ok(false);
    }
    #[cfg(windows)]
    {
        use windows::{
            core::w,
            Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::Registry::*},
        };
        let mut key = HKEY::default();
        // SAFETY: constant path and valid output pointer.
        let open = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
                None,
                KEY_QUERY_VALUE,
                &mut key,
            )
        };
        if open == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        open.ok().map_err(io::Error::other)?;
        let mut size = 0;
        // SAFETY: open key and valid size output pointer.
        let result =
            unsafe { RegQueryValueExW(key, w!("ZugLauncher"), None, None, None, Some(&mut size)) };
        // SAFETY: key was opened above.
        unsafe {
            let _ = RegCloseKey(key);
        }
        if result == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        result.ok().map_err(io::Error::other)?;
        applied().record("RegQueryValueExW", detail);
        Ok(true)
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }
}

/// Register a highest-privilege logon task for the current user, or remove it.
/// The caller is responsible for arranging any privileges required by Windows.
pub fn set_highest_task(path: &str, enabled: bool) -> io::Result<()> {
    validate(path)?;
    let detail =
        format!("name={NAME} path={path:?} trigger=logon runlevel=highest enabled={enabled}");
    if skip_if_dry_run("ITaskService", detail.clone()) {
        return Ok(());
    }
    let _ = detail;
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Task Scheduler requires the windows Win32_System_Ole feature",
    ))
}
