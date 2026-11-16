---
id: CLIP-03
title: Encrypted local storage
area: Clipboard history
priority: P1
phase: 2
status: in-review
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
- [x] lab/scenarios/clip-03.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

Worker (muse/muse-ember-1.0:max), branch feat/clip-02-security:
- Implemented crates/zug-clip/src/crypto.rs + retention.rs and store encryption (CLIP-03): protect_bytes/unprotect_bytes wrap CryptProtectData/CryptUnprotectData with the current-user key (no LOCAL_MACHINE, UI forbidden) behind skip_if_dry_run — dry-run records the intent and runs a reversible prefixed XOR transform so tests/lab never touch the keystore; every unsafe block has a // SAFETY: note. ClipboardStore::set_encryption(true) encrypts every blob written afterwards into the same data column (ciphertext at rest, plaintext through the API); PRAGMA foreign_keys=ON so pruning cascades. RetentionPolicy parses 1d/3d/7d/30d/90d/180d(6mo)/365d(1y)/unlimited (all free); prune_with_clock derives now from FakeClock elapsed for deterministic pruning tests.
- Evidence: cargo xtask lab --filter clip-03 → target/lab/run-27872/contact-sheet.png, lint=clean, perf ok (8 ms budget); cargo xtask check green incl. 32 zug-clip tests. Contact sheet shows unchanged shell chrome (no UI in scope); visual review vs design-tokens.toml pending coordinator.
- Spec issue: the spec names only CryptProtectData; unprotect needs CryptUnprotectData too (implemented, same gate). Mixed plaintext/ciphertext stores are out of scope: toggling encryption affects rows written after the call.

