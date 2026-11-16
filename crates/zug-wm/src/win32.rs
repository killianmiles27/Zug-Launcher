//! Live Win32 side: enumeration and gated execution (WIN-01…07, WIN-17).
//!
//! Pure reading helpers ([`enumerate_windows`], [`frame_inset_for`])
//! only run on Windows. Every *writing* helper ([`move_window_gated`],
//! [`show_window_gated`], [`set_foreground_gated`],
//! [`destroy_window_gated`]) is dry-run aware: when
//! `zug_platform::dry_run_enabled()` it records the intended call via
//! `skip_if_dry_run` and returns without touching Win32; otherwise it
//! performs the call and records it via `zug_platform::applied()`.
//! That is the AGENTS.md §2.4 contract every WIN executor honours.
//!
//! [`fixture_windows`] and [`fixture_monitors`] feed the planner and
//! switcher over injected fixtures (the test/lab pattern).

use crate::errors::{check_uipi, WmError};
use crate::types::{
    ApplyOutcome, DesktopWindow, FrameInset, MonitorWorkArea, Placement, WindowRect,
};

/// Fixture monitors matching the `zug-lab` fake windows: primary
/// `0,0 1920×1040`, secondary `1920,0 1440×900` (the `fake_windows`
/// monitor-1 bounds live at `1920,0` with size `1440×900`).
pub fn fixture_monitors() -> Vec<MonitorWorkArea> {
    vec![
        MonitorWorkArea::new(0, 0, 1920, 1040),
        MonitorWorkArea::with_full_rect(
            MonitorWorkArea::with_dpi(1920, 0, 1440, 900, 96),
            WindowRect::new(1920, 0, 1440, 900),
        ),
    ]
}

/// Injected windows from the `zug-lab` fake list, as [`DesktopWindow`]s.
pub fn fixture_windows() -> Vec<DesktopWindow> {
    zug_lab::fake_windows()
        .into_iter()
        .map(|window| {
            let mut desktop = DesktopWindow::fixture(
                window.hwnd as isize,
                window.title,
                window.app,
                WindowRect::new(
                    window.bounds.0,
                    window.bounds.1,
                    window.bounds.2 as i32,
                    window.bounds.3 as i32,
                ),
            );
            desktop.monitor_index = window.monitor as usize;
            desktop
        })
        .collect()
}

