//! Perf probe (LAB-08): the clock, the ruler and the budget gate.
//!
//! The probe measures three things on a lab instance and reports them as one
//! [`PerfSnapshot`] over the automation pipe (`zugctl perf --json`):
//!
//! * **Latency** — `open` handling latency (the lab proxy for hotkey →
//!   visible; the GPUI window is shown synchronously with `open`, so
//!   present ≈ visible in lab) and `type`/`key` handling latency
//!   (keystroke → results), both timed with
//!   `QueryPerformanceCounter`/`QueryPerformanceFrequency` ([`qpc_now`] /
//!   [`qpc_frequency`]). [`elapsed_ms`] is the pure, unit-tested form of
//!   that math.
//! * **Frames** — inter-frame intervals recorded by the app (`zug-app`'s
//!   first-frame/present callback, accelerated by the fake clock in lab).
//! * **Memory** — per-process resident set from `GetProcessMemoryInfo`
//!   ([`process_memory`]), summed into [`PerfSnapshot::total_rss_mb`]
//!   (working set) and [`PerfSnapshot::total_private_mb`] (private bytes, the
//!   proxy for `perf-budgets.md`'s "private working set sum" that the
//!   `idle_ram_mb_total` budget is compared against).
//!
//! [`PerfRecorder`] collects samples from the RPC handler and the app; both
//! share [`global`], so the probe never needs the handle to be plumbed
//! through the state model, the instance, or the pipe transport.
//! [`cargo xtask perf`] parses `docs/spec/perf-budgets.toml` into
//! [`PerfBudgets`] and fails a run when [`evaluate_budgets`] reports a
//! violation. Budgets the lab probe cannot measure (`idle_cpu_percent`,
//! index build times, indexer RAM, installer size, WASM extension cost) are
//! ignored by the evaluator rather than failed: those need a full install,
//! an indexer run, or a release artifact, not a lab instance.
//!
//! [`cargo xtask perf`]: xtask

use serde::{Deserialize, Serialize};
use std::sync::{Mutex, OnceLock};

/// Resident/private memory of one process.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProcessRss {
    /// OS process id.
    pub pid: u32,
    /// Image name (`"zug.exe"` for the lab process).
    pub name: String,
    /// Working set in mebibytes (what `GetProcessMemoryInfo` reports).
    pub rss_mb: f64,
    /// Private pages in mebibytes (`PagefileUsage`).
    pub private_mb: f64,
}

/// What `zugctl perf --json` reports (and `cargo xtask perf` grades).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PerfSnapshot {
    /// This lab process's id.
    pub pid: u32,
    /// Current working set (current process only) in MiB.
    pub rss_mb: f64,
    /// Current private bytes (current process only) in MiB.
    pub private_mb: f64,
    /// Working-set sum over [`PerfSnapshot::processes`] in MiB.
    pub total_rss_mb: f64,
    /// Private-bytes sum over [`PerfSnapshot::processes`] in MiB.
    pub total_private_mb: f64,
    /// One entry per measured process (the lab process).
    pub processes: Vec<ProcessRss>,
    /// `open` handling p95 in ms (lab proxy for hotkey → present).
    pub hotkey_to_present_ms: f64,
    /// Same p95, under the budget name (`hotkey_to_visible_ms_p95`).
    pub hotkey_to_visible_ms_p95: f64,
    /// `type`/`key` handling p95 in ms (keystroke → results).
    pub keystroke_to_results_ms: f64,
    /// Same p95, against the `keystroke_to_results_ms_p95_10k` budget.
    pub keystroke_to_results_ms_p95: f64,
    /// `open` samples behind [`PerfSnapshot::hotkey_to_present_ms`].
    pub open_count: u64,
    /// `type`/`key` samples behind [`PerfSnapshot::keystroke_to_results_ms`].
    pub type_count: u64,
    /// Process start → ready, in ms (set by `zug-app`; `None` until ready).
    pub cold_start_ms: Option<f64>,
    /// Recent inter-frame intervals in ms (last 120).
    pub frame_times_ms: Vec<f64>,
    /// Frames sampled so far.
    pub frame_count: u64,
    /// Frame-interval p95 in ms (`0.0` when no frame sampled yet).
    pub frame_p95_ms: f64,
    /// `QueryPerformanceFrequency` in ticks per second (`0` on failure).
    pub qpc_frequency: i64,
    /// Milliseconds since this recorder was created.
    pub uptime_ms: u64,
}

