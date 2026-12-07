//! `cargo xtask perf` — grade a lab instance against `perf-budgets.toml` (LAB-08).
//!
//! ```text
//! cargo xtask perf               ephemeral lab instance, driven, graded
//! cargo xtask perf --smoke       same ephemeral run, named for `cargo xtask check`
//! cargo xtask perf --lab <name>  grade an already-running lab instance
//! cargo xtask perf --json        print the snapshot as JSON
//! ```
//!
//! The ephemeral path is the "one command from a fresh worktree" contract: it
//! it builds `zug.exe` if needed, starts a throwaway `--lab` instance, drives
//! `open` + `type` so the p95s exist, takes a `perf` snapshot over the same
//! pipe `zugctl` uses, grades it through [`zug_lab::perf::evaluate_budgets`],
//! prints one line per measured budget, and exits non-zero on any violation.
//! `--lab` skips the instance spawn and only reads the snapshot; it fails when
//! no samples exist yet (drive `open`/`type` first).
//!
//! Budgets the probe cannot measure (index builds, indexer RAM, installer
//! size, WASM extension cost, idle CPU) are listed as "not measured" rather
//! than passed or failed: they need artifacts the lab never produces.
//!
//! `--smoke` is the `cargo xtask check` form of this command. It is the same
//! ephemeral run with the same strict grading — it exists mainly so the gate
//! has a stable, named step; a timing-budget regression fails the probe
//! identically either way (see the evaluator in `zug-lab`'s `perf` module).
//!
//! **What the timings mean.** `hotkey_to_visible_ms_p95` and
//! `keystroke_to_results_ms_p95_10k` are the automation pipe handler's own
//! durations (`crates/zug-lab/src/rpc.rs`): they are *lab-RPC-only* and
//! exclude GPUI layout, text shaping and Present, so they are labelled
//! `(lab-rpc-only, not Win32 show)` in human output and must never be quoted
//! as real hotkey → show latency. RAM and `cold_start_ms` are real process
//! measurements; their budgets target the release launcher, so `--smoke`
//! prints their overruns loudly but does not fail on them.

use serde::Deserialize;
use std::path::Path;
use std::process::ExitCode;

use zug_lab::perf::{evaluate_budgets, PerfBudgets, PerfSnapshot};
use zug_lab::{call_pipe, LabConfig, RpcRequest};

/// Default budgets file (`docs/spec/perf-budgets.toml`).
const DEFAULT_BUDGETS: &str = "docs/spec/perf-budgets.toml";
/// Instance name for the ephemeral probe run.
const PROBE_NAME: &str = "selftest-perf-probe";

/// Metrics the lab probe times through the automation pipe. They measure the
/// `zugctl` RPC handler, **not** the Win32 hotkey → show path: no GPUI layout,
/// text shaping or Present is inside them (see
/// `crates/zug-lab/src/rpc.rs`). They must never be reported as real
/// hotkey-to-visible latency.
const LAB_RPC_TIMINGS: [&str; 2] = [
    "hotkey_to_visible_ms_p95",
    "keystroke_to_results_ms_p95_10k",
];

/// Label appended to a lab-RPC-only timing in human output.
const LAB_RPC_LABEL: &str = "(lab-rpc-only, not Win32 show)";

/// Whether `metric` is a lab-RPC timing rather than an end-to-end measure.
fn is_lab_rpc_timing(metric: &str) -> bool {
    LAB_RPC_TIMINGS.contains(&metric)
}

/// The table label for `metric`, tagged so a lab-RPC number can never be
/// mistaken for real Win32 show latency.
fn row_label(metric: &str) -> String {
    if is_lab_rpc_timing(metric) {
        format!("{metric} {LAB_RPC_LABEL}")
    } else {
        metric.to_owned()
    }
}

/// Entry point for `cargo xtask perf ...`.
pub fn main(args: &[String]) -> ExitCode {
    match run(args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(err) => {
            eprintln!("perf: {err}");
            ExitCode::from(1)
        }
    }
}

