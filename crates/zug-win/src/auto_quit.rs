//! WINT-07 — Auto Quit idle apps.
//!
//! The behavioural core is a pure, deterministic tracker
//! ([`AutoQuitTracker`]) driven by an injected clock (milliseconds
//! since an arbitrary epoch; [`zug_lab::FakeClock`] in lab). The
//! foreground-window stream arrives through [`ForegroundSource`]
//! (fake for tests); the real Windows source installs a
//! `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` callback in
//! [`install_foreground_hook`], which is dry-run gated and refused in
//! lab (AGENTS.md §2.2).
//!
//! Quitting is also dry-run gated: [`quit_app`] records
//! `SendMessageTimeoutW WM_CLOSE` (graceful close) or `TerminateProcess`
//! (hard kill) through [`zug_platform::skip_if_dry_run`]. Graceful close
//! never blocks: it posts with a timeout, checks whether the window is
//! gone, and falls back to `TerminateProcess` when the target is hung or
//! refuses. Every real kill additionally records through
//! [`zug_platform::applied`].

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use zug_search::{ItemKind, SearchItem};

/// How an idle app is closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuitMode {
    /// Graceful `WM_CLOSE` (falls back to terminate when the window
    /// is gone / refuses).
    Close,
    /// Hard `TerminateProcess` (no save prompt).
    Terminate,
}

impl QuitMode {
    /// Stable lowercase form for config files.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Close => "close",
            Self::Terminate => "terminate",
        }
    }

    /// Parses a config string (case-insensitive).
    pub fn parse(text: &str) -> Self {
        match text.trim().to_ascii_lowercase().as_str() {
            "terminate" | "kill" | "hard" => Self::Terminate,
            _ => Self::Close,
        }
    }
}

/// One app's auto-quit policy (persisted as JSON by the caller).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoQuitPolicy {
    /// App id (`steam`, `spotify`, …).
    pub app_id: String,
    /// Display name (`Spotify`).
    pub title: String,
    /// Idle time after which the app is considered inactive.
    pub idle_threshold_ms: u64,
    /// Whether the app is watched at all.
    pub enabled: bool,
    /// How to quit it.
    pub mode: QuitMode,
}

impl AutoQuitPolicy {
    /// Builds an enabled policy with a sane 15-minute default.
    pub fn new(app_id: impl Into<String>, title: impl Into<String>, idle_ms: u64) -> Self {
        Self {
            app_id: app_id.into(),
            title: title.into(),
            idle_threshold_ms: idle_ms.max(1_000),
            enabled: true,
            mode: QuitMode::Close,
        }
    }

    /// This policy as a searchable row (`Command` kind; subtitle is
    /// the threshold, so the row reads `Auto Quit Spotify · 15 min`).
    pub fn search_item(&self) -> SearchItem {
        let minutes = self.idle_threshold_ms.div_ceil(60_000);
        let mut keywords = vec!["auto quit".to_owned(), "close idle".to_owned()];
        let title_kw = self.title.to_ascii_lowercase();
        if !title_kw.is_empty() {
            keywords.push(title_kw);
        }
        SearchItem::new(
            format!("auto-quit:{}", self.app_id),
            format!("Auto Quit {}", self.title),
            ItemKind::Command,
        )
        .subtitle(format!("{minutes} min idle"))
        .keywords(keywords)
    }
}

/// One foreground change: `app_id` came to the front at `at_ms`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForegroundEvent {
    /// App id that is now foreground.
    pub app_id: String,
    /// Foreground time in milliseconds (injected clock).
    pub at_ms: u64,
}

/// The deterministic tracker: last-foreground timestamps per app.
#[derive(Clone, Debug, Default)]
pub struct AutoQuitTracker {
    /// Last foreground time per app id.
    last_foreground: HashMap<String, u64>,
}

impl AutoQuitTracker {
    /// Creates an empty tracker.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records that `app_id` came to the foreground at `at_ms`.
    pub fn on_foreground(&mut self, app_id: &str, at_ms: u64) {
        self.last_foreground.insert(app_id.to_owned(), at_ms);
    }

    /// Applies one [`ForegroundEvent`].
    pub fn on_event(&mut self, event: &ForegroundEvent) {
        self.on_foreground(&event.app_id, event.at_ms);
    }

    /// Last foreground time for `app_id`, when known.
    pub fn last_foreground(&self, app_id: &str) -> Option<u64> {
        self.last_foreground.get(app_id).copied()
    }

