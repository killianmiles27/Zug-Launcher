//! Action Panel (`Ctrl+K`) overlay (SRCH-10, UI-POLISH).
//!
//! Raycast parity (`docs/reference/raycast-hq/05-action-panel.png`): a
//! floating card with the row's actions (glyph + label + shortcut chips),
//! subtle dividers between slot groups, semantic red for destructive rows,
//! and the inline `Search for actions…` filter bar pinned to the bottom.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gpui::{
    div, point, px, svg, Div, FontWeight, InteractiveElement, ParentElement, ScrollHandle,
    StatefulInteractiveElement, Styled,
};
use zug_lab::state::{Row, StateSnapshot};
use zug_lab::LabAppState;
use zug_search::actions::ActionItem;
use zug_ui::{active_palette, Tokens};

use crate::{glass, gpui_color, icons, search, ui_root};

/// The desktop Action Panel selection currently being painted.
///
/// `ui_root::root_shell` calls [`action_panel`] (it cannot know the
/// view's `action_selection` without touching `ui_root.rs`), so the
/// desktop view publishes its selection here with
/// [`set_selected_index`] right before rendering and `action_panel`
/// highlights that row. Lab / standalone callers never set it, so it
/// stays at the historical `0` (primary first).
static CURRENT_ACTION_SELECTION: AtomicUsize = AtomicUsize::new(0);

static CURRENT_ACTION_QUERY: Mutex<String> = Mutex::new(String::new());

/// Action index the panel list last scrolled to (see [`reveal_action`]).
static LAST_REVEALED_ACTION: AtomicUsize = AtomicUsize::new(usize::MAX);

/// Forgets the panel's scroll position and its last-revealed action.
///
/// Called when the Action Panel opens *and* closes (F25). The ordinal used to
/// survive both, so re-opening a panel on a short selection after scrolling far
/// down returned early from [`reveal_action`] and painted the panel scrolled to
/// the bottom with the highlighted row 0 off-screen.
pub fn reset_reveal() {
    LAST_REVEALED_ACTION.store(usize::MAX, Ordering::Relaxed);
    panel_scroll_handle().set_offset(point(px(0.0), px(0.0)));
}

/// Publishes the desktop Action Panel's inline filter query (`Search for actions…`).
pub fn set_action_query(query: &str) {
    if let Ok(mut guard) = CURRENT_ACTION_QUERY.lock() {
        guard.clear();
        guard.push_str(query);
    }
}

