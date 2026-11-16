//! The calculator engine (CALC-01): a thin wrapper around `fend-core`
//! with the [`crate::normalize`] pre-processing layer, a result type that
//! feeds the result card, rolling history and the `Enter`/`Ctrl+Enter`
//! intents. `fend-core` does the arbitrary-precision math and the unit
//! database; this layer only shapes input and output.

use serde::{Deserialize, Serialize};

use crate::conversions::format_mixed_fraction;
use crate::currency::ExchangeRates;
use crate::history::{system_now_ms, CalcHistory, HistoryEntry, THREE_MONTHS_MS};
use crate::normalize::{prepare_with, NormalizeConfig, PostKind, PreparedQuery};

/// Angle mode for bare trig calls. Raycast's Math Functions defaults to
/// radians (switchable to degrees); `fend-core` is radian-native, so
/// [`AngleMode::Radians`] is the default and [`AngleMode::Degrees`]
/// rewrites bare calls to explicit degrees.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AngleMode {
    /// Radians (Raycast default).
    #[default]
    Radians,
    /// Degrees: `sin(30)` means `sin(30°)`.
    Degrees,
}

/// Engine settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalculatorConfig {
    /// Angle mode for bare trig calls.
    pub angle_mode: AngleMode,
    /// CSS root font size in pixels per `rem` (CALC-02 default 16).
    pub rem_base_px: f64,
    /// History retention in milliseconds (Raycast: three months).
    pub history_retention_ms: u64,
}

impl Default for CalculatorConfig {
    fn default() -> Self {
        Self {
            angle_mode: AngleMode::Radians,
            rem_base_px: 16.0,
            history_retention_ms: THREE_MONTHS_MS,
        }
    }
}

/// A failed evaluation. Currency conversions without a rate handler land
/// in [`CalError::ExchangeRatesUnavailable`] so the UI can explain, not
/// crash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CalError {
    /// Empty or whitespace-only query.
    Empty,
    /// `fend-core` could not parse the query.
    Parse(String),
    /// `fend-core` failed to evaluate the query.
    Eval(String),
    /// Currency units need an exchange-rate handler (offline lab has none).
    ExchangeRatesUnavailable,
    /// Probably-unknown identifier (e.g. an unregistered unit).
    UnknownUnit(String),
    /// Number-base conversion with a base outside 2..=36.
    BaseTooLarge(u32),
    /// Valid query that produces no displayable value (e.g. `x = 2`).
    NoResult,
}

impl std::fmt::Display for CalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "empty query"),
            Self::Parse(message) => write!(f, "could not parse: {message}"),
            Self::Eval(message) => write!(f, "could not evaluate: {message}"),
            Self::ExchangeRatesUnavailable => write!(
                f,
                "exchange rates are not available (offline lab has no rates; inject a handler to enable currency)"
            ),
            Self::UnknownUnit(identifier) => write!(f, "unknown unit or name: {identifier}"),
            Self::BaseTooLarge(base) => write!(
                f,
                "base {base} is not supported (bases 2 to 36 only)"
            ),
            Self::NoResult => write!(f, "expression has no value to copy"),
        }
    }
}

impl std::error::Error for CalError {}

/// The result of one evaluation: everything the result card and the
/// `Enter`/`Ctrl+Enter` intents need.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalResult {
    /// Query as typed (trimmed).
    pub query: String,
    /// Canonical expression (the `fend-core` input, or the original query
    /// for custom paths).
    pub normalized: String,
    /// What the result card shows.
    pub display: String,
    /// What `Enter` copies to the clipboard.
    pub copy_text: String,
    /// Leading numeric value of the result, when parseable.
    pub value: Option<f64>,
    /// Whether the query was a unit/base conversion.
    pub is_conversion: bool,
    /// Source unit word of a conversion (`km` in `5 km to miles`).
    pub source_unit: Option<String>,
    /// Target unit word of a conversion (`miles` in `5 km to miles`).
    pub target_unit: Option<String>,
}

