---
id: WINT-11
title: "Focus sessions (block apps & sites)"
area: Windows integration
priority: P2
phase: 5
status: not-started
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: true
verify: [lab-scenario, ui-lint, golden]
keywords: [focus, pomodoro, block websites]
raycast_tier: Free
---

# WINT-11 — Focus sessions (block apps & sites)

## Raycast behaviour (parity target)
Goal + duration; block or allow mode; categories; blocked apps quit; sites redirect; snooze; Focus bar on taskbar.

## Our spec
Apps: watch foreground + process start, minimize/kill. Sites: elevated helper writes hosts-file block section (or browser extension). Floating focus pill.

## Windows API / hook
SetWinEventHook; WMI Win32_ProcessStartTrace or ETW; hosts file (admin)

## Rust crates
windows, wmi

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/wint-11.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
