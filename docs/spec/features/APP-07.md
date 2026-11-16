---
id: APP-07
title: Uninstall app
area: Applications
priority: P2
phase: 2
status: not-started
depends_on: [SRCH-01]
crate: zug-apps
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [remove app]
raycast_tier: Free
---

# APP-07 — Uninstall app

## Raycast behaviour (parity target)
-

## Our spec
Action 'Uninstall': runs registry UninstallString (Win32) or PackageManager.RemovePackageAsync (MSIX) after confirm.

## Windows API / hook
HKLM/HKCU ...\Uninstall; Windows.Management.Deployment.PackageManager

## Rust crates
windows, winreg

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/app-07.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
