---
id: LAB-05
title: Scenario runner + contact sheet
area: "Lab & testing"
priority: P0
phase: 1
status: not-started
depends_on: [LAB-02, LAB-03, LAB-04]
crate: "zug-lab, xtask"
lane: muse
needs_admin: false
verify: [lab-selftest]
keywords: [scenario, e2e]
raycast_tier: "-"
---

# LAB-05 — Scenario runner + contact sheet

## Raycast behaviour (parity target)
-

## Our spec
lab/scenarios/*.toml = steps (type, key, wait) + asserts (top result, row count, visible text, lint clean, perf). cargo xtask lab runs them, writes target/lab/<run>/report.md + every PNG + contact-sheet.png (all states in one grid, labeled) for one-glance visual review.

## Windows API / hook
-

## Rust crates
zug-lab, image

## Verify by
Self-test (xtask lab --selftest)

## Done when
- [ ] Works from a fresh worktree with one command
- [ ] documented in AGENTS.md
- [ ] used by at least one other scenario

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
