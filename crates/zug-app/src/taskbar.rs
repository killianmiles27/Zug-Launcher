//! CORE-14 — Automatically show the taskbar while the launcher is open.
//!
//! Raycast parity (v2.2): an auto-hidden taskbar reveals itself while
//! the launcher is open and returns to hidden when it closes.
//!
//! Two halves, deliberately separable:
//!
//! 1. **Pure decision** ([`AppBarState`], [`should_reveal`]): the
//!    `SHAppBarMessage(ABM_GETSTATE)` result says whether the taskbar is
//!    auto-hiding; the controller reveals only when auto-hide is on *and*
//!    the setting is enabled. Unit tests feed it synthetic states — no
//!    taskbar on the test machine is ever touched.
//! 2. **Guarded Win32** ([`query_appbar_state`], [`TaskbarController`]):
//!    finding `Shell_TrayWnd` and showing/hiding it are side effects, so
//!    they go through [`zug_platform::skip_if_dry_run`] FIRST and record
//!    their intent in the dry-run log. In lab mode (always dry-run) the
//!    query reports "not auto-hide" and the controller never reveals, so
//!    lab runs can't move the user's real taskbar.
//!
//! Wiring: [`main.rs`](../../src/main.rs) (non-lab only) calls
//! [`TaskbarController::on_launcher_open`] after the hotkey show and
//! [`TaskbarController::on_launcher_close`] after the hide, so the
//! reveal is tied to the window lifecycle, not to a timer.

/// `ABM_GETSTATE` — query the taskbar state.
pub const ABM_GETSTATE: u32 = 4;
/// `ABS_AUTOHIDE` — the taskbar is auto-hiding (hint bit).
pub const ABS_AUTOHIDE: usize = 0x1;
/// `ABS_ALWAYSONTOP` — the taskbar sits above other windows.
pub const ABS_ALWAYSONTOP: usize = 0x2;

/// Window class of the taskbar, for `FindWindowW`.
pub const TASKBAR_CLASS: &str = "Shell_TrayWnd";

/// Taskbar state decoded from `ABM_GETSTATE`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AppBarState {
    /// `true` when the user enabled auto-hide.
    pub auto_hide: bool,
    /// `true` when the taskbar is always on top.
    pub always_on_top: bool,
}

impl AppBarState {
    /// Decodes the `SHAppBarMessage(ABM_GETSTATE)` return bits.
    pub fn from_getstate(result: usize) -> Self {
        Self {
            auto_hide: result & ABS_AUTOHIDE != 0,
            always_on_top: result & ABS_ALWAYSONTOP != 0,
        }
    }

    /// The `ABM_GETSTATE` encoding of this state (canonical, for tests).
    pub fn to_getstate(self) -> usize {
        let mut bits = 0_usize;
        if self.auto_hide {
            bits |= ABS_AUTOHIDE;
        }
        if self.always_on_top {
            bits |= ABS_ALWAYSONTOP;
        }
        bits
    }
}

/// Whether the taskbar must be revealed for `state` when the setting
/// (`enabled`) is on: Raycast parity reveals only auto-hidden taskbars —
/// an always-visible taskbar needs no reveal and must not be re-shown.
pub fn should_reveal(state: AppBarState, enabled: bool) -> bool {
    enabled && state.auto_hide
}

/// What one lifecycle step did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarOutcome {
    /// The setting is off: nothing to do (Raycast "auto-show off").
    Disabled,
    /// The taskbar is not auto-hiding: nothing to reveal.
    NotAutoHide,
    /// The taskbar was revealed (and we now own the restore).
    Revealed,
    /// Already revealed by this controller: idempotent, no OS call.
    AlreadyRevealed,
    /// Reveal failed (no taskbar handle, or the show call failed).
    RevealFailed,
    /// The taskbar we revealed was hidden again (restore complete).
    Restored,
    /// Nothing was revealed by this controller: nothing to restore.
    NothingToRestore,
}

