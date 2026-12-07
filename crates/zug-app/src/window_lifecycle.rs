//! CORE-03 — pre-warmed hidden window + instant show.
//!
//! The launcher window is created at boot with `show: false` and
//! `focus: false`: GPUI allocates its swapchain and paints the first frame
//! during `open_window` (the frame is ready, the OS window just never
//! appears), and the window is then parked hidden. A hotkey trigger performs
//! the synchronous instant-show sequence — `ShowWindow(SW_SHOW)` +
//! `SetForegroundWindow` via [`zug_platform::window_lifecycle`] — and hides
//! the window with `ShowWindow(SW_HIDE)` on the next trigger. The window is
//! never destroyed: the swapchain and last frame survive every hide, so every
//! show is hotkey → visible, never hotkey → create. The sequence does **not**
//! wait on `DwmFlush` any more: the frame is pre-warmed, so blocking on the
//! compositor only added up to a refresh interval of hotkey latency
//! ([`zug_platform::window_lifecycle::present_frame_hint`]).
//!
//! Budget: hotkey → visible must stay under 16 ms (perf-budgets.toml
//! `hotkey_to_visible_ms_p95 = 16`). [`PreWarmWindow`] measures every toggle
//! and reports [`ShowReport::within_budget`] against
//! [`INSTANT_SHOW_BUDGET_MS`].
//!
//! Lab mode never reaches this module: lab builds its own window through
//! `lab::open_window` with `WS_EX_NOACTIVATE`, and `main.rs` only starts the
//! pre-warmed window + hotkey polling outside the lab branch. Nothing here
//! installs a hotkey or a hook.

use std::time::Instant;

use gpui::{point, px, size, App, Bounds, WindowBounds, WindowOptions};

use zug_platform::monitor::{self, MonitorTarget};
use zug_platform::window_lifecycle::LifecycleCall;

use crate::focus::{
    apply_decision_to_warm, FocusLossController, FocusLossPolicy, PlatformFocusEvent,
};
use crate::placement;
use crate::restore_focus::PreviousFocusTracker;

/// Hotkey → visible budget in milliseconds (perf-budgets.toml).
pub const INSTANT_SHOW_BUDGET_MS: f64 = 16.0;

/// Where the pre-warmed window currently is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WarmState {
    /// The window object exists but no frame has been painted yet.
    #[default]
    Cold,
    /// Hidden, first frame painted: the state between boot and the first show.
    PrewarmedHidden,
    /// Visible (after a hotkey show).
    Visible,
    /// Hidden again after being visible; the last frame is retained.
    Hidden,
}

impl WarmState {
    /// `true` once at least one frame has been painted (swapchain warm).
    pub fn is_warm(self) -> bool {
        !matches!(self, Self::Cold)
    }

    /// `true` while the window is on screen.
    pub fn is_visible(self) -> bool {
        matches!(self, Self::Visible)
    }
}

/// Running counters for the pre-warmed window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PreWarmStats {
    /// How many times the window was shown.
    pub shows: u64,
    /// How many times the window was hidden.
    pub hides: u64,
    /// Latency (ms) of the most recent show, if any.
    pub last_show_ms: Option<f64>,
    /// Slowest show so far (ms).
    pub max_show_ms: f64,
    /// Shows served from a warm swapchain (painted before the show).
    pub warm_shows: u64,
}

/// What one show/hide toggle did.
#[derive(Clone, Debug, PartialEq)]
pub struct ShowReport {
    /// Whether the window is visible after the toggle.
    pub visible: bool,
    /// How long the synchronous toggle took (ms).
    pub elapsed_ms: f64,
    /// Whether `elapsed_ms` stayed under [`INSTANT_SHOW_BUDGET_MS`].
    pub within_budget: bool,
    /// The exact Win32 calls the toggle made (dry-run or applied evidence).
    pub evidence: Vec<LifecycleCall>,
    /// The state the window is in after the toggle.
    pub state: WarmState,
}

