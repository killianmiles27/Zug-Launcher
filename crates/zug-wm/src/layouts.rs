//! Multi-window layouts (WIN-14).
//!
//! A [`Layout`] names up to [`MAX_LAYOUT_WINDOWS`] (8) tiles. Each
//! [`LayoutTile`] is anchored to an app (and an optional
//! quicklink URL) and stores its rect as work-area fractions, so
//! the same layout replays on same-sized monitors and maps
//! proportionally onto different ones. The layout records the
//! monitor setup it was captured on ([`MonitorSetup`]) and only
//! auto-applies when the live setup matches
//! ([`MonitorSetup::matches`]).
//!
//! Applying places matched windows with the usual
//! border-compensated `SetWindowPos` (`SW_RESTORE` first) and
//! handles the remaining windows per [`OthersAction`]
//! (leave / minimize / close). All writes are dry-run gated via
//! [`crate::win32`].

use crate::planner;
use crate::restore::RestoreStack;
use crate::types::{ApplyOutcome, DesktopWindow, MonitorWorkArea, WindowRect, WmGaps};
use crate::{errors::WmError, win32};

/// Maximum tiles one layout may hold (spec WIN-14).
pub const MAX_LAYOUT_WINDOWS: usize = 8;

/// What happens to windows a layout does not place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OthersAction {
    /// Leave other windows where they are.
    #[default]
    Leave,
    /// Minimize other windows (`ShowWindow(SW_MINIMIZE)`).
    Minimize,
    /// Close other windows (`DestroyWindow`).
    Close,
}

impl OthersAction {
    /// Stable string for logs and settings.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Leave => "leave",
            Self::Minimize => "minimize",
            Self::Close => "close",
        }
    }
}

/// One tile: the app to place plus its fractional work-area rect.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutTile {
    /// App/process display name (`Arc`, `Notepad++`, …).
    pub app: String,
    /// Optional quicklink URL to launch when the app is missing.
    pub quicklink: String,
    /// Left fraction of the work area (`0.0..=1.0`).
    pub left_frac: f64,
    /// Top fraction of the work area (`0.0..=1.0`).
    pub top_frac: f64,
    /// Width fraction of the work area (`0.0..=1.0`).
    pub width_frac: f64,
    /// Height fraction of the work area (`0.0..=1.0`).
    pub height_frac: f64,
}

impl LayoutTile {
    /// A tile from fractional rect parts.
    pub fn new(
        app: impl Into<String>,
        left_frac: f64,
        top_frac: f64,
        width_frac: f64,
        height_frac: f64,
    ) -> Self {
        Self {
            app: app.into(),
            quicklink: String::new(),
            left_frac,
            top_frac,
            width_frac,
            height_frac,
        }
    }

    /// A tile with a quicklink to launch when the app is absent.
    pub fn with_quicklink(mut self, quicklink: impl Into<String>) -> Self {
        self.quicklink = quicklink.into();
        self
    }

    /// The gap-aware visible rect of this tile on `monitor`.
    pub fn rect_on(&self, monitor: &MonitorWorkArea, gaps: &WmGaps) -> WindowRect {
        let width = (self.width_frac * monitor.width as f64).round() as i32;
        let height = (self.height_frac * monitor.height as f64).round() as i32;
        planner::apply_gaps(
            &WindowRect::new(
                monitor.left + (self.left_frac * monitor.width as f64).round() as i32,
                monitor.top + (self.top_frac * monitor.height as f64).round() as i32,
                width.max(0),
                height.max(0),
            ),
            monitor,
            gaps,
        )
    }
}

/// The monitor setup a layout was captured for (docking
/// fingerprint): monitor count, each work-area size and DPI.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MonitorSetup {
    /// Number of monitors.
    pub monitor_count: usize,
    /// Work-area widths (physical px).
    pub widths: Vec<i32>,
    /// Work-area heights (physical px).
    pub heights: Vec<i32>,
    /// Effective DPI per monitor.
    pub dpis: Vec<u32>,
}

impl MonitorSetup {
    /// Captures the setup of `monitors`.
    pub fn capture(monitors: &[MonitorWorkArea]) -> Self {
        Self {
            monitor_count: monitors.len(),
            widths: monitors.iter().map(|m| m.width).collect(),
            heights: monitors.iter().map(|m| m.height).collect(),
            dpis: monitors.iter().map(|m| m.dpi).collect(),
        }
    }

