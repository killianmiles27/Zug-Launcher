---
id: CORE-09
title: Open / close animations
area: Core shell
priority: P1
phase: 1
status: in-review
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
- [x] lab/scenarios/core-09.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Coordinator design (`hydrogen-design`, 2026-11-16):
  - Load every timing/curve constant from `zug_ui::Tokens::motion` (`docs/spec/design-tokens.toml` `[motion]`):
    - Open: `open_ms = 110` ms fade (`alpha 0 -> 1`) + scale `open_scale_from = 0.98 -> 1.0`, cubic ease-out (`1 - (1 - t)^3`).
    - Close: `close_ms = 80` ms fade (`alpha 1 -> 0`) + reverse scale `1.0 -> 0.98`.
    - Selection highlight: spring (`selection_spring = { stiffness = 500, damping = 40 }`) interpolating active row vertical `y` offset cleanly without overshoot jitter.
    - Compact -> expanded reveal: `compact_expand_ms = 180` ms + `list_fade_delay_ms = 60` ms stagger on rows.
    - Specular rim sweep (`rim_sweep_ms = 450`, `rim_sweep_opacity = 0.06`) off by default behind setting toggle.
  - Reduced motion & lab mode: query `zug_platform` safe wrapper around `SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION)` (returning `bool`; dry-run/test override supported) AND force instant `t = 1.0` when `ZugMode::Lab` (`FakeClock` deterministic snap unless stepped explicitly by lab scenario/clock advance). Zero background animation ticks when idle/hidden so idle GPU/CPU stays 0%.
- Worker (feat/core-p1-rest, 2026-11): implemented `crates/zug-app/src/animations.rs` — open/close alpha/scale curves from `Tokens::motion`, `SelectionAnimator` spring, `row_alpha` stagger, rim-sweep progress, `ZugMode` + `is_reduced_motion`/`should_animate`/`needs_tick` gates over `zug_platform::appearance::client_area_animations_enabled`; 10 unit tests incl. FakeClock step assertions and wall-clock source scan. Platform wrapper in `crates/zug-platform/src/appearance.rs` (dry-run logs `SystemParametersInfoW`, test override). Scenario `lab/scenarios/core-09.toml` passes (top Toggle HDR, lint clean, keystroke 0.04 ms); contact sheet `target/lab/run-27516/contact-sheet.png` reviewed vs tokens (navy glass, accent, Quick AI Tab hint, footer). `cargo xtask check` passed (xtask-check2.log: test ok, spec ok, perf ok, lab-selftest ok, ui-lint ok); hotkey_to_visible 0.032 ms (budget 16), keystroke 0.017 ms (budget 8), no regression.
