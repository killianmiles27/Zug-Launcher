//! Pre-normalization: Raycast ergonomics before `fend-core` (CALC-01).
//!
//! `fend-core` already covers arithmetic, percentages (`52% of 900`),
//! base conversion (`to base 16`, `0xff in bin`, base 2..=36), fractions
//! and most unit conversions, so this module only rewrites what it cannot
//! express: compound interest, `dBm`, musical notes, CSS `rem` <-> `px`,
//! `px at <ppi>` lengths, two-argument `round`, `to nearest ...`,
//! `... is what %`, `as fraction`/`as improper` mixed fractions,
//! `... at <rate>` transfer time, inch `in`, degree symbols and (in degree
//! mode) bare trig calls. Everything else is passed through to `fend-core`
//! verbatim after Unicode folding.

use crate::conversions::{
    compound_interest, dbm_to_mw, dbm_to_power, format_money, format_number, hz_to_nearest_note,
    mw_to_dbm, note_to_hz, note_to_midi, parse_number, periods_per_year, px_to_rem, rem_to_px,
    DirectResult, LinearPower,
};
use crate::currency::{bundled_rates, convert_query, ExchangeRates};
use crate::datetime::convert_datetime_query;

/// How a `fend-core` result is post-processed before display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostKind {
    /// Show the `fend-core` output as produced (minus the `approx. ` prefix).
    Plain,
    /// Convert the improper fraction `fend-core` returns to Raycast's mixed
    /// form (`7/4` -> `1 ¾`).
    MixedFraction,
}

/// A query prepared for the engine: either text for `fend-core` or an
/// already-computed result for the custom paths.
#[derive(Clone, Debug, PartialEq)]
pub enum PreparedQuery {
    /// Evaluate `input` with `fend-core`, then apply `post`. When
    /// `unit_override` is set, the trailing unit word of the result is
    /// replaced with it (used for `px at <ppi>` lengths).
    Fend {
        input: String,
        post: PostKind,
        unit_override: Option<String>,
    },
    /// Already computed; `normalized` is the canonical expression stored
    /// on the result.
    Direct {
        result: DirectResult,
        normalized: String,
    },
}

/// Settings that shape normalization and the custom paths.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NormalizeConfig {
    /// CLI degree/radian mode for bare trig calls. Raycast's Math Functions
    /// defaults to radians, so this defaults to [`AngleMode::Radians`].
    pub angle_mode: crate::AngleMode,
    /// CSS root font size: pixels per `rem` (default 16).
    pub rem_base_px: f64,
}

impl Default for NormalizeConfig {
    fn default() -> Self {
        Self {
            angle_mode: crate::AngleMode::Radians,
            rem_base_px: 16.0,
        }
    }
}

/// Folds Unicode shorthands `fend-core` does not know: primes for feet/inch,
/// sharp/flat signs, `×`/`÷`/`−` operators and the degree sign.
pub fn fold_unicode(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    for ch in query.chars() {
        match ch {
            '\u{2032}' => out.push('\''),
            '\u{2033}' => out.push('"'),
            '\u{266f}' => out.push('#'),
            '\u{266d}' => out.push('b'),
            '\u{d7}' => out.push('*'),
            '\u{f7}' => out.push('/'),
            '\u{2212}' => out.push('-'),
            '\u{b0}' => out.push_str(" deg"),
            _ => out.push(ch),
        }
    }
    out
}

/// Prepares `query` for evaluation with the bundled FX snapshot and wall
/// time. Prefer [`prepare_with`] when the caller owns a rate table or a
/// fixed clock (engine/tests/lab). Shared by both: currency and datetime
/// sheets resolve here, everything else falls through to `fend-core`.
pub fn prepare(query: &str, config: NormalizeConfig) -> PreparedQuery {
    prepare_with(query, config, Some(bundled_rates()), chrono::Utc::now())
}

/// Prepares `query` with an explicit FX table and `now` (deterministic
/// under `FakeClock`-style fixed time; never touches the network).
///
/// `rates = None` preserves the legacy contract: currency-shaped queries
/// reach `fend-core` and fail with `ExchangeRatesUnavailable`.
pub fn prepare_with(
    query: &str,
    config: NormalizeConfig,
    rates: Option<&ExchangeRates>,
    now: chrono::DateTime<chrono::Utc>,
) -> PreparedQuery {
    if let Some(result) = crate::travel::convert_travel_query(query) {
        return PreparedQuery::Direct {
            normalized: query.trim().to_owned(),
            result,
        };
    }
    if let Some(rates) = rates {
        if let Some(result) = convert_query(query, rates) {
            return PreparedQuery::Direct {
                normalized: query.trim().to_owned(),
                result,
            };
        }
    }
    if let Some(result) = convert_datetime_query(query, now) {
        return PreparedQuery::Direct {
            normalized: query.trim().to_owned(),
            result,
        };
    }
    prepare_core(query, config)
}

