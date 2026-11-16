---
id: SRCH-05
title: Suggestions section (empty query)
area: Root search
priority: P1
phase: 1
status: in-review
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: []
raycast_tier: Free
---

# SRCH-05 — Suggestions section (empty query)

## Raycast behaviour (parity target)
Shows suggested apps (e.g. PowerPoint, Teams, Excel) under Favorites.

## Our spec
Suggestions = top frecency for current hour-of-day/weekday + running-app awareness. Max 5.

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [x] tests/ranking.toml stays green
- [x] lab/scenarios/srch-05.toml passes
- [x] ui-lint clean
- [x] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

### 2026-11-16 — worker implementation (branch `feat/srch-p1-rest`)

**What was built.** Suggestions model in `crates/zug-search/src/suggestions.rs` (new): `suggest_items` returns the top 5 (max) catalog suggestions for [`SuggestionContext`] (hour/weekday, running ids, habit counts, disabled ids), scored like `rank_empty` recents (frecency 0.35 + type prior + popularity prior) plus the `docs/spec/fuzzy-search.md` context boosts (running app +0.03, same hour-of-day/weekday habit +0.05). `suggest_for_query` gates to blank queries only; files/folders/calculator never suggest; disabled ids (`Store::disabled_command_ids`, SRCH-16) are excluded. `quick_ai_row` mirrors the `zug-app::search` built-in (`quick-ai` / `Quick AI` / `Ask AI about selection` / keywords `quick ai, ai, ask, ask ai` / frecency 0.60) and `suggestions_section` builds the `Suggestions` section (id `suggestions`) with it tailed last. Wired into `crates/zug-search/src/lib.rs`.

**Evidence.** New unit tests (all green; `cargo test -p zug-search` incl. the 14-case ranking suite): `caps_at_five_and_orders_by_frecency`, `running_app_boost_breaks_frecency_ties`, `hour_habit_boost_applies_only_for_same_hour_and_weekday`, `non_blank_query_yields_no_suggestions_and_files_are_excluded`, `quick_ai_row_mirrors_catalog_builtin_and_tails_section`. `cargo xtask check` passed (last 15 lines in the worker report). `lab/scenarios/srch-05.toml` passes (`top Toggle HDR`, `query hdr`, lint clean 25 nodes, keystroke 3.898 ms ≤ 8 ms, contact sheet `target/lab/run-11620/contact-sheet.png`). Perf: `cargo xtask perf --smoke` keystroke 0.013 ms ≤ 8 ms (RAM/cold-start debug warnings pre-existing, as before). New deps: none.

**Follow-up (coordinator).** GPUI rendering of the Suggestions section in `LauncherView` (eat from `suggest_for_query` / `suggestions_section` on blank queries) after Batch 8.

**Spec issues.** None.
