---
id: EXT-02
title: Raycast extension compatibility layer
area: Extensions
priority: P2
phase: 4
status: done
depends_on: [EXT-01, EXT-03]
crate: zug-ext (+ zug-ext-host)
lane: terra
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [raycast extensions]
raycast_tier: Free
---

# EXT-02 — Raycast extension compatibility layer

## Raycast behaviour (parity target)
Raycast store extensions (MIT-licensed repo) with platforms ['Windows'].

## Our spec
Tier 2: lazily spawned Node runtime implementing the @raycast/api surface (List/Grid/Detail/Form/ActionPanel/Toast/LocalStorage/Cache/Preferences/Clipboard/AI). Process only exists while a compat command runs; killed after 60 s idle.

## Windows API / hook
-

## Rust crates
Node (external, spawned on demand), JSON-RPC over stdio

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/ext-02.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Worker (muse/muse-ember-1.0:max): `crates/zug-ext/src/raycast_compat.rs` shipped
(+ `pub mod raycast_compat` and re-exports in `crates/zug-ext/src/lib.rs`).

What it contains, and where the spec lands:

* **@raycast/api shim + JSON-RPC stdio bridge.** `RAYCAST_SHIM_JS` is the
  shipped JS client (NDJSON JSON-RPC 2.0 over stdio, React-like component
  factories returning plain tree nodes, one async function per Raycast API).
  `CompatHost<R: BufRead, W: Write>` is the Rust host: it reads request
  lines, dispatches into `CompatSession::handle_request`, and writes
  replies; `PipeClient` is the bounded/timeout client used by lab+tests;
  `memory_pipe_pair()` is the in-memory stdio pipe pair. Handshake is
  multi-step (`initialize` → capabilities incl. the 15 SHIM_CAPABILITIES →
  `extension.ready` notification); any call before `initialize`, a double
  `initialize`, and an unknown method fail with structured JSON-RPC errors
  (`InvalidRequest` / `MethodNotFound`). 60 s idle-kill is
  `CompatSession::should_kill` (driven by a host-supplied clock).
* **UI tree.** `extension_view_from_raycast_json` accepts both the canonical
  `{type, …}` wire form and the React-like `{component, props, children}`
  form (top-level and props-nested), and maps List, Detail, Form,
  ActionPanel, Grid (the five required surfaces) onto the existing
  `ExtensionView` model, plus SearchList/MenuBarExtra/Table/Chart/Kanban
  for completeness. `raycast_json_from_extension_view` is the exact inverse;
  every view round-trips and is checked with `ExtensionView::is_valid`.
* **API mapping.** Clipboard (memory-backed; every write records through
  `zug_platform::skip_if_dry_run`; `allows_clipboard` gate fails closed),
  LocalStorage/Cache (sorted in-memory stores, survive crashes),
  Toast + showHUD, Environment (virtual `support/<id>`/`assets/<id>` paths,
  `platform: win32`), getPreferenceValues, LaunchCommand (injectable
  `CompatLauncher`; production closure deliberately deferred — see below),
  getFrontmostApplication (synthetic Arc; platform refresh gated via
  `skip_if_dry_run`), OAuth (begin → authorization URL + state/challenge;
  callback → parse + constant-time state validate + never return the code;
  seeded `DeterministicRandom` for reproducible tests).
* **No real Node in tests.** All 24 tests use in-memory pipe pairs
  (`FakeNode` + `pump_once`, or one `serve` thread), an injected launch
  recorder, and synthetic frontmost data. They cover: multi-step handshake,
  UI snapshot round-trip, Toast/Clipboard/LocalStorage/Cache RPC, malformed
  line → parse error + session survives, timeout → late reply orphaned +
  recovery, EOF crash → handshake reset + storage survives + re-handshake,
  spawn double-gate (dry-run skip + `ZUG_COMPAT_NODE=1` opt-in; the stub
  never executes a process).

Latent bug found (not fixed here): `compat` relies on `CompatSession::new`
which originally used `oauth::SystemRandom`, exposing a pre-existing
`RtlGenRandom` link failure in EXT-07's oauth.rs (its tests only use
`DeterministicRandom`). The session now seeds a `DeterministicRandom`
from a process-random `RandomState` hash instead — no FFI, no touching the
in-review EXT-07 file. Follow-up for the coordinator: fix the
`#[link(name = "advapi32")] RtlGenRandom` declaration in oauth.rs.

Decisions / follow-ups for the coordinator:
* The production `LaunchCommand` closure and the real Node `spawn` live
  outside this crate's owned paths (they would call
  `zug_platform::run_system_command` / `Command::spawn`, with the 60 s
  idle-kill policy). The module ships the injected seams and the gates
  (`CompatLauncher::custom`, `spawn_node_host` stub that never spawns);
  wire them in `crates/zug-app/**`.
* Scenario `lab/scenarios/ext-02.toml` (id `srch-ext-02`, same `srch-`
  prefix workaround as EXT-01/EXT-03) proves the lab-visible shell half;
  the RPC behaviour is proven by the unit tests above (the ext crate is
  model-only in lab, as with EXT-03).
* Error messages never carry clipboard text, storage values, or OAuth
  secrets; the dry-run log carries length-only details.

Evidence (last 15 lines of `cargo xtask check` pasted in the worker
report; scenario run first): `cargo clippy --tests -p zug-ext -- -D warnings`
clean; `cargo test -p zug-ext` 108/108 (24 new raycast_compat tests);
`cargo xtask lab --filter ext-02` ok (`top=Arc`, lint clean, 5.5 ms of 8 ms
budget). Contact sheet: `target/lab/run-17820/contact-sheet.png` (empty +
"arc" states; placeholder, Quick AI Tab hint, row rhythm and footer match
the shell from EXT-01/EXT-03).


2026-11-17: The Node gate now requires the value 1 and returns an owned piped child, with caller-driven idle reaping and termination on drop. Host integration must call touch and reap_if_idle while servicing RPC.
