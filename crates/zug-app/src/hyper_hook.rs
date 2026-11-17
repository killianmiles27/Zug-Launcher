//! WINT-04 — Hyper Key hook (Caps Lock → Ctrl+Alt+Shift+Win).
//!
//! The behavioural core is the pure [`zug_win::hyper::HyperMachine`]:
//! a quick tap (<300 ms, no chord) re-injects `VK_CAPITAL` so Caps Lock
//! still toggles, and a held chord (`CapsLock + key`) suppresses Caps
//! Lock and injects `Ctrl+Alt+Shift+Win + key` via `SendInput`. This
//! module is the guarded production installer around that machine: a
//! real `WH_KEYBOARD_LL` hook on a dedicated Win32 message thread.
//!
//! It STRICTLY refuses to install in lab/dry-run
//! (`!zug_platform::lab_mode() && zug_platform::keyboard_hooks_allowed()
//! && !zug_platform::dry_run_enabled()`), returning
//! [`HyperHookStatus::SuppressedInLab`] before any OS call
//! (AGENTS.md §2.2). The refusal is recorded on the dry-run surface.
//! Injected events (our own `SendInput` chords, `LLKHF_INJECTED`) pass
//! through the machine untouched, so the hook can never recurse.
//!
//! Ownership: [`HyperHook`] owns the hook thread; `close()` (and
//! `Drop`) posts `WM_QUIT` to the hook thread, unhooks on that thread
//! and joins it.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

pub use zug_platform::hotkey::{LLKHF_EXTENDED, LLKHF_INJECTED};

use zug_win::hyper::{HyperAction, HyperConfig, HyperMachine};

/// `VK_CAPITAL` (Caps Lock) — the default Hyper key.
pub const VK_CAPITAL: u32 = 0x0014;

/// Install status of the Hyper hook (WINT-04).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HyperHookStatus {
    /// Caller did not enable the Hyper Key setting.
    Disabled,
    /// Lab/dry-run: no hook was installed (AGENTS.md §2.2).
    SuppressedInLab,
    /// Dry-run (`ZUG_DRY_RUN=1` outside lab): intent logged.
    DryRun,
    /// Live `WH_KEYBOARD_LL` hook installed.
    Installed,
    /// Installation failed (off-Windows, Win32 error).
    Failed(String),
}

/// Owns the optional hook thread; dropping it unhooks and joins.
pub struct HyperHook {
    status: HyperHookStatus,
    shutdown: Option<Arc<AtomicBool>>,
    thread_id: Option<Arc<std::sync::atomic::AtomicU32>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl HyperHook {
    pub fn status(&self) -> &HyperHookStatus {
        &self.status
    }

    pub fn is_installed(&self) -> bool {
        matches!(self.status, HyperHookStatus::Installed)
    }

    /// Explicit shutdown (also happens on drop): posts `WM_QUIT` to
    /// the hook thread via `PostThreadMessageW`, then joins it. The
    /// hook thread unhooks itself before exiting.
    pub fn close(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        if let Some(flag) = self.shutdown.take() {
            flag.store(true, Ordering::Relaxed);
        }
        #[cfg(windows)]
        {
            if let Some(tid) = self.thread_id.as_ref() {
                let tid = tid.load(Ordering::Acquire);
                if tid != 0 {
                    use windows::Win32::Foundation::{LPARAM, WPARAM};
                    use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
                    // SAFETY: `tid` is the Win32 thread id recorded when
                    // the hook pump started on that thread.
                    let _ = unsafe { PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0)) };
                }
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for HyperHook {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

impl std::fmt::Debug for HyperHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HyperHook")
            .field("status", &self.status)
            .finish()
    }
}

/// Attempts to install the Hyper hook for an enabled setting.
///
/// Lab/dry-run short-circuits to [`HyperHookStatus::SuppressedInLab`]
/// *before* any OS call. Only a non-lab, non-dry-run Windows caller
/// reaches `SetWindowsHookExW`.
pub fn try_install(enabled: bool) -> HyperHook {
    if !enabled {
        return HyperHook {
            status: HyperHookStatus::Disabled,
            shutdown: None,
            thread_id: None,
            thread: None,
        };
    }
    if zug_platform::lab_mode()
        || !zug_platform::keyboard_hooks_allowed()
        || zug_platform::dry_run_enabled()
    {
        let _ = zug_platform::skip_if_dry_run(
            "SetWindowsHookExW",
            "idHook=WH_KEYBOARD_LL vk=VK_CAPITAL (suppressed: lab mode, no hook installed)",
        );
        return HyperHook {
            status: HyperHookStatus::SuppressedInLab,
            shutdown: None,
            thread_id: None,
            thread: None,
        };
    }
    #[cfg(windows)]
    {
        install_windows()
    }
    #[cfg(not(windows))]
    {
        HyperHook {
            status: HyperHookStatus::Failed("Hyper hook requires Windows".to_owned()),
            shutdown: None,
            thread_id: None,
            thread: None,
        }
    }
}

/// Whether the Hyper hook may be installed in this process (pure
/// guard, so the triple condition is unit-testable without a hook).
pub fn hyper_hook_allowed() -> bool {
    !zug_platform::lab_mode()
        && zug_platform::keyboard_hooks_allowed()
        && !zug_platform::dry_run_enabled()
}

/// Injects one key down+up (the quick-press re-injection: Caps Lock
/// toggle or Escape). Returns `true` when the OS accepted both.
#[cfg(windows)]
fn inject_key_tap(vk: u16) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
    };
    let down = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                ..Default::default()
            },
        },
    };
    let up = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                dwFlags: KEYEVENTF_KEYUP,
                ..Default::default()
            },
        },
    };
    // SAFETY: both INPUT records are fully initialized and the
    // two-element array outlives the call; SendInput copies the
    // records synchronously.
    let sent = unsafe { SendInput(&[down, up], std::mem::size_of::<INPUT>() as i32) };
    sent == 2
}

