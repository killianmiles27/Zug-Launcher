//! Live Win32 side: enumeration and gated execution (WIN-01…07, WIN-17).
//!
//! Pure reading helpers ([`enumerate_windows`], [`frame_inset_for`])
//! only run on Windows. Every *writing* helper ([`move_window_gated`],
//! [`show_window_gated`], [`set_foreground_gated`],
//! [`close_window_gated`], [`destroy_window_gated`]) is dry-run aware:
//! when `zug_platform::dry_run_enabled()` it records the intended call
//! via `skip_if_dry_run` and returns without touching Win32; otherwise
//! it performs the call and records it via `zug_platform::applied()`.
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

/// Index of `target` in the enumerated `monitors` list.
///
/// Matches the `HMONITOR` handle first (the identity Win32 guarantees)
/// and falls back to rect equality for handle-less fake monitors, so a
/// window never silently claims to be on the primary display. `0` when
/// nothing matches, which is the documented "primary" default.
pub fn monitor_index_for(
    monitors: &[zug_platform::monitor::MonitorInfo],
    target: &zug_platform::monitor::MonitorInfo,
) -> usize {
    if monitors.is_empty() {
        return 0;
    }
    if target.handle != 0 {
        if let Some(index) = monitors
            .iter()
            .position(|monitor| monitor.handle == target.handle)
        {
            return index;
        }
    }
    monitors
        .iter()
        .position(|monitor| {
            monitor.monitor_rect == target.monitor_rect || monitor.work_area == target.work_area
        })
        .unwrap_or(0)
}

/// Monitor index for one live window: `MonitorFromWindow` mapped onto the
/// enumerated monitor list, so per-display commands can target a
/// secondary monitor.
#[cfg(windows)]
fn monitor_index_of_window(hwnd: isize, monitors: &[zug_platform::monitor::MonitorInfo]) -> usize {
    zug_platform::monitor::monitor_from_window(hwnd)
        .map(|info| monitor_index_for(monitors, &info))
        .unwrap_or(0)
}

/// Image file stem of a process (`Code` for `Code.exe`), cached per pid
/// for the duration of one enumeration pass (an app usually owns several
/// windows, and `OpenProcess` is not free).
#[cfg(windows)]
fn app_name_for_pid(pid: u32, cache: &mut std::collections::HashMap<u32, String>) -> String {
    if pid == 0 {
        return String::new();
    }
    cache
        .entry(pid)
        .or_insert_with(|| process_image_stem(pid))
        .clone()
}

/// Image file stem for `pid`; empty when the process cannot be queried
/// (protected/UIPI-elevated processes stay app-less rather than lying).
#[cfg(windows)]
fn process_image_stem(pid: u32) -> String {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: Win32 validates the pid; only a handle is returned on success.
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return String::new();
    };
    let mut wide = [0u16; 512];
    let mut len = wide.len() as u32;
    // SAFETY: `wide`/`len` are valid out-storage for the call.
    let queried = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_FORMAT(0),
            windows::core::PWSTR(wide.as_mut_ptr()),
            &mut len,
        )
    };
    // SAFETY: `process` came from OpenProcess and is closed exactly once.
    unsafe {
        let _ = CloseHandle(process);
    }
    if queried.is_err() || len == 0 {
        return String::new();
    }
    let path = String::from_utf16_lossy(&wide[..len as usize]);
    let exe = path.rsplit('\\').next().unwrap_or(&path);
    // `Arc.exe` -> `Arc`, `explorer.EXE` -> `explorer`; no other changes.
    match exe.rsplit_once('.') {
        Some((stem, ext)) if ext.eq_ignore_ascii_case("exe") && !stem.is_empty() => stem.to_owned(),
        _ => exe.to_owned(),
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
    // Enumerated once per pass: each window resolves its own monitor
    // through `MonitorFromWindow`, and its owning process supplies the app
    // name, so live windows are no longer all "primary, app unknown".
    let monitors = zug_platform::monitor::all_monitors();
    let mut app_names: std::collections::HashMap<u32, String> = std::collections::HashMap::new();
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
                app: app_name_for_pid(pid, &mut app_names),
                pid,
                rect,
                visible,
                cloaked,
                is_toolwindow: ex_style & crate::types::WS_EX_TOOLWINDOW
                    == crate::types::WS_EX_TOOLWINDOW,
                has_owner: !owner.unwrap_or(HWND::default()).0.is_null(),
                is_minimized: unsafe { IsIconic(handle).as_bool() },
                is_maximized: unsafe { IsZoomed(handle).as_bool() },
                monitor_index: monitor_index_of_window(hwnd, &monitors),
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

/// Destroys `hwnd` (`DestroyWindow`, layout "close other windows"),
/// dry-run aware.
///
/// `DestroyWindow` only works on windows created by the calling thread,
/// so it is **not** the right call for another app's window; use
/// [`close_window_gated`] for that.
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

/// Asks `hwnd` to close with `PostMessageW(WM_CLOSE)`, dry-run aware.
///
/// This is the close that works for **other processes'** windows: a real
/// app runs its own save/confirm handling for `WM_CLOSE`, whereas
/// `DestroyWindow` only destroys windows owned by the calling thread and
/// silently fails for every real application window. `PostMessageW`
/// returns as soon as the message is queued, so a hung target can never
/// wedge the caller.
pub fn close_window_gated(hwnd: isize) -> Result<ApplyOutcome, WmError> {
    if hwnd == 0 {
        return Err(WmError::InvalidHwnd);
    }
    let detail = format!("hwnd=0x{hwnd:X} msg=WM_CLOSE flags=POST");
    if zug_platform::skip_if_dry_run("PostMessageW", detail.clone()) {
        return Ok(ApplyOutcome::dry_run("PostMessageW", detail));
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
        // SAFETY: `hwnd` is caller-validated; WM_CLOSE takes no payload.
        unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0)) }
            .map_err(|err| WmError::Win32(format!("PostMessageW(WM_CLOSE) failed: {err}")))?;
        zug_platform::applied().record("PostMessageW", detail.clone());
        Ok(ApplyOutcome::applied("PostMessageW", detail))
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

// ---------------------------------------------------------------------------
// Virtual desktops (WIN-18): gated COM writers.
//
// Every helper is dry-run aware: when `zug_platform::dry_run_enabled()`
// it records the intended COM call via `skip_if_dry_run` and returns
// without touching Win32/COM; otherwise it performs the call and
// records it via `applied()`. That is the AGENTS.md §2.4 contract.
//
// Public moves use `IVirtualDesktopManager` from
// `windows::Win32::UI::Shell` (`MoveWindowToDesktop`,
// `GetWindowDesktopId`, `IsWindowOnCurrentVirtualDesktop`); switch /
// create / rename use the build-adaptive raw-COM
// `IVirtualDesktopManagerInternal` and pin uses
// `IVirtualDesktopPinnedApps`. We do not depend on `winvd` (it
// targets only build 26100.2605); the internal manager probes the
// known per-build IIDs below in order and reports the GUIDs it
// tried when none match.
// ---------------------------------------------------------------------------

/// RAII COM apartment guard: balances `CoUninitialize` iff
/// `CoInitializeEx` returned `S_OK` or `S_FALSE`, never on
/// `RPC_E_CHANGED_MODE` (COM already initialized in another
/// apartment model on this thread, so uninitializing it would
/// tear down the caller's COM state).
#[cfg(windows)]
struct ComGuard {
    should_uninit: bool,
}

#[cfg(windows)]
impl ComGuard {
    fn init() -> std::io::Result<Self> {
        use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
        // SAFETY: `CoInitializeEx` initializes COM on the calling thread;
        // `S_OK`/`S_FALSE` increment the init count (balanced in `Drop`),
        // `RPC_E_CHANGED_MODE` means COM is already initialized with
        // another apartment model on this thread (so we must NOT
        // uninitialize it).
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(std::io::Error::other(windows::core::Error::from(hr)))
        }
    }
}

#[cfg(windows)]
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: balanced with the `S_OK`/`S_FALSE` `CoInitializeEx` in
            // `ComGuard::init` on the same thread.
            unsafe {
                windows::Win32::System::Com::CoUninitialize();
            }
        }
    }
}

/// Documented coclass for the public `IVirtualDesktopManager`
/// `{AA509086-5CA9-4C25-8F95-589D3C07B48A}`.
#[cfg(windows)]
const CLSID_VIRTUAL_DESKTOP_MANAGER: windows::core::GUID =
    windows::core::GUID::from_u128(0xaa509086_5ca9_4c25_8f95_589d3c07b48a);

