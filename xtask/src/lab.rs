//! `cargo xtask lab` — the lab self-test (LAB-01 + LAB-02 + LAB-04)
//! plus the TOML scenario runner (LAB-05).
//!
//! `cargo xtask lab --selftest` proves the lab-mode contract on real
//! processes, with nothing stealing focus and nothing left behind:
//!
//! 1. **single-instance** — `zug.exe --lab selftest-single` starts from an
//!    isolated `%LOCALAPPDATA%`, publishes `status.json` with dry-run on, no
//!    hotkeys/hooks, a fake clock, a 750x474 logical window and a real
//!    `WS_EX_NOACTIVATE` window that is never the foreground window; the
//!    instance then exits cleanly when `<data_dir>\quit` appears.
//! 2. **concurrent-instances** — two instances with different names run at the
//!    same time in their own data dirs and pipes, both keep focus, and both exit
//!    cleanly.
//! 3. **lab-02-zugctl** — a live `zug.exe --lab selftest-zugctl` is driven
//!    through `zugctl` (open, key, select, type, action, state, wait, logs,
//!    close, esc) and every command is asserted against the state snapshot.
//! 4. **lab-08-perf** — a live `zug.exe --lab selftest-perf` is driven with
//!    `open` + `type` and then `zugctl perf --json` is asserted for shape
//!    (QPC frequency, sample counts, frame times, per-process RSS, cold
//!    start). Strict budget grading belongs to `cargo xtask perf`, not the
//!    selftest, so a slow CI box cannot flake the gate here.
//! 5. **lab-04-layout** — a live lab window is opened, queried with
//!    `zugctl layout --json`, and the dump is linted with `cargo xtask ui-lint`
//!    (LAB-04, 9 rules); open and closed dumps must both be clean.
//! 6. **lab-03-shot** — `zugctl shot` writes a valid PNG of the window's own
//!    surface (750x474 at `--scale 1`, 1500x948 at `--scale 2`) while the
//!    window is unfocused, without moving the foreground window.
//!
//! The scenario runner (LAB-05, `lab/scenarios/*.toml` via
//! [`zug_lab::scenario`]) starts instances through the same [`LabRun`] helper
//! as the selftest. `cargo xtask lab [--filter <pat>]` runs the scenarios;
//! pending scenarios (e.g. `data-01.toml`, whose config-RPC keys have no
//! plumbing yet) are reported, not launched.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use zug_lab::scenario::{
    build_contact_sheet, load_dir as load_scenarios, matches_filter, sanitize_lab_name,
    ContactSheetOptions, ParsedScenario, ScenarioStatus, ScenarioStep,
};
use zug_lab::{LabState, LabStatus};

/// How long a fresh lab instance may take to publish `ready`.
const READY_TIMEOUT: Duration = Duration::from_secs(60);
/// How long an instance may take to exit after `quit` appears.
const EXIT_TIMEOUT: Duration = Duration::from_secs(20);
/// Poll interval while waiting for files/processes.
const POLL: Duration = Duration::from_millis(25);
/// Logical window size from `docs/spec/design-tokens.toml`.
const LOGICAL_WINDOW: (f32, f32) = (750.0, 474.0);

/// Entry point for `cargo xtask lab ...`.
pub fn main(args: &[String]) -> ExitCode {
    match args.first().map(String::as_str) {
        Some("--selftest") => match selftest() {
            Ok(report) => {
                println!("\nlab selftest passed");
                print!("{}", report.summary());
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("\nlab selftest FAILED: {err}");
                ExitCode::from(1)
            }
        },
        Some("--help") | Some("-h") => {
            println!("usage: cargo xtask lab [--filter <pat>] | --selftest");
            println!("  (no args)      run every lab/scenarios/*.toml");
            println!("  --filter <pat> run scenarios whose id or file stem contains <pat>");
            println!("  --selftest     LAB-01..LAB-08 selftest (incl. lab-05-runner)");
            ExitCode::SUCCESS
        }
        Some("--filter") => {
            let filter = args.get(1).cloned().unwrap_or_default();
            if filter.is_empty() {
                eprintln!("--filter needs a pattern, e.g. cargo xtask lab --filter lab-05-smoke");
                return ExitCode::from(2);
            }
            match run_scenarios(Some(filter)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("lab scenarios FAILED: {err}");
                    ExitCode::from(1)
                }
            }
        }
        Some(first) if first.starts_with("--filter=") => {
            let filter = first.strip_prefix("--filter=").unwrap_or("").to_owned();
            match run_scenarios(Some(filter)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("lab scenarios FAILED: {err}");
                    ExitCode::from(1)
                }
            }
        }
        None => match run_scenarios(None) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("lab scenarios FAILED: {err}");
                ExitCode::from(1)
            }
        },
        Some(other) => {
            eprintln!("unknown lab argument {other:?}");
            eprintln!("usage: cargo xtask lab [--filter <pat>] | --selftest");
            ExitCode::from(2)
        }
    }
}

/// One finished scenario.
struct ScenarioResult {
    name: &'static str,
    checks: Vec<String>,
    run_dir: PathBuf,
}

/// Outcome of one file in `lab/scenarios/*.toml`.
struct ScenarioRunResult {
    id: String,
    status: ScenarioStatus,
    steps: Vec<String>,
    asserts: Vec<String>,
    shots: Vec<(String, PathBuf)>,
    run_dir: PathBuf,
    error: Option<String>,
}

impl ScenarioRunResult {
    fn passed(&self) -> bool {
        self.status == ScenarioStatus::Runnable
            && self.error.is_none()
            && self.asserts.iter().all(|entry| entry.starts_with("ok"))
    }
}

/// Everything one selftest invocation produced.
struct SelftestReport {
    root: PathBuf,
    scenarios: Vec<ScenarioResult>,
}

impl SelftestReport {
    fn summary(&self) -> String {
        let mut out = format!("artifacts: {}\n", self.root.display());
        for scenario in &self.scenarios {
            out.push_str(&format!(
                "  {}: {} checks ({})\n",
                scenario.name,
                scenario.checks.len(),
                scenario.run_dir.display()
            ));
        }
        out
    }
}

fn run_scenarios(filter: Option<String>) -> Result<(), String> {
    let exe = zug_exe()?;
    let ctl = zugctl_exe()?;
    let root = workspace_root()
        .join("target")
        .join("lab")
        .join(format!("run-{}", std::process::id()));
    std::fs::create_dir_all(&root)
        .map_err(|err| format!("cannot create {}: {err}", root.display()))?;
    println!("lab scenarios: {}", root.display());
    let filter_ref = filter.as_deref();
    let results = run_scenario_dir(&root, &exe, &ctl, filter_ref)?;
    write_scenario_report(&root, filter_ref, &results)?;
    println!(
        "\nlab scenarios done: {} scenario(s), report.md + contact-sheet.png in {}",
        results.len(),
        root.display()
    );
    let failed = results
        .iter()
        .filter(|result| !result.passed() && !result.is_pending_like())
        .count();
    if failed > 0 {
        return Err(format!(
            "{failed} scenario(s) failed; see {}",
            root.join("report.md").display()
        ));
    }
    Ok(())
}

impl ScenarioRunResult {
    fn is_pending_like(&self) -> bool {
        matches!(
            self.status,
            ScenarioStatus::Pending(_) | ScenarioStatus::Invalid(_)
        )
    }
}

fn run_scenario_dir(
    root: &Path,
    exe: &Path,
    ctl: &Path,
    filter: Option<&str>,
) -> Result<Vec<ScenarioRunResult>, String> {
    let dir = workspace_root().join("lab").join("scenarios");
    let parsed = load_scenarios(&dir);
    let mut results = Vec::new();
    for scenario in parsed.iter().filter(|entry| matches_filter(entry, filter)) {
        let scenario_dir = root.join(scenario.display_id());
        std::fs::create_dir_all(&scenario_dir)
            .map_err(|err| format!("cannot create {}: {err}", scenario_dir.display()))?;
        println!(
            "\n== scenario {} ({:?}) ==",
            scenario.display_id(),
            scenario.status
        );
        results.push(execute_scenario(scenario, &scenario_dir, root, exe, ctl)?);
    }
    if results.is_empty() {
        println!(
            "no scenarios matched filter {filter:?} in {}",
            dir.display()
        );
    }
    // One run-level contact sheet, labeled per scenario + step shot.
    let mut all_shots = Vec::new();
    for result in &results {
        for (label, path) in &result.shots {
            all_shots.push((format!("{}/{label}", result.id), path.clone()));
        }
        // Per-scenario sheet too when the scenario has at least two shots.
        if result.shots.len() >= 2 {
            let per = scenario_dir_for(root, result).join("contact-sheet.png");
            let _ = build_contact_sheet(&result.shots, &per, &ContactSheetOptions::default());
        }
    }
    if !all_shots.is_empty() {
        let sheet = root.join("contact-sheet.png");
        let built = build_contact_sheet(&all_shots, &sheet, &ContactSheetOptions::default())?;
        println!(
            "contact sheet: {} ({}x{}, {} tiles)",
            built.path.display(),
            built.width,
            built.height,
            built.labels.len()
        );
    }
    Ok(results)
}

fn scenario_dir_for(root: &Path, result: &ScenarioRunResult) -> PathBuf {
    if result.run_dir.starts_with(root) {
        result.run_dir.clone()
    } else {
        root.join(&result.id)
    }
}

