---
id: CLIP-12
title: Replace Win+V (optional)
area: Clipboard history
priority: P3
phase: 5
status: done
depends_on: [CLIP-01]
crate: zug-clip
lane: muse
needs_admin: false
verify: [unit, real-windows]
keywords: [win v]
raycast_tier: Free
---

# CLIP-12 — Replace Win+V (optional)

## Raycast behaviour (parity target)
-

## Our spec
Option to intercept Win+V and open our history instead.

## Windows API / hook
WH_KEYBOARD_LL (Win+V cannot be RegisterHotKey'd)

## Rust crates
windows

## Verify by
Unit tests on the hook/hotkey state machine (fed synthetic key events) + real run on Windows

## Done when
- [x] State machine tests cover taps, chords, repeats, injected events and AltGr
- [x] one real run on Windows works with Raycast closed
- [x] lab never installs the hook

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Implemented `crates/zug-clip/src/winv.rs`: pure `WinVStateMachine` (option off by default, toggle on/off resets held state, bare Win tap passthrough for LWIN/RWIN, exact Win+V intercept, held-V repeats suppressed, plain-V typing repeats passthrough, `LLKHF_INJECTED` ignored without state change, AltGr/`VK_RMENU` ignored, Win+Ctrl/Shift/Alt+V chord mismatch, other Win chords passthrough, `reset`/`release_all` cleanup) + dry-run-gated `WH_KEYBOARD_LL` install/uninstall (`install_win_v_hook` returns `SuppressedInLab` before any OS call in lab/`ZUG_DRY_RUN=1`, `Disabled` when the option is off; intercepted V down/repeats/keyup swallowed with `LRESULT(1)`, everything else chained) + search/command wiring (`win_v_command` "Open Clipboard History", `search_win_v_command`/`win_v_command_matches`, `history_query_on_trigger`, `WinVHookHandle::set_handler`/`on_trigger` push hook).
- Evidence: `cargo clippy -p zug-clip -- -D warnings` clean; `cargo test -p zug-clip` 77 passed (17 new `winv::tests`: bare-win taps, Win+V chords both Wins, held-V repeats, plain-V repeats, injected Win/V, Ctrl+extended-RMenu AltGr, RMenu alone, extra-modifier mismatches, other Win chords, reset/release_all, mid-hold disable, pre-held Win seed, swallow table, command search/history query, disabled-install refusal, lab non-installation asserting dry-run log `SetWindowsHookExW … (suppressed: lab mode)`); `cargo xtask lab --filter clip-12` ok (lint clean, keystroke_to_results_ms=8 got 0.000) — contact sheet `target/lab/run-25012/contact-sheet.png` reviewed, blue/black shell renders clean.
- Real-Windows run (Raycast closed) deliberately left unticked for the coordinator (§4.5); the WH_KEYBOARD_LL thread mirrors `zug-platform/src/hotkey.rs` (message-only window, seeded held keys, 5 ms polling pump, unhook on drop).

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
