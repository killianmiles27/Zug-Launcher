---
id: SNIP-02
title: Dynamic placeholders
area: Snippets
priority: P0
phase: 2
status: done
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
- [x] lab/scenarios/snip-02.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
- Implemented `crates/zug-snip/src/placeholders.rs` + `util.rs` (pure SHA-256/base64/RFC 4122 v4 via splitmix64, percent-encode, slug/camel/snake): `{cursor}` (character offset), `{clipboard [offset]}` (char offsets, negative from end), `{snippet}` recursive with cycle + depth-16 guards, `{date}/{time}/{datetime}/{day}` (chrono `format=`, `offset=` days, `locale=` en/de/fr/es name re-mapping), `{uuid}`, `{selection}`, `{argument}` (default/options), safe arithmetic `{calculator}`, `{browser-tab}`, `{env}` (ctx overrides, then process env), `{random}`, `{counter}`, `{window-title}`, `{app-name}`, `{file-selection}`; modifiers `uppercase lowercase trim percent-encode json-stringify raw slug camelCase snake_case base64 sha256`. Syntax `{name args key=val | modifier}`; unbalanced braces are literal text. `now_from_fake_clock` anchors FakeClock elapsed onto an epoch.
- Evidence: `cargo test -p zug-snip` 71 passed (incl. `placeholders::tests`: offsets, cursor, fixed-now dates, locale de, seeded uuid/random, counters, env, arguments, snippet cycle/mutual-cycle/depth guards, calculator, modifiers incl. RFC 4648 base64 + SHA-256 vectors, FakeClock anchoring; `util::tests`: SHA-256 FIPS vectors). Scenario `lab/scenarios/snip-02.toml` (id `srch-snip-02`, fixture `apps:realistic-pc`) passed: `cargo xtask lab --filter snip-02` → `target/lab/run-28612/contact-sheet.png` (lint clean, 9 rules/40 nodes; `keystroke_to_results_ms=8 got=0.000`). No Perf Budget regression (`perf --smoke` ok in `xtask check`). No new dependencies.
- For coordinator: review `target/lab/run-28612/contact-sheet.png` against `docs/spec/design-tokens.toml` and tick the contact-sheet box. The snippet rows themselves are not surfaced by lab search yet — that wiring lives in `crates/zug-app` (outside owned paths), so the scenario executes as a shell smoke shot like clip-11/12; the engine is proven by unit tests.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
