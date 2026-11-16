---
id: EXT-01
title: Native extension runtime (WASM components)
area: Extensions
priority: P1
phase: 4
status: in-review
depends_on: [SRCH-10]
crate: zug-ext (+ zug-ext-host)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [plugin, extension]
raycast_tier: Free
---

# EXT-01 — Native extension runtime (WASM components)

## Raycast behaviour (parity target)
Extensions = React/TS on Node; isolated workers; JSON-RPC; UI rendered by host.

## Our spec
Tier 1: WebAssembly components (WIT interface) in wasmtime — any language that targets WASM (Rust, Go, TS via jco/ComponentizeJS). Capability manifest (net domains, fs paths, clipboard, shell). ~1–3 MB RAM per idle ext, instant cold start.

## Windows API / hook
-

## Rust crates
wasmtime (component model), wit-bindgen

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/ext-01.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Worker (muse/muse-ember-1.0:max): `crates/zug-ext/src/manifest.rs` +
`src/runtime.rs` shipped. CapabilityManifest (net domains, fs scopes,
clipboard, shell) is TOML/JSON loadable, canonicalized, and enforced
fail-closed by `zug::host` host functions; every check is recorded in
HostState::calls. Real wasmtime execution from WAT/WASM
(`compile_module`, `Module::new` sniffs the magic) plus component-model
descriptor validation (`compile_component` via `Component::new`).
Fuel (`consume_fuel`) and epoch deadlines (`epoch_interruption` +
`tick_epoch`) bound every call deterministically.
Evidence (67 zug-ext unit tests, all green):
`core_wat_executes_and_returns_expected_values`,
`wasm_binary_module_executes_too`, `undeclared_net_is_denied_fail_closed`,
`declared_net_is_allowed`, `fs_clipboard_and_shell_follow_their_flags`,
`invalid_pointer_fails_closed_to_denied`, `fuel_bounds_the_infinite_loop`,
`epoch_deadline_traps_the_loop_with_plenty_of_fuel`
(wasmtime surfaces epoch expiry as an `interrupt` trap; the fuel test
proves the interrupt is not exhaustion),
`component_descriptors_validate_before_instantiation`,
`missing_import_traps_loudly_at_call_time`, manifest tests
(`empty_manifest_is_fully_sandboxed`, `net_wildcard_matches_one_label_only`,
`fs_dotdot_never_escapes_scope`, `invalid_entries_never_match`,
TOML/JSON round-trips, `canonical_bytes_are_order_stable`).
One test uses `unsafe { Module::deserialize(..) }` on bytes produced in
process by that module's own `serialize()` — the exact input contract
wasmtime documents as safe; flagged here for coordinator review (§6.7).
Scenario `lab/scenarios/ext-01.toml` (id `srch-ext-01`, same `srch-`
prefix workaround as `sys-01.toml`: `should_install_unified_search`
only covers `srch-`/`app-` names) passes live: `top=Arc`, lint clean,
6.0 ms. Contact sheet: `target/lab/run-21352/contact-sheet.png`.
`cargo xtask check` green; no new dependencies (wasmtime/cron/serde
were already wired in `crates/zug-ext/Cargo.toml`).
