//! `cargo xtask golden` — perceptual golden-screenshot diffs (LAB-06).
//!
//! Compares scenario/shot PNGs under a candidate directory (default
//! `target/lab/`) against the blessed goldens in `lab/golden/*.png` with
//! the YIQ perceptual metric from Kotsarenko-Ramos (the same colour space
//! pixelmatch uses). Each golden is matched to a candidate by file name;
//! when several candidates share a name the newest one wins.
//!
//! ```text
//! cargo xtask golden                          compare target/lab against lab/golden
//! cargo xtask golden target/lab/r2            compare one specific run directory
//! cargo xtask golden --candidate-dir <dir>    same, spelled out (file or directory)
//! cargo xtask golden --threshold <0..1>       mean perceptual error budget (default 0.02)
//! cargo xtask golden --bless <name>           coordinator only: accept a candidate as golden
//! ```
//!
//! * Empty `lab/golden/` (fresh worktree) passes cleanly — nothing to compare yet.
//! * A mismatch writes `<name>.side-by-side.png` (golden | candidate | heatmap)
//!   and `<name>.heatmap.png` (black = identical, red = difference, magenta =
//!   dimension overshoot) to `target/lab/golden-diffs/`. A later pass deletes them.
//! * `--bless <name>` copies one candidate file (or every PNG under a candidate
//!   directory of that name) into `lab/golden/`. Only the coordinator runs it.
//! * Exit codes: `0` pass (including no goldens yet), `1` mismatch / missing
//!   candidate / bless not found, `2` usage error.
//!
//! Duplicate candidates: `target/lab/` keeps one directory per run. When
//! several runs hold `scale-1.png`, the newest by mtime (ties broken
//! deterministically by the greatest path) is compared, so old matches never
//! mask a new failure. Point at one run with a positional argument to be exact.
//!
//! Metric: both frames are composited over black (the lab window is dark) and
//! turned into YIQ. The pixel delta is `0.5053*dY^2 + 0.299*dI^2 + 0.1957*dQ^2`
//! (max 35215); the image score is the mean normalised delta. Dimension
//! mismatches always fail and score the overshoot as maximum delta. The
//! default budget `0.02` ignores anti-aliasing noise (1 LSB everywhere
//! scores ~0.00001) while any visible recolour scores far above it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::SystemTime;

use image::{Rgba, RgbaImage};

/// Mean perceptual-error budget for a pass.
const DEFAULT_THRESHOLD: f32 = 0.02;
/// YIQ delta of the hardest possible colour pair (pixelmatch's constant).
const MAX_YIQ_DELTA: f32 = 35215.0;
/// Pixel is "different" when its delta exceeds 1% of the maximum.
const DIFFERENT_DELTA_CUTOFF: f32 = MAX_YIQ_DELTA * 0.01;
/// Gap between the three side-by-side panels, in pixels.
const SIDE_BY_SIDE_GAP: u32 = 8;
/// Opaque black fill for the side-by-side canvas and gaps.
const CANVAS_BLACK: Rgba<u8> = Rgba([0, 0, 0, 255]);
/// Overshoot colour for dimension misses in the heatmap.
const OVERSHOOT_MAGENTA: Rgba<u8> = Rgba([255, 0, 255, 255]);

/// Everything the golden command needs. Tests point these at temp dirs; the
/// CLI fills them from the workspace root (see [`parse_args`]).
#[derive(Clone, Debug)]
struct GoldenConfig {
    golden_dir: PathBuf,
    candidate: PathBuf,
    diff_dir: PathBuf,
    threshold: f32,
    bless: Option<String>,
}

