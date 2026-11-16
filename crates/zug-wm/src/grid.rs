//! Keyboard grid overlay state + cell selection (WIN-11).
//!
//! The overlay divides a monitor into a `rows x cols` grid; the
//! user types a cell letter (`a`, `b`, …) to place the window, or
//! two letters for a rectangle spanning both cells. Everything
//! here is pure: the rect math is in [`crate::planner`]
//! (gap-aware), the overlay open/closed + pending-cell state is
//! in [`GridState`], and the gated move itself is
//! [`apply_grid_rect`] (border-compensated `SetWindowPos` with
//! `SW_RESTORE` first, exactly like [`crate::commands::apply_layout`]).

use crate::planner;
use crate::restore::RestoreStack;
use crate::types::{ApplyOutcome, DesktopWindow, FrameInset, MonitorWorkArea, WindowRect, WmGaps};
use crate::{errors::WmError, win32};

/// One overlay cell (0-based from the top-left).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GridCell {
    /// Column from the left.
    pub col: usize,
    /// Row from the top.
    pub row: usize,
}

impl GridCell {
    /// Cell at column/row.
    pub fn new(col: usize, row: usize) -> Self {
        Self { col, row }
    }
}

/// Grid dimensions. The default is `3 x 3` (letters `a`..`i`);
/// larger specs extend the letters (`a`..`z` = up to 26 cells).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GridSpec {
    /// Number of columns.
    pub cols: usize,
    /// Number of rows.
    pub rows: usize,
}

impl Default for GridSpec {
    fn default() -> Self {
        Self::new(3, 3)
    }
}

impl GridSpec {
    /// Builds a spec, clamping each dimension to `1..=26`.
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols: cols.clamp(1, 26),
            rows: rows.clamp(1, 26),
        }
    }

    /// Total cells.
    pub fn cells(&self) -> usize {
        self.cols * self.rows
    }

    /// Whether `cell` is inside this grid.
    pub fn contains(&self, cell: GridCell) -> bool {
        cell.col < self.cols && cell.row < self.rows
    }
}

/// Keyboard-driven overlay state (WIN-11).
///
/// `visible` is the `Toggle Grid Overlay` flag. `first` holds the
/// pending first cell: the first keypress stores it, the second
/// keypress consumes it and yields the cell pair to place (see
/// [`GridState::press`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GridState {
    /// Overlay dimensions.
    pub spec: GridSpec,
    /// Whether the overlay is shown.
    pub visible: bool,
    /// Pending first cell, if a selection is in progress.
    pub first: Option<GridCell>,
}

impl Default for GridState {
    fn default() -> Self {
        Self::new(GridSpec::default())
    }
}

impl GridState {
    /// Hidden overlay with no pending cell.
    pub fn new(spec: GridSpec) -> Self {
        Self {
            spec,
            visible: false,
            first: None,
        }
    }

    /// Toggles the overlay and returns the new visibility.
    /// Toggling off also clears any pending first cell.
    pub fn toggle(&mut self) -> bool {
        self.visible = !self.visible;
        if !self.visible {
            self.first = None;
        }
        self.visible
    }

    /// Presses one cell. The first press stores `cell` and
    /// returns `None`; the second press returns the
    /// `(first, second)` pair and clears the pending cell, so
    /// the next press starts a fresh selection. Out-of-grid
    /// cells are ignored (state unchanged, `None`).
    pub fn press(&mut self, cell: GridCell) -> Option<(GridCell, GridCell)> {
        if !self.spec.contains(cell) {
            return None;
        }
        match self.first.take() {
            None => {
                self.first = Some(cell);
                None
            }
            Some(first) => Some((first, cell)),
        }
    }

    /// Clears the pending first cell (selection cancelled).
    pub fn cancel(&mut self) {
        self.first = None;
    }

    /// Whether a selection is in progress.
    pub fn is_pending(&self) -> bool {
        self.first.is_some()
    }
}

