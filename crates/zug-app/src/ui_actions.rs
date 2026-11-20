//! Action Panel (`Ctrl+K`) overlay (SRCH-10, UI-POLISH).

use gpui::{div, px, Div, FontWeight, ParentElement, Styled};
use zug_lab::state::StateSnapshot;
use zug_ui::Tokens;

use crate::{gpui_color, search};

/// The `Ctrl+K` action panel overlay (SRCH-10): the selected row's
/// contextual actions in definition order (primary first, so `Enter`
/// works before anything is typed), each with its shortcut chip.
/// Sub-menus carry a `›` marker. The item comes from the unified
/// catalog by row id; fixture rows (legacy labs) fall back to a
/// `SearchItem` built from the row itself.
pub fn action_panel(snapshot: &StateSnapshot) -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let header_style = &tokens.type_.section_header;
    let title_style = &tokens.type_.row_title;
    let tag_style = &tokens.type_.type_tag;
    let row_height = layout.row_height;
    let Some(row) = snapshot.rows.get(snapshot.selection) else {
        return div();
    };
    let item = search::catalog_item_by_id(&row.id).unwrap_or_else(|| {
        zug_search::SearchItem::new(
            row.id.clone(),
            row.title.clone(),
            search::kind_for_tag(&row.tag),
        )
        .subtitle(row.subtitle.clone())
    });
    let actions = zug_search::actions::actions_for_item(&item);
    let ranked = zug_search::rank_actions(&actions, "");
    let mut panel = div()
        .absolute()
        .top(px(layout.search_bar_height + layout.spacing[3]))
        .right(px(layout.spacing[3]))
        // ~48% of the token window width (360 px of 750).
        .w(px(layout.window_width * 0.48))
        .flex()
        .flex_col()
        .rounded(px(layout.window_radius))
        // The denser window tint painted twice: there is no solid card
        // token, so two token-pure layers (80% over 80% ≈ 96%) keep
        // the list from bleeding through the overlay.
        .bg(gpui_color(tokens.color.window_tint_compact))
        .px(px(layout.spacing[3]))
        .py(px(layout.spacing[2]))
        .gap(px(layout.spacing[0]))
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
            .child(
                div()
                    .text_size(px(header_style.size))
                    .font_weight(FontWeight(header_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_tertiary))
                    .child("Actions"),
            )
            .child(
                div()
                    .text_size(px(title_style.size))
                    .font_weight(FontWeight(title_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_secondary))
                    .truncate()
                    .child(row.title.clone()),
            ),
    );
    for (index, ranked_action) in ranked.iter().take(12).enumerate() {
        let action = &ranked_action.action;
        let title = if action.children.is_empty() {
            action.title.clone()
        } else {
            format!("{}  ›", action.title)
        };
        let mut entry = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(layout.spacing[2]))
            .h(px(row_height))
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
            .child(
                div()
                    .px(px(layout.spacing[1]))
                    .rounded(px(layout.row_radius))
                    .bg(gpui_color(tokens.color.tag_bg))
                    .text_size(px(tag_style.size))
                    .font_weight(FontWeight(tag_style.weight as f32))
                    .text_color(gpui_color(tokens.color.tag_text))
                    .child(action.shortcut_label()),
            );
        if index == 0 {
            // The primary action is the `Enter` target.
            entry = entry.bg(gpui_color(tokens.color.accent_soft));
        }
        panel = panel.child(entry);
    }
    panel
}
