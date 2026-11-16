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
    /// Frecency contribution (raw frecency `* 0.35`, capped at `0.35`).
    pub frecency: f64,
    /// Query-learning contribution. Always `0.0` here: no learning store is
    /// wired in LAB-07 (hooked up in SRCH-03); the field exists so dumps
    /// show the full formula.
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
