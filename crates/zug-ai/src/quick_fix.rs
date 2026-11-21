//! Quick Fix (AI-09): fix the selection in place with the cheapest
//! configured Lightweight model, behind a dry-run-gated replacement hook.
//!
//! Flow: select text → hotkey → [`plan_quick_fix`] picks the model
//! ([`cheapest_model`]: Auto `Lightweight` first, else the cheapest priced
//! model from the AI-03 pricing tables, else the first registry model) and
//! builds the prompt → the UI runs it through [`crate::adapter`] →
//! [`apply_fix`] replaces the selection via a [`SelectionReplacer`].
//! `apply_fix` is gated by [`zug_platform::skip_if_dry_run`]: under lab /
//! dry-run the intent is recorded in the dry-run log (lengths only, never
//! the text) and the hook is never called, so tests/lab assert on the log
//! exactly like the credential store does (AGENTS.md §2.4).
//!
//! Pure selection logic is offline-testable; the test replacer records
//! calls so the gate is provable without touching the real clipboard /
//! UIA selection.

use crate::{
    config::ProviderRegistry,
    picker::{AiDefaults, AutoTier, ModelRef},
    AiError,
};

/// A ready-to-run grammar fix: model + prompt for one selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickFixPlan {
    /// The chosen (cheapest Lightweight) model.
    pub model: ModelRef,
    /// The full prompt sent to the model.
    pub prompt: String,
    /// The original selection (kept for the dry-run detail + diff).
    pub original: String,
}

/// Outcome of [`apply_fix`]: applied for real, or recorded as dry-run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickFixOutcome {
    /// Whether the replacement actually ran (`false` = dry-run record only).
    pub applied: bool,
    /// Whether dry-run blocked the replacement.
    pub dry_run: bool,
}

/// The side-effect seam: swaps `original` for `fixed` in the foreground
/// app (UIA selection + clipboard + SendInput in production). Tests use a
/// recording fake; the live call never runs under dry-run.
pub trait SelectionReplacer: Send + Sync {
    /// Replaces the current selection. Implementations must not log the
    /// text.
    fn replace(&self, original: &str, fixed: &str) -> Result<(), AiError>;
}

/// Builds the grammar-fix prompt for `selection` (verbatim prompt contract
/// shared by the plan and tests).
pub fn build_prompt(selection: &str) -> String {
    format!(
        "Fix the grammar and spelling in the following text. Return only the corrected text, preserving meaning and formatting.\n\n{selection}"
    )
}

/// Picks the cheapest usable model: Auto `Lightweight` first, else the
/// priced model with the lowest input+output price sum from the AI-03
/// registry tables (ties keep registry order), else the first registry
/// model, else the first favorite / surface default. `None` when nothing
/// is configured at all.
pub fn cheapest_model(registry: &ProviderRegistry, defaults: &AiDefaults) -> Option<ModelRef> {
    if let Some(reference) = defaults.resolve_auto(AutoTier::Lightweight) {
        return Some(reference);
    }
    let mut best: Option<(ModelRef, f64)> = None;
    for (provider_id, model_id) in registry.all_models() {
        let Some(model) = registry.find_model(&provider_id, &model_id) else {
            continue;
        };
        let (Some(input), Some(output)) =
            (model.pricing.input_per_mtok, model.pricing.output_per_mtok)
        else {
            continue;
        };
        let total = input + output;
        let is_better = match &best {
            None => true,
            Some((_, best_total)) => total < *best_total,
        };
        if is_better {
            best = Some((ModelRef::new(provider_id, model_id), total));
        }
    }
    if let Some((reference, _)) = best {
        return Some(reference);
    }
    if let Some((provider_id, model_id)) = registry.all_models().first() {
        return Some(ModelRef::new(provider_id.clone(), model_id.clone()));
    }
    defaults
        .favorites
        .first()
        .cloned()
        .or_else(|| defaults.resolve(&crate::picker::Surface::QuickAi))
}

