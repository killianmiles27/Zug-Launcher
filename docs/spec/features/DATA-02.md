---
id: DATA-02
title: Sync via folder (OneDrive/Dropbox/git)
area: "Data & sync"
priority: P2
phase: 5
status: not-started
depends_on: [CORE-22]
crate: zug-config
lane: muse
needs_admin: false
verify: [unit, lab-scenario]
keywords: [sync, backup]
raycast_tier: Pro
---

# DATA-02 — Sync via folder (OneDrive/Dropbox/git)

## Raycast behaviour (parity target)
Cloud Sync (Pro) across Mac/Windows/iOS.

## Our spec
Point config dir at any synced folder; conflict-safe (per-item files, last-write wins with backup). No account.

## Windows API / hook
-

## Rust crates
-

## Verify by
Unit + lab scenario

## Done when
- [ ] lab/scenarios/data-02.toml passes and behaviour matches 'Our spec'

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
