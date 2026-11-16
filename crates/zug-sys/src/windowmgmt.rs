//! SYS-22 Hide / Quit All Apps (except frontmost).
//!
//! `EnumWindows` walks every top-level window; visible windows are
//! acted on except the frontmost one (`GetForegroundWindow`), windows
//! owned by this process (Zug itself), and shell frame windows
//! (`Shell_TrayWnd`, `Shell_SecondaryTrayWnd`, `Progman` — the taskbar
//! and desktop, which are not "apps"). Hide minimizes (`ShowWindow`
//! with `SW_MINIMIZE`); Quit closes (`PostMessageW` with `WM_CLOSE`,
//! which lets each app run its own close logic instead of being
//! killed). Quit All Apps is destructive and rides the catalog's
//! Enter-to-confirm guard.
//!
//! [`crate::exec`] gates every call through
//! [`zug_platform::skip_if_dry_run`] first, so lab/tests only ever see
//! the recorded [`crate::catalog::plan_effects`] rows.

/// Window classes that are never treated as "apps".
pub const EXCLUDED_CLASSES: &[&str] = &[
    // Primary + per-monitor taskbars.
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    // Desktop (Progman) and the Start/Search frame.
    "Progman",
    "Windows.UI.Core.CoreWindow",
];

/// `true` when `class_name` belongs to a shell frame window.
pub fn is_excluded_class(class_name: &str) -> bool {
    EXCLUDED_CLASSES.contains(&class_name)
}

/// `true` when a window is an app window: visible, not the frontmost
/// window, not owned by this process, and not a shell frame.
pub fn is_app_window(
    visible: bool,
    frontmost_hwnd: usize,
    hwnd: usize,
    owner_pid: u32,
    current_pid: u32,
    class_name: &str,
) -> bool {
    visible && hwnd != frontmost_hwnd && owner_pid != current_pid && !is_excluded_class(class_name)
}

/// One enumerated window the commands act on (pure view).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowSnapshot {
    /// Raw HWND value (`HWND.0`).
    pub hwnd: usize,
    /// Whether the window is visible.
    pub visible: bool,
    /// Whether this is the frontmost window (the exclusion anchor).
    pub frontmost: bool,
    /// Owning process id.
    pub pid: u32,
    /// Window class name.
    pub class_name: &'static str,
}

/// Selects the windows Hide/Quit act on from a snapshot list.
pub fn targets(snapshots: &[WindowSnapshot], current_pid: u32) -> Vec<usize> {
    let frontmost = snapshots
        .iter()
        .find(|snapshot| snapshot.frontmost)
        .map(|snapshot| snapshot.hwnd)
        .unwrap_or(0);
    snapshots
        .iter()
        .filter(|snapshot| {
            is_app_window(
                snapshot.visible,
                frontmost,
                snapshot.hwnd,
                snapshot.pid,
                current_pid,
                snapshot.class_name,
            )
        })
        .map(|snapshot| snapshot.hwnd)
        .collect()
}

/// Count of `targets` (test helper).
pub fn target_count(snapshots: &[WindowSnapshot], current_pid: u32) -> usize {
    targets(snapshots, current_pid).len()
}

// ---------------------------------------------------------------------------
// Native (Windows, gated by the caller in `exec`).
// ---------------------------------------------------------------------------

#[cfg(windows)]
use windows::Win32::Foundation::HWND;