impl CalResult {
    /// What `Enter` does: copy [`CalResult::copy_text`] to the clipboard.
    pub fn copy_intent(&self) -> crate::CalcIntent {
        crate::CalcIntent::copy(self.copy_text.clone())
    }

    /// What `Ctrl+Enter` does: paste [`CalResult::copy_text`] into the
    /// query field.
    pub fn paste_intent(&self) -> crate::CalcIntent {
        crate::CalcIntent::paste(self.copy_text.clone())
    }

    /// The live result card model for `LauncherView` (Batch 7 wiring).
    pub fn to_card(&self) -> crate::CalcCard {
        crate::CalcCard::from_result(self)
    }

    /// The row `zug-search` ranks for this result: title is the answer,
    /// subtitle is the query, kind is [`zug_search::ItemKind::Calculator`].
    pub fn to_search_item(&self) -> zug_search::SearchItem {
        use zug_search::ItemKind;
        let mut keywords: Vec<String> = self
            .query
            .split_whitespace()
            .map(|word| word.to_ascii_lowercase())
            .collect();
        keywords.push("calculator".to_owned());
        if let Some(unit) = &self.target_unit {
            keywords.push(unit.to_ascii_lowercase());
        }
        zug_search::SearchItem::new(
            "__zug_calculator",
            self.display.clone(),
            ItemKind::Calculator,
        )
        .subtitle(self.query.clone())
        .keywords(keywords)
        .frecency(1.0)
        .popularity_prior(0.10)
    }

    /// History entry stamped at `now_ms` (epoch, injected for tests).
    pub fn history_entry(&self, now_ms: u64) -> HistoryEntry {
        HistoryEntry {
            query: self.query.clone(),
            display: self.display.clone(),
            copy_text: self.copy_text.clone(),
            timestamp_ms: now_ms,
        }
    }
}

/// Swaps the source and target of a simple conversion (the Raycast
/// `Swap Units` history action): `5 km to miles` -> `5 miles to km`.
pub fn swap_units_query(query: &str) -> Option<String> {
    crate::normalize::swap_units_query(query)
}

/// The inline calculator.
///
/// `evaluate` is pure: it never touches history. Use
/// [`Calculator::evaluate_and_record`] (or push the result's
/// [`CalResult::history_entry`] into [`Calculator::history`]) to record.
///
/// Currency (`100 usd in gbp`) resolves against [`ExchangeRates`] bundled
/// offline by default (CALC-03); time/date queries resolve against a fixed
/// `now` when one is set, otherwise the wall clock (CALC-04). Neither path
/// touches the network; live refresh is explicit via
/// [`Calculator::refresh_rates`].
#[derive(Clone, Debug)]
pub struct Calculator {
    context: fend_core::Context,
    config: CalculatorConfig,
    history: CalcHistory,
    fx: Option<ExchangeRates>,
    fixed_now: Option<chrono::DateTime<chrono::Utc>>,
}

impl Default for Calculator {
    fn default() -> Self {
        Self::new()
    }
}

impl Calculator {
    /// A new calculator with default settings (radians, 16px base,
    /// three-month history).
    pub fn new() -> Self {
        Self::with_config(CalculatorConfig::default())
    }

    /// A new calculator with explicit settings (bundled FX snapshot,
    /// wall-clock `now`).
    pub fn with_config(config: CalculatorConfig) -> Self {
        Self {
            context: fend_core::Context::new(),
            config,
            history: CalcHistory::with_retention(config.history_retention_ms),
            fx: Some(ExchangeRates::bundled()),
            fixed_now: None,
        }
    }

    /// Calculator with an explicit FX table (tests/lab inject bundled or
    /// stub tables; never a live fetch).
    pub fn with_fx_rates(rates: ExchangeRates) -> Self {
        Self {
            fx: Some(rates),
            ..Self::new()
        }
    }

    /// Calculator with no FX provider: currency-shaped queries fail with
    /// [`CalError::ExchangeRatesUnavailable`] (the pre-CALC-03 contract).
    pub fn without_rates() -> Self {
        Self {
            fx: None,
            ..Self::new()
        }
    }

