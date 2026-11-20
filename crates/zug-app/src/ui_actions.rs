//! Action Panel (`Ctrl+K`) overlay (SRCH-10, UI-POLISH).

use gpui::{div, px, Div, FontWeight, InteractiveElement, ParentElement, Styled};
use zug_lab::state::StateSnapshot;
use zug_ui::Tokens;

use crate::glass;
use crate::ui_root::{divider, kbd_chip};
use crate::{gpui_color, search};

/// The `Ctrl+K` action panel overlay (SRCH-10): the selected row's
/// contextual actions in definition order (primary first, so `Enter`
/// works before anything is typed), each with its shortcut chips.
/// Sub-menus carry a `›` marker. The item comes from the unified
/// catalog by row id; fixture rows (legacy labs) fall back to a
/// `SearchItem` built from the row itself.
pub fn action_panel(snapshot: &StateSnapshot) -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let header_style = &tokens.type_.section_header;
    let title_style = &tokens.type_.row_title;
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
        .gap(px(layout.spacing[0]))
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
        if index == 0 {
            // The primary action is the `Enter` target.
            entry = entry
                .bg(gpui_color(tokens.color.accent_soft))
                .border(px(glass::hairline_thickness()))
                .border_color(gpui_color(tokens.color.glass_border));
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
