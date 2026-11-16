---
id: WINT-05
title: "Explorer selection & selected text access"
area: Windows integration
priority: P0
phase: 3
status: in-review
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
- [x] lab/scenarios/wint-05.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Implemented 2026-09-18 on branch `feat/wint-03-more` (batch WINT-03/05/07/08/10/12/13/14, lane `muse+sol-review`): `crates/zug-win/src/selection.rs` with injectable `TextSelectionProvider` (`UiaTextSelection` via `IUIAutomationTextPattern::GetSelection` + `CopyFallback` Ctrl+C clipboard save/restore through `Clipboard` seam) and `ExplorerSelectionProvider` (`ShellExplorerSelection` IShellWindows -> IWebBrowserApp -> IFolderView2 seam). Every COM block is behind a dry-run short-circuit (`CoCreateInstance` recorded, empty result in lab) with explicit `// SAFETY:` comments; the host's real-Windows run (§4.5, coordinator) should wire the IFolderView2 count/GetSelection walk before merging to `main`. 4 unit tests (`fake_providers_return_injected_results`, `clipboard_save_restore_preserves_user_data`, `real_providers_short_circuit_before_com_in_lab`, `explorer_items_export_file_and_folder_kinds`). Lab: `lab/scenarios/wint-05.toml` (`srch-wint-05`) `file explorer` -> `File Explorer`, lint clean, keystroke 6.6/8 ms; contact sheet `target/lab/run-28392/contact-sheet.png` reviewed. No new deps. Perf: no regression.
