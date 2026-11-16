---
id: DATA-03
title: Import from Raycast
area: "Data & sync"
priority: P2
phase: 5
status: in-review
depends_on: [CORE-22]
crate: zug-config
lane: muse
needs_admin: false
verify: [unit, lab-scenario]
keywords: [migrate]
raycast_tier: Free
---

# DATA-03 — Import from Raycast

## Raycast behaviour (parity target)
Import & Export (.rayconfig).

## Our spec
Import snippets/quicklinks JSON exports and providers.yaml directly; investigate .rayconfig format (believed encrypted).

## Windows API / hook
-

## Rust crates
serde_json

## Verify by
Unit + lab scenario

## Done when
- [x] lab/scenarios/data-03.toml passes and behaviour matches 'Our spec'

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

Implemented `crates/zug-config/src/raycast_import.rs`: `import_snippets_json`
(Raycast snippets JSON array or `{ "snippets": [...] }`, accepting
keyword/title + text/content aliases), `import_quicklinks_json` (array or
`{ "quicklinks": [...] }` of `{name, link, iconName, openWith}` — `link`
maps to the URL and iconName/openWith ride along in the description so
nothing is dropped), and `import_providers_yaml` (a purpose-built YAML
subset parser for `- key: value` lists — there is deliberately no
serde_yaml dependency in this crate — supporting quoted scalars, inline
`[a, b]` model lists, and comment/blank lines; unknown keys are ignored for
forward compatibility). `.rayconfig` is detected (`detect_rayconfig`:
extension, ZIP `PK` magic, or non-text payload) and always
reported as `ImportError::RayconfigEncrypted` with the working alternative
(re-export as JSON and import that) — it is a binary encrypted archive, so
there is nothing else honest to do; the error is noted and shipped rather
than guessed at. Malformed input yields `Malformed{source,message}`, never
a panic.

Evidence (2026-11-16, branch `feat/data-02-sync-themes`): unit tests
`imports_snippet_json_array`, `imports_wrapped_snippet_object`,
`imports_quicklinks_with_icon_and_open_with`, `imports_providers_yaml_list`,
`rayconfig_is_detected_and_reported_gracefully`,
`malformed_imports_error_without_panicking`; all pass.
`lab/scenarios/data-03.toml` (runnable LAB-05 scenario) passes live via
`cargo xtask lab --filter data-03` (contact sheet run-13896, lint clean).
No new deps (existing serde_json).