fn current_action_query() -> String {
    CURRENT_ACTION_QUERY
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

/// Pop-in progress (`0.0..=1.0`, stored as `f32::to_bits`) for the Action Panel.
/// Lab/standalone keep `1.0` (fully settled); desktop animates smoothly over 90 ms.
static CURRENT_OPEN_PROGRESS: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0_f32

/// Publishes the desktop Action Panel pop-in progress (`0.0..=1.0`).
pub fn set_open_progress(progress: f32) {
    CURRENT_OPEN_PROGRESS.store(progress.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
}

fn current_open_progress() -> f32 {
    f32::from_bits(CURRENT_OPEN_PROGRESS.load(Ordering::Relaxed)).clamp(0.0, 1.0)
}

/// Publishes the desktop view's Action Panel selection for the next
/// render ([`action_panel`] reads it). Called from
/// `LauncherView::render` in desktop mode.
pub fn set_selected_index(index: usize) {
    CURRENT_ACTION_SELECTION.store(index, Ordering::Relaxed);
}

/// The most recently published Action Panel selection (see
/// [`set_selected_index`]).
pub fn current_selected_index() -> usize {
    CURRENT_ACTION_SELECTION.load(Ordering::Relaxed)
}

/// Clamps `selected` to a valid index into `count` rows: `0` when the
/// panel is empty, the last row when `selected` ran past the end.
pub fn clamp_action_selection(selected: usize, count: usize) -> usize {
    if count == 0 {
        0
    } else {
        selected.min(count - 1)
    }
}

/// Moves an Action Panel selection by `delta` (`+1` for Down, `-1` for
/// Up), clamped to the panel — the same rule the root list, Clipboard
/// History and File Search selections use (no wrap).
pub fn move_action_selection(selected: usize, delta: isize, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    let next = selected as isize + delta;
    next.clamp(0, count.saturating_sub(1) as isize) as usize
}

/// The catalog item backing `row`: from the unified catalog by row id,
/// or a `SearchItem` built from the row itself for fixture rows.
fn item_for_row(row: &Row) -> zug_search::SearchItem {
    search::catalog_item_by_id(&row.id).unwrap_or_else(|| {
        zug_search::SearchItem::new(
            row.id.clone(),
            row.title.clone(),
            search::kind_for_tag(&row.tag),
        )
        .subtitle(row.subtitle.clone())
    })
}

/// The ranked top-level actions for the snapshot's selected row, in
/// display order (the same list [`action_panel`] paints). Empty when
/// there is no selected row. The desktop view uses this to move
/// `action_selection` on Up/Down and to execute the highlighted
/// action on Enter.
pub fn actions_for_snapshot(snapshot: &StateSnapshot) -> Vec<ActionItem> {
    actions_for_snapshot_filtered(snapshot, "")
}

/// [`actions_for_snapshot`] with the Action Panel's inline
/// `Search for actions…` filter applied (SRCH-10).
///
/// An empty `query` returns the panel in definition order (primary
/// first, so `Enter` works before anything is typed); anything else
/// fuzzy-matches through [`zug_search::rank_actions`], the same ranker
/// root search uses.
pub fn actions_for_snapshot_filtered(snapshot: &StateSnapshot, query: &str) -> Vec<ActionItem> {
    let Some(row) = snapshot.rows.get(snapshot.selection) else {
        return Vec::new();
    };
    let item = item_for_row(row);
    let actions = zug_search::actions::actions_for_item(&item);
    zug_search::rank_actions(&actions, query)
        .into_iter()
        .map(|ranked| ranked.action)
        .collect()
}

/// Whether an Action Panel row is destructive and must paint in
/// `palette.danger` (Raycast renders `Close`, `Delete`, `Quit` in red).
///
/// Pure so the styling rule is unit-testable headlessly and cannot drift
/// from the dispatch ids in `zug_search::actions`.
pub fn is_destructive_action(action: &ActionItem) -> bool {
    let id = action.id.to_ascii_lowercase();
    let title = action.title.to_ascii_lowercase();
    const DESTRUCTIVE_IDS: [&str; 8] = [
        "quit",
        "quit-zug",
        "close",
        "close-window",
        "delete",
        "move-to-bin",
        "clear",
        "clear-clipboard",
    ];
    if DESTRUCTIVE_IDS.contains(&id.as_str()) {
        return true;
    }
    const DESTRUCTIVE_WORDS: [&str; 6] = ["close", "delete", "clear", "quit", "trash", "bin"];
    DESTRUCTIVE_WORDS
        .iter()
        .any(|word| title.split_whitespace().any(|part| part == *word))
}

/// The glyph painted in the Action Panel row's leading icon slot.
///
/// Every action gets a visual mark (Raycast parity, `05-action-panel.png`);
/// the mapping is by action id first and falls back to a title/keyword
/// scan, so a new action id still gets something sensible. The glyph must
/// describe the verb: `Open`/`Run` is a go-arrow ([`action_icon_turn`]
/// flips it), never the magnifier, and `Move to Recycle Bin`/`Delete` is the
/// recycle loop, never the file glyph (see [`action_icon_turn`]'s note).
pub fn action_icon(action: &ActionItem) -> icons::UiIcon {
    use icons::UiIcon;
    let id = action.id.to_ascii_lowercase();
    match id.as_str() {
        // Search is a different verb: running a row is "go", so the arrow
        // asset is used turned around (see [`action_icon_turn`]).
        "open" | "run" => UiIcon::ArrowLeft,
        // A second window, not a search.
        "open-new-window" => UiIcon::WindowSplit,
        // The shipped icon set has no trash glyph. A recycle/undo loop is
        // the honest removal mark; the old `File` glyph claimed a delete was
        // a file. Destructive rows are already painted in `palette.danger`.
        "move-to-bin" | "delete" | "clear" | "clear-clipboard" => UiIcon::Refresh,
        "reveal" | "reveal-in-explorer" => UiIcon::Folder,
        "open-setting" | "open-settings" | "reset-setting" | "edit-command" => UiIcon::Settings,
        "quit" | "quit-zug" | "close-window" => UiIcon::Power,
        // `Open With…` (and its `open-with-<app>` children) is an app picker.
        _ if id.starts_with("open-with") => UiIcon::AppGrid,
        // Currency conversions are calculator work.
        _ if id.starts_with("convert") => UiIcon::Calculator,
        _ if id.starts_with("copy-") => UiIcon::Clipboard,
        _ if id.starts_with("window-") => UiIcon::WindowSplit,
        _ if id.contains("link") => UiIcon::Link,
        _ if id.contains("emoji") => UiIcon::Emoji,
        _ if id.contains("display") || id.contains("hdr") => UiIcon::Display,
        _ if id.contains("audio") || id.contains("volume") => UiIcon::Audio,
        _ if id.contains("favorite") => UiIcon::Target,
        _ if id.contains("calculator") => UiIcon::Calculator,
        _ if id.contains("game") => UiIcon::Gamepad,
        _ if id.contains("clipboard") || id.contains("paste") => UiIcon::Clipboard,
        _ if id.contains("snippet") => UiIcon::Snippet,
        _ => UiIcon::Command,
    }
}

/// Quarter-turns applied to [`action_icon`]'s glyph (`0.5` = 180°).
///
/// The go-arrow reuses the back-chevron asset turned around, so `Open` and
/// `Run` read as "go" instead of the magnifier the panel used to paint (a
/// search verb on an execute action).
pub fn action_icon_turn(action: &ActionItem) -> f32 {
    match action.id.to_ascii_lowercase().as_str() {
        "open" | "run" => 0.5,
        _ => 0.0,
    }
}

/// The text a `copy-*` action copies for the snapshot's selected row,
/// or `None` when `action_id` is not a copy action / there is no row.
///
/// Pure (no clipboard touched) so the desktop dispatch and tests share
/// one mapping: name/title → row title, path → item path (falling
/// back to the row subtitle for fixture rows), result → row title,
/// expression → the typed root query, id/exe/subtitle/deep-link →
/// the item fields the action's own subtitle already carries.
pub fn copy_text_for_action(snapshot: &StateSnapshot, action_id: &str) -> Option<String> {
    let row = snapshot.rows.get(snapshot.selection)?;
    let item = item_for_row(row);
    let text = match action_id {
        "copy-name" | "copy-title" | "copy-result" => row.title.clone(),
        "copy-path" => item.path.clone().unwrap_or_else(|| row.subtitle.clone()),
        "copy-expression" => snapshot.query.clone(),
        "copy-id" => item.id.clone(),
        "copy-exe" => item.exe.clone().unwrap_or_else(|| item.subtitle.clone()),
        "copy-subtitle" => item.subtitle.clone(),
        "copy-deep-link" => format!("zug://setting/{}", item.id),
        _ => return None,
    };
    Some(text)
}

/// 1 px horizontal rule in the active palette's `divider` colour.
///
/// `ui_root::divider` paints from `Tokens::color`, which is the light
/// table only; this helper follows [`active_palette`] so Moonlit Pine
/// gets its own hairline instead of a Birch Paper one.
fn hairline() -> Div {
    div()
        .h(px(glass::hairline_thickness()))
        .bg(gpui_color(active_palette().divider))
}

/// Crisp JetBrains Mono keycap (`radii.control`, `kbd_bg`/`kbd_border`).
fn mono_keycap(label: &str) -> Div {
    let tokens = Tokens::get();
    let palette = active_palette();
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .min_w(px(20.0))
        .h(px(20.0))
        .px(px(tokens.layout.spacing[0]))
        .rounded(px(tokens.radii.control))
        .bg(gpui_color(palette.kbd_bg))
        .border(px(glass::hairline_thickness()))
        .border_color(gpui_color(palette.kbd_border))
        .font_family(tokens.type_.family_mono.clone())
        .text_size(px(11.0))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(palette.muted))
        .child(label.to_owned())
}

/// The `Ctrl+K` action panel overlay, highlighting the selection the
/// desktop view published via [`set_selected_index`] (lab: `0`).
///
/// Lab/standalone keep this three-argument API (no click handlers); the
/// desktop view paints [`action_panel_interactive`] so rows are clickable.
pub fn action_panel(snapshot: &StateSnapshot, query: &str) -> Div {
    action_panel_interactive(snapshot, current_selected_index(), query, None)
}

/// [`action_panel`] with the desktop state: every action row becomes a real
/// target that emits `desktop-panel-exec:<idx>` (the same dispatch index
/// `Enter` uses through `actions_for_snapshot_filtered`), and the list
/// scrolls to the highlighted row.
pub fn action_panel_interactive(
    snapshot: &StateSnapshot,
    selected_index: usize,
    query: &str,
    desktop_state: Option<&Arc<LabAppState>>,
) -> Div {
    let effective_query = if query.is_empty() {
        current_action_query()
    } else {
        query.to_owned()
    };
    action_panel_selected_with(snapshot, selected_index, &effective_query, desktop_state)
}

/// The `Ctrl+K` action panel overlay (SRCH-10): the selected row's
/// contextual actions with per-action glyphs, section dividers, red
/// destructive styling, shortcut chips, and inline `Search for actions…`.
pub fn action_panel_selected(snapshot: &StateSnapshot, selected_index: usize, query: &str) -> Div {
    action_panel_selected_with(snapshot, selected_index, query, None)
}

/// The process-lifetime scroll handle the panel list tracks.
///
/// GPUI renders on one thread; a thread-local keeps the handle (and its
/// offset) across frames without threading it through `LauncherView`, the
/// same reason [`CURRENT_ACTION_SELECTION`] lives in this module.
fn panel_scroll_handle() -> ScrollHandle {
    thread_local! {
        static PANEL_SCROLL: ScrollHandle = ScrollHandle::new();
    }
    PANEL_SCROLL.with(ScrollHandle::clone)
}

/// Scrolls the panel list to the highlighted action, once per move.
///
/// `child_index` counts *painted children* (the destructive-group dividers
/// are children too), which is what `ScrollHandle::scroll_to_item` indexes.
fn reveal_action(scroll: &ScrollHandle, action_index: usize, child_index: usize) {
    if LAST_REVEALED_ACTION.load(Ordering::Relaxed) == action_index {
        return;
    }
    LAST_REVEALED_ACTION.store(action_index, Ordering::Relaxed);
    scroll.scroll_to_item(child_index);
}
fn action_panel_selected_with(
    snapshot: &StateSnapshot,
    selected_index: usize,
    query: &str,
    desktop_state: Option<&Arc<LabAppState>>,
) -> Div {
    let tokens = Tokens::get();
    let palette = active_palette();
    let layout = &tokens.layout;
    let header_style = &tokens.type_.section_header;
    let Some(row) = snapshot.rows.get(snapshot.selection) else {
        return div();
    };
    let item = item_for_row(row);
    let actions = zug_search::actions::actions_for_item(&item);
    let ranked = zug_search::rank_actions(&actions, query);
    // Keep the panel visible even if a filter query has 0 matches so the user
    // can backspace; only hide when the underlying item has no actions at all.
    if actions.is_empty() {
        return div();
    }
    let highlighted = clamp_action_selection(selected_index, ranked.len());
    let progress = current_open_progress();
    let glide_offset = (1.0 - progress) * 6.0;
    // Elevated card: opaque `palette.card`, 1 px token hairline, modal radius.
    let mut panel = div()
        .absolute()
        .bottom(px(layout.footer_height + layout.spacing[1] - glide_offset))
        .right(px(layout.spacing[2]))
        .w(px(320.0))
        .opacity(progress)
        .flex()
        .flex_col()
        .rounded(px(tokens.radii.modal))
        .bg(gpui_color(palette.card))
        .border(px(glass::hairline_thickness()))
        .border_color(gpui_color(palette.border))
        .overflow_hidden();
    // Crisp header: item title (Archivo 13/600 ink) + quiet `Actions` meta.
    // The header repeats the list/row gutter exactly — 8 px list inset plus
    // the 8 px pad and 1 px border every action row carries — so the title
    // sits on the row labels' left edge and `Actions` ends on the keycap
    // column's right edge. The border is transparent: it only reserves the
    // same 1 px the rows use.
    let clear: gpui::Hsla = gpui_color(palette.accent_border).into();
    panel = panel.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout.spacing[1]))
            .px(px(layout.spacing[1]))
            .py(px(layout.spacing[1]))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(layout.spacing[2]))
                    .flex_1()
                    .min_w(px(0.0))
                    .px(px(layout.spacing[1]))
                    .border(px(glass::hairline_thickness()))
                    .border_color(clear.opacity(0.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .font_family(tokens.type_.family.clone())
                            .text_size(px(13.0))
                            .font_weight(FontWeight(600.0))
                            .text_color(gpui_color(palette.ink))
                            .truncate()
                            .child(row.title.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family(tokens.type_.family.clone())
                            .text_size(px(header_style.size))
                            .font_weight(FontWeight(500.0))
                            .text_color(gpui_color(palette.muted))
                            .child("Actions"),
                    ),
            ),
    );
    panel = panel.child(hairline());
    // A freshly opened panel starts from the top: forget the previous reveal
    // *and* scroll offset so the highlighted row is brought into view again.
    if progress < 1.0 {
        reset_reveal();
    }
    // The panel scrolls instead of truncating at 12 rows: the list shows
    // about eight 32 px rows and then scrolls (wheel or selection follow),
    // so a long action set is never silently cut off.
    let max_list_height = layout.row_height * 7.0;
    let panel_scroll = panel_scroll_handle();
    // 2 px between rows so a selected row and its hovered neighbour never
    // merge into one visually continuous block.
    let mut list = div()
        .id("zug-action-list")
        .track_scroll(&panel_scroll)
        .flex()
        .flex_col()
        .gap(px(2.0))
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[1]))
        .max_h(px(max_list_height))
        .overflow_y_scroll();
    let mut prev_destructive = false;
    // Painted-child index (dividers are children too): `scroll_to_item`
    // indexes the list's children, not the ranked actions.
    let mut child = 0_usize;
    for (index, ranked_action) in ranked.iter().enumerate() {
        let action = &ranked_action.action;
        let selected = index == highlighted;
        let destructive = is_destructive_action(action);
        if index > 0 && destructive && !prev_destructive {
            list = list.child(div().py(px(2.0)).child(hairline()));
            child += 1;
        }
        prev_destructive = destructive;
        let mut chips = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_shrink_0()
            .gap(px(layout.spacing[0]));
        for part in action.shortcut_label().split('+') {
            let part = part.trim();
            if !part.is_empty() {
                chips = chips.child(mono_keycap(part));
            }
        }
        let text_col = if destructive {
            gpui_color(palette.danger)
        } else {
            gpui_color(palette.ink)
        };
        let icon_col = if destructive {
            gpui_color(palette.danger)
        } else if selected {
            gpui_color(palette.accent)
        } else {
            gpui_color(palette.muted)
        };
        let mut glyph = svg()
            .path(icons::ui_icon_path(action_icon(action)))
            .size(px(14.0))
            .flex_shrink_0()
            .text_color(icon_col);
        let turn = action_icon_turn(action);
        if turn != 0.0 {
            glyph = glyph.with_transformation(gpui::Transformation::rotate(gpui::percentage(turn)));
        }
        let mut label = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout.spacing[1]))
            .flex_1()
            .min_w(px(0.0))
            .font_family(tokens.type_.family.clone())
            .text_size(px(13.0))
            .font_weight(FontWeight(600.0))
            .text_color(text_col)
            .child(glyph)
            .child(div().min_w(px(0.0)).truncate().child(action.title.clone()));
        if !action.children.is_empty() {
            label = label.child(
                svg()
                    .path(icons::ui_icon_path(crate::icons::UiIcon::ArrowLeft))
                    .size(px(12.0))
                    .flex_shrink_0()
                    .text_color(gpui_color(palette.muted))
                    .with_transformation(gpui::Transformation::rotate(gpui::percentage(0.5))),
            );
        }
        if selected {
            reveal_action(&panel_scroll, index, child);
        }
        let mut entry = div()
            .id(("zug-action-row", index))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(layout.spacing[1]))
            .h(px(32.0))
            .px(px(layout.spacing[1]))
            .rounded(px(tokens.radii.card))
            .child(label)
            .child(chips);
        if let Some(state) = desktop_state {
            let state = Arc::clone(state);
            entry = entry.on_click(move |_, window, _| {
                let id = format!("desktop-panel-exec:{index}");
                ui_root::click_desktop_action(window, &state, &id);
            });
        }
        if selected {
            entry = entry.bg(gpui_color(palette.accent_soft));
        } else {
            entry = entry.hover(|s| s.bg(gpui_color(palette.row_hover)));
        }
        list = list.child(entry);
        child += 1;
    }
    if ranked.is_empty() {
        list = list.child(
            div()
                .h(px(32.0))
                .px(px(layout.spacing[1]))
                .flex()
                .items_center()
                .font_family(tokens.type_.family.clone())
                .text_size(px(12.5))
                .text_color(gpui_color(palette.muted))
                .child("No matching actions"),
        );
    }
    let search_bar = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[1]))
        .h(px(36.0))
        .px(px(layout.spacing[2]))
        .bg(gpui_color(palette.rail))
        .child(
            svg()
                .path(icons::ui_icon_path(icons::UiIcon::Search))
                .size(px(13.0))
                .flex_shrink_0()
                .text_color(gpui_color(palette.muted)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .font_family(tokens.type_.family.clone())
                .text_size(px(12.5))
                .text_color(if query.is_empty() {
                    gpui_color(palette.muted)
                } else {
                    gpui_color(palette.ink)
                })
                .truncate()
                .child(if query.is_empty() {
                    "Search for actions…".to_owned()
                } else {
                    query.to_owned()
                }),
        );
    panel.child(list).child(hairline()).child(search_bar)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zug_lab::state::{Row, ScoreBreakdown, Section};

    fn snapshot_with_row(id: &str, title: &str, tag: &str) -> StateSnapshot {
        StateSnapshot {
            visible: true,
            query: "2+2".to_owned(),
            selection: 0,
            view: "actions".to_owned(),
            actions_open: true,
            sections: vec![Section {
                id: "commands".to_owned(),
                title: "Commands".to_owned(),
            }],
            rows: vec![Row {
                id: id.to_owned(),
                title: title.to_owned(),
                subtitle: "Sub".to_owned(),
                tag: tag.to_owned(),
                score: ScoreBreakdown {
                    total: 1.0,
                    match_score: 1.0,
                    frecency: 1.0,
                },
            }],
            toasts: Vec::new(),
            events: Vec::new(),
            idle: true,
        }
    }

    #[test]
    fn closing_the_panel_forgets_the_scroll_and_the_last_reveal() {
        // F25: scroll far down, close, reopen on row 0 — the ordinal and the
        // panel offset must both be back at the top, or `reveal_action` returns
        // early and the highlighted row 0 is never painted.
        let scroll = panel_scroll_handle();
        scroll.set_offset(point(px(0.0), px(-260.0)));
        reveal_action(&scroll, 9, 9);
        assert_eq!(LAST_REVEALED_ACTION.load(Ordering::Relaxed), 9);
        assert_ne!(scroll.offset().y, px(0.0), "the panel is scrolled down");

        reset_reveal();
        assert_eq!(LAST_REVEALED_ACTION.load(Ordering::Relaxed), usize::MAX);
        assert_eq!(scroll.offset().y, px(0.0), "the panel is back at the top");
        // The next selection is revealed again instead of being swallowed.
        reveal_action(&scroll, 0, 0);
        assert_eq!(LAST_REVEALED_ACTION.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn action_selection_moves_clamped_and_publishes() {
        assert_eq!(clamp_action_selection(0, 4), 0);
        assert_eq!(clamp_action_selection(9, 4), 3);
        assert_eq!(clamp_action_selection(9, 0), 0);
        assert_eq!(move_action_selection(0, 1, 4), 1);
        assert_eq!(move_action_selection(0, -1, 4), 0, "Up clamps at the top");
        assert_eq!(move_action_selection(3, 1, 4), 3, "Down clamps at the end");
        assert_eq!(move_action_selection(2, -1, 0), 0);
        set_selected_index(2);
        assert_eq!(current_selected_index(), 2);
        set_selected_index(0);
        assert_eq!(current_selected_index(), 0);
    }

    #[test]
    fn actions_for_snapshot_starts_with_the_primary_action() {
        let snapshot = snapshot_with_row("toggle-hdr", "Toggle HDR", "Command");
        let actions = actions_for_snapshot(&snapshot);
        assert!(!actions.is_empty());
        assert!(actions[0].is_primary(), "primary leads: {actions:?}");
        assert!(actions.iter().any(|a| a.id == "toggle-favorite"));
        // No selected row: no actions, never a panic.
        let mut empty = snapshot.clone();
        empty.rows.clear();
        assert!(actions_for_snapshot(&empty).is_empty());
    }

    #[test]
    fn panel_glyphs_describe_the_verb() {
        use zug_search::actions::ActionSlot;
        let item = |id: &str| ActionItem::new(id, id, ActionSlot::Primary);
        // Run/Open is a go-arrow (turned around), never a magnifier.
        assert_eq!(action_icon(&item("open")), icons::UiIcon::ArrowLeft);
        assert_eq!(action_icon_turn(&item("open")), 0.5);
        assert_eq!(action_icon(&item("run")), icons::UiIcon::ArrowLeft);
        assert_eq!(action_icon_turn(&item("run")), 0.5);
        assert_ne!(action_icon(&item("run")), icons::UiIcon::Search);
        assert_ne!(action_icon(&item("open")), icons::UiIcon::Search);
        // A second window is a window, not a search.
        assert_eq!(
            action_icon(&item("open-new-window")),
            icons::UiIcon::WindowSplit
        );
        // Removal is the recycle loop, never the file glyph.
        for id in ["move-to-bin", "delete", "clear-clipboard"] {
            assert_ne!(action_icon(&item(id)), icons::UiIcon::File, "{id}");
            assert_eq!(action_icon(&item(id)), icons::UiIcon::Refresh, "{id}");
            assert_eq!(action_icon_turn(&item(id)), 0.0, "{id}");
        }
        // Untouched mappings keep their meanings.
        assert_eq!(action_icon(&item("copy-name")), icons::UiIcon::Clipboard);
        assert_eq!(action_icon(&item("reveal")), icons::UiIcon::Folder);
        assert_eq!(action_icon(&item("quit")), icons::UiIcon::Power);
        assert_eq!(
            action_icon(&item("open-with-vscode")),
            icons::UiIcon::AppGrid
        );
        assert_eq!(action_icon(&item("convert-usd")), icons::UiIcon::Calculator);
    }

    #[test]
    fn panel_paints_for_the_selected_row_in_lab_and_desktop_modes() {
        let snapshot = snapshot_with_row("toggle-hdr", "Toggle HDR", "Command");
        // Lab/standalone: the historical three-argument API still paints.
        let _ = action_panel(&snapshot, "");
        let _ = action_panel_selected(&snapshot, 0, "");
        // Desktop: row clicks + selection follow are attached.
        let state = Arc::new(LabAppState::new());
        let _ = state.open();
        let _ = action_panel_interactive(&snapshot, 1, "", Some(&state));
        let _ = action_panel_interactive(&snapshot, 0, "copy", Some(&state));
        // No selected row: an empty panel, never a panic.
        let mut empty = snapshot.clone();
        empty.rows.clear();
        let _ = action_panel_interactive(&empty, 0, "", Some(&state));
    }

    #[test]
    fn copy_text_maps_each_copy_action() {
        let snapshot = snapshot_with_row("toggle-hdr", "Toggle HDR", "Command");
        assert_eq!(
            copy_text_for_action(&snapshot, "copy-name").as_deref(),
            Some("Toggle HDR")
        );
        assert_eq!(
            copy_text_for_action(&snapshot, "copy-title").as_deref(),
            Some("Toggle HDR")
        );
        assert_eq!(
            copy_text_for_action(&snapshot, "copy-expression").as_deref(),
            Some("2+2")
        );
        assert_eq!(copy_text_for_action(&snapshot, "run"), None);
        assert_eq!(copy_text_for_action(&snapshot, "nope"), None);
    }
}