/// The limits from `docs/spec/perf-budgets.toml`.
///
/// `cargo xtask perf` parses the TOML into this struct; nothing here reads a
/// file, so the comparison stays pure and unit-testable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PerfBudgets {
    /// `hotkey_to_visible_ms_p95`.
    pub hotkey_to_visible_ms_p95: f64,
    /// `keystroke_to_results_ms_p95_10k`.
    pub keystroke_to_results_ms_p95_10k: f64,
    /// `keystroke_to_results_ms_p95_1m_files`.
    pub keystroke_to_results_ms_p95_1m_files: f64,
    /// `idle_ram_mb_total`.
    pub idle_ram_mb_total: f64,
    /// `idle_cpu_percent`.
    pub idle_cpu_percent: f64,
    /// `cold_start_ms`.
    pub cold_start_ms: f64,
    /// `initial_index_1m_files_s`.
    pub initial_index_1m_files_s: f64,
    /// `indexer_ram_mb_1m_files`.
    pub indexer_ram_mb_1m_files: f64,
    /// `installer_mb`.
    pub installer_mb: f64,
    /// `wasm_extension_idle_mb`.
    pub wasm_extension_idle_mb: f64,
}

impl Default for PerfBudgets {
    /// `+∞` everywhere: an unconfigured budget never fails.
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

/// One budget the snapshot exceeded.
#[derive(Clone, Debug, PartialEq)]
pub struct BudgetViolation {
    /// Budget key from `perf-budgets.toml`.
    pub metric: String,
    /// Measured value (same unit as the budget).
    pub measured: f64,
    /// Budget ceiling.
    pub budget: f64,
}

/// Grades `snapshot` against `budgets`, returning every violation.
///
/// Timing budgets (hotkey/keystroke) are only checked when at least one
/// sample was recorded: a snapshot with no interaction carries `0.0`
/// placeholders, which are evidence of "never driven", not of a regression.
/// Memory (`idle_ram_mb_total`) and cold start are checked whenever present,
/// against private bytes and the recorded cold-start value respectively.
/// Budgets the lab probe cannot measure are skipped (see the module docs).
pub fn evaluate_budgets(snapshot: &PerfSnapshot, budgets: &PerfBudgets) -> Vec<BudgetViolation> {
    let mut violations = Vec::new();
    let mut check = |metric: &str, measured: f64, budget: f64| {
        if measured.is_finite() && measured > budget {
            violations.push(BudgetViolation {
                metric: metric.to_owned(),
                measured,
                budget,
            });
        }
    };
    if snapshot.open_count > 0 {
        check(
            "hotkey_to_visible_ms_p95",
            snapshot.hotkey_to_visible_ms_p95,
            budgets.hotkey_to_visible_ms_p95,
        );
    }
    if snapshot.type_count > 0 {
        check(
            "keystroke_to_results_ms_p95_10k",
            snapshot.keystroke_to_results_ms_p95,
            budgets.keystroke_to_results_ms_p95_10k,
        );
    }
    check(
        "idle_ram_mb_total",
        snapshot.total_private_mb,
        budgets.idle_ram_mb_total,
    );
    if let Some(cold_start_ms) = snapshot.cold_start_ms {
        check("cold_start_ms", cold_start_ms, budgets.cold_start_ms);
    }
    violations
}

/// Ticks per second from `QueryPerformanceFrequency` (`0` on failure or
/// off Windows).
pub fn qpc_frequency() -> i64 {
    #[cfg(windows)]
    {
        use windows::Win32::System::Performance::QueryPerformanceFrequency;
        let mut freq: i64 = 0;
        // SAFETY: `freq` points at valid storage for the call.
        let ok = unsafe { QueryPerformanceFrequency(&mut freq as *mut _) }.is_ok();
        if ok && freq > 0 {
            freq
        } else {
            0
        }
    }
    #[cfg(not(windows))]
    {
        // Non-Windows fallback (tests, doc builds): nanosecond clock.
        1_000_000_000
    }
}

/// Current `QueryPerformanceCounter` value (monotonic QPC ticks).
pub fn qpc_now() -> i64 {
    #[cfg(windows)]
    {
        use windows::Win32::System::Performance::QueryPerformanceCounter;
        let mut counter: i64 = 0;
        // SAFETY: `counter` points at valid storage for the call.
        let _ = unsafe { QueryPerformanceCounter(&mut counter as *mut _) };
        counter
    }
    #[cfg(not(windows))]
    {
        origin().elapsed().as_nanos() as i64
    }
}

#[cfg(not(windows))]
fn origin() -> &'static std::sync::LazyLock<std::time::Instant> {
    static ORIGIN: std::sync::LazyLock<std::time::Instant> =
        std::sync::LazyLock::new(std::time::Instant::now);
    &ORIGIN
}

