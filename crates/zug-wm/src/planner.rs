//! Pure window-layout planner (WIN-01…07).
//!
//! Every function here is total and side-effect free: given a
//! [`MonitorWorkArea`] (and usually the current [`WindowRect`]) it
//! returns the *visible* target rect the window should occupy. Callers
//! feed that target to the executors ([`crate::commands`]), which add
//! frame-inset compensation and the `SW_RESTORE`-first dance for
//! maximized windows. That split is what makes the whole grid
//! unit-testable over injected fixtures on any host.
//!
//! Conventions:
//! * Grids partition with exact boundaries: the split at fraction `f`
//!   of `width` is at `left + round(f * width)`, so adjacent tiles
//!   share an edge (no 1 px gaps or overlaps, also on odd widths).
//! * A `0` or negative work-area width/height collapses to a `0`-size
//!   rect at the work origin instead of dividing by zero.

use crate::config::WmConfig;
use crate::types::{MonitorWorkArea, WindowRect, WmGaps};

/// Floor for "visible on screen": moves keep at least this many pixels
/// of the window inside the work area.
const MIN_VISIBLE_PX: i32 = 48;

/// Which half to snap to (WIN-01).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HalfSide {
    /// Left half.
    Left,
    /// Right half.
    Right,
    /// Top half.
    Top,
    /// Bottom half.
    Bottom,
}

/// Which third to snap to (WIN-02).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThirdKind {
    /// First third column.
    FirstThird,
    /// Centre third column.
    CenterThird,
    /// Last third column.
    LastThird,
    /// First two thirds (wide column starting at the left).
    FirstTwoThirds,
    /// Last two thirds (wide column starting at the centre).
    LastTwoThirds,
}

/// Which quarter to snap to (WIN-03).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Quarter {
    /// Top-left quarter.
    TopLeft,
    /// Top-right quarter.
    TopRight,
    /// Bottom-left quarter.
    BottomLeft,
    /// Bottom-right quarter.
    BottomRight,
}

/// Which vertical fourth to snap to (WIN-03, "First–Last Fourth").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fourth {
    /// First vertical fourth.
    First,
    /// Second vertical fourth.
    Second,
    /// Third vertical fourth.
    Third,
    /// Fourth vertical fourth.
    Fourth,
}

/// Which sixth to snap to (WIN-04 spec file: Sixths).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sixth {
    /// Top row, left cell.
    TopLeft,
    /// Top row, centre cell.
    TopCenter,
    /// Top row, right cell.
    TopRight,
    /// Bottom row, left cell.
    BottomLeft,
    /// Bottom row, centre cell.
    BottomCenter,
    /// Bottom row, right cell.
    BottomRight,
}

/// A nudge direction (WIN-06 Move Up/Down/Left/Right).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MoveDirection {
    /// Move up.
    Up,
    /// Move down.
    Down,
    /// Move left.
    Left,
    /// Move right.
    Right,
}

/// One step of the half-cycle (WIN-01 repeat behaviour).
///
/// Repeating the same half command cycles `1/2 → 2/3 → 1/3 → 1/2 …`
/// (left/right cycle the width, top/bottom cycle the height).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HalfStep {
    /// Width (or height) fraction of the work area.
    pub fraction: f64,
    /// Position in the cycle (`0`, `1`, `2`).
    pub index: usize,
}

/// The cycle order: half, two-thirds, one-third.
pub const HALF_CYCLE: [f64; 3] = [0.5, 2.0 / 3.0, 1.0 / 3.0];

/// The next step in the half-cycle after `previous`.
pub fn next_half_step(previous: Option<HalfStep>) -> HalfStep {
    let index = match previous {
        None => 0,
        Some(step) => (step.index + 1) % HALF_CYCLE.len(),
    };
    HalfStep {
        fraction: HALF_CYCLE[index],
        index,
    }
}

/// Detects which cycle step the current rect is already at (within 2 px
/// of the expected boundary), so a repeated half command can advance.
pub fn detect_half_step(
    current: &WindowRect,
    monitor: &MonitorWorkArea,
    side: HalfSide,
) -> Option<HalfStep> {
    let (span, offset) = match side {
        HalfSide::Left | HalfSide::Right => (monitor.width, current.width),
        HalfSide::Top | HalfSide::Bottom => (monitor.height, current.height),
    };
    if span <= 0 || offset <= 0 {
        return None;
    }
    HALF_CYCLE
        .iter()
        .enumerate()
        .find(|(_, fraction)| (offset as f64 - *fraction * span as f64).abs() <= 2.0)
        .map(|(index, fraction)| HalfStep {
            fraction: *fraction,
            index,
        })
}

/// Whether a maximized window must be restored before any move
/// (`ShowWindow(SW_RESTORE)` first, per every WIN spec file).
pub fn needs_restore(is_maximized: bool) -> bool {
    is_maximized
}

/// Split `span` at the given start/end fractions of the work area,
/// rounding the boundaries so tiles share edges exactly.
fn span_range(origin: i32, span: i32, start: f64, end: f64) -> (i32, i32) {
    if span <= 0 {
        return (origin, 0);
    }
    let left = origin + (start * span as f64).round() as i32;
    let right = origin + (end * span as f64).round() as i32;
    (left, (right - left).max(0))
}