/// Returns `Ok(pass)`; prints the per-budget table either way.
///
/// `--smoke` (the `cargo xtask check` form) gates only on the timing
/// budgets plus snapshot shape. RAM and cold start are printed as warnings
/// there: the 60 MB / 200 ms budgets target the *release* launcher, while
/// the smoke runs a debug GPUI binary whose private heap exceeds 60 MB on
/// every dev box. A standalone `cargo xtask perf` grades every measurable
/// budget strictly, including RAM and cold start.
fn run(args: &[String]) -> Result<bool, String> {
    let mut lab: Option<String> = None;
    let mut budgets_path = DEFAULT_BUDGETS.to_owned();
    let mut json = false;
    let mut smoke = false;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--smoke" => smoke = true,
            "--json" => json = true,
            "--lab" => {
                lab = Some(
                    it.next()
                        .ok_or_else(|| "--lab needs an instance name".to_owned())?
                        .clone(),
                );
            }
            "--budgets" => {
                budgets_path = it
                    .next()
                    .ok_or_else(|| "--budgets needs a path".to_owned())?
                    .clone();
            }
            "--help" | "-h" => {
                print_help();
                return Ok(true);
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }

    let budgets = parse_budgets(Path::new(&budgets_path))?;
    let snapshot = match lab {
        Some(name) => existing_snapshot(&name)?,
        None => ephemeral_snapshot()?,
    };

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&snapshot).map_err(|err| err.to_string())?
        );
    } else {
        print_table(&snapshot, &budgets);
    }

    if snapshot.open_count == 0 || snapshot.type_count == 0 {
        eprintln!(
            "perf: no samples in snapshot (open={}, type={}); drive open/type first",
            snapshot.open_count, snapshot.type_count
        );
        return Ok(false);
    }
    if snapshot.qpc_frequency <= 0 {
        eprintln!(
            "perf: QPC frequency is not positive ({})",
            snapshot.qpc_frequency
        );
        return Ok(false);
    }

    let violations = evaluate_budgets(&snapshot, &to_core(&budgets));
    if smoke {
        let timing: Vec<_> = violations
            .iter()
            .filter(|v| is_lab_rpc_timing(&v.metric))
            .collect();
        let overruns: Vec<_> = violations
            .iter()
            .filter(|v| !is_lab_rpc_timing(&v.metric))
            .collect();
        for violation in &timing {
            eprintln!(
                "perf: OVER BUDGET (smoke) {} {LAB_RPC_LABEL}: measured {:.3} > budget {:.3}",
                violation.metric, violation.measured, violation.budget
            );
        }
        if !overruns.is_empty() {
            // Loud, but non-fatal: the 60 MB / 200 ms budgets target the
            // release launcher, and this smoke runs a debug GPUI binary.
            eprintln!(
                "perf: SMOKE NON-FATAL — {} budget(s) over in the debug smoke run (strict in a standalone `cargo xtask perf`):",
                overruns.len()
            );
            for violation in &overruns {
                eprintln!(
                    "perf:   {}: measured {:.1} > budget {:.1} ({:.2}x)",
                    violation.metric,
                    violation.measured,
                    violation.budget,
                    if violation.budget > 0.0 {
                        violation.measured / violation.budget
                    } else {
                        f64::INFINITY
                    }
                );
            }
        }
        return Ok(timing.is_empty());
    }
    for violation in &violations {
        let label = if is_lab_rpc_timing(&violation.metric) {
            format!(" {LAB_RPC_LABEL}")
        } else {
            String::new()
        };
        eprintln!(
            "perf: OVER BUDGET {}{label}: measured {:.3} > budget {:.3}",
            violation.metric, violation.measured, violation.budget
        );
    }
    Ok(violations.is_empty())
}

fn print_help() {
    println!("usage: cargo xtask perf [--smoke] [--json] [--lab <name>] [--budgets <path>]");
    println!("  default (no --lab): ephemeral instance, driven with open+type, then graded");
    println!("  --smoke: same run, but gates only on the lab-RPC timing budgets (the `cargo xtask check` form; RAM/cold start are printed as SMOKE NON-FATAL, they target the release build)");
    println!("  --lab: grade an already-running instance (needs samples first)");
    println!("  budgets default: {DEFAULT_BUDGETS}");
}

/// `docs/spec/perf-budgets.toml` as parsed by xtask.
#[derive(Debug, Deserialize)]
#[serde(default)]
struct BudgetFile {
    hotkey_to_visible_ms_p95: f64,
    keystroke_to_results_ms_p95_10k: f64,
    keystroke_to_results_ms_p95_1m_files: f64,
    idle_ram_mb_total: f64,
    idle_cpu_percent: f64,
    cold_start_ms: f64,
    initial_index_1m_files_s: f64,
    indexer_ram_mb_1m_files: f64,
    installer_mb: f64,
    wasm_extension_idle_mb: f64,
}