/// Live enumeration of top-level windows (`EnumWindows`, WIN-17).
/// Always returns an empty vec off Windows. Read-only, so no dry-run
/// gate: enumeration never mutates anything.
pub fn enumerate_windows() -> Vec<DesktopWindow> {
    #[cfg(windows)]
    {
        enumerate_windows_live()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Visible-frame rect from `DWMWA_EXTENDED_FRAME_BOUNDS`, if available.
#[cfg(windows)]
fn extended_frame_rect(hwnd: isize) -> Option<WindowRect> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    if hwnd == 0 {
        return None;
    }
    let mut rect = RECT::default();
    // SAFETY: `hwnd` is a live top-level handle; `rect` is valid out-storage.
    let result = unsafe {
        DwmGetWindowAttribute(
            HWND(hwnd as *mut _),
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut core::ffi::c_void,
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if result.is_err() {
        return None;
    }
    Some(WindowRect::new(
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
    ))
}

/// Invisible-border inset for `hwnd` (WIN spec: cancel invisible
/// borders). Falls back to zero when DWM cannot report the frame.
pub fn frame_inset_for(hwnd: isize) -> FrameInset {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{HWND, RECT};
        use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
        if hwnd == 0 {
            return FrameInset::zero();
        }
        let mut outer = RECT::default();
        // SAFETY: `hwnd` is a live top-level handle; `outer` is valid out-storage.
        if unsafe { GetWindowRect(HWND(hwnd as *mut _), &mut outer) }.is_err() {
            return FrameInset::zero();
        }
        let outer = WindowRect::new(
            outer.left,
            outer.top,
            outer.right - outer.left,
            outer.bottom - outer.top,
        );
        match extended_frame_rect(hwnd) {
            Some(frame) => crate::types::frame_inset(outer, frame),
            None => FrameInset::zero(),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        FrameInset::zero()
    }
}

#[cfg(windows)]
fn enumerate_windows_live() -> Vec<DesktopWindow> {
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
        IsIconic, IsWindowVisible, IsZoomed, GWL_EXSTYLE, GW_OWNER,
    };

    struct Collect(Vec<isize>);
    extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        // SAFETY: `lparam` points at the `Collect` owned by the caller for
        // the duration of the `EnumWindows` call.
        let collector = unsafe { &mut *(lparam.0 as *mut Collect) };
        if !hwnd.0.is_null() {
            collector.0.push(hwnd.0 as isize);
        }
        true.into()
    }
    let mut collector = Collect(Vec::new());
    // SAFETY: callback and `lparam` outlive the enumeration call.
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::EnumWindows(
            Some(collect),
            LPARAM(&mut collector as *mut Collect as isize),
        );
    }

    let mut out = Vec::new();
    for hwnd in &collector.0 {
        let hwnd = *hwnd;
        let handle = HWND(hwnd as *mut _);
        // SAFETY: `handle` is a live top-level handle from EnumWindows.
        let visible = unsafe { IsWindowVisible(handle).as_bool() };
        // SAFETY: buffer outlives the call; length bounds the title slice.
        let mut buffer = [0u16; 512];
        let title_len = unsafe { GetWindowTextW(handle, &mut buffer) };
        // SAFETY: `ex_style` is valid out-storage for one handle.
        let ex_style = unsafe { GetWindowLongPtrW(handle, GWL_EXSTYLE) as i64 };
        // SAFETY: `rect` is valid out-storage.
        let mut rect_raw = RECT::default();
        let rect_result = unsafe { GetWindowRect(handle, &mut rect_raw) };
        // SAFETY: `owner` / `pid` are valid out-storage.
        let owner = unsafe { GetWindow(handle, GW_OWNER) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(handle, Some(&mut pid as *mut u32)) };
        let mut cloaked = false;
        {
            let mut cloaked_value = 0u32;
            // SAFETY: `cloaked_value` is valid out-storage for DWMWA_CLOAKED.
            if unsafe {
                DwmGetWindowAttribute(
                    handle,
                    DWMWA_CLOAKED,
                    &mut cloaked_value as *mut u32 as *mut core::ffi::c_void,
                    std::mem::size_of::<u32>() as u32,
                )
            }
            .is_ok()
            {
                cloaked = cloaked_value != 0;
            }
        }
        let rect = if rect_result.is_ok() {
            Some(WindowRect::new(
                rect_raw.left,
                rect_raw.top,
                rect_raw.right - rect_raw.left,
                rect_raw.bottom - rect_raw.top,
            ))
        } else {
            None
        };
        let Some(rect) = rect else {
            continue;
        };
        if title_len > 0 {
            out.push(DesktopWindow {
                hwnd,
                title: String::from_utf16_lossy(&buffer[..title_len as usize]),
                app: String::new(),
                pid,
                rect,
                visible,
                cloaked,
                is_toolwindow: ex_style & crate::types::WS_EX_TOOLWINDOW
                    == crate::types::WS_EX_TOOLWINDOW,
                has_owner: !owner.unwrap_or(HWND::default()).0.is_null(),
                is_minimized: unsafe { IsIconic(handle).as_bool() },
                is_maximized: unsafe { IsZoomed(handle).as_bool() },
                monitor_index: 0,
                mru_rank: 0,
            });
        }
    }
    out
}

/// Checks the UIPI guard for an elevated target from a plain launcher
/// (spec: "UIPI blocks moving elevated windows unless we're elevated").
pub fn check_uipi_elevation(window_elevated: bool, self_elevated: bool) -> Result<(), WmError> {
    check_uipi(window_elevated, self_elevated)
}

