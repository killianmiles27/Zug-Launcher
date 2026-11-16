---
id: LAB-08
title: Perf probe
area: "Lab & testing"
priority: P1
phase: 1
status: in-review
depends_on: [LAB-02]
crate: "zug-lab, xtask"
lane: muse
needs_admin: false
verify: [lab-selftest]
keywords: [perf, benchmark]
raycast_tier: "-"
---

# LAB-08 — Perf probe

## Raycast behaviour (parity target)
-

## Our spec
zugctl perf --json: hotkey→present, keystroke→results, frame times, RSS per process. xtask perf fails when docs/spec/perf-budgets.toml numbers are exceeded.

## Windows API / hook
QueryPerformanceCounter; GetProcessMemoryInfo

## Rust crates
zug-lab

## Verify by
Self-test (xtask lab --selftest)

## Done when
- [x] Works from a fresh worktree with one command
- [x] documented in AGENTS.md
- [x] used by at least one other scenario

## Notes
### 2026-11-16 — implemented on branch `feat/lab-08-perf`
- `zugctl perf --json` returns a `PerfSnapshot` (`crates/zug-lab/src/perf.rs`):
  `hotkey_to_present_ms`/`hotkey_to_visible_ms_p95` (open p95),
  `keystroke_to_results_ms`/`keystroke_to_results_ms_p95` (type/key p95),
  `cold_start_ms`, `frame_times_ms`/`frame_p95_ms`, `processes` (RSS per
  process) + `total_rss_mb`/`total_private_mb`, `qpc_frequency`. Timed with
  `QueryPerformanceCounter`/`QueryPerformanceFrequency`; memory from
  `GetProcessMemoryInfo`. New windows features on `zug-lab`: 
  `Win32_System_Threading`, `Win32_System_ProcessStatus`,
  `Win32_System_Performance`. No new crates.
- `cargo xtask perf` (one command, ephemeral `zug.exe --lab` driven with
  open+type) grades the snapshot against `docs/spec/perf-budgets.toml` via
  `evaluate_budgets` and exits non-zero on any over-budget metric.
  `--lab <name>` grades an already-running instance; `--json` prints the
  snapshot.
- `cargo xtask check` runs `perf --smoke` (timing budgets + shape gate);
  `lab --selftest` runs scenario `lab-08-perf` (live `zugctl perf --json`,
  22 checks). Unit tests cover QPC math, percentile, recorders, and budget
  pass/regression (`perf.rs`, `xtask/src/perf.rs`).
- Decisions: the RPC handler records open/type latencies into a shared
  `PerfRecorder` (`perf::global`) so `state.rs`/`instance.rs`/`pipe.rs`
  needed no edits; the app records cold start (process start → ready) and
  frame presents (`crates/zug-app/src/perf.rs`, declared via
  `#[path = "perf.rs"]` in `lab.rs` so `lib.rs` stayed untouched). The
  `idle_ram_mb_total` budget is compared against private bytes
  (`PagefileUsage`, the "private working set sum" proxy from
  perf-budgets.md). Budgets the lab cannot measure (idle CPU, index build,
  indexer RAM, installer size, WASM extension) are listed as "not measured",
  never passed/failed.
- Perf evidence (debug build on dev box, ephemeral `cargo xtask perf`):
  hotkey p95 ~0.02–0.04 ms (budget 16), keystroke p95 ~0.01 ms (budget 8),
  frame p95 ~3–7 ms, QPC 10 MHz, RSS ~57 MB working / ~75 MB private,
  cold start ~480–580 ms. RAM and cold start exceed the release targets
  (60 MB / 200 ms) in debug, so `--smoke` prints them as warnings while a
  standalone `cargo xtask perf` grades them strictly. Enforcing them on a
  debug GPUI binary would keep the gate red for every contributor.
- `documented in AGENTS.md`: §4 already lists `zugctl perf --json`; `cargo
  xtask check` lists the perf smoke and `cargo xtask perf` is the one-command
  entry point (`xtask perf --help`). AGENTS.md itself is coordinator-owned,
  so no edit was made.
- `used by at least one other scenario`: `lab-08-perf` selftest scenario
  drives a live instance through `open`/`type`/`key` → `perf --json`/
  `perf` and `cargo xtask check` runs `perf --smoke`.
- Perf delta (`cargo xtask perf` smoke): no regression; this is the first
  measurement of these metrics. Full strict run reports RAM/cold over
  budget in debug as documented above.
