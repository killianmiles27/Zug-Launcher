---
id: SRCH-09
title: Fallback commands
area: Root search
priority: P0
phase: 1
status: in-review
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: [web search, fallback]
raycast_tier: Free
---

# SRCH-09 — Fallback commands

## Raycast behaviour (parity target)
Shown when nothing matches; customizable list (search engines, Quicklinks/Snippets with arguments, Quick AI).

## Our spec
Same; also shown at bottom of non-empty results. Default: Ask AI, Google, Search Files, Everything-style path search.

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [x] tests/ranking.toml stays green
- [x] lab/scenarios/srch-09.toml passes
- [x] ui-lint clean
- [x] keystroke→results within Perf Budgets

## Notes
- Worker (feat/srch-07-hotkeys): `crates/zug-search/src/fallbacks.rs` —
  `FallbackKind` (AskAi / Google / SearchFiles / PathSearch with stable
  `fallback-*` ids), `FallbackConfig` (customizable ordered, enabled
  list; `Default` is the four spec defaults in order) and
  `build_fallbacks` (titles embed the verbatim trimmed query;
  blank queries yield no fallbacks). `append_fallbacks` replaces an
  empty `ranked` list with the fallbacks and tails a non-empty one;
  fallback `ScoreBreakdown`s are pinned low (tier 2, total 0.10) so a
  real catalog hit can never be outranked. `rank_with_fallbacks` is
  the single-entry glue (rank then tail).
- Evidence: 4 unit tests in `fallbacks.rs` incl.
  `defaults_are_ask_ai_google_search_files_path_in_order`,
  `empty_and_blank_queries_have_no_fallbacks`,
  `empty_matches_show_fallbacks_and_non_empty_tails_them` (hdr keeps
  Toggle HDR first with the path row last; nonsense yields exactly the
  4 fallbacks), `custom_list_reorders_and_can_disable_fallbacks`;
  all 79 lib tests + 3 integration tests green,
  `tests/ranking.toml` 14 cases green;
  `lab/scenarios/srch-09.toml` passes (`top=Toggle HDR` for `hdr`,
  lint clean, keystroke→results 3.835ms ≤ 8ms). Contact sheet:
  `target/lab/run-28668/contact-sheet.png`. `cargo xtask check` passed.
- Follow-up (coordinator, Batch 8 wiring): GPUI fallback-row rendering
  in `LauncherView` from `rank_with_fallbacks` (customize via
  `FallbackConfig::custom`); no `zug-app` changes here.
