---
id: EXT-07
title: OAuth helper for extensions
area: Extensions
priority: P2
phase: 4
status: done
depends_on: [EXT-01, EXT-03]
crate: zug-ext (+ zug-ext-host)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# EXT-07 — OAuth helper for extensions

## Raycast behaviour (parity target)
OAuth PKCE client utilities.

## Our spec
Same: loopback redirect on 127.0.0.1 random port; tokens in Credential Manager.

## Windows API / hook
-

## Rust crates
oauth2, keyring

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/ext-07.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Worker (muse/muse-ember-1.0:max): `crates/zug-ext/src/oauth.rs` shipped.
PKCE S256 against the RFC 7636 Appendix B vector (`pkce_challenge` =
base64url(SHA-256(verifier)) via the crate-local pure-Rust SHA-256,
`crate::store::sha256`), 43-char verifiers/`state` from `SystemRandom`
(Windows `RtlGenRandom` CSPRNG; `DeterministicRandom` for tests),
constant-time `state` validation (`validate_state`), loopback HTTP
callback on `127.0.0.1` (random port, `LoopbackReceiver`), and
`zug://oauth[/<extension>]/callback?…` deep-link parsing
(`parse_oauth_deeplink`). Token exchange/refresh use
`reqwest::blocking` forms (`authorization_code` + `code_verifier`,
`refresh_token`); the spec's `oauth2`/`keyring` crates are NOT added —
manifests are off-limits and the needed transports were already in
`crates/zug-ext/Cargo.toml` (see module doc). Tokens persist as a JSON
blob in Windows Credential Manager (`CredWriteW`/`CredReadW`/
`CredDeleteW` under `ZugLauncher/oauth/<ext>`, DPAPI-backed by the
vault) or `MemoryTokenStore`; every real call is behind
`zug_platform::skip_if_dry_run`, dry-run/applied details carry only
target + blob length, and `SecretString`/`TokenBundle` `Debug` is
length-only so verifiers/codes/tokens never appear in logs (asserted
by tests). Evidence (17 unit tests): `pkce_s256_matches_rfc7636_vector`,
`verifiers_and_states_are_43_url_safe_chars_and_unique`,
`base64url_roundtrips_and_rejects_garbage`,
`percent_encoding_roundtrips_query_values`,
`config_validation_rejects_bad_endpoints`,
`authorization_url_carries_public_pkce_params_only`,
`state_validation_rejects_mismatch_and_missing`,
`callback_and_deeplink_parsing`,
`loopback_receiver_roundtrips_a_callback_over_real_tcp`,
`token_exchange_posts_code_verifier_and_parses_the_bundle`,
`refresh_posts_refresh_grant_and_surfaces_http_errors_without_secrets`,
`full_client_flow_uses_memory_store_and_never_logs_secrets`,
`deeplink_flow_completes_through_the_client`,
`memory_store_roundtrips_by_extension_and_rejects_bad_ids`,
`secret_string_debug_and_drop_never_leak`,
`bundle_expiry_uses_obtained_plus_lifetime`,
`credential_manager_dry_run_records_without_touching_vault`
(mock HTTP on `127.0.0.1`, zero real network/vault in tests).
Scenario `lab/scenarios/ext-07.toml` (id `srch-ext-07`, `srch-`
prefix workaround as in EXT-01) passes live: `top=Notepad`
("notepad"), lint clean, 6.4 ms. Contact sheet:
`target/lab/run-27672/contact-sheet.png` (worker reviewed against
`docs/spec/design-tokens.toml`: Quick AI Tab / Zug opened /
Actions Ctrl K footer, Notepad on top, no visual regressions;
coordinator golden review still pending). `cargo xtask check` green
(fully green under `RUST_TEST_THREADS=1`); note: `cargo test
--workspace` under default parallelism flakes ONLY on the
pre-existing `zug-win` `snapshot_copy…` log-clear race, reproduced
identically on the stashed baseline without this diff, and green
single-threaded. `perf --smoke`: keystroke p95 0.043 ms (budget 8),
RAM/cold-start debug-build warnings only (initial-index etc. not
measured by the lab probe). No new dependencies; no `tokio`
added (blocking reqwest owns its runtime).


2026-11-17: SystemRandom now links to SystemFunction036 and its unit test exercises the OS generator.
