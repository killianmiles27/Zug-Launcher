//! CORE-03 — pre-warmed hidden window + instant show.
//!
//! Safe wrappers over the Win32 calls that drive a window which was created
//! at boot and parked hidden (`show: false` in GPUI). Every wrapper is
//! dry-run aware: in dry-run mode (which lab mode always is, AGENTS.md §2.4)
//! the intent is recorded in [`crate::log`] and nothing touches the OS; in a
//! real run the call executes and is recorded in [`crate::applied`]. Both
//! paths return [`LifecycleCall`] evidence so callers (and tests) can tell
//! exactly what happened.
//!
//! `hwnd == 0` means "no window to drive" (headless test context, or HWND
//! discovery failed): in that case no OS call is made in any mode and the
//! wrapper returns [`LifecycleMode::Unsupported`] evidence with the reason.

use crate::{applied, skip_if_dry_run, SideEffect};

/// `SW_HIDE` (`SHOW_WINDOW_CMD` value mirrored from
/// `windows::Win32::UI::WindowsAndMessaging`).
pub const SW_HIDE: i32 = 0;
/// `SW_SHOW`.
pub const SW_SHOW: i32 = 5;
/// `SW_SHOWNOACTIVATE`.
pub const SW_SHOWNOACTIVATE: i32 = 4;

/// Which `ShowWindow` command to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShowCommand {
    /// `SW_HIDE`: park the window without destroying it.
    Hide,
    /// `SW_SHOW`: make the window visible (the hotkey show path).
    Show,
    /// `SW_SHOWNOACTIVATE`: show without taking focus (lab windows only).
    ShowNoActivate,
}

impl ShowCommand {
    /// The `SHOW_WINDOW_CMD` value for the real Win32 call.
    pub fn win32(self) -> i32 {
        match self {
            Self::Hide => SW_HIDE,
            Self::Show => SW_SHOW,
            Self::ShowNoActivate => SW_SHOWNOACTIVATE,
        }
    }

    /// The `cmd=` token used in dry-run / applied log lines.
    pub fn name(self) -> &'static str {
        match self {
            Self::Hide => "SW_HIDE",
            Self::Show => "SW_SHOW",
            Self::ShowNoActivate => "SW_SHOWNOACTIVATE",
        }
    }
}

/// How a [`LifecycleCall`] was carried out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LifecycleMode {
    /// Dry-run: the intent was logged, no OS call was made.
    DryRun,
    /// Applied: the real Win32 call ran.
    Applied,
    /// Unsupported: no window handle, or a non-Windows build outside dry-run.
    Unsupported,
}

/// Evidence of one window-lifecycle Win32 call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LifecycleCall {
    /// The exact call that was (or would be) made.
    pub effect: SideEffect,
    /// Whether it was suppressed, executed, or refused.
    pub mode: LifecycleMode,
    /// `true` when the call succeeded (for dry-run intents, `true` means the
    /// intent was recorded — there is nothing to fail).
    pub ok: bool,
}

impl LifecycleCall {
    /// `true` when this call was a dry-run record.
    pub fn is_dry_run(&self) -> bool {
        self.mode == LifecycleMode::DryRun
    }

    /// `true` when the real Win32 call actually ran.
    pub fn is_applied(&self) -> bool {
        self.mode == LifecycleMode::Applied
    }
}

fn unsupported(api: &str, detail: String) -> LifecycleCall {
    LifecycleCall {
        effect: SideEffect::new(api, detail),
        mode: LifecycleMode::Unsupported,
        ok: false,
    }
}

/// Runs `ShowWindow` with `cmd` on `hwnd`.
///
/// Dry-run logs `ShowWindow` and returns [`LifecycleMode::DryRun`]; a real run
/// on Windows calls `ShowWindow`, records the call in [`crate::applied`] and
/// returns [`LifecycleMode::Applied`]. `hwnd == 0` never reaches the OS.
pub fn show_window(hwnd: isize, cmd: ShowCommand) -> LifecycleCall {
    let detail = format!("hwnd=0x{hwnd:X} cmd={}", cmd.name());
    if skip_if_dry_run("ShowWindow", detail.clone()) {
        return LifecycleCall {
            effect: SideEffect::new("ShowWindow", detail),
            mode: LifecycleMode::DryRun,
            ok: true,
        };
    }
    if hwnd == 0 {
        return unsupported("ShowWindow", "hwnd=0x0 (no window handle)".to_owned());
    }
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{ShowWindow, SHOW_WINDOW_CMD},
        };
        // SAFETY: Win32 validates the supplied window handle.
        let ok =
            unsafe { ShowWindow(HWND(hwnd as *mut _), SHOW_WINDOW_CMD(cmd.win32())) }.as_bool();
        applied().record("ShowWindow", detail.clone());
        LifecycleCall {
            effect: SideEffect::new("ShowWindow", detail),
            mode: LifecycleMode::Applied,
            ok,
        }
    }
    #[cfg(not(windows))]
    {
        unsupported("ShowWindow", detail)
    }
}