/// One column of a `cols` × `rows` grid cell.
fn grid_rect(
    monitor: &MonitorWorkArea,
    col: usize,
    row: usize,
    cols: usize,
    rows: usize,
) -> WindowRect {
    let (left, width) = span_range(
        monitor.left,
        monitor.width,
        col as f64 / cols as f64,
        (col + 1) as f64 / cols as f64,
    );
    let (top, height) = span_range(
        monitor.top,
        monitor.height,
        row as f64 / rows as f64,
        (row + 1) as f64 / rows as f64,
    );
    WindowRect::new(left, top, width, height)
}

/// A half at the given width/height fraction (WIN-01 cycle primitive).
pub fn half_fraction_rect(monitor: &MonitorWorkArea, side: HalfSide, fraction: f64) -> WindowRect {
    let fraction = fraction.clamp(0.05, 0.95);
    match side {
        HalfSide::Left => {
            let (left, width) = span_range(monitor.left, monitor.width, 0.0, fraction);
            WindowRect::new(left, monitor.top, width, monitor.height)
        }
        HalfSide::Right => {
            let (left, width) = span_range(monitor.left, monitor.width, 1.0 - fraction, 1.0);
            WindowRect::new(left, monitor.top, width, monitor.height)
        }
        HalfSide::Top => {
            let (top, height) = span_range(monitor.top, monitor.height, 0.0, fraction);
            WindowRect::new(monitor.left, top, monitor.width, height)
        }
        HalfSide::Bottom => {
            let (top, height) = span_range(monitor.top, monitor.height, 1.0 - fraction, 1.0);
            WindowRect::new(monitor.left, top, monitor.width, height)
        }
    }
}

/// Left/Right/Top/Bottom Half at `1/2` (WIN-01).
pub fn half_rect(monitor: &MonitorWorkArea, side: HalfSide) -> WindowRect {
    half_fraction_rect(monitor, side, 0.5)
}

/// Cyclic half: when the window already sits at a cycle step for `side`,
/// advance to the next step; otherwise start the cycle at `1/2`.
pub fn plan_half_cyclic(
    current: &WindowRect,
    monitor: &MonitorWorkArea,
    side: HalfSide,
) -> (WindowRect, HalfStep) {
    let step = next_half_step(detect_half_step(current, monitor, side));
    (half_fraction_rect(monitor, side, step.fraction), step)
}

/// First/Centre/Last Third and First/Last Two Thirds (WIN-02).
pub fn third_rect(monitor: &MonitorWorkArea, kind: ThirdKind) -> WindowRect {
    let (start, end) = match kind {
        ThirdKind::FirstThird => (0.0, 1.0 / 3.0),
        ThirdKind::CenterThird => (1.0 / 3.0, 2.0 / 3.0),
        ThirdKind::LastThird => (2.0 / 3.0, 1.0),
        ThirdKind::FirstTwoThirds => (0.0, 2.0 / 3.0),
        ThirdKind::LastTwoThirds => (1.0 / 3.0, 1.0),
    };
    let (left, width) = span_range(monitor.left, monitor.width, start, end);
    WindowRect::new(left, monitor.top, width, monitor.height)
}

/// Top-left/right, bottom-left/right quarter (WIN-03).
pub fn quarter_rect(monitor: &MonitorWorkArea, quarter: Quarter) -> WindowRect {
    let (col, row) = match quarter {
        Quarter::TopLeft => (0, 0),
        Quarter::TopRight => (1, 0),
        Quarter::BottomLeft => (0, 1),
        Quarter::BottomRight => (1, 1),
    };
    grid_rect(monitor, col, row, 2, 2)
}

/// First–Last Fourth: four vertical slices (WIN-03).
pub fn fourth_rect(monitor: &MonitorWorkArea, fourth: Fourth) -> WindowRect {
    let col = match fourth {
        Fourth::First => 0,
        Fourth::Second => 1,
        Fourth::Third => 2,
        Fourth::Fourth => 3,
    };
    grid_rect(monitor, col, 0, 4, 1)
}

/// Top/Bottom Left/Centre/Right Sixth: 3 columns × 2 rows (WIN-04).
pub fn sixth_rect(monitor: &MonitorWorkArea, sixth: Sixth) -> WindowRect {
    let (col, row) = match sixth {
        Sixth::TopLeft => (0, 0),
        Sixth::TopCenter => (1, 0),
        Sixth::TopRight => (2, 0),
        Sixth::BottomLeft => (0, 1),
        Sixth::BottomCenter => (1, 1),
        Sixth::BottomRight => (2, 1),
    };
    grid_rect(monitor, col, row, 3, 2)
}

/// Centre: keeps the size, centres in the work area (WIN-06).
/// A window larger than the work area is clamped to the work area.
pub fn center_rect(current: &WindowRect, monitor: &MonitorWorkArea) -> WindowRect {
    let width = current.width.min(monitor.width.max(0));
    let height = current.height.min(monitor.height.max(0));
    WindowRect::new(
        monitor.left + (monitor.width - width) / 2,
        monitor.top + (monitor.height - height) / 2,
        width,
        height,
    )
}

/// Maximize: the whole work area (WIN-05).
pub fn maximize_rect(monitor: &MonitorWorkArea) -> WindowRect {
    monitor.rect()
}

/// Maximize Width: full width, keeps vertical position and height (WIN-05).
pub fn maximize_width_rect(current: &WindowRect, monitor: &MonitorWorkArea) -> WindowRect {
    WindowRect::new(monitor.left, current.top, monitor.width, current.height)
}

/// Maximize Height: full height, keeps horizontal position and width (WIN-05).
pub fn maximize_height_rect(current: &WindowRect, monitor: &MonitorWorkArea) -> WindowRect {
    WindowRect::new(current.left, monitor.top, current.width, monitor.height)
}