/// Plans a fix for `selection`: `None` for blank selections (nothing to
/// fix), else the cheapest model + built prompt.
pub fn plan_quick_fix(
    selection: &str,
    registry: &ProviderRegistry,
    defaults: &AiDefaults,
) -> Option<QuickFixPlan> {
    if selection.trim().is_empty() {
        return None;
    }
    let model = cheapest_model(registry, defaults)?;
    Some(QuickFixPlan {
        model,
        prompt: build_prompt(selection),
        original: selection.to_owned(),
    })
}

/// Applies `fixed` over `original` through `replacer`, dry-run gated:
/// under lab / `ZUG_DRY_RUN=1` the intent is recorded (lengths only) and
/// the hook is never called.
pub fn apply_fix(
    original: &str,
    fixed: &str,
    replacer: &dyn SelectionReplacer,
) -> Result<QuickFixOutcome, AiError> {
    let detail = format!("orig_len={} fixed_len={}", original.len(), fixed.len());
    if zug_platform::skip_if_dry_run("QuickFixReplace", detail) {
        return Ok(QuickFixOutcome {
            applied: false,
            dry_run: true,
        });
    }
    replacer.replace(original, fixed)?;
    zug_platform::applied().record(
        "QuickFixReplace",
        format!("orig_len={} fixed_len={} ok", original.len(), fixed.len()),
    );
    Ok(QuickFixOutcome {
        applied: true,
        dry_run: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ModelEntry, ModelPricing, ProviderEntry};

    fn registry_with(models: Vec<(String, String, Option<f64>, Option<f64>)>) -> ProviderRegistry {
        // One provider per row, so pricing is unambiguous.
        let providers: Vec<ProviderEntry> = models
            .into_iter()
            .map(|(provider, model, input, output)| ProviderEntry {
                id: provider.clone(),
                name: provider,
                base_url: String::new(),
                kind: "openai".to_owned(),
                models: vec![ModelEntry {
                    id: model,
                    capabilities: Default::default(),
                    pricing: ModelPricing {
                        input_per_mtok: input,
                        output_per_mtok: output,
                        currency: "USD".to_owned(),
                    },
                    enabled: true,
                }],
            })
            .collect();
        ProviderRegistry::from_entries(providers)
    }

    #[derive(Debug, Default)]
    struct RecordingReplacer {
        calls: std::sync::Mutex<Vec<(String, String)>>,
    }

    impl SelectionReplacer for RecordingReplacer {
        fn replace(&self, original: &str, fixed: &str) -> Result<(), AiError> {
            self.calls
                .lock()
                .unwrap()
                .push((original.to_owned(), fixed.to_owned()));
            Ok(())
        }
    }

    #[test]
    fn cheapest_prefers_auto_lightweight_when_set() {
        let registry = registry_with(vec![(
            "openai".to_owned(),
            "gpt-4o".to_owned(),
            Some(5.0),
            Some(15.0),
        )]);
        let mut defaults = AiDefaults::default();
        defaults.auto.lightweight = Some(ModelRef::new("openai", "gpt-4o-mini"));
        let chosen = cheapest_model(&registry, &defaults).unwrap();
        assert_eq!(chosen, ModelRef::new("openai", "gpt-4o-mini"));
    }

    #[test]
    fn cheapest_picks_lowest_price_sum_without_lightweight() {
        let registry = registry_with(vec![
            (
                "openai".to_owned(),
                "gpt-4o".to_owned(),
                Some(5.0),
                Some(15.0),
            ),
            (
                "openai".to_owned(),
                "gpt-4o-mini".to_owned(),
                Some(0.15),
                Some(0.6),
            ),
            ("unpriced".to_owned(), "m".to_owned(), None, None),
        ]);
        let chosen = cheapest_model(&registry, &AiDefaults::default()).unwrap();
        assert_eq!(chosen.model, "gpt-4o-mini", "unpriced models never win");
    }

    #[test]
    fn cheapest_falls_back_to_first_model_then_defaults_then_none() {
        let registry = registry_with(vec![("a".to_owned(), "m1".to_owned(), None, None)]);
        assert_eq!(
            cheapest_model(&registry, &AiDefaults::default()),
            Some(ModelRef::new("a", "m1"))
        );
        let mut defaults = AiDefaults::default();
        defaults.favorites.push(ModelRef::new("openai", "fav"));
        assert_eq!(
            cheapest_model(&ProviderRegistry::empty(), &defaults),
            Some(ModelRef::new("openai", "fav"))
        );
        assert_eq!(
            cheapest_model(&ProviderRegistry::empty(), &AiDefaults::default()),
            None
        );
    }

    #[test]
    fn plan_is_none_for_blank_and_carries_prompt_otherwise() {
        let registry = registry_with(vec![(
            "openai".to_owned(),
            "gpt-4o-mini".to_owned(),
            Some(0.15),
            Some(0.6),
        )]);
        assert!(plan_quick_fix("   ", &registry, &AiDefaults::default()).is_none());
        let plan = plan_quick_fix("he go home", &registry, &AiDefaults::default()).unwrap();
        assert_eq!(plan.original, "he go home");
        assert!(plan.prompt.contains("he go home"));
        assert_eq!(plan.model.model, "gpt-4o-mini");
    }

    #[test]
    fn apply_fix_dry_run_records_without_calling_hook() {
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap();
        let prior = std::env::var_os("ZUG_DRY_RUN");
        let prior_lab = std::env::var_os("ZUG_LAB");
        let _ = zug_platform::log().take();
        std::env::set_var("ZUG_DRY_RUN", "1");
        std::env::set_var("ZUG_LAB", "ai-09-dry");
        let replacer = RecordingReplacer::default();
        let outcome = apply_fix("he go home", "He goes home.", &replacer).unwrap();
        assert_eq!(
            outcome,
            QuickFixOutcome {
                applied: false,
                dry_run: true
            }
        );
        assert!(
            replacer.calls.lock().unwrap().is_empty(),
            "hook must not run under dry-run"
        );
        let log = zug_platform::log().take();
        match prior {
            Some(value) => std::env::set_var("ZUG_DRY_RUN", value),
            None => std::env::remove_var("ZUG_DRY_RUN"),
        }
        match prior_lab {
            Some(value) => std::env::set_var("ZUG_LAB", value),
            None => std::env::remove_var("ZUG_LAB"),
        }
        assert!(
            log.iter().any(|entry| entry.api == "QuickFixReplace"),
            "dry-run must record"
        );
        assert!(
            !log.iter().any(|entry| entry.detail.contains("he go")),
            "detail carries lengths only"
        );
    }

    #[test]
    fn apply_fix_live_calls_hook_once() {
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap();
        let prior = std::env::var_os("ZUG_DRY_RUN");
        let prior_lab = std::env::var_os("ZUG_LAB");
        std::env::set_var("ZUG_DRY_RUN", "0");
        std::env::set_var("ZUG_LAB", "");
        let replacer = RecordingReplacer::default();
        let outcome = apply_fix("he go home", "He goes home.", &replacer).unwrap();
        assert_eq!(
            outcome,
            QuickFixOutcome {
                applied: true,
                dry_run: false
            }
        );
        let calls = replacer.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "he go home");
        assert_eq!(calls[0].1, "He goes home.");
        drop(calls);
        match prior {
            Some(value) => std::env::set_var("ZUG_DRY_RUN", value),
            None => std::env::remove_var("ZUG_DRY_RUN"),
        }
        match prior_lab {
            Some(value) => std::env::set_var("ZUG_LAB", value),
            None => std::env::remove_var("ZUG_LAB"),
        }
    }
}
