---
id: LAB-06
title: Golden screenshot diffs
area: "Lab & testing"
priority: P1
phase: 1
status: not-started
depends_on: [LAB-03]
crate: "zug-lab, xtask"
lane: muse
needs_admin: false
verify: [lab-selftest]
keywords: [golden, snapshot]
raycast_tier: "-"
---

# LAB-06 — Golden screenshot diffs

## Raycast behaviour (parity target)
-

## Our spec
lab/golden/*.png compared with perceptual diff; failing diffs saved as side-by-side + heatmap PNG. Only the coordinator runs --bless.

## Windows API / hook
-

## Rust crates
image-compare or dssim-core

## Verify by
Self-test (xtask lab --selftest)

## Done when
- [ ] Works from a fresh worktree with one command
- [ ] documented in AGENTS.md
- [ ] used by at least one other scenario

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
