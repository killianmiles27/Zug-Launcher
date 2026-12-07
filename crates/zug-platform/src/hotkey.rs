//! CORE-01 — global launcher hotkey (Alt+Space), pure state machine + Win32.
//!
//! Two layers live here, deliberately separable:
//!
//! 1. **Pure deterministic machine** (`HotkeyStateMachine`): fed synthetic
//!    [`KeyEvent`]s, emits [`HotkeyOutcome`]. Handles taps, chords, key repeats
//!    (`MOD_NOREPEAT` / keydown repeat filtering), injected events
//!    (`LLKHF_INJECTED`), AltGr (`VK_RMENU` + extended / Ctrl+Alt
//!    disambiguation) and exact-match modifier chords. No Win32, no threads.
//!    Unit tests feed it synthetic events; the low-level hook feeds it real
//!    `KBDLLHOOKSTRUCT`s through the same `KeyEvent` shape.
//! 2. **Safe Win32 wrapper** (`register_launcher_hotkey` / `register_hotkey` +
//!    `HotkeyHandle`): `RegisterHotKey(MOD_ALT|MOD_NOREPEAT, VK_SPACE)` on a
//!    message-only window, with `WH_KEYBOARD_LL` fallback when the combo is
//!    already owned. Strictly refuses to install anything when
//!    `crate::hotkeys_allowed()` is false (lab mode): it records the
//!    suppression in the dry-run log and returns
//!    [`HotkeyError::SuppressedInLab`] *before* any OS call.
//! 3. **Wake seam** (`TriggerNotify` / `TriggerWake`): the hotkey thread
//!    signals a cloneable notifier at the same moment it queues a
//!    [`HotkeyTrigger`], so a consumer can *block* on the trigger instead of
//!    polling `try_recv` on a timer. The signal is sticky — a trigger that
//!    arrives before the wait resolves the wait immediately, so nothing is
//!    lost between waits, and [`HotkeyHandle::recv_timeout`] covers the
//!    blocking style that prefers the channel itself.
//!
//! **Injected-event filtering** (Win32 limitation): `WM_HOTKEY` carries no
//! `LLKHF_INJECTED` flag and does not identify its source, so the
//! `RegisterHotKey` path cannot tell a physical Alt+Space from a synthetic
//! `SendInput` one. Only the `WH_KEYBOARD_LL` fallback observes
//! `KBDLLHOOKSTRUCT.flags` and can filter `LLKHF_INJECTED` via this state
//! machine. The pure machine accepts injected synthetic events; the
//! `WM_HOTKEY` path never supplies that flag.
//!
//! The elevated-app note from the spec is honoured by running the hotkey
//! thread at the caller's integrity (no elevation, no UAC): the low-level
//! fallback still sees elevated input only when Zug runs at that integrity,
//! and the module documents that as a follow-up elevated-helper path rather
//! than silently claiming full coverage. Conflict display text names the
//! usual owners (PowerToys Run, Flow Launcher, Raycast) because Win32 only
//! reports `ERROR_HOTKEY_ALREADY_REGISTERED` (1409) without identifying the
//! owning process. Never call the registration entry points from tests
//! outside lab mode: they would install a real Alt+Space hook (AGENTS.md
//! §2.2).

use std::collections::BTreeSet;
use std::fmt;
use std::future::Future;
#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::thread::JoinHandle;
use std::time::Duration;

// ── Virtual keys (mirrors `windows::Win32::UI::Input::KeyboardAndMouse`) ──

/// `VK_SPACE` (' ').
pub const VK_SPACE: u32 = 0x0020;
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
/// `VK_SHIFT` (generic Shift).
pub const VK_SHIFT: u32 = 0x0010;
/// `VK_LSHIFT` (left Shift).
pub const VK_LSHIFT: u32 = 0x00A0;
/// `VK_RSHIFT` (right Shift).
pub const VK_RSHIFT: u32 = 0x00A1;
/// `VK_LWIN` (left Windows key).
pub const VK_LWIN: u32 = 0x005B;
/// `VK_RWIN` (right Windows key).
pub const VK_RWIN: u32 = 0x005C;
/// `VK_A` — filler for chord tests.
pub const VK_A: u32 = 0x0041;
/// `VK_B` — filler for chord tests.
pub const VK_B: u32 = 0x0042;

// ── Low-level hook flags (mirrors `KBDLLHOOKSTRUCT_FLAGS`) ──

/// `LLKHF_EXTENDED` (key is extended, e.g. right Alt).
pub const LLKHF_EXTENDED: u32 = 0x0000_0001;
/// `LLKHF_LOWER_IL_INJECTED`.
pub const LLKHF_LOWER_IL_INJECTED: u32 = 0x0000_0002;
/// `LLKHF_INJECTED` (event is synthetic — never triggers the launcher).
pub const LLKHF_INJECTED: u32 = 0x0000_0010;
/// `LLKHF_ALTDOWN` (Alt is currently held, per the hook struct).
pub const LLKHF_ALTDOWN: u32 = 0x0000_0020;
/// `LLKHF_DOWN` (key is down).
pub const LLKHF_DOWN: u32 = 0x0000_0040;
/// `LLKHF_UP` (key is up).
pub const LLKHF_UP: u32 = 0x0000_0080;

// ── RegisterHotKey modifiers (mirrors `HOT_KEY_MODIFIERS`) ──

/// `MOD_ALT`.
pub const MOD_ALT: u32 = 0x0001;
/// `MOD_CONTROL`.
pub const MOD_CONTROL: u32 = 0x0002;
/// `MOD_SHIFT`.
pub const MOD_SHIFT: u32 = 0x0004;
/// `MOD_WIN`.
pub const MOD_WIN: u32 = 0x0008;
/// `MOD_NOREPEAT` — holding the combo does not repeat (0x4000, not 0x0004).
pub const MOD_NOREPEAT: u32 = 0x4000;

/// `ERROR_HOTKEY_ALREADY_REGISTERED` — another app owns the combo.
pub const ERROR_HOTKEY_ALREADY_REGISTERED: u32 = 1409;
/// `ERROR_HOTKEY_NOT_REGISTERED`.
pub const ERROR_HOTKEY_NOT_REGISTERED: u32 = 1419;

/// Hotkey id used for the launcher combo (per-window, `RegisterHotKey`).
pub const LAUNCHER_HOTKEY_ID: i32 = 1;

// ── Hotkey definition ──

/// A fully specified hotkey: modifiers + main key + repeat policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HotkeyDef {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub vk: u32,
    pub no_repeat: bool,
}

impl HotkeyDef {
    /// Default launcher combo: `Alt+Space` with `MOD_NOREPEAT`, per spec.
    pub fn launcher_default() -> Self {
        Self {
            ctrl: false,
            alt: true,
            shift: false,
            win: false,
            vk: VK_SPACE,
            no_repeat: true,
        }
    }

    /// Win32 modifier mask for `RegisterHotKey`, including `MOD_NOREPEAT`
    /// when `no_repeat` is set.
    pub fn win32_modifiers(self) -> u32 {
        let mut mods = 0u32;
        if self.ctrl {
            mods |= MOD_CONTROL;
        }
        if self.alt {
            mods |= MOD_ALT;
        }
        if self.shift {
            mods |= MOD_SHIFT;
        }
        if self.win {
            mods |= MOD_WIN;
        }
        if self.no_repeat {
            mods |= MOD_NOREPEAT;
        }
        mods
    }

    /// Human-readable name, e.g. `Alt+Space`, `Ctrl+Alt+Space`.
    pub fn display_name(self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.win {
            parts.push("Win");
        }
        parts.push(vk_name(self.vk));
        parts.join("+")
    }

    fn matches_modifiers(self, mods: ModifierState) -> bool {
        mods.any_ctrl() == self.ctrl
            && mods.any_alt() == self.alt
            && mods.any_shift() == self.shift
            && mods.any_win() == self.win
    }
}

impl Default for HotkeyDef {
    fn default() -> Self {
        Self::launcher_default()
    }
}