/// Almost Maximize: `percent` of the work area, centred
/// (WIN-04/05, [`WmConfig::almost_max_percent`]).
pub fn almost_maximize_rect(monitor: &MonitorWorkArea, config: &WmConfig) -> WindowRect {
    let percent = config.almost_max_percent_clamped() as f64 / 100.0;
    let width = ((monitor.width as f64 * percent).round() as i32).max(0);
    let height = ((monitor.height as f64 * percent).round() as i32).max(0);
    WindowRect::new(
        monitor.left + (monitor.width - width) / 2,
        monitor.top + (monitor.height - height) / 2,
        width,
        height,
    )
}

/// Fullscreen: the full monitor rect (`rcMonitor`, taskbar included)
/// (WIN-04/07).
pub fn fullscreen_rect(monitor: &MonitorWorkArea) -> WindowRect {
    monitor.full_rect
}

/// Reasonable Size: `reasonable_percent` of the work area, capped at
/// `reasonable_max_width × reasonable_max_height` (spec WIN-06: 60%
/// up to 1025×900), centred.
pub fn reasonable_rect(monitor: &MonitorWorkArea, config: &WmConfig) -> WindowRect {
    let percent = config.reasonable_percent_clamped() as f64;
    let width = ((monitor.width as f64 * percent).round() as i32)
        .min(config.reasonable_max_width.max(0))
        .max(0);
    let height = ((monitor.height as f64 * percent).round() as i32)
        .min(config.reasonable_max_height.max(0))
        .max(0);
    WindowRect::new(
        monitor.left + (monitor.width - width) / 2,
        monitor.top + (monitor.height - height) / 2,
        width,
        height,
    )
}

/// Scales the window about its centre (Make Larger/Smaller, WIN-04).
/// The result is clamped to the work area.
pub fn scale_rect(current: &WindowRect, factor: f64, monitor: &MonitorWorkArea) -> WindowRect {
    let factor = if factor.is_finite() && factor > 0.0 {
        factor
    } else {
        1.0
    };
    let width = ((current.width as f64 * factor).round() as i32).clamp(1, monitor.width.max(1));
    let height = ((current.height as f64 * factor).round() as i32).clamp(1, monitor.height.max(1));
    WindowRect::new(
        current.center_x() - width / 2,
        current.center_y() - height / 2,
        width,
        height,
    )
}

/// Make Larger: scale up by [`WmConfig::scale_up`].
pub fn make_larger(
    current: &WindowRect,
    monitor: &MonitorWorkArea,
    config: &WmConfig,
) -> WindowRect {
    scale_rect(current, config.scale_up() as f64, monitor)
}

/// Make Smaller: scale down by [`WmConfig::scale_down`].
pub fn make_smaller(
    current: &WindowRect,
    monitor: &MonitorWorkArea,
    config: &WmConfig,
) -> WindowRect {
    scale_rect(current, config.scale_down() as f64, monitor)
}

/// Move by `step` pixels in `direction` (WIN-06), then clamp so at least
/// [`MIN_VISIBLE_PX`] of the window stays inside the work area.
pub fn move_rect(
    current: &WindowRect,
    direction: MoveDirection,
    step: i32,
    monitor: &MonitorWorkArea,
) -> WindowRect {
    let step = if step < 0 { 0 } else { step };
    let (dx, dy) = match direction {
        MoveDirection::Up => (0, -step),
        MoveDirection::Down => (0, step),
        MoveDirection::Left => (-step, 0),
        MoveDirection::Right => (step, 0),
    };
    let mut rect = WindowRect::new(
        current.left + dx,
        current.top + dy,
        current.width,
        current.height,
    );
    // Keep at least MIN_VISIBLE_PX inside on each axis (or none, when the
    // window itself is smaller than that).
    let keep_x = current.width.clamp(0, MIN_VISIBLE_PX);
    let keep_y = current.height.clamp(0, MIN_VISIBLE_PX);
    rect.left = rect
        .left
        .clamp(monitor.left - rect.width + keep_x, monitor.right() - keep_x);
    rect.top = rect.top.clamp(
        monitor.top - rect.height + keep_y,
        monitor.bottom() - keep_y,
    );
    rect
}

/// Increase/Decrease width by `delta` about the horizontal centre
/// (WIN-06), clamped to the work area.
pub fn resize_width(current: &WindowRect, delta: i32, monitor: &MonitorWorkArea) -> WindowRect {
    let width = (current.width + delta).clamp(1, monitor.width.max(1));
    WindowRect::new(
        current.center_x() - width / 2,
        current.top,
        width,
        current.height,
    )
}

/// Increase/Decrease height by `delta` about the vertical centre
/// (WIN-06), clamped to the work area.
pub fn resize_height(current: &WindowRect, delta: i32, monitor: &MonitorWorkArea) -> WindowRect {
    let height = (current.height + delta).clamp(1, monitor.height.max(1));
    WindowRect::new(
        current.left,
        current.center_y() - height / 2,
        current.width,
        height,
    )
}

