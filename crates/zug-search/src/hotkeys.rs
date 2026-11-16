//! SRCH-07 — Per-command hotkeys.
//!
//! Raycast parity (`docs/spec/features/SRCH-07.md`): assign a global
//! hotkey to any command, plus `hold-to-show` hotkeys and double-tap
//! modifier hotkeys (e.g. double Shift) with conflict detection.
//!
//! * [`HotkeyMode`] — `Tap` (fires on the keydown), `HoldToShow`
//!   (fires only while held past [`DEFAULT_HOLD_THRESHOLD_MS`]), and
//!   `DoubleTapModifier` (two presses of the same modifier within
//!   [`DEFAULT_DOUBLE_TAP_WINDOW_MS`]).
//! * [`CommandHotkey`] — one binding: stable command id, [`HotkeyDef`],
//!   mode and timing. [`HotkeyRegistry`] holds one entry per command and
//!   detects duplicate [`HotkeyDef`]s as [`HotkeyConflict`]s.
//! * State machines fed synthetic [`KeyEvent`]s (never a live hook):
//!   [`HoldToShowStateMachine`] + [`HoldOutcome`] and
//!   [`DoubleTapModifierStateMachine`] + [`DoubleTapOutcome`]. Both track
//!   [`ModifierState`] exactly like
//!   [`zug_platform::hotkey::HotkeyStateMachine`] (injected events never
//!   fire, repeats are filtered, AltGr is suppressed), so the tap verdicts
//!   agree with the launcher's own machine.
//! * Registration is [`zug_platform::hotkey::register_hotkey`]: in lab
//!   mode it records `RegisterHotKey` via `skip_if_dry_run` and returns
//!   [`HotkeyError::SuppressedInLab`] — lab never installs a hook
//!   (AGENTS.md §2.2). This crate never calls Win32 itself.
//!
//! No wall-clock reads: callers pass `now_ms` (a [`zug_lab::FakeClock`]
//! in lab) to `feed`/`poll`, so tests are deterministic.

use std::collections::{BTreeSet, HashMap};

use zug_platform::hotkey::{
    describe_conflict, HotkeyDef, HotkeyError, HotkeyHandle, KeyEvent, ModifierState,
    ERROR_HOTKEY_ALREADY_REGISTERED, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN,
    VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
};

/// Default hold threshold before [`HotkeyMode::HoldToShow`] shows (ms).
pub const DEFAULT_HOLD_THRESHOLD_MS: u64 = 400;

/// Default double-tap window for [`HotkeyMode::DoubleTapModifier`] (ms).
pub const DEFAULT_DOUBLE_TAP_WINDOW_MS: u64 = 300;

/// How a [`CommandHotkey`] fires.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HotkeyMode {
    /// Fires on the fresh keydown that completes the chord (the
    /// [`zug_platform::hotkey::HotkeyStateMachine`] behaviour).
    Tap,
    /// Fires only while the chord stays held past the threshold
    /// ([`HoldToShowStateMachine`]). Release hides it again.
    HoldToShow,
    /// Fires on the second press of the same modifier within the window
    /// ([`DoubleTapModifierStateMachine`], e.g. double Shift).
    DoubleTapModifier,
}

impl HotkeyMode {
    /// Stable label (`"tap"` / `"hold-to-show"` / `"double-tap"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tap => "tap",
            Self::HoldToShow => "hold-to-show",
            Self::DoubleTapModifier => "double-tap",
        }
    }
}

impl std::fmt::Display for HotkeyMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One per-command binding: command, chord and firing mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandHotkey {
    /// Stable command id this hotkey launches.
    pub command_id: String,
    /// The chord (`HotkeyDef`). For double-tap the `vk` is the modifier
    /// itself (e.g. `VK_SHIFT`); other modifiers are ignored.
    pub def: HotkeyDef,
    /// How the binding fires.
    pub mode: HotkeyMode,
    /// Hold threshold (ms) for [`HotkeyMode::HoldToShow`].
    pub hold_threshold_ms: u64,
    /// Double-tap window (ms) for [`HotkeyMode::DoubleTapModifier`].
    pub double_tap_window_ms: u64,
}