/// Converts `ticks` QPC ticks into milliseconds at `frequency` ticks/second.
pub fn ticks_to_ms(ticks: i64, frequency: i64) -> f64 {
    if frequency <= 0 || ticks <= 0 {
        return 0.0;
    }
    ticks as f64 * 1_000.0 / frequency as f64
}

/// Milliseconds between two QPC readings (`0.0` for out-of-order/clamped
/// pairs, so a weird clock never reports a negative latency).
pub fn elapsed_ms(start_ticks: i64, end_ticks: i64, frequency: i64) -> f64 {
    ticks_to_ms(end_ticks - start_ticks, frequency)
}

/// The `percent`th percentile of `samples` (`percent` is `0..=100`).
///
/// `None` for an empty list. Non-finite samples are ignored. The rank is
/// `ceil(percent / 100 * n)`, clamped to `1..=n`, so the median of 4 is the
/// 2nd value and the p95 of 10 is the 10th.
pub fn percentile(samples: &[f64], percent: f64) -> Option<f64> {
    let mut finite: Vec<f64> = samples.iter().copied().filter(|s| s.is_finite()).collect();
    if finite.is_empty() {
        return None;
    }
    finite.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let percent = percent.clamp(0.0, 100.0);
    let rank = (percent / 100.0 * finite.len() as f64).ceil() as usize;
    let index = rank.clamp(1, finite.len()) - 1;
    Some(finite[index])
}

/// p95 of `samples`, or `0.0` when there is nothing to average.
pub fn percentile_95(samples: &[f64]) -> f64 {
    percentile(samples, 95.0).unwrap_or(0.0)
}

/// Working set + private bytes of `pid` from `GetProcessMemoryInfo`.
///
/// Returns `None` when the process cannot be opened or queried (or off
/// Windows). The caller must own the process or have query rights, which a
/// lab instance trivially has for itself.
pub fn process_memory(pid: u32) -> Option<ProcessRss> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::ProcessStatus::{
            GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
        };
        use windows::Win32::System::Threading::{
            GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        let is_self = pid == std::process::id();
        // SAFETY: `pid` is validated by Win32; the handle is closed once.
        let (handle, owned) = if is_self {
            (unsafe { GetCurrentProcess() }, false)
        } else {
            match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
                Ok(handle) => (handle, true),
                Err(_) => return None,
            }
        };
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        // SAFETY: `counters` points at valid storage; `handle` is live.
        let ok =
            unsafe { GetProcessMemoryInfo(handle, &mut counters as *mut _, counters.cb).is_ok() };
        if owned {
            // SAFETY: `handle` was opened above and is closed exactly once.
            unsafe {
                let _ = CloseHandle(handle);
            }
        }
        if !ok {
            return None;
        }
        Some(ProcessRss {
            pid,
            name: process_name(pid),
            rss_mb: counters.WorkingSetSize as f64 / 1_048_576.0,
            private_mb: counters.PagefileUsage as f64 / 1_048_576.0,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        None
    }
}

