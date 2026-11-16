//! Replace Win+V with Zug clipboard history (CLIP-12, optional).
//!
//! Two layers live here, deliberately separable (same split as
//! [`zug_platform::hotkey`]):
//!
//! 1. **Pure deterministic machine** ([`WinVStateMachine`]): fed synthetic
//!    [`KeyEvent`]s, emits [`WinVOutcome`]. Handles the option toggle
//!    off/on, bare Win tap passthrough (Start menu still opens), the
//!    exact `Win+V` chord intercept, key repeats, injected events
//!    (`LLKHF_INJECTED`), AltGr / `VK_RMENU` ignoring, extra-modifier
//!    chord mismatches and release cleanup. No Win32, no threads.
//!    Unit tests feed it synthetic events; the low-level hook feeds it
//!    real `KBDLLHOOKSTRUCT`s through the same [`KeyEvent`] shape.
//! 2. **Safe Win32 wrapper** ([`install_win_v_hook`] + [`WinVHookHandle`]):
//!    `WH_KEYBOARD_LL` on a pump thread (Win+V cannot be
//!    `RegisterHotKey`'d, per the spec). Strictly refuses to install
//!    anything when the option is disabled or when
//!    `zug_platform::dry_run_enabled()` / lab mode is on: it records the
//!    suppression in the dry-run log and returns
//!    [`WinVError::SuppressedInLab`] *before* any OS call.
//!
//! **Consuming the chord:** unlike the Alt+Space launcher hotkey (which
//! always chains), the hook proc returns `1` for swallowed events
//! ([`WinVOutcome::should_swallow`]) — the intercepted `V` down, its
//! auto-repeats and its keyup — so the OS clipboard history never sees
//! Win+V. Every other event (bare Win, Win+other chords, plain `V`
//! typing, AltGr, injected, disabled) chains to `CallNextHookEx`.
//!
//! **Search / command wiring** (no `zug-app` dependency, so this crate
//! stays layer-free): [`win_v_command`] is the Verb+Object command row
//! ("Open Clipboard History") the shell can register as a search result,
//! [`search_win_v_command`] / [`win_v_command_matches`] are the search
//! hook for it, [`history_query_on_trigger`] is the empty
//! [`crate::view::HistoryQuery`] the history view opens with, and
//! [`WinVHookHandle::set_handler`] is the push hook the shell wires to
//! "open history" (the handler runs on the hook thread and must be
//! non-blocking — post a message / channel send, never block).
//!
//! Never call [`install_win_v_hook`] from tests outside lab mode: it
//! would install a real Win+V hook (AGENTS.md §2.2).

use std::collections::BTreeSet;
use std::fmt;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex,
};
use std::thread::JoinHandle;

use crate::view::HistoryQuery;

// ── Virtual keys (mirrors `windows::Win32::UI::Input::KeyboardAndMouse`) ──

/// `VK_LWIN` (left Windows key).
pub const VK_LWIN: u32 = 0x005B;
/// `VK_RWIN` (right Windows key).
pub const VK_RWIN: u32 = 0x005C;
/// `VK_V`.
pub const VK_V: u32 = 0x0056;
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
/// `VK_E` — filler for other-Win-chord passthrough tests.
pub const VK_E: u32 = 0x0045;

// ── Low-level hook flags (mirrors `KBDLLHOOKSTRUCT_FLAGS`) ──

/// `LLKHF_EXTENDED` (key is extended, e.g. right Alt).
pub const LLKHF_EXTENDED: u32 = 0x0000_0001;
/// `LLKHF_LOWER_IL_INJECTED`.
pub const LLKHF_LOWER_IL_INJECTED: u32 = 0x0000_0002;
/// `LLKHF_INJECTED` (event is synthetic — never triggers the replace).
pub const LLKHF_INJECTED: u32 = 0x0000_0010;
/// `LLKHF_ALTDOWN` (Alt is currently held, per the hook struct).
pub const LLKHF_ALTDOWN: u32 = 0x0000_0020;
/// `LLKHF_DOWN` (key is down).
pub const LLKHF_DOWN: u32 = 0x0000_0040;
/// `LLKHF_UP` (key is up).
pub const LLKHF_UP: u32 = 0x0000_0080;

/// Whether `vk` is a Windows key.
fn is_win_key(vk: u32) -> bool {
    vk == VK_LWIN || vk == VK_RWIN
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

/// Currently held modifier keys. `right_alt_extended` remembers whether
/// the held right Alt arrived with `LLKHF_EXTENDED` — the AltGr signal.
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

    /// AltGr for Win+V purposes: *any* held right Alt (`VK_RMENU`) —
    /// with Ctrl (the classic AltGr pair) or without — means the user
    /// is typing a character, never asking for clipboard history.
    pub fn alt_gr_active(self) -> bool {
        self.right_alt
    }
}

// ── Option ──

/// The CLIP-12 option: intercept Win+V and open Zug history instead of
/// the OS clipboard history. Off by default (the feature is optional —
/// existing Win+V behaviour is untouched until the user opts in).
///
/// This is the in-memory setting the shell persists (settings UI in
/// `zug-app` / `zug-config`); the hook installer and the state machine
/// both read it, and toggling it off uninstalls the hook (see
/// [`uninstall_win_v_hook`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReplaceWinVOptions {
    /// `true` = Win+V opens Zug clipboard history.
    pub replace_win_v: bool,
}

