//! CORE-20 — extension/AI child crash recovery & watchdog.
//!
//! Extensions and AI run in child processes (no WebView in the core
//! path); the host supervises them so a crash restarts them without
//! ever blocking the hotkey thread. Two layers:
//!
//! * **Platform** ([`zug_platform::watchdog`]): the Win32 Job Object
//!   (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) that kills assigned children
//!   when the host dies. This module never creates a job or assigns a
//!   process directly — [`attach_job`]/[`assign_child`] delegate, and
//!   lab/dry-run records the intent with a fake handle.
//! * **App** (this module): [`ChildWatchdog`] is the restart/backoff
//!   state machine — `Stopped -> Starting -> Running`, with
//!   `Running -> BackingOff -> Starting` on a crash, `BackingOff ->
//!   Failed` when the restart budget runs out, and `Running ->
//!   Stopped` on a clean exit. [`backoff_ms`] is exponential
//!   (500/1000/2000/4000/8000 ms, capped at 30 s). [`WatchdogManager`]
//!   ticks both children and reports which restarts are due, so the
//!   caller spawns asynchronously and the hotkey thread never waits.
//!
//! Time is virtual throughout: every transition takes an explicit
//! `now_ms` (lab feeds `FakeClock::elapsed_ms`), so crash/restart
//! sequences replay deterministically.

use zug_platform::watchdog as platform_watchdog;

// ── Policy ──

/// Restart budget before [`ChildState::Failed`] (`5` crashes).
pub const DEFAULT_MAX_RESTARTS: u32 = 5;
/// First backoff delay, ms.
pub const BASE_BACKOFF_MS: u64 = 500;
/// Backoff cap, ms (30 s).
pub const MAX_BACKOFF_MS: u64 = 30_000;

/// Backoff after `attempt` crashes (`attempt` is the 0-based count of
/// previous restarts): `base * 2^attempt`, capped at [`MAX_BACKOFF_MS`].
/// Saturating — huge attempts stay at the cap instead of overflowing.
pub fn backoff_ms(attempt: u32) -> u64 {
    // 2^attempt with saturation; attempts beyond 5 already exceed the
    // cap at base 500, so the shift saturates immediately.
    let multiplier = 1_u64.checked_shl(attempt).unwrap_or(u64::MAX);
    BASE_BACKOFF_MS
        .saturating_mul(multiplier)
        .min(MAX_BACKOFF_MS)
}

/// Backoff after `attempt` crashes under `max_backoff_ms`.
pub fn backoff_ms_capped(attempt: u32, max_backoff_ms: u64) -> u64 {
    backoff_ms(attempt).min(max_backoff_ms)
}

// ── Children ──

/// Which child host is being supervised.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChildKind {
    /// Extension host process.
    Extensions,
    /// AI provider process.
    Ai,
}

impl ChildKind {
    /// Stable label (`extensions`, `ai`).
    pub fn label(self) -> &'static str {
        match self {
            Self::Extensions => "extensions",
            Self::Ai => "ai",
        }
    }
}

/// Lifecycle of one child host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChildState {
    /// Not running; [`ChildWatchdog::start`] moves to `Starting`.
    #[default]
    Stopped,
    /// Spawn in flight; [`ChildWatchdog::mark_started`] moves to `Running`.
    Starting,
    /// Healthy and serving.
    Running,
    /// Crashed; waiting out the backoff window ([`ChildWatchdog::tick`]
    /// moves to `Starting` once the deadline passes).
    BackingOff,
    /// Restart budget exhausted; stays until [`ChildWatchdog::reset`].
    Failed,
}

impl ChildState {
    /// `true` when the child is (or should become) live.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Running)
    }

    /// `true` when a restart is due (backing off or failed — failed
    /// needs a manual reset, backing off needs a tick).
    pub fn needs_attention(self) -> bool {
        matches!(self, Self::BackingOff | Self::Failed)
    }
}

/// Watchdog policy for one child.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchdogConfig {
    /// Restart budget before `Failed`.
    pub max_restarts: u32,
    /// First backoff, ms.
    pub base_backoff_ms: u64,
    /// Backoff cap, ms.
    pub max_backoff_ms: u64,
}