impl TaskbarOutcome {
    /// `true` when the taskbar is visible after the step.
    pub fn taskbar_visible(self) -> bool {
        matches!(self, Self::Revealed | Self::AlreadyRevealed)
    }

    /// `true` when an OS call was made (or would be, in dry-run).
    pub fn made_os_call(self) -> bool {
        matches!(self, Self::Revealed | Self::Restored)
    }
}

/// The launcher-open taskbar controller: lifecycle hook + setting toggle.
///
/// `enabled` is the Raycast-parity setting (default on): with auto-hide
/// on, opening the launcher shows the taskbar; closing re-hides it. The
/// controller tracks whether it performed the reveal, so the restore is
/// strictly paired — it never hides a taskbar it didn't show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskbarController {
    enabled: bool,
    revealed: bool,
    /// Reveals performed (diagnostics).
    reveals: u64,
    /// Restores performed (diagnostics).
    restores: u64,
}

impl TaskbarController {
    /// A controller with the feature `enabled` (Raycast default: on).
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            revealed: false,
            reveals: 0,
            restores: 0,
        }
    }

    /// Whether the feature is enabled.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Sets the feature toggle (keeps the reveal bookkeeping).
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Whether this controller currently owns a revealed taskbar.
    pub fn is_revealed(&self) -> bool {
        self.revealed
    }

    /// Reveals performed so far.
    pub fn reveals(&self) -> u64 {
        self.reveals
    }

    /// Restores performed so far.
    pub fn restores(&self) -> u64 {
        self.restores
    }

    /// Launcher opened: query the app-bar state and reveal when the pure
    /// decision says so. This is the lifecycle entry point `main.rs`
    /// calls after the hotkey show (non-lab only).
    pub fn on_launcher_open(&mut self) -> TaskbarOutcome {
        self.check_and_reveal()
    }

    /// Launcher closed: hide the taskbar iff this controller revealed
    /// it. Called after the hotkey hide (non-lab only).
    pub fn on_launcher_close(&mut self) -> TaskbarOutcome {
        self.restore()
    }

    /// Queries the live app-bar state and reveals on decision.
    pub fn check_and_reveal(&mut self) -> TaskbarOutcome {
        let state = query_appbar_state();
        let hwnd = if should_reveal(state, self.enabled) {
            find_taskbar_window()
        } else {
            None
        };
        self.reveal_for(state, hwnd)
    }

    /// Reveal step with an already-queried `(state, hwnd)`: the pure
    /// decision plus the side effect. Split out so unit tests can feed
    /// synthetic states without a real taskbar.
    pub fn reveal_for(&mut self, state: AppBarState, hwnd: Option<isize>) -> TaskbarOutcome {
        if !self.enabled {
            return TaskbarOutcome::Disabled;
        }
        if !should_reveal(state, true) {
            return TaskbarOutcome::NotAutoHide;
        }
        if self.revealed {
            return TaskbarOutcome::AlreadyRevealed;
        }
        let Some(hwnd) = hwnd else {
            return TaskbarOutcome::RevealFailed;
        };
        if is_taskbar_already_visible_native(hwnd) {
            // Taskbar was already visible (e.g. pointer hover); do not take
            // ownership so closing later won't forcibly hide it.
            return TaskbarOutcome::NotAutoHide;
        }
        if show_taskbar(hwnd, true) {
            self.revealed = true;
            self.reveals += 1;
            TaskbarOutcome::Revealed
        } else {
            TaskbarOutcome::RevealFailed
        }
    }

    /// Hides the taskbar iff this controller revealed it.
    pub fn restore(&mut self) -> TaskbarOutcome {
        self.restore_for(find_taskbar_window())
    }

    /// Restore step with an already-found handle (see [`Self::reveal_for`]
    /// for the split). The paired hide: the controller only ever hides a
    /// taskbar it revealed, and a failed hide keeps ownership so a later
    /// close retries.
    pub fn restore_for(&mut self, hwnd: Option<isize>) -> TaskbarOutcome {
        if !self.revealed {
            return TaskbarOutcome::NothingToRestore;
        }
        let ok = match hwnd {
            Some(hwnd) => show_taskbar(hwnd, false),
            None => false,
        };
        if ok {
            self.revealed = false;
            self.restores += 1;
            TaskbarOutcome::Restored
        } else {
            // Keep `revealed` so a later close retries; counts no restore.
            TaskbarOutcome::NothingToRestore
        }
    }
}

