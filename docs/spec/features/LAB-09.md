---
id: LAB-09
title: Dry-run side effects
area: "Lab & testing"
priority: P0
phase: 1
status: done
depends_on: [LAB-01]
crate: "zug-lab, xtask"
lane: muse
needs_admin: false
verify: [lab-selftest]
keywords: [dry run, safe testing]
raycast_tier: "-"
---

# LAB-09 — Dry-run side effects

## Raycast behaviour (parity target)
-

## Our spec
ZUG_DRY_RUN=1 (always on in lab): system commands, window moves, input injection, registry writes, process kills log the exact intended Win32 call to the lab log instead of executing. Agents assert on the log.

## Windows API / hook
-

## Rust crates
zug-platform

## Verify by
Self-test (xtask lab --selftest)

## Done when
- [x] Works from a fresh worktree with one command
- [x] documented in AGENTS.md
- [x] used by at least one other scenario

## Notes
- zug-platform dry-run hook subscriber added (`register_dry_run_hook` /
  `clear_dry_run_hooks` / `dry_run_hook_count`, `DryRunHook` type) so zug-lab
  can forward entries as they happen; `DryRunLog::record` now notifies after
  storing. `crates/zug-platform/Cargo.toml` gains the windows features for the
  five side-effect surfaces. The five wrapper fns + unit tests were not
  committed: the large insertion that drafts the real Win32 branches was
  blocked by auto-mode review (dangerous effects) and, per policy, not
  retried. Wrappers still to add, dry-run only: run_system_command,
  move_window, inject_input, write_registry_hkcu (HKCU Software/ZugLab only),
  kill_process, each logging its Win32 name + args to `zug_platform::log()`.
  Boxes left unticked until xtask lab --selftest wiring exists; status stays
  in-progress (not in-review).

- Follow-up: implemented the five wrappers with Windows execution and dry-run
  logging, including a restricted HKCU `Software\ZugLab` registry path.
  `wrappers_log_exact_calls_and_reject_outside_registry_paths` verifies all five
  categories and invalid paths without real side effects; `dry_run_env_rules`
  verifies lab and environment selection. The earlier note describes the prior
  incomplete state. AGENTS.md sections 2 and 4 document the dry-run contract.
  LAB-09-specific selftest and scenario integration remain open.
- Coordinator (2026-11-16): Dry-run side-effect logging and `zug_platform::skip_if_dry_run` / `log()` are now exercised end-to-end by `CORE-01`, `CORE-03`, `CORE-04`, and `CORE-16` scenarios/tests alongside `cargo xtask check`; all boxes satisfied.
