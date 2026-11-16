//! SYS-24 Bluetooth: toggle / connect / pair.
//!
//! Toggle uses `Radio::GetRadiosAsync` filtered to `Bluetooth` and
//! flips each radio (`SetStateAsync`). Connect and pair open the
//! Bluetooth settings surface (`ms-settings:bluetooth`) because the
//! `Windows.Devices.Enumeration` pairing API is not part of this
//! crate's enabled `windows` features (see the SYS-24 notes for the
//! honest seam and the follow-up).
//!
//! [`crate::exec`] gates every call through
//! [`zug_platform::skip_if_dry_run`] first, so lab/tests only ever
//! see the recorded [`crate::catalog::plan_effects`] rows; the
//! natives gate again so a direct call from a future shell path
//! cannot touch radios or the shell in dry-run (AGENTS.md §2.4,
//! LAB-09).

/// The settings URI that hosts Bluetooth connect and pair flows.
pub const BLUETOOTH_SETTINGS_URI: &str = "ms-settings:bluetooth";

// ---------------------------------------------------------------------------
// Native (Windows, gated by the caller in `exec`).
// ---------------------------------------------------------------------------

#[cfg(not(windows))]
fn unsupported() -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

#[cfg(windows)]
fn open_settings(action: &str) -> std::io::Result<()> {
    let detail = format!(
        "hwnd=NULL operation=open file={} parameters empty directory=NULL show=SW_SHOWNORMAL action={action}",
        BLUETOOTH_SETTINGS_URI
    );
    if zug_platform::skip_if_dry_run("ShellExecuteW", detail) {
        return Ok(());
    }
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let file: Vec<u16> = BLUETOOTH_SETTINGS_URI
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `file` is NUL-terminated and alive for the call; `w!("open")`
    // is a static verb, args/dir are null, SW_SHOWNORMAL is well-formed.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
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
fn open_settings(_action: &str) -> std::io::Result<()> {
    unsupported()
}

/// Toggles the Bluetooth radio (`Radio::SetStateAsync`).
///
/// Gated by the caller in `exec`; gates again here.
#[cfg(windows)]
pub fn toggle_bluetooth_native() -> std::io::Result<bool> {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
    if zug_platform::skip_if_dry_run(
        "Radio::SetStateAsync",
        "kind=Bluetooth action=toggle state=toggle(GetState)",
    ) {
        return Ok(true);
    }
    // SAFETY: thread-local COM init balanced by `CoUninitialize` below.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let result = toggle_bluetooth_inner();
    // SAFETY: balanced with the `CoInitializeEx` above, same thread.
    unsafe {
        CoUninitialize();
    }
    result
}

#[cfg(windows)]
fn toggle_bluetooth_inner() -> std::io::Result<bool> {
    use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
    let access = Radio::RequestAccessAsync()
        .map_err(std::io::Error::other)?
        .get()
        .map_err(std::io::Error::other)?;
    if access != RadioAccessStatus::Allowed {
        return Err(std::io::Error::other("radio access denied"));
    }
    let radios = Radio::GetRadiosAsync()
        .map_err(std::io::Error::other)?
        .get()
        .map_err(std::io::Error::other)?;
    let mut first: Option<bool> = None;
    let count = radios.Size().map_err(std::io::Error::other)?;
    for index in 0..count {
        let radio = radios.GetAt(index).map_err(std::io::Error::other)?;
        if radio.Kind().map_err(std::io::Error::other)? != RadioKind::Bluetooth {
            continue;
        }
        let current = radio.State().map_err(std::io::Error::other)?;
        let next = if current == RadioState::On {
            RadioState::Off
        } else {
            RadioState::On
        };
        let status = radio
            .SetStateAsync(next)
            .map_err(std::io::Error::other)?
            .get()
            .map_err(std::io::Error::other)?;
        if status != RadioAccessStatus::Allowed {
            return Err(std::io::Error::other("radio state change denied"));
        }
        if first.is_none() {
            first = Some(next == RadioState::On);
        }
    }
    first.ok_or_else(|| std::io::Error::other("no Bluetooth radio found"))
}

#[cfg(not(windows))]
pub fn toggle_bluetooth_native() -> std::io::Result<bool> {
    unsupported().map(|_| true)
}

/// Opens Bluetooth settings to connect a paired device.
#[cfg(windows)]
pub fn connect_bluetooth_device_native() -> std::io::Result<()> {
    open_settings("connect")
}

#[cfg(not(windows))]
pub fn connect_bluetooth_device_native() -> std::io::Result<()> {
    unsupported()
}

/// Opens Bluetooth settings to pair a new device.
#[cfg(windows)]
pub fn pair_bluetooth_device_native() -> std::io::Result<()> {
    open_settings("pair")
}

#[cfg(not(windows))]
pub fn pair_bluetooth_device_native() -> std::io::Result<()> {
    unsupported()
}

#[cfg(not(windows))]
fn toggle_bluetooth_inner() -> std::io::Result<bool> {
    unsupported().map(|_| true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_uri_is_the_documented_bluetooth_surface() {
        assert_eq!(BLUETOOTH_SETTINGS_URI, "ms-settings:bluetooth");
        assert!(BLUETOOTH_SETTINGS_URI.starts_with("ms-settings:"));
    }
}
