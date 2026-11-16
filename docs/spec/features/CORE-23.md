---
id: CORE-23
title: Pop to root after inactivity
area: Core shell
priority: P1
phase: 1
status: in-review
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# CORE-23 — Pop to root after inactivity

## Raycast behaviour (parity target)
'Pop to Root Search' timeout setting.

## Our spec
Same (Immediately / 10s / 60s / 5 min / Never) + per-command override (e.g. keep AI chat).

## Windows API / hook
-

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-23.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Worker (feat/core-p1-rest, 2026-11): implemented `crates/zug-app/src/inactivity.rs` — Immediately/10s/60s/5m/Never with exact-boundary `tick` firing once per period and per-command overrides (AI Chat pinned to Never); 7 unit tests prove durations, boundaries and FakeClock timing. Scenario `lab/scenarios/core-23.toml` passes (top Toggle HDR, lint clean, keystroke 0.03 ms); contact sheet `target/lab/run-24508/contact-sheet.png` reviewed vs tokens. `cargo xtask check` passed; no Perf Budget regression.
