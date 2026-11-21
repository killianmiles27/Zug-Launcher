//! Usage & cost meter (AI-12): per-provider / per-model token + USD spend
//! from the `usage` fields adapters already parse, priced with the AI-03
//! tables, plus monthly budget warnings.
//!
//! [`UsageTracker`] is append-only in memory (the UI persists it inside
//! the lab data dir alongside the chat store). [`UsageTracker::record`]
//! prices one completed response via
//! [`ProviderRegistry::estimate_cost_usd`]; unpriced models still count
//! their tokens with `cost: None` so the meter is honest about gaps.
//! [`UsageTracker::budget_status`] implements the monthly warning
//! thresholds: `WARN_AT` (80% of the monthly budget) and `OVER_AT`
//! (100%). Month boundaries are UTC ([`spend_in_month`]) because pricing
//! and billing need one deterministic calendar — the UI can re-bucket in
//! local time if it wants.
//!
//! No network, no clock reads inside the tracker: callers pass
//! `at_ms` (tests use fixed stamps), so every total is exactly
//! assertable.

use crate::{adapter::Usage, config::ProviderRegistry};

/// Warn at 80% of the monthly budget.
pub const WARN_AT: f64 = 0.8;
/// Over budget at 100% of the monthly budget.
pub const OVER_AT: f64 = 1.0;

/// One completed-response usage record.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageRecord {
    /// Provider id (`"openai"`, …).
    pub provider: String,
    /// Model id that answered.
    pub model: String,
    /// Prompt / input tokens.
    pub prompt_tokens: u64,
    /// Completion / output tokens.
    pub completion_tokens: u64,
    /// USD estimate when the model is priced (AI-03), else `None`.
    pub cost_usd: Option<f64>,
    /// Completion stamp (ms since epoch, UTC).
    pub at_ms: i64,
}

/// Aggregated tokens + spend over a record set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Totals {
    /// Total prompt tokens.
    pub prompt_tokens: u64,
    /// Total completion tokens.
    pub completion_tokens: u64,
    /// Total tokens.
    pub total_tokens: u64,
    /// Sum of priced costs (unpriced records contribute `0`).
    pub cost_usd: f64,
    /// How many records had no price (honest-gap counter).
    pub unpriced_records: usize,
}

/// Monthly budget standing at a given spend.
#[derive(Clone, Debug, PartialEq)]
pub enum BudgetStatus {
    /// No budget configured (metering only).
    NoBudget,
    /// Under the warning threshold.
    Ok {
        /// Spend so far this month.
        spend: f64,
        /// USD left before the budget.
        remaining: f64,
        /// Spend / budget ratio (`0.0..WARN_AT`).
        ratio: f64,
    },
    /// At or past the warning threshold but not over budget.
    Warn {
        /// Spend so far this month.
        spend: f64,
        /// USD left before the budget.
        remaining: f64,
        /// Spend / budget ratio (`WARN_AT..OVER_AT`).
        ratio: f64,
    },
    /// Over budget.
    Over {
        /// Spend so far this month.
        spend: f64,
        /// USD over the budget.
        over_by: f64,
        /// Spend / budget ratio (`>= OVER_AT`).
        ratio: f64,
    },
}

/// Per-provider / per-model token+spend meter.
#[derive(Clone, Debug, Default)]
pub struct UsageTracker {
    records: Vec<UsageRecord>,
    monthly_budget_usd: Option<f64>,
}

impl UsageTracker {
    /// Empty tracker, no budget.
    pub fn new() -> Self {
        Self::default()
    }

    /// Tracker with a monthly USD budget.
    pub fn with_budget(monthly_budget_usd: f64) -> Self {
        Self {
            records: Vec::new(),
            monthly_budget_usd: Some(monthly_budget_usd.max(0.0)),
        }
    }

    /// Sets or clears the monthly budget (`None` = meter only).
    pub fn set_budget(&mut self, monthly_budget_usd: Option<f64>) {
        self.monthly_budget_usd = monthly_budget_usd.map(|value| value.max(0.0));
    }

    /// The monthly budget, if configured.
    pub fn budget(&self) -> Option<f64> {
        self.monthly_budget_usd
    }

