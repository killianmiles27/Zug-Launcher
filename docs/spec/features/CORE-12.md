---
id: CORE-12
title: Open at login
area: Core shell
priority: P0
phase: 1
status: not-started
depends_on: [LAB-01]
crate: zug-app
lane: terra
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [startup, autostart]
raycast_tier: Free
---

# CORE-12 — Open at login

## Raycast behaviour (parity target)
Toggle in General.

## Our spec
HKCU Run key (non-elevated) or Task Scheduler task with 'highest privileges' when elevated helper is installed (so hotkeys work over admin apps).

## Windows API / hook
HKCU\Software\Microsoft\Windows\CurrentVersion\Run; Task Scheduler COM (ITaskService)

## Rust crates
winreg, windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-12.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

- 2026-11-16 shell-wire worker (feat/shell-wire): the toggle is now visible
  end-to-end. `core-12.toml` drives `Ctrl+,` on a live instance (route
  latched via `reaction_for` in `lib.rs`), `settings-open.png` shows the
  General page with `Open at Login` → `Disabled` (the dry-run autostart
  read), and close + `event=key/ctrl+,` + `lint=clean` asserts pass
  (`target/lab/run-2752/`). Lab isolation fixed with it:
  `LabRuntime::start` now pins `ZUG_LAB` in-process so
  `ConfigPaths::from_env` (settings window + window-mode config) reads
  the instance's isolated lab config, not the real user config — the
  first render showed the real path, now it shows the lab path.
  Decisions: the route fires ONLY on `Enter` on `Open Settings` or
  `Ctrl+,` (typing `settings` never swaps the shell), which keeps the
  lab selftests green; the autostart write path (set_mode) is untouched
  by this task and still belongs to the toggle's own lane.
- Implementation remains incomplete: standalone zug-platform needs the windows Win32_System_Ole feature for ITaskService Connect and RegisterTaskDefinition; Cargo.toml is outside this task's owned paths. The General settings UI is also outside the owned paths. The scenario currently captures the launcher only and does not verify the toggle.
- Lab smoke: core-12 passed ui-lint; target/lab/run-17296/contact-sheet.png shows an empty launcher frame and does not verify the settings toggle. Acceptance remains pending.
