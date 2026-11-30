//! Action Panel (`Ctrl+K`) overlay (SRCH-10, UI-POLISH).

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use gpui::{div, px, svg, Div, FontWeight, InteractiveElement, ParentElement, Styled};
use zug_lab::state::{Row, StateSnapshot};
use zug_search::actions::ActionItem;
use zug_ui::{active_palette, Tokens};

use crate::{glass, gpui_color, icons, search};

/// The desktop Action Panel selection currently being painted.
///
/// `ui_root::root_shell` calls [`action_panel`] (it cannot know the
/// view's `action_selection` without touching `ui_root.rs`), so the
/// desktop view publishes its selection here with
/// [`set_selected_index`] right before rendering and `action_panel`
/// highlights that row. Lab / standalone callers never set it, so it
/// stays at the historical `0` (primary first).
static CURRENT_ACTION_SELECTION: AtomicUsize = AtomicUsize::new(0);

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
    let Some(row) = snapshot.rows.get(snapshot.selection) else {
        return Vec::new();
    };
    let item = item_for_row(row);
    let actions = zug_search::actions::actions_for_item(&item);
    zug_search::rank_actions(&actions, "")
        .into_iter()
        .map(|ranked| ranked.action)
        .collect()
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
/// Kept for `ui_root::root_shell`, which paints the panel without
/// knowing the view's selection; see [`CURRENT_ACTION_SELECTION`].
pub fn action_panel(snapshot: &StateSnapshot) -> Div {
    action_panel_selected(snapshot, current_selected_index())
}

/// The `Ctrl+K` action panel overlay (SRCH-10): the selected row's
/// contextual actions in definition order (primary first, so `Enter`
/// works before anything is typed), each with its shortcut chips.
/// Sub-menus carry a `›` marker. The item comes from the unified
/// catalog by row id; fixture rows (legacy labs) fall back to a
/// `SearchItem` built from the row itself.
///
/// `selected_index` is the highlighted row (clamped into the panel);
/// `0` is the primary action, matching the historical panel.
pub fn action_panel_selected(snapshot: &StateSnapshot, selected_index: usize) -> Div {
    let tokens = Tokens::get();
    let palette = active_palette();
    let layout = &tokens.layout;
    let header_style = &tokens.type_.section_header;
    let Some(row) = snapshot.rows.get(snapshot.selection) else {
        return div();
    };
    let item = item_for_row(row);
    let actions = zug_search::actions::actions_for_item(&item);
    let ranked = zug_search::rank_actions(&actions, "");
    // Never paint an empty popover: no actions means no panel at all.
    if ranked.is_empty() {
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
    // 2 px between rows so a selected row and its hovered neighbour never
    // merge into one visually continuous block.
    let mut list = div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[1]))
        .overflow_hidden();
    for (index, ranked_action) in ranked.iter().take(12).enumerate() {
        let action = &ranked_action.action;
        let selected = index == highlighted;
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
        // Sub-menu marker: the shared arrow rotated to a real chevron (the
        // `›` glyph sits tiny and low in Archivo at 13 px). It rides beside
        // the label, never between a shortcut and its keycaps — a chevron
        // jammed against `Ctrl` reads as part of the chord.
        let mut label = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout.spacing[0]))
            .flex_1()
            .min_w(px(0.0))
            .font_family(tokens.type_.family.clone())
            .text_size(px(13.0))
            .font_weight(FontWeight(600.0))
            .text_color(gpui_color(palette.ink))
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
        // Constant 600 weight on selection: no width jitter when moving.
        let mut entry = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(layout.spacing[1]))
            .h(px(32.0))
            .px(px(layout.spacing[1]))
            .rounded(px(tokens.radii.card))
            .border(px(glass::hairline_thickness()))
            .child(label)
            .child(chips);
        if selected {
            entry = entry
                .bg(gpui_color(palette.accent_soft))
                .border_color(gpui_color(palette.accent_border));
        } else {
            // Invisible accent border keeps every row the same box size.
            let clear: gpui::Hsla = gpui_color(palette.accent_border).into();
            entry = entry
                .border_color(clear.opacity(0.0))
                .hover(|s| s.bg(gpui_color(palette.row_hover)));
        }
        list = list.child(entry);
    }
    panel.child(list)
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