impl ReplaceWinVOptions {
    /// The option off (default): Win+V is the OS clipboard history.
    pub fn disabled() -> Self {
        Self {
            replace_win_v: false,
        }
    }

    /// The option on: Win+V opens Zug clipboard history.
    pub fn enabled() -> Self {
        Self {
            replace_win_v: true,
        }
    }

    /// Whether the replace is on.
    pub fn is_enabled(self) -> bool {
        self.replace_win_v
    }

    /// Builder: set the flag.
    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.replace_win_v = enabled;
        self
    }
}

// ── Outcomes ──

/// What the state machine decided for one fed event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinVOutcome {
    /// Ordinary key (typing, Win+other chord, …) — chain it unchanged.
    Passthrough,
    /// Exact Win+V chord — open Zug history, swallow the `V`.
    Intercepted,
    /// `V` keyup that closes an intercepted chord — swallow it too, so
    /// the foreground app never sees a lone keyup for a keydown it
    /// never received.
    ReleaseSwallowed,
    /// Bare Win key (down or up, no `V`) — chain it unchanged so the
    /// Start menu still opens on a Win tap.
    WinTapPassthrough,
    /// `LLKHF_INJECTED` synthetic event — ignored without touching
    /// state, so the app's own `SendInput` can never arm or fire the
    /// replace.
    InjectedPassthrough,
    /// OS auto-repeat of an intercepted `V` — swallow it (no
    /// re-trigger, no leak to the foreground app).
    RepeatSuppressed,
    /// `VK_RMENU` / AltGr held — typing a character, chain unchanged.
    AltGrIgnored,
    /// Win+V with an extra Ctrl/Alt/Shift — a different chord, chain
    /// unchanged.
    ChordMismatch,
    /// The option is off — chain unchanged, state kept clean.
    DisabledPassthrough,
}

impl WinVOutcome {
    /// Whether the hook proc must swallow this event (return `1`
    /// instead of calling `CallNextHookEx`). Everything else chains.
    pub fn should_swallow(self) -> bool {
        matches!(
            self,
            Self::Intercepted | Self::ReleaseSwallowed | Self::RepeatSuppressed
        )
    }

    /// Whether this outcome is one of the passthrough flavours
    /// (chained to the system unchanged).
    pub fn is_passthrough(self) -> bool {
        !self.should_swallow()
    }
}

// ── State machine ──

/// Deterministic Win+V hook state machine (CLIP-12 pure core).
pub struct WinVStateMachine {
    options: ReplaceWinVOptions,
    pressed: BTreeSet<u32>,
    modifiers: ModifierState,
    /// `true` while an intercepted `V` is still physically held, so its
    /// keyup (and repeats) are swallowed as part of the chord.
    v_consumed: bool,
}

impl WinVStateMachine {
    pub fn new(options: ReplaceWinVOptions) -> Self {
        Self {
            options,
            pressed: BTreeSet::new(),
            modifiers: ModifierState::default(),
            v_consumed: false,
        }
    }

    /// Machine with the option off (default).
    pub fn disabled() -> Self {
        Self::new(ReplaceWinVOptions::disabled())
    }

    /// Machine with the option on.
    pub fn enabled() -> Self {
        Self::new(ReplaceWinVOptions::enabled())
    }

    pub fn options(&self) -> ReplaceWinVOptions {
        self.options
    }

    /// Whether the replace is currently on.
    pub fn is_enabled(&self) -> bool {
        self.options.is_enabled()
    }

    /// Sets the option. Toggling (either way) resets held-key state so
    /// a Win key held across the toggle can never fire the chord
    /// spuriously on the next event.
    pub fn set_options(&mut self, options: ReplaceWinVOptions) {
        if options != self.options {
            self.options = options;
            self.reset();
        }
    }

    /// Sets only the enabled flag (see [`Self::set_options`]).
    pub fn set_enabled(&mut self, enabled: bool) {
        self.set_options(ReplaceWinVOptions {
            replace_win_v: enabled,
        });
    }

    /// Flips the option and returns the new value.
    pub fn toggle_enabled(&mut self) -> bool {
        let next = !self.options.is_enabled();
        self.set_enabled(next);
        next
    }

    pub fn modifiers(&self) -> ModifierState {
        self.modifiers
    }

    pub fn is_pressed(&self, vk: u32) -> bool {
        self.pressed.contains(&vk)
    }

    /// Whether an intercepted `V` is awaiting its (swallowed) keyup.
    pub fn v_consumed(&self) -> bool {
        self.v_consumed
    }

    /// Clears all held-key state (release cleanup). Call on focus loss
    /// or when the hook is uninstalled so a stuck Win/`V` can never
    /// linger into the next chord.
    pub fn reset(&mut self) {
        self.pressed.clear();
        self.modifiers = ModifierState::default();
        self.v_consumed = false;
    }

    /// Alias for [`Self::reset`], named for the focus-lost / uninstall
    /// call sites that wire it.
    pub fn release_all(&mut self) {
        self.reset();
    }

