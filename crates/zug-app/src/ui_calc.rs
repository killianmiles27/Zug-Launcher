//! Inline calculator card component (CALC-01..04, UI-POLISH).

use gpui::{div, px, Div, FontWeight, ParentElement, Styled};
use zug_lab::state::Row;
use zug_ui::Tokens;

use crate::gpui_color;

/// The live calculator card (CALC-01..04): the query on top, the
/// answer large, and `Enter to copy` / `Ctrl+Enter to paste` hints plus
/// the `Calculator` tag at the right. Re-derived from the query on
/// every frame via `CalResult::to_card`, so the snapshot's routing row
/// and this card can never disagree. If the engine refuses the query
/// (the routing row exists but nothing evaluates), the routing text
/// renders in the card shape instead of a broken answer.
pub fn calculator_card(row: &Row, selected: bool, query: &str) -> Div {
    let calc_card = match zug_calc::Calculator::new().evaluate(query) {
        Ok(result) => result.to_card(),
        Err(_) => zug_calc::CalcCard {
            query: query.to_owned(),
            result: row.subtitle.clone(),
            copy_text: String::new(),
            paste_text: String::new(),
            enter_hint: "Enter to copy".to_owned(),
            ctrl_enter_hint: "Ctrl+Enter to paste".to_owned(),
            tag: "Calculator".to_owned(),
        },
    };
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let input = &tokens.type_.search_input;
    let subtitle_style = &tokens.type_.row_subtitle;
    let tag_style = &tokens.type_.type_tag;
    let mut card = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.row_height * 2.0))
        .px(px(layout.spacing[1]))
        .rounded(px(layout.row_radius));
    if selected {
        card = card.bg(gpui_color(tokens.color.accent_soft));
    }
    card.child(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .child(
                div()
                    .text_size(px(subtitle_style.size))
                    .font_weight(FontWeight(subtitle_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_tertiary))
                    .truncate()
                    .child(calc_card.query.clone()),
            )
            .child(
                div()
                    .text_size(px(input.size))
                    .font_weight(FontWeight(input.weight as f32))
                    .text_color(gpui_color(tokens.color.text_primary))
                    .truncate()
                    .child(calc_card.result.clone()),
            ),
    )
    .child(
        div()
            .flex()
            .flex_col()
            .items_end()
            .gap(px(layout.spacing[0]))
            .child(
                div()
                    .text_size(px(subtitle_style.size))
                    .font_weight(FontWeight(subtitle_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_secondary))
                    .child(calc_card.enter_hint.clone()),
            )
            .child(
                div()
                    .text_size(px(subtitle_style.size))
                    .font_weight(FontWeight(subtitle_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_secondary))
                    .child(calc_card.ctrl_enter_hint.clone()),
            ),
    )
    .child(
        div()
            .text_size(px(tag_style.size))
            .font_weight(FontWeight(tag_style.weight as f32))
            .text_color(gpui_color(tokens.color.text_tertiary))
            .child(calc_card.tag.clone()),
    )
}
