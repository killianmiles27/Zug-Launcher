//! Win32 foreground capture & focus-restore (`AttachThreadInput` fallback) + Ctrl+V inject (CORE-06).
//!
//! Three wrappers, one per step of the CORE-06 contract (record the app that
//! had focus before the launcher appeared, restore it when the launcher
//! closes, and paste into it):
//!
//! - [`record_previous_foreground`] probes `GetForegroundWindow` and drops
//!   `NULL`, the launcher's own `self_hwnd`, and the shell taskbar
//!   (`Shell_TrayWnd`, never a useful paste target).
//! - [`restore_previous_foreground`] calls `SetForegroundWindow` on the
//!   recorded HWND. When the target window belongs to a different thread than
//!   the caller, it falls back to `AttachThreadInput` so the foreground lock
//!   does not refuse the change, and it *always* detaches again — the
//!   attach/detach pair is symmetric, including when `SetForegroundWindow`
//!   fails. `NULL` is refused before any call, and a real run additionally
//!   refuses windows that no longer exist or are invisible.
//! - [`inject_paste_chord`] sends the `Ctrl+V` key down/up sequence with
//!   `SendInput` (through [`crate::inject_input`]).
//!
//! Every wrapper is dry-run aware (AGENTS.md §2.4): in dry-run mode — which
//! lab mode always is — the intent is recorded in [`crate::log`] with the
//! exact Win32 call and arguments, and nothing touches the OS, so a lab
//! scenario asserts on [`crate::SideEffect`] lines instead of stealing real
//! focus or injecting real keystrokes. Real runs execute the call and record
//! what happened in [`crate::applied`]. All three return [`RestoreCall`] /
//! [`RestoreOutcome`] evidence, following the `window_lifecycle` convention.
//!
//! The pure guards — [`should_record_previous`], [`needs_thread_attach`] and
//! [`paste_chord_inputs`] — are host-independent, so the decision logic is
//! unit-tested without Win32. Nothing here installs a hotkey or a hook.

use crate::{skip_if_dry_run, KeyInput, SideEffect};

/// `VK_CONTROL` (generic Ctrl): first half of the paste chord.
pub const VK_CONTROL: u16 = 0x0011;
/// `VK_V`: second half of the paste chord.
pub const VK_V: u16 = 0x0056;
/// Window class of the Windows shell taskbar: never a paste target.
pub const TASKBAR_CLASS: &str = "Shell_TrayWnd";

/// How a [`RestoreCall`] was carried out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreMode {
    /// Dry-run: the intent was logged, no OS call was made.
    DryRun,
    /// Applied: the real Win32 call ran.
    Applied,
    /// Unsupported: a guard refused the call (`NULL`/invalid/invisible HWND,
    /// or a non-Windows build), so no OS call was made in any mode.
    Unsupported,
}

/// Evidence of one focus-restore Win32 call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreCall {
    /// The exact call that was (or would be) made.
    pub effect: SideEffect,
    /// Whether it was suppressed, executed, or refused.
    pub mode: RestoreMode,
    /// `true` when the call succeeded (for dry-run intents, `true` means the
    /// intent was recorded — there is nothing to fail).
    pub ok: bool,
}

impl RestoreCall {
    /// `true` when this call was a dry-run record.
    pub fn is_dry_run(&self) -> bool {
        self.mode == RestoreMode::DryRun
    }

    /// `true` when the real Win32 call actually ran.
    pub fn is_applied(&self) -> bool {
        self.mode == RestoreMode::Applied
    }
}

fn unsupported(api: &str, detail: String) -> RestoreCall {
    RestoreCall {
        effect: SideEffect::new(api, detail),
        mode: RestoreMode::Unsupported,
        ok: false,
    }
}

