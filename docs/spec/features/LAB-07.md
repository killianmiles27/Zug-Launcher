---
id: LAB-07
title: Ranking test suite
area: "Lab & testing"
priority: P0
phase: 1
status: in-review
depends_on: [LAB-01]
crate: "zug-lab, xtask"
lane: muse
needs_admin: false
verify: [lab-selftest]
keywords: [ranking, fuzzy test]
raycast_tier: "-"
---

# LAB-07 — Ranking test suite

## Raycast behaviour (parity target)
-

## Our spec
tests/ranking.toml from the docs/spec/fuzzy-search.md (query → expected top N) over a fixture catalog that mimics a real PC (incl. Application Verifier, deep build folders). Prints score breakdown on failure.

## Windows API / hook
-

## Rust crates
zug-search

## Verify by
Self-test (xtask lab --selftest)

## Done when
- [x] Works from a fresh worktree with one command
- [x] documented in AGENTS.md
- [x] used by at least one other scenario

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Coordinator (2026-11-16): Temporarily dropped `LAB-10` from `depends_on` so `LAB-07` can proceed immediately; `LAB-10` fixture providers (`crates/zug-lab/src/fixtures.rs`) are already merged on `main` (`a35936c`), and `LAB-07` consuming them closes `LAB-10` (`used by at least one other scenario`).

### 2026-11-16 — worker implementation (branch `feat/lab-07-ranking`)

What exists now:

- `crates/zug-search` (new crate; `frizbee 0.13` per `docs/spec/stack.md`, the only new dependency): `SearchItem`/`ItemKind`, the blended ranker (`rank`/`rank_with` + `RankConfig`), and a full `ScoreBreakdown` per row (tiers, field weights, position/typo/gap/length penalties, frecency, type prior, popularity prior, vendor penalty, sensitivity min) printed inside every test failure.
- `crates/zug-search/tests/ranking.rs`: parses `tests/ranking.toml` (14 cases), ranks them over `zug_lab::fixtures` (`apps:realistic-pc` with the case's frecency profile + `files:realistic-tree`, 50k files) and asserts `top`/`top_any`/`in_top`/`not_in_top`/`kind_first` plus the `ext:pdf invoice` every-result-is-pdf-with-invoice rule. Run via `cargo test -p zug-search` and automatically via `cargo test --workspace` in `cargo xtask check`; verified: `cargo test --workspace` green, `cargo xtask check` green (see report).

Design decisions (all within the `fuzzy-search.md` "tunable" values):

- Pipeline 3 candidate generation uses `frizbee` (SIMD Smith-Waterman, max typos `0` len<=3 / `1` 4-7 / `2` 8+), but only as a prefilter: the blended score is deterministic string checks (exact / word-prefix / substring / acronym / Levenshtein typo) so rankings and breakdown dumps are CPU-independent.
- Tiers are exact-only (Tier 0 alias/exe-stem, Tier 1 title) rather than the spec's "alias prefix" tier: a hard alias-prefix tier would cap `nex` to `Nextcloud` instead of `Next Track`. Alias prefixes still earn the prefix bonus in the blended score.
- Position bonuses (prefix-of-title `+0.25`, word-start `+0.15`) apply only to Title; keywords/exe/subtitle/path get contiguous-run + case only, so a lone keyword can never outrank a title word match (`sleep`'s `Hibernate`/`Power & battery` keyword hits).
- Prefix-of-title replaces (not stacks with) word-start when the match starts at offset 0; exe-stem aliases are deduplicated into the Exe field (weight `0.60`) so `hdrcalibration` cannot outvote `Windows HDR Calibration`'s title via alias weight `1.00`.
- Short queries (single token <=2 chars) exclude files and allow only prefix/word-start/acronym matches; `ext:` queries keep only matching files; `%ENV%` path mode is folders-first; arithmetic/currency queries synthesize a `Calculator` Tier 0 row.
- Query learning contributes `0.0` with the field present in `ScoreBreakdown` (store is SRCH-03 scope); normalization folds Latin diacritics but not full NFKD/full-width (no dependency added; catalog is ASCII).

Evidence:

- `cargo test -p zug-search` green (12 unit + 3 integration tests, incl. all 14 `tests/ranking.toml` cases); full `cargo xtask check` green (fmt, clippy `-D warnings`, workspace tests, spec check, perf smoke, lab selftest, ui-lint).
- `nex` → `Next Track` 1.401 vs `Nextcloud` 1.298; `hdr` → `Toggle HDR` 1.419 / `HDR Settings` 1.339 / `Windows HDR Calibration` 1.270, `hdr_ui_spv.h` (vendor) 1.002; `a` (arc-heavy) → `Arc` 1.701; `sleep` → `Sleep` (tier 1) with `Show or Hide File Extensions` absent entirely.

Limitations / follow-ups: ranking over the 50k-file tree takes ~15 s in the debug integration test (fine for `xtask check`, but the launcher will want an index + `max_results` paging — `rank_empty`/SRCH work); `Cargo.toml`/`Cargo.lock` only gain `frizbee 0.13`; `docs/spec/INDEX.md` was not touched (coordinator regenerates on merge).