/// Proportional map of `current` from `src` to `dst` (WIN-05 Next/
/// Previous Display): the window's relative position and size inside
/// the source work area are reproduced inside the target work area, so
/// a half-height window on a 1920-wide monitor becomes a half-height
/// window on a 2560-wide one.
///
/// DPI note: the proportional map already scales with the *monitor* size
/// ratio. Callers that also need explicit per-monitor DPI scaling
/// (same-resolution windows whose text must shrink when moving from a
/// 200%-DPI to a 100%-DPI monitor) can apply
/// [`map_rect_with_dpi`] instead.
pub fn map_to_monitor(
    current: &WindowRect,
    src: &MonitorWorkArea,
    dst: &MonitorWorkArea,
) -> WindowRect {
    if src.is_empty() || dst.is_empty() {
        return WindowRect::new(dst.left, dst.top, 0, 0);
    }
    let rel_left = (current.left - src.left) as f64 / src.width as f64;
    let rel_top = (current.top - src.top) as f64 / src.height as f64;
    let rel_width = current.width as f64 / src.width as f64;
    let rel_height = current.height as f64 / src.height as f64;
    let width = (rel_width * dst.width as f64).round() as i32;
    let height = (rel_height * dst.height as f64).round() as i32;
    WindowRect::new(
        dst.left + (rel_left * dst.width as f64).round() as i32,
        dst.top + (rel_top * dst.height as f64).round() as i32,
        width,
        height,
    )
}

/// Proportional map plus explicit DPI scaling (WIN-05): as
/// [`map_to_monitor`], but the mapped size is additionally scaled by
/// `dst.dpi / src.dpi` and re-centred on the proportional centre.
pub fn map_rect_with_dpi(
    current: &WindowRect,
    src: &MonitorWorkArea,
    dst: &MonitorWorkArea,
) -> WindowRect {
    let base = map_to_monitor(current, src, dst);
    if src.dpi == 0 || dst.dpi == 0 || src.dpi == dst.dpi {
        return base;
    }
    let factor = dst.dpi as f64 / src.dpi as f64;
    let width = ((base.width as f64 * factor).round() as i32).max(1);
    let height = ((base.height as f64 * factor).round() as i32).max(1);
    WindowRect::new(
        base.center_x() - width / 2,
        base.center_y() - height / 2,
        width,
        height,
    )
}

/// Next/Previous display index with wrap-around (WIN-05).
/// `current_index` is the monitor the window is on; returns the
/// `(target_index, target)` pair, or `None` when there is only one
/// monitor (or none).
///
/// WIN-09: the map is DPI-aware ([`map_rect_with_dpi`]): a window
/// that kept its proportional size on a 200%-DPI panel shrinks when
/// it lands on a 100%-DPI panel, and vice versa. With equal DPI this
/// is exactly the proportional map, so WIN-05 behaviour is
/// unchanged.
pub fn next_display(
    current: &WindowRect,
    monitors: &[MonitorWorkArea],
    current_index: usize,
) -> Option<(usize, WindowRect)> {
    step_display(current, monitors, current_index, 1)
}

/// Previous display index with wrap-around (WIN-05).
pub fn prev_display(
    current: &WindowRect,
    monitors: &[MonitorWorkArea],
    current_index: usize,
) -> Option<(usize, WindowRect)> {
    step_display(current, monitors, current_index, -1)
}

fn step_display(
    current: &WindowRect,
    monitors: &[MonitorWorkArea],
    current_index: usize,
    direction: i32,
) -> Option<(usize, WindowRect)> {
    if monitors.len() <= 1 {
        return None;
    }
    let len = monitors.len() as i32;
    let index = current_index as i32;
    let target = (index + direction).rem_euclid(len) as usize;
    let mapped = map_rect_with_dpi(
        current,
        &monitors[current_index.min(monitors.len() - 1)],
        &monitors[target],
    );
    Some((target, mapped))
}

/// Insets `rect` by the gaps for its situation on `monitor`
/// (WIN-12): outer sides (flush with the work-area edge) are
/// inset by `screen_gap`, inner sides (facing a neighbour) by
/// `window_gap / 2`, so two adjacent tiles share exactly
/// `window_gap` pixels and the outer edge sits `screen_gap`
/// from the edge. Zero gaps are the identity. The result never
/// goes negative in size.
pub fn apply_gaps(rect: &WindowRect, monitor: &MonitorWorkArea, gaps: &WmGaps) -> WindowRect {
    let gaps = gaps.clamped();
    if gaps.is_zero() {
        return *rect;
    }
    let outer = gaps.screen_gap;
    let inner = gaps.window_gap / 2;
    let left = if rect.left <= monitor.left {
        outer
    } else {
        inner
    };
    let right = if rect.right() >= monitor.right() {
        outer
    } else {
        inner
    };
    let top = if rect.top <= monitor.top {
        outer
    } else {
        inner
    };
    let bottom = if rect.bottom() >= monitor.bottom() {
        outer
    } else {
        inner
    };
    WindowRect::new(
        rect.left + left,
        rect.top + top,
        (rect.width - left - right).max(0),
        (rect.height - top - bottom).max(0),
    )
}

/// The inner work area after the screen gap (WIN-12): the
/// `rcWork` rect pulled in by `screen_gap` on every side. Uses the
/// clamped screen gap only (the window gap separates tiles, it
/// does not shrink the usable area).
pub fn inset_work_area(monitor: &MonitorWorkArea, gaps: &WmGaps) -> WindowRect {
    let gap = gaps.clamped().screen_gap;
    if gap <= 0 {
        return monitor.rect();
    }
    WindowRect::new(
        monitor.left + gap,
        monitor.top + gap,
        (monitor.width - gap * 2).max(0),
        (monitor.height - gap * 2).max(0),
    )
}

