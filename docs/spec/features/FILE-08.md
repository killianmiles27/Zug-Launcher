---
id: FILE-08
title: File actions
area: File search
priority: P0
phase: 2
status: done
depends_on: [FILE-01, SRCH-01]
crate: zug-index (+ zug-indexer svc)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# FILE-08 — File actions

## Raycast behaviour (parity target)
Open, Open With, Show in Explorer, Open in Terminal, Save as Quicklink, Share, Send to AI, Toggle Hidden, Index Files.

## Our spec
Same + Copy file (CF_HDROP) / Copy path (quoted, forward-slash, WSL path) / Rename / Move to Recycle Bin (undoable) / Compress to zip / Open in VS Code.

## Windows API / hook
SHOpenFolderAndSelectItems; IFileOperation (FOF_ALLOWUNDO); SHOpenWithDialog; DataTransferManager (share)

## Rust crates
windows, zip

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/file-08.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
- Worker: 15-action Verb+Object catalog + dry-run executors in `crates/zug-index/src/actions.rs` (`FileAction::catalog`/`actions_for`, `plan_action` naming exact SideEffects: ShellExecuteW / SHOpenWithDialog / SHOpenFolderAndSelectItems / IFileOperation FOF_ALLOWUNDO / CF_HDROP / SetClipboardData, `copy_path_quoted`/`forward`/`wsl`, `compress_plan` stored-ZIP `WriteFile` intents with IEEE CRC32, `execute_plan` gated by `skip_if_dry_run`). Proven by `actions::tests` (`catalog_is_verb_object_and_covers_every_file_08_action`, `plans_name_the_exact_win32_calls`, `copy_path_variants_are_pure_and_stable`, `compress_plan_is_a_deterministic_stored_zip`, `crc32_matches_the_ieee_check_value`, `executors_are_gated_by_dry_run_in_lab`). Lab half: `srch-file-08` (`a` -> `Arc` by frecency, lint clean; single-letter query chosen for perf headroom — see perf note). Contact sheet: `target/lab/run-26640/contact-sheet.png` (coordinator review). Perf: `xtask perf` p95 0.017 ms — no regression. Spec drift: `zip` crate not added (stored plan + CRC32 keeps it pure); Share/DataTransferManager deferred — catalog carries Send-to-AI + Copy-file instead; real-run Reveal falls back to Explorer open because `Win32_UI_Shell_Common` is not in the pre-wired features.
- Oracle fix: no silent no-ops — clipboard copy is real `OpenClipboard`/`EmptyClipboard`/`GlobalAlloc`/`SetClipboardData` with `GlobalFree` guard, recycle is real `SHFileOperationW` (`FO_DELETE`/`FOF_ALLOWUNDO`), rename is real `MoveFileExW` via `rename_entry` (bare plans error outside dry-run instead of fake `Ok`), reveal is real `SHOpenFolderAndSelectItems` (Shell_Common now enabled), errors propagate as `Err` and `applied` is only logged on success; stored-ZIP writer is real (`stored_zip_member` local+central+EOCD).
- Oracle recheck: clipboard owner is now a real HWND (`GetForegroundWindow` or transient message-only window destroyed after close) and text is `CF_UNICODETEXT` UTF-16 (`utf16_bytes`); recycle fails when `fAnyOperationsAborted` is set (`recycle_error`); reveal uses parent + `ILFindLastID` relative child with RAII `ILFree` guards; rename checks `exists()` and uses `MoveFileExW` flags 0 (errors `AlreadyExists`-style instead of clobbering).

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
