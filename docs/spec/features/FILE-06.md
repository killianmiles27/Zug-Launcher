---
id: FILE-06
title: Content search
area: File search
priority: P2
phase: 5
status: not-started
depends_on: [FILE-01, SRCH-01]
crate: zug-index (+ zug-indexer svc)
lane: terra
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [full text, grep]
raycast_tier: Free
---

# FILE-06 — Content search

## Raycast behaviour (parity target)
Uses Windows Search index.

## Our spec
Option A: query Windows Search (SystemIndex via OLE DB). Option B: own tantivy index for selected folders (code/notes).

## Windows API / hook
ISearchQueryHelper + OLE DB 'Search.CollatorDSO'

## Rust crates
tantivy

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/file-06.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
