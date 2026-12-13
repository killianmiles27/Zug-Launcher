//! Core geometry and window types for `zug-wm` (WIN-01…07, WIN-17).
//!
//! Everything in this crate is split into a **pure planner** (this module
//! plus [`crate::planner`], runnable on any host over injected fixtures)
//! and **executors** ([`crate::commands`], [`crate::switcher`],
//! [`crate::win32`]) that commit the planned rectangle through Win32.
//! Executors gate every side effect behind
//! `zug_platform::skip_if_dry_run` and record executed calls through
//! `zug_platform::applied()`, so unit tests and lab runs never touch a
//! real window (AGENTS.md §2.4).

use serde::{Deserialize, Serialize};

/// One monitor's work area: `rcWork` from `GetMonitorInfoW` (full monitor
/// minus taskbar), never `rcMonitor`.
///
/// Coordinates are virtual-desktop physical pixels and may be negative
/// (a monitor left of the primary). Width/height are extents, not the
/// right/bottom edges: `right() == left + width`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MonitorWorkArea {
    /// Left edge in virtual-desktop pixels.
    pub left: i32,
    /// Top edge in virtual-desktop pixels.
    pub top: i32,
    /// Width in physical pixels.
    pub width: i32,
    /// Height in physical pixels.
    pub height: i32,
    /// Effective DPI (`GetDpiForMonitor`), `96` at 100%.
    pub dpi: u32,
    /// Full monitor rectangle (`rcMonitor`, includes taskbar area).
    /// Fullscreen targets use this; everything else uses the work area.
    pub full_rect: WindowRect,
}

impl MonitorWorkArea {
    /// Work area with the full rect defaulting to the work rect itself
    /// (sufficient for every layout except fullscreen).
    pub fn new(left: i32, top: i32, width: i32, height: i32) -> Self {
        Self::with_dpi(left, top, width, height, 96)
    }

    /// Work area at an explicit DPI.
    pub fn with_dpi(left: i32, top: i32, width: i32, height: i32, dpi: u32) -> Self {
        let dpi = if dpi == 0 { 96 } else { dpi };
        let work = WindowRect::new(left, top, width, height);
        Self {
            left,
            top,
            width,
            height,
            dpi,
            full_rect: work,
        }
    }

    /// Work area plus an explicit fullscreen rect (`rcMonitor`).
    pub fn with_full_rect(mut self, full_rect: WindowRect) -> Self {
        self.full_rect = full_rect;
        self
    }

    /// Right edge, one past the last pixel (inclusive-exclusive, like Win32).
    pub fn right(&self) -> i32 {
        self.left + self.width
    }

    /// Bottom edge, one past the last pixel (inclusive-exclusive).
    pub fn bottom(&self) -> i32 {
        self.top + self.height
    }

    /// Whether the area has a usable size.
    pub fn is_empty(&self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    /// Whether `point` lies inside the work area.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right() && y >= self.top && y < self.bottom()
    }

    /// Whether the window origin `(x, y)` lies inside this work area.
    pub fn contains_origin(&self, x: i32, y: i32) -> bool {
        self.contains(x, y)
    }

    /// Horizontal centre in virtual-desktop pixels.
    pub fn center_x(&self) -> i32 {
        self.left + self.width / 2
    }

    /// Vertical centre in virtual-desktop pixels.
    pub fn center_y(&self) -> i32 {
        self.top + self.height / 2
    }

    /// The work area as a [`WindowRect`].
    pub fn rect(&self) -> WindowRect {
        WindowRect::new(self.left, self.top, self.width, self.height)
    }
}

impl From<zug_platform::monitor::WorkArea> for MonitorWorkArea {
    /// Bridges the platform `WorkArea` (`rcWork`) into this crate's type.
    ///
    /// This conversion is **lossy**: `WorkArea` carries neither the DPI
    /// nor `rcMonitor`, so both default to 96 and the work rect. Prefer
    /// [`From<zug_platform::monitor::MonitorInfo>`] wherever the live
    /// monitor list is available — that is the one that keeps per-monitor
    /// DPI scaling and fullscreen targets correct.
    fn from(area: zug_platform::monitor::WorkArea) -> Self {
        Self::with_dpi(area.left, area.top, area.width(), area.height(), 96)
    }
}