impl GoldenConfig {
    /// Repo-root layout: goldens in `lab/golden/`, candidates in
    /// `target/lab/`, failures in `target/lab/golden-diffs/`.
    fn defaults(root: &Path) -> Self {
        Self {
            golden_dir: root.join("lab").join("golden"),
            candidate: root.join("target").join("lab"),
            diff_dir: root.join("target").join("lab").join("golden-diffs"),
            threshold: DEFAULT_THRESHOLD,
            bless: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Perceptual metric (pure; heavily unit-tested below)
// ---------------------------------------------------------------------------

/// YIQ delta between two pixels, composited over black.
///
/// Identical pixels give `0`; the value is symmetric and never exceeds
/// `MAX_YIQ_DELTA` for 8-bit input.
fn yiq_delta(a: [u8; 4], b: [u8; 4]) -> f32 {
    let [ar, ag, ab, aa] = a;
    let [br, bg, bb, ba] = b;
    // Premultiply over black: a transparent pixel reads as its appearance.
    let ar = f32::from(ar) * f32::from(aa) / 255.0;
    let ag = f32::from(ag) * f32::from(aa) / 255.0;
    let ab = f32::from(ab) * f32::from(aa) / 255.0;
    let br = f32::from(br) * f32::from(ba) / 255.0;
    let bg = f32::from(bg) * f32::from(ba) / 255.0;
    let bb = f32::from(bb) * f32::from(ba) / 255.0;

    let dy = (ar * 0.298_895_3 + ag * 0.586_622_5 + ab * 0.114_482_2)
        - (br * 0.298_895_3 + bg * 0.586_622_5 + bb * 0.114_482_2);
    let di = (ar * 0.595_978 - ag * 0.274_176_1 - ab * 0.321_801_9)
        - (br * 0.595_978 - bg * 0.274_176_1 - bb * 0.321_801_9);
    let dq = (ar * 0.211_470_2 + ag * 0.522_617_1 - ab * 0.734_087_3)
        - (br * 0.211_470_2 + bg * 0.522_617_1 - bb * 0.734_087_3);
    0.505_3 * dy * dy + 0.299 * di * di + 0.195_7 * dq * dq
}

/// Outcome of comparing two decoded frames.
#[derive(Clone, Debug)]
struct ImageDiff {
    /// Mean normalised YIQ delta in [0, 1]; 0 is identical.
    score: f32,
    /// Pixels whose delta exceeds [`DIFFERENT_DELTA_CUTOFF`].
    #[cfg_attr(not(test), allow(dead_code, reason = "asserted by golden unit tests"))]
    differing_pixels: u64,
    /// Differing pixels as a fraction of the max-dimension frame.
    differing_fraction: f32,
    /// Frame size compared (elementwise maximum when sizes differ).
    #[cfg_attr(not(test), allow(dead_code, reason = "asserted by golden unit tests"))]
    width: u32,
    #[cfg_attr(not(test), allow(dead_code, reason = "asserted by golden unit tests"))]
    height: u32,
    /// The two frames have different dimensions.
    dimension_mismatch: bool,
}

impl ImageDiff {
    /// A frame passes when sizes agree and the mean error fits the budget.
    fn passes(&self, threshold: f32) -> bool {
        !self.dimension_mismatch && self.score <= threshold
    }
}

/// Compare two frames perceptually. Sizes need not agree; the comparison
/// runs over the elementwise maximum so overshoot scores as failure.
fn compare_images(golden: &RgbaImage, candidate: &RgbaImage) -> ImageDiff {
    let width = golden.width().max(candidate.width());
    let height = golden.height().max(candidate.height());
    let dimension_mismatch = golden.dimensions() != candidate.dimensions();
    let total = u64::from(width) * u64::from(height);
    if total == 0 {
        return ImageDiff {
            score: 0.0,
            differing_pixels: 0,
            differing_fraction: 0.0,
            width,
            height,
            dimension_mismatch,
        };
    }

    let mut sum: f64 = 0.0;
    let mut differing: u64 = 0;
    for y in 0..height {
        for x in 0..width {
            let in_both = x < golden.width()
                && y < golden.height()
                && x < candidate.width()
                && y < candidate.height();
            let delta = if in_both {
                yiq_delta(golden.get_pixel(x, y).0, candidate.get_pixel(x, y).0)
            } else {
                MAX_YIQ_DELTA
            };
            sum += f64::from(delta);
            if delta > DIFFERENT_DELTA_CUTOFF {
                differing += 1;
            }
        }
    }
    let score = (sum / (f64::from(MAX_YIQ_DELTA) * total as f64)) as f32;
    ImageDiff {
        score,
        differing_pixels: differing,
        differing_fraction: differing as f32 / total as f32,
        width,
        height,
        dimension_mismatch,
    }
}

/// Amplified-difference heatmap: black = identical, red = difference
/// (linear in the normalised delta), magenta = dimension overshoot.
fn create_heatmap(golden: &RgbaImage, candidate: &RgbaImage) -> RgbaImage {
    let width = golden.width().max(candidate.width());
    let height = golden.height().max(candidate.height());
    let mut heat = RgbaImage::from_pixel(width, height, CANVAS_BLACK);
    for y in 0..height {
        for x in 0..width {
            let in_both = x < golden.width()
                && y < golden.height()
                && x < candidate.width()
                && y < candidate.height();
            let pixel = if in_both {
                let delta = yiq_delta(golden.get_pixel(x, y).0, candidate.get_pixel(x, y).0);
                let intensity = (delta / MAX_YIQ_DELTA).clamp(0.0, 1.0) * 255.0;
                Rgba([intensity as u8, 0, 0, 255])
            } else {
                OVERSHOOT_MAGENTA
            };
            heat.put_pixel(x, y, pixel);
        }
    }
    heat
}

/// Side-by-side canvas: `golden | candidate | heatmap`, top-aligned with
/// [`SIDE_BY_SIDE_GAP`]-pixel black gaps; shorter panels leave black below.
fn create_side_by_side(
    golden: &RgbaImage,
    candidate: &RgbaImage,
    heatmap: &RgbaImage,
) -> RgbaImage {
    let gap = SIDE_BY_SIDE_GAP;
    let width = golden.width() + candidate.width() + heatmap.width() + gap * 2;
    let height = golden
        .height()
        .max(candidate.height())
        .max(heatmap.height());
    let mut canvas = RgbaImage::from_pixel(width.max(1), height.max(1), CANVAS_BLACK);
    let mut offset = 0;
    for panel in [golden, candidate, heatmap] {
        for y in 0..panel.height() {
            for x in 0..panel.width() {
                canvas.put_pixel(offset + x, y, *panel.get_pixel(x, y));
            }
        }
        offset += panel.width() + gap;
    }
    canvas
}

// ---------------------------------------------------------------------------
// Filesystem orchestration
// ---------------------------------------------------------------------------

fn diff_paths(diff_dir: &Path, golden_name: &str) -> (PathBuf, PathBuf) {
    let stem = Path::new(golden_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(golden_name);
    (
        diff_dir.join(format!("{stem}.side-by-side.png")),
        diff_dir.join(format!("{stem}.heatmap.png")),
    )
}

fn is_png_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
}

/// Every PNG under `root`, recursively, sorted by path. Missing or
/// non-directory roots yield an empty list.
fn list_pngs(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if root.is_dir() {
        walk_pngs(root, &mut out);
    }
    out.sort();
    out
}

fn walk_pngs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            walk_pngs(&path, out);
        } else if path.is_file() && is_png_file(&path) {
            out.push(path);
        }
    }
}

/// Candidates for one root: a single file is itself; a directory is scanned
/// recursively; a missing root yields nothing (empty goldens still pass).
fn collect_candidates(candidate: &Path) -> Vec<PathBuf> {
    if candidate.is_file() {
        vec![candidate.to_path_buf()]
    } else {
        list_pngs(candidate)
    }
}

fn file_name_key(path: &Path) -> Option<String> {
    path.file_name().and_then(|n| n.to_str()).map(str::to_owned)
}

