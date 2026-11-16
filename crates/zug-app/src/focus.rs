//! CORE-05 — hide on focus loss: policy and state machine.
//!
//! The platform layer (`zug-platform::focus`) classifies `WM_ACTIVATE` /
//! `WM_ACTIVATEAPP` into [`FocusEvent`]s and tracks pinned child windows;
//! this module decides what the launcher *does* about them. The core is
//! pure and runs on every host: [`FocusLossPolicy::decide`] maps one
//! [`FocusEvent`] + the policy to a [`FocusDecision`]
//! ([`FocusAction::Hide`] vs [`FocusAction::KeepOpen`], plus
//! `collapse_compact` for Raycast parity: compact mode collapses on hide).
//! [`FocusLossController`] adds the stateful half (visibility, hide
//! counters, AlreadyHidden idempotency) and the coordinator integration
//! hooks: [`apply_decision_to_warm`] drives [`crate::window_lifecycle::PreWarmWindow`]
//! (the `ShowWindow(SW_HIDE)` call) and the caller collapses its compact
//! view when `decision.collapse_compact` is `true`.
//!
//! Spec: hide on `WA_INACTIVE` unless a pinned AI chat/notes window; optional
//! keep-open while dragging files out (CORE-05, `docs/spec/features/CORE-05.md`).
//!
//! Lab windows are `WS_EX_NOACTIVATE` and never gain focus, so no
//! activation message ever fires in lab mode; the lab scenario proves the
//! shell side while the pure decision matrix is covered below.

use zug_platform::focus::{DeactivationSource, FocusEvent, FocusTracker};

use crate::window_lifecycle::{PreWarmWindow, ShowReport};

/// Re-exported so coordinates can feed platform events without importing
/// `zug-platform` directly.
pub use zug_platform::focus::FocusEvent as PlatformFocusEvent;

// ── Policy ──

/// What keeps the launcher open across a deactivation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FocusLossPolicy {
    /// A pinned AI chat/notes window: hide is suppressed entirely.
    pub pinned_window: bool,
    /// Optional drag guard: when `true` and [`Self::is_dragging_files`]
    /// is `true`, hide is suppressed (dragging files out).
    pub keep_open_while_dragging: bool,
    /// A file drag out of the launcher is currently in progress.
    pub is_dragging_files: bool,
    /// Compact mode is on (Raycast parity: compact collapses on hide).
    pub compact_mode: bool,
}

impl FocusLossPolicy {
    /// Default policy: unpinned, compact off, drag guard on. The drag
    /// guard defaults on so a drag out of the launcher cannot hide the
    /// window mid-drag; [`Self::is_dragging_files`] still defaults off.
    pub fn new() -> Self {
        Self {
            pinned_window: false,
            keep_open_while_dragging: true,
            is_dragging_files: false,
            compact_mode: false,
        }
    }

    /// Builder: pinned window on/off.
    pub fn with_pinned(mut self, pinned: bool) -> Self {
        self.pinned_window = pinned;
        self
    }

    /// Builder: drag guard on/off.
    pub fn with_keep_open_while_dragging(mut self, enabled: bool) -> Self {
        self.keep_open_while_dragging = enabled;
        self
    }

    /// Builder: dragging-files flag on/off.
    pub fn with_dragging_files(mut self, dragging: bool) -> Self {
        self.is_dragging_files = dragging;
        self
    }

    /// Builder: compact mode on/off.
    pub fn with_compact_mode(mut self, compact: bool) -> Self {
        self.compact_mode = compact;
        self
    }

    /// Whether the drag guard currently suppresses hide (both flags on).
    pub fn drag_guard_active(&self) -> bool {
        self.keep_open_while_dragging && self.is_dragging_files
    }

    /// `true` when a deactivation must keep the launcher open (pinned, or
    /// an active drag guard).
    pub fn should_keep_open_on_deactivation(&self) -> bool {
        self.pinned_window || self.drag_guard_active()
    }

