//! CORE-04 — DPI-aware launcher placement (pure math).
//!
//! Raycast parity: the launcher opens on the active screen at a fixed
//! upper-third position. The spec is exact:
//!
//! * horizontally **centered on `rcWork`** (never `rcMonitor`),
//! * window top at **22%** of the work area height
//!   ([`zug_ui::Tokens`] `layout.top_offset_fraction`),
//! * **clamped inside the work area**,
//! * **per-monitor DPI v2 aware**; on `WM_DPICHANGED` the window is
//!   re-laid out at the new monitor's DPI.
//!
//! Everything here is pure and runs on every host: it takes a [`WorkArea`]
//! from [`zug_platform::monitor`], a monitor DPI and the token logical size,
//! and returns a physical-pixel rect ready for [`zug_platform::move_window`].
//! The Win32 queries live in `zug-platform`; this module only does the math,
//! which keeps the hot path (hotkey -> window) free of window calls.
//!
//! Sizes come from [`zug_ui::Tokens`] (`window_width`/`window_height`, both
//! logical px at 100%). Physical size scales by `dpi / 96`, matching how
//! lab mode sizes the client area. If a monitor's work area is smaller than
//! the window the origin clamps to the work-area origin: the window
//! overflows toward the far edge rather than going off-screen at the near
//! edge, and the size itself is never silently shrunk.

use std::io;

use zug_platform::monitor::{self, MonitorTarget, WorkArea};
use zug_ui::Tokens;

/// Win32 `WM_DPICHANGED` message: DPI changed, re-layout at the new DPI.
pub const WM_DPICHANGED: u32 = 0x02E0;

/// A placed window, in **physical** pixels of the virtual desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PlacedRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl PlacedRect {
    pub fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(&self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.height
    }

    /// Whether this rect lies fully inside `work_area` (size permitting).
    pub fn is_inside(&self, work_area: WorkArea) -> bool {
        self.x >= work_area.left
            && self.y >= work_area.top
            && self.right() <= work_area.right
            && self.bottom() <= work_area.bottom
    }
}

/// Token logical size (`window_width` x `window_height`, logical px at 96dpi).
pub fn logical_size() -> (f32, f32) {
    let layout = &Tokens::get().layout;
    (layout.window_width, layout.window_height)
}

/// Token top offset fraction (0.22: top of `rcWork` + 22% of its height).
pub fn top_fraction() -> f32 {
    Tokens::get().layout.top_offset_fraction
}

/// Token logical size converted to physical pixels at `dpi`.
pub fn physical_size(dpi: u32) -> (i32, i32) {
    let (logical_w, logical_h) = logical_size();
    (
        monitor::logical_to_physical(logical_w, dpi),
        monitor::logical_to_physical(logical_h, dpi),
    )
}

/// Core math: center on `rcWork`, 22% from the top, clamped inside.
///
/// `logical_width`/`logical_height` are logical px (tokens are 750x474),
/// `top_offset` is a fraction of the work-area height. Returns a physical-
/// pixel [`PlacedRect`].
pub fn placement_for_size(
    work_area: WorkArea,
    dpi: u32,
    logical_width: f32,
    logical_height: f32,
    top_offset: f32,
) -> PlacedRect {
    let dpi = if dpi == 0 { 96 } else { dpi };
    let width = monitor::logical_to_physical(logical_width, dpi);
    let height = monitor::logical_to_physical(logical_height, dpi);
    placement_for_physical(work_area, width, height, top_offset)
}

/// Core math in physical pixels (the DPI is already applied to the size).
pub fn placement_for_physical(
    work_area: WorkArea,
    width: i32,
    height: i32,
    top_offset: f32,
) -> PlacedRect {
    let work_width = work_area.width();
    let work_height = work_area.height();

    // Horizontally centered on rcWork. Integer math keeps secondary
    // monitors (negative origins) exact; a window wider than the work area
    // clamps to the work-area origin instead of going off-screen.
    let mut x = work_area.left + (work_width - width) / 2;
    if width <= work_width {
        let max_x = work_area.right - width;
        x = x.clamp(work_area.left, max_x);
    } else {
        x = work_area.left;
    }

    // 22% from the top of rcWork (taskbar excluded), clamped so the bottom
    // edge never crosses the work-area bottom. A taller-than-work window
    // clamps to the top.
    let offset = (work_height as f32 * top_offset).round() as i32;
    let mut y = work_area.top + offset;
    if height <= work_height {
        let max_y = work_area.bottom - height;
        y = y.clamp(work_area.top, max_y);
    } else {
        y = work_area.top;
    }

    PlacedRect::new(x, y, width, height)
}

