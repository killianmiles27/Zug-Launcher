//! Inline calculator card component (CALC-01..04, UI-POLISH, redesign).
//!
//! One elevated card on `palette.card` (`radii.card` = 8 px, 1 px
//! `palette.border`): the **expression** in JetBrains Mono on the left, a
//! `1 px` hairline, then the **result** in Newsreader 26 px / 500 on the
//! right. Both halves carry an aligned 11.5 px caption — `Expression` and
//! `Result` — so the card never repeats "Calculator" twice (that label lives
//! in the row tag instead).
//!
//! Answers are formatted for reading: `3.11 miles`, never
//! `3.1068559612 miles` (see [`format_result`]). An incomplete expression
//! (`2+`) has no answer yet, so the right half shows a muted italic
//! Newsreader `Keep typing…` instead of a placeholder word.

use std::sync::{Arc, Mutex, OnceLock};

use gpui::{
    div, px, Div, FontWeight, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled,
};
use zug_lab::state::Row;
use zug_lab::LabAppState;
use zug_ui::{active_palette, Tokens};

use crate::{glass, gpui_color};

fn cached_calc_card(row: &Row, query: &str) -> zug_calc::CalcCard {
    struct CalcCache {
        calc: zug_calc::Calculator,
        last: Option<(String, zug_calc::CalcCard)>,
    }
    static CACHE: OnceLock<Mutex<CalcCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| {
        Mutex::new(CalcCache {
            calc: zug_calc::Calculator::new(),
            last: None,
        })
    });
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cached_query, card)) = guard.last.as_ref() {
        if cached_query == query {
            return card.clone();
        }
    }
    let card = match guard.calc.evaluate(query) {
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
    guard.last = Some((query.to_owned(), card.clone()));
    card
}

/// Whether `result` is a placeholder rather than an answer.
///
/// The evaluator returns the row's tag/subtitle (`Calculator`) or nothing
/// while the expression is still incomplete, e.g. after typing `2+`.
pub fn is_placeholder_answer(result: &str) -> bool {
    let trimmed = result.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("calculator")
        || trimmed == "\u{2026}"
        || trimmed == "\u{2014}"
        || trimmed == "-"
}

/// The decimal places an answer is rounded to: two once it has an integer
/// part, four below 1 so small ratios stay meaningful.
fn decimals_for(value: f64) -> usize {
    if value.abs() < 1.0 {
        4
    } else {
        2
    }
}

fn trim_decimal(mut formatted: String) -> String {
    if formatted.contains('.') {
        while formatted.ends_with('0') {
            formatted.pop();
        }
        if formatted.ends_with('.') {
            formatted.pop();
        }
    }
    if formatted == "-0" {
        "0".to_owned()
    } else {
        formatted
    }
}

/// Formats the leading number of an answer and keeps its unit suffix.
///
/// `3.1068559612 miles` → `3.11 miles`; `87` → `87`; `0.125` → `0.125`;
/// `-3.14159 km` → `-3.14 km`. Non-numeric answers (`12 times`, `Aug 5`)
/// pass through untouched apart from trimming.
pub fn format_result(result: &str) -> String {
    let trimmed = result.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let Some(first_digit) = trimmed.find(|c: char| c.is_ascii_digit()) else {
        // No number at all (`tomorrow`, `Aug`) — leave it untouched.
        return trimmed.to_owned();
    };
    // A sign directly before the number belongs to it.
    let mut start = first_digit;
    if let Some(sign) = trimmed[..start].chars().next_back() {
        if sign == '-' || sign == '+' {
            start -= sign.len_utf8();
        }
    }
    let prefix = &trimmed[..start];
    let mut end = first_digit + 1;
    for (offset, ch) in trimmed[first_digit..].char_indices().skip(1) {
        if ch.is_ascii_digit() || ch == '.' || ch == ',' {
            end = first_digit + offset + ch.len_utf8();
        } else {
            break;
        }
    }
    let numeric = trimmed[start..end].trim_end_matches(&['.', ','][..]);
    let end = start + numeric.len();
    let suffix = &trimmed[end..];
    let cleaned: String = numeric.chars().filter(|c| *c != ',').collect();
    let Ok(value) = cleaned.parse::<f64>() else {
        return trimmed.to_owned();
    };
    if !value.is_finite() {
        return trimmed.to_owned();
    }
    let formatted = trim_decimal(format!("{:.*}", decimals_for(value), value));
    match suffix.chars().next() {
        None => format!("{prefix}{formatted}"),
        // `%`, `°C`, `/s`, currency symbols stay flush against the number;
        // words keep exactly one space.
        Some(first) if !first.is_whitespace() => format!("{prefix}{formatted}{suffix}"),
        Some(_) => format!("{prefix}{formatted} {}", suffix.trim_start()),
    }
}

/// The muted italic line shown while the expression is still incomplete.
const KEEP_TYPING: &str = "Keep typing\u{2026}";