    /// Pure decision for one classified event. See [`FocusDecision`]:
    /// activations and non-deactivations always keep open; deactivations
    /// hide unless the pinned window or drag guard says otherwise.
    pub fn decide(&self, event: FocusEvent) -> FocusDecision {
        if event.is_activation() {
            return FocusDecision {
                action: FocusAction::KeepOpen,
                collapse_compact: false,
                reason: DecisionReason::FocusGained,
            };
        }
        if event.is_ignored() {
            return FocusDecision {
                action: FocusAction::KeepOpen,
                collapse_compact: false,
                reason: DecisionReason::NotDeactivation,
            };
        }
        // Deactivation (Deactivated / AppDeactivated).
        if self.pinned_window {
            return FocusDecision {
                action: FocusAction::KeepOpen,
                collapse_compact: false,
                reason: DecisionReason::PinnedWindow,
            };
        }
        if self.drag_guard_active() {
            return FocusDecision {
                action: FocusAction::KeepOpen,
                collapse_compact: false,
                reason: DecisionReason::DraggingFiles,
            };
        }
        FocusDecision {
            action: FocusAction::Hide,
            collapse_compact: self.compact_mode,
            reason: DecisionReason::ExternalDeactivation,
        }
    }
}

impl Default for FocusLossPolicy {
    fn default() -> Self {
        Self::new()
    }
}

// ── Decision ──

/// Hide the launcher or keep it open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusAction {
    /// Hide the window (`ShowWindow(SW_HIDE)`, never destroyed).
    Hide,
    /// Do not hide.
    KeepOpen,
}

impl FocusAction {
    /// `true` when the action hides.
    pub fn is_hide(self) -> bool {
        matches!(self, Self::Hide)
    }

    /// `true` when the action keeps the launcher open.
    pub fn is_keep_open(self) -> bool {
        matches!(self, Self::KeepOpen)
    }
}

/// Why the decision came out the way it did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecisionReason {
    /// A deactivation with no keeper: hide.
    ExternalDeactivation,
    /// A pinned AI chat/notes window is open.
    PinnedWindow,
    /// Files are being dragged out and the drag guard is on.
    DraggingFiles,
    /// Focus was gained: never hide on activation.
    FocusGained,
    /// The message was not an activation/deactivation at all.
    NotDeactivation,
    /// The window is already hidden: the hide is a no-op (idempotent).
    AlreadyHidden,
}

/// One policy outcome: hide or keep open, plus whether compact mode must
/// collapse (only ever `true` together with [`FocusAction::Hide`], as
/// `collapse_compact: self.compact_mode` — Raycast parity: "compact
/// collapses" when the window hides).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FocusDecision {
    /// What to do.
    pub action: FocusAction,
    /// `true` only on hide when the policy is in compact mode.
    pub collapse_compact: bool,
    /// Why.
    pub reason: DecisionReason,
}

impl FocusDecision {
    /// `true` when the launcher should hide.
    pub fn is_hide(&self) -> bool {
        self.action.is_hide()
    }

    /// `true` when the launcher should stay open.
    pub fn is_keep_open(&self) -> bool {
        self.action.is_keep_open()
    }
}

// ── Stateful controller ──

/// Stateful focus-loss controller: the policy plus the visibility it
/// tracks, so repeated deactivations are idempotent (hiding an already
/// hidden window is a no-op with [`DecisionReason::AlreadyHidden`] instead
/// of a spurious `ShowWindow`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusLossController {
    policy: FocusLossPolicy,
    visible: bool,
    hides: u64,
    keeps_open: u64,
}

impl FocusLossController {
    /// A controller with `policy`, starting hidden (`visible: false`).
    pub fn new(policy: FocusLossPolicy) -> Self {
        Self {
            policy,
            visible: false,
            hides: 0,
            keeps_open: 0,
        }
    }

    /// A controller with `policy` and an explicit initial visibility.
    pub fn with_visible(policy: FocusLossPolicy, visible: bool) -> Self {
        Self {
            policy,
            visible,
            hides: 0,
            keeps_open: 0,
        }
    }

    /// The active policy (read-only).
    pub fn policy(&self) -> &FocusLossPolicy {
        &self.policy
    }

    /// Replaces the policy (keeps visibility and counters).
    pub fn set_policy(&mut self, policy: FocusLossPolicy) {
        self.policy = policy;
    }

