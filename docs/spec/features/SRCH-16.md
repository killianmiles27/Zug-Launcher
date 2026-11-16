---
id: SRCH-16
title: "Command management (disable, reset ranking, copy deeplink)"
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

# SRCH-16 — Command management (disable, reset ranking, copy deeplink)

## Raycast behaviour (parity target)
Actions: Disable Command, Reset Ranking, Copy Deeplink, Assign Hotkey/Alias.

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
- [x] lab/scenarios/srch-16.toml passes
- [x] ui-lint clean
- [x] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

### 2026-11-16 — worker implementation (branch `feat/srch-p1-rest`)

**What was built.** Command management in `crates/zug-search/src/management.rs` (new, `CommandManager` over `Store`): `set_enabled` / `is_enabled` / `disabled_ids` persist into the SQLite `command_states` table (default: enabled; `Store::set_command_enabled` / `command_enabled` / `disabled_command_ids`), per-item `reset_ranking` / global `reset_all_ranking` delegate to the SRCH-02 `Store::reset_item` / `reset_all` (learned signals only — enablement and history are untouched), and `deeplink_for_item` copies the `zug://{kind}/{id}` string (app/command/setting single-segment, file path + calculator query percent-encoded; settings matches the existing `actions.rs` `zug://setting/{id}` convention). The ranker now reads the disabled set on every keystroke (`rank.rs`: `disabled_ids` helper + exclusion in the candidate loop and `rank_empty`), so disabled commands never rank; `filter_to_enabled` covers suggestion/panel lists. Wired into `crates/zug-search/src/lib.rs`.

**Evidence.** New unit tests (all green; `cargo test -p zug-search` incl. the 14-case ranking suite): `deeplink_strings_follow_kind_id_convention`, `disable_hides_command_from_rank_and_reenable_restores_it`, `reset_ranking_for_item_clears_only_that_item_and_global_clears_all`, `filter_to_enabled_drops_only_disabled`; store `command_states_default_enabled_and_round_trip`, `disabled_command_ids_lists_only_disabled_sorted`. `cargo xtask check` passed. `lab/scenarios/srch-16.toml` passes (`top Toggle HDR`, `query hdr`, lint clean 25 nodes, keystroke 4.013 ms ≤ 8 ms, contact sheet `target/lab/run-5148/contact-sheet.png`). Perf: `cargo xtask perf --smoke` keystroke 0.013 ms ≤ 8 ms (RAM/cold-start debug warnings pre-existing, as before). New deps: none.

**Follow-up (coordinator).** `Ctrl+K` action rows (Disable Command, Reset Ranking, Copy Deeplink) in `LauncherView` after Batch 8, feeding the shell's `Store` so disables affect the live evaluator.

**Spec issues.** `deeplink_for_item` copies the single-segment `zug://command/{id}` form (matching the in-crate `actions.rs` convention), while `zug-app::deeplink` parses the two-segment `zug://command/<ext>/<cmd>` form; the coordinator should decide whether copy should emit the two-segment form once extension routing exists. The copied string remains a stable kind+id identifier either way.
