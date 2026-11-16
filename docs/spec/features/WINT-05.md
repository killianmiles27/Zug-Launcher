---
id: WINT-05
title: "Explorer selection & selected text access"
area: Windows integration
priority: P0
phase: 3
status: not-started
depends_on: [SRCH-10]
crate: zug-win
lane: muse+sol-review
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [selection]
raycast_tier: Free
---

# WINT-05 — Explorer selection & selected text access

## Raycast behaviour (parity target)
getSelectedText / selected Finder items (Explorer on Windows).

## Our spec
Selected text: UIA TextPattern.GetSelection; fallback simulate Ctrl+C with clipboard save/restore. Explorer: IShellWindows → IWebBrowserApp → IFolderView2 selected items of foreground Explorer.

## Windows API / hook
UIAutomation (IUIAutomationTextPattern); IShellWindows

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/wint-05.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
