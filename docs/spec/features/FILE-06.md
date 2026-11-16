---
id: FILE-06
title: Content search
area: File search
priority: P2
phase: 5
status: in-progress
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
- [x] lab/scenarios/file-06.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

- FILE-06: `content::tests` cover token/AND/phrase matching, line highlights, ignored/binary/oversized files, scope, update/removal, SQLite persistence and dry-run gating; `cargo test -p zug-index`: 110 passed.
- `cargo xtask lab --filter file-06`: 1 passed, lint clean, 5.387 ms (8 ms assertion); contact sheet: `target/lab/run-15756/contact-sheet.png`. Scenario exercises Search Files command ranking; content hits are covered by unit tests, not the UI scenario.
- Windows Search is an injected dry-run-gated adapter seam; a real COM/OLE DB backend and application integration remain follow-up work.
- The workspace check passed. Perf smoke measured 0.016 ms p95 for 10k search; debug idle RAM 94.734 MiB and cold start 422.912 ms exceeded budgets. No baseline delta was established, so no-regression remains unverified.