fn process_name(pid: u32) -> String {
    if pid == std::process::id() {
        std::env::current_exe()
            .ok()
            .and_then(|exe| {
                exe.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "zug.exe".to_owned())
    } else {
        format!("pid-{pid}")
    }
}

/// How many latency samples the recorder keeps (matches the
/// `..._p95_10k` budget shape).
pub const MAX_LATENCY_SAMPLES: usize = 10_000;
/// How many frame intervals the snapshot carries.
pub const MAX_FRAME_SAMPLES: usize = 120;

/// Thread-safe sample collector shared by the RPC handler and the app.
pub struct PerfRecorder {
    inner: Mutex<PerfInner>,
}

#[derive(Debug)]
struct PerfInner {
    started_ticks: i64,
    open_samples: Vec<f64>,
    type_samples: Vec<f64>,
    frame_times_ms: Vec<f64>,
    cold_start_ms: Option<f64>,
}

impl PerfRecorder {
    /// Creates an empty recorder rooted at the current QPC value.
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(PerfInner {
                started_ticks: qpc_now(),
                open_samples: Vec::new(),
                type_samples: Vec::new(),
                frame_times_ms: Vec::new(),
                cold_start_ms: None,
            }),
        }
    }

    /// Records one `open` handling latency in milliseconds.
    pub fn record_open(&self, ms: f64) {
        if !ms.is_finite() || ms < 0.0 {
            return;
        }
        let mut inner = self.inner.lock().expect("perf recorder mutex poisoned");
        inner.open_samples.push(ms);
        if inner.open_samples.len() > MAX_LATENCY_SAMPLES {
            inner.open_samples.remove(0);
        }
    }

    /// Records one keystroke (`type`/`key`) handling latency in ms.
    pub fn record_type(&self, ms: f64) {
        if !ms.is_finite() || ms < 0.0 {
            return;
        }
        let mut inner = self.inner.lock().expect("perf recorder mutex poisoned");
        inner.type_samples.push(ms);
        if inner.type_samples.len() > MAX_LATENCY_SAMPLES {
            inner.type_samples.remove(0);
        }
    }

    /// Records one inter-frame interval in milliseconds.
    pub fn record_frame(&self, ms: f64) {
        if !ms.is_finite() || ms < 0.0 {
            return;
        }
        let mut inner = self.inner.lock().expect("perf recorder mutex poisoned");
        inner.frame_times_ms.push(ms);
        if inner.frame_times_ms.len() > MAX_FRAME_SAMPLES {
            inner.frame_times_ms.remove(0);
        }
    }

    /// Records the process start → ready latency (`zug-app` calls this once
    /// the window is up).
    pub fn record_cold_start(&self, ms: f64) {
        if !ms.is_finite() || ms < 0.0 {
            return;
        }
        self.inner
            .lock()
            .expect("perf recorder mutex poisoned")
            .cold_start_ms = Some(ms);
    }

    /// Snapshot of everything recorded so far (plus live process memory).
    pub fn snapshot(&self) -> PerfSnapshot {
        let (
            uptime_ms,
            open_p95,
            open_count,
            type_p95,
            type_count,
            frame_p95,
            frame_count,
            frame_times_ms,
            cold_start_ms,
        ) = {
            let inner = self.inner.lock().expect("perf recorder mutex poisoned");
            let frequency = qpc_frequency();
            let uptime_ms = if frequency > 0 {
                elapsed_ms(inner.started_ticks, qpc_now(), frequency) as u64
            } else {
                0
            };
            (
                uptime_ms,
                percentile_95(&inner.open_samples),
                inner.open_samples.len() as u64,
                percentile_95(&inner.type_samples),
                inner.type_samples.len() as u64,
                percentile_95(&inner.frame_times_ms),
                inner.frame_times_ms.len() as u64,
                inner.frame_times_ms.clone(),
                inner.cold_start_ms,
            )
        };
        let pid = std::process::id();
        let current = process_memory(pid);
        let (rss_mb, private_mb, processes) = match current {
            Some(memory) => (memory.rss_mb, memory.private_mb, vec![memory]),
            None => (0.0, 0.0, Vec::new()),
        };
        let total_rss_mb = processes.iter().map(|p| p.rss_mb).sum();
        let total_private_mb = processes.iter().map(|p| p.private_mb).sum();
        PerfSnapshot {
            pid,
            rss_mb,
            private_mb,
            total_rss_mb,
            total_private_mb,
            processes,
            // Lab shows the window synchronously with `open`, so the same
            // p95 answers under the budget name (`hotkey_to_visible_ms_p95`)
            // and the spec name (`hotkey_to_present_ms`).
            hotkey_to_present_ms: open_p95,
            hotkey_to_visible_ms_p95: open_p95,
            keystroke_to_results_ms: type_p95,
            keystroke_to_results_ms_p95: type_p95,
            open_count,
            type_count,
            cold_start_ms,
            frame_times_ms,
            frame_count,
            frame_p95_ms: frame_p95,
            qpc_frequency: qpc_frequency(),
            uptime_ms,
        }
    }

    /// Clears every sample (test hygiene / scenario reset).
    pub fn reset(&self) {
        let mut inner = self.inner.lock().expect("perf recorder mutex poisoned");
        inner.open_samples.clear();
        inner.type_samples.clear();
        inner.frame_times_ms.clear();
        inner.cold_start_ms = None;
        inner.started_ticks = qpc_now();
    }
}

impl Default for PerfRecorder {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for PerfRecorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PerfRecorder").finish_non_exhaustive()
    }
}