fn execute_scenario(
    parsed: &ParsedScenario,
    scenario_dir: &Path,
    _root: &Path,
    exe: &Path,
    ctl: &Path,
) -> Result<ScenarioRunResult, String> {
    let id = parsed.display_id().to_owned();
    match &parsed.status {
        ScenarioStatus::Pending(reason) => {
            println!("  pending: {reason}");
            return Ok(ScenarioRunResult {
                id,
                status: ScenarioStatus::Pending(reason.clone()),
                steps: vec![format!("pending: {reason}")],
                asserts: Vec::new(),
                shots: Vec::new(),
                run_dir: scenario_dir.to_path_buf(),
                error: None,
            });
        }
        ScenarioStatus::Invalid(reason) => {
            println!("  invalid: {reason}");
            return Ok(ScenarioRunResult {
                id,
                status: ScenarioStatus::Invalid(reason.clone()),
                steps: vec![format!("invalid: {reason}")],
                asserts: Vec::new(),
                shots: Vec::new(),
                run_dir: scenario_dir.to_path_buf(),
                error: Some(reason.clone()),
            });
        }
        ScenarioStatus::Runnable => {}
    }
    let scenario = parsed
        .scenario
        .as_ref()
        .ok_or_else(|| "runnable scenario has no body".to_owned())?;
    println!("  title: {}", scenario.title);
    println!("  fixtures: {:?}", scenario.fixtures);
    let mut result = ScenarioRunResult {
        id: scenario.id.clone(),
        status: ScenarioStatus::Runnable,
        steps: Vec::new(),
        asserts: Vec::new(),
        shots: Vec::new(),
        run_dir: scenario_dir.to_path_buf(),
        error: None,
    };
    let lab_name = sanitize_lab_name(&scenario.id);
    let exec_dir = scenario_dir.join("instance");
    std::fs::create_dir_all(&exec_dir)
        .map_err(|err| format!("cannot create {}: {err}", exec_dir.display()))?;
    let mut run = match LabRun::start(exe, &exec_dir, &lab_name) {
        Ok(run) => run,
        Err(err) => {
            result.error = Some(err.clone());
            result.steps.push(format!("FAIL start instance: {err}"));
            return Ok(result);
        }
    };
    if let Err(err) = run.wait_ready() {
        result.error = Some(err.clone());
        result.steps.push(format!("FAIL instance ready: {err}"));
        let _ = run.quit_and_wait();
        return Ok(result);
    }
    let localappdata = run.localappdata.clone();
    let mut lint_notes: Vec<String> = Vec::new();
    for (index, step) in scenario.steps.iter().enumerate() {
        match execute_step(
            step,
            &lab_name,
            ctl,
            &localappdata,
            scenario_dir,
            &mut result,
        ) {
            Ok(notes) => {
                for note in notes {
                    lint_notes.push(format!("step[{index}] {note}"));
                }
            }
            Err(err) => {
                let entry = format!("FAIL step[{index}]: {err}");
                println!("  {entry}");
                result.steps.push(entry);
                if result.error.is_none() {
                    result.error = Some(err);
                }
                break;
            }
        }
    }
    // Final snapshot + perf + lint for asserts.
    let state_json = scenario_ctl(
        ctl,
        &lab_name,
        &localappdata,
        &["state", "--json"],
        scenario_dir,
    );
    let perf_json = scenario_ctl(
        ctl,
        &lab_name,
        &localappdata,
        &["perf", "--json"],
        scenario_dir,
    );
    let final_lint = scenario_ctl(
        ctl,
        &lab_name,
        &localappdata,
        &["layout", "--json"],
        scenario_dir,
    );
    let needs_lint = scenario
        .asserts
        .iter()
        .any(|a| a.lint.as_deref() == Some("clean"));
    let lint_result = if needs_lint {
        match &final_lint {
            Ok(dump) => {
                let dump_path = scenario_dir.join("final-layout.json");
                std::fs::write(&dump_path, dump)
                    .map_err(|err| format!("cannot write layout: {err}"))?;
                Some(run_ui_lint(&dump_path))
            }
            Err(err) => Some(Err(format!("layout failed: {err}"))),
        }
    } else {
        None
    };
    if let Some(err) = &result.error {
        result.asserts.push(format!("FAIL skipped asserts: {err}"));
    } else {
        eval_asserts(
            scenario,
            &state_json,
            &perf_json,
            lint_result.as_ref(),
            &mut result,
        );
        for note in &lint_notes {
            result.steps.push(note.clone());
        }
    }
    match run.quit_and_wait() {
        Ok(Some(0)) => result.steps.push("ok instance quit cleanly".to_owned()),
        Ok(code) => {
            result.error = Some(format!("instance exit {code:?}"));
            result.steps.push(format!("FAIL instance exit {code:?}"));
        }
        Err(err) => {
            result.error = Some(err.clone());
            result.steps.push(format!("FAIL quit: {err}"));
        }
    }
    Ok(result)
}

fn scenario_ctl(
    ctl: &Path,
    lab_name: &str,
    localappdata: &Path,
    args: &[&str],
    scenario_dir: &Path,
) -> Result<String, String> {
    let output = Command::new(ctl)
        .arg("--lab")
        .arg(lab_name)
        .args(args)
        .env("LOCALAPPDATA", localappdata)
        .env_remove("ZUG_DRY_RUN")
        .current_dir(scenario_dir)
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("cannot run zugctl {}: {err}", args.join(" ")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if output.status.success() {
        Ok(stdout)
    } else {
        Err(format!(
            "zugctl {} exited {:?}: {stdout} {stderr}",
            args.join(" "),
            output.status.code()
        ))
    }
}

fn execute_step(
    step: &ScenarioStep,
    lab_name: &str,
    ctl: &Path,
    localappdata: &Path,
    scenario_dir: &Path,
    result: &mut ScenarioRunResult,
) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    if let Some(flag) = step.open {
        if flag {
            let out = scenario_ctl(ctl, lab_name, localappdata, &["open"], scenario_dir)?;
            result.steps.push(format!(
                "ok open (visible={})",
                envelope_state(&out)
                    .get("visible")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            ));
        }
    }
    if let Some(flag) = step.close {
        if flag {
            let out = scenario_ctl(ctl, lab_name, localappdata, &["close"], scenario_dir)?;
            result.steps.push(format!(
                "ok close (visible={})",
                envelope_state(&out)
                    .get("visible")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            ));
        }
    }
    if let Some(text) = &step.text {
        let out = scenario_ctl(ctl, lab_name, localappdata, &["type", text], scenario_dir)?;
        result.steps.push(format!(
            "ok type {text:?} query={}",
            envelope_state(&out)
                .get("query")
                .and_then(|v| v.as_str())
                .unwrap_or("")
        ));
    }
    if let Some(chord) = &step.key {
        let out = scenario_ctl(ctl, lab_name, localappdata, &["key", chord], scenario_dir)?;
        result.steps.push(format!(
            "ok key {chord} selection={}",
            envelope_state(&out)
                .get("selection")
                .and_then(|v| v.as_u64())
                .unwrap_or(0)
        ));
    }
    if let Some(index) = step.select {
        let out = scenario_ctl(
            ctl,
            lab_name,
            localappdata,
            &["select", &index.to_string()],
            scenario_dir,
        )?;
        result.steps.push(format!(
            "ok select {index} -> {}",
            envelope_state(&out)
                .get("selection")
                .and_then(|v| v.as_u64())
                .unwrap_or(0)
        ));
    }
    if let Some(action) = &step.action {
        let _out = scenario_ctl(
            ctl,
            lab_name,
            localappdata,
            &["action", action],
            scenario_dir,
        )?;
        result.steps.push(format!("ok action {action}"));
    }
    if let Some(wait) = &step.wait {
        let idle = match wait {
            zug_lab::scenario::WaitValue::Bool(flag) => *flag,
            zug_lab::scenario::WaitValue::Table(table) => table.idle.unwrap_or(true),
        };
        if idle {
            let _out = scenario_ctl(
                ctl,
                lab_name,
                localappdata,
                &["wait", "--idle"],
                scenario_dir,
            )?;
            result.steps.push("ok wait --idle".to_owned());
        }
    }
    if let Some(ms) = step.sleep_ms {
        std::thread::sleep(Duration::from_millis(ms));
        result.steps.push(format!("ok sleep_ms {ms}"));
    }
    if let Some(shot) = &step.shot {
        let scale = step.scale.unwrap_or(1);
        let shot_path = scenario_dir.join(format!("{shot}.png"));
        let shot_arg = shot_path.display().to_string();
        let _out = scenario_ctl(
            ctl,
            lab_name,
            localappdata,
            &["shot", &shot_arg, "--scale", &scale.to_string()],
            scenario_dir,
        )?;
        result.shots.push((shot.clone(), shot_path.clone()));
        result.steps.push(format!(
            "ok shot {shot}.png scale {scale} ({})",
            shot_path.display()
        ));
        let layout_out = scenario_ctl(
            ctl,
            lab_name,
            localappdata,
            &["layout", "--json"],
            scenario_dir,
        )?;
        let dump_path = scenario_dir.join(format!("{shot}.layout.json"));
        std::fs::write(&dump_path, &layout_out)
            .map_err(|err| format!("cannot write layout: {err}"))?;
        match run_ui_lint(&dump_path) {
            Ok(summary) => notes.push(format!("ok lint {shot}: {summary}")),
            Err(err) => notes.push(format!("FAIL lint {shot}: {err}")),
        }
    }
    Ok(notes)
}