/// `CLSID_ImmersiveShell`
/// `{C2F03A33-21F5-47FA-B4BB-156362A2F239}` — the shell
/// `IServiceProvider` that `QueryService` resolves the undocumented
/// internal / pinned / view-collection services below.
#[cfg(windows)]
const CLSID_IMMERSIVE_SHELL: windows::core::GUID =
    windows::core::GUID::from_u128(0xc2f03a33_21f5_47fa_b4bb_156362a2f239);

/// Service GUID for `IVirtualDesktopManagerInternal`
/// `{C5E0CDCA-7B6E-41B2-9FC4-D93975CC467B}` (a *service* GUID, not
/// an IID; used as the `QueryService` service argument).
#[cfg(windows)]
const SERVICE_VIRTUAL_DESKTOP_INTERNAL: windows::core::GUID =
    windows::core::GUID::from_u128(0xc5e0cdca_7b6e_41b2_9fc4_d93975cc467b);

/// Service GUID for `IVirtualDesktopPinnedApps`
/// `{B5A399E7-1C87-46B8-88E9-FC5747B171BD}` (a *service* GUID).
#[cfg(windows)]
const SERVICE_VIRTUAL_DESKTOP_PINNED: windows::core::GUID =
    windows::core::GUID::from_u128(0xb5a399e7_1c87_46b8_88e9_fc5747b171bd);

/// `IID_IVirtualDesktopPinnedApps`
/// `{4CE81583-1E4C-4632-A621-07A53543148F}`.
#[cfg(windows)]
const IID_VIRTUAL_DESKTOP_PINNED: windows::core::GUID =
    windows::core::GUID::from_u128(0x4ce81583_1e4c_4632_a621_07a53543148f);

/// `IID_IApplicationViewCollection`
/// `{1841C6D7-CF61-46F8-B238-E750650FE0BB}`.
#[cfg(windows)]
const IID_VIEW_COLLECTION: windows::core::GUID =
    windows::core::GUID::from_u128(0x1841c6d7_cf61_46f8_b238_e750650fe0bb);

/// Older `IID_IApplicationViewCollection`
/// `{2C08ADF0-...}` seen on pre-21H2 shells; probed as a fallback.
#[cfg(windows)]
const IID_VIEW_COLLECTION_OLD: windows::core::GUID =
    windows::core::GUID::from_u128(0x2c08adf0_7a99_43a1_8e33_9a17fa02f05b);

/// `IID_IVirtualDesktopManagerInternal2`
/// `{0F3A72B0-4566-487E-9A33-4ED302F6D6CE}` — Windows 10 only;
/// `SetName` lives on this interface (slot 14), not on Internal.
#[cfg(windows)]
const IID_INTERNAL2_WIN10: windows::core::GUID =
    windows::core::GUID::from_u128(0x0f3a72b0_4566_487e_9a33_4ed302f6d6ce);

/// `IID_IVirtualDesktop` for Windows 11 23H2/24H2 (`{3F07F4BE-B107-441A-AF0F-39D82529072C}`).
#[cfg(windows)]
const IID_IVIRTUAL_DESKTOP_WIN11_23H2: windows::core::GUID =
    windows::core::GUID::from_u128(0x3f07f4be_b107_441a_af0f_39d82529072c);

/// `IID_IVirtualDesktop` for Windows 11 21H2/22H2 (`{536D3495-B208-4CC9-AE26-FD81192FD5F6}`).
#[cfg(windows)]
const IID_IVIRTUAL_DESKTOP_WIN11_21H2: windows::core::GUID =
    windows::core::GUID::from_u128(0x536d3495_b208_4cc9_ae26_fd81192fd5f6);

/// `IID_IVirtualDesktop` for Windows 10 (`{FF72FFDD-BE7E-43FC-9C03-AD81681E88E4}`).
#[cfg(windows)]
const IID_IVIRTUAL_DESKTOP_WIN10: windows::core::GUID =
    windows::core::GUID::from_u128(0xff72ffdd_be7e_43fc_9c03_ad81681e88e4);

/// Which internal-manager vtable applies. The matched IID decides
/// the layout; dispatch is per-IID, matching
/// VirtualDesktopAccessor / MScholtes VirtualDesktop11.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InternalKind {
    Win10,
    Win11_22000,
    Win11_22631,
    Win11_26100,
}

#[cfg(windows)]
impl InternalKind {
    /// Ordered candidate `IID_IVirtualDesktop` identifiers for this build.
    fn desktop_iids(self) -> [windows::core::GUID; 3] {
        match self {
            Self::Win11_26100 | Self::Win11_22631 => [
                IID_IVIRTUAL_DESKTOP_WIN11_23H2,
                IID_IVIRTUAL_DESKTOP_WIN11_21H2,
                IID_IVIRTUAL_DESKTOP_WIN10,
            ],
            Self::Win11_22000 => [
                IID_IVIRTUAL_DESKTOP_WIN11_21H2,
                IID_IVIRTUAL_DESKTOP_WIN11_23H2,
                IID_IVIRTUAL_DESKTOP_WIN10,
            ],
            Self::Win10 => [
                IID_IVIRTUAL_DESKTOP_WIN10,
                IID_IVIRTUAL_DESKTOP_WIN11_21H2,
                IID_IVIRTUAL_DESKTOP_WIN11_23H2,
            ],
        }
    }
}

/// Known `IVirtualDesktopManagerInternal` (IID, kind) pairs,
/// probed newest first. The undocumented interface changes IIDs
/// *and* vtable layouts across builds.
#[cfg(windows)]
const INTERNAL_IIDS: [(windows::core::GUID, InternalKind); 4] = [
    // Windows 11 24H2 (build 26100+).
    (
        windows::core::GUID::from_u128(0x53f5ca0b_158f_4124_900c_057158060b27),
        InternalKind::Win11_26100,
    ),
    // Windows 11 23H2 (build 22631).
    (
        windows::core::GUID::from_u128(0xa3175f2d_239c_4bd2_8aa0_eeba8b0b138e),
        InternalKind::Win11_22631,
    ),
    // Windows 11 21H2 (build 22000).
    (
        windows::core::GUID::from_u128(0xb2f925b9_5a0f_4d2e_9f4d_2b1507593c10),
        InternalKind::Win11_22000,
    ),
    // Windows 10 (build 14393..20348).
    (
        windows::core::GUID::from_u128(0xf31574d6_b682_4cdc_bd56_1827860abec6),
        InternalKind::Win10,
    ),
];

// `IServiceProvider` vtable: slot 3 `QueryService`.
#[cfg(windows)]
#[repr(C)]
struct ServiceProviderVtbl {
    base: windows::core::IUnknown_Vtbl,
    query_service: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *const windows::core::GUID,
        *const windows::core::GUID,
        *mut *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
}

// `IObjectArray` vtable: slot 3 `GetCount`, slot 4 `GetAt`.
#[cfg(windows)]
#[repr(C)]
struct ObjectArrayVtbl {
    base: windows::core::IUnknown_Vtbl,
    get_count: unsafe extern "system" fn(*mut std::ffi::c_void, *mut u32) -> windows::core::HRESULT,
    get_at: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        u32,
        *const windows::core::GUID,
        *mut *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
}

// Windows 10 `IVirtualDesktopManagerInternal` (F315...):
//   3 GetCount, 4 MoveView, 5 CanView, 6 GetCurrent,
//   7 GetDesktops, 8 GetAdjacent, 9 Switch, 10 Create, 11 Remove.
// (No SetName on this IID; see Internal2Vtbl.)
#[cfg(windows)]
#[repr(C)]
struct InternalVtblWin10 {
    base: windows::core::IUnknown_Vtbl,
    get_count: unsafe extern "system" fn(*mut std::ffi::c_void, *mut u32) -> windows::core::HRESULT,
    _pad4: usize,
    _pad5: usize,
    _pad6: usize,
    get_desktops: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
    _pad8: usize,
    switch_desktop: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
    create_desktop: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
    remove_desktop: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
}

// Windows 10 `IVirtualDesktopManagerInternal2` (0F3A...):
// same prefix as Internal, then 12 Find, 13 Unknown1, 14 SetName.
#[cfg(windows)]
#[repr(C)]
struct Internal2Vtbl {
    base: windows::core::IUnknown_Vtbl,
    _get_count: usize,
    _pad4: usize,
    _pad5: usize,
    _pad6: usize,
    _get_desktops: usize,
    _pad8: usize,
    _switch: usize,
    _create: usize,
    _remove: usize,
    _pad12: usize,
    _pad13: usize,
    set_name: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
}