/// Placement from the design tokens at monitor DPI `dpi`.
pub fn placement_for(work_area: WorkArea, dpi: u32) -> PlacedRect {
    let (logical_w, logical_h) = logical_size();
    placement_for_size(work_area, dpi, logical_w, logical_h, top_fraction())
}

/// User scale factor clamped to the supported 50%..=200% range.
pub fn clamp_scale_pct(scale_pct: u32) -> u32 {
    scale_pct.clamp(50, 200)
}

/// Token placement at monitor `dpi` with a user size scale (`100` = token
/// size). The scale multiplies the logical size before the DPI conversion,
/// so it composes with per-monitor DPI instead of replacing it.
pub fn placement_for_work_area_scaled(work_area: WorkArea, dpi: u32, scale_pct: u32) -> PlacedRect {
    let factor = clamp_scale_pct(scale_pct) as f32 / 100.0;
    let (logical_w, logical_h) = logical_size();
    placement_for_size(
        work_area,
        dpi,
        logical_w * factor,
        logical_h * factor,
        top_fraction(),
    )
}

/// Resolve a [`MonitorTarget`] against an explicit monitor set.
///
/// Split out from [`placement_for_target_scaled`] so the scale math can be
/// unit-tested with fake monitors on any host. Returns the work area and its
/// monitor DPI.
pub fn resolve_target_monitor(
    target: MonitorTarget,
    cursor: Option<monitor::Point>,
    foreground: Option<monitor::Point>,
    monitors: &[monitor::MonitorInfo],
) -> Option<(WorkArea, u32)> {
    let work_area =
        monitor::resolve_work_area(target, cursor, foreground, monitors).or_else(|| {
            monitors
                .iter()
                .find(|m| m.is_primary)
                .or_else(|| monitors.first())
                .map(|m| m.work_area)
        })?;
    let dpi = monitors
        .iter()
        .find(|m| m.work_area == work_area)
        .map(|m| m.dpi)
        .unwrap_or(96);
    Some((work_area, dpi))
}

/// Placement on `target`'s screen with an explicit monitor set (testable).
pub fn placement_for_target_scaled_with(
    target: MonitorTarget,
    scale_pct: u32,
    cursor: Option<monitor::Point>,
    foreground: Option<monitor::Point>,
    monitors: &[monitor::MonitorInfo],
) -> io::Result<PlacedRect> {
    let (work_area, dpi) = resolve_target_monitor(target, cursor, foreground, monitors)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no monitor available"))?;
    Ok(placement_for_work_area_scaled(work_area, dpi, scale_pct))
}

/// Placement on the [`MonitorTarget`] screen at the user scale percentage.
///
/// `scale_pct` is clamped to `50..=200`. Errors with [`io::ErrorKind::NotFound`]
/// when no monitor exists at all (non-Windows hosts without a live query).
pub fn placement_for_target_scaled(
    target: MonitorTarget,
    scale_pct: u32,
) -> io::Result<PlacedRect> {
    let monitors = monitor::all_monitors();
    if monitors.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no monitor available",
        ));
    }
    placement_for_target_scaled_with(
        target,
        scale_pct,
        monitor::cursor_position(),
        monitor::foreground_origin(),
        &monitors,
    )
}

/// Re-layout after `WM_DPICHANGED`: same rule, new DPI.
///
/// `suggested` is the rect Windows supplied with the message; when it still
/// fits the work area it is honored (only its size is rescales are not
/// needed — the message already carries the new-DPI size), otherwise the
/// token rule is applied at the new DPI. A suggested rect that overflows
/// the work area is clamped rather than discarded, so a monitor change
/// mid-drag never flings the window off-screen.
pub fn on_dpi_changed(suggested: PlacedRect, work_area: WorkArea, new_dpi: u32) -> PlacedRect {
    if suggested.width <= 0 || suggested.height <= 0 {
        return placement_for(work_area, new_dpi);
    }
    clamp_rect(suggested, work_area)
}

/// Re-layout at `new_dpi` after a DPI change (or a monitor move).
pub fn relayout_for_dpi(work_area: WorkArea, new_dpi: u32) -> PlacedRect {
    placement_for(work_area, new_dpi)
}

/// Clamps `rect` inside `work_area` without changing its size (unless the
/// rect is larger than the work area, in which case its origin pins to the
/// work-area origin).
pub fn clamp_rect(rect: PlacedRect, work_area: WorkArea) -> PlacedRect {
    let mut x = rect.x;
    let mut y = rect.y;
    if rect.width <= work_area.width() {
        x = x.clamp(work_area.left, work_area.right - rect.width);
    } else {
        x = work_area.left;
    }
    if rect.height <= work_area.height() {
        y = y.clamp(work_area.top, work_area.bottom - rect.height);
    } else {
        y = work_area.top;
    }
    PlacedRect::new(x, y, rect.width, rect.height)
}

