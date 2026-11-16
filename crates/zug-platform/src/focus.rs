//! CORE-05 — hide on focus loss (`WM_ACTIVATE` / `WM_ACTIVATEAPP`).
//!
//! Three layers, deliberately separable like [`crate::hotkey`] and
//! [`crate::window_lifecycle`]:
//!
//! 1. **Pure classification** ([`FocusEvent`], [`classify_message`] and
//!    friends): the raw Win32 message numbers and `wParam` low words are
//!    mirrored as constants ([`WM_ACTIVATE`], [`WM_ACTIVATEAPP`],
//!    [`WA_INACTIVE`], [`WA_ACTIVE`], [`WA_CLICKACTIVE`]) so the mapping
//!    can be unit-tested on every host without a window. No Win32, no
//!    threads.
//! 2. **Ownership tracking** ([`FocusTracker`]): the launcher HWND plus
//!    pinned (detached AI chat / notes) child HWNDs of the *same* process
//!    are "own" windows. A deactivation whose new foreground window is an
//!    own window is an internal focus move and must not hide the launcher;
//!    any other foreground window is an external deactivation and must.
//! 3. **Dry-run wrapper** ([`hide_on_focus_loss`]): `ShowWindow(SW_HIDE)`
//!    through [`crate::skip_if_dry_run`] + [`crate::applied`], exactly like
//!    [`crate::window_lifecycle::hide_window`]. Lab mode (always dry-run)
//!    records the intent; a real run calls `ShowWindow` and records the
//!    applied call. Returns [`crate::window_lifecycle::LifecycleCall`]
//!    evidence so callers can assert on the exact effect.
//!
//! Lab windows are created with `WS_EX_NOACTIVATE` and never gain focus, so
//! `WM_ACTIVATE`/`WM_ACTIVATEAPP` never fire in lab mode (AGENTS.md §2.2).
//! The lab scenario therefore proves the shell side; the classification
//! and hide paths are covered by the unit tests in this module and in
//! `zug-app`'s `focus` policy.

use std::collections::BTreeSet;

use crate::window_lifecycle::{LifecycleCall, LifecycleMode};
use crate::{applied, skip_if_dry_run, SideEffect};

// ── Win32 constants (mirrors `windows::Win32::UI::WindowsAndMessaging`) ──
//
// Kept available on every host so tests can assert on the bit patterns,
// exactly like `crate::hotkey` mirrors the virtual-key codes and
// `crate::glass` mirrors the DWM attributes.

/// `WM_ACTIVATE`: the window activated state changed (`wParam` low word is
/// one of [`WA_INACTIVE`] / [`WA_ACTIVE`] / [`WA_CLICKACTIVE`]).
pub const WM_ACTIVATE: u32 = 0x0006;
/// `WM_ACTIVATEAPP`: the thread/worker activated state changed (`wParam`
/// non-zero means the application is being activated).
pub const WM_ACTIVATEAPP: u32 = 0x001C;

/// `WA_INACTIVE`: the window is being deactivated.
pub const WA_INACTIVE: u16 = 0;
/// `WA_ACTIVE`: the window is being activated via the keyboard.
pub const WA_ACTIVE: u16 = 1;
/// `WA_CLICKACTIVE`: the window is being activated by mouse click.
pub const WA_CLICKACTIVE: u16 = 2;

// ── Activation state ──

/// One decoded `WM_ACTIVATE` `wParam` low word.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActivationState {
    /// `WA_INACTIVE` (0): window is losing activation.
    Inactive,
    /// `WA_ACTIVE` (1): window is gaining activation by keyboard.
    Active,
    /// `WA_CLICKACTIVE` (2): window is gaining activation by mouse click.
    ClickActive,
    /// Any other `wParam` low word (future Win32 value).
    Unknown(u16),
}

impl ActivationState {
    /// Decodes the `WM_ACTIVATE` `wParam`: only the low word carries the
    /// `WA_*` value (the high word is unused), so high bits never flip the
    /// classification.
    pub fn from_wparam(wparam: usize) -> Self {
        Self::from_low_word((wparam & 0xFFFF) as u16)
    }

    /// Decodes an explicit `WA_*` low word.
    pub fn from_low_word(low: u16) -> Self {
        match low {
            WA_INACTIVE => Self::Inactive,
            WA_ACTIVE => Self::Active,
            WA_CLICKACTIVE => Self::ClickActive,
            other => Self::Unknown(other),
        }
    }

