//! CORE-02 — Replace the Start Menu (bare Win-key tap).
//!
//! Two layers, deliberately separable like [`zug_platform::hotkey`].
//!
//! First, the **pure deterministic machine** ([`WinTapDetector`]): fed
//! synthetic [`KeyEvent`]s (`vk`, `down`, `injected`, `timestamp_ms` —
//! exactly the shape the low-level hook can produce), it distinguishes
//! a bare `LWin`/`RWin` tap (Win down→up in <300 ms with no other key
//! in between) from `Win+X` chords, auto-repeats, injected dummy key
//! `0xE8` suppression events ([`LLKHF_INJECTED`] — ignored so our own
//! `SendInput` can never feed back), AltGr (`VK_RMENU` + Ctrl), and
//! the Copilot key (`Win+Shift+F23`). No Win32, no threads; unit tests
//! feed it synthetic events.
//!
//! Second, the **guarded production installer** ([`try_install`]):
//! `WH_KEYBOARD_LL` + `SendInput` of [`VK_DUMMY`] before Win-up so the
//! shell never pops the Start menu on a tap. STRICTLY refused in lab
//! mode (`!zug_platform::lab_mode()` and
//! `zug_platform::keyboard_hooks_allowed()` must both hold, plus
//! `zug_platform::skip_if_dry_run`): lab never installs the hook
//! (AGENTS.md §2.2).
//!
//! The installer is intentionally NOT started from `main.rs`: the bare-tap
//! behaviour is a per-user opt-in ("Replace Start Menu" setting), and the
//! one-shot real-Windows run (with Raycast closed) is the coordinator's
//! verification step. Lab proves the state machine and the suppression;
//! `try_install` in lab returns [`StartMenuHookStatus::SuppressedInLab`]
//! without any OS call.
//!
//! Hook health: while installed, [`StartMenuHook::poll_tap`] drains tap
//! events; [`crate::diagnostics`] reports the install status. The hook
//! never swallows keys: it only observes and chains to `CallNextHookEx`,
//! so `Win+X` and every other chord still reach the system untouched.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;

pub use zug_platform::hotkey::{LLKHF_EXTENDED, LLKHF_INJECTED};

// ── Virtual keys (mirrors `windows::Win32::UI::Input::KeyboardAndMouse`) ──

/// `VK_LWIN` (left Windows key).
pub const VK_LWIN: u32 = 0x005B;
/// `VK_RWIN` (right Windows key).
pub const VK_RWIN: u32 = 0x005C;
/// `VK_SHIFT` (generic Shift).
pub const VK_SHIFT: u32 = 0x0010;
/// `VK_LSHIFT`.
pub const VK_LSHIFT: u32 = 0x00A0;
/// `VK_RSHIFT`.
pub const VK_RSHIFT: u32 = 0x00A1;
/// `VK_MENU` (generic Alt).
pub const VK_MENU: u32 = 0x0012;
/// `VK_LMENU` (left Alt).
pub const VK_LMENU: u32 = 0x00A4;
/// `VK_RMENU` (right Alt / AltGr key on many layouts).
pub const VK_RMENU: u32 = 0x00A5;
/// `VK_CONTROL` (generic Ctrl).
pub const VK_CONTROL: u32 = 0x0011;
/// `VK_LCONTROL` (left Ctrl).
pub const VK_LCONTROL: u32 = 0x00A2;
/// `VK_RCONTROL` (right Ctrl).
pub const VK_RCONTROL: u32 = 0x00A3;
/// `VK_F23` — the Copilot key's companion (`Win+Shift+F23`).
pub const VK_F23: u32 = 0x00F8;
/// Dummy key injected before Win-up to suppress the Start menu. The hook
/// sees it back (via `LLKHF_INJECTED`) and ignores it.
pub const VK_DUMMY: u32 = 0x00E8;

/// Tap window in milliseconds: Win down→up under this, with no other key
/// pressed in between, is a bare tap (spec).
pub const TAP_WINDOW_MS: u64 = 300;

// ── Synthetic key events ──

/// One key transition, either from a synthetic test or a real low-level
/// hook. `injected` is the `LLKHF_INJECTED` bit of the hook struct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub vk: u32,
    /// `true` = keydown, `false` = keyup.
    pub down: bool,
    /// Synthetic (`LLKHF_INJECTED`): never observed, never fires.
    pub injected: bool,
    /// Monotonic timestamp in milliseconds (hook time).
    pub timestamp_ms: u64,
}

