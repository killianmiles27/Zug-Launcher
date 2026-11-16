//! Pure helpers for the custom conversion paths that `fend-core` does not
//! cover natively (CALC-02): CSS `rem` to `px`, `dBm` to linear power,
//! musical notes to/from hertz, compound interest, decimal rounding and
//! mixed-fraction formatting. Everything here is deterministic and free of
//! any unit-database dependency, so unit tests can assert exact values.

/// Intermediate value used by the custom paths: a display string plus the
/// text `Enter` copies (`Ctrl+Enter` pastes the same text).
#[derive(Clone, Debug, PartialEq)]
pub struct DirectResult {
    /// What the result card shows.
    pub display: String,
    /// What goes on the clipboard.
    pub copy_text: String,
}

/// CSS `rem` to `px`: `rem = px / base`, with the default `16px` base from
/// the CALC-02 spec (configurable via [`crate::CalculatorConfig`]).
pub fn rem_to_px(rem: f64, base_px: f64) -> f64 {
    rem * base_px
}

/// CSS `px` to `rem`.
pub fn px_to_rem(px: f64, base_px: f64) -> f64 {
    if base_px == 0.0 {
        return 0.0;
    }
    px / base_px
}

/// `dBm` to milliwatts (`P_mW = 10^(dBm/10)`).
pub fn dbm_to_mw(dbm: f64) -> f64 {
    10_f64.powf(dbm / 10.0)
}

/// `dBm` to watts.
pub fn dbm_to_w(dbm: f64) -> f64 {
    dbm_to_mw(dbm) / 1000.0
}

/// Milliwatts to `dBm`.
pub fn mw_to_dbm(mw: f64) -> f64 {
    if mw <= 0.0 {
        return f64::NEG_INFINITY;
    }
    10.0 * mw.log10()
}

/// Watts to `dBm`.
pub fn w_to_dbm(w: f64) -> f64 {
    mw_to_dbm(w * 1000.0)
}

/// A linear power expressed in `dBm`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LinearPower {
    /// Watts (`W`).
    Watts(f64),
    /// Milliwatts (`mW`).
    Milliwatts(f64),
    /// Kilowatts (`kW`).
    Kilowatts(f64),
}

impl LinearPower {
    /// Normalizes the unit spellings this crate accepts to a variant.
    /// Returns `None` for anything that is not a linear power unit.
    pub fn from_unit(unit: &str) -> Option<Self> {
        match unit.trim().to_ascii_lowercase().as_str() {
            "w" | "watt" | "watts" => Some(Self::Watts(0.0)),
            "mw" | "milliwatt" | "milliwatts" => Some(Self::Milliwatts(0.0)),
            "kw" | "kilowatt" | "kilowatts" => Some(Self::Kilowatts(0.0)),
            _ => None,
        }
    }

    /// Whether `unit` names this linear-power variant (any accepted spelling).
    pub fn matches(self, unit: &str) -> bool {
        Self::from_unit(unit)
            .is_some_and(|other| std::mem::discriminant(&self) == std::mem::discriminant(&other))
    }

    /// Short suffix for display (`W`, `mW`, `kW`).
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Watts(_) => "W",
            Self::Milliwatts(_) => "mW",
            Self::Kilowatts(_) => "kW",
        }
    }

    /// Converts to milliwatts.
    pub fn to_mw(self) -> f64 {
        match self {
            Self::Watts(w) => w * 1000.0,
            Self::Milliwatts(mw) => mw,
            Self::Kilowatts(kw) => kw * 1_000_000.0,
        }
    }

    /// Builds a value of the same unit from a number of milliwatts.
    pub fn from_mw(self, mw: f64) -> Self {
        match self {
            Self::Watts(_) => Self::Watts(mw / 1000.0),
            Self::Milliwatts(_) => Self::Milliwatts(mw),
            Self::Kilowatts(_) => Self::Kilowatts(mw / 1_000_000.0),
        }
    }
}

/// Converts a `dBm` value to the requested linear power.
pub fn dbm_to_power(dbm: f64, target: LinearPower) -> f64 {
    target.from_mw(dbm_to_mw(dbm)).to_mw_value()
}

impl LinearPower {
    fn to_mw_value(self) -> f64 {
        match self {
            Self::Watts(w) => w,
            Self::Milliwatts(mw) => mw,
            Self::Kilowatts(kw) => kw,
        }
    }
}

