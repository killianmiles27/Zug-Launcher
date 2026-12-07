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
    /// Deferred: the call was deliberately skipped on the critical path (it
    /// would have blocked without changing the result). Nothing touched the
    /// OS, and nothing needs to: the evidence records why the work was
    /// unnecessary. Distinct from [`Self::Unsupported`], which means "could
    /// not do this here".
    Deferred,
    /// Unsupported: no window handle, or a non-Windows build outside dry-run.
    Unsupported,
}

impl LifecycleMode {
    /// `true` when the call was skipped on purpose (see [`Self::Deferred`]).
    pub fn is_deferred(self) -> bool {
        matches!(self, Self::Deferred)
    }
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

    /// `true` when the call was skipped on purpose (see
    /// [`LifecycleMode::Deferred`]).
    pub fn is_deferred(&self) -> bool {
        self.mode.is_deferred()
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
///
/// Deliberately does **not** trim the process working set. The old
/// `SetProcessWorkingSetSize(-1, -1)` hint paged out exactly the pre-warmed
/// pages the next show needs, so every Alt+Space paid a burst of soft faults
/// on the hot path while barely moving the `private_mb` metric the budget
/// cares about (EVALUATION_VS_RAYCAST.md Track 2, fix 3). Keeping the pages
/// resident is what makes the next show instant.
pub fn hide_window(hwnd: isize) -> LifecycleCall {
    show_window(hwnd, ShowCommand::Hide)
}

/// Pins `hwnd` to the topmost Z-order band (`HWND_TOPMOST`) without moving,
/// resizing, or changing activation. Dry-run logs the intent without calling
/// Win32.
pub fn set_topmost(hwnd: isize) -> LifecycleCall {
    let detail = format!("hwnd=0x{hwnd:X} topmost=true");
    if skip_if_dry_run("SetWindowPos", detail.clone()) {
        return LifecycleCall {
            effect: SideEffect::new("SetWindowPos", detail),
            mode: LifecycleMode::DryRun,
            ok: true,
        };
    }
    if hwnd == 0 {
        return unsupported("SetWindowPos", "hwnd=0x0 (no window handle)".to_owned());
    }
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{
                SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            },
        };
        let target = HWND(hwnd as *mut _);
        // SAFETY: Win32 validates the supplied window handle.
        let ok = unsafe {
            SetWindowPos(
                target,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        }
        .is_ok();
        applied().record("SetWindowPos", detail.clone());
        LifecycleCall {
            effect: SideEffect::new("SetWindowPos", detail),
            mode: LifecycleMode::Applied,
            ok,
        }
    }
    #[cfg(not(windows))]
    {
        unsupported("SetWindowPos", detail)
    }
}

/// Shows `hwnd` with `ShowWindow(SW_SHOW)` (the show half of the instant-show
/// sequence). Does not change foreground; see [`set_foreground_window`].
pub fn show_activate(hwnd: isize) -> LifecycleCall {
    show_window(hwnd, ShowCommand::Show)
}

/// Brings `hwnd` to the foreground, pins it `HWND_TOPMOST`, and locks Win32
/// keyboard focus onto it across thread boundaries.
///
/// On Windows 11, a bare `SetForegroundWindow` from a background/timer wakeup
/// is often rejected by the foreground lock timeout, leaving the launcher
/// visible while keystrokes still go to the previous app. Outside dry-run/lab,
/// this attaches to the current foreground window's input queue via an RAII
/// `AttachThreadInput` guard, pins `HWND_TOPMOST`, calls `BringWindowToTop` +
/// `SetForegroundWindow` + `SetActiveWindow` + `SetFocus`, and falls back to
/// `SwitchToThisWindow` if the foreground lock still held.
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
        use windows::Win32::{
            Foundation::HWND,
            System::Threading::{AttachThreadInput, GetCurrentThreadId},
            UI::{
                Input::KeyboardAndMouse::{SetActiveWindow, SetFocus},
                WindowsAndMessaging::{
                    AllowSetForegroundWindow, BringWindowToTop, GetForegroundWindow,
                    GetWindowThreadProcessId, SetForegroundWindow, SetWindowPos,
                    SwitchToThisWindow, ASFW_ANY, HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE,
                    SWP_SHOWWINDOW,
                },
            },
        };