impl KeyEvent {
    pub fn keydown(vk: u32, timestamp_ms: u64) -> Self {
        Self {
            vk,
            down: true,
            injected: false,
            timestamp_ms,
        }
    }

    pub fn keyup(vk: u32, timestamp_ms: u64) -> Self {
        Self {
            vk,
            down: false,
            injected: false,
            timestamp_ms,
        }
    }

    /// Marks the event as synthesized (our own `SendInput`).
    pub fn injected(mut self) -> Self {
        self.injected = true;
        self
    }

    pub fn is_win_key(self) -> bool {
        self.vk == VK_LWIN || self.vk == VK_RWIN
    }

    pub fn is_shift_key(self) -> bool {
        matches!(self.vk, VK_SHIFT | VK_LSHIFT | VK_RSHIFT)
    }

    pub fn is_ctrl_key(self) -> bool {
        matches!(self.vk, VK_CONTROL | VK_LCONTROL | VK_RCONTROL)
    }

    pub fn is_rmenu(self) -> bool {
        self.vk == VK_RMENU
    }
}

// ── Outcomes ──

/// What the state machine decided for one fed event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinTapOutcome {
    /// No tap (modifier transitions, unrelated keys, Win held).
    Ignored,
    /// Bare Win tap detected: the caller injects [`VK_DUMMY`] before
    /// forwarding the Win-up, then opens the launcher.
    TapDetected,
    /// `Win+X` (or Win held while another key went down): not a tap.
    ChordDetected,
    /// OS auto-repeat of a held Win key: filtered, never a second tap.
    RepeatSuppressed,
    /// `LLKHF_INJECTED` (incl. our `VK_DUMMY` echo): ignored without
    /// touching state, so our own suppression can't feedback-loop.
    InjectedIgnored,
    /// AltGr (`VK_RMENU` + Ctrl): not a tap.
    AltGrSuppressed,
    /// `Win+Shift+F23` — the Copilot key chord (caller maps it).
    CopilotChord,
}

// ── State machine ──

/// Deterministic bare-Win-tap detector (CORE-02 pure core).
///
/// A tap is: Win down, then Win up, in under [`TAP_WINDOW_MS`], with no
/// *other* key down at any point in between. Any other keydown while Win
/// is held makes it a chord; injected events never arm or fire the
/// machine. AltGr taints a held Win so its release can't become a tap.
pub struct WinTapDetector {
    pressed: BTreeSet<u32>,
    win_down_ms: Option<u64>,
    win_vk: Option<u32>,
    /// `true` once any other key went down while Win is held.
    chorded: bool,
    /// How many taps were detected (diagnostics).
    taps: u64,
    /// How many chords were classified (diagnostics).
    chords: u64,
}

impl WinTapDetector {
    pub fn new() -> Self {
        Self {
            pressed: BTreeSet::new(),
            win_down_ms: None,
            win_vk: None,
            chorded: false,
            taps: 0,
            chords: 0,
        }
    }

    /// Taps detected so far.
    pub fn taps(&self) -> u64 {
        self.taps
    }

    /// Chords classified so far.
    pub fn chords(&self) -> u64 {
        self.chords
    }

    /// Whether Win is currently held.
    pub fn win_held(&self) -> bool {
        self.win_down_ms.is_some()
    }

    /// Whether a held Win is currently a chord (another key is involved).
    pub fn is_chorded(&self) -> bool {
        self.chorded
    }

    pub fn reset(&mut self) {
        self.pressed.clear();
        self.win_down_ms = None;
        self.win_vk = None;
        self.chorded = false;
    }

    fn any_shift(&self) -> bool {
        [VK_SHIFT, VK_LSHIFT, VK_RSHIFT]
            .iter()
            .any(|vk| self.pressed.contains(vk))
    }

    fn any_ctrl(&self) -> bool {
        [VK_CONTROL, VK_LCONTROL, VK_RCONTROL]
            .iter()
            .any(|vk| self.pressed.contains(vk))
    }

    fn alt_gr_active(&self) -> bool {
        self.pressed.contains(&VK_RMENU) && self.any_ctrl()
    }

