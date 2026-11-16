---
id: SNIP-02
title: Dynamic placeholders
area: Snippets
priority: P0
phase: 2
status: not-started
depends_on: [SNIP-01]
crate: zug-snip
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [variables, template]
raycast_tier: Free
---

# SNIP-02 — Dynamic placeholders

## Raycast behaviour (parity target)
{clipboard [offset]}, {snippet name}, {cursor}, {date}, {time}, {datetime}, {day}, {uuid}, {selection}, {argument name/default/options}, {calculator}, {browser-tab}; modifiers uppercase|lowercase|trim|percent-encode|json-stringify|raw; date offset/format/locale.

## Our spec
All of Raycast's + {env NAME}, {random min max}, {counter name}, {window-title}, {app-name}, {file-selection} (Explorer selection), modifiers: slug, camelCase, snake_case, base64, sha256.

## Windows API / hook
Explorer selection via IShellWindows → IFolderView

## Rust crates
chrono, uuid

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/snip-02.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
