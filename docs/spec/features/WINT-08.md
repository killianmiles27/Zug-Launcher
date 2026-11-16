---
id: WINT-08
title: "Screenshots search (OCR'd)"
area: Windows integration
priority: P2
phase: 5
status: not-started
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [screenshot]
raycast_tier: Free
---

# WINT-08 — Screenshots search (OCR'd)

## Raycast behaviour (parity target)
Search Screenshots (indexed, OCR).

## Our spec
Index Pictures\Screenshots + Snipping Tool folder; OCR text searchable.

## Windows API / hook
Windows.Media.Ocr

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/wint-08.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
