---
id: WINT-02
title: Run (Win+R replacement)
area: Windows integration
priority: P1
phase: 2
status: not-started
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [run, win+r, command]
raycast_tier: Free
---

# WINT-02 — Run (Win+R replacement)

## Raycast behaviour (parity target)
Open Run lists apps, system tools, .cpl, .msc, folders, shell: URIs + history; Execute Run Command; custom Run Commands with shell; Run as Administrator; delete from Windows Run history.

## Our spec
Same + read Windows RunMRU history; env var expansion preview; autocomplete paths.

## Windows API / hook
HKCU\...\Explorer\RunMRU; ExpandEnvironmentStringsW; ShellExecuteExW

## Rust crates
winreg

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/wint-02.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
