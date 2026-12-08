//! Windowed / virtualized list rendering for the launcher's long lists.
//!
//! Clipboard History, File Search, the Emoji Picker and Extensions all hold
//! lists that can reach tens of thousands of rows. Building one element per
//! entry makes layout and paint cost proportional to the *list* instead of the
//! *window*, so those surfaces go through this module: every frame builds only
//! the rows the viewport can actually show (plus a small overscan), and two
//! spacer divs carry the height of the rows that were skipped, so the scroll
//! extent — and therefore the scrollbar, the scroll offset and the row pitch —
//! stays pixel-exact over the whole list:
//!
//! ```text
//! ┌ column (the scroll container) ───────────┐
//! │ div().h(px(start * row_height))          │  top spacer: rows before `start`
//! │ row `start`          ┐                   │
//! │ row `start + 1`      │ rendered rows     │  O(viewport + 2 * overscan)
//! │ …                    ┘                   │
//! │ div().h(px((total - end) * row_height))  │  bottom spacer: rows after `end`
//! └──────────────────────────────────────────┘
//! ```
//!
//! [`compute`] is the whole geometry: pure, allocation-free and clamped on
//! hostile input (empty list, 100 k rows, `NaN` / negative scroll offsets, a
//! `NaN` viewport). [`ensure_selected_window`] is the fallback for the frames
//! that have no scroll offset yet — the first frame of a window and every
//! headless / lab render — and anchors the window on the selection, so a long
//! list never paints its top while the selection sits at row 40 000.
//! [`virtual_column`] builds the window itself, so the caller keeps owning its
//! scroll container, its section headers and its padding: swap the
//! `for row in rows` loop for one call and the scroll extent still comes out
//! pixel-exact while the node count is bounded by the viewport.
//!
//! The row pitch is always a parameter: no size is defined here, so
//! `docs/spec/design-tokens.toml` (through `zug_ui::Tokens`) stays the only
//! place dimensions come from (AGENTS.md §8). The single exception is
//! [`ensure_selected_window`], which has no pitch argument and therefore reads
//! the canonical `[layout].row_height` token; callers rendering at another
//! pitch use [`ensure_selected_window_at`].

use gpui::{div, px, AnyElement, Div, ParentElement, ScrollHandle, Styled};
use zug_ui::Tokens;

/// Rows painted beyond each edge of the viewport, so a wheel step or a reveal
/// lands on rows that already exist instead of a blank band.
pub const DEFAULT_OVERSCAN: usize = 3;

/// A half-open row window `start..end` plus the two spacer heights that keep
/// the scroll extent exact.
///
/// `start..end` is what gets built this frame; the spacers stand in for the
/// rows on either side, so a caller can paint `top_spacer_px`, the rows, then
/// `bottom_spacer_px` and the column's height is the full list height.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VirtualRange {
    /// First row to build (inclusive).
    pub start: usize,
    /// Row after the last one to build (exclusive).
    pub end: usize,
    /// Height of the rows before [`start`](Self::start), in pixels.
    pub top_spacer_px: f32,
    /// Height of the rows after [`end`](Self::end), in pixels.
    pub bottom_spacer_px: f32,
}

impl VirtualRange {
    /// Nothing to build and no scroll extent: an empty list, or a pitch that
    /// cannot be divided by.
    pub const EMPTY: Self = Self {
        start: 0,
        end: 0,
        top_spacer_px: 0.0,
        bottom_spacer_px: 0.0,
    };

    /// Number of rows this window builds.
    pub fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    /// No rows to build.
    pub fn is_empty(&self) -> bool {
        self.end <= self.start
    }

    /// Whether `row` is inside the window.
    pub fn contains(&self, row: usize) -> bool {
        row >= self.start && row < self.end
    }

    /// The rows to build, ready for `for row in range.rows()`.
    pub fn rows(&self) -> std::ops::Range<usize> {
        self.start..self.end
    }