/// The four key events of a `Ctrl+V` paste chord, in order: Ctrl down,
/// `V` down, `V` up, Ctrl up. Returned so callers can assert the exact
/// sequence; [`inject_paste_chord`] sends this via `SendInput`.
pub fn paste_chord_inputs() -> [KeyInput; 4] {
    [
        KeyInput {
            virtual_key: VK_CONTROL,
            key_up: false,
        },
        KeyInput {
            virtual_key: VK_V,
            key_up: false,
        },
        KeyInput {
            virtual_key: VK_V,
            key_up: true,
        },
        KeyInput {
            virtual_key: VK_CONTROL,
            key_up: true,
        },
    ]
}

/// Whether an `AttachThreadInput` pair is needed to move focus to a window on
/// another thread — the classic `SetForegroundWindow` foreground-lock
/// fallback. Pure function of the two thread IDs.
pub fn needs_thread_attach(prev_thread: u32, current_thread: u32) -> bool {
    prev_thread != 0 && current_thread != 0 && prev_thread != current_thread
}

/// Whether `previous` is worth remembering as a restore target: something was
/// focused, and it was not the launcher itself. Pure function, unit-tested.
pub fn should_record_previous(previous: Option<isize>, self_hwnd: isize) -> bool {
    previous.is_some_and(|hwnd| hwnd != 0 && hwnd != self_hwnd)
}

/// Whether `class` is the shell taskbar window class.
pub fn is_taskbar_class(class: &str) -> bool {
    class == TASKBAR_CLASS
}

/// Evidence of one foreground probe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForegroundCapture {
    /// The HWND to restore to on close (`None` when nothing worth restoring
    /// to had focus: `NULL`, the launcher itself, or the taskbar).
    pub previous: Option<isize>,
    /// The exact `GetForegroundWindow` call that was (or would be) made.
    pub call: RestoreCall,
}

/// Records the top-level window that currently has keyboard focus, so it can
/// be restored when the launcher closes.
///
/// Must be called immediately before the launcher window is shown; the
/// foreground at that moment is the app the user came from. The launcher's
/// own `self_hwnd` is excluded, as are `NULL` (nothing focused) and the
/// taskbar window. In dry-run mode the intent is logged and nothing is
/// captured (`previous` is `None`), so lab runs never observe the real
/// foreground of the test machine.
pub fn record_previous_foreground(self_hwnd: isize) -> ForegroundCapture {
    let detail = format!("self=0x{self_hwnd:X}");
    if skip_if_dry_run("GetForegroundWindow", detail.clone()) {
        return ForegroundCapture {
            previous: None,
            call: RestoreCall {
                effect: SideEffect::new("GetForegroundWindow", detail),
                mode: RestoreMode::DryRun,
                ok: true,
            },
        };
    }
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

        // SAFETY: `GetForegroundWindow` takes no arguments and cannot fail
        // for a bad handle; it returns the current foreground HWND or null.
        let foreground = unsafe { GetForegroundWindow() };
        let raw = foreground.0 as isize;
        let observed = (raw != 0).then_some(raw);
        // The launcher itself and the taskbar are never paste targets.
        let previous = if observed.is_some_and(is_taskbar_window) {
            None
        } else if should_record_previous(observed, self_hwnd) {
            observed
        } else {
            None
        };
        let detail = format!("self=0x{self_hwnd:X} foreground=0x{raw:X}");
        crate::applied().record("GetForegroundWindow", detail.clone());
        ForegroundCapture {
            previous,
            call: RestoreCall {
                effect: SideEffect::new("GetForegroundWindow", detail),
                mode: RestoreMode::Applied,
                ok: true,
            },
        }
    }
    #[cfg(not(windows))]
    {
        ForegroundCapture {
            previous: None,
            call: unsupported("GetForegroundWindow", "Windows only".to_owned()),
        }
    }
}

