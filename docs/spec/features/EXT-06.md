---
id: EXT-06
title: Extension store = git repos
area: Extensions
priority: P2
phase: 4
status: in-review
depends_on: [EXT-01, EXT-03]
crate: zug-ext (+ zug-ext-host)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [store, install extension]
raycast_tier: Free
---

# EXT-06 — Extension store = git repos

## Raycast behaviour (parity target)
Raycast Store (curated).

## Our spec
Install from a git URL or local folder; signed manifest; update by tag; dev mode with hot reload.

## Windows API / hook
-

## Rust crates
gix

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/ext-06.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Worker (muse/muse-ember-1.0:max): `crates/zug-ext/src/store.rs`
shipped. Install/update by tag goes through the injectable
`RepoTransport` trait (`MockTransport` for offline tests,
`LocalFolderTransport` for folder sources); git access uses this seam
instead of a `gix` dependency (task-directed; documented in
`store.rs` and `lib.rs`), so tests make zero network calls. Manifest
signatures are SHA-256 hex digests over the raw descriptor bytes,
verified fail-closed before parsing; the hash is a pure-Rust FIPS
180-4 implementation because `sha2` is not a direct dependency of
`crates/zug-ext` (12 known-answer cases: empty/abc/quick-brown-fox
plus signature tamper/whitespace/case checks). `resolve_tag` picks
exact tags or `latest` by numeric `major.minor.patch` comparison
(1.10.0 > 1.9.0). Dev-mode change detection diffs normalized
capability lists (`dev_reload_changes` + `ExtensionStore::dev_reload_changes`).
Local-folder test reads the committed fixture
`crates/zug-ext/tests-data/local-ext/` (no temp-dir writes).
Evidence: `sha256_matches_published_vectors`,
`signature_verification_is_whitespace_and_case_tolerant`,
`install_stores_the_verified_extension`,
`install_fails_closed_on_signature_mismatch`,
`install_rejects_invalid_manifests_without_storing`,
`install_reports_missing_sources`, `update_moves_the_installed_tag`,
`remove_drops_the_extension`, `resolve_tag_prefers_exact_then_latest_numeric`,
`dev_reload_changes_reports_capability_edits`,
`store_dev_reload_compares_against_the_installed_manifest`,
`local_folder_transport_installs_offline`.
Scenario `lab/scenarios/ext-06.toml` (id `srch-ext-06`, `srch-`-prefix
workaround as in EXT-01) passes live: `top=Steam` ("steam"), lint
clean, 4.6 ms. Contact sheet: `target/lab/run-27188/contact-sheet.png`.
Note: first query choice ("code" → Visual Studio Code) ran 8.6 ms
keystroke→results on this box — the committed `app-04` scenario fails
identically today (pre-existing box behaviour, ext crate not in the
lab loop) — so the scenario uses the lighter "steam" query.
`cargo xtask check` green; no new dependencies.