fn eval_asserts(
    scenario: &zug_lab::scenario::Scenario,
    state_json: &Result<String, String>,
    perf_json: &Result<String, String>,
    lint: Option<&Result<String, String>>,
    result: &mut ScenarioRunResult,
) {
    let state = match state_json {
        Ok(text) => parse_json(text).unwrap_or(serde_json::Value::Null),
        Err(err) => {
            result
                .asserts
                .push(format!("FAIL state unavailable: {err}"));
            return;
        }
    };
    let perf = match perf_json {
        Ok(text) => parse_json(text).unwrap_or(serde_json::Value::Null),
        Err(_) => serde_json::Value::Null,
    };
    let rows = state
        .get("rows")
        .and_then(|rows| rows.as_array())
        .cloned()
        .unwrap_or_default();
    let titles: Vec<String> = rows
        .iter()
        .filter_map(|row| {
            row.get("title")
                .and_then(|title| title.as_str())
                .map(str::to_owned)
        })
        .collect();
    for (index, assert) in scenario.asserts.iter().enumerate() {
        let mut ok = true;
        let mut parts: Vec<String> = Vec::new();
        if let Some(want) = &assert.top {
            let got = titles.first().cloned().unwrap_or_default();
            let pass = &got == want;
            ok &= pass;
            parts.push(format!("top={want:?} got={got:?}"));
        }
        if let Some(want) = assert.row_count.or(assert.rows) {
            ok &= titles.len() == want;
            parts.push(format!("row_count={want} got={}", titles.len()));
        }
        for needle in [
            assert.contains.as_deref(),
            assert.visible_text.as_deref(),
            assert.rows_contain.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            let pass = titles.iter().any(|title| title.contains(needle));
            ok &= pass;
            parts.push(format!(
                "contains={needle:?} {}",
                if pass { "found" } else { "missing" }
            ));
        }
        if let Some(want) = &assert.query {
            let got = state.get("query").and_then(|v| v.as_str()).unwrap_or("");
            ok &= got == want;
            parts.push(format!("query={want:?} got={got:?}"));
        }
        if let Some(want) = assert.selection {
            let got = state
                .get("selection")
                .and_then(|v| v.as_u64())
                .unwrap_or(usize::MAX as u64);
            ok &= got as usize == want;
            parts.push(format!("selection={want} got={got}"));
        }
        if let Some(want) = &assert.view {
            let got = state.get("view").and_then(|v| v.as_str()).unwrap_or("");
            ok &= got == want;
            parts.push(format!("view={want:?} got={got:?}"));
        }
        if let Some(want) = assert.visible {
            let got = state.get("visible").and_then(|v| v.as_bool());
            ok &= got == Some(want);
            parts.push(format!("visible={want} got={got:?}"));
        }
        if let Some(want) = assert.actions_open {
            let got = state.get("actions_open").and_then(|v| v.as_bool());
            ok &= got == Some(want);
            parts.push(format!("actions_open={want} got={got:?}"));
        }
        if let Some(spec) = &assert.not_in_top {
            let top: Vec<&String> = titles.iter().take(spec.n).collect();
            let bad: Vec<&String> = spec
                .titles
                .iter()
                .filter(|title| top.contains(title))
                .collect();
            // Guard against vacuous passes: `not_in_top` requires a positive
            // window and at least one returned row.
            ok &= spec.n > 0 && !titles.is_empty() && bad.is_empty();
            parts.push(format!(
                "not_in_top n={} rows={} excluded={:?}",
                spec.n,
                titles.len(),
                spec.titles
            ));
        }
        if let Some(event) = &assert.event {
            let events = state
                .get("events")
                .and_then(|events| events.as_array())
                .cloned()
                .unwrap_or_default();
            let found = events.iter().any(|entry| {
                entry.get("kind").and_then(|v| v.as_str()) == event.kind.as_deref()
                    && entry.get("detail").and_then(|v| v.as_str()) == event.detail.as_deref()
            });
            ok &= found;
            parts.push(format!("event={:?}", event));
        }
        if let Some(want) = assert.lint.as_deref() {
            if want == "clean" {
                match lint {
                    Some(Ok(summary)) if summary.trim_start().starts_with("ui-lint: clean") => {
                        parts.push(format!("lint=clean ({summary})"))
                    }
                    Some(Err(err)) => {
                        ok = false;
                        parts.push(format!("lint=clean FAILED ({err})"));
                    }
                    Some(Ok(summary)) => {
                        ok = false;
                        parts.push(format!("lint=clean FAILED ({summary})"));
                    }
                    None => {
                        ok = false;
                        parts.push("lint=clean FAILED (not fetched)".to_owned());
                    }
                }
            } else {
                parts.push(format!("lint={want:?} (unknown value)"));
                ok = false;
            }
        }
        if let Some(spec) = &assert.perf {
            if let Some(budget) = spec.keystroke_to_results_ms {
                let got = perf
                    .get("keystroke_to_results_ms")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(f64::NAN);
                ok &= got.is_finite() && got <= budget;
                parts.push(format!("keystroke_to_results_ms={budget} got={got:.3}"));
            }
            if let Some(budget) = spec.hotkey_to_present_ms.or(spec.hotkey_to_visible_ms_p95) {
                let got = perf
                    .get("hotkey_to_present_ms")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(f64::NAN);
                ok &= got.is_finite() && got <= budget;
                parts.push(format!("hotkey_to_present_ms={budget} got={got:.3}"));
            }
            if let Some(budget) = spec.cold_start_ms {
                let got = perf
                    .get("cold_start_ms")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(f64::NAN);
                ok &= got.is_finite() && got <= budget;
                parts.push(format!("cold_start_ms={budget} got={got:.3}"));
            }
        }
        let label = parts.join("; ");
        let entry = if ok {
            format!("ok assert[{index}] {label}")
        } else {
            format!("FAIL assert[{index}] {label}")
        };
        println!("  {entry}");
        result.asserts.push(entry);
        if !ok && result.error.is_none() {
            result.error = Some(format!("assert {index} failed"));
        }
    }
}

fn write_scenario_report(
    root: &Path,
    filter: Option<&str>,
    results: &[ScenarioRunResult],
) -> Result<(), String> {
    let mut file = std::fs::File::create(root.join("report.md"))
        .map_err(|err| format!("cannot write report: {err}"))?;
    writeln!(file, "# Lab scenarios\n").map_err(|err| err.to_string())?;
    writeln!(file, "- filter: `{}`", filter.unwrap_or("(none)")).map_err(|err| err.to_string())?;
    writeln!(
        file,
        "- scenarios: `{}`",
        workspace_root().join("lab").join("scenarios").display()
    )
    .map_err(|err| err.to_string())?;
    writeln!(file, "- contact sheet: `contact-sheet.png` (labeled tiles; also per-scenario `contact-sheet.png`)\n").map_err(|err| err.to_string())?;
    for result in results {
        let status = match &result.status {
            ScenarioStatus::Runnable => {
                if result.passed() {
                    "passed"
                } else {
                    "failed"
                }
            }
            ScenarioStatus::Pending(_) => "pending",
            ScenarioStatus::Invalid(_) => "invalid",
        };
        writeln!(file, "## {} ({})\n", result.id, status).map_err(|err| err.to_string())?;
        writeln!(file, "dir: `{}`\n", result.run_dir.display()).map_err(|err| err.to_string())?;
        if let Some(reason) = match &result.status {
            ScenarioStatus::Pending(reason) | ScenarioStatus::Invalid(reason) => Some(reason),
            ScenarioStatus::Runnable => None,
        } {
            writeln!(file, "reason: {reason}\n").map_err(|err| err.to_string())?;
        }
        if !result.steps.is_empty() {
            writeln!(file, "### steps").map_err(|err| err.to_string())?;
            for step in &result.steps {
                writeln!(file, "- {step}").map_err(|err| err.to_string())?;
            }
            writeln!(file).map_err(|err| err.to_string())?;
        }
        if !result.asserts.is_empty() {
            writeln!(file, "### asserts").map_err(|err| err.to_string())?;
            for entry in &result.asserts {
                writeln!(file, "- {entry}").map_err(|err| err.to_string())?;
            }
            writeln!(file).map_err(|err| err.to_string())?;
        }
        if !result.shots.is_empty() {
            writeln!(file, "### screenshots").map_err(|err| err.to_string())?;
            for (label, path) in &result.shots {
                writeln!(file, "- `{label}`: `{}`", path.display())
                    .map_err(|err| err.to_string())?;
            }
            writeln!(file).map_err(|err| err.to_string())?;
        }
    }
    Ok(())
}

fn selftest() -> Result<SelftestReport, String> {
    let root = workspace_root()
        .join("target")
        .join("lab-selftest")
        .join(format!("run-{}", std::process::id()));
    if root.exists() {
        std::fs::remove_dir_all(&root)
            .map_err(|err| format!("cannot clear {}: {err}", root.display()))?;
    }
    std::fs::create_dir_all(&root)
        .map_err(|err| format!("cannot create {}: {err}", root.display()))?;

    let exe = zug_exe()?;
    let ctl = zugctl_exe()?;
    println!("lab selftest: {}", exe.display());
    println!("zugctl:       {}", ctl.display());
    println!("artifacts:     {}", root.display());

    let scenarios = vec![
        single_instance(&root, &exe)?,
        concurrent_instances(&root, &exe)?,
        lab_02_zugctl(&root, &exe, &ctl)?,
        lab_08_perf(&root, &exe, &ctl)?,
        lab_04_layout(&root, &exe, &ctl)?,
        lab_03_shot(&root, &exe, &ctl)?,
        lab_05_runner(&root, &exe, &ctl)?,
    ];
    let report = SelftestReport { root, scenarios };
    write_report(&report)?;
    Ok(report)
}

