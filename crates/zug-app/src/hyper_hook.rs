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
//!
//! Hook callback policy (zustand-oracle audit, DESK-04B-fix):
//!
//! * `LLKHF_INJECTED` is checked FIRST: our own `SendInput` events
//!   return `CallNextHookEx` immediately, before any state is read or
//!   modified, so the hook can never swallow or re-interpret its own
//!   chords (no feedback loop).
//! * No `eprintln!`/blocking I/O anywhere in the callback: a
//!   `WH_KEYBOARD_LL` hook that exceeds the low-level timeout is
//!   silently unhooked by Windows, so the callback only does
//!   in-memory state work plus `SendInput` / `CallNextHookEx`.
//! * The hook thread pumps a blocking `GetMessageW` loop (no
//!   `PeekMessage` + sleep): `WM_QUIT` posted via
//!   `PostThreadMessageW` by [`HyperHook::close`] wakes it cleanly.
//! * Physical vs injected key ownership is tracked explicitly
//!   ([`PhysicalKeyTracker`], `injected_modifiers`,
//!   `injected_keys`): modifiers the user physically holds are never
//!   injected or released by us, and any injected modifier/key still
//!   down when Caps Lock is released, a new chord starts, or the
//!   hook thread exits is released with a keyup burst — including
//!   after a partially accepted `SendInput` (see
//!   [`apply_sent_inputs`]).
//!
//! Ownership: [`HyperHook`] owns the hook thread; `close()` (and
//! `Drop`) posts `WM_QUIT` to the hook thread, unhooks on that thread
//! and joins it.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

pub use zug_platform::hotkey::{LLKHF_EXTENDED, LLKHF_INJECTED};

use zug_win::hyper::{vk, HyperAction, HyperConfig, HyperMachine};

/// `VK_CAPITAL` (Caps Lock) — the default Hyper key.
pub const VK_CAPITAL: u32 = 0x0014;

/// Injected-modifier ownership bits (see [`modifier_bit`]).
pub const MOD_CTRL: u8 = 1;
/// Injected-modifier ownership bits (see [`modifier_bit`]).
pub const MOD_ALT: u8 = 2;
/// Injected-modifier ownership bits (see [`modifier_bit`]).
pub const MOD_SHIFT: u8 = 4;
/// Injected-modifier ownership bits (see [`modifier_bit`]).
pub const MOD_WIN: u8 = 8;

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

// ── Pure hook policy (unit-tested, no Win32) ──

/// One planned `SendInput` event: `(virtual-key, key-up?)`.
type InputEvent = (u16, bool);

/// Whether a `KBDLLHOOKSTRUCT.flags` word marks our own injected
/// event. The hook callback checks this FIRST — before `chorded`,
/// Caps Lock, or any state — and chains injected events untouched.
fn event_is_injected(flags: u32) -> bool {
    flags & LLKHF_INJECTED != 0
}

/// Ownership bit for a modifier virtual-key (0 for non-modifiers).
fn modifier_bit(vk: u16) -> u8 {
    match vk {
        vk::CONTROL => MOD_CTRL,
        vk::MENU => MOD_ALT,
        vk::SHIFT => MOD_SHIFT,
        vk::LWIN | vk::RWIN => MOD_WIN,
        _ => 0,
    }
}

/// The virtual-key for an ownership bit (0 for an unknown bit).
fn vk_for_bit(bit: u8) -> u16 {
    match bit {
        MOD_CTRL => vk::CONTROL,
        MOD_ALT => vk::MENU,
        MOD_SHIFT => vk::SHIFT,
        MOD_WIN => vk::LWIN,
        _ => 0,
    }
}

/// Tracks physically held keys from the hook stream.
///
/// `KBDLLHOOKSTRUCT.flags` has no autorepeat bit (bit `0x40` is
/// reserved), so repeat is derived here: a key-down for a key that
/// is already physically down is an auto-repeat. AltGr is derived
/// the same way: physical left-Ctrl held while physical right-Alt
/// (`VK_RMENU`) is held, so `altgr` stays true across subsequent
/// character events, not just on the right-Alt event itself.
///
/// Sided virtual-keys (`VK_LCONTROL`/`VK_RCONTROL`, `VK_LMENU`/
/// `VK_RMENU`, `VK_LSHIFT`/`VK_RSHIFT`, `VK_LWIN`/`VK_RWIN`) plus
/// the generic `VK_CONTROL`/`VK_MENU`/`VK_SHIFT` are all mapped:
/// left/right Ctrl are tracked as booleans (the generic code plus
/// `LLKHF_EXTENDED` disambiguates the side), every other modifier
/// is derived from the held set. Only physical events are recorded
/// — injected events never reach the tracker (fix #1).
#[derive(Clone, Debug, Default)]
struct PhysicalKeyTracker {
    /// Virtual-key codes currently physically held (sided codes as
    /// reported, plus generics).
    down: HashSet<u32>,
    /// Whether physical left-Ctrl is currently held.
    left_ctrl_down: bool,
    /// Whether physical right-Ctrl is currently held.
    right_ctrl_down: bool,
}

