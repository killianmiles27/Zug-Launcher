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
