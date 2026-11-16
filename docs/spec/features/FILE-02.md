---
id: FILE-02
title: Search Files command (wide view + details)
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

# FILE-02 — Search Files command (wide view + details)

## Raycast behaviour (parity target)
List + details panel with metadata; recently used when empty.

## Our spec
Same; details: size, dates, dimensions for images, page count PDFs, git status if in repo.

## Windows API / hook
-

## Rust crates
image, lopdf (light)

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/file-02.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