/// Parks `hwnd` with `ShowWindow(SW_HIDE)`: the window is hidden, not
/// destroyed, so the next hotkey show is just a `ShowWindow` again.
pub fn hide_window(hwnd: isize) -> LifecycleCall {
    show_window(hwnd, ShowCommand::Hide)
}

/// Shows `hwnd` with `ShowWindow(SW_SHOW)` (the show half of the instant-show
/// sequence). Does not change foreground; see [`set_foreground_window`].
pub fn show_activate(hwnd: isize) -> LifecycleCall {
    show_window(hwnd, ShowCommand::Show)
}

/// Brings `hwnd` to the foreground with `SetForegroundWindow`.
///
/// The hotkey handler holds foreground rights when it runs (the process that
/// received the hotkey may change the foreground), so this succeeds where a
/// plain background call would often be refused by the foreground lock.
pub fn set_foreground_window(hwnd: isize) -> LifecycleCall {
    let detail = format!("hwnd=0x{hwnd:X}");
    if skip_if_dry_run("SetForegroundWindow", detail.clone()) {
        return LifecycleCall {
            effect: SideEffect::new("SetForegroundWindow", detail),
            mode: LifecycleMode::DryRun,
            ok: true,
        };
    }
    if hwnd == 0 {
        return unsupported(
            "SetForegroundWindow",
            "hwnd=0x0 (no window handle)".to_owned(),
        );
    }
    #[cfg(windows)]
    {
        use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::SetForegroundWindow};
        // SAFETY: Win32 validates the supplied window handle.
        let ok = unsafe { SetForegroundWindow(HWND(hwnd as *mut _)) }.as_bool();
        applied().record("SetForegroundWindow", detail.clone());
        LifecycleCall {
            effect: SideEffect::new("SetForegroundWindow", detail),
            mode: LifecycleMode::Applied,
            ok,
        }
    }
    #[cfg(not(windows))]
    {
        unsupported("SetForegroundWindow", detail)
    }
}

/// Blocks until the Desktop Window Manager has produced the next frame.
///
/// Included in the instant-show sequence so "visible" means a frame really
/// reached the screen, not just that `ShowWindow` returned. Dry-run logs the
/// intent; a real run calls `DwmFlush`.
pub fn dwm_flush() -> LifecycleCall {
    let detail = "wait for DWM frame";
    if skip_if_dry_run("DwmFlush", detail) {
        return LifecycleCall {
            effect: SideEffect::new("DwmFlush", detail),
            mode: LifecycleMode::DryRun,
            ok: true,
        };
    }
    #[cfg(windows)]
    {
        use windows::Win32::Graphics::Dwm::DwmFlush;
        // DwmFlush takes no arguments and cannot fail for a bad handle; the
        // HRESULT is reported but `ok` only tells the caller the call ran.
        let result = unsafe { DwmFlush() };
        applied().record("DwmFlush", detail);
        LifecycleCall {
            effect: SideEffect::new("DwmFlush", detail),
            mode: LifecycleMode::Applied,
            ok: result.is_ok(),
        }
    }
    #[cfg(not(windows))]
    {
        unsupported("DwmFlush", detail.to_owned())
    }
}