    /// `true` when the window is gaining activation (either kind).
    pub fn is_activated(self) -> bool {
        matches!(self, Self::Active | Self::ClickActive)
    }

    /// `true` when the window is losing activation.
    pub fn is_deactivated(self) -> bool {
        matches!(self, Self::Inactive)
    }
}

// ── Focus events ──

/// One classified activation message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FocusEvent {
    /// `WM_ACTIVATE` / `WA_ACTIVE`: keyboard activation.
    Activated,
    /// `WM_ACTIVATE` / `WA_CLICKACTIVE`: mouse activation.
    ClickActivated,
    /// `WM_ACTIVATE` / `WA_INACTIVE`: window is losing activation.
    Deactivated,
    /// `WM_ACTIVATEAPP` with non-zero `wParam`: application activated.
    AppActivated,
    /// `WM_ACTIVATEAPP` with zero `wParam`: application deactivated.
    AppDeactivated,
    /// Any other message, or an unknown `WA_*` low word: no focus change.
    Ignored,
}

impl FocusEvent {
    /// `true` for [`FocusEvent::Deactivated`] and
    /// [`FocusEvent::AppDeactivated`] — the hide candidates.
    pub fn is_deactivation(self) -> bool {
        matches!(self, Self::Deactivated | Self::AppDeactivated)
    }

    /// `true` for the three activation events (keyboard, mouse, whole-app).
    pub fn is_activation(self) -> bool {
        matches!(
            self,
            Self::Activated | Self::ClickActivated | Self::AppActivated
        )
    }

    /// `true` when the event carries no focus change.
    pub fn is_ignored(self) -> bool {
        matches!(self, Self::Ignored)
    }
}

/// Classifies a `WM_ACTIVATE` `wParam`.
pub fn classify_activate_wparam(wparam: usize) -> FocusEvent {
    match ActivationState::from_wparam(wparam) {
        ActivationState::Active => FocusEvent::Activated,
        ActivationState::ClickActive => FocusEvent::ClickActivated,
        ActivationState::Inactive => FocusEvent::Deactivated,
        ActivationState::Unknown(_) => FocusEvent::Ignored,
    }
}

/// Classifies a `WM_ACTIVATEAPP` `wParam` (`BOOL`): non-zero activates.
pub fn classify_activate_app_wparam(wparam: usize) -> FocusEvent {
    if wparam != 0 {
        FocusEvent::AppActivated
    } else {
        FocusEvent::AppDeactivated
    }
}

/// Classifies one raw Win32 message (`msg` + `wParam`) as a [`FocusEvent`].
/// Messages other than [`WM_ACTIVATE`] / [`WM_ACTIVATEAPP`] (and unknown
/// `WA_*` low words) yield [`FocusEvent::Ignored`].
pub fn classify_message(msg: u32, wparam: usize) -> FocusEvent {
    match msg {
        WM_ACTIVATE => classify_activate_wparam(wparam),
        WM_ACTIVATEAPP => classify_activate_app_wparam(wparam),
        _ => FocusEvent::Ignored,
    }
}

// ── Ownership tracking (pinned child vs external) ──

/// Where focus went when the launcher was deactivated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeactivationSource {
    /// Foreground is a window outside this process: hide the launcher.
    ExternalWindow,
    /// Foreground is one of the tracked pinned (detached child) windows of
    /// this process: keep the launcher family open.
    SameProcessPinnedChild,
    /// Foreground is another window of this process (e.g. the launcher
    /// itself): an internal focus move.
    SameProcessOtherWindow,
    /// No foreground window could be determined: treated as external by
    /// convention, kept explicit so callers can decide.
    NoForegroundWindow,
}

impl DeactivationSource {
    /// `true` only for [`DeactivationSource::ExternalWindow`] — the case
    /// that hides the launcher.
    pub fn should_hide(self) -> bool {
        matches!(self, Self::ExternalWindow)
    }

    /// `true` for both same-process outcomes.
    pub fn is_same_process(self) -> bool {
        matches!(
            self,
            Self::SameProcessPinnedChild | Self::SameProcessOtherWindow
        )
    }
}