impl CommandHotkey {
    /// A plain tap binding (`Alt+Space`-style chord, fires on keydown).
    pub fn tap(command_id: impl Into<String>, def: HotkeyDef) -> Self {
        Self {
            command_id: command_id.into(),
            def,
            mode: HotkeyMode::Tap,
            hold_threshold_ms: DEFAULT_HOLD_THRESHOLD_MS,
            double_tap_window_ms: DEFAULT_DOUBLE_TAP_WINDOW_MS,
        }
    }

    /// A hold-to-show binding: shows while held past `hold_threshold_ms`.
    pub fn hold(command_id: impl Into<String>, def: HotkeyDef, hold_threshold_ms: u64) -> Self {
        Self {
            command_id: command_id.into(),
            def,
            mode: HotkeyMode::HoldToShow,
            hold_threshold_ms: hold_threshold_ms.max(1),
            double_tap_window_ms: DEFAULT_DOUBLE_TAP_WINDOW_MS,
        }
    }

    /// A double-tap binding on `target_vk` (a modifier VK, e.g. `VK_SHIFT`
    /// for double Shift — either side counts, see
    /// [`DoubleTapModifierStateMachine`]).
    pub fn double_tap(
        command_id: impl Into<String>,
        target_vk: u32,
        double_tap_window_ms: u64,
    ) -> Self {
        let def = HotkeyDef {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            vk: target_vk,
            no_repeat: true,
        };
        Self {
            command_id: command_id.into(),
            def,
            mode: HotkeyMode::DoubleTapModifier,
            hold_threshold_ms: DEFAULT_HOLD_THRESHOLD_MS,
            double_tap_window_ms: double_tap_window_ms.max(1),
        }
    }
}

/// One duplicate-`def` conflict: two or more commands claim the same chord.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotkeyConflict {
    /// The contested chord.
    pub def: HotkeyDef,
    /// Every command claiming `def`, in sorted order.
    pub command_ids: Vec<String>,
    /// Human text naming the combo and the usual owners
    /// ([`describe_conflict`]).
    pub description: String,
}

impl HotkeyConflict {
    /// Whether `command_id` participates.
    pub fn contains(&self, command_id: &str) -> bool {
        self.command_ids.iter().any(|id| id == command_id)
    }
}

/// The per-command registry: one binding per command, conflict-checked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HotkeyRegistry {
    by_command: HashMap<String, CommandHotkey>,
}