impl From<zug_platform::monitor::MonitorInfo> for MonitorWorkArea {
    /// Bridges a full platform [`MonitorInfo`](zug_platform::monitor::MonitorInfo)
    /// (`rcWork` + `rcMonitor` + effective DPI + `HMONITOR`).
    ///
    /// Live monitors keep their real DPI (so `map_rect_with_dpi` engages
    /// across mixed-DPI setups) and their full monitor rect (so a
    /// fullscreen target covers the taskbar strip too).
    fn from(info: zug_platform::monitor::MonitorInfo) -> Self {
        Self::from(&info)
    }
}

impl From<&zug_platform::monitor::MonitorInfo> for MonitorWorkArea {
    /// Borrowed form of [`From<zug_platform::monitor::MonitorInfo>`], for
    /// mapping over an already-enumerated monitor slice.
    fn from(info: &zug_platform::monitor::MonitorInfo) -> Self {
        let work = info.work_area;
        let full = info.monitor_rect;
        Self::with_dpi(work.left, work.top, work.width(), work.height(), info.dpi).with_full_rect(
            WindowRect::new(full.left, full.top, full.width(), full.height()),
        )
    }
}

/// A desktop rectangle in physical virtual-desktop pixels.
///
/// `width`/`height` are extents. This is both the shape the planner
/// returns (the *visible* target) and the shape injected window
/// fixtures carry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WindowRect {
    /// Left edge in virtual-desktop pixels.
    pub left: i32,
    /// Top edge in virtual-desktop pixels.
    pub top: i32,
    /// Width in physical pixels.
    pub width: i32,
    /// Height in physical pixels.
    pub height: i32,
}

impl WindowRect {
    /// Builds a rect from origin and size.
    pub fn new(left: i32, top: i32, width: i32, height: i32) -> Self {
        Self {
            left,
            top,
            width,
            height,
        }
    }

    /// Right edge, one past the last pixel (inclusive-exclusive, like Win32).
    pub fn right(&self) -> i32 {
        self.left + self.width
    }

    /// Bottom edge, one past the last pixel (inclusive-exclusive).
    pub fn bottom(&self) -> i32 {
        self.top + self.height
    }

    /// Horizontal centre in virtual-desktop pixels.
    pub fn center_x(&self) -> i32 {
        self.left + self.width / 2
    }

    /// Vertical centre in virtual-desktop pixels.
    pub fn center_y(&self) -> i32 {
        self.top + self.height / 2
    }

    /// Whether the rect has a usable size.
    pub fn is_empty(&self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    /// Whether two rects cover exactly the same pixels.
    pub fn nearly_equals(&self, other: &Self, tolerance: i32) -> bool {
        (self.left - other.left).abs() <= tolerance
            && (self.top - other.top).abs() <= tolerance
            && (self.width - other.width).abs() <= tolerance
            && (self.height - other.height).abs() <= tolerance
    }
}

/// The invisible-border compensation for one window (spec: "cancel
/// invisible borders").
///
/// Windows render invisible shadow borders that `GetWindowRect` reports
/// but the user does not see. `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)`
/// reports the *visible* frame; the difference is this inset. A planner
/// target is a visible rect; the `SetWindowPos` call must expand by the
/// inset or the visible window ends up inset from the snapped edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FrameInset {
    /// Invisible pixels on the left.
    pub left: i32,
    /// Invisible pixels on the top.
    pub top: i32,
    /// Invisible pixels on the right.
    pub right: i32,
    /// Invisible pixels on the bottom.
    pub bottom: i32,
}

impl FrameInset {
    /// No invisible borders (typical for borderless windows).
    pub fn zero() -> Self {
        Self::default()
    }

    /// Whether there is nothing to compensate.
    pub fn is_zero(&self) -> bool {
        *self == Self::default()
    }

    /// Total invisible horizontal pixels.
    pub fn horizontal(&self) -> i32 {
        self.left + self.right
    }

    /// Total invisible vertical pixels.
    pub fn vertical(&self) -> i32 {
        self.top + self.bottom
    }
}

