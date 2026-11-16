---
id: FILE-05
title: Ignore rules (.gitignore / .zugignore)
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

# FILE-05 — Ignore rules (.gitignore / .zugignore)

## Raycast behaviour (parity target)
Respects .gitignore/.ignore/.rayignore; dev caches excluded; ignore patterns setting.

## Our spec
Same with .zugignore; default excludes node_modules, target, .venv, .cargo, AppData\Local\Temp, $Recycle.Bin.

## Windows API / hook
-

## Rust crates
ignore, globset

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/file-05.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
