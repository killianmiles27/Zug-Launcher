---
id: LAB-07
title: Ranking test suite
area: "Lab & testing"
priority: P0
phase: 1
status: not-started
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
- [ ] Works from a fresh worktree with one command
- [ ] documented in AGENTS.md
- [ ] used by at least one other scenario

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Coordinator (2026-11-16): Temporarily dropped `LAB-10` from `depends_on` so `LAB-07` can proceed immediately; `LAB-10` fixture providers (`crates/zug-lab/src/fixtures.rs`) are already merged on `main` (`a35936c`), and `LAB-07` consuming them closes `LAB-10` (`used by at least one other scenario`).
