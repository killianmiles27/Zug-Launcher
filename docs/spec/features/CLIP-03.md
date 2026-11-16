---
id: CLIP-03
title: Encrypted local storage
area: Clipboard history
priority: P1
phase: 2
status: not-started
depends_on: [CLIP-01]
crate: zug-clip
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Pro
---

# CLIP-03 — Encrypted local storage

## Raycast behaviour (parity target)
Local storage; retention 1d–3mo free, 6mo/1y/unlimited Pro.

## Our spec
SQLite + blobs on disk, encrypted with DPAPI user key. All retention options free incl. unlimited.

## Windows API / hook
CryptProtectData (DPAPI)

## Rust crates
rusqlite, windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/clip-03.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