// Windows 11 21H2 `IVirtualDesktopManagerInternal` (B2F9...):
// the 21H2 family takes a current-monitor HWND on
// GetCount/GetDesktops/Switch/Create; slots:
//   3 GetCount, 4/5/6 pads, 7 GetDesktops, 8 pad,
//   9 Switch, 10 Create, 11 pad(MoveDesktop), 12 Remove,
//   13 pad(Find), 14 pad(GetSwitch...), 15 SetName.
#[cfg(windows)]
#[repr(C)]
struct InternalVtbl22000 {
    base: windows::core::IUnknown_Vtbl,
    get_count: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        windows::Win32::Foundation::HWND,
        *mut u32,
    ) -> windows::core::HRESULT,
    _pad4: usize,
    _pad5: usize,
    _pad6: usize,
    get_desktops: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        windows::Win32::Foundation::HWND,
        *mut *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
    _pad8: usize,
    switch_desktop: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        windows::Win32::Foundation::HWND,
        *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
    create_desktop: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        windows::Win32::Foundation::HWND,
        *mut *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
    _pad11: usize,
    remove_desktop: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
    _pad13: usize,
    _pad14: usize,
    set_name: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
}

// Windows 11 23H2 `IVirtualDesktopManagerInternal` (A317...):
// same slots as 21H2 without the monitor HWND.
#[cfg(windows)]
#[repr(C)]
struct InternalVtbl22631 {
    base: windows::core::IUnknown_Vtbl,
    get_count: unsafe extern "system" fn(*mut std::ffi::c_void, *mut u32) -> windows::core::HRESULT,
    _pad4: usize,
    _pad5: usize,
    _pad6: usize,
    get_desktops: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
    _pad8: usize,
    switch_desktop: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
    create_desktop: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
    _pad11: usize,
    remove_desktop: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
    _pad13: usize,
    _pad14: usize,
    set_name: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
}

// Windows 11 24H2 `IVirtualDesktopManagerInternal` (53F5...):
// adds slot 10 `SwitchDesktopAndMoveForegroundView`, so Create is
// 11, Remove is 13, SetName is 16 (matches winvd /
// VirtualDesktop11 24H2).
#[cfg(windows)]
#[repr(C)]
struct InternalVtbl26100 {
    base: windows::core::IUnknown_Vtbl,
    get_count: unsafe extern "system" fn(*mut std::ffi::c_void, *mut u32) -> windows::core::HRESULT,
    _pad4: usize,
    _pad5: usize,
    _pad6: usize,
    get_desktops: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
    _pad8: usize,
    switch_desktop: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
    _pad10: usize,
    create_desktop: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
    _pad12: usize,
    remove_desktop: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
    _pad14: usize,
    _pad15: usize,
    set_name: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
}

// `IVirtualDesktop` vtable: 3 IsViewVisible, 4 GetID.
#[cfg(windows)]
#[repr(C)]
struct DesktopVtbl {
    base: windows::core::IUnknown_Vtbl,
    _is_view_visible: usize,
    get_id: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut windows::core::GUID,
    ) -> windows::core::HRESULT,
}

// `IVirtualDesktopPinnedApps` vtable: slots 3..5 are the
// AppId APIs (IsAppIdPinned/PinAppID/UnpinAppID); slots 6..8 are
// the window APIs (IsViewPinned/PinView/UnpinView taking
// `IApplicationView*`).
#[cfg(windows)]
#[repr(C)]
struct PinnedVtbl {
    base: windows::core::IUnknown_Vtbl,
    _app_is: usize,
    _app_pin: usize,
    _app_unpin: usize,
    _is_view_pinned: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
        *mut i32,
    ) -> windows::core::HRESULT,
    pin_view: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
    unpin_view: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
}

// `IApplicationViewCollection` vtable: slot 6
// `GetViewForHwnd(HWND, IApplicationView**)`.
#[cfg(windows)]
#[repr(C)]
struct ViewCollectionVtbl {
    base: windows::core::IUnknown_Vtbl,
    _pad3: usize,
    _pad4: usize,
    _pad5: usize,
    get_view_for_hwnd: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        windows::Win32::Foundation::HWND,
        *mut *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
}

#[cfg(windows)]
const _: () = {
    assert!(std::mem::offset_of!(DesktopVtbl, get_id) == 4 * std::mem::size_of::<usize>());
    assert!(
        std::mem::offset_of!(InternalVtblWin10, get_desktops) == 7 * std::mem::size_of::<usize>()
    );
    assert!(
        std::mem::offset_of!(InternalVtblWin10, switch_desktop) == 9 * std::mem::size_of::<usize>()
    );
    assert!(
        std::mem::offset_of!(InternalVtblWin10, create_desktop)
            == 10 * std::mem::size_of::<usize>()
    );
    assert!(
        std::mem::offset_of!(InternalVtblWin10, remove_desktop)
            == 11 * std::mem::size_of::<usize>()
    );
    assert!(std::mem::offset_of!(Internal2Vtbl, set_name) == 14 * std::mem::size_of::<usize>());
    assert!(
        std::mem::offset_of!(InternalVtbl22000, get_desktops) == 7 * std::mem::size_of::<usize>()
    );
    assert!(
        std::mem::offset_of!(InternalVtbl22000, create_desktop)
            == 10 * std::mem::size_of::<usize>()
    );
    assert!(
        std::mem::offset_of!(InternalVtbl22000, remove_desktop)
            == 12 * std::mem::size_of::<usize>()
    );
    assert!(std::mem::offset_of!(InternalVtbl22000, set_name) == 15 * std::mem::size_of::<usize>());
    assert!(std::mem::offset_of!(InternalVtbl22631, set_name) == 15 * std::mem::size_of::<usize>());
    assert!(
        std::mem::offset_of!(InternalVtbl26100, create_desktop)
            == 11 * std::mem::size_of::<usize>()
    );
    assert!(
        std::mem::offset_of!(InternalVtbl26100, remove_desktop)
            == 13 * std::mem::size_of::<usize>()
    );
    assert!(std::mem::offset_of!(InternalVtbl26100, set_name) == 16 * std::mem::size_of::<usize>());
    assert!(std::mem::offset_of!(PinnedVtbl, pin_view) == 7 * std::mem::size_of::<usize>());
    assert!(std::mem::offset_of!(PinnedVtbl, unpin_view) == 8 * std::mem::size_of::<usize>());
    assert!(
        std::mem::offset_of!(ViewCollectionVtbl, get_view_for_hwnd)
            == 6 * std::mem::size_of::<usize>()
    );
};

/// Owns a probed `IVirtualDesktopManagerInternal` plus the vtable
/// layout that matches its IID.
#[cfg(windows)]
struct InternalManager {
    iface: windows::core::IUnknown,
    kind: InternalKind,
}

#[cfg(windows)]
impl InternalManager {
    fn raw(&self) -> *mut std::ffi::c_void {
        use windows::core::Interface;
        self.iface.as_raw()
    }