/// Parses a grid keypress into a cell. Accepts one letter
/// (`a`..`z`, case-insensitive, row-major from the top-left) or a
/// `col,row` numeric pair (`1,0` = second column, top row).
/// Returns `None` when the text names no cell inside `spec`.
pub fn parse_grid_cell(text: &str, spec: GridSpec) -> Option<GridCell> {
    let text = text.trim().to_ascii_lowercase();
    if text.len() == 1 {
        let index = (text.chars().next()? as u32 - u32::from(b'a')) as usize;
        let cell = GridCell::new(index % spec.cols, index / spec.cols);
        if spec.contains(cell) {
            return Some(cell);
        }
        return None;
    }
    if let Some((col, row)) = text.split_once(',') {
        let cell = GridCell::new(col.trim().parse().ok()?, row.trim().parse().ok()?);
        if spec.contains(cell) {
            return Some(cell);
        }
    }
    None
}

/// Gap-aware rect for one cell (WIN-11, gap-aware via
/// [`crate::planner::grid_cell_rect`]).
pub fn cell_rect(
    monitor: &MonitorWorkArea,
    spec: GridSpec,
    cell: GridCell,
    gaps: &WmGaps,
) -> WindowRect {
    planner::grid_cell_rect(monitor, cell.col, cell.row, spec.cols, spec.rows, gaps)
}

/// Gap-aware rect spanning two cells (inclusive both ends).
pub fn range_rect(
    monitor: &MonitorWorkArea,
    spec: GridSpec,
    first: GridCell,
    second: GridCell,
    gaps: &WmGaps,
) -> WindowRect {
    planner::grid_range_rect(
        monitor, first.col, first.row, second.col, second.row, spec.cols, spec.rows, gaps,
    )
}

/// Applies a grid placement: pushes `current` to the restore
/// stack, `SW_RESTORE`s first when maximized, then moves with
/// border compensation — the same dance as
/// [`crate::commands::apply_layout`].
pub fn apply_grid_rect(
    hwnd: isize,
    current: WindowRect,
    target: WindowRect,
    frame_inset: FrameInset,
    is_maximized: bool,
    stack: &mut RestoreStack,
) -> Result<ApplyOutcome, WmError> {
    if hwnd == 0 {
        return Err(WmError::InvalidHwnd);
    }
    stack.push(hwnd, current);
    if planner::needs_restore(is_maximized) {
        win32::restore_window_gated(hwnd)?;
    }
    let placement = crate::types::compensate(target, frame_inset);
    win32::move_window_gated(hwnd, placement).map(|outcome| outcome.with_target(target))
}