    /// Whether the launcher is currently visible per this controller.
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Sets visibility (e.g. when the hotkey show path runs through
    /// [`PreWarmWindow::show_now`] outside this controller).
    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// How many times a hide was decided (and applied to this controller).
    pub fn hides(&self) -> u64 {
        self.hides
    }

    /// How many times a keep-open was decided.
    pub fn keeps_open(&self) -> u64 {
        self.keeps_open
    }

    /// Narrows one [`FocusEvent`] through [`FocusLossPolicy::decide`] and
    /// applies it to the tracked visibility: hide flips `visible` off
    /// (only if it was on — hiding an already hidden window rewrites the
    /// decision to keep-open / [`DecisionReason::AlreadyHidden`] so the
    /// caller never emits a spurious `ShowWindow`), activation flips
    /// `visible` on.
    pub fn on_event(&mut self, event: FocusEvent) -> FocusDecision {
        let decision = self.policy.decide(event);
        self.apply(decision)
    }

    /// Convenience for a raw `WM_ACTIVATE` `wParam`.
    pub fn on_activate_wparam(&mut self, wparam: usize) -> FocusDecision {
        self.on_event(zug_platform::focus::classify_activate_wparam(wparam))
    }

    /// Convenience for a raw `WM_ACTIVATEAPP` `wParam`.
    pub fn on_activate_app_wparam(&mut self, wparam: usize) -> FocusDecision {
        self.on_event(zug_platform::focus::classify_activate_app_wparam(wparam))
    }

    /// Convenience for a raw Win32 message (`msg` + `wParam`).
    pub fn on_message(&mut self, msg: u32, wparam: usize) -> FocusDecision {
        self.on_event(zug_platform::focus::classify_message(msg, wparam))
    }

    /// Decides from the live foreground window via a [`FocusTracker`]:
    /// an external foreground is a deactivation (full policy decide),
    /// a pinned child (or another own window) keeps the launcher open
    /// with [`DecisionReason::PinnedWindow`] even when the policy is
    /// unpinned. Combining both guards.
    pub fn on_foreground(
        &mut self,
        tracker: &FocusTracker,
        foreground: Option<isize>,
    ) -> FocusDecision {
        match tracker.classify_foreground(foreground) {
            DeactivationSource::SameProcessPinnedChild => {
                self.keep_open(DecisionReason::PinnedWindow)
            }
            DeactivationSource::SameProcessOtherWindow => {
                self.keep_open(DecisionReason::NotDeactivation)
            }
            DeactivationSource::NoForegroundWindow => self.on_event(FocusEvent::Deactivated),
            DeactivationSource::ExternalWindow => self.on_event(FocusEvent::Deactivated),
        }
    }

    /// Applies an already-computed decision (e.g. one produced by
    /// [`FocusLossPolicy::decide`] outside this controller) to the
    /// tracked state.
    pub fn apply(&mut self, decision: FocusDecision) -> FocusDecision {
        if decision.is_hide() {
            if !self.visible {
                self.keeps_open += 1;
                return FocusDecision {
                    action: FocusAction::KeepOpen,
                    collapse_compact: false,
                    reason: DecisionReason::AlreadyHidden,
                };
            }
            self.visible = false;
            self.hides += 1;
            decision
        } else {
            // Activation means the window is on screen; a keep-open
            // deactivation (pinned/dragging) leaves visibility as it was,
            // true in the hot path. Only activations flip it on.
            if decision.reason == DecisionReason::FocusGained {
                self.visible = true;
            }
            self.keeps_open += 1;
            decision
        }
    }

    fn keep_open(&mut self, reason: DecisionReason) -> FocusDecision {
        self.apply(FocusDecision {
            action: FocusAction::KeepOpen,
            collapse_compact: false,
            reason,
        })
    }
}

impl Default for FocusLossController {
    fn default() -> Self {
        Self::new(FocusLossPolicy::new())
    }
}

// ── Coordinator integration hooks ──

/// Applies `decision` to `warm`: hides the pre-warmed window when the
/// decision says hide *and* the window is actually visible (idempotent —
/// an already hidden window gets no OS call). Returns the
/// [`ShowReport`] when a hide happened, `None` otherwise.
///
/// Compact-mode collapse is *not* performed here: the caller owns the
/// `LauncherView` and collapses it when `decision.collapse_compact` (and
/// the returned decision is a hide). The `ShowReport` carry the exact
/// `ShowWindow` evidence for lab assertions.
pub fn apply_decision_to_warm(
    warm: &mut PreWarmWindow,
    decision: FocusDecision,
) -> Option<ShowReport> {
    if decision.is_hide() && warm.state().is_visible() {
        Some(warm.hide_now())
    } else {
        None
    }
}

/// One-shot helper: decide `event` under `policy` and apply it to `warm`.
/// The controller variant ([`FocusLossController::on_event`] followed by
/// [`apply_decision_to_warm`]) is preferred when the coordinator tracks
/// visibility itself; this free function derives visibility from
/// `warm.state()` directly so it stays correct without a controller.
pub fn decide_and_apply(
    warm: &mut PreWarmWindow,
    policy: &FocusLossPolicy,
    event: FocusEvent,
) -> (FocusDecision, Option<ShowReport>) {
    let decision = policy.decide(event);
    let report = apply_decision_to_warm(warm, decision);
    (decision, report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lab::lab_test_guard;
    use zug_platform::focus::{
        WA_ACTIVE, WA_CLICKACTIVE, WA_INACTIVE, WM_ACTIVATE, WM_ACTIVATEAPP,
    };

    fn force_dry_run() -> bool {
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        prior_flag
    }

    fn restore_lab(prior_flag: bool) {
        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn wa_inactive_hides_by_default_without_collapse() {
        let policy = FocusLossPolicy::new();
        let decision = policy.decide(FocusEvent::Deactivated);
        assert_eq!(decision.action, FocusAction::Hide);
        assert!(decision.is_hide());
        assert!(!decision.is_keep_open());
        assert!(
            !decision.collapse_compact,
            "not compact: nothing to collapse"
        );
        assert_eq!(decision.reason, DecisionReason::ExternalDeactivation);
    }

    #[test]
    fn wa_inactive_hides_and_collapses_compact_mode() {
        let policy = FocusLossPolicy::new().with_compact_mode(true);
        let decision = policy.decide(FocusEvent::Deactivated);
        assert_eq!(decision.action, FocusAction::Hide);
        assert!(
            decision.collapse_compact,
            "Raycast parity: compact collapses on hide"
        );
        assert_eq!(decision.reason, DecisionReason::ExternalDeactivation);
    }

    #[test]
    fn activate_app_deactivation_hides_like_wa_inactive() {
        let policy = FocusLossPolicy::new();
        let decision = policy.decide(FocusEvent::AppDeactivated);
        assert_eq!(decision.action, FocusAction::Hide);
        assert_eq!(decision.reason, DecisionReason::ExternalDeactivation);
    }

    #[test]
    fn pinned_window_keeps_open_over_deactivation() {
        let policy = FocusLossPolicy::new().with_pinned(true);
        let decision = policy.decide(FocusEvent::Deactivated);
        assert_eq!(decision.action, FocusAction::KeepOpen);
        assert!(!decision.collapse_compact);
        assert_eq!(decision.reason, DecisionReason::PinnedWindow);
        // Pinned also wins for whole-app deactivation.
        let app = policy.decide(FocusEvent::AppDeactivated);
        assert_eq!(app.reason, DecisionReason::PinnedWindow);
        assert!(policy.should_keep_open_on_deactivation());
    }

    #[test]
    fn pinned_takes_precedence_over_dragging() {
        let policy = FocusLossPolicy::new()
            .with_pinned(true)
            .with_dragging_files(true);
        let decision = policy.decide(FocusEvent::Deactivated);
        assert_eq!(decision.reason, DecisionReason::PinnedWindow);
    }

    #[test]
    fn dragging_files_keeps_open_while_the_guard_is_on() {
        let policy = FocusLossPolicy::new().with_dragging_files(true);
        assert!(policy.drag_guard_active());
        let decision = policy.decide(FocusEvent::Deactivated);
        assert_eq!(decision.action, FocusAction::KeepOpen);
        assert_eq!(decision.reason, DecisionReason::DraggingFiles);
        assert!(!decision.collapse_compact);
    }

    #[test]
    fn dragging_files_hides_when_the_guard_is_off() {
        // Optional feature: "keep open while dragging files out" is a
        // policy switch, so disabling it restores hide-on-loss.
        let policy = FocusLossPolicy::new()
            .with_keep_open_while_dragging(false)
            .with_dragging_files(true);
        assert!(!policy.drag_guard_active());
        let decision = policy.decide(FocusEvent::Deactivated);
        assert_eq!(decision.action, FocusAction::Hide);
        assert_eq!(decision.reason, DecisionReason::ExternalDeactivation);
    }

    #[test]
    fn no_drag_no_pin_means_no_keeper() {
        let policy = FocusLossPolicy::new();
        assert!(!policy.drag_guard_active());
        assert!(!policy.should_keep_open_on_deactivation());
        let policy = policy.with_keep_open_while_dragging(false);
        assert!(!policy.should_keep_open_on_deactivation());
    }

    #[test]
    fn activations_never_hide() {
        let policy = FocusLossPolicy::new();
        for event in [
            FocusEvent::Activated,
            FocusEvent::ClickActivated,
            FocusEvent::AppActivated,
        ] {
            let decision = policy.decide(event);
            assert_eq!(decision.action, FocusAction::KeepOpen, "{event:?}");
            assert_eq!(decision.reason, DecisionReason::FocusGained, "{event:?}");
            assert!(!decision.collapse_compact, "{event:?}");
        }
    }

    #[test]
    fn ignored_messages_never_hide() {
        let policy = FocusLossPolicy::new();
        let decision = policy.decide(FocusEvent::Ignored);
        assert_eq!(decision.action, FocusAction::KeepOpen);
        assert_eq!(decision.reason, DecisionReason::NotDeactivation);
        assert!(!decision.collapse_compact);
    }

    #[test]
    fn policy_builders_chain_and_default_to_drag_guard_on() {
        let policy = FocusLossPolicy::new();
        assert!(!policy.pinned_window);
        assert!(policy.keep_open_while_dragging);
        assert!(!policy.is_dragging_files);
        assert!(!policy.compact_mode);
        assert_eq!(FocusLossPolicy::default(), policy);

        let policy = policy
            .with_pinned(true)
            .with_compact_mode(true)
            .with_dragging_files(true);
        assert!(policy.pinned_window);
        assert!(policy.compact_mode);
        assert!(policy.is_dragging_files);
    }

    #[test]
    fn controller_hides_once_then_reports_already_hidden() {
        let mut controller = FocusLossController::with_visible(FocusLossPolicy::new(), true);
        let first = controller.on_event(FocusEvent::Deactivated);
        assert_eq!(first.action, FocusAction::Hide);
        assert!(!controller.is_visible());
        assert_eq!(controller.hides(), 1);

        // Second deactivation against the now-hidden window: no-op.
        let second = controller.on_event(FocusEvent::Deactivated);
        assert_eq!(second.action, FocusAction::KeepOpen);
        assert_eq!(second.reason, DecisionReason::AlreadyHidden);
        assert!(!second.collapse_compact);
        assert_eq!(controller.hides(), 1, "no duplicate hide counted");
        assert_eq!(controller.keeps_open(), 1);
    }

    #[test]
    fn controller_activation_makes_hidden_window_visible() {
        let mut controller = FocusLossController::new(FocusLossPolicy::new());
        assert!(!controller.is_visible());
        let decision = controller.on_event(FocusEvent::Activated);
        assert_eq!(decision.action, FocusAction::KeepOpen);
        assert!(controller.is_visible());
        assert_eq!(controller.hides(), 0);
    }

    #[test]
    fn controller_from_hidden_policy_decide_is_already_hidden() {
        // Pure policy says Hide; the controller rewrites for a hidden window.
        let mut controller = FocusLossController::new(FocusLossPolicy::new());
        let decision = controller.on_event(FocusEvent::AppDeactivated);
        assert_eq!(decision.action, FocusAction::KeepOpen);
        assert_eq!(decision.reason, DecisionReason::AlreadyHidden);
    }

    #[test]
    fn controller_wparam_and_message_helpers_match_events() {
        let mut via_wparam = FocusLossController::with_visible(FocusLossPolicy::new(), true);
        let decision = via_wparam.on_activate_wparam(WA_INACTIVE as usize);
        assert_eq!(decision.action, FocusAction::Hide);
        assert!(!via_wparam.is_visible());

        let mut via_app = FocusLossController::with_visible(FocusLossPolicy::new(), true);
        let decision = via_app.on_activate_app_wparam(0);
        assert_eq!(decision.action, FocusAction::Hide);

        let mut via_msg = FocusLossController::with_visible(FocusLossPolicy::new(), true);
        let decision = via_msg.on_message(WM_ACTIVATE, WA_INACTIVE as usize);
        assert_eq!(decision.action, FocusAction::Hide);

        let mut app_active = FocusLossController::with_visible(FocusLossPolicy::new(), true);
        let decision = app_active.on_message(WM_ACTIVATEAPP, 1);
        assert_eq!(decision.action, FocusAction::KeepOpen);
        assert_eq!(decision.reason, DecisionReason::FocusGained);

        // wparam low-word-only: high bits do not flip WA_ACTIVE to deactivation.
        let mut high = FocusLossController::new(FocusLossPolicy::new());
        let decision = high.on_activate_wparam(0x1234_0000 | WA_ACTIVE as usize);
        assert_eq!(decision.reason, DecisionReason::FocusGained);
    }

    #[test]
    fn controller_foreground_pinned_child_keeps_open() {
        let mut tracker = FocusTracker::new(0x100);
        tracker.pin_window(0x200);
        let mut controller = FocusLossController::with_visible(FocusLossPolicy::new(), true);

        let pinned = controller.on_foreground(&tracker, Some(0x200));
        assert_eq!(pinned.action, FocusAction::KeepOpen);
        assert_eq!(pinned.reason, DecisionReason::PinnedWindow);
        assert!(controller.is_visible(), "pinned focus must not hide");

        let external = controller.on_foreground(&tracker, Some(0x999));
        assert_eq!(external.action, FocusAction::Hide);
        assert!(!controller.is_visible());

        let mut controller2 = FocusLossController::with_visible(FocusLossPolicy::new(), true);
        let own = controller2.on_foreground(&tracker, Some(0x100));
        assert_eq!(own.action, FocusAction::KeepOpen);
        assert_eq!(own.reason, DecisionReason::NotDeactivation);
    }

    #[test]
    fn apply_decision_to_warm_hides_only_when_visible() {
        let _guard = lab_test_guard();
        let prior = force_dry_run();
        zug_platform::log().clear();

        let mut warm = PreWarmWindow::new(0x1234);
        warm.mark_painted();
        let _ = warm.show_now(); // Visible (dry-run evidence).

        // Keep-open must not touch the window.
        let keep = FocusLossPolicy::new()
            .with_pinned(true)
            .decide(FocusEvent::Deactivated);
        assert_eq!(apply_decision_to_warm(&mut warm, keep), None);
        assert!(warm.state().is_visible());

        // Hide must call hide_now exactly once.
        let hide = FocusLossPolicy::new()
            .with_compact_mode(true)
            .decide(FocusEvent::Deactivated);
        assert!(hide.collapse_compact);
        let report = apply_decision_to_warm(&mut warm, hide).expect("visible window must hide");
        assert!(!report.visible);
        assert_eq!(report.state, crate::window_lifecycle::WarmState::Hidden);
        assert_eq!(
            report.evidence[0].effect,
            zug_platform::SideEffect::new("ShowWindow", "hwnd=0x1234 cmd=SW_HIDE")
        );
        assert!(!warm.state().is_visible());
        assert_eq!(warm.stats().hides, 1);

        // Already hidden: no OS call, no report, hides stay put.
        assert_eq!(apply_decision_to_warm(&mut warm, hide), None);
        assert_eq!(warm.stats().hides, 1);

        restore_lab(prior);
        zug_platform::log().clear();
    }

    #[test]
    fn decide_and_apply_is_stable_without_a_controller() {
        let _guard = lab_test_guard();
        let prior = force_dry_run();
        let mut warm = PreWarmWindow::new(0x1234);
        warm.mark_painted();
        let _ = warm.show_now();

        let policy = FocusLossPolicy::new();
        let (decision, report) = decide_and_apply(&mut warm, &policy, FocusEvent::Deactivated);
        assert_eq!(decision.action, FocusAction::Hide);
        assert!(report.is_some());
        assert!(!warm.state().is_visible());

        let (decision, report) = decide_and_apply(&mut warm, &policy, FocusEvent::Deactivated);
        assert_eq!(
            decision.action,
            FocusAction::Hide,
            "policy is pure: still Hide"
        );
        assert_eq!(report, None, "already hidden: no OS call");

        restore_lab(prior);
    }

    #[test]
    fn controller_policy_replacement_and_counters() {
        let mut controller = FocusLossController::default();
        assert_eq!(controller.policy(), &FocusLossPolicy::new());
        controller.set_policy(FocusLossPolicy::new().with_pinned(true));
        assert!(controller.policy().pinned_window);
        // Pinned policy keeps open even though the controller starts hidden.
        let decision = controller.on_event(FocusEvent::Deactivated);
        assert_eq!(decision.reason, DecisionReason::PinnedWindow);
        assert_eq!(controller.keeps_open(), 1);
        assert_eq!(controller.hides(), 0);
    }

    #[test]
    fn decision_helpers_and_constants_agree() {
        const { assert!(WA_INACTIVE == 0 && WA_ACTIVE == 1 && WA_CLICKACTIVE == 2) };
        let hide = FocusDecision {
            action: FocusAction::Hide,
            collapse_compact: true,
            reason: DecisionReason::ExternalDeactivation,
        };
        assert!(hide.is_hide() && !hide.is_keep_open());
        assert!(FocusAction::Hide.is_hide());
        assert!(FocusAction::KeepOpen.is_keep_open());
    }
}