    /// All records, in insertion order.
    pub fn records(&self) -> &[UsageRecord] {
        &self.records
    }

    /// Records one completed response, priced via `registry` (AI-03).
    /// Returns the USD estimate (`None` when the model has no price).
    pub fn record(
        &mut self,
        registry: &ProviderRegistry,
        provider: &str,
        model: &str,
        usage: Usage,
        at_ms: i64,
    ) -> Option<f64> {
        let cost = registry.estimate_cost_usd(
            provider,
            model,
            usage.prompt_tokens,
            usage.completion_tokens,
        );
        self.push(UsageRecord {
            provider: provider.to_owned(),
            model: model.to_owned(),
            prompt_tokens: usage.prompt_tokens,
            completion_tokens: usage.completion_tokens,
            cost_usd: cost,
            at_ms,
        });
        cost
    }

    /// Appends a pre-priced record (e.g. rehydrated from disk).
    pub fn push(&mut self, record: UsageRecord) {
        self.records.push(record);
    }

    /// Totals over every record.
    pub fn totals(&self) -> Totals {
        Self::totals_for(&self.records)
    }

    /// Totals for one provider id.
    pub fn totals_for_provider(&self, provider: &str) -> Totals {
        Self::totals_for_iter(
            self.records
                .iter()
                .filter(|record| record.provider == provider),
        )
    }

    /// Totals for one provider+model pair.
    pub fn totals_for_model(&self, provider: &str, model: &str) -> Totals {
        Self::totals_for_iter(
            self.records
                .iter()
                .filter(|record| record.provider == provider && record.model == model),
        )
    }

    /// Every distinct provider, sorted by spend descending (ties: name).
    pub fn providers(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for record in &self.records {
            if !names.contains(&record.provider) {
                names.push(record.provider.clone());
            }
        }
        let mut with_spend: Vec<(String, f64)> = names
            .iter()
            .map(|name| (name.clone(), self.totals_for_provider(name).cost_usd))
            .collect();
        with_spend.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        with_spend.into_iter().map(|(name, _)| name).collect()
    }

    /// Spend (USD) inside the UTC month `year`-`month` (`month` 1..=12).
    /// Unpriced records contribute `0`.
    pub fn spend_in_month(&self, year: u32, month: u8) -> f64 {
        let (start, end) = month_bounds_ms(year, month);
        self.records
            .iter()
            .filter(|record| record.at_ms >= start && record.at_ms < end)
            .map(|record| record.cost_usd.unwrap_or(0.0))
            .sum()
    }

    /// Budget standing for the UTC month containing `now_ms`.
    pub fn budget_status(&self, now_ms: i64) -> BudgetStatus {
        let Some(budget) = self.monthly_budget_usd else {
            return BudgetStatus::NoBudget;
        };
        let (year, month) = month_of(now_ms);
        budget_status_for_spend(self.spend_in_month(year, month), budget)
    }

    fn totals_for(records: &[UsageRecord]) -> Totals {
        Self::totals_for_iter(records.iter())
    }

    fn totals_for_iter<'a>(records: impl Iterator<Item = &'a UsageRecord>) -> Totals {
        let mut totals = Totals::default();
        for record in records {
            totals.prompt_tokens += record.prompt_tokens;
            totals.completion_tokens += record.completion_tokens;
            totals.cost_usd += record.cost_usd.unwrap_or(0.0);
            if record.cost_usd.is_none() {
                totals.unpriced_records += 1;
            }
        }
        totals.total_tokens = totals.prompt_tokens + totals.completion_tokens;
        totals
    }
}

/// Budget standing for an explicit `spend` against `budget` (pure helper
/// the UI can test without records). A zero budget is immediately over
/// when spend is positive.
pub fn budget_status_for_spend(spend: f64, budget: f64) -> BudgetStatus {
    if budget <= 0.0 {
        if spend > 0.0 {
            return BudgetStatus::Over {
                spend,
                over_by: spend,
                ratio: f64::INFINITY,
            };
        }
        return BudgetStatus::Ok {
            spend,
            remaining: 0.0,
            ratio: 0.0,
        };
    }
    let ratio = spend / budget;
    if ratio >= OVER_AT {
        BudgetStatus::Over {
            spend,
            over_by: spend - budget,
            ratio,
        }
    } else if ratio >= WARN_AT {
        BudgetStatus::Warn {
            spend,
            remaining: budget - spend,
            ratio,
        }
    } else {
        BudgetStatus::Ok {
            spend,
            remaining: budget - spend,
            ratio,
        }
    }
}