/// Derives the [`FrameInset`] from the `GetWindowRect` rect and the
/// `DWMWA_EXTENDED_FRAME_BOUNDS` rect of one window.
///
/// Components are clamped at zero: a frame that extends *outside* the
/// outer rect is a shadow, not an invisible border, and must not shrink
/// the compensation.
pub fn frame_inset(window_rect: WindowRect, extended_frame: WindowRect) -> FrameInset {
    FrameInset {
        left: (extended_frame.left - window_rect.left).max(0),
        top: (extended_frame.top - window_rect.top).max(0),
        right: (window_rect.right() - extended_frame.right()).max(0),
        bottom: (window_rect.bottom() - extended_frame.bottom()).max(0),
    }
}

/// One `SetWindowPos` placement after border compensation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Placement {
    /// `x` argument for `SetWindowPos`.
    pub x: i32,
    /// `y` argument for `SetWindowPos`.
    pub y: i32,
    /// `cx` argument for `SetWindowPos`.
    pub width: i32,
    /// `cy` argument for `SetWindowPos`.
    pub height: i32,
}

/// Expands a visible planner target into the `SetWindowPos` placement
/// that makes the *visible* window land exactly on `target`.
pub fn compensate(target: WindowRect, inset: FrameInset) -> Placement {
    Placement {
        x: target.left - inset.left,
        y: target.top - inset.top,
        width: target.width + inset.left + inset.right,
        height: target.height + inset.top + inset.bottom,
    }
}

/// Screen and window gaps (WIN-12).
///
/// * `screen_gap` is the distance between a window edge and the
///   work-area edge (taskbar-aware: measured from `rcWork`, never
///   `rcMonitor`).
/// * `window_gap` is the distance between two adjacent tiled
///   windows; a tile is inset by `window_gap / 2` on each side so
///   two neighbours share exactly `window_gap` pixels (see
///   `crate::planner::apply_gaps`).
///
/// Both are clamped to `0..=WmGaps::MAX` by [`WmGaps::clamped`];
/// negative values never shrink a rect. The default is zero gaps
/// (the pre-WIN-12 behaviour), so existing plans are unchanged
/// until settings are configured.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WmGaps {
    /// Distance from the work-area edge to the window edge (px).
    pub screen_gap: i32,
    /// Distance between two adjacent tiled windows (px).
    pub window_gap: i32,
}

impl WmGaps {
    /// Largest gap kept before clamping (px). Arbitrary absurd
    /// values (e.g. a corrupt settings file) must not collapse a
    /// tile to nothing.
    pub const MAX: i32 = 64;

    /// Builds gaps from raw pixel values.
    pub fn new(screen_gap: i32, window_gap: i32) -> Self {
        Self {
            screen_gap,
            window_gap,
        }
    }

    /// Zero gaps: the layout fills the work area edge to edge.
    pub fn zero() -> Self {
        Self::default()
    }

    /// Whether both gaps are zero.
    pub fn is_zero(&self) -> bool {
        self.screen_gap == 0 && self.window_gap == 0
    }

    /// Clamps both gaps into `0..=MAX`.
    pub fn clamped(&self) -> Self {
        Self {
            screen_gap: self.screen_gap.clamp(0, Self::MAX),
            window_gap: self.window_gap.clamp(0, Self::MAX),
        }
    }

    /// Half of `window_gap` per tile side (integer, rounds down).
    /// Two adjacent tiles share exactly `window_gap` pixels
    /// because each contributes one half on the shared edge.
    pub fn window_half(&self) -> i32 {
        self.clamped().window_gap / 2
    }

    /// Inset on the side facing the screen edge (outer):
    /// `screen_gap`.
    pub fn outer_inset(&self) -> i32 {
        self.clamped().screen_gap
    }

    /// Inset on a side facing a neighbour (inner):
    /// `window_gap / 2`.
    pub fn inner_inset(&self) -> i32 {
        self.window_half()
    }

    /// Legacy single inset (outer edge): same as
    /// [`WmGaps::outer_inset`]. Prefer the monitor-aware
    /// [`crate::planner::apply_gaps`], which insets the outer
    /// sides by `screen_gap` and the inner sides by
    /// `window_gap / 2`.
    pub fn tile_inset(&self) -> i32 {
        self.outer_inset()
    }
}

