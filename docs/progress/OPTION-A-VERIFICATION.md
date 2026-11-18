# Option A verification - 2026-11-18

Code verified on main at `b2f10c0` (app merge `cd1c6ca`, app fix `31c74c5`, snippet fix `43f14fd`). Closeout changes afterward are documentation only. Coordinator and Muse Ember Max reviewed the full seven-file app diff. The user waived the separate Oracle audit; no Oracle APPROVE is claimed.

## Exact results

| Step | Exit | Seconds |
|---|---:|---:|
| Initial sandbox gate | 1 | 121.02 |
| Serialized gate under user context | 0 | 68.56 |
| Parallel workspace tests | 0 | 83.32 |
| Build zug-app | 0 | 27.08 |
| Build zug-indexer | 0 | 2.85 |
| Scenario srch-07 | 0 | 30.25 |
| Scenario clip-12 | 0 | 2.52 |

- Snippet stress: 20 consecutive full `cargo test -p zug-snip -- --test-threads=16` runs, 73 passed each, zero failures (1,460 executions). This uses parallel test scheduling, not 20 simultaneous cargo processes.
- Serialized `RUST_TEST_THREADS=1 cargo xtask check` and standalone default-parallel `cargo test --workspace`: **1,731 passed, 0 failed, 1 ignored doc test** each; 23 nonempty unit/integration test binaries. RUST_TEST_THREADS was unset for the standalone workspace run.
- Gate: fmt, workspace clippy with `-D warnings`, workspace tests, 180-feature spec validation, perf smoke, 170 real lab self-checks (30+15+45+22+19+21+18), and UI lint (9 rules, 40 nodes) passed.
- The first sandbox gate failed `pipe_client_query_uses_the_production_dacl` and `pipe_server_loop_answers_a_client_then_exits_on_stop` with access denied (error 5). Both passed in the complete gate and workspace rerun under the user context; no DACL or test was weakened/skipped.
- Builds on main: `cargo build -p zug-app` and `cargo build -p zug-index --bin zug-indexer`, both exit 0. Artifacts: `target/debug/zug.exe` and `target/debug/zug-indexer.exe`. Neither was started in live desktop/service mode by this task.
- Existing warning: `proc-macro-error2 2.0.1` has a future Rust incompatibility notice; current stable clippy/builds pass. No new dependency; Win32_System_DataExchange is a feature of the existing windows-rs dependency.

## Perf smoke delta

Single debug lab samples, baseline under sandbox and final under user context: operational observations, not a controlled benchmark or release certification.

| Metric | Before | After | Delta | Budget |
|---|---:|---:|---:|---:|
| Hotkey-to-visible p95 (ms, lab proxy) | 0.031 | 0.027 | -0.004 | 16 |
| Keystroke-to-results p95, 10k (ms) | 0.014 | 0.013 | -0.001 | 8 |
| Private RAM (MiB) | 94.484 | 92.387 | -2.097 | 60 |
| Cold start (ms) | 1226.854 | 418.984 | -807.870 | 200 |
| Frame p95 (ms, informational) | 1.433 | 1.248 | -0.185 | none |

Timing gates passed. Debug RAM and cold start remain **over budget** (warnings in perf --smoke). Strict release performance, idle CPU, million-file index/search costs, indexer RAM, installer size and WASM idle RAM were not established. No golden or budget was changed.

## Visual review and limits

- `cargo xtask lab --filter srch-07`: passed, top Toggle HDR, 4.096 ms against the 8 ms ceiling; contact sheet `target/lab/run-16388/contact-sheet.png` (2 states).
- `cargo xtask lab --filter clip-12`: passed, lint clean; contact sheet `target/lab/run-12120/contact-sheet.png` (1 state).
- Both sheets were opened and compared with docs/reference/raycast-01.png and design tokens: navy shell, row rhythm, Quick AI / Tab hint and action footer visible; no observed clipping/overlap. Wider visual polish remains deferred.
- These scenarios prove the lab root shell and hook suppression, not live Win+V interception or desktop-only clipboard/file subview rendering. Routing, stale-result and privacy policies have headless/unit coverage. Real hooks, clipboard focus behavior, service install/reboot/USN timing and hosts changes remain user acceptance in [NEEDS-USER.md](NEEDS-USER.md).

## Successful gate: last 15 lines

```text
artifacts: C:\Users\Thepr\orca\Zug-Launcher\target\lab-selftest\run-15244
  single-instance: 30 checks (C:\Users\Thepr\orca\Zug-Launcher\target\lab-selftest\run-15244\single)
  concurrent-instances: 15 checks (C:\Users\Thepr\orca\Zug-Launcher\target\lab-selftest\run-15244\concurrent)
  lab-02-zugctl: 45 checks (C:\Users\Thepr\orca\Zug-Launcher\target\lab-selftest\run-15244\zugctl)
  lab-08-perf: 22 checks (C:\Users\Thepr\orca\Zug-Launcher\target\lab-selftest\run-15244\perf)
  lab-04-layout: 19 checks (C:\Users\Thepr\orca\Zug-Launcher\target\lab-selftest\run-15244\layout)
  lab-03-shot: 21 checks (C:\Users\Thepr\orca\Zug-Launcher\target\lab-selftest\run-15244\shot)
  lab-05-runner: 18 checks (C:\Users\Thepr\orca\Zug-Launcher\target\lab-selftest\run-15244\runner)
-- lab-selftest ok (7.5s)

== ui-lint ==
ui-lint: clean (9 rules, 40 nodes)
-- ui-lint ok (0.0s)

xtask check passed
```

Raw local evidence: `target/option-a-20261118/` (results.json, check-sandbox.log, check.log, workspace-parallel.log, snip-parallel-01.log through -20.log, build/scenario logs). Lab selftest artifacts: `target/lab-selftest/run-15244/`. Logs and PNGs are generated local artifacts, not committed source.