#[allow(clippy::derivable_impls)]
impl Default for BudgetFile {
    fn default() -> Self {
        Self {
            hotkey_to_visible_ms_p95: f64::INFINITY,
            keystroke_to_results_ms_p95_10k: f64::INFINITY,
            keystroke_to_results_ms_p95_1m_files: f64::INFINITY,
            idle_ram_mb_total: f64::INFINITY,
            idle_cpu_percent: f64::INFINITY,
            cold_start_ms: f64::INFINITY,
            initial_index_1m_files_s: f64::INFINITY,
            indexer_ram_mb_1m_files: f64::INFINITY,
            installer_mb: f64::INFINITY,
            wasm_extension_idle_mb: f64::INFINITY,
        }
    }
}

/// Reads `path` and parses it as perf budgets. Missing keys default to +∞.
fn parse_budgets(path: &Path) -> Result<BudgetFile, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    toml::from_str(&raw).map_err(|err| format!("{} is not valid TOML: {err}", path.display()))
}

fn to_core(file: &BudgetFile) -> PerfBudgets {
    PerfBudgets {
        hotkey_to_visible_ms_p95: file.hotkey_to_visible_ms_p95,
        keystroke_to_results_ms_p95_10k: file.keystroke_to_results_ms_p95_10k,
        keystroke_to_results_ms_p95_1m_files: file.keystroke_to_results_ms_p95_1m_files,
        idle_ram_mb_total: file.idle_ram_mb_total,
        idle_cpu_percent: file.idle_cpu_percent,
        cold_start_ms: file.cold_start_ms,
        initial_index_1m_files_s: file.initial_index_1m_files_s,
        indexer_ram_mb_1m_files: file.indexer_ram_mb_1m_files,
        installer_mb: file.installer_mb,
        wasm_extension_idle_mb: file.wasm_extension_idle_mb,
    }
}

/// Prints the per-budget table. Only measured rows carry a verdict; the
/// unmeasurable rows are labelled so a reader never mistakes silence for a
/// pass.
fn print_table(snapshot: &PerfSnapshot, budgets: &BudgetFile) {
    fn row(name: &str, measured: f64, budget: f64, measured_ok: bool) {
        let verdict = if !measured_ok {
            "(no samples)"
        } else if measured > budget {
            "OVER BUDGET"
        } else {
            "ok"
        };
        println!("  {name:<56} measured {measured:>10.3}  budget {budget:>10.3}  {verdict}");
    }
    println!(
        "perf: pid={} rss={:.1}MiB private={:.1}MiB qpc={} uptime_ms={}",
        snapshot.pid,
        snapshot.rss_mb,
        snapshot.private_mb,
        snapshot.qpc_frequency,
        snapshot.uptime_ms
    );
    println!(
        "perf: timing rows marked {LAB_RPC_LABEL} measure the automation pipe handler — they exclude GPUI layout, text shaping and Present"
    );
    row(
        &row_label("hotkey_to_visible_ms_p95"),
        snapshot.hotkey_to_visible_ms_p95,
        budgets.hotkey_to_visible_ms_p95,
        snapshot.open_count > 0,
    );
    row(
        &row_label("keystroke_to_results_ms_p95_10k"),
        snapshot.keystroke_to_results_ms_p95,
        budgets.keystroke_to_results_ms_p95_10k,
        snapshot.type_count > 0,
    );
    row(
        "idle_ram_mb_total (private)",
        snapshot.total_private_mb,
        budgets.idle_ram_mb_total,
        true,
    );
    match snapshot.cold_start_ms {
        Some(cold_start_ms) => row(
            "cold_start_ms (process start -> ready)",
            cold_start_ms,
            budgets.cold_start_ms,
            true,
        ),
        None => println!(
            "  {:<56} measured     (none)   budget {:>10.3}  (no samples)",
            "cold_start_ms (process start -> ready)", budgets.cold_start_ms
        ),
    }
    if !snapshot.frame_times_ms.is_empty() {
        println!(
            "  frame_p95_ms                                       measured {:>10.3}  (informational, no budget)",
            snapshot.frame_p95_ms
        );
    }
    for name in [
        "idle_cpu_percent",
        "keystroke_to_results_ms_p95_1m_files",
        "initial_index_1m_files_s",
        "indexer_ram_mb_1m_files",
        "installer_mb",
        "wasm_extension_idle_mb",
    ] {
        println!("  {name:<56} not measured by the lab probe");
    }
    println!(
        "  {:<56} not measured by the lab probe (needs a real Alt+Space run)",
        "win32 hotkey_to_show_ms (real path)"
    );
    // Make every overrun explicit: the per-row verdict is easy to miss in a
    // long table, and RAM / cold start are exactly the rows a reviewer is
    // tempted to skim because `--smoke` does not fail on them.
    let overruns = overrun_summary(snapshot, budgets);
    if !overruns.is_empty() {
        println!("perf: {} budget(s) over:", overruns.len());
        for line in overruns {
            println!("  {line}");
        }
    }
}

