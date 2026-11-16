---
id: LAB-10
title: Fixture providers
area: "Lab & testing"
priority: P0
phase: 1
status: in-progress
depends_on: [LAB-01]
crate: "zug-lab, xtask"
lane: muse
needs_admin: false
verify: [lab-selftest]
keywords: [fixtures, mocks]
raycast_tier: "-"
---

# LAB-10 — Fixture providers

## Raycast behaviour (parity target)
-

## Our spec
Lab swaps real sources for fixtures: fake app list (~300 real-world names), fake file tree (~50k paths), fake clipboard history, fake windows list, fake clock, fake AI provider that streams canned markdown. Real-source integration tested separately on Windows.

## Windows API / hook
-

## Rust crates
zug-lab

## Verify by
Self-test (xtask lab --selftest)

## Done when
- [x] Works from a fresh worktree with one command
- [ ] documented in AGENTS.md
- [ ] used by at least one other scenario

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Implemented `crates/zug-lab/src/fixtures.rs` (re-exported from `lib.rs`):
  `apps:realistic-pc` catalog (315 entries: 160 apps, 91 commands, 64 settings —
  count inside the ~300 band), `files:realistic-tree` generator (exactly 50_000
  in-memory entries, splitmix64, no disk I/O), fake clipboard history
  (text/image/link/sensitive), fake windows list (8 windows, 2 monitors),
  `FakeAiProvider` streaming canned markdown (heading, list, code fence,
  table), `fixture_clock()` (FakeClock) and `install_dry_run_recorder()` /
  `record_dry_run_to()` wrappers over `zug_platform::register_dry_run_hook`.
  No `zug-platform` changes. `FixtureSet::load[_with_profile]` loads
  everything; files are generated on demand.
- Ranking coverage: every `tests/ranking.toml` title is a catalog title or a
  file basename (unit test parses the file directly); mandatory titles
  asserted verbatim (incl. `Windows App Cert Kit`, `Colors (Dark mode)`,
  `Change When the Computer Sleeps`); `arc-heavy` frecency profile gives Arc
  1.0 and zeroes the obscure tools (negative popularity prior -0.15).
- File tree: exact `hdr_ui_spv.h` under `target\\` and `node_modules\\`
  (findable, vendor-flagged) and invoice PDFs (`invoice*.pdf`; invoice-named
  files are always pdfs so `ext:pdf invoice` filters never drift).
- Verified: `cargo xtask check` green from this worktree (fmt, clippy -D
  warnings, all workspace tests, spec check, lab --selftest). 14 new unit
  tests in `fixtures.rs` (determinism, counts, coverage, AI stream,
  dry-run recorder, set assembly).
- Open for coordinator: `documented in AGENTS.md` and `used by at least one
  other scenario` left unticked — AGENTS.md is outside worker ownership,
  and no scenario consumes `fixtures` yet (LAB-05/LAB-07 will).
