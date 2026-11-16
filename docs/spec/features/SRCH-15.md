---
id: SRCH-15
title: Recent files when query empty
area: Root search
priority: P1
phase: 2
status: in-review
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: []
raycast_tier: Free
---

# SRCH-15 — Recent files when query empty

## Raycast behaviour (parity target)
Recently used files appear when empty.

## Our spec
Same (from our own open history + Windows Recent folder).

## Windows API / hook
FOLDERID_Recent (.lnk files)

## Rust crates
lnk

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [x] tests/ranking.toml stays green
- [x] lab/scenarios/srch-15.toml passes
- [x] ui-lint clean
- [x] keystroke→results within Perf Budgets

## Notes
- Worker (feat/srch-p2-tools): implemented `crates/zug-search/src/recent.rs`
  + `file_opens` table in `crates/zug-search/src/store.rs`
  (`record_file_open` upsert, `recent_files` newest-first) — own open
  history in SQLite; Windows Recent folder reader (`%APPDATA%\Microsoft\
  Windows\Recent`) listing `*.lnk` from an injected directory and
  extracting targets with a pure best-effort MS-SHLLINK scan
  (`parse_lnk_target`); `merge_recent` (store wins, normalized-path
  dedupe), `recent_items_for_query` empty-query gate. Evidence: unit tests
  `file_opens_round_trip_newest_first`, `merge_prefers_store_dedupes_and_caps`,
  `empty_query_gate_and_items`, `recent_dir_uses_injected_env`,
  `lnk_parser_extracts_target_or_falls_back`,
  `read_recent_folder_from_injected_dir`; `cargo xtask lab --filter srch-15`
  passed on live `apps:realistic-pc`; `cargo xtask check` green (see
  worker_done report). Spec issue: spec says crate `lnk`, but `lnk` is not
  in `crates/zug-search/Cargo.toml` and adding deps was out of bounds;
  no new crates were added — link targets are recovered by a pure scan
  with link-stem fallback instead.
- Follow-up (LauncherView wiring, out of owned paths): append the
  `recent_items_for_query` rows under the empty-query suggestions.
