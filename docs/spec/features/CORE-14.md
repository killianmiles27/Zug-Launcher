---
id: CORE-14
title: Automatically show taskbar while open
area: Core shell
priority: P2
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

# CORE-14 — Automatically show taskbar while open

## Raycast behaviour (parity target)
Setting: auto-hidden taskbar reveals itself while Raycast is open (v2.2).

## Our spec
Same.

## Windows API / hook
SHAppBarMessage(ABM_GETSTATE) + show taskbar window (Shell_TrayWnd)

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-14.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Implemented `crates/zug-app/src/taskbar.rs`: pure `AppBarState`/
`should_reveal` decision + `TaskbarController` (open→reveal, close→
restore, reveal/restore strictly paired), `SHAppBarMessage(ABS_GETSTATE)`
query + `FindWindowW(Shell_TrayWnd)` + `ShowWindow` reveal/restore, all
side effects gated by `skip_if_dry_run` (lab: no-op by design, dry-run
intents as evidence). Wired into `main.rs` non-lab branch (show→
`on_launcher_open`, hide→`on_launcher_close`). 7 unit tests (bits
round-trip, decision matrix, disabled precedence, no-op paths, paired
dry-run `ShowWindow` evidence, idempotency, lifecycle). Scenario:
`lab/scenarios/core-14.toml` (open/type hdr/shot; keystroke 5.6 ms
≤ 8 ms). Contact sheet: `target/lab/run-16308/contact-sheet.png` (build output,
easily re-generated with `cargo xtask lab --filter core-14`; the
scenario file is the durable artifact). No golden bless: CORE-14 does
not change the pressed pixels (lab is dry-run).
