---
id: SRCH-17
title: Browse folders inline (Tab / Shift+Tab)
area: Root search
priority: P1
phase: 2
status: not-started
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: [path, folder]
raycast_tier: Free
---

# SRCH-17 — Browse folders inline (Tab / Shift+Tab)

## Raycast behaviour (parity target)
Typing a path offers Open in File Explorer; Shift+Tab goes to parent dir.

## Our spec
Typing a path (C:\, ~\, %appdata%) turns root search into a folder browser with fuzzy filtering; Shift+Tab parent; Ctrl+Shift+P sort.

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [ ] tests/ranking.toml stays green
- [ ] lab/scenarios/srch-17.toml passes
- [ ] ui-lint clean
- [ ] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
