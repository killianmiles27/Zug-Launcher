---
id: FILE-10
title: "Index scopes & removable drives"
area: File search
priority: P1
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

# FILE-10 — Index scopes & removable drives

## Raycast behaviour (parity target)
Search scopes, network/removable toggle, keep files of removed volumes, auto-excluded churn dirs.

## Our spec
Same.

## Windows API / hook
GetLogicalDrives, GetDriveTypeW, WM_DEVICECHANGE

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/file-10.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
