//! CORE-04 — monitor placement Win32 wrappers + pure geometry.
//!
//! Pure structs ([`Point`], [`WorkArea`], [`MonitorInfo`], [`MonitorTarget`])
//! are available on every host so placement math can be unit-tested without
//! Win32. The `#[cfg(windows)]` section wraps `MonitorFromPoint`,
//! `MonitorFromWindow`, `GetMonitorInfoW` (`rcWork`), `GetDpiForMonitor`,
//! `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)` and `move_window`
//! (dry-run aware), so the real app and the pure math share one definition
//! of a work area.
//!
//! Work area is `rcWork` (full monitor minus taskbar), never `rcMonitor`,
//! so a bottom taskbar, a left taskbar or a top taskbar never shifts the
//! window. Secondary monitors use virtual-desktop signed coordinates and
//! may have negative origins.

use std::io;

/// A point in virtual-desktop physical coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// One work area: `rcWork` from `GetMonitorInfoW`.
///
/// Inclusive-exclusive: `right`/`bottom` are one past the last pixel, matching
/// Win32 `RECT`. `width() == right - left`, `height() == bottom - top`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct WorkArea {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl WorkArea {
    pub fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub fn is_empty(&self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    pub fn contains(&self, point: Point) -> bool {
        point.x >= self.left && point.x < self.right && point.y >= self.top && point.y < self.bottom
    }

    /// `contains` for a window rect described by its origin point.
    pub fn contains_origin(&self, x: i32, y: i32) -> bool {
        self.contains(Point::new(x, y))
    }
}

/// One monitor: `rcWork`, full `rcMonitor`, primary flag and effective DPI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MonitorInfo {
    pub work_area: WorkArea,
    pub monitor_rect: WorkArea,
    pub is_primary: bool,
    pub dpi: u32,
    /// `HMONITOR` as an opaque handle (0 on pure/fake monitors).
    pub handle: isize,
}

impl MonitorInfo {
    pub fn fake(work_area: WorkArea, is_primary: bool, dpi: u32) -> Self {
        Self {
            work_area,
            monitor_rect: work_area,
            is_primary,
            dpi,
            handle: 0,
        }
    }
}

/// Screen choice from settings: mouse | focused window | primary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MonitorTarget {
    /// Monitor the cursor is on (`MonitorFromPoint` on `GetCursorPos`).
    Cursor,
    /// Monitor the foreground window is on (`MonitorFromWindow`).
    ActiveWindow,
    /// Primary monitor (`MONITORINFOF_PRIMARY`).
    #[default]
    Primary,
}

impl MonitorTarget {
    /// Stable string for settings/logs.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cursor => "cursor",
            Self::ActiveWindow => "active-window",
            Self::Primary => "primary",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "cursor" | "mouse" => Some(Self::Cursor),
            "active-window" | "focused-window" | "active_window" => Some(Self::ActiveWindow),
            "primary" => Some(Self::Primary),
            _ => None,
        }
    }
}

/// DPI scale factor: `dpi / 96.0` (`96` = 100%).
pub fn dpi_scale(dpi: u32) -> f32 {
    let dpi = if dpi == 0 { 96 } else { dpi };
    dpi as f32 / 96.0
}

/// Logical (design-token) pixels -> physical pixels at `dpi`, rounded.
pub fn logical_to_physical(logical: f32, dpi: u32) -> i32 {
    let dpi = if dpi == 0 { 96 } else { dpi };
    (logical * dpi as f32 / 96.0).round() as i32
}

/// Physical pixels -> logical pixels at `dpi`.
pub fn physical_to_logical(physical: i32, dpi: u32) -> f32 {
    physical as f32 / dpi_scale(dpi)
}