/// Injects a full chord tap: modifiers down, key down, key up,
/// modifiers up (reverse order). Because the modifiers are released
/// inside the same `SendInput` burst, no held modifier can stick
/// past the chord — releasing Caps Lock needs no extra cleanup.
#[cfg(windows)]
fn inject_chord(chord: &[u16]) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
    };
    if chord.is_empty() {
        return false;
    }
    let (modifiers, key) = chord.split_at(chord.len() - 1);
    let key = key[0];
    let mut inputs: Vec<INPUT> = Vec::with_capacity(chord.len() * 2);
    let push = |inputs: &mut Vec<INPUT>, vk: u16, up: bool| {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    dwFlags: if up {
                        KEYEVENTF_KEYUP
                    } else {
                        windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS(0)
                    },
                    ..Default::default()
                },
            },
        });
    };
    for &vk in modifiers {
        push(&mut inputs, vk, false);
    }
    push(&mut inputs, key, false);
    push(&mut inputs, key, true);
    for &vk in modifiers.iter().rev() {
        push(&mut inputs, vk, true);
    }
    // SAFETY: `inputs` holds initialized INPUT records whose count
    // matches `size`; SendInput copies them synchronously.
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    sent as usize == inputs.len()
}

#[cfg(windows)]
fn install_windows() -> HyperHook {
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    let shutdown = Arc::new(AtomicBool::new(false));
    let thread_id = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let thread_shutdown = Arc::clone(&shutdown);
    let thread_tid = Arc::clone(&thread_id);
    let handle = std::thread::spawn(move || {
        hook_thread(thread_shutdown, thread_tid, ready_tx);
    });
    match ready_rx.recv_timeout(std::time::Duration::from_secs(2)) {
        Ok(Ok(())) => HyperHook {
            status: HyperHookStatus::Installed,
            shutdown: Some(shutdown),
            thread_id: Some(thread_id),
            thread: Some(handle),
        },
        Ok(Err(err)) => {
            let _ = handle.join();
            HyperHook {
                status: HyperHookStatus::Failed(err),
                shutdown: None,
                thread_id: None,
                thread: None,
            }
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            shutdown.store(true, Ordering::Relaxed);
            HyperHook {
                status: HyperHookStatus::Failed(
                    "hook thread timed out waiting for readiness".to_owned(),
                ),
                shutdown: None,
                thread_id: None,
                thread: None,
            }
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let _ = handle.join();
            HyperHook {
                status: HyperHookStatus::Failed(
                    "hook thread exited before reporting readiness".to_owned(),
                ),
                shutdown: None,
                thread_id: None,
                thread: None,
            }
        }
    }
}