/// Tracks the launcher window and its pinned detached child windows.
///
/// `hwnd == 0` entries are never tracked: the null handle means "no
/// window" everywhere else in this crate (`crate::window_lifecycle`).
#[derive(Clone, Debug, Default)]
pub struct FocusTracker {
    launcher_hwnd: isize,
    pinned_hwnds: BTreeSet<isize>,
}

impl FocusTracker {
    /// A tracker for `launcher_hwnd` with no pinned children yet.
    pub fn new(launcher_hwnd: isize) -> Self {
        Self {
            launcher_hwnd,
            pinned_hwnds: BTreeSet::new(),
        }
    }

    /// The launcher window handle (`0` = none discovered).
    pub fn launcher_hwnd(&self) -> isize {
        self.launcher_hwnd
    }

    /// Re-points the tracker at a (re-)discovered launcher handle.
    pub fn set_launcher_hwnd(&mut self, hwnd: isize) {
        self.launcher_hwnd = hwnd;
    }

    /// Pins a detached child window (AI chat / notes window) so focus
    /// moving to it does not hide the launcher. No-op for `hwnd == 0`
    /// and for the launcher handle itself.
    pub fn pin_window(&mut self, hwnd: isize) {
        if hwnd != 0 && hwnd != self.launcher_hwnd {
            self.pinned_hwnds.insert(hwnd);
        }
    }

    /// Unpins a previously pinned child window.
    pub fn unpin_window(&mut self, hwnd: isize) {
        self.pinned_hwnds.remove(&hwnd);
    }

    /// Removes every pinned child (e.g. on shutdown).
    pub fn clear_pinned(&mut self) {
        self.pinned_hwnds.clear();
    }

    /// Whether `hwnd` is currently pinned.
    pub fn is_pinned(&self, hwnd: isize) -> bool {
        self.pinned_hwnds.contains(&hwnd)
    }

    /// Whether `hwnd` is the launcher or a pinned child (an "own" window).
    pub fn is_own_window(&self, hwnd: isize) -> bool {
        hwnd != 0 && (hwnd == self.launcher_hwnd || self.pinned_hwnds.contains(&hwnd))
    }

    /// Number of pinned child windows currently tracked.
    pub fn pinned_count(&self) -> usize {
        self.pinned_hwnds.len()
    }

    /// Classifies `foreground` (the window focus moved to) into a
    /// [`DeactivationSource`].
    pub fn classify_foreground(&self, foreground: Option<isize>) -> DeactivationSource {
        match foreground {
            None => DeactivationSource::NoForegroundWindow,
            Some(hwnd) if hwnd == self.launcher_hwnd && self.launcher_hwnd != 0 => {
                DeactivationSource::SameProcessOtherWindow
            }
            Some(hwnd) if self.pinned_hwnds.contains(&hwnd) => {
                DeactivationSource::SameProcessPinnedChild
            }
            Some(_) => DeactivationSource::ExternalWindow,
        }
    }

    /// `true` when `foreground` is external (hide the launcher).
    pub fn is_external_foreground(&self, foreground: Option<isize>) -> bool {
        self.classify_foreground(foreground).should_hide()
    }

    /// Classifies a foreground process id against `own_pid` (used when the
    /// HWND is unavailable but the PID is known).
    pub fn classify_pid_foreground(
        &self,
        foreground_pid: Option<u32>,
        own_pid: u32,
    ) -> DeactivationSource {
        match foreground_pid {
            None => DeactivationSource::NoForegroundWindow,
            Some(pid) if pid == own_pid => DeactivationSource::SameProcessOtherWindow,
            Some(_) => DeactivationSource::ExternalWindow,
        }
    }

    /// Combined check: pinned HWNDs win; otherwise fall back to the PID
    /// comparison. Useful when `GetForegroundWindow` is available but the
    /// pinned set may be stale.
    pub fn classify_with_pid(
        &self,
        foreground: Option<isize>,
        foreground_pid: Option<u32>,
        own_pid: u32,
    ) -> DeactivationSource {
        if let Some(hwnd) = foreground {
            if self.pinned_hwnds.contains(&hwnd) {
                return DeactivationSource::SameProcessPinnedChild;
            }
            if hwnd == self.launcher_hwnd && self.launcher_hwnd != 0 {
                return DeactivationSource::SameProcessOtherWindow;
            }
        }
        self.classify_pid_foreground(foreground_pid, own_pid)
    }
}

