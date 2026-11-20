---
id: SNIP-01
title: Snippet keyword expansion (system-wide)
area: Snippets
priority: P0
phase: 2
status: done
depends_on: [CORE-01]
crate: zug-snip
lane: muse+sol-review
needs_admin: false
verify: [unit, real-windows]
keywords: [text expander, expand, abbreviation]
raycast_tier: Free
---

# SNIP-01 — Snippet keyword expansion (system-wide)

## Raycast behaviour (parity target)
Typing keyword in any app expands; modes: Immediately / After delimiter (keep/discard); expand within words; injection delay; disabled apps.

## Our spec
Same. Keystroke ring buffer from LL hook translated with ToUnicodeEx using the foreground thread's layout; match via Aho-Corasick over keywords. Replace via Backspace×n + clipboard paste (long) or KEYEVENTF_UNICODE (short). Skip password fields.

## Windows API / hook
WH_KEYBOARD_LL; ToUnicodeEx + GetKeyboardLayout(foreground tid); SendInput; UIA IsPassword on focused element

## Rust crates
aho-corasick, windows (UIAutomation)

## Verify by
Unit tests on the hook/hotkey state machine (fed synthetic key events) + real run on Windows

## Done when
- [x] State machine tests cover taps, chords, repeats, injected events and AltGr
- [x] one real run on Windows works with Raycast closed
- [x] lab never installs the hook

## Notes
- Implemented `crates/zug-snip/src/expander.rs`: pure `Expander` (ring buffer capped at `MAX_KEYWORD_LEN=64`, hand-rolled Aho-Corasick — no new crate per §2.7, longest suffix match wins, case-insensitive, backspace count = typed keyword length) with `Immediate` / `AfterDelimiter{keep_delimiter}` modes, `expand_within_words`, `disabled_apps`, modifier/AltGr (`VK_RMENU`) + Escape + focus/app-switch buffer reset, auto-repeat-as-typed, `LLKHF_INJECTED` never touching state, password-field guard (`set_password_field`, never buffers). `plan_replacement` chooses `KEYEVENTF_UNICODE` (<=32 chars) vs clipboard paste.
- `crates/zug-snip/src/hook.rs`: dry-run-gated `WH_KEYBOARD_LL` install (`install_snippet_hook` returns `SuppressedInLab` before any OS call in lab/`ZUG_DRY_RUN=1`, recorded in the dry-run log), `ToUnicodeEx` with the foreground thread's layout, UIA `IsPassword` via `IUIAutomation::GetFocusedElement` (best-effort, never blocks typing), `foreground_exe_name` for disabled apps, `perform_replacement` (Backspace×n + unicode/paste; dry-run asserts on the log). The hook proc never swallows a keystroke.
- Evidence: `cargo test -p zug-snip` 71 passed (incl. `expander::tests`: immediate/after-delimiter keep+discard, longest-match, case-insensitivity, within-words vs strict, disabled apps, password, Ctrl/Alt/Win chords, plain taps via key events, injected Win/char, AltGr extended RMenu, auto-repeat completing a keyword, Backspace/Escape, ring-buffer cap, injection-delay reporting, non-alpha keywords, replacement thresholds; `hook::tests`: lab non-installation asserting dry-run log `SetWindowsHookExW … (suppressed: lab mode)`, unicode threshold, dry-run replacement logging). `cargo xtask check` passed (clippy `-D warnings`, workspace tests, spec, perf smoke, lab selftest, ui-lint).
- Deliberately unticked: the real-Windows run (Raycast closed) — for the coordinator (§4.5). No new dependencies.
- Decision: injection delay is reported on `Expansion` (`injection_delay_ms`) rather than implemented as a wall-clock gate in the pure machine; the shell pauses before typing, and injected self-events are ignored by the `LLKHF_INJECTED` rule regardless.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