impl PhysicalKeyTracker {
    /// Records one physical event and returns `(is_repeat, is_altgr)`
    /// for it. `is_repeat` is computed *before* the held-set update
    /// (key-down while already held); `is_altgr` is computed
    /// *after* it, so the right-Alt event itself and every
    /// subsequent character event report AltGr while the combination
    /// is held.
    fn record(&mut self, vk: u32, key_up: bool, extended: bool) -> (bool, bool) {
        let repeat = !key_up && self.down.contains(&vk);
        if key_up {
            self.down.remove(&vk);
        } else {
            self.down.insert(vk);
        }
        // Sided Ctrl tracking: sided codes are unambiguous; the
        // generic VK_CONTROL disambiguates via LLKHF_EXTENDED.
        let left = vk == vk::LCONTROL as u32 || (vk == vk::CONTROL as u32 && !extended);
        let right = vk == vk::RCONTROL as u32 || (vk == vk::CONTROL as u32 && extended);
        if left {
            self.left_ctrl_down = !key_up;
        }
        if right {
            self.right_ctrl_down = !key_up;
        }
        let altgr = !key_up && self.left_ctrl_down && self.down.contains(&(vk::RMENU as u32));
        (repeat, altgr)
    }

    /// Whether any Ctrl (left, right or generic) is held.
    fn has_ctrl(&self) -> bool {
        self.left_ctrl_down || self.right_ctrl_down
    }

    /// Whether any Alt (left, right or generic) is held.
    fn has_alt(&self) -> bool {
        self.down.contains(&(vk::MENU as u32))
            || self.down.contains(&(vk::LMENU as u32))
            || self.down.contains(&(vk::RMENU as u32))
    }

    /// Whether any Shift (left, right or generic) is held.
    fn has_shift(&self) -> bool {
        self.down.contains(&(vk::SHIFT as u32))
            || self.down.contains(&(vk::LSHIFT as u32))
            || self.down.contains(&(vk::RSHIFT as u32))
    }

    /// Whether either Windows key is held.
    fn has_win(&self) -> bool {
        self.down.contains(&(vk::LWIN as u32)) || self.down.contains(&(vk::RWIN as u32))
    }

    /// Whether the physical modifier for a chord modifier `vk` is
    /// held (sided-aware: a held left-Ctrl counts for `VK_CONTROL`).
    fn modifier_held(&self, modifier: u16) -> bool {
        match modifier {
            vk::CONTROL => self.has_ctrl(),
            vk::MENU => self.has_alt(),
            vk::SHIFT => self.has_shift(),
            vk::LWIN | vk::RWIN => self.has_win(),
            _ => false,
        }
    }
}

/// Applies one event to the OS-visible modifier tracker: ONLY
/// non-swallowed (passed-through) events are recorded, because a
/// swallowed event never reaches the OS. This is what makes
/// `Caps↓, LShift↓, W↓` plan a full Hyper+W chord: the swallowed
/// `LShift↓` is physically down but NOT OS-held, so `Shift` is
/// injected like every other chord modifier.
fn apply_os_tracking(
    os_tracker: &mut PhysicalKeyTracker,
    vk: u32,
    key_up: bool,
    extended: bool,
    swallowed: bool,
) {
    if !swallowed {
        let _ = os_tracker.record(vk, key_up, extended);
    }
}

/// Plans a chord tap: modifiers down, key down, key up, owned
/// modifiers up (reverse order).
///
/// Modifiers already held *by the OS* (per the OS-visible tracker
/// fed by [`apply_os_tracking`]) are skipped entirely — we neither
/// inject their down nor their up, so we can never release a
/// modifier the user owns. Physically held but swallowed modifiers
/// are NOT OS-held and are therefore injected.
fn plan_chord_tap(chord: &[u16], held: &PhysicalKeyTracker) -> Vec<InputEvent> {
    if chord.is_empty() {
        return Vec::new();
    }
    let (modifiers, key) = chord.split_at(chord.len() - 1);
    let key = key[0];
    let mut inputs: Vec<InputEvent> = Vec::with_capacity(chord.len() * 2);
    let mut owned: Vec<u16> = Vec::new();
    for &modifier in modifiers {
        if held.modifier_held(modifier) {
            continue;
        }
        inputs.push((modifier, false));
        owned.push(modifier);
    }
    inputs.push((key, false));
    inputs.push((key, true));
    for &modifier in owned.iter().rev() {
        inputs.push((modifier, true));
    }
    inputs
}