// ── Live Win32 queries (windows only; None elsewhere) ──

/// Owning process id of `hwnd`, or `None` when the handle is null,
/// the query fails, or the host is not Windows.
pub fn window_pid(hwnd: isize) -> Option<u32> {
    if hwnd == 0 {
        return None;
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
        let mut pid = 0u32;
        // SAFETY: `hwnd` is a window handle (validated by Win32) and `pid`
        // is valid out-storage for one DWORD.
        unsafe { GetWindowThreadProcessId(HWND(hwnd as *mut _), Some(&mut pid)) };
        (pid != 0).then_some(pid)
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        None
    }
}

/// Process id of the current foreground window, or `None` when there is
/// no foreground window or the host is not Windows.
pub fn foreground_pid() -> Option<u32> {
    #[cfg(windows)]
    {
        let foreground = crate::foreground_window()?;
        window_pid(foreground)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// This process's id.
pub fn own_pid() -> u32 {
    std::process::id()
}

// ── Hide wrapper ──

/// Hides `hwnd` with `ShowWindow(SW_HIDE)` because it lost focus.
///
/// Dry-run logs `ShowWindow` and returns [`LifecycleMode::DryRun`]; a real
/// run on Windows calls `ShowWindow`, records the call in
/// [`crate::applied`] and returns [`LifecycleMode::Applied`]. The evidence
/// mirrors [`crate::window_lifecycle::hide_window`] exactly so the app
/// layer can treat both as "the hide call". `hwnd == 0` never reaches the
/// OS: in dry-run the intent is still recorded (explicit probe), outside
/// dry-run it returns [`LifecycleMode::Unsupported`].
pub fn hide_on_focus_loss(hwnd: isize) -> LifecycleCall {
    use crate::window_lifecycle::SW_HIDE;
    let detail = format!("hwnd=0x{hwnd:X} cmd=SW_HIDE");
    if skip_if_dry_run("ShowWindow", detail.clone()) {
        return LifecycleCall {
            effect: SideEffect::new("ShowWindow", detail),
            mode: LifecycleMode::DryRun,
            ok: true,
        };
    }
    if hwnd == 0 {
        return LifecycleCall {
            effect: SideEffect::new("ShowWindow", "hwnd=0x0 (no window handle)".to_owned()),
            mode: LifecycleMode::Unsupported,
            ok: false,
        };
    }
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{ShowWindow, SHOW_WINDOW_CMD},
        };
        // SAFETY: Win32 validates the supplied window handle.
        let ok = unsafe { ShowWindow(HWND(hwnd as *mut _), SHOW_WINDOW_CMD(SW_HIDE)) }.as_bool();
        applied().record("ShowWindow", detail.clone());
        LifecycleCall {
            effect: SideEffect::new("ShowWindow", detail),
            mode: LifecycleMode::Applied,
            ok,
        }
    }
    #[cfg(not(windows))]
    {
        LifecycleCall {
            effect: SideEffect::new("ShowWindow", detail),
            mode: LifecycleMode::Unsupported,
            ok: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Lab mode is process-wide, so tests that toggle it run one at a time
    // (see `crate::LAB_SWITCH`).

    #[test]
    fn constants_match_win32() {
        assert_eq!(WM_ACTIVATE, 0x0006);
        assert_eq!(WM_ACTIVATEAPP, 0x001C);
        assert_eq!(WA_INACTIVE, 0);
        assert_eq!(WA_ACTIVE, 1);
        assert_eq!(WA_CLICKACTIVE, 2);
    }

    #[test]
    fn activation_state_decodes_the_low_word_only() {
        assert_eq!(
            ActivationState::from_wparam(WA_INACTIVE as usize),
            ActivationState::Inactive
        );
        assert_eq!(
            ActivationState::from_wparam(WA_ACTIVE as usize),
            ActivationState::Active
        );
        assert_eq!(
            ActivationState::from_wparam(WA_CLICKACTIVE as usize),
            ActivationState::ClickActive
        );
        // High bits of wParam must not change the classification.
        assert_eq!(
            ActivationState::from_wparam(0x1234_0000 | WA_ACTIVE as usize),
            ActivationState::Active
        );
        assert_eq!(
            ActivationState::from_low_word(0x9),
            ActivationState::Unknown(0x9)
        );
        assert!(ActivationState::Active.is_activated());
        assert!(ActivationState::ClickActive.is_activated());
        assert!(!ActivationState::Inactive.is_activated());
        assert!(ActivationState::Inactive.is_deactivated());
        assert!(!ActivationState::Active.is_deactivated());
    }

    #[test]
    fn classify_activate_distinguishes_keyboard_click_and_deactivation() {
        assert_eq!(
            classify_activate_wparam(WA_ACTIVE as usize),
            FocusEvent::Activated
        );
        assert_eq!(
            classify_activate_wparam(WA_CLICKACTIVE as usize),
            FocusEvent::ClickActivated
        );
        assert_eq!(
            classify_activate_wparam(WA_INACTIVE as usize),
            FocusEvent::Deactivated
        );
        assert_eq!(classify_activate_wparam(0x7), FocusEvent::Ignored);
        assert!(FocusEvent::Activated.is_activation());
        assert!(FocusEvent::ClickActivated.is_activation());
        assert!(FocusEvent::AppActivated.is_activation());
        assert!(FocusEvent::Deactivated.is_deactivation());
        assert!(FocusEvent::AppDeactivated.is_deactivation());
        assert!(FocusEvent::Ignored.is_ignored());
        assert!(!FocusEvent::Deactivated.is_activation());
    }

    #[test]
    fn classify_activate_app_uses_bool_wparam() {
        assert_eq!(classify_activate_app_wparam(1), FocusEvent::AppActivated);
        assert_eq!(
            classify_activate_app_wparam(0xFFFF),
            FocusEvent::AppActivated
        );
        assert_eq!(classify_activate_app_wparam(0), FocusEvent::AppDeactivated);
    }

    #[test]
    fn classify_message_dispatches_on_msg_and_ignores_the_rest() {
        assert_eq!(
            classify_message(WM_ACTIVATE, WA_INACTIVE as usize),
            FocusEvent::Deactivated
        );
        assert_eq!(
            classify_message(WM_ACTIVATE, WA_ACTIVE as usize),
            FocusEvent::Activated
        );
        assert_eq!(
            classify_message(WM_ACTIVATEAPP, 1),
            FocusEvent::AppActivated
        );
        assert_eq!(
            classify_message(WM_ACTIVATEAPP, 0),
            FocusEvent::AppDeactivated
        );
        // WM_DPICHANGED and any other message are not focus changes.
        assert_eq!(classify_message(0x02E0, 0), FocusEvent::Ignored);
        assert_eq!(classify_message(0x0111, 1), FocusEvent::Ignored);
        assert_eq!(classify_message(0, 0), FocusEvent::Ignored);
    }

    #[test]
    fn tracker_distinguishes_pinned_child_from_external() {
        let mut tracker = FocusTracker::new(0x100);
        assert_eq!(tracker.launcher_hwnd(), 0x100);
        tracker.pin_window(0x200);
        assert!(tracker.is_pinned(0x200));
        assert!(tracker.is_own_window(0x100));
        assert!(tracker.is_own_window(0x200));
        assert!(!tracker.is_own_window(0x300));
        assert!(!tracker.is_own_window(0));
        assert_eq!(tracker.pinned_count(), 1);

        assert_eq!(
            tracker.classify_foreground(Some(0x200)),
            DeactivationSource::SameProcessPinnedChild
        );
        assert!(tracker.classify_foreground(Some(0x200)).is_same_process());
        assert_eq!(
            tracker.classify_foreground(Some(0x100)),
            DeactivationSource::SameProcessOtherWindow
        );
        assert_eq!(
            tracker.classify_foreground(Some(0x999)),
            DeactivationSource::ExternalWindow
        );
        assert!(tracker.classify_foreground(Some(0x999)).should_hide());
        assert_eq!(
            tracker.classify_foreground(None),
            DeactivationSource::NoForegroundWindow
        );
        assert!(!tracker.classify_foreground(None).should_hide());
        assert!(!tracker.is_external_foreground(Some(0x200)));
        assert!(tracker.is_external_foreground(Some(0x999)));

        tracker.unpin_window(0x200);
        assert!(!tracker.is_pinned(0x200));
        // After unpinning the same HWND is an external window again.
        assert_eq!(
            tracker.classify_foreground(Some(0x200)),
            DeactivationSource::ExternalWindow
        );
        tracker.pin_window(0x200);
        tracker.clear_pinned();
        assert_eq!(tracker.pinned_count(), 0);
    }

    #[test]
    fn tracker_ignores_null_and_launcher_self_pin() {
        let mut tracker = FocusTracker::new(0x100);
        tracker.pin_window(0);
        tracker.pin_window(0x100);
        assert_eq!(tracker.pinned_count(), 0);
        tracker.set_launcher_hwnd(0x110);
        assert_eq!(tracker.launcher_hwnd(), 0x110);
        assert!(tracker.is_own_window(0x110));
        assert!(!tracker.is_own_window(0x100));
    }

    #[test]
    fn classify_with_pid_prefers_pinned_hwnd_then_pid() {
        let mut tracker = FocusTracker::new(0x100);
        tracker.pin_window(0x200);
        // Pinned HWND wins even with an "external" pid.
        assert_eq!(
            tracker.classify_with_pid(Some(0x200), Some(0xdead), 42),
            DeactivationSource::SameProcessPinnedChild
        );
        // Same pid without a pinned hwnd is still same-process.
        assert_eq!(
            tracker.classify_with_pid(Some(0x777), Some(42), 42),
            DeactivationSource::SameProcessOtherWindow
        );
        assert_eq!(
            tracker.classify_with_pid(Some(0x777), Some(99), 42),
            DeactivationSource::ExternalWindow
        );
        assert_eq!(
            tracker.classify_pid_foreground(None, 42),
            DeactivationSource::NoForegroundWindow
        );
        assert_eq!(
            tracker.classify_pid_foreground(Some(42), 42),
            DeactivationSource::SameProcessOtherWindow
        );
        assert_eq!(
            tracker.classify_pid_foreground(Some(99), 42),
            DeactivationSource::ExternalWindow
        );
    }

    #[test]
    fn null_hwnd_has_no_pid() {
        assert_eq!(window_pid(0), None);
        // Non-null handles return something on Windows, None off it — either
        // way the call must not panic with a bogus handle. We only assert
        // the null case strictly to stay host-independent.
        assert_eq!(own_pid(), std::process::id());
    }

    #[test]
    fn hide_on_focus_loss_records_sw_hide_in_dry_run() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_lab = crate::lab_mode();
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = captured.clone();
        crate::register_dry_run_hook(move |entry| {
            if entry.detail.contains("hwnd=0x1234") {
                sink.lock().unwrap().push(entry.clone());
            }
        });
        crate::set_lab_mode(true);
        crate::log().clear();

        let call = hide_on_focus_loss(0x1234);
        assert_eq!(call.mode, LifecycleMode::DryRun);
        assert!(call.is_dry_run());
        assert!(call.ok);
        assert_eq!(
            call.effect,
            SideEffect::new("ShowWindow", "hwnd=0x1234 cmd=SW_HIDE")
        );

        let entries = captured.lock().unwrap();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(
            entries[0],
            SideEffect::new("ShowWindow", "hwnd=0x1234 cmd=SW_HIDE")
        );
        drop(entries);
        crate::clear_dry_run_hooks();
        crate::log().clear();
        crate::set_lab_mode(prior_lab && !prior_env);
    }

    #[test]
    fn hide_on_focus_loss_null_hwnd_never_reaches_the_os() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_lab = crate::lab_mode();
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();
        // Dry-run with a null handle still records an intent (explicit probe).
        crate::set_lab_mode(true);
        crate::log().clear();
        let probe = hide_on_focus_loss(0);
        assert_eq!(probe.mode, LifecycleMode::DryRun);
        assert!(crate::log()
            .entries()
            .iter()
            .any(|e| e.api == "ShowWindow" && e.detail.contains("hwnd=0x0")));
        crate::log().clear();

        // Outside dry-run the null handle is refused as Unsupported.
        crate::set_lab_mode(false);
        if !prior_env && !prior_lab {
            let refused = hide_on_focus_loss(0);
            assert_eq!(refused.mode, LifecycleMode::Unsupported);
            assert!(!refused.ok);
        }
        crate::set_lab_mode(prior_lab && !prior_env);
    }
}
