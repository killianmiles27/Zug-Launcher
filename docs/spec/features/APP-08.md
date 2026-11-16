---
id: APP-08
title: Quit / force quit / restart app
area: Applications
priority: P1
phase: 2
status: in-review
depends_on: [SRCH-01]
crate: zug-apps
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [kill, end task]
raycast_tier: Free
---

# APP-08 — Quit / force quit / restart app

## Raycast behaviour (parity target)
Quit All Apps, Quit All Except Frontmost, Restart Frontmost App.

## Our spec
Same + Force Quit (TerminateProcess) with list of hung apps first (IsHungAppWindow).

## Windows API / hook
PostMessage WM_CLOSE; TerminateProcess; IsHungAppWindow

## Rust crates
windows, sysinfo

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/app-08.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
2026-11 worker: implemented in `crates/zug-apps/src/quit.rs` — pure `plan_quit(windows, frontmost, action)` over injected `QuitWindow{hwnd, pid, image_path, hung}` (no OS in tests): QuitAll/QuitAllExceptFrontmost post `WM_CLOSE` via `PostMessageW`, RestartFrontmost closes the frontmost then `ShellExecuteExW` open of its image, ForceQuit terminates via `zug_platform::kill_process` (the crate's gated `OpenProcess`+`TerminateProcess` wrapper, routed through zug-platform per the task constraint). Every plan is hung-first (stable `hung_first_order`); `hung_windows` lists the hung set for the UI, `is_hung` wraps `IsHungAppWindow`, `process_exe_map` reads `sysinfo` exe paths (`System::refresh_processes`), and `running_quit_windows` annotates `launch::running_windows` with both; all enumeration is dry-run gated, `execute` records via `skip_if_dry_run` + `applied()`. Unit tests: `quit_all_posts_close_hung_first`, `quit_all_except_frontmost_keeps_foreground`, `restart_frontmost_closes_then_reopens`, `force_quit_terminates_hung_first`, `dry_run_records_intents_and_reaches_no_os`. Lab: `lab/scenarios/app-08.toml` passes (`target/lab/run-27592`, ok assert: top Arc, query arc, actions_open, event ctrl+k, lint clean, keystroke 5.5 ms vs 8). Perf same gate as APP-06 (smoke ok, no regression). Visual: `target/lab/run-27592/contact-sheet.png`, same chrome as baseline. No new deps (`sysinfo 0.33` and the `windows` features were already declared). Spec issue: none.