    /// Calculator with a fixed `now` for datetime queries (deterministic
    /// tests/lab; production uses the wall clock).
    pub fn with_fixed_now(now: chrono::DateTime<chrono::Utc>) -> Self {
        Self {
            fixed_now: Some(now),
            ..Self::new()
        }
    }

    /// Current FX table, if any.
    pub fn fx_rates(&self) -> Option<&ExchangeRates> {
        self.fx.as_ref()
    }

    /// Replaces the FX table (e.g. with a refreshed/cached snapshot).
    pub fn set_fx_rates(&mut self, rates: ExchangeRates) {
        self.fx = Some(rates);
    }

    /// Explicit live refresh: fetch frankfurter, save to `cache`, swap the
    /// table. Dry-run/lab (`ZUG_DRY_RUN`/`ZUG_LAB`) and `skip_network = true`
    /// callers never fetch — they get the cached-or-bundled snapshot.
    pub fn refresh_rates(
        &mut self,
        cache: &crate::currency::RateCache,
        skip_network: bool,
    ) -> Result<ExchangeRates, crate::currency::CurrencyError> {
        let fetcher = crate::currency::FrankfurterFetcher::new();
        let rates = crate::currency::refresh_rates(cache, move || fetcher.fetch(), skip_network)?;
        self.fx = Some(rates.clone());
        Ok(rates)
    }

    /// Engine settings.
    pub fn config(&self) -> CalculatorConfig {
        self.config
    }

    /// Mutable access to the `fend-core` context, e.g. to install an
    /// exchange-rate handler for currency queries.
    pub fn context_mut(&mut self) -> &mut fend_core::Context {
        &mut self.context
    }

    /// The rolling history (newest first).
    pub fn history(&self) -> &CalcHistory {
        &self.history
    }

    /// Evaluates `query` without recording history.
    pub fn evaluate(&mut self, query: &str) -> Result<CalResult, CalError> {
        let query = query.trim();
        if query.is_empty() {
            return Err(CalError::Empty);
        }
        let config = NormalizeConfig {
            angle_mode: self.config.angle_mode,
            rem_base_px: self.config.rem_base_px,
        };
        let now = self.fixed_now.unwrap_or_else(chrono::Utc::now);
        let prepared = prepare_with(query, config, self.fx.as_ref(), now);
        let (normalized, display, copy_text) = match prepared {
            PreparedQuery::Direct { result, normalized } => {
                (normalized, result.display, result.copy_text)
            }
            PreparedQuery::Fend {
                input,
                post,
                unit_override,
            } => {
                let result =
                    fend_core::evaluate(&input, &mut self.context).map_err(map_fend_error)?;
                if result.output_is_empty() || result.get_main_result().trim().is_empty() {
                    return Err(CalError::NoResult);
                }
                let raw = result.get_main_result().trim().to_owned();
                let mut display = strip_approx(&raw);
                if post == PostKind::MixedFraction {
                    display = format_mixed_fraction(&raw).unwrap_or(display);
                }
                if let Some(unit) = unit_override.as_deref() {
                    display = replace_trailing_unit(&display, unit);
                }
                if is_base_query(&input) {
                    display = uppercase_base_digits(&display);
                }
                let normalized = input.clone();
                let copy = display.clone();
                (normalized, display, copy)
            }
        };
        let value = parse_leading_number(&display).or_else(|| numeric_value_of(&normalized));
        let (is_conversion, source_unit, target_unit) = conversion_words(query);
        Ok(CalResult {
            query: query.to_owned(),
            normalized,
            display,
            copy_text,
            value,
            is_conversion,
            source_unit,
            target_unit,
        })
    }

    /// Evaluates `query` and records it in history stamped with `now_ms`
    /// (epoch milliseconds; pass [`system_now_ms`] in production,
    /// [`crate::fake_clock_now_ms`] in the lab). Resets resolve to
    /// [`CalError`] like [`Calculator::evaluate`].
    pub fn evaluate_and_record(&mut self, query: &str, now_ms: u64) -> Result<CalResult, CalError> {
        let result = self.evaluate(query)?;
        let entry = result.history_entry(now_ms);
        self.history.push(entry, now_ms);
        Ok(result)
    }