    /// Feeds one event and returns the outcome.
    pub fn feed(&mut self, event: KeyEvent) -> WinTapOutcome {
        // Injected events (including the VK_DUMMY echo of our own
        // SendInput) never reach the state machine: no arming, no firing,
        // no feedback loop. VK_DUMMY itself is always ignored even if a
        // caller forgets `injected`.
        if event.injected || event.vk == VK_DUMMY {
            return WinTapOutcome::InjectedIgnored;
        }
        if !event.down {
            return self.feed_up(event);
        }
        self.feed_down(event)
    }

    fn feed_down(&mut self, event: KeyEvent) -> WinTapOutcome {
        // OS auto-repeat: the key is already down.
        let repeat = self.pressed.contains(&event.vk);
        if repeat {
            return if event.is_win_key() {
                WinTapOutcome::RepeatSuppressed
            } else {
                WinTapOutcome::Ignored
            };
        }
        self.pressed.insert(event.vk);

        if event.is_win_key() {
            // A Win already held (left+right both down): keep the first
            // timestamp so the pair can't fake a fast tap.
            if self.win_down_ms.is_none() {
                self.win_down_ms = Some(event.timestamp_ms);
                self.win_vk = Some(event.vk);
                // Any other key already held (Alt, Ctrl, …) is a chord:
                // a *bare* tap has no other key down at any point.
                self.chorded = self.pressed.len() > 1;
            }
            return WinTapOutcome::Ignored;
        }

        if self.win_down_ms.is_some() {
            self.chorded = true;
            // Copilot key: Win+Shift+F23 (spec) or Left Ctrl+Left Win+F23 (Win11 firmware).
            if event.vk == VK_F23 && (self.any_shift() || self.any_ctrl()) {
                return WinTapOutcome::CopilotChord;
            }
            // AltGr arriving while Win is held is a chord, not a tap.
            if self.alt_gr_active() {
                return WinTapOutcome::AltGrSuppressed;
            }
            self.chords += 1;
            return WinTapOutcome::ChordDetected;
        }

        // No Win held: AltGr combinations pass through untouched.
        if event.is_rmenu() && self.any_ctrl() {
            return WinTapOutcome::AltGrSuppressed;
        }
        WinTapOutcome::Ignored
    }

    fn feed_up(&mut self, event: KeyEvent) -> WinTapOutcome {
        let was_pressed = self.pressed.remove(&event.vk);
        if !was_pressed {
            return WinTapOutcome::Ignored;
        }
        if event.is_win_key() {
            let Some(down_ms) = self.win_down_ms.take() else {
                return WinTapOutcome::Ignored;
            };
            let chorded = self.chorded;
            self.win_vk = None;
            self.chorded = false;
            if chorded {
                return WinTapOutcome::Ignored;
            }
            let elapsed = event.timestamp_ms.saturating_sub(down_ms);
            return if elapsed < TAP_WINDOW_MS {
                self.taps += 1;
                WinTapOutcome::TapDetected
            } else {
                WinTapOutcome::Ignored
            };
        }
        WinTapOutcome::Ignored
    }
}

impl Default for WinTapDetector {
    fn default() -> Self {
        Self::new()
    }
}

/// Human-readable Copilot chord, for settings display.
pub fn copilot_chord_label() -> &'static str {
    "Win+Shift+F23"
}

// ── Guarded production installer ──

/// Install status of the Start-Menu hook (CORE-02).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartMenuHookStatus {
    /// Caller did not enable the "Replace Start Menu" setting.
    Disabled,
    /// Lab mode: no hook was installed (AGENTS.md §2.2).
    SuppressedInLab,
    /// Dry-run (`ZUG_DRY_RUN=1`): the `SetWindowsHookExW` intent was logged.
    DryRun,
    /// Live `WH_KEYBOARD_LL` hook installed.
    Installed,
    /// Installation failed (off-Windows, Win32 error).
    Failed(String),
}