/// Process-wide recorder shared by the pipe thread and the GPUI thread.
pub fn global() -> &'static PerfRecorder {
    static GLOBAL: OnceLock<PerfRecorder> = OnceLock::new();
    GLOBAL.get_or_init(PerfRecorder::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_convert_through_a_one_second_frequency() {
        assert_eq!(ticks_to_ms(10_000_000, 10_000_000), 1_000.0);
        assert_eq!(ticks_to_ms(5_000, 10_000), 500.0);
        assert_eq!(ticks_to_ms(1, 1_000), 1.0);
        assert_eq!(ticks_to_ms(1, 3), 1_000.0 / 3.0);
    }

    #[test]
    fn ticks_to_ms_never_negatives_or_divides_by_zero() {
        assert_eq!(ticks_to_ms(0, 10_000), 0.0);
        assert_eq!(ticks_to_ms(-5, 10_000), 0.0);
        assert_eq!(ticks_to_ms(100, 0), 0.0);
        assert_eq!(ticks_to_ms(100, -1), 0.0);
    }

    #[test]
    fn elapsed_ms_measures_the_gap_and_clamps_reversed_pairs() {
        assert_eq!(elapsed_ms(1_000, 6_000, 1_000), 5_000.0);
        assert_eq!(elapsed_ms(6_000, 1_000, 1_000), 0.0);
        assert_eq!(elapsed_ms(500, 500, 1_000), 0.0);
        assert_eq!(elapsed_ms(0, 10_000_000, 10_000_000), 1_000.0);
    }

    #[test]
    fn qpc_clock_is_live_and_monotonic() {
        let first = qpc_now();
        let second = qpc_now();
        assert!(first > 0, "QPC counter should be positive: {first}");
        assert!(second >= first, "QPC counter must not run backwards");
        assert!(qpc_frequency() > 0, "QPC frequency must be positive");
    }

    #[test]
    fn percentiles_rank_ceil_p_over_100() {
        assert_eq!(percentile(&[], 95.0), None);
        assert_eq!(percentile(&[1.0, 2.0, 3.0, 4.0, 5.0], 95.0), Some(5.0));
        assert_eq!(percentile(&[1.0, 2.0, 3.0, 4.0, 5.0], 0.0), Some(1.0));
        assert_eq!(percentile(&[1.0, 2.0, 3.0, 4.0, 5.0], 50.0), Some(3.0));
        assert_eq!(percentile(&[1.0, 2.0, 3.0, 4.0, 5.0], 100.0), Some(5.0));
        // Unsorted input still ranks by value.
        assert_eq!(percentile(&[5.0, 1.0, 4.0], 95.0), Some(5.0));
        // Ten samples: ceil(0.95 * 10) = 10th.
        let ten: Vec<f64> = (1..=10).map(|n| n as f64).collect();
        assert_eq!(percentile(&ten, 95.0), Some(10.0));
        // p95 helper degrades to 0.0 with no samples.
        assert_eq!(percentile_95(&[]), 0.0);
    }

    #[test]
    fn recorder_collects_samples_and_grades_them() {
        let recorder = PerfRecorder::new();
        for n in 1..=20 {
            recorder.record_open(n as f64);
            recorder.record_type(n as f64 * 0.5);
            recorder.record_frame(16.0 + n as f64 * 0.1);
        }
        recorder.record_cold_start(120.0);

        let snapshot = recorder.snapshot();
        assert_eq!(snapshot.open_count, 20);
        assert_eq!(snapshot.type_count, 20);
        assert_eq!(snapshot.frame_count, 20);
        assert_eq!(snapshot.cold_start_ms, Some(120.0));
        assert_eq!(snapshot.hotkey_to_present_ms, 19.0, "p95 of 1..=20 is 19");
        assert_eq!(snapshot.hotkey_to_visible_ms_p95, 19.0);
        assert_eq!(snapshot.keystroke_to_results_ms, 9.5);
        assert_eq!(snapshot.keystroke_to_results_ms_p95, 9.5);
        assert!(snapshot.qpc_frequency > 0);
        assert!(snapshot.pid == std::process::id());
        assert!(snapshot.frame_p95_ms > 0.0);
    }

    #[test]
    fn recorder_ignores_non_finite_and_negative_samples() {
        let recorder = PerfRecorder::new();
        recorder.record_open(f64::NAN);
        recorder.record_open(f64::INFINITY);
        recorder.record_open(-1.0);
        recorder.record_type(f64::NAN);
        recorder.record_frame(-0.1);
        let snapshot = recorder.snapshot();
        assert_eq!(snapshot.open_count, 0);
        assert_eq!(snapshot.type_count, 0);
        assert_eq!(snapshot.frame_count, 0);
        assert_eq!(snapshot.hotkey_to_present_ms, 0.0);
    }

    #[test]
    fn recorder_reset_clears_every_sample() {
        let recorder = PerfRecorder::new();
        recorder.record_open(1.0);
        recorder.record_cold_start(50.0);
        recorder.reset();
        let snapshot = recorder.snapshot();
        assert_eq!(snapshot.open_count, 0);
        assert_eq!(snapshot.cold_start_ms, None);
    }

    #[test]
    fn global_recorder_is_the_same_instance() {
        assert!(std::ptr::eq(global(), global()));
    }

    fn snapshot_with(latency: f64, private_mb: f64, cold_start_ms: Option<f64>) -> PerfSnapshot {
        PerfSnapshot {
            pid: 1,
            rss_mb: private_mb * 1.2,
            private_mb,
            total_rss_mb: private_mb * 1.2,
            total_private_mb: private_mb,
            processes: vec![],
            hotkey_to_present_ms: latency,
            hotkey_to_visible_ms_p95: latency,
            keystroke_to_results_ms: latency,
            keystroke_to_results_ms_p95: latency,
            open_count: 10,
            type_count: 10,
            cold_start_ms,
            frame_times_ms: vec![16.0],
            frame_count: 1,
            frame_p95_ms: 16.0,
            qpc_frequency: 10_000_000,
            uptime_ms: 100,
        }
    }

    fn tight_budgets() -> PerfBudgets {
        PerfBudgets {
            hotkey_to_visible_ms_p95: 16.0,
            keystroke_to_results_ms_p95_10k: 8.0,
            cold_start_ms: 200.0,
            idle_ram_mb_total: 60.0,
            ..PerfBudgets::default()
        }
    }

    #[test]
    fn budget_evaluation_passes_within_budgets() {
        let snapshot = snapshot_with(2.0, 20.0, Some(90.0));
        let violations = evaluate_budgets(&snapshot, &tight_budgets());
        assert!(violations.is_empty(), "{violations:?}");
    }

    #[test]
    fn budget_evaluation_reports_regressions_with_metric_names() {
        let snapshot = snapshot_with(42.0, 99.0, Some(1_000.0));
        let violations = evaluate_budgets(&snapshot, &tight_budgets());
        let metrics: Vec<&str> = violations.iter().map(|v| v.metric.as_str()).collect();
        assert!(metrics.contains(&"hotkey_to_visible_ms_p95"), "{metrics:?}");
        assert!(
            metrics.contains(&"keystroke_to_results_ms_p95_10k"),
            "{metrics:?}"
        );
        assert!(metrics.contains(&"idle_ram_mb_total"), "{metrics:?}");
        assert!(metrics.contains(&"cold_start_ms"), "{metrics:?}");
        assert_eq!(violations.len(), 4, "{violations:?}");
    }

    #[test]
    fn unmeasured_or_unsampled_budgets_never_fail() {
        // No samples yet: placeholder 0.0 values pass trivially, and budgets
        // the probe cannot measure (indexer, installer, ...) are skipped.
        let mut snapshot = snapshot_with(0.0, 0.0, None);
        snapshot.open_count = 0;
        snapshot.type_count = 0;
        let budgets = PerfBudgets {
            hotkey_to_visible_ms_p95: 0.0,
            keystroke_to_results_ms_p95_10k: 0.0,
            cold_start_ms: 0.0,
            idle_ram_mb_total: 0.0,
            initial_index_1m_files_s: 0.0,
            indexer_ram_mb_1m_files: 0.0,
            installer_mb: 0.0,
            ..PerfBudgets::default()
        };
        // idle RAM is always checked, but 0.0 MB is within any ceiling >= 0.
        assert!(evaluate_budgets(&snapshot, &budgets).is_empty());
    }

    #[test]
    fn live_process_memory_reports_this_process_on_windows() {
        // Only assert the Win32 answer where the cfg can actually compile it.
        #[cfg(windows)]
        {
            let memory = process_memory(std::process::id()).expect("Windows reports own RSS");
            assert_eq!(memory.pid, std::process::id());
            assert!(memory.rss_mb > 0.0, "{memory:?}");
            assert!(memory.private_mb > 0.0, "{memory:?}");
        }
        #[cfg(not(windows))]
        {
            assert!(process_memory(std::process::id()).is_none());
        }
    }
}
