---
id: APP-09
title: "Smart app names & synonyms"
area: Applications
priority: P0
phase: 1
status: not-started
depends_on: [SRCH-01]
crate: zug-apps
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# APP-09 — Smart app names & synonyms

## Raycast behaviour (parity target)
Mac only: alternate names/Spotlight keywords. Windows: titles only.

## Our spec
Index exe name, AUMID, publisher, file description, acronym, and a synonym table: 'word'→Microsoft Word, 'terminal'/'cmd'/'wt'→Windows Terminal, 'explorer'/'files', 'calc', 'settings', 'paint', 'vs'/'vsc'/'code'→VS Code.

## Windows API / hook
GetFileVersionInfoW (FileDescription, CompanyName)

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/app-09.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