/// Applies a `SendInput` result to the injected-ownership state.
///
/// `SendInput` returns the number of inputs actually inserted, which
/// may be less than requested (partial success). The first `sent`
/// inputs are the accepted prefix: downs set ownership bits / key
/// set entries, ups clear them. Anything accepted is therefore
/// tracked as still-injected and will be released by
/// [`release_items`] even if its matching up never went through.
fn apply_sent_inputs(
    inputs: &[InputEvent],
    sent: usize,
    injected_modifiers: &mut u8,
    injected_keys: &mut HashSet<u32>,
) {
    for (vk, key_up) in inputs.iter().take(sent.min(inputs.len())) {
        let bit = modifier_bit(*vk);
        if *key_up {
            if bit != 0 {
                *injected_modifiers &= !bit;
            } else {
                injected_keys.remove(&(*vk as u32));
            }
        } else if bit != 0 {
            *injected_modifiers |= bit;
        } else {
            injected_keys.insert(*vk as u32);
        }
    }
}

/// What one release keyup un-owns when the OS accepts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReleaseTag {
    /// Clears one injected-modifier ownership bit.
    ModBit(u8),
    /// Removes one injected key from the owned set.
    KeyVk(u32),
}

/// Plans the keyup burst releasing everything still injected
/// (keys first, then modifiers in reverse ownership order), each
/// keyup tagged with the ownership it clears when accepted.
fn release_items(
    injected_modifiers: u8,
    injected_keys: &HashSet<u32>,
) -> Vec<(InputEvent, ReleaseTag)> {
    let mut ups: Vec<(InputEvent, ReleaseTag)> = Vec::with_capacity(injected_keys.len() + 4);
    let mut keys: Vec<u32> = injected_keys.iter().copied().collect();
    keys.sort_unstable();
    for key in keys {
        ups.push(((key as u16, true), ReleaseTag::KeyVk(key)));
    }
    for bit in [MOD_WIN, MOD_SHIFT, MOD_ALT, MOD_CTRL] {
        if injected_modifiers & bit != 0 {
            ups.push(((vk_for_bit(bit), true), ReleaseTag::ModBit(bit)));
        }
    }
    ups
}

/// Clears ownership only for release keyups `SendInput` accepted
/// (the first `sent` items). Keyups the OS did NOT accept keep
/// their ownership so a later release retries them — ownership is
/// never forgotten before the release actually went through.
fn apply_release_sent(
    items: &[(InputEvent, ReleaseTag)],
    sent: usize,
    injected_modifiers: &mut u8,
    injected_keys: &mut HashSet<u32>,
) {
    for (_, tag) in items.iter().take(sent.min(items.len())) {
        match tag {
            ReleaseTag::ModBit(bit) => *injected_modifiers &= !bit,
            ReleaseTag::KeyVk(key) => {
                injected_keys.remove(key);
            }
        }
    }
}

// ── Windows hook installation ──

/// Converts a planned input burst to `INPUT` records and sends it.
/// Returns the number of inputs the OS accepted.
#[cfg(windows)]
fn send_inputs(inputs: &[InputEvent]) -> usize {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
    };
    if inputs.is_empty() {
        return 0;
    }
    let owned: Vec<INPUT> = inputs
        .iter()
        .map(|(vk, key_up)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(*vk),
                    dwFlags: if *key_up {
                        KEYEVENTF_KEYUP
                    } else {
                        windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS(0)
                    },
                    ..Default::default()
                },
            },
        })
        .collect();
    // SAFETY: `owned` holds initialized INPUT records whose count
    // matches `size`; SendInput copies them synchronously.
    unsafe { SendInput(&owned, std::mem::size_of::<INPUT>() as i32) as usize }
}

