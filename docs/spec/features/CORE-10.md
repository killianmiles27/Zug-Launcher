---
id: CORE-10
title: Follow system appearance (dark/light)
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

# CORE-10 — Follow system appearance (dark/light)

## Raycast behaviour (parity target)
Follow System Appearance toggle + Dark/Light theme pickers.

## Our spec
Same; listen for theme change without flicker (Raycast had flashes/gray backgrounds on theme switch in v2.10 notes).

## Windows API / hook
Registry HKCU\...\Themes\Personalize AppsUseLightTheme; WM_SETTINGCHANGE 'ImmersiveColorSet'

## Rust crates
windows, winreg

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-10.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Worker (feat/core-p1-rest, 2026-11): platform `crates/zug-platform/src/appearance.rs` reads `AppsUseLightTheme` and classifies `WM_SETTINGCHANGE`/`ImmersiveColorSet` (dry-run logs `RegQueryValueExW`, returns default/override); app `crates/zug-app/src/appearance.rs` resolves System/Dark/Light via `resolve_effective`/`AppearanceController` with version-gated zero-flicker transitions and token/light-companion palettes; 7 unit tests prove the matrix, flicker-free versioning and broadcast handling. Scenario `lab/scenarios/core-10.toml` passes (top Toggle HDR, lint clean, keystroke 0.03 ms); contact sheet `target/lab/run-26000/contact-sheet.png` reviewed vs tokens. `cargo xtask check` passed; no Perf Budget regression.
