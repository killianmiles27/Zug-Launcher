---
id: LAB-08
title: Perf probe
area: "Lab & testing"
priority: P1
phase: 1
status: not-started
depends_on: [LAB-02]
crate: "zug-lab, xtask"
lane: muse
needs_admin: false
verify: [lab-selftest]
keywords: [perf, benchmark]
raycast_tier: "-"
---

# LAB-08 — Perf probe

## Raycast behaviour (parity target)
-

## Our spec
zugctl perf --json: hotkey→present, keystroke→results, frame times, RSS per process. xtask perf fails when docs/spec/perf-budgets.toml numbers are exceeded.

## Windows API / hook
QueryPerformanceCounter; GetProcessMemoryInfo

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