impl Default for WatchdogConfig {
    fn default() -> Self {
        Self {
            max_restarts: DEFAULT_MAX_RESTARTS,
            base_backoff_ms: BASE_BACKOFF_MS,
            max_backoff_ms: MAX_BACKOFF_MS,
        }
    }
}

impl WatchdogConfig {
    /// Backoff after `attempt` crashes under this policy.
    pub fn backoff(&self, attempt: u32) -> u64 {
        self.base_backoff_ms
            .saturating_mul(1_u64.checked_shl(attempt).unwrap_or(u64::MAX))
            .min(self.max_backoff_ms)
    }
}

/// One child's crash-recovery state machine. Pure data + explicit
/// `now_ms` — no threads, no waits; the hotkey thread never blocks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildWatchdog {
    kind: ChildKind,
    state: ChildState,
    restart_count: u32,
    next_restart_ms: Option<u64>,
    last_crash_ms: Option<u64>,
    config: WatchdogConfig,
    job_handle: isize,
}

impl ChildWatchdog {
    /// A stopped watchdog for `kind` with the default policy.
    pub fn new(kind: ChildKind) -> Self {
        Self::with_config(kind, WatchdogConfig::default())
    }

    /// A stopped watchdog with an explicit policy.
    pub fn with_config(kind: ChildKind, config: WatchdogConfig) -> Self {
        Self {
            kind,
            state: ChildState::Stopped,
            restart_count: 0,
            next_restart_ms: None,
            last_crash_ms: None,
            config,
            job_handle: 0,
        }
    }

    /// Which child this supervises.
    pub fn kind(&self) -> ChildKind {
        self.kind
    }

    /// Current state.
    pub fn state(&self) -> ChildState {
        self.state
    }

    /// Crashes counted so far.
    pub fn restart_count(&self) -> u32 {
        self.restart_count
    }

    /// Absolute virtual deadline of the running backoff, if any.
    pub fn next_restart_ms(&self) -> Option<u64> {
        self.next_restart_ms
    }

    /// Virtual time of the most recent crash, if any.
    pub fn last_crash_ms(&self) -> Option<u64> {
        self.last_crash_ms
    }

    /// The watchdog policy.
    pub fn config(&self) -> &WatchdogConfig {
        &self.config
    }

    /// Attached Job Object handle (`0` = no job attached).
    pub fn job_handle(&self) -> isize {
        self.job_handle
    }

    /// Starts the child (`Stopped -> Starting`). Returns `false` from
    /// any other state (already running, backing off, failed).
    pub fn start(&mut self, _now_ms: u64) -> bool {
        if self.state != ChildState::Stopped {
            return false;
        }
        self.state = ChildState::Starting;
        true
    }

    /// The spawn finished (`Starting -> Running`). Returns `false`
    /// unless `Starting` (a late start after a clean exit is a no-op).
    pub fn mark_started(&mut self, _now_ms: u64) -> bool {
        if self.state != ChildState::Starting {
            return false;
        }
        self.state = ChildState::Running;
        self.next_restart_ms = None;
        true
    }

    /// The child crashed at `now_ms`.
    ///
    /// From `Running` or `Starting`: counts the crash and either arms a
    /// backoff (`BackingOff`, deadline `now_ms + backoff(restart_count)`)
    /// or, when the budget is exhausted, moves to `Failed`. Returns
    /// `true` when a restart was scheduled. From any other state (or
    /// when already failed) this is a no-op returning `false`.
    pub fn mark_crashed(&mut self, now_ms: u64) -> bool {
        if !matches!(self.state, ChildState::Running | ChildState::Starting) {
            return false;
        }
        self.last_crash_ms = Some(now_ms);
        if self.restart_count >= self.config.max_restarts {
            self.state = ChildState::Failed;
            self.next_restart_ms = None;
            return false;
        }
        let delay = self.config.backoff(self.restart_count);
        self.restart_count = self.restart_count.saturating_add(1);
        self.state = ChildState::BackingOff;
        self.next_restart_ms = Some(now_ms.saturating_add(delay));
        true
    }

    /// The child exited cleanly at `now_ms` (`Running -> Stopped`). No
    /// restart is scheduled; the crash budget is preserved. No-op from
    /// other states.
    pub fn mark_exited_cleanly(&mut self, _now_ms: u64) -> bool {
        if self.state != ChildState::Running {
            return false;
        }
        self.state = ChildState::Stopped;
        self.next_restart_ms = None;
        true
    }