fn prepare_core(query: &str, config: NormalizeConfig) -> PreparedQuery {
    let folded = fold_unicode(query.trim());
    if folded.is_empty() {
        return PreparedQuery::Fend {
            input: folded,
            post: PostKind::Plain,
            unit_override: None,
        };
    }
    if let Some(result) = try_compound_interest(&folded) {
        return PreparedQuery::Direct {
            normalized: folded.clone(),
            result,
        };
    }
    if let Some(result) = try_dbm(&folded) {
        return PreparedQuery::Direct {
            normalized: folded.clone(),
            result,
        };
    }
    if let Some(result) = try_music(&folded) {
        return PreparedQuery::Direct {
            normalized: folded.clone(),
            result,
        };
    }
    if let Some(result) = try_rem_px(&folded, config.rem_base_px) {
        return PreparedQuery::Direct {
            normalized: folded.clone(),
            result,
        };
    }
    if let Some(prepared) = try_ppi_px(&folded) {
        return prepared;
    }
    if let Some(prepared) = try_rounding(&folded) {
        return prepared;
    }
    if let Some(prepared) = try_what_percent(&folded) {
        return prepared;
    }
    if let Some(prepared) = try_fraction_words(&folded) {
        return prepared;
    }
    if let Some(prepared) = try_transfer_time(&folded) {
        return prepared;
    }
    let input = normalize_fend_input(&folded, config.angle_mode);
    PreparedQuery::Fend {
        input,
        post: PostKind::Plain,
        unit_override: None,
    }
}

fn fend(input: String) -> PreparedQuery {
    PreparedQuery::Fend {
        input,
        post: PostKind::Plain,
        unit_override: None,
    }
}

/// Applies the `fend-core` rewrites that need no custom result: `in base`,
/// degree words, the inch `in` collision and degree-mode trig.
pub fn normalize_fend_input(query: &str, angle_mode: crate::AngleMode) -> String {
    let mut text = query.to_owned();
    text = text.replace(" in base ", " to base ");
    text = replace_degree_words(&text);
    text = fix_inch_in(&text);
    if angle_mode == crate::AngleMode::Degrees {
        text = rewrite_trig_degrees(&text);
    } else {
        text = map_inverse_trig(&text);
    }
    text
}

fn replace_degree_words(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut first = true;
    for token in text.split_whitespace() {
        if !first {
            out.push(' ');
        }
        first = false;
        let core = token.trim_end_matches([')', '(', ',', ';', '.', ':']);
        let suffix = &token[core.len()..];
        let lower = core.to_ascii_lowercase();
        if lower == "degrees" || lower == "degree" {
            out.push_str("deg");
            out.push_str(suffix);
        } else {
            out.push_str(token);
        }
    }
    out
}

fn map_inverse_trig(text: &str) -> String {
    text.replace("arcsin", "asin")
        .replace("arccos", "acos")
        .replace("arctan", "atan")
}

/// Rewrites bare trig calls to explicit degrees: `sin(30)` -> `sin((30) deg)`,
/// `(asin 0.5)` -> `((asin 0.5) in deg)`, plus `sin 30` -> `sin((30) deg)`.
/// Calls that already name an angle unit are left alone.
pub fn rewrite_trig_degrees(text: &str) -> String {
    let text = map_inverse_trig(text);
    let mut out = text;
    for name in ["sin", "cos", "tan"] {
        out = rewrite_forward_degrees(&out, name);
    }
    for name in ["asin", "acos", "atan"] {
        out = rewrite_inverse_degrees(&out, name);
    }
    out
}

fn rewrite_forward_degrees(text: &str, name: &str) -> String {
    let mut result = text.to_owned();
    let needle = format!("{name}(");
    let mut search_from = 0;
    while let Some(offset) = result[search_from..].find(&needle) {
        let start = search_from + offset;
        let Some(close) = matching_paren(&result, start + needle.len() - 1) else {
            break;
        };
        let inner = result[start + needle.len()..close].to_owned();
        let already_angled = inner.contains("deg") || inner.contains("rad") || inner.contains("°");
        if !already_angled {
            let replacement = format!("{name}(({inner}) deg)");
            result.replace_range(start..=close, &replacement);
            search_from = start + replacement.len();
        } else {
            search_from = close + 1;
        }
    }
    // Paren-less form at the end: `sin 30`.
    let prefix = format!("{name} ");
    if let Some(position) = result.rfind(&prefix) {
        let before_ok = if position == 0 {
            true
        } else {
            result[..position]
                .chars()
                .last()
                .is_some_and(|ch| !ch.is_alphanumeric())
        };
        if before_ok {
            let tail = result[position + prefix.len()..].trim();
            if !tail.is_empty()
                && tail
                    .chars()
                    .all(|ch| ch.is_ascii_digit() || ch == '.' || ch == '-')
            {
                let replacement = format!("{name}(({tail}) deg)");
                result.replace_range(position..result.len(), &replacement);
            }
        }
    }
    result
}