    /// Seeds keys that are already physically held at hook-install
    /// time. Each `(vk, extended)` pair is recorded as pressed and any
    /// modifier is applied, without firing a trigger — mirroring
    /// `HotkeyStateMachine::seed_held_keys` in `zug-platform`.
    pub fn seed_held_keys(&mut self, held: &[(u32, bool)]) {
        for &(vk, extended) in held {
            self.pressed.insert(vk);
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
    pub fn with_held_keys(options: ReplaceWinVOptions, held: &[(u32, bool)]) -> Self {
        let mut machine = Self::new(options);
        machine.seed_held_keys(held);
        machine
    }

    /// Feeds one event and returns the outcome. The chord is exact:
    /// Win held, `V` freshly pressed, no extra Ctrl/Alt/Shift, no
    /// AltGr/`VK_RMENU`, option on, event not injected.
    pub fn feed(&mut self, event: KeyEvent) -> WinVOutcome {
        if event.is_injected() {
            return WinVOutcome::InjectedPassthrough;
        }
        if !self.options.is_enabled() {
            // Keep state clean while disabled so re-enabling mid-hold
            // cannot fire on a stale Win press.
            self.pressed.remove(&event.vk);
            self.apply_modifier_up(event.vk);
            if event.vk == VK_V {
                self.v_consumed = false;
            }
            return WinVOutcome::DisabledPassthrough;
        }
        if !event.down {
            return self.feed_keyup(event);
        }
        self.feed_keydown(event)
    }

    fn feed_keyup(&mut self, event: KeyEvent) -> WinVOutcome {
        let was_v_consumed = event.vk == VK_V && self.v_consumed;
        self.pressed.remove(&event.vk);
        self.apply_modifier_up(event.vk);
        if event.vk == VK_V {
            if was_v_consumed {
                self.v_consumed = false;
                return WinVOutcome::ReleaseSwallowed;
            }
            return WinVOutcome::Passthrough;
        }
        if is_win_key(event.vk) {
            // Release cleanup: a Win keyup ends any chord state for
            // this hold (a `V` still marked consumed closes with it).
            self.v_consumed = false;
            return WinVOutcome::WinTapPassthrough;
        }
        WinVOutcome::Passthrough
    }

    fn feed_keydown(&mut self, event: KeyEvent) -> WinVOutcome {
        if self.pressed.contains(&event.vk) {
            // OS auto-repeat (no keyup between keydowns).
            if event.vk == VK_V {
                if self.v_consumed {
                    return WinVOutcome::RepeatSuppressed;
                }
                // Plain `V` typing repeat — never swallowed.
                return WinVOutcome::Passthrough;
            }
            if is_win_key(event.vk) {
                // Win repeats chain (Start-menu semantics live there).
                return WinVOutcome::Passthrough;
            }
            self.apply_modifier_down(event);
            return WinVOutcome::Passthrough;
        }
        self.pressed.insert(event.vk);
        self.apply_modifier_down(event);

        if event.vk == VK_V {
            if self.modifiers.alt_gr_active() {
                return WinVOutcome::AltGrIgnored;
            }
            if !self.modifiers.any_win() {
                return WinVOutcome::Passthrough;
            }
            if self.modifiers.any_ctrl() || self.modifiers.any_alt() || self.modifiers.any_shift() {
                return WinVOutcome::ChordMismatch;
            }
            self.v_consumed = true;
            return WinVOutcome::Intercepted;
        }
        if is_win_key(event.vk) {
            return WinVOutcome::WinTapPassthrough;
        }
        if event.vk == VK_RMENU {
            return WinVOutcome::AltGrIgnored;
        }
        WinVOutcome::Passthrough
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

impl Default for WinVStateMachine {
    fn default() -> Self {
        Self::disabled()
    }
}

// ── Search / command wiring ──

/// Stable dispatch id for the Win+V replacement command.
pub const WIN_V_COMMAND_ID: &str = "open-clipboard-history";
/// Verb + Object display title (AGENTS.md §8 naming rule).
pub const WIN_V_COMMAND_TITLE: &str = "Open Clipboard History";
/// Subtitle shown under the command row.
pub const WIN_V_COMMAND_SUBTITLE: &str = "Clipboard history — replaces Win+V";

/// Extra search terms for the Win+V command row.
pub fn win_v_command_keywords() -> &'static [&'static str] {
    &[
        "clipboard",
        "history",
        "clip",
        "win+v",
        "win v",
        "winv",
        "replace win+v",
        "open clipboard history",
    ]
}

/// The Win+V command row the shell registers in root search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WinVCommand {
    /// Stable dispatch id ([`WIN_V_COMMAND_ID`]).
    pub id: String,
    /// Display title ([`WIN_V_COMMAND_TITLE`]).
    pub title: String,
    /// Subtitle ([`WIN_V_COMMAND_SUBTITLE`]).
    pub subtitle: String,
    /// Extra search keywords ([`win_v_command_keywords`]).
    pub keywords: Vec<String>,
}

impl WinVCommand {
    /// Whether `query` is undispatched yet, i.e. this row should accept it
    /// under the same case-insensitive substring rule as the history
    /// view ([`HistoryQuery`]). Empty/blank matches (root search).
    pub fn matches_query(&self, query: &str) -> bool {
        win_v_command_matches(query)
    }
}

/// The command row, ready to register.
pub fn win_v_command() -> WinVCommand {
    WinVCommand {
        id: WIN_V_COMMAND_ID.to_owned(),
        title: WIN_V_COMMAND_TITLE.to_owned(),
        subtitle: WIN_V_COMMAND_SUBTITLE.to_owned(),
        keywords: win_v_command_keywords()
            .iter()
            .map(|keyword| (*keyword).to_owned())
            .collect(),
    }
}

/// Whether the Win+V command row matches `query` (empty, title, id or
/// any keyword, case-insensitive substring). The search hook the shell
/// folds over its command provider.
pub fn win_v_command_matches(query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    let command = win_v_command();
    let mut haystacks = std::iter::once(command.title.to_lowercase())
        .chain(std::iter::once(command.id.to_lowercase()))
        .chain(
            command
                .keywords
                .iter()
                .map(|keyword| keyword.to_lowercase()),
        );
    haystacks.any(|text| text.contains(&needle))
}

/// Search hook: the Win+V command for `query`, or empty when it does
/// not match. The shell renders `search_win_v_command(query)` rows
/// alongside its own providers.
pub fn search_win_v_command(query: &str) -> Vec<WinVCommand> {
    win_v_command_matches(query)
        .then(win_v_command)
        .into_iter()
        .collect()
}

/// The history query a Win+V trigger opens with: everything, newest
/// first (the [`HistoryQuery::all`] default).
pub fn history_query_on_trigger() -> HistoryQuery {
    HistoryQuery::all()
}

/// Push hook the shell wires to "open clipboard history". Runs on the
/// hook thread: must be non-blocking (post a message / channel send).
pub type WinVTriggerHandler = Arc<dyn Fn() + Send + Sync>;

// ── Registration errors ──

/// Why installing the Win+V hook failed or was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WinVError {
    /// Lab mode / dry-run: no OS hook was installed.
    SuppressedInLab { api: String },
    /// The option is off — there is nothing to install. Toggle it on
    /// (and call [`uninstall_win_v_hook`] on the live handle when
    /// toggling off) instead of installing a passthrough hook.
    Disabled,
    /// A Win32 call failed.
    Win32 { api: String, win32_code: u32 },
    /// Not a Windows build.
    Unsupported { detail: String },
    /// The hook thread failed (panicked or its ready channel closed).
    ThreadFailed { detail: String },
}

impl WinVError {
    pub fn is_suppressed_in_lab(&self) -> bool {
        matches!(self, Self::SuppressedInLab { .. })
    }

