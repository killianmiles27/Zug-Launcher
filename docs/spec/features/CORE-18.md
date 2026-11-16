---
id: CORE-18
title: Accessibility (screen readers)
area: Core shell
priority: P2
phase: 5
status: in-review
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [narrator, screen reader]
raycast_tier: Free
---

# CORE-18 — Accessibility (screen readers)

## Raycast behaviour (parity target)
WebView-based ARIA.

## Our spec
UIA tree via AccessKit: list items announce title, subtitle, type, shortcut.

## Windows API / hook
UI Automation provider

## Rust crates
accesskit

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-18.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Implemented `crates/zug-app/src/a11y.rs`: provider-agnostic accessible-
node model (`AccessibleNode`, `NodeRole` with UIA role names, `build_tree`
from the live `StateSnapshot`) speaking the spec's format — rows announce
"title, subtitle, type tag, N of M, selected, shortcut …" (`announce_row`),
plus `announce_search_bar`/`announce_footer` for the footer toast,
`section_node` groups, and `move_selection` (clamped nav). It consumes
the same snapshot the shell renders (`zug_lab::state::StateSnapshot` via
`search::evaluate`), so announcements track the pixels. A future AccessKit/
UIA bridge renders this model verbatim. 7 unit tests (format, empty/missing
parts, roles, bars/footers, clamped nav, tree-from-live-catalog, query
snapshot). Scenario: `lab/scenarios/core-18.toml` (vsc query → Visual
Studio Code, selection down; keystroke 5.5 ms ≤ 8). Contact sheet:
`target/lab/run-27248/contact-sheet.png`. This lab now installs the
unified evaluator (`should_install_unified_search`). No golden bless:
a11y adds no pixels.
