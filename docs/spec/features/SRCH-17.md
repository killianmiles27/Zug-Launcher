---
id: SRCH-17
title: Browse folders inline (Tab / Shift+Tab)
area: Root search
priority: P1
phase: 2
status: in-review
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: [path, folder]
raycast_tier: Free
---

# SRCH-17 — Browse folders inline (Tab / Shift+Tab)

## Raycast behaviour (parity target)
Typing a path offers Open in File Explorer; Shift+Tab goes to parent dir.

## Our spec
Typing a path (C:\, ~\, %appdata%) turns root search into a folder browser with fuzzy filtering; Shift+Tab parent; Ctrl+Shift+P sort.

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [x] tests/ranking.toml stays green
- [x] lab/scenarios/srch-17.toml passes
- [x] ui-lint clean
- [x] keystroke→results within Perf Budgets

## Notes
- Worker (feat/srch-p2-tools): implemented `crates/zug-search/src/folder_browser.rs`
  — `parse_path_query` (`C:\`, `~\`, `%APPDATA%`, UNC; last segment is
  the fuzzy filter), `expand_path` on injected home/env, `FolderBrowser`
  with `visible_entries` (fuzzy filter, dirs-first, sort by Name/Modified/
  Size), `on_shift_tab` (parent browser; roots stay put) and
  `on_sort_toggle` (`Ctrl+Shift+P`: Name -> Modified -> Size -> Name),
  plus `list_dir` disk reader. Evidence: unit tests
  `path_forms_detect_and_split`, `expand_uses_injected_home_and_env`,
  `parent_math_and_shift_tab`, `sort_toggle_cycles_and_orders`,
  `fuzzy_filter_and_items`, `list_dir_reads_an_injected_temp_dir` (all on
  injected fixture trees); `cargo xtask lab --filter srch-17` passed on
  live `apps:realistic-pc`; `cargo xtask check` green (see worker_done report).
  Design decision: directories sort before files under every sort mode
  so parents always lead; the fuzzy filter is deterministic prefix-then-
  substring (no typo budget in the browser).
- Follow-up (LauncherView wiring, out of owned paths): route path queries
  to `FolderBrowser::search_items`, `Shift+Tab` to `on_shift_tab` and
  `Ctrl+Shift+P` to `on_sort_toggle`.