/// Moves `hwnd` to the token placement on `work_area` at `dpi`. Dry-run
/// aware via [`zug_platform::move_window`]. Returns the placed rect.
pub fn place_window_on_monitor(
    hwnd: isize,
    work_area: WorkArea,
    dpi: u32,
) -> io::Result<PlacedRect> {
    let rect = placement_for(work_area, dpi);
    zug_platform::monitor::move_window_physical(hwnd, rect.x, rect.y, rect.width, rect.height)?;
    Ok(rect)
}

/// Moves `hwnd` onto the [`MonitorTarget`] screen and returns the placement.
///
/// Delegates to [`place_on_target_scaled`] at 100% (token size). `Ok(None)`
/// replaces that function's `NotFound` so non-Windows hosts keep working.
pub fn place_on_target(hwnd: isize, target: MonitorTarget) -> io::Result<Option<PlacedRect>> {
    match place_on_target_scaled(hwnd, target, 100) {
        Ok(rect) => Ok(Some(rect)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Moves `hwnd` onto `target`'s screen at `scale_pct` and returns the rect.
///
/// `scale_pct` is clamped to `50..=200`; the rect is computed with the same
/// centering/clamping rule as [`placement_for`], then moved through
/// [`zug_platform::monitor::move_window_physical`] (dry-run aware).
///
/// Every call issues a `SetWindowPos`, even when the window already sits on
/// exactly those bounds. Code on the hotkey show path uses
/// [`place_target_scaled_cached`] instead, which skips the redundant move.
pub fn place_on_target_scaled(
    hwnd: isize,
    target: MonitorTarget,
    scale_pct: u32,
) -> io::Result<PlacedRect> {
    let rect = placement_for_target_scaled(target, scale_pct)?;
    monitor::move_window_physical(hwnd, rect.x, rect.y, rect.width, rect.height)?;
    Ok(rect)
}

/// One placement this process already applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AppliedPlacement {
    target: MonitorTarget,
    scale_pct: u32,
    rect: PlacedRect,
}

/// Remembers the last placement this process applied so the show path can
/// skip a redundant `SetWindowPos` (EVALUATION_VS_RAYCAST.md Track 2, fix 2).
///
/// The cache is only a hint: [`PlacementCache::needs_move`] additionally
/// checks where the window really is, so a user drag (the popup is movable)
/// or a monitor/DPI change still re-pins it. `Default` is "nothing placed
/// yet", which always moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlacementCache {
    last: Option<AppliedPlacement>,
}

impl PlacementCache {
    /// An empty cache: the next placement always moves the window.
    pub fn new() -> Self {
        Self::default()
    }

    /// The bounds this process last applied, if any.
    pub fn last_rect(&self) -> Option<PlacedRect> {
        self.last.map(|applied| applied.rect)
    }

    /// The screen last placed on, if any.
    pub fn last_target(&self) -> Option<MonitorTarget> {
        self.last.map(|applied| applied.target)
    }

    /// Forgets the last placement (e.g. after `WM_DPICHANGED` or a monitor
    /// change), so the next show re-pins the window unconditionally.
    pub fn invalidate(&mut self) {
        self.last = None;
    }

    /// Whether the window has to be moved to reach `desired`.
    ///
    /// Skipping needs all three conditions: this process already applied this
    /// exact target/scale/rect, and the window is verifiably still parked on
    /// it (`live == Some(desired)`). `live == None` means "could not look"
    /// (headless/not Windows), which conservatively moves: a real Win32 call
    /// that is not needed is cheap, a skipped one that was needed is a visible
    /// jump.
    pub fn needs_move(
        &self,
        target: MonitorTarget,
        scale_pct: u32,
        desired: PlacedRect,
        live: Option<PlacedRect>,
    ) -> bool {
        match self.last {
            Some(applied)
                if applied.target == target
                    && applied.scale_pct == clamp_scale_pct(scale_pct)
                    && applied.rect == desired =>
            {
                live != Some(desired)
            }
            _ => true,
        }
    }

    fn remember(&mut self, target: MonitorTarget, scale_pct: u32, rect: PlacedRect) {
        self.last = Some(AppliedPlacement {
            target,
            scale_pct: clamp_scale_pct(scale_pct),
            rect,
        });
    }
}

/// Where `hwnd` currently is, in physical pixels, when that can be queried.
///
/// `None` in dry-run/lab (no OS calls there), for `hwnd == 0`, and on
/// non-Windows hosts. One `GetWindowRect` is far cheaper than the
/// `SetWindowPos` it lets us skip.
fn live_window_rect(hwnd: isize) -> Option<PlacedRect> {
    if hwnd == 0 || zug_platform::dry_run_enabled() {
        return None;
    }
    #[cfg(windows)]
    {
        let rect = zug_platform::window_rect(hwnd)?;
        Some(PlacedRect::new(
            rect.left,
            rect.top,
            rect.width,
            rect.height,
        ))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// [`place_on_target_scaled`], but skips the `SetWindowPos` when the window is
/// already exactly on the desired bounds.
///
/// `Ok(None)` means "no monitor available" (headless host); nothing moved and
/// the cache is untouched. `Err` is a genuine Win32 failure and also leaves
/// the cache untouched, so the next show retries.
pub fn place_target_scaled_cached(
    hwnd: isize,
    target: MonitorTarget,
    scale_pct: u32,
    cache: &mut PlacementCache,
) -> io::Result<Option<PlacedRect>> {
    let rect = match placement_for_target_scaled(target, scale_pct) {
        Ok(rect) => rect,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if cache.needs_move(target, scale_pct, rect, live_window_rect(hwnd)) {
        monitor::move_window_physical(hwnd, rect.x, rect.y, rect.width, rect.height)?;
        cache.remember(target, scale_pct, rect);
    }
    Ok(Some(rect))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zug_platform::monitor::Point;
    use zug_ui::Tokens;

    fn primary_96() -> WorkArea {
        WorkArea::new(0, 0, 1920, 1040)
    }

    #[test]
    fn tokens_drive_size_and_fraction() {
        let tokens = Tokens::get();
        assert_eq!(logical_size(), (750.0, 474.0));
        assert_eq!(logical_size().0, tokens.layout.window_width);
        assert_eq!(logical_size().1, tokens.layout.window_height);
        assert_eq!(top_fraction(), 0.22);
        assert_eq!(physical_size(96), (750, 474));
        assert_eq!(physical_size(192), (1500, 948));
    }

    #[test]
    fn primary_centered_at_22_percent() {
        let rect = placement_for(primary_96(), 96);
        // x = (1920 - 750) / 2 = 585; y = 1040 * 0.22 = 228.8 -> 229.
        assert_eq!(rect, PlacedRect::new(585, 229, 750, 474));
        assert!(rect.is_inside(primary_96()));
    }

    #[test]
    fn secondary_monitor_to_the_right() {
        // 1440x900 at x=1920..3360 (matches fake_windows monitor 1).
        let work = WorkArea::new(1920, 0, 3360, 900);
        let rect = placement_for(work, 96);
        assert_eq!(rect.x, 1920 + (1440 - 750) / 2);
        assert_eq!(rect.x, 2265);
        assert_eq!(rect.y, (900.0_f32 * 0.22_f32).round() as i32);
        assert_eq!(rect.y, 198);
        assert!(rect.is_inside(work));
    }

    #[test]
    fn secondary_monitor_left_of_primary_uses_negative_origin() {
        let work = WorkArea::new(-1440, 0, 0, 900);
        let rect = placement_for(work, 96);
        assert_eq!(rect.x, -1440 + (1440 - 750) / 2);
        assert_eq!(rect.x, -1095);
        assert!(rect.is_inside(work));
    }

    #[test]
    fn bottom_taskbar_excluded_from_center() {
        // Full 1920x1080 with a 40px taskbar: work height 1040, origin 0.
        let work = WorkArea::new(0, 0, 1920, 1040);
        let rect = placement_for(work, 96);
        // Center of the work area, not the full monitor.
        assert_eq!(rect.x, 585);
        assert_eq!(rect.bottom(), 229 + 474);
        assert!(rect.bottom() <= 1040);
    }

    #[test]
    fn top_taskbar_shifts_window_down() {
        // Top taskbar 40px: work starts at y=40, still 22% of work height.
        let work = WorkArea::new(0, 40, 1920, 1080);
        let rect = placement_for(work, 96);
        let work_h = work.height(); // 1040
        assert_eq!(rect.y, 40 + (work_h as f32 * 0.22).round() as i32);
        assert!(rect.y >= 40);
        assert!(rect.is_inside(work));
    }

    #[test]
    fn left_taskbar_shifts_window_right() {
        let work = WorkArea::new(48, 0, 1920, 1080);
        let rect = placement_for(work, 96);
        assert_eq!(rect.x, 48 + (1872 - 750) / 2);
        assert_eq!(rect.x, 609);
        assert!(rect.is_inside(work));
    }

    #[test]
    fn right_taskbar_keeps_origin_but_shrinks_center() {
        let work = WorkArea::new(0, 0, 1872, 1080);
        let rect = placement_for(work, 96);
        assert_eq!(rect.x, (1872 - 750) / 2);
        assert_eq!(rect.x, 561);
        assert!(rect.is_inside(work));
    }

    #[test]
    fn high_dpi_scales_size_but_stays_centered() {
        let work = primary_96();
        let at_150 = placement_for(work, 144); // 150%
        let at_200 = placement_for(work, 192); // 200%
        assert_eq!((at_150.width, at_150.height), (1125, 711));
        assert_eq!((at_200.width, at_200.height), (1500, 948));
        // Centered within 1px (odd widths cannot be exactly centered).
        for rect in [at_150, at_200] {
            let center = work.left + work.width() / 2;
            let rect_center = rect.x + rect.width / 2;
            assert!(
                (rect_center - center).abs() <= 1,
                "centered at {rect:?}: rect_center={rect_center} center={center}"
            );
            assert!(rect.is_inside(work), "inside at {rect:?}");
        }
    }

    #[test]
    fn mixed_dpi_secondary_monitor() {
        // 200% secondary next to 100% primary.
        let primary = placement_for(primary_96(), 96);
        let secondary = placement_for(WorkArea::new(1920, 0, 3360, 900), 192);
        assert_eq!((primary.width, primary.height), (750, 474));
        assert_eq!((secondary.width, secondary.height), (1500, 948));
        // Secondary window (1500 wide) in 1440-wide work area clamps to left.
        assert_eq!(secondary.x, 1920);
        assert_eq!(secondary.y, 0, "taller than work area clamps to top");
    }

    #[test]
    fn window_wider_than_work_area_clamps_to_left() {
        let narrow = WorkArea::new(100, 50, 500, 600); // 400 wide
        let rect = placement_for_size(narrow, 96, 750.0, 474.0, 0.22);
        assert_eq!(rect.x, 100);
        assert_eq!(rect.width, 750);
        // Height fits the 550px work area, but 22% from the top would put
        // the bottom at 171 + 474 = 645 > 600, so it clamps to the bottom:
        // y = 600 - 474 = 126.
        assert_eq!(rect.y, 600 - 474);
        assert_eq!(rect.y, 126);
        assert!(rect.y >= 50 && rect.bottom() <= 600);
    }

    #[test]
    fn window_taller_than_work_area_clamps_to_top() {
        let short = WorkArea::new(0, 0, 1920, 300);
        let rect = placement_for(short, 96);
        assert_eq!(rect.y, 0);
        assert_eq!(rect.height, 474);
    }

    #[test]
    fn zero_dpi_falls_back_to_100_percent() {
        assert_eq!(
            placement_for(primary_96(), 0),
            placement_for(primary_96(), 96)
        );
    }

    #[test]
    fn clamp_rect_pins_overflowing_rects_inside() {
        let work = primary_96();
        let floating = PlacedRect::new(1800, 900, 750, 474);
        let clamped = clamp_rect(floating, work);
        assert_eq!(clamped.right(), work.right);
        assert_eq!(clamped.bottom(), work.bottom);
        assert!(clamped.is_inside(work));
        let negative = PlacedRect::new(-500, -100, 750, 474);
        let clamped = clamp_rect(negative, work);
        assert_eq!((clamped.x, clamped.y), (0, 0));
        // Oversize rect pins the origin, keeps its size.
        let oversize = PlacedRect::new(10, 10, 3000, 2000);
        let clamped = clamp_rect(oversize, work);
        assert_eq!(
            (clamped.x, clamped.y, clamped.width, clamped.height),
            (0, 0, 3000, 2000)
        );
    }

    #[test]
    fn dpi_changed_relayouts_at_new_dpi() {
        let work = primary_96();
        let at_96 = placement_for(work, 96);
        let at_192 = relayout_for_dpi(work, 192);
        assert_eq!((at_96.width, at_96.height), (750, 474));
        assert_eq!((at_192.width, at_192.height), (1500, 948));
        // Both centered on the same work area.
        assert_eq!(at_96.x + at_96.width / 2, at_192.x + at_192.width / 2);
        assert!(at_192.is_inside(work));
    }

    #[test]
    fn wm_dpichanged_honors_fitting_suggested_and_clamps_overflow() {
        let work = primary_96();
        // Windows already computed a good rect at 150%: keep its origin.
        let suggested = PlacedRect::new(400, 200, 1125, 711);
        assert_eq!(on_dpi_changed(suggested, work, 144), suggested);
        // A suggested rect off-screen gets clamped.
        let off = PlacedRect::new(-100, 900, 750, 474);
        let clamped = on_dpi_changed(off, work, 96);
        assert!(clamped.is_inside(work));
        // A suggested rect larger than the work area pins to the origin.
        let huge = PlacedRect::new(50, 50, 2500, 1500);
        assert_eq!(on_dpi_changed(huge, work, 96).x, 0);
        // Empty suggested falls back to the token rule.
        assert_eq!(
            on_dpi_changed(PlacedRect::new(0, 0, 0, 0), work, 96),
            placement_for(work, 96)
        );
    }

    #[test]
    fn every_monitor_and_dpi_keeps_window_inside_when_it_fits() {
        let works = [
            WorkArea::new(0, 0, 1920, 1040),       // primary, bottom taskbar
            WorkArea::new(1920, 0, 3360, 900),     // secondary right
            WorkArea::new(-1440, 0, 0, 900),       // secondary left
            WorkArea::new(0, 0, 2560, 1440),       // large primary, no taskbar
            WorkArea::new(48, 0, 1920, 1080),      // left taskbar
            WorkArea::new(0, 40, 1920, 1080),      // top taskbar
            WorkArea::new(0, 0, 1872, 1080),       // right taskbar
            WorkArea::new(1920, -100, 3840, 1080), // secondary above origin
        ];
        for work in works {
            for &dpi in &[96u32, 120, 144, 192] {
                let rect = placement_for(work, dpi);
                let (w, h) = physical_size(dpi);
                let fits = w <= work.width() && h <= work.height();
                if fits {
                    assert!(rect.is_inside(work), "dpi {dpi} on {work:?} -> {rect:?}");
                    let center = work.left + work.width() / 2;
                    let rect_center = rect.x + rect.width / 2;
                    assert!(
                        (rect_center - center).abs() <= 1,
                        "centered dpi {dpi} on {work:?}: rect_center={rect_center} center={center}"
                    );
                } else {
                    // Oversize pins to the work origin at least.
                    assert_eq!(rect.x, work.left, "dpi {dpi} on {work:?}");
                    assert_eq!(rect.y, work.top, "dpi {dpi} on {work:?}");
                }
            }
        }
    }

    #[test]
    fn target_resolution_picks_the_right_work_area() {
        // Fake monitors mirroring the lab fixture layout (two monitors).
        let monitors = [
            monitor::MonitorInfo::fake(WorkArea::new(0, 0, 1920, 1040), true, 96),
            monitor::MonitorInfo::fake(WorkArea::new(1920, 0, 3360, 900), false, 144),
        ];
        // Cursor on the 150% secondary places with the secondary DPI.
        let area = monitor::resolve_work_area(
            MonitorTarget::Cursor,
            Some(Point::new(2000, 100)),
            None,
            &monitors,
        )
        .expect("secondary cursor");
        let rect = placement_for(area, 144);
        assert!(rect.is_inside(area));
        // 150% of 750 is 1125 wide: (1440 - 1125) / 2 = 157 from the left.
        assert_eq!(rect.x, 1920 + (1440 - 1125) / 2);
        assert_eq!(rect.x, 2077);
        // Active window wins over cursor.
        let area = monitor::resolve_work_area(
            MonitorTarget::ActiveWindow,
            Some(Point::new(100, 100)),
            Some(Point::new(2500, 100)),
            &monitors,
        )
        .expect("foreground wins");
        assert_eq!(area.left, 1920);
    }

    #[test]
    fn dry_run_placement_records_set_window_pos() {
        let _guard = crate::lab::lab_test_guard();
        // `zug_platform::LAB_SWITCH` is crate-private, so this test serializes
        // only against its own process: no other placement test toggles lab
        // mode, and the flag is restored before returning.
        struct RestoreLab(bool);
        impl Drop for RestoreLab {
            fn drop(&mut self) {
                zug_platform::set_lab_mode(self.0);
            }
        }
        let _restore = RestoreLab(false);
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        // Must be called with a real-enough hwnd value; dry-run never touches
        // Win32, so any int is safe here.
        let rect =
            place_window_on_monitor(0xBEEF, primary_96(), 96).expect("dry-run placement succeeds");
        assert_eq!(rect, PlacedRect::new(585, 229, 750, 474));
        let entries = zug_platform::log().entries();
        assert!(
            entries.iter().any(|e| e.api == "SetWindowPos"
                && e.detail.contains("0xBEEF")
                && e.detail.contains("x=585")
                && e.detail.contains("y=229")),
            "dry-run log must show the placement: {entries:?}"
        );
        zug_platform::log().clear();
        zug_platform::set_lab_mode(false);
    }

    #[test]
    fn scale_percent_clamps_and_scales_token_size() {
        let work = primary_96();
        // 100% is exactly the token placement.
        assert_eq!(
            placement_for_work_area_scaled(work, 96, 100),
            placement_for(work, 96)
        );
        // 150%: 750x474 -> 1125x711, still centered at 22%.
        let at_150 = placement_for_work_area_scaled(work, 96, 150);
        assert_eq!((at_150.width, at_150.height), (1125, 711));
        assert_eq!(at_150.x, (1920 - 1125) / 2);
        assert!(at_150.is_inside(work));
        // Clamp: 10% -> 50%, 400% -> 200%.
        assert_eq!(clamp_scale_pct(10), 50);
        assert_eq!(clamp_scale_pct(400), 200);
        assert_eq!(clamp_scale_pct(125), 125);
        let at_50 = placement_for_work_area_scaled(work, 96, 10);
        assert_eq!((at_50.width, at_50.height), (375, 237));
        let at_200 = placement_for_work_area_scaled(work, 96, 400);
        assert_eq!((at_200.width, at_200.height), (1500, 948));
        // Scale composes with DPI: 150% scale on a 150% monitor means
        // 750*1.5 = 1125 logical -> 1688 physical, 474*1.5 = 711 -> 1067.
        let mixed = placement_for_work_area_scaled(WorkArea::new(1920, 0, 3360, 900), 144, 150);
        assert_eq!((mixed.width, mixed.height), (1688, 1067));
        assert_eq!(mixed.x, 1920, "wider than work area pins to left");
        assert_eq!(mixed.y, 0, "taller than work area pins to top");
    }

    #[test]
    fn target_scaled_placement_uses_target_monitor_and_scale() {
        let monitors = [
            monitor::MonitorInfo::fake(WorkArea::new(0, 0, 1920, 1040), true, 96),
            monitor::MonitorInfo::fake(WorkArea::new(1920, 0, 3360, 900), false, 96),
        ];
        // Cursor on the secondary, 120%: 750 -> 900 wide, 474 -> 569 tall.
        let rect = placement_for_target_scaled_with(
            MonitorTarget::Cursor,
            120,
            Some(Point::new(2500, 300)),
            None,
            &monitors,
        )
        .expect("secondary target resolves");
        assert_eq!((rect.width, rect.height), (900, 569));
        assert_eq!(rect.x, 1920 + (1440 - 900) / 2);
        assert!(rect.is_inside(WorkArea::new(1920, 0, 3360, 900)));
        // Primary target at 100% matches the plain token placement.
        let rect = placement_for_target_scaled_with(
            MonitorTarget::Primary,
            100,
            Some(Point::new(2500, 300)),
            None,
            &monitors,
        )
        .expect("primary target resolves");
        assert_eq!(rect, placement_for(primary_96(), 96));
        // No monitors at all is NotFound.
        let error = placement_for_target_scaled_with(MonitorTarget::Primary, 100, None, None, &[])
            .expect_err("no monitors is an error");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn place_on_target_delegates_at_100_percent() {
        let _guard = crate::lab::lab_test_guard();
        struct RestoreLab(bool);
        impl Drop for RestoreLab {
            fn drop(&mut self) {
                zug_platform::set_lab_mode(self.0);
            }
        }
        let _restore = RestoreLab(false);
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        // `place_on_target` delegates to `place_on_target_scaled(…, 100)` and
        // keeps its old contract: `Ok(None)` (never `NotFound`) when the host
        // has no monitors, otherwise the 100%-scale placement of the primary
        // work area. Lab mode keeps the fake hwnd away from Win32.
        let primary = {
            let monitors = monitor::all_monitors();
            monitors
                .iter()
                .find(|m| m.is_primary)
                .or_else(|| monitors.first())
                .copied()
        };
        let result = place_on_target(0xDEAD, MonitorTarget::Primary);
        match (result, primary) {
            (Ok(Some(rect)), Some(primary)) => assert_eq!(
                rect,
                placement_for_work_area_scaled(primary.work_area, primary.dpi, 100),
                "place_on_target must equal the 100% scaled placement"
            ),
            (Ok(None), None) => {}
            (other, primary) => {
                panic!("unexpected place_on_target result {other:?} for {primary:?}")
            }
        }
        zug_platform::log().clear();
        zug_platform::set_lab_mode(false);
    }

    #[test]
    fn place_on_target_scaled_moves_at_the_scaled_size() {
        let _guard = crate::lab::lab_test_guard();
        struct RestoreLab(bool);
        impl Drop for RestoreLab {
            fn drop(&mut self) {
                zug_platform::set_lab_mode(self.0);
            }
        }
        let _restore = RestoreLab(false);
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        // Lab mode records SetWindowPos and never calls Win32, so the fake
        // hwnd is safe. `place_on_target_scaled` queries live monitors, so
        // assert the rect against whatever this host reports.
        let result = place_on_target_scaled(0xC0DE, MonitorTarget::Primary, 150);
        match result {
            Ok(rect) => {
                let primary = {
                    let monitors = monitor::all_monitors();
                    monitors
                        .iter()
                        .find(|m| m.is_primary)
                        .or_else(|| monitors.first())
                        .copied()
                }
                .expect("a resolved rect means a monitor exists");
                assert_eq!(
                    rect,
                    placement_for_work_area_scaled(primary.work_area, primary.dpi, 150)
                );
                let entries = zug_platform::log().entries();
                assert!(
                    entries
                        .iter()
                        .any(|e| e.api == "SetWindowPos" && e.detail.contains("0xC0DE")),
                    "dry-run log must show the scaled move: {entries:?}"
                );
            }
            Err(error) => assert_eq!(error.kind(), io::ErrorKind::NotFound),
        }
        zug_platform::log().clear();
        zug_platform::set_lab_mode(false);
    }

    #[test]
    fn wm_dpichanged_constant_matches_win32() {
        assert_eq!(WM_DPICHANGED, 0x02E0);
    }

    #[test]
    fn placement_cache_skips_only_a_verified_unchanged_placement() {
        let work = primary_96();
        let desired = placement_for(work, 96);
        let mut cache = PlacementCache::new();
        // Nothing placed yet: always move.
        assert_eq!(cache.last_rect(), None);
        assert!(cache.needs_move(MonitorTarget::Cursor, 100, desired, Some(desired)));
        // Record the placement the way `place_target_scaled_cached` does.
        cache.remember(MonitorTarget::Cursor, 100, desired);
        assert_eq!(cache.last_rect(), Some(desired));
        assert_eq!(cache.last_target(), Some(MonitorTarget::Cursor));
        // Same target/scale/rect and the window really is there: skip.
        assert!(!cache.needs_move(MonitorTarget::Cursor, 100, desired, Some(desired)));
        // A different screen, scale or rect always moves.
        assert!(cache.needs_move(MonitorTarget::Primary, 100, desired, Some(desired)));
        assert!(cache.needs_move(MonitorTarget::Cursor, 150, desired, Some(desired)));
        let moved = PlacedRect::new(desired.x + 40, desired.y, desired.width, desired.height);
        assert!(cache.needs_move(MonitorTarget::Cursor, 100, moved, Some(moved)));
        // The user dragged the popup: re-pin it.
        assert!(cache.needs_move(
            MonitorTarget::Cursor,
            100,
            desired,
            Some(PlacedRect::new(10, 10, desired.width, desired.height))
        ));
        // Could not look on this host (headless / dry-run / not Windows):
        // conservatively move instead of trusting a stale cache.
        assert!(cache.needs_move(MonitorTarget::Cursor, 100, desired, None));
        // The scale is clamped when recorded, so 10% and 50% share a key.
        cache.remember(MonitorTarget::Cursor, 10, desired);
        assert!(!cache.needs_move(MonitorTarget::Cursor, 50, desired, Some(desired)));
        // Invalidate forgets everything.
        cache.invalidate();
        assert_eq!(cache.last_rect(), None);
        assert!(cache.needs_move(MonitorTarget::Cursor, 50, desired, Some(desired)));
    }

    #[test]
    fn cached_placement_always_moves_in_dry_run() {
        let _guard = crate::lab::lab_test_guard();
        struct RestoreLab(bool);
        impl Drop for RestoreLab {
            fn drop(&mut self) {
                zug_platform::set_lab_mode(self.0);
            }
        }
        let _restore = RestoreLab(false);
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let mut cache = PlacementCache::new();
        // Dry-run cannot read the live window rect, so every show records the
        // move: the lab log keeps one SetWindowPos per show and the dry-run
        // evidence contract is unchanged.
        let first = place_target_scaled_cached(0xBEEF, MonitorTarget::Primary, 100, &mut cache)
            .expect("dry-run placement succeeds")
            .expect("a monitor is available");
        assert_eq!(cache.last_rect(), Some(first));
        let second = place_target_scaled_cached(0xBEEF, MonitorTarget::Primary, 100, &mut cache)
            .expect("dry-run placement succeeds")
            .expect("a monitor is available");
        assert_eq!(first, second);
        let moves = zug_platform::log()
            .entries()
            .iter()
            .filter(|entry| entry.api == "SetWindowPos")
            .count();
        assert_eq!(moves, 2, "dry-run never skips the move: {moves}");
        zug_platform::log().clear();
        zug_platform::set_lab_mode(false);
    }
}