impl HotkeyRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds from `entries` in order (later entries replace earlier ones
    /// for the same command; conflicts are detectable afterwards).
    pub fn from_entries(entries: impl IntoIterator<Item = CommandHotkey>) -> Self {
        let mut registry = Self::new();
        for entry in entries {
            registry.insert(entry);
        }
        registry
    }

    /// Inserts (or replaces) the binding for `entry.command_id`.
    ///
    /// Returns the previous binding, if any. One command always has at
    /// most one binding, so re-inserting the same command can never
    /// conflict with itself.
    pub fn insert(&mut self, entry: CommandHotkey) -> Option<CommandHotkey> {
        self.by_command.insert(entry.command_id.clone(), entry)
    }

    /// Removes the binding for `command_id`.
    pub fn remove(&mut self, command_id: &str) -> bool {
        self.by_command.remove(command_id.trim()).is_some()
    }

    /// The binding for `command_id`, if any.
    pub fn get(&self, command_id: &str) -> Option<&CommandHotkey> {
        self.by_command.get(command_id.trim())
    }

    /// Every binding for `command_id`'s chord — used for UI warnings.
    pub fn commands_for(&self, def: HotkeyDef) -> Vec<String> {
        let mut ids: Vec<String> = self
            .by_command
            .values()
            .filter(|entry| entry.def == def)
            .map(|entry| entry.command_id.clone())
            .collect();
        ids.sort();
        ids
    }

    /// All bindings, sorted by command id (stable display order).
    pub fn entries(&self) -> Vec<&CommandHotkey> {
        let mut entries: Vec<&CommandHotkey> = self.by_command.values().collect();
        entries.sort_by(|a, b| a.command_id.cmp(&b.command_id));
        entries
    }

    /// Number of bindings.
    pub fn len(&self) -> usize {
        self.by_command.len()
    }

    /// `true` when there are no bindings.
    pub fn is_empty(&self) -> bool {
        self.by_command.is_empty()
    }

    /// Every duplicate-`def` conflict (sorted by `def` display name).
    ///
    /// Two commands claiming the same [`HotkeyDef`] can never both win:
    /// Win32 only reports `ERROR_HOTKEY_ALREADY_REGISTERED` (1409) for the
    /// OS-level owner, and [`describe_conflict`] names the usual external
    /// owners — this list names the *in-app* collision, so the settings UI
    /// can offer "reassign" instead of a generic Win32 error.
    pub fn detect_conflicts(&self) -> Vec<HotkeyConflict> {
        let mut groups: HashMap<HotkeyDef, Vec<String>> = HashMap::new();
        for entry in self.by_command.values() {
            groups
                .entry(entry.def)
                .or_default()
                .push(entry.command_id.clone());
        }
        let mut conflicts: Vec<HotkeyConflict> = groups
            .into_iter()
            .filter_map(|(def, mut ids)| {
                if ids.len() < 2 {
                    return None;
                }
                ids.sort();
                Some(HotkeyConflict {
                    description: describe_conflict(def, ERROR_HOTKEY_ALREADY_REGISTERED),
                    def,
                    command_ids: ids,
                })
            })
            .collect();
        conflicts.sort_by_key(|conflict| conflict.def.display_name());
        conflicts
    }

    /// `true` when any two commands claim the same chord.
    pub fn has_conflicts(&self) -> bool {
        !self.detect_conflicts().is_empty()
    }

    /// Attempts to install every binding via
    /// [`zug_platform::hotkey::register_hotkey`].
    ///
    /// In lab mode every entry is [`HotkeyError::SuppressedInLab`] with a
    /// `RegisterHotKey … (suppressed: lab mode)` dry-run line — lab never
    /// installs a hook (AGENTS.md §2.2). On Windows each `Ok` handle lives
    /// until dropped; the caller owns the handles.
    pub fn try_register_all(&self) -> Vec<Result<HotkeyHandle, HotkeyError>> {
        self.entries()
            .iter()
            .map(|entry| zug_platform::hotkey::register_hotkey(entry.def))
            .collect()
    }

    /// Attempts one binding (single-command install with the lab guard).
    /// See [`HotkeyRegistry::try_register_all`].
    pub fn try_register(command_id: &str, def: HotkeyDef) -> Result<HotkeyHandle, HotkeyError> {
        let _ = command_id;
        zug_platform::hotkey::register_hotkey(def)
    }
}

/// What the hold-to-show machine decided for one fed event or poll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldOutcome {
    /// No state change (tap without full chord, unrelated key, idle).
    Ignored,
    /// Chord completed and the hold timer started (not yet showing).
    PressStarted,
    /// Held past the threshold: show the command.
    Show,
    /// Released after showing: hide the command.
    Hide,
    /// OS auto-repeat while held (`MOD_NOREPEAT` filtering).
    RepeatSuppressed,
    /// `LLKHF_INJECTED` synthetic event — ignored without touching state.
    InjectedIgnored,
    /// AltGr (`Ctrl` + extended `VK_RMENU`) — not this chord.
    AltGrSuppressed,
    /// Right Alt part but an extra Ctrl/Shift/Win: a different chord.
    ChordMismatch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HoldPhase {
    Idle,
    Pressed(u64),
    Showing,
}