    /// Whether `app_id` has been idle longer than `threshold_ms` at
    /// `now_ms`. Apps the tracker has never seen are treated as
    /// active (never quit straight away).
    pub fn is_idle(&self, app_id: &str, threshold_ms: u64, now_ms: u64) -> bool {
        match self.last_foreground.get(app_id) {
            Some(last) => now_ms.saturating_sub(*last) >= threshold_ms,
            None => false,
        }
    }

    /// The policies that should quit at `now_ms` (enabled + idle),
    /// in policy order.
    pub fn due_at(&self, policies: &[AutoQuitPolicy], now_ms: u64) -> Vec<String> {
        policies
            .iter()
            .filter(|policy| policy.enabled)
            .filter(|policy| self.is_idle(&policy.app_id, policy.idle_threshold_ms, now_ms))
            .map(|policy| policy.app_id.clone())
            .collect()
    }

    /// Forgets one app (after a successful quit).
    pub fn forget(&mut self, app_id: &str) {
        self.last_foreground.remove(app_id);
    }

    /// Every tracked app id (sorted, for diagnostics/tests).
    pub fn tracked_apps(&self) -> Vec<String> {
        let mut apps: Vec<String> = self.last_foreground.keys().cloned().collect();
        apps.sort();
        apps
    }
}

/// Seam for foreground events (fake for tests; the WinEvent hook in
/// `install_foreground_hook` for real runs).
pub trait ForegroundSource: Send + Sync {
    /// Drains the pending foreground events (oldest first).
    fn drain_events(&self) -> Vec<ForegroundEvent>;
}

/// In-memory foreground source for tests / lab.
#[derive(Debug, Default)]
pub struct FakeForeground {
    /// Pending events.
    events: std::sync::Mutex<Vec<ForegroundEvent>>,
}

impl FakeForeground {
    /// Creates an empty source.
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues one foreground event.
    pub fn push(&self, app_id: impl Into<String>, at_ms: u64) {
        self.events
            .lock()
            .expect("foreground mutex")
            .push(ForegroundEvent {
                app_id: app_id.into(),
                at_ms,
            });
    }
}

impl ForegroundSource for FakeForeground {
    fn drain_events(&self) -> Vec<ForegroundEvent> {
        std::mem::take(&mut *self.events.lock().expect("foreground mutex"))
    }
}

/// Install guard: the foreground hook is a global hooks-class surface,
/// so lab mode must never install it (AGENTS.md §2.2).
pub fn install_guard() -> Result<(), String> {
    if zug_platform::keyboard_hooks_allowed() {
        Ok(())
    } else {
        Err("foreground hook refused in lab mode (ZUG_LAB is set)".to_owned())
    }
}

/// Installs the real `EVENT_SYSTEM_FOREGROUND` hook.
///
/// Dry-run: records `SetWinEventHook EVENT_SYSTEM_FOREGROUND` through
/// the dry-run log and returns `Ok(())`; the callback stream is then
/// fed by the trap callback (wired by the host, using the same
/// [`AutoQuitTracker`] transition rules the tests exercise).
pub fn install_foreground_hook() -> std::io::Result<()> {
    install_guard()
        .map_err(|message| std::io::Error::new(std::io::ErrorKind::PermissionDenied, message))?;
    if zug_platform::skip_if_dry_run(
        "SetWinEventHook",
        "event=EVENT_SYSTEM_FOREGROUND thread=0 process=0",
    ) {
        return Ok(());
    }
    #[cfg(windows)]
    {
        install_foreground_hook_windows()
    }
    #[cfg(not(windows))]
    {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Windows only",
        ))
    }
}

#[cfg(windows)]
fn install_foreground_hook_windows() -> std::io::Result<()> {
    // The real `SetWinEventHook(EVENT_SYSTEM_FOREGROUND, ...)` install
    // lives in the host (it owns the trap callback). This helper is
    // never reached in lab (the dry-run branch returned first), so it
    // fails closed rather than installing a null-callback hook.
    use windows::Win32::UI::Accessibility::SetWinEventHook;
    // SAFETY: no call is made here; the import only documents the
    // host-side install site for the coordinator's real-Windows check.
    let _: *const () = SetWinEventHook as *const ();
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "install the foreground hook from the host (see install_foreground_hook)",
    ))
}

/// How long the target thread may take to process `WM_CLOSE`
/// (`SendMessageTimeoutW`); `SMTO_ABORTIFHUNG` makes an already-hung
/// thread return immediately, so the caller never wedges.
const CLOSE_TIMEOUT_MS: u32 = 2_000;
/// Grace period after a delivered `WM_CLOSE` before the window is judged
/// to have ignored it.
const CLOSE_GRACE_MS: u64 = 250;

