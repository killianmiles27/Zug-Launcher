---
id: SRCH-14
title: "Color detection & conversion"
area: Root search
priority: P1
phase: 2
status: not-started
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: [color, hex, rgb]
raycast_tier: Free
---

# SRCH-14 — Color detection & conversion

## Raycast behaviour (parity target)
Type hex/rgb/hsl/oklch for preview + copy as other formats.

## Our spec
Same + copy as Rust/WinUI/CSS var formats; screen color picker command.

## Windows API / hook
Picker: GetPixel on DC / magnifier-style overlay

## Rust crates
palette, csscolorparser

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [ ] tests/ranking.toml stays green
- [ ] lab/scenarios/srch-14.toml passes
- [ ] ui-lint clean
- [ ] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