/// Scenario 1: one instance, full contract, clean exit.
fn single_instance(root: &Path, exe: &Path) -> Result<ScenarioResult, String> {
    println!("\n== scenario single-instance ==");
    let run_dir = root.join("single");
    std::fs::create_dir_all(&run_dir).map_err(|err| format!("{err}"))?;
    let mut checks = Checks::default();

    let mut run = LabRun::start(exe, &run_dir, "selftest-single")?;
    let status = run.wait_ready()?;

    checks.expect("data dir is isolated under this run's LOCALAPPDATA", {
        Path::new(&status.data_dir) == run.localappdata.join("ZugLab").join("selftest-single")
    });
    checks.expect(
        "config dir exists",
        run.private_dir().join("config").is_dir(),
    );
    checks.expect(
        "lab.log exists",
        run.private_dir().join("lab.log").is_file(),
    );
    checks.expect("status.json exists", run.status_path().is_file());
    checks.expect("dry-run is forced on", status.dry_run);
    checks.expect("no global hotkey capability", !status.hotkeys);
    checks.expect("no keyboard hook capability", !status.hooks);
    checks.expect("fixed 100% layout scale", status.scale == 1.0);
    checks.expect("fake clock installed", status.clock.fake);
    checks.expect("fake clock steps at 16 ms", status.clock.step_ms == 16);
    checks.expect(
        "pipe name is per instance",
        status.pipe_name == r"\\.\pipe\zug-lab-selftest-single",
    );

    let window = status
        .window
        .clone()
        .ok_or_else(|| "status.json has no window report".to_string())?;
    checks.expect(
        "window is 750x474 logical",
        window.logical_size() == LOGICAL_WINDOW,
    );
    checks.expect("window is visible", window.visible);
    checks.expect("window report has WS_EX_NOACTIVATE", window.no_activate);
    checks.expect(
        "foreground window was preserved",
        status.foreground_preserved == Some(true),
    );

    // Independent Win32 look at the real HWND, not the app's own claim.
    let hwnd = parse_hwnd(&window.hwnd)?;
    let live = live_window(run.pid(), hwnd);
    checks.expect("HWND belongs to this process", live.pid_owned);
    checks.expect("HWND carries WS_EX_NOACTIVATE", live.no_activate);
    checks.expect("HWND is not the foreground window", !live.is_foreground);
    checks.expect("HWND is visible", live.visible);
    checks.expect("client area is the token geometry at 100%", {
        // The window is 750x474 *logical*; the monitor scale turns that into
        // physical client pixels. Note: `xtask.exe` has no PerMonitorV2
        // manifest, so Windows may DPI-virtualize `GetClientRect` back to
        // logical pixels (750x474) on high-DPI monitors — accept either exact
        // physical (`750*scale x 474*scale`) or exact virtualized (`750x474`).
        live.client_rect
            .map(|(width, height)| {
                let (want_phys_w, want_phys_h) = (
                    (LOGICAL_WINDOW.0 * window.scale).round() as i32,
                    (LOGICAL_WINDOW.1 * window.scale).round() as i32,
                );
                let (want_log_w, want_log_h) = (
                    LOGICAL_WINDOW.0.round() as i32,
                    LOGICAL_WINDOW.1.round() as i32,
                );
                let matches_phys =
                    (width - want_phys_w).abs() <= 1 && (height - want_phys_h).abs() <= 1;
                let matches_virtual = window.scale > 1.0
                    && (width - want_log_w).abs() <= 1
                    && (height - want_log_h).abs() <= 1;
                matches_phys || matches_virtual
            })
            .unwrap_or(false)
    });

    let log = std::fs::read_to_string(run.private_dir().join("lab.log"))
        .map_err(|err| format!("cannot read lab.log: {err}"))?;
    checks.expect(
        "log proves WS_EX_NOACTIVATE was applied",
        log.contains("applied api=SetWindowLongPtrW") && log.contains("WS_EX_NOACTIVATE"),
    );
    checks.expect(
        "log records no hotkey registration",
        !log.contains("RegisterHotKey"),
    );
    checks.expect(
        "log records no keyboard hook",
        !log.contains("SetWindowsHookEx"),
    );
    checks.expect(
        "log proves fake clock and dry-run",
        log.contains("clock fake=true") && log.contains("dry_run=true"),
    );
    checks.expect(
        "log proves the token font is pinned",
        log.contains("font family=Archivo") && log.contains("bundled=true"),
    );
    checks.expect(
        "GPUI presented a frame in the lab window",
        log.contains("info first_frame"),
    );

    let code = run.quit_and_wait()?;
    checks.expect("instance exits cleanly on quit", code == Some(0));
    checks.expect(
        "final state is stopped",
        run.read_status().map(|s| s.state) == Ok(LabState::Stopped),
    );
    let log = std::fs::read_to_string(run.private_dir().join("lab.log"))
        .map_err(|err| format!("cannot read lab.log: {err}"))?;
    checks.expect("log has a shutdown footer", log.contains("info stopped"));
    checks.expect("no process left behind", !run.is_running());

    checks.finish("single-instance")?;
    Ok(ScenarioResult {
        name: "single-instance",
        checks: checks.entries,
        run_dir,
    })
}

/// Scenario 2: two instances at once, both isolated, both clean.
fn concurrent_instances(root: &Path, exe: &Path) -> Result<ScenarioResult, String> {
    println!("\n== scenario concurrent-instances ==");
    let run_dir = root.join("concurrent");
    std::fs::create_dir_all(&run_dir).map_err(|err| format!("{err}"))?;
    let mut checks = Checks::default();

    let mut first = LabRun::start(exe, &run_dir, "selftest-a")?;
    let mut second = LabRun::start(exe, &run_dir, "selftest-b")?;
    let first_status = first.wait_ready()?;
    let second_status = second.wait_ready()?;

    checks.expect(
        "both instances run at the same time",
        first.is_running() && second.is_running(),
    );
    checks.expect(
        "instances have different PIDs",
        first_status.pid != second_status.pid,
    );
    checks.expect(
        "instances own different data dirs",
        first_status.data_dir != second_status.data_dir,
    );
    checks.expect(
        "instances own different pipes",
        first_status.pipe_name != second_status.pipe_name,
    );
    checks.expect(
        "both instances are dry-run",
        first_status.dry_run && second_status.dry_run,
    );

    for (label, run, status) in [("a", &first, &first_status), ("b", &second, &second_status)] {
        let window = status
            .window
            .clone()
            .ok_or_else(|| format!("instance {label} has no window report"))?;
        let hwnd = parse_hwnd(&window.hwnd)?;
        let live = live_window(run.pid(), hwnd);
        checks.expect(
            format!("instance {label} window has WS_EX_NOACTIVATE"),
            live.no_activate,
        );
        checks.expect(
            format!("instance {label} window is not foreground"),
            !live.is_foreground,
        );
        checks.expect(
            format!("instance {label} keeps the 750x474 logical layout"),
            window.logical_size() == LOGICAL_WINDOW,
        );
    }

    let first_code = first.quit_and_wait()?;
    let second_code = second.quit_and_wait()?;
    checks.expect("instance a exits cleanly", first_code == Some(0));
    checks.expect("instance b exits cleanly", second_code == Some(0));
    checks.expect("no process left behind (a)", !first.is_running());
    checks.expect("no process left behind (b)", !second.is_running());

    checks.finish("concurrent-instances")?;
    Ok(ScenarioResult {
        name: "concurrent-instances",
        checks: checks.entries,
        run_dir,
    })
}

