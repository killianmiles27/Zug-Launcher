---
id: CORE-11
title: Interface size (S / M / L)
area: Core shell
priority: P1
phase: 1
status: in-review
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [font size, zoom]
raycast_tier: Free
---

# CORE-11 — Interface size (S / M / L)

## Raycast behaviour (parity target)
Three interface sizes.

## Our spec
Three sizes plus free scale slider 90–130%. All metrics derive from one scale token.

## Windows API / hook
-

## Rust crates
gpui

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-11.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Worker (feat/core-p1-rest, 2026-11): implemented `crates/zug-app/src/scale.rs` — S=90/M=100/L=120 presets, 90-130% clamp, single `scale_factor` deriving all `Tokens` layout/type metrics in `ScaledMetrics`; 6 unit tests prove 100% equals tokens and every metric scales linearly. Scenario `lab/scenarios/core-11.toml` passes (top Toggle HDR, lint clean, keystroke 0.03 ms); contact sheet `target/lab/run-26292/contact-sheet.png` reviewed vs tokens. `cargo xtask check` passed; no Perf Budget regression.