/// Sends the keyup burst for everything still injected. Ownership
/// is cleared ONLY for keyups `SendInput` actually accepted (the
/// accepted prefix); anything not accepted stays owned for the next
/// release attempt. No-op when nothing is injected. Contains no
/// I/O: safe to call from the hook callback and the unhook path.
#[cfg(windows)]
fn release_injected(state: &mut HookState) {
    if state.injected_modifiers == 0 && state.injected_keys.is_empty() {
        return;
    }
    let items = release_items(state.injected_modifiers, &state.injected_keys);
    let events: Vec<InputEvent> = items.iter().map(|(event, _)| *event).collect();
    let sent = send_inputs(&events);
    apply_release_sent(
        &items,
        sent,
        &mut state.injected_modifiers,
        &mut state.injected_keys,
    );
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
            // Never leak the stalled thread: hand its handles to a
            // HyperHook and shut it down (sets the flag, posts
            // WM_QUIT, joins) before reporting failure.
            let mut stalled = HyperHook {
                status: HyperHookStatus::Failed(
                    "hook thread timed out waiting for readiness".to_owned(),
                ),
                shutdown: Some(shutdown),
                thread_id: Some(thread_id),
                thread: Some(handle),
            };
            let status = stalled.status().clone();
            stalled.shutdown_inner();
            HyperHook {
                status,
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
            tracker: PhysicalKeyTracker::default(),
            os_tracker: PhysicalKeyTracker::default(),
            injected_modifiers: 0,
            injected_keys: HashSet::new(),
        });
    });
    let _ = ready_tx.send(Ok(()));
    run_pump(&shutdown, hook);
    HOOK_STATE.with(|cell| {
        *cell.borrow_mut() = None;
    });
    let _ = unsafe { DestroyWindow(hwnd) };
}

/// Blocking message pump: `GetMessageW` sleeps until a message
/// arrives, so `WM_QUIT` (posted by `close()` via
/// `PostThreadMessageW`) wakes the loop immediately — no polling,
/// no latency. On exit, anything still injected is released BEFORE
/// unhooking, so no modifier or key can stick past shutdown.
#[cfg(windows)]
fn run_pump(shutdown: &Arc<AtomicBool>, hook: windows::Win32::UI::WindowsAndMessaging::HHOOK) {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, TranslateMessage, UnhookWindowsHookEx,
    };
    loop {
        if shutdown.load(Ordering::Relaxed) {
            break;
        }
        let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
        // SAFETY: `msg` is valid storage for one retrieved message;
        // GetMessageW blocks until a message arrives. Returns 0 on
        // WM_QUIT (our shutdown signal) and nonzero otherwise.
        let ret = unsafe { GetMessageW(&raw mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        // SAFETY: `msg` was filled by GetMessageW above.
        unsafe {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }
    // Release anything still injected (e.g. a partially accepted
    // SendInput whose keyups never went through) before unhooking.
    // Bounded retry: an unaccepted keyup stays owned, so each
    // attempt can progress (or give up after 4 tries, never hang).
    HOOK_STATE.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            if let Some(state) = slot.as_mut() {
                for _ in 0..4 {
                    if state.injected_modifiers == 0 && state.injected_keys.is_empty() {
                        break;
                    }
                    release_injected(state);
                }
            }
        }
    });
    // SAFETY: `hook` was returned by SetWindowsHookExW on this thread
    // and is unhooked here, exactly once.
    let _ = unsafe { UnhookWindowsHookEx(hook) };
}

#[cfg(windows)]
struct HookState {
    machine: HyperMachine,
    /// Chord keys whose original keyup must be swallowed (their tap
    /// was already injected by the chord burst).
    chorded: HashSet<u32>,
    /// Physically held keys (repeat + AltGr derivation).
    tracker: PhysicalKeyTracker,
    /// OS-visible held keys: only events passed through to the OS
    /// (see [`apply_os_tracking`]). Chord planning consults this,
    /// never the physical tracker.
    os_tracker: PhysicalKeyTracker,
    /// Modifiers we injected down and have not yet released.
    injected_modifiers: u8,
    /// Key downs we injected and have not yet released.
    injected_keys: HashSet<u32>,
}

#[cfg(windows)]
std::thread_local! {
    static HOOK_STATE: std::cell::RefCell<Option<HookState>> = const { std::cell::RefCell::new(None) };
}