/// Display name for a virtual key.
fn vk_name(vk: u32) -> &'static str {
    match vk {
        VK_SPACE => "Space",
        VK_MENU => "Alt",
        VK_LMENU => "Alt",
        VK_RMENU => "Alt",
        VK_CONTROL => "Ctrl",
        VK_LCONTROL => "Ctrl",
        VK_RCONTROL => "Ctrl",
        VK_SHIFT => "Shift",
        VK_LSHIFT => "Shift",
        VK_RSHIFT => "Shift",
        VK_LWIN => "Win",
        VK_RWIN => "Win",
        VK_A => "A",
        VK_B => "B",
        _ => "Key",
    }
}

// ── Synthetic key events ──

/// One key transition, either from a synthetic test or a real low-level hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub vk: u32,
    pub flags: u32,
    /// `true` = keydown (`WM_KEYDOWN`/`WM_SYSKEYDOWN`), `false` = keyup.
    pub down: bool,
}

impl KeyEvent {
    pub fn keydown(vk: u32) -> Self {
        Self {
            vk,
            flags: LLKHF_DOWN,
            down: true,
        }
    }

    pub fn keyup(vk: u32) -> Self {
        Self {
            vk,
            flags: LLKHF_UP,
            down: false,
        }
    }

    pub fn keydown_extended(vk: u32) -> Self {
        Self {
            vk,
            flags: LLKHF_DOWN | LLKHF_EXTENDED,
            down: true,
        }
    }

    /// Marks the event as synthesized (`LLKHF_INJECTED`).
    pub fn injected(mut self) -> Self {
        self.flags |= LLKHF_INJECTED;
        self
    }

    /// Marks the event with `LLKHF_EXTENDED`.
    pub fn extended(mut self) -> Self {
        self.flags |= LLKHF_EXTENDED;
        self
    }

    pub fn is_injected(self) -> bool {
        self.flags & LLKHF_INJECTED != 0
    }

    pub fn is_extended(self) -> bool {
        self.flags & LLKHF_EXTENDED != 0
    }
}

// ── Modifier tracking ──

/// Currently held modifier keys. `right_alt_extended` remembers whether the
/// held right Alt arrived with `LLKHF_EXTENDED` — the AltGr disambiguator.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModifierState {
    pub left_alt: bool,
    pub right_alt: bool,
    pub right_alt_extended: bool,
    pub generic_alt: bool,
    pub left_ctrl: bool,
    pub right_ctrl: bool,
    pub generic_ctrl: bool,
    pub left_shift: bool,
    pub right_shift: bool,
    pub generic_shift: bool,
    pub left_win: bool,
    pub right_win: bool,
}

impl ModifierState {
    pub fn any_alt(self) -> bool {
        self.left_alt || self.right_alt || self.generic_alt
    }

    pub fn any_ctrl(self) -> bool {
        self.left_ctrl || self.right_ctrl || self.generic_ctrl
    }

    pub fn any_shift(self) -> bool {
        self.left_shift || self.right_shift || self.generic_shift
    }

    pub fn any_win(self) -> bool {
        self.left_win || self.right_win
    }

    /// AltGr: right Alt (extended) held *with* Ctrl. Plain right Alt without
    /// Ctrl — extended or not — is ordinary Alt, so it still triggers.
    /// Left Alt + Ctrl is a distinct `Ctrl+Alt` chord (mismatch), not AltGr.
    pub fn alt_gr_active(self) -> bool {
        self.right_alt_extended && self.any_ctrl()
    }
}

// ── Outcomes ──

/// What the state machine decided for one fed event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyOutcome {
    /// No trigger (tap without full chord, modifier transitions, unrelated key).
    Ignored,
    /// The hotkey fired — caller toggles the launcher.
    Triggered,
    /// Holding the key produced an OS auto-repeat keydown; filtered per
    /// `MOD_NOREPEAT` / keydown repeat filtering.
    RepeatSuppressed,
    /// `LLKHF_INJECTED` synthetic event — ignored without touching state, so
    /// the app's own `SendInput` can never arm or fire the launcher.
    InjectedIgnored,
    /// `Ctrl+Alt` AltGr (right Alt extended + Ctrl) — not `Alt+Space`.
    AltGrSuppressed,
    /// Alt held but extra Ctrl/Shift/Win makes this a different chord.
    ChordMismatch,
}

// ── State machine ──

/// Deterministic hotkey/hook state machine (CORE-01 pure core).
pub struct HotkeyStateMachine {
    def: HotkeyDef,
    pressed: BTreeSet<u32>,
    modifiers: ModifierState,
}

impl HotkeyStateMachine {
    pub fn new(def: HotkeyDef) -> Self {
        Self {
            def,
            pressed: BTreeSet::new(),
            modifiers: ModifierState::default(),
        }
    }

    pub fn launcher() -> Self {
        Self::new(HotkeyDef::launcher_default())
    }

    pub fn def(&self) -> HotkeyDef {
        self.def
    }

    pub fn modifiers(&self) -> ModifierState {
        self.modifiers
    }

    pub fn is_pressed(&self, vk: u32) -> bool {
        self.pressed.contains(&vk)
    }

    pub fn reset(&mut self) {
        self.pressed.clear();
        self.modifiers = ModifierState::default();
    }

    /// Seeds keys that are already physically held at hook-install time.
    ///
    /// Each `(vk, extended)` pair is recorded as pressed and any modifier
    /// is applied, without firing a trigger. The low-level fallback calls
    /// this with the current `GetAsyncKeyState` snapshot so that a Ctrl,
    /// Shift, Win, Alt (including an AltGr pair) or Space held *before*
    /// install is already visible to the next fed event: pre-held Ctrl
    /// yields `ChordMismatch`, pre-held extended right Alt + Ctrl yields
    /// `AltGrSuppressed`, and a pre-held Space yields `RepeatSuppressed` for
    /// its first repeat instead of a spurious trigger. There is a best-
    /// effort race between the snapshot and hook installation; later key
    /// transitions reconcile state.
    pub fn seed_held_keys(&mut self, held: &[(u32, bool)]) {
        for &(vk, extended) in held {
            if !self.pressed.contains(&vk) {
                self.pressed.insert(vk);
            }
            let mut flags = LLKHF_DOWN;
            if extended {
                flags |= LLKHF_EXTENDED;
            }
            self.apply_modifier_down(KeyEvent {
                vk,
                flags,
                down: true,
            });
        }
    }

    /// Creates a machine pre-seeded with already-held keys (see
    /// [`Self::seed_held_keys`]).
    pub fn with_held_keys(def: HotkeyDef, held: &[(u32, bool)]) -> Self {
        let mut machine = Self::new(def);
        machine.seed_held_keys(held);
        machine
    }

    /// Feeds one event and returns the outcome. Toggle semantics: each fresh
    /// (non-repeat, non-injected, non-AltGr, exact-modifier) keydown of the
    /// main key fires, so the second press toggles — tap and chord are both
    /// the same single keydown when Alt is held.
    pub fn feed(&mut self, event: KeyEvent) -> HotkeyOutcome {
        if event.is_injected() {
            return HotkeyOutcome::InjectedIgnored;
        }
        if !event.down {
            self.pressed.remove(&event.vk);
            self.apply_modifier_up(event.vk);
            return HotkeyOutcome::Ignored;
        }
        // Keydown.
        if self.pressed.contains(&event.vk) {
            // OS auto-repeat: the key is already down.
            if event.vk == self.def.vk && self.def.no_repeat {
                return HotkeyOutcome::RepeatSuppressed;
            }
            if event.vk != self.def.vk {
                return HotkeyOutcome::Ignored;
            }
            // Same key with no_repeat disabled: fall through and fire again.
        } else {
            self.pressed.insert(event.vk);
        }
        self.apply_modifier_down(event);

        if event.vk != self.def.vk {
            return HotkeyOutcome::Ignored;
        }
        if self.def.alt && self.modifiers.alt_gr_active() {
            return HotkeyOutcome::AltGrSuppressed;
        }
        if self.def.matches_modifiers(self.modifiers) {
            return HotkeyOutcome::Triggered;
        }
        // Alt part matches but an extra Ctrl/Shift/Win makes it another chord.
        if self.modifiers.any_alt() == self.def.alt {
            return HotkeyOutcome::ChordMismatch;
        }
        HotkeyOutcome::Ignored
    }