        struct ThreadAttachGuard {
            pairs: [(u32, u32); 2],
            len: usize,
        }
        impl ThreadAttachGuard {
            fn new() -> Self {
                Self {
                    pairs: [(0, 0); 2],
                    len: 0,
                }
            }
            unsafe fn attach(&mut self, from: u32, to: u32) {
                if from == 0 || to == 0 || from == to {
                    return;
                }
                if self.pairs[..self.len]
                    .iter()
                    .any(|&(a, b)| a == from && b == to)
                {
                    return;
                }
                if self.len < self.pairs.len()
                    && unsafe { AttachThreadInput(from, to, true) }.as_bool()
                {
                    self.pairs[self.len] = (from, to);
                    self.len += 1;
                }
            }
        }
        impl Drop for ThreadAttachGuard {
            fn drop(&mut self) {
                for &(from, to) in self.pairs[..self.len].iter().rev() {
                    let _ = unsafe { AttachThreadInput(from, to, false) };
                }
            }
        }

        let target = HWND(hwnd as *mut _);
        // SAFETY: All Win32 handles and thread IDs are validated before use;
        // `ThreadAttachGuard` guarantees every `AttachThreadInput` is detached.
        let ok = unsafe {
            let _ = SetWindowPos(
                target,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
            let _ = AllowSetForegroundWindow(ASFW_ANY);

            let our_tid = GetCurrentThreadId();
            let fg = GetForegroundWindow();
            let fg_tid = if !fg.is_invalid() {
                GetWindowThreadProcessId(fg, None)
            } else {
                0
            };
            let target_tid = GetWindowThreadProcessId(target, None);

            let mut guard = ThreadAttachGuard::new();
            guard.attach(our_tid, fg_tid);
            guard.attach(our_tid, target_tid);

            let _ = BringWindowToTop(target);
            let mut fg_ok = SetForegroundWindow(target).as_bool();
            let _ = SetActiveWindow(target);
            let _ = SetFocus(Some(target));

            if !fg_ok || GetForegroundWindow() != target {
                SwitchToThisWindow(target, true);
                let _ = BringWindowToTop(target);
                fg_ok = SetForegroundWindow(target).as_bool();
                let _ = SetActiveWindow(target);
                let _ = SetFocus(Some(target));
            }
            fg_ok || GetForegroundWindow() == target
        };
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
/// **Not** part of the instant-show path any more: [`show_instant`] uses the
/// non-blocking [`present_frame_hint`] because the frame is already
/// pre-warmed. This stays available as an out-of-band measurement probe (and
/// for the one-off boot prime in `PreWarmWindow::warm_up`), where waiting for
/// a real presented frame is the point. Dry-run logs the intent; a real run
/// calls `DwmFlush`.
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
/// `ShowWindow(SW_SHOW)` → `SetForegroundWindow` → present hint.
///
/// Runs synchronously and **never blocks on the compositor**: the first frame
/// was already painted while the window waited hidden, so `ShowWindow` hands
/// DWM a ready surface. `DwmFlush` used to sit at the end of this sequence and
/// stalled every hotkey for up to a full refresh interval (~16 ms at 60 Hz)
/// without changing a single visible pixel, so the third slot is now a
/// non-blocking [`present_frame_hint`] (evidence only). [`dwm_flush`] stays
/// public for out-of-band probes and measurements.
///
/// Always returns all three evidence entries, even when one of them fails, so
/// the caller can report exactly which step did not land.
pub fn show_instant(hwnd: isize) -> [LifecycleCall; 3] {
    let show = show_window(hwnd, ShowCommand::Show);
    let foreground = set_foreground_window(hwnd);
    let present = present_frame_hint();
    [show, foreground, present]
}

/// The non-blocking third slot of [`show_instant`].
///
/// Dry-run keeps the historical evidence entry (`DwmFlush` / `wait for DWM
/// frame`) so lab scenarios and unit tests still see the step. A real run
/// records [`LifecycleMode::Deferred`] instead of calling `DwmFlush`: the
/// frame was pre-warmed and the compositor presents it on `ShowWindow`, so
/// blocking here would only add latency.
pub fn present_frame_hint() -> LifecycleCall {
    let detail = "wait for DWM frame";
    if skip_if_dry_run("DwmFlush", detail) {
        return LifecycleCall {
            effect: SideEffect::new("DwmFlush", detail),
            mode: LifecycleMode::DryRun,
            ok: true,
        };
    }
    LifecycleCall {
        effect: SideEffect::new(
            "DwmFlush",
            "deferred: frame pre-warmed, compositor presents on ShowWindow",
        ),
        mode: LifecycleMode::Deferred,
        ok: true,
    }
}

/// Clips the OS window hit-test and paint region to `(0, 0, width_px, height_px)`
/// when `height_px` is `Some` (Compact mode), or restores the full unclipped
/// window region when `height_px` is `None` (Expanded mode / sub-views).
///
/// Delegates to [`set_window_clip_rect_rounded`] with a square-cornered
/// radius (`0`); callers that want the compact bar's bottom corners to stay
/// rounded use that function directly.
pub fn set_window_clip_rect(hwnd: isize, width_px: i32, height_px: Option<i32>) -> LifecycleCall {
    set_window_clip_rect_rounded(hwnd, width_px, height_px, 0)
}

/// Same as [`set_window_clip_rect`], but the clipped region is a rounded
/// rectangle with `radius_px` corners.
///
/// Compact mode used `CreateRectRgn`, which flattened the 12 px rounded
/// bottom corners of the glass card into a hard 90° cut, so the clipped bar
/// read as a different surface from the expanded window
/// (EVALUATION_VS_RAYCAST.md §1.2). `CreateRoundRectRgn` keeps the card's own
/// corner radius while the region still lets clicks below the bar fall
/// through to the window underneath. `radius_px == 0` keeps the historical
/// square region.
pub fn set_window_clip_rect_rounded(
    hwnd: isize,
    width_px: i32,
    height_px: Option<i32>,
    radius_px: i32,
) -> LifecycleCall {
    let radius_px = radius_px.max(0);
    let detail = match height_px {
        Some(h) if radius_px > 0 => format!("hwnd=0x{hwnd:X} clip={width_px}x{h} r={radius_px}"),
        Some(h) => format!("hwnd=0x{hwnd:X} clip={width_px}x{h}"),
        None => format!("hwnd=0x{hwnd:X} clip=full"),
    };
    if skip_if_dry_run("SetWindowRgn", detail.clone()) {
        return LifecycleCall {
            effect: SideEffect::new("SetWindowRgn", detail),
            mode: LifecycleMode::DryRun,
            ok: true,
        };
    }
    if hwnd == 0 {
        return unsupported("SetWindowRgn", "hwnd=0x0 (no window handle)".to_owned());
    }
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::HWND,
            Graphics::Gdi::{CreateRectRgn, CreateRoundRectRgn, DeleteObject, SetWindowRgn},
        };
        let target = HWND(hwnd as *mut _);
        // SAFETY: `CreateRectRgn`/`CreateRoundRectRgn` return a valid GDI
        // region or null; on success `SetWindowRgn` takes ownership of the
        // region, so we only delete it on failure (return value 0).
        let ok = unsafe {
            match height_px {
                Some(h) if width_px > 0 && h > 0 => {
                    let rgn = if radius_px > 0 {
                        // GDI round-rect angles are diameters; right/bottom are
                        // exclusive, so +1 keeps the clip exactly width x height.
                        CreateRoundRectRgn(0, 0, width_px + 1, h + 1, radius_px * 2, radius_px * 2)
                    } else {
                        CreateRectRgn(0, 0, width_px, h)
                    };
                    if rgn.is_invalid() {
                        false
                    } else if SetWindowRgn(target, Some(rgn), true) != 0 {
                        true
                    } else {
                        let _ = DeleteObject(rgn.into());
                        false
                    }
                }
                _ => SetWindowRgn(target, None, true) != 0,
            }
        };
        applied().record("SetWindowRgn", detail.clone());
        LifecycleCall {
            effect: SideEffect::new("SetWindowRgn", detail),
            mode: LifecycleMode::Applied,
            ok,
        }
    }
    #[cfg(not(windows))]
    {
        unsupported("SetWindowRgn", detail)
    }
}

