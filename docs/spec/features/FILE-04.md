---
id: FILE-04
title: Query syntax filters
area: File search
priority: P1
phase: 2
status: not-started
depends_on: [FILE-01, SRCH-01]
crate: zug-index (+ zug-indexer svc)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [filter, extension]
raycast_tier: Free
---

# FILE-04 — Query syntax filters

## Raycast behaviour (parity target)
Not documented.

## Our spec
ext:pdf  kind:image|video|doc|folder  in:~\Work  modified:<7d  size:>100mb  path fuzzy across segments ('algo hw pdf' → ~/algorithms/homework.pdf). Quoted = exact.

## Windows API / hook
-

## Rust crates
frizbee

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/file-04.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