/// Owns the optional hook thread; dropping it unhooks and joins the
/// thread. Tap events are drained with [`StartMenuHook::poll_tap`].
pub struct StartMenuHook {
    status: StartMenuHookStatus,
    receiver: Option<mpsc::Receiver<u64>>,
    copilot_receiver: Option<mpsc::Receiver<u64>>,
    shutdown: Option<Arc<AtomicBool>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl StartMenuHook {
    /// Non-blocking drain of the next detected bare-Win tap (its Win-down
    /// timestamp). `None` when no hook is live or no tap is pending.
    pub fn poll_tap(&self) -> Option<u64> {
        self.receiver.as_ref().and_then(|rx| rx.try_recv().ok())
    }

    /// Non-blocking drain of the next detected Copilot chord (`Win+Shift+F23`
    /// or `LCtrl+LWin+F23`).
    pub fn poll_copilot(&self) -> Option<u64> {
        self.copilot_receiver
            .as_ref()
            .and_then(|rx| rx.try_recv().ok())
    }

    pub fn status(&self) -> &StartMenuHookStatus {
        &self.status
    }

    pub fn is_installed(&self) -> bool {
        matches!(self.status, StartMenuHookStatus::Installed)
    }

    /// Explicit shutdown (also happens on drop).
    pub fn close(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        if let Some(flag) = self.shutdown.take() {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(thread) = self.thread.take() {
            let start = std::time::Instant::now();
            let deadline = std::time::Duration::from_millis(500);
            while !thread.is_finished() && start.elapsed() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}

impl Drop for StartMenuHook {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

impl std::fmt::Debug for StartMenuHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StartMenuHook")
            .field("status", &self.status)
            .finish()
    }
}

/// Attempts to install the Start-Menu hook for an enabled setting.
///
/// Lab mode short-circuits to [`StartMenuHookStatus::SuppressedInLab`]
/// *before* any OS call (the suppression is recorded on the dry-run
/// surface so lab evidence shows the exact refused call). Dry-run records
/// the intent and returns [`StartMenuHookStatus::DryRun`]. Only a
/// non-lab, non-dry-run Windows caller reaches `SetWindowsHookExW`.
pub fn try_install(enabled: bool) -> StartMenuHook {
    if !enabled {
        return StartMenuHook {
            status: StartMenuHookStatus::Disabled,
            receiver: None,
            copilot_receiver: None,
            shutdown: None,
            thread: None,
        };
    }
    if zug_platform::lab_mode() || !zug_platform::keyboard_hooks_allowed() {
        let _ = zug_platform::skip_if_dry_run(
            "SetWindowsHookExW",
            "idHook=WH_KEYBOARD_LL vk=VK_LWIN|VK_RWIN (suppressed: lab mode, no hook installed)",
        );
        return StartMenuHook {
            status: StartMenuHookStatus::SuppressedInLab,
            receiver: None,
            copilot_receiver: None,
            shutdown: None,
            thread: None,
        };
    }
    if zug_platform::skip_if_dry_run(
        "SetWindowsHookExW",
        "idHook=WH_KEYBOARD_LL vk=VK_LWIN|VK_RWIN window=replace-start-menu",
    ) {
        return StartMenuHook {
            status: StartMenuHookStatus::DryRun,
            receiver: None,
            copilot_receiver: None,
            shutdown: None,
            thread: None,
        };
    }
    #[cfg(windows)]
    {
        install_windows()
    }
    #[cfg(not(windows))]
    {
        StartMenuHook {
            status: StartMenuHookStatus::Failed("Start Menu hook requires Windows".to_owned()),
            receiver: None,
            copilot_receiver: None,
            shutdown: None,
            thread: None,
        }
    }
}

/// Injects the `0xE8` dummy down+up that suppresses the Start menu on a
/// tap. Returns `true` when the OS accepted the input. `SendInput` here
/// is the documented suppression mechanism (spec): it runs inside the
/// hook thread right before the Win-up is forwarded, gated by
/// `try_install` having refused every dry-run/lab caller.
#[cfg(windows)]
fn inject_suppression_dummy() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
    };
    let down = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(VK_DUMMY as u16),
                ..Default::default()
            },
        },
    };
    let up = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(VK_DUMMY as u16),
                dwFlags: KEYEVENTF_KEYUP,
                ..Default::default()
            },
        },
    };
    // SAFETY: both INPUT records are fully initialized and the two-element
    // array outlives the call; SendInput copies the records synchronously.
    let sent = unsafe { SendInput(&[down, up], std::mem::size_of::<INPUT>() as i32) };
    sent == 2
}