/// `WH_KEYBOARD_LL` callback: translate to
/// [`zug_win::hyper::KeyEvent`], feed the thread-local machine, and
/// act on its verdict — swallow the Hyper key, inject the quick key
/// (quick tap) or the full chord (held chord), chain everything
/// else to `CallNextHookEx`.
///
/// Callback rules: injected events chain immediately (checked first,
/// before any state); no I/O of any kind; every `SendInput` result
/// is folded into the injected-ownership state so leftovers are
/// always released (Caps Lock release, next chord, or unhook).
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
    let flags = ks.flags.0;
    // FIX #1: injected events (our own SendInput chords) chain FIRST,
    // before chorded/CapsLock checks or any state mutation, so we can
    // never swallow our own events.
    if event_is_injected(flags) {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    let down = match wparam.0 {
        x if x == WM_KEYDOWN as usize || x == WM_SYSKEYDOWN as usize => true,
        x if x == WM_KEYUP as usize || x == WM_SYSKEYUP as usize => false,
        _ => {
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }
    };
    let vk_u32 = ks.vkCode;
    let vk = vk_u32 as u16;
    let extended = flags & LLKHF_EXTENDED != 0;
    let time_ms = u64::from(ks.time);
    let mut swallow = false;
    HOOK_STATE.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else {
            return;
        };
        let Some(state) = slot.as_mut() else {
            return;
        };
        // FIX #2: physical tracking (no reserved-bit repeat, real
        // AltGr) happens for every physical event, before any
        // swallow decision, so held-key state never drifts.
        let (repeat, altgr) = state.tracker.record(vk_u32, !down, extended);
        // The keyup of a chorded key: its tap already went out inside
        // the chord burst, so swallow the stray keyup (the machine
        // would pass it through, which the app never saw a keydown
        // for).
        if !down && vk != vk::CAPITAL && state.chorded.remove(&vk_u32) {
            swallow = true;
            return;
        }
        let event = zug_win::hyper::KeyEvent {
            vk,
            key_up: !down,
            injected: false,
            repeat,
            altgr,
            time_ms,
        };
        match state.machine.feed(event) {
            HyperAction::Suppress => {
                swallow = true;
                // Caps Lock released: release anything still injected
                // (partial SendInput leftovers). Full taps already
                // released everything, so this is normally a no-op.
                if !down && vk == vk::CAPITAL {
                    release_injected(state);
                }
            }
            HyperAction::SendQuickKey(quick) => {
                swallow = true;
                // Re-inject the quick key (Caps Lock toggle / Escape)
                // so a quick tap still works while the real Caps
                // Lock events stay suppressed. Ownership is recorded
                // from the accepted prefix of the burst.
                let plan: [InputEvent; 2] = [(quick, false), (quick, true)];
                let sent = send_inputs(&plan);
                apply_sent_inputs(
                    &plan,
                    sent,
                    &mut state.injected_modifiers,
                    &mut state.injected_keys,
                );
            }
            HyperAction::SendChord(chord) => {
                swallow = true;
                state.chorded.insert(vk_u32);
                // Clear any partial leftovers before the new chord so
                // we never double-inject a modifier.
                release_injected(state);
                let plan = plan_chord_tap(&chord, &state.os_tracker);
                let sent = send_inputs(&plan);
                apply_sent_inputs(
                    &plan,
                    sent,
                    &mut state.injected_modifiers,
                    &mut state.injected_keys,
                );
            }
            HyperAction::PassThrough => {
                // Visible to the OS: record it so chord planning
                // knows which modifiers the OS already holds.
                apply_os_tracking(&mut state.os_tracker, vk_u32, !down, extended, false);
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
            machine.feed(KeyEvent::down(vk::CAPITAL, 0)),
            HyperAction::Suppress
        );
        assert_eq!(
            machine.feed(KeyEvent::up(vk::CAPITAL, 120)),
            HyperAction::SendQuickKey(vk::CAPITAL)
        );

        let mut machine = HyperMachine::new(HyperConfig {
            quick_press: QuickPress::OriginalKey,
            ..HyperConfig::default()
        });
        machine.feed(KeyEvent::down(vk::CAPITAL, 0));
        assert_eq!(
            machine.feed(KeyEvent::down(0x57, 50)), // W
            HyperAction::SendChord(vec![vk::CONTROL, vk::MENU, vk::SHIFT, vk::LWIN, 0x57,])
        );
        // Releasing Hyper after a chord sends no quick key and the
        // chord burst already released every modifier (cleanup).
        assert_eq!(
            machine.feed(KeyEvent::up(vk::CAPITAL, 120)),
            HyperAction::Suppress
        );

        // Injected events (our own SendInput) never re-trigger.
        let mut machine = HyperMachine::new(HyperConfig::default());
        let injected = KeyEvent {
            injected: true,
            ..KeyEvent::down(vk::CAPITAL, 0)
        };
        assert_eq!(machine.feed(injected), HyperAction::PassThrough);
        assert!(!machine.is_held());
    }

    #[test]
    fn constants_match_win32() {
        assert_eq!(VK_CAPITAL, 0x0014);
        assert_eq!(vk::CAPITAL, 0x14);
        assert_eq!(LLKHF_INJECTED, 0x10);
        assert_eq!(LLKHF_EXTENDED, 0x01);
    }

    #[test]
    fn injected_flag_is_the_first_check() {
        // Fix #1 policy primitive: only LLKHF_INJECTED marks an event
        // as ours; extended/physical events are not injected.
        assert!(event_is_injected(LLKHF_INJECTED));
        assert!(event_is_injected(LLKHF_INJECTED | LLKHF_EXTENDED));
        assert!(!event_is_injected(0));
        assert!(!event_is_injected(LLKHF_EXTENDED));
    }

    #[test]
    fn physical_tracker_derives_repeat_without_reserved_bit() {
        // Fix #2: repeat = key-down while already physically down.
        let mut tracker = PhysicalKeyTracker::default();
        let key = 0x57u32; // W
        let (repeat, _) = tracker.record(key, false, false);
        assert!(!repeat, "first press is not a repeat");
        assert!(tracker.down.contains(&key));
        let (repeat, _) = tracker.record(key, false, false);
        assert!(repeat, "second down without an up is an auto-repeat");
        let (repeat, _) = tracker.record(key, true, false);
        assert!(!repeat, "key-up is never a repeat");
        assert!(!tracker.down.contains(&key));
        let (repeat, _) = tracker.record(key, false, false);
        assert!(!repeat, "press after release is fresh");
    }

    #[test]
    fn physical_tracker_derives_real_altgr() {
        // Fix #2: AltGr = physical left-Ctrl + extended right-Alt.
        let mut tracker = PhysicalKeyTracker::default();
        // Right-Alt alone is not AltGr.
        let (_, altgr) = tracker.record(vk::RMENU as u32, false, true);
        assert!(!altgr);
        tracker.record(vk::RMENU as u32, true, true);
        // Left-Ctrl (VK_CONTROL, not extended) then right-Alt.
        tracker.record(vk::CONTROL as u32, false, false);
        let (_, altgr) = tracker.record(vk::RMENU as u32, false, true);
        assert!(altgr, "LCtrl + extended RMenu is AltGr");
        // AltGr stays active across subsequent character events.
        let (_, altgr) = tracker.record(0x45u32, false, false); // E
        assert!(altgr, "character event under AltGr still reports AltGr");
        tracker.record(0x45u32, true, false);
        tracker.record(vk::RMENU as u32, true, true);
        tracker.record(vk::CONTROL as u32, true, false);
        // Right-Ctrl (extended) is not left-Ctrl: no AltGr.
        tracker.record(vk::CONTROL as u32, false, true);
        let (_, altgr) = tracker.record(vk::RMENU as u32, false, true);
        assert!(!altgr, "RCtrl + RMenu is not AltGr");
    }

    #[test]
    fn physical_tracker_maps_sided_vks() {
        // Fix2-1: sided codes + generics all count for held checks.
        let mut tracker = PhysicalKeyTracker::default();
        tracker.record(vk::LCONTROL as u32, false, false);
        assert!(tracker.has_ctrl());
        assert!(tracker.left_ctrl_down);
        tracker.record(vk::LCONTROL as u32, true, false);
        assert!(!tracker.has_ctrl());
        tracker.record(vk::RCONTROL as u32, false, true);
        assert!(tracker.has_ctrl());
        assert!(tracker.right_ctrl_down);
        tracker.record(vk::RCONTROL as u32, true, true);
        tracker.record(vk::CONTROL as u32, false, false); // generic left
        assert!(tracker.has_ctrl() && tracker.left_ctrl_down);
        tracker.record(vk::CONTROL as u32, true, false);
        tracker.record(vk::CONTROL as u32, false, true); // generic right
        assert!(tracker.has_ctrl() && tracker.right_ctrl_down);
        tracker.record(vk::CONTROL as u32, true, true);
        tracker.record(vk::LMENU as u32, false, false);
        assert!(tracker.has_alt());
        tracker.record(vk::LMENU as u32, true, false);
        tracker.record(vk::LSHIFT as u32, false, false);
        assert!(tracker.has_shift());
        tracker.record(vk::LSHIFT as u32, true, false);
        tracker.record(vk::RSHIFT as u32, false, true);
        assert!(tracker.has_shift());
        tracker.record(vk::RSHIFT as u32, true, true);
        tracker.record(vk::RWIN as u32, false, false);
        assert!(tracker.has_win());
        tracker.record(vk::RWIN as u32, true, false);
        assert!(!tracker.has_win());
        // Sided AltGr: VK_LCONTROL + VK_RMENU.
        tracker.record(vk::LCONTROL as u32, false, false);
        let (_, altgr) = tracker.record(vk::RMENU as u32, false, true);
        assert!(altgr, "sided VK_LCONTROL + VK_RMENU is AltGr");
    }

    #[test]
    fn chord_plan_skips_physically_held_modifiers() {
        // Fix #3: never inject/release a modifier the user holds.
        // Fix2-1: a held SIDED left-Ctrl still counts for VK_CONTROL.
        let chord = vec![vk::CONTROL, vk::MENU, vk::SHIFT, vk::LWIN, 0x57];
        let mut held = PhysicalKeyTracker::default();
        held.record(vk::LCONTROL as u32, false, false);
        let plan = plan_chord_tap(&chord, &held);
        assert!(
            !plan.iter().any(|(key, _)| *key == vk::CONTROL),
            "physically held Ctrl must not appear in the plan: {plan:?}"
        );
        assert!(plan.contains(&(vk::MENU, false)));
        assert!(plan.contains(&(0x57, false)));
        assert!(plan.contains(&(0x57, true)));
        assert_eq!(plan.last(), Some(&(vk::MENU, true)));
        // Empty chord plans nothing.
        assert!(plan_chord_tap(&[], &PhysicalKeyTracker::default()).is_empty());
    }

    #[test]
    fn swallowed_shift_is_still_injected_in_chord() {
        // Fix3-1 regression, mirroring low_level_proc: Caps↓,
        // LShift↓, W↓. The machine swallows LShift↓, so the OS
        // never holds Shift; the W chord plan must inject Shift.
        fn feed(
            machine: &mut HyperMachine,
            physical: &mut PhysicalKeyTracker,
            os: &mut PhysicalKeyTracker,
            vk: u32,
            key_up: bool,
            extended: bool,
            time_ms: u64,
        ) -> HyperAction {
            let (repeat, altgr) = physical.record(vk, key_up, extended);
            let action = machine.feed(KeyEvent {
                vk: vk as u16,
                key_up,
                injected: false,
                repeat,
                altgr,
                time_ms,
            });
            let swallowed = action != HyperAction::PassThrough;
            apply_os_tracking(os, vk, key_up, extended, swallowed);
            action
        }
        let mut machine = HyperMachine::new(HyperConfig {
            quick_press: QuickPress::OriginalKey,
            ..HyperConfig::default()
        });
        let mut physical = PhysicalKeyTracker::default();
        let mut os = PhysicalKeyTracker::default();
        assert_eq!(
            feed(
                &mut machine,
                &mut physical,
                &mut os,
                vk::CAPITAL as u32,
                false,
                false,
                0
            ),
            HyperAction::Suppress
        );
        assert_eq!(
            feed(
                &mut machine,
                &mut physical,
                &mut os,
                vk::LSHIFT as u32,
                false,
                false,
                10
            ),
            HyperAction::Suppress,
            "modifiers held alongside Hyper are swallowed"
        );
        assert!(physical.has_shift(), "Shift is physically held");
        assert!(
            !os.has_shift(),
            "swallowed: the OS never received LShift down"
        );
        let action = feed(&mut machine, &mut physical, &mut os, 0x57, false, false, 50);
        let HyperAction::SendChord(chord) = action else {
            panic!("expected a chord, got {action:?}");
        };
        let plan = plan_chord_tap(&chord, &os);
        assert!(
            plan.contains(&(vk::SHIFT, false)) && plan.contains(&(vk::SHIFT, true)),
            "chord must inject Shift (full Hyper+W): {plan:?}"
        );
        // Contrast: a passed-through Shift IS OS-held and skipped.
        let mut os2 = PhysicalKeyTracker::default();
        apply_os_tracking(&mut os2, vk::LSHIFT as u32, false, false, false);
        assert!(os2.has_shift());
        let plan2 = plan_chord_tap(&chord, &os2);
        assert!(
            !plan2.iter().any(|(key, _)| *key == vk::SHIFT),
            "OS-held Shift must be skipped: {plan2:?}"
        );
    }

    #[test]
    fn partial_send_input_keeps_accepted_prefix_owned() {
        // Fix #3: a partially accepted burst leaves its accepted
        // downs owned, so the unhook/release path can clean them up.
        let chord = vec![vk::CONTROL, vk::MENU, vk::SHIFT, vk::LWIN, 0x57];
        let plan = plan_chord_tap(&chord, &PhysicalKeyTracker::default());
        // Only Ctrl+Alt downs accepted.
        let (mut mods, mut keys) = (0u8, HashSet::new());
        apply_sent_inputs(&plan, 2, &mut mods, &mut keys);
        assert_eq!(mods, MOD_CTRL | MOD_ALT);
        assert!(keys.is_empty());
        let ups: Vec<InputEvent> = release_items(mods, &keys)
            .into_iter()
            .map(|(event, _)| event)
            .collect();
        assert_eq!(ups, vec![(vk::MENU, true), (vk::CONTROL, true)]);
        // Full burst accepted: nothing left owned.
        let (mut mods, mut keys) = (0u8, HashSet::new());
        apply_sent_inputs(&plan, plan.len(), &mut mods, &mut keys);
        assert_eq!(mods, 0);
        assert!(keys.is_empty());
        assert!(release_items(mods, &keys).is_empty());
        // Key down accepted but key up not: the key stays owned.
        let (mut mods, mut keys) = (0u8, HashSet::new());
        apply_sent_inputs(&plan, plan.len() - 5, &mut mods, &mut keys);
        assert!(keys.contains(&0x57u32));
        let ups: Vec<InputEvent> = release_items(mods, &keys)
            .into_iter()
            .map(|(event, _)| event)
            .collect();
        assert_eq!(ups[0], (0x57, true), "keys release before modifiers");
    }

    #[test]
    fn release_items_order_tags_and_partial_acceptance() {
        // Fix2-2: order + tags, and ownership clears ONLY for
        // keyups SendInput accepted.
        let keys: HashSet<u32> = [0x57u32, 0x41u32].into_iter().collect();
        let items = release_items(MOD_CTRL | MOD_ALT | MOD_SHIFT | MOD_WIN, &keys);
        let events: Vec<InputEvent> = items.iter().map(|(event, _)| *event).collect();
        assert_eq!(
            events,
            vec![
                (0x41, true),
                (0x57, true),
                (vk::LWIN, true),
                (vk::SHIFT, true),
                (vk::MENU, true),
                (vk::CONTROL, true),
            ]
        );
        assert_eq!(items[0].1, ReleaseTag::KeyVk(0x41));
        assert_eq!(items[3].1, ReleaseTag::ModBit(MOD_SHIFT));
        // Only the first two keyups accepted: keys clear, modifiers
        // (not accepted) stay owned for the next release attempt.
        let (mut mods, mut keys) = (MOD_CTRL | MOD_ALT | MOD_SHIFT | MOD_WIN, keys);
        apply_release_sent(&items, 2, &mut mods, &mut keys);
        assert!(keys.is_empty());
        assert_eq!(mods, MOD_CTRL | MOD_ALT | MOD_SHIFT | MOD_WIN);
        // Nothing accepted: everything stays owned.
        let (mut mods, mut keys) = (MOD_CTRL, HashSet::from([0x41u32]));
        let items = release_items(mods, &keys);
        apply_release_sent(&items, 0, &mut mods, &mut keys);
        assert_eq!(mods, MOD_CTRL);
        assert!(keys.contains(&0x41u32));
    }

    #[test]
    fn machine_altgr_and_repeat_events_from_tracker_pass_through() {
        // End-to-end policy: tracker-derived AltGr/repeat feed the
        // machine, which passes AltGr through and suppresses repeats.
        let mut tracker = PhysicalKeyTracker::default();
        let mut machine = HyperMachine::new(HyperConfig::default());
        machine.feed(KeyEvent::down(vk::CAPITAL, 0));
        tracker.record(vk::CONTROL as u32, false, false);
        let (repeat, altgr) = tracker.record(vk::RMENU as u32, false, true);
        assert!((repeat, altgr) == (false, true));
        let event = KeyEvent {
            vk: vk::RMENU,
            key_up: false,
            injected: false,
            repeat,
            altgr,
            time_ms: 50,
        };
        assert_eq!(machine.feed(event), HyperAction::PassThrough);
        // Auto-repeat of the hyper key is suppressed, not re-timed.
        tracker.record(vk::CAPITAL as u32, false, false);
        let (repeat, _) = tracker.record(vk::CAPITAL as u32, false, false);
        assert!(repeat);
        let event = KeyEvent {
            vk: vk::CAPITAL,
            key_up: false,
            injected: false,
            repeat,
            altgr: false,
            time_ms: 80,
        };
        assert_eq!(machine.feed(event), HyperAction::Suppress);
    }
}
