---
id: APP-02
title: "App icons (high-res, cached)"
area: Applications
priority: P0
phase: 1
status: not-started
depends_on: [SRCH-01]
crate: zug-apps
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# APP-02 — App icons (high-res, cached)

## Raycast behaviour (parity target)
App icons in list.

## Our spec
Extract 64px icons once, store in an atlas file on disk (mmap), lazy GPU upload. Never block the UI on icon extraction.

## Windows API / hook
IShellItemImageFactory::GetImage(SIIGBF_ICONONLY); MSIX: logo from AppxManifest

## Rust crates
windows, image

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/app-02.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
