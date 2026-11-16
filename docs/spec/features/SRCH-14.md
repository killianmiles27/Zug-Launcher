---
id: SRCH-14
title: "Color detection & conversion"
area: Root search
priority: P1
phase: 2
status: in-review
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
- [x] tests/ranking.toml stays green
- [x] lab/scenarios/srch-14.toml passes
- [x] ui-lint clean
- [x] keystroke→results within Perf Budgets

## Notes
- Worker (feat/srch-p2-tools): implemented `crates/zug-search/src/colors.rs`
  — `detect_color` (spec-gated `#hex`/`rgb()`/`hsl()`/`oklch()` via
  `csscolorparser`; named colors and plain words rejected), Hex/RGB/HSL/
  OKLCH + Rust `Rgba` / WinUI / CSS-var conversions rendered via `palette`
  (`Srgb` -> `Hsl`/`Oklch`), `color_actions` + `prepend_color_actions`
  copy rows, dry-run `GetPixel` screen picker (`pick_screen_color`,
  fixture `#4C8DFF`, sampler injection for tests). Evidence: unit tests
  `spec_forms_detect_and_convert`, `conversions_round_trip_through_palette`,
  `color_actions_lead_a_color_query_but_not_plain`,
  `picker_is_dry_run_only_in_lab`; `cargo xtask lab --filter srch-14`
  passed on live `apps:realistic-pc`; `cargo xtask check` green (see
  worker_done report). Spec issue: the spec lists crate `lnk` for SRCH-15
  (not SRCH-14) and no crates for SRCH-14 beyond palette/csscolorparser;
  this module uses only the already-declared deps, no new crates.
- Follow-up (LauncherView wiring, out of owned paths): render the
  `prepend_color_actions` rows and the magnifier picker overlay.
