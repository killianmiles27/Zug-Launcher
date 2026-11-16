//! App-side previous-foreground capture, restore-on-hide, and paste sequencing (CORE-06).
//!
//! [`PreviousFocusTracker`] remembers which application had focus before the
//! launcher appeared and returns it when the launcher closes. The flow:
//!
//! 1. At show time, call [`PreviousFocusTracker::capture_before_show`] — it
//!    probes the current foreground through `zug_platform::restore_focus`,
//!    ignoring the launcher's own HWND, `NULL`, and the taskbar window.
//! 2. On close/hide, [`PreviousFocusTracker::restore_on_hide`] parks the
//!    launcher window (`ShowWindow(SW_HIDE)`) and restores the recorded HWND
//!    with `SetForegroundWindow` (plus the `AttachThreadInput` fallback).
//! 3. Paste actions call [`PreviousFocusTracker::paste_to_previous_app`],
//!    which sequences hide → restore previous HWND → inject `Ctrl+V`, so the
//!    keystrokes land in the app the user came from (Raycast parity: paste
//!    actions target the previously focused app). When there is no recorded
//!    target, or the restore failed, the chord is *not* injected — injecting
//!    blind would paste into an arbitrary window.
//!
//! The recorded HWND is consumed by the first restore/paste: it may be gone
//! by the next hide, so the next show re-records it. Every step goes through
//! `zug_platform`, so in lab mode (always dry-run) each step is a
//! [`zug_platform::SideEffect`] in the dry-run log in order, and the unit
//! tests below assert on that ordered sequence. Nothing here installs a
//! hotkey or a hook (AGENTS.md §2.2).

use zug_platform::restore_focus::{self, ForegroundCapture, RestoreCall, RestoreOutcome};
use zug_platform::window_lifecycle::{hide_window, LifecycleCall};

/// Evidence of [`PreviousFocusTracker::restore_on_hide`]: the launcher was
/// parked, then (when a target was recorded) the previous app was restored.
#[derive(Clone, Debug, PartialEq)]
pub struct HideReport {
    /// The `ShowWindow(SW_HIDE)` evidence for the launcher window.
    pub hide: LifecycleCall,
    /// The restore evidence, or `None` when no previous app was recorded.
    pub restore: Option<RestoreOutcome>,
}

/// Evidence of [`PreviousFocusTracker::paste_to_previous_app`], in call
/// order: hide → restore → paste.
#[derive(Clone, Debug, PartialEq)]
pub struct PasteReport {
    /// The `ShowWindow(SW_HIDE)` evidence for the launcher window.
    pub hide: LifecycleCall,
    /// The restore evidence, or `None` when no previous app was recorded.
    pub restore: Option<RestoreOutcome>,
    /// The `SendInput` `Ctrl+V` evidence, or `None` when the chord was
    /// deliberately not injected (no target, or the restore failed).
    pub paste: Option<RestoreCall>,
}

/// Remembers the previous app's HWND across one launcher show/hide cycle.
///
/// `self_hwnd` is the launcher window's own HWND (`HWND as isize`, `0` when
/// undiscovered — headless contexts and unit tests): it is the guard the
/// capture drops. Construct one per window and drive it from the show/close
/// handlers; the recorder is one-shot by design (see the module docs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PreviousFocusTracker {
    self_hwnd: isize,
    previous: Option<isize>,
}

impl PreviousFocusTracker {
    /// A tracker for the launcher window `self_hwnd` with nothing recorded.
    pub fn new(self_hwnd: isize) -> Self {
        Self {
            self_hwnd,
            previous: None,
        }
    }

    /// The launcher window's own HWND (the capture guard).
    pub fn self_hwnd(&self) -> isize {
        self.self_hwnd
    }

    /// The recorded restore target, if any.
    pub fn previous(&self) -> Option<isize> {
        self.previous
    }

    /// Remembers `previous` as the restore target. The launcher's own HWND,
    /// `NULL`, and `None` are ignored (clearing any prior record) — never
    /// restore focus to ourselves.
    pub fn record(&mut self, previous: Option<isize>) {
        self.previous = if restore_focus::should_record_previous(previous, self.self_hwnd) {
            previous
        } else {
            None
        };
    }

    /// Captures the current foreground through the platform probe (immediately
    /// before the launcher shows) and remembers the result as the target.
    ///
    /// Returns the probe evidence, so callers and tests can see both the
    /// captured HWND and the exact `GetForegroundWindow` call that was made.
    pub fn capture_before_show(&mut self) -> ForegroundCapture {
        let capture = restore_focus::record_previous_foreground(self.self_hwnd);
        self.previous = capture.previous;
        capture
    }

    /// Parks the launcher window (`ShowWindow(SW_HIDE)`, never destroyed) and
    /// restores the recorded previous app to the foreground.
    ///
    /// The recorded HWND is consumed whether or not the restore succeeds —
    /// a stale handle must not be restored twice.
    pub fn restore_on_hide(&mut self) -> HideReport {
        let hide = hide_window(self.self_hwnd);
        let restore = self.take_restore();
        HideReport { hide, restore }
    }

