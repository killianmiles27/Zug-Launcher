//! Error type for the window executors.

use std::fmt;

/// Why an executor refused (or failed) an action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WmError {
    /// UIPI: the target window is elevated, the launcher is not.
    /// `SetWindowPos` would fail with `ERROR_ACCESS_DENIED`; the
    /// executor surfaces it before touching Win32 instead.
    UipiBlocked,
    /// No monitor is available to compute a layout against.
    NoMonitor,
    /// The window handle is invalid (`0`).
    InvalidHwnd,
    /// No window is available to focus (e.g. Focus Next App with no
    /// same-app peers).
    NoWindow,
    /// The requested step has nothing to do (e.g. Undo with an empty
    /// restore stack).
    NothingToUndo,
    /// The virtual desktop index is outside `1..=9` or names no
    /// existing desktop (WIN-18).
    InvalidDesktop,
    /// The virtual desktop name is empty, overlong or contains a NUL
    /// (WIN-18).
    InvalidDesktopName,
    /// The operation needs Windows; this build is not on Windows.
    Unsupported,
    /// A Win32 call failed at runtime (message is `last_os_error`).
    Win32(String),
}

impl fmt::Display for WmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UipiBlocked => f.write_str("window is elevated; launcher cannot move it (UIPI)"),
            Self::NoMonitor => f.write_str("no monitor available"),
            Self::InvalidHwnd => f.write_str("invalid window handle"),
            Self::NoWindow => f.write_str("no window available"),
            Self::NothingToUndo => f.write_str("nothing to undo"),
            Self::InvalidDesktop => f.write_str("invalid virtual desktop"),
            Self::InvalidDesktopName => f.write_str("invalid virtual desktop name"),
            Self::Unsupported => f.write_str("Windows only"),
            Self::Win32(detail) => write!(f, "Win32 call failed: {detail}"),
        }
    }
}

impl std::error::Error for WmError {}

/// UIPI guard: moving an elevated window from a non-elevated launcher
/// would be blocked by UIPI, so the executor refuses up front.
///
/// `window_elevated`/`self_elevated` are injected so tests cover both
/// sides without a real elevated process. `None` for "unknown" is
/// treated as non-elevated (the common case): only a *known* elevated
/// target blocks.
pub fn check_uipi(window_elevated: bool, self_elevated: bool) -> Result<(), WmError> {
    if window_elevated && !self_elevated {
        Err(WmError::UipiBlocked)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uipi_blocks_only_elevated_targets_from_plain_launchers() {
        assert_eq!(check_uipi(true, false), Err(WmError::UipiBlocked));
        assert_eq!(check_uipi(true, true), Ok(()));
        assert_eq!(check_uipi(false, false), Ok(()));
        assert_eq!(check_uipi(false, true), Ok(()));
    }

    #[test]
    fn errors_display() {
        assert_eq!(
            WmError::UipiBlocked.to_string(),
            "window is elevated; launcher cannot move it (UIPI)"
        );
        assert_eq!(WmError::NoMonitor.to_string(), "no monitor available");
        assert_eq!(WmError::InvalidHwnd.to_string(), "invalid window handle");
        assert_eq!(WmError::NoWindow.to_string(), "no window available");
        assert_eq!(WmError::NothingToUndo.to_string(), "nothing to undo");
        assert_eq!(
            WmError::InvalidDesktop.to_string(),
            "invalid virtual desktop"
        );
        assert_eq!(
            WmError::InvalidDesktopName.to_string(),
            "invalid virtual desktop name"
        );
        assert_eq!(WmError::Unsupported.to_string(), "Windows only");
    }
}