/// One top-level window as the switcher and planner see it.
///
/// Read-only snapshot: HWND facts plus every flag the filter needs.
/// Injected fixtures populate it directly (see
/// [`DesktopWindow::fixture`]); live enumeration is in [`crate::win32`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DesktopWindow {
    /// Window handle (`HWND as isize`); `0` marks an invalid handle.
    pub hwnd: isize,
    /// Window title (`GetWindowTextW`).
    pub title: String,
    /// Owning app/process display name (`Arc`, `Notepad++`, …).
    pub app: String,
    /// Owning process id, `0` when unknown (fixtures).
    pub pid: u32,
    /// Desktop bounds in physical pixels (`GetWindowRect`).
    pub rect: WindowRect,
    /// Whether the window is visible (`IsWindowVisible`).
    pub visible: bool,
    /// Whether DWM reports it cloaked (`DWMWA_CLOAKED != 0`).
    pub cloaked: bool,
    /// Whether it carries `WS_EX_TOOLWINDOW`.
    pub is_toolwindow: bool,
    /// Whether it has an owner window (`GetWindow(GW_OWNER) != NULL`).
    pub has_owner: bool,
    /// Whether it is minimized (`IsIconic`).
    pub is_minimized: bool,
    /// Whether it is maximized (`IsZoomed`).
    pub is_maximized: bool,
    /// Index of the monitor the window sits on (0 = primary fixture).
    pub monitor_index: usize,
    /// Most-recently-used rank among switcher results (`0` = most recent).
    pub mru_rank: usize,
}

impl DesktopWindow {
    /// Builds a plain visible top-level window fixture.
    pub fn fixture(
        hwnd: isize,
        title: impl Into<String>,
        app: impl Into<String>,
        rect: WindowRect,
    ) -> Self {
        Self {
            hwnd,
            title: title.into(),
            app: app.into(),
            pid: 0,
            rect,
            visible: true,
            cloaked: false,
            is_toolwindow: false,
            has_owner: false,
            is_minimized: false,
            is_maximized: false,
            monitor_index: 0,
            mru_rank: 0,
        }
    }

    /// The WIN-17 real-window test: visible, not cloaked, no
    /// `WS_EX_TOOLWINDOW`, no owner, valid handle (spec WIN-17).
    pub fn is_real_window(&self) -> bool {
        self.hwnd != 0 && self.visible && !self.cloaked && !self.is_toolwindow && !self.has_owner
    }

    /// Which monitor (by index) contains the window origin, if the
    /// monitors are supplied.
    pub fn monitor_index_of(&self, monitors: &[MonitorWorkArea]) -> Option<usize> {
        monitors
            .iter()
            .position(|monitor| monitor.contains_origin(self.rect.left, self.rect.top))
    }
}

/// `WS_EX_TOOLWINDOW` mirror for tests and the live enumerator.
pub const WS_EX_TOOLWINDOW: i64 = 0x0000_0080;
/// `SW_RESTORE` mirror (`ShowWindow` command).
pub const SW_RESTORE: i32 = 9;
/// `SW_MINIMIZE` mirror (`ShowWindow` command).
pub const SW_MINIMIZE: i32 = 6;
/// `SW_MAXIMIZE` mirror (`ShowWindow` command).
pub const SW_MAXIMIZE: i32 = 3;
/// `SW_HIDE` mirror (`ShowWindow` command, minimize-to-tray).
pub const SW_HIDE: i32 = 0;
/// `SW_SHOWMAXIMIZED` mirror.
pub const SW_SHOWMAXIMIZED: i32 = 2;
/// `WS_EX_LAYERED` mirror (WIN-19 transparency: windows that carry
/// it accept `SetLayeredWindowAttributes`).
pub const WS_EX_LAYERED: i64 = 0x0008_0000;
/// `LWA_ALPHA` mirror (`SetLayeredWindowAttributes` flag: the
/// alpha channel scales the window opacity).
pub const LWA_ALPHA: u32 = 2;
/// `HWND_TOPMOST` as an `isize` mirror (always-on-top insert-after).
pub const HWND_TOPMOST_VAL: isize = -1;
/// `HWND_NOTOPMOST` as an `isize` mirror.
pub const HWND_NOTOPMOST_VAL: isize = -2;
/// Opaque alpha for `SetLayeredWindowAttributes` (window fully visible).
pub const ALPHA_OPAQUE: u8 = 255;

