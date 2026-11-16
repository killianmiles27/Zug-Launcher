---
id: SRCH-13
title: URL detection
area: Root search
priority: P0
phase: 1
status: not-started
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: [link, website]
raycast_tier: Free
---

# SRCH-13 — URL detection

## Raycast behaviour (parity target)
Typed URL/domain surfaces open actions; infers https://.

## Our spec
Same + 'open in browser profile X'.

## Windows API / hook
ShellExecuteExW

## Rust crates
url

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [ ] tests/ranking.toml stays green
- [ ] lab/scenarios/srch-13.toml passes
- [ ] ui-lint clean
- [ ] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