    pub fn is_disabled(&self) -> bool {
        matches!(self, Self::Disabled)
    }
}

impl fmt::Display for WinVError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SuppressedInLab { api } => {
                write!(f, "{api} suppressed in lab mode (no Win+V hook installed)")
            }
            Self::Disabled => write!(
                f,
                "replace Win+V is off (option disabled; no hook installed)"
            ),
            Self::Win32 { api, win32_code } => {
                write!(f, "{api} failed with Win32 error {win32_code}")
            }
            Self::Unsupported { detail } => write!(f, "unsupported: {detail}"),
            Self::ThreadFailed { detail } => write!(f, "Win+V hook thread failed: {detail}"),
        }
    }
}

impl std::error::Error for WinVError {}

// ── Handle ──

/// One Win+V intercept from the OS low-level hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WinVTrigger;

/// Owns the Win+V hook thread; dropping it unhooks and joins the thread.
pub struct WinVHookHandle {
    options: ReplaceWinVOptions,
    shutdown: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    receiver: mpsc::Receiver<WinVTrigger>,
    handler: Arc<Mutex<Option<WinVTriggerHandler>>>,
}

impl WinVHookHandle {
    pub fn options(&self) -> ReplaceWinVOptions {
        self.options
    }

    /// Wires the push hook invoked on every Win+V intercept (in
    /// addition to the [`Self::try_recv`] channel). The handler runs
    /// on the hook thread and must be non-blocking.
    pub fn set_handler(&self, handler: WinVTriggerHandler) {
        *self.handler.lock().expect("Win+V handler lock poisoned") = Some(handler);
    }

    /// Alias for [`Self::set_handler`], named for the trigger call site.
    pub fn on_trigger(&self, handler: WinVTriggerHandler) {
        self.set_handler(handler);
    }

    /// Non-blocking poll for a Win+V intercept.
    pub fn try_recv(&self) -> Result<WinVTrigger, mpsc::TryRecvError> {
        self.receiver.try_recv()
    }

