---
id: CORE-16
title: "Single instance + deeplinks (zug://)"
area: Core shell
priority: P0
phase: 1
status: in-review
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [deeplink, url scheme]
raycast_tier: Free
---

# CORE-16 — Single instance + deeplinks (zug://)

## Raycast behaviour (parity target)
raycast:// deeplinks for commands, extensions, window-management commands.

## Our spec
zug://command/<ext>/<cmd>?args=..., zug://ai?prompt=..., zug://snippet/<name>. Second launch forwards args to running instance over named pipe.

## Windows API / hook
CreateMutexW; HKCU\Software\Classes\zug protocol handler; named pipe

## Rust crates
interprocess

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-16.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

- [2026-11-16] Implemented by worker (muse/muse-ember-1.0:max). Decision: no new
  crates, windows features only (Win32_System_Pipes, Win32_System_IO,
  Win32_Security, Win32_Storage_FileSystem in zug-platform), against the
  spec's interprocess suggestion: ZugLab already proves raw Win32 pipes
  (LAB-02), and the dry-run/lab conventions stay in zug-platform.
- zug_platform::instance_lock: lab-isolated CreateMutexW guard
  (Local\ZugLauncher[-<lab>], real call + applied() log, second instances
  refused via InstanceError::AlreadyRunning), HKCU protocol registration
  (HKCU\Software\Classes\zug, dry-run/log-only in lab under
  Software\ZugLab\Classes\zug, values "<exe>" --deeplink "%1"), named-pipe
  argv forwarding (\\.\pipe\zug-instance[-<lab>], ZUG1 line framing,
  forward_to_primary_named / serve_forward_once / spawn_forward_server).
  Main-process wiring (mutex in main, pipe loop, --deeplink handling)
  intentionally left out: zug-app/src/main.rs and zug-lab are outside this
  worker's owned paths (follow-up feature).
- zug_app::deeplink: strict parser/dispatcher for zug://command/<ext>/<cmd>,
  zug://ai?prompt=... (+q= alias), zug://snippet/<name>, zug://open; query
  decoding (+ = space, %XX, bad-encoding/non-UTF8/C0 rejection), caps
  (8 KiB URI / 4 KiB prompt / 128 pairs), stable code() strings,
  dispatch() to query_seed + one-line summary; argv_to_deeplink picks the
  first zug:// argv entry. Real named-pipe round-trip test ships both ways.
- Evidence: cargo xtask lab --filter core-16 passes (top=Toggle HDR,
  row_count=1, ui-lint clean 9 rules/15 nodes, keystroke 0.024 ms of 8 ms);
  cargo xtask perf --smoke timing budgets ok (hotkey 0.081/16 ms,
  keystroke 0.015/8 ms; RAM/cold-start are debug-build smoke warnings by
  design); cargo xtask check green (fmt, clippy, workspace tests incl. 46
  zug-platform + deeplink/instance_lock tests, spec, lab selftest, ui-lint).
- Contact sheet: target/lab/run-20984/contact-sheet.png (+ per-scenario
  target/lab/run-20984/core-16/contact-sheet.png); inspected: 750x474 token
  geometry, navy tint + accent hairline on dark canvas, identical to the
  untouched lab-05-smoke sheet on this box (fully-transparent DXGI readback
  composited over navy; search UI itself arrives with SRCH features).