/// One `metric: measured > budget` line per overrun, for the human summary.
fn overrun_summary(snapshot: &PerfSnapshot, budgets: &BudgetFile) -> Vec<String> {
    let mut over = Vec::new();
    let mut push = |name: &str, measured: f64, budget: f64| {
        if measured > budget {
            over.push(format!(
                "{name}: measured {measured:.1} > budget {budget:.1}"
            ));
        }
    };
    if snapshot.open_count > 0 {
        push(
            &row_label("hotkey_to_visible_ms_p95"),
            snapshot.hotkey_to_visible_ms_p95,
            budgets.hotkey_to_visible_ms_p95,
        );
    }
    if snapshot.type_count > 0 {
        push(
            &row_label("keystroke_to_results_ms_p95_10k"),
            snapshot.keystroke_to_results_ms_p95,
            budgets.keystroke_to_results_ms_p95_10k,
        );
    }
    push(
        "idle_ram_mb_total (private)",
        snapshot.total_private_mb,
        budgets.idle_ram_mb_total,
    );
    if let Some(cold_start_ms) = snapshot.cold_start_ms {
        push(
            "cold_start_ms (process start -> ready)",
            cold_start_ms,
            budgets.cold_start_ms,
        );
    }
    over
}

/// Snapshot of an already-running instance, over its pipe.
fn existing_snapshot(name: &str) -> Result<PerfSnapshot, String> {
    let config = LabConfig::new(name).map_err(|err| err.message().to_owned())?;
    rpc_perf(&config.pipe_name)
}

/// Ephemeral instance: spawn, drive with `open` + `type`, snapshot, quit.
fn ephemeral_snapshot() -> Result<PerfSnapshot, String> {
    let root = crate::lab::workspace_root()
        .join("target")
        .join("lab-perf")
        .join(format!("run-{}", std::process::id()));
    std::fs::create_dir_all(&root)
        .map_err(|err| format!("cannot create {}: {err}", root.display()))?;
    let exe = crate::lab::zug_exe()?;
    println!("perf: starting ephemeral probe instance");
    let mut run = crate::lab::LabRun::start(&exe, &root, PROBE_NAME)?;
    run.wait_ready()?;

    let config = LabConfig::new(PROBE_NAME).map_err(|err| err.message().to_owned())?;
    rpc(&config.pipe_name, "open")?;
    rpc_text(&config.pipe_name, "type", "h")?;
    rpc(&config.pipe_name, "wait")?;
    let snapshot = rpc_perf(&config.pipe_name)?;

    let exit = run.quit_and_wait()?;
    if exit != Some(0) {
        eprintln!("perf: probe instance exited with {exit:?} (expected 0)");
    }
    Ok(snapshot)
}

fn rpc(pipe_name: &str, cmd: &str) -> Result<(), String> {
    let response = call_pipe(pipe_name, &request(cmd))?;
    if response.ok {
        Ok(())
    } else {
        Err(format!(
            "probe {cmd} failed: {}",
            response
                .error
                .unwrap_or_else(|| "request failed".to_owned())
        ))
    }
}

fn rpc_text(pipe_name: &str, cmd: &str, text: &str) -> Result<(), String> {
    let mut req = request(cmd);
    req.text = Some(text.to_owned());
    let response = call_pipe(pipe_name, &req)?;
    if response.ok {
        Ok(())
    } else {
        Err(format!(
            "probe {cmd} failed: {}",
            response
                .error
                .unwrap_or_else(|| "request failed".to_owned())
        ))
    }
}

fn rpc_perf(pipe_name: &str) -> Result<PerfSnapshot, String> {
    let response = call_pipe(pipe_name, &request("perf"))?;
    if !response.ok {
        return Err(format!(
            "probe perf failed: {}",
            response
                .error
                .unwrap_or_else(|| "request failed".to_owned())
        ));
    }
    response
        .perf
        .ok_or_else(|| "perf reply carried no snapshot".to_owned())
}