/// The pre-warmed hidden window: its HWND, warm state and show counters.
///
/// `hwnd` is the `HWND as isize` of the `WINDOW_TITLE` window, discovered
/// after `open_window` (same heuristic as `lab::attach_lab_window`). `0`
/// means discovery failed (e.g. headless test context): the state machine
/// still toggles, but the platform wrappers return
/// [`zug_platform::window_lifecycle::LifecycleMode::Unsupported`] evidence and
/// no OS call is made.
///
/// Focus wiring: the controller owns a [`FocusLossController`] (CORE-05)
/// and a [`PreviousFocusTracker`] (CORE-06). [`Self::show_now`] captures
/// the previous foreground before showing; [`Self::hide_now`] hides and
/// restores it — feeding their evidence through the same `ShowReport`
/// channel as the show/hide calls (the restore itself only ever parks
/// the launcher and refocuses the recorded app, never destroys).
pub struct PreWarmWindow {
    hwnd: isize,
    state: WarmState,
    stats: PreWarmStats,
    focus_controller: FocusLossController,
    previous_focus: PreviousFocusTracker,
}

impl PreWarmWindow {
    /// A new controller for `hwnd` in the [`WarmState::Cold`] state.
    pub fn new(hwnd: isize) -> Self {
        Self {
            hwnd,
            state: WarmState::Cold,
            stats: PreWarmStats::default(),
            focus_controller: FocusLossController::new(FocusLossPolicy::new()),
            previous_focus: PreviousFocusTracker::new(hwnd),
        }
    }

    /// The window handle this controller drives (`0` = none).
    pub fn hwnd(&self) -> isize {
        self.hwnd
    }

    /// Re-points the controller at a (re-)discovered window handle.
    ///
    /// The previous-focus tracker is rebuilt for the new handle: a
    /// record aimed at the old window would restore the wrong target.
    pub fn set_hwnd(&mut self, hwnd: isize) {
        self.hwnd = hwnd;
        self.previous_focus = PreviousFocusTracker::new(hwnd);
    }

    /// The stateful focus-loss controller (CORE-05).
    pub fn focus_controller(&self) -> &FocusLossController {
        &self.focus_controller
    }

    /// The mutable focus-loss controller, e.g. to install a policy with
    /// `set_policy` (compact-mode sync lives in [`Self::set_compact_mode`]).
    pub fn focus_controller_mut(&mut self) -> &mut FocusLossController {
        &mut self.focus_controller
    }

    /// The previous-foreground tracker (CORE-06).
    pub fn previous_focus(&self) -> &PreviousFocusTracker {
        &self.previous_focus
    }

    /// Syncs the focus policy's compact flag from the `compact_mode`
    /// config (Raycast parity: compact collapses on hide).
    pub fn set_compact_mode(&mut self, compact: bool) {
        let mut policy = *self.focus_controller.policy();
        policy.compact_mode = compact;
        self.focus_controller.set_policy(policy);
    }

    /// Routes one classified focus event (from `WM_ACTIVATE` /
    /// `WM_ACTIVATEAPP` via `zug_platform::focus`): decides under the
    /// controller's policy and hides when the policy says so. Returns
    /// the hide [`ShowReport`] when the window actually hid. The
    /// `WM_*` dispatch loop itself is CORE-05's own hook; this is the
    /// shell seam it calls into.
    pub fn on_focus_event(&mut self, event: PlatformFocusEvent) -> Option<ShowReport> {
        let decision = self.focus_controller.on_event(event);
        apply_decision_to_warm(self, decision)
    }

    /// Current warm state.
    pub fn state(&self) -> WarmState {
        self.state
    }

    /// Running counters.
    pub fn stats(&self) -> &PreWarmStats {
        &self.stats
    }

    /// `true` once a frame has been painted (swapchain warm).
    pub fn is_warm(&self) -> bool {
        self.state.is_warm()
    }

    /// Marks the first frame as painted.
    ///
    /// `GPUI::open_window` draws at least once before returning, so the
    /// caller invokes this immediately after opening the window: from then
    /// on the swapchain is warm and the hidden window holds a real frame.
    pub fn mark_painted(&mut self) {
        if self.state == WarmState::Cold {
            self.state = WarmState::PrewarmedHidden;
        }
    }