    /// Current desktop count.
    fn get_count(&self) -> Result<u32, WmError> {
        use windows::Win32::Foundation::HWND;
        let raw = self.raw();
        let mut count = 0u32;
        let hr = match self.kind {
            InternalKind::Win10 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtblWin10) };
                // SAFETY: `raw` is a live Win10 internal manager.
                unsafe { ((*vtbl).get_count)(raw, &mut count) }
            }
            InternalKind::Win11_22000 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl22000) };
                // SAFETY: `raw` is a live 21H2 internal manager; null
                // monitor selects the current monitor.
                unsafe { ((*vtbl).get_count)(raw, HWND::default(), &mut count) }
            }
            InternalKind::Win11_22631 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl22631) };
                // SAFETY: `raw` is a live 23H2 internal manager.
                unsafe { ((*vtbl).get_count)(raw, &mut count) }
            }
            InternalKind::Win11_26100 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl26100) };
                // SAFETY: `raw` is a live 24H2 internal manager.
                unsafe { ((*vtbl).get_count)(raw, &mut count) }
            }
        };
        if hr.is_err() {
            return Err(WmError::Win32(format!(
                "IVirtualDesktopManagerInternal::GetCount failed: {hr:?}"
            )));
        }
        Ok(count)
    }

    /// Enumerates desktops via `GetDesktops` (`IObjectArray`).
    fn desktops_array(&self) -> Result<windows::core::IUnknown, WmError> {
        use windows::Win32::Foundation::HWND;
        let raw = self.raw();
        let mut array_raw: *mut std::ffi::c_void = std::ptr::null_mut();
        let hr = match self.kind {
            InternalKind::Win10 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtblWin10) };
                unsafe { ((*vtbl).get_desktops)(raw, &mut array_raw) }
            }
            InternalKind::Win11_22000 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl22000) };
                unsafe { ((*vtbl).get_desktops)(raw, HWND::default(), &mut array_raw) }
            }
            InternalKind::Win11_22631 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl22631) };
                unsafe { ((*vtbl).get_desktops)(raw, &mut array_raw) }
            }
            InternalKind::Win11_26100 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl26100) };
                unsafe { ((*vtbl).get_desktops)(raw, &mut array_raw) }
            }
        };
        if hr.is_err() || array_raw.is_null() {
            return Err(WmError::Win32(format!(
                "IVirtualDesktopManagerInternal::GetDesktops failed: {hr:?}"
            )));
        }
        // SAFETY: `array_raw` owns the AddRef from GetDesktops.
        use windows::core::Interface;
        Ok(unsafe { windows::core::IUnknown::from_raw(array_raw) })
    }

    /// Desktop at zero-based `slot`, via `IObjectArray::GetAt` requesting
    /// the build-specific `IVirtualDesktop` IID (no `IUnknown` cast).
    fn desktop_at(&self, slot: u32) -> Result<windows::core::IUnknown, WmError> {
        let array = self.desktops_array()?;
        let array_raw: *mut std::ffi::c_void = {
            use windows::core::Interface;
            array.as_raw()
        };
        // SAFETY: `array` is a live `IObjectArray` owned here.
        let vtbl = unsafe { *(array_raw as *const *const ObjectArrayVtbl) };
        let mut last_hr = windows::core::HRESULT(0);
        for iid in self.kind.desktop_iids() {
            let mut desktop_raw: *mut std::ffi::c_void = std::ptr::null_mut();
            // SAFETY: `array` stays alive across the call; `desktop_raw`
            // receives an AddRef'd pointer for the concrete `IVirtualDesktop` IID.
            let hr = unsafe { ((*vtbl).get_at)(array_raw, slot, &iid, &mut desktop_raw) };
            if hr.is_ok() && !desktop_raw.is_null() {
                use windows::core::Interface;
                return Ok(unsafe { windows::core::IUnknown::from_raw(desktop_raw) });
            }
            last_hr = hr;
        }
        Err(WmError::Win32(format!(
            "IObjectArray::GetAt({slot}) failed for all IVirtualDesktop IIDs: {last_hr:?}"
        )))
    }

    /// Desktop GUID for 1-based `index`.
    fn desktop_guid(&self, index: u8) -> Result<windows::core::GUID, WmError> {
        use windows::core::Interface;
        let desktop = self.desktop_at(u32::from(index - 1))?;
        let raw = desktop.as_raw();
        // SAFETY: `desktop` is a live `IVirtualDesktop`; slot 4 is
        // `GetID(GUID*)` on every build.
        let vtbl = unsafe { *(raw as *const *const DesktopVtbl) };
        let mut guid = windows::core::GUID::default();
        // SAFETY: `desktop` stays alive across the call; `guid` is
        // valid out-storage.
        let hr = unsafe { ((*vtbl).get_id)(raw, &mut guid) };
        if hr.is_err() {
            return Err(WmError::Win32(format!(
                "IVirtualDesktop::GetID failed: {hr:?}"
            )));
        }
        Ok(guid)
    }

    /// Switches to the desktop at 1-based `index`.
    fn switch_to(&self, index: u8) -> Result<(), WmError> {
        use windows::core::Interface;
        use windows::Win32::Foundation::HWND;
        let desktop = self.desktop_at(u32::from(index - 1))?;
        let desktop_raw = desktop.as_raw();
        let raw = self.raw();
        let hr = match self.kind {
            InternalKind::Win10 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtblWin10) };
                unsafe { ((*vtbl).switch_desktop)(raw, desktop_raw) }
            }
            InternalKind::Win11_22000 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl22000) };
                unsafe { ((*vtbl).switch_desktop)(raw, HWND::default(), desktop_raw) }
            }
            InternalKind::Win11_22631 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl22631) };
                unsafe { ((*vtbl).switch_desktop)(raw, desktop_raw) }
            }
            InternalKind::Win11_26100 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl26100) };
                unsafe { ((*vtbl).switch_desktop)(raw, desktop_raw) }
            }
        };
        if hr.is_err() {
            return Err(WmError::Win32(format!(
                "IVirtualDesktopManagerInternal::SwitchDesktop({index}) failed: {hr:?}"
            )));
        }
        Ok(())
    }

    /// Creates one desktop (caller checks the count first).
    fn create_one(&self) -> Result<(), WmError> {
        use windows::Win32::Foundation::HWND;
        let raw = self.raw();
        let mut desktop_raw: *mut std::ffi::c_void = std::ptr::null_mut();
        let hr = match self.kind {
            InternalKind::Win10 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtblWin10) };
                unsafe { ((*vtbl).create_desktop)(raw, &mut desktop_raw) }
            }
            InternalKind::Win11_22000 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl22000) };
                unsafe { ((*vtbl).create_desktop)(raw, HWND::default(), &mut desktop_raw) }
            }
            InternalKind::Win11_22631 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl22631) };
                unsafe { ((*vtbl).create_desktop)(raw, &mut desktop_raw) }
            }
            InternalKind::Win11_26100 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl26100) };
                unsafe { ((*vtbl).create_desktop)(raw, &mut desktop_raw) }
            }
        };
        if hr.is_err() || desktop_raw.is_null() {
            return Err(WmError::Win32(format!(
                "IVirtualDesktopManagerInternal::CreateDesktop failed: {hr:?}"
            )));
        }
        // SAFETY: `desktop_raw` owns the AddRef from CreateDesktop.
        use windows::core::Interface;
        drop(unsafe { windows::core::IUnknown::from_raw(desktop_raw) });
        Ok(())
    }

    /// Removes the desktop at 1-based `index`, switching to the
    /// fallback desktop first (never null HWNDs: `RemoveDesktop`
    /// takes `IVirtualDesktop` pointers).
    fn remove(&self, index: u8) -> Result<(), WmError> {
        let count = self.get_count()?;
        let fallback = fallback_desktop(count, index).ok_or_else(|| {
            WmError::Win32(
                "IVirtualDesktopManagerInternal::RemoveDesktop: no surviving desktop".to_owned(),
            )
        })?;
        let target = self.desktop_at(u32::from(index - 1))?;
        let survivor = self.desktop_at(u32::from(fallback - 1))?;
        use windows::core::Interface;
        let raw = self.raw();
        let target_raw = target.as_raw();
        let survivor_raw = survivor.as_raw();
        let hr = match self.kind {
            InternalKind::Win10 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtblWin10) };
                unsafe { ((*vtbl).remove_desktop)(raw, target_raw, survivor_raw) }
            }
            InternalKind::Win11_22000 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl22000) };
                unsafe { ((*vtbl).remove_desktop)(raw, target_raw, survivor_raw) }
            }
            InternalKind::Win11_22631 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl22631) };
                unsafe { ((*vtbl).remove_desktop)(raw, target_raw, survivor_raw) }
            }
            InternalKind::Win11_26100 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl26100) };
                unsafe { ((*vtbl).remove_desktop)(raw, target_raw, survivor_raw) }
            }
        };
        if hr.is_err() {
            return Err(WmError::Win32(format!(
                "IVirtualDesktopManagerInternal::RemoveDesktop({index}) failed: {hr:?}"
            )));
        }
        Ok(())
    }

    /// Renames the desktop at 1-based `index` (`SetName`, taking
    /// `HSTRING` by value on every build).
    fn rename(&self, index: u8, name: &str) -> Result<(), WmError> {
        use windows::core::Interface;
        if self.kind == InternalKind::Win10 {
            // `SetName` is not on Internal for Win10; it is slot 14
            // on `IVirtualDesktopManagerInternal2`.
            let internal2 = create_internal2_manager()?;
            let desktop = self.desktop_at(u32::from(index - 1))?;
            let desktop_raw = desktop.as_raw();
            let internal2_raw = {
                use windows::core::Interface as _;
                internal2.as_raw()
            };
            let hstring = windows::core::HSTRING::from(name);
            // SAFETY: HSTRING is created from `name`, which outlives
            // the call; `transmute_copy` passes the handle by value
            // exactly as the COM method declares it.
            let hstring_raw: *mut std::ffi::c_void = unsafe { std::mem::transmute_copy(&hstring) };
            let vtbl = unsafe { *(internal2_raw as *const *const Internal2Vtbl) };
            // SAFETY: `internal2` and `desktop` stay alive; the
            // HSTRING handle is valid for the call.
            let hr = unsafe { ((*vtbl).set_name)(internal2_raw, desktop_raw, hstring_raw) };
            drop(hstring);
            if hr.is_err() {
                return Err(WmError::Win32(format!(
                    "IVirtualDesktopManagerInternal2::SetName({index}) failed: {hr:?}"
                )));
            }
            return Ok(());
        }
        let desktop = self.desktop_at(u32::from(index - 1))?;
        let desktop_raw = desktop.as_raw();
        let raw = self.raw();
        let hstring = windows::core::HSTRING::from(name);
        // SAFETY: see Win10 branch above.
        let hstring_raw: *mut std::ffi::c_void = unsafe { std::mem::transmute_copy(&hstring) };
        let hr = match self.kind {
            InternalKind::Win10 => unreachable!("Win10 handled above"),
            InternalKind::Win11_22000 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl22000) };
                unsafe { ((*vtbl).set_name)(raw, desktop_raw, hstring_raw) }
            }
            InternalKind::Win11_22631 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl22631) };
                unsafe { ((*vtbl).set_name)(raw, desktop_raw, hstring_raw) }
            }
            InternalKind::Win11_26100 => {
                let vtbl = unsafe { *(raw as *const *const InternalVtbl26100) };
                unsafe { ((*vtbl).set_name)(raw, desktop_raw, hstring_raw) }
            }
        };
        drop(hstring);
        if hr.is_err() {
            return Err(WmError::Win32(format!(
                "IVirtualDesktopManagerInternal::SetName({index}) failed: {hr:?}"
            )));
        }
        Ok(())
    }
}