#[cfg(windows)]
fn install_windows() -> StartMenuHook {
    let (tx, rx) = mpsc::channel::<u64>();
    let (copilot_tx, copilot_rx) = mpsc::channel::<u64>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    let shutdown = Arc::new(AtomicBool::new(false));
    let thread_shutdown = Arc::clone(&shutdown);
    let handle = std::thread::spawn(move || {
        hook_thread(tx, copilot_tx, thread_shutdown, ready_tx);
    });
    match ready_rx.recv_timeout(std::time::Duration::from_secs(2)) {
        Ok(Ok(())) => StartMenuHook {
            status: StartMenuHookStatus::Installed,
            receiver: Some(rx),
            copilot_receiver: Some(copilot_rx),
            shutdown: Some(shutdown),
            thread: Some(handle),
        },
        Ok(Err(err)) => {
            let _ = handle.join();
            StartMenuHook {
                status: StartMenuHookStatus::Failed(err),
                receiver: None,
                copilot_receiver: None,
                shutdown: None,
                thread: None,
            }
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            let mut timed_out = StartMenuHook {
                status: StartMenuHookStatus::Failed(
                    "hook thread timed out waiting for readiness".to_owned(),
                ),
                receiver: None,
                copilot_receiver: None,
                shutdown: Some(shutdown),
                thread: Some(handle),
            };
            timed_out.shutdown_inner();
            timed_out
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let _ = handle.join();
            StartMenuHook {
                status: StartMenuHookStatus::Failed(
                    "hook thread exited before reporting readiness".to_owned(),
                ),
                receiver: None,
                copilot_receiver: None,
                shutdown: None,
                thread: None,
            }
        }
    }
}

#[cfg(windows)]
fn hook_thread(
    tx: mpsc::Sender<u64>,
    copilot_tx: mpsc::Sender<u64>,
    shutdown: Arc<AtomicBool>,
    ready_tx: mpsc::Sender<Result<(), String>>,
) {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
        PM_REMOVE, WH_KEYBOARD_LL, WM_QUIT,
    };
    // SAFETY: `low_level_proc` follows the Win32 hook contract (it only
    // dereferences `lparam` when `code == HC_ACTION` and chains every call).
    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_proc), None, 0) };
    let hook = match hook {
        Ok(hook) => hook,
        Err(err) => {
            let _ = ready_tx.send(Err(format!("SetWindowsHookExW failed: {err}")));
            return;
        }
    };
    // The detector lives in thread-local storage for the hook callback
    // (WH_KEYBOARD_LL delivers on the installing thread): no locks, no
    // cross-thread state, well within the ~300 ms LowLevelHooksTimeout.
    HOOK_STATE.with(|cell| {
        *cell.borrow_mut() = Some(HookState {
            detector: WinTapDetector::new(),
            tx: tx.clone(),
            copilot_tx: copilot_tx.clone(),
            win_down_ms: None,
        });
    });
    let _ = ready_tx.send(Ok(()));
    // Polling pump: WH_KEYBOARD_LL requires the installing thread to pump
    // messages; Drop/close stops the loop within ~5 ms (see hotkey.rs).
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
    HOOK_STATE.with(|cell| {
        *cell.borrow_mut() = None;
    });
    // SAFETY: `hook` was returned by SetWindowsHookExW on this thread and
    // is unhooked here, exactly once.
    if let Err(err) = unsafe { UnhookWindowsHookEx(hook) } {
        eprintln!("zug-app: UnhookWindowsHookEx failed for CORE-02 hook: {err}");
    }
}

#[cfg(windows)]
struct HookState {
    detector: WinTapDetector,
    tx: mpsc::Sender<u64>,
    copilot_tx: mpsc::Sender<u64>,
    /// Win-down timestamp of the in-flight tap (for the tap event payload).
    win_down_ms: Option<u64>,
}

#[cfg(windows)]
std::thread_local! {
    static HOOK_STATE: std::cell::RefCell<Option<HookState>> = const { std::cell::RefCell::new(None) };
}