fn rewrite_inverse_degrees(text: &str, name: &str) -> String {
    let mut result = text.to_owned();
    let needle = format!("{name}(");
    let mut search_from = 0;
    while let Some(offset) = result[search_from..].find(&needle) {
        let start = search_from + offset;
        let Some(close) = matching_paren(&result, start + needle.len() - 1) else {
            break;
        };
        let inner = result[start + needle.len()..close].to_owned();
        let replacement = format!("(({name}({inner}))) in deg");
        result.replace_range(start..=close, &replacement);
        search_from = start + replacement.len();
    }
    result
}

fn matching_paren(text: &str, open: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.get(open) != Some(&b'(') {
        return None;
    }
    let mut depth = 0_i32;
    for (index, &byte) in bytes.iter().enumerate().skip(open) {
        match byte {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

/// Fixes the inch abbreviation `in`, which collides with fend's conversion
/// operator: `10 in to cm` -> `10 inch to cm`, `5 m to in` -> `5 m to inch`.
pub fn fix_inch_in(text: &str) -> String {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    if tokens.is_empty() {
        return text.to_owned();
    }
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    for (index, token) in tokens.iter().enumerate() {
        let lower = token.to_ascii_lowercase();
        if lower == "in" {
            let previous = out.last().map(String::as_str).unwrap_or("");
            let next = tokens.get(index + 1).copied().unwrap_or("");
            let next_lower = next.to_ascii_lowercase();
            let previous_is_number = parse_number(previous).is_some();
            let next_is_operator = next_lower == "to" || next_lower == "in" || next.is_empty();
            let previous_is_conversion_word =
                previous.eq_ignore_ascii_case("to") || previous.eq_ignore_ascii_case("in");
            if (previous_is_number && next_is_operator)
                || (previous_is_conversion_word && next.is_empty())
            {
                out.push("inch".to_owned());
            } else {
                out.push(token.to_string());
            }
        } else if let Some(prefix) = attached_inch(token) {
            out.push(prefix);
            out.push("inch".to_owned());
        } else {
            out.push(token.to_string());
        }
    }
    out.join(" ")
}

/// `10in` / `2.5in` -> `10` / `2.5` prefix (the caller appends `inch`).
fn attached_inch(token: &str) -> Option<String> {
    let lower = token.to_ascii_lowercase();
    let stripped = lower.strip_suffix("in")?;
    if stripped.is_empty() || stripped == "in" {
        return None;
    }
    if parse_number(stripped).is_some() {
        Some(token[..token.len() - 2].to_owned())
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Compound interest: `$1000 at 5% for 10 years compounded annually`.
// ---------------------------------------------------------------------------

fn try_compound_interest(query: &str) -> Option<DirectResult> {
    let tokens: Vec<&str> = query.split_whitespace().collect();
    let at = tokens
        .iter()
        .position(|token| token.eq_ignore_ascii_case("at"))?;
    let (principal, symbol) = parse_principal(&tokens[..at])?;
    // Rate: `<n>%` or `<n> %`.
    let mut cursor = at + 1;
    let rate_text = tokens.get(cursor).copied()?;
    let (rate, rate_used) = parse_percent_token(rate_text, tokens.get(cursor + 1).copied())?;
    cursor += rate_used;
    if !tokens
        .get(cursor)
        .is_some_and(|token| token.eq_ignore_ascii_case("for"))
    {
        return None;
    }
    cursor += 1;
    let years = parse_number(tokens.get(cursor)?)?;
    cursor += 1;
    if !tokens.get(cursor).is_some_and(|token| {
        token.eq_ignore_ascii_case("years")
            || token.eq_ignore_ascii_case("year")
            || token.eq_ignore_ascii_case("yrs")
            || token.eq_ignore_ascii_case("yr")
    }) {
        return None;
    }
    cursor += 1;
    let mut periods = 1.0;
    if tokens
        .get(cursor)
        .is_some_and(|token| token.eq_ignore_ascii_case("compounded"))
    {
        let freq = tokens[cursor + 1..].join(" ");
        periods = periods_per_year(freq.trim_end_matches('.'))?;
    } else if cursor < tokens.len() {
        return None;
    }
    let future = compound_interest(principal, rate, years, periods);
    let display = format_money(future, &symbol);
    Some(DirectResult {
        copy_text: display.clone(),
        display,
    })
}

fn parse_principal(tokens: &[&str]) -> Option<(f64, String)> {
    if tokens.is_empty() {
        return None;
    }
    if tokens.len() == 2 && matches!(tokens[0], "$" | "€" | "£" | "¥") {
        if let Some(value) = parse_number(tokens[1]) {
            return Some((value, tokens[0].to_owned()));
        }
    }
    let first = tokens[0];
    for symbol in ["$", "€", "£", "¥"] {
        if let Some(rest) = first.strip_prefix(symbol) {
            if !rest.is_empty() && tokens.len() == 1 {
                if let Some(value) = parse_number(rest) {
                    return Some((value, symbol.to_owned()));
                }
            }
        }
    }
    if tokens.len() == 1 {
        parse_number(first).map(|value| (value, String::new()))
    } else {
        None
    }
}

fn parse_percent_token(token: &str, next: Option<&str>) -> Option<(f64, usize)> {
    if let Some(stripped) = token.strip_suffix('%') {
        if !stripped.is_empty() {
            return parse_number(stripped).map(|rate| (rate, 1));
        }
    }
    if next == Some("%") {
        parse_number(token).map(|rate| (rate, 2))
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// dBm: `30 dBm in watts`, `10 dBm to mW`, `1 W to dBm`, bare `10 dBm`.
// ---------------------------------------------------------------------------

fn try_dbm(query: &str) -> Option<DirectResult> {
    let tokens: Vec<&str> = query.split_whitespace().collect();
    if tokens.len() == 1 {
        let value = parse_amount_unit(tokens[0], "dbm")?;
        let mw = dbm_to_mw(value);
        let display = format!("{} mW", format_number(mw, 6));
        return Some(DirectResult {
            copy_text: display.clone(),
            display,
        });
    }
    if tokens.len() == 2 && tokens[1].eq_ignore_ascii_case("dbm") {
        let value = parse_number(tokens[0])?;
        let mw = dbm_to_mw(value);
        let display = format!("{} mW", format_number(mw, 6));
        return Some(DirectResult {
            copy_text: display.clone(),
            display,
        });
    }
    if tokens.len() == 4 {
        // `30 dBm to mW` / `30 dBm in watts`.
        let value = parse_amount_unit(tokens[0], "dbm")?;
        if tokens[1].eq_ignore_ascii_case("dbm") && is_conversion_word(tokens[2]) {
            let target = LinearPower::from_unit(tokens[3])?;
            let converted = dbm_to_power(value, target);
            let display = format!("{} {}", format_number(converted, 6), target.suffix());
            return Some(DirectResult {
                copy_text: display.clone(),
                display,
            });
        }
        // `1 W to dBm`.
        let tag = LinearPower::from_unit(tokens[1])?;
        if is_conversion_word(tokens[2]) && tokens[3].eq_ignore_ascii_case("dbm") {
            let value = parse_number(tokens[0])?;
            let source = match tag {
                LinearPower::Watts(_) => LinearPower::Watts(value),
                LinearPower::Milliwatts(_) => LinearPower::Milliwatts(value),
                LinearPower::Kilowatts(_) => LinearPower::Kilowatts(value),
            };
            let dbm = mw_to_dbm(source.to_mw());
            let display = format!("{} dBm", format_number(dbm, 6));
            return Some(DirectResult {
                copy_text: display.clone(),
                display,
            });
        }
        return None;
    }
    // Attached form: `30dBm to W` / `1W to dBm`.
    if tokens.len() == 3 && is_conversion_word(tokens[1]) {
        if let Some(value) = parse_amount_unit(tokens[0], "dbm") {
            let target = LinearPower::from_unit(tokens[2])?;
            let converted = dbm_to_power(value, target);
            let display = format!("{} {}", format_number(converted, 6), target.suffix());
            return Some(DirectResult {
                copy_text: display.clone(),
                display,
            });
        }
    }
    None
}

fn is_conversion_word(token: &str) -> bool {
    token.eq_ignore_ascii_case("to") || token.eq_ignore_ascii_case("in")
}

/// Parses `30dbm` / `30 dBm` style amounts: the token is just the number, or
/// the number with `unit` attached. Returns the bare number.
fn parse_amount_unit(token: &str, unit: &str) -> Option<f64> {
    if let Some(value) = parse_number(token) {
        return Some(value);
    }
    let stripped = token
        .to_ascii_lowercase()
        .strip_suffix(unit)
        .map(|prefix| token[..prefix.len()].to_owned())?;
    parse_number(stripped.trim())
}

// ---------------------------------------------------------------------------
// Music notes: `c4 to hz`, bare `A4`, `440 Hz to A4`.
// ---------------------------------------------------------------------------

fn try_music(query: &str) -> Option<DirectResult> {
    let tokens: Vec<&str> = query.split_whitespace().collect();
    match tokens.as_slice() {
        [note] => {
            note_to_midi(note)?;
            let hz = note_to_hz(note)?;
            let display = format!("{} Hz", format_number(hz, 2));
            Some(DirectResult {
                copy_text: display.clone(),
                display,
            })
        }
        [note, operator, target] if is_conversion_word(operator) && is_hz_word(target) => {
            note_to_midi(note)?;
            let hz = note_to_hz(note)?;
            let display = format!("{} Hz", format_number(hz, 2));
            Some(DirectResult {
                copy_text: display.clone(),
                display,
            })
        }
        [frequency, unit, operator, note] if is_hz_word(unit) && is_conversion_word(operator) => {
            let hz = parse_number(frequency)?;
            let (_, name, cents) = hz_to_nearest_note(hz)?;
            let display = if cents.abs() <= 0.5 {
                name
            } else {
                format!("{name} ({cents:+.1} cents)")
            };
            Some(DirectResult {
                copy_text: display.clone(),
                display,
            })
        }
        _ => None,
    }
}

fn is_hz_word(token: &str) -> bool {
    token.eq_ignore_ascii_case("hz") || token.eq_ignore_ascii_case("hertz")
}

// ---------------------------------------------------------------------------
// CSS rem <-> px. `fend-core`'s `rem` is a radiation dose (1/100 Sv), so
// anything headed to `px` is computed here with the configured base.
// ---------------------------------------------------------------------------

fn try_rem_px(query: &str, rem_base_px: f64) -> Option<DirectResult> {
    let lower = query.to_ascii_lowercase();
    if lower.contains("sv") || lower.contains("mrem") || lower.contains("rem to sv") {
        return None;
    }
    let tokens: Vec<&str> = query.split_whitespace().collect();
    let base = inline_rem_base(&tokens).unwrap_or(rem_base_px);
    // `<n> rem to px ...` / `<n> rem in px ...`.
    if tokens.len() >= 4 {
        let rem = tokens
            .first()
            .and_then(|token| parse_amount_unit(token, "rem"));
        let rem_target = tokens[1].eq_ignore_ascii_case("rem")
            && is_conversion_word(tokens[2])
            && tokens[3].eq_ignore_ascii_case("px");
        if let Some(rem) = rem {
            if rem_target {
                let px = rem_to_px(rem, base);
                let display = format!("{} px", format_number(px, 6));
                return Some(DirectResult {
                    copy_text: display.clone(),
                    display,
                });
            }
        }
        let px = tokens
            .first()
            .and_then(|token| parse_amount_unit(token, "px"));
        let px_target = tokens[1].eq_ignore_ascii_case("px")
            && is_conversion_word(tokens[2])
            && tokens[3].eq_ignore_ascii_case("rem");
        if let Some(px) = px {
            if px_target {
                let rem = px_to_rem(px, base);
                let display = format!("{} rem", format_number(rem, 6));
                return Some(DirectResult {
                    copy_text: display.clone(),
                    display,
                });
            }
        }
    }
    // Attached: `2rem to px`.
    if tokens.len() >= 3 && is_conversion_word(tokens[1]) {
        let rem = parse_amount_unit(tokens[0], "rem");
        if let Some(rem) = rem {
            if tokens[2].eq_ignore_ascii_case("px") {
                let px = rem_to_px(rem, base);
                let display = format!("{} px", format_number(px, 6));
                return Some(DirectResult {
                    copy_text: display.clone(),
                    display,
                });
            }
        }
    }
    // Bare attached: `2rem` / `2rem at 14px base`.
    if tokens.len() == 1 {
        if let Some(rem) = parse_amount_unit(tokens[0], "rem") {
            let px = rem_to_px(rem, base);
            let display = format!("{} px", format_number(px, 6));
            return Some(DirectResult {
                copy_text: display.clone(),
                display,
            });
        }
    }
    // Bare `<n> rem` (with an optional `at 14px base` tail).
    if tokens.len() >= 2 && tokens[1].eq_ignore_ascii_case("rem") {
        let numeric: Vec<&str> = tokens
            .iter()
            .copied()
            .take_while(|token| {
                !token.eq_ignore_ascii_case("at") && !token.eq_ignore_ascii_case("with")
            })
            .collect();
        if numeric.len() == 2 {
            if let Some(rem) = parse_number(numeric[0]) {
                let px = rem_to_px(rem, base);
                let display = format!("{} px", format_number(px, 6));
                return Some(DirectResult {
                    copy_text: display.clone(),
                    display,
                });
            }
        }
    }
    None
}

/// `at 14px base` / `with 14 px base` inline base, as a pixel count.
fn inline_rem_base(tokens: &[&str]) -> Option<f64> {
    for (index, token) in tokens.iter().enumerate() {
        if token.eq_ignore_ascii_case("at") || token.eq_ignore_ascii_case("with") {
            if let Some(value) = tokens
                .get(index + 1)
                .and_then(|base| parse_amount_unit(base, "px"))
            {
                return Some(value);
            }
            if let Some(value) = tokens.get(index + 1).and_then(|base| parse_number(base)) {
                return Some(value);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Lengths in pixels at a density: `2 inches in px at 72 ppi`.
// ---------------------------------------------------------------------------

fn try_ppi_px(query: &str) -> Option<PreparedQuery> {
    let tokens: Vec<&str> = query.split_whitespace().collect();
    // Find `px` followed by `at <n> ppi`.
    let px = tokens
        .iter()
        .position(|token| token.eq_ignore_ascii_case("px"))?;
    if px == 0 {
        return None;
    }
    let length = tokens[..px].join(" ");
    let length = length.trim_end();
    let tail = &tokens[px + 1..];
    if tail.len() != 3
        || !tail[0].eq_ignore_ascii_case("at")
        || !tail[2].eq_ignore_ascii_case("ppi")
    {
        return None;
    }
    let ppi = parse_number(tail[1])?;
    let length = length
        .strip_suffix(" in")
        .or_else(|| length.strip_suffix(" to"))
        .unwrap_or(length)
        .trim_end();
    if length.is_empty() {
        return None;
    }
    Some(PreparedQuery::Fend {
        input: format!("(({length}) to inches) * {ppi}"),
        post: PostKind::Plain,
        unit_override: Some("px".to_owned()),
    })
}

// ---------------------------------------------------------------------------
// Rounding: `round(<expr>, <n>)` and `... to nearest <word>`.
// ---------------------------------------------------------------------------

fn try_rounding(query: &str) -> Option<PreparedQuery> {
    let trimmed = query.trim();
    if trimmed.to_ascii_lowercase().starts_with("round(") && trimmed.ends_with(')') {
        let open = trimmed.find('(')?;
        let inner = &trimmed[open + 1..trimmed.len() - 1];
        let comma = inner.rfind(',')?;
        let expr = inner[..comma].trim();
        let places: i32 = inner[comma + 1..].trim().parse().ok()?;
        if expr.is_empty() {
            return None;
        }
        let scale = 10_f64.powi(-places);
        let input = format!("round(({expr})/{scale})*{scale}");
        return Some(fend(input));
    }
    // `X to nearest <word>` / `rounded to nearest <word>`.
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    let to = tokens
        .iter()
        .position(|token| token.eq_ignore_ascii_case("to"))?;
    if tokens
        .get(to + 1)
        .is_some_and(|token| token.eq_ignore_ascii_case("nearest"))
    {
        let word = tokens.get(to + 2).copied()?.trim_end_matches('.');
        let places = nearest_places(word)?;
        let mut lhs = tokens[..to].join(" ");
        if lhs.to_ascii_lowercase().starts_with("rounded ") {
            lhs = lhs[8..].trim().to_owned();
        }
        if lhs.is_empty() {
            return None;
        }
        if places >= 0 {
            return Some(fend(format!("({lhs} to {places} dp)")));
        }
        let scale = 10_f64.powi(-places);
        return Some(fend(format!("round(({lhs})/{scale})*{scale}")));
    }
    None
}

fn nearest_places(word: &str) -> Option<i32> {
    match word.to_ascii_lowercase().as_str() {
        "integer" | "integers" | "whole" => Some(0),
        "tenth" | "tenths" => Some(1),
        "hundredth" | "hundredths" => Some(2),
        "thousandth" | "thousandths" => Some(3),
        "ten-thousandth" | "ten-thousandths" => Some(4),
        "ten" | "tens" => Some(-1),
        "hundred" | "hundreds" => Some(-2),
        "thousand" | "thousands" => Some(-3),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// `1/8 is what %` and `as fraction` / `as improper` / `as mixed`.
// ---------------------------------------------------------------------------

fn try_what_percent(query: &str) -> Option<PreparedQuery> {
    for suffix in ["is what %", "is what percent", "is what percentage"] {
        if query.to_ascii_lowercase().ends_with(suffix) {
            let lhs = query[..query.len() - suffix.len()].trim();
            if !lhs.is_empty() {
                let input = format!("({lhs})*100%");
                return Some(fend(input));
            }
        }
    }
    None
}

fn try_fraction_words(query: &str) -> Option<PreparedQuery> {
    let lower = query.to_ascii_lowercase();
    for (suffix, mixed) in [
        (" as fraction", true),
        (" as mixed", true),
        (" as improper", false),
    ] {
        if lower.ends_with(suffix) {
            let lhs = query[..query.len() - suffix.len()].trim();
            if !lhs.is_empty() {
                return Some(PreparedQuery::Fend {
                    input: format!("({lhs}) to fraction"),
                    post: if mixed {
                        PostKind::MixedFraction
                    } else {
                        PostKind::Plain
                    },
                    unit_override: None,
                });
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Transfer time: `10 GB at 100 Mbps` -> `(10 GB)/(100 Mbps)`.
// ---------------------------------------------------------------------------

fn try_transfer_time(query: &str) -> Option<PreparedQuery> {
    let tokens: Vec<&str> = query.split_whitespace().collect();
    let at = tokens
        .iter()
        .position(|token| token.eq_ignore_ascii_case("at"))?;
    if at != 2 || tokens.len() != 5 {
        return None;
    }
    let data_value = tokens[0];
    parse_number(data_value)?;
    let rate_value = tokens[3];
    parse_number(rate_value)?;
    let rate_unit = tokens[4].to_ascii_lowercase();
    let looks_like_rate = rate_unit.contains("bps") || rate_unit.ends_with("/s");
    if !looks_like_rate {
        return None;
    }
    let lhs = format!("{} {}", tokens[0], tokens[1]);
    let rhs = format!("{} {}", tokens[3], tokens[4]);
    Some(fend(format!("({lhs})/({rhs})")))
}

/// Swaps the source and target of a simple conversion (`5 km to miles` ->
/// `5 miles to km`), the Raycast `Swap Units` action for history entries.
/// Returns `None` when the query is not a simple `<value> <unit> to|in <unit>`
/// conversion.
pub fn swap_units_query(query: &str) -> Option<String> {
    let tokens: Vec<&str> = query.split_whitespace().collect();
    if tokens.len() != 4 {
        return None;
    }
    if parse_number(tokens[0]).is_none() || !is_conversion_word(tokens[2]) {
        return None;
    }
    Some(format!(
        "{} {} {} {}",
        tokens[0], tokens[3], tokens[2], tokens[1]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AngleMode;

    fn prepared(query: &str) -> PreparedQuery {
        prepare(query, NormalizeConfig::default())
    }

    #[test]
    fn unicode_folds_primes_and_operators() {
        assert_eq!(fold_unicode("6′2″ to m"), "6'2\" to m");
        assert_eq!(fold_unicode("2×3"), "2*3");
        assert_eq!(fold_unicode("A♯4 to Hz"), "A#4 to Hz");
    }

    #[test]
    fn compound_interest_parses_raycast_syntax() {
        match prepared("$1000 at 5% for 10 years compounded annually") {
            PreparedQuery::Direct { result, .. } => assert_eq!(result.display, "$1,628.89"),
            other => panic!("expected direct result, got {other:?}"),
        }
        match prepared("1000 at 5% for 10 years") {
            PreparedQuery::Direct { result, .. } => assert_eq!(result.display, "1,628.89"),
            other => panic!("expected direct result, got {other:?}"),
        }
        match prepared("1000 at 6% for 2 years compounded monthly") {
            PreparedQuery::Direct { result, .. } => {
                assert_eq!(result.display, "1,127.16");
            }
            other => panic!("expected direct result, got {other:?}"),
        }
    }

    #[test]
    fn dbm_parses_all_directions() {
        match prepared("30 dBm in watts") {
            PreparedQuery::Direct { result, .. } => assert_eq!(result.display, "1 W"),
            other => panic!("got {other:?}"),
        }
        match prepared("10 dBm to mW") {
            PreparedQuery::Direct { result, .. } => assert_eq!(result.display, "10 mW"),
            other => panic!("got {other:?}"),
        }
        match prepared("1 W to dBm") {
            PreparedQuery::Direct { result, .. } => assert_eq!(result.display, "30 dBm"),
            other => panic!("got {other:?}"),
        }
        match prepared("10 dBm") {
            PreparedQuery::Direct { result, .. } => assert_eq!(result.display, "10 mW"),
            other => panic!("got {other:?}"),
        }
    }

    #[test]
    fn music_parses_note_forms() {
        match prepared("c4 to hz") {
            PreparedQuery::Direct { result, .. } => assert_eq!(result.display, "261.63 Hz"),
            other => panic!("got {other:?}"),
        }
        match prepared("A4 to Hz") {
            PreparedQuery::Direct { result, .. } => assert_eq!(result.display, "440 Hz"),
            other => panic!("got {other:?}"),
        }
        match prepared("440 Hz to A4") {
            PreparedQuery::Direct { result, .. } => assert_eq!(result.display, "A4"),
            other => panic!("got {other:?}"),
        }
    }

    #[test]
    fn rem_redirects_css_to_pixels() {
        match prepared("2 rem to px") {
            PreparedQuery::Direct { result, .. } => assert_eq!(result.display, "32 px"),
            other => panic!("got {other:?}"),
        }
        match prepared("1.5 rem to px at 14px base") {
            PreparedQuery::Direct { result, .. } => assert_eq!(result.display, "21 px"),
            other => panic!("got {other:?}"),
        }
        match prepared("1 rem to Sv") {
            PreparedQuery::Fend { .. } => {}
            other => panic!("radiation rem must stay in fend, got {other:?}"),
        }
    }

    #[test]
    fn ppi_lengths_become_pixels() {
        match prepared("2 inches in px at 72 ppi") {
            PreparedQuery::Fend {
                input,
                unit_override,
                ..
            } => {
                assert_eq!(input, "((2 inches) to inches) * 72");
                assert_eq!(unit_override.as_deref(), Some("px"));
            }
            other => panic!("got {other:?}"),
        }
    }

    #[test]
    fn rounding_and_nearest_rewrite() {
        match prepared("round(123.456, -1)") {
            PreparedQuery::Fend { input, .. } => assert_eq!(input, "round((123.456)/10)*10"),
            other => panic!("got {other:?}"),
        }
        match prepared("3.14159 to nearest hundredth") {
            PreparedQuery::Fend { input, .. } => assert_eq!(input, "(3.14159 to 2 dp)"),
            other => panic!("got {other:?}"),
        }
        match prepared("123.4 to nearest hundred") {
            PreparedQuery::Fend { input, .. } => assert_eq!(input, "round((123.4)/100)*100"),
            other => panic!("got {other:?}"),
        }
    }

    #[test]
    fn what_percent_and_fraction_words_rewrite() {
        match prepared("1/8 is what %") {
            PreparedQuery::Fend { input, .. } => assert_eq!(input, "(1/8)*100%"),
            other => panic!("got {other:?}"),
        }
        match prepared("1.75 as fraction") {
            PreparedQuery::Fend { input, post, .. } => {
                assert_eq!(input, "(1.75) to fraction");
                assert_eq!(post, PostKind::MixedFraction);
            }
            other => panic!("got {other:?}"),
        }
    }

    #[test]
    fn transfer_time_rewrites_at_to_division() {
        match prepared("10 GB at 100 Mbps") {
            PreparedQuery::Fend { input, .. } => assert_eq!(input, "(10 GB)/(100 Mbps)"),
            other => panic!("got {other:?}"),
        }
    }

    #[test]
    fn inch_collision_and_degree_words() {
        assert_eq!(fix_inch_in("10 in to cm"), "10 inch to cm");
        assert_eq!(fix_inch_in("5 m to in"), "5 m to inch");
        assert_eq!(fix_inch_in("10in to cm"), "10 inch to cm");
        assert_eq!(fix_inch_in("5 km in miles"), "5 km in miles");
        assert_eq!(replace_degree_words("sin(30 degrees)"), "sin(30 deg)");
    }

    #[test]
    fn degree_mode_rewrites_bare_trig() {
        assert_eq!(
            normalize_fend_input("sin(30)", AngleMode::Degrees),
            "sin((30) deg)"
        );
        assert_eq!(
            normalize_fend_input("sin(pi/2)", AngleMode::Degrees),
            "sin((pi/2) deg)"
        );
        assert_eq!(
            normalize_fend_input("sin(30)", AngleMode::Radians),
            "sin(30)"
        );
    }

    #[test]
    fn swap_helper_reverses_simple_conversions() {
        assert_eq!(
            swap_units_query("5 km to miles").as_deref(),
            Some("5 miles to km")
        );
        assert_eq!(
            swap_units_query("10 ft in m").as_deref(),
            Some("10 m in ft")
        );
        assert_eq!(swap_units_query("2+2"), None);
    }
}