    /// Total scroll extent the window represents: top spacer, the rows it
    /// builds, bottom spacer. Equals `total_rows * row_height` by
    /// construction (`ui_virtual`'s budget invariant).
    pub fn scroll_height_px(&self, row_height: f32) -> f32 {
        self.top_spacer_px + self.len() as f32 * row_height + self.bottom_spacer_px
    }
}

/// `value` when it is finite, `0.0` otherwise — so a `NaN` scroll offset or a
/// `NaN` viewport degrades to "the top of the list" instead of poisoning every
/// derived index.
fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}

/// A row pitch that can be divided by. `None` for non-finite and
/// non-positive pitches, which have no meaningful row geometry.
fn row_pitch(row_height: f32) -> Option<f32> {
    if row_height.is_finite() && row_height > 0.0 {
        Some(row_height)
    } else {
        None
    }
}

/// How many rows a viewport of `viewport_height` can show: the row that
/// straddles the bottom edge counts, and a viewport that shows nothing (zero
/// height, `NaN`, before first layout) still counts one row so a non-empty
/// list never paints an empty window.
fn rows_fitting(viewport_height: f32, row_height: f32) -> usize {
    let Some(row_height) = row_pitch(row_height) else {
        return 1;
    };
    let height = finite_or_zero(viewport_height).max(0.0);
    ((height / row_height).ceil() as usize).max(1)
}

/// The row window for a measured scroll offset.
///
/// * `total_rows` — length of the whole list.
/// * `row_height` — row pitch in pixels (`[layout].row_height`); non-finite or
///   `<= 0` yields [`VirtualRange::EMPTY`].
/// * `viewport_height` — height of the scrolled viewport in pixels.
/// * `scroll_offset_y` — how far the list is scrolled **down**, in pixels,
///   `0.0` at the top. Note this is the opposite sign to GPUI's
///   [`ScrollHandle::offset`], whose `y` goes negative as the list scrolls
///   down; [`virtual_column`] negates it for you.
/// * `overscan` — extra rows painted on each side of the visible band.
///
/// The offset is clamped into `0..=(content - viewport)`, so an overscroll, a
/// negative offset (bounce) or a stale offset after the list shrank all land on
/// a real row instead of an empty band, and `NaN` / infinite input is treated
/// as `0.0` (for the offset) or as a zero-height viewport (for the viewport).
///
/// The returned window is never empty for a non-empty list, and its spacers
/// always add up to `total_rows * row_height` (see
/// [`VirtualRange::scroll_height_px`]) because they are derived from row
/// indices, not from the offset.
pub fn compute(
    total_rows: usize,
    row_height: f32,
    viewport_height: f32,
    scroll_offset_y: f32,
    overscan: usize,
) -> VirtualRange {
    let Some(row_height) = row_pitch(row_height) else {
        return VirtualRange::EMPTY;
    };
    if total_rows == 0 {
        return VirtualRange::EMPTY;
    }
    let viewport_height = finite_or_zero(viewport_height).max(0.0);
    let content_height = total_rows as f32 * row_height;
    let max_scroll = (content_height - viewport_height).max(0.0);
    let scroll_offset_y = finite_or_zero(scroll_offset_y).clamp(0.0, max_scroll);
    let visible = rows_fitting(viewport_height, row_height).min(total_rows);
    // The last page can never be scrolled past the top edge: clamping here is
    // what keeps a huge list from painting a near-empty band at its own end.
    let first_visible = ((scroll_offset_y / row_height).floor() as usize)
        .min(total_rows.saturating_sub(visible));
    let start = first_visible.saturating_sub(overscan);
    let end = first_visible
        .saturating_add(visible)
        .saturating_add(overscan)
        .min(total_rows);
    range(start, end, total_rows, row_height)
}