/// Whether `hwnd` is the shell taskbar window (real window, no dry-run).
#[cfg(windows)]
fn is_taskbar_window(hwnd: isize) -> bool {
    use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::GetClassNameW};

    let mut buffer = [0u16; 64];
    // SAFETY: the buffer is valid output storage and Win32 validates the
    // supplied window handle.
    let len = unsafe { GetClassNameW(HWND(hwnd as *mut _), &mut buffer) };
    if len <= 0 {
        return false;
    }
    String::from_utf16_lossy(&buffer[..len as usize]) == TASKBAR_CLASS
}

/// Outcome of [`restore_previous_foreground`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreOutcome {
    /// Every Win32 call the restore made (or would make): `SetForegroundWindow`
    /// alone, or `AttachThreadInput` + `SetForegroundWindow` +
    /// `AttachThreadInput` on the fallback path.
    pub calls: Vec<RestoreCall>,
    /// `true` when a foreground window was (or would be) restored: the
    /// `SetForegroundWindow` attempt succeeded. Failure (e.g. the foreground
    /// lock refused) leaves the launcher hidden and disturbs nothing — the
    /// caller must not inject the paste chord when this is `false`.
    pub restored: bool,
}

/// Brings the previously recorded `prev_hwnd` back to the foreground.
///
/// Plain path: `SetForegroundWindow(prev_hwnd)`. When the window lives on a
/// different thread than the caller (the app's window thread is often not the
/// UI thread the hotkey ran on), the fallback attaches thread input
/// (`AttachThreadInput(current, prev, TRUE)`), retries the foreground
/// change, then detaches (`FALSE`) — always, even if the foreground call
/// failed, so input attachment never leaks.
///
/// A `NULL` handle is refused before any call in every mode; a real run also
/// refuses windows that no longer exist (`IsWindow`) or have been hidden
/// (`IsWindowVisible`). In dry-run mode a non-null handle logs the
/// `SetForegroundWindow` intent only — the thread-attach decision needs live
/// thread IDs and is therefore evaluated in the real path.
pub fn restore_previous_foreground(prev_hwnd: isize) -> RestoreOutcome {
    if prev_hwnd == 0 {
        return RestoreOutcome {
            calls: vec![unsupported(
                "SetForegroundWindow",
                "hwnd=0x0 (nothing to restore: invalid HWND)".to_owned(),
            )],
            restored: false,
        };
    }
    let detail = format!("hwnd=0x{prev_hwnd:X}");
    if skip_if_dry_run("SetForegroundWindow", detail.clone()) {
        return RestoreOutcome {
            calls: vec![RestoreCall {
                effect: SideEffect::new("SetForegroundWindow", detail),
                mode: RestoreMode::DryRun,
                ok: true,
            }],
            restored: true,
        };
    }
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::HWND,
            System::Threading::{AttachThreadInput, GetCurrentThreadId},
            UI::WindowsAndMessaging::{
                GetWindowThreadProcessId, IsWindow, IsWindowVisible, SetForegroundWindow,
            },
        };

        let hwnd = HWND(prev_hwnd as *mut _);
        // SAFETY: Win32 validates the supplied window handle.
        let valid = unsafe { IsWindow(Some(hwnd)) }.as_bool();
        // SAFETY: Win32 validates the supplied window handle.
        let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
        if !valid || !visible {
            let why = if !valid {
                "invalid HWND"
            } else {
                "invisible HWND"
            };
            return RestoreOutcome {
                calls: vec![unsupported(
                    "SetForegroundWindow",
                    format!("hwnd=0x{prev_hwnd:X} ({why})"),
                )],
                restored: false,
            };
        }

        let mut process_id = 0u32;
        // SAFETY: the handle is valid and the pid slot is writable storage;
        // the return value is the window's thread ID.
        let prev_thread =
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process_id as *mut u32)) };
        // SAFETY: `GetCurrentThreadId` takes no arguments.
        let current_thread = unsafe { GetCurrentThreadId() };
        let needs_attach = needs_thread_attach(prev_thread, current_thread);

        let mut calls = Vec::new();
        if needs_attach {
            // SAFETY: both thread IDs are live; the pair is detached below.
            let attached =
                unsafe { AttachThreadInput(current_thread, prev_thread, true) }.as_bool();
            let attach_detail = format!(
                "idAttach={current_thread} idAttachTo={prev_thread} fAttach=true hwnd=0x{prev_hwnd:X}"
            );
            crate::applied().record("AttachThreadInput", attach_detail.clone());
            calls.push(RestoreCall {
                effect: SideEffect::new("AttachThreadInput", attach_detail),
                mode: RestoreMode::Applied,
                ok: attached,
            });
        }

        // SAFETY: Win32 validates the supplied window handle.
        let ok = unsafe { SetForegroundWindow(hwnd) }.as_bool();
        crate::applied().record("SetForegroundWindow", detail.clone());
        calls.push(RestoreCall {
            effect: SideEffect::new("SetForegroundWindow", detail),
            mode: RestoreMode::Applied,
            ok,
        });

        if needs_attach {
            // Detach unconditionally: the attach/detach pair must stay
            // symmetric even when the foreground change above failed.
            // SAFETY: same live thread IDs as the attach above.
            unsafe {
                let _ = AttachThreadInput(current_thread, prev_thread, false);
            }
            let detach_detail = format!(
                "idAttach={current_thread} idAttachTo={prev_thread} fAttach=false hwnd=0x{prev_hwnd:X}"
            );
            crate::applied().record("AttachThreadInput", detach_detail.clone());
            calls.push(RestoreCall {
                effect: SideEffect::new("AttachThreadInput", detach_detail),
                mode: RestoreMode::Applied,
                ok: true,
            });
        }

        let restored = calls
            .iter()
            .any(|call| call.effect.api == "SetForegroundWindow" && call.ok);
        RestoreOutcome { calls, restored }
    }
    #[cfg(not(windows))]
    {
        RestoreOutcome {
            calls: vec![unsupported("SetForegroundWindow", detail)],
            restored: false,
        }
    }
}

