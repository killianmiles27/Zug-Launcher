//! Score breakdowns, field weights and sensitivity levels.

use std::fmt;

/// The field a token matched best, with its weight from `fuzzy-search.md`:
/// alias `1.00` - title `0.90` - acronym `0.85` - keyword `0.70` -
/// exe `0.60` - subtitle `0.40` - path `0.30`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Alias,
    Title,
    Acronym,
    Keyword,
    Exe,
    Subtitle,
    Path,
}

impl FieldKind {
    /// Spec field weight for this field.
    pub fn weight(self) -> f64 {
        match self {
            Self::Alias => 1.00,
            Self::Title => 0.90,
            Self::Acronym => 0.85,
            Self::Keyword => 0.70,
            Self::Exe => 0.60,
            Self::Subtitle => 0.40,
            Self::Path => 0.30,
        }
    }

    /// Stable label used in breakdown dumps.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Alias => "alias",
            Self::Title => "title",
            Self::Acronym => "acronym",
            Self::Keyword => "keyword",
            Self::Exe => "exe",
            Self::Subtitle => "subtitle",
            Self::Path => "path",
        }
    }
}

impl fmt::Display for FieldKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Search sensitivity (`fuzzy-search.md`): min score `0.55` / `0.40` /
/// `0.25` and max typos `0` / length-table / length-table + 1.
/// Default is Medium.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sensitivity {
    High,
    #[default]
    Medium,
    Low,
}

impl Sensitivity {
    /// Minimum blended total a Tier 2 row must reach to be shown.
    /// Tier 0/1 (exact alias/title) rows are always shown.
    pub fn min_score(self) -> f64 {
        match self {
            Self::High => 0.55,
            Self::Medium => 0.40,
            Self::Low => 0.25,
        }
    }

    /// Max typos for a token of `len` characters (`fuzzy-search.md` Pipeline 3).
    ///
    /// `High` is always `0`; `Medium` is the length table (`0` for len <= 3,
    /// `1` for 4-7, `2` for 8+); `Low` is the table + 1 (`0` / `2` / `3`).
    /// This is the same table [`crate::matching::max_typos_for_len`] applies.
    pub fn max_typos_for_len(self, len: usize) -> u16 {
        match self {
            Self::High => 0,
            Self::Medium => {
                if len <= 3 {
                    0
                } else if len <= 7 {
                    1
                } else {
                    2
                }
            }
            Self::Low => {
                if len <= 3 {
                    0
                } else if len <= 7 {
                    2
                } else {
                    3
                }
            }
        }
    }

    /// Stable label (`"high"` / `"medium"` / `"low"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }

    /// Case-insensitive parse for settings UIs (`"High"` / `"Medium"` / `"Low"`).
    pub fn from_label(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "high" => Some(Self::High),
            "medium" => Some(Self::Medium),
            "low" => Some(Self::Low),
            _ => None,
        }
    }
}

impl fmt::Display for Sensitivity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for Sensitivity {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_label(s).ok_or_else(|| format!("unknown sensitivity: {s:?}"))
    }
}