#[cfg(windows)]
fn hook_thread(
    shutdown: Arc<AtomicBool>,
    thread_id: Arc<std::sync::atomic::AtomicU32>,
    ready_tx: mpsc::Sender<Result<(), String>>,
) {
    use windows::core::w;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SetWindowsHookExW, HWND_MESSAGE, WH_KEYBOARD_LL,
        WINDOW_EX_STYLE, WINDOW_STYLE,
    };

    // SAFETY: returns the current Win32 thread identifier.
    thread_id.store(unsafe { GetCurrentThreadId() }, Ordering::Release);

    // Message-only window: never shown. WH_KEYBOARD_LL requires the
    // installing thread to pump messages, and the window gives
    // `PostThreadMessageW(WM_QUIT)` a queue to land in.
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("zug-hyper"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    };
    let hwnd = match hwnd {
        Ok(hwnd) => hwnd,
        Err(err) => {
            let _ = ready_tx.send(Err(format!("CreateWindowExW failed: {err}")));
            return;
        }
    };
    // SAFETY: `low_level_proc` follows the Win32 hook contract (it
    // only dereferences `lparam` when `code == HC_ACTION` and chains
    // every call it does not swallow).
    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_proc), None, 0) };
    let hook = match hook {
        Ok(hook) => hook,
        Err(err) => {
            let _ = ready_tx.send(Err(format!("SetWindowsHookExW failed: {err}")));
            let _ = unsafe { DestroyWindow(hwnd) };
            return;
        }
    };
    // The machine lives in thread-local storage for the hook callback
    // (WH_KEYBOARD_LL delivers on the installing thread): no locks, no
    // cross-thread state, well within the LowLevelHooksTimeout.
    HOOK_STATE.with(|cell| {
        *cell.borrow_mut() = Some(HookState {
            machine: HyperMachine::new(HyperConfig::default()),
            chorded: HashSet::new(),
        });
    });
    let _ = ready_tx.send(Ok(()));
    run_pump(&shutdown, hook);
    HOOK_STATE.with(|cell| {
        *cell.borrow_mut() = None;
    });
    let _ = unsafe { DestroyWindow(hwnd) };
}

#[cfg(windows)]
fn run_pump(shutdown: &Arc<AtomicBool>, hook: windows::Win32::UI::WindowsAndMessaging::HHOOK) {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, TranslateMessage, UnhookWindowsHookEx, PM_REMOVE, WM_QUIT,
    };
    'outer: loop {
        if shutdown.load(Ordering::Relaxed) {
            break;
        }
        loop {
            if shutdown.load(Ordering::Relaxed) {
                break 'outer;
            }
            let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
            // SAFETY: `msg` is valid storage for one retrieved message.
            let has = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) };
            if !has.as_bool() {
                break;
            }
            if msg.message == WM_QUIT {
                break 'outer;
            }
            // SAFETY: `msg` was filled by PeekMessageW above.
            unsafe {
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // SAFETY: `hook` was returned by SetWindowsHookExW on this thread
    // and is unhooked here, exactly once.
    if let Err(err) = unsafe { UnhookWindowsHookEx(hook) } {
        eprintln!("zug-app: UnhookWindowsHookEx failed for WINT-04 hook: {err}");
    }
}

#[cfg(windows)]
struct HookState {
    machine: HyperMachine,
    /// Chord keys whose original keyup must be swallowed (their tap
    /// was already injected by the chord burst).
    chorded: HashSet<u16>,
}

#[cfg(windows)]
std::thread_local! {
    static HOOK_STATE: std::cell::RefCell<Option<HookState>> = const { std::cell::RefCell::new(None) };
}