/// Injects the `Ctrl+V` paste chord (`SendInput`: Ctrl down, `V` down, `V`
/// up, Ctrl up) into whichever app currently has focus.
///
/// Call only after [`restore_previous_foreground`] succeeded: the chord then
/// lands in the previously focused app, which is the Raycast paste semantic
/// (CORE-06, "Paste actions target the previously focused app"). In dry-run
/// mode the intent is logged and no keystroke is sent.
pub fn inject_paste_chord() -> RestoreCall {
    let inputs = paste_chord_inputs();
    let detail = format!("chord=Ctrl+V inputs={inputs:?}");
    if skip_if_dry_run("SendInput", detail.clone()) {
        return RestoreCall {
            effect: SideEffect::new("SendInput", detail),
            mode: RestoreMode::DryRun,
            ok: true,
        };
    }
    #[cfg(windows)]
    {
        match crate::inject_input(&inputs) {
            Ok(()) => {
                crate::applied().record("SendInput", detail.clone());
                RestoreCall {
                    effect: SideEffect::new("SendInput", detail),
                    mode: RestoreMode::Applied,
                    ok: true,
                }
            }
            Err(_) => RestoreCall {
                effect: SideEffect::new("SendInput", detail),
                mode: RestoreMode::Applied,
                ok: false,
            },
        }
    }
    #[cfg(not(windows))]
    {
        unsupported("SendInput", "Windows only".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // `lab_mode()` is process-wide, so tests that toggle it run one at a time
    // (see `crate::LAB_SWITCH`), following the `window_lifecycle` pattern.
    fn force_dry_run() -> bool {
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();
        let prior_flag = crate::lab_mode() && !prior_env;
        crate::set_lab_mode(true);
        crate::log().clear();
        prior_flag
    }

    fn restore_lab(prior_flag: bool) {
        crate::log().clear();
        crate::set_lab_mode(prior_flag);
    }

    #[test]
    fn pure_guards_and_paste_chord_are_exact() {
        assert!(!should_record_previous(None, 0x99));
        assert!(!should_record_previous(Some(0), 0x99));
        assert!(!should_record_previous(Some(0x99), 0x99));
        assert!(should_record_previous(Some(0x1234), 0x99));
        assert!(should_record_previous(Some(0x1234), 0));

        assert!(!needs_thread_attach(10, 10));
        assert!(needs_thread_attach(10, 20));
        assert!(!needs_thread_attach(0, 20));
        assert!(!needs_thread_attach(10, 0));

        assert!(is_taskbar_class("Shell_TrayWnd"));
        assert!(!is_taskbar_class("Chrome_WidgetWin_1"));
        assert!(!is_taskbar_class(""));

        assert_eq!(VK_CONTROL, 0x0011);
        assert_eq!(VK_V, 0x0056);
        assert_eq!(
            paste_chord_inputs(),
            [
                KeyInput {
                    virtual_key: 0x0011,
                    key_up: false
                },
                KeyInput {
                    virtual_key: 0x0056,
                    key_up: false
                },
                KeyInput {
                    virtual_key: 0x0056,
                    key_up: true
                },
                KeyInput {
                    virtual_key: 0x0011,
                    key_up: true
                },
            ]
        );
    }

    #[test]
    fn record_logs_probe_and_captures_nothing_in_dry_run() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior = force_dry_run();

        let capture = record_previous_foreground(0x99);
        assert_eq!(capture.previous, None);
        assert_eq!(capture.call.mode, RestoreMode::DryRun);
        assert!(capture.call.is_dry_run());
        assert!(capture.call.ok);
        assert_eq!(
            capture.call.effect,
            SideEffect::new("GetForegroundWindow", "self=0x99")
        );
        assert_eq!(
            crate::log().entries(),
            vec![SideEffect::new("GetForegroundWindow", "self=0x99")]
        );

        restore_lab(prior);
    }

    #[test]
    fn restore_logs_foreground_intent_and_guards_null() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior = force_dry_run();

        let outcome = restore_previous_foreground(0x1234);
        assert!(outcome.restored);
        assert_eq!(outcome.calls.len(), 1);
        assert_eq!(outcome.calls[0].mode, RestoreMode::DryRun);
        assert!(outcome.calls[0].ok);
        assert_eq!(
            outcome.calls[0].effect,
            SideEffect::new("SetForegroundWindow", "hwnd=0x1234")
        );
        assert_eq!(
            crate::log().entries(),
            vec![SideEffect::new("SetForegroundWindow", "hwnd=0x1234")]
        );

        // The null guard runs before the dry-run check, so it logs nothing:
        // a restore to nothing is never an OS intent.
        let refused = restore_previous_foreground(0);
        assert!(!refused.restored);
        assert_eq!(refused.calls.len(), 1);
        assert_eq!(refused.calls[0].mode, RestoreMode::Unsupported);
        assert!(!refused.calls[0].ok);
        assert_eq!(
            crate::log().entries(),
            vec![SideEffect::new("SetForegroundWindow", "hwnd=0x1234")],
            "null restore must not reach the log"
        );

        restore_lab(prior);
    }

    #[test]
    fn paste_logs_the_exact_ctrl_v_chord_in_dry_run() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior = force_dry_run();

        let call = inject_paste_chord();
        assert_eq!(call.mode, RestoreMode::DryRun);
        assert!(call.ok);
        assert_eq!(
            call.effect,
            SideEffect::new(
                "SendInput",
                format!("chord=Ctrl+V inputs={:?}", paste_chord_inputs())
            )
        );
        assert!(
            call.effect.detail.contains("virtual_key: 17"),
            "Ctrl is VK_CONTROL=0x11=17"
        );
        assert!(
            call.effect.detail.contains("virtual_key: 86"),
            "V is VK_V=0x56=86"
        );
        assert_eq!(crate::log().entries(), vec![call.effect.clone()]);

        restore_lab(prior);
    }
}
