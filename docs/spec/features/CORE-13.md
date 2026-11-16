---
id: CORE-13
title: System tray icon + menu
area: Core shell
priority: P1
phase: 1
status: in-review
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [tray]
raycast_tier: Free
---

# CORE-13 — System tray icon + menu

## Raycast behaviour (parity target)
'Show in System Tray' toggle.

## Our spec
Tray icon (Zug peak glyph) with: Open, AI Chat, Notes, Settings, Pause hotkeys, Quit.

## Windows API / hook
Shell_NotifyIconW

## Rust crates
tray-icon or windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-13.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Worker (feat/core-p1-rest, 2026-11): platform `crates/zug-platform/src/tray.rs` wraps `Shell_NotifyIconW` (NIM_ADD/SETVERSION/DELETE/MODIFY) behind dry-run; app `crates/zug-app/src/tray.rs` defines Open/AI Chat/Notes/Settings/Pause hotkeys/Quit with pause checkmark and `TrayController` dispatch; 5 unit tests prove order, dispatch and delegation. Scenario `lab/scenarios/core-13.toml` passes (top Toggle HDR, lint clean, keystroke 0.03 ms); contact sheet `target/lab/run-17808/contact-sheet.png` reviewed vs tokens. `cargo xtask check` passed; no Perf Budget regression.