    /// Advances the backoff at `now_ms`: `BackingOff` past its deadline
    /// moves to `Starting` and returns `true` (the caller spawns now,
    /// asynchronously). Tick before the deadline is a no-op.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        if self.state != ChildState::BackingOff {
            return false;
        }
        let Some(deadline) = self.next_restart_ms else {
            return false;
        };
        if now_ms < deadline {
            return false;
        }
        self.state = ChildState::Starting;
        self.next_restart_ms = None;
        true
    }

    /// Whether a restart is due at `now_ms` without advancing state.
    pub fn should_restart(&self, now_ms: u64) -> bool {
        self.state == ChildState::BackingOff
            && self
                .next_restart_ms
                .is_some_and(|deadline| now_ms >= deadline)
    }

    /// Clears `Failed` back to `Stopped` and resets the budget. No-op
    /// from other states.
    pub fn reset(&mut self) -> bool {
        if self.state != ChildState::Failed {
            return false;
        }
        self.state = ChildState::Stopped;
        self.restart_count = 0;
        self.next_restart_ms = None;
        self.last_crash_ms = None;
        true
    }

    /// Clears the crash budget without changing state (manual "try
    /// again" from `BackingOff`/`Failed` also clears the failure).
    pub fn clear_budget(&mut self) {
        self.restart_count = 0;
    }

    /// Attaches a Job Object handle created by [`create_job`].
    pub fn set_job_handle(&mut self, job_handle: isize) {
        self.job_handle = job_handle;
    }
}

// ── Manager ──

/// Supervises both child hosts. `tick` reports which restarts are due
/// so the caller spawns asynchronously (the hotkey thread never waits).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchdogManager {
    /// Extension host watchdog.
    pub extensions: ChildWatchdog,
    /// AI host watchdog.
    pub ai: ChildWatchdog,
}

impl WatchdogManager {
    /// Both children stopped with the default policy.
    pub fn new() -> Self {
        Self {
            extensions: ChildWatchdog::new(ChildKind::Extensions),
            ai: ChildWatchdog::new(ChildKind::Ai),
        }
    }

    /// Which children are due a restart at `now_ms` (without advancing).
    pub fn due_at(&self, now_ms: u64) -> (bool, bool) {
        (
            self.extensions.should_restart(now_ms),
            self.ai.should_restart(now_ms),
        )
    }

    /// Ticks both children; returns which restarts became due
    /// (`(extensions, ai)`).
    pub fn tick(&mut self, now_ms: u64) -> (bool, bool) {
        let extensions = self.extensions.tick(now_ms);
        let ai = self.ai.tick(now_ms);
        (extensions, ai)
    }

    /// `true` when either child is failed (needs manual reset).
    pub fn any_failed(&self) -> bool {
        self.extensions.state() == ChildState::Failed || self.ai.state() == ChildState::Failed
    }
}

impl Default for WatchdogManager {
    fn default() -> Self {
        Self::new()
    }
}

// ── Platform wiring ──

/// Outcome of [`create_job`] (the platform evidence).
pub type JobOutcome = platform_watchdog::JobOutcome;

/// Creates the kill-on-close Job Object. Dry-run returns a fake
/// handle; a real run calls `CreateJobObjectW`.
pub fn create_job() -> JobOutcome {
    platform_watchdog::create_kill_job()
}

/// Attaches a job handle and creates the outcome (convenience for the
/// startup path: `let job = create_job(); watchdog.set_job_handle(job.handle)`).
pub fn attach_job(watchdog: &mut ChildWatchdog) -> JobOutcome {
    let outcome = create_job();
    watchdog.set_job_handle(outcome.handle);
    outcome
}

/// Assigns `pid` to `job` (`OpenProcess` + assign + close). Dry-run
/// records the intent without touching a real child.
pub fn assign_child(job: isize, pid: u32) -> platform_watchdog::JobCall {
    platform_watchdog::assign_pid(job, pid)
}