/// Converts a linear power to `dBm`.
pub fn power_to_dbm(power: LinearPower) -> f64 {
    mw_to_dbm(power.to_mw())
}

/// Musical note names: A-G, optional `#`/`b` accidental, optional octave
/// (default 4). Accidentals are `midi = (octave + 1) * 12 + letter + delta`
/// with A4 = 69 (`440 Hz`), so C4 = 60 and C5 = 72.
pub fn note_to_midi(note: &str) -> Option<i32> {
    let trimmed = note.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut chars = trimmed.chars();
    let letter = chars.next()?;
    let base = match letter.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest: String = chars.collect();
    let rest = rest.trim();
    let (delta, octave_str) = if let Some(stripped) = rest.strip_prefix('#') {
        (1, stripped.trim())
    } else if let Some(stripped) = rest.strip_prefix('b') {
        (-1, stripped.trim())
    } else if let Some(stripped) = rest.strip_prefix('\u{266f}') {
        (1, stripped.trim())
    } else if let Some(stripped) = rest.strip_prefix('\u{266d}') {
        (-1, stripped.trim())
    } else {
        (0, rest)
    };
    let octave: i32 = if octave_str.is_empty() {
        4
    } else {
        octave_str.parse().ok()?
    };
    Some((octave + 1) * 12 + base + delta)
}

/// MIDI number to frequency in hertz (A4 = 440).
pub fn midi_to_hz(midi: i32) -> f64 {
    440.0 * 2_f64.powf((midi - 69) as f64 / 12.0)
}

/// Note to frequency in hertz (`c4` -> about `261.63 Hz`).
pub fn note_to_hz(note: &str) -> Option<f64> {
    note_to_midi(note).map(midi_to_hz)
}

/// MIDI number to its sharp name (`60` -> `C4`, `69` -> `A4`).
pub fn midi_to_note_name(midi: i32) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let name = NAMES[midi.rem_euclid(12) as usize];
    let octave = midi.div_euclid(12) - 1;
    format!("{name}{octave}")
}

/// Nearest note for a frequency in hertz, plus the signed deviation in
/// cents (`0` means exactly on pitch). Returns `None` for non-positive or
/// non-finite input.
pub fn hz_to_nearest_note(hz: f64) -> Option<(i32, String, f64)> {
    if !hz.is_finite() || hz <= 0.0 {
        return None;
    }
    let midi = (69.0 + 12.0 * (hz / 440.0).log2()).round() as i32;
    let exact = midi_to_hz(midi);
    let cents = 1200.0 * (hz / exact).log2();
    Some((midi, midi_to_note_name(midi), cents))
}

/// Compound interest with discrete compounding:
/// `FV = P * (1 + r / n)^(n * t)`, `r` in percent, `n` periods per year.
pub fn compound_interest(
    principal: f64,
    rate_percent: f64,
    years: f64,
    periods_per_year: f64,
) -> f64 {
    let n = periods_per_year.max(1.0);
    let per_period = rate_percent / 100.0 / n;
    principal * (1.0 + per_period).powf(n * years)
}

/// Number of compounding periods per year for the Raycast keywords.
pub fn periods_per_year(compounding: &str) -> Option<f64> {
    match compounding.trim().to_ascii_lowercase().as_str() {
        "annually" | "annual" | "yearly" | "per year" | "" => Some(1.0),
        "semiannually" | "semi-annually" | "semi annual" | "half yearly" => Some(2.0),
        "quarterly" | "quarter" => Some(4.0),
        "monthly" | "per month" => Some(12.0),
        "weekly" | "per week" => Some(52.0),
        "daily" | "per day" => Some(365.0),
        _ => None,
    }
}

/// Rounds to `places` decimal places (negative `places` rounds to tens,
/// hundreds, …), halves away from zero like `fend-core`'s `round`.
pub fn round_to_places(value: f64, places: i32) -> f64 {
    let factor = 10_f64.powi(places);
    (value * factor).round() / factor
}