/// `WH_KEYBOARD_LL` callback: translate to [`KeyEvent`], feed the
/// thread-local detector, inject the `0xE8` dummy on a tap, forward the
/// tap over the channel, and ALWAYS chain to `CallNextHookEx` so keys
/// (including Win chords) still reach the foreground app. Injected
/// events are passed through the detector untouched: they are ignored
/// there (no feedback loop) and forwarded here.
#[cfg(windows)]
unsafe extern "system" fn low_level_proc(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, KBDLLHOOKSTRUCT, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    // SAFETY: per the Win32 hook contract, `lparam` points at a valid
    // KBDLLHOOKSTRUCT only when `code == HC_ACTION` (0) — the only case
    // that dereferences it below.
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
    let event = KeyEvent {
        vk: ks.vkCode,
        down,
        injected: ks.flags.0 & LLKHF_INJECTED != 0,
        timestamp_ms: u64::from(ks.time),
    };
    HOOK_STATE.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            if let Some(state) = slot.as_mut() {
                if event.is_win_key() && event.down && state.win_down_ms.is_none() {
                    state.win_down_ms = Some(event.timestamp_ms);
                }
                match state.detector.feed(event) {
                    WinTapOutcome::TapDetected => {
                        // Suppress the Start menu BEFORE Win-up is forwarded:
                        // only open Zug when SendInput confirms delivery of both
                        // VK_DUMMY events so UIPI/OS failures don't double-open.
                        if inject_suppression_dummy() {
                            let _ = state
                                .tx
                                .send(state.win_down_ms.unwrap_or(event.timestamp_ms));
                        } else {
                            eprintln!(
                                "zug-app: Start Menu dummy SendInput blocked; skipping tap trigger"
                            );
                        }
                    }
                    WinTapOutcome::CopilotChord => {
                        let _ = state.copilot_tx.send(event.timestamp_ms);
                    }
                    _ => {}
                }
                if event.is_win_key() && !event.down {
                    state.win_down_ms = None;
                }
            }
        }
    });
    // SAFETY: always chain so the key reaches the foreground app.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tap() -> WinTapDetector {
        WinTapDetector::new()
    }

    #[test]
    fn bare_lwin_tap_opens() {
        let mut d = tap();
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LWIN, 1000)),
            WinTapOutcome::Ignored
        );
        assert!(d.win_held());
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_LWIN, 1150)),
            WinTapOutcome::TapDetected
        );
        assert!(!d.win_held());
        assert_eq!(d.taps(), 1);
    }

    #[test]
    fn bare_rwin_tap_opens() {
        let mut d = tap();
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_RWIN, 500)),
            WinTapOutcome::Ignored
        );
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_RWIN, 799)),
            WinTapOutcome::TapDetected
        );
    }

    #[test]
    fn tap_at_exactly_300ms_is_not_a_tap() {
        let mut d = tap();
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LWIN, 1000)),
            WinTapOutcome::Ignored
        );
        // 300 ms is NOT "less than 300 ms".
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_LWIN, 1300)),
            WinTapOutcome::Ignored
        );
        assert_eq!(d.taps(), 0);
    }

    #[test]
    fn holding_win_past_the_window_is_not_a_tap() {
        let mut d = tap();
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LWIN, 1000)),
            WinTapOutcome::Ignored
        );
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_LWIN, 2600)),
            WinTapOutcome::Ignored
        );
    }

    #[test]
    fn win_plus_letter_is_a_chord_never_a_tap() {
        let mut d = tap();
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LWIN, 0)),
            WinTapOutcome::Ignored
        );
        assert_eq!(
            d.feed(KeyEvent::keydown(0x0045, 50)), // E
            WinTapOutcome::ChordDetected
        );
        assert!(d.is_chorded());
        assert_eq!(d.feed(KeyEvent::keyup(0x0045, 120)), WinTapOutcome::Ignored);
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_LWIN, 200)),
            WinTapOutcome::Ignored
        );
        assert_eq!(d.taps(), 0);
        assert_eq!(d.chords(), 1);
    }

    #[test]
    fn key_held_before_win_means_chord() {
        let mut d = tap();
        assert_eq!(d.feed(KeyEvent::keydown(0x0045, 0)), WinTapOutcome::Ignored);
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LWIN, 50)),
            WinTapOutcome::Ignored
        );
        assert!(d.is_chorded(), "another key already down = chord");
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_LWIN, 120)),
            WinTapOutcome::Ignored
        );
        assert_eq!(d.feed(KeyEvent::keyup(0x0045, 130)), WinTapOutcome::Ignored);
        assert_eq!(d.taps(), 0);
    }

    #[test]
    fn win_repeat_while_held_is_suppressed() {
        let mut d = tap();
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LWIN, 0)),
            WinTapOutcome::Ignored
        );
        // OS auto-repeat: repeated keydowns with no keyup in between.
        for ts in [50, 100, 150] {
            assert_eq!(
                d.feed(KeyEvent::keydown(VK_LWIN, ts)),
                WinTapOutcome::RepeatSuppressed
            );
        }
        // The release is still the one tap (under 300 ms from first down).
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_LWIN, 200)),
            WinTapOutcome::TapDetected
        );
        assert_eq!(d.taps(), 1);
    }

    #[test]
    fn injected_win_events_never_fire_and_do_not_arm() {
        let mut d = tap();
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LWIN, 0).injected()),
            WinTapOutcome::InjectedIgnored
        );
        // The real keyup of an event we never armed is a no-op.
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_LWIN, 100)),
            WinTapOutcome::Ignored
        );
        assert_eq!(d.taps(), 0);
        // A real tap afterwards still fires.
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LWIN, 1000)),
            WinTapOutcome::Ignored
        );
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_LWIN, 1100)),
            WinTapOutcome::TapDetected
        );
    }

    #[test]
    fn dummy_key_echo_and_armed_injection_are_ignored() {
        let mut d = tap();
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_DUMMY, 0).injected()),
            WinTapOutcome::InjectedIgnored
        );
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_DUMMY, 10).injected()),
            WinTapOutcome::InjectedIgnored
        );
        // Even a non-injected VK_DUMMY is ignored (never a chord member).
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_DUMMY, 20)),
            WinTapOutcome::InjectedIgnored
        );
    }

    #[test]
    fn injected_letter_does_not_chord_a_real_win() {
        let mut d = tap();
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LWIN, 0)),
            WinTapOutcome::Ignored
        );
        // Our injected dummy between Win-down and Win-up must not
        // chord the tap (no feedback loop).
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_DUMMY, 50).injected()),
            WinTapOutcome::InjectedIgnored
        );
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_LWIN, 150)),
            WinTapOutcome::TapDetected
        );
    }

    #[test]
    fn altgr_ctrl_plus_rmenu_is_suppressed_and_never_a_tap() {
        let mut d = tap();
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LCONTROL, 0)),
            WinTapOutcome::Ignored
        );
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_RMENU, 10)),
            WinTapOutcome::AltGrSuppressed
        );
        // Win pressed while AltGr is active: another key is held, so it
        // is a chord — its release can never become a tap.
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LWIN, 20)),
            WinTapOutcome::Ignored
        );
        assert_eq!(d.feed(KeyEvent::keyup(VK_LWIN, 60)), WinTapOutcome::Ignored);
        assert_eq!(d.taps(), 0);
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_RMENU, 70)),
            WinTapOutcome::Ignored
        );
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_LCONTROL, 80)),
            WinTapOutcome::Ignored
        );
        // After releasing AltGr entirely, a bare tap fires again.
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LWIN, 100)),
            WinTapOutcome::Ignored
        );
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_LWIN, 150)),
            WinTapOutcome::TapDetected
        );
    }

    #[test]
    fn right_alt_without_ctrl_is_not_altgr() {
        let mut d = tap();
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_RMENU, 0)),
            WinTapOutcome::Ignored
        );
        // Plain right Alt then Win: Alt is another key, so it is a chord.
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LWIN, 10)),
            WinTapOutcome::Ignored
        );
        assert_eq!(d.feed(KeyEvent::keyup(VK_LWIN, 60)), WinTapOutcome::Ignored);
        assert_eq!(d.taps(), 0);
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_RMENU, 70)),
            WinTapOutcome::Ignored
        );
        // After releasing, a clean tap still works.
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LWIN, 100)),
            WinTapOutcome::Ignored
        );
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_LWIN, 150)),
            WinTapOutcome::TapDetected
        );
    }

    #[test]
    fn win_shift_f23_is_the_copilot_chord() {
        let mut d = tap();
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LWIN, 0)),
            WinTapOutcome::Ignored
        );
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LSHIFT, 20)),
            WinTapOutcome::ChordDetected
        );
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_F23, 40)),
            WinTapOutcome::CopilotChord
        );
        assert_eq!(copilot_chord_label(), "Win+Shift+F23");
        // Release of the chord never becomes a tap.
        assert_eq!(d.feed(KeyEvent::keyup(VK_F23, 60)), WinTapOutcome::Ignored);
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_LSHIFT, 70)),
            WinTapOutcome::Ignored
        );
        assert_eq!(d.feed(KeyEvent::keyup(VK_LWIN, 80)), WinTapOutcome::Ignored);
        assert_eq!(d.taps(), 0);
    }

    #[test]
    fn f23_without_shift_is_an_ordinary_chord() {
        let mut d = tap();
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LWIN, 0)),
            WinTapOutcome::Ignored
        );
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_F23, 30)),
            WinTapOutcome::ChordDetected
        );
        assert_eq!(d.feed(KeyEvent::keyup(VK_F23, 60)), WinTapOutcome::Ignored);
        assert_eq!(d.feed(KeyEvent::keyup(VK_LWIN, 80)), WinTapOutcome::Ignored);
    }

    #[test]
    fn ctrl_win_f23_is_also_copilot_chord() {
        let mut d = tap();
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LCONTROL, 0)),
            WinTapOutcome::Ignored
        );
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LWIN, 10)),
            WinTapOutcome::Ignored
        );
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_F23, 25)),
            WinTapOutcome::CopilotChord
        );
        assert_eq!(d.feed(KeyEvent::keyup(VK_F23, 50)), WinTapOutcome::Ignored);
        assert_eq!(d.feed(KeyEvent::keyup(VK_LWIN, 60)), WinTapOutcome::Ignored);
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_LCONTROL, 70)),
            WinTapOutcome::Ignored
        );
        assert_eq!(d.taps(), 0);
    }

    #[test]
    fn second_tap_fires_again() {
        let mut d = tap();
        for base in [0_u64, 1000] {
            assert_eq!(
                d.feed(KeyEvent::keydown(VK_LWIN, base)),
                WinTapOutcome::Ignored
            );
            assert_eq!(
                d.feed(KeyEvent::keyup(VK_LWIN, base + 80)),
                WinTapOutcome::TapDetected
            );
        }
        assert_eq!(d.taps(), 2);
    }

    #[test]
    fn stray_keyup_without_down_is_ignored() {
        let mut d = tap();
        assert_eq!(
            d.feed(KeyEvent::keyup(VK_LWIN, 100)),
            WinTapOutcome::Ignored
        );
        assert_eq!(d.taps(), 0);
    }

    #[test]
    fn reset_clears_held_state() {
        let mut d = tap();
        assert_eq!(
            d.feed(KeyEvent::keydown(VK_LWIN, 0)),
            WinTapOutcome::Ignored
        );
        d.reset();
        assert!(!d.win_held());
        assert_eq!(d.feed(KeyEvent::keyup(VK_LWIN, 50)), WinTapOutcome::Ignored);
        assert_eq!(d.taps(), 0);
    }

    #[test]
    fn lab_try_install_is_suppressed_without_any_os_call() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        assert!(!zug_platform::keyboard_hooks_allowed());

        let hook = try_install(true);
        assert_eq!(hook.status(), &StartMenuHookStatus::SuppressedInLab);
        assert!(!hook.is_installed());
        assert!(hook.poll_tap().is_none());

        // The suppression lands on the dry-run surface as evidence.
        let entries = zug_platform::log().entries();
        assert!(
            entries.iter().any(|e| e.api == "SetWindowsHookExW"
                && e.detail.contains("(suppressed: lab mode")),
            "dry-run log must show the suppressed hook install: {entries:?}"
        );
        zug_platform::log().clear();

        // Disabled setting: no hook, no log noise.
        let hook = try_install(false);
        assert_eq!(hook.status(), &StartMenuHookStatus::Disabled);
        assert!(hook.poll_tap().is_none());

        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn constants_match_win32() {
        assert_eq!(VK_LWIN, 0x005B);
        assert_eq!(VK_RWIN, 0x005C);
        assert_eq!(VK_DUMMY, 0x00E8);
        assert_eq!(VK_F23, 0x00F8);
        assert_eq!(TAP_WINDOW_MS, 300);
        // The re-exported hook flags match KBDLLHOOKSTRUCT bits.
        assert_eq!(LLKHF_INJECTED, 0x10);
        assert_eq!(LLKHF_EXTENDED, 0x01);
    }
}