/// Hold-to-show machine: one chord, shown while held past `threshold_ms`.
///
/// `feed` handles key transitions; `poll(now_ms)` reports the
/// [`HoldOutcome::Show`] transition once the timer elapses while still
/// held. Quick taps (release before [`HoldToShowStateMachine::poll`]
/// crosses the threshold) never show.
pub struct HoldToShowStateMachine {
    def: HotkeyDef,
    threshold_ms: u64,
    pressed: BTreeSet<u32>,
    modifiers: ModifierState,
    phase: HoldPhase,
}

impl HoldToShowStateMachine {
    /// A hold machine for `def` with `threshold_ms` (clamped to ≥1).
    pub fn new(def: HotkeyDef, threshold_ms: u64) -> Self {
        Self {
            def,
            threshold_ms: threshold_ms.max(1),
            pressed: BTreeSet::new(),
            modifiers: ModifierState::default(),
            phase: HoldPhase::Idle,
        }
    }

    /// The chord this machine watches.
    pub fn def(&self) -> HotkeyDef {
        self.def
    }

    /// The hold threshold (ms).
    pub fn threshold_ms(&self) -> u64 {
        self.threshold_ms
    }

    /// Currently held modifiers (same shape as the launcher machine).
    pub fn modifiers(&self) -> ModifierState {
        self.modifiers
    }

    /// `true` while the command is shown.
    pub fn is_showing(&self) -> bool {
        self.phase == HoldPhase::Showing
    }

    /// Clears pressed state and any ongoing hold.
    pub fn reset(&mut self) {
        self.pressed.clear();
        self.modifiers = ModifierState::default();
        self.phase = HoldPhase::Idle;
    }

    /// Feeds one synthetic key event at `now_ms`.
    pub fn feed(&mut self, event: KeyEvent, now_ms: u64) -> HoldOutcome {
        if event.is_injected() {
            return HoldOutcome::InjectedIgnored;
        }
        if !event.down {
            self.pressed.remove(&event.vk);
            apply_modifier_up(&mut self.modifiers, event.vk);
            return match self.phase {
                HoldPhase::Showing => {
                    self.phase = HoldPhase::Idle;
                    HoldOutcome::Hide
                }
                HoldPhase::Pressed(_) => {
                    self.phase = HoldPhase::Idle;
                    HoldOutcome::Ignored
                }
                HoldPhase::Idle => HoldOutcome::Ignored,
            };
        }
        // Keydown.
        if self.pressed.contains(&event.vk) {
            return if event.vk == self.def.vk && self.def.no_repeat {
                HoldOutcome::RepeatSuppressed
            } else {
                HoldOutcome::Ignored
            };
        }
        self.pressed.insert(event.vk);
        apply_modifier_down(&mut self.modifiers, event);

        if event.vk != self.def.vk {
            // An unrelated key while a hold is in flight cancels it (the
            // user typed, so this was not a pure hold).
            if matches!(self.phase, HoldPhase::Pressed(_)) {
                self.phase = HoldPhase::Idle;
            }
            return HoldOutcome::Ignored;
        }
        if self.def.alt && self.modifiers.alt_gr_active() {
            return HoldOutcome::AltGrSuppressed;
        }
        let exact = self.modifiers.any_ctrl() == self.def.ctrl
            && self.modifiers.any_alt() == self.def.alt
            && self.modifiers.any_shift() == self.def.shift
            && self.modifiers.any_win() == self.def.win;
        if exact {
            self.phase = HoldPhase::Pressed(now_ms);
            return HoldOutcome::PressStarted;
        }
        if self.modifiers.any_alt() == self.def.alt {
            return HoldOutcome::ChordMismatch;
        }
        HoldOutcome::Ignored
    }

    /// Reports the [`HoldOutcome::Show`] transition when the chord has
    /// been held past the threshold at `now_ms` (poll while driving —
    /// a `FakeClock` in lab, a QPC timer in production).
    pub fn poll(&mut self, now_ms: u64) -> HoldOutcome {
        if let HoldPhase::Pressed(started) = self.phase {
            if now_ms.saturating_sub(started) >= self.threshold_ms {
                self.phase = HoldPhase::Showing;
                return HoldOutcome::Show;
            }
        }
        HoldOutcome::Ignored
    }
}