    /// Explicit shutdown (also happens on drop).
    pub fn close(mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for WinVHookHandle {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl fmt::Debug for WinVHookHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WinVHookHandle")
            .field("options", &self.options)
            .finish()
    }
}

// ── Registration entry points ──

/// Installs the Win+V replacement hook for `options`.
///
/// Refuses without any OS call when the option is off
/// ([`WinVError::Disabled`]) and in lab / dry-run mode
/// ([`WinVError::SuppressedInLab`], recorded in the dry-run log). On
/// Windows the handle lives until dropped (uninstall). Never call
/// from tests outside lab mode: it would install a real Win+V hook.
pub fn install_win_v_hook(options: ReplaceWinVOptions) -> Result<WinVHookHandle, WinVError> {
    if !options.is_enabled() {
        return Err(WinVError::Disabled);
    }
    if !zug_platform::keyboard_hooks_allowed() || zug_platform::dry_run_enabled() {
        // Lab is always dry-run, so this records the suppression.
        let _ = zug_platform::skip_if_dry_run(
            "SetWindowsHookExW",
            "id=WH_KEYBOARD_LL Win+V replace_win_v=true (suppressed: lab mode)",
        );
        return Err(WinVError::SuppressedInLab {
            api: "SetWindowsHookExW".to_owned(),
        });
    }
    #[cfg(windows)]
    {
        install_win_v_hook_windows(options)
    }
    #[cfg(not(windows))]
    {
        Err(WinVError::Unsupported {
            detail: "Win+V replacement requires Windows".to_owned(),
        })
    }
}

/// Uninstalls a live Win+V hook handle (toggle-off path). Equivalent
/// to dropping the handle: unhooks and joins the hook thread.
pub fn uninstall_win_v_hook(handle: WinVHookHandle) {
    handle.close();
}

#[cfg(windows)]
fn install_win_v_hook_windows(options: ReplaceWinVOptions) -> Result<WinVHookHandle, WinVError> {
    let (tx, rx) = mpsc::channel::<WinVTrigger>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), WinVError>>();
    let shutdown = Arc::new(AtomicBool::new(false));
    let handler: Arc<Mutex<Option<WinVTriggerHandler>>> = Arc::new(Mutex::new(None));
    let thread_shutdown = Arc::clone(&shutdown);
    let thread_handler = Arc::clone(&handler);
    let handle = std::thread::spawn(move || {
        win_v_hook_thread(options, tx, thread_handler, thread_shutdown, ready_tx);
    });
    match ready_rx.recv() {
        Ok(Ok(())) => Ok(WinVHookHandle {
            options,
            shutdown,
            thread: Some(handle),
            receiver: rx,
            handler,
        }),
        Ok(Err(err)) => {
            let _ = handle.join();
            Err(err)
        }
        Err(_) => {
            let _ = handle.join();
            Err(WinVError::ThreadFailed {
                detail: "Win+V hook thread exited before reporting readiness".to_owned(),
            })
        }
    }
}

// ── Windows hook thread (WH_KEYBOARD_LL) ──

/// Physical snapshot of held keys for seeding the machine at install.
/// Uses `GetAsyncKeyState` (down = high bit `0x8000`). Only specific
/// VKs are seeded (the hook reports specific VKs too, so generic keys
/// would never receive their matching keyup). A held right Alt is
/// seeded as extended (the physical key is extended).
#[cfg(windows)]
fn current_held_keys() -> Vec<(u32, bool)> {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    fn is_down(vk: u32) -> bool {
        // SAFETY: `vk` is a virtual-key code; GetAsyncKeyState is a
        // non-blocking state query with no ownership requirements.
        let state = unsafe { GetAsyncKeyState(vk as i32) };
        state as u16 & 0x8000 != 0
    }
    const TRACKED: [u32; 9] = [
        VK_LWIN,
        VK_RWIN,
        VK_V,
        VK_LMENU,
        VK_RMENU,
        VK_LCONTROL,
        VK_RCONTROL,
        VK_LSHIFT,
        VK_RSHIFT,
    ];
    let mut held = Vec::new();
    for &vk in &TRACKED {
        if is_down(vk) {
            held.push((vk, vk == VK_RMENU));
        }
    }
    held
}

#[cfg(windows)]
fn win_v_hook_thread(
    options: ReplaceWinVOptions,
    tx: mpsc::Sender<WinVTrigger>,
    handler: Arc<Mutex<Option<WinVTriggerHandler>>>,
    shutdown: Arc<AtomicBool>,
    ready_tx: mpsc::Sender<Result<(), WinVError>>,
) {
    use windows::core::w;
    use windows::Win32::Foundation::GetLastError;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SetWindowsHookExW, HWND_MESSAGE, WH_KEYBOARD_LL,
        WINDOW_EX_STYLE, WINDOW_STYLE,
    };

    // Message-only window: never shown, never activated. WH_KEYBOARD_LL
    // requires the installing thread to pump messages, which the window
    // gives this thread.
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("zug-winv"),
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
            let _ = ready_tx.send(Err(WinVError::Win32 {
                api: "CreateWindowExW".to_owned(),
                win32_code: code,
            }));
            return;
        }
    };

    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_proc), None, 0) };
    let hook = match hook {
        Ok(hook) => hook,
        Err(_) => {
            let code = unsafe { GetLastError() }.0;
            let _ = ready_tx.send(Err(WinVError::Win32 {
                api: "SetWindowsHookExW".to_owned(),
                win32_code: code,
            }));
            let _ = unsafe { DestroyWindow(hwnd) };
            return;
        }
    };

    // Reconcile initially held keys so the first events after install
    // see the real keyboard state (see `seed_held_keys`). Best-effort:
    // keys may move between the snapshot and hook installation; later
    // transitions reconcile.
    let initial = current_held_keys();
    HOOK_CTX.with(|cell| {
        *cell.borrow_mut() = Some(HookCtx {
            machine: WinVStateMachine::with_held_keys(options, &initial),
            tx: tx.clone(),
            handler: Arc::clone(&handler),
        });
    });
    let _ = ready_tx.send(Ok(()));

    run_pump(hwnd, &shutdown, hook);
    HOOK_CTX.with(|cell| {
        *cell.borrow_mut() = None;
    });
    let _ = unsafe { DestroyWindow(hwnd) };
}