/// Chooses the fallback `IVirtualDesktop*` for `RemoveDesktop`:
/// the predecessor, or the successor when removing the first
/// desktop (mirrors the pure model's close fallback). Zero-based
/// `count` is the live desktop count; `index` is 1-based.
#[cfg(windows)]
pub(crate) fn fallback_desktop(total: u32, index: u8) -> Option<u8> {
    if total <= 1 {
        return None;
    }
    if index > 1 {
        Some(index - 1)
    } else {
        Some(2)
    }
}

/// Creates the shell `IServiceProvider` interface explicitly (requests
/// `IID_IServiceProvider` instead of casting an `IUnknown`). Caller holds a
/// [`ComGuard`].
#[cfg(windows)]
fn create_immersive_shell() -> Result<windows::Win32::System::Com::IServiceProvider, WmError> {
    use windows::core::IUnknown;
    use windows::Win32::System::Com::{CoCreateInstance, IServiceProvider, CLSCTX_LOCAL_SERVER};
    // SAFETY: documented coclass + `CLSCTX_LOCAL_SERVER` requesting `IServiceProvider`.
    let shell: IServiceProvider = unsafe {
        CoCreateInstance::<Option<&IUnknown>, IServiceProvider>(
            &CLSID_IMMERSIVE_SHELL,
            None,
            CLSCTX_LOCAL_SERVER,
        )
    }
    .map_err(|err| WmError::Win32(format!("{err}")))?;
    Ok(shell)
}

/// `QueryService` raw call: `provider.QueryService(service,
/// riid)` adds an interface ref to `*mut c_void`.
#[cfg(windows)]
fn query_service_raw(
    provider: &windows::Win32::System::Com::IServiceProvider,
    service: &windows::core::GUID,
    riid: &windows::core::GUID,
) -> Result<windows::core::IUnknown, WmError> {
    use windows::core::Interface;
    let raw = provider.as_raw();
    // SAFETY: `provider` is a verified `IServiceProvider` interface pointer.
    let vtbl = unsafe { *(raw as *const *const ServiceProviderVtbl) };
    let mut out: *mut std::ffi::c_void = std::ptr::null_mut();
    // SAFETY: `provider` stays alive; `out` is valid out-storage.
    let hr = unsafe { ((*vtbl).query_service)(raw, service, riid, &mut out) };
    if hr.is_err() || out.is_null() {
        return Err(WmError::Win32(format!(
            "QueryService({service:?}, {riid:?}) failed: {hr:?}"
        )));
    }
    // SAFETY: `out` owns the AddRef from `QueryService`.
    Ok(unsafe { windows::core::IUnknown::from_raw(out) })
}

/// Creates the public `IVirtualDesktopManager` (caller holds a
/// [`ComGuard`]).
#[cfg(windows)]
fn create_public_manager() -> Result<windows::Win32::UI::Shell::IVirtualDesktopManager, WmError> {
    use windows::core::IUnknown;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    // SAFETY: the documented coclass + CLSCTX_ALL; the generic form
    // queries for IID_IVirtualDesktopManager.
    let manager = unsafe {
        CoCreateInstance::<Option<&IUnknown>, windows::Win32::UI::Shell::IVirtualDesktopManager>(
            &CLSID_VIRTUAL_DESKTOP_MANAGER,
            None,
            CLSCTX_ALL,
        )
    }
    .map_err(|err| WmError::Win32(format!("IVirtualDesktopManager: {err}")))?;
    Ok(manager)
}

/// Creates the undocumented internal manager, probing each known
/// IID via `IServiceProvider::QueryService` (caller holds a
/// [`ComGuard`]). Falls back to direct `CoCreateInstance` on the
/// service CLSID if the shell provider itself is unreachable.
#[cfg(windows)]
fn create_internal_manager() -> Result<InternalManager, WmError> {
    if let Ok(shell) = create_immersive_shell() {
        let mut last = String::new();
        for (iid, kind) in INTERNAL_IIDS {
            match query_service_raw(&shell, &SERVICE_VIRTUAL_DESKTOP_INTERNAL, &iid) {
                Ok(iface) => return Ok(InternalManager { iface, kind }),
                Err(err) => last = err.to_string(),
            }
        }
        let tried: Vec<String> = INTERNAL_IIDS
            .iter()
            .map(|(iid, _)| format!("{iid:?}"))
            .collect();
        return Err(WmError::Win32(format!(
            "IVirtualDesktopManagerInternal: no matching IID (tried {}; last {last})",
            tried.join(", ")
        )));
    }
    // Fallback: direct creation (older shells).
    use windows::core::{IUnknown, Interface};
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    // SAFETY: the shell service CLSID; the returned `IUnknown`
    // owns the reference.
    let unknown: IUnknown = unsafe {
        CoCreateInstance::<Option<&IUnknown>, IUnknown>(
            &SERVICE_VIRTUAL_DESKTOP_INTERNAL,
            None,
            CLSCTX_ALL,
        )
    }
    .map_err(|err| WmError::Win32(format!("{err}")))?;
    for (iid, kind) in INTERNAL_IIDS {
        let mut raw: *mut std::ffi::c_void = std::ptr::null_mut();
        // SAFETY: `unknown` is live; `raw` receives the AddRef'd
        // internal-manager pointer for `iid`.
        let hr = unsafe { unknown.query(&iid, &mut raw) };
        if hr.is_ok() && !raw.is_null() {
            // SAFETY: QI succeeded; `from_raw` takes ownership.
            return Ok(InternalManager {
                iface: unsafe { IUnknown::from_raw(raw) },
                kind,
            });
        }
    }
    Err(WmError::Win32(
        "IVirtualDesktopManagerInternal: no matching IID".to_owned(),
    ))
}

/// Creates the Win10-only `IVirtualDesktopManagerInternal2`
/// (caller holds a [`ComGuard`]).
#[cfg(windows)]
fn create_internal2_manager() -> Result<windows::core::IUnknown, WmError> {
    if let Ok(shell) = create_immersive_shell() {
        return query_service_raw(
            &shell,
            &SERVICE_VIRTUAL_DESKTOP_INTERNAL,
            &IID_INTERNAL2_WIN10,
        );
    }
    // Fallback: direct creation.
    use windows::core::{IUnknown, Interface};
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    // SAFETY: the shell service CLSID; the returned `IUnknown`
    // owns the reference.
    let unknown: IUnknown = unsafe {
        CoCreateInstance::<Option<&IUnknown>, IUnknown>(
            &SERVICE_VIRTUAL_DESKTOP_INTERNAL,
            None,
            CLSCTX_ALL,
        )
    }
    .map_err(|err| WmError::Win32(format!("{err}")))?;
    let mut raw: *mut std::ffi::c_void = std::ptr::null_mut();
    // SAFETY: `unknown` is live; `raw` receives the AddRef'd
    // internal2-manager pointer.
    let hr = unsafe { unknown.query(&IID_INTERNAL2_WIN10, &mut raw) };
    if hr.is_ok() && !raw.is_null() {
        // SAFETY: QI succeeded; `from_raw` takes ownership.
        return Ok(unsafe { IUnknown::from_raw(raw) });
    }
    Err(WmError::Win32(format!(
        "IVirtualDesktopManagerInternal2: QI failed: {hr:?}"
    )))
}