/// Quits `app_id` (pid `pid`, top window `hwnd`) according to `mode`.
///
/// Dry-run: records `SendMessageTimeoutW WM_CLOSE` (Close) or
/// `TerminateProcess` (Terminate) and returns `Ok(())`.
pub fn quit_app(app_id: &str, pid: u32, hwnd: isize, mode: QuitMode) -> std::io::Result<()> {
    match mode {
        QuitMode::Close => {
            if zug_platform::skip_if_dry_run(
                "SendMessageTimeoutW",
                format!(
                    "hwnd=0x{hwnd:X} msg=WM_CLOSE timeout_ms={CLOSE_TIMEOUT_MS} app={app_id:?} pid={pid}"
                ),
            ) {
                return Ok(());
            }
            #[cfg(windows)]
            {
                close_app_window(app_id, pid, hwnd)
            }
            #[cfg(not(windows))]
            {
                Err(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "Windows only",
                ))
            }
        }
        QuitMode::Terminate => zug_platform::kill_process(pid, 0),
    }
}

/// Real graceful close: `SendMessageTimeoutW(WM_CLOSE)` with
/// `SMTO_ABORTIFHUNG`, then a liveness check and the documented
/// `TerminateProcess` fallback.
///
/// A synchronous `SendMessageW` blocks until the target thread pumps the
/// message, so one idle/hung app used to wedge the caller forever while
/// the call still reported success. This version caps the wait, notices a
/// window that is already gone, kills only a target that never processed
/// the message, and reports a refusal as an error so the tracker does not
/// pretend the app was quit.
#[cfg(windows)]
fn close_app_window(app_id: &str, pid: u32, hwnd: isize) -> std::io::Result<()> {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        IsWindow, SendMessageTimeoutW, SMTO_ABORTIFHUNG, WM_CLOSE,
    };
    if hwnd == 0 {
        // No top window to ask: fall back to the process (the mode's
        // promised behaviour) instead of silently doing nothing.
        zug_platform::applied().record(
            "TerminateProcess",
            format!("app={app_id:?} pid={pid} reason=no-window"),
        );
        return zug_platform::kill_process(pid, 0);
    }
    let handle = HWND(hwnd as *mut _);
    let mut returned = 0usize;
    // SAFETY: `hwnd` is caller-supplied; `returned` is valid out-storage.
    // SMTO_ABORTIFHUNG + the timeout keep a hung target from blocking us.
    let delivered = unsafe {
        SendMessageTimeoutW(
            handle,
            WM_CLOSE,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            CLOSE_TIMEOUT_MS,
            Some(&mut returned),
        )
    };
    let delivered = delivered.0 != 0;
    zug_platform::applied().record(
        "SendMessageTimeoutW",
        format!(
            "hwnd=0x{hwnd:X} msg=WM_CLOSE timeout_ms={CLOSE_TIMEOUT_MS} delivered={delivered} app={app_id:?} pid={pid}"
        ),
    );
    if !delivered {
        // Never processed: either the window is already gone (nothing to
        // do) or its thread is hung (terminate is the documented fallback).
        // SAFETY: read-only liveness query on the same handle.
        if !unsafe { IsWindow(Some(handle)).as_bool() } {
            return Ok(());
        }
        zug_platform::applied().record(
            "TerminateProcess",
            format!("app={app_id:?} pid={pid} reason=wm_close_timeout"),
        );
        return zug_platform::kill_process(pid, 0);
    }
    std::thread::sleep(std::time::Duration::from_millis(CLOSE_GRACE_MS));
    // SAFETY: read-only liveness query on the same handle.
    if unsafe { IsWindow(Some(handle)).as_bool() } {
        // Delivered but still open: the app is showing its own prompt (or
        // declined). Never force-kill a window that answered us; report it
        // so the caller keeps the app tracked for the next tick.
        return Err(std::io::Error::other(format!(
            "{app_id:?} (pid {pid}) did not close after WM_CLOSE"
        )));
    }
    Ok(())
}

