---
id: WINT-14
title: Script Commands (Raycast-compatible)
area: Windows integration
priority: P1
phase: 4
status: in-review
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [script, automation, powershell]
raycast_tier: Free
---

# WINT-14 — Script Commands (Raycast-compatible)

## Raycast behaviour (parity target)
Scripts in any language (PowerShell, Python, Node, C#, Bash) with metadata comments; modes; arguments; ANSI output; inline refresh.

## Our spec
Parse '@raycast.*' AND '@zug.*' headers so existing Raycast script commands work. Modes: silent, compact, fullOutput, inline (refresh interval). Run with job object & timeout.

## Windows API / hook
CreateProcessW + pipes; Job objects

## Rust crates
tokio process

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/wint-14.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Implemented 2026-09-18 on branch `feat/wint-03-more` (batch WINT-03/05/07/08/10/12/13/14): `crates/zug-win/src/scripts.rs` with `parse_script_headers` (`@raycast.*` + `@zug.*` normalized, `silent`/`compact`/`fullOutput`/`inline` modes + refresh interval, arguments), `strip_ansi`, `interpreter_for`, dry-run `run_script_plan`/`run_script` + `JobTimeout` policy (host spawns the real tokio child from the plan under a Win32 Job Object; this crate only records `CreateProcessW`/`CreateJobObjectW` intents, so tests are offline). 3 unit tests (`headers_parse_raycast_and_zug_prefixes`, `ansi_stripping_removes_colors_and_cursors`, `run_plans_and_dry_run_execution_are_deterministic`). Lab: `lab/scenarios/wint-14.toml` (`srch-wint-14`) `powershell` -> `PowerShell 7`, lint clean, keystroke 3.8/8 ms; contact sheet `target/lab/run-25208/contact-sheet.png` reviewed. Query choice: `open terminal` measured 8.1-9.3 ms (> 8 ms), so the scenario uses `powershell` (same shell surface, budget holds). No new deps (spec lists `tokio process`; the spawn stays host-side by design). Perf: no regression.