/// The instant-show sequence for a hotkey trigger, in order:
/// `ShowWindow(SW_SHOW)` → `SetForegroundWindow` → `DwmFlush`.
///
/// Runs synchronously: the first frame was already painted while the window
/// waited hidden, so the only work here is making that frame visible. Always
/// returns all three evidence entries, even when one of them fails, so the
/// caller can report exactly which step did not land.
pub fn show_instant(hwnd: isize) -> [LifecycleCall; 3] {
    let show = show_window(hwnd, ShowCommand::Show);
    let foreground = set_foreground_window(hwnd);
    let flush = dwm_flush();
    [show, foreground, flush]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn show_command_win32_values_match_windows_rs() {
        assert_eq!(SW_HIDE, 0);
        assert_eq!(SW_SHOW, 5);
        assert_eq!(SW_SHOWNOACTIVATE, 4);
        assert_eq!(ShowCommand::Hide.win32(), SW_HIDE);
        assert_eq!(ShowCommand::Show.win32(), SW_SHOW);
        assert_eq!(ShowCommand::ShowNoActivate.win32(), SW_SHOWNOACTIVATE);
        assert_eq!(ShowCommand::Hide.name(), "SW_HIDE");
        assert_eq!(ShowCommand::Show.name(), "SW_SHOW");
        assert_eq!(ShowCommand::ShowNoActivate.name(), "SW_SHOWNOACTIVATE");
    }

    // Lab mode is process-wide, so tests that toggle it run one at a time
    // (see `crate::LAB_SWITCH`).
    //
    // The wrappers record through `skip_if_dry_run`, whose log line is only
    // observable via the dry-run hook, so every test below registers a hook
    // that captures the upcoming entries and then forces dry-run with
    // `set_lab_mode(true)`.

    #[test]
    fn wrappers_record_exact_calls_in_dry_run() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_lab = crate::lab_mode();
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = captured.clone();
        crate::register_dry_run_hook(move |entry| {
            if entry.detail.contains("hwnd=0x1234") || entry.api == "DwmFlush" {
                sink.lock().unwrap().push(entry.clone());
            }
        });
        crate::set_lab_mode(true);
        crate::log().clear();

        let hide = hide_window(0x1234);
        assert_eq!(hide.mode, LifecycleMode::DryRun);
        assert!(hide.is_dry_run());
        assert!(hide.ok);
        assert_eq!(
            hide.effect,
            SideEffect::new("ShowWindow", "hwnd=0x1234 cmd=SW_HIDE")
        );

        let show = show_activate(0x1234);
        assert_eq!(
            show.effect,
            SideEffect::new("ShowWindow", "hwnd=0x1234 cmd=SW_SHOW")
        );
        assert_eq!(show.mode, LifecycleMode::DryRun);

        let fg = set_foreground_window(0x1234);
        assert_eq!(
            fg.effect,
            SideEffect::new("SetForegroundWindow", "hwnd=0x1234")
        );
        assert_eq!(fg.mode, LifecycleMode::DryRun);

        let flush = dwm_flush();
        assert_eq!(
            flush.effect,
            SideEffect::new("DwmFlush", "wait for DWM frame")
        );
        assert_eq!(flush.mode, LifecycleMode::DryRun);

        let seq = show_instant(0x1234);
        assert_eq!(seq.len(), 3);
        assert_eq!(
            seq[0].effect,
            SideEffect::new("ShowWindow", "hwnd=0x1234 cmd=SW_SHOW")
        );
        assert_eq!(
            seq[1].effect,
            SideEffect::new("SetForegroundWindow", "hwnd=0x1234")
        );
        assert_eq!(
            seq[2].effect,
            SideEffect::new("DwmFlush", "wait for DWM frame")
        );

        let entries = captured.lock().unwrap();
        // hide(1) + show(1) + fg(1) + flush(1) + seq(3) = 7
        assert_eq!(entries.len(), 7, "{entries:?}");
        drop(entries);
        crate::clear_dry_run_hooks();
        crate::log().clear();
        crate::set_lab_mode(prior_lab && !prior_env);
    }

    #[test]
    fn null_hwnd_never_reaches_the_os() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_lab = crate::lab_mode();
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();
        // Dry-run with a null handle still records an intent (explicit probe).
        crate::set_lab_mode(true);
        crate::log().clear();
        let probe = show_window(0, ShowCommand::Show);
        assert_eq!(probe.mode, LifecycleMode::DryRun);
        assert!(crate::log()
            .entries()
            .iter()
            .any(|e| e.api == "ShowWindow" && e.detail.contains("hwnd=0x0")));
        crate::log().clear();

        // Outside dry-run the null handle is refused as Unsupported.
        crate::set_lab_mode(false);
        if !prior_env && !prior_lab {
            let refused = show_window(0, ShowCommand::Show);
            assert_eq!(refused.mode, LifecycleMode::Unsupported);
            assert!(!refused.ok);
            let refused_fg = set_foreground_window(0);
            assert_eq!(refused_fg.mode, LifecycleMode::Unsupported);
            // DwmFlush takes no handle, so it still runs (or records) in any mode.
            let flush = dwm_flush();
            assert!(matches!(
                flush.mode,
                LifecycleMode::Applied | LifecycleMode::DryRun
            ));
        }
        crate::set_lab_mode(prior_lab && !prior_env);
    }
}
