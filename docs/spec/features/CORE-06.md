---
id: CORE-06
title: Restore focus to previous app on close
area: Core shell
priority: P0
phase: 1
status: in-review
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# CORE-06 — Restore focus to previous app on close

## Raycast behaviour (parity target)
Paste actions target the previously focused app.

## Our spec
Record foreground HWND before show; on hide restore it; paste actions SetForegroundWindow(prev) then inject Ctrl+V.

## Windows API / hook
GetForegroundWindow, SetForegroundWindow, AttachThreadInput (fallback)

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-06.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
- Implementation (worker `muse/muse-ember-1.0:max`, branch `feat/core-06-restore`):
  platform `crates/zug-platform/src/restore_focus.rs` — `record_previous_foreground(self_hwnd)`
  (drops NULL/self/taskbar), `restore_previous_foreground(prev_hwnd)` with the
  `AttachThreadInput` fallback (`GetWindowThreadProcessId` vs `GetCurrentThreadId`,
  symmetric attach/detach, NULL guard in every mode + `IsWindow`/`IsWindowVisible`
  on the real path), `inject_paste_chord()` (Ctrl+V `SendInput`), all behind
  `skip_if_dry_run` + `applied()`; app `crates/zug-app/src/restore_focus.rs` —
  `PreviousFocusTracker` (capture-before-show, `restore_on_hide`,
  `paste_to_previous_app` hide -> restore -> Ctrl+V, no blind paste).
  No new deps; existing `windows` features only (`Win32_System_Threading`,
  `Win32_UI_WindowsAndMessaging`). One discovery: in windows-rs 0.61
  `AttachThreadInput` lives in `Win32::System::Threading` (not
  WindowsAndMessaging) and takes `bool`, and `IsWindow` takes `Option<HWND>`.
- Evidence: `cargo xtask lab --filter core-06` ok (`target/lab/run-8596/`:
  top="Toggle HDR", row_count=1, lint clean, keystroke 0.016 ms <= 8); contact
  sheet `target/lab/run-8596/contact-sheet.png` (2 tiles, navy-black glass
  shell — search UI lands in later features) reviewed against
  `docs/spec/design-tokens.toml`; `cargo xtask check` passed (last 15 lines in
  the worker report); perf: restore is on the close path, not the hot path
  (perf smoke green). Unit tests: platform `restore_focus::tests` (4) + app
  `restore_focus::tests` (5) assert the ordered dry-run sequence
  `ShowWindow(SW_HIDE) -> SetForegroundWindow -> SendInput(Ctrl+V)`. The scenario
  asserts shell-side on a live lab instance only: the runner has no
  foreground-HWND step keys, so sequencing is proven by unit tests (same
  pattern as CORE-03/CORE-16).
