---
id: FILE-08
title: File actions
area: File search
priority: P0
phase: 2
status: not-started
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
- [ ] lab/scenarios/file-08.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
