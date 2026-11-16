---
id: SRCH-10
title: Action Panel (Ctrl+K)
area: Root search
priority: P0
phase: 1
status: in-review
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: [actions]
raycast_tier: Free
---

# SRCH-10 — Action Panel (Ctrl+K)

## Raycast behaviour (parity target)
Contextual actions, filterable by typing, with shortcuts shown; Enter primary, Ctrl+Enter secondary, Ctrl+Shift+Enter tertiary.

## Our spec
Same visual; actions fuzzy-searchable; sub-menus; actions show their shortcut chips.

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [x] tests/ranking.toml stays green
- [x] lab/scenarios/srch-10.toml passes
- [x] ui-lint clean
- [x] keystroke→results within Perf Budgets

## Notes
- Worker (feat/srch-04-actions): `crates/zug-search/src/actions.rs` —
  `actions_for_item` builds per-`ItemKind` `ActionItem` trees (Primary `Enter`,
  Secondary `Ctrl+Enter`, Tertiary `Ctrl+Shift+Enter` via `ActionSlot::shortcut_label`;
  per-action `shortcut` overrides for `Ctrl+C` copy actions and `Ctrl+F` favorite
  toggling, the SRCH-04 chord), each panel with ≥1 sub-menu (Copy / Open With… /
  Convert To…), unique ids enforced by test. `rank_actions` filters through
  `rank()` (same tiers/weights/typo budget as root search; ids alias-matched so
  exact-id queries land Tier 0), definition order on empty query, full nodes
  re-looked-up by id so slot/chip/children survive filtering. `find_action`
  searches the tree. Every kind shares `toggle-favorite` (`Ctrl+F`).
- Evidence: 7 unit tests in `actions.rs` (chords/chips, per-kind completeness +
  id uniqueness, path context, empty-order, filter/typo/sub-menu recursion) green;
  `tests/ranking.toml` 14 cases green; `lab/scenarios/srch-10.toml` passes
  (`ctrl+k` → `view=actions`, `actions_open=true`, `top=Toggle HDR`, lint clean,
  keystroke→results 5.894ms ≤ 8ms). Contact sheet:
  `target/lab/run-25236/contact-sheet.png`. `cargo xtask check` passed.
- Follow-up (coordinator, Batch 8 wiring): GPUI Action Panel overlay in
  `LauncherView` rendering `actions_for_item` + `rank_actions` (filter
  `action.children` the same way when a sub-menu is open), dispatching on action
  ids as dry-runs in lab. No `zug-app` changes here.
- 2026-11-16 shell-wire worker (feat/shell-wire): the overlay is wired.
  On `actions_open`, `action_panel` builds the panel from
  `actions_for_item` + `rank_actions` (definition order, primary first)
  over the selected row (catalog lookup, `kind_for_tag` fallback for
  fixture rows), card = window width token × 0.48 (no span token exists)
  with double-painted `window_tint_compact` (no solid card token; 80%
  over 80% ≈ 96%, so list text stops bleeding), first row highlighted
  as the `Enter` target, sub-menus marked `›`. Evidence:
  `actions-view.png`, `target/lab/run-18816/` (re-run with the final
  paint). Filtering the panel by panel-typed text and dispatching on
  action ids stay follow-ups (no lab chord routes into the panel).
- Also wired in the same task: the live `CalcCard` (CALC-01..04) renders
  on `Calculator` rows (`calculator_card` re-derives `CalResult::to_card`
  per frame; `percent-query.png` shows `52% of 900 → 468` with
  `Enter to copy`/`Ctrl+Enter to paste` hints, `target/lab/run-21080/`),
  and calculator detection moved into `search::is_calculator_query`
  (won/zl/symbols + `5pm`/`time in`/`days until`, gated on engine
  success) because `crates/zug-search/**` is outside this task's owned
  paths — this closes CALC-04's documented follow-up; `calc-01..04`
  scenarios re-ran green in the same check.
