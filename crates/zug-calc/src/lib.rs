//! `zug-calc` — inline arbitrary-precision calculator (CALC-01) and unit
//! conversions (CALC-02) for the root search.
//!
//! The engine wraps `fend-core` (arbitrary-precision math plus its unit
//! database) behind a Raycast-ergonomic layer:
//!
//! * pre-normalization for what `fend-core` cannot express ([`normalize`]):
//!   compound interest, `dBm`, musical notes, CSS `rem` <-> `px`,
//!   `px at <ppi>` lengths, two-argument `round`, `to nearest ...`,
//!   `... is what %`, fraction words, `... at <rate>` transfer time,
//!   inch `in`, degree words and degree-mode trig;
//! * a live result card model ([`CalResult`], [`CalcCard`]) with the
//!   `Enter` copies / `Ctrl+Enter` pastes intents ([`CalcIntent`]);
//! * three-month rolling history ([`CalcHistory`], [`HistoryEntry`])
//!   with injectable epoch time;
//! * a [`SearchItem`] conversion so `zug-search`/`zug-app` can rank and
//!   render the calculator row.
//!
//! Trig stays radians by default, matching Raycast's Math Functions
//! default (switchable via [`CalculatorConfig`]).

pub mod card;
pub mod conversions;
pub mod engine;
pub mod history;
pub mod normalize;

pub use card::{CalcCard, CalcIntent, IntentKind};
pub use conversions::{
    compound_interest, dbm_to_mw, dbm_to_w, format_mixed_fraction, hz_to_nearest_note, midi_to_hz,
    note_to_hz, note_to_midi, periods_per_year, px_to_rem, rem_to_px, round_to_places,
    DirectResult, LinearPower,
};
pub use engine::{
    now_ms, parse_leading_number, strip_approx, swap_units_query, uppercase_base_digits, AngleMode,
    CalError, CalResult, Calculator, CalculatorConfig,
};
pub use history::{
    fake_clock_now_ms, system_now_ms, CalcHistory, HistoryEntry, MAX_HISTORY_ENTRIES,
    THREE_MONTHS_MS,
};
pub use normalize::{fix_inch_in, fold_unicode, prepare, NormalizeConfig, PostKind, PreparedQuery};

/// Row tag shown on the right of a calculator row (`zug-search` ranks the
/// same string for `ItemKind::Calculator`).
pub const CALC_ROW_TAG: &str = "Calculator";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_and_data_convert_via_fend() {
        let mut calc = Calculator::new();
        let miles = calc.evaluate("5 km to miles").unwrap();
        assert!((miles.value.unwrap() - 3.1068559612).abs() < 1e-6);
        assert!(miles.display.ends_with("miles"));
        assert!(miles.is_conversion);

        let mb = calc.evaluate("10 GiB to MB").unwrap();
        assert!((mb.value.unwrap() - 10737.41824).abs() < 1e-6);
        assert!(mb.display.ends_with("MB"));

        // Binary vs decimal prefixes stay distinct.
        assert_eq!(calc.evaluate("10 GiB to MiB").unwrap().display, "10240 MiB");
        assert_eq!(calc.evaluate("1 GB to MB").unwrap().display, "1000 MB");
        let gib = calc.evaluate("1 GB to GiB").unwrap();
        assert!((gib.value.unwrap() - 0.9313225746).abs() < 1e-6);
    }

    #[test]
    fn heights_and_combined_units() {
        let mut calc = Calculator::new();
        let metres = calc.evaluate("10ft in m").unwrap();
        assert!((metres.value.unwrap() - 3.048).abs() < 1e-9);
        let newton = calc.evaluate("5 N in kg*m/s^2").unwrap();
        assert_eq!(newton.display, "5 kg m / s^2");
        let height = calc
            .evaluate("6\u{2032}2\u{2033} to m")
            .expect("prime height should fold to ft/in primes");
        assert!((height.value.unwrap() - 1.8796).abs() < 1e-9);
        let inch = calc.evaluate("100 cm to in").unwrap();
        assert!((inch.value.unwrap() - 39.3700787402).abs() < 1e-6);
    }

    #[test]
    fn css_rem_and_ppi_lengths() {
        let mut calc = Calculator::new();
        assert_eq!(calc.evaluate("2 rem to px").unwrap().display, "32 px");
        assert_eq!(calc.evaluate("1.5 rem to px").unwrap().display, "24 px");
        assert_eq!(calc.evaluate("32 px to rem").unwrap().display, "2 rem");
        assert_eq!(
            calc.evaluate("2 inches in px at 72 ppi").unwrap().display,
            "144 px"
        );
    }

    #[test]
    fn dbm_and_music_notes() {
        let mut calc = Calculator::new();
        assert_eq!(calc.evaluate("30 dBm in watts").unwrap().display, "1 W");
        assert_eq!(calc.evaluate("10 dBm to mW").unwrap().display, "10 mW");
        assert_eq!(calc.evaluate("c4 to hz").unwrap().display, "261.63 Hz");
        assert_eq!(calc.evaluate("A4 to Hz").unwrap().display, "440 Hz");
        assert_eq!(calc.evaluate("440 Hz to A4").unwrap().display, "A4");
    }

    #[test]
    fn transfer_time_divides_bytes_by_rate() {
        let mut calc = Calculator::new();
        let result = calc.evaluate("10 GB at 100 Mbps").unwrap();
        assert_eq!(result.display, "800 seconds");
        assert_eq!(result.value, Some(800.0));
        assert!(result.is_conversion);
    }

    #[test]
    fn calculator_row_tag_is_calculator() {
        assert_eq!(CALC_ROW_TAG, "Calculator");
    }
}