/// Scenario 3 (LAB-02): drive a live lab instance through `zugctl`.
///
/// Sequence: state (closed) → open → key down → select 0 → type "hdr" →
/// key ctrl+k → action toggle-hdr → state (combined asserts) → wait --idle →
/// logs --since 30s → close → open → key esc → quit.
///
/// Every step is a real `zugctl` process talking to the instance's named
/// pipe; the state snapshot JSON is parsed and asserted, so the check fails
/// when the pipe, the protocol or the state model drifts.
fn lab_02_zugctl(root: &Path, exe: &Path, ctl: &Path) -> Result<ScenarioResult, String> {
    println!("\n== scenario lab-02-zugctl ==");
    let run_dir = root.join("zugctl");
    std::fs::create_dir_all(&run_dir).map_err(|err| format!("{err}"))?;
    let mut checks = Checks::default();

    let mut run = LabRun::start(exe, &run_dir, "selftest-zugctl")?;
    let _status = run.wait_ready()?;
    let localappdata = run.localappdata.clone();
    let lab_name = "selftest-zugctl";

    // Helper: run `zugctl --lab <name> <args>` and return (exit, stdout, stderr).
    let ctl_out = |args: &[&str]| -> Result<(Option<i32>, String, String), String> {
        let output = Command::new(ctl)
            .arg("--lab")
            .arg(lab_name)
            .args(args)
            .env("LOCALAPPDATA", &localappdata)
            .env_remove("ZUG_DRY_RUN")
            .output()
            .map_err(|err| format!("cannot run zugctl {}: {err}", args.join(" ")))?;
        Ok((
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ))
    };

    // 1. state before open: closed, empty query, full fixture list.
    let (code, out, _err) = ctl_out(&["state", "--json"])?;
    let initial = parse_json(&out).unwrap_or(serde_json::Value::Null);
    checks.expect("state --json succeeds before open", code == Some(0));
    checks.expect(
        "initial state is closed",
        json_bool(&initial, "visible") == Some(false),
    );
    checks.expect(
        "initial query is empty",
        json_str(&initial, "query").as_deref() == Some(""),
    );
    checks.expect("initial rows are ranked", rows_len(&initial) >= 6);
    checks.expect("initial sections exist", sections_len(&initial) >= 1);

    // 2. open shows the launcher.
    let (code, out, _err) = ctl_out(&["open"])?;
    let opened = envelope_state(&out);
    checks.expect("open succeeds", code == Some(0));
    checks.expect(
        "open shows the launcher",
        json_bool(&opened, "visible") == Some(true),
    );
    checks.expect(
        "open starts a fresh query",
        json_str(&opened, "query").as_deref() == Some(""),
    );

    // 3. key down moves the selection.
    let (code, out, _err) = ctl_out(&["key", "down"])?;
    let after_down = envelope_state(&out);
    checks.expect("key down succeeds", code == Some(0));
    checks.expect(
        "key down selects the next row",
        json_usize(&after_down, "selection") == Some(1),
    );

    // 4. select 0 moves it back.
    let (code, out, _err) = ctl_out(&["select", "0"])?;
    let after_select = envelope_state(&out);
    checks.expect("select 0 succeeds", code == Some(0));
    checks.expect(
        "select moves the selection to row 0",
        json_usize(&after_select, "selection") == Some(0),
    );

    // 5. type "hdr" ranks Toggle HDR first with a score.
    let (code, out, _err) = ctl_out(&["type", "hdr"])?;
    let after_type = envelope_state(&out);
    checks.expect("type hdr succeeds", code == Some(0));
    checks.expect(
        "query is hdr",
        json_str(&after_type, "query").as_deref() == Some("hdr"),
    );
    checks.expect(
        "Toggle HDR is ranked first for hdr",
        top_row_title(&after_type).as_deref() == Some("Toggle HDR"),
    );
    checks.expect(
        "top row carries a score",
        top_row_score(&after_type).is_some_and(|s| s > 0.0),
    );
    checks.expect(
        "type resets the selection",
        json_usize(&after_type, "selection") == Some(0),
    );

    // 6. ctrl+k opens the actions view.
    let (code, out, _err) = ctl_out(&["key", "ctrl+k"])?;
    let after_ctrl_k = envelope_state(&out);
    checks.expect("key ctrl+k succeeds", code == Some(0));
    checks.expect(
        "ctrl+k opens the actions view",
        json_str(&after_ctrl_k, "view").as_deref() == Some("actions"),
    );
    checks.expect(
        "ctrl+k sets actions_open",
        json_bool(&after_ctrl_k, "actions_open") == Some(true),
    );

    // 7. action toggle-hdr records an action event + toast.
    let (code, out, _err) = ctl_out(&["action", "toggle-hdr"])?;
    let after_action = envelope_state(&out);
    checks.expect("action toggle-hdr succeeds", code == Some(0));
    checks.expect(
        "action records an event",
        has_event(&after_action, "action", "toggle-hdr"),
    );
    checks.expect("action leaves a toast", toast_count(&after_action) >= 1);

    // 8. combined state snapshot.
    let (code, out, _err) = ctl_out(&["state", "--json"])?;
    let combined = parse_json(&out).unwrap_or(serde_json::Value::Null);
    checks.expect("state --json after actions succeeds", code == Some(0));
    checks.expect(
        "combined query is hdr",
        json_str(&combined, "query").as_deref() == Some("hdr"),
    );
    checks.expect(
        "combined view is actions",
        json_str(&combined, "view").as_deref() == Some("actions"),
    );
    checks.expect(
        "combined rows contain Toggle HDR",
        rows_contain(&combined, "Toggle HDR"),
    );
    checks.expect(
        "combined events include ctrl+k",
        has_event(&combined, "key", "ctrl+k"),
    );
    checks.expect(
        "combined events include the action",
        has_event(&combined, "action", "toggle-hdr"),
    );
    checks.expect("combined toasts exist", toast_count(&combined) >= 1);
    checks.expect(
        "combined is idle",
        json_bool(&combined, "idle") == Some(true),
    );

    // 9. wait --idle.
    let (code, out, _err) = ctl_out(&["wait", "--idle"])?;
    let waited = parse_json(&out).unwrap_or(serde_json::Value::Null);
    checks.expect("wait --idle succeeds", code == Some(0));
    checks.expect(
        "wait --idle reports idle",
        json_bool(&waited, "idle") == Some(true),
    );

    // 10. logs --since 30s carries the RPC transcript.
    let (code, out, _err) = ctl_out(&["logs", "--since", "30s"])?;
    checks.expect("logs --since 30s succeeds", code == Some(0));
    checks.expect("logs record the type RPC", out.contains("cmd=type"));
    checks.expect("logs record the action RPC", out.contains("cmd=action"));

    // 11. close hides the launcher.
    let (code, out, _err) = ctl_out(&["close"])?;
    let closed = envelope_state(&out);
    checks.expect("close succeeds", code == Some(0));
    checks.expect(
        "close hides the launcher",
        json_bool(&closed, "visible") == Some(false),
    );

    // 12. reopen + esc hides it again.
    let (code, out, _err) = ctl_out(&["open"])?;
    let reopened = envelope_state(&out);
    checks.expect("reopen succeeds", code == Some(0));
    checks.expect(
        "reopen shows the launcher",
        json_bool(&reopened, "visible") == Some(true),
    );
    let (code, out, _err) = ctl_out(&["key", "esc"])?;
    let escaped = envelope_state(&out);
    checks.expect("key esc succeeds", code == Some(0));
    checks.expect(
        "esc hides the launcher",
        json_bool(&escaped, "visible") == Some(false),
    );

    // 13. clean exit.
    let exit_code = run.quit_and_wait()?;
    checks.expect("instance exits cleanly on quit", exit_code == Some(0));
    checks.expect(
        "final state is stopped",
        run.read_status().map(|s| s.state) == Ok(LabState::Stopped),
    );
    checks.expect("no process left behind", !run.is_running());

    checks.finish("lab-02-zugctl")?;
    Ok(ScenarioResult {
        name: "lab-02-zugctl",
        checks: checks.entries,
        run_dir,
    })
}

/// Scenario 4 (LAB-08): the perf probe over a live pipe.
///
/// Sequence: open → type "hdr" → key down → wait --idle → perf --json →
/// perf (human) → quit. The snapshot JSON is parsed and asserted for shape
/// and sanity (positive QPC frequency, samples recorded, frames, RSS,
/// cold start, this instance's pid). Budget verdicts are `cargo xtask perf`'s
/// job, so the selftest uses loose sanity bounds instead of the tight
/// budgets and never flakes on a busy box.
fn lab_08_perf(root: &Path, exe: &Path, ctl: &Path) -> Result<ScenarioResult, String> {
    println!("\n== scenario lab-08-perf ==");
    let run_dir = root.join("perf");
    std::fs::create_dir_all(&run_dir).map_err(|err| format!("{err}"))?;
    let mut checks = Checks::default();

    let mut run = LabRun::start(exe, &run_dir, "selftest-perf")?;
    let status = run.wait_ready()?;
    let localappdata = run.localappdata.clone();
    let lab_name = "selftest-perf";

    let ctl_out = |args: &[&str]| -> Result<(Option<i32>, String, String), String> {
        let output = Command::new(ctl)
            .arg("--lab")
            .arg(lab_name)
            .args(args)
            .env("LOCALAPPDATA", &localappdata)
            .env_remove("ZUG_DRY_RUN")
            .output()
            .map_err(|err| format!("cannot run zugctl {}: {err}", args.join(" ")))?;
        Ok((
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ))
    };

    // Drive open+type so the probe has samples to grade.
    let (code, _out, _err) = ctl_out(&["open"])?;
    checks.expect("open succeeds", code == Some(0));
    let (code, _out, _err) = ctl_out(&["type", "hdr"])?;
    checks.expect("type hdr succeeds", code == Some(0));
    let (code, _out, _err) = ctl_out(&["key", "down"])?;
    checks.expect("key down succeeds", code == Some(0));
    let (code, _out, _err) = ctl_out(&["wait", "--idle"])?;
    checks.expect("wait --idle succeeds", code == Some(0));

    // Live `zugctl perf --json` (the LAB-08 contract).
    let (code, out, _err) = ctl_out(&["perf", "--json"])?;
    let snapshot = parse_json(&out).unwrap_or(serde_json::Value::Null);
    checks.expect("perf --json succeeds", code == Some(0));
    checks.expect(
        "snapshot reports this instance's pid",
        json_usize(&snapshot, "pid") == Some(status.pid as usize),
    );
    checks.expect(
        "QPC frequency is positive",
        json_f64(&snapshot, "qpc_frequency").is_some_and(|f| f > 0.0),
    );
    checks.expect(
        "open samples were recorded",
        json_usize(&snapshot, "open_count").is_some_and(|n| n >= 1),
    );
    checks.expect(
        "type/key samples were recorded",
        json_usize(&snapshot, "type_count").is_some_and(|n| n >= 2),
    );
    checks.expect(
        "hotkey latency is finite and non-negative",
        json_f64(&snapshot, "hotkey_to_present_ms").is_some_and(|ms| ms.is_finite() && ms >= 0.0),
    );
    checks.expect(
        "present and visible latencies agree (same lab p95)",
        json_f64(&snapshot, "hotkey_to_present_ms")
            == json_f64(&snapshot, "hotkey_to_visible_ms_p95"),
    );
    checks.expect(
        "keystroke latency is finite and non-negative",
        json_f64(&snapshot, "keystroke_to_results_ms")
            .is_some_and(|ms| ms.is_finite() && ms >= 0.0),
    );
    checks.expect(
        "cold start was recorded",
        json_f64(&snapshot, "cold_start_ms").is_some_and(|ms| ms > 0.0),
    );
    checks.expect(
        "frames were presented",
        json_usize(&snapshot, "frame_count").is_some_and(|n| n >= 1),
    );
    checks.expect(
        "frame times are present",
        snapshot
            .get("frame_times_ms")
            .and_then(|times| times.as_array())
            .is_some_and(|times| !times.is_empty()),
    );
    checks.expect(
        "RSS per process is present for this pid",
        snapshot
            .get("processes")
            .and_then(|processes| processes.as_array())
            .is_some_and(|processes| {
                processes.iter().any(|process| {
                    process.get("pid").and_then(|pid| pid.as_u64()) == Some(status.pid as u64)
                        && process
                            .get("rss_mb")
                            .and_then(|rss| rss.as_f64())
                            .is_some_and(|rss| rss > 0.0)
                })
            }),
    );
    checks.expect(
        "total RSS is positive",
        json_f64(&snapshot, "total_rss_mb").is_some_and(|mb| mb > 0.0),
    );

    // Human-readable `perf` is also usable from a terminal.
    let (code, out, _err) = ctl_out(&["perf"])?;
    checks.expect("perf (human) succeeds", code == Some(0));
    checks.expect(
        "perf (human) prints a summary",
        out.contains("hotkey_to_present_ms"),
    );

    // Clean exit.
    let exit_code = run.quit_and_wait()?;
    checks.expect("instance exits cleanly on quit", exit_code == Some(0));
    checks.expect(
        "final state is stopped",
        run.read_status().map(|s| s.state) == Ok(LabState::Stopped),
    );
    checks.expect("no process left behind", !run.is_running());

    checks.finish("lab-08-perf")?;
    Ok(ScenarioResult {
        name: "lab-08-perf",
        checks: checks.entries,
        run_dir,
    })
}

