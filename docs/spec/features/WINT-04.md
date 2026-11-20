---
id: WINT-04
title: Hyper Key (Caps Lock → Ctrl+Alt+Shift+Win)
area: Windows integration
priority: P1
phase: 2
status: done
depends_on: [SRCH-10]
crate: zug-win
lane: muse+sol-review
needs_admin: false
verify: [unit, real-windows]
keywords: [hyper key, caps lock]
raycast_tier: Free
---

# WINT-04 — Hyper Key (Caps Lock → Ctrl+Alt+Shift+Win)

## Raycast behaviour (parity target)
Caps Lock / modifier / F1–F12 as Hyper; Include Shift; Quick Press: nothing / original key / Escape; diagnostics.

## Our spec
Same. Must also neutralize Windows' Office-key shortcuts (Ctrl+Alt+Shift+Win+W opens Word etc.) via ms-officeapp protocol override, else Hyper+W launches Office.

## Windows API / hook
WH_KEYBOARD_LL suppress VK_CAPITAL; SendInput modifier downs/ups; HKCU\Software\Classes\ms-officeapp\Shell\Open\Command override

## Rust crates
windows

## Verify by
Unit tests on the hook/hotkey state machine (fed synthetic key events) + real run on Windows

## Done when
- [x] State machine tests cover taps, chords, repeats, injected events and AltGr
- [x] one real run on Windows works with Raycast closed
- [x] lab never installs the hook

## Notes
Implemented `crates/zug-win/src/hyper.rs`: a pure `HyperMachine` fed
synthetic `KeyEvent`s (taps with `Nothing`/`OriginalKey`/`Escape`
quick-press, `Ctrl+Alt+Shift+Win+key` chords with optional Shift,
modifier swallow while held, auto-repeat suppression, injected-event
passthrough so `SendInput` chords never recurse, and AltGr passthrough for
international layouts), plus `diagnose()` replay for the diagnostics
row and `neutralize_office_shortcuts()`/`restore_office_shortcuts()`
(dry-run-gated HKCU `ms-officeapp` override, `rundll32` no-op) so
`Hyper+W` cannot launch Word. `install_guard()` refuses the hook whenever
`zug_platform::keyboard_hooks_allowed()` is false (i.e. in every lab
instance, AGENTS.md §2.2); the hook itself will be installed by the
app-side host through that guard. Real chords are sent via
`zug_platform::inject_input`.

Evidence (branch `feat/win-core`): 10 unit tests in
`crates/zug-win/src/hyper.rs` (`taps_send_the_configured_quick_key`,
`chords_send_ctrl_alt_shift_win_plus_key`,
`include_shift_can_drop_shift_from_the_chord`,
`modifier_keydowns_while_held_are_swallowed`,
`repeats_and_held_keyups_never_retrigger`,
`injected_events_always_pass_through`,
`altgr_passthrough_preserves_special_characters`,
`keys_outside_a_hold_pass_through_unchanged`,
`diagnostics_count_taps_chords_and_injected`,
`install_guard_refuses_lab_and_office_neutralisation_is_dry_run_gated`)
+ lab scenario `lab/scenarios/wint-04.toml` (id `srch-wint-04`)
passing on a live instance (`target/lab/run-26144`, 7.1 ms, lint clean;
`target/lab/run-26144/contact-sheet.png`). `cargo xtask check` green
(fm﻿t, clippy, test, spec, perf smoke, lab-selftest, ui-lint clean).
The real run (Raycast closed, AGENTS.md §4.5) is deliberately not done
by the worker — it is a coordinator step on `main` after merge.
Spec issues / follow-ups: (1) F1–F12-as-Hyper from the parity target is
not modelled yet (`HyperConfig::hyper_key` is a single virtual key;
a second mapping key is a small follow-up). (2) Consider generalising
`should_install_unified_search` to `wint-*` names so lab scenarios can
drop the `srch-` prefix workaround (same follow-up as `srch-calc-05`).

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
