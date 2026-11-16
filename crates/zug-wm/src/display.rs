//! Per-display minimize (WIN-15) + Focus Next/Previous App
//! window (WIN-16).
//!
//! Both operate on injected/fake window lists (the
//! [`crate::switcher`] pattern): pure planning here, gated
//! `ShowWindow(SW_MINIMIZE)` / `SetForegroundWindow` writes
//! through [`crate::win32`] in the `apply_*`/`minimize_*`
//! functions. Minimized windows are restored before being
//! foreground-focused, exactly like switcher Focus.

use crate::errors::WmError;
use crate::types::{ApplyOutcome, DesktopWindow};
use crate::win32;

/// Visible, non-minimized real windows on one monitor (WIN-15
/// target set: the windows "Minimize on This Display" clears).
/// Order is preserved from the input (EnumWindows/MRU order).
pub fn windows_on_display(windows: &[DesktopWindow], monitor_index: usize) -> Vec<DesktopWindow> {
    windows
        .iter()
        .filter(|window| {
            window.is_real_window() && window.monitor_index == monitor_index && !window.is_minimized
        })
        .cloned()
        .collect()
}

/// Pure plan for Minimize on This Display: the HWNDs to minimize.
pub fn plan_minimize_on_display(windows: &[DesktopWindow], monitor_index: usize) -> Vec<isize> {
    windows_on_display(windows, monitor_index)
        .iter()
        .map(|window| window.hwnd)
        .collect()
}

/// Minimizes every visible non-minimized real window on the
/// monitor (WIN-15), one `ShowWindow(SW_MINIMIZE)` each.
/// An empty display yields an empty outcome list (the command
/// is a no-op, not an error).
pub fn minimize_on_display(
    windows: &[DesktopWindow],
    monitor_index: usize,
) -> Result<Vec<ApplyOutcome>, WmError> {
    let mut outcomes = Vec::new();
    for window in windows_on_display(windows, monitor_index) {
        outcomes.push(win32::show_window_gated(
            window.hwnd,
            crate::types::SW_MINIMIZE,
            "SW_MINIMIZE",
        )?);
    }
    Ok(outcomes)
}

/// Windows of the foreground app (WIN-16 cycle set): real
/// windows whose app matches `current`'s app (case-insensitive,
/// falling back to `pid` when the app name is empty). Minimized
/// windows stay in the set so they can be restored into focus.
pub fn same_app_windows(windows: &[DesktopWindow], current: &DesktopWindow) -> Vec<DesktopWindow> {
    windows
        .iter()
        .filter(|window| {
            window.is_real_window()
                && (if current.app.is_empty() {
                    current.pid != 0 && window.pid == current.pid
                } else {
                    window.app.eq_ignore_ascii_case(&current.app)
                })
        })
        .cloned()
        .collect()
}

/// The next (or previous, when `forward` is false) window of the
/// same app after `current_hwnd`, wrapping around. Returns
/// `None` when there is no same-app set at all; when the current
/// window is not in the set it cycles to the first (forward) or
/// last (backward) window of the set.
pub fn next_focus_window(
    windows: &[DesktopWindow],
    current_hwnd: isize,
    forward: bool,
) -> Option<DesktopWindow> {
    if windows.is_empty() {
        return None;
    }
    let current = windows.iter().find(|w| w.hwnd == current_hwnd)?;
    let set = same_app_windows(windows, current);
    if set.is_empty() {
        return None;
    }
    let index = set.iter().position(|w| w.hwnd == current_hwnd)?;
    let len = set.len() as i64;
    let step = if forward { 1 } else { -1 };
    let target = (index as i64 + step).rem_euclid(len) as usize;
    Some(set[target].clone())
}

