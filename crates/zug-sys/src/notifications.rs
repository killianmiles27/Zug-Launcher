//! SYS-26 Dismiss notifications / Do Not Disturb.
//!
//! There is no public setter for Do Not Disturb on Windows 11
//! (the WNF state is undocumented and the historic toast-enable
//! registry value is ignored past build 17134 — see the SYS-26
//! notes). The implemented seam is the notifications settings
//! surface (`ms-settings:notifications`), which hosts the Do Not
//! Disturb toggle and the notification-clear controls; dismissal
//! and DND both open that surface with an `action` hint in the
//! dry-run plan so `zugctl log` distinguishes the two intents.
//!
//! [`crate::exec`] gates every call through
//! [`zug_platform::skip_if_dry_run`] first, so lab/tests only ever
//! see the recorded [`crate::catalog::plan_effects`] rows; the
//! natives gate again so a direct call from a future shell path
//! cannot touch the shell in dry-run (AGENTS.md §2.4, LAB-09).

/// The settings URI that hosts DND and the notification-clear flows.
pub const NOTIFICATIONS_SETTINGS_URI: &str = "ms-settings:notifications";

// ---------------------------------------------------------------------------
// Native (Windows, gated by the caller in `exec`).
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn open_settings(action: &str) -> std::io::Result<()> {
    let detail = format!(
        "hwnd=NULL operation=open file={} parameters empty directory=NULL show=SW_SHOWNORMAL action={action}",
        NOTIFICATIONS_SETTINGS_URI
    );
    if zug_platform::skip_if_dry_run("ShellExecuteW", detail) {
        return Ok(());
    }
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let file: Vec<u16> = NOTIFICATIONS_SETTINGS_URI
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `file` is NUL-terminated and alive for the call; the verb is
    // a static string, args/dir are null, SW_SHOWNORMAL is well-formed.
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
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

/// Dismisses notifications via the notifications settings surface.
///
/// Gated by the caller in `exec`; gates again here.
#[cfg(windows)]
pub fn dismiss_notifications_native() -> std::io::Result<()> {
    open_settings("dismiss")
}

#[cfg(not(windows))]
pub fn dismiss_notifications_native() -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

/// Toggles Do Not Disturb via the notifications settings surface.
///
/// Gated by the caller in `exec`; gates again here.
#[cfg(windows)]
pub fn toggle_do_not_disturb_native() -> std::io::Result<()> {
    open_settings("toggle_dnd")
}

#[cfg(not(windows))]
pub fn toggle_do_not_disturb_native() -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_uri_is_the_documented_notifications_surface() {
        assert_eq!(NOTIFICATIONS_SETTINGS_URI, "ms-settings:notifications");
    }
}