    fn apply_modifier_down(&mut self, event: KeyEvent) {
        match event.vk {
            VK_LMENU => self.modifiers.left_alt = true,
            VK_RMENU => {
                self.modifiers.right_alt = true;
                self.modifiers.right_alt_extended = event.is_extended();
            }
            VK_MENU => self.modifiers.generic_alt = true,
            VK_LCONTROL => self.modifiers.left_ctrl = true,
            VK_RCONTROL => self.modifiers.right_ctrl = true,
            VK_CONTROL => self.modifiers.generic_ctrl = true,
            VK_LSHIFT => self.modifiers.left_shift = true,
            VK_RSHIFT => self.modifiers.right_shift = true,
            VK_SHIFT => self.modifiers.generic_shift = true,
            VK_LWIN => self.modifiers.left_win = true,
            VK_RWIN => self.modifiers.right_win = true,
            _ => {}
        }
    }

    fn apply_modifier_up(&mut self, vk: u32) {
        match vk {
            VK_LMENU => self.modifiers.left_alt = false,
            VK_RMENU => {
                self.modifiers.right_alt = false;
                self.modifiers.right_alt_extended = false;
            }
            VK_MENU => self.modifiers.generic_alt = false,
            VK_LCONTROL => self.modifiers.left_ctrl = false,
            VK_RCONTROL => self.modifiers.right_ctrl = false,
            VK_CONTROL => self.modifiers.generic_ctrl = false,
            VK_LSHIFT => self.modifiers.left_shift = false,
            VK_RSHIFT => self.modifiers.right_shift = false,
            VK_SHIFT => self.modifiers.generic_shift = false,
            VK_LWIN => self.modifiers.left_win = false,
            VK_RWIN => self.modifiers.right_win = false,
            _ => {}
        }
    }
}

impl Default for HotkeyStateMachine {
    fn default() -> Self {
        Self::launcher()
    }
}

// ── Conflict reporting (pure) ──

/// Whether a Win32 error code means the combo is already owned.
pub fn is_already_registered(win32_code: u32) -> bool {
    win32_code == ERROR_HOTKEY_ALREADY_REGISTERED
}

/// Display text for UI: names the combo and the usual owners, since Win32
/// reports only 1409 without identifying the owning process.
pub fn describe_conflict(def: HotkeyDef, win32_code: u32) -> String {
    let hint = if is_already_registered(win32_code) {
        "already registered"
    } else {
        "registration failed"
    };
    format!(
        "{} is {hint} (Win32 {win32_code}). Another launcher may own it (PowerToys Run, Flow Launcher, Raycast). The low-level keyboard fallback was attempted; if it also failed, close the owner and retry.",
        def.display_name()
    )
}

// ── Registration errors ──

/// Why installing the global hotkey failed or was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeyError {
    /// Lab mode (`crate::hotkeys_allowed()` is false): no OS hook was installed.
    SuppressedInLab { api: String },
    /// Another app owns the combo and the low-level fallback also failed.
    Conflict { detail: String, win32_code: u32 },
    /// A Win32 call failed for a non-conflict reason.
    Win32 { api: String, win32_code: u32 },
    /// Not a Windows build.
    Unsupported { detail: String },
    /// The hotkey thread failed (panicked or its ready channel closed).
    ThreadFailed { detail: String },
}

impl HotkeyError {
    pub fn is_suppressed_in_lab(&self) -> bool {
        matches!(self, Self::SuppressedInLab { .. })
    }

    pub fn is_conflict(&self) -> bool {
        matches!(self, Self::Conflict { .. })
    }
}

impl fmt::Display for HotkeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SuppressedInLab { api } => {
                write!(f, "{api} suppressed in lab mode (no hotkey/hook installed)")
            }
            Self::Conflict { detail, .. } => write!(f, "hotkey conflict: {detail}"),
            Self::Win32 { api, win32_code } => {
                write!(f, "{api} failed with Win32 error {win32_code}")
            }
            Self::Unsupported { detail } => write!(f, "unsupported: {detail}"),
            Self::ThreadFailed { detail } => write!(f, "hotkey thread failed: {detail}"),
        }
    }
}

impl std::error::Error for HotkeyError {}

// ── Handle ──

/// Which Win32 mechanism is live for a handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegistrationKind {
    RegisterHotKey,
    LowLevelHook,
}

/// One toggle request from the OS (WM_HOTKEY or low-level hook match).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HotkeyTrigger {
    pub def: HotkeyDef,
    pub kind: RegistrationKind,
}

// ── Wake notifier ──

/// Cloneable wake signal for a [`HotkeyHandle`]'s trigger channel.
///
/// The hotkey thread sends on the trigger channel **and** signals this
/// notifier in the same breath, so a consumer can block on the trigger
/// instead of polling `try_recv` on a timer: the show path then starts on
/// the tick the key was pressed on, with no poll interval in front of it.
///
/// The signal is sticky and *counted*, like a queued channel message: a
/// trigger that arrives while nobody is waiting makes the next
/// [`TriggerNotify::wake`] future resolve immediately, and two presses that
/// land inside one tick are consumed by two waits. A [`TriggerWake`]
/// consumes one signal when it resolves, so no trigger can be lost between
/// waits.
#[derive(Clone, Debug, Default)]
pub struct TriggerNotify {
    inner: Arc<TriggerNotifyInner>,
}

#[derive(Debug, Default)]
struct TriggerNotifyInner {
    /// Queued-but-not-yet-consumed triggers. Counted rather than a flag so a
    /// burst cannot collapse into a single wake.
    queued: AtomicUsize,
    waker: Mutex<Option<Waker>>,
}

impl TriggerNotify {
    /// A notifier with nothing queued.
    pub fn new() -> Self {
        Self::default()
    }

    /// Signals "a trigger is queued": queues one wake and wakes the waiting
    /// task, if any.
    ///
    /// Cheap and lock-light by design — the `WH_KEYBOARD_LL` callback calls
    /// this and must return well within `LowLevelHooksTimeout` (~300 ms).
    pub fn signal(&self) {
        self.inner.queued.fetch_add(1, Ordering::Release);
        let waker = self
            .inner
            .waker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// Whether at least one trigger is queued but not yet consumed.
    pub fn is_signalled(&self) -> bool {
        self.inner.queued.load(Ordering::Acquire) > 0
    }

    /// A future that resolves on the next signal — immediately, when one is
    /// already pending.
    pub fn wake(&self) -> TriggerWake {
        TriggerWake {
            notify: self.clone(),
        }
    }

    /// Consumes one pending signal.
    fn take_signal(&self) -> bool {
        let mut queued = self.inner.queued.load(Ordering::Acquire);
        while queued > 0 {
            match self.inner.queued.compare_exchange_weak(
                queued,
                queued - 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(actual) => queued = actual,
            }
        }
        false
    }

    /// Parks `waker` so the next [`Self::signal`] wakes it. Re-arming with an
    /// equivalent waker is a no-op, so repeated ticks do not churn clones.
    fn arm(&self, waker: &Waker) {
        let mut slot = self
            .inner
            .waker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.as_ref().is_some_and(|parked| parked.will_wake(waker)) {
            return;
        }
        *slot = Some(waker.clone());
    }
}

/// Future returned by [`TriggerNotify::wake`]. Resolves once per signal.
#[derive(Debug)]
pub struct TriggerWake {
    notify: TriggerNotify,
}

impl Future for TriggerWake {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        // `TriggerWake` holds an `Arc`, so it is `Unpin`.
        let this = self.get_mut();
        if this.notify.take_signal() {
            return Poll::Ready(());
        }
        this.notify.arm(cx.waker());
        // Re-check after arming: a signal that raced the arm is consumed here
        // rather than waiting for the *next* `signal` call.
        if this.notify.take_signal() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

/// Future that resolves when **any** of its notifiers is signalled.
///
/// One poll of the app loop should wake for any source it can be woken by
/// (the launcher chord, Alt+PrintScreen, …) instead of one interval per
/// source. Sources with no notifier (tray, keyboard hooks) are covered by
/// the caller's own timeout.
#[derive(Debug)]
pub struct AnyTriggerWake {
    notifies: Vec<TriggerNotify>,
}

impl AnyTriggerWake {
    pub fn new(notifies: impl IntoIterator<Item = TriggerNotify>) -> Self {
        Self {
            notifies: notifies.into_iter().collect(),
        }
    }
}

impl Future for AnyTriggerWake {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        // `Vec` of `Arc`s: `Unpin`.
        let this = self.get_mut();
        if this.notifies.iter().any(TriggerNotify::take_signal) {
            return Poll::Ready(());
        }
        for notify in &this.notifies {
            notify.arm(cx.waker());
        }
        if this.notifies.iter().any(TriggerNotify::take_signal) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

/// Trigger channel sender plus wake signal: every [`HotkeyTrigger`] queued on
/// the hotkey thread signals the notifier too, so the two can never disagree
/// (a woken consumer always finds its message already in the channel).
///
/// Windows-only: it exists to feed [`HookCtx`] and the Win32 message pump,
/// which are the only trigger sources.
#[cfg(windows)]
#[derive(Clone)]
struct TriggerSink {
    tx: mpsc::Sender<HotkeyTrigger>,
    notify: TriggerNotify,
}

#[cfg(windows)]
impl TriggerSink {
    fn new(tx: mpsc::Sender<HotkeyTrigger>, notify: TriggerNotify) -> Self {
        Self { tx, notify }
    }