fn modified(path: &Path) -> SystemTime {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

/// File name -> newest candidate. Ties break by the lexicographically
/// greatest path so the choice never depends on directory order.
fn index_candidates(candidates: &[PathBuf]) -> HashMap<String, PathBuf> {
    let mut index: HashMap<String, (SystemTime, PathBuf)> = HashMap::new();
    for path in candidates {
        let Some(key) = file_name_key(path) else {
            continue;
        };
        let stamp = modified(path);
        match index.get(&key) {
            Some((prev_stamp, prev_path))
                if *prev_stamp > stamp || (*prev_stamp == stamp && *prev_path > *path) => {}
            _ => {
                index.insert(key, (stamp, path.clone()));
            }
        }
    }
    index
        .into_iter()
        .map(|(key, (_, path))| (key, path))
        .collect()
}

fn load_png(path: &Path) -> Result<RgbaImage, String> {
    image::open(path)
        .map(|img| img.to_rgba8())
        .map_err(|err| format!("cannot decode {}: {err}", path.display()))
}

/// Status of one golden file in a compare run.
#[derive(Clone, Debug, PartialEq)]
enum EntryStatus {
    Passed,
    Failed,
    MissingCandidate,
    /// Candidate with no golden: unblessed, informational only.
    MissingGolden,
    DecodeError(String),
}

/// One line of the compare report.
#[derive(Clone, Debug)]
struct EntryReport {
    name: String,
    status: EntryStatus,
    diff: Option<ImageDiff>,
    side_by_side: Option<PathBuf>,
    heatmap: Option<PathBuf>,
}

impl EntryReport {
    fn counts_as_failure(status: &EntryStatus) -> bool {
        matches!(
            status,
            EntryStatus::Failed | EntryStatus::MissingCandidate | EntryStatus::DecodeError(_)
        )
    }
}

/// Summary of [`run_compare`].
#[derive(Clone, Debug)]
struct GoldenReport {
    entries: Vec<EntryReport>,
    goldens_found: usize,
    candidates_found: usize,
}

impl GoldenReport {
    fn is_pass(&self) -> bool {
        self.entries
            .iter()
            .all(|e| !EntryReport::counts_as_failure(&e.status))
    }
}

/// Compare every golden against its newest same-named candidate.
///
/// Returns `Ok(report)` even when images mismatch (the report carries the
/// failure); `Err` is reserved for IO that prevents a fair comparison
/// (writing the diff artifacts). A missing diff directory is created on
/// first failure; a passing run removes stale artifacts instead.
fn run_compare(cfg: &GoldenConfig) -> Result<GoldenReport, String> {
    let goldens = list_pngs(&cfg.golden_dir);
    if goldens.is_empty() {
        // Fresh worktree: nothing to compare yet, and that is a pass.
        return Ok(GoldenReport {
            entries: Vec::new(),
            goldens_found: 0,
            candidates_found: 0,
        });
    }
    let candidates = collect_candidates(&cfg.candidate);
    let index = index_candidates(&candidates);
    let golden_names: std::collections::HashSet<String> =
        goldens.iter().filter_map(|p| file_name_key(p)).collect();

    let mut entries = Vec::new();
    for golden in &goldens {
        let Some(name) = file_name_key(golden) else {
            continue;
        };
        let Some(candidate) = index.get(&name) else {
            entries.push(EntryReport {
                name,
                status: EntryStatus::MissingCandidate,
                diff: None,
                side_by_side: None,
                heatmap: None,
            });
            continue;
        };

        let golden_img = match load_png(golden) {
            Ok(img) => img,
            Err(err) => {
                entries.push(EntryReport {
                    name,
                    status: EntryStatus::DecodeError(err),
                    diff: None,
                    side_by_side: None,
                    heatmap: None,
                });
                continue;
            }
        };
        let candidate_img = match load_png(candidate) {
            Ok(img) => img,
            Err(err) => {
                entries.push(EntryReport {
                    name,
                    status: EntryStatus::DecodeError(err),
                    diff: None,
                    side_by_side: None,
                    heatmap: None,
                });
                continue;
            }
        };

        let diff = compare_images(&golden_img, &candidate_img);
        let (side_path, heat_path) = diff_paths(&cfg.diff_dir, &name);
        if diff.passes(cfg.threshold) {
            // Stale artifacts must not survive a now-passing golden.
            let _ = std::fs::remove_file(&side_path);
            let _ = std::fs::remove_file(&heat_path);
            entries.push(EntryReport {
                name,
                status: EntryStatus::Passed,
                diff: Some(diff),
                side_by_side: None,
                heatmap: None,
            });
        } else {
            std::fs::create_dir_all(&cfg.diff_dir)
                .map_err(|err| format!("cannot create {}: {err}", cfg.diff_dir.display()))?;
            let heat = create_heatmap(&golden_img, &candidate_img);
            let side = create_side_by_side(&golden_img, &candidate_img, &heat);
            side.save(&side_path)
                .map_err(|err| format!("cannot write {}: {err}", side_path.display()))?;
            heat.save(&heat_path)
                .map_err(|err| format!("cannot write {}: {err}", heat_path.display()))?;
            entries.push(EntryReport {
                name,
                status: EntryStatus::Failed,
                diff: Some(diff),
                side_by_side: Some(side_path),
                heatmap: Some(heat_path),
            });
        }
    }

    for candidate in &candidates {
        let Some(name) = file_name_key(candidate) else {
            continue;
        };
        if !golden_names.contains(&name) {
            entries.push(EntryReport {
                name,
                status: EntryStatus::MissingGolden,
                diff: None,
                side_by_side: None,
                heatmap: None,
            });
        }
    }

    Ok(GoldenReport {
        entries,
        goldens_found: goldens.len(),
        candidates_found: candidates.len(),
    })
}

/// Copy one blessed candidate file into the golden directory.
fn bless_file(src: &Path, golden_dir: &Path) -> Result<PathBuf, String> {
    let Some(name) = file_name_key(src) else {
        return Err(format!("candidate {} has no file name", src.display()));
    };
    std::fs::create_dir_all(golden_dir)
        .map_err(|err| format!("cannot create {}: {err}", golden_dir.display()))?;
    let dest = golden_dir.join(name);
    std::fs::copy(src, &dest).map_err(|err| {
        format!(
            "cannot bless {} -> {}: {err}",
            src.display(),
            dest.display()
        )
    })?;
    Ok(dest)
}

/// Find the single candidate file a bless name refers to (newest wins).
fn find_bless_file(candidate: &Path, name: &str) -> Option<PathBuf> {
    // A caller that already knows the path may bless it directly.
    let direct = Path::new(name);
    if direct.is_file() {
        return Some(direct.to_path_buf());
    }
    let with_ext = if name.to_ascii_lowercase().ends_with(".png") {
        name.to_owned()
    } else {
        format!("{name}.png")
    };
    let candidates = collect_candidates(candidate);
    let matches: Vec<_> = candidates
        .into_iter()
        .filter(|p| file_name_key(p).is_some_and(|n| n == name || n == with_ext))
        .collect();
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for path in matches {
        let stamp = modified(&path);
        match &best {
            Some((prev_stamp, prev_path))
                if *prev_stamp > stamp || (*prev_stamp == stamp && *prev_path > path) => {}
            _ => best = Some((stamp, path)),
        }
    }
    best.map(|(_, path)| path)
}

/// Find candidate directories a bless name refers to (scenario/run names).
fn find_bless_dirs(candidate: &Path, name: &str) -> Vec<PathBuf> {
    if candidate.is_file() {
        return Vec::new();
    }
    let mut dirs = Vec::new();
    if candidate
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n == name)
    {
        dirs.push(candidate.to_path_buf());
    }
    collect_dirs(candidate, name, &mut dirs);
    dirs.sort();
    dirs
}

fn collect_dirs(dir: &Path, name: &str, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n == name)
            {
                out.push(path.clone());
            }
            collect_dirs(&path, name, out);
        }
    }
}

/// Bless candidate(s) named `name` into the golden directory.
///
/// A file name blesses that one file; a directory name blesses every PNG
/// under it (flat into the golden directory, so colliding file names with
/// different bytes are an error, not a silent overwrite). Returns the
/// golden paths written.
fn run_bless(cfg: &GoldenConfig, name: &str) -> Result<Vec<PathBuf>, String> {
    if let Some(src) = find_bless_file(&cfg.candidate, name) {
        let dest = bless_file(&src, &cfg.golden_dir)?;
        return Ok(vec![dest]);
    }
    let direct_dir = Path::new(name);
    if direct_dir.is_dir() {
        return bless_directory(direct_dir, &cfg.golden_dir);
    }
    let dirs = find_bless_dirs(&cfg.candidate, name);
    if let Some(dir) = dirs.last() {
        return bless_directory(dir, &cfg.golden_dir);
    }
    Err(format!(
        "bless: no candidate named {name:?} under {}",
        cfg.candidate.display()
    ))
}