/// Scenario 6 (LAB-03): `zugctl shot` writes a real PNG of the window's own
/// surface while the window is unfocused.
///
/// Sequence: start → `shot scale-1.png --scale 1` (750x474) →
/// `shot scale-2.png --scale 2` (1500x948) → overwrite `shot` again → verify
/// the foreground window never moved and the log carries the shot record.
/// PNGs are verified by header (magic + IHDR dimensions), file size and
/// responsive metadata, so the check does not need an image decoder.
fn lab_03_shot(root: &Path, exe: &Path, ctl: &Path) -> Result<ScenarioResult, String> {
    println!("\n== scenario lab-03-shot ==");
    let run_dir = root.join("shot");
    std::fs::create_dir_all(&run_dir).map_err(|err| format!("{err}"))?;
    let mut checks = Checks::default();

    let mut run = LabRun::start(exe, &run_dir, "selftest-shot")?;
    let status = run.wait_ready()?;
    let localappdata = run.localappdata.clone();
    let lab_name = "selftest-shot";
    let window = status
        .window
        .clone()
        .ok_or_else(|| "status.json has no window report".to_string())?;
    let hwnd = parse_hwnd(&window.hwnd)?;
    let before = live_window(run.pid(), hwnd);
    checks.expect("window starts unfocused", !before.is_foreground);
    checks.expect("window carries WS_EX_NOACTIVATE", before.no_activate);

    let ctl_out = |args: Vec<String>| -> Result<(Option<i32>, String, String), String> {
        let output = Command::new(ctl)
            .arg("--lab")
            .arg(lab_name)
            .args(&args)
            .env("LOCALAPPDATA", &localappdata)
            .env_remove("ZUG_DRY_RUN")
            .output()
            .map_err(|err| format!("cannot run zugctl {}: {err}", args.join(" ")))?;
        Ok((
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ))
    };

    // Helper: shot one PNG and return (exit, envelope). The path is relative
    // to this process's working directory (the repo root when `cargo` runs
    // xtask), so shots land next to the artifacts instead of the data dir.
    let shot_path = |name: &str| -> Result<String, String> {
        Ok(run_dir
            .join(name)
            .canonicalize()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|_| run_dir.join(name).display().to_string()))
    };

    let check_shot = |checks: &mut Checks,
                      code: Option<i32>,
                      out: &str,
                      path: &str,
                      want: (u32, u32),
                      scale: u64| {
        let reply = parse_json(out).unwrap_or(serde_json::Value::Null);
        let shot = reply
            .get("shot")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        checks.expect(format!("shot --scale {scale} succeeds"), code == Some(0));
        checks.expect(
            format!(
                "shot metadata reports {}x{} at scale {scale}",
                want.0, want.1
            ),
            json_usize(&shot, "pixel_width").map(|w| w as u32) == Some(want.0)
                && json_usize(&shot, "pixel_height").map(|h| h as u32) == Some(want.1),
        );
        checks.expect(
            "shot metadata names the d3d11 readback",
            json_str(&shot, "source").as_deref() == Some("d3d11-swapchain"),
        );
        let bytes = std::fs::read(path).unwrap_or_default();
        checks.expect(
            format!("shot writes a valid PNG of {}x{}", want.0, want.1),
            png_dimensions(&bytes) == Some(want),
        );
        checks.expect(
            "shot PNG is non-empty",
            bytes.len() > 64 && json_usize(&shot, "bytes") == Some(bytes.len()),
        );
    };

    // 1. scale 1 → 750x474.
    let shot1 = shot_path("scale-1.png")?;
    let (code, out, _err) = ctl_out(vec![
        "shot".into(),
        shot1.clone(),
        "--scale".into(),
        "1".into(),
    ])?;
    check_shot(&mut checks, code, &out, &shot1, (750, 474), 1);

    // 2. scale 2 → 1500x948, a different file than scale 1.
    let shot2 = shot_path("scale-2.png")?;
    let (code, out, _err) = ctl_out(vec![
        "shot".into(),
        shot2.clone(),
        "--scale".into(),
        "2".into(),
    ])?;
    check_shot(&mut checks, code, &out, &shot2, (1500, 948), 2);
    checks.expect(
        "scales produce different PNG files",
        std::fs::read(&shot1).unwrap_or_default() != std::fs::read(&shot2).unwrap_or_default(),
    );

    // 3. Overwriting an existing shot works.
    let (code, _out, _err) = ctl_out(vec![
        "shot".into(),
        shot1.clone(),
        "--scale".into(),
        "1".into(),
    ])?;
    checks.expect("shot overwrites an existing PNG", code == Some(0));
    checks.expect(
        "overwritten PNG is still 750x474",
        png_dimensions(&std::fs::read(&shot1).unwrap_or_default()) == Some((750, 474)),
    );

    // 4. The window never took focus, and the shot was logged.
    let after = live_window(run.pid(), hwnd);
    checks.expect(
        "shot never moved the foreground window",
        !after.is_foreground,
    );
    checks.expect(
        "foreground was preserved across shots",
        run.read_status().map(|s| s.foreground_preserved) == Ok(Some(true)),
    );
    let log = std::fs::read_to_string(run.private_dir().join("lab.log"))
        .map_err(|err| format!("cannot read lab.log: {err}"))?;
    checks.expect("log records the shots", log.contains("info shot"));
    checks.expect(
        "log names the d3d11 readback",
        log.contains("d3d11-swapchain"),
    );

    // 5. Clean exit.
    let exit_code = run.quit_and_wait()?;
    checks.expect("instance exits cleanly on quit", exit_code == Some(0));
    checks.expect("no process left behind", !run.is_running());
    checks.finish("lab-03-shot")?;
    Ok(ScenarioResult {
        name: "lab-03-shot",
        checks: checks.entries,
        run_dir,
    })
}

/// Scenario 7 (LAB-05): the TOML scenario runner end to end.
///
/// Checks parsing (smoke is runnable, data-01 is pending), the contact
/// sheet builder, and one live execution of `lab-05-smoke.toml` through
/// the same `execute_scenario` path as `cargo xtask lab`.
fn lab_05_runner(root: &Path, exe: &Path, ctl: &Path) -> Result<ScenarioResult, String> {
    println!("\n== scenario lab-05-runner ==");
    let run_dir = root.join("runner");
    std::fs::create_dir_all(&run_dir).map_err(|err| format!("{err}"))?;
    let mut checks = Checks::default();
    let dir = workspace_root().join("lab").join("scenarios");
    let parsed = load_scenarios(&dir);
    let smoke = parsed
        .iter()
        .find(|entry| entry.display_id() == "lab-05-smoke");
    checks.expect("lab-05-smoke.toml exists", smoke.is_some());
    if let Some(smoke) = smoke {
        checks.expect("lab-05-smoke is runnable", smoke.is_runnable());
        let body = smoke.scenario.as_ref().expect("smoke body");
        checks.expect(
            "smoke has open + type + shot steps",
            body.steps.iter().any(|step| step.open == Some(true))
                && body.steps.iter().any(|step| step.text.is_some())
                && body.steps.iter().any(|step| step.shot.is_some()),
        );
        checks.expect(
            "smoke asserts top Toggle HDR",
            body.asserts
                .iter()
                .any(|entry| entry.top.as_deref() == Some("Toggle HDR")),
        );
    }
    let data = parsed.iter().find(|entry| entry.display_id() == "data-01");
    checks.expect("data-01.toml exists", data.is_some());
    if let Some(data) = data {
        checks.expect("data-01 is runnable (DATA-01)", data.is_runnable());
    }
    // Nullary-RPC scenario keys are pending; that logic lives in
    // zug-lab/src/scenario.rs (DATA-01 was the old example; now inline).
    let pending = zug_lab::scenario::parse_scenario(
        "id = \"probe\"\n[[step]]\nedit_config = true\n",
        "probe",
        None,
    );
    checks.expect("config-RPC keys are pending", pending.is_pending());
    // Contact sheet from synthetic tiles.
    let synthetic = run_dir.join("synthetic");
    std::fs::create_dir_all(&synthetic).map_err(|err| format!("{err}"))?;
    let sheet_out = synthetic.join("contact-sheet.png");
    let built = build_contact_sheet(
        &[
            ("synthetic/a".to_owned(), synthetic.join("a.png")),
            ("synthetic/b".to_owned(), synthetic.join("b.png")),
        ],
        &sheet_out,
        &ContactSheetOptions::default(),
    );
    checks.expect(
        "synthetic sheet fails without PNGs (builder is honest)",
        built.is_err(),
    );
    // Live execution of the smoke scenario through the runner.
    let live_root = run_dir.join("live");
    std::fs::create_dir_all(&live_root).map_err(|err| format!("{err}"))?;
    let results = run_scenario_dir(&live_root, exe, ctl, Some("lab-05-smoke"))?;
    checks.expect("live run yields one scenario", results.len() == 1);
    if let Some(first) = results.first() {
        checks.expect("smoke executes without error", first.error.is_none());
        checks.expect(
            "smoke asserts all ok",
            first.asserts.iter().all(|entry| entry.starts_with("ok")) && !first.asserts.is_empty(),
        );
        checks.expect("smoke captured at least two shots", first.shots.len() >= 2);
        for (_label, path) in &first.shots {
            checks.expect(
                format!("shot PNG exists: {}", path.display()),
                path.is_file()
                    && png_dimensions(&std::fs::read(path).unwrap_or_default()).is_some(),
            );
        }
    }
    write_scenario_report(&live_root, Some("lab-05-smoke"), &results)?;
    checks.expect("report.md written", live_root.join("report.md").is_file());
    checks.expect(
        "run contact-sheet.png written",
        live_root.join("contact-sheet.png").is_file(),
    );
    checks.expect(
        "contact sheet is a valid PNG",
        png_dimensions(&std::fs::read(live_root.join("contact-sheet.png")).unwrap_or_default())
            .is_some(),
    );
    checks.finish("lab-05-runner")?;
    Ok(ScenarioResult {
        name: "lab-05-runner",
        checks: checks.entries,
        run_dir,
    })
}

