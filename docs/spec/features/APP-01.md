---
id: APP-01
title: Index installed apps (Win32 + Store/MSIX)
area: Applications
priority: P0
phase: 1
status: done
depends_on: [SRCH-01]
crate: zug-apps
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [programs, apps]
raycast_tier: Free
---

# APP-01 — Index installed apps (Win32 + Store/MSIX)

## Raycast behaviour (parity target)
Start Menu and desktop apps; Store apps.

## Our spec
Union of: Start Menu .lnk (user+common), shell:AppsFolder (covers MSIX/UWP via AUMID), PATH executables (opt-in), desktop shortcuts. Dedupe by target/AUMID.

## Windows API / hook
IShellItem enumerate FOLDERID_AppsFolder; IShellLinkW resolve; PackageManager (WinRT) for MSIX metadata

## Rust crates
windows, lnk

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/app-01.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Implementation (`feat/app-01-indexer` via Codex Terra, merged to `main` `c019639` + merge):
  - `crates/zug-apps/src/{windows_enum,lnk,index}.rs`: Start Menu + Desktop + `shell:AppsFolder` (`FOLDERID_AppsFolder` COM enumeration) + opt-in PATH discovery (all native calls gated by `zug_platform::skip_if_dry_run`), binary `.lnk` parser + `IShellLinkW`, AUMID/target deduplication, and `SearchItem` export wired into `zug-app/src/search.rs`.
  - Evidence on `main`: `cargo xtask lab --filter app` (`run-22284`, `top="Arc"`, `query="arc"`, `ui-lint: clean (9 rules, 40 nodes)`, `keystroke=4.154ms <= 8ms`), contact sheet visually reviewed (`target/lab/run-16040/contact-sheet.png` / `run-22284/contact-sheet.png`), `cargo xtask check` passed.
