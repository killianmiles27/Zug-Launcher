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