/// Honest label for a currency conversion: `zug_calc` prices them from the
/// bundled rate table, so the card says so instead of implying a live feed.
pub const OFFLINE_RATE_LABEL: &str = "Offline rates";

/// Whether this card's answer is a currency conversion priced from the
/// bundled offline rates (`zug_calc::is_currency_query`), i.e. the case the
/// [`OFFLINE_RATE_LABEL`] badge exists for. A placeholder answer never
/// claims a rate.
pub fn is_offline_currency(query: &str, placeholder: bool) -> bool {
    !placeholder && zug_calc::is_currency_query(query)
}

/// `radii.control` badge in `tag_bg`/`muted`, 18 px tall so it sits on the
/// `Result` caption's baseline without stretching the card.
fn offline_rate_badge(palette: &zug_ui::ResolvedPalette) -> Div {
    let tokens = Tokens::get();
    let style = &tokens.type_.type_tag;
    div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .h(px(18.0))
        .px(px(tokens.layout.spacing[1]))
        .rounded(px(tokens.radii.control))
        .bg(gpui_color(palette.tag_bg))
        .text_size(px(style.size))
        .font_weight(FontWeight(style.weight as f32))
        .text_color(gpui_color(palette.muted))
        .child(OFFLINE_RATE_LABEL)
}

/// The live calculator card (CALC-01..04): the elevated split card.
///
/// The expression and the result are re-derived from the query on mutation
/// (cached across unchanged frames), so the snapshot's routing row and this
/// card can never disagree.
pub fn calculator_card(row: &Row, selected: bool, query: &str) -> Div {
    calculator_card_inner(row, selected, query)
}

/// [`calculator_card`] wired for the desktop shell: clicking the card
/// selects an unselected Calculator row and copies an already-selected
/// answer through `desktop-activate` (the real `desktop_exec` copy path),
/// with a hover wash so the affordance reads.
pub fn calculator_card_clickable(
    row: &Row,
    selected: bool,
    query: &str,
    index: usize,
    desktop_state: &Arc<LabAppState>,
) -> gpui::Stateful<Div> {
    let state = Arc::clone(desktop_state);
    let palette = active_palette();
    calculator_card_inner(row, selected, query)
        .id(("zug-calc-card", index))
        .on_click(move |_, window, _| {
            if selected {
                crate::ui_root::click_desktop_action(window, &state, "desktop-activate");
            } else {
                let _ = state.select(index);
                window.refresh();
            }
        })
        .hover(|s| s.bg(gpui_color(palette.row_hover)))
}

fn calculator_card_inner(row: &Row, selected: bool, query: &str) -> Div {
    let calc_card = cached_calc_card(row, query);
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let caption = &tokens.type_.section_header;
    let placeholder = is_placeholder_answer(&calc_card.result);
    let offline_currency = is_offline_currency(query, placeholder);
    let answer = if placeholder {
        KEEP_TYPING.to_owned()
    } else {
        format_result(&calc_card.result)
    };
    let mut card = div()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[4]))
        .h(px(96.0))
        .px(px(layout.spacing[4]))
        .rounded(px(tokens.radii.card))
        .bg(gpui_color(palette.card))
        .border(px(glass::hairline_thickness()))
        .border_color(gpui_color(if selected {
            palette.accent_border
        } else {
            palette.border
        }));
    // Expression — JetBrains Mono, left, with its caption on the same
    // baseline rhythm as the answer.
    card = card.child(
        div()
            .flex()
            .flex_col()
            .items_start()
            .justify_center()
            .flex_1()
            .min_w(px(0.0))
            .gap(px(layout.spacing[0]))
            .child(
                div().flex().items_center().h(px(layout.row_height)).child(
                    div()
                        .max_w_full()
                        .truncate()
                        .font_family(tokens.type_.family_mono.clone())
                        .text_size(px(tokens.type_.row_title.size))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(palette.ink))
                        .child(calc_card.query.clone()),
                ),
            )
            .child(
                div()
                    .text_size(px(caption.size))
                    .font_weight(FontWeight(caption.weight as f32))
                    .text_color(gpui_color(palette.muted))
                    .child("Expression"),
            ),
    );
    // Hairline between the two halves.
    card = card.child(v_hairline(48.0));
    // Result — Newsreader 26 px / 500, right-aligned caption.
    let result_colour = if placeholder {
        palette.muted
    } else {
        palette.ink
    };
    let mut result_text = div()
        .max_w_full()
        .truncate()
        .font_family(tokens.type_.family_serif.clone())
        .text_size(px(26.0))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(result_colour))
        .child(answer);
    if placeholder {
        result_text = result_text.italic();
    }
    // Caption row: the `Result` label, plus the quiet `Offline rates` badge
    // when the answer came from the bundled currency table.
    let mut caption_row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[1]));
    if offline_currency {
        caption_row = caption_row.child(offline_rate_badge(&palette));
    }
    caption_row = caption_row.child(
        div()
            .text_size(px(caption.size))
            .font_weight(FontWeight(caption.weight as f32))
            .text_color(gpui_color(palette.muted))
            .child("Result"),
    );
    card.child(
        div()
            .flex()
            .flex_col()
            .items_end()
            .justify_center()
            .flex_1()
            .min_w(px(0.0))
            .gap(px(layout.spacing[0]))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(layout.row_height))
                    .child(result_text),
            )
            .child(caption_row),
    )
}