/// PNG magic + IHDR dimensions (`None` when the bytes are not a PNG).
///
/// Only the fixed header is parsed (magic + the big-endian width/height
/// in the IHDR chunk), so the selftest needs no image decoder.
fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const MAGIC: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    if bytes.len() < 33 || bytes[..8] != MAGIC {
        return None;
    }
    // First chunk: 4-byte big-endian length, 4-byte type, then 13 bytes of
    // IHDR data (width, height, bit depth, color type, …).
    if &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    (width > 0 && height > 0).then_some((width, height))
}
fn parse_json(text: &str) -> Result<serde_json::Value, String> {
    serde_json::from_str(text).map_err(|err| format!("zugctl output is not JSON ({err}): {text}"))
}

/// Scenario 4 (LAB-04): the live window dumps a clean layout tree.
///
/// Sequence: open → type "hdr" → `layout --json` (parsed as a tree) →
/// `cargo xtask ui-lint` on the dump file (must exit 0) → close →
/// `layout --json` again (bare window, must also lint clean) → quit.
fn lab_04_layout(root: &Path, exe: &Path, ctl: &Path) -> Result<ScenarioResult, String> {
    println!("\n== scenario lab-04-layout ==");
    let run_dir = root.join("layout");
    std::fs::create_dir_all(&run_dir).map_err(|err| format!("{err}"))?;
    let mut checks = Checks::default();

    let mut run = LabRun::start(exe, &run_dir, "selftest-layout")?;
    let _status = run.wait_ready()?;
    let localappdata = run.localappdata.clone();
    let lab_name = "selftest-layout";

    let ctl_out = |args: &[&str]| -> Result<(Option<i32>, String, String), String> {
        let output = Command::new(ctl)
            .arg("--lab")
            .arg(lab_name)
            .args(args)
            .env("LOCALAPPDATA", &localappdata)
            .env_remove("ZUG_DRY_RUN")
            .output()
            .map_err(|err| format!("cannot run zugctl {}: {err}", args.join(" ")))?;
        Ok((
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ))
    };

    // Open the launcher and rank Toggle HDR, then dump the layout tree.
    let (code, out, _err) = ctl_out(&["open"])?;
    checks.expect("open succeeds", code == Some(0));
    checks.expect(
        "open shows the launcher",
        json_bool(&envelope_state(&out), "visible") == Some(true),
    );
    let (code, out, _err) = ctl_out(&["type", "hdr"])?;
    checks.expect("type hdr succeeds", code == Some(0));
    checks.expect(
        "query is hdr before the dump",
        json_str(&envelope_state(&out), "query").as_deref() == Some("hdr"),
    );

    let (code, out, _err) = ctl_out(&["layout", "--json"])?;
    checks.expect("layout --json succeeds", code == Some(0));
    let dump_path = run_dir.join("layout.json");
    std::fs::write(&dump_path, &out)
        .map_err(|err| format!("cannot write {}: {err}", dump_path.display()))?;
    let layout = parse_json(&out).unwrap_or(serde_json::Value::Null);
    checks.expect(
        "layout root is the window",
        layout.get("role").and_then(|role| role.as_str()) == Some("window"),
    );
    checks.expect("layout window is 750x474", {
        let bounds = layout.get("bounds");
        bounds
            .and_then(|bounds| bounds.get("width"))
            .and_then(|width| width.as_f64())
            == Some(750.0)
            && bounds
                .and_then(|bounds| bounds.get("height"))
                .and_then(|height| height.as_f64())
                == Some(474.0)
    });
    checks.expect(
        "layout has search, list and footer",
        layout_children(&layout)
            .iter()
            .any(|child| child_role(child) == "search-bar")
            && layout_children(&layout)
                .iter()
                .any(|child| child_role(child) == "list")
            && layout_children(&layout)
                .iter()
                .any(|child| child_role(child) == "footer"),
    );
    checks.expect(
        "layout carries the typed query",
        layout_has_text(&layout, "hdr"),
    );
    checks.expect(
        "layout ranks Toggle HDR",
        layout_has_text(&layout, "Toggle HDR"),
    );
    checks.expect(
        "every row advertises an icon",
        layout_rows_have_icons(&layout),
    );

    // The dump file must pass the real `ui-lint` CLI (9 rules).
    let lint = run_ui_lint(&dump_path)?;
    println!("  ui-lint: {lint}");
    checks.expect(
        "ui-lint exits clean on the live dump",
        lint.contains("clean"),
    );

    // A closed launcher dumps the bare window, which must lint clean too.
    let (code, _out, _err) = ctl_out(&["close"])?;
    checks.expect("close succeeds", code == Some(0));
    let (code, out, _err) = ctl_out(&["layout", "--json"])?;
    checks.expect("closed layout --json succeeds", code == Some(0));
    let closed = parse_json(&out).unwrap_or(serde_json::Value::Null);
    checks.expect(
        "closed layout is the bare window",
        closed.get("role").and_then(|role| role.as_str()) == Some("window")
            && layout_children(&closed).is_empty(),
    );
    let closed_path = run_dir.join("layout-closed.json");
    std::fs::write(&closed_path, &out)
        .map_err(|err| format!("cannot write {}: {err}", closed_path.display()))?;
    let closed_lint = run_ui_lint(&closed_path)?;
    println!("  ui-lint closed: {closed_lint}");
    checks.expect(
        "ui-lint exits clean on the closed dump",
        closed_lint.contains("clean"),
    );

    let exit_code = run.quit_and_wait()?;
    checks.expect("instance exits cleanly on quit", exit_code == Some(0));
    checks.expect(
        "final state is stopped",
        run.read_status().map(|s| s.state) == Ok(LabState::Stopped),
    );
    checks.expect("no process left behind", !run.is_running());

    checks.finish("lab-04-layout")?;
    Ok(ScenarioResult {
        name: "lab-04-layout",
        checks: checks.entries,
        run_dir,
    })
}

fn layout_children(value: &serde_json::Value) -> Vec<serde_json::Value> {
    value
        .get("children")
        .and_then(|children| children.as_array())
        .cloned()
        .unwrap_or_default()
}

fn child_role(value: &serde_json::Value) -> &str {
    value
        .get("role")
        .and_then(|role| role.as_str())
        .unwrap_or("")
}

fn layout_has_text(value: &serde_json::Value, needle: &str) -> bool {
    if value.get("text").and_then(|text| text.as_str()) == Some(needle) {
        return true;
    }
    layout_children(value)
        .iter()
        .any(|child| layout_has_text(child, needle))
}

fn layout_rows_have_icons(value: &serde_json::Value) -> bool {
    let children = layout_children(value);
    if child_role(value) == "row" {
        return children.iter().any(|child| {
            child.get("icon_slot").and_then(|slot| slot.as_bool()) == Some(true)
                && child.get("icon").and_then(|icon| icon.as_str()).is_some()
        });
    }
    children.iter().all(layout_rows_have_icons)
}