/// Closes the job (all assigned children are killed by the OS).
pub fn close_job(job: isize) -> platform_watchdog::JobCall {
    platform_watchdog::close_job(job)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use zug_lab::FakeClock;

    #[test]
    fn policy_constants_match_the_spec_defaults() {
        assert_eq!(DEFAULT_MAX_RESTARTS, 5);
        assert_eq!(BASE_BACKOFF_MS, 500);
        assert_eq!(MAX_BACKOFF_MS, 30_000);
        let config = WatchdogConfig::default();
        assert_eq!(config.max_restarts, 5);
        assert_eq!(config.base_backoff_ms, 500);
        assert_eq!(config.max_backoff_ms, 30_000);
    }

    #[test]
    fn backoff_is_exponential_and_capped() {
        assert_eq!(backoff_ms(0), 500);
        assert_eq!(backoff_ms(1), 1_000);
        assert_eq!(backoff_ms(2), 2_000);
        assert_eq!(backoff_ms(3), 4_000);
        assert_eq!(backoff_ms(4), 8_000);
        assert_eq!(backoff_ms(5), 16_000);
        assert_eq!(backoff_ms(6), 30_000, "capped at 30 s");
        assert_eq!(backoff_ms(100), 30_000, "saturates instead of overflowing");
        assert_eq!(backoff_ms(u32::MAX), 30_000);
        assert_eq!(backoff_ms_capped(0, 100), 100, "custom cap wins");
        assert_eq!(WatchdogConfig::default().backoff(2), 2_000);
        for attempt in 0..10 {
            assert!(backoff_ms(attempt) <= MAX_BACKOFF_MS);
        }
    }

    #[test]
    fn lifecycle_start_run_crash_backoff_restart() {
        let mut wd = ChildWatchdog::new(ChildKind::Extensions);
        assert_eq!(wd.kind(), ChildKind::Extensions);
        assert_eq!(wd.state(), ChildState::Stopped);
        assert_eq!(wd.job_handle(), 0);

        assert!(wd.start(0));
        assert_eq!(wd.state(), ChildState::Starting);
        assert!(!wd.start(0), "double start is a no-op");
        assert!(wd.mark_started(10));
        assert_eq!(wd.state(), ChildState::Running);
        assert!(wd.state().is_active());

        // Crash at 1000: backoff 500 -> deadline 1500.
        assert!(wd.mark_crashed(1_000));
        assert_eq!(wd.state(), ChildState::BackingOff);
        assert_eq!(wd.restart_count(), 1);
        assert_eq!(wd.last_crash_ms(), Some(1_000));
        assert_eq!(wd.next_restart_ms(), Some(1_500));
        assert!(wd.state().needs_attention());

        assert!(!wd.should_restart(1_499));
        assert!(!wd.tick(1_499), "before the deadline: no restart");
        assert_eq!(wd.state(), ChildState::BackingOff);
        assert!(wd.should_restart(1_500));
        assert!(wd.tick(1_500));
        assert_eq!(wd.state(), ChildState::Starting);
        assert_eq!(wd.next_restart_ms(), None);

        assert!(wd.mark_started(1_600));
        assert_eq!(wd.state(), ChildState::Running);
        assert_eq!(wd.restart_count(), 1, "crash count survives a restart");
    }

    #[test]
    fn budget_exhaustion_fails_and_reset_clears() {
        let mut wd = ChildWatchdog::new(ChildKind::Ai);
        assert_eq!(wd.kind(), ChildKind::Ai);
        // Five restarts scheduled; the sixth crash fails.
        for crash in 0..DEFAULT_MAX_RESTARTS {
            if wd.state() == ChildState::Stopped {
                assert!(wd.start(0), "start {crash}");
            }
            assert!(wd.mark_started(0));
            assert!(wd.mark_crashed(1_000), "crash {crash} schedules");
            assert_eq!(wd.state(), ChildState::BackingOff);
            let deadline = wd.next_restart_ms().expect("deadline armed");
            assert!(wd.tick(deadline));
        }
        assert_eq!(wd.restart_count(), 5);
        // Running again; the next crash exhausts the budget.
        assert!(wd.mark_started(9_000));
        assert!(!wd.mark_crashed(10_000), "budget exhausted: no restart");
        assert_eq!(wd.state(), ChildState::Failed);
        assert!(!wd.should_restart(99_999), "failed never auto-restarts");
        assert!(!wd.tick(99_999));

        assert!(wd.reset());
        assert_eq!(wd.state(), ChildState::Stopped);
        assert_eq!(wd.restart_count(), 0);
        assert_eq!(wd.next_restart_ms(), None);
        assert_eq!(wd.last_crash_ms(), None);
        assert!(!wd.reset(), "reset only from Failed");
    }

    #[test]
    fn clean_exit_stops_without_a_restart() {
        let mut wd = ChildWatchdog::new(ChildKind::Extensions);
        assert!(!wd.mark_exited_cleanly(0), "stopped cannot exit cleanly");
        assert!(wd.start(0));
        assert!(wd.mark_started(0));
        assert!(wd.mark_crashed(100));
        // Clean exit is only from Running.
        assert!(
            !wd.mark_exited_cleanly(100),
            "backing off cannot exit cleanly"
        );
        assert!(wd.tick(600));
        assert!(wd.mark_started(600));
        assert!(wd.mark_exited_cleanly(700));
        assert_eq!(wd.state(), ChildState::Stopped);
        assert_eq!(wd.next_restart_ms(), None);
        assert!(!wd.should_restart(10_000));
        // Stopped rows never back off.
        assert!(!wd.mark_crashed(800), "stopped crash is a no-op");
    }

    #[test]
    fn invalid_transitions_are_no_ops() {
        let mut wd = ChildWatchdog::new(ChildKind::Extensions);
        assert!(!wd.mark_started(0), "Stopped cannot mark started");
        assert!(!wd.mark_crashed(0), "Stopped cannot crash");
        assert!(!wd.tick(0), "Stopped has nothing to tick");
        assert_eq!(wd.state(), ChildState::Stopped);
        assert_eq!(wd.restart_count(), 0);

        // From Starting a crash still backs off.
        assert!(wd.start(0));
        assert!(wd.mark_crashed(50));
        assert_eq!(wd.state(), ChildState::BackingOff);

        wd.set_job_handle(0x1234);
        assert_eq!(wd.job_handle(), 0x1234);
        wd.clear_budget();
        assert_eq!(wd.restart_count(), 0);
    }

    #[test]
    fn manager_ticks_both_children_independently() {
        let mut manager = WatchdogManager::new();
        assert!(!manager.any_failed());
        assert_eq!(manager.due_at(0), (false, false));
        assert_eq!(manager.tick(0), (false, false));

        manager.extensions.start(0);
        manager.extensions.mark_started(0);
        manager.extensions.mark_crashed(1_000); // deadline 1500
        manager.ai.start(0);
        manager.ai.mark_started(0);
        manager.ai.mark_crashed(1_100); // deadline 1600

        assert_eq!(manager.due_at(1_500), (true, false));
        assert_eq!(manager.tick(1_500), (true, false));
        assert_eq!(manager.extensions.state(), ChildState::Starting);
        assert_eq!(manager.ai.state(), ChildState::BackingOff);
        assert_eq!(manager.tick(1_600), (false, true));
        assert_eq!(manager.ai.state(), ChildState::Starting);
    }

    #[test]
    fn fake_clock_drives_crash_restarts_deterministically() {
        let clock = FakeClock::new();
        let mut wd = ChildWatchdog::new(ChildKind::Extensions);
        assert!(wd.start(clock.elapsed_ms()));
        assert!(wd.mark_started(clock.elapsed_ms()));

        clock.advance(Duration::from_millis(1_000));
        assert!(wd.mark_crashed(clock.elapsed_ms()));
        assert_eq!(wd.next_restart_ms(), Some(1_500));
        assert!(!wd.should_restart(clock.elapsed_ms()));

        clock.advance(Duration::from_millis(499));
        assert_eq!(clock.elapsed_ms(), 1_499);
        assert!(!wd.tick(clock.elapsed_ms()));
        clock.advance(Duration::from_millis(1));
        assert_eq!(clock.elapsed_ms(), 1_500);
        assert!(wd.tick(clock.elapsed_ms()));
        assert_eq!(wd.state(), ChildState::Starting);
        // Second crash backs off longer (1000 ms).
        assert!(wd.mark_started(clock.elapsed_ms()));
        assert!(wd.mark_crashed(clock.elapsed_ms()));
        assert_eq!(wd.next_restart_ms(), Some(2_500));
        assert_eq!(clock.frames_for(Duration::from_millis(BASE_BACKOFF_MS)), 32);
    }
}