    /// Boot prime: park the window hidden (it already is; `SW_HIDE` is
    /// idempotent) and flush one DWM frame, returning the evidence.
    ///
    /// Leaves the window in [`WarmState::PrewarmedHidden`] when it was cold
    /// but never painted; call [`Self::mark_painted`] first at boot so the
    /// very first show is already warm.
    pub fn warm_up(&mut self) -> Vec<LifecycleCall> {
        let hide = zug_platform::window_lifecycle::hide_window(self.hwnd);
        let flush = zug_platform::window_lifecycle::dwm_flush();
        self.stats.hides += 1;
        if self.state == WarmState::Cold {
            self.state = WarmState::PrewarmedHidden;
        }
        vec![hide, flush]
    }

    /// One hotkey toggle: show when hidden, hide when visible. Runs the
    /// Win32 calls synchronously and measures them.
    pub fn toggle(&mut self) -> ShowReport {
        if self.state.is_visible() {
            self.hide_now()
        } else {
            self.show_now()
        }
    }

    /// Shows the window now (`ShowWindow` + `SetForegroundWindow` + the
    /// non-blocking present hint) and records the latency. Captures the
    /// previous foreground first (CORE-06) so the next hide can restore the
    /// app the user came from; the capture is probe-only and does not change
    /// the show evidence.
    pub fn show_now(&mut self) -> ShowReport {
        let started = Instant::now();
        self.previous_focus.capture_before_show();
        let evidence = zug_platform::window_lifecycle::show_instant(self.hwnd).to_vec();
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        self.stats.shows += 1;
        if self.is_warm() {
            self.stats.warm_shows += 1;
        }
        self.stats.last_show_ms = Some(elapsed_ms);
        self.stats.max_show_ms = self.stats.max_show_ms.max(elapsed_ms);
        self.state = WarmState::Visible;
        self.focus_controller.set_visible(true);
        ShowReport {
            visible: true,
            elapsed_ms,
            within_budget: elapsed_ms <= INSTANT_SHOW_BUDGET_MS,
            evidence,
            state: self.state,
        }
    }

    /// Hides the window now (`ShowWindow(SW_HIDE)`, never destroyed) and
    /// restores the previous foreground (CORE-06): the tracker's hide is
    /// the evidence entry, exactly as the plain hide was, and the
    /// restore is consumed whether or not it lands.
    pub fn hide_now(&mut self) -> ShowReport {
        let started = Instant::now();
        let report = self.previous_focus.restore_on_hide();
        let evidence = vec![report.hide];
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        self.stats.hides += 1;
        self.state = WarmState::Hidden;
        self.focus_controller.set_visible(false);
        ShowReport {
            visible: false,
            elapsed_ms,
            within_budget: elapsed_ms <= INSTANT_SHOW_BUDGET_MS,
            evidence,
            state: self.state,
        }
    }

    /// Hides the window now **without** restoring the previous foreground.
    ///
    /// Used when another window is deliberately taking focus (a Settings
    /// dialog, a tray/menu surface, a paste target that a worker already
    /// restored): restoring the app the user came from would steal focus
    /// straight back. The recorded target is discarded as part of the
    /// hide, so a later plain [`Self::hide_now`] cannot restore a stale
    /// app either. Evidence is the same single `ShowWindow(SW_HIDE)` call
    /// as a normal hide; [`Self::hide_now`] keeps its restore behaviour.
    pub fn hide_without_restoring_focus(&mut self) -> ShowReport {
        let started = Instant::now();
        let hide = zug_platform::window_lifecycle::hide_window(self.hwnd);
        // Drop the previous-focus record: nothing may restore it later.
        self.previous_focus.record(None);
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        self.stats.hides += 1;
        self.state = WarmState::Hidden;
        self.focus_controller.set_visible(false);
        ShowReport {
            visible: false,
            elapsed_ms,
            within_budget: elapsed_ms <= INSTANT_SHOW_BUDGET_MS,
            evidence: vec![hide],
            state: self.state,
        }
    }
}

impl std::fmt::Debug for PreWarmWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreWarmWindow")
            .field("hwnd", &self.hwnd)
            .field("state", &self.state)
            .field("stats", &self.stats)
            .field("focus_controller", &self.focus_controller)
            .field("previous_focus", &self.previous_focus)
            .finish()
    }
}

