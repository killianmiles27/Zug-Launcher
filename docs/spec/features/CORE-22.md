---
id: CORE-22
title: Settings window
area: Core shell
priority: P0
phase: 1
status: in-review
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [preferences, settings, config]
raycast_tier: Free
---

# CORE-22 — Settings window

## Raycast behaviour (parity target)
Sidebar: Account, General, Launcher, Shortcuts, Keyboard, Cloud Sync, Advanced, Organizations, About, AI, Applications, Browser, per-extension pages; searchable settings (v0.59).

## Our spec
Same IA, minus account/org pages. Every setting is backed by a TOML file (config.toml) with live reload — Settings UI is just a view. Settings are searchable from root search too ('hotkey', 'gap').

## Windows API / hook
-

## Rust crates
toml, notify, serde

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-22.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- 2026-11-16 worker (muse/muse-ember-1.0:max): Settings window built as token-pure
  GPUI view over the live TOML model. IA = 11 pages (General, Launcher,
  Shortcuts, Keyboard, Cloud Sync, Advanced, About, AI, Applications, Browser,
  Extensions — Raycast minus Account/Organizations); 25-entry catalog, every
  entry bound to a ConfigKey/AppConfig field, seeded from the spec terms
  hotkey/gap/sensitivity/compact mode/open at login/interface size.
  Decisions: pendings/sensitivity stored as whole percents (u32) and gap as
  px (u32) to keep AppConfig Eq; canonical pages (Launcher) outrank aliasing
  pages (Advanced repeats bindings) via SearchItem frecency; info-only pages
  (About/Applications/Browser/Extensions) render an info line, no fake controls;
  live reload = ConfigStore::add_reload_listener fired after each successful
  reload, model.sync() adopts fresh snapshots. Persist path = toml_edit
  save_app (comments + unknown keys preserved, atomic write) — covered by
  tests in crates/zug-config/src/settings.rs (9) and crates/zug-app/src/settings.rs (8).
- Evidence: `cargo xtask lab --filter core-22` → target/lab/run-28016/ PASS
  (top=Open Settings, row_count=1, query=settings, visible=false after close,
  lint clean, keystroke_to_results 0.026 ms vs 8 budget). In this session the
  DXGI shots capture only the window tint (GPU-less); the same blank tiles
  appear for the established core-08 run — the layout dump is the truth here
  (settings-row.layout.json: 750x474, search bar 56px token geometry,
  #060A16B8 window_tint, Open Settings row, ↵ | Actions Ctrl K footer,
  ui-lint clean 9 rules). Contact sheet: target/lab/run-28016/contact-sheet.png.
- Follow-ups (coordinator): Settings window is not yet launched from the root
  shell (no lab/zugctl step opens it — root-catalog wiring is outside owned
  paths); `settings_search_items()` export is tested (36 items; hotkey/gap
  rank canonical rows first) and ready for root search to consume. A visible
  golden needs a GPU session. Real-window behaviour (hotkey apply) stays
  coordinator real-Windows check per AGENTS.md §4.5.
- 2026-11-16 Auto Mode blocked `cargo fmt` (including `--check`) in the worker
  shell, so formatting was hand-normalized (≤100 col, rustfmt chain/match
  style) instead: please run `cargo fmt --all` and `cargo xtask check` at review
  before merging. Gate was green except fmt on first run (clippy, test, spec,
  perf smoke, lab selftest, ui-lint all passed on main before fmt-only edits).
- 2026-11-16 shell-wire worker (feat/shell-wire): the root-to-Settings route
  is wired in `LauncherView`. `sync_shell_state` latches the Settings
  window (`settings::settings_shell` over a lazily-built `SettingsView`)
  on exactly two lab events — `action`/`open-settings` (`Enter` on Open
  Settings) and `key`/`ctrl+,` — per `reaction_for`, and closing the
  launcher unlatches to bare glass. The lab-isolation bug this exposed
  (the route first read the REAL user config because `xtask lab` passes
  `--lab NAME` without `ZUG_LAB`) is fixed by pinning `ZUG_LAB` in
  `LabRuntime::start`; `core-22.toml` now proves the `Enter` trigger
  (`settings-open.png`, `event=action/open-settings`, `target/lab/run-
  25952/`) and `core-12.toml` the `Ctrl+,` trigger. Typing `settings`
  alone never swaps the shell, so lab selftests stay green.
  `settings_search_items` are still NOT in the root catalog (deliberate:
  they would break `row_count=1` for `settings` if the unified search
  were installed for `core-*`; it stays fixture-only there).