/// A window action outcome shared by the layout and switcher executors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplyOutcome {
    /// Human-readable name of the committed API (`SetWindowPos`, …).
    pub api: String,
    /// Exact argument string, in the shape the real call uses.
    pub detail: String,
    /// Whether this was recorded as a dry-run instead of executed.
    pub dry_run: bool,
    /// Visible target rect this action moved the window to, if any.
    pub target: Option<WindowRect>,
}

impl ApplyOutcome {
    /// A dry-run record (no real call was made).
    pub fn dry_run(api: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            api: api.into(),
            detail: detail.into(),
            dry_run: true,
            target: None,
        }
    }

    /// An executed record (the Win32 call ran and was logged via `applied()`).
    pub fn applied(api: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            api: api.into(),
            detail: detail.into(),
            dry_run: false,
            target: None,
        }
    }

    /// Attaches the visible target rect.
    pub fn with_target(mut self, target: WindowRect) -> Self {
        self.target = Some(target);
        self
    }
}

impl std::fmt::Display for ApplyOutcome {
    /// The assertion line, matching `zug_platform::SideEffect` display.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.api, self.detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_area_edges_and_contains() {
        let monitor = MonitorWorkArea::new(-1440, 0, 1440, 900);
        assert_eq!(monitor.right(), 0);
        assert_eq!(monitor.bottom(), 900);
        assert!(!monitor.is_empty());
        assert!(monitor.contains(-1, 0));
        assert!(!monitor.contains(0, 0));
        assert!(monitor.contains_origin(-1440, 0));
        assert!(MonitorWorkArea::new(0, 0, 0, 10).is_empty());
        // Fullscreen rect defaults to the work rect.
        assert_eq!(monitor.full_rect, WindowRect::new(-1440, 0, 1440, 900));
        // Zero DPI falls back to 96.
        assert_eq!(MonitorWorkArea::with_dpi(0, 0, 10, 10, 0).dpi, 96);
    }

    #[test]
    fn window_rect_centre_and_nearly_equals() {
        let rect = WindowRect::new(10, 20, 100, 50);
        assert_eq!(rect.right(), 110);
        assert_eq!(rect.bottom(), 70);
        assert_eq!(rect.center_x(), 60);
        assert_eq!(rect.center_y(), 45);
        assert!(rect.nearly_equals(&WindowRect::new(11, 21, 101, 51), 1));
        assert!(!rect.nearly_equals(&WindowRect::new(12, 21, 101, 51), 1));
    }

    #[test]
    fn inset_from_outer_and_frame_rects() {
        // Outer rect with 8 px invisible borders on x, 3 px at the bottom.
        let outer = WindowRect::new(0, 0, 960, 1040);
        let frame = WindowRect::new(8, 0, 944, 1037);
        let inset = frame_inset(outer, frame);
        assert_eq!(
            inset,
            FrameInset {
                left: 8,
                top: 0,
                right: 8,
                bottom: 3,
            }
        );
        assert_eq!(inset.horizontal(), 16);
        assert_eq!(inset.vertical(), 3);
        // Identical rects mean no borders.
        assert!(frame_inset(outer, outer).is_zero());
        // A frame extending outside the outer rect clamps to zero.
        let shadow = WindowRect::new(-4, -2, 968, 1044);
        assert!(frame_inset(outer, shadow).is_zero());
    }

    #[test]
    fn compensation_expands_the_placement() {
        let inset = FrameInset {
            left: 8,
            top: 0,
            right: 8,
            bottom: 3,
        };
        let target = WindowRect::new(0, 0, 960, 1040);
        let placement = compensate(target, inset);
        assert_eq!(
            placement,
            Placement {
                x: -8,
                y: 0,
                width: 976,
                height: 1043,
            }
        );
        // Zero inset is the identity.
        assert_eq!(
            compensate(target, FrameInset::zero()),
            Placement {
                x: 0,
                y: 0,
                width: 960,
                height: 1040
            }
        );
    }

    #[test]
    fn real_window_filter_follows_the_spec() {
        let good = DesktopWindow::fixture(1, "Arc", "Arc", WindowRect::new(0, 0, 100, 100));
        assert!(good.is_real_window());

        let mut hidden = good.clone();
        hidden.visible = false;
        assert!(!hidden.is_real_window());

        let mut cloaked = good.clone();
        cloaked.cloaked = true;
        assert!(!cloaked.is_real_window());

        let mut tool = good.clone();
        tool.is_toolwindow = true;
        assert!(!tool.is_real_window());

        let mut owned = good.clone();
        owned.has_owner = true;
        assert!(!owned.is_real_window());

        let mut null = good.clone();
        null.hwnd = 0;
        assert!(!null.is_real_window());
    }

    #[test]
    fn platform_work_area_bridges_into_monitor_type() {
        let area = zug_platform::monitor::WorkArea::new(0, 0, 1920, 1080);
        let monitor = MonitorWorkArea::from(area);
        assert_eq!(monitor.rect(), WindowRect::new(0, 0, 1920, 1080));
    }

    #[test]
    fn platform_monitor_info_keeps_dpi_and_full_rect() {
        let info = zug_platform::monitor::MonitorInfo {
            work_area: zug_platform::monitor::WorkArea::new(0, 0, 1920, 1040),
            monitor_rect: zug_platform::monitor::WorkArea::new(0, 0, 1920, 1080),
            is_primary: true,
            dpi: 144,
            handle: 0x0BAD_F00D,
        };
        let monitor = MonitorWorkArea::from(info);
        assert_eq!(monitor.rect(), WindowRect::new(0, 0, 1920, 1040));
        assert_eq!(monitor.dpi, 144, "real DPI must survive the bridge");
        assert_eq!(
            monitor.full_rect,
            WindowRect::new(0, 0, 1920, 1080),
            "rcMonitor (not rcWork) is the fullscreen rect"
        );
        // Borrowed conversion is identical.
        assert_eq!(MonitorWorkArea::from(&info), monitor);
        // Mixed-DPI scaling and fullscreen both depend on the preserved
        // values, so a secondary monitor at 150% really scales.
        let secondary = zug_platform::monitor::MonitorInfo {
            work_area: zug_platform::monitor::WorkArea::new(1920, 0, 3360, 860),
            monitor_rect: zug_platform::monitor::WorkArea::new(1920, 0, 3360, 900),
            is_primary: false,
            dpi: 120,
            handle: 0x0BAD_F00E,
        };
        let secondary = MonitorWorkArea::from(secondary);
        assert_eq!(secondary.dpi, 120);
        assert_ne!(secondary.dpi, monitor.dpi);
        assert_eq!(
            crate::planner::fullscreen_rect(&secondary),
            WindowRect::new(1920, 0, 1440, 900)
        );
    }

    #[test]
    fn show_window_command_mirrors_match_win32() {
        assert_eq!(SW_RESTORE, 9);
        assert_eq!(SW_MINIMIZE, 6);
        assert_eq!(SW_MAXIMIZE, 3);
        assert_eq!(SW_HIDE, 0);
        assert_eq!(WS_EX_TOOLWINDOW, 0x80);
    }

    #[test]
    fn gaps_default_to_zero_and_clamp_into_range() {
        assert!(WmGaps::default().is_zero());
        assert!(WmGaps::zero().is_zero());
        assert_eq!(WmGaps::new(8, 12).tile_inset(), 8);
        assert_eq!(WmGaps::new(8, 12).outer_inset(), 8);
        assert_eq!(WmGaps::new(8, 12).inner_inset(), 6);
        assert_eq!(WmGaps::new(8, 12).window_half(), 6);
        assert_eq!(WmGaps::new(8, 13).window_half(), 6, "odd gaps round down");
        assert_eq!(WmGaps::new(-4, 0).clamped().screen_gap, 0);
        assert_eq!(WmGaps::new(0, 9999).clamped().window_gap, WmGaps::MAX);
        assert!(!WmGaps::new(0, 1).is_zero());
    }

    #[test]
    fn layered_window_mirrors_match_win32() {
        assert_eq!(WS_EX_LAYERED, 0x0008_0000);
        assert_eq!(LWA_ALPHA, 2);
        assert_eq!(HWND_TOPMOST_VAL, -1);
        assert_eq!(HWND_NOTOPMOST_VAL, -2);
        assert_eq!(ALPHA_OPAQUE, 255);
    }
}
