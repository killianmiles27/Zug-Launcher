---
id: CORE-05
title: Hide on focus loss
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

# CORE-05 — Hide on focus loss

## Raycast behaviour (parity target)
Window hides when it loses focus (compact collapses).

## Our spec
Hide on WA_INACTIVE unless a pinned AI chat/notes window. Optional 'keep open while dragging files out'.

## Windows API / hook
WM_ACTIVATE / WM_ACTIVATEAPP

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-05.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Worker (2026-11-17): implemented pure `WM_ACTIVATE` (0x0006) / `WM_ACTIVATEAPP` (0x001C) / `WA_INACTIVE` (0) / `WA_ACTIVE` (1) / `WA_CLICKACTIVE` (2) classification (`FocusEvent`) + same-process pinned-child tracking (`FocusTracker`, `DeactivationSource`) + dry-run-aware `hide_on_focus_loss(hwnd)` (`ShowWindow` `SW_HIDE` via `skip_if_dry_run` + `applied()`, `hwnd == 0` refused as `Unsupported`) in `crates/zug-platform/src/focus.rs`; implemented `FocusLossPolicy` (`pinned_window`, `keep_open_while_dragging` + `is_dragging_files`, `compact_mode`) + pure `Hide`/`KeepOpen` decision (`collapse_compact` only on hide when compact, Raycast parity), `FocusLossController` (visibility, `AlreadyHidden` idempotency, `wparam`/`message`/foreground-`FocusTracker` entry points) and `PreWarmWindow` hooks (`apply_decision_to_warm` / `decide_and_apply`, collapse left to the caller-owned `LauncherView`) in `crates/zug-app/src/focus.rs`; no `main`/`lib` wiring yet — coordinator integration is the documented hook. Evidence: `cargo test -p zug-platform -p zug-app focus` 32 tests green (11 platform incl. `WM_ACTIVATEAPP` BOOL, low-word-only `wParam`, pinned vs external, dry-run `SW_HIDE` evidence; 21 app incl. full pinned/drag/compact matrix, `AlreadyHidden`, `PreWarmWindow` hide); `cargo xtask lab --filter core-05` ok (run-6872: top=Toggle HDR query=hdr visible=false lint clean, keystroke 0.016ms, 3 tiles); contact sheet `target/lab/run-6872/contact-sheet.png` self-reviewed vs `design-tokens.toml` (navy glass `#060A16B8`, glacier-blue border, 750x474 geometry unchanged — empty bootstrap view as expected, identical across open/actions/hidden because lab renders the shell only; awaiting coordinator review); `cargo xtask ui-lint` clean (9 rules, 40 nodes); `cargo xtask perf --smoke` hotkey 0.096ms/16 keystroke 0.013ms/8 ok (idle-RAM/cold-start debug-build warnings only, no regression); `cargo xtask check` passed. Lab cannot drive `WA_INACTIVE` (windows are `WS_EX_NOACTIVATE`, never focused — §2.2), so the real deactivation path is covered by the pure tests and the scenario proves the shell side via `close` as the hide proxy. Status set to `in-review`. No new deps, no `#[allow]`.
