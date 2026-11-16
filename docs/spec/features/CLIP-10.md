---
id: CLIP-10
title: QR code extraction
area: Clipboard history
priority: P2
phase: 2
status: in-review
depends_on: [CLIP-01]
crate: zug-clip
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [qr]
raycast_tier: Free
---

# CLIP-10 — QR code extraction

## Raycast behaviour (parity target)
Extract text/links from QR codes.

## Our spec
Same.

## Windows API / hook
-

## Rust crates
rqrr

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/clip-10.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Worker (muse/muse-ember-1.0:max), branch feat/clip-04-view:
- Implemented crates/zug-clip/src/qr.rs: rqrr 0.8 + image over PNG/CF_DIBV5 blobs, DecodedQr with is_link + host. DIBV5 blobs the image crate cannot decode yield no codes (documented).
- Evidence: `cargo xtask lab --filter clip-10` → target/lab/run-27448/contact-sheet.png, lint=clean; `cargo xtask check` green (qr::tests: renders rqrr's published 21×21 matrix (rqrr-0.8.0 test data, MIT) to PNG and decodes the genuine symbol → ["rqrr"], plus link/text classification and non-QR/undecodable empty).
- Spec issue: none.
<!-- worker/coordinator notes, decisions, follow-ups -->
