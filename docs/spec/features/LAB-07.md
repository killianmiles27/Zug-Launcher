---
id: LAB-07
title: Ranking test suite
area: "Lab & testing"
priority: P0
phase: 1
status: not-started
depends_on: [LAB-01, LAB-10]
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
