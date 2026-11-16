---
id: SRCH-04
title: Favorites section
area: Root search
priority: P0
phase: 1
status: in-review
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: [pin, favourite]
raycast_tier: Free
---

# SRCH-04 — Favorites section

## Raycast behaviour (parity target)
Favorites shown at top when search is empty; Ctrl+F add; Ctrl+Shift+↑/↓ reorder.

## Our spec
Same + favorites also appear as icon strip in compact mode.

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [x] tests/ranking.toml stays green
- [x] lab/scenarios/srch-04.toml passes
- [x] ui-lint clean
- [x] keystroke→results within Perf Budgets

## Notes
- Worker (feat/srch-04-actions): `crates/zug-search/src/favorites.rs` —
  `FavoriteManager` (ordered, deduped, trimmed, capped at `MAX_FAVORITES=9`
  for the Ctrl+1..9 slots, matching `zug-app::window_mode::MAX_FAVORITES`),
  `move_up`/`move_down`/`move_by`/`move_to` for Ctrl+Shift+↑/↓ (clamped),
  `favorite_for_shortcut`/`shortcut_for`, `compact_strip` (`FavoriteSlot` with
  `Ctrl+digit`) for the `window_mode` icon strip, `export_ids`/`from_ids`
  for settings persistence, `split_favorites` + `favorites_sections`
  projecting best-first scored rows into a leading `Favorites` section.
  Decisions: full list *refuses* new pins (no silent eviction — `add`/
  `toggle` return `false`); stale ids age out of views without crashing.
- Evidence: 11 unit tests in `favorites.rs` (toggle/dedup/cap/reorder/
  shortcuts/strip/split/sections) green; `tests/ranking.toml` 14 cases green
  (`ranking_toml_cases_pass`); `lab/scenarios/srch-04.toml` passes (Ctrl+F
  routes as `event=key/ctrl+f`, `top=Toggle HDR` for `hdr`, lint clean,
  keystroke→results 5.547ms ≤ 8ms). Contact sheet:
  `target/lab/run-17544/contact-sheet.png` (existing root shell, verified vs
  `docs/reference/raycast-01.png` scale). `cargo xtask check` passed
  (perf smoke warnings for debug-build idle RAM/cold start only, pre-existing).
- Follow-up (coordinator, Batch 8 wiring): render the `Favorites` section
  (`favorites_sections`) and wire Ctrl+F toggle + Ctrl+Shift+↑/↓ + compact
  strip (`compact_strip` → `window_mode::favorites_strip`) into `LauncherView`;
  this module is the model only, no `zug-app` changes here.
- 2026-11-16 shell-wire worker (feat/shell-wire): the wiring is done.
  `search.rs` owns the process-wide `FavoriteManager`; `LauncherView`
  toggles the selected row on `Ctrl+F` (guarded by
  `has_search_evaluator`, so fixture labs/selftests never re-register
  the evaluator) and re-registers it, so the next snapshot carries the
  `Favorites` section. Two evaluator rules: injection pulls pinned
  favorites that ranked below budget back in, and split-before-truncate
  keeps them inside the 6-row budget (SRCH-04: empty query always shows
  them). The view renders the `Favorites` header from the manager ids
  (rows keep their kind tags), and `favorite_ids()` feeds the compact
  strip (`Toggle HDR Ctrl+1` verified on a manual `compact_mode=true`
  lab instance, `target/lab-manual/cmp4-compact.png`). Ctrl+Shift+↑/↓
  reordering stays a follow-up: no lab chord exists for it and
  `FavoriteManager` is only reachable through the evaluator.
  Evidence: `srch-04.toml` (ctrl+f at `hdr`, `faved-hdr.png`,
  `target/lab/run-2464/`), `search::tests::favorites_split_out_front_
  after_toggle` (empty-query + below-budget pins).
