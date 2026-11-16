---
id: LAB-02
title: zugctl automation pipe
area: "Lab & testing"
priority: P0
phase: 1
status: in-review
depends_on: [LAB-01]
crate: "zug-lab, xtask"
lane: muse
needs_admin: false
verify: [lab-selftest]
keywords: [automation, zugctl]
raycast_tier: "-"
---

# LAB-02 — zugctl automation pipe

## Raycast behaviour (parity target)
-

## Our spec
Named-pipe JSON-RPC + zugctl CLI: open, close, type, key, select, action, state --json (query, selection, sections, rows with scores), wait --idle, logs. Everything a person can do with the keyboard, an agent can do with zugctl.

## Windows API / hook
CreateNamedPipeW (ACL: current user)

## Rust crates
zug-lab, serde_json, clap

## Verify by
Self-test (xtask lab --selftest)

## Done when
- [x] Works from a fresh worktree with one command
- [x] documented in AGENTS.md
- [x] used by at least one other scenario

## Notes
### 2026-11-16 — implemented on branch `feat/lab-02-zugctl`

What exists now:

- `crates/zug-lab`: `state.rs` (`LabAppState` + `StateSnapshot` with query,
  visibility, selection, view/actions_open, sections, rows with `ScoreBreakdown`
  {total, match_score, frecency}, toasts, events, idle), `rpc.rs` (one-JSON-per-
  connection protocol: `RpcRequest`/`RpcResponse`, `handle_request`,
  `parse_duration_ms` for `--since`, `read_logs_since` filtering by the
  `[epoch-ms]` prefix), `pipe.rs` (message-mode current-user pipe on
  `\\.\pipe\zug-lab-<name>`: server `CreateNamedPipeW` + `ConnectNamedPipe` +
  `ReadFile`/`WriteFile`, client blocking `CallNamedPipeW` with ~5 s retry;
  default security descriptor = current user only, no elevation/network).
- `crates/zugctl` (`[[bin]] name = "zugctl"`, clap): `open`, `close`,
  `type <text>` (appends), `key <chord>` (`esc`, `enter`, `down`/`tab`,
  `up`/`shift+tab`, `ctrl+k`, `ctrl+1`…`ctrl+9`, `backspace`, …), `select
  <index>`, `action <id>`, `state --json` (pretty `StateSnapshot`), `wait
  --idle`, `logs [--since <dur>]`. Mutating commands print the
  `{"ok":true,"state":{…}}` envelope; `state` prints the snapshot alone.
- `crates/zug-app/src/lab.rs`: `LabRuntime` holds `Arc<LabAppState>` and
  starts the pipe server in `start()` (before `ready`), so `zugctl` can
  connect as soon as `status.json` says `ready`. The view and the pipe share
  the same `Arc` (GPUI reads it when the search UI lands).
- `xtask/src/lab.rs`: third selftest scenario `lab-02-zugctl` drives a real
  `zug.exe --lab selftest-zugctl` through `zugctl` (state → open → key down
  → select 0 → type `hdr` (Toggle HDR top, score > 0) → key `ctrl+k`
  (actions view) → action `toggle-hdr` (event + toast) → combined state →
  wait --idle → logs --since 30s (`cmd=type`/`cmd=action` in log) → close →
  open → key esc → quit). 45 checks.

Evidence (this branch):

- `cargo xtask check` green: fmt/clippy `-D warnings`/workspace tests/spec
  check/lab-selftest all pass; lab-selftest reports `single-instance: 30
  checks`, `concurrent-instances: 15 checks`, `lab-02-zugctl: 45 checks`
  (90 total, artifacts `target/lab-selftest/run-<pid>/`).
- Unit: `zug_lab` 42 tests (state ranking `typing_hdr_ranks_toggle_hdr_first`,
  navigation/ctrl+k/enter/esc, RPC `dispatches_every_command`, duration
  parsing, log filtering), `zugctl` request parsing, `zug_app` lab tests.
  Test binary currently spawns the pipe server for `LabRuntime::start` tests
  (`zug-lab-font`/`zug-lab-attach`); threads stay for process lifetime.

Done-when evidence:

- *Works from a fresh worktree with one command* → `cargo xtask check`
  (and `cargo xtask lab --selftest` alone) builds `zug.exe` and `zugctl.exe`
  when `target/` is empty, then runs all three scenarios.
- *documented in AGENTS.md* → AGENTS.md §4 already documents the `zugctl`
  commands (`open`, `type`, `key`, `state --json`, `logs --since`) and
  `docs/spec/test-harness.md` the same; both are coordinator-owned, so they
  were cited, not edited (per AGENTS.md §2.8).
- *used by at least one other scenario* → `lab-02-zugctl` runs alongside
  `single-instance`/`concurrent-instances` in `xtask lab --selftest`, which
  `cargo xtask check` drives on every worker run; the scenario asserts live
  pipe behaviour (open/type/key/select/action/state/wait/logs/close).

New deps:

- `clap` 4 (derive) for `zugctl` (spec `docs/spec/stack.md` `zug-lab,
  serde_json, clap`); `serde_json` already used.
- `windows` 0.61 (same version as `zug-platform`) with only
  `Win32_Foundation`, `Win32_Security`, `Win32_Storage_FileSystem`,
  `Win32_System_Pipes`, `Win32_System_IO` for the pipe transport.

Spec issues / follow-ups:

- Pipe ACL is the default (current-user) descriptor; an explicit owner-only
  DACL would be stronger but adds advapi32 surface for no lab benefit.
- `logs --since` goes through the pipe (512 KiB reply buffer), not a local
  file read: keeps client path-free and large labs bounded. `wait --idle`
  is immediate (lab state has no background work yet); wire it to real
  busy flags in SRCH-*.
- `state` snapshot has no `layout`/`shot`/`perf` yet (LAB-03/07/08).

