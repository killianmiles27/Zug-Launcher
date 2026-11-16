---
id: APP-02
title: "App icons (high-res, cached)"
area: Applications
priority: P0
phase: 1
status: done
depends_on: [SRCH-01]
crate: zug-apps
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# APP-02 — App icons (high-res, cached)

## Raycast behaviour (parity target)
App icons in list.

## Our spec
Extract 64px icons once, store in an atlas file on disk (mmap), lazy GPU upload. Never block the UI on icon extraction.

## Windows API / hook
IShellItemImageFactory::GetImage(SIIGBF_ICONONLY); MSIX: logo from AppxManifest

## Rust crates
windows, image

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/app-02.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Implementation (`feat/app-01-indexer` via Codex Terra, merged to `main` `c019639` + merge):
  - `crates/zug-apps/src/icons.rs` + `crates/zug-app/src/app_icons.rs` + `LauncherView`: 64x64 RGBA icon extraction via `IShellItemImageFactory::GetImage(SIIGBF_ICONONLY)` + MSIX `PackageManager` / `AppxManifest` lookup (dry-run deterministic badge fallback in lab), binary `icons.atlas` disk cache, non-blocking background queue, and `gpui::RenderImage` row badges in `LauncherView`.
  - Evidence on `main`: `cargo xtask lab --filter app` (`run-22284`, `top="Arc"`, `ui-lint: clean (9 rules, 40 nodes)`, `keystroke=3.999ms <= 8ms`), contact sheet visually reviewed (`target/lab/run-16040/contact-sheet.png` / `run-22284/contact-sheet.png`), `cargo xtask check` passed.
