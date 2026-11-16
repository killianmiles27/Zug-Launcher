---
id: SRCH-02
title: Ranking with learned frecency per query
area: Root search
priority: P0
phase: 1
status: not-started
depends_on: [SRCH-01]
crate: zug-search
lane: hydrogen-design
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: []
raycast_tier: Free
---

# SRCH-02 — Ranking with learned frecency per query

## Raycast behaviour (parity target)
Order: exact alias > alias prefix > title fuzzy score > subtitle/keyword > frecency. Learns per query/prefix; 'Reset Ranking' action.

## Our spec
One blended score (match quality × field weight + frecency + query-learning), but hard tiers for exact alias / exact title. Single-char queries rank mostly by frecency + popularity prior (fixes Raycast showing 'Application Verifier (WOW)' for 'a').

## Windows API / hook
-

## Rust crates
rusqlite

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [ ] tests/ranking.toml stays green
- [ ] lab/scenarios/srch-02.toml passes
- [ ] ui-lint clean
- [ ] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Coordinator design (`hydrogen-design`, 2026-11-16):
  - Persist per-item frecency (`0.5^(age_days/7)`, 7-day half-life, capped at `0.35`) and `(query_prefix -> item_id)` pick counts (up to `0.50`, 30-day half-life decay) in SQLite WAL (`rusqlite` bundled per `docs/spec/stack.md`) inside `zug-search::store` (isolated to `%LOCALAPPDATA%\ZugLab\<name>` in lab mode; in-memory `Connection::open_in_memory()` supported for unit tests).
  - Record launches for every non-empty prefix up to the full typed query (`"t"`, `"te"`, etc. when picking `X` on `"te"`), expose `'Reset Ranking'` per-item & global reset, and inject current `now_epoch_secs` (`FakeClock` in lab, never wall time in tests).
  - Keep hard rerank tiers intact (`Tier 0` exact alias > `Tier 1` exact title / alias prefix > `Tier 2` blended score), ensure single-char queries rank mostly by frecency + query learning + popularity prior (keeping obscure tools like `Application Verifier (WOW)` below `Arc` for `"a"`), and keep all 14 `tests/ranking.toml` cases green.
