---
id: APP-03
title: Live app list updates
area: Applications
priority: P0
phase: 1
status: in-review
depends_on: [SRCH-01]
crate: zug-apps
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# APP-03 — Live app list updates

## Raycast behaviour (parity target)
New installs appear.

## Our spec
Watch Start Menu dirs; PackageCatalog events for MSIX installs; re-index debounced.

## Windows API / hook
ReadDirectoryChangesW; Windows.ApplicationModel.PackageCatalog

## Rust crates
notify, windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/app-03.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
2026-11 worker: implemented in `crates/zug-apps/src/watcher.rs` — `watch_dirs()` (Start Menu user/common + Desktop), `notify 8` `RecommendedWatcher` thread with 150 ms debounce, pure `Debouncer` (unit-tested, no wall-clock sleep), `scan_dirs()` scoped to any dir (tempdir-tested), `PackageEvent::installed()` + `AppWatcher::notify_package_event()` MSIX ingress, `spawn()` returns initial scan immediately then one deduped list per quiet burst; dry-run records `ReadDirectoryChangesW` and never starts the thread. Unit tests: `debouncer_coalesces_bursts_and_fires_when_quiet`, `scan_dirs_finds_exes_and_deduplicates`, `scan_dirs_ignores_missing_directories`, `package_events_carry_family_and_kind`. Lab: `lab/scenarios/app-03.toml` passes (top=Arc, query=arc, keystroke 5.0 ms vs 8 budget); contact sheet `target/lab/run-28440/contact-sheet.png` (APP-03/LIVE-SEARCH tile: navy glass, accent-soft selection, "Quick AI Tab" hint, footer "Zug opened · Actions Ctrl K"); `cargo xtask check` passed (fmt/clippy/test/spec/perf/lab-selftest/ui-lint).
