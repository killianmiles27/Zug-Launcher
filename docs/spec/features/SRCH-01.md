---
id: SRCH-01
title: Unified fuzzy root search
area: Root search
priority: P0
phase: 1
status: in-review
depends_on: [CORE-03, LAB-07]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: [search]
raycast_tier: Free
---

# SRCH-01 — Unified fuzzy root search

## Raycast behaviour (parity target)
Searches apps, commands, files, quicklinks, snippets, AI commands, scripts, settings, Windows Settings, URLs, colors, calculator.

## Our spec
Same sources + window titles, browser tabs, clipboard (opt-in). See 'Fuzzy Search' tab for full algorithm. Results sectioned; each row shows type tag on the right ('Command', 'Application', 'Windows Settings').

## Windows API / hook
-

## Rust crates
frizbee, nucleo-matcher (fallback)

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [x] tests/ranking.toml stays green
- [x] lab/scenarios/srch-01.toml passes
- [x] ui-lint clean
- [x] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

### 2026-11-16 — worker implementation (branch `feat/srch-01-root`)

**What was built.** Unified root search end to end. `crates/zug-search/src/sections.rs` (new) adds `[sections]`: group-into-section + flatten + `MAX_DISPLAY_ROWS`, and `ItemKind::{type_tag,section_id,section_title}` gives `Command` / `Application` / `Windows Settings` / `File` / `Folder` / `Calculator` tags and `Commands` / `Applications` / `Windows Settings` headers. `crates/zug-app/src/search.rs` (new) builds the catalog from `apps:realistic-pc` plus Quick AI + Clipboard History built-ins, ranks with `rank`, truncates to 6, groups by kind (top row preserved) and returns `SearchResults`. `crates/zug-lab/src/state.rs` gains only `SearchResults` / `SearchEvaluator` / `set_search_evaluator` / `has_search_evaluator` / `version` and `evaluated_parts` routing: unset, snapshots are byte-identical fixtures (single `Commands` section, same rows/scores). `LauncherView` (lib.rs) renders the token shell — 56 px search bar (logo, query/placeholder, `Quick AI  Tab`), dividers, section headers + 40 px rows (`accent_soft` selected, 20 px badge, title/subtitle, `tag_bg` pill), 40 px footer (toast/`Ready`, `↵ | Actions Ctrl K`) — from the lab snapshot when present, else the unified empty catalog; closed renders bare glass like the closed dump. Lab installs the evaluator for `srch-*` names only (below); the version-poller in `lab.rs` calls `window.refresh()` on mutation and the view re-snapshots only on version change, so idle frames never re-rank. `layout_for` still delegates to `build_layout`, so pipe and app dumps cannot drift.

**Decision: legacy parity is kept by install scope, not by search.** Installing the evaluator on every lab instance would break `lab-05-smoke.toml` (`row_count = 1` for `hdr`: unified catalog returns 3 rows — Toggle HDR, HDR Settings, Windows HDR Calibration) and the `core-*` scenarios, and would slow the ephemeral perf probe. So `should_install_unified_search` gates on the `srch-` prefix: SRCH-01 proves unified search visually and by asserts, all other labs keep exact fixture parity (`lab-05-smoke` selftest still asserts `row_count = 1`). **Follow-up (coordinator):** migrate `lab-05-smoke`, `core-04`, `core-08`, `core-16` to unified expectations (e.g. `row_count = 3`, top Toggle HDR, `contains` HDR Settings), then widen the gate to every lab name. Second follow-up: `zug_lab::layout::build_layout` projects only the first section header, so multi-section snapshots show all rows but one header in the dump while the view renders every header; a LAB-04 multi-header dump would make the two identical. File-tree/file rows (`ext:`/`%ENV%`) are ranked by `zug-search` (suite green) but not yet in the live 315-item catalog — the File/Folder tags + sections exist for when the indexer lands.

**Evidence.** `tests/ranking.toml` green (`cargo test -p zug-search`: 3 passed, incl. all 14 cases). `lab/scenarios/srch-01.toml` passes: `top Toggle HDR`, `query hdr`, `selection 1`, `visible true`, lint clean (9 rules, 25 nodes), keystroke p95 7.75 ms ≤ 8 ms (debug). Shots `empty-recents` / `hdr-query` / `selection-moved` show elapsed-then-settled frames (`sleep_ms` lets the presented frame catch up; immediate shots capture the stale bare window). Visual: `target/lab/run-23848/contact-sheet.png` reviewed §4.4 against `docs/reference/raycast-01.png` + `design-tokens.toml` — same proportions, 56/40/40 rhythm, `Quick AI  Tab` hint, footer shape, blue (`#4C8DFF`/`accent_soft`)/navy instead of Raycast red/black, no truncation/overlap, icon badges on every row. `cargo xtask check` passed (last run: `single-instance 30 / concurrent 15 / lab-02 45 / lab-08 22 / lab-04 19 / lab-03 21 / lab-05 17` checks, ui-lint clean 40 nodes; one earlier run flaked once at `perf` timing, green on two re-runs). Perf: `cargo xtask perf --smoke` keystroke 0.015 ms ≤ 8 ms, hotkey 0.025 ms ≤ 16 ms (RAM/cold-start debug warnings only, as before). New deps: none (reuses `frizbee` 0.13 already in the tree).