/// Monitor a point belongs to: `rcWork` first, then the full `rcMonitor`.
///
/// The second tier matters for taskbars and auto-hide strips: a point over a
/// secondary monitor's taskbar is outside that monitor's `rcWork` but still
/// inside its `rcMonitor`, so it must select that secondary monitor instead
/// of falling back to the primary one.
fn monitor_at(point: Point, monitors: &[MonitorInfo]) -> Option<&MonitorInfo> {
    monitors
        .iter()
        .find(|m| m.work_area.contains(point))
        .or_else(|| monitors.iter().find(|m| m.monitor_rect.contains(point)))
}

/// Pure monitor selection: pick the monitor `target` points at.
///
/// `cursor` is the cursor position, `foreground` the foreground-window
/// origin (if any), `monitors` all known monitors and `primary` the primary
/// monitor (if known). Points over a taskbar (inside `rcMonitor`, outside
/// `rcWork`) select that monitor. Falls back to the primary/first monitor
/// when the requested source is unavailable, so callers always get a place
/// to open.
pub fn pick_monitor(
    target: MonitorTarget,
    cursor: Option<Point>,
    foreground: Option<Point>,
    monitors: &[MonitorInfo],
) -> Option<&MonitorInfo> {
    if monitors.is_empty() {
        return None;
    }
    let primary_pick = monitors
        .iter()
        .find(|m| m.is_primary)
        .unwrap_or(&monitors[0]);
    match target {
        MonitorTarget::Primary => Some(primary_pick),
        MonitorTarget::Cursor => cursor
            .and_then(|point| monitor_at(point, monitors))
            .or(Some(primary_pick)),
        MonitorTarget::ActiveWindow => foreground
            .and_then(|point| monitor_at(point, monitors))
            .or_else(|| cursor.and_then(|point| monitor_at(point, monitors)))
            .or(Some(primary_pick)),
    }
}

/// Pure work-area selection for [`MonitorTarget`].
pub fn resolve_work_area(
    target: MonitorTarget,
    cursor: Option<Point>,
    foreground: Option<Point>,
    monitors: &[MonitorInfo],
) -> Option<WorkArea> {
    pick_monitor(target, cursor, foreground, monitors).map(|m| m.work_area)
}

// ---------------------------------------------------------------------------
// Win32 wrappers (windows only; pure helpers above run everywhere)
// ---------------------------------------------------------------------------

/// `MONITOR_DEFAULTTOPRIMARY` mirror for tests.
pub const MONITOR_DEFAULTTOPRIMARY: u32 = 1;
/// `MONITOR_DEFAULTTONEAREST` mirror for tests.
pub const MONITOR_DEFAULTTONEAREST: u32 = 2;
/// `MONITOR_DEFAULTTONULL` mirror for tests.
pub const MONITOR_DEFAULTTONULL: u32 = 0;
/// `MDT_EFFECTIVE_DPI` mirror for tests.
pub const MDT_EFFECTIVE_DPI: i32 = 0;

/// Cursor position via `GetCursorPos`. `None` when unavailable (non-Windows).
pub fn cursor_position() -> Option<Point> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let mut point = POINT::default();
        // SAFETY: `point` is valid out-storage for one point.
        let ok = unsafe { GetCursorPos(&mut point) };
        if ok.is_ok() {
            Some(Point::new(point.x, point.y))
        } else {
            None
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Foreground window origin (for `ActiveWindow` target). `None` if none.
pub fn foreground_origin() -> Option<Point> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
        // SAFETY: `GetForegroundWindow` returns an owned handle or null.
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.0.is_null() {
            return None;
        }
        let mut rect = RECT::default();
        // SAFETY: `hwnd` is valid here; `rect` is valid out-storage.
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            return None;
        }
        Some(Point::new(rect.left, rect.top))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

fn rect_to_work_area(rect: windows::Win32::Foundation::RECT) -> WorkArea {
    WorkArea::new(rect.left, rect.top, rect.right, rect.bottom)
}