/// Visible (hidden when `visible` is false) window count helper:
/// grid the given windows into cells of `spec` in order. Exposed
/// for previews; placement itself is one window at a time.
pub fn grid_windows(windows: &[DesktopWindow], spec: GridSpec) -> Vec<(DesktopWindow, GridCell)> {
    windows
        .iter()
        .take(spec.cells())
        .enumerate()
        .map(|(index, window)| {
            (
                window.clone(),
                GridCell::new(index % spec.cols, index / spec.cols),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor() -> MonitorWorkArea {
        MonitorWorkArea::new(0, 0, 1920, 1040)
    }

    #[test]
    fn grid_state_toggles_overlay_and_clears_pending_cell() {
        let mut state = GridState::new(GridSpec::default());
        assert!(!state.visible);
        assert!(state.toggle());
        assert!(state.visible);
        let a = GridCell::new(0, 0);
        assert!(state.press(a).is_none());
        assert!(state.is_pending());
        assert!(!state.toggle(), "toggling off clears the pending cell");
        assert!(!state.is_pending());
    }

    #[test]
    fn second_press_yields_the_cell_pair_and_resets() {
        let mut state = GridState::default();
        state.toggle();
        let a = parse_grid_cell("a", state.spec).unwrap();
        let c = parse_grid_cell("c", state.spec).unwrap();
        assert_eq!(state.press(a), None);
        assert_eq!(state.press(c), Some((a, c)));
        assert!(!state.is_pending(), "selection restarts after completing");
        // Out-of-grid presses are ignored.
        assert_eq!(state.press(GridCell::new(9, 9)), None);
        assert!(!state.is_pending());
        state.cancel();
        assert!(!state.is_pending());
    }

    #[test]
    fn letters_map_row_major_and_numeric_pairs_are_accepted() {
        let spec = GridSpec::new(3, 3);
        assert_eq!(parse_grid_cell("a", spec), Some(GridCell::new(0, 0)));
        assert_eq!(parse_grid_cell("b", spec), Some(GridCell::new(1, 0)));
        assert_eq!(parse_grid_cell("d", spec), Some(GridCell::new(0, 1)));
        assert_eq!(parse_grid_cell("I", spec), Some(GridCell::new(2, 2)));
        assert_eq!(parse_grid_cell("j", spec), None, "3x3 has no cell j");
        assert_eq!(parse_grid_cell("2,2", spec), Some(GridCell::new(2, 2)));
        assert_eq!(parse_grid_cell("9,9", spec), None);
        assert_eq!(parse_grid_cell("nope", spec), None);
        assert_eq!(GridSpec::new(0, 99), GridSpec::new(1, 26));
        assert_eq!(GridSpec::default().cells(), 9);
    }

    #[test]
    fn cell_and_range_rects_are_gap_aware() {
        let monitor = monitor();
        let spec = GridSpec::new(2, 2);
        let no_gaps = WmGaps::zero();
        let top_left = cell_rect(&monitor, spec, GridCell::new(0, 0), &no_gaps);
        assert_eq!(top_left, WindowRect::new(0, 0, 960, 520));
        // Full range (0,0)-(1,1) covers the whole work area.
        let whole = range_rect(
            &monitor,
            spec,
            GridCell::new(0, 0),
            GridCell::new(1, 1),
            &no_gaps,
        );
        assert_eq!(whole, WindowRect::new(0, 0, 1920, 1040));
        // Same cell twice is the single cell; corners in any order.
        let single = range_rect(
            &monitor,
            spec,
            GridCell::new(1, 0),
            GridCell::new(1, 0),
            &no_gaps,
        );
        assert_eq!(single, WindowRect::new(960, 0, 960, 520));
        let swapped = range_rect(
            &monitor,
            spec,
            GridCell::new(1, 1),
            GridCell::new(0, 0),
            &no_gaps,
        );
        assert_eq!(swapped, whole);
        // Gaps inset the same selection (outer 8, inner 4).
        let gapped = cell_rect(&monitor, spec, GridCell::new(0, 0), &WmGaps::new(8, 8));
        assert_eq!(gapped, WindowRect::new(8, 8, 948, 508));
    }

    #[test]
    fn grid_placement_logs_the_compensated_setwindowpos() {
        let _guard = crate::env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let hwnd: isize = 0x1001_A001;
        let current = WindowRect::new(40, 40, 800, 600);
        let target = cell_rect(
            &monitor(),
            GridSpec::new(2, 2),
            GridCell::new(1, 1),
            &WmGaps::zero(),
        );
        let mut stack = RestoreStack::new();
        let outcome =
            apply_grid_rect(hwnd, current, target, FrameInset::zero(), false, &mut stack).unwrap();
        assert!(outcome.dry_run);
        assert_eq!(outcome.target, Some(WindowRect::new(960, 520, 960, 520)));
        assert_eq!(stack.depth(hwnd), 1, "grid placement is Undo-able");
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].api, "SetWindowPos");
        assert!(
            entries[0].detail.contains("x=960"),
            "{:?}",
            entries[0].detail
        );
        // Invalid handles refuse before any call.
        assert_eq!(
            apply_grid_rect(0, current, target, FrameInset::zero(), false, &mut stack),
            Err(WmError::InvalidHwnd)
        );
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior);
    }

    #[test]
    fn grid_windows_caps_at_the_cell_count() {
        let windows: Vec<DesktopWindow> = (0..5)
            .map(|i| {
                DesktopWindow::fixture(
                    i + 1,
                    format!("W{i}"),
                    "App",
                    WindowRect::new(0, 0, 100, 100),
                )
            })
            .collect();
        let gridded = grid_windows(&windows, GridSpec::new(2, 2));
        assert_eq!(gridded.len(), 4);
        assert_eq!(gridded[3].1, GridCell::new(1, 1));
    }
}
