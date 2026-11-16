---
id: LAB-02
title: zugctl automation pipe
area: "Lab & testing"
priority: P0
phase: 1
status: not-started
depends_on: [LAB-01]
crate: "zug-lab, xtask"
lane: muse
needs_admin: false
verify: [lab-selftest]
keywords: [automation, zugctl]
raycast_tier: "-"
---

# LAB-02 — zugctl automation pipe

## Raycast behaviour (parity target)
-

## Our spec
Named-pipe JSON-RPC + zugctl CLI: open, close, type, key, select, action, state --json (query, selection, sections, rows with scores), wait --idle, logs. Everything a person can do with the keyboard, an agent can do with zugctl.

## Windows API / hook
CreateNamedPipeW (ACL: current user)

## Rust crates
zug-lab, serde_json, clap

## Verify by
Self-test (xtask lab --selftest)

## Done when
- [ ] Works from a fresh worktree with one command
- [ ] documented in AGENTS.md
- [ ] used by at least one other scenario

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