/// Creates the pinned-apps service (caller holds a [`ComGuard`]).
#[cfg(windows)]
fn create_pinned_manager() -> Result<windows::core::IUnknown, WmError> {
    if let Ok(shell) = create_immersive_shell() {
        return query_service_raw(
            &shell,
            &SERVICE_VIRTUAL_DESKTOP_PINNED,
            &IID_VIRTUAL_DESKTOP_PINNED,
        );
    }
    // Fallback: direct creation.
    use windows::core::{IUnknown, Interface};
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    // SAFETY: the shell service CLSID; the returned `IUnknown`
    // owns the reference.
    let unknown: IUnknown = unsafe {
        CoCreateInstance::<Option<&IUnknown>, IUnknown>(
            &SERVICE_VIRTUAL_DESKTOP_PINNED,
            None,
            CLSCTX_ALL,
        )
    }
    .map_err(|err| WmError::Win32(format!("{err}")))?;
    let mut raw: *mut std::ffi::c_void = std::ptr::null_mut();
    // SAFETY: `unknown` is live; `raw` receives the AddRef'd
    // pinned-apps pointer.
    let hr = unsafe { unknown.query(&IID_VIRTUAL_DESKTOP_PINNED, &mut raw) };
    if hr.is_ok() && !raw.is_null() {
        // SAFETY: QI succeeded; `from_raw` takes ownership.
        return Ok(unsafe { IUnknown::from_raw(raw) });
    }
    Err(WmError::Win32(format!(
        "IVirtualDesktopPinnedApps: QI failed: {hr:?}"
    )))
}

/// Creates the view collection. Returns [`WmError::Unsupported`]
/// when neither known collection IID resolves (the window has no
/// pinnable view on this shell).
#[cfg(windows)]
fn create_view_collection() -> Result<windows::core::IUnknown, WmError> {
    if let Ok(shell) = create_immersive_shell() {
        if let Ok(view) = query_service_raw(&shell, &IID_VIEW_COLLECTION, &IID_VIEW_COLLECTION) {
            return Ok(view);
        }
        if let Ok(view) =
            query_service_raw(&shell, &IID_VIEW_COLLECTION_OLD, &IID_VIEW_COLLECTION_OLD)
        {
            return Ok(view);
        }
    }
    Err(WmError::Unsupported)
}

/// Resolves the `IApplicationView*` for `hwnd`. Returns
/// [`WmError::Unsupported`] when the window has no view.
#[cfg(windows)]
fn resolve_view(
    collection: &windows::core::IUnknown,
    hwnd: isize,
) -> Result<windows::core::IUnknown, WmError> {
    use windows::core::Interface;
    use windows::Win32::Foundation::HWND;
    let raw = collection.as_raw();
    // SAFETY: `collection` is a live view collection.
    let vtbl = unsafe { *(raw as *const *const ViewCollectionVtbl) };
    let mut view_raw: *mut std::ffi::c_void = std::ptr::null_mut();
    // SAFETY: `collection` stays alive; `view_raw` is valid
    // out-storage for the AddRef'd view.
    let hr = unsafe { ((*vtbl).get_view_for_hwnd)(raw, HWND(hwnd as *mut _), &mut view_raw) };
    if hr.is_err() || view_raw.is_null() {
        return Err(WmError::Unsupported);
    }
    // SAFETY: `view_raw` owns the AddRef from GetViewForHwnd.
    Ok(unsafe { windows::core::IUnknown::from_raw(view_raw) })
}

fn desktop_index(index: u8) -> Result<u8, WmError> {
    crate::desktops::validate_desktop_number(index)
}

/// Opens virtual desktop `index` (`1..=9`): ensures it exists
/// (creating intermediate desktops) and switches to it.
/// Dry-run aware (see module docs).
///
/// Records `IVirtualDesktopManagerInternal::CreateDesktop` with
/// `desktop=<index> action=open-ensure-switch`.
///
/// Collects a production [`crate::desktops::DesktopModel`] snapshot from the
/// active virtual-desktop managers and `windows`. Dry-run aware (returns a
/// deterministic 1-desktop fixture model hosting `windows` in lab/dry-run).
pub fn desktop_snapshot_gated(
    windows: &[DesktopWindow],
) -> Result<crate::desktops::DesktopModel, WmError> {
    let api = "IVirtualDesktopManagerInternal::GetDesktops";
    let detail = format!("snapshot windows={}", windows.len());
    if zug_platform::skip_if_dry_run(api, detail) {
        let mut model = crate::desktops::DesktopModel::new();
        for win in windows {
            let _ = model.move_window(win.hwnd, 1);
        }
        return Ok(model);
    }
    #[cfg(windows)]
    {
        let _com = ComGuard::init().map_err(|err| WmError::Win32(err.to_string()))?;
        let manager = create_internal_manager()?;
        let public = create_public_manager()?;
        let count = manager.get_count().unwrap_or(1).clamp(1, 9) as u8;
        let mut ids = Vec::with_capacity(count as usize);
        for idx in 1..=count {
            ids.push(manager.desktop_guid(idx).ok());
        }
        let mut model = crate::desktops::DesktopModel::with_desktops(usize::from(count));
        let mut detected_active = None;
        for win in windows {
            let hwnd = windows::Win32::Foundation::HWND(win.hwnd as *mut _);
            if let Ok(on_current) = unsafe { public.IsWindowOnCurrentVirtualDesktop(hwnd) } {
                if on_current.as_bool() {
                    if let Ok(win_guid) = unsafe { public.GetWindowDesktopId(hwnd) } {
                        if let Some(pos) = ids.iter().position(|g| g.as_ref() == Some(&win_guid)) {
                            detected_active = Some((pos + 1) as u8);
                        }
                    }
                }
            }
            if let Ok(win_guid) = unsafe { public.GetWindowDesktopId(hwnd) } {
                if let Some(pos) = ids.iter().position(|g| g.as_ref() == Some(&win_guid)) {
                    let _ = model.move_window(win.hwnd, (pos + 1) as u8);
                    continue;
                }
            }
            let _ = model.move_window(win.hwnd, 1);
        }
        if let Some(active) = detected_active {
            let _ = model.switch_desktop(active);
        }
        Ok(model)
    }
    #[cfg(not(windows))]
    {
        let mut model = crate::desktops::DesktopModel::new();
        for win in windows {
            let _ = model.move_window(win.hwnd, 1);
        }
        Ok(model)
    }
}

/// # Errors
///
/// Returns [`WmError::InvalidDesktop`] for `index` outside `1..=9`.
pub fn open_desktop_gated(index: u8) -> Result<ApplyOutcome, WmError> {
    let index = desktop_index(index)?;
    let api = "IVirtualDesktopManagerInternal::CreateDesktop";
    let detail = format!("desktop={index} action=open-ensure-switch");
    if zug_platform::skip_if_dry_run(api, detail.clone()) {
        return Ok(ApplyOutcome::dry_run(api, detail));
    }
    #[cfg(windows)]
    {
        let _com = ComGuard::init().map_err(|err| WmError::Win32(err.to_string()))?;
        let manager = create_internal_manager()?;
        let mut count = manager.get_count()?;
        while count < u32::from(index) {
            manager.create_one()?;
            count += 1;
        }
        manager.switch_to(index)?;
        zug_platform::applied().record(api, detail.clone());
        Ok(ApplyOutcome::applied(api, detail))
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(WmError::Unsupported)
    }
}

/// Closes virtual desktop `index` (`1..=9`); its windows move to
/// the surviving desktop per Windows semantics. Dry-run aware.
///
/// Records `IVirtualDesktopManagerInternal::RemoveDesktop` with
/// `desktop=<index>`.
pub fn close_desktop_gated(index: u8) -> Result<ApplyOutcome, WmError> {
    let index = desktop_index(index)?;
    let api = "IVirtualDesktopManagerInternal::RemoveDesktop";
    let detail = format!("desktop={index}");
    if zug_platform::skip_if_dry_run(api, detail.clone()) {
        return Ok(ApplyOutcome::dry_run(api, detail));
    }
    #[cfg(windows)]
    {
        let _com = ComGuard::init().map_err(|err| WmError::Win32(err.to_string()))?;
        let manager = create_internal_manager()?;
        manager.remove(index)?;
        zug_platform::applied().record(api, detail.clone());
        Ok(ApplyOutcome::applied(api, detail))
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(WmError::Unsupported)
    }
}