/// `(year, month)` (UTC, month 1..=12) containing `at_ms`.
pub fn month_of(at_ms: i64) -> (u32, u8) {
    let days = at_ms.div_euclid(86_400_000);
    // Howard Hinnant civil_from_days (proleptic Gregorian, day 0 = 1970-01-01).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let _ = day;
    let year = if month <= 2 { y + 1 } else { y };
    (year as u32, month as u8)
}

/// `[start_ms, end_ms)` bounds (UTC) for the UTC month `year`-`month`.
pub fn month_bounds_ms(year: u32, month: u8) -> (i64, i64) {
    let start = days_from_civil(year, month, 1) * 86_400_000;
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let end = days_from_civil(next_year, next_month, 1) * 86_400_000;
    (start, end)
}

fn days_from_civil(year: u32, month: u8, day: u32) -> i64 {
    let y = if month <= 2 {
        year as i64 - 1
    } else {
        year as i64
    };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if month > 2 {
        month as i64 - 3
    } else {
        month as i64 + 9
    };
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Fixed UTC stamps for tests: 2026-03-15T12:00:00Z and 2026-04-01T00:00:00Z.
pub const TEST_STAMP_MARCH: i64 = 1_774_147_200_000;
/// Next month boundary after `TEST_STAMP_MARCH`.
pub const TEST_STAMP_APRIL: i64 = 1_775_232_000_000;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ModelEntry, ModelPricing, ProviderEntry};

    fn priced_registry() -> ProviderRegistry {
        ProviderRegistry::from_entries(vec![ProviderEntry {
            id: "openai".to_owned(),
            name: "OpenAI".to_owned(),
            base_url: String::new(),
            kind: "openai".to_owned(),
            models: vec![
                ModelEntry {
                    id: "mini".to_owned(),
                    capabilities: Default::default(),
                    pricing: ModelPricing {
                        input_per_mtok: Some(1.0),
                        output_per_mtok: Some(2.0),
                        currency: "USD".to_owned(),
                    },
                    enabled: true,
                },
                ModelEntry::bare("unpriced"),
            ],
        }])
    }

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn record_prices_via_registry_and_counts_unpriced_honestly() {
        let registry = priced_registry();
        let mut tracker = UsageTracker::new();
        // 1M input + 0.5M output: 1.0*1 + 2.0*0.5 = 2.0 USD.
        let cost = tracker
            .record(
                &registry,
                "openai",
                "mini",
                Usage {
                    prompt_tokens: 1_000_000,
                    completion_tokens: 500_000,
                },
                TEST_STAMP_MARCH,
            )
            .unwrap();
        assert!(approx(cost, 2.0));
        let missing = tracker.record(
            &registry,
            "openai",
            "unpriced",
            Usage {
                prompt_tokens: 10,
                completion_tokens: 10,
            },
            TEST_STAMP_MARCH,
        );
        assert_eq!(missing, None, "unpriced model has no estimate");
        let totals = tracker.totals();
        assert_eq!(totals.prompt_tokens, 1_000_010);
        assert_eq!(totals.completion_tokens, 500_010);
        assert_eq!(totals.total_tokens, 1_500_020);
        assert!(approx(totals.cost_usd, 2.0));
        assert_eq!(totals.unpriced_records, 1);
    }

    #[test]
    fn per_provider_and_per_model_totals() {
        let registry = priced_registry();
        let mut tracker = UsageTracker::new();
        tracker
            .record(
                &registry,
                "openai",
                "mini",
                Usage {
                    prompt_tokens: 100,
                    completion_tokens: 50,
                },
                TEST_STAMP_MARCH,
            )
            .unwrap();
        tracker
            .record(
                &registry,
                "openai",
                "mini",
                Usage {
                    prompt_tokens: 200,
                    completion_tokens: 100,
                },
                TEST_STAMP_MARCH,
            )
            .unwrap();
        tracker.record(
            &registry,
            "other",
            "m",
            Usage {
                prompt_tokens: 5,
                completion_tokens: 5,
            },
            TEST_STAMP_MARCH,
        );
        assert_eq!(tracker.totals_for_provider("openai").prompt_tokens, 300);
        assert_eq!(
            tracker.totals_for_model("openai", "mini").completion_tokens,
            150
        );
        assert_eq!(tracker.totals_for_provider("other").prompt_tokens, 5);
        assert_eq!(tracker.totals_for_provider("missing").total_tokens, 0);
        assert_eq!(
            tracker.providers().first().map(String::as_str),
            Some("openai")
        );
    }

    #[test]
    fn monthly_spend_buckets_by_utc_month() {
        let registry = priced_registry();
        let mut tracker = UsageTracker::with_budget(10.0);
        // 500k input tokens at $1/MTok = $0.50 per record.
        tracker
            .record(
                &registry,
                "openai",
                "mini",
                Usage {
                    prompt_tokens: 500_000,
                    completion_tokens: 0,
                },
                TEST_STAMP_MARCH,
            )
            .unwrap();
        tracker
            .record(
                &registry,
                "openai",
                "mini",
                Usage {
                    prompt_tokens: 500_000,
                    completion_tokens: 0,
                },
                TEST_STAMP_APRIL,
            )
            .unwrap();
        assert!(approx(tracker.spend_in_month(2026, 3), 0.5));
        assert!(approx(tracker.spend_in_month(2026, 4), 0.5));
        assert_eq!(month_of(TEST_STAMP_MARCH), (2026, 3));
        assert_eq!(month_of(TEST_STAMP_APRIL), (2026, 4));
        let (start, end) = month_bounds_ms(2026, 3);
        assert!(TEST_STAMP_MARCH >= start && TEST_STAMP_MARCH < end);
        assert!(TEST_STAMP_APRIL >= end);
    }

    #[test]
    fn budget_thresholds_warn_at_80_and_over_at_100() {
        assert_eq!(
            budget_status_for_spend(0.0, 10.0),
            BudgetStatus::Ok {
                spend: 0.0,
                remaining: 10.0,
                ratio: 0.0
            }
        );
        match budget_status_for_spend(7.99, 10.0) {
            BudgetStatus::Ok { .. } => {}
            other => panic!("expected Ok, got {other:?}"),
        }
        match budget_status_for_spend(8.0, 10.0) {
            BudgetStatus::Warn { ratio, .. } => assert!(approx(ratio, 0.8)),
            other => panic!("expected Warn at 80%, got {other:?}"),
        }
        match budget_status_for_spend(10.0, 10.0) {
            BudgetStatus::Over { over_by, .. } => assert!(approx(over_by, 0.0)),
            other => panic!("expected Over at 100%, got {other:?}"),
        }
        // Status through the tracker uses the month bucket.
        let registry = priced_registry();
        let mut tracker = UsageTracker::with_budget(1.0);
        tracker
            .record(
                &registry,
                "openai",
                "mini",
                Usage {
                    prompt_tokens: 1_000_000,
                    completion_tokens: 0,
                },
                TEST_STAMP_MARCH,
            )
            .unwrap();
        match tracker.budget_status(TEST_STAMP_MARCH) {
            BudgetStatus::Over { .. } => {}
            other => panic!("expected Over through tracker, got {other:?}"),
        }
        match UsageTracker::new().budget_status(TEST_STAMP_MARCH) {
            BudgetStatus::NoBudget => {}
            other => panic!("expected NoBudget, got {other:?}"),
        }
        // 75% spend stays Ok through the tracker.
        let mut ok_tracker = UsageTracker::with_budget(1.0);
        ok_tracker
            .record(
                &registry,
                "openai",
                "mini",
                Usage {
                    prompt_tokens: 750_000,
                    completion_tokens: 0,
                },
                TEST_STAMP_MARCH,
            )
            .unwrap();
        match ok_tracker.budget_status(TEST_STAMP_MARCH) {
            BudgetStatus::Ok { .. } => {}
            other => panic!("expected Ok at 75%, got {other:?}"),
        }
    }
}