fn v_hairline(height: f32) -> Div {
    div()
        .flex_shrink_0()
        .w(px(glass::hairline_thickness()))
        .h(px(height))
        .bg(gpui_color(active_palette().divider))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zug_lab::state::ScoreBreakdown;

    fn test_row(subtitle: &str) -> Row {
        Row {
            id: "__zug_calculator".to_owned(),
            title: "5 km to miles".to_owned(),
            subtitle: subtitle.to_owned(),
            tag: "Calculator".to_owned(),
            score: ScoreBreakdown {
                total: 1.0,
                match_score: 1.0,
                frecency: 0.0,
            },
        }
    }

    #[test]
    fn answers_are_formatted_for_reading() {
        assert_eq!(format_result("3.1068559612 miles"), "3.11 miles");
        assert_eq!(format_result("87"), "87");
        assert_eq!(format_result("87.0"), "87");
        assert_eq!(format_result("0.125"), "0.125");
        assert_eq!(format_result("0.5000"), "0.5");
        assert_eq!(format_result("-3.14159 km"), "-3.14 km");
        assert_eq!(format_result("1234.5678 m"), "1234.57 m");
        assert_eq!(format_result("1,234.5678 miles"), "1234.57 miles");
        assert_eq!(format_result("42%"), "42%");
        assert_eq!(format_result("€9.63456"), "€9.63");
        assert_eq!(format_result("$1,234.5678"), "$1234.57");
        assert_eq!(format_result("1st place"), "1st place");
        assert_eq!(format_result("Aug 5"), "Aug 5");
        assert_eq!(format_result(" 3.9999999 kg "), "4 kg");
        assert_eq!(format_result("-0.00001"), "0");
        // Non-numeric answers survive untouched.
        assert_eq!(format_result("Aug 5"), "Aug 5");
        assert_eq!(format_result("tomorrow"), "tomorrow");
        assert_eq!(format_result(""), "");
    }

    #[test]
    fn incomplete_expressions_are_placeholders() {
        assert!(is_placeholder_answer(""));
        assert!(is_placeholder_answer("  "));
        assert!(is_placeholder_answer("Calculator"));
        assert!(!is_placeholder_answer("87"));
        assert!(!is_placeholder_answer("3.11 miles"));
        assert_eq!(KEEP_TYPING, "Keep typing\u{2026}");
    }

    #[test]
    fn card_builds_for_finished_and_incomplete_expressions() {
        let row = test_row("Calculator");
        let _ = calculator_card(&row, true, "5 km to miles");
        let _ = calculator_card(&row, false, "2+");
        let _ = calculator_card(&row, true, "");
        let _ = calculator_card(&row, false, "hdr");
    }

    #[test]
    fn currency_conversions_are_labelled_offline() {
        assert!(is_offline_currency("100 usd in eur", false));
        assert!(is_offline_currency("10K won to gbp", false));
        // A placeholder has no answer, so it claims no rate.
        assert!(!is_offline_currency("100 usd in eur", true));
        assert!(!is_offline_currency("5 km to miles", false));
        assert!(!is_offline_currency("hdr", false));
        assert!(!is_offline_currency("", false));
        assert_eq!(OFFLINE_RATE_LABEL, "Offline rates");
        // The card paints the badge branch without panicking headlessly.
        let row = test_row("\u{a3}79.81");
        let row = Row {
            title: "100 usd in eur".to_owned(),
            ..row
        };
        let _ = calculator_card(&row, true, "100 usd in eur");
    }

    #[test]
    fn clickable_card_builds_with_a_desktop_state() {
        let row = test_row("\u{a3}79.81");
        let row = Row {
            title: "100 usd in eur".to_owned(),
            ..row
        };
        let state = std::sync::Arc::new(zug_lab::LabAppState::new());
        let _ = calculator_card_clickable(&row, true, "100 usd in eur", 0, &state);
        let _ = calculator_card_clickable(&row, false, "2+", 3, &state);
    }

    #[test]
    fn card_uses_the_elevated_palette_surface() {
        let palette = active_palette();
        let tokens = Tokens::get();
        // Elevated card, 8 px card radius, hairline border (the values the
        // div above paints — pinned here so a token drift is caught).
        assert_eq!(palette.card.a, 0xFF);
        assert_eq!(tokens.radii.card, 8.0);
        assert_eq!(glass::hairline_thickness(), 1.0);
        assert_eq!(tokens.type_.family_serif, "Archivo");
        assert_eq!(tokens.type_.family_mono, "JetBrains Mono");
    }
}