/// Formats a number with up to `max_decimals` decimal places, trimming
/// trailing zeros (`440.00` -> `440`, `261.6255` -> `261.63` at 2 places).
pub fn format_number(value: f64, max_decimals: usize) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    if value.fract() == 0.0 && value.is_finite() && value.abs() < 1e15 {
        return format!("{}", value as i64);
    }
    let fixed = format!("{:.*}", max_decimals, value);
    let trimmed = fixed.trim_end_matches('0').trim_end_matches('.').to_owned();
    if trimmed.is_empty() {
        "0".to_owned()
    } else {
        trimmed
    }
}

/// Formats money with a symbol, thousands separators and two decimals
/// (`$1,628.89`). `symbol` is the currency symbol (`$`, `€`, `£`) or empty
/// for a plain number.
pub fn format_money(value: f64, symbol: &str) -> String {
    let negative = value < 0.0;
    let absolute = value.abs();
    let cents = (absolute * 100.0).round() / 100.0;
    let integer = cents.trunc() as i64;
    let fraction = ((cents - integer as f64) * 100.0).round() as i64;
    let grouped = group_thousands(integer);
    format!(
        "{}{}{}.{:02}",
        if negative { "-" } else { "" },
        symbol,
        grouped,
        fraction,
    )
}

fn group_thousands(n: i64) -> String {
    let text = n.to_string();
    let digits: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.iter().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(*digit);
    }
    out
}

/// Converts `fend-core`'s improper-fraction output (`7/4`, `-7/4`, `2`)
/// to Raycast's mixed form (`1 ¾`, `-1 ¾`, `2`). Unknown input returns
/// `None`.
pub fn format_mixed_fraction(improper: &str) -> Option<String> {
    let text = improper.trim().trim_start_matches("approx. ").trim();
    if let Some((numerator_str, denominator_str)) = text.split_once('/') {
        let numerator: i64 = numerator_str.trim().parse().ok()?;
        let denominator: i64 = denominator_str.trim().parse().ok()?;
        if denominator <= 0 {
            return None;
        }
        let sign = if numerator < 0 { "-" } else { "" };
        let magnitude = numerator.abs();
        let whole = magnitude / denominator;
        let remainder = magnitude % denominator;
        if remainder == 0 {
            return Some(format!("{sign}{whole}"));
        }
        let glyph = vulgar_glyph(remainder, denominator)
            .unwrap_or_else(|| format!("{remainder}/{denominator}"));
        if whole == 0 {
            Some(format!("{sign}{glyph}"))
        } else {
            Some(format!("{sign}{whole} {glyph}"))
        }
    } else {
        text.parse::<i64>().ok().map(|n| n.to_string())
    }
}

fn vulgar_glyph(numerator: i64, denominator: i64) -> Option<String> {
    let glyph = match (numerator, denominator) {
        (1, 2) => "½",
        (1, 3) => "⅓",
        (2, 3) => "⅔",
        (1, 4) => "¼",
        (3, 4) => "¾",
        (1, 5) => "⅕",
        (2, 5) => "⅖",
        (3, 5) => "⅗",
        (4, 5) => "⅘",
        (1, 6) => "⅙",
        (5, 6) => "⅚",
        (1, 8) => "⅛",
        (3, 8) => "⅜",
        (5, 8) => "⅝",
        (7, 8) => "⅞",
        _ => return None,
    };
    Some(glyph.to_owned())
}

