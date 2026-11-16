---
id: CLIP-07
title: Paste sequentially
area: Clipboard history
priority: P2
phase: 2
status: in-review
depends_on: [CLIP-01]
crate: zug-clip
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# CLIP-07 — Paste sequentially

## Raycast behaviour (parity target)
Pastes items one by one; timeout 30s/1m/3m; Reset Paste Sequence.

## Our spec
Same.

## Windows API / hook
-

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/clip-07.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Worker (muse/muse-ember-1.0:max), branch feat/clip-04-view:
- Implemented crates/zug-clip/src/sequence.rs: PasteSequence (queue + cursor, peek/remaining), SequenceTimeout 30s|1m|3m with is_expired/next/reset (Reset Paste Sequence), FakeClock seams (is_expired_with_clock/next_with_clock) for deterministic lab expiry.
- Evidence: `cargo xtask lab --filter clip-07` → target/lab/run-3356/contact-sheet.png, lint=clean; `cargo xtask check` green (sequence::tests in-order paste + expiry clears queue + reset + FakeClock determinism at 179s/180s boundary). Shell chrome unchanged (paste wiring is zug-app's surface).
- Spec issue: none.
<!-- worker/coordinator notes, decisions, follow-ups -->
