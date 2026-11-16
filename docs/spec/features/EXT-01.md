---
id: EXT-01
title: Native extension runtime (WASM components)
area: Extensions
priority: P1
phase: 4
status: not-started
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
- [ ] lab/scenarios/ext-01.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