/// Parses a number that may contain thousands commas and a leading `+`/`-`.
pub fn parse_number(text: &str) -> Option<f64> {
    let cleaned = text.trim().replace(',', "");
    cleaned.parse::<f64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_rem_uses_default_16px_base() {
        assert_eq!(rem_to_px(2.0, 16.0), 32.0);
        assert_eq!(rem_to_px(1.5, 16.0), 24.0);
        assert_eq!(rem_to_px(2.0, 14.0), 28.0);
        assert_eq!(px_to_rem(32.0, 16.0), 2.0);
    }

    #[test]
    fn dbm_round_trip() {
        assert!((dbm_to_w(30.0) - 1.0).abs() < 1e-12);
        assert!((dbm_to_mw(10.0) - 10.0).abs() < 1e-12);
        assert!((dbm_to_mw(0.0) - 1.0).abs() < 1e-12);
        assert!((dbm_to_mw(-10.0) - 0.1).abs() < 1e-12);
        assert!((w_to_dbm(1.0) - 30.0).abs() < 1e-9);
        assert!((mw_to_dbm(10.0) - 10.0).abs() < 1e-9);
        assert!((dbm_to_power(30.0, LinearPower::Milliwatts(0.0)) - 1000.0).abs() < 1e-9);
        assert!((power_to_dbm(LinearPower::Watts(1.0)) - 30.0).abs() < 1e-9);
        assert!(LinearPower::from_unit("W").is_some());
        assert!(LinearPower::from_unit("mW").is_some());
        assert!(LinearPower::from_unit("watts").is_some());
        assert!(LinearPower::from_unit("meter").is_none());
    }

    #[test]
    fn music_notes_anchor_on_a4_440() {
        assert_eq!(note_to_midi("A4"), Some(69));
        assert_eq!(note_to_midi("a4"), Some(69));
        assert_eq!(note_to_midi("C4"), Some(60));
        assert_eq!(note_to_midi("C5"), Some(72));
        assert_eq!(note_to_midi("C#4"), Some(61));
        assert_eq!(note_to_midi("Db4"), Some(61));
        assert_eq!(note_to_midi("Bb3"), Some(58));
        assert_eq!(note_to_hz("A4"), Some(440.0));
        assert!((note_to_hz("C4").unwrap() - 261.6255653).abs() < 1e-4);
        assert!((note_to_hz("C5").unwrap() - 523.2511306).abs() < 1e-4);
        assert_eq!(midi_to_note_name(60), "C4");
        assert_eq!(midi_to_note_name(69), "A4");
        assert_eq!(
            hz_to_nearest_note(440.0).map(|(_, n, _)| n),
            Some("A4".to_owned())
        );
        assert_eq!(
            hz_to_nearest_note(261.63).map(|(_, n, _)| n),
            Some("C4".to_owned())
        );
        assert!(hz_to_nearest_note(0.0).is_none());
        assert!(hz_to_nearest_note(-4.0).is_none());
    }

    #[test]
    fn compound_interest_matches_raycast_example() {
        let future = compound_interest(1000.0, 5.0, 10.0, 1.0);
        assert!((future - 1628.8946268).abs() < 1e-4, "got {future}");
        assert_eq!(format_money(future, "$"), "$1,628.89");
        assert_eq!(periods_per_year("annually"), Some(1.0));
        assert_eq!(periods_per_year("Monthly"), Some(12.0));
        assert_eq!(periods_per_year("quarterly"), Some(4.0));
        assert_eq!(periods_per_year("daily"), Some(365.0));
        assert_eq!(periods_per_year("fortnightly"), None);
    }

    #[test]
    fn rounding_halves_away_from_zero() {
        assert_eq!(round_to_places(123.456, -1), 120.0);
        assert_eq!(round_to_places(2.71859, 2), 2.72);
        assert_eq!(round_to_places(2.71859, 0), 3.0);
        assert_eq!(round_to_places(2.5, 0), 3.0);
        assert_eq!(round_to_places(-2.5, 0), -3.0);
        assert_eq!(round_to_places(123.4, -2), 100.0);
        assert_eq!(round_to_places(150.0, -2), 200.0);
    }

    #[test]
    fn mixed_fraction_formatting() {
        assert_eq!(format_mixed_fraction("7/4").as_deref(), Some("1 ¾"));
        assert_eq!(format_mixed_fraction("-7/4").as_deref(), Some("-1 ¾"));
        assert_eq!(format_mixed_fraction("1/2").as_deref(), Some("½"));
        assert_eq!(format_mixed_fraction("3/2").as_deref(), Some("1 ½"));
        assert_eq!(format_mixed_fraction("2").as_deref(), Some("2"));
        assert_eq!(format_mixed_fraction("5/7").as_deref(), Some("5/7"));
        assert_eq!(format_mixed_fraction("approx. 7/4").as_deref(), Some("1 ¾"));
        assert_eq!(format_mixed_fraction("nope"), None);
    }

    #[test]
    fn money_and_number_formatting() {
        assert_eq!(format_money(1628.89, ""), "1,628.89");
        assert_eq!(format_money(1000.0, "$"), "$1,000.00");
        assert_eq!(format_number(440.0, 2), "440");
        assert_eq!(format_number(261.6255653, 2), "261.63");
        assert_eq!(parse_number("1,628.89"), Some(1628.89));
    }
}