#[cfg(windows)]
fn run_pump(
    _hwnd: windows::Win32::Foundation::HWND,
    shutdown: &Arc<AtomicBool>,
    hook: windows::Win32::UI::WindowsAndMessaging::HHOOK,
) {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, TranslateMessage, UnhookWindowsHookEx, PM_REMOVE, WM_QUIT,
    };
    // Polling pump (same shape as the launcher hotkey thread): drives
    // WH_KEYBOARD_LL on this thread, and polling lets Drop shut down by
    // flag + join within ~5 ms without a cross-thread WM_QUIT.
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
        if shutdown.load(Ordering::Relaxed) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // Unhook here while still on the installing thread (the hook was
    // installed on this thread, so it must be removed from it).
    // SAFETY: `hook` was returned by SetWindowsHookExW on this thread.
    unsafe {
        let _ = UnhookWindowsHookEx(hook);
    }
}

#[cfg(windows)]
struct HookCtx {
    machine: WinVStateMachine,
    tx: mpsc::Sender<WinVTrigger>,
    handler: Arc<Mutex<Option<WinVTriggerHandler>>>,
}

#[cfg(windows)]
std::thread_local! {
    static HOOK_CTX: std::cell::RefCell<Option<HookCtx>> = const { std::cell::RefCell::new(None) };
}

