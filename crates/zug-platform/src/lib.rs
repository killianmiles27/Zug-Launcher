//! `zug-platform` — thin safe wrappers over Win32 (hooks, clipboard, input, DWM).
//!
//! **Bootstrap stub.** The only contract implemented here is the dry-run rule
//! from AGENTS.md §2.4 / LAB-09: every side effect added by later features must
//! ask [`skip_if_dry_run`] first and record its intent through [`DryRunLog`].
//! The Win32 wrappers themselves (with `windows-rs`) land with CORE-*/LAB-*.

use std::fmt;
use std::sync::{Mutex, OnceLock};

/// Environment variable that forces dry-run mode (`ZUG_DRY_RUN=1`).
pub const DRY_RUN_ENV: &str = "ZUG_DRY_RUN";
/// Environment variable that starts a lab instance; lab is always dry-run.
pub const LAB_ENV: &str = "ZUG_LAB";

/// One intended side effect, recorded verbatim so lab scenarios can assert on
/// the exact Win32 call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideEffect {
    /// API or command, e.g. `SetWindowPos` or `taskkill`.
    pub api: String,
    /// Exact arguments/intent, in the shape the real call would use.
    pub detail: String,
}

impl SideEffect {
    pub fn new(api: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            api: api.into(),
            detail: detail.into(),
        }
    }
}

impl fmt::Display for SideEffect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.api, self.detail)
    }
}

/// Whether side effects must be logged instead of executed.
///
/// `ZUG_DRY_RUN=1` always wins, and lab mode (`ZUG_LAB` set) is always dry-run.
pub fn dry_run_enabled() -> bool {
    let dry_run = std::env::var(DRY_RUN_ENV).ok();
    let lab = std::env::var_os(LAB_ENV).is_some_and(|value| !value.is_empty());
    dry_run_from_env(dry_run.as_deref(), lab)
}

/// Pure form of [`dry_run_enabled`], so the rule can be unit-tested without
/// mutating process-wide environment variables.
pub fn dry_run_from_env(dry_run: Option<&str>, lab: bool) -> bool {
    lab || dry_run.is_some_and(|value| {
        value == "1" || value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("yes")
    })
}

/// Thread-safe in-memory log of side effects that were suppressed.
///
/// In a real lab run this is the buffer `zugctl log --since` reads; in tests it
/// is the assertion surface for dry-run behaviour.
#[derive(Debug, Default)]
pub struct DryRunLog {
    entries: Mutex<Vec<SideEffect>>,
}

impl DryRunLog {
    pub const fn new() -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
        }
    }

    /// Appends one suppressed side effect.
    pub fn record(&self, effect: SideEffect) {
        self.entries
            .lock()
            .expect("dry-run log mutex poisoned")
            .push(effect);
    }

    /// Convenience form of [`DryRunLog::record`].
    pub fn record_intent(&self, api: impl Into<String>, detail: impl Into<String>) {
        self.record(SideEffect::new(api, detail));
    }

    /// Snapshot of everything recorded so far, in order.
    pub fn entries(&self) -> Vec<SideEffect> {
        self.entries
            .lock()
            .expect("dry-run log mutex poisoned")
            .clone()
    }

    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .expect("dry-run log mutex poisoned")
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries
            .lock()
            .expect("dry-run log mutex poisoned")
            .is_empty()
    }

    /// Removes and returns all entries (used at the start of a lab step).
    pub fn take(&self) -> Vec<SideEffect> {
        std::mem::take(&mut *self.entries.lock().expect("dry-run log mutex poisoned"))
    }

    pub fn clear(&self) {
        self.entries
            .lock()
            .expect("dry-run log mutex poisoned")
            .clear();
    }
}

/// The process-wide dry-run log.
pub fn log() -> &'static DryRunLog {
    static LOG: OnceLock<DryRunLog> = OnceLock::new();
    LOG.get_or_init(DryRunLog::new)
}

/// Records `api`/`detail` when dry-running and tells the caller to skip the
/// real call. When not dry-running it returns `false` and records nothing.
pub fn skip_if_dry_run(api: impl Into<String>, detail: impl Into<String>) -> bool {
    if dry_run_enabled() {
        log().record_intent(api, detail);
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dry_run_env_rules() {
        assert!(!dry_run_from_env(None, false));
        assert!(!dry_run_from_env(Some("0"), false));
        assert!(!dry_run_from_env(Some("no"), false));
        assert!(dry_run_from_env(Some("1"), false));
        assert!(dry_run_from_env(Some("true"), false));
        assert!(dry_run_from_env(Some("YES"), false));
        assert!(dry_run_from_env(None, true), "lab is always dry-run");
        assert!(
            dry_run_from_env(Some("0"), true),
            "lab overrides ZUG_DRY_RUN"
        );
    }

    #[test]
    fn log_records_in_order_and_can_be_taken() {
        let log = DryRunLog::new();
        assert!(log.is_empty());
        log.record_intent("SetWindowPos", "hwnd=0x1 x=10 y=20");
        log.record(SideEffect::new("SendInput", "VK_HDR down"));
        assert_eq!(log.len(), 2);
        assert_eq!(
            log.entries(),
            vec![
                SideEffect::new("SetWindowPos", "hwnd=0x1 x=10 y=20"),
                SideEffect::new("SendInput", "VK_HDR down"),
            ]
        );

        let taken = log.take();
        assert_eq!(taken.len(), 2);
        assert!(log.is_empty(), "take drains the log");

        log.record_intent("taskkill", "/IM notepad.exe");
        log.clear();
        assert!(log.is_empty(), "clear drains the log");
    }

    #[test]
    fn side_effect_display_is_the_assertion_line() {
        let effect = SideEffect::new("SetWindowPos", "hwnd=0x1 show=1");
        assert_eq!(effect.to_string(), "SetWindowPos hwnd=0x1 show=1");
    }

    #[test]
    fn process_log_is_shared() {
        log().clear();
        log().record_intent("MoveWindow", "hwnd=0x2 x=0 y=0");
        assert_eq!(log().len(), 1);
        log().clear();
        assert!(log().is_empty());
    }
}