    fn fire(&self, trigger: HotkeyTrigger) {
        // Send first: a consumer woken by the signal drains the channel
        // immediately, so the message has to be queued before the wake.
        let _ = self.tx.send(trigger);
        self.notify.signal();
    }
}

/// Owns the hotkey thread; dropping it unregisters and joins the thread.
pub struct HotkeyHandle {
    def: HotkeyDef,
    kind: RegistrationKind,
    hotkey_id: i32,
    notify: TriggerNotify,
    #[cfg(windows)]
    shutdown: Arc<OwnedHandle>,
    thread: Option<JoinHandle<()>>,
    receiver: mpsc::Receiver<HotkeyTrigger>,
}

impl HotkeyHandle {
    pub fn def(&self) -> HotkeyDef {
        self.def
    }

    pub fn kind(&self) -> RegistrationKind {
        self.kind
    }

    pub fn hotkey_id(&self) -> i32 {
        self.hotkey_id
    }

    /// Non-blocking poll for a toggle request.
    pub fn try_recv(&self) -> Result<HotkeyTrigger, mpsc::TryRecvError> {
        self.receiver.try_recv()
    }

    /// Blocking poll for a toggle request; `Err(Timeout)` means "nothing
    /// yet". Handy for a dedicated trigger-pump thread that must not spin.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<HotkeyTrigger, mpsc::RecvTimeoutError> {
        self.receiver.recv_timeout(timeout)
    }

    /// A wake notifier for this handle's trigger channel.
    ///
    /// Clone it freely: every clone is woken by the same signal (see
    /// [`TriggerNotify`]). Cheaper than a blocking pump thread when the
    /// consumer is already an event loop that can await a future.
    pub fn notify(&self) -> TriggerNotify {
        self.notify.clone()
    }

    /// Explicit shutdown (also happens on drop).
    pub fn close(self) {}
}

/// Maximum time [`HotkeyHandle::drop`] waits for a hotkey pump thread to
/// exit before detaching it so shutdown on the UI thread stays bounded.
const HOTKEY_JOIN_DEADLINE: Duration = Duration::from_millis(500);
/// Maximum time [`register_hotkey_windows`] waits for the hotkey pump thread
/// to report readiness.
#[cfg(windows)]
const HOTKEY_READY_TIMEOUT: Duration = Duration::from_secs(2);

/// Joins `thread` up to `deadline` before detaching it so a wedged OS hook
/// chain can never hang process shutdown or the GPUI event loop.
fn join_with_deadline(thread: std::thread::JoinHandle<()>, deadline: Duration) {
    let start = std::time::Instant::now();
    while !thread.is_finished() && start.elapsed() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    if thread.is_finished() {
        let _ = thread.join();
    }
}

impl Drop for HotkeyHandle {
    fn drop(&mut self) {
        #[cfg(windows)]
        signal_shutdown(&self.shutdown);
        if let Some(thread) = self.thread.take() {
            join_with_deadline(thread, HOTKEY_JOIN_DEADLINE);
        }
    }
}

impl fmt::Debug for HotkeyHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HotkeyHandle")
            .field("def", &self.def)
            .field("kind", &self.kind)
            .field("hotkey_id", &self.hotkey_id)
            .field("pending", &self.notify.is_signalled())
            .finish()
    }
}

// ── Registration entry points ──

/// Registers the default `Alt+Space` launcher hotkey.
///
/// In lab mode this returns [`HotkeyError::SuppressedInLab`] without making
/// any OS call. On Windows the handle lives until dropped.
pub fn register_launcher_hotkey() -> Result<HotkeyHandle, HotkeyError> {
    register_hotkey(HotkeyDef::launcher_default())
}

/// Registers an arbitrary hotkey. Same lab guard as
/// [`register_launcher_hotkey`].
pub fn register_hotkey(def: HotkeyDef) -> Result<HotkeyHandle, HotkeyError> {
    if !crate::hotkeys_allowed() || !crate::keyboard_hooks_allowed() {
        // Record the suppression so lab evidence (`zugctl log`) shows the
        // exact call that was refused. Lab is always dry-run, so this logs.
        let _ = crate::skip_if_dry_run(
            "RegisterHotKey",
            format!(
                "id={LAUNCHER_HOTKEY_ID} {} no_repeat={} (suppressed: lab mode)",
                def.display_name(),
                def.no_repeat
            ),
        );
        return Err(HotkeyError::SuppressedInLab {
            api: "RegisterHotKey".to_owned(),
        });
    }
    #[cfg(windows)]
    {
        register_hotkey_windows(def)
    }
    #[cfg(not(windows))]
    {
        Err(HotkeyError::Unsupported {
            detail: "global hotkeys require Windows".to_owned(),
        })
    }
}

#[cfg(windows)]
fn register_hotkey_windows(def: HotkeyDef) -> Result<HotkeyHandle, HotkeyError> {
    let (tx, rx) = mpsc::channel::<HotkeyTrigger>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<RegistrationKind, HotkeyError>>();
    let notify = TriggerNotify::new();
    let sink = TriggerSink::new(tx, notify.clone());
    let shutdown = Arc::new(shutdown_event()?);
    let thread_shutdown = Arc::clone(&shutdown);
    let handle = std::thread::spawn(move || {
        hotkey_thread(def, sink, thread_shutdown, ready_tx);
    });
    match ready_rx.recv_timeout(HOTKEY_READY_TIMEOUT) {
        Ok(Ok(kind)) => Ok(HotkeyHandle {
            def,
            kind,
            hotkey_id: LAUNCHER_HOTKEY_ID,
            notify,
            shutdown,
            thread: Some(handle),
            receiver: rx,
        }),
        Ok(Err(err)) => {
            signal_shutdown(&shutdown);
            join_with_deadline(handle, HOTKEY_JOIN_DEADLINE);
            Err(err)
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            signal_shutdown(&shutdown);
            join_with_deadline(handle, HOTKEY_JOIN_DEADLINE);
            Err(HotkeyError::ThreadFailed {
                detail: "hotkey thread timed out waiting for readiness".to_owned(),
            })
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            signal_shutdown(&shutdown);
            join_with_deadline(handle, HOTKEY_JOIN_DEADLINE);
            Err(HotkeyError::ThreadFailed {
                detail: "hotkey thread exited before reporting readiness".to_owned(),
            })
        }
    }
}

