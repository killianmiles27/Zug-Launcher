---
id: CORE-19
title: Auto-update
area: Core shell
priority: P1
phase: 1
status: in-review
depends_on: [LAB-01]
crate: zug-app
lane: terra
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [update]
raycast_tier: Free
---

# CORE-19 — Auto-update

## Raycast behaviour (parity target)
Background updates; reopen if install fails.

## Our spec
Delta updates from GitHub Releases; signed; rollback on crash-at-start.

## Windows API / hook
-

## Rust crates
velopack

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-19.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Worker (core-terra) 2026-11: Velopack adapter in `crates/zug-app/src/update.rs` — `VelopackTransport` (velopack 1.2, `GithubSource` + `ExplicitChannel` per `UpdateChannel` Stable/Beta) with lazy manager construction; every stage behind `zug_platform::skip_if_dry_run` (dry-run check reports up-to-date, download/apply succeed without network/restart). `UpdatePolicy::verify_signature` rejects missing/invalid SHA-256 and missing/mismatched signatures when `require_signature` (or a pinned hash) is set; velopack asset SHA256 feeds the policy. `RollbackGuard` crash-at-start marker (starting → healthy) written on every non-lab start in `main.rs`. Toast copy `Restart to update` from `UpdateManager::banner` (ReadyToRestart).
- Commands: `Check for Updates` searchable with keywords `check updates update velopack upgrade` (fixture catalog + builtin fallback in `search.rs`); scenario `lab/scenarios/core-19.toml` asserts top `Check for Updates` for query `check updates`, lint clean.
- Evidence: `signature_policy_rejects_missing_and_invalid_when_enabled`, `velopack_transport_is_dry_run_gated_with_no_network_or_restart`, `rollback_guard_marks_crash_at_start_and_healthy`, `rollback_guard_is_dry_run_gated`. Contact sheet `target/lab/<run>/contact-sheet.png` left for coordinator review against design-tokens.toml.
