---
id: CORE-09
title: Open / close animations
area: Core shell
priority: P1
phase: 1
status: not-started
depends_on: [LAB-01]
crate: zug-app
lane: hydrogen-design
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# CORE-09 — Open / close animations

## Raycast behaviour (parity target)
Polished but WebView-based; v0.59 improved window animations.

## Our spec
Open: 110 ms fade + 0.98→1.0 scale, ease-out. Close: 80 ms fade. Selection highlight slides between rows (spring). Respect 'Show animations in Windows' (SPI_GETCLIENTAREAANIMATION) = reduced motion.

## Windows API / hook
SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION)

## Rust crates
gpui

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-09.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
