---
id: LAB-09
title: Dry-run side effects
area: "Lab & testing"
priority: P0
phase: 1
status: not-started
depends_on: [LAB-01]
crate: "zug-lab, xtask"
lane: muse
needs_admin: false
verify: [lab-selftest]
keywords: [dry run, safe testing]
raycast_tier: "-"
---

# LAB-09 — Dry-run side effects

## Raycast behaviour (parity target)
-

## Our spec
ZUG_DRY_RUN=1 (always on in lab): system commands, window moves, input injection, registry writes, process kills log the exact intended Win32 call to the lab log instead of executing. Agents assert on the log.

## Windows API / hook
-

## Rust crates
zug-platform

## Verify by
Self-test (xtask lab --selftest)

## Done when
- [ ] Works from a fresh worktree with one command
- [ ] documented in AGENTS.md
- [ ] used by at least one other scenario

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