impl Default for TaskbarController {
    fn default() -> Self {
        Self::new(true)
    }
}

impl Drop for TaskbarController {
    fn drop(&mut self) {
        if self.revealed {
            let _ = self.restore();
        }
    }
}

// ── Guarded Win32 ──

/// Queries the live app-bar state via `SHAppBarMessage(ABM_GETSTATE)`.
///
/// Read-only, but still dry-run-aware: in lab mode (always dry-run) the
/// intent is logged and the state reports "not auto-hide", so a lab run
/// can never reason itself into touching the real taskbar — the
/// controller then reports [`TaskbarOutcome::NotAutoHide`] and the shell
/// proceeds exactly as if no taskbar logic existed.
pub fn query_appbar_state() -> AppBarState {
    if zug_platform::skip_if_dry_run(
        "SHAppBarMessage",
        "dwMessage=ABM_GETSTATE (taskbar auto-hide query)",
    ) {
        return AppBarState::default();
    }
    #[cfg(windows)]
    {
        use windows::Win32::UI::Shell::{SHAppBarMessage, APPBARDATA};
        let mut appbar = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };
        // SAFETY: `appbar` points at valid storage for the call duration;
        // SHAppBarMessage only reads `cbSize`-prefixed fields for GETSTATE.
        let result = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut appbar as *mut APPBARDATA) };
        AppBarState::from_getstate(result)
    }
    #[cfg(not(windows))]
    {
        AppBarState::default()
    }
}