/// Full score breakdown for one ranked row (the debug-overlay data).
///
/// Every contribution to the blended total is kept separate so
/// `tests/ranking.rs` can print why a row ranked where it did. Penalties and
/// the vendor penalty are negative or zero.
#[derive(Clone, Debug, PartialEq)]
pub struct ScoreBreakdown {
    /// Blended total (higher ranks first, within a tier).
    pub total: f64,
    /// Rerank tier: `0` exact alias, `1` exact title, `2` blended score.
    pub tier: u8,
    /// Blended field match: mean over tokens of `weight * quality`.
    pub match_score: f64,
    /// Field that won most tokens (reporting only; scoring is per token).
    pub field: FieldKind,
    /// Weight of [`ScoreBreakdown::field`].
    pub field_weight: f64,
    /// Position bonuses (prefix-of-title / word-start / contiguous / case).
    pub position_bonus: f64,
    /// Typo penalty (`-0.20` per typo), negative or zero.
    pub typo_penalty: f64,
    /// Gap penalty (`-0.01` per skipped char, capped `-0.10`).
    pub gap_penalty: f64,
    /// Length penalty (`-0.002` per extra char), negative or zero.
    pub length_penalty: f64,
    /// Frecency contribution: fixture baseline (`raw frecency * 0.35`, capped
    /// at `0.35`) plus the learned store contribution (`0..=0.35`,
    /// [`crate::store::FRECENCY_CAP`]) when a store is configured. In
    /// production the baseline is `0`, so the total stays capped at `0.35`.
    pub frecency: f64,
    /// Query-learning contribution (`0..=0.50`,
    /// [`crate::store::QUERY_LEARNING_CAP`]). `0.0` unless a store is
    /// configured and the item was picked on a prefix of the query.
    pub query_learning: f64,
    /// Type prior (app `0.10`, command `0.08`, setting `0.04`, file `0.0`).
    pub type_prior: f64,
    /// Cold-start popularity prior (`-0.15` for obscure Windows tools).
    pub popularity_prior: f64,
    /// Vendor-dir context penalty (`-0.20` under build/vendor/cache).
    pub vendor_penalty: f64,
    /// Minimum total required for Tier 2 rows at this sensitivity.
    pub sensitivity_min: f64,
}

impl fmt::Display for ScoreBreakdown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "tier={} total={:.4} match={:.4}({} x{:.2}) pos={:+.4} typo={:+.4} gap={:+.4} len={:+.4} frec={:+.4} learn={:+.4} type={:+.4} pop={:+.4} vendor={:+.4} min={:.2}",
            self.tier,
            self.total,
            self.match_score,
            self.field,
            self.field_weight,
            self.position_bonus,
            self.typo_penalty,
            self.gap_penalty,
            self.length_penalty,
            self.frecency,
            self.query_learning,
            self.type_prior,
            self.popularity_prior,
            self.vendor_penalty,
            self.sensitivity_min
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn sensitivity_presets_match_the_spec_table() {
        assert_eq!(Sensitivity::High.min_score(), 0.55);
        assert_eq!(Sensitivity::Medium.min_score(), 0.40);
        assert_eq!(Sensitivity::Low.min_score(), 0.25);
    }

    #[test]
    fn sensitivity_max_typos_match_the_spec_table() {
        for len in [0, 1, 2, 3] {
            assert_eq!(
                Sensitivity::High.max_typos_for_len(len),
                0,
                "high len {len}"
            );
            assert_eq!(
                Sensitivity::Medium.max_typos_for_len(len),
                0,
                "medium len {len}"
            );
            assert_eq!(Sensitivity::Low.max_typos_for_len(len), 0, "low len {len}");
        }
        for len in [4, 5, 6, 7] {
            assert_eq!(
                Sensitivity::High.max_typos_for_len(len),
                0,
                "high len {len}"
            );
            assert_eq!(
                Sensitivity::Medium.max_typos_for_len(len),
                1,
                "medium len {len}"
            );
            assert_eq!(Sensitivity::Low.max_typos_for_len(len), 2, "low len {len}");
        }
        for len in [8, 12, 20] {
            assert_eq!(
                Sensitivity::High.max_typos_for_len(len),
                0,
                "high len {len}"
            );
            assert_eq!(
                Sensitivity::Medium.max_typos_for_len(len),
                2,
                "medium len {len}"
            );
            assert_eq!(Sensitivity::Low.max_typos_for_len(len), 3, "low len {len}");
        }
    }

    #[test]
    fn sensitivity_labels_round_trip() {
        assert_eq!(Sensitivity::High.as_str(), "high");
        assert_eq!(Sensitivity::High.to_string(), "high");
        assert_eq!(Sensitivity::from_label("High"), Some(Sensitivity::High));
        assert_eq!(Sensitivity::from_label("MEDIUM"), Some(Sensitivity::Medium));
        assert_eq!(Sensitivity::from_label("low"), Some(Sensitivity::Low));
        assert_eq!(Sensitivity::from_label("spicy"), None);
        assert_eq!(Sensitivity::from_str("Low").unwrap(), Sensitivity::Low);
        assert!(Sensitivity::from_str("spicy").is_err());
        assert_eq!(Sensitivity::default(), Sensitivity::Medium);
    }
}