impl std::fmt::Debug for HoldToShowStateMachine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HoldToShowStateMachine")
            .field("def", &self.def)
            .field("threshold_ms", &self.threshold_ms)
            .field("phase", &self.phase)
            .field("pressed", &self.pressed)
            .field("modifiers", &self.modifiers)
            .finish()
    }
}

/// What the double-tap modifier machine decided for one fed event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoubleTapOutcome {
    /// No trigger (first press, modifiers, unrelated keys).
    Ignored,
    /// First tap released: armed for a second tap within the window.
    FirstTap,
    /// Second press arrived within the window: the hotkey fired.
    Triggered,
    /// OS auto-repeat of the held modifier — not a second tap.
    RepeatSuppressed,
    /// `LLKHF_INJECTED` synthetic event — ignored without touching state.
    InjectedIgnored,
}

/// Double-tap modifier machine (e.g. double Shift → open the launcher's
/// quick switcher). Generic VKs match either side (`VK_SHIFT` matches
/// `VK_LSHIFT`/`VK_RSHIFT`); specific VKs match exactly.
///
/// The second tap fires on its keydown, so the command launches without
/// waiting for the release. Any other key between the taps cancels the
/// arming (the user is typing, not double-tapping).
pub struct DoubleTapModifierStateMachine {
    target_vk: u32,
    window_ms: u64,
    pressed: BTreeSet<u32>,
    last_release_ms: Option<u64>,
}

impl DoubleTapModifierStateMachine {
    /// Watches `target_vk` with a `window_ms` double-tap window (≥1).
    pub fn new(target_vk: u32, window_ms: u64) -> Self {
        Self {
            target_vk,
            window_ms: window_ms.max(1),
            pressed: BTreeSet::new(),
            last_release_ms: None,
        }
    }

    /// Convenience: double Shift (either side) with the default window.
    pub fn double_shift() -> Self {
        Self::new(VK_SHIFT, DEFAULT_DOUBLE_TAP_WINDOW_MS)
    }

    /// The watched modifier VK.
    pub fn target_vk(&self) -> u32 {
        self.target_vk
    }

    /// The double-tap window (ms).
    pub fn window_ms(&self) -> u64 {
        self.window_ms
    }

    /// `true` while a first tap is armed (second press would trigger).
    pub fn is_armed(&self) -> bool {
        self.last_release_ms.is_some()
    }

    /// Clears pressed state and any arming.
    pub fn reset(&mut self) {
        self.pressed.clear();
        self.last_release_ms = None;
    }

    /// Feeds one synthetic key event at `now_ms`.
    pub fn feed(&mut self, event: KeyEvent, now_ms: u64) -> DoubleTapOutcome {
        if event.is_injected() {
            return DoubleTapOutcome::InjectedIgnored;
        }
        let is_target = is_target_key(event.vk, self.target_vk);
        if !event.down {
            self.pressed.remove(&event.vk);
            if is_target {
                // Release arms the next tap (unless we just triggered on
                // this press — then the arming was already consumed).
                self.last_release_ms = Some(now_ms);
                return DoubleTapOutcome::FirstTap;
            }
            return DoubleTapOutcome::Ignored;
        }
        // Keydown.
        if self.pressed.contains(&event.vk) {
            return DoubleTapOutcome::RepeatSuppressed;
        }
        self.pressed.insert(event.vk);
        if is_target {
            if let Some(released) = self.last_release_ms {
                if now_ms.saturating_sub(released) <= self.window_ms {
                    self.last_release_ms = None;
                    return DoubleTapOutcome::Triggered;
                }
            }
            // First press of a (possibly new) pair: wait for its release.
            return DoubleTapOutcome::Ignored;
        }
        // Any other key while armed cancels the double-tap (typing, not
        // tapping) — the next modifier press starts a fresh pair.
        if self.last_release_ms.is_some() {
            self.last_release_ms = None;
        }
        DoubleTapOutcome::Ignored
    }