    /// Whether `monitors` is the setup this layout belongs to:
    /// same count, same sizes and same DPIs. Used to auto-apply
    /// a layout when docking into a matching setup.
    pub fn matches(&self, monitors: &[MonitorWorkArea]) -> bool {
        if self.monitor_count != monitors.len() {
            return false;
        }
        if self.widths.len() != monitors.len() || self.heights.len() != monitors.len() {
            return false;
        }
        monitors.iter().enumerate().all(|(i, m)| {
            m.width == self.widths[i]
                && m.height == self.heights[i]
                && (self.dpis.get(i).is_none_or(|dpi| *dpi == m.dpi))
        })
    }
}

/// A saved multi-window layout.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// Display name.
    pub name: String,
    /// Setup the layout belongs to (auto-apply fingerprint).
    pub monitor_setup: MonitorSetup,
    /// Tiles (at most [`MAX_LAYOUT_WINDOWS`]).
    pub tiles: Vec<LayoutTile>,
    /// Fate of windows the tiles do not match.
    pub others: OthersAction,
}

impl Layout {
    /// Builds a layout, truncating `tiles` to 8 entries.
    pub fn new(
        name: impl Into<String>,
        monitor_setup: MonitorSetup,
        tiles: Vec<LayoutTile>,
        others: OthersAction,
    ) -> Self {
        let mut tiles = tiles;
        tiles.truncate(MAX_LAYOUT_WINDOWS);
        Self {
            name: name.into(),
            monitor_setup,
            tiles,
            others,
        }
    }

    /// Gap-aware rects for every tile on `monitor`, in tile order.
    pub fn rects_on(&self, monitor: &MonitorWorkArea, gaps: &WmGaps) -> Vec<WindowRect> {
        self.tiles
            .iter()
            .take(MAX_LAYOUT_WINDOWS)
            .map(|tile| tile.rect_on(monitor, gaps))
            .collect()
    }
}

/// Two half-width columns: left app + right app, top to bottom.
pub fn two_column_layout(name: &str, left_app: &str, right_app: &str) -> Layout {
    Layout::new(
        name,
        MonitorSetup {
            monitor_count: 1,
            widths: vec![1920],
            heights: vec![1040],
            dpis: vec![96],
        },
        vec![
            LayoutTile::new(left_app, 0.0, 0.0, 0.5, 1.0),
            LayoutTile::new(right_app, 0.5, 0.0, 0.5, 1.0),
        ],
        OthersAction::Leave,
    )
}

/// Captures the layout of `windows` (already the windows of the
/// target monitor) as work-area fractions on `monitor`.
/// Callers pass the full monitor list so the setup fingerprint
/// covers every display. At most 8 windows are kept.
pub fn save_current_layout(
    name: &str,
    windows: &[DesktopWindow],
    monitor: &MonitorWorkArea,
    monitors: &[MonitorWorkArea],
    others: OthersAction,
) -> Layout {
    let tiles = windows
        .iter()
        .take(MAX_LAYOUT_WINDOWS)
        .map(|window| LayoutTile {
            app: window.app.clone(),
            quicklink: String::new(),
            left_frac: (window.rect.left - monitor.left) as f64 / monitor.width.max(1) as f64,
            top_frac: (window.rect.top - monitor.top) as f64 / monitor.height.max(1) as f64,
            width_frac: window.rect.width as f64 / monitor.width.max(1) as f64,
            height_frac: window.rect.height as f64 / monitor.height.max(1) as f64,
        })
        .collect();
    Layout::new(name, MonitorSetup::capture(monitors), tiles, others)
}

/// One planned placement.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedPlacement {
    /// The window to move.
    pub hwnd: isize,
    /// Tile index that placed it.
    pub tile_index: usize,
    /// Visible target rect.
    pub target: WindowRect,
}

/// Plans tile→window matching: window order follows tile order,
/// preferring a window whose app matches the tile (`Arc` ↔ `Arc`)
/// and falling back to the next unmatched window. Windows beyond
/// the tile count are the "others".
pub fn plan_layout(
    layout: &Layout,
    windows: &[DesktopWindow],
    monitor: &MonitorWorkArea,
    gaps: &WmGaps,
) -> Vec<PlannedPlacement> {
    let rects = layout.rects_on(monitor, gaps);
    let mut used = vec![false; windows.len()];
    let mut planned = Vec::new();
    for (tile_index, tile) in layout.tiles.iter().take(MAX_LAYOUT_WINDOWS).enumerate() {
        let Some(rect) = rects.get(tile_index).copied() else {
            break;
        };
        let pick = windows
            .iter()
            .enumerate()
            .find(|(i, window)| {
                !used[*i] && window.app.eq_ignore_ascii_case(&tile.app) && window.hwnd != 0
            })
            .or_else(|| {
                windows
                    .iter()
                    .enumerate()
                    .find(|(i, window)| !used[*i] && window.hwnd != 0)
            });
        if let Some((i, window)) = pick {
            used[i] = true;
            planned.push(PlannedPlacement {
                hwnd: window.hwnd,
                tile_index,
                target: rect,
            });
        }
    }
    planned
}

