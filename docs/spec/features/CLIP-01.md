---
id: CLIP-01
title: Clipboard capture (all formats)
area: Clipboard history
priority: P0
phase: 2
status: in-review
depends_on: [CORE-21, LAB-10]
crate: zug-clip
lane: muse+sol-review
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [clipboard, copy history, paste]
raycast_tier: Free
---

# CLIP-01 — Clipboard capture (all formats)

## Raycast behaviour (parity target)
Records text, images, files, links, emails, colors; keeps all original formats; groups multi-item copies.

## Our spec
Same. Store each format blob; dedupe by hash; capture source app + timestamp.

## Windows API / hook
AddClipboardFormatListener → WM_CLIPBOARDUPDATE; OpenClipboard/EnumClipboardFormats/GetClipboardData (CF_UNICODETEXT, 'HTML Format', 'Rich Text Format', CF_DIBV5, 'PNG', CF_HDROP)

## Rust crates
windows, clipboard-win

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/clip-01.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

Worker (muse/muse-ember-1.0:max), branch feat/clip-01-capture:
- Implemented crates/zug-clip (lib.rs + kind/item/store/capture/error modules): all-format capture with per-format blobs kept verbatim, kind classification (text/image/files/link/email/color), one copy event grouped into one ClipboardItem with every format, FNV-1a content-hash dedupe (UNIQUE hash column; duplicates insert nothing and keep the original timestamp), source app + Unix-ms timestamp, SQLite WAL store (clipboard_items + clipboard_formats). CF_HDROP bytes are parsed as a real DROPFILES struct (UTF-16 when fWide, else ANSI) with a NUL-separated UTF-8 fallback for fixtures.
- Listener + reader strictly gated behind skip_if_dry_run before any Win32 call (AddClipboardFormatListener/RemoveClipboardFormatListener/OpenClipboard/GetForegroundWindow); dry-run returns status enums / ClipError::DryRun and records the dry-run log. Every unsafe Win32 block carries a // SAFETY: comment for oracle review. Real OpenClipboard path: 5×30 ms retry, EnumClipboardFormats/GetClipboardData/GlobalLock→copy→GlobalUnlock, CloseClipboard exactly once.
- Evidence: cargo xtask check green (fmt, clippy -D warnings, workspace tests incl. 15 zug-clip tests, spec, perf smoke, lab selftest, ui-lint 40 nodes clean); cargo xtask lab --filter clip-01 → target/lab/run-4284/contact-sheet.png, lint=clean, perf ok. Pending coordinator: contact-sheet review vs design-tokens.toml.
- Spec issue: the spec lists clipboard-win as the Rust crate, but the windows crate covers every required API (EnumClipboardFormats, GetClipboardData, clipboard format names) and a clipboard-win dependency would double-open the clipboard; no new dependency was added per AGENTS.md §2.7. Suggest dropping clipboard-win from the spec (coordinator to edit the spec). Clipboard history UI rows are CLIP-02/03's surface; the scenario's clipboard assertions live in unit tests until zug-app wiring lands.
