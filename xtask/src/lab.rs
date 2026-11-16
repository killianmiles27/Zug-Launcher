//! `cargo xtask lab` — the lab self-test (LAB-01).
//!
//! Today: `cargo xtask lab --selftest` proves the lab-mode contract on real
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
//!
//! The scenario runner, frame capture and golden diffs are LAB-03…LAB-06; they
//! will start instances through the same [`LabRun`] helper.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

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
        Some("--help") | Some("-h") | None => {
            println!("usage: cargo xtask lab --selftest");
            println!("  scenarios (lab/scenarios/*.toml) arrive with LAB-05");
            ExitCode::from(2)
        }
        Some(other) => {
            eprintln!("unknown lab argument {other:?}");
            eprintln!("usage: cargo xtask lab --selftest");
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
    println!("lab selftest: {}", exe.display());
    println!("artifacts:     {}", root.display());

    let scenarios = vec![
        single_instance(&root, &exe)?,
        concurrent_instances(&root, &exe)?,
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
        // physical client pixels. Lab never changes the layout because of DPI.
        live.client_rect
            .map(|(width, height)| {
                let (want_w, want_h) = (
                    (LOGICAL_WINDOW.0 * window.scale).round() as i32,
                    (LOGICAL_WINDOW.1 * window.scale).round() as i32,
                );
                (width - want_w).abs() <= 1 && (height - want_h).abs() <= 1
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
        log.contains("font family=\"Segoe UI Variable Text\""),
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
    writeln!(file, "# Lab self-test (LAB-01)\n").map_err(|err| err.to_string())?;
    writeln!(file, "- binary: `zug.exe --lab <name>`").map_err(|err| err.to_string())?;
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
struct LabRun {
    name: String,
    child: Child,
    localappdata: PathBuf,
    stderr_path: PathBuf,
}

impl LabRun {
    fn start(exe: &Path, run_dir: &Path, name: &str) -> Result<Self, String> {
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

    fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// `<run>/localappdata/<name>/ZugLab/<name>` — the instance's data dir.
    fn private_dir(&self) -> PathBuf {
        self.localappdata.join("ZugLab").join(&self.name)
    }

    fn status_path(&self) -> PathBuf {
        self.private_dir().join("status.json")
    }

    fn read_status(&self) -> Result<LabStatus, String> {
        let path = self.status_path();
        let raw = std::fs::read_to_string(&path)
            .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
        serde_json::from_str(&raw)
            .map_err(|err| format!("{} is not valid status JSON: {err}", path.display()))
    }

    /// Waits for `status.json` with `state == ready`.
    fn wait_ready(&mut self) -> Result<LabStatus, String> {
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
    fn quit_and_wait(&mut self) -> Result<Option<i32>, String> {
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

fn zug_exe() -> Result<PathBuf, String> {
    let current =
        std::env::current_exe().map_err(|err| format!("cannot locate xtask.exe: {err}"))?;
    let dir = current
        .parent()
        .ok_or_else(|| "xtask.exe has no parent directory".to_string())?;
    let candidate = dir.join(exe_name("zug"));
    if candidate.is_file() {
        return Ok(candidate);
    }

    println!("building zug.exe ({} missing)", candidate.display());
    let status = Command::new("cargo")
        .args(["build", "-p", "zug-app"])
        .current_dir(workspace_root())
        .status()
        .map_err(|err| format!("cannot run cargo build -p zug-app: {err}"))?;
    if !status.success() {
        return Err("cargo build -p zug-app failed".to_owned());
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

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in <root>/xtask")
        .to_path_buf()
}