/// Focuses the next/previous same-app window (WIN-16),
/// restoring it first when minimized, through
/// `SetForegroundWindow` (dry-run gated).
pub fn apply_focus_cycle(
    windows: &[DesktopWindow],
    current_hwnd: isize,
    forward: bool,
) -> Result<ApplyOutcome, WmError> {
    if current_hwnd == 0 {
        return Err(WmError::InvalidHwnd);
    }
    let target = next_focus_window(windows, current_hwnd, forward).ok_or(WmError::NoWindow)?;
    if target.is_minimized {
        win32::restore_window_gated(target.hwnd)?;
    }
    win32::set_foreground_gated(target.hwnd)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(hwnd: isize, app: &str, monitor: usize) -> DesktopWindow {
        let mut window = DesktopWindow::fixture(
            hwnd,
            format!("{app} doc"),
            app,
            crate::types::WindowRect::new(0, 0, 800, 600),
        );
        window.monitor_index = monitor;
        window
    }

    #[test]
    fn on_display_keeps_only_visible_non_minimized_real_windows() {
        let [a, b, c, d, e, f] = [
            window(1, "Arc", 0),
            window(2, "Arc", 0),
            window(3, "Arc", 0),
            window(4, "Arc", 1),
            window(5, "Arc", 0),
            window(6, "Arc", 0),
        ];
        let mut minimized = b.clone();
        minimized.is_minimized = true;
        let mut hidden = d.clone();
        hidden.visible = false;
        let mut tool = e.clone();
        tool.is_toolwindow = true;
        let mut cloaked = f.clone();
        cloaked.cloaked = true;
        let windows = vec![a, minimized, c.clone(), hidden, tool, cloaked];
        let on_primary = windows_on_display(&windows, 0);
        let hwnds: Vec<_> = on_primary.iter().map(|w| w.hwnd).collect();
        assert_eq!(hwnds, vec![1, 3], "minimized/tool/cloaked excluded");
        assert_eq!(plan_minimize_on_display(&windows, 0), vec![1, 3]);
        assert!(windows_on_display(&windows, 1).is_empty());
        let _ = c;
    }

    #[test]
    fn minimizing_logs_sw_minimize_once_per_window() {
        let _guard = crate::env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let windows = vec![
            window(1, "Arc", 0),
            window(2, "Code", 0),
            window(3, "Arc", 1),
        ];
        let outcomes = minimize_on_display(&windows, 0).unwrap();
        assert_eq!(outcomes.len(), 2);
        assert!(outcomes.iter().all(|o| o.dry_run));
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|e| e.api == "ShowWindow"));
        assert!(entries.iter().all(|e| e.detail.contains("SW_MINIMIZE")));
        // The other monitor is untouched; empty display is a no-op.
        assert!(minimize_on_display(&windows, 5).unwrap().is_empty());
        // A null handle is filtered as a non-real window (no-op).
        assert!(minimize_on_display(&[window(0, "Arc", 0)], 0)
            .unwrap()
            .is_empty());
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior);
    }

    #[test]
    fn focus_cycles_same_app_windows_with_wrap_around() {
        let windows = vec![
            window(1, "Arc", 0),
            window(2, "Arc", 0),
            window(3, "Code", 0),
            window(4, "Arc", 0),
        ];
        // Same-app set is Arc 1,2,4 (Code excluded).
        assert_eq!(next_focus_window(&windows, 1, true).unwrap().hwnd, 2);
        assert_eq!(next_focus_window(&windows, 2, true).unwrap().hwnd, 4);
        assert_eq!(
            next_focus_window(&windows, 4, true).unwrap().hwnd,
            1,
            "wraps"
        );
        assert_eq!(
            next_focus_window(&windows, 1, false).unwrap().hwnd,
            4,
            "previous wraps"
        );
        assert_eq!(next_focus_window(&windows, 4, false).unwrap().hwnd, 2);
        // A lone window cycles to itself.
        assert_eq!(next_focus_window(&windows, 3, true).unwrap().hwnd, 3);
        // Unknown current / empty inputs refuse honestly.
        assert_eq!(next_focus_window(&windows, 99, true), None);
        assert_eq!(next_focus_window(&[], 1, true), None);
    }

    #[test]
    fn focus_restore_then_foregrounds_and_logs() {
        let _guard = crate::env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let mut next = window(2, "Arc", 0);
        next.is_minimized = true;
        let windows = vec![window(1, "Arc", 0), next];
        let outcome = apply_focus_cycle(&windows, 1, true).unwrap();
        assert!(outcome.dry_run);
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert_eq!(entries[0].api, "ShowWindow");
        assert!(entries[0].detail.contains("SW_RESTORE"));
        assert_eq!(entries[1].api, "SetForegroundWindow");
        assert!(entries[1].detail.contains("0x2"));
        // No same-app peer (and bad handle) refuse before any call.
        assert_eq!(
            apply_focus_cycle(&[window(1, "Arc", 0)], 99, true),
            Err(WmError::NoWindow)
        );
        assert_eq!(
            apply_focus_cycle(&windows, 0, true),
            Err(WmError::InvalidHwnd)
        );
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior);
    }
}