/// Applies `layout` to `windows` on `monitor`: matched windows
/// move (restore-first, compensated, Undo-pushed), then the
/// unmatched windows follow [`Layout::others`].
///
/// Quilinkers to launch (apps the layout names but no window
/// matched) are *not* spawned here: launching belongs to the
/// shell/quicklink surface; the layout reports only windows it
/// could see. Their tile rects are still in
/// [`plan_layout`]/[`Layout::rects_on`] for the launcher to use.
pub fn apply_layout_multi(
    layout: &Layout,
    windows: &[DesktopWindow],
    monitor: &MonitorWorkArea,
    gaps: &WmGaps,
    stack: &mut RestoreStack,
) -> Result<Vec<ApplyOutcome>, WmError> {
    let planned = plan_layout(layout, windows, monitor, gaps);
    let placed: Vec<isize> = planned.iter().map(|p| p.hwnd).collect();
    let mut outcomes = Vec::new();
    for placement in &planned {
        let Some(window) = windows.iter().find(|w| w.hwnd == placement.hwnd) else {
            continue;
        };
        stack.push(window.hwnd, window.rect);
        if planner::needs_restore(window.is_maximized) {
            win32::restore_window_gated(window.hwnd)?;
        }
        let inset = win32::frame_inset_for(window.hwnd);
        let compensated = crate::types::compensate(placement.target, inset);
        outcomes.push(
            win32::move_window_gated(window.hwnd, compensated)
                .map(|outcome| outcome.with_target(placement.target))?,
        );
    }
    for window in windows.iter().filter(|w| !placed.contains(&w.hwnd)) {
        match layout.others {
            OthersAction::Leave => {}
            OthersAction::Minimize => {
                outcomes.push(win32::show_window_gated(
                    window.hwnd,
                    crate::types::SW_MINIMIZE,
                    "SW_MINIMIZE",
                )?);
            }
            OthersAction::Close => {
                outcomes.push(win32::close_window_gated(window.hwnd)?);
            }
        }
    }
    Ok(outcomes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor() -> MonitorWorkArea {
        MonitorWorkArea::new(0, 0, 1920, 1040)
    }

    fn window(hwnd: isize, app: &str, maximized: bool) -> DesktopWindow {
        let mut window = DesktopWindow::fixture(
            hwnd,
            format!("{app} doc"),
            app,
            WindowRect::new(0, 0, 800, 600),
        );
        window.is_maximized = maximized;
        window
    }

    #[test]
    fn layouts_hold_at_most_eight_tiles() {
        let tiles: Vec<_> = (0..12)
            .map(|i| LayoutTile::new(format!("App{i}"), 0.0, 0.0, 0.5, 1.0))
            .collect();
        let layout = Layout::new(
            "wide",
            MonitorSetup::capture(&[monitor()]),
            tiles,
            OthersAction::Leave,
        );
        assert_eq!(layout.tiles.len(), MAX_LAYOUT_WINDOWS);
        assert_eq!(layout.rects_on(&monitor(), &WmGaps::zero()).len(), 8);
    }

    #[test]
    fn setup_matching_fingerprints_count_size_and_dpi() {
        let single = MonitorSetup::capture(&[monitor()]);
        assert!(single.matches(&[monitor()]));
        assert!(!single.matches(&[monitor(), MonitorWorkArea::new(1920, 0, 1440, 900)]));
        assert!(!single.matches(&[MonitorWorkArea::with_dpi(0, 0, 1920, 1040, 192)]));
        assert!(!single.matches(&[MonitorWorkArea::new(0, 0, 2560, 1440)]));
        let dual = MonitorSetup::capture(&[
            monitor(),
            MonitorWorkArea::with_dpi(1920, 0, 1440, 900, 144),
        ]);
        assert!(dual.matches(&[
            monitor(),
            MonitorWorkArea::with_dpi(1920, 0, 1440, 900, 144)
        ]));
    }

    #[test]
    fn save_current_layout_stores_fractions_and_caps_at_eight() {
        let monitor = monitor();
        let left_half =
            DesktopWindow::fixture(1, "Arc doc", "Arc", WindowRect::new(0, 0, 960, 1040));
        let saved = save_current_layout(
            "pair",
            &[left_half],
            &monitor,
            &[monitor],
            OthersAction::Leave,
        );
        assert_eq!(saved.tiles.len(), 1);
        assert_eq!(saved.tiles[0].app, "Arc");
        assert!((saved.tiles[0].width_frac - 0.5).abs() < 1e-9);
        assert!((saved.tiles[0].height_frac - 1.0).abs() < 1e-9);
        assert!(saved.monitor_setup.matches(&[monitor]));
        let many: Vec<_> = (0..10)
            .map(|i| {
                DesktopWindow::fixture(
                    i + 1,
                    format!("W{i}"),
                    format!("App{i}"),
                    WindowRect::new(0, 0, 100, 100),
                )
            })
            .collect();
        assert_eq!(
            save_current_layout("many", &many, &monitor, &[monitor], OthersAction::Leave)
                .tiles
                .len(),
            8
        );
    }

    #[test]
    fn two_columns_split_the_work_area_gap_aware() {
        let layout = two_column_layout("cols", "Arc", "Code");
        let rects = layout.rects_on(&monitor(), &WmGaps::zero());
        assert_eq!(
            rects,
            vec![
                WindowRect::new(0, 0, 960, 1040),
                WindowRect::new(960, 0, 960, 1040)
            ]
        );
        let gapped = layout.rects_on(&monitor(), &WmGaps::new(8, 8));
        assert_eq!(gapped[0], WindowRect::new(8, 8, 948, 1024));
        assert_eq!(
            gapped[1].left - gapped[0].right(),
            8,
            "window_gap between columns"
        );
    }

    #[test]
    fn planning_prefers_app_matches_and_falls_back_in_order() {
        let monitor = monitor();
        let layout = two_column_layout("cols", "Arc", "Code");
        // Windows listed Code-first still match their own tiles.
        let windows = vec![window(2, "Code", false), window(1, "Arc", false)];
        let planned = plan_layout(&layout, &windows, &monitor, &WmGaps::zero());
        assert_eq!(planned.len(), 2);
        assert_eq!(planned[0].hwnd, 1, "Arc tile gets the Arc window");
        assert_eq!(planned[1].hwnd, 2, "Code tile gets the Code window");
        // Unknown apps fall back to unmatched order.
        let unknown = vec![window(3, "Notes", false)];
        let fallback = plan_layout(&layout, &unknown, &monitor, &WmGaps::zero());
        assert_eq!(fallback.len(), 1);
        assert_eq!(fallback[0].hwnd, 3);
        assert_eq!(fallback[0].tile_index, 0);
    }

    #[test]
    fn applying_moves_matches_and_handles_others() {
        let _guard = crate::env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let monitor = monitor();
        let mut layout = two_column_layout("cols", "Arc", "Code");
        layout.others = OthersAction::Minimize;
        let windows = vec![
            window(1, "Arc", true),
            window(2, "Code", false),
            window(3, "Notes", false),
        ];
        let mut stack = RestoreStack::new();
        let outcomes =
            apply_layout_multi(&layout, &windows, &monitor, &WmGaps::zero(), &mut stack).unwrap();
        assert_eq!(outcomes.len(), 3);
        assert_eq!(outcomes[0].target, Some(WindowRect::new(0, 0, 960, 1040)));
        assert_eq!(outcomes[1].target, Some(WindowRect::new(960, 0, 960, 1040)));
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 4, "{entries:?}");
        // Arc is maximized: SW_RESTORE precedes its SetWindowPos.
        assert_eq!(entries[0].api, "ShowWindow");
        assert!(entries[0].detail.contains("SW_RESTORE"));
        assert_eq!(entries[1].api, "SetWindowPos");
        assert_eq!(entries[2].api, "SetWindowPos");
        // Unmatched Notes window is minimized (layout.others).
        assert_eq!(entries[3].api, "ShowWindow");
        assert!(entries[3].detail.contains("SW_MINIMIZE"));
        assert_eq!(stack.depth(1), 1);

        // Close variant posts WM_CLOSE to the unmatched window instead.
        zug_platform::log().clear();
        layout.others = OthersAction::Close;
        let _ =
            apply_layout_multi(&layout, &windows, &monitor, &WmGaps::zero(), &mut stack).unwrap();
        let entries = zug_platform::log().entries();
        assert!(entries
            .iter()
            .any(|e| e.api == "PostMessageW" && e.detail.contains("WM_CLOSE")));
        // Leave variant only moves the matches (the maximized Arc
        // window restores first, so one ShowWindow leads the moves).
        zug_platform::log().clear();
        layout.others = OthersAction::Leave;
        let outcomes =
            apply_layout_multi(&layout, &windows, &monitor, &WmGaps::zero(), &mut stack).unwrap();
        assert_eq!(outcomes.len(), 2);
        let leave_entries = zug_platform::log().entries();
        assert_eq!(leave_entries.len(), 3, "{leave_entries:?}");
        assert_eq!(leave_entries[0].api, "ShowWindow");
        assert!(leave_entries[0].detail.contains("SW_RESTORE"));
        assert!(leave_entries[1..].iter().all(|e| e.api == "SetWindowPos"));
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior);
    }
}