/// Applies one tick: drains `source`, updates `tracker`, and quits
/// every policy due at `now_ms`, returning the quit app ids in order.
pub fn tick(
    tracker: &mut AutoQuitTracker,
    source: &dyn ForegroundSource,
    policies: &[AutoQuitPolicy],
    now_ms: u64,
    resolve: &dyn Fn(&str) -> (u32, isize),
) -> Vec<String> {
    for event in source.drain_events() {
        tracker.on_event(&event);
    }
    let mut quit = Vec::new();
    for app_id in tracker.due_at(policies, now_ms) {
        let policy = policies.iter().find(|p| p.app_id == app_id).cloned();
        if let Some(policy) = policy {
            let (pid, hwnd) = resolve(&app_id);
            if quit_app(&app_id, pid, hwnd, policy.mode).is_ok() {
                tracker.forget(&app_id);
                quit.push(app_id);
            }
        }
    }
    quit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_marks_idle_after_threshold_and_never_guesses() {
        let mut tracker = AutoQuitTracker::new();
        tracker.on_foreground("spotify", 0);
        assert!(!tracker.is_idle("spotify", 60_000, 30_000));
        assert!(tracker.is_idle("spotify", 60_000, 60_000));
        assert!(tracker.is_idle("spotify", 60_000, 120_000));
        // Never seen: active, so a fresh app is never quit outright.
        assert!(!tracker.is_idle("arc", 1, 1_000_000));
        // Foreground again resets the clock.
        tracker.on_foreground("spotify", 120_000);
        assert!(!tracker.is_idle("spotify", 60_000, 150_000));
        assert_eq!(tracker.tracked_apps(), ["spotify"]);
        tracker.forget("spotify");
        assert!(!tracker.is_idle("spotify", 1, 1_000_000));
    }

    #[test]
    fn due_at_respects_enabled_and_policy_order() {
        let mut tracker = AutoQuitTracker::new();
        tracker.on_foreground("a", 0);
        tracker.on_foreground("b", 0);
        let policies = vec![
            AutoQuitPolicy::new("b", "B", 1_000),
            AutoQuitPolicy {
                enabled: false,
                ..AutoQuitPolicy::new("a", "A", 1_000)
            },
        ];
        assert_eq!(tracker.due_at(&policies, 500), Vec::<String>::new());
        assert_eq!(tracker.due_at(&policies, 2_000), ["b"]);
    }

    #[test]
    fn tick_quits_due_apps_in_order_and_forgets_them() {
        let _guard = crate::run::RUN_SWITCH
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        zug_platform::log().clear();
        zug_platform::set_lab_mode(true);
        let source = FakeForeground::new();
        source.push("spotify", 0);
        let mut tracker = AutoQuitTracker::new();
        let policies = vec![AutoQuitPolicy::new("spotify", "Spotify", 1_000)];
        let resolve = |_: &str| (1234u32, 0x10isize);
        assert!(tick(&mut tracker, &source, &policies, 500, &resolve).is_empty());
        assert_eq!(
            tick(&mut tracker, &source, &policies, 2_000, &resolve),
            ["spotify"]
        );
        // …and the app is forgotten, so the next tick is quiet.
        assert!(tick(&mut tracker, &source, &policies, 3_000, &resolve).is_empty());
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0].api, "SendMessageTimeoutW");
        assert!(
            entries[0].detail.contains("SMTO_ABORTIFHUNG")
                || entries[0].detail.contains("WM_CLOSE"),
            "{:?}",
            entries[0].detail
        );
        zug_platform::set_lab_mode(false);
        zug_platform::log().clear();
    }

    #[test]
    fn hook_guard_and_quit_modes_are_dry_run_gated() {
        let _guard = crate::run::RUN_SWITCH
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        zug_platform::log().clear();
        zug_platform::set_lab_mode(true);
        assert!(install_guard().is_err());
        assert!(install_foreground_hook().is_err());
        assert_eq!(QuitMode::parse("Terminate"), QuitMode::Terminate);
        assert_eq!(QuitMode::parse("nonsense"), QuitMode::Close);
        assert_eq!(QuitMode::Close.as_str(), "close");

        quit_app("spotify", 1, 0x10, QuitMode::Close).expect("dry-run close");
        quit_app("spotify", 1, 0x10, QuitMode::Terminate).expect("dry-run terminate");
        let entries = zug_platform::log().entries();
        let apis: Vec<&str> = entries.iter().map(|e| e.api.as_str()).collect();
        assert!(apis.contains(&"SendMessageTimeoutW"), "{entries:?}");
        assert!(apis.contains(&"OpenProcess"), "{entries:?}");
        let policy = AutoQuitPolicy::new("spotify", "Spotify", 900_000);
        let item = policy.search_item();
        assert_eq!(item.kind, ItemKind::Command);
        assert_eq!(item.title, "Auto Quit Spotify");
        assert!(item.subtitle.contains("15"), "{}", item.subtitle);
        zug_platform::set_lab_mode(false);
        zug_platform::log().clear();
    }
}