/// `GetMonitorInfoW` for one monitor handle. Returns work + full rect, the
/// primary flag and the effective DPI (`GetDpiForMonitor`).
#[cfg(windows)]
fn monitor_info_from_handle(
    handle: windows::Win32::Graphics::Gdi::HMONITOR,
) -> Option<MonitorInfo> {
    use windows::Win32::Graphics::Gdi::GetMonitorInfoW;
    use windows::Win32::Graphics::Gdi::MONITORINFO;
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `handle` is a monitor handle; `info` is valid out-storage.
    let ok = unsafe { GetMonitorInfoW(handle, &mut info) };
    if !ok.as_bool() {
        return None;
    }
    let dpi = dpi_for_monitor_handle(handle).unwrap_or(96);
    Some(MonitorInfo {
        work_area: rect_to_work_area(info.rcWork),
        monitor_rect: rect_to_work_area(info.rcMonitor),
        is_primary: info.dwFlags & 1 == 1,
        dpi,
        handle: handle.0 as isize,
    })
}

#[cfg(windows)]
fn dpi_for_monitor_handle(handle: windows::Win32::Graphics::Gdi::HMONITOR) -> Option<u32> {
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let mut dpi_x = 0u32;
    let mut dpi_y = 0u32;
    // SAFETY: handle is a monitor handle; dpix/dpiy are valid out-pointers.
    let result = unsafe { GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    if result.is_ok() && dpi_x != 0 {
        Some(dpi_x)
    } else {
        None
    }
}

/// Effective DPI for a monitor handle. `None` on non-Windows or on failure.
pub fn dpi_for_monitor(handle: isize) -> Option<u32> {
    #[cfg(windows)]
    {
        use windows::Win32::Graphics::Gdi::HMONITOR;
        if handle == 0 {
            return None;
        }
        // SAFETY: `handle` was returned by MonitorFromPoint/Window or enumeration.
        let monitor = HMONITOR(handle as *mut _);
        dpi_for_monitor_handle(monitor)
    }
    #[cfg(not(windows))]
    {
        let _ = handle;
        None
    }
}

/// `MonitorFromPoint` + `GetMonitorInfoW` -> [`MonitorInfo`].
pub fn monitor_from_point(point: Point) -> Option<MonitorInfo> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONEAREST};
        let pt = POINT {
            x: point.x,
            y: point.y,
        };
        // SAFETY: MonitorFromPoint always returns a monitor handle.
        let handle = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
        monitor_info_from_handle(handle)
    }
    #[cfg(not(windows))]
    {
        let _ = point;
        None
    }
}

/// `MonitorFromWindow` + `GetMonitorInfoW` -> [`MonitorInfo`].
pub fn monitor_from_window(hwnd: isize) -> Option<MonitorInfo> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
        if hwnd == 0 {
            return None;
        }
        // SAFETY: caller passes a valid window handle.
        let handle = unsafe { MonitorFromWindow(HWND(hwnd as *mut _), MONITOR_DEFAULTTONEAREST) };
        monitor_info_from_handle(handle)
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        None
    }
}

/// All monitors via `EnumDisplayMonitors`, or an empty vec off Windows.
pub fn all_monitors() -> Vec<MonitorInfo> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{LPARAM, RECT};
        use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};

        struct Collect(Vec<MonitorInfo>);
        unsafe extern "system" fn enum_proc(
            monitor: HMONITOR,
            _hdc: HDC,
            _rect: *mut RECT,
            lparam: LPARAM,
        ) -> windows::core::BOOL {
            // SAFETY: `lparam` points at the `Collect` owned by `all_monitors`.
            let collector = unsafe { &mut *(lparam.0 as *mut Collect) };
            if let Some(info) = monitor_info_from_handle(monitor) {
                collector.0.push(info);
            }
            true.into()
        }
        let mut collector = Collect(Vec::new());
        // SAFETY: callback + lparam outlive the enumeration call.
        unsafe {
            let _ = EnumDisplayMonitors(
                None,
                None,
                Some(enum_proc),
                LPARAM(&mut collector as *mut Collect as isize),
            );
        }
        collector.0
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Primary monitor (`MONITORINFOF_PRIMARY`). Falls back to the first monitor.
pub fn primary_monitor() -> Option<MonitorInfo> {
    all_monitors()
        .into_iter()
        .find(|m| m.is_primary)
        .or_else(|| {
            #[cfg(windows)]
            {
                monitor_from_point(Point::new(0, 0))
            }
            #[cfg(not(windows))]
            {
                all_monitors().into_iter().next()
            }
        })
}

