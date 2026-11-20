---
id: SYS-04
title: Restart / Shut Down / Log Out
area: System commands
priority: P1
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [reboot, power off, sign out]
raycast_tier: Free
---

# SYS-04 — Restart / Shut Down / Log Out

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
InitiateShutdownW / ExitWindowsEx (enable SE_SHUTDOWN_NAME)

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-04.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Implemented as Restart/ShutDown/LogOut (ids restart/shut-down/log-out, keywords reboot / power off / sign out) + exec restart/shut_down/log_out → OpenProcessToken + LookupPrivilegeValueW(SeShutdownPrivilege) + AdjustTokenPrivileges(SE_PRIVILEGE_ENABLED) then ExitWindowsEx(EWX_REBOOT/EWX_SHUTDOWN/EWX_LOGOFF). Unit evidence: confirm::tests (two-Enter, Esc, re-arm, toast copy) + exec::tests (arming logs nothing, second Enter logs AdjustTokenPrivileges + ExitWindowsEx). Scenario: lab/scenarios/sys-04.toml (srch-sys-04, queries reboot → Restart, shutdown → Shut Down, sign out → Log Out, final top Log Out, lint clean). Contact sheet: target/lab/run-13912/contact-sheet.png (reboot/shutdown/sign-out tiles). Decision: InitiateShutdownW considered and rejected (grace-period dialog would be a second confirmation); ExitWindowsEx is single-step after Enter-to-confirm. Real-Windows check left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