#[cfg(windows)]
fn shutdown_event() -> Result<OwnedHandle, HotkeyError> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Threading::CreateEventW;

    // SAFETY: an unnamed event with default security attributes needs no pointers.
    let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map_err(|err| {
        HotkeyError::Win32 {
            api: "CreateEventW".to_owned(),
            win32_code: err.code().0 as u32 & 0xffff,
        }
    })?;
    // SAFETY: CreateEventW returned a new handle that must be closed once.
    Ok(unsafe { OwnedHandle::from_raw_handle(event.0) })
}

#[cfg(windows)]
fn signal_shutdown(event: &OwnedHandle) {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Threading::SetEvent;

    // SAFETY: the owned event stays open through the signal and the worker join.
    let _ = unsafe { SetEvent(HANDLE(event.as_raw_handle())) };
}

// ── Windows hotkey thread (RegisterHotKey + WH_KEYBOARD_LL fallback) ──

/// Physical snapshot of held modifiers/main key for seeding the fallback
/// machine at install. Uses `GetAsyncKeyState` (down = high bit `0x8000`).
/// Only specific VKs are seeded: the low-level hook also reports specific
/// VKs, so a seeded generic key would never receive its matching keyup and
/// would linger as a ghost modifier. A held right Alt is seeded as
/// extended (the physical key is extended); this is what lets a pre-held
/// Ctrl + right Alt seed as AltGr.
#[cfg(windows)]
fn current_held_keys(def: HotkeyDef) -> Vec<(u32, bool)> {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    fn is_down(vk: u32) -> bool {
        // SAFETY: `vk` is a virtual-key code; GetAsyncKeyState is a
        // non-blocking state query with no ownership requirements.
        let state = unsafe { GetAsyncKeyState(vk as i32) };
        state as u16 & 0x8000 != 0
    }
    const TRACKED: [u32; 8] = [
        VK_LMENU,
        VK_RMENU,
        VK_LCONTROL,
        VK_RCONTROL,
        VK_LSHIFT,
        VK_RSHIFT,
        VK_LWIN,
        VK_RWIN,
    ];
    let mut held = Vec::new();
    for &vk in &TRACKED {
        if is_down(vk) {
            held.push((vk, vk == VK_RMENU));
        }
    }
    if !TRACKED.contains(&def.vk) && is_down(def.vk) {
        held.push((def.vk, false));
    }
    held
}

#[cfg(windows)]
fn hotkey_thread(
    def: HotkeyDef,
    sink: TriggerSink,
    shutdown: Arc<OwnedHandle>,
    ready_tx: mpsc::Sender<Result<RegistrationKind, HotkeyError>>,
) {
    use windows::core::w;
    use windows::Win32::Foundation::GetLastError;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SetWindowsHookExW, HWND_MESSAGE, WH_KEYBOARD_LL,
        WINDOW_EX_STYLE, WINDOW_STYLE,
    };

    // Message-only window: never shown, never activated, owns WM_HOTKEY.
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("zug-hotkey"),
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
        Err(_) => {
            let code = unsafe { GetLastError() }.0;
            let _ = ready_tx.send(Err(HotkeyError::Win32 {
                api: "CreateWindowExW".to_owned(),
                win32_code: code,
            }));
            return;
        }
    };

    let mods = HOT_KEY_MODIFIERS(def.win32_modifiers());
    // Prefer `WH_KEYBOARD_LL` as the primary detector so holding a modifier
    // (e.g. Alt) and pressing the trigger key (Space) repeatedly toggles
    // every time without releasing Alt, while still filtering OS auto-repeat
    // and injected events. We also attempt `RegisterHotKey` on the same
    // thread as a secondary fallback for elevated foreground windows (UIPI
    // skips our non-elevated LL hook, so `RegisterHotKey` catches those; for
    // normal windows `low_level_proc` swallows `Triggered`/`RepeatSuppressed`
    // with `LRESULT(1)` so `RegisterHotKey` never double-fires).
    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_proc), None, 0) };
    let registered = unsafe { RegisterHotKey(Some(hwnd), LAUNCHER_HOTKEY_ID, mods, def.vk) };
    match hook {
        Ok(hook) => {
            let _ = ready_tx.send(Ok(RegistrationKind::LowLevelHook));
            // Reconcile initially held modifiers/main key so the first
            // events after install see the real keyboard state (see
            // `seed_held_keys`). Best-effort: keys may move between
            // the snapshot and hook installation; later transitions
            // reconcile.
            let initial = current_held_keys(def);
            HOOK_CTX.with(|cell| {
                *cell.borrow_mut() = Some(HookCtx {
                    machine: HotkeyStateMachine::with_held_keys(def, &initial),
                    sink: sink.clone(),
                    def,
                });
            });
            run_message_loop(def, sink, &shutdown, Some(hook));
            HOOK_CTX.with(|cell| {
                *cell.borrow_mut() = None;
            });
        }
        Err(_) => {
            let hook_code = unsafe { GetLastError() }.0;
            match registered {
                Ok(()) => {
                    let _ = ready_tx.send(Ok(RegistrationKind::RegisterHotKey));
                    run_message_loop(def, sink, &shutdown, None);
                }
                Err(_) => {
                    let code = unsafe { GetLastError() }.0;
                    let detail = if is_already_registered(code) {
                        describe_conflict(def, code)
                    } else {
                        format!(
                            "RegisterHotKey failed (Win32 {code}); low-level hook failed (Win32 {hook_code})"
                        )
                    };
                    let err = if is_already_registered(code) {
                        HotkeyError::Conflict {
                            detail,
                            win32_code: code,
                        }
                    } else {
                        HotkeyError::Win32 {
                            api: "RegisterHotKey".to_owned(),
                            win32_code: code,
                        }
                    };
                    let _ = ready_tx.send(Err(err));
                }
            }
        }
    }

    // Cleanup on this thread (window was created here). Order matters for the
    // hook path: Unhook/Destroy after the pump has stopped.
    let _ = unsafe { UnregisterHotKey(Some(hwnd), LAUNCHER_HOTKEY_ID) };
    let _ = unsafe { DestroyWindow(hwnd) };
}

