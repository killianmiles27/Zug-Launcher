---
id: CORE-08
title: Liquid-glass backdrop (dark blue/black)
area: Core shell
priority: P0
phase: 1
status: not-started
depends_on: [LAB-01]
crate: zug-app
lane: muse+sol-review
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [theme, glass, blur]
raycast_tier: Free
---

# CORE-08 — Liquid-glass backdrop (dark blue/black)

## Raycast behaviour (parity target)
Dark translucent window with blur; themes Raycast Dark/Light.

## Our spec
Win11 22H2+: DWM Acrylic (transient) backdrop + our GPU layer: navy tint, 1px inner rim highlight (top-lit gradient), soft outer shadow, subtle noise to kill banding, specular sweep on open. Win10 fallback: accent-policy acrylic. Real refraction of the desktop is NOT possible without screen capture — fake it with tint+rim+highlight. See docs/spec/design-tokens.toml.

## Windows API / hook
DwmSetWindowAttribute(DWMWA_SYSTEMBACKDROP_TYPE=DWMSBT_TRANSIENTWINDOW, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE=ROUND, DWMWA_BORDER_COLOR); DwmExtendFrameIntoClientArea(-1). Win10: SetWindowCompositionAttribute (undocumented).

## Rust crates
windows, gpui (patch Windows platform if needed)

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-08.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Coordinator design (2026-11-16, for `muse+sol-review`):
  - Win32 DWM backdrop (`crates/zug-platform/src/glass.rs`): `DwmSetWindowAttribute` with `DWMWA_SYSTEMBACKDROP_TYPE = DWMSBT_TRANSIENTWINDOW`, `DWMWA_USE_IMMERSIVE_DARK_MODE = TRUE`, `DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND`, `DWMWA_BORDER_COLOR` from `window_tint` / `glass_border`, `DwmExtendFrameIntoClientArea(-1)` (MARGINS {-1,-1,-1,-1}), plus Win10 fallback (`SetWindowCompositionAttribute` `ACCENT_ENABLE_ACRYLICBLURBEHIND` when Win11 attribute unsupported) and full `ZUG_DRY_RUN=1` / lab logging + `applied` tracking.
  - GPUI surface (`crates/zug-app/src/glass.rs`): use `zug_ui::Tokens::get()` (`color.window_tint`, `color.glass_border`, `color.glass_highlight`, `glass.rim_top`, `glass.rim_bottom`, `glass.noise_opacity`, `shadow.window`, `layout.window_radius`) to paint the 1 px top-lit inner rim highlight gradient, navy glass tint, outer shadow/border, and optional subtle noise/specular sweep (`motion.rim_sweep_ms` / `rim_sweep_opacity`, off by default). Do NOT sample desktop pixels; stay deterministic in lab.