/// [`ensure_selected_window`] at an explicit row pitch.
///
/// Same window, but the row height is a parameter instead of the
/// `[layout].row_height` token, which is what [`virtual_column`] wants: it
/// builds rows at the pitch its caller asked for, so its fallback spacer maths
/// has to use that same pitch.
///
/// The selection is clamped into the list and is always inside the returned
/// window. The window is centred on it, slid back so it stays full at the
/// bottom edge, and then widened by `overscan` on both sides.
pub fn ensure_selected_window_at(
    total_rows: usize,
    selected: usize,
    max_visible: usize,
    overscan: usize,
    row_height: f32,
) -> VirtualRange {
    let Some(row_height) = row_pitch(row_height) else {
        return VirtualRange::EMPTY;
    };
    if total_rows == 0 {
        return VirtualRange::EMPTY;
    }
    let visible = max_visible.max(1).min(total_rows);
    // A stale selection (the list shrank under it) still reveals a real row.
    let selected = selected.min(total_rows - 1);
    let start = selected.saturating_sub(visible / 2);
    let end = start.saturating_add(visible).min(total_rows);
    // At the bottom edge `end` is the list end, so sliding back by one full
    // page keeps the window full instead of half-empty.
    let start = end.saturating_sub(visible);
    range(
        start.saturating_sub(overscan),
        end.saturating_add(overscan).min(total_rows),
        total_rows,
        row_height,
    )
}

/// The windowed slice anchored on `selected`, for the frames that have no
/// scroll offset yet: the first frame of a real window (nothing is laid out, so
/// [`ScrollHandle::bounds`] is still empty) and every headless / lab render.
///
/// `selected` is always inside `start..end`, which is the point: a 100 k-row
/// list must not paint its first rows while the highlight is at row 40 000.
///
/// The selection is centred in a `max_visible`-row page that is widened by
/// `overscan` on both sides and slid back at the end of the list, so the window
/// stays full at both edges. `selected` is clamped into `total_rows - 1`; an
/// empty list gives [`VirtualRange::EMPTY`].
///
/// The spacers are built at the canonical `[layout].row_height` token because
/// this entry point has no pitch argument. A surface rendering at another pitch
/// calls [`ensure_selected_window_at`] instead.
pub fn ensure_selected_window(
    total_rows: usize,
    selected: usize,
    max_visible: usize,
    overscan: usize,
) -> VirtualRange {
    ensure_selected_window_at(
        total_rows,
        selected,
        max_visible,
        overscan,
        Tokens::get().layout.row_height,
    )
}

/// Smallest `scroll_offset_y` (scrolled **down**, like [`compute`]'s argument)
/// that brings `row` fully into view, given the current offset.
///
/// Returns `offset_y` unchanged when the row is already visible, so a caller can
/// run it on every frame without fighting the wheel. `0.0` for an empty list or
/// a pitch that cannot be divided by.
///
/// A virtualized list cannot lean on [`ScrollHandle::scroll_to_item`] the way a
/// fully painted one does — the child index of a row changes as the window
/// moves — so keyboard reveals go through this function and then
/// `ScrollHandle::set_offset(point(px(0.0), px(-new_offset)))`.
pub fn reveal_offset(
    total_rows: usize,
    row: usize,
    row_height: f32,
    viewport_height: f32,
    offset_y: f32,
) -> f32 {
    let Some(row_height) = row_pitch(row_height) else {
        return 0.0;
    };
    if total_rows == 0 {
        return 0.0;
    }
    let viewport_height = finite_or_zero(viewport_height).max(0.0);
    let max_scroll = (total_rows as f32 * row_height - viewport_height).max(0.0);
    let offset_y = finite_or_zero(offset_y).clamp(0.0, max_scroll);
    let row = row.min(total_rows - 1);
    let top = row as f32 * row_height;
    let bottom = top + row_height;
    let wanted = if top < offset_y {
        // Above the viewport: scroll the row's top edge to the top edge.
        top
    } else if bottom > offset_y + viewport_height {
        // Below the viewport: scroll the row's bottom edge to the bottom edge.
        bottom - viewport_height
    } else {
        offset_y
    };
    wanted.clamp(0.0, max_scroll)
}