    /// The paste sequence: hide → restore previous HWND → inject `Ctrl+V`.
    ///
    /// The chord is injected only when a previous app was recorded *and* the
    /// restore succeeded (or was dry-run-logged); otherwise `paste` is
    /// `None` and no keystroke is sent.
    pub fn paste_to_previous_app(&mut self) -> PasteReport {
        let hide = hide_window(self.self_hwnd);
        let restore = self.take_restore();
        let paste = match &restore {
            Some(outcome) if outcome.restored => Some(restore_focus::inject_paste_chord()),
            _ => None,
        };
        PasteReport {
            hide,
            restore,
            paste,
        }
    }

    /// Consumes the recorded target, restoring it when present.
    fn take_restore(&mut self) -> Option<RestoreOutcome> {
        self.previous
            .take()
            .map(restore_focus::restore_previous_foreground)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zug_platform::restore_focus::paste_chord_inputs;
    use zug_platform::SideEffect;

    // `lab_mode()` is process-wide, so toggling it follows the same pattern
    // as `window_lifecycle::tests` (see `crate::lab::lab_test_guard`).
    fn force_dry_run() -> bool {
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        prior_flag
    }

    fn restore_lab(prior_flag: bool) {
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn record_ignores_self_null_and_clears() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();

        let mut tracker = PreviousFocusTracker::new(0x99);
        assert_eq!(tracker.self_hwnd(), 0x99);
        assert_eq!(tracker.previous(), None);

        tracker.record(Some(0x99));
        assert_eq!(tracker.previous(), None, "never restore to ourselves");
        tracker.record(Some(0));
        assert_eq!(tracker.previous(), None, "never restore to nothing");
        tracker.record(None);
        assert_eq!(tracker.previous(), None);

        tracker.record(Some(0x1234));
        assert_eq!(tracker.previous(), Some(0x1234));
        tracker.record(None);
        assert_eq!(tracker.previous(), None, "recording None clears the target");

        restore_lab(prior);
    }

    #[test]
    fn capture_before_show_remembers_only_a_real_target() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();

        let mut tracker = PreviousFocusTracker::new(0x99);
        // In dry-run the probe must not observe the host's real foreground:
        // the app never claims a window it did not prove.
        let capture = tracker.capture_before_show();
        assert_eq!(capture.previous, None);
        assert_eq!(tracker.previous(), None);
        assert_eq!(
            zug_platform::log().entries(),
            vec![SideEffect::new("GetForegroundWindow", "self=0x99")]
        );

        restore_lab(prior);
    }

    #[test]
    fn restore_on_hide_sequences_hide_then_restore_without_paste() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();

        let mut tracker = PreviousFocusTracker::new(0x99);
        tracker.record(Some(0x1234));
        let report = tracker.restore_on_hide();

        assert_eq!(
            report.hide.effect,
            SideEffect::new("ShowWindow", "hwnd=0x99 cmd=SW_HIDE")
        );
        let restore = report.restore.expect("a target was recorded");
        assert!(restore.restored);
        assert_eq!(restore.calls.len(), 1);
        assert_eq!(
            restore.calls[0].effect,
            SideEffect::new("SetForegroundWindow", "hwnd=0x1234")
        );
        assert_eq!(tracker.previous(), None, "the target is consumed");
        assert_eq!(
            zug_platform::log().entries(),
            vec![
                SideEffect::new("ShowWindow", "hwnd=0x99 cmd=SW_HIDE"),
                SideEffect::new("SetForegroundWindow", "hwnd=0x1234"),
            ],
            "hide before restore, and no paste chord"
        );

        restore_lab(prior);
    }

    #[test]
    fn paste_sequences_hide_restore_then_paste_in_order() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();

        let mut tracker = PreviousFocusTracker::new(0x99);
        tracker.record(Some(0x1234));
        let report = tracker.paste_to_previous_app();

        let restore = report.restore.expect("a target was recorded");
        assert!(restore.restored);
        let paste = report.paste.expect("the restore succeeded, so paste runs");
        assert_eq!(
            paste.effect,
            SideEffect::new(
                "SendInput",
                format!("chord=Ctrl+V inputs={:?}", paste_chord_inputs())
            )
        );
        assert_eq!(tracker.previous(), None, "the target is consumed");
        assert_eq!(
            zug_platform::log().entries(),
            vec![
                SideEffect::new("ShowWindow", "hwnd=0x99 cmd=SW_HIDE"),
                SideEffect::new("SetForegroundWindow", "hwnd=0x1234"),
                SideEffect::new(
                    "SendInput",
                    format!("chord=Ctrl+V inputs={:?}", paste_chord_inputs())
                ),
            ],
            "hide -> restore previous HWND -> inject Ctrl+V, in that order"
        );

        restore_lab(prior);
    }

    #[test]
    fn paste_without_a_previous_app_only_hides() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();

        let mut tracker = PreviousFocusTracker::new(0x99);
        let report = tracker.paste_to_previous_app();

        assert!(report.restore.is_none(), "nothing to restore");
        assert!(
            report.paste.is_none(),
            "no blind paste into an arbitrary window"
        );
        assert_eq!(
            zug_platform::log().entries(),
            vec![SideEffect::new("ShowWindow", "hwnd=0x99 cmd=SW_HIDE")]
        );

        restore_lab(prior);
    }
}