/// Runs this xtask binary's `ui-lint` on a dump file and returns its
/// stdout summary (panics with a report when the binary fails to run).
fn run_ui_lint(dump: &Path) -> Result<String, String> {
    let current =
        std::env::current_exe().map_err(|err| format!("cannot locate xtask.exe: {err}"))?;
    let output = Command::new(current)
        .arg("ui-lint")
        .arg(dump)
        .current_dir(workspace_root())
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("cannot run ui-lint {}: {err}", dump.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if output.status.success() {
        Ok(stdout.trim().to_owned())
    } else {
        Err(format!(
            "ui-lint failed on {}: {stdout}{stderr}",
            dump.display()
        ))
    }
}

/// `zugctl` envelope (`{"ok":true,"state":{…}}`) → its state object (or null).
fn envelope_state(out: &str) -> serde_json::Value {
    match parse_json(out) {
        Ok(value) => value.get("state").cloned().unwrap_or(value),
        Err(_) => serde_json::Value::Null,
    }
}

fn json_str(value: &serde_json::Value, key: &str) -> Option<String> {
    value.get(key)?.as_str().map(str::to_owned)
}

fn json_bool(value: &serde_json::Value, key: &str) -> Option<bool> {
    value.get(key)?.as_bool()
}

fn json_usize(value: &serde_json::Value, key: &str) -> Option<usize> {
    value.get(key)?.as_u64().map(|n| n as usize)
}

fn json_f64(value: &serde_json::Value, key: &str) -> Option<f64> {
    value.get(key)?.as_f64()
}

fn rows(value: &serde_json::Value) -> Vec<serde_json::Value> {
    value
        .get("rows")
        .and_then(|rows| rows.as_array())
        .cloned()
        .unwrap_or_default()
}

fn rows_len(value: &serde_json::Value) -> usize {
    rows(value).len()
}

fn sections_len(value: &serde_json::Value) -> usize {
    value
        .get("sections")
        .and_then(|sections| sections.as_array())
        .map(Vec::len)
        .unwrap_or(0)
}

fn top_row_title(value: &serde_json::Value) -> Option<String> {
    rows(value)
        .first()
        .and_then(|row| row.get("title"))
        .and_then(|title| title.as_str())
        .map(str::to_owned)
}

fn top_row_score(value: &serde_json::Value) -> Option<f64> {
    rows(value)
        .first()
        .and_then(|row| row.get("score"))
        .and_then(|score| score.get("total"))
        .and_then(|total| total.as_f64())
}

fn rows_contain(value: &serde_json::Value, title: &str) -> bool {
    rows(value)
        .iter()
        .any(|row| row.get("title").and_then(|t| t.as_str()) == Some(title))
}

fn has_event(value: &serde_json::Value, kind: &str, detail: &str) -> bool {
    value
        .get("events")
        .and_then(|events| events.as_array())
        .is_some_and(|events| {
            events.iter().any(|event| {
                event.get("kind").and_then(|k| k.as_str()) == Some(kind)
                    && event.get("detail").and_then(|d| d.as_str()) == Some(detail)
            })
        })
}

fn toast_count(value: &serde_json::Value) -> usize {
    value
        .get("toasts")
        .and_then(|toasts| toasts.as_array())
        .map(Vec::len)
        .unwrap_or(0)
}

/// Collects the `ok`/`FAIL` lines of one scenario.
#[derive(Default)]
struct Checks {
    entries: Vec<String>,
    failures: usize,
}

impl Checks {
    fn expect(&mut self, label: impl Into<String>, passed: bool) {
        let label = label.into();
        if passed {
            println!("  ok   {label}");
            self.entries.push(format!("ok {label}"));
        } else {
            println!("  FAIL {label}");
            self.failures += 1;
            self.entries.push(format!("FAIL {label}"));
        }
    }

    /// Fails the scenario when any check failed, after printing them all.
    fn finish(&self, scenario: &str) -> Result<(), String> {
        if self.failures == 0 {
            println!("{scenario}: {} checks", self.entries.len());
            Ok(())
        } else {
            Err(format!(
                "{scenario}: {} of {} checks failed",
                self.failures,
                self.entries.len()
            ))
        }
    }
}

fn write_report(report: &SelftestReport) -> Result<(), String> {
    let mut file = std::fs::File::create(report.root.join("report.md"))
        .map_err(|err| format!("cannot write report: {err}"))?;
    writeln!(
        file,
        "# Lab self-test (LAB-01, LAB-02, LAB-03, LAB-04, LAB-08)\n"
    )
    .map_err(|err| err.to_string())?;
    writeln!(file, "- binary: `zug.exe --lab <name>`").map_err(|err| err.to_string())?;
    writeln!(file, "- driver: `zugctl --lab <name> …`").map_err(|err| err.to_string())?;
    writeln!(
        file,
        "- perf: `zugctl perf --json` (LAB-08, graded by `cargo xtask perf`)"
    )
    .map_err(|err| err.to_string())?;
    writeln!(file, "- date: {} ms\n", zug_lab::log::epoch_millis())
        .map_err(|err| err.to_string())?;
    for scenario in &report.scenarios {
        writeln!(file, "## {}\n", scenario.name).map_err(|err| err.to_string())?;
        writeln!(file, "dir: `{}`\n", scenario.run_dir.display()).map_err(|err| err.to_string())?;
        for check in &scenario.checks {
            writeln!(file, "- {check}").map_err(|err| err.to_string())?;
        }
        writeln!(file).map_err(|err| err.to_string())?;
    }
    Ok(())
}

/// A lab instance started by the selftest, plus its isolated `LOCALAPPDATA`.
///
/// `pub(crate)` so the LAB-08 budget probe (`xtask perf`) can reuse the
/// same spawn/wait/quit plumbing without duplicating it.
pub(crate) struct LabRun {
    name: String,
    child: Child,
    localappdata: PathBuf,
    stderr_path: PathBuf,
}

impl LabRun {
    pub(crate) fn start(exe: &Path, run_dir: &Path, name: &str) -> Result<Self, String> {
        let localappdata = run_dir.join("localappdata").join(name);
        std::fs::create_dir_all(&localappdata)
            .map_err(|err| format!("cannot create {}: {err}", localappdata.display()))?;
        let stderr_path = run_dir.join(format!("{name}.stderr.log"));
        let stderr = std::fs::File::create(&stderr_path)
            .map_err(|err| format!("cannot create {}: {err}", stderr_path.display()))?;

        let child = Command::new(exe)
            .arg("--lab")
            .arg(name)
            .env("LOCALAPPDATA", &localappdata)
            // Lab must never inherit a stray dry-run switch or instance name.
            .env_remove("ZUG_LAB")
            .env_remove("ZUG_DRY_RUN")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr))
            .spawn()
            .map_err(|err| format!("cannot start {} --lab {name}: {err}", exe.display()))?;

        Ok(Self {
            name: name.to_owned(),
            child,
            localappdata,
            stderr_path,
        })
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    pub(crate) fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// `<run>/localappdata/<name>/ZugLab/<name>` — the instance's data dir.
    fn private_dir(&self) -> PathBuf {
        self.localappdata.join("ZugLab").join(&self.name)
    }

    fn status_path(&self) -> PathBuf {
        self.private_dir().join("status.json")
    }

    pub(crate) fn read_status(&self) -> Result<LabStatus, String> {
        let path = self.status_path();
        let raw = std::fs::read_to_string(&path)
            .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
        serde_json::from_str(&raw)
            .map_err(|err| format!("{} is not valid status JSON: {err}", path.display()))
    }

    /// Waits for `status.json` with `state == ready`.
    pub(crate) fn wait_ready(&mut self) -> Result<LabStatus, String> {
        let deadline = Instant::now() + READY_TIMEOUT;
        loop {
            if let Ok(status) = self.read_status() {
                if status.state == LabState::Ready {
                    return Ok(status);
                }
            }
            if !self.is_running() {
                let code = self.child.wait().map(|status| status.code()).ok();
                return Err(format!(
                    "{} exited before becoming ready (status {code:?})\n{}",
                    self.name,
                    self.stderr_tail()
                ));
            }
            if Instant::now() > deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                return Err(format!(
                    "{} did not become ready within {READY_TIMEOUT:?}\n{}",
                    self.name,
                    self.stderr_tail()
                ));
            }
            std::thread::sleep(POLL);
        }
    }

    /// Asks for a clean shutdown through the `quit` file and waits for the exit.
    pub(crate) fn quit_and_wait(&mut self) -> Result<Option<i32>, String> {
        let quit = self.private_dir().join("quit");
        std::fs::write(&quit, b"")
            .map_err(|err| format!("cannot write {}: {err}", quit.display()))?;

        let deadline = Instant::now() + EXIT_TIMEOUT;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return Ok(status.code()),
                Ok(None) => {}
                Err(err) => return Err(format!("wait on {} failed: {err}", self.name)),
            }
            if Instant::now() > deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                return Err(format!(
                    "{} ignored the quit file for {EXIT_TIMEOUT:?}\n{}",
                    self.name,
                    self.stderr_tail()
                ));
            }
            std::thread::sleep(POLL);
        }
    }

    fn stderr_tail(&self) -> String {
        std::fs::read_to_string(&self.stderr_path)
            .map(|text| {
                let lines: Vec<&str> = text.lines().rev().take(20).collect();
                lines.into_iter().rev().collect::<Vec<_>>().join("\n")
            })
            .unwrap_or_else(|_| "(no stderr)".to_owned())
    }
}

impl Drop for LabRun {
    fn drop(&mut self) {
        // A failed check must never leave a lab instance running.
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// `0x...` → `isize`, as written by `status.json`.
fn parse_hwnd(raw: &str) -> Result<isize, String> {
    let digits = raw
        .strip_prefix("0x")
        .or_else(|| raw.strip_prefix("0X"))
        .unwrap_or(raw);
    isize::from_str_radix(digits, 16).map_err(|err| format!("bad hwnd {raw:?}: {err}"))
}

/// What the real window says about itself (not what the app claims).
struct LiveWindow {
    pid_owned: bool,
    no_activate: bool,
    is_foreground: bool,
    visible: bool,
    client_rect: Option<(i32, i32)>,
}

fn live_window(pid: u32, hwnd: isize) -> LiveWindow {
    let owned = zug_platform::process_windows(pid);
    LiveWindow {
        pid_owned: owned.contains(&hwnd),
        no_activate: zug_platform::window_ex_style(hwnd)
            & zug_platform::windows_ext::WS_EX_NOACTIVATE
            != 0,
        is_foreground: zug_platform::foreground_window() == Some(hwnd),
        visible: zug_platform::is_visible(hwnd),
        client_rect: zug_platform::client_rect(hwnd),
    }
}

pub(crate) fn zug_exe() -> Result<PathBuf, String> {
    build_lab_bin("zug-app", "zug")
}

pub(crate) fn zugctl_exe() -> Result<PathBuf, String> {
    build_lab_bin("zugctl", "zugctl")
}

fn build_lab_bin(package: &str, stem: &str) -> Result<PathBuf, String> {
    let current =
        std::env::current_exe().map_err(|err| format!("cannot locate xtask.exe: {err}"))?;
    let dir = current
        .parent()
        .ok_or_else(|| "xtask.exe has no parent directory".to_string())?;
    let candidate = dir.join(exe_name(stem));

    // Always invoke cargo build so stale binaries from an earlier merge are
    // rebuilt; cargo is sub-second when nothing changed.
    let status = Command::new("cargo")
        .args(["build", "-q", "-p", package])
        .current_dir(workspace_root())
        .status()
        .map_err(|err| format!("cannot run cargo build -p {package}: {err}"))?;
    if !status.success() {
        return Err(format!("cargo build -p {package} failed"));
    }
    if candidate.is_file() {
        Ok(candidate)
    } else {
        Err(format!("{} was not produced", candidate.display()))
    }
}

fn exe_name(stem: &str) -> String {
    if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem.to_owned()
    }
}

pub(crate) fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in <root>/xtask")
        .to_path_buf()
}
