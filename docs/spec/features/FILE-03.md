---
id: FILE-03
title: Files in root search
area: File search
priority: P0
phase: 2
status: not-started
depends_on: [FILE-01, SRCH-01]
crate: zug-index (+ zug-indexer svc)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# FILE-03 — Files in root search

## Raycast behaviour (parity target)
Toggle 'Include Files in Root Search'; files section below results.

## Our spec
Same, but files only rank above commands when query ≥4 chars or contains '.' or '\'. Down-rank deep build/vendor/cache paths (fixes noisy 'hdr' results).

## Windows API / hook
-

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/file-03.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
