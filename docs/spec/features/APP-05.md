---
id: APP-05
title: Run as administrator
area: Applications
priority: P0
phase: 1
status: in-review
depends_on: [SRCH-01]
crate: zug-apps
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [admin, elevated]
raycast_tier: Free
---

# APP-05 — Run as administrator

## Raycast behaviour (parity target)
Action available.

## Our spec
Ctrl+Shift+Enter = run as admin.

## Windows API / hook
ShellExecuteExW verb 'runas'

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/app-05.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
2026-11 worker: implemented in `crates/zug-apps/src/launch.rs` (`run_as_admin()` → `LaunchAction::RunAs`, `ShellExecuteExW` verb=runas via `PCWSTR`, gated `skip_if_dry_run` + `applied()` so UAC never fires in tests/lab; no-target rows are `Unavailable` with no effects). Unit tests: `run_as_admin_plans_shell_execute_runas`, `dry_run_records_exact_intents_and_reaches_no_os` (log contains `verb=runas`, `applied()` stays empty under dry-run). Lab: `lab/scenarios/app-05.toml` passes (top=Visual Studio Code, event ctrl+shift+enter recorded, keystroke 6.9 ms vs 8 budget); contact sheet `target/lab/run-28440/contact-sheet.png` (APP-05/AFTER-RUNAS tile); `cargo xtask check` passed.