/// Renames virtual desktop `index` (`1..=9`) to `name` (trimmed,
/// `1..=64` chars). Dry-run aware.
///
/// Records `IVirtualDesktopManagerInternal::SetName` with
/// `desktop=<index> name=<name>`.
///
/// # Errors
///
/// Returns [`WmError::InvalidDesktop`] for `index` outside `1..=9`
/// and [`WmError::InvalidDesktopName`] for a bad name.
pub fn rename_desktop_gated(index: u8, name: &str) -> Result<ApplyOutcome, WmError> {
    let index = desktop_index(index)?;
    let name = crate::desktops::validate_desktop_name(name)?;
    let api = "IVirtualDesktopManagerInternal::SetName";
    let detail = format!("desktop={index} name={name:?}");
    if zug_platform::skip_if_dry_run(api, detail.clone()) {
        return Ok(ApplyOutcome::dry_run(api, detail));
    }
    #[cfg(windows)]
    {
        let _com = ComGuard::init().map_err(|err| WmError::Win32(err.to_string()))?;
        let manager = create_internal_manager()?;
        manager.rename(index, &name)?;
        zug_platform::applied().record(api, detail.clone());
        Ok(ApplyOutcome::applied(api, detail))
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(WmError::Unsupported)
    }
}

/// Switches to virtual desktop `index` (`1..=9`) (ensuring it
/// exists, so `switch_desktop_gated` also covers the open verb for
/// any index). Dry-run aware.
///
/// Records `IVirtualDesktopManagerInternal::SwitchDesktop` with
/// `desktop=<index>`.
pub fn switch_desktop_gated(index: u8) -> Result<ApplyOutcome, WmError> {
    let index = desktop_index(index)?;
    let api = "IVirtualDesktopManagerInternal::SwitchDesktop";
    let detail = format!("desktop={index}");
    if zug_platform::skip_if_dry_run(api, detail.clone()) {
        return Ok(ApplyOutcome::dry_run(api, detail));
    }
    #[cfg(windows)]
    {
        let _com = ComGuard::init().map_err(|err| WmError::Win32(err.to_string()))?;
        let manager = create_internal_manager()?;
        let mut count = manager.get_count()?;
        while count < u32::from(index) {
            manager.create_one()?;
            count += 1;
        }
        manager.switch_to(index)?;
        zug_platform::applied().record(api, detail.clone());
        Ok(ApplyOutcome::applied(api, detail))
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(WmError::Unsupported)
    }
}

/// Moves `hwnd` onto virtual desktop `index` (`1..=9`) via the
/// public `IVirtualDesktopManager::MoveWindowToDesktop`. Dry-run
/// aware.
///
/// Records `IVirtualDesktopManager::MoveWindowToDesktop` with
/// `hwnd=0x<hex> desktop=<index>`.
pub fn move_window_to_desktop_gated(hwnd: isize, index: u8) -> Result<ApplyOutcome, WmError> {
    if hwnd == 0 {
        return Err(WmError::InvalidHwnd);
    }
    let index = desktop_index(index)?;
    let api = "IVirtualDesktopManager::MoveWindowToDesktop";
    let detail = format!("hwnd=0x{hwnd:X} desktop={index}");
    if zug_platform::skip_if_dry_run(api, detail.clone()) {
        return Ok(ApplyOutcome::dry_run(api, detail));
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        let _com = ComGuard::init().map_err(|err| WmError::Win32(err.to_string()))?;
        let internal = create_internal_manager()?;
        let guid = internal.desktop_guid(index)?;
        let manager = create_public_manager()?;
        // SAFETY: `hwnd` is caller-validated; `guid` is the resolved
        // desktop for `index`; `manager` is a live public manager.
        let moved = unsafe { manager.MoveWindowToDesktop(HWND(hwnd as *mut _), &guid) };
        if let Err(err) = moved {
            return Err(WmError::Win32(format!("IVirtualDesktopManager::MoveWindowToDesktop(hwnd=0x{hwnd:X}, desktop={index}) failed: {err}")));
        }
        zug_platform::applied().record(api, detail.clone());
        Ok(ApplyOutcome::applied(api, detail))
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(WmError::Unsupported)
    }
}

/// Pins `hwnd` to all desktops via
/// `IVirtualDesktopPinnedApps::PinView`. Dry-run aware.
///
/// Records `IVirtualDesktopPinnedApps::PinView` with
/// `hwnd=0x<hex>`.
pub fn pin_window_to_all_desktops_gated(hwnd: isize) -> Result<ApplyOutcome, WmError> {
    if hwnd == 0 {
        return Err(WmError::InvalidHwnd);
    }
    let api = "IVirtualDesktopPinnedApps::PinView";
    let detail = format!("hwnd=0x{hwnd:X}");
    if zug_platform::skip_if_dry_run(api, detail.clone()) {
        return Ok(ApplyOutcome::dry_run(api, detail));
    }
    #[cfg(windows)]
    {
        use windows::core::Interface;
        let _com = ComGuard::init().map_err(|err| WmError::Win32(err.to_string()))?;
        let pinned = create_pinned_manager()?;
        let collection = create_view_collection()?;
        let view = resolve_view(&collection, hwnd)?;
        let view_raw = view.as_raw();
        let pinned_raw = pinned.as_raw();
        // SAFETY: slot 7 is `PinView(IApplicationView*)`; `pinned`
        // and `view` stay alive across the call.
        let vtbl = unsafe { *(pinned_raw as *const *const PinnedVtbl) };
        // SAFETY: pointers are valid for the call.
        let hr = unsafe { ((*vtbl).pin_view)(pinned_raw, view_raw) };
        if hr.is_err() {
            return Err(WmError::Win32(format!(
                "IVirtualDesktopPinnedApps::PinView(hwnd=0x{hwnd:X}) failed: {hr:?}"
            )));
        }
        zug_platform::applied().record(api, detail.clone());
        Ok(ApplyOutcome::applied(api, detail))
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(WmError::Unsupported)
    }
}

/// Unpins `hwnd` from all desktops via
/// `IVirtualDesktopPinnedApps::UnpinView`. Dry-run aware.
///
/// Records `IVirtualDesktopPinnedApps::UnpinView` with
/// `hwnd=0x<hex>`.
pub fn unpin_window_from_all_desktops_gated(hwnd: isize) -> Result<ApplyOutcome, WmError> {
    if hwnd == 0 {
        return Err(WmError::InvalidHwnd);
    }
    let api = "IVirtualDesktopPinnedApps::UnpinView";
    let detail = format!("hwnd=0x{hwnd:X}");
    if zug_platform::skip_if_dry_run(api, detail.clone()) {
        return Ok(ApplyOutcome::dry_run(api, detail));
    }
    #[cfg(windows)]
    {
        use windows::core::Interface;
        let _com = ComGuard::init().map_err(|err| WmError::Win32(err.to_string()))?;
        let pinned = create_pinned_manager()?;
        let collection = create_view_collection()?;
        let view = resolve_view(&collection, hwnd)?;
        let view_raw = view.as_raw();
        let pinned_raw = pinned.as_raw();
        // SAFETY: slot 8 is `UnpinView(IApplicationView*)`; `pinned`
        // and `view` stay alive across the call.
        let vtbl = unsafe { *(pinned_raw as *const *const PinnedVtbl) };
        // SAFETY: pointers are valid for the call.
        let hr = unsafe { ((*vtbl).unpin_view)(pinned_raw, view_raw) };
        if hr.is_err() {
            return Err(WmError::Win32(format!(
                "IVirtualDesktopPinnedApps::UnpinView(hwnd=0x{hwnd:X}) failed: {hr:?}"
            )));
        }
        zug_platform::applied().record(api, detail.clone());
        Ok(ApplyOutcome::applied(api, detail))
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(WmError::Unsupported)
    }
}

/// Reports which desktop hosts `hwnd` via the public
/// `IVirtualDesktopManager::GetWindowDesktopId`, as a GUID string.
/// Dry-run aware: in dry-run it records
/// `IVirtualDesktopManager::GetWindowDesktopId` and returns the
/// all-zero GUID string without touching COM.
///
/// # Errors
///
/// Returns [`WmError::InvalidHwnd`] for `hwnd == 0`.
pub fn window_desktop_id_gated(hwnd: isize) -> Result<String, WmError> {
    if hwnd == 0 {
        return Err(WmError::InvalidHwnd);
    }
    let api = "IVirtualDesktopManager::GetWindowDesktopId";
    let detail = format!("hwnd=0x{hwnd:X}");
    if zug_platform::skip_if_dry_run(api, detail.clone()) {
        return Ok("00000000-0000-0000-0000-000000000000".to_owned());
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        let _com = ComGuard::init().map_err(|err| WmError::Win32(err.to_string()))?;
        let manager = create_public_manager()?;
        // SAFETY: `hwnd` is caller-validated; `manager` is live.
        let guid = unsafe { manager.GetWindowDesktopId(HWND(hwnd as *mut _)) }.map_err(|err| {
            WmError::Win32(format!(
                "IVirtualDesktopManager::GetWindowDesktopId(hwnd=0x{hwnd:X}) failed: {err}"
            ))
        })?;
        zug_platform::applied().record(api, detail);
        Ok(format_guid(guid))
    }
    #[cfg(not(windows))]
    {
        Err(WmError::Unsupported)
    }
}

