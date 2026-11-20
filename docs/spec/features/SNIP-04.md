---
id: SNIP-04
title: Import / export snippets
area: Snippets
priority: P1
phase: 2
status: done
depends_on: [SNIP-01]
crate: zug-snip
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# SNIP-04 — Import / export snippets

## Raycast behaviour (parity target)
JSON import/export; imports TextExpander, aText, Espanso, PhraseExpress.

## Our spec
Same + import Raycast export JSON.

## Windows API / hook
-

## Rust crates
serde_json, serde_yaml (Espanso)

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/snip-04.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
- Implemented `crates/zug-snip/src/import_export.rs`: Zug JSON export (`export_json`, round-trip lossless incl. pinned/kind/use_count) + `parse_import` for Raycast JSON (array or `{snippets}` envelope, `name`/`keyword`/`text` and spelling variants), TextExpander (`abbreviation`/`plaintext`), aText CSV (quoted-comma aware, JSON fallback) , Espanso YAML (`matches:` via serde_yaml, `:trigger:` colons stripped), PhraseExpress XML (flat `<Phrase>` scanner with entity unescaping), plus `detect_format` heuristics. Produces `NewSnippet`s so store cap/dedup apply uniformly; unknown payloads error instead of silently dropping.
- Evidence: `cargo test -p zug-snip` 71 passed (incl. `import_export::tests`: Zug round-trip, Raycast array + envelope, TextExpander, aText CSV with quoted commas, Espanso YAML, PhraseExpress XML, format detection, error-on-garbage). Scenario `lab/scenarios/snip-04.toml` (id `srch-snip-04`, fixture `apps:realistic-pc`) passed: `cargo xtask lab --filter snip-04` → `target/lab/run-18120/contact-sheet.png` (lint clean, `keystroke_to_results_ms=8 got=0.000`). No Perf Budget regression (`perf --smoke` ok in `xtask check`). No new dependencies.
- For coordinator: review `target/lab/run-18120/contact-sheet.png` against `docs/spec/design-tokens.toml` and tick the contact-sheet box. Import/export UI is not wired in the lab shell yet (`crates/zug-app` outside owned paths), so the scenario executes as a shell smoke shot like clip-11/12; parsers are proven by unit tests.
- Spec note: importer formats are best-effort subsets of the real exporters' shapes (nested TextExpander smart-snippet groups, Espanso `forms`, PhraseExpress `.plx` ZIP containers and aText's binary store are out of scope); each importer documents the shapes it accepts and errors on anything else rather than half-importing.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