/// Enumerates live window snapshots (class names are compared against
/// [`EXCLUDED_CLASSES`] on the fly).
#[cfg(windows)]
fn snapshots() -> Vec<WindowSnapshot> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible,
    };
    struct Collector {
        frontmost: usize,
        snapshots: Vec<WindowSnapshot>,
    }
    extern "system" fn collect(hwnd: windows::Win32::Foundation::HWND, _lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` carries the `Collector` allocation created by
        // the caller, which outlives the EnumWindows call; `hwnd` is a
        // valid window handle for the duration of the call.
        unsafe {
            let collector = &mut *(_lparam.0 as *mut Collector);
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32));
            collector.snapshots.push(WindowSnapshot {
                hwnd: hwnd.0 as usize,
                visible: IsWindowVisible(hwnd).as_bool(),
                frontmost: hwnd.0 as usize == collector.frontmost,
                pid,
                class_name: static_class(hwnd),
            });
            true.into()
        }
    }
    // Class-name storage: excluded classes are interned; unknown
    // classes map to a static non-excluded sentinel. `static_class`
    // re-reads the class name through `GetClassNameW` and returns the
    // canonical static string for the excluded set.
    fn static_class(hwnd: windows::Win32::Foundation::HWND) -> &'static str {
        use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
        let mut buffer = [0u16; 64];
        let class_len = unsafe { GetClassNameW(hwnd, &mut buffer) };
        let name = if class_len > 0 {
            String::from_utf16_lossy(&buffer[..class_len as usize]).to_owned()
        } else {
            String::new()
        };
        for &excluded in EXCLUDED_CLASSES {
            if name == excluded {
                return excluded;
            }
        }
        ""
    }
    let frontmost = unsafe { GetForegroundWindow() }.0 as usize;
    let mut collector = Collector {
        frontmost,
        snapshots: Vec::new(),
    };
    // SAFETY: `collect` is a valid EnumWindows callback and
    // `collector` outlives the call.
    unsafe {
        let _ = EnumWindows(
            Some(collect),
            LPARAM(&mut collector as *mut Collector as isize),
        );
    }
    collector.snapshots
}

/// Hides all apps (minimize every app window except the frontmost).
#[cfg(windows)]
pub fn hide_all_apps_native() -> std::io::Result<usize> {
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_MINIMIZE};
    let current = unsafe { windows::Win32::System::Threading::GetCurrentProcessId() };
    let handles = targets(&snapshots(), current);
    for raw in handles {
        let hwnd = HWND(raw as *mut _);
        // SAFETY: `raw` came from EnumWindows in the snapshot taken
        // moments ago; ShowWindow on a live window only changes its
        // visibility.
        unsafe {
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
        }
    }
    Ok(target_count(&snapshots(), current))
}

/// Quits all apps (posts `WM_CLOSE` to every app window except the
/// frontmost; apps run their own close logic).
#[cfg(windows)]
pub fn quit_all_apps_native() -> std::io::Result<usize> {
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    let current = unsafe { windows::Win32::System::Threading::GetCurrentProcessId() };
    let handles = targets(&snapshots(), current);
    let count = handles.len();
    for raw in handles {
        let hwnd = HWND(raw as *mut _);
        // SAFETY: `raw` came from EnumWindows moments ago; WM_CLOSE is
        // the standard close request (the target may decline it).
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, Default::default(), Default::default());
        }
    }
    Ok(count)
}

#[cfg(not(windows))]
pub fn hide_all_apps_native() -> std::io::Result<usize> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

#[cfg(not(windows))]
pub fn quit_all_apps_native() -> std::io::Result<usize> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(
        hwnd: usize,
        visible: bool,
        frontmost: bool,
        pid: u32,
        class_name: &'static str,
    ) -> WindowSnapshot {
        WindowSnapshot {
            hwnd,
            visible,
            frontmost,
            pid,
            class_name,
        }
    }

    #[test]
    fn frontmost_survives_hide_and_quit() {
        let all = vec![
            snapshot(1, true, true, 100, "Notepad"),
            snapshot(2, true, false, 200, "Chrome"),
            snapshot(3, true, false, 300, "Code"),
        ];
        assert_eq!(targets(&all, 999), vec![2, 3]);
        assert_eq!(target_count(&all, 999), 2);
    }

    #[test]
    fn excludes_self_shell_and_hidden_windows() {
        let all = vec![
            snapshot(1, true, true, 999, "ApplicationFrameHistory"), // frontmost own? still excluded
            snapshot(2, true, false, 999, "ZugWindow"),              // own process
            snapshot(3, true, false, 200, "Shell_TrayWnd"),          // taskbar
            snapshot(4, true, false, 200, "Progman"),                // desktop
            snapshot(5, false, false, 200, "HiddenWindow"),          // not visible
            snapshot(6, true, false, 200, "Notepad"),                // the only target
        ];
        // frontmost is snapshot 1; own pid 999 excludes snapshot 2.
        assert_eq!(targets(&all, 999), vec![6]);
    }

    #[test]
    fn unknown_classes_are_targets() {
        assert!(!is_excluded_class("Notepad"));
        assert!(!is_excluded_class(""));
        assert!(is_excluded_class("Shell_TrayWnd"));
        assert!(is_excluded_class("Shell_SecondaryTrayWnd"));
        assert!(is_excluded_class("Progman"));
    }

    #[test]
    fn no_frontmost_means_everything_is_a_target() {
        let all = vec![snapshot(7, true, false, 200, "Notepad")];
        assert_eq!(targets(&all, 999), vec![7]);
    }
}
