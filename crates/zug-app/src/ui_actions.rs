//! Action Panel (`Ctrl+K`) overlay (SRCH-10, UI-POLISH).

use std::sync::atomic::{AtomicUsize, Ordering};

use gpui::{div, px, Div, FontWeight, InteractiveElement, ParentElement, Styled};
use zug_lab::state::{Row, StateSnapshot};
use zug_search::actions::ActionItem;
use zug_ui::Tokens;

use crate::glass;
use crate::ui_root::{divider, kbd_chip};
use crate::{gpui_color, search};

/// The desktop Action Panel selection currently being painted.
///
/// `ui_root::root_shell` calls [`action_panel`] (it cannot know the
/// view's `action_selection` without touching `ui_root.rs`), so the
/// desktop view publishes its selection here with
/// [`set_selected_index`] right before rendering and `action_panel`
/// highlights that row. Lab / standalone callers never set it, so it
/// stays at the historical `0` (primary first).
static CURRENT_ACTION_SELECTION: AtomicUsize = AtomicUsize::new(0);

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
    let layout = &tokens.layout;
    let header_style = &tokens.type_.section_header;
    let title_style = &tokens.type_.row_title;
    let Some(row) = snapshot.rows.get(snapshot.selection) else {
        return div();
    };
    let item = item_for_row(row);
    let actions = zug_search::actions::actions_for_item(&item);
    let ranked = zug_search::rank_actions(&actions, "");
    let highlighted = clamp_action_selection(selected_index, ranked.len());
    let mut panel = div()
        .absolute()
        .bottom(px(layout.footer_height + layout.spacing[1]))
        .right(px(layout.spacing[2]))
        .w(px(layout.window_width * 0.46))
        .flex()
        .flex_col()
        .rounded(px(layout.window_radius))
        .bg(gpui_color(tokens.color.window_tint_compact))
        .border(px(glass::hairline_thickness()))
        .border_color(gpui_color(tokens.color.glass_border))
        .shadow(vec![glass::outer_shadow()])
        .overflow_hidden();
    // Second tint layer, filling the card under the content: 80% over
    // 80% ≈ 96% opacity, so list text stops bleeding through. There is
    // no solid card token, so this is the token-pure near-solid card.
    panel = panel.child(
        div()
            .absolute()
            .size_full()
            .rounded(px(layout.window_radius))
            .bg(gpui_color(tokens.color.window_tint_compact)),
    );
    panel = panel.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(layout.spacing[2]))
            .px(px(layout.spacing[2]))
            .py(px(layout.spacing[1]))
            .child(
                div()
                    .flex_1()
                    .text_size(px(title_style.size))
                    .font_weight(FontWeight(title_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_primary))
                    .truncate()
                    .child(row.title.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(header_style.size))
                    .font_weight(FontWeight(header_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_tertiary))
                    .child("Actions"),
            ),
    );
    panel = panel.child(divider());
    let mut list = div()
        .flex()
        .flex_col()
        .gap(px(0.0))
        .px(px(layout.spacing[2]))
        .py(px(layout.spacing[1]))
        .overflow_hidden();
    for (index, ranked_action) in ranked.iter().take(12).enumerate() {
        let action = &ranked_action.action;
        let title = if action.children.is_empty() {
            action.title.clone()
        } else {
            format!("{}  ›", action.title)
        };
        let mut chips = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_shrink_0()
            .gap(px(layout.spacing[0]));
        for part in action.shortcut_label().split('+') {
            chips = chips.child(kbd_chip(part));
        }
        let mut entry = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(layout.spacing[1]))
            .h(px(layout.row_height - 4.0))
            .px(px(layout.spacing[1]))
            .rounded(px(layout.row_radius))
            .child(
                div()
                    .flex_1()
                    .text_size(px(title_style.size))
                    .font_weight(FontWeight(title_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_primary))
                    .truncate()
                    .child(title),
            )
            .child(chips);
        if index == highlighted {
            // The highlighted action is the `Enter` target. Calm
            // Raycast highlight: neutral translucent white, NO blue
            // border.
            let hl: gpui::Hsla = gpui_color(tokens.color.text_primary).into();
            entry = entry.bg(hl.opacity(0.08));
        } else {
            entry = entry.hover(|s| s.bg(gpui_color(tokens.color.row_hover)));
        }
        list = list.child(entry);
    }
    panel = panel.child(list);
    panel = panel.child(divider());
    panel.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .px(px(layout.spacing[2]))
            .py(px(layout.spacing[1]))
            .text_size(px(header_style.size))
            .font_weight(FontWeight(header_style.weight as f32))
            .text_color(gpui_color(tokens.color.text_tertiary))
            .truncate()
            .child("Search for actions…"),
    )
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
