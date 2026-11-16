---
id: WINT-03
title: Games launcher
area: Windows integration
priority: P2
phase: 5
status: in-review
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [games, steam]
raycast_tier: Free
---

# WINT-03 — Games launcher

## Raycast behaviour (parity target)
Finds games from Steam, Epic, GOG, Battle.net, Ubisoft, EA, itch, Xbox, GeForce NOW, Riot, Rockstar, Battlestate, Roblox + Game Config Store.

## Our spec
Same; parse Steam libraryfolders.vdf + appmanifest_*.acf, Epic manifests, GOG registry, Xbox via MSIX.

## Windows API / hook
Registry + launcher manifest files

## Rust crates
keyvalues-parser (VDF), serde_json

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/wint-03.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Implemented 2026-09-18 on branch `feat/wint-03-more` (batch WINT-03/05/07/08/10/12/13/14): `crates/zug-win/src/games.rs` with hand-rolled VDF pairs parser (`parse_libraryfolders_vdf`, `parse_appmanifest`), Epic `.item` JSON (`parse_epic_item`), GOG registry-values model (`parse_gog_registry`), Xbox MSIX `AppxManifest.xml` (`parse_xbox_manifest`), generic launchers + `SearchItem` export and dry-run-gated `launch_game`. 6 unit tests (`steam_libraryfolders_lists_every_root`, `steam_appmanifest_parses_name_and_exe`, `epic_item_parses_display_name_and_location`, `gog_registry_and_xbox_manifest_parse`, `search_items_tag_the_launcher_and_rank`, `launch_records_a_dry_run_shell_call`). Lab: `lab/scenarios/wint-03.toml` (`srch-wint-03`) `steam` -> `Steam`, lint clean, keystroke 6.6/8 ms; contact sheet `target/lab/run-5728/contact-sheet.png` reviewed (navy glass, `Quick AI Tab`, footer `Actions Ctrl K`, `Application` tags). Spec deviation: `keyvalues-parser` is not in the dependency set (Cargo.toml unchanged) so VDF parsing is hand-rolled flat-pair extraction (sufficient for manifests; nested blocks ignored). No new deps. Perf: no regression (6.6 ms within 8 ms budget).
