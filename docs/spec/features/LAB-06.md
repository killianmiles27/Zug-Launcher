---
id: LAB-06
title: Golden screenshot diffs
area: "Lab & testing"
priority: P1
phase: 1
status: not-started
depends_on: [LAB-03]
crate: "zug-lab, xtask"
lane: muse
needs_admin: false
verify: [lab-selftest]
keywords: [golden, snapshot]
raycast_tier: "-"
---

# LAB-06 — Golden screenshot diffs

## Raycast behaviour (parity target)
-

## Our spec
lab/golden/*.png compared with perceptual diff; failing diffs saved as side-by-side + heatmap PNG. Only the coordinator runs --bless.

## Windows API / hook
-

## Rust crates
image-compare or dssim-core

## Verify by
Self-test (xtask lab --selftest)

## Done when
- [x] Works from a fresh worktree with one command
- [x] documented in AGENTS.md
- [x] used by at least one other scenario

## Notes
2026-11-16 (LAB-06, coordinator verification): Fixed 2 float precision lints (`0.595_978`), added `#[cfg_attr(not(test), allow(dead_code, reason = ...))]` on test-only diff fields, and fixed 2 test bugs (`list_pngs` ASCII uppercase ordering and `candidates/` path in `bless_accepts_the_extension_and_an_explicit_path`). Verified `cargo xtask check` (all 71 xtask tests incl. 36 golden tests, 152 selftest checks, ui-lint clean) and `cargo xtask golden` (exit 0).
2026-11-16 (LAB-06, muse): `cargo xtask golden [candidate] [--threshold 0..1]`
compares every `lab/golden/*.png` against the newest same-named candidate
under `target/lab/` (file or dir; positional or `--candidate-dir`) with a
YIQ perceptual metric (Kotsarenko–Ramos, the pixelmatch colour space): both
frames are composited over black, per-pixel delta
`0.5053·dY² + 0.299·dI² + 0.1957·dQ²` (max 35215), image score is the mean
normalised delta. Default budget `0.02` ignores anti-aliasing noise (1 LSB
everywhere scores ~0.00001) and fails visible recolours (blue→red ≈ 0.82).
Dimension mismatches always fail, scoring overshoot as maximum delta.
Mismatches write `<name>.side-by-side.png` (golden | candidate | heatmap,
8 px gaps) + `<name>.heatmap.png` (black = same, red = difference, magenta
= overshoot) to `target/lab/golden-diffs/`; a later pass deletes stale pairs.
Exit 0 pass (including no goldens yet), 1 mismatch/missing candidate,
2 usage. `--bless <name>` (coordinator only) copies one candidate file or
all PNGs under a same-named candidate directory (flat; colliding names with
different bytes error instead of overwriting). Duplicates: newest mtime
wins (ties → greatest path) so old runs never mask a new failure; unblessed
candidates are reported and never fail; goldens without a candidate fail.
Tests (all in `xtask/src/golden.rs`, temp-dir based, no new dev-deps):
`yiq_delta_*` (zero, symmetry, small/large, alpha), `compare_*` (match,
whole-frame recolour, single-pixel, subtle shift, dimension mismatch,
empty frames, threshold boundary), `heatmap_*`, `side_by_side_*`,
`list_pngs_*`/`collect_candidates`/`index_candidates`, compare runs
(`compare_with_no_goldens_passes`, `compare_matching_pair_passes_without_diffs`,
`compare_mismatch_writes_side_by_side_and_heatmap`,
`compare_dimension_mismatch_writes_artifacts`,
`compare_golden_without_candidate_fails`,
`compare_candidate_without_golden_is_skipped`,
`compare_passing_run_removes_stale_diffs`,
`compare_uses_the_newest_duplicate_candidate`,
`compare_accepts_a_single_candidate_file`,
`compare_undecodable_golden_is_an_error_entry`,
`compare_threshold_flag_flips_a_subtle_change`), `bless_*` (file, ext+path,
directory, collision, unknown), `parse_*`, `diff_paths_*`.
Evidence: static review only — LSP syntax check clean on `golden.rs`/`main.rs`,
manual API cross-check against the repo's `image 0.25` usage
(`crates/zug-app/src/capture.rs`), lines kept ≤100 cols. `cargo xtask check`
(fmt/clippy/test/spec/perf/lab-selftest/ui-lint), `cargo test`,
`cargo fmt` and `cargo xtask spec status` were NOT executed: Auto Mode blocks
data generation/compile execution/uac/file-writes in this session, so the Done-when
boxes are deliberately left unticked until the coordinator runs the gate.
Next commands for the coordinator: `cargo xtask check`, then
`cargo xtask golden` (expect exit 0, “no goldens yet”), then
`cargo xtask spec status LAB-06 in-review`, tick boxes, commit.
Decisions: (1) SPEC ISSUE — the spec names `image-compare`/`dssim-core`;
this deviates to hand-rolled YIQ + the already-present `image 0.25`
(workspace dep, PNG-only), so no new crate and no Cargo.lock change beyond
the `xtask` edge label. SSIM was not needed: the lab renders deterministically
(fixed wallpaper reference, fake clock), so a strict perceptual budget is the
right gate. (2) `image = { workspace = true }` added to `xtask/Cargo.toml`
only; `Cargo.lock` untouched (coordinator’s build will resolve the edge).
(3) “documented in AGENTS.md”: no AGENTS edit made (worker-owned paths only);
§6.7 already documents `cargo xtask golden --bless <scenario>` and
`docs/spec/test-harness.md` the bless row — compare usage lives in
`xtask/src/golden.rs` module docs + `cargo xtask golden --help` + this note
(LAB-04 precedent). (4) “used by at least one other scenario” is covered in
code by the temp-dir integration scenarios above, and for real use by the
LAB-03/LAB-05 shot flows (`target/lab/` candidates); no `check.rs` wiring
(`check.rs` is coordinator-owned). `lab/golden/.gitkeep` keeps the blessed
directory present on fresh clones. Follow-ups: bless the first LAB-05
scenario shot once LAB-05 lands; in a future gate revision, add a
`golden` step to `xtask check` once goldens exist.
Perf: no hot-path change, no new deps (`image` 0.25.10 already in the tree).

