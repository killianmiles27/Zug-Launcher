---
id: LAB-10
title: Fixture providers
area: "Lab & testing"
priority: P0
phase: 1
status: not-started
depends_on: [LAB-01]
crate: "zug-lab, xtask"
lane: muse
needs_admin: false
verify: [lab-selftest]
keywords: [fixtures, mocks]
raycast_tier: "-"
---

# LAB-10 — Fixture providers

## Raycast behaviour (parity target)
-

## Our spec
Lab swaps real sources for fixtures: fake app list (~300 real-world names), fake file tree (~50k paths), fake clipboard history, fake windows list, fake clock, fake AI provider that streams canned markdown. Real-source integration tested separately on Windows.

## Windows API / hook
-

## Rust crates
zug-lab

## Verify by
Self-test (xtask lab --selftest)

## Done when
- [ ] Works from a fresh worktree with one command
- [ ] documented in AGENTS.md
- [ ] used by at least one other scenario

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