/// Finds the HWND of the launcher window (title [`crate::WINDOW_TITLE`])
/// owned by this process, or `None` when there is none (headless tests).
///
/// The title lookup is the precise answer; when GPUI has not set the title
/// yet (or a future window kind drops it) the first top-level window owned by
/// this process is the launcher — there is only one — so it is used as the
/// fallback rather than leaving every Win32 call below with a `0` handle.
pub fn discover_main_hwnd() -> Option<isize> {
    #[cfg(windows)]
    {
        let pid = std::process::id();
        let windows = zug_platform::process_windows(pid);
        windows
            .iter()
            .copied()
            .find(|hwnd| zug_platform::window_title(*hwnd).as_deref() == Some(crate::WINDOW_TITLE))
            .or_else(|| windows.first().copied())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Window options for the pre-warmed hidden window: the same token geometry
/// as [`crate::window_options`], but created hidden and unfocused so the
/// window can be painted without ever appearing on screen.
///
/// DESK-03: desktop launcher only — a frameless floating popup (no
/// `WS_CAPTION`/`WS_SYSMENU`, no taskbar entry), non-resizable and
/// non-minimizable, with a transparent titlebar so the OS titlebar never
/// shows over the 750×474 glass.
///
/// CORE-04: the *initial* bounds are the real token placement (centered on the
/// work area, top at 22%), not `Bounds::centered(None, …)` which parks the
/// popup in the middle of the screen. GPUI skips its own placement call when
/// `show: false`, so these bounds are what a cold first launch and the first
/// painted frame use; `place_and_resize` re-pins the exact DPI-scaled physical
/// rect on every show afterwards. A host without a live monitor query (lab on
/// CI, headless tests) falls back to the centered default.
///
/// This default entry point uses [`MonitorTarget::Cursor`] at 100%. The
/// desktop launcher calls [`prewarm_window_options_for`] with the user's
/// `show_on_screen` + `interface_scale_pct` instead (CORE-22), so the very
/// first painted frame already lands on the configured screen at the
/// configured zoom — previously the first frame always used the cursor screen
/// at 100% and the next `place_and_resize` visibly snapped it.
pub fn prewarm_window_options(cx: &App) -> WindowOptions {
    prewarm_window_options_for(cx, MonitorTarget::Cursor, 100)
}

/// [`prewarm_window_options`] on `target`'s screen at `scale_pct` (clamped to
/// `50..=200` by the placement math).
pub fn prewarm_window_options_for(
    cx: &App,
    target: MonitorTarget,
    scale_pct: u32,
) -> WindowOptions {
    let mut options = WindowOptions {
        show: false,
        focus: false,
        kind: gpui::WindowKind::PopUp,
        window_decorations: Some(gpui::WindowDecorations::Client),
        is_resizable: false,
        is_minimizable: false,
        is_movable: true,
        titlebar: Some(gpui::TitlebarOptions {
            title: Some(crate::WINDOW_TITLE.into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        ..crate::window_options(cx)
    };
    if let Some(bounds) = prewarm_bounds(target, scale_pct, cx) {
        options.window_bounds = Some(WindowBounds::Windowed(bounds));
    }
    options
}

/// Converts the token placement on `target` into GPUI bounds for the pre-warm
/// window, or `None` when no monitor is available.
///
/// `placement_for_target_scaled` returns **physical** pixels while GPUI window
/// bounds are logical points, so the rect is divided by the monitor scale
/// factor, which is derived from the same work area + DPI the placement used
/// (DPI / 96, matching [`placement::physical_size`]).
fn prewarm_bounds(
    target: MonitorTarget,
    scale_pct: u32,
    _cx: &App,
) -> Option<Bounds<gpui::Pixels>> {
    let monitors = monitor::all_monitors();
    let (work_area, dpi) = crate::placement::resolve_target_monitor(
        target,
        monitor::cursor_position(),
        monitor::foreground_origin(),
        &monitors,
    )?;
    let placed = placement::placement_for_work_area_scaled(work_area, dpi, scale_pct);
    let factor = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    Some(Bounds::new(
        point(px(placed.x as f32 / factor), px(placed.y as f32 / factor)),
        size(
            px(placed.width as f32 / factor),
            px(placed.height as f32 / factor),
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zug_platform::window_lifecycle::LifecycleMode;

    // `lab_mode()` is process-wide, so toggling it below follows the same
    // pattern (and caveat) as `hotkey::tests`: force lab mode for the strict
    // dry-run evidence assertions, then restore the prior flag.
    fn restore_lab(prior_flag: bool) {
        zug_platform::set_lab_mode(prior_flag);
    }

    fn force_dry_run() -> bool {
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        prior_flag
    }

    #[test]
    fn cold_window_is_not_warm_and_toggle_shows_it() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        zug_platform::log().clear();
        let mut warm = PreWarmWindow::new(0x1234);
        assert_eq!(warm.state(), WarmState::Cold);
        assert!(!warm.is_warm());
        assert_eq!(warm.hwnd(), 0x1234);
        assert_eq!(warm.stats().shows, 0);

        warm.mark_painted();
        assert_eq!(warm.state(), WarmState::PrewarmedHidden);
        assert!(warm.is_warm());

        let report = warm.toggle();
        assert!(report.visible);
        assert_eq!(report.state, WarmState::Visible);
        assert_eq!(warm.state(), WarmState::Visible);
        assert_eq!(warm.stats().shows, 1);
        assert_eq!(warm.stats().warm_shows, 1);
        assert!(warm.stats().last_show_ms.is_some());
        assert!(warm.stats().max_show_ms >= 0.0);
        assert!(report.within_budget);
        // Instant-show sequence: ShowWindow + SetForegroundWindow + DwmFlush.
        assert_eq!(report.evidence.len(), 3);
        assert!(report
            .evidence
            .iter()
            .all(|call| { call.mode == LifecycleMode::DryRun && call.is_dry_run() }));
        assert_eq!(
            report.evidence[0].effect,
            zug_platform::SideEffect::new("ShowWindow", "hwnd=0x1234 cmd=SW_SHOW")
        );
        assert_eq!(
            report.evidence[1].effect,
            zug_platform::SideEffect::new("SetForegroundWindow", "hwnd=0x1234")
        );
        assert_eq!(
            report.evidence[2].effect,
            zug_platform::SideEffect::new("DwmFlush", "wait for DWM frame")
        );

        // Second toggle hides (never destroys).
        let hidden = warm.toggle();
        assert!(!hidden.visible);
        assert_eq!(hidden.state, WarmState::Hidden);
        assert_eq!(warm.state(), WarmState::Hidden);
        assert_eq!(warm.stats().hides, 1);
        assert_eq!(hidden.evidence.len(), 1);
        assert_eq!(
            hidden.evidence[0].effect,
            zug_platform::SideEffect::new("ShowWindow", "hwnd=0x1234 cmd=SW_HIDE")
        );

        // Third toggle shows again; show counter tracks.
        let shown_again = warm.toggle();
        assert!(shown_again.visible);
        assert_eq!(warm.stats().shows, 2);
        assert_eq!(warm.stats().warm_shows, 2);
        assert!(warm.stats().max_show_ms >= warm.stats().last_show_ms.expect("last show"));

        restore_lab(prior);
        zug_platform::log().clear();
    }

    #[test]
    fn warm_up_parks_hidden_and_marks_stats() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let mut warm = PreWarmWindow::new(0x1234);
        warm.mark_painted();
        let evidence = warm.warm_up();
        assert_eq!(warm.state(), WarmState::PrewarmedHidden);
        assert_eq!(warm.stats().hides, 1);
        assert_eq!(evidence.len(), 2);
        assert_eq!(
            evidence[0].effect,
            zug_platform::SideEffect::new("ShowWindow", "hwnd=0x1234 cmd=SW_HIDE")
        );
        assert_eq!(
            evidence[1].effect,
            zug_platform::SideEffect::new("DwmFlush", "wait for DWM frame")
        );
        restore_lab(prior);
    }

    #[test]
    fn null_hwnd_toggles_state_without_os_calls() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let mut warm = PreWarmWindow::new(0);
        warm.mark_painted();
        let report = warm.toggle();
        assert!(report.visible);
        assert_eq!(warm.state(), WarmState::Visible);
        // Dry-run with a null handle still records intents (platform probe).
        assert!(report.evidence.iter().all(|c| c.is_dry_run()));
        restore_lab(prior);
    }

    #[test]
    fn prewarm_options_stay_hidden_and_unfocused() {
        let cx = gpui::TestAppContext::single();
        let options = cx.update(|cx| prewarm_window_options(cx));
        let base = cx.update(|cx| crate::window_options(cx));
        assert!(!options.show, "pre-warmed window starts hidden");
        assert!(!options.focus, "pre-warmed window starts unfocused");
        assert_eq!(options.is_resizable, base.is_resizable);
        assert_eq!(options.window_background, base.window_background);
        assert_eq!(
            options.window_bounds.as_ref().map(|b| b.get_bounds().size),
            base.window_bounds.as_ref().map(|b| b.get_bounds().size)
        );
    }

    #[test]
    fn prewarm_options_are_frameless_popup() {
        let cx = gpui::TestAppContext::single();
        let options = cx.update(|cx| prewarm_window_options(cx));
        // DESK-03: frameless floating popup, exactly 750×474.
        assert_eq!(options.kind, gpui::WindowKind::PopUp);
        assert_eq!(
            options.window_decorations,
            Some(gpui::WindowDecorations::Client)
        );
        assert!(!options.is_resizable, "popup must not resize");
        assert!(!options.is_minimizable, "popup must not minimize");
        assert!(options.is_movable, "popup stays draggable");
        let titlebar = options.titlebar.as_ref().expect("popup titlebar");
        assert_eq!(
            titlebar.title.as_ref().map(ToString::to_string),
            Some(crate::WINDOW_TITLE.to_owned())
        );
        assert!(titlebar.appears_transparent, "no OS titlebar over glass");
        assert!(titlebar.traffic_light_position.is_none());
        let size = options
            .window_bounds
            .as_ref()
            .map(|b| b.get_bounds().size)
            .expect("token bounds");
        assert_eq!(size.width, gpui::px(750.0));
        assert_eq!(size.height, gpui::px(474.0));
    }

    #[test]
    fn prewarm_options_follow_the_configured_screen_and_scale() {
        let cx = gpui::TestAppContext::single();
        let monitors = monitor::all_monitors();
        if monitors.is_empty() {
            // No live monitor query on this host: both entry points fall back
            // to the centered default, which is the documented behaviour.
            return;
        }
        // CORE-22: the first painted frame already honours the configured
        // interface scale instead of always using 100% (the old hardcoded
        // `prewarm_bounds(MonitorTarget::Cursor, 100, cx)`).
        let options = cx.update(|cx| prewarm_window_options_for(cx, MonitorTarget::Primary, 150));
        let size = options
            .window_bounds
            .as_ref()
            .map(|b| b.get_bounds().size)
            .expect("a resolved monitor yields token bounds");
        // GPUI bounds are logical points, so the scale composes with DPI and
        // the size is the token size times the scale percentage.
        assert_eq!(size.width, gpui::px(1125.0));
        assert_eq!(size.height, gpui::px(711.0));
        // 100% on the same target is exactly the base token size.
        let base = cx.update(|cx| prewarm_window_options_for(cx, MonitorTarget::Primary, 100));
        let base_size = base
            .window_bounds
            .as_ref()
            .map(|b| b.get_bounds().size)
            .expect("token bounds");
        assert_eq!(base_size.width, gpui::px(750.0));
        assert_eq!(base_size.height, gpui::px(474.0));
        // The default entry point still means "cursor screen at 100%".
        assert_eq!(
            cx.update(|cx| prewarm_window_options_for(cx, MonitorTarget::Cursor, 100))
                .window_bounds
                .as_ref()
                .map(|b| b.get_bounds().size),
            cx.update(|cx| prewarm_window_options(cx))
                .window_bounds
                .as_ref()
                .map(|b| b.get_bounds().size)
        );
    }

    #[test]
    fn budget_and_state_helpers() {
        assert_eq!(INSTANT_SHOW_BUDGET_MS, 16.0);
        assert!(WarmState::PrewarmedHidden.is_warm());
        assert!(WarmState::Visible.is_warm());
        assert!(WarmState::Hidden.is_warm());
        assert!(!WarmState::Cold.is_warm());
        assert!(!WarmState::Cold.is_visible());
        assert!(!WarmState::PrewarmedHidden.is_visible());
        assert!(!WarmState::Hidden.is_visible());
        assert!(WarmState::Visible.is_visible());
        assert_eq!(WarmState::default(), WarmState::Cold);

        let mut warm = PreWarmWindow::new(0x99);
        warm.set_hwnd(0x77);
        assert_eq!(warm.hwnd(), 0x77);
    }

    #[test]
    fn show_captures_previous_focus_and_hide_restores_it() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        zug_platform::log().clear();
        let mut warm = PreWarmWindow::new(0x1234);
        warm.mark_painted();
        // Show captures the previous foreground (the probe logs a
        // `GetForegroundWindow` dry-run call) — and the show evidence
        // is untouched by it.
        let report = warm.show_now();
        assert!(report.visible);
        assert_eq!(report.evidence.len(), 3, "show evidence unchanged");
        assert!(
            zug_platform::log()
                .entries()
                .iter()
                .any(|entry| entry.api == "GetForegroundWindow"),
            "show must probe the foreground before showing (CORE-06)"
        );
        // Hide: the tracker's hide is the single evidence entry; the
        // restore is consumed.
        let hidden = warm.hide_now();
        assert!(!hidden.visible);
        assert_eq!(hidden.evidence.len(), 1, "hide evidence unchanged");
        assert_eq!(
            hidden.evidence[0].effect,
            zug_platform::SideEffect::new("ShowWindow", "hwnd=0x1234 cmd=SW_HIDE")
        );
        assert!(warm.previous_focus().previous().is_none());
        restore_lab(prior);
        zug_platform::log().clear();
    }

    #[test]
    fn hiding_without_restoring_focus_discards_the_record() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let mut warm = PreWarmWindow::new(0x1234);
        warm.mark_painted();
        warm.show_now();
        // Pretend the user came from app 0x4321.
        warm.previous_focus.record(Some(0x4321));
        assert_eq!(warm.previous_focus().previous(), Some(0x4321));
        let report = warm.hide_without_restoring_focus();
        assert!(!report.visible);
        assert_eq!(report.state, WarmState::Hidden);
        assert_eq!(warm.stats().hides, 1);
        assert_eq!(report.evidence.len(), 1, "only the hide is recorded");
        assert_eq!(
            report.evidence[0].effect,
            zug_platform::SideEffect::new("ShowWindow", "hwnd=0x1234 cmd=SW_HIDE")
        );
        assert_eq!(
            warm.previous_focus().previous(),
            None,
            "the previous target is discarded, never restored"
        );
        assert!(
            !zug_platform::log()
                .entries()
                .iter()
                .any(|entry| entry.api == "SetForegroundWindow" && entry.detail.contains("0x4321")),
            "no SetForegroundWindow(previous) call may happen"
        );
        // A later plain hide has nothing left to restore.
        let hidden = warm.hide_now();
        assert!(hidden
            .evidence
            .iter()
            .all(|call| call.effect.api != "SetForegroundWindow"));
        restore_lab(prior);
        zug_platform::log().clear();
    }

    #[test]
    fn focus_events_hide_when_policy_decides_and_pinned_stays_open() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let mut warm = PreWarmWindow::new(0x1234);
        warm.mark_painted();
        let _ = warm.show_now();
        assert!(warm.state().is_visible());
        // Unpinned deactivation hides.
        let report = warm
            .on_focus_event(PlatformFocusEvent::Deactivated)
            .expect("deactivation hides a visible window");
        assert!(!report.visible);
        assert_eq!(warm.state(), WarmState::Hidden);
        // A pinned window keeps open across deactivation.
        let _ = warm.show_now();
        warm.focus_controller_mut()
            .set_policy(FocusLossPolicy::new().with_pinned(true));
        assert!(warm
            .on_focus_event(PlatformFocusEvent::Deactivated)
            .is_none());
        assert!(warm.state().is_visible());
        // Activations never hide.
        assert!(warm.on_focus_event(PlatformFocusEvent::Activated).is_none());
        assert!(warm.state().is_visible());
        // Compact sync reaches the policy.
        warm.set_compact_mode(true);
        assert!(warm.focus_controller().policy().compact_mode);
        restore_lab(prior);
    }
}