/// Clamps one axis coordinate so a window of `size` stays inside
/// `[origin + gap, origin + span - gap - size]` (or sits at the
/// inner origin when it does not fit).
fn clamp_axis(position: i32, origin: i32, span: i32, gap: i32, size: i32) -> i32 {
    let low = origin + gap;
    let high = origin + span - gap - size;
    if high < low {
        low
    } else {
        position.clamp(low, high)
    }
}

/// Move to the screen edge in `direction`, preserving size
/// (WIN-08).
///
/// The moving edge lands `screen_gap` from the work-area edge;
/// the other axis is clamped inside the gapped area so a window
/// pushed to the edge never slides off screen. A window larger
/// than the gapped area is first shrunk to fit (its size is
/// otherwise preserved exactly). Zero gaps land exactly on the
/// edge. This is distinct from WIN-06 nudging
/// ([`move_rect`]): it is a jump to the edge, not a step.
pub fn move_to_edge_rect(
    current: &WindowRect,
    direction: MoveDirection,
    monitor: &MonitorWorkArea,
    gaps: &WmGaps,
) -> WindowRect {
    let gap = gaps.clamped().screen_gap;
    let inner_w = (monitor.width - gap * 2).max(1);
    let inner_h = (monitor.height - gap * 2).max(1);
    let width = current.width.clamp(1, inner_w);
    let height = current.height.clamp(1, inner_h);
    match direction {
        MoveDirection::Left => WindowRect::new(
            monitor.left + gap,
            clamp_axis(current.top, monitor.top, monitor.height, gap, height),
            width,
            height,
        ),
        MoveDirection::Right => WindowRect::new(
            monitor.right() - gap - width,
            clamp_axis(current.top, monitor.top, monitor.height, gap, height),
            width,
            height,
        ),
        MoveDirection::Up => WindowRect::new(
            clamp_axis(current.left, monitor.left, monitor.width, gap, width),
            monitor.top + gap,
            width,
            height,
        ),
        MoveDirection::Down => WindowRect::new(
            clamp_axis(current.left, monitor.left, monitor.width, gap, width),
            monitor.bottom() - gap - height,
            width,
            height,
        ),
    }
}

/// Moves to an exact position `(x, y)`, preserving size (WIN-10
/// "Move Window, e.g. 100,100"). No clamping: the caller may
/// intentionally place a window partially off the primary
/// monitor (negative coordinates are legal for monitors left of
/// the primary), so the exact values win verbatim.
pub fn move_to_position(current: &WindowRect, x: i32, y: i32) -> WindowRect {
    WindowRect::new(x, y, current.width, current.height)
}

/// Resizes to exact dimensions `(w, h)`, preserving position
/// (WIN-10 "Resize Window"). Sizes are clamped to
/// `1..=work-area` so a typo (or a huge parsed value) cannot
/// create an off-screen giant window.
pub fn resize_to(
    current: &WindowRect,
    width: i32,
    height: i32,
    monitor: &MonitorWorkArea,
) -> WindowRect {
    WindowRect::new(
        current.left,
        current.top,
        width.clamp(1, monitor.width.max(1)),
        height.clamp(1, monitor.height.max(1)),
    )
}

/// One gap-aware grid cell (WIN-11 primitive): column/row inside
/// a `cols` x `rows` overlay on `monitor`, inset by `gaps`.
pub fn grid_cell_rect(
    monitor: &MonitorWorkArea,
    col: usize,
    row: usize,
    cols: usize,
    rows: usize,
    gaps: &WmGaps,
) -> WindowRect {
    if cols == 0 || rows == 0 {
        return WindowRect::new(monitor.left, monitor.top, 0, 0);
    }
    apply_gaps(
        &grid_rect(monitor, col.min(cols - 1), row.min(rows - 1), cols, rows),
        monitor,
        gaps,
    )
}

