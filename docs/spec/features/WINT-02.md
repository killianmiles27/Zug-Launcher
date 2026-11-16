---
id: WINT-02
title: Run (Win+R replacement)
area: Windows integration
priority: P1
phase: 2
status: in-review
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [run, win+r, command]
raycast_tier: Free
---

# WINT-02 — Run (Win+R replacement)

## Raycast behaviour (parity target)
Open Run lists apps, system tools, .cpl, .msc, folders, shell: URIs + history; Execute Run Command; custom Run Commands with shell; Run as Administrator; delete from Windows Run history.

## Our spec
Same + read Windows RunMRU history; env var expansion preview; autocomplete paths.

## Windows API / hook
HKCU\...\Explorer\RunMRU; ExpandEnvironmentStringsW; ShellExecuteExW

## Rust crates
winreg

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/wint-02.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Implemented `crates/zug-win/src/run.rs`: RunMRU read of
`HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\RunMRU`
(windows-rs registry; the spec's `winreg` crate is not in
`crates/zug-win/Cargo.toml`, and adding it would be a new dep where
windows-rs already covers the need — see Spec issues below),
`%VAR%` expansion preview (pure, injectable env map), prefix
autocomplete over history + candidates, dry-run-gated `ShellExecuteExW`
execution with the `runas` verb for run-as-administrator, history
delete/clear (dry-run-gated, HKCU only), and `CustomRunCommand`
(shell + admin flag) with JSON round-trip. Every side effect goes
through `zug_platform::skip_if_dry_run`; real executions are also
recorded via `applied()`.

Evidence (branch `feat/win-core`): 7 unit tests in
`crates/zug-win/src/run.rs` (`mru_parses_in_display_order`,
`delete_removes_exact_entry_case_insensitively`,
`env_expansion_preview_matches_windows`,
`autocomplete_is_prefix_ranked_and_deduped`,
`custom_commands_round_trip_through_json`,
`execute_and_admin_record_dry_run_shell_calls_with_expansion`,
`delete_and_clear_record_dry_run_registry_calls`) + lab scenario
`lab/scenarios/wint-02.toml` (id `srch-wint-02`) passing on a live
instance (`target/lab/run-27816`, top `PowerShell 7`, 6.1 ms).
Contact sheet `target/lab/run-27816/contact-sheet.png` reviewed by
the worker against the design tokens; coordinator review pending.
`cargo xtask check` green (fmt, clippy, test, spec, perf smoke,
lab-selftest, ui-lint clean).
Spec issues / follow-ups: (1) this feature lists `winreg` but the
crate already depends on `windows` (Shell/Registry/Com/Power features)
— registry access is implemented on windows-rs instead; suggest
updating the Rust crates row to `windows` to avoid a duplicate dep.
(2) The live shell currently ranks only fixture rows, so the scenario
asserts the tools-query path (`powershell`); the Run history/expand/
admin behaviours are unit-test evidence above.
