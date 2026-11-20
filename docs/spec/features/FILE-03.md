---
id: FILE-03
title: Files in root search
area: File search
priority: P0
phase: 2
status: done
depends_on: [FILE-01, SRCH-01]
crate: zug-index (+ zug-indexer svc)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# FILE-03 — Files in root search

## Raycast behaviour (parity target)
Toggle 'Include Files in Root Search'; files section below results.

## Our spec
Same, but files only rank above commands when query ≥4 chars or contains '.' or '\'. Down-rank deep build/vendor/cache paths (fixes noisy 'hdr' results).

## Windows API / hook
-

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/file-03.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
- Worker: toggle + ranking gate in `crates/zug-index/src/root_rank.rs` (`RootSearchConfig { include_files_in_root }`, `files_above_commands` = len>=4 or '.'/'\\'/'/', `depth_penalty` = -0.20 vendor + depth beyond 4). Also wired into `query::rank_entries` + `search::search_files` (score += depth_penalty). Proven by `root_rank::tests` (`short_queries_never_put_files_above_commands`, `deep_build_paths_rank_below_shallow_copies`, `toggle_off_hides_the_files_section_entirely`) + `query::tests::rank_entries_applies_filters_and_down_ranks_vendor_depth`. Lab half: `srch-file-03` (`hdr` -> `Toggle HDR`, lint clean, ~5.8 ms). Contact sheet: `target/lab/run-26640/contact-sheet.png` (coordinator review). Perf: same `xtask perf` p95 0.017 ms — no regression. No new deps.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
