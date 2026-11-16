---
id: WINT-14
title: Script Commands (Raycast-compatible)
area: Windows integration
priority: P1
phase: 4
status: not-started
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [script, automation, powershell]
raycast_tier: Free
---

# WINT-14 — Script Commands (Raycast-compatible)

## Raycast behaviour (parity target)
Scripts in any language (PowerShell, Python, Node, C#, Bash) with metadata comments; modes; arguments; ANSI output; inline refresh.

## Our spec
Parse '@raycast.*' AND '@zug.*' headers so existing Raycast script commands work. Modes: silent, compact, fullOutput, inline (refresh interval). Run with job object & timeout.

## Windows API / hook
CreateProcessW + pipes; Job objects

## Rust crates
tokio process

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/wint-14.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
