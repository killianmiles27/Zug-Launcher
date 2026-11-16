---
id: SRCH-11
title: Search history (↑/↓ at list edges)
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

# SRCH-11 — Search history (↑/↓ at list edges)

## Raycast behaviour (parity target)
Cycle previous root queries.

## Our spec
Same.

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [x] tests/ranking.toml stays green
- [x] lab/scenarios/srch-11.toml passes
- [x] ui-lint clean
- [x] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

### 2026-11-16 — worker implementation (branch `feat/srch-p1-rest`)

**What was built.** History ring in `crates/zug-search/src/store.rs` (SQLite `search_history` table: trimmed original + normalized dedup key + timestamp; unique index on the normalized key) with `Store::record_query` / `recent_queries` / `history_count` / `clear_history`, capped at `MAX_HISTORY_ENTRIES = 50` (dedup moves repeats to the front, insert prunes the oldest). Navigator in `crates/zug-search/src/history.rs` (new): `SearchHistory` (`on_up` for `Up` at selection index 0, walking newest→oldest with clamping; `on_down` for `Down` at the last row, walking back newer and stepping past the newest exits and restores the caller's saved query). The shell only calls these at the two list edges; mid-list Up/Down never reach the navigator, so normal list navigation is untouched. Wired into `crates/zug-search/src/lib.rs`.

**Evidence.** New unit tests (all green; `cargo test -p zug-search` incl. the 14-case ranking suite): history `empty_ring_responds_to_neither_edge`, `up_at_top_walks_newest_to_oldest_and_clamps`, `down_at_bottom_walks_back_and_restores_saved_query`, `push_dedups_on_normalized_form_and_caps_at_fifty`, `from_entries_trims_dedups_and_keeps_newest_text`; store `history_ring_keeps_last_fifty_deduped_newest_first`, `history_dedups_on_normalized_form_then_clear_drops_all`. `cargo xtask check` passed. `lab/scenarios/srch-11.toml` passes (`top Toggle HDR`, Up/Down keys accepted, lint clean 25 nodes, keystroke 4.967 ms ≤ 8 ms, contact sheet `target/lab/run-11608/contact-sheet.png`). Perf: `cargo xtask perf --smoke` keystroke 0.013 ms ≤ 8 ms (RAM/cold-start debug warnings pre-existing, as before). New deps: none.

**Follow-up (coordinator).** Edge-key routing in `LauncherView` (call `on_up` on `Up` at selection 0, `on_down` on `Down` at the last row) plus feeding `record_query`/`recent_queries` from the shell after Batch 8.

**Spec issues.** None.