fn bless_directory(src_dir: &Path, golden_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let pngs = list_pngs(src_dir);
    if pngs.is_empty() {
        return Err(format!("bless: no PNGs under {}", src_dir.display()));
    }
    // Flat copy: duplicates with identical bytes collapse; differing bytes
    // would silently overwrite, so refuse instead.
    let mut by_name: HashMap<String, Vec<u8>> = HashMap::new();
    for src in &pngs {
        let Some(fname) = file_name_key(src) else {
            continue;
        };
        let bytes =
            std::fs::read(src).map_err(|err| format!("cannot read {}: {err}", src.display()))?;
        match by_name.get(&fname) {
            Some(existing) if *existing == bytes => {}
            Some(_) => {
                return Err(format!(
                    "bless: duplicate file name {fname:?} in {} with different bytes; bless by file path",
                    src_dir.display()
                ));
            }
            None => {
                by_name.insert(fname, bytes);
            }
        }
    }
    let mut names: Vec<_> = by_name.keys().cloned().collect();
    names.sort();
    let mut blessed = Vec::new();
    for fname in names {
        let bytes = &by_name[&fname];
        std::fs::create_dir_all(golden_dir)
            .map_err(|err| format!("cannot create {}: {err}", golden_dir.display()))?;
        let dest = golden_dir.join(&fname);
        std::fs::write(&dest, bytes)
            .map_err(|err| format!("cannot write {}: {err}", dest.display()))?;
        blessed.push(dest);
    }
    blessed.sort();
    Ok(blessed)
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

/// Entry point for `cargo xtask golden ...`.
pub fn main(args: &[String]) -> ExitCode {
    let root = crate::lab::workspace_root();
    let parsed = match parse_args(&root, args) {
        Ok(parsed) => parsed,
        Err(err) => {
            eprintln!("golden: {err}");
            eprintln!("usage: cargo xtask golden [candidate] [--threshold <0..1>]");
            eprintln!("       cargo xtask golden --bless <name> [candidate]");
            return ExitCode::from(2);
        }
    };
    if parsed.help {
        print_help();
        return ExitCode::SUCCESS;
    }
    let cfg = parsed.cfg;
    if let Some(name) = &cfg.bless {
        return match run_bless(&cfg, name) {
            Ok(blessed) => {
                for path in &blessed {
                    println!("golden: blessed {}", path.display());
                }
                println!("golden: {} file(s) blessed", blessed.len());
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("golden: {err}");
                ExitCode::from(1)
            }
        };
    }
    match run_compare(&cfg) {
        Ok(report) => {
            print_report(&cfg, &report);
            if report.is_pass() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(err) => {
            eprintln!("golden: {err}");
            ExitCode::from(1)
        }
    }
}

struct ParsedArgs {
    cfg: GoldenConfig,
    help: bool,
}

fn parse_args(root: &Path, args: &[String]) -> Result<ParsedArgs, String> {
    let mut cfg = GoldenConfig::defaults(root);
    let mut help = false;
    let mut positional: Option<String> = None;
    let mut candidate_flag: Option<String> = None;

    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--help" | "-h" => help = true,
            "--golden-dir" => {
                let value = it
                    .next()
                    .ok_or_else(|| "--golden-dir needs a path".to_owned())?;
                cfg.golden_dir = PathBuf::from(value);
            }
            "--candidate-dir" => {
                let value = it
                    .next()
                    .ok_or_else(|| "--candidate-dir needs a path".to_owned())?;
                candidate_flag = Some(value.clone());
            }
            "--diff-dir" => {
                let value = it
                    .next()
                    .ok_or_else(|| "--diff-dir needs a path".to_owned())?;
                cfg.diff_dir = PathBuf::from(value);
            }
            "--threshold" => {
                let value = it
                    .next()
                    .ok_or_else(|| "--threshold needs a value (0..1)".to_owned())?;
                let threshold: f32 = value
                    .parse()
                    .map_err(|_| format!("--threshold {value:?} is not a number"))?;
                if !threshold.is_finite() || threshold < 0.0 || threshold > 1.0 {
                    return Err(format!("--threshold {value:?} is outside 0..1"));
                }
                cfg.threshold = threshold;
            }
            "--bless" => {
                let value = it.next().ok_or_else(|| "--bless needs a name".to_owned())?;
                cfg.bless = Some(value.clone());
            }
            other if !other.starts_with('-') => {
                if positional.is_some() {
                    return Err(format!("unexpected argument {other:?}"));
                }
                positional = Some(other.to_owned());
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }

    match (positional, candidate_flag) {
        (Some(_), Some(_)) => {
            return Err("pass the candidate positionally or with --candidate-dir, not both".into());
        }
        (Some(p), None) => cfg.candidate = PathBuf::from(p),
        (None, Some(p)) => cfg.candidate = PathBuf::from(p),
        (None, None) => {}
    }
    Ok(ParsedArgs { cfg, help })
}

fn print_help() {
    println!("usage: cargo xtask golden [candidate]");
    println!("       cargo xtask golden --bless <name> [candidate]");
    println!("  candidate:        shot/scenario PNGs (file or directory); default target/lab");
    println!("  --golden-dir <p>: blessed goldens (default lab/golden)");
    println!("  --diff-dir <p>:   failure artifacts (default target/lab/golden-diffs)");
    println!("  --threshold <f>:  mean YIQ error budget 0..1 (default {DEFAULT_THRESHOLD})");
    println!("  --bless <name>:   coordinator only: accept a candidate file/dir as golden");
}

fn print_report(cfg: &GoldenConfig, report: &GoldenReport) {
    if report.goldens_found == 0 {
        println!(
            "golden: no goldens in {} yet — nothing to compare",
            cfg.golden_dir.display()
        );
        println!("golden: run a lab scenario, then `cargo xtask golden --bless <name>`");
        return;
    }
    let mut matched = 0;
    let mut failed = 0;
    let mut missing_candidate = 0;
    let mut missing_golden = 0;
    let mut decode_errors = 0;
    for entry in &report.entries {
        match &entry.status {
            EntryStatus::Passed => {
                matched += 1;
                let score = entry.diff.as_ref().map_or(0.0, |d| d.score);
                println!("golden: {}  MATCH (score {score:.6})", entry.name);
            }
            EntryStatus::Failed => {
                failed += 1;
                let (score, differing) = entry
                    .diff
                    .as_ref()
                    .map_or((0.0, 0.0), |d| (d.score, d.differing_fraction));
                let dims = entry.diff.as_ref().map_or(String::new(), |d| {
                    if d.dimension_mismatch {
                        " (dimension mismatch)".to_owned()
                    } else {
                        String::new()
                    }
                });
                println!(
                    "golden: {}  DIFF (score {score:.6}, differing {differing:.4}{dims})",
                    entry.name
                );
                if let (Some(side), Some(heat)) = (&entry.side_by_side, &entry.heatmap) {
                    println!("golden:   side-by-side {}", side.display());
                    println!("golden:   heatmap      {}", heat.display());
                }
            }
            EntryStatus::MissingCandidate => {
                missing_candidate += 1;
                println!(
                    "golden: {}  MISSING CANDIDATE (run the scenario that produces it)",
                    entry.name
                );
            }
            EntryStatus::MissingGolden => {
                missing_golden += 1;
                println!(
                    "golden: {}  no golden yet — skipped (bless with `cargo xtask golden --bless {}`)",
                    entry.name, entry.name
                );
            }
            EntryStatus::DecodeError(err) => {
                decode_errors += 1;
                println!("golden: {}  DECODE ERROR ({err})", entry.name);
            }
        }
    }
    println!(
        "golden: {} matched, {} failed, {} missing candidate, {} decode error, {} unblessed (skipped) — {} goldens, {} candidates",
        matched,
        failed,
        missing_candidate,
        decode_errors,
        missing_golden,
        report.goldens_found,
        report.candidates_found
    );
    if failed + missing_candidate + decode_errors > 0 {
        println!("golden: diffs in {}", cfg.diff_dir.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!(
                "zug-golden-test-{}-{label}-{n}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("temp dir creates");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn config_in(dir: &TempDir) -> GoldenConfig {
        GoldenConfig {
            golden_dir: dir.0.join("golden"),
            candidate: dir.0.join("candidates"),
            diff_dir: dir.0.join("diffs"),
            threshold: DEFAULT_THRESHOLD,
            bless: None,
        }
    }

    fn write_png(path: &Path, img: &RgbaImage) {
        std::fs::create_dir_all(path.parent().expect("png has a parent"))
            .expect("png parent creates");
        img.save(path).expect("png writes");
    }

    fn solid(width: u32, height: u32, pixel: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(width, height, Rgba(pixel))
    }

    fn golden_and_candidate(dir: &TempDir, name: &str, golden: &RgbaImage, candidate: &RgbaImage) {
        write_png(&dir.0.join("golden").join(name), golden);
        write_png(&dir.0.join("candidates").join(name), candidate);
    }

    #[test]
    fn yiq_delta_is_zero_for_identical_pixels() {
        for pixel in [
            [0, 0, 0, 255],
            [255, 255, 255, 255],
            [76, 141, 255, 255],
            [10, 20, 30, 128],
        ] {
            assert!(
                yiq_delta(pixel, pixel).abs() < 1e-6,
                "identical {pixel:?} deltas to zero"
            );
        }
    }

    #[test]
    fn yiq_delta_is_symmetric_and_bounded() {
        let a = [200, 30, 76, 255];
        let b = [76, 141, 255, 255];
        let (forward, backward) = (yiq_delta(a, b), yiq_delta(b, a));
        assert!(
            (forward - backward).abs() < 1e-4,
            "YIQ delta must be symmetric ({forward} vs {backward})"
        );
        assert!(
            forward > 0.0 && forward <= MAX_YIQ_DELTA + 1e-3,
            "delta stays in range, got {forward}"
        );
    }

    #[test]
    fn yiq_delta_small_change_is_small_and_large_is_large() {
        let base = [100, 100, 100, 255];
        let small = yiq_delta(base, [101, 100, 100, 255]);
        assert!(
            small > 0.0 && small < DIFFERENT_DELTA_CUTOFF,
            "1 LSB must stay under the 'different' cutoff, got {small}"
        );
        let black_white = yiq_delta([0, 0, 0, 255], [255, 255, 255, 255]);
        assert!(
            black_white > 30_000.0 && black_white <= MAX_YIQ_DELTA + 1e-3,
            "black/white is near the maximum, got {black_white}"
        );
    }

    #[test]
    fn yiq_delta_composites_transparency_over_black() {
        let delta = yiq_delta([255, 0, 0, 0], [0, 255, 0, 0]);
        assert!(
            delta.abs() < 1e-6,
            "transparent pixels composite identically, got {delta}"
        );
        let mid = yiq_delta([255, 255, 255, 128], [0, 0, 0, 255]);
        assert!(
            mid > 5_000.0 && mid < 20_000.0,
            "half-transparent white is mid-grey, got {mid}"
        );
    }

    #[test]
    fn compare_identical_images_passes_with_zero_score() {
        let img = solid(8, 8, [6, 10, 22, 255]);
        let diff = compare_images(&img, &img);
        assert_eq!(diff.score, 0.0);
        assert_eq!(diff.differing_pixels, 0);
        assert_eq!(diff.differing_fraction, 0.0);
        assert!(diff.passes(DEFAULT_THRESHOLD));
    }

    #[test]
    fn compare_whole_frame_recolour_fails() {
        let diff = compare_images(
            &solid(8, 8, [0, 0, 255, 255]),
            &solid(8, 8, [255, 0, 0, 255]),
        );
        assert!(diff.score > DEFAULT_THRESHOLD, "score {}", diff.score);
        assert_eq!(diff.differing_pixels, 64);
        assert!((diff.differing_fraction - 1.0).abs() < 1e-6);
        assert!(!diff.passes(DEFAULT_THRESHOLD));
        assert!(!diff.dimension_mismatch);
    }

    #[test]
    fn compare_single_pixel_change_is_perceptually_small() {
        let mut golden = solid(16, 16, [100, 100, 100, 255]);
        let mut candidate = golden.clone();
        candidate.put_pixel(3, 5, Rgba([255, 0, 0, 255]));
        golden.put_pixel(15, 15, Rgba([100, 100, 100, 255]));
        let diff = compare_images(&golden, &candidate);
        assert_eq!(diff.differing_pixels, 1);
        assert!(
            diff.score < DEFAULT_THRESHOLD,
            "one pixel of 256 fits the budget, got {}",
            diff.score
        );
        assert!(diff.passes(DEFAULT_THRESHOLD));
        assert!(!diff.passes(0.0));
    }

    #[test]
    fn compare_subtle_shift_scores_near_zero() {
        let diff = compare_images(
            &solid(16, 16, [100, 100, 100, 255]),
            &solid(16, 16, [101, 100, 100, 255]),
        );
        assert!(
            diff.score > 0.0 && diff.score < 0.001,
            "score {}",
            diff.score
        );
        assert!(diff.passes(DEFAULT_THRESHOLD));
        assert!(!diff.passes(0.0));
    }

    #[test]
    fn compare_dimension_mismatch_fails_and_counts_overshoot() {
        let diff = compare_images(
            &solid(8, 4, [50, 50, 50, 255]),
            &solid(4, 8, [50, 50, 50, 255]),
        );
        assert!(diff.dimension_mismatch);
        assert_eq!((diff.width, diff.height), (8, 8));
        // Overlapping 4x4 matches; the remaining 48 pixels overshoot.
        assert_eq!(diff.differing_pixels, 48);
        assert!(!diff.passes(1.0));
    }

    #[test]
    fn compare_empty_frames_do_not_divide_by_zero() {
        let diff = compare_images(&RgbaImage::new(0, 0), &RgbaImage::new(0, 0));
        assert_eq!(diff.score, 0.0);
        assert!(diff.passes(DEFAULT_THRESHOLD));
    }

    #[test]
    fn passes_respects_the_threshold_boundary() {
        let mut diff = compare_images(&solid(2, 2, [0, 0, 0, 255]), &solid(2, 2, [0, 0, 0, 255]));
        diff.score = 0.02;
        assert!(diff.passes(0.02));
        assert!(!diff.passes(0.019));
        diff.dimension_mismatch = true;
        assert!(!diff.passes(1.0));
    }

    #[test]
    fn heatmap_of_identical_images_is_black() {
        let img = solid(6, 4, [76, 141, 255, 255]);
        let heat = create_heatmap(&img, &img);
        assert_eq!(heat.dimensions(), img.dimensions());
        let all_black = (0..heat.height())
            .all(|y| (0..heat.width()).all(|x| heat.get_pixel(x, y).0 == [0, 0, 0, 255]));
        assert!(all_black, "identical frames heatmap to black");
    }

    #[test]
    fn heatmap_highlights_only_the_changed_pixel() {
        // Blue against red is near the bottom of the YIQ range, so the
        // changed pixel glows hot while the matching corners stay black.
        let golden = solid(4, 4, [0, 0, 255, 255]);
        let mut candidate = golden.clone();
        candidate.put_pixel(2, 1, Rgba([255, 0, 0, 255]));
        let heat = create_heatmap(&golden, &candidate);
        assert_eq!(heat.dimensions(), (4, 4));
        let changed = heat.get_pixel(2, 1).0;
        assert!(
            changed[0] > 100 && changed[1] == 0 && changed[2] == 0 && changed[3] == 255,
            "changed pixel glows red, got {changed:?}"
        );
        assert_eq!(heat.get_pixel(0, 0).0, [0, 0, 0, 255]);
        assert_eq!(heat.get_pixel(3, 3).0, [0, 0, 0, 255]);
    }

    #[test]
    fn heatmap_paints_dimension_overshoot_magenta() {
        let heat = create_heatmap(
            &solid(6, 2, [50, 50, 50, 255]),
            &solid(2, 6, [50, 50, 50, 255]),
        );
        assert_eq!(heat.dimensions(), (6, 6));
        assert_eq!(heat.get_pixel(5, 5).0, OVERSHOOT_MAGENTA.0);
        assert_eq!(heat.get_pixel(1, 1).0, [0, 0, 0, 255]);
    }

    #[test]
    fn side_by_side_lays_out_golden_candidate_heatmap() {
        let golden = solid(10, 6, [255, 0, 0, 255]);
        let candidate = solid(10, 6, [0, 255, 0, 255]);
        let heat = create_heatmap(&golden, &candidate);
        let side = create_side_by_side(&golden, &candidate, &heat);
        let gap = SIDE_BY_SIDE_GAP;
        assert_eq!(side.width(), 30 + gap * 2);
        assert_eq!(side.height(), 6);
        assert_eq!(side.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(side.get_pixel(10 + gap, 0).0, [0, 255, 0, 255]);
        let heated = side.get_pixel(20 + gap * 2, 0).0;
        assert!(
            heated[0] > 50 && heated[1] == 0,
            "third panel is the heatmap, got {heated:?}"
        );
        assert_eq!(side.get_pixel(10, 3).0, CANVAS_BLACK.0);
    }

    #[test]
    fn side_by_side_pads_shorter_panels_with_black() {
        let golden = solid(4, 8, [10, 10, 10, 255]);
        let candidate = solid(4, 4, [200, 200, 200, 255]);
        let heat = create_heatmap(&golden, &candidate);
        assert_eq!(heat.dimensions(), (4, 8));
        let side = create_side_by_side(&golden, &candidate, &heat);
        assert_eq!(side.height(), 8);
        let candidate_x = 4 + SIDE_BY_SIDE_GAP;
        assert_eq!(side.get_pixel(candidate_x, 3).0, [200, 200, 200, 255]);
        assert_eq!(side.get_pixel(candidate_x, 7).0, CANVAS_BLACK.0);
    }

    #[test]
    fn list_pngs_finds_nested_pngs_sorted_and_ignores_the_rest() {
        let dir = TempDir::new("listing");
        write_png(
            &dir.0.join("b").join("two.png"),
            &solid(2, 2, [0, 0, 0, 255]),
        );
        write_png(&dir.0.join("a.png"), &solid(2, 2, [0, 0, 0, 255]));
        write_png(&dir.0.join("UPPER.PNG"), &solid(2, 2, [0, 0, 0, 255]));
        std::fs::write(dir.0.join("notes.txt"), b"not a png").expect("writes txt");
        let found = list_pngs(&dir.0);
        let mut names: Vec<String> = found
            .iter()
            .map(|p| p.file_name().expect("named").to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["UPPER.PNG", "a.png", "two.png"]
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
        );
        let mut resorted = found.clone();
        resorted.sort();
        assert_eq!(found, resorted, "list_pngs returns sorted paths");
    }

    #[test]
    fn list_pngs_on_missing_dir_is_empty() {
        let dir = TempDir::new("missing");
        assert!(list_pngs(&dir.0.join("nowhere")).is_empty());
    }

    #[test]
    fn collect_candidates_accepts_a_single_file() {
        let dir = TempDir::new("single-file");
        let path = dir.0.join("one.png");
        write_png(&path, &solid(2, 2, [1, 2, 3, 255]));
        assert_eq!(collect_candidates(&path), vec![path]);
        assert!(collect_candidates(&dir.0.join("missing")).is_empty());
    }

    #[test]
    fn index_candidates_newest_wins_deterministically() {
        let dir = TempDir::new("index");
        let older = dir.0.join("a-old").join("scale-1.png");
        let newer = dir.0.join("b-new").join("scale-1.png");
        write_png(&older, &solid(2, 2, [255, 0, 0, 255]));
        // Created second, so newer by mtime AND lexicographically greater.
        write_png(&newer, &solid(2, 2, [0, 255, 0, 255]));
        let index = index_candidates(&[older, newer]);
        assert_eq!(
            index.get("scale-1.png"),
            Some(&dir.0.join("b-new").join("scale-1.png"))
        );
    }

    #[test]
    fn compare_with_no_goldens_passes() {
        let dir = TempDir::new("no-goldens");
        let cfg = config_in(&dir);
        write_png(
            &dir.0.join("candidates").join("a.png"),
            &solid(4, 4, [9, 9, 9, 255]),
        );
        let report = run_compare(&cfg).expect("compare runs");
        assert_eq!(report.goldens_found, 0);
        assert!(report.entries.is_empty());
        assert!(report.is_pass());
        assert!(!cfg.diff_dir.exists());
    }

    #[test]
    fn compare_empty_everything_passes() {
        let dir = TempDir::new("empty");
        let report = run_compare(&config_in(&dir)).expect("compare runs");
        assert!(report.is_pass());
    }

    #[test]
    fn compare_matching_pair_passes_without_diffs() {
        let dir = TempDir::new("match");
        let cfg = config_in(&dir);
        let img = solid(8, 8, [76, 141, 255, 255]);
        golden_and_candidate(&dir, "win.png", &img, &img);
        let report = run_compare(&cfg).expect("compare runs");
        assert!(report.is_pass());
        assert_eq!(report.entries.len(), 1);
        assert_eq!(report.entries[0].status, EntryStatus::Passed);
        assert!(!cfg.diff_dir.join("win.side-by-side.png").exists());
        assert!(!cfg.diff_dir.join("win.heatmap.png").exists());
    }

    #[test]
    fn compare_mismatch_writes_side_by_side_and_heatmap() {
        let dir = TempDir::new("mismatch");
        let cfg = config_in(&dir);
        golden_and_candidate(
            &dir,
            "win.png",
            &solid(12, 8, [0, 0, 255, 255]),
            &solid(12, 8, [255, 0, 0, 255]),
        );
        let report = run_compare(&cfg).expect("compare runs");
        assert!(!report.is_pass());
        assert_eq!(report.entries.len(), 1);
        assert_eq!(report.entries[0].status, EntryStatus::Failed);
        let side = cfg.diff_dir.join("win.side-by-side.png");
        let heat = cfg.diff_dir.join("win.heatmap.png");
        assert!(side.is_file() && heat.is_file());
        assert_eq!(
            report.entries[0].side_by_side.as_deref(),
            Some(side.as_path())
        );
        assert_eq!(report.entries[0].heatmap.as_deref(), Some(heat.as_path()));
        let heat_img = image::open(&heat).expect("heatmap decodes").to_rgba8();
        assert_eq!(heat_img.dimensions(), (12, 8));
        let heated = (0..heat_img.height()).all(|y| {
            (0..heat_img.width()).all(|x| {
                let p = heat_img.get_pixel(x, y).0;
                p[0] > 100 && p[3] == 255
            })
        });
        assert!(heated, "whole-frame swap heats up everywhere");
        let side_img = image::open(&side).expect("side-by-side decodes").to_rgba8();
        assert_eq!(side_img.width(), 36 + SIDE_BY_SIDE_GAP * 2);
    }

    #[test]
    fn compare_dimension_mismatch_writes_artifacts() {
        let dir = TempDir::new("dims");
        let cfg = config_in(&dir);
        golden_and_candidate(
            &dir,
            "win.png",
            &solid(10, 6, [10, 10, 10, 255]),
            &solid(8, 6, [10, 10, 10, 255]),
        );
        let report = run_compare(&cfg).expect("compare runs");
        assert!(!report.is_pass());
        assert!(cfg.diff_dir.join("win.side-by-side.png").is_file());
        assert!(cfg.diff_dir.join("win.heatmap.png").is_file());
        let diff = report.entries[0].diff.as_ref().expect("diff recorded");
        assert!(diff.dimension_mismatch);
        assert_eq!((diff.width, diff.height), (10, 6));
    }

    #[test]
    fn compare_golden_without_candidate_fails() {
        let dir = TempDir::new("missing-candidate");
        let cfg = config_in(&dir);
        write_png(
            &dir.0.join("golden").join("win.png"),
            &solid(4, 4, [1, 1, 1, 255]),
        );
        let report = run_compare(&cfg).expect("compare runs");
        assert!(!report.is_pass());
        assert_eq!(report.entries.len(), 1);
        assert_eq!(report.entries[0].status, EntryStatus::MissingCandidate);
    }

    #[test]
    fn compare_candidate_without_golden_is_skipped() {
        let dir = TempDir::new("missing-golden");
        let cfg = config_in(&dir);
        let img = solid(8, 8, [5, 5, 5, 255]);
        golden_and_candidate(&dir, "win.png", &img, &img);
        write_png(
            &dir.0.join("candidates").join("fresh.png"),
            &solid(8, 8, [9, 9, 9, 255]),
        );
        let report = run_compare(&cfg).expect("compare runs");
        assert!(report.is_pass(), "unblessed candidates never fail");
        let skipped: Vec<_> = report
            .entries
            .iter()
            .filter(|e| e.status == EntryStatus::MissingGolden)
            .map(|e| e.name.clone())
            .collect();
        assert_eq!(skipped, ["fresh.png"]);
    }

    #[test]
    fn compare_passing_run_removes_stale_diffs() {
        let dir = TempDir::new("stale");
        let cfg = config_in(&dir);
        let img = solid(8, 8, [5, 5, 5, 255]);
        golden_and_candidate(&dir, "win.png", &img, &img);
        std::fs::create_dir_all(&cfg.diff_dir).expect("diff dir creates");
        std::fs::write(cfg.diff_dir.join("win.side-by-side.png"), b"stale").expect("stale side");
        std::fs::write(cfg.diff_dir.join("win.heatmap.png"), b"stale").expect("stale heat");
        let report = run_compare(&cfg).expect("compare runs");
        assert!(report.is_pass());
        assert!(!cfg.diff_dir.join("win.side-by-side.png").exists());
        assert!(!cfg.diff_dir.join("win.heatmap.png").exists());
    }

    #[test]
    fn compare_uses_the_newest_duplicate_candidate() {
        let dir = TempDir::new("duplicate");
        let cfg = config_in(&dir);
        let golden = solid(8, 8, [255, 0, 0, 255]);
        let matching = solid(8, 8, [255, 0, 0, 255]);
        let different = solid(8, 8, [0, 0, 255, 255]);
        write_png(&dir.0.join("golden").join("win.png"), &golden);
        write_png(
            &dir.0.join("candidates").join("a-old").join("win.png"),
            &matching,
        );
        // Newer run's red->blue swap must not be masked by the old match.
        write_png(
            &dir.0.join("candidates").join("b-new").join("win.png"),
            &different,
        );
        let report = run_compare(&cfg).expect("compare runs");
        assert!(!report.is_pass(), "newest candidate decides the run");
        assert!(cfg.diff_dir.join("win.heatmap.png").is_file());
    }

    #[test]
    fn compare_accepts_a_single_candidate_file() {
        let dir = TempDir::new("single-candidate");
        let img = solid(8, 8, [7, 7, 7, 255]);
        write_png(&dir.0.join("golden").join("win.png"), &img);
        let candidate_file = dir.0.join("shots").join("win.png");
        write_png(&candidate_file, &img);
        let cfg = GoldenConfig {
            golden_dir: dir.0.join("golden"),
            candidate: candidate_file,
            diff_dir: dir.0.join("diffs"),
            threshold: DEFAULT_THRESHOLD,
            bless: None,
        };
        let report = run_compare(&cfg).expect("compare runs");
        assert!(report.is_pass());
    }

    #[test]
    fn compare_undecodable_golden_is_an_error_entry() {
        let dir = TempDir::new("decode");
        let cfg = config_in(&dir);
        std::fs::create_dir_all(dir.0.join("golden")).expect("golden creates");
        std::fs::write(dir.0.join("golden").join("broken.png"), b"not a png").expect("writes");
        write_png(
            &dir.0.join("candidates").join("broken.png"),
            &solid(4, 4, [1, 1, 1, 255]),
        );
        let report = run_compare(&cfg).expect("compare runs");
        assert!(!report.is_pass());
        assert!(matches!(
            report.entries[0].status,
            EntryStatus::DecodeError(_)
        ));
    }

    #[test]
    fn compare_threshold_flag_flips_a_subtle_change() {
        let dir = TempDir::new("threshold");
        let golden = solid(16, 16, [100, 100, 100, 255]);
        let candidate = solid(16, 16, [101, 100, 100, 255]);
        golden_and_candidate(&dir, "win.png", &golden, &candidate);
        let strict = GoldenConfig {
            threshold: 0.0,
            ..config_in(&dir)
        };
        assert!(!run_compare(&strict).expect("strict").is_pass());
        let lenient = GoldenConfig {
            threshold: 0.5,
            ..config_in(&dir)
        };
        assert!(run_compare(&lenient).expect("lenient").is_pass());
    }

    #[test]
    fn bless_copies_one_candidate_into_golden_then_matches() {
        let dir = TempDir::new("bless-file");
        let cfg = config_in(&dir);
        let img = solid(10, 10, [76, 141, 255, 255]);
        let src = dir.0.join("candidates").join("run-1").join("win.png");
        write_png(&src, &img);
        let blessed = run_bless(&cfg, "win").expect("bless by bare name");
        assert_eq!(blessed, vec![cfg.golden_dir.join("win.png")]);
        assert_eq!(
            std::fs::read(&blessed[0]).expect("blessed reads"),
            std::fs::read(&src).expect("source reads")
        );
        assert!(run_compare(&cfg).expect("compare after bless").is_pass());
    }

    #[test]
    fn bless_accepts_the_extension_and_an_explicit_path() {
        let dir = TempDir::new("bless-ext");
        let cfg = config_in(&dir);
        write_png(&cfg.candidate.join("win.png"), &solid(6, 6, [1, 2, 3, 255]));
        let by_name = run_bless(&cfg, "win.png").expect("bless with extension");
        assert_eq!(by_name, vec![cfg.golden_dir.join("win.png")]);
        std::fs::remove_file(cfg.golden_dir.join("win.png")).expect("unblesses");
        let src = dir.0.join("shots").join("win.png");
        write_png(&src, &solid(6, 6, [1, 2, 3, 255]));
        let by_path = run_bless(&cfg, &src.to_string_lossy()).expect("bless by path");
        assert_eq!(by_path, vec![cfg.golden_dir.join("win.png")]);
    }

    #[test]
    fn bless_directory_copies_every_png_under_it() {
        let dir = TempDir::new("bless-dir");
        let cfg = config_in(&dir);
        let scn = dir.0.join("candidates").join("srch-02");
        write_png(&scn.join("a.png"), &solid(4, 4, [1, 1, 1, 255]));
        write_png(&scn.join("b.png"), &solid(4, 4, [2, 2, 2, 255]));
        let blessed = run_bless(&cfg, "srch-02").expect("bless directory");
        assert_eq!(
            blessed,
            vec![cfg.golden_dir.join("a.png"), cfg.golden_dir.join("b.png")]
        );
        assert!(run_compare(&cfg).expect("compare").is_pass());
    }

    #[test]
    fn bless_colliding_directory_names_error_instead_of_overwriting() {
        let dir = TempDir::new("bless-collide");
        let cfg = config_in(&dir);
        let scn = dir.0.join("candidates").join("scn");
        write_png(
            &scn.join("one").join("win.png"),
            &solid(4, 4, [255, 0, 0, 255]),
        );
        write_png(
            &scn.join("two").join("win.png"),
            &solid(4, 4, [0, 0, 255, 255]),
        );
        let err = run_bless(&cfg, "scn").expect_err("colliding names refuse");
        assert!(
            err.contains("duplicate"),
            "error explains the collision: {err}"
        );
        assert!(!cfg.golden_dir.join("win.png").exists());
    }

    #[test]
    fn bless_unknown_name_errors() {
        let dir = TempDir::new("bless-unknown");
        let cfg = config_in(&dir);
        write_png(
            &dir.0.join("candidates").join("win.png"),
            &solid(4, 4, [1, 1, 1, 255]),
        );
        let err = run_bless(&cfg, "nope").expect_err("unknown names refuse");
        assert!(
            err.contains("no candidate"),
            "error names the problem: {err}"
        );
        assert!(!cfg.golden_dir.join("nope.png").exists());
    }

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parse_defaults_point_at_the_repo_layout() {
        let root = Path::new("/repo");
        let parsed = parse_args(root, &args(&[])).expect("empty args parse");
        assert!(!parsed.help);
        assert!(parsed.cfg.bless.is_none());
        assert_eq!(
            parsed.cfg.golden_dir,
            Path::new("/repo/lab/golden").to_path_buf()
        );
        assert_eq!(
            parsed.cfg.candidate,
            Path::new("/repo/target/lab").to_path_buf()
        );
        assert_eq!(
            parsed.cfg.diff_dir,
            Path::new("/repo/target/lab/golden-diffs").to_path_buf()
        );
        assert_eq!(parsed.cfg.threshold, DEFAULT_THRESHOLD);
    }

    #[test]
    fn parse_positional_and_flags() {
        let root = Path::new("/repo");
        let parsed = parse_args(
            root,
            &args(&["out", "--threshold", "0.01", "--bless", "srch-02"]),
        )
        .expect("bless args parse");
        assert_eq!(parsed.cfg.candidate, Path::new("out").to_path_buf());
        assert_eq!(parsed.cfg.threshold, 0.01);
        assert_eq!(parsed.cfg.bless.as_deref(), Some("srch-02"));
        let parsed = parse_args(
            root,
            &args(&[
                "--candidate-dir",
                "shots",
                "--golden-dir",
                "g",
                "--diff-dir",
                "d",
            ]),
        )
        .expect("dir flags parse");
        assert_eq!(parsed.cfg.candidate, Path::new("shots").to_path_buf());
        assert_eq!(parsed.cfg.golden_dir, Path::new("g").to_path_buf());
        assert_eq!(parsed.cfg.diff_dir, Path::new("d").to_path_buf());
    }

    #[test]
    fn parse_rejects_ambiguous_and_invalid_args() {
        let root = Path::new("/repo");
        assert!(parse_args(root, &args(&["pos", "--candidate-dir", "shots"])).is_err());
        assert!(parse_args(root, &args(&["a", "b"])).is_err());
        assert!(parse_args(root, &args(&["--threshold"])).is_err());
        assert!(parse_args(root, &args(&["--threshold", "2"])).is_err());
        assert!(parse_args(root, &args(&["--threshold", "nan"])).is_err());
        assert!(parse_args(root, &args(&["--bless"])).is_err());
        assert!(parse_args(root, &args(&["--nope"])).is_err());
    }

    #[test]
    fn parse_help_is_reported_not_an_error() {
        let parsed = parse_args(Path::new("/repo"), &args(&["--help"])).expect("help parses");
        assert!(parsed.help);
    }

    #[test]
    fn diff_paths_splits_the_stem_from_the_name() {
        let (side, heat) = diff_paths(Path::new("/d"), "scale-1.png");
        assert_eq!(side, Path::new("/d/scale-1.side-by-side.png").to_path_buf());
        assert_eq!(heat, Path::new("/d/scale-1.heatmap.png").to_path_buf());
    }
}