fn request(cmd: &str) -> RpcRequest {
    RpcRequest {
        cmd: cmd.to_owned(),
        text: None,
        chord: None,
        index: None,
        id: None,
        since_ms: None,
        timeout_ms: None,
        path: None,
        scale: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budgets_toml() -> &'static str {
        "hotkey_to_visible_ms_p95 = 16\nkeystroke_to_results_ms_p95_10k = 8\nidle_ram_mb_total = 60\ncold_start_ms = 200\n"
    }

    #[test]
    fn parses_the_checked_in_budgets_file_shape() {
        let file: BudgetFile = toml::from_str(budgets_toml()).expect("budgets TOML parses");
        assert_eq!(file.hotkey_to_visible_ms_p95, 16.0);
        assert_eq!(file.keystroke_to_results_ms_p95_10k, 8.0);
        assert_eq!(file.idle_ram_mb_total, 60.0);
        assert_eq!(file.cold_start_ms, 200.0);
        // Unlisted budgets default to +∞ rather than 0, so a partial
        // budgets file can never fail on a budget it never set.
        assert!(file.installer_mb.is_infinite());
        let core = to_core(&file);
        assert_eq!(core.hotkey_to_visible_ms_p95, 16.0);
    }

    #[test]
    fn rejects_malformed_budgets_toml() {
        assert!(toml::from_str::<BudgetFile>("hotkey_to_visible_ms_p95 = \"fast\"").is_err());
    }

    #[test]
    fn parses_the_repository_budgets_file() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/spec/perf-budgets.toml");
        let file = parse_budgets(&path).expect("checked-in budgets parse");
        assert_eq!(file.hotkey_to_visible_ms_p95, 16.0);
        assert_eq!(file.keystroke_to_results_ms_p95_10k, 8.0);
        assert_eq!(file.idle_ram_mb_total, 60.0);
        assert_eq!(file.cold_start_ms, 200.0);
    }

    #[test]
    fn rpc_timings_are_labelled_and_ram_is_not() {
        assert!(is_lab_rpc_timing("hotkey_to_visible_ms_p95"));
        assert!(is_lab_rpc_timing("keystroke_to_results_ms_p95_10k"));
        assert!(!is_lab_rpc_timing("idle_ram_mb_total"));
        assert!(!is_lab_rpc_timing("cold_start_ms"));
        assert!(row_label("hotkey_to_visible_ms_p95").contains("lab-rpc-only, not Win32 show"));
        assert_eq!(row_label("idle_ram_mb_total"), "idle_ram_mb_total");
    }

    #[test]
    fn overrun_summary_names_every_over_budget_metric() {
        let budgets = BudgetFile {
            hotkey_to_visible_ms_p95: 16.0,
            keystroke_to_results_ms_p95_10k: 8.0,
            idle_ram_mb_total: 60.0,
            cold_start_ms: 200.0,
            ..BudgetFile::default()
        };
        let mut snapshot = quiet_snapshot();
        snapshot.open_count = 1;
        snapshot.type_count = 1;
        snapshot.hotkey_to_visible_ms_p95 = 1.0;
        snapshot.keystroke_to_results_ms_p95 = 0.5;
        snapshot.total_private_mb = 90.0;
        snapshot.cold_start_ms = Some(250.0);
        let over = overrun_summary(&snapshot, &budgets);
        assert_eq!(over.len(), 2, "{over:?}");
        assert!(over[0].contains("idle_ram_mb_total"));
        assert!(over[1].contains("cold_start_ms"));

        // A clean run reports nothing, and an unsampled timing is never an
        // overrun even when its placeholder value is large.
        snapshot.total_private_mb = 12.0;
        snapshot.cold_start_ms = Some(150.0);
        snapshot.open_count = 0;
        snapshot.hotkey_to_visible_ms_p95 = f64::MAX;
        assert!(overrun_summary(&snapshot, &budgets).is_empty());
    }

    fn quiet_snapshot() -> PerfSnapshot {
        PerfSnapshot {
            pid: 4242,
            rss_mb: 0.0,
            private_mb: 0.0,
            total_rss_mb: 0.0,
            total_private_mb: 0.0,
            processes: Vec::new(),
            hotkey_to_present_ms: 0.0,
            hotkey_to_visible_ms_p95: 0.0,
            keystroke_to_results_ms: 0.0,
            keystroke_to_results_ms_p95: 0.0,
            open_count: 0,
            type_count: 0,
            cold_start_ms: None,
            frame_times_ms: Vec::new(),
            frame_count: 0,
            frame_p95_ms: 0.0,
            qpc_frequency: 10_000_000,
            uptime_ms: 1,
        }
    }
}