#[cfg(windows)]
fn run_message_loop(
    def: HotkeyDef,
    sink: TriggerSink,
    shutdown: &OwnedHandle,
    hook: Option<windows::Win32::UI::WindowsAndMessaging::HHOOK>,
) {
    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::INFINITE;
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MsgWaitForMultipleObjectsEx, PeekMessageW, TranslateMessage,
        UnhookWindowsHookEx, MSG, MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT, WM_HOTKEY, WM_QUIT,
    };
    let kind = if hook.is_some() {
        RegistrationKind::LowLevelHook
    } else {
        RegistrationKind::RegisterHotKey
    };
    let handles = [HANDLE(shutdown.as_raw_handle())];
    loop {
        // SAFETY: the event remains owned for the duration of the wait.
        let ready = unsafe {
            MsgWaitForMultipleObjectsEx(Some(&handles), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        // The event has priority over queued input, even when the queue is busy.
        if ready.0 != WAIT_OBJECT_0.0 + 1 {
            break;
        }
        let mut msg = MSG::default();
        // SAFETY: `msg` is valid storage. Peek also dispatches sent messages,
        // including low-level hook callbacks that have no posted message.
        if !unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            continue;
        }
        if msg.message == WM_QUIT {
            break;
        }
        if msg.message == WM_HOTKEY {
            if msg.wParam.0 as i32 == LAUNCHER_HOTKEY_ID {
                sink.fire(HotkeyTrigger { def, kind });
            }
        } else {
            // SAFETY: `msg` was filled by PeekMessageW above.
            unsafe {
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
        }
    }
    // Unhook here while still on the installing thread (the hook was
    // installed on this thread, so it must be removed from it).
    if let Some(hook) = hook {
        // SAFETY: `hook` was returned by SetWindowsHookExW on this thread.
        unsafe {
            let _ = UnhookWindowsHookEx(hook);
        }
    }
}

#[cfg(windows)]
struct HookCtx {
    machine: HotkeyStateMachine,
    sink: TriggerSink,
    def: HotkeyDef,
}

#[cfg(windows)]
std::thread_local! {
    static HOOK_CTX: std::cell::RefCell<Option<HookCtx>> = const { std::cell::RefCell::new(None) };
}

/// `WH_KEYBOARD_LL` callback: translate to [`KeyEvent`], feed the thread-local
/// machine, forward triggers. Never does work beyond a channel send, and
/// always chains to `CallNextHookEx` so the system still receives the key.
/// Must return well within the ~300 ms LowLevelHooksTimeout.
#[cfg(windows)]
unsafe extern "system" fn low_level_proc(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{CallNextHookEx, KBDLLHOOKSTRUCT};

    // SAFETY: per Win32 hook contract, `lparam` points at a valid
    // KBDLLHOOKSTRUCT when `code == HC_ACTION` (0), which is the only case
    // that dereferences it below.
    if code != 0 {
        // SAFETY: code != HC_ACTION means the hook chain only.
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    if lparam.0 == 0 {
        // SAFETY: null lParam carries no key data; chain without touching it.
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    // SAFETY: see contract comment above; the struct outlives this call.
    let ks = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
    let vk = ks.vkCode;
    let flags = ks.flags.0;
    use windows::Win32::UI::WindowsAndMessaging::{
        WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };
    let down = match wparam.0 {
        x if x == WM_KEYDOWN as usize || x == WM_SYSKEYDOWN as usize => true,
        x if x == WM_KEYUP as usize || x == WM_SYSKEYUP as usize => false,
        _ => {
            // SAFETY: not a key transition; chain it unchanged.
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }
    };
    let event = KeyEvent { vk, flags, down };
    let mut swallow = false;
    HOOK_CTX.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            if let Some(ctx) = slot.as_mut() {
                match ctx.machine.feed(event) {
                    HotkeyOutcome::Triggered => {
                        ctx.sink.fire(HotkeyTrigger {
                            def: ctx.def,
                            kind: RegistrationKind::LowLevelHook,
                        });
                        swallow = true;
                    }
                    HotkeyOutcome::RepeatSuppressed => {
                        swallow = true;
                    }
                    _ => {}
                }
            }
        }
    });
    if swallow {
        // Swallow the matched trigger keydown (and its auto-repeats) so the
        // foreground app never opens the Alt+Space system menu and
        // `RegisterHotKey` does not double-fire. Keyups and modifiers still
        // chain normally below.
        return windows::Win32::Foundation::LRESULT(1);
    }
    // SAFETY: always chain non-swallowed events so modifier state stays synced.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn pump_dispatches_queued_hotkey_and_wakes_for_shutdown() {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::{
            PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_HOTKEY,
        };

        let def = HotkeyDef::launcher_default();
        let shutdown = Arc::new(shutdown_event().expect("test event"));
        let worker_shutdown = Arc::clone(&shutdown);
        let (ready_tx, ready_rx) = mpsc::channel();
        let (trigger_tx, trigger_rx) = mpsc::channel();
        let notify = TriggerNotify::new();
        let worker_notify = notify.clone();
        let worker = std::thread::spawn(move || {
            let mut msg = MSG::default();
            // SAFETY: create this thread's message queue before publishing its ID.
            let id = unsafe {
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                GetCurrentThreadId()
            };
            ready_tx.send(id).unwrap();
            run_message_loop(
                def,
                TriggerSink::new(trigger_tx, worker_notify),
                &worker_shutdown,
                None,
            );
        });
        let deadline = Duration::from_secs(2);
        let id = ready_rx.recv_timeout(deadline).expect("pump ready");
        // SAFETY: the test owns this private message queue. No hotkey is registered.
        let posted = unsafe {
            PostThreadMessageW(
                id,
                WM_HOTKEY,
                WPARAM(LAUNCHER_HOTKEY_ID as usize),
                LPARAM(0),
            )
        };
        let received = trigger_rx.recv_timeout(deadline);
        // The pump also signals the wake notifier, so a blocking consumer
        // never has to poll. `fire` signals after the send, so wait for it.
        let signalled_by = std::time::Instant::now();
        while !notify.is_signalled() && signalled_by.elapsed() < deadline {
            std::thread::yield_now();
        }
        assert!(notify.is_signalled(), "pump must signal the notifier");
        signal_shutdown(&shutdown);
        assert_eq!(
            trigger_rx.recv_timeout(deadline),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        worker.join().expect("pump exited");
        posted.expect("test message posted");
        assert_eq!(
            received,
            Ok(HotkeyTrigger {
                def,
                kind: RegistrationKind::RegisterHotKey,
            })
        );
    }

    fn alt_space() -> HotkeyStateMachine {
        HotkeyStateMachine::launcher()
    }

    // ── Wake seam ──

    /// Polls `future` once with a counting waker.
    fn poll_once<F: Future + Unpin>(future: &mut F, wakes: &Arc<CountWake>) -> Poll<F::Output> {
        let waker = Waker::from(Arc::clone(wakes));
        let mut cx = Context::from_waker(&waker);
        Pin::new(future).poll(&mut cx)
    }

    #[derive(Default)]
    struct CountWake(std::sync::atomic::AtomicUsize);

    impl std::task::Wake for CountWake {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn trigger_notify_arms_and_wakes_the_waiting_task() {
        let notify = TriggerNotify::new();
        assert!(!notify.is_signalled());
        let wakes = Arc::new(CountWake::default());
        let mut wake = notify.wake();
        assert_eq!(poll_once(&mut wake, &wakes), Poll::Pending);
        assert_eq!(wakes.0.load(Ordering::SeqCst), 0);
        // Polling again while nothing was signalled stays pending, with no
        // spurious wake.
        assert_eq!(poll_once(&mut wake, &wakes), Poll::Pending);
        assert_eq!(wakes.0.load(Ordering::SeqCst), 0);

        notify.signal();
        assert_eq!(wakes.0.load(Ordering::SeqCst), 1, "signal wakes the task");
        assert!(notify.is_signalled());
        assert_eq!(poll_once(&mut wake, &wakes), Poll::Ready(()));
        // Consumed: the next wait blocks again.
        assert!(!notify.is_signalled());
        let mut next = notify.wake();
        assert_eq!(poll_once(&mut next, &wakes), Poll::Pending);
    }

    #[test]
    fn a_signal_that_arrives_before_the_wait_is_not_lost() {
        // The sticky flag is what makes the hidden poll loop safe: a hotkey
        // press between two ticks resolves the next wait instantly.
        let notify = TriggerNotify::new();
        notify.signal();
        assert!(notify.is_signalled());
        let wakes = Arc::new(CountWake::default());
        let mut wake = notify.wake();
        assert_eq!(poll_once(&mut wake, &wakes), Poll::Ready(()));
        assert!(!notify.is_signalled());
    }

    #[test]
    fn two_signals_before_a_wait_are_both_consumed() {
        // Counted, not a flag: a double press inside one tick must not
        // collapse into a single wake (the second trigger would then wait for
        // the housekeeping interval).
        let notify = TriggerNotify::new();
        notify.signal();
        notify.signal();
        let wakes = Arc::new(CountWake::default());
        let mut first = notify.wake();
        assert_eq!(poll_once(&mut first, &wakes), Poll::Ready(()));
        assert!(notify.is_signalled());
        let mut second = notify.wake();
        assert_eq!(poll_once(&mut second, &wakes), Poll::Ready(()));
        assert!(!notify.is_signalled());
        let mut third = notify.wake();
        assert_eq!(poll_once(&mut third, &wakes), Poll::Pending);
    }

    #[test]
    fn any_trigger_wake_resolves_on_either_notifier() {
        let launcher = TriggerNotify::new();
        let prtsc = TriggerNotify::new();
        let other = TriggerNotify::new();
        let wakes = Arc::new(CountWake::default());

        let mut wake = AnyTriggerWake::new([launcher.clone(), prtsc.clone()]);
        assert_eq!(poll_once(&mut wake, &wakes), Poll::Pending);
        // An unrelated notifier never wakes this wait.
        other.signal();
        assert_eq!(poll_once(&mut wake, &wakes), Poll::Pending);
        prtsc.signal();
        assert_eq!(wakes.0.load(Ordering::SeqCst), 1);
        assert_eq!(poll_once(&mut wake, &wakes), Poll::Ready(()));
        assert!(!prtsc.is_signalled());
        assert!(!launcher.is_signalled());

        let mut next = AnyTriggerWake::new([launcher.clone(), prtsc]);
        assert_eq!(poll_once(&mut next, &wakes), Poll::Pending);
        launcher.signal();
        assert_eq!(poll_once(&mut next, &wakes), Poll::Ready(()));
    }

    #[cfg(windows)]
    #[test]
    fn sink_fire_queues_the_trigger_and_signals_the_wake() {
        // Both halves of the seam in one place: the message is already in the
        // channel by the time a woken consumer can look, so a wake can never
        // arrive without its trigger.
        let (tx, rx) = mpsc::channel();
        let notify = TriggerNotify::new();
        let sink = TriggerSink::new(tx, notify.clone());
        let trigger = HotkeyTrigger {
            def: HotkeyDef::launcher_default(),
            kind: RegistrationKind::RegisterHotKey,
        };
        sink.fire(trigger);
        assert_eq!(rx.try_recv(), Ok(trigger));
        assert!(notify.is_signalled());
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Empty));
    }

    #[test]
    fn tap_triggers_once_on_space_keydown() {
        let mut m = alt_space();
        assert_eq!(m.feed(KeyEvent::keydown(VK_LMENU)), HotkeyOutcome::Ignored);
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::Triggered
        );
        assert_eq!(m.feed(KeyEvent::keyup(VK_SPACE)), HotkeyOutcome::Ignored);
        assert_eq!(m.feed(KeyEvent::keyup(VK_LMENU)), HotkeyOutcome::Ignored);
        // Toggle: a second distinct press fires again.
        assert_eq!(m.feed(KeyEvent::keydown(VK_LMENU)), HotkeyOutcome::Ignored);
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::Triggered
        );
        assert_eq!(m.feed(KeyEvent::keyup(VK_SPACE)), HotkeyOutcome::Ignored);
        assert_eq!(m.feed(KeyEvent::keyup(VK_LMENU)), HotkeyOutcome::Ignored);
    }

    #[test]
    fn rapid_repeated_space_toggles_while_alt_held() {
        let mut m = alt_space();
        assert_eq!(m.feed(KeyEvent::keydown(VK_LMENU)), HotkeyOutcome::Ignored);
        for _ in 0..5 {
            assert_eq!(
                m.feed(KeyEvent::keydown(VK_SPACE)),
                HotkeyOutcome::Triggered
            );
            // Holding Space briefly produces OS auto-repeat; still suppressed.
            assert_eq!(
                m.feed(KeyEvent::keydown(VK_SPACE)),
                HotkeyOutcome::RepeatSuppressed
            );
            assert_eq!(m.feed(KeyEvent::keyup(VK_SPACE)), HotkeyOutcome::Ignored);
        }
        assert_eq!(m.feed(KeyEvent::keyup(VK_LMENU)), HotkeyOutcome::Ignored);
    }

    #[test]
    fn second_press_toggles_while_alt_held() {
        let mut m = alt_space();
        assert_eq!(m.feed(KeyEvent::keydown(VK_LMENU)), HotkeyOutcome::Ignored);
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::Triggered
        );
        assert_eq!(m.feed(KeyEvent::keyup(VK_SPACE)), HotkeyOutcome::Ignored);
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::Triggered
        );
        assert_eq!(m.feed(KeyEvent::keyup(VK_SPACE)), HotkeyOutcome::Ignored);
        assert_eq!(m.feed(KeyEvent::keyup(VK_LMENU)), HotkeyOutcome::Ignored);
    }

    #[test]
    fn space_without_alt_is_ignored() {
        let mut m = alt_space();
        assert_eq!(m.feed(KeyEvent::keydown(VK_SPACE)), HotkeyOutcome::Ignored);
        assert_eq!(m.feed(KeyEvent::keyup(VK_SPACE)), HotkeyOutcome::Ignored);
    }

    #[test]
    fn chord_mismatch_with_extra_ctrl() {
        let mut m = alt_space();
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_LCONTROL)),
            HotkeyOutcome::Ignored
        );
        assert_eq!(m.feed(KeyEvent::keydown(VK_LMENU)), HotkeyOutcome::Ignored);
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::ChordMismatch
        );
        assert_eq!(m.feed(KeyEvent::keyup(VK_SPACE)), HotkeyOutcome::Ignored);
        assert_eq!(m.feed(KeyEvent::keyup(VK_LMENU)), HotkeyOutcome::Ignored);
        assert_eq!(m.feed(KeyEvent::keyup(VK_LCONTROL)), HotkeyOutcome::Ignored);
    }

    #[test]
    fn chord_mismatch_with_extra_shift() {
        let mut m = alt_space();
        assert_eq!(m.feed(KeyEvent::keydown(VK_LSHIFT)), HotkeyOutcome::Ignored);
        assert_eq!(m.feed(KeyEvent::keydown(VK_LMENU)), HotkeyOutcome::Ignored);
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::ChordMismatch
        );
    }

    #[test]
    fn unrelated_key_while_alt_held_is_ignored() {
        let mut m = alt_space();
        assert_eq!(m.feed(KeyEvent::keydown(VK_LMENU)), HotkeyOutcome::Ignored);
        assert_eq!(m.feed(KeyEvent::keydown(VK_A)), HotkeyOutcome::Ignored);
        assert_eq!(m.feed(KeyEvent::keyup(VK_A)), HotkeyOutcome::Ignored);
        // Still armed for Space.
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::Triggered
        );
    }

    #[test]
    fn held_space_repeat_is_filtered_by_norepeat() {
        let mut m = alt_space();
        assert_eq!(m.feed(KeyEvent::keydown(VK_LMENU)), HotkeyOutcome::Ignored);
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::Triggered
        );
        // Holding Space: OS sends repeated keydowns without a keyup.
        for _ in 0..5 {
            assert_eq!(
                m.feed(KeyEvent::keydown(VK_SPACE)),
                HotkeyOutcome::RepeatSuppressed
            );
        }
        assert_eq!(m.feed(KeyEvent::keyup(VK_SPACE)), HotkeyOutcome::Ignored);
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::Triggered
        );
    }

    #[test]
    fn modifier_repeat_does_not_break_trigger() {
        let mut m = alt_space();
        assert_eq!(m.feed(KeyEvent::keydown(VK_LMENU)), HotkeyOutcome::Ignored);
        assert_eq!(m.feed(KeyEvent::keydown(VK_LMENU)), HotkeyOutcome::Ignored);
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::Triggered
        );
    }

    #[test]
    fn without_norepeat_repeat_fires_again() {
        let def = HotkeyDef {
            no_repeat: false,
            ..HotkeyDef::launcher_default()
        };
        let mut m = HotkeyStateMachine::new(def);
        assert_eq!(m.feed(KeyEvent::keydown(VK_LMENU)), HotkeyOutcome::Ignored);
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::Triggered
        );
        // No MOD_NOREPEAT: the repeat is a fresh toggle.
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::Triggered
        );
    }

    #[test]
    fn injected_events_never_fire_and_do_not_arm() {
        let mut m = alt_space();
        // Injected Alt must not arm the machine.
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_LMENU).injected()),
            HotkeyOutcome::InjectedIgnored
        );
        assert_eq!(m.feed(KeyEvent::keydown(VK_SPACE)), HotkeyOutcome::Ignored);
        assert_eq!(m.feed(KeyEvent::keyup(VK_SPACE)), HotkeyOutcome::Ignored);
        // Real Alt + injected Space: still no fire, state untouched.
        assert_eq!(m.feed(KeyEvent::keydown(VK_LMENU)), HotkeyOutcome::Ignored);
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE).injected()),
            HotkeyOutcome::InjectedIgnored
        );
        assert!(!m.is_pressed(VK_SPACE));
        // Real Space after that still fires.
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::Triggered
        );
    }

    #[test]
    fn altgr_ctrl_plus_extended_rmenu_is_suppressed() {
        let mut m = alt_space();
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_LCONTROL)),
            HotkeyOutcome::Ignored
        );
        assert_eq!(
            m.feed(KeyEvent::keydown_extended(VK_RMENU)),
            HotkeyOutcome::Ignored
        );
        assert!(m.modifiers().alt_gr_active());
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::AltGrSuppressed
        );
        assert_eq!(m.feed(KeyEvent::keyup(VK_SPACE)), HotkeyOutcome::Ignored);
        // Releasing Ctrl ends AltGr: the held right Alt is now plain Alt.
        assert_eq!(m.feed(KeyEvent::keyup(VK_LCONTROL)), HotkeyOutcome::Ignored);
        assert!(!m.modifiers().alt_gr_active());
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::Triggered
        );
    }

    #[test]
    fn altgr_reverse_order_is_suppressed() {
        let mut m = alt_space();
        assert_eq!(
            m.feed(KeyEvent::keydown_extended(VK_RMENU)),
            HotkeyOutcome::Ignored
        );
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_LCONTROL)),
            HotkeyOutcome::Ignored
        );
        assert!(m.modifiers().alt_gr_active());
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::AltGrSuppressed
        );
    }

    #[test]
    fn rmenu_without_ctrl_is_plain_alt() {
        let mut m = alt_space();
        assert_eq!(m.feed(KeyEvent::keydown(VK_RMENU)), HotkeyOutcome::Ignored);
        assert!(!m.modifiers().alt_gr_active());
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::Triggered
        );
    }

    #[test]
    fn rmenu_extended_without_ctrl_is_plain_alt() {
        let mut m = alt_space();
        assert_eq!(
            m.feed(KeyEvent::keydown_extended(VK_RMENU)),
            HotkeyOutcome::Ignored
        );
        assert!(!m.modifiers().alt_gr_active());
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::Triggered
        );
    }

    #[test]
    fn ctrl_plus_left_alt_is_chord_mismatch_not_altgr() {
        let mut m = alt_space();
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_LCONTROL)),
            HotkeyOutcome::Ignored
        );
        assert_eq!(m.feed(KeyEvent::keydown(VK_LMENU)), HotkeyOutcome::Ignored);
        assert!(!m.modifiers().alt_gr_active());
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::ChordMismatch
        );
    }

    #[test]
    fn generic_alt_triggers() {
        let mut m = alt_space();
        assert_eq!(m.feed(KeyEvent::keydown(VK_MENU)), HotkeyOutcome::Ignored);
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::Triggered
        );
    }

    #[test]
    fn reset_clears_held_state() {
        let mut m = alt_space();
        assert_eq!(m.feed(KeyEvent::keydown(VK_LMENU)), HotkeyOutcome::Ignored);
        m.reset();
        assert!(!m.is_pressed(VK_LMENU));
        assert_eq!(m.feed(KeyEvent::keydown(VK_SPACE)), HotkeyOutcome::Ignored);
    }

    #[test]
    fn preheld_ctrl_yields_chord_mismatch() {
        let def = HotkeyDef::launcher_default();
        let mut m = HotkeyStateMachine::with_held_keys(def, &[(VK_LCONTROL, false)]);
        assert!(m.modifiers().any_ctrl());
        assert_eq!(m.feed(KeyEvent::keydown(VK_LMENU)), HotkeyOutcome::Ignored);
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::ChordMismatch
        );
    }

    #[test]
    fn preheld_shift_yields_chord_mismatch() {
        let def = HotkeyDef::launcher_default();
        let mut m = HotkeyStateMachine::with_held_keys(def, &[(VK_LSHIFT, false)]);
        assert!(m.modifiers().any_shift());
        assert_eq!(m.feed(KeyEvent::keydown(VK_LMENU)), HotkeyOutcome::Ignored);
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::ChordMismatch
        );
    }

    #[test]
    fn preheld_altgr_yields_altgr_suppressed() {
        let def = HotkeyDef::launcher_default();
        let mut m =
            HotkeyStateMachine::with_held_keys(def, &[(VK_LCONTROL, false), (VK_RMENU, true)]);
        assert!(m.modifiers().alt_gr_active());
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::AltGrSuppressed
        );
    }

    #[test]
    fn preheld_space_yields_repeat_suppressed() {
        let def = HotkeyDef::launcher_default();
        let mut m =
            HotkeyStateMachine::with_held_keys(def, &[(VK_LMENU, false), (VK_SPACE, false)]);
        assert!(m.is_pressed(VK_SPACE));
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::RepeatSuppressed
        );
        assert_eq!(m.feed(KeyEvent::keyup(VK_SPACE)), HotkeyOutcome::Ignored);
        assert_eq!(
            m.feed(KeyEvent::keydown(VK_SPACE)),
            HotkeyOutcome::Triggered
        );
    }

    #[test]
    fn win32_modifiers_include_norepeat_and_display() {
        let def = HotkeyDef::launcher_default();
        assert_eq!(def.win32_modifiers(), MOD_ALT | MOD_NOREPEAT);
        assert_eq!(def.win32_modifiers(), 0x4001);
        assert_eq!(def.display_name(), "Alt+Space");
        assert_eq!(
            HotkeyDef { ctrl: true, ..def }.display_name(),
            "Ctrl+Alt+Space"
        );
        assert_eq!(MOD_NOREPEAT, 0x4000);
        assert_eq!(MOD_SHIFT, 0x0004);
    }

    #[test]
    fn conflict_helpers_name_the_combo_and_owners() {
        let def = HotkeyDef::launcher_default();
        assert!(is_already_registered(ERROR_HOTKEY_ALREADY_REGISTERED));
        assert!(!is_already_registered(ERROR_HOTKEY_NOT_REGISTERED));
        let text = describe_conflict(def, ERROR_HOTKEY_ALREADY_REGISTERED);
        assert!(text.contains("Alt+Space"));
        assert!(text.contains("1409"));
        assert!(text.contains("PowerToys Run"));
        assert!(text.contains("Flow Launcher"));
        assert!(text.contains("Raycast"));
    }

    #[test]
    fn hotkey_error_classification() {
        assert!(HotkeyError::SuppressedInLab {
            api: "RegisterHotKey".to_owned()
        }
        .is_suppressed_in_lab());
        assert!(HotkeyError::Conflict {
            detail: "x".to_owned(),
            win32_code: 1409
        }
        .is_conflict());
    }

    #[test]
    fn lab_never_installs_hotkey_or_hook() {
        // Shared with the lib.rs lab tests so process-wide `lab_mode`
        // toggles stay serialized (see `crate::LAB_SWITCH`).
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_lab = crate::lab_mode();
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();

        crate::set_lab_mode(true);
        assert!(!crate::hotkeys_allowed());
        assert!(!crate::keyboard_hooks_allowed());
        crate::log().clear();

        let err = register_launcher_hotkey().expect_err("lab must suppress hotkey");
        assert!(err.is_suppressed_in_lab(), "{err:?}");
        let err =
            register_hotkey(HotkeyDef::launcher_default()).expect_err("lab must suppress hotkey");
        assert!(err.is_suppressed_in_lab(), "{err:?}");

        // The suppression is also recorded on the dry-run surface.
        let entries = crate::log().entries();
        assert!(
            entries
                .iter()
                .any(|e| e.api == "RegisterHotKey" && e.detail.contains("(suppressed: lab mode)")),
            "dry-run log must show suppressed RegisterHotKey: {entries:?}"
        );
        crate::log().clear();

        // Restore the prior process flag (env-based lab is unaffected).
        crate::set_lab_mode(prior_lab && !prior_env);
        // If neither flag nor env was lab, this restores allowed; if env was
        // lab, lab_mode stays true via the env regardless of the flag.
        if !prior_env && !prior_lab {
            assert!(crate::hotkeys_allowed());
        }
    }
}
