---
id: LAB-01
title: Lab mode instance (--lab)
area: "Lab & testing"
priority: P0
phase: 1
status: not-started
depends_on: []
crate: "zug-lab, xtask"
lane: muse
needs_admin: false
verify: [lab-selftest]
keywords: [lab, test mode]
raycast_tier: "-"
---

# LAB-01 — Lab mode instance (--lab)

## Raycast behaviour (parity target)
-

## Our spec
zug.exe --lab <name>: isolated config/data dir (%LOCALAPPDATA%\ZugLab\<name>), own pipe name, NO global hotkeys, NO keyboard hooks, window never steals focus, fixed 100% scale, bundled fonts, animations stepped by a fake clock. Many lab instances can run at once (one per worktree).

## Windows API / hook
No RegisterHotKey/SetWindowsHookEx in lab; WS_EX_NOACTIVATE window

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
