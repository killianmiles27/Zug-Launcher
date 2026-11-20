---
id: FILE-04
title: Query syntax filters
area: File search
priority: P1
phase: 2
status: done
depends_on: [FILE-01, SRCH-01]
crate: zug-index (+ zug-indexer svc)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [filter, extension]
raycast_tier: Free
---

# FILE-04 — Query syntax filters

## Raycast behaviour (parity target)
Not documented.

## Our spec
ext:pdf  kind:image|video|doc|folder  in:~\Work  modified:<7d  size:>100mb  path fuzzy across segments ('algo hw pdf' → ~/algorithms/homework.pdf). Quoted = exact.

## Windows API / hook
-

## Rust crates
frizbee

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/file-04.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
- Worker: syntax filters in `crates/zug-index/src/query.rs` (`parse_query` -> `FileQuery { ext, kind, in_path, modified, size, exact, tokens }`; `KindFilter` image/video/doc/folder+file/audio, `SizeFilter` with kb/mb/gb/b, `ModifiedFilter` `<7d`/`>30d`/`today`/`week`, `expand_home` for `in:~`, quoted exact, `path_fuzzy_segments` with frizbee gate + ordered-subsequence for `algo hw pdf` -> `algorithms/homework.pdf`). Unknown `key:` prefixes stay as tokens. Proven by `query::tests` (`ext_and_kind_filters_are_structured`, `in_modified_and_size_filters`, `quoted_exact_and_path_fuzzy_across_segments`, `size_and_modified_parsers_cover_units`, `rank_entries_applies_filters_and_down_ranks_vendor_depth`). Lab half: `srch-file-04` (`ext:pdf invoice` echoes, visible, lint clean, ~0.3 ms; no `top` — lab catalog has no file rows). Contact sheet: `target/lab/run-26640/contact-sheet.png` (coordinator review). Perf: `xtask perf` p95 0.017 ms — no regression. Deps: `frizbee` 0.13 only (pre-wired).

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