/// Finds the `Shell_TrayWnd` taskbar window, or `None` when absent.
///
/// Dry-run-aware like [`query_appbar_state`]: in lab mode the intent is
/// logged and `None` is returned (the dry-run log is the assertion
/// surface; [`TaskbarController::reveal_for`] is where tests inject a
/// fake handle).
pub fn find_taskbar_window() -> Option<isize> {
    if zug_platform::skip_if_dry_run("FindWindowW", "lpClassName=Shell_TrayWnd lpWindowName=NULL") {
        return None;
    }
    #[cfg(windows)]
    {
        use windows::{core::w, Win32::UI::WindowsAndMessaging::FindWindowW};
        // SAFETY: the class name is a valid static C string; NULL window
        // name matches the single taskbar.
        let hwnd = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) };
        match hwnd {
            Ok(hwnd) if !hwnd.0.is_null() => Some(hwnd.0 as isize),
            _ => None,
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Checks live window visibility ONLY when NOT in dry-run (so dry-run/lab
/// tests with synthetic `hwnd` values never query Win32).
fn is_taskbar_already_visible_native(hwnd: isize) -> bool {
    if zug_platform::lab_mode() || zug_platform::dry_run_enabled() {
        return false;
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;
        // SAFETY: `hwnd` was returned by `FindWindowW` outside dry-run.
        unsafe { IsWindowVisible(HWND(hwnd as *mut _)).as_bool() }
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        false
    }
}

/// Shows (`show=true`) or hides (`show=false`) the taskbar window.
///
/// Gated by [`zug_platform::skip_if_dry_run`] BEFORE any OS call: in lab
/// mode (always dry-run) the exact `ShowWindow` intent is recorded and
/// `true` is returned (dry-run "succeeds"), which is what makes the
/// controller's dry-run evidence assertable. Note that Win32 `ShowWindow`
/// returns *previous* visibility (zero when revealing an already-hidden
/// taskbar), so the native branch validates `IsWindow` and checks
/// resulting `IsWindowVisible` state instead of `ShowWindow`'s return bool.
pub fn show_taskbar(hwnd: isize, show: bool) -> bool {
    let command = if show { "SW_SHOW" } else { "SW_HIDE" };
    if zug_platform::skip_if_dry_run(
        "ShowWindow",
        format!("hwnd=0x{hwnd:X} cmd={command} window=Shell_TrayWnd"),
    ) {
        return true;
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            IsWindow, IsWindowVisible, ShowWindow, SW_HIDE, SW_SHOWNA,
        };
        let handle = HWND(hwnd as *mut _);
        // SAFETY: `IsWindow` validates `handle` before use.
        if !unsafe { IsWindow(Some(handle)).as_bool() } {
            return false;
        }
        // SAFETY: `handle` is a validated taskbar HWND; `ShowWindow` returns
        // *previous* visibility (false when transitioning hidden → visible),
        // so we verify the resulting visibility below instead.
        unsafe {
            let _ = ShowWindow(handle, if show { SW_SHOWNA } else { SW_HIDE });
        }
        unsafe { IsWindowVisible(handle).as_bool() == show }
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn getstate_bits_round_trip() {
        for state in [
            AppBarState::default(),
            AppBarState {
                auto_hide: true,
                always_on_top: false,
            },
            AppBarState {
                auto_hide: false,
                always_on_top: true,
            },
            AppBarState {
                auto_hide: true,
                always_on_top: true,
            },
        ] {
            assert_eq!(AppBarState::from_getstate(state.to_getstate()), state);
        }
        assert_eq!(ABS_AUTOHIDE, 0x1);
        assert_eq!(ABS_ALWAYSONTOP, 0x2);
        assert_eq!(ABM_GETSTATE, 4);
        assert!(AppBarState::from_getstate(0x1).auto_hide);
        assert!(!AppBarState::from_getstate(0x2).auto_hide);
    }

    #[test]
    fn pure_decision_reveals_only_auto_hide_when_enabled() {
        let auto_hide = AppBarState {
            auto_hide: true,
            always_on_top: true,
        };
        let always_visible = AppBarState {
            auto_hide: false,
            always_on_top: true,
        };
        assert!(should_reveal(auto_hide, true));
        assert!(!should_reveal(always_visible, true));
        assert!(!should_reveal(auto_hide, false), "setting off wins");
        assert!(!should_reveal(always_visible, false));
    }

    #[test]
    fn disabled_controller_never_reveals() {
        let _guard = crate::lab::lab_test_guard();
        let prior_flag = force_dry_run();
        let mut controller = TaskbarController::new(false);
        let outcome = controller.reveal_for(
            AppBarState {
                auto_hide: true,
                always_on_top: true,
            },
            Some(0x1234),
        );
        assert_eq!(outcome, TaskbarOutcome::Disabled);
        assert!(!controller.is_revealed());
        restore_lab(prior_flag);
    }

    #[test]
    fn not_auto_hide_never_touches_the_taskbar() {
        let _guard = crate::lab::lab_test_guard();
        let prior_flag = force_dry_run();
        zug_platform::log().clear();
        let mut controller = TaskbarController::new(true);
        let outcome = controller.reveal_for(AppBarState::default(), Some(0x1234));
        assert_eq!(outcome, TaskbarOutcome::NotAutoHide);
        assert!(zug_platform::log().is_empty(), "no ShowWindow intent");
        assert_eq!(controller.restore(), TaskbarOutcome::NothingToRestore);
        restore_lab(prior_flag);
    }

    #[test]
    fn reveal_logs_exact_showwindow_and_restore_hides_it() {
        let _guard = crate::lab::lab_test_guard();
        let prior_flag = force_dry_run();
        zug_platform::log().clear();
        let mut controller = TaskbarController::new(true);
        let auto_hide = AppBarState {
            auto_hide: true,
            always_on_top: true,
        };

        // Missing handle: reveal fails, nothing owned, nothing logged.
        assert_eq!(
            controller.reveal_for(auto_hide, None),
            TaskbarOutcome::RevealFailed
        );
        assert!(zug_platform::log().is_empty());

        // Reveal with a fake handle: dry-run logs the exact ShowWindow.
        let outcome = controller.reveal_for(auto_hide, Some(0x1234));
        assert_eq!(outcome, TaskbarOutcome::Revealed);
        assert!(outcome.taskbar_visible());
        assert!(outcome.made_os_call());
        assert!(controller.is_revealed());
        assert_eq!(controller.reveals(), 1);
        assert_eq!(
            zug_platform::log().entries(),
            vec![zug_platform::SideEffect::new(
                "ShowWindow",
                "hwnd=0x1234 cmd=SW_SHOW window=Shell_TrayWnd"
            )]
        );

        // Idempotent second reveal: no duplicate OS call.
        assert_eq!(
            controller.reveal_for(auto_hide, Some(0x1234)),
            TaskbarOutcome::AlreadyRevealed
        );
        assert_eq!(zug_platform::log().len(), 1);

        // Restore step with the handle: the paired hide is the exact
        // inverse of the reveal.
        assert_eq!(
            controller.restore_for(Some(0x1234)),
            TaskbarOutcome::Restored
        );
        assert!(!controller.is_revealed());
        assert_eq!(controller.restores(), 1);
        assert_eq!(
            zug_platform::log().entries()[1],
            zug_platform::SideEffect::new(
                "ShowWindow",
                "hwnd=0x1234 cmd=SW_HIDE window=Shell_TrayWnd"
            )
        );

        // restore() itself finds the handle first; in dry-run the find
        // returns None, so a restore with no handle keeps ownership and
        // logs the FindWindowW intent.
        let mut controller2 = TaskbarController::new(true);
        assert_eq!(
            controller2.reveal_for(auto_hide, Some(0x5678)),
            TaskbarOutcome::Revealed
        );
        assert_eq!(controller2.restore(), TaskbarOutcome::NothingToRestore);
        assert!(controller2.is_revealed(), "failed restore keeps ownership");
        assert_eq!(controller2.restores(), 0);
        assert_eq!(
            zug_platform::log().entries()[3],
            zug_platform::SideEffect::new(
                "FindWindowW",
                "lpClassName=Shell_TrayWnd lpWindowName=NULL"
            )
        );

        // show_taskbar reports dry-run "success"; off-dry-run real runs are
        // the coordinator's real-Windows check (AGENTS.md §4.5). Drop
        // controller2 before clearing the shared dry-run log so Drop's
        // restore attempt doesn't linger in subsequent tests.
        drop(controller2);
        restore_lab(prior_flag);
        zug_platform::log().clear();
    }

    #[test]
    fn lifecycle_matches_the_controller() {
        let _guard = crate::lab::lab_test_guard();
        let prior_flag = force_dry_run();
        let mut controller = TaskbarController::default();
        assert!(controller.enabled(), "Raycast default: on");
        // In lab (dry-run) the query reports not-auto-hide: open is a no-op.
        assert_eq!(controller.on_launcher_open(), TaskbarOutcome::NotAutoHide);
        assert_eq!(
            controller.on_launcher_close(),
            TaskbarOutcome::NothingToRestore
        );
        controller.set_enabled(false);
        assert!(!controller.enabled());
        assert_eq!(controller.on_launcher_open(), TaskbarOutcome::Disabled);
        restore_lab(prior_flag);
    }

    fn force_dry_run() -> bool {
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        prior_flag
    }

    fn restore_lab(prior_flag: bool) {
        zug_platform::set_lab_mode(prior_flag);
    }
}