/// The union of grid cells from `(col1, row1)` to `(col2, row2)`
/// inclusive (WIN-11 two-keypress selection), gap-aware. The
/// corners may be given in either order.
#[allow(clippy::too_many_arguments)] // grid range needs both corners plus monitor/spec/gaps
pub fn grid_range_rect(
    monitor: &MonitorWorkArea,
    col1: usize,
    row1: usize,
    col2: usize,
    row2: usize,
    cols: usize,
    rows: usize,
    gaps: &WmGaps,
) -> WindowRect {
    if cols == 0 || rows == 0 {
        return WindowRect::new(monitor.left, monitor.top, 0, 0);
    }
    let (c1, c2) = (col1.min(col2), col1.max(col2));
    let (r1, r2) = (row1.min(row2), row1.max(row2));
    let (left, width) = span_range(
        monitor.left,
        monitor.width,
        c1 as f64 / cols as f64,
        (c2 + 1) as f64 / cols as f64,
    );
    let (top, height) = span_range(
        monitor.top,
        monitor.height,
        r1 as f64 / rows as f64,
        (r2 + 1) as f64 / rows as f64,
    );
    apply_gaps(&WindowRect::new(left, top, width, height), monitor, gaps)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor() -> MonitorWorkArea {
        MonitorWorkArea::new(0, 0, 1920, 1040)
    }

    #[test]
    fn halves_partition_the_work_area() {
        let monitor = monitor();
        assert_eq!(
            half_rect(&monitor, HalfSide::Left),
            WindowRect::new(0, 0, 960, 1040)
        );
        assert_eq!(
            half_rect(&monitor, HalfSide::Right),
            WindowRect::new(960, 0, 960, 1040)
        );
        assert_eq!(
            half_rect(&monitor, HalfSide::Top),
            WindowRect::new(0, 0, 1920, 520)
        );
        assert_eq!(
            half_rect(&monitor, HalfSide::Bottom),
            WindowRect::new(0, 520, 1920, 520)
        );
        // Odd widths share the edge exactly (no gap/overlap).
        let narrow = MonitorWorkArea::new(0, 0, 1001, 701);
        let left = half_rect(&narrow, HalfSide::Left);
        let right = half_rect(&narrow, HalfSide::Right);
        assert_eq!(left.right(), right.left);
        assert_eq!(left.width + right.width, 1001);
        // Negative origins are honoured.
        let shifted = MonitorWorkArea::new(-1440, 0, 1440, 900);
        assert_eq!(
            half_rect(&shifted, HalfSide::Left),
            WindowRect::new(-1440, 0, 720, 900)
        );
        assert_eq!(
            half_rect(&shifted, HalfSide::Right),
            WindowRect::new(-720, 0, 720, 900)
        );
    }

    #[test]
    fn half_cycle_runs_one_half_two_thirds_one_third() {
        let monitor = monitor();
        assert_eq!(HALF_CYCLE, [0.5, 2.0 / 3.0, 1.0 / 3.0]);
        let first = next_half_step(None);
        assert_eq!(
            first,
            HalfStep {
                fraction: 0.5,
                index: 0
            }
        );
        let second = next_half_step(Some(first));
        assert!((second.fraction - 2.0 / 3.0).abs() < 1e-12 && second.index == 1);
        let third = next_half_step(Some(second));
        assert!((third.fraction - 1.0 / 3.0).abs() < 1e-12 && third.index == 2);
        assert_eq!(next_half_step(Some(third)), first, "cycle wraps");

        // Cyclic planning advances on repeat and starts fresh otherwise.
        let current = WindowRect::new(100, 100, 800, 600);
        let (rect, step) = plan_half_cyclic(&current, &monitor, HalfSide::Left);
        assert_eq!(step.fraction, 0.5);
        assert_eq!(rect, WindowRect::new(0, 0, 960, 1040));
        let (next, step) = plan_half_cyclic(&rect, &monitor, HalfSide::Left);
        assert!((step.fraction - 2.0 / 3.0).abs() < 1e-12);
        assert_eq!(next, WindowRect::new(0, 0, 1280, 1040));
        let (next, _) = plan_half_cyclic(&next, &monitor, HalfSide::Left);
        assert_eq!(next, WindowRect::new(0, 0, 640, 1040));
        // Detection tolerates 2 px of frame noise.
        assert_eq!(
            detect_half_step(&WindowRect::new(0, 0, 962, 1040), &monitor, HalfSide::Left),
            Some(HalfStep {
                fraction: 0.5,
                index: 0
            })
        );
        assert_eq!(detect_half_step(&current, &monitor, HalfSide::Left), None);
        // needs_restore is the SW_RESTORE-first guard helper.
        assert!(needs_restore(true));
        assert!(!needs_restore(false));
    }

    #[test]
    fn thirds_and_two_thirds_partition_the_width() {
        let monitor = monitor();
        assert_eq!(
            third_rect(&monitor, ThirdKind::FirstThird),
            WindowRect::new(0, 0, 640, 1040)
        );
        assert_eq!(
            third_rect(&monitor, ThirdKind::CenterThird),
            WindowRect::new(640, 0, 640, 1040)
        );
        assert_eq!(
            third_rect(&monitor, ThirdKind::LastThird),
            WindowRect::new(1280, 0, 640, 1040)
        );
        assert_eq!(
            third_rect(&monitor, ThirdKind::FirstTwoThirds),
            WindowRect::new(0, 0, 1280, 1040)
        );
        assert_eq!(
            third_rect(&monitor, ThirdKind::LastTwoThirds),
            WindowRect::new(640, 0, 1280, 1040)
        );
    }

    #[test]
    fn quarters_fourths_and_sixths_tile() {
        let monitor = monitor();
        assert_eq!(
            quarter_rect(&monitor, Quarter::TopLeft),
            WindowRect::new(0, 0, 960, 520)
        );
        assert_eq!(
            quarter_rect(&monitor, Quarter::TopRight),
            WindowRect::new(960, 0, 960, 520)
        );
        assert_eq!(
            quarter_rect(&monitor, Quarter::BottomLeft),
            WindowRect::new(0, 520, 960, 520)
        );
        assert_eq!(
            quarter_rect(&monitor, Quarter::BottomRight),
            WindowRect::new(960, 520, 960, 520)
        );
        assert_eq!(
            fourth_rect(&monitor, Fourth::First),
            WindowRect::new(0, 0, 480, 1040)
        );
        assert_eq!(
            fourth_rect(&monitor, Fourth::Fourth),
            WindowRect::new(1440, 0, 480, 1040)
        );
        assert_eq!(
            sixth_rect(&monitor, Sixth::TopCenter),
            WindowRect::new(640, 0, 640, 520)
        );
        assert_eq!(
            sixth_rect(&monitor, Sixth::BottomRight),
            WindowRect::new(1280, 520, 640, 520)
        );
    }

    #[test]
    fn center_maximize_and_width_height_variants() {
        let monitor = monitor();
        let current = WindowRect::new(100, 100, 800, 600);
        assert_eq!(
            center_rect(&current, &monitor),
            WindowRect::new(560, 220, 800, 600)
        );
        assert_eq!(maximize_rect(&monitor), WindowRect::new(0, 0, 1920, 1040));
        assert_eq!(
            maximize_width_rect(&current, &monitor),
            WindowRect::new(0, 100, 1920, 600)
        );
        assert_eq!(
            maximize_height_rect(&current, &monitor),
            WindowRect::new(100, 0, 800, 1040)
        );
        // Centre clamps oversized windows to the work area.
        let huge = WindowRect::new(-100, -50, 3000, 2000);
        assert_eq!(
            center_rect(&huge, &monitor),
            WindowRect::new(0, 0, 1920, 1040)
        );
    }

    #[test]
    fn almost_maximize_and_reasonable_size_respect_config() {
        let monitor = monitor();
        let config = WmConfig::default();
        let rect = almost_maximize_rect(&monitor, &config);
        // 90% of 1920x1040, centred.
        assert_eq!(rect, WindowRect::new(96, 52, 1728, 936));
        let eighty_five = WmConfig {
            almost_max_percent: 85,
            ..WmConfig::default()
        };
        assert_eq!(
            almost_maximize_rect(&monitor, &eighty_five),
            WindowRect::new(144, 78, 1632, 884)
        );
        // Reasonable: 60% up to 1025x900, centred: width caps at 1025.
        let reasonable = reasonable_rect(&monitor, &config);
        assert_eq!(reasonable, WindowRect::new(447, 208, 1025, 624));
    }

    #[test]
    fn fullscreen_uses_the_full_monitor_rect() {
        let monitor = MonitorWorkArea::new(0, 0, 1920, 1040)
            .with_full_rect(WindowRect::new(0, 0, 1920, 1080));
        assert_eq!(fullscreen_rect(&monitor), WindowRect::new(0, 0, 1920, 1080));
        assert_ne!(fullscreen_rect(&monitor), maximize_rect(&monitor));
    }

    #[test]
    fn move_resize_and_scale_are_bounded() {
        let monitor = monitor();
        let config = WmConfig::default();
        let current = WindowRect::new(100, 100, 800, 600);
        assert_eq!(
            move_rect(&current, MoveDirection::Right, 100, &monitor),
            WindowRect::new(200, 100, 800, 600)
        );
        assert_eq!(
            move_rect(&current, MoveDirection::Up, 50, &monitor),
            WindowRect::new(100, 50, 800, 600)
        );
        // Moving far left keeps at least 48 px visible.
        let far = move_rect(&current, MoveDirection::Left, 5000, &monitor);
        assert_eq!(far.right(), 48);
        // Resize steps grow/shrink about the centre.
        assert_eq!(
            resize_width(&current, 50, &monitor),
            WindowRect::new(75, 100, 850, 600)
        );
        assert_eq!(
            resize_height(&current, -50, &monitor),
            WindowRect::new(100, 125, 800, 550)
        );
        // Scale up/out: larger than current, clamped to the work area.
        let larger = make_larger(&current, &monitor, &config);
        assert!(larger.width > current.width && larger.height > current.height);
        let smaller = make_smaller(&larger, &monitor, &config);
        assert!(smaller.nearly_equals(&current, 1));
    }

    #[test]
    fn proportional_monitor_map_preserves_relative_rect() {
        let src = MonitorWorkArea::new(0, 0, 1920, 1040);
        let dst = MonitorWorkArea::new(1920, 0, 2560, 1440);
        // Left-half window on src -> left-half window on dst.
        let half = WindowRect::new(0, 0, 960, 1040);
        assert_eq!(
            map_to_monitor(&half, &src, &dst),
            WindowRect::new(1920, 0, 1280, 1440)
        );
        // Fully maximized maps to fully maximized.
        let full = maximize_rect(&src);
        assert_eq!(map_to_monitor(&full, &src, &dst), maximize_rect(&dst));
        // DPI scaling shrinks the size when moving to a lower-DPI panel.
        let hi = MonitorWorkArea::with_dpi(0, 0, 1920, 1040, 192);
        let lo = MonitorWorkArea::with_dpi(0, 0, 1920, 1040, 96);
        let scaled = map_rect_with_dpi(&half, &hi, &lo);
        assert_eq!(scaled.width, 480);
        assert_eq!(scaled.height, 520);
        assert_eq!(
            map_rect_with_dpi(&half, &hi, &hi),
            map_to_monitor(&half, &hi, &hi)
        );
    }

    #[test]
    fn next_and_prev_display_wrap_around() {
        let monitors = [
            MonitorWorkArea::new(0, 0, 1920, 1040),
            MonitorWorkArea::new(1920, 0, 1440, 1440),
        ];
        let current = WindowRect::new(0, 0, 960, 1040);
        let (index, rect) = next_display(&current, &monitors, 0).expect("two monitors");
        assert_eq!(index, 1);
        assert_eq!(rect, WindowRect::new(1920, 0, 720, 1440));
        let (index, _) = next_display(&rect, &monitors, 1).expect("wraps");
        assert_eq!(index, 0, "next past the last wraps to the first");
        let (index, _) = prev_display(&current, &monitors, 0).expect("wraps back");
        assert_eq!(index, 1, "prev before the first wraps to the last");
        assert_eq!(next_display(&current, &monitors[..1], 0), None);
        assert_eq!(next_display(&current, &[], 0), None);
    }

    #[test]
    fn next_display_scales_for_dpi_across_monitors() {
        // Same-resolution panels, different DPI (WIN-09): the
        // proportional rect is reproduced, then the size is
        // scaled by dst.dpi / src.dpi.
        let hi = MonitorWorkArea::with_dpi(0, 0, 1920, 1040, 192);
        let lo = MonitorWorkArea::with_dpi(1920, 0, 1920, 1040, 96);
        let monitors = [hi, lo];
        let current = WindowRect::new(0, 0, 960, 1040);
        let (index, rect) = next_display(&current, &monitors, 0).expect("two monitors");
        assert_eq!(index, 1);
        // Proportional left-half is 1920,0 960x1040, then halved
        // by DPI and re-centred: 480x520 at (2160, 260).
        assert_eq!(rect, WindowRect::new(2160, 260, 480, 520));
        // Back to the hi-DPI panel doubles the size again.
        let (index, back) = next_display(&rect, &monitors, 1).expect("wraps");
        assert_eq!(index, 0);
        assert_eq!(back.width, 960);
        assert_eq!(back.height, 1040);
    }

    #[test]
    fn move_to_edge_preserves_size_and_respects_screen_gap() {
        let monitor = MonitorWorkArea::new(0, 0, 1920, 1040);
        let current = WindowRect::new(100, 100, 800, 600);
        let no_gaps = WmGaps::zero();
        assert_eq!(
            move_to_edge_rect(&current, MoveDirection::Left, &monitor, &no_gaps),
            WindowRect::new(0, 100, 800, 600)
        );
        assert_eq!(
            move_to_edge_rect(&current, MoveDirection::Right, &monitor, &no_gaps),
            WindowRect::new(1120, 100, 800, 600)
        );
        assert_eq!(
            move_to_edge_rect(&current, MoveDirection::Up, &monitor, &no_gaps),
            WindowRect::new(100, 0, 800, 600)
        );
        assert_eq!(
            move_to_edge_rect(&current, MoveDirection::Down, &monitor, &no_gaps),
            WindowRect::new(100, 440, 800, 600)
        );
        // With an 8 px screen gap the moving edge stops 8 px short.
        let gaps = WmGaps::new(8, 0);
        assert_eq!(
            move_to_edge_rect(&current, MoveDirection::Left, &monitor, &gaps),
            WindowRect::new(8, 100, 800, 600)
        );
        assert_eq!(
            move_to_edge_rect(&current, MoveDirection::Right, &monitor, &gaps),
            WindowRect::new(1112, 100, 800, 600)
        );
        // Secondary monitor with a negative origin works the same.
        let shifted = MonitorWorkArea::new(-1440, 0, 1440, 900);
        assert_eq!(
            move_to_edge_rect(&current, MoveDirection::Left, &shifted, &no_gaps),
            WindowRect::new(-1440, 100, 800, 600)
        );
        // Oversized windows shrink to the gapped area instead of
        // being placed off-screen.
        let huge = WindowRect::new(0, 0, 5000, 5000);
        let fitted = move_to_edge_rect(&huge, MoveDirection::Left, &monitor, &gaps);
        assert_eq!(fitted, WindowRect::new(8, 8, 1904, 1024));
    }

    #[test]
    fn exact_move_and_resize_keep_the_other_axis() {
        let monitor = monitor();
        let current = WindowRect::new(100, 100, 800, 600);
        // Move preserves size; negative coords are kept verbatim.
        assert_eq!(
            move_to_position(&current, 100, 100),
            WindowRect::new(100, 100, 800, 600)
        );
        assert_eq!(
            move_to_position(&current, -800, -50),
            WindowRect::new(-800, -50, 800, 600)
        );
        // Resize preserves position and clamps to the work area.
        assert_eq!(
            resize_to(&current, 640, 480, &monitor),
            WindowRect::new(100, 100, 640, 480)
        );
        assert_eq!(
            resize_to(&current, 99999, 0, &monitor),
            WindowRect::new(100, 100, 1920, 1)
        );
    }

    #[test]
    fn gaps_inset_outer_by_screen_gap_and_inner_by_half_window_gap() {
        let gaps = WmGaps::new(8, 8);
        let monitor = MonitorWorkArea::new(0, 0, 1920, 1040);
        // Left half: outer sides (left/top/bottom) inset by the
        // screen gap 8, the inner side (right) by window_gap/2 = 4.
        let tiled = apply_gaps(&WindowRect::new(0, 0, 960, 1040), &monitor, &gaps);
        assert_eq!(tiled, WindowRect::new(8, 8, 948, 1024));
        // Zero gaps are the identity.
        assert_eq!(
            apply_gaps(&WindowRect::new(5, 6, 100, 50), &monitor, &WmGaps::zero()),
            WindowRect::new(5, 6, 100, 50)
        );
        // Two neighbours share exactly window_gap pixels.
        let left = apply_gaps(&WindowRect::new(0, 0, 960, 1040), &monitor, &gaps);
        let right = apply_gaps(&WindowRect::new(960, 0, 960, 1040), &monitor, &gaps);
        assert_eq!(right.left - left.right(), 8);
        assert_eq!(left.left - monitor.left, 8, "outer = screen_gap");
        assert_eq!(monitor.right() - right.right(), 8, "outer = screen_gap");
        // Inset work area and oversized-gap clamping.
        assert_eq!(
            inset_work_area(&monitor, &WmGaps::new(8, 16)),
            WindowRect::new(8, 8, 1904, 1024)
        );
        assert_eq!(inset_work_area(&monitor, &WmGaps::zero()), monitor.rect());
        assert_eq!(
            apply_gaps(&WindowRect::new(0, 0, 10, 10), &monitor, &gaps).width,
            0
        );
    }
}