/// Whether `hwnd` is on the current virtual desktop via the public
/// `IVirtualDesktopManager::IsWindowOnCurrentVirtualDesktop`.
/// Dry-run aware: in dry-run it records
/// `IVirtualDesktopManager::IsWindowOnCurrentVirtualDesktop` and
/// returns `true` without touching COM.
pub fn is_window_on_current_desktop_gated(hwnd: isize) -> Result<bool, WmError> {
    if hwnd == 0 {
        return Err(WmError::InvalidHwnd);
    }
    let api = "IVirtualDesktopManager::IsWindowOnCurrentVirtualDesktop";
    let detail = format!("hwnd=0x{hwnd:X}");
    if zug_platform::skip_if_dry_run(api, detail.clone()) {
        return Ok(true);
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        let _com = ComGuard::init().map_err(|err| WmError::Win32(err.to_string()))?;
        let manager = create_public_manager()?;
        // SAFETY: `hwnd` is caller-validated; `manager` is live.
        let on_current = unsafe { manager.IsWindowOnCurrentVirtualDesktop(HWND(hwnd as *mut _)) }
            .map_err(|err| WmError::Win32(format!("IVirtualDesktopManager::IsWindowOnCurrentVirtualDesktop(hwnd=0x{hwnd:X}) failed: {err}")))?;
        zug_platform::applied().record(api, detail);
        Ok(on_current.as_bool())
    }
    #[cfg(not(windows))]
    {
        Err(WmError::Unsupported)
    }
}

#[cfg(windows)]
fn format_guid(guid: windows::core::GUID) -> String {
    format!(
        "{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        guid.data1,
        guid.data2,
        guid.data3,
        guid.data4[0],
        guid.data4[1],
        guid.data4[2],
        guid.data4[3],
        guid.data4[4],
        guid.data4[5],
        guid.data4[6],
        guid.data4[7],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_index_matches_handle_then_rect() {
        use zug_platform::monitor::{MonitorInfo, WorkArea};
        let primary = MonitorInfo {
            work_area: WorkArea::new(0, 0, 1920, 1040),
            monitor_rect: WorkArea::new(0, 0, 1920, 1080),
            is_primary: true,
            dpi: 96,
            handle: 0x11,
        };
        let secondary = MonitorInfo {
            work_area: WorkArea::new(1920, 0, 3360, 860),
            monitor_rect: WorkArea::new(1920, 0, 3360, 900),
            is_primary: false,
            dpi: 144,
            handle: 0x22,
        };
        let monitors = vec![primary, secondary];
        assert_eq!(monitor_index_for(&monitors, &primary), 0);
        assert_eq!(monitor_index_for(&monitors, &secondary), 1);
        // The handle wins over rect drift (taskbar/DPI changes).
        let mut drifted = secondary;
        drifted.monitor_rect = WorkArea::new(1920, 0, 3360, 880);
        assert_eq!(monitor_index_for(&monitors, &drifted), 1);
        // Handle-less fake monitors fall back to rect matching.
        let mut fake = MonitorInfo::fake(WorkArea::new(1920, 0, 3360, 900), false, 96);
        fake.handle = 0;
        assert_eq!(monitor_index_for(&monitors, &fake), 1);
        // An unknown monitor and an empty list both default to primary.
        let unknown = MonitorInfo::fake(WorkArea::new(-4000, 0, -2000, 900), false, 96);
        assert_eq!(monitor_index_for(&monitors, &unknown), 0);
        assert_eq!(monitor_index_for(&[], &secondary), 0);
    }

    #[test]
    fn close_posts_wm_close_and_is_dry_run_gated() {
        let _guard = crate::env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let hwnd: isize = 0x1001_A001;
        let outcome = close_window_gated(hwnd).expect("dry-run close");
        assert!(outcome.dry_run);
        assert_eq!(outcome.api, "PostMessageW");
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0].api, "PostMessageW");
        assert!(
            entries[0].detail.contains("WM_CLOSE"),
            "{:?}",
            entries[0].detail
        );
        // Invalid handles refuse before any call (and log nothing).
        assert_eq!(close_window_gated(0), Err(WmError::InvalidHwnd));
        assert_eq!(zug_platform::log().entries().len(), 1);
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior);
    }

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

    #[cfg(windows)]
    #[test]
    fn fallback_desktop_picks_the_survivor() {
        assert_eq!(fallback_desktop(3, 1), Some(2));
        assert_eq!(fallback_desktop(3, 2), Some(1));
        assert_eq!(fallback_desktop(3, 3), Some(2));
        assert_eq!(fallback_desktop(1, 1), None);
    }

    #[test]
    fn virtual_desktop_writes_are_dry_run_gated_and_logged() {
        let _guard = crate::env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let hwnd: isize = 0x1001_A001;
        assert!(open_desktop_gated(2).unwrap().dry_run);
        assert!(switch_desktop_gated(3).unwrap().dry_run);
        assert!(close_desktop_gated(3).unwrap().dry_run);
        assert!(rename_desktop_gated(1, "Work").unwrap().dry_run);
        assert!(move_window_to_desktop_gated(hwnd, 2).unwrap().dry_run);
        assert!(pin_window_to_all_desktops_gated(hwnd).unwrap().dry_run);
        assert!(unpin_window_from_all_desktops_gated(hwnd).unwrap().dry_run);
        assert_eq!(
            window_desktop_id_gated(hwnd).unwrap(),
            "00000000-0000-0000-0000-000000000000"
        );
        assert!(is_window_on_current_desktop_gated(hwnd).unwrap());
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 9, "{entries:?}");
        assert_eq!(
            entries[0].api,
            "IVirtualDesktopManagerInternal::CreateDesktop"
        );
        assert!(
            entries[0].detail.contains("desktop=2"),
            "{:?}",
            entries[0].detail
        );
        assert_eq!(
            entries[1].api,
            "IVirtualDesktopManagerInternal::SwitchDesktop"
        );
        assert!(
            entries[1].detail.contains("desktop=3"),
            "{:?}",
            entries[1].detail
        );
        assert_eq!(
            entries[2].api,
            "IVirtualDesktopManagerInternal::RemoveDesktop"
        );
        assert_eq!(entries[3].api, "IVirtualDesktopManagerInternal::SetName");
        assert!(
            entries[3].detail.contains("Work"),
            "{:?}",
            entries[3].detail
        );
        assert_eq!(
            entries[4].api,
            "IVirtualDesktopManager::MoveWindowToDesktop"
        );
        assert!(
            entries[4].detail.contains("desktop=2"),
            "{:?}",
            entries[4].detail
        );
        assert!(
            entries[4].detail.contains("hwnd=0x1001A001"),
            "{:?}",
            entries[4].detail
        );
        assert_eq!(entries[5].api, "IVirtualDesktopPinnedApps::PinView");
        assert_eq!(entries[6].api, "IVirtualDesktopPinnedApps::UnpinView");
        assert_eq!(entries[7].api, "IVirtualDesktopManager::GetWindowDesktopId");
        assert_eq!(
            entries[8].api,
            "IVirtualDesktopManager::IsWindowOnCurrentVirtualDesktop"
        );
        // Validation refuses before any call (and logs nothing).
        zug_platform::log().clear();
        assert_eq!(open_desktop_gated(0), Err(WmError::InvalidDesktop));
        assert_eq!(open_desktop_gated(10), Err(WmError::InvalidDesktop));
        assert_eq!(close_desktop_gated(0), Err(WmError::InvalidDesktop));
        assert_eq!(switch_desktop_gated(0), Err(WmError::InvalidDesktop));
        assert_eq!(
            rename_desktop_gated(1, "  "),
            Err(WmError::InvalidDesktopName)
        );
        assert_eq!(
            rename_desktop_gated(0, "Work"),
            Err(WmError::InvalidDesktop)
        );
        assert_eq!(
            move_window_to_desktop_gated(0, 2),
            Err(WmError::InvalidHwnd)
        );
        assert_eq!(
            move_window_to_desktop_gated(hwnd, 0),
            Err(WmError::InvalidDesktop)
        );
        assert_eq!(
            pin_window_to_all_desktops_gated(0),
            Err(WmError::InvalidHwnd)
        );
        assert_eq!(
            unpin_window_from_all_desktops_gated(0),
            Err(WmError::InvalidHwnd)
        );
        assert!(zug_platform::log().is_empty(), "refusals must not log");
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior);
    }
}
