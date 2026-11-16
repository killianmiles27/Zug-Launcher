---
id: LAB-04
title: Layout dump + UI lint
area: "Lab & testing"
priority: P0
phase: 1
status: not-started
depends_on: [LAB-02]
crate: "zug-lab, xtask"
lane: muse
needs_admin: false
verify: [lab-selftest]
keywords: [lint, layout]
raycast_tier: "-"
---

# LAB-04 — Layout dump + UI lint

## Raycast behaviour (parity target)
-

## Our spec
zugctl layout --json dumps element tree (role, bounds, text, font, color, truncated?, clipped?). xtask ui-lint fails on: text truncated where not allowed, overlapping siblings, off-4px-grid spacing, contrast < 4.5:1 (text) / 3:1 (icons), misaligned row baselines, empty icon slots, hit targets < 24px, content outside window.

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