/// The windowed rows of a long list between two height spacers, built at
/// O(viewport + 2 * overscan).
///
/// This is the one function a long-list surface needs — Clipboard History, File
/// Search, the Emoji Picker, Extensions. It returns **only the column**: the
/// caller keeps its own scroll container
/// (`div().id(..).flex_1().min_h(px(0.0)).overflow_y_scroll().track_scroll(scroll)`)
/// and its own section headers, and swaps the `for row in rows` loop for this
/// call, so the scroll extent still comes out pixel-exact while the node count
/// is bounded by the viewport rather than by the list.
///
/// * `scroll` — that container's handle, so the window can follow the real
///   offset (GPUI reports it negative-down; the sign is flipped here). `None`
///   (lab, standalone, previews) keeps the selection-anchored window, which is
///   what a headless render has anyway. A handle GPUI has not measured yet also
///   gets the selection-anchored window, so the first frame already shows the
///   selection instead of the top of a 100 k-row list.
/// * `render_row` — builds one row for a row index. Called only for
///   `start..end`, so a row may be as expensive as it likes.
/// * `viewport_height` — the container's height; used for the selection
///   fallback and ignored once the handle reports a measured height.
///
/// A zero-height spacer is never built, so a list that fits its viewport
/// paints exactly its rows and nothing else.
///
/// ```ignore
/// div()
///     .id("zug-clipboard-list")
///     .flex()
///     .flex_col()
///     .flex_1()
///     .min_h(px(0.0))
///     .overflow_y_scroll()
///     .track_scroll(&state.scroll)
///     .child(virtual_column(
///         rows.len(),
///         layout.row_height,
///         layout.list_height,
///         selection,
///         DEFAULT_OVERSCAN,
///         Some(&state.scroll),
///         |row| clip_row(&rows[row], row == selection).into_any_element(),
///     ))
/// ```
pub fn virtual_column<F>(
    total_rows: usize,
    row_height: f32,
    viewport_height: f32,
    selected: usize,
    overscan: usize,
    scroll: Option<&ScrollHandle>,
    render_row: F,
) -> Div
where
    F: FnMut(usize) -> AnyElement,
{
    let window = window_for(
        total_rows,
        row_height,
        viewport_height,
        selected,
        overscan,
        scroll,
    );
    // `flex_shrink_0` on the column and on every child: the column is taller
    // than its viewport by design, and a shrinkable spacer (or row) would
    // silently compress the geometry this module exists to keep exact.
    let mut column = div().flex().flex_col().flex_shrink_0();
    if window.top_spacer_px > 0.0 {
        column = column.child(div().flex_shrink_0().h(px(window.top_spacer_px)));
    }
    let mut render_row = render_row;
    for row in window.rows() {
        column = column.child(render_row(row));
    }
    if window.bottom_spacer_px > 0.0 {
        column = column.child(div().flex_shrink_0().h(px(window.bottom_spacer_px)));
    }
    column
}

/// Picks the window for one frame: measured scroll offset when the handle has
/// geometry, selection-anchored window when it does not.
fn window_for(
    total_rows: usize,
    row_height: f32,
    viewport_height: f32,
    selected: usize,
    overscan: usize,
    scroll: Option<&ScrollHandle>,
) -> VirtualRange {
    let Some(scroll) = scroll else {
        return ensure_selected_window_at(
            total_rows,
            selected,
            rows_fitting(viewport_height, row_height),
            overscan,
            row_height,
        );
    };
    let measured = finite_or_zero(f32::from(scroll.bounds().size.height));
    // GPUI's offset grows negative as the list scrolls down; `compute` takes
    // the positive-down convention.
    let offset_y = -finite_or_zero(f32::from(scroll.offset().y));
    if measured > 0.0 || offset_y != 0.0 {
        let viewport = if measured > 0.0 {
            measured
        } else {
            viewport_height
        };
        compute(total_rows, row_height, viewport, offset_y, overscan)
    } else {
        ensure_selected_window_at(
            total_rows,
            selected,
            rows_fitting(viewport_height, row_height),
            overscan,
            row_height,
        )
    }
}

