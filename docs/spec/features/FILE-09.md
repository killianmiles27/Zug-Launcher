---
id: FILE-09
title: Drag files out of launcher
area: File search
priority: P2
phase: 5
status: not-started
depends_on: [FILE-01, SRCH-01]
crate: zug-index (+ zug-indexer svc)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# FILE-09 — Drag files out of launcher

## Raycast behaviour (parity target)
-

## Our spec
Drag a result into Explorer/Discord/browser.

## Windows API / hook
DoDragDrop with IDataObject (CF_HDROP)

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/file-09.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