/// Returns the DPI scale factor (`dpi / 96.0`) for `hwnd`, defaulting to `1.0`
/// in dry-run, for `hwnd == 0`, or on non-Windows hosts.
pub fn window_dpi_scale(hwnd: isize) -> f32 {
    if hwnd == 0 || crate::dry_run_enabled() {
        return 1.0;
    }
    #[cfg(windows)]
    {
        use windows::Win32::{Foundation::HWND, UI::HiDpi::GetDpiForWindow};
        // SAFETY: `GetDpiForWindow` returns 0 on an invalid handle, handled below.
        let dpi = unsafe { GetDpiForWindow(HWND(hwnd as *mut _)) };
        if dpi == 0 {
            1.0
        } else {
            dpi as f32 / 96.0
        }
    }
    #[cfg(not(windows))]
    {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_window_clip_rect_is_dry_run_safe() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_lab = crate::lab_mode();
        crate::set_lab_mode(true);

        let compact = set_window_clip_rect(0x1234, 750, Some(64));
        assert!(compact.is_dry_run());
        assert!(compact.ok);
        assert!(compact.effect.detail.contains("clip=750x64"));

        let full = set_window_clip_rect(0x1234, 750, None);
        assert!(full.is_dry_run());
        assert!(full.ok);
        assert!(full.effect.detail.contains("clip=full"));

        crate::set_lab_mode(prior_lab);
    }

    #[test]
    fn rounded_clip_region_carries_the_corner_radius() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_lab = crate::lab_mode();
        crate::set_lab_mode(true);

        // Compact mode clips with the glass card's own 12 px radius so the
        // bottom corners stay rounded (`CreateRoundRectRgn`).
        let rounded = set_window_clip_rect_rounded(0x1234, 750, Some(64), 12);
        assert!(rounded.is_dry_run());
        assert!(rounded.ok);
        assert_eq!(rounded.effect.api, "SetWindowRgn");
        assert!(
            rounded.effect.detail.contains("clip=750x64 r=12"),
            "{rounded:?}"
        );

        // Radius 0 (and any negative value) keeps the historical square
        // region and its exact evidence text.
        for square in [
            set_window_clip_rect(0x1234, 750, Some(64)),
            set_window_clip_rect_rounded(0x1234, 750, Some(64), 0),
            set_window_clip_rect_rounded(0x1234, 750, Some(64), -8),
        ] {
            assert!(square.effect.detail.contains("clip=750x64"));
            assert!(!square.effect.detail.contains(" r="), "{square:?}");
        }

        // Restoring the full window never carries a radius.
        let full = set_window_clip_rect_rounded(0x1234, 750, None, 12);
        assert!(full.effect.detail.contains("clip=full"));

        crate::set_lab_mode(prior_lab);
    }

    #[test]
    fn instant_show_defers_the_present_hint_instead_of_flushing() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_lab = crate::lab_mode();
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();

        // Dry-run keeps the historical `DwmFlush / wait for DWM frame`
        // evidence entry (lab scenarios and the app tests assert on it).
        crate::set_lab_mode(true);
        let dry = present_frame_hint();
        assert!(dry.is_dry_run());
        assert_eq!(dry.effect.api, "DwmFlush");
        assert_eq!(dry.effect.detail, "wait for DWM frame");
        crate::set_lab_mode(false);

        if !prior_env {
            // Outside dry-run the hint never calls Win32: it is recorded as
            // `Deferred`, which is what keeps `show_instant` off the
            // compositor's clock (EVALUATION_VS_RAYCAST.md Track 2, fix 2).
            let real = present_frame_hint();
            assert!(real.is_deferred(), "{real:?}");
            assert!(real.ok);
            assert!(!real.is_applied());
            assert_eq!(real.effect.api, "DwmFlush");

            // A null handle keeps the sequence Win32-free while still
            // reporting the deferred third step.
            let seq = show_instant(0);
            assert_eq!(seq[2].effect.api, "DwmFlush");
            assert!(seq[2].is_deferred(), "{seq:?}");
            assert!(!seq[2].is_applied());
        }
        crate::set_lab_mode(prior_lab && !prior_env);
    }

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
