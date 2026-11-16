---
id: APP-01
title: Index installed apps (Win32 + Store/MSIX)
area: Applications
priority: P0
phase: 1
status: not-started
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
- [ ] lab/scenarios/app-01.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