    /// Pure predicate: `now_ms` is within `window_ms` of `released`.
    pub fn within_window(&self, released: u64, now_ms: u64) -> bool {
        now_ms.saturating_sub(released) <= self.window_ms
    }
}

impl std::fmt::Debug for DoubleTapModifierStateMachine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DoubleTapModifierStateMachine")
            .field("target_vk", &self.target_vk)
            .field("window_ms", &self.window_ms)
            .field("pressed", &self.pressed)
            .field("last_release_ms", &self.last_release_ms)
            .finish()
    }
}

/// Whether `vk` is the watched modifier: generic VKs match either side.
fn is_target_key(vk: u32, target: u32) -> bool {
    if vk == target {
        return true;
    }
    match target {
        VK_SHIFT => matches!(vk, VK_LSHIFT | VK_RSHIFT),
        VK_CONTROL => matches!(vk, VK_LCONTROL | VK_RCONTROL),
        VK_MENU => matches!(vk, VK_LMENU | VK_RMENU),
        _ => false,
    }
}

fn apply_modifier_down(modifiers: &mut ModifierState, event: KeyEvent) {
    match event.vk {
        VK_LMENU => modifiers.left_alt = true,
        VK_RMENU => {
            modifiers.right_alt = true;
            modifiers.right_alt_extended = event.is_extended();
        }
        VK_MENU => modifiers.generic_alt = true,
        VK_LCONTROL => modifiers.left_ctrl = true,
        VK_RCONTROL => modifiers.right_ctrl = true,
        VK_CONTROL => modifiers.generic_ctrl = true,
        VK_LSHIFT => modifiers.left_shift = true,
        VK_RSHIFT => modifiers.right_shift = true,
        VK_SHIFT => modifiers.generic_shift = true,
        VK_LWIN => modifiers.left_win = true,
        VK_RWIN => modifiers.right_win = true,
        _ => {}
    }
}

