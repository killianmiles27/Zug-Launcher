---
id: APP-07
title: Uninstall app
area: Applications
priority: P2
phase: 2
status: in-review
depends_on: [SRCH-01]
crate: zug-apps
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [remove app]
raycast_tier: Free
---

# APP-07 — Uninstall app

## Raycast behaviour (parity target)
-

## Our spec
Action 'Uninstall': runs registry UninstallString (Win32) or PackageManager.RemovePackageAsync (MSIX) after confirm.

## Windows API / hook
HKLM/HKCU ...\Uninstall; Windows.Management.Deployment.PackageManager

## Rust crates
windows, winreg

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/app-07.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
2026-11 worker: implemented in `crates/zug-apps/src/uninstall.rs` — pure `plan_uninstall(app, entry, msix, confirmed)`: `confirmed = false` returns `NeedsConfirm` (carries display name) with zero effects, so an unconfirmed press can never run anything; confirmed Win32 runs the registry `UninstallString` via shell (`ShellExecuteW`), confirmed MSIX runs `PackageManager::RemovePackageAsync(full_name)` and polls `Status` to completion. Matching: registry entry by display-name then exe-stem-in-command; MSIX by AUMID family name (`family_name_from_aumid`). Enumeration reads `HKLM`/`HKCU\...\Uninstall` (+ `WOW6432Node` 64/32 views) with the `windows` crate's `Win32_System_Registry` API (`RegOpenKeyExW`/`RegEnumKeyExW`/`RegQueryValueExW`, no `winreg` dependency added) and `PackageManager::FindPackagesByUserSecurityId` for families + full names; both enumeration and removal are dry-run gated (`skip_if_dry_run` + `applied()`), tests use injected lists only. Unit tests: `unconfirmed_never_plans_a_side_effect`, `confirmed_win32_runs_uninstall_string`, `confirmed_msix_removes_package`, `unknown_app_is_unavailable_and_gate_still_holds`, `uninstall_command_splits_quoted_paths`, `dry_run_records_only_after_confirm` (incl. proof the unconfirmed path leaves the log empty). Lab: `lab/scenarios/app-07.toml` passes (`target/lab/run-12180`, ok assert: top Microsoft Word, query word, actions_open, event ctrl+k, lint clean, keystroke 7.8 ms vs 8). Perf same gate as APP-06 (smoke ok, no regression). Visual: `target/lab/run-12180/contact-sheet.png`, same chrome as baseline. No new deps. Spec issue: none — spec's `winreg` crate was not used; direct `windows` registry API covers it without a new dependency.