    /// Live-typing preview: like [`Calculator::evaluate`] but borrows the
    /// calculator and returns `None` for anything that is not a complete
    /// calculation. Never touches history (the clone is discarded).
    pub fn preview(&self, query: &str) -> Option<CalResult> {
        let mut clone = Calculator {
            context: self.context.clone(),
            config: self.config,
            history: CalcHistory::new(),
            fx: self.fx.clone(),
            fixed_now: self.fixed_now,
        };
        clone.evaluate(query).ok()
    }

    /// Evaluates `query` as if `now` were the wall clock (deterministic
    /// datetime queries in tests/lab; FX is unaffected).
    pub fn evaluate_at(
        &mut self,
        query: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<CalResult, CalError> {
        let prior = self.fixed_now;
        self.fixed_now = Some(now);
        let result = self.evaluate(query);
        self.fixed_now = prior;
        result
    }
}

/// Drops `fend-core`'s `approx. ` prefix from display and clipboard text.
pub fn strip_approx(text: &str) -> String {
    text.trim()
        .strip_prefix("approx. ")
        .unwrap_or(text.trim())
        .to_owned()
}

/// Replaces the last whitespace-delimited word (the unit) of `display`.
fn replace_trailing_unit(display: &str, unit: &str) -> String {
    match display.rfind(' ') {
        Some(index) => format!("{}{}", &display[..index + 1], unit),
        None => unit.to_owned(),
    }
}

/// Whether a fend input asks for a base other than ten (`to base 16`,
/// `to hex`).
fn is_base_query(input: &str) -> bool {
    let lower = input.to_ascii_lowercase();
    if lower.contains("to hex") || lower.contains("in hex") {
        return true;
    }
    if let Some(position) = lower.find("to base ") {
        let tail = &lower[position + "to base ".len()..];
        let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
        return digits
            .parse::<u32>()
            .is_ok_and(|base| (2..=36).contains(&base) && base > 10);
    }
    false
}

/// Uppercase digits `a`..`z` in base-converted output (`ff` -> `FF`),
/// matching Raycast's `30 to base 16` -> `1E`.
pub fn uppercase_base_digits(display: &str) -> String {
    let mut out = String::with_capacity(display.len());
    for ch in display.chars() {
        out.push(ch.to_ascii_uppercase());
    }
    out
}

/// Parses the leading decimal number of a display string (`800 seconds`
/// -> `800`). Returns `None` for base-converted or non-numeric displays.
/// Improper fractions display as `a/b` (e.g. `7/4` -> `1.75`).
pub fn parse_leading_number(display: &str) -> Option<f64> {
    if let Some(fraction) = parse_fraction_token(display) {
        return Some(fraction);
    }
    let text = strip_approx(display);
    let mut end = 0;
    for (index, ch) in text.char_indices() {
        let ok = ch.is_ascii_digit()
            || ch == '.'
            || ch == '-'
            || ch == '+'
            || ch == ','
            || ch == 'e'
            || ch == 'E';
        if ok {
            end = index + ch.len_utf8();
        } else {
            break;
        }
    }
    if end == 0 {
        return None;
    }
    text[..end].replace(',', "").parse::<f64>().ok()
}

/// Numeric value of the normalized fend input itself (covers displays like
/// `1 ¾` whose leading parse would stop at the whole part).
fn numeric_value_of(normalized: &str) -> Option<f64> {
    parse_leading_number(normalized)
}

/// Parses a leading `a/b` fraction token (`7/4` -> `1.75`).
pub fn parse_fraction_token(display: &str) -> Option<f64> {
    let first = display.split_whitespace().next()?;
    let (numerator, denominator) = first.split_once('/')?;
    let numerator: f64 = numerator.replace(',', "").parse().ok()?;
    let denominator: f64 = denominator
        .trim_end_matches(|ch: char| !ch.is_ascii_digit() && ch != '.')
        .parse()
        .ok()?;
    if denominator == 0.0 {
        return None;
    }
    Some(numerator / denominator)
}

/// Best-effort conversion metadata from the original query: `5 km to
/// miles` -> (`true`, `Some(km)`, `Some(miles)`).
fn conversion_words(query: &str) -> (bool, Option<String>, Option<String>) {
    let tokens: Vec<&str> = query.split_whitespace().collect();
    let operator = tokens
        .iter()
        .position(|token| token.eq_ignore_ascii_case("to") || token.eq_ignore_ascii_case("in"));
    if let Some(index) = operator {
        if index == 0 || index + 1 >= tokens.len() {
            return (false, None, None);
        }
        let source = tokens[index - 1].to_owned();
        let target = tokens[index + 1].to_owned();
        (true, Some(source), Some(target))
    } else if tokens.iter().any(|token| token.eq_ignore_ascii_case("at")) {
        // `10 GB at 100 Mbps` is a conversion to time.
        (true, None, None)
    } else {
        (false, None, None)
    }
}

/// Maps `fend-core`'s error strings to typed errors.
fn map_fend_error(message: String) -> CalError {
    let lower = message.to_ascii_lowercase();
    if lower.contains("exchange rates") {
        CalError::ExchangeRatesUnavailable
    } else if lower.contains("base cannot be larger than 36") {
        let base = extract_base(&lower).unwrap_or(37);
        CalError::BaseTooLarge(base)
    } else if lower.contains("unknown identifier") {
        CalError::UnknownUnit(message)
    } else if lower.contains("expected a") || lower.contains("unexpected") {
        CalError::Parse(message)
    } else {
        CalError::Eval(message)
    }
}

fn extract_base(lower: &str) -> Option<u32> {
    // `base cannot be larger than 36` (the message names the limit, not the
    // request), so there is no reliable number to extract.
    let _ = lower;
    None
}

/// Current wall-clock epoch milliseconds (history stamping in production).
pub fn now_ms() -> u64 {
    system_now_ms()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::normalize::{fix_inch_in, fold_unicode};

    fn calc() -> Calculator {
        Calculator::new()
    }

    fn value_of(query: &str) -> Option<f64> {
        calc()
            .evaluate(query)
            .expect("evaluation should succeed")
            .value
    }

    fn display_of(query: &str) -> String {
        calc()
            .evaluate(query)
            .expect("evaluation should succeed")
            .display
    }

    #[test]
    fn raycast_arithmetic_and_functions() {
        assert_eq!(value_of("2+2"), Some(4.0));
        assert_eq!(value_of("2^10"), Some(1024.0));
        assert!((value_of("1/3").unwrap() - 1.0 / 3.0).abs() < 1e-9);
        assert!((value_of("sqrt 2").unwrap() - 2_f64.sqrt()).abs() < 1e-9);
        assert_eq!(value_of("sqrt 16"), Some(4.0));
        assert_eq!(display_of("3!"), "6");
        assert_eq!(value_of("log10 100"), Some(2.0));
        // Arbitrary precision: no f64 rounding in `fend-core`'s integers.
        assert_eq!(value_of("2^64"), Some(18_446_744_073_709_551_616.0_f64));
    }

    #[test]
    fn raycast_percentages() {
        assert_eq!(value_of("52% of 900"), Some(468.0));
        assert_eq!(value_of("20% of 150"), Some(30.0));
        assert_eq!(value_of("5% of 100"), Some(5.0));
        assert_eq!(value_of("1/8 is what %"), Some(12.5));
        assert_eq!(display_of("1/8 is what %"), "12.5%");
    }

    #[test]
    fn raycast_fractions() {
        assert_eq!(display_of("1.75 as fraction"), "1 ¾");
        assert_eq!(display_of("1.75 as improper"), "7/4");
        assert_eq!(display_of("7/4 as mixed"), "1 ¾");
        assert_eq!(value_of("1.75 as improper"), Some(1.75));
        assert_eq!(value_of("3/4"), Some(0.75));
    }

    #[test]
    fn raycast_base_conversion_up_to_36() {
        assert_eq!(display_of("0xff in bin"), "11111111");
        assert_eq!(display_of("255 to hex"), "FF");
        assert_eq!(value_of("150 to base 16"), Some(96.0));
        assert_eq!(display_of("150 to base 16"), "96");
        assert_eq!(display_of("30 to base 16"), "1E");
        assert_eq!(display_of("10 to base 2"), "1010");
        assert_eq!(display_of("255 to base 7"), "513");
        assert_eq!(display_of("10 to base 36"), "A");
        assert_eq!(display_of("0x10ffff to decimal"), "1114111");
        assert_eq!(display_of("65536 to octal"), "200000");
        let err = calc()
            .evaluate("10 to base 37")
            .expect_err("base > 36 must fail");
        assert!(matches!(err, CalError::BaseTooLarge(_)));
    }

    #[test]
    fn raycast_rounding() {
        assert_eq!(value_of("round(123.456, -1)"), Some(120.0));
        assert_eq!(value_of("2.71859 to nearest hundredth"), Some(2.72));
        assert_eq!(value_of("3.5 to nearest integer"), Some(4.0));
        assert_eq!(value_of("123.4 to nearest hundred"), Some(100.0));
        assert_eq!(value_of("floor 3.9"), Some(3.0));
        assert_eq!(value_of("ceil 3.3"), Some(4.0));
        assert_eq!(value_of("round 2.5"), Some(3.0));
    }

    #[test]
    fn trig_stays_in_radians_by_default() {
        assert_eq!(value_of("sin(pi/2)"), Some(1.0));
        assert_eq!(value_of("sin(30 deg)"), Some(0.5));
        assert_eq!(value_of("cos 0"), Some(1.0));
        assert!((value_of("tan(45 deg)").unwrap() - 1.0).abs() < 1e-9);
        // Bare `sin 30` is radians (Raycast Math Functions default).
        assert!((value_of("sin 30").unwrap() - 30_f64.sin()).abs() < 1e-6);
    }

    #[test]
    fn degree_mode_rewrites_bare_trig() {
        let mut calc = Calculator::with_config(CalculatorConfig {
            angle_mode: AngleMode::Degrees,
            ..CalculatorConfig::default()
        });
        assert_eq!(calc.evaluate("sin(30)").unwrap().value, Some(0.5));
        assert_eq!(calc.evaluate("cos(0)").unwrap().value, Some(1.0));
    }

    #[test]
    fn compound_interest_via_engine() {
        let result = calc()
            .evaluate("$1000 at 5% for 10 years compounded annually")
            .unwrap();
        assert_eq!(result.display, "$1,628.89");
        assert_eq!(result.copy_text, "$1,628.89");
    }

    #[test]
    fn search_item_and_card_carry_query_and_answer() {
        let result = calc().evaluate("52% of 900").unwrap();
        let item = result.to_search_item();
        assert_eq!(item.kind, zug_search::ItemKind::Calculator);
        assert_eq!(item.title, "468");
        assert_eq!(item.subtitle, "52% of 900");
        let card = result.to_card();
        assert_eq!(card.query, "52% of 900");
        assert_eq!(card.result, "468");
        assert_eq!(card.enter_hint, "Enter to copy");
        assert_eq!(card.ctrl_enter_hint, "Ctrl+Enter to paste");
        assert_eq!(result.copy_intent().kind, crate::IntentKind::Copy);
        assert_eq!(result.paste_intent().kind, crate::IntentKind::Paste);
    }

    #[test]
    fn history_records_evaluations() {
        let mut calc = Calculator::new();
        calc.evaluate_and_record("2+2", 1000).unwrap();
        calc.evaluate_and_record("52% of 900", 2000).unwrap();
        assert_eq!(calc.history().len(), 2);
        assert_eq!(calc.history().entries()[0].display, "468");
        // Bare evaluate does not record.
        calc.evaluate("3+3").unwrap();
        assert_eq!(calc.history().len(), 2);
    }

    #[test]
    fn preview_never_records_or_mutates() {
        let calc = Calculator::new();
        assert_eq!(
            calc.preview("2+2").map(|result| result.display),
            Some("4".to_owned())
        );
        assert_eq!(
            calc.preview("not a number").map(|result| result.display),
            None
        );
        assert!(calc.history().is_empty());
    }

    #[test]
    fn currency_without_provider_is_a_typed_error() {
        let err = Calculator::without_rates()
            .evaluate("100 usd in eur")
            .expect_err("currency needs a provider");
        assert_eq!(err, CalError::ExchangeRatesUnavailable);
        let err = Calculator::without_rates()
            .evaluate("100 USD to EUR")
            .expect_err("currency needs a provider");
        assert_eq!(err, CalError::ExchangeRatesUnavailable);
    }

    #[test]
    fn currency_default_uses_bundled_offline_rates() {
        let mut calc = calc();
        assert_eq!(
            calc.evaluate("100 usd in gbp").unwrap().display,
            "\u{a3}79.81"
        );
        assert_eq!(
            calc.evaluate("100 usd in eur").unwrap().display,
            "\u{20ac}96.26"
        );
        assert_eq!(
            calc.evaluate("10K usd in eur").unwrap().display,
            "\u{20ac}9,625.57"
        );
        assert_eq!(
            calc.evaluate("10K won in eur").unwrap().display,
            "\u{20ac}6.54"
        );
        assert_eq!(
            calc.evaluate("100 zl in eur").unwrap().display,
            "\u{20ac}23.28"
        );
        assert!(calc.fx_rates().is_some());
        // Stub table (injected, network-free) drives the same path.
        let mut stub = Calculator::with_fx_rates(ExchangeRates::empty());
        assert!(stub.fx_rates().is_some());
        assert!(stub.evaluate("100 usd in gbp").is_err());
    }

    #[test]
    fn datetime_queries_use_fixed_now() {
        let mut calc = Calculator::with_fixed_now(
            chrono::DateTime::parse_from_rfc3339("2025-06-15T12:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
        );
        assert_eq!(
            calc.evaluate("5pm ldn in sf").unwrap().display,
            "09:00 America/Los_Angeles"
        );
        assert_eq!(
            calc.evaluate("time in tokyo").unwrap().display,
            "21:00 Asia/Tokyo"
        );
        assert_eq!(
            calc.evaluate("days until 2025-06-20").unwrap().display,
            "5 days"
        );
        assert_eq!(
            calc.evaluate("workdays until 2025-06-20").unwrap().display,
            "5 workdays"
        );
        assert_eq!(
            calc.evaluate("3 days from now").unwrap().display,
            "2025-06-18 12:00 UTC"
        );
    }

    #[test]
    fn empty_and_nonsense_queries_fail_typed() {
        assert_eq!(calc().evaluate("").unwrap_err(), CalError::Empty);
        assert_eq!(calc().evaluate("   ").unwrap_err(), CalError::Empty);
        assert_eq!(calc().evaluate("x = 2").unwrap().display, "2");
    }

    #[test]
    fn display_helpers() {
        assert_eq!(strip_approx("approx. 0.5"), "0.5");
        assert_eq!(strip_approx("800 seconds"), "800 seconds");
        assert_eq!(parse_leading_number("800 seconds"), Some(800.0));
        assert_eq!(parse_leading_number("approx. 3.1068 miles"), Some(3.1068));
        assert_eq!(parse_leading_number("FF"), None);
        assert_eq!(uppercase_base_digits("ff"), "FF");
        assert_eq!(uppercase_base_digits("1e"), "1E");
        assert_eq!(fold_unicode("6′2″ to m"), "6'2\" to m");
        assert_eq!(fix_inch_in("10 in to cm"), "10 inch to cm");
    }

    #[test]
    fn conversion_metadata_and_swap() {
        let result = calc().evaluate("5 km to miles").unwrap();
        assert!(result.is_conversion);
        assert_eq!(result.source_unit.as_deref(), Some("km"));
        assert_eq!(result.target_unit.as_deref(), Some("miles"));
        assert_eq!(
            swap_units_query("5 km to miles").as_deref(),
            Some("5 miles to km")
        );
    }
}