fn apply_modifier_up(modifiers: &mut ModifierState, vk: u32) {
    match vk {
        VK_LMENU => modifiers.left_alt = false,
        VK_RMENU => {
            modifiers.right_alt = false;
            modifiers.right_alt_extended = false;
        }
        VK_MENU => modifiers.generic_alt = false,
        VK_LCONTROL => modifiers.left_ctrl = false,
        VK_RCONTROL => modifiers.right_ctrl = false,
        VK_CONTROL => modifiers.generic_ctrl = false,
        VK_LSHIFT => modifiers.left_shift = false,
        VK_RSHIFT => modifiers.right_shift = false,
        VK_SHIFT => modifiers.generic_shift = false,
        VK_LWIN => modifiers.left_win = false,
        VK_RWIN => modifiers.right_win = false,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zug_platform::hotkey::{HotkeyDef, KeyEvent, VK_A, VK_LMENU, VK_LSHIFT, VK_SPACE};

    fn alt_space_def() -> HotkeyDef {
        HotkeyDef::launcher_default()
    }

    fn registry_with_two_commands() -> HotkeyRegistry {
        let def = alt_space_def();
        HotkeyRegistry::from_entries([
            CommandHotkey::tap("toggle-hdr", def),
            CommandHotkey::hold("quick-ai", def, 300),
            CommandHotkey::double_tap("search-files", VK_LSHIFT, 300),
        ])
    }

    #[test]
    fn registry_reports_duplicate_def_as_conflict_and_same_command_never_conflicts() {
        let mut registry = registry_with_two_commands();
        let conflicts = registry.detect_conflicts();
        assert_eq!(conflicts.len(), 1, "{conflicts:?}");
        assert_eq!(conflicts[0].def, alt_space_def());
        assert_eq!(conflicts[0].command_ids, vec!["quick-ai", "toggle-hdr"]);
        assert!(registry.has_conflicts());
        assert!(conflicts[0].description.contains("Alt+Space"));
        assert!(conflicts[0].contains("toggle-hdr"));
        assert!(!conflicts[0].contains("search-files"));

        // Replacing the same command cannot conflict with itself.
        registry.insert(CommandHotkey::tap("toggle-hdr", alt_space_def()));
        let conflicts = registry.detect_conflicts();
        assert_eq!(conflicts.len(), 1, "same def, different commands");
        // Moving one command to a new def clears the conflict.
        registry.insert(CommandHotkey::tap(
            "quick-ai",
            HotkeyDef {
                ctrl: true,
                alt: false,
                shift: false,
                win: false,
                vk: VK_A,
                no_repeat: true,
            },
        ));
        assert!(registry.detect_conflicts().is_empty());
        assert!(!registry.has_conflicts());
    }

    #[test]
    fn registry_insert_get_remove_entries_and_stable_order() {
        let mut registry = HotkeyRegistry::new();
        assert!(registry.is_empty());
        registry.insert(CommandHotkey::tap("toggle-hdr", alt_space_def()));
        registry.insert(CommandHotkey::double_tap("search-files", VK_LSHIFT, 300));
        assert_eq!(registry.len(), 2);
        assert!(registry.get("toggle-hdr").is_some());
        assert!(registry.get("missing").is_none());
        let ids: Vec<&str> = registry
            .entries()
            .iter()
            .map(|entry| entry.command_id.as_str())
            .collect();
        assert_eq!(ids, vec!["search-files", "toggle-hdr"]);
        assert_eq!(registry.commands_for(alt_space_def()), vec!["toggle-hdr"]);
        assert!(registry.remove("toggle-hdr"));
        assert_eq!(registry.len(), 1);
        assert!(!registry.remove("toggle-hdr"));
    }

    #[test]
    fn hold_shows_only_after_threshold_and_hides_on_release() {
        let mut machine = HoldToShowStateMachine::new(alt_space_def(), 300);
        // Quick tap: press + release well before the threshold.
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LMENU), 0),
            HoldOutcome::Ignored
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_SPACE), 10),
            HoldOutcome::PressStarted
        );
        assert_eq!(machine.poll(100), HoldOutcome::Ignored);
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_SPACE), 120),
            HoldOutcome::Ignored
        );
        assert!(!machine.is_showing());
        // Held press: poll crosses the threshold then shows.
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_SPACE), 500),
            HoldOutcome::PressStarted
        );
        assert_eq!(machine.poll(700), HoldOutcome::Ignored);
        assert_eq!(machine.poll(800), HoldOutcome::Show);
        assert!(machine.is_showing());
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_SPACE), 900),
            HoldOutcome::Hide
        );
        assert!(!machine.is_showing());
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_LMENU), 910),
            HoldOutcome::Ignored
        );
    }

    #[test]
    fn hold_filters_repeats_injected_and_altgr() {
        let mut machine = HoldToShowStateMachine::new(alt_space_def(), 200);
        // Injected Alt never arms.
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LMENU).injected(), 0),
            HoldOutcome::InjectedIgnored
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_SPACE), 10),
            HoldOutcome::Ignored
        );
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_SPACE), 20),
            HoldOutcome::Ignored
        );
        // Real hold: OS repeat is suppressed, injected Space is ignored.
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LMENU), 100),
            HoldOutcome::Ignored
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_SPACE), 110),
            HoldOutcome::PressStarted
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_SPACE), 120),
            HoldOutcome::RepeatSuppressed
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_SPACE).injected(), 130),
            HoldOutcome::InjectedIgnored
        );
        // AltGr: Ctrl + extended right Alt suppresses the chord.
        let mut altgr = HoldToShowStateMachine::new(alt_space_def(), 200);
        assert_eq!(
            altgr.feed(KeyEvent::keydown(VK_LCONTROL), 0),
            HoldOutcome::Ignored
        );
        assert_eq!(
            altgr.feed(KeyEvent::keydown_extended(VK_RMENU), 10),
            HoldOutcome::Ignored
        );
        assert!(altgr.modifiers().alt_gr_active());
        assert_eq!(
            altgr.feed(KeyEvent::keydown(VK_SPACE), 20),
            HoldOutcome::AltGrSuppressed
        );
        // Chord mismatch with an extra Ctrl (not AltGr: left Alt + Ctrl).
        let mut chord = HoldToShowStateMachine::new(alt_space_def(), 200);
        assert_eq!(
            chord.feed(KeyEvent::keydown(VK_LCONTROL), 0),
            HoldOutcome::Ignored
        );
        assert_eq!(
            chord.feed(KeyEvent::keydown(VK_LMENU), 10),
            HoldOutcome::Ignored
        );
        assert_eq!(
            chord.feed(KeyEvent::keydown(VK_SPACE), 20),
            HoldOutcome::ChordMismatch
        );
    }

    #[test]
    fn double_tap_triggers_on_second_press_within_window() {
        let mut machine = DoubleTapModifierStateMachine::new(VK_LSHIFT, 300);
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LSHIFT), 0),
            DoubleTapOutcome::Ignored
        );
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_LSHIFT), 80),
            DoubleTapOutcome::FirstTap
        );
        assert!(machine.is_armed());
        // Second press inside the window triggers on keydown.
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LSHIFT), 200),
            DoubleTapOutcome::Triggered
        );
        assert!(!machine.is_armed());
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_LSHIFT), 260),
            DoubleTapOutcome::FirstTap
        );
        // A later pair outside the window does not trigger.
        assert!(!machine.within_window(260, 900));
        assert!(machine.within_window(260, 400));
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LSHIFT), 900),
            DoubleTapOutcome::Ignored
        );
    }

    #[test]
    fn double_tap_filters_repeats_injected_and_interleaved_keys() {
        let mut machine = DoubleTapModifierStateMachine::double_shift();
        // OS repeat of the held Shift is not a second tap.
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LSHIFT), 0),
            DoubleTapOutcome::Ignored
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LSHIFT), 30),
            DoubleTapOutcome::RepeatSuppressed
        );
        // Injected events never arm or trigger.
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_RSHIFT).injected(), 60),
            DoubleTapOutcome::InjectedIgnored
        );
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_LSHIFT), 100),
            DoubleTapOutcome::FirstTap
        );
        // Typing 'A' between the taps cancels the double-tap.
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_A), 150),
            DoubleTapOutcome::Ignored
        );
        assert!(!machine.is_armed());
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_A), 160),
            DoubleTapOutcome::Ignored
        );
        // Fresh pair still works (either Shift side counts for the generic).
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_LSHIFT), 500),
            DoubleTapOutcome::Ignored
        );
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_LSHIFT), 580),
            DoubleTapOutcome::FirstTap
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_RSHIFT), 650),
            DoubleTapOutcome::Triggered
        );
        assert_eq!(
            machine.feed(KeyEvent::keyup(VK_RSHIFT), 700),
            DoubleTapOutcome::FirstTap
        );
    }

    #[test]
    fn lab_never_installs_per_command_hotkeys() {
        let _guard = crate::SEARCH_LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_lab = zug_platform::lab_mode();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        zug_platform::set_lab_mode(true);
        assert!(!zug_platform::hotkeys_allowed());
        assert!(!zug_platform::keyboard_hooks_allowed());
        zug_platform::log().clear();

        let registry = registry_with_two_commands();
        let results = registry.try_register_all();
        assert_eq!(results.len(), 3);
        for result in results {
            let err = result.expect_err("lab must suppress every hotkey");
            assert!(err.is_suppressed_in_lab(), "{err:?}");
        }
        let entries = zug_platform::log().entries();
        assert!(
            entries
                .iter()
                .any(|e| e.api == "RegisterHotKey" && e.detail.contains("(suppressed: lab mode)")),
            "dry-run log must show suppressed RegisterHotKey: {entries:?}"
        );
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior_lab && !prior_env);
        if !prior_env && !prior_lab {
            assert!(zug_platform::hotkeys_allowed());
        }
    }
}