/// Moves `hwnd` to a border-compensated `placement`.
///
/// Dry-run: records `SetWindowPos` and returns. Live: performs the
/// `SetWindowPos` (`SWP_NOZORDER | SWP_NOACTIVATE`) and records it
/// through `applied()`.
pub fn move_window_gated(hwnd: isize, placement: Placement) -> Result<ApplyOutcome, WmError> {
    if hwnd == 0 {
        return Err(WmError::InvalidHwnd);
    }
    let detail = format!(
        "hwnd=0x{hwnd:X} insert_after=NULL x={} y={} cx={} cy={} flags=SWP_NOZORDER|SWP_NOACTIVATE",
        placement.x, placement.y, placement.width, placement.height
    );
    if zug_platform::skip_if_dry_run("SetWindowPos", detail.clone()) {
        return Ok(ApplyOutcome::dry_run("SetWindowPos", detail));
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER};
        // SAFETY: `hwnd` is caller-validated; placement values are final.
        let result = unsafe {
            SetWindowPos(
                HWND(hwnd as *mut _),
                None,
                placement.x,
                placement.y,
                placement.width,
                placement.height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
        if let Err(err) = result {
            return Err(WmError::Win32(err.to_string()));
        }
        zug_platform::applied().record("SetWindowPos", detail.clone());
        Ok(ApplyOutcome::applied("SetWindowPos", detail))
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(WmError::Unsupported)
    }
}

/// Shows `hwnd` with a `ShowWindow` command (`SW_RESTORE`, `SW_MINIMIZE`,
/// …), dry-run aware like [`move_window_gated`].
pub fn show_window_gated(
    hwnd: isize,
    command: i32,
    command_name: &str,
) -> Result<ApplyOutcome, WmError> {
    if hwnd == 0 {
        return Err(WmError::InvalidHwnd);
    }
    let detail = format!("hwnd=0x{hwnd:X} cmd={command} ({command_name})");
    if zug_platform::skip_if_dry_run("ShowWindow", detail.clone()) {
        return Ok(ApplyOutcome::dry_run("ShowWindow", detail));
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::ShowWindow;
        // SAFETY: `hwnd` is caller-validated.
        let _ = unsafe {
            ShowWindow(
                HWND(hwnd as *mut _),
                windows::Win32::UI::WindowsAndMessaging::SHOW_WINDOW_CMD(command),
            )
        };
        zug_platform::applied().record("ShowWindow", detail.clone());
        Ok(ApplyOutcome::applied("ShowWindow", detail))
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(WmError::Unsupported)
    }
}

/// Restores a maximized window first (`SW_RESTORE`), dry-run aware.
/// Records `ShowWindow` with `cmd=SW_RESTORE`.
pub fn restore_window_gated(hwnd: isize) -> Result<ApplyOutcome, WmError> {
    show_window_gated(hwnd, crate::types::SW_RESTORE, "SW_RESTORE")
}

/// Brings `hwnd` to the foreground (`SetForegroundWindow`), dry-run aware.
pub fn set_foreground_gated(hwnd: isize) -> Result<ApplyOutcome, WmError> {
    if hwnd == 0 {
        return Err(WmError::InvalidHwnd);
    }
    let detail = format!("hwnd=0x{hwnd:X}");
    if zug_platform::skip_if_dry_run("SetForegroundWindow", detail.clone()) {
        return Ok(ApplyOutcome::dry_run("SetForegroundWindow", detail));
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
        // SAFETY: `hwnd` is caller-validated.
        let _ = unsafe { SetForegroundWindow(HWND(hwnd as *mut _)) };
        zug_platform::applied().record("SetForegroundWindow", detail.clone());
        Ok(ApplyOutcome::applied("SetForegroundWindow", detail))
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(WmError::Unsupported)
    }
}

/// Destroys `hwnd` (`DestroyWindow`, switcher Close action), dry-run aware.
pub fn destroy_window_gated(hwnd: isize) -> Result<ApplyOutcome, WmError> {
    if hwnd == 0 {
        return Err(WmError::InvalidHwnd);
    }
    let detail = format!("hwnd=0x{hwnd:X}");
    if zug_platform::skip_if_dry_run("DestroyWindow", detail.clone()) {
        return Ok(ApplyOutcome::dry_run("DestroyWindow", detail));
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
        // SAFETY: `hwnd` is caller-validated.
        let _ = unsafe { DestroyWindow(HWND(hwnd as *mut _)) };
        zug_platform::applied().record("DestroyWindow", detail.clone());
        Ok(ApplyOutcome::applied("DestroyWindow", detail))
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(WmError::Unsupported)
    }
}

/// Sets the always-on-top state (`SetWindowPos` with
/// `HWND_TOPMOST` / `HWND_NOTOPMOST`, WIN-19), dry-run aware.
///
/// Records `SetWindowPos` with `insert_after=HWND_TOPMOST` (or
/// `HWND_NOTOPMOST`) and `flags=SWP_NOMOVE|SWP_NOSIZE|SWP_NOACTIVATE`
/// so the move never changes the position or takes focus. Like
/// [`move_window_gated`], the dry-run branch returns before
/// touching Win32.
pub fn set_topmost_gated(hwnd: isize, enabled: bool) -> Result<ApplyOutcome, WmError> {
    if hwnd == 0 {
        return Err(WmError::InvalidHwnd);
    }
    let tag = if enabled {
        "HWND_TOPMOST"
    } else {
        "HWND_NOTOPMOST"
    };
    let detail =
        format!("hwnd=0x{hwnd:X} insert_after={tag} flags=SWP_NOMOVE|SWP_NOSIZE|SWP_NOACTIVATE");
    if zug_platform::skip_if_dry_run("SetWindowPos", detail.clone()) {
        return Ok(ApplyOutcome::dry_run("SetWindowPos", detail));
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        };
        // SAFETY: `hwnd` is caller-validated; coordinates/sizes are
        // unused because SWP_NOMOVE | SWP_NOSIZE are set. `insert_after`
        // is the well-known topmost sentinel, not an arbitrary handle.
        let _ = unsafe {
            SetWindowPos(
                HWND(hwnd as *mut _),
                Some(if enabled {
                    HWND_TOPMOST
                } else {
                    HWND_NOTOPMOST
                }),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
        zug_platform::applied().record("SetWindowPos", detail.clone());
        Ok(ApplyOutcome::applied("SetWindowPos", detail))
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(WmError::Unsupported)
    }
}

/// Sets the window opacity via `SetLayeredWindowAttributes`
/// (`alpha = opacity`, `LWA_ALPHA`, WIN-19), dry-run aware.
///
/// `opacity` is the Win32 alpha (`255` opaque, lower more
/// transparent). The window must carry `WS_EX_LAYERED`; the live
/// branch adds that style bit first when missing (the dry-run
/// branch records only the `SetLayeredWindowAttributes` line,
/// which is what lab assertions check). Once applied the window
/// stays layered at the last alpha; `255` is fully visible.
pub fn set_opacity_gated(hwnd: isize, opacity: u8) -> Result<ApplyOutcome, WmError> {
    if hwnd == 0 {
        return Err(WmError::InvalidHwnd);
    }
    let detail = format!(
        "hwnd=0x{hwnd:X} opacity={opacity} alpha={opacity} flags=LWA_ALPHA structure=WS_EX_LAYERED"
    );
    if zug_platform::skip_if_dry_run("SetLayeredWindowAttributes", detail.clone()) {
        return Ok(ApplyOutcome::dry_run("SetLayeredWindowAttributes", detail));
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{COLORREF, HWND};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetLayeredWindowAttributes, SetWindowLongPtrW, GWL_EXSTYLE,
            LWA_ALPHA,
        };
        let handle = HWND(hwnd as *mut _);
        // SAFETY: `handle` is caller-validated; `ex_style` is plain
        // out-storage for one handle read.
        let ex_style = unsafe { GetWindowLongPtrW(handle, GWL_EXSTYLE) as i64 };
        let layered = crate::types::WS_EX_LAYERED;
        if ex_style & layered != layered {
            // SAFETY: setting the extended-style bit on a validated
            // handle; the value is read-modify-write from this call.
            unsafe { SetWindowLongPtrW(handle, GWL_EXSTYLE, (ex_style | layered) as isize) };
        }
        // SAFETY: `COLORREF(0)` is unused with LWA_ALPHA; `balpha` is
        // the validated opacity byte.
        let _ = unsafe { SetLayeredWindowAttributes(handle, COLORREF(0), opacity, LWA_ALPHA) };
        zug_platform::applied().record("SetLayeredWindowAttributes", detail.clone());
        Ok(ApplyOutcome::applied("SetLayeredWindowAttributes", detail))
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(WmError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_monitors_match_fake_window_bounds() {
        let monitors = fixture_monitors();
        assert_eq!(monitors.len(), 2);
        assert_eq!(monitors[0].rect(), WindowRect::new(0, 0, 1920, 1040));
        assert_eq!(monitors[1].rect(), WindowRect::new(1920, 0, 1440, 900));
        assert_eq!(monitors[1].full_rect, WindowRect::new(1920, 0, 1440, 900));
    }

    #[test]
    fn fixture_windows_carry_all_fixture_handles_on_two_monitors() {
        let windows = fixture_windows();
        assert_eq!(windows.len(), 8);
        let primary: Vec<_> = windows.iter().filter(|w| w.monitor_index == 0).collect();
        let secondary: Vec<_> = windows.iter().filter(|w| w.monitor_index == 1).collect();
        assert_eq!(primary.len(), 4);
        assert_eq!(secondary.len(), 4);
        assert!(windows.iter().all(|w| w.is_real_window()));
        assert_eq!(windows[0].title, "hdr-ui - Google Search");
        assert_eq!(windows[0].hwnd, 0x1001_A001);
    }

    #[test]
    fn every_fixture_window_sits_inside_its_monitor() {
        let monitors = fixture_monitors();
        for window in fixture_windows() {
            assert!(
                monitors[window.monitor_index].contains_origin(window.rect.left, window.rect.top),
                "{:?}",
                window.title
            );
        }
    }

    #[test]
    fn topmost_and_opacity_writes_are_dry_run_gated() {
        let _guard = crate::env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let hwnd: isize = 0x1001_A001;
        assert!(set_topmost_gated(hwnd, true).unwrap().dry_run);
        assert!(set_topmost_gated(hwnd, false).unwrap().dry_run);
        assert!(set_opacity_gated(hwnd, 204).unwrap().dry_run);
        assert!(set_opacity_gated(hwnd, 255).unwrap().dry_run);
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].api, "SetWindowPos");
        assert!(
            entries[0].detail.contains("HWND_TOPMOST"),
            "{:?}",
            entries[0].detail
        );
        assert!(
            entries[0].detail.contains("SWP_NOMOVE|SWP_NOSIZE"),
            "{:?}",
            entries[0].detail
        );
        assert_eq!(entries[1].api, "SetWindowPos");
        assert!(
            entries[1].detail.contains("HWND_NOTOPMOST"),
            "{:?}",
            entries[1].detail
        );
        assert_eq!(entries[2].api, "SetLayeredWindowAttributes");
        assert!(
            entries[2].detail.contains("opacity=204"),
            "{:?}",
            entries[2].detail
        );
        assert!(
            entries[2].detail.contains("LWA_ALPHA"),
            "{:?}",
            entries[2].detail
        );
        assert!(
            entries[3].detail.contains("opacity=255"),
            "{:?}",
            entries[3].detail
        );
        assert_eq!(
            set_topmost_gated(0, true),
            Err(crate::errors::WmError::InvalidHwnd)
        );
        assert_eq!(
            set_opacity_gated(0, 204),
            Err(crate::errors::WmError::InvalidHwnd)
        );
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior);
    }
}