/// Assembles a [`VirtualRange`] from a `start..end` pair, deriving both spacers
/// from row indices so their sum is the full list height whatever the offset.
fn range(start: usize, end: usize, total_rows: usize, row_height: f32) -> VirtualRange {
    let end = end.clamp(start, total_rows);
    VirtualRange {
        start,
        end,
        top_spacer_px: start as f32 * row_height,
        bottom_spacer_px: (total_rows - end) as f32 * row_height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, IntoElement};

    /// Grid pitch used by the tests, in pixels. Not a token: these are pure
    /// geometry tests, and the module must work at any pitch it is handed.
    const ROW: f32 = 40.0;

    fn painted_rows(
        total_rows: usize,
        viewport_height: f32,
        selected: usize,
        overscan: usize,
        scroll: Option<&ScrollHandle>,
    ) -> Vec<usize> {
        let mut painted = Vec::new();
        let _ = virtual_column(
            total_rows,
            ROW,
            viewport_height,
            selected,
            overscan,
            scroll,
            |row| {
                painted.push(row);
                div().h(px(ROW)).into_any_element()
            },
        );
        painted
    }

    #[test]
    fn empty_list_paints_nothing_and_has_no_scroll_height() {
        let range = compute(0, ROW, 400.0, 0.0, DEFAULT_OVERSCAN);
        assert_eq!(range, VirtualRange::EMPTY);
        assert!(range.is_empty());
        assert_eq!(range.len(), 0);
        assert_eq!(range.rows(), 0..0);
        assert_eq!(range.scroll_height_px(ROW), 0.0);
        // The fallback window agrees, whatever selection a stale snapshot holds.
        for selected in [0, 1, 9_999] {
            assert_eq!(
                ensure_selected_window_at(0, selected, 10, 2, ROW),
                VirtualRange::EMPTY
            );
            assert_eq!(
                ensure_selected_window(0, selected, 10, 2),
                VirtualRange::EMPTY
            );
        }
        assert!(painted_rows(0, 400.0, 0, 2, None).is_empty());
    }

    #[test]
    fn list_shorter_than_the_viewport_paints_every_row_without_spacers() {
        let total = 5;
        let range = compute(total, ROW, 400.0, 0.0, DEFAULT_OVERSCAN);
        assert_eq!((range.start, range.end), (0, total));
        assert_eq!(range.top_spacer_px, 0.0);
        assert_eq!(range.bottom_spacer_px, 0.0);
        assert_eq!(range.scroll_height_px(ROW), 5.0 * ROW);
        // A selection deep in a short list keeps the whole list painted too.
        let anchored = ensure_selected_window_at(total, 4, 10, DEFAULT_OVERSCAN, ROW);
        assert_eq!((anchored.start, anchored.end), (0, total));
        assert_eq!(
            painted_rows(total, 400.0, 0, DEFAULT_OVERSCAN, None),
            vec![0, 1, 2, 3, 4]
        );
    }

    #[test]
    fn hundred_thousand_rows_paint_only_the_visible_band() {
        let total = 100_000;
        let viewport = 400.0; // exactly 10 rows
        let overscan = 2;
        let range = compute(total, ROW, viewport, 4_000.0, overscan); // row 100 at the top
        assert_eq!(range.start, 98);
        assert_eq!(range.end, 112);
        assert_eq!(range.len(), 14, "10 visible + 2 * 2 overscan");
        assert_eq!(range.top_spacer_px, 3_920.0);
        assert!(!range.contains(97));
        assert!(range.contains(98) && range.contains(111));
        assert!(!range.contains(112));
        // O(visible), not O(total): the whole list is 100 k rows.
        assert!(range.len() < 20);
        let scroll = ScrollHandle::new();
        scroll.set_offset(point(px(0.0), px(-4_000.0)));
        assert_eq!(
            painted_rows(total, viewport, 100, overscan, Some(&scroll)),
            (98..112).collect::<Vec<_>>()
        );
        // Sanity: the same list scrolled to the very bottom still paints one page.
        let bottom = compute(total, ROW, viewport, total as f32 * ROW, overscan);
        assert_eq!(bottom.end, total);
        assert_eq!(bottom.bottom_spacer_px, 0.0);
        assert!(bottom.len() <= 10 + overscan);
        assert!(
            bottom.contains(total - 1),
            "the last row is always reachable"
        );
    }

    #[test]
    fn spacers_always_sum_to_the_exact_content_height() {
        let cases = [1_usize, 2, 15, 10, 1_000, 100_000];
        let offsets = [0.0_f32, 0.5, 41.0, 400.0, 4_000.0, 123_456.0];
        for total in cases {
            let content = total as f32 * ROW;
            for offset in offsets {
                for overscan in [0, DEFAULT_OVERSCAN] {
                    let range = compute(total, ROW, 400.0, offset, overscan);
                    let sum =
                        range.top_spacer_px + range.len() as f32 * ROW + range.bottom_spacer_px;
                    assert!(
                        (sum - content).abs() <= 1.0,
                        "total {total} offset {offset} overscan {overscan}: {sum} != {content}"
                    );
                    assert_eq!(range.scroll_height_px(ROW), sum);
                    assert!(range.start <= range.end && range.end <= total);
                    // The fallback window keeps the same invariant.
                    let anchored = ensure_selected_window_at(total, total / 2, 10, overscan, ROW);
                    let sum = anchored.top_spacer_px
                        + anchored.len() as f32 * ROW
                        + anchored.bottom_spacer_px;
                    assert!((sum - content).abs() <= 1.0);
                }
            }
        }
    }

    #[test]
    fn hostile_input_is_clamped_instead_of_panicking() {
        let total = 100_000;
        let top = compute(total, ROW, 400.0, 0.0, 2);
        // A bounce / stale negative offset is the top of the list.
        assert_eq!(compute(total, ROW, 400.0, -4_000.0, 2), top);
        // NaN and infinities never reach the index maths.
        assert_eq!(compute(total, ROW, 400.0, f32::NAN, 2), top);
        assert_eq!(compute(total, ROW, 400.0, f32::NEG_INFINITY, 2), top);
        assert_eq!(compute(total, ROW, 400.0, f32::INFINITY, 2), top);
        // A viewport that cannot be measured (NaN, negative) collapses to the
        // one row that is on screen plus the overscan — never an empty window.
        let collapsed = compute(total, ROW, 0.0, 0.0, 2);
        assert_eq!((collapsed.start, collapsed.end), (0, 3));
        assert!(!collapsed.is_empty());
        // A huge but finite offset stops at the last page instead of painting
        // an empty band past the end of the list.
        let bottom = compute(total, ROW, 400.0, 1.0e9, 2);
        assert_eq!(bottom.end, total);
        assert_eq!(bottom.bottom_spacer_px, 0.0);
        assert!(bottom.contains(total - 1));
        // A pitch that cannot be divided by yields no window at all.
        for row_height in [0.0, -40.0, f32::NAN, f32::INFINITY] {
            assert_eq!(
                compute(total, row_height, 400.0, 0.0, 2),
                VirtualRange::EMPTY
            );
            assert_eq!(
                ensure_selected_window_at(total, 5, 10, 2, row_height),
                VirtualRange::EMPTY
            );
            assert_eq!(reveal_offset(total, 5, row_height, 400.0, 0.0), 0.0);
        }
        // Overscan larger than the list, and a viewport larger than the list.
        let oversized = compute(3, ROW, 40_000.0, 0.0, 10_000);
        assert_eq!((oversized.start, oversized.end), (0, 3));
        assert_eq!(oversized.bottom_spacer_px, 0.0);
        // usize::MAX rows is still just index maths (no allocation here), and
        // the overscan arithmetic does not overflow into an empty window.
        let huge = compute(usize::MAX, ROW, 400.0, 0.0, 2);
        assert_eq!((huge.start, huge.end), (0, 12));
        assert!(!huge.is_empty());
        // Scrolled to the far end of that list, the window is still bounded to the last page + overscan.
        let huge_bottom = compute(usize::MAX, ROW, 400.0, 1.0e30, 2);
        assert_eq!(
            huge_bottom.len(),
            10 + 2,
            "the end of the list clamps to the last page plus leading overscan"
        );
    }

    #[test]
    fn selection_is_always_inside_the_fallback_window() {
        for total in [1_usize, 2, 3, 7, 25, 10_000] {
            for selected in [
                0,
                1,
                total / 2,
                total.saturating_sub(2),
                total - 1,
                total + 99,
            ] {
                for max_visible in [1_usize, 2, 5, 10, 40] {
                    for overscan in [0, 1, DEFAULT_OVERSCAN, 50] {
                        let range =
                            ensure_selected_window_at(total, selected, max_visible, overscan, ROW);
                        let clamped = selected.min(total - 1);
                        assert!(
                            range.contains(clamped),
                            "total {total} selected {selected} visible {max_visible} \
                             overscan {overscan}: {range:?} misses {clamped}"
                        );
                        // Widened by overscan, never more.
                        let visible = max_visible.max(1).min(total);
                        assert!(range.len() <= visible + overscan * 2);
                        assert!(range.start <= clamped && range.end > clamped);
                    }
                }
            }
        }
    }

    #[test]
    fn fallback_window_is_centred_and_stays_full_at_the_edges() {
        let (max_visible, overscan) = (10_usize, 2_usize);
        let middle = ensure_selected_window_at(1_000, 500, max_visible, overscan, ROW);
        assert_eq!((middle.start, middle.end), (493, 507));
        assert_eq!(middle.top_spacer_px, 493.0 * ROW);
        // Top of the list: the window cannot go negative, so it is the first page.
        let top = ensure_selected_window_at(1_000, 0, max_visible, overscan, ROW);
        assert_eq!((top.start, top.end), (0, 12));
        assert_eq!(top.top_spacer_px, 0.0);
        // Bottom of the list: the page slides back rather than painting a
        // half-empty window under the last row.
        let bottom = ensure_selected_window_at(1_000, 999, max_visible, overscan, ROW);
        assert_eq!((bottom.start, bottom.end), (988, 1_000));
        assert_eq!(bottom.bottom_spacer_px, 0.0);
        // A stale selection past the end still lands on the last row.
        assert_eq!(
            ensure_selected_window_at(1_000, 50_000, max_visible, overscan, ROW),
            bottom
        );
        // A zero-row viewport never drops the selection.
        let degenerate = ensure_selected_window_at(1_000, 500, 0, 0, ROW);
        assert_eq!((degenerate.start, degenerate.end), (500, 501));
    }

    #[test]
    fn the_token_pitched_fallback_matches_the_explicit_one() {
        let row_height = Tokens::get().layout.row_height;
        for selected in [0_usize, 1, 40, 999] {
            assert_eq!(
                ensure_selected_window(1_000, selected, 10, DEFAULT_OVERSCAN),
                ensure_selected_window_at(1_000, selected, 10, DEFAULT_OVERSCAN, row_height)
            );
        }
        // And the token pitch is the token, not a literal in this module.
        let range = ensure_selected_window(1_000, 999, 10, 0);
        assert_eq!(range.bottom_spacer_px, 0.0);
        assert_eq!(range.top_spacer_px, 990.0 * row_height);
    }

    #[test]
    fn virtual_column_anchors_on_the_selection_before_any_layout() {
        // No handle at all (lab / headless / preview).
        let painted = painted_rows(100_000, 400.0, 50_000, 2, None);
        assert_eq!(painted, (49_993..50_007).collect::<Vec<_>>());
        assert!(painted.contains(&50_000));
        // A handle GPUI has not measured yet: same window, still O(visible).
        let unmeasured = ScrollHandle::new();
        assert_eq!(
            painted_rows(100_000, 400.0, 50_000, 2, Some(&unmeasured)),
            painted
        );
        assert!(painted.len() <= 10 + 2 * 2 + 2);
    }

    #[test]
    fn virtual_column_follows_a_measured_scroll_offset() {
        // `set_offset` is how a caller (or a test) drives the scroll position;
        // the window must follow it even before `bounds()` is populated, using
        // the viewport height the caller passed.
        let scroll = ScrollHandle::new();
        scroll.set_offset(point(px(0.0), px(-4_000.0))); // 100 rows down
        let painted = painted_rows(100_000, 400.0, 0, 2, Some(&scroll));
        assert_eq!(painted, (98..112).collect::<Vec<_>>());
        // The selection being far away does not drag the window back: the user's
        // scroll offset wins once the list has been laid out.
        let painted = painted_rows(100_000, 400.0, 90_000, 2, Some(&scroll));
        assert_eq!(painted, (98..112).collect::<Vec<_>>());
        // Scroll to the very bottom: the last page, not an empty band.
        scroll.set_offset(point(px(0.0), px(-(100_000.0 * ROW))));
        let painted = painted_rows(100_000, 400.0, 0, 2, Some(&scroll));
        assert_eq!(painted.last().copied(), Some(99_999));
        assert!(painted.len() <= 10 + 2);
    }

    #[test]
    fn virtual_column_builds_the_same_window_with_or_without_a_handle() {
        // Tree building runs outside a GPUI frame (like the other `ui_*` free
        // functions), so this asserts on the rows it asked for, not on the DOM.
        let mut with_handle = Vec::new();
        let mut without_handle = Vec::new();
        let handle = ScrollHandle::new();
        let _ = virtual_column(1_000, ROW, 400.0, 500, 2, Some(&handle), |row| {
            with_handle.push(row);
            div().h(px(ROW)).into_any_element()
        });
        let _ = virtual_column(1_000, ROW, 400.0, 500, 2, None, |row| {
            without_handle.push(row);
            div().h(px(ROW)).into_any_element()
        });
        assert_eq!(with_handle, without_handle);
        assert_eq!(with_handle, (493..507).collect::<Vec<_>>());
    }

    #[test]
    fn reveal_offset_scrolls_the_minimum_distance() {
        let (total, viewport) = (1_000_usize, 400.0); // 10 rows
                                                      // Already visible: the offset is untouched, on every frame.
        assert_eq!(reveal_offset(total, 5, ROW, viewport, 0.0), 0.0);
        assert_eq!(reveal_offset(total, 5, ROW, viewport, ROW), ROW);
        // Just below the viewport: bring its bottom edge up to the bottom edge.
        assert_eq!(
            reveal_offset(total, 10, ROW, viewport, 0.0),
            10.0 * ROW + ROW - viewport
        );
        // Just above the viewport: bring its top edge to the top edge.
        assert_eq!(reveal_offset(total, 3, ROW, viewport, 400.0), 3.0 * ROW);
        // Never past either end of the list.
        assert_eq!(
            reveal_offset(total, 999, ROW, viewport, 0.0),
            total as f32 * ROW - viewport
        );
        assert_eq!(reveal_offset(total, 0, ROW, viewport, 9_999.0), 0.0);
        assert_eq!(reveal_offset(total, 0, ROW, viewport, f32::NAN), 0.0);
        // The revealed row is inside the window computed from that offset.
        let offset = reveal_offset(total, 999, ROW, viewport, 0.0);
        assert!(compute(total, ROW, viewport, offset, 2).contains(999));
    }
}