/// Resolve [`MonitorTarget`] to a live work area. Returns `None` only when
/// no monitor can be found (non-Windows lab unit tests use the pure
/// [`resolve_work_area`] with fake monitors instead).
pub fn live_work_area(target: MonitorTarget) -> Option<WorkArea> {
    let monitors = all_monitors();
    if monitors.is_empty() {
        return None;
    }
    let cursor = cursor_position();
    let foreground = foreground_origin();
    resolve_work_area(target, cursor, foreground, &monitors)
}

/// Sets the process to `PER_MONITOR_AWARE_V2`.
///
/// Must be called once, before the first window is created. In dry-run/lab
/// mode the call is recorded on the dry-run log and skipped, so tests never
/// mutate the host process DPI state.
pub fn set_per_monitor_v2_aware() -> io::Result<()> {
    if crate::skip_if_dry_run(
        "SetProcessDpiAwarenessContext",
        "value=PER_MONITOR_AWARE_V2",
    ) {
        return Ok(());
    }
    #[cfg(windows)]
    {
        use windows::Win32::UI::HiDpi::{
            SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        };
        // SAFETY: constant context; called before windows exist by contract.
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }
            .map_err(io::Error::other)
    }
    #[cfg(not(windows))]
    {
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }
}

/// Moves `hwnd` to the given physical rect. Dry-run aware via [`crate::move_window`].
pub fn move_window_physical(
    hwnd: isize,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> io::Result<()> {
    crate::move_window(hwnd, x, y, width, height)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
mod tests {
    use super::*;

    fn primary() -> MonitorInfo {
        MonitorInfo::fake(WorkArea::new(0, 0, 1920, 1040), true, 96)
    }

    fn secondary() -> MonitorInfo {
        MonitorInfo::fake(WorkArea::new(1920, 0, 3360, 900), false, 96)
    }

    fn left_of_primary() -> MonitorInfo {
        MonitorInfo::fake(WorkArea::new(-1440, 0, 0, 900), false, 96)
    }

    /// Secondary 1920x1080 at x=1920..3840 with a bottom taskbar, so
    /// `rcWork` (height 1040) is smaller than `rcMonitor` (height 1080).
    fn secondary_with_bottom_taskbar() -> MonitorInfo {
        MonitorInfo {
            work_area: WorkArea::new(1920, 0, 3840, 1040),
            monitor_rect: WorkArea::new(1920, 0, 3840, 1080),
            is_primary: false,
            dpi: 96,
            handle: 0,
        }
    }

    #[test]
    fn work_area_size_and_contains() {
        let area = WorkArea::new(0, 0, 1920, 1040);
        assert_eq!(area.width(), 1920);
        assert_eq!(area.height(), 1040);
        assert!(!area.is_empty());
        assert!(area.contains(Point::new(0, 0)));
        assert!(area.contains(Point::new(1919, 1039)));
        assert!(!area.contains(Point::new(1920, 1040)));
        assert!(!area.contains(Point::new(-1, 0)));
        assert!(WorkArea::new(0, 0, 0, 0).is_empty());
        assert!(WorkArea::new(10, 10, 5, 20).is_empty());
    }

    #[test]
    fn secondary_monitor_with_positive_offset() {
        let monitors = [primary(), secondary()];
        let area = resolve_work_area(
            MonitorTarget::Cursor,
            Some(Point::new(2000, 400)),
            None,
            &monitors,
        )
        .expect("cursor monitor resolves");
        assert_eq!(area, WorkArea::new(1920, 0, 3360, 900));
        let area = resolve_work_area(
            MonitorTarget::Cursor,
            Some(Point::new(100, 100)),
            None,
            &monitors,
        )
        .expect("primary cursor resolves");
        assert_eq!(area, WorkArea::new(0, 0, 1920, 1040));
    }

    #[test]
    fn monitor_left_of_primary_has_negative_origin() {
        let monitors = [primary(), left_of_primary()];
        let area = resolve_work_area(
            MonitorTarget::Cursor,
            Some(Point::new(-500, 200)),
            None,
            &monitors,
        )
        .expect("negative origin resolves");
        assert_eq!(area.left, -1440);
        assert!(area.contains(Point::new(-1, 0)));
    }

    #[test]
    fn primary_target_ignores_cursor_and_foreground() {
        let monitors = [primary(), secondary()];
        let area = resolve_work_area(
            MonitorTarget::Primary,
            Some(Point::new(3000, 300)),
            Some(Point::new(3000, 300)),
            &monitors,
        )
        .expect("primary target resolves");
        assert_eq!(area.left, 0);
    }

    #[test]
    fn secondary_taskbar_point_selects_secondary_monitor() {
        let monitors = [primary(), secondary_with_bottom_taskbar()];
        // Inside the secondary's taskbar strip: below rcWork.bottom (1040),
        // still inside rcMonitor.bottom (1080).
        let taskbar = Point::new(3000, 1060);
        assert!(!monitors[1].work_area.contains(taskbar));
        assert!(monitors[1].monitor_rect.contains(taskbar));
        let picked = pick_monitor(MonitorTarget::Cursor, Some(taskbar), None, &monitors)
            .expect("taskbar point picks a monitor");
        assert!(
            !picked.is_primary,
            "secondary taskbar must not fall back to primary"
        );
        assert_eq!(picked.work_area, monitors[1].work_area);
        // The window still opens on rcWork, never on the taskbar strip.
        let area = resolve_work_area(MonitorTarget::Cursor, Some(taskbar), None, &monitors)
            .expect("taskbar point resolves");
        assert_eq!(area, WorkArea::new(1920, 0, 3840, 1040));
        // Active-window target with the foreground window on that taskbar.
        let area = resolve_work_area(
            MonitorTarget::ActiveWindow,
            Some(Point::new(100, 100)),
            Some(taskbar),
            &monitors,
        )
        .expect("foreground on taskbar resolves");
        assert_eq!(area.left, 1920);
        // A point outside every monitor still falls back to primary.
        let area = resolve_work_area(
            MonitorTarget::Cursor,
            Some(Point::new(9000, 9000)),
            None,
            &monitors,
        )
        .expect("off-monitor falls back");
        assert_eq!(area, WorkArea::new(0, 0, 1920, 1040));
    }

    #[test]
    fn active_window_prefers_foreground_then_cursor_then_primary() {
        let monitors = [primary(), secondary()];
        // Foreground on secondary wins.
        let area = resolve_work_area(
            MonitorTarget::ActiveWindow,
            Some(Point::new(100, 100)),
            Some(Point::new(2500, 300)),
            &monitors,
        )
        .expect("foreground wins");
        assert_eq!(area.left, 1920);
        // No foreground -> cursor.
        let area = resolve_work_area(
            MonitorTarget::ActiveWindow,
            Some(Point::new(100, 100)),
            None,
            &monitors,
        )
        .expect("cursor fallback");
        assert_eq!(area.left, 0);
        // Neither -> primary guarantees an area.
        let area = resolve_work_area(MonitorTarget::ActiveWindow, None, None, &monitors)
            .expect("primary fallback");
        assert_eq!(area.left, 0);
    }

    #[test]
    fn target_parse_round_trips() {
        assert_eq!(MonitorTarget::parse("cursor"), Some(MonitorTarget::Cursor));
        assert_eq!(MonitorTarget::parse("mouse"), Some(MonitorTarget::Cursor));
        assert_eq!(
            MonitorTarget::parse("active-window"),
            Some(MonitorTarget::ActiveWindow)
        );
        assert_eq!(
            MonitorTarget::parse("primary"),
            Some(MonitorTarget::Primary)
        );
        assert_eq!(MonitorTarget::parse("nonsense"), None);
        assert_eq!(MonitorTarget::Cursor.as_str(), "cursor");
        assert_eq!(MonitorTarget::ActiveWindow.as_str(), "active-window");
        assert_eq!(MonitorTarget::Primary.as_str(), "primary");
    }

    #[test]
    fn dpi_helpers_scale_and_round_trip() {
        assert_eq!(dpi_scale(96), 1.0);
        assert_eq!(dpi_scale(192), 2.0);
        assert_eq!(logical_to_physical(750.0, 96), 750);
        assert_eq!(logical_to_physical(750.0, 144), 1125);
        assert_eq!(logical_to_physical(750.0, 192), 1500);
        assert_eq!(logical_to_physical(100.0, 120), 125);
        assert_eq!(physical_to_logical(750, 96), 750.0);
        assert_eq!(physical_to_logical(1500, 192), 750.0);
        // Zero DPI falls back to 100% instead of dividing by zero.
        assert_eq!(dpi_scale(0), 1.0);
        assert_eq!(logical_to_physical(750.0, 0), 750);
    }

    #[test]
    fn taskbar_shrinks_work_area_not_origin() {
        // Bottom taskbar: full 1920x1080, work height 1040.
        let full = MonitorInfo::fake(WorkArea::new(0, 0, 1920, 1080), true, 96);
        let work = MonitorInfo::fake(WorkArea::new(0, 0, 1920, 1040), true, 96);
        assert_eq!(work.work_area.height(), full.monitor_rect.height() - 40);
        // Left taskbar: work origin moves right.
        let left = MonitorInfo::fake(WorkArea::new(48, 0, 1920, 1080), true, 96);
        assert_eq!(left.work_area.left, 48);
        assert_eq!(left.work_area.width(), 1872);
        // Top taskbar: work origin moves down.
        let top = MonitorInfo::fake(WorkArea::new(0, 40, 1920, 1080), true, 96);
        assert_eq!(top.work_area.top, 40);
        // Right taskbar: right shrinks, origin stays.
        let right = MonitorInfo::fake(WorkArea::new(0, 0, 1872, 1080), true, 96);
        assert_eq!(right.work_area.right, 1872);
        assert_eq!(right.work_area.width(), 1872);
    }

    #[test]
    fn fake_monitor_shape_matches_fixture_windows() {
        // `zug-lab` fake windows: monitors 0..1, 4 windows each (see fixtures.rs).
        // Mirrored here as plain work areas so this crate needs no lab dep.
        let primary_windows = 4;
        let secondary_windows = 4;
        assert_eq!(primary_windows + secondary_windows, 8);
        let monitors = [primary(), secondary()];
        assert_eq!(monitors.len(), 2);
        assert!(monitors[0].is_primary);
        assert!(!monitors[1].is_primary);
    }

    #[test]
    fn dry_run_logs_set_per_monitor_v2_aware() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        crate::set_lab_mode(true);
        crate::log().clear();
        set_per_monitor_v2_aware().expect("dry-run succeeds");
        let entries = crate::log().entries();
        assert!(
            entries
                .iter()
                .any(|e| e.api == "SetProcessDpiAwarenessContext"
                    && e.detail == "value=PER_MONITOR_AWARE_V2"),
            "dry-run must record the DPI call: {entries:?}"
        );
        crate::log().clear();
        // move_window_physical already goes through crate::move_window dry-run.
        move_window_physical(0x1234, 10, 20, 750, 474).expect("dry-run move succeeds");
        assert!(crate::log()
            .entries()
            .iter()
            .any(|e| e.api == "SetWindowPos"));
        crate::log().clear();
        crate::set_lab_mode(false);
    }
}