/// `WH_KEYBOARD_LL` callback: translate to
/// [`zug_win::hyper::KeyEvent`], feed the thread-local machine, and
/// act on its verdict — swallow the Hyper key, inject the quick key
/// (quick tap) or the full chord (held chord), chain everything
/// else to `CallNextHookEx`. Injected events pass through the
/// machine untouched (no feedback loop) and are always chained.
#[cfg(windows)]
unsafe extern "system" fn low_level_proc(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, KBDLLHOOKSTRUCT, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    // SAFETY: per the Win32 hook contract, `lparam` points at a valid
    // KBDLLHOOKSTRUCT only when `code == HC_ACTION` (0) — the only
    // case that dereferences it below.
    if code != 0 {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    if lparam.0 == 0 {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    // SAFETY: see the contract comment above; the struct outlives the call.
    let ks = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
    let down = match wparam.0 {
        x if x == WM_KEYDOWN as usize || x == WM_SYSKEYDOWN as usize => true,
        x if x == WM_KEYUP as usize || x == WM_SYSKEYUP as usize => false,
        _ => {
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }
    };
    let flags = ks.flags.0;
    let event = zug_win::hyper::KeyEvent {
        vk: ks.vkCode as u16,
        key_up: !down,
        injected: flags & LLKHF_INJECTED != 0,
        repeat: flags & 0x40 != 0, // LLKHF_DOWN: auto-repeat of a held key
        altgr: false,
        time_ms: u64::from(ks.time),
    };
    let mut swallow = false;
    HOOK_STATE.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            if let Some(state) = slot.as_mut() {
                // The keyup of a chorded key: its tap already went out
                // inside the chord burst, so swallow the stray keyup
                // (the machine would pass it through, which the app
                // never saw a keydown for).
                if !down
                    && event.vk != zug_win::hyper::vk::CAPITAL
                    && state.chorded.remove(&event.vk)
                {
                    swallow = true;
                    return;
                }
                match state.machine.feed(event) {
                    HyperAction::Suppress => swallow = true,
                    HyperAction::SendQuickKey(vk) => {
                        swallow = true;
                        // Re-inject the quick key (Caps Lock toggle /
                        // Escape) so a quick tap still works while the
                        // real Caps Lock events stay suppressed.
                        if !inject_key_tap(vk) {
                            eprintln!(
                                "zug-app: Hyper quick-key SendInput blocked for vk=0x{vk:02X}"
                            );
                        }
                    }
                    HyperAction::SendChord(chord) => {
                        swallow = true;
                        state.chorded.insert(event.vk);
                        if !inject_chord(&chord) {
                            eprintln!("zug-app: Hyper chord SendInput blocked");
                        }
                    }
                    HyperAction::PassThrough => {}
                }
            }
        }
    });
    if swallow {
        return LRESULT(1);
    }
    // SAFETY: always chain passthrough events so the system still
    // receives the key.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zug_win::hyper::{HyperConfig, HyperMachine, KeyEvent, QuickPress};

    #[test]
    fn disabled_setting_installs_nothing() {
        let hook = try_install(false);
        assert_eq!(hook.status(), &HyperHookStatus::Disabled);
        assert!(!hook.is_installed());
    }

    #[test]
    fn lab_try_install_is_suppressed_without_any_os_call() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        assert!(!hyper_hook_allowed());
        assert!(!zug_platform::keyboard_hooks_allowed());

        let hook = try_install(true);
        assert_eq!(hook.status(), &HyperHookStatus::SuppressedInLab);
        assert!(!hook.is_installed());

        // The suppression lands on the dry-run surface as evidence.
        let entries = zug_platform::log().entries();
        assert!(
            entries.iter().any(|e| e.api == "SetWindowsHookExW"
                && e.detail.contains("(suppressed: lab mode")),
            "dry-run log must show the suppressed hook install: {entries:?}"
        );
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn machine_quick_tap_reinjects_capital_and_chord_sends_hyper() {
        // Integration with the real HyperMachine: a <300 ms tap with
        // no chord yields SendQuickKey(VK_CAPITAL) (Caps Lock toggle
        // preserved), a held key yields the full Hyper chord.
        let mut machine = HyperMachine::new(HyperConfig::default());
        assert_eq!(
            machine.feed(KeyEvent::down(zug_win::hyper::vk::CAPITAL, 0)),
            HyperAction::Suppress
        );
        assert_eq!(
            machine.feed(KeyEvent::up(zug_win::hyper::vk::CAPITAL, 120)),
            HyperAction::SendQuickKey(zug_win::hyper::vk::CAPITAL)
        );

        let mut machine = HyperMachine::new(HyperConfig {
            quick_press: QuickPress::OriginalKey,
            ..HyperConfig::default()
        });
        machine.feed(KeyEvent::down(zug_win::hyper::vk::CAPITAL, 0));
        assert_eq!(
            machine.feed(KeyEvent::down(0x57, 50)), // W
            HyperAction::SendChord(vec![
                zug_win::hyper::vk::CONTROL,
                zug_win::hyper::vk::MENU,
                zug_win::hyper::vk::SHIFT,
                zug_win::hyper::vk::LWIN,
                0x57,
            ])
        );
        // Releasing Hyper after a chord sends no quick key and the
        // chord burst already released every modifier (cleanup).
        assert_eq!(
            machine.feed(KeyEvent::up(zug_win::hyper::vk::CAPITAL, 120)),
            HyperAction::Suppress
        );

        // Injected events (our own SendInput) never re-trigger.
        let mut machine = HyperMachine::new(HyperConfig::default());
        let injected = KeyEvent {
            injected: true,
            ..KeyEvent::down(zug_win::hyper::vk::CAPITAL, 0)
        };
        assert_eq!(machine.feed(injected), HyperAction::PassThrough);
        assert!(!machine.is_held());
    }

    #[test]
    fn constants_match_win32() {
        assert_eq!(VK_CAPITAL, 0x0014);
        assert_eq!(zug_win::hyper::vk::CAPITAL, 0x14);
        assert_eq!(LLKHF_INJECTED, 0x10);
        assert_eq!(LLKHF_EXTENDED, 0x01);
    }
}