/// `WH_KEYBOARD_LL` callback: translate to [`KeyEvent`], feed the
/// thread-local machine, forward intercepts. Returns `1` for swallowed
/// events so Win+V never reaches the OS clipboard history; chains
/// everything else to `CallNextHookEx`. Must return well within the
/// ~300 ms LowLevelHooksTimeout.
#[cfg(windows)]
unsafe extern "system" fn low_level_proc(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::WindowsAndMessaging::{CallNextHookEx, KBDLLHOOKSTRUCT};

    // SAFETY: per Win32 hook contract, `lparam` points at a valid
    // KBDLLHOOKSTRUCT when `code == HC_ACTION` (0), which is the only
    // case that dereferences it below.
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
                let outcome = ctx.machine.feed(event);
                swallow = outcome.should_swallow();
                if outcome == WinVOutcome::Intercepted {
                    let _ = ctx.tx.send(WinVTrigger);
                    // Clone the handler out of the lock, then call it
                    // unlocked so a handler that re-enters the handle
                    // (e.g. to unsubscribe) cannot deadlock the hook.
                    let handler = ctx
                        .handler
                        .lock()
                        .expect("Win+V handler lock poisoned")
                        .clone();
                    if let Some(handler) = handler {
                        handler();
                    }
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

    fn enabled() -> WinVStateMachine {
        WinVStateMachine::enabled()
    }

    #[test]
    fn option_defaults_off_and_toggles_on_and_off() {
        assert_eq!(
            ReplaceWinVOptions::default(),
            ReplaceWinVOptions::disabled()
        );
        assert!(!ReplaceWinVOptions::default().is_enabled());
        assert!(ReplaceWinVOptions::enabled().is_enabled());
        assert_eq!(
            ReplaceWinVOptions::disabled().with_enabled(true),
            ReplaceWinVOptions::enabled()
        );

        let mut machine = WinVStateMachine::default();
        assert!(!machine.is_enabled());
        assert!(machine.toggle_enabled());
        assert!(machine.is_enabled());
        assert!(!machine.toggle_enabled());
        assert!(!machine.is_enabled());
        machine.set_enabled(true);
        assert!(machine.is_enabled());
        machine.set_options(ReplaceWinVOptions::disabled());
        assert!(!machine.is_enabled());
    }

    #[test]
    fn disabled_machine_passes_win_v_through() {
        let mut machine = WinVStateMachine::disabled();
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LWIN)),
            WinVOutcome::DisabledPassthrough
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_V)),
            WinVOutcome::DisabledPassthrough
        );
        assert!(!machine.v_consumed());
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_V)),
            WinVOutcome::DisabledPassthrough
        );
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_LWIN)),
            WinVOutcome::DisabledPassthrough
        );
    }

    #[test]
    fn bare_win_tap_is_passthrough_for_both_wins() {
        for win in [VK_LWIN, VK_RWIN] {
            let mut machine = enabled();
            assert_eq!(
                machine.feed(KeyEvent::keydown(win)),
                WinVOutcome::WinTapPassthrough,
                "Win down must reach the Start menu"
            );
            assert!(machine.modifiers().any_win());
            assert_eq!(
                machine.feed(KeyEvent::keyup(win)),
                WinVOutcome::WinTapPassthrough
            );
            assert!(!machine.modifiers().any_win());
            assert!(!machine.is_pressed(win));
        }
    }

    #[test]
    fn win_plus_v_chord_is_intercepted_for_both_wins() {
        for win in [VK_LWIN, VK_RWIN] {
            let mut machine = enabled();
            assert_eq!(
                machine.feed(KeyEvent::keydown(win)),
                WinVOutcome::WinTapPassthrough
            );
            assert_eq!(
                machine.feed(KeyEvent::keydown(VK_V)),
                WinVOutcome::Intercepted
            );
            assert!(machine.v_consumed());
            assert!(WinVOutcome::Intercepted.should_swallow());
            assert_eq!(
                machine.feed(KeyEvent::keyup(VK_V)),
                WinVOutcome::ReleaseSwallowed
            );
            assert!(!machine.v_consumed());
            assert_eq!(
                machine.feed(KeyEvent::keyup(win)),
                WinVOutcome::WinTapPassthrough
            );
            // A second distinct chord fires again (toggle semantics).
            assert_eq!(
                machine.feed(KeyEvent::keydown(win)),
                WinVOutcome::WinTapPassthrough
            );
            assert_eq!(
                machine.feed(KeyEvent::keydown(VK_V)),
                WinVOutcome::Intercepted
            );
            assert_eq!(
                machine.feed(KeyEvent::keyup(VK_V)),
                WinVOutcome::ReleaseSwallowed
            );
            assert_eq!(
                machine.feed(KeyEvent::keyup(win)),
                WinVOutcome::WinTapPassthrough
            );
        }
    }

    #[test]
    fn held_v_repeats_are_suppressed_without_retriggering() {
        let mut machine = enabled();
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LWIN)),
            WinVOutcome::WinTapPassthrough
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_V)),
            WinVOutcome::Intercepted
        );
        // Holding V: OS sends repeated keydowns without a keyup.
        for _ in 0..5 {
            assert_eq!(
                machine.feed(KeyEvent::keydown(VK_V)),
                WinVOutcome::RepeatSuppressed
            );
        }
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_V)),
            WinVOutcome::ReleaseSwallowed
        );
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_LWIN)),
            WinVOutcome::WinTapPassthrough
        );
    }

    #[test]
    fn plain_v_typing_and_its_repeats_are_passthrough() {
        let mut machine = enabled();
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_V)),
            WinVOutcome::Passthrough
        );
        // Typing repeats must never be swallowed.
        for _ in 0..3 {
            assert_eq!(
                machine.feed(KeyEvent::keydown(VK_V)),
                WinVOutcome::Passthrough
            );
        }
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_V)),
            WinVOutcome::Passthrough
        );
    }

    #[test]
    fn injected_events_never_fire_and_do_not_arm() {
        let mut machine = enabled();
        // Injected Win must not arm the machine.
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LWIN).injected()),
            WinVOutcome::InjectedPassthrough
        );
        assert!(!machine.modifiers().any_win());
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_V)),
            WinVOutcome::Passthrough,
            "plain V after injected Win is typing, not Win+V"
        );
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_V)),
            WinVOutcome::Passthrough
        );
        // Real Win + injected V: still no fire, state untouched.
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LWIN)),
            WinVOutcome::WinTapPassthrough
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_V).injected()),
            WinVOutcome::InjectedPassthrough
        );
        assert!(!machine.is_pressed(VK_V));
        assert!(!machine.v_consumed());
        // Real V after that still intercepts.
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_V)),
            WinVOutcome::Intercepted
        );
    }

    #[test]
    fn altgr_ctrl_plus_extended_rmenu_plus_v_is_ignored() {
        let mut machine = enabled();
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LCONTROL)),
            WinVOutcome::Passthrough
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown_extended(VK_RMENU)),
            WinVOutcome::AltGrIgnored
        );
        assert!(machine.modifiers().alt_gr_active());
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_V)),
            WinVOutcome::AltGrIgnored
        );
        assert!(!machine.v_consumed());
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_V)),
            WinVOutcome::Passthrough
        );
        // Win+V after releasing the AltGr pair intercepts again.
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_LCONTROL)),
            WinVOutcome::Passthrough
        );
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_RMENU)),
            WinVOutcome::Passthrough
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LWIN)),
            WinVOutcome::WinTapPassthrough
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_V)),
            WinVOutcome::Intercepted
        );
    }

    #[test]
    fn rmenu_alone_plus_v_is_ignored() {
        let mut machine = enabled();
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_RMENU)),
            WinVOutcome::AltGrIgnored,
            "RMenu itself is ignored (AltGr / typing)"
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_V)),
            WinVOutcome::AltGrIgnored
        );
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_V)),
            WinVOutcome::Passthrough
        );
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_RMENU)),
            WinVOutcome::Passthrough
        );
        // Extended RMenu without Ctrl is also ignored for Win+V.
        assert_eq!(
            machine.feed(KeyEvent::keydown_extended(VK_RMENU)),
            WinVOutcome::AltGrIgnored
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_V)),
            WinVOutcome::AltGrIgnored
        );
    }

    #[test]
    fn win_v_with_extra_modifiers_is_chord_mismatch() {
        for extra in [VK_LCONTROL, VK_LSHIFT, VK_LMENU] {
            let mut machine = enabled();
            assert_eq!(
                machine.feed(KeyEvent::keydown(VK_LWIN)),
                WinVOutcome::WinTapPassthrough
            );
            assert_eq!(
                machine.feed(KeyEvent::keydown(extra)),
                WinVOutcome::Passthrough
            );
            assert_eq!(
                machine.feed(KeyEvent::keydown(VK_V)),
                WinVOutcome::ChordMismatch,
                "extra modifier {extra:#x} makes Win+V a different chord"
            );
            assert!(!machine.v_consumed());
            assert_eq!(
                machine.feed(KeyEvent::keyup(VK_V)),
                WinVOutcome::Passthrough
            );
            assert_eq!(
                machine.feed(KeyEvent::keyup(extra)),
                WinVOutcome::Passthrough
            );
            assert_eq!(
                machine.feed(KeyEvent::keyup(VK_LWIN)),
                WinVOutcome::WinTapPassthrough
            );
        }
    }

    #[test]
    fn other_win_chords_are_passthrough() {
        let mut machine = enabled();
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LWIN)),
            WinVOutcome::WinTapPassthrough
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_E)),
            WinVOutcome::Passthrough,
            "Win+E (Explorer) must not be disturbed"
        );
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_E)),
            WinVOutcome::Passthrough
        );
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_LWIN)),
            WinVOutcome::WinTapPassthrough
        );
    }

    #[test]
    fn reset_and_release_all_clear_held_state() {
        let mut machine = enabled();
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LWIN)),
            WinVOutcome::WinTapPassthrough
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_V)),
            WinVOutcome::Intercepted
        );
        machine.reset();
        assert!(!machine.is_pressed(VK_LWIN));
        assert!(!machine.is_pressed(VK_V));
        assert!(!machine.v_consumed());
        assert!(!machine.modifiers().any_win());
        // The late keyups after a reset are plain passthroughs.
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_V)),
            WinVOutcome::Passthrough
        );
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_LWIN)),
            WinVOutcome::WinTapPassthrough
        );

        // release_all is the focus-lost alias.
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LWIN)),
            WinVOutcome::WinTapPassthrough
        );
        machine.release_all();
        assert!(!machine.modifiers().any_win());
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_V)),
            WinVOutcome::Passthrough,
            "V after release_all is plain typing"
        );
    }

    #[test]
    fn disabling_mid_hold_cleans_state() {
        let mut machine = enabled();
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LWIN)),
            WinVOutcome::WinTapPassthrough
        );
        machine.set_enabled(false);
        assert!(!machine.modifiers().any_win(), "toggle-off resets");
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_V)),
            WinVOutcome::DisabledPassthrough
        );
        // Re-enabling also resets: only a fresh Win+V chord intercepts.
        machine.set_enabled(true);
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_V)),
            WinVOutcome::Passthrough,
            "stale Win from before the toggle must not fire"
        );
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_V)),
            WinVOutcome::Passthrough
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LWIN)),
            WinVOutcome::WinTapPassthrough
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_V)),
            WinVOutcome::Intercepted
        );
    }

    #[test]
    fn preheld_win_yields_intercept_on_v() {
        let mut machine =
            WinVStateMachine::with_held_keys(ReplaceWinVOptions::enabled(), &[(VK_LWIN, false)]);
        assert!(machine.modifiers().any_win());
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_V)),
            WinVOutcome::Intercepted
        );
    }

    #[test]
    fn outcome_swallow_table() {
        assert!(WinVOutcome::Intercepted.should_swallow());
        assert!(WinVOutcome::ReleaseSwallowed.should_swallow());
        assert!(WinVOutcome::RepeatSuppressed.should_swallow());
        for outcome in [
            WinVOutcome::Passthrough,
            WinVOutcome::WinTapPassthrough,
            WinVOutcome::InjectedPassthrough,
            WinVOutcome::AltGrIgnored,
            WinVOutcome::ChordMismatch,
            WinVOutcome::DisabledPassthrough,
        ] {
            assert!(outcome.is_passthrough(), "{outcome:?} must chain");
        }
    }

    #[test]
    fn win_v_command_search_and_history_query() {
        let command = win_v_command();
        assert_eq!(command.id, WIN_V_COMMAND_ID);
        assert_eq!(command.title, "Open Clipboard History");
        assert!(command.keywords.contains(&"win+v".to_owned()));
        assert!(command.keywords.contains(&"clipboard".to_owned()));

        for query in [
            "",
            "  ",
            "clipboard",
            "history",
            "win+v",
            "win v",
            "open",
            "clip",
        ] {
            assert!(win_v_command_matches(query), "query {query:?} matches");
            assert!(command.matches_query(query));
            assert_eq!(search_win_v_command(query), vec![command.clone()]);
        }
        assert!(!win_v_command_matches("zzz-no-such-command"));
        assert!(search_win_v_command("zzz-no-such-command").is_empty());

        let query = history_query_on_trigger();
        assert_eq!(query.search, "");
        assert_eq!(query.kind, crate::view::KindFilter::All);
        assert!(query.source_app.is_none());
    }

    #[test]
    fn disabled_install_is_refused_without_os_call() {
        let err = install_win_v_hook(ReplaceWinVOptions::disabled())
            .expect_err("disabled option must not install a hook");
        assert!(err.is_disabled(), "{err:?}");
        assert!(!err.is_suppressed_in_lab());
        assert_eq!(
            err.to_string(),
            "replace Win+V is off (option disabled; no hook installed)"
        );
    }

    #[test]
    fn lab_never_installs_win_v_hook() {
        // Shared with the other zug-clip env tests, so process-wide
        // lab-mode toggles stay serialized (see `crate::test_env_lock`).
        let _env_guard = crate::test_env_lock();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        assert!(!zug_platform::keyboard_hooks_allowed());
        assert!(zug_platform::dry_run_enabled(), "lab is always dry-run");
        zug_platform::log().clear();

        let err = install_win_v_hook(ReplaceWinVOptions::enabled())
            .expect_err("lab must suppress the Win+V hook");
        assert!(err.is_suppressed_in_lab(), "{err:?}");

        // The suppression is recorded on the dry-run surface.
        let entries = zug_platform::log().entries();
        assert!(
            entries.iter().any(|entry| entry.api == "SetWindowsHookExW"
                && entry.detail.contains("WH_KEYBOARD_LL")
                && entry.detail.contains("(suppressed: lab mode)")),
            "dry-run log must show suppressed SetWindowsHookExW: {entries:?}"
        );
        zug_platform::log().clear();
        crate::restore_lab_mode(prior_flag);
    }
}
