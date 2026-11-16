//! CORE-17 — app-side IME composition state, dead keys and the
//! AltGr shortcut filter.
//!
//! The platform layer (`zug-platform::ime`) classifies the raw
//! Win32 messages; this module owns the policy over them:
//!
//! * [`ImeInputState`]: the active preedit (`composition_text`,
//!   `cursor_utf16`, `selection`), the candidate-window flag, and
//!   `commit()` / `cancel()`.
//! * **Key gating**: while an IME candidate window is open
//!   (composition active), `Escape` cancels the composition first
//!   instead of hiding the launcher, `Enter` commits the preedit
//!   instead of launching the selected row, and `Down`/`Up`/`Tab`
//!   navigate the candidate list instead of moving the launcher
//!   selection. The first `Escape` only cancels; the second one
//!   (after the cancel) hides the launcher.
//! * **Dead keys**: [`ImeInputState::handle_dead_char`] parks one
//!   accent and [`Self::handle_char`] completes it with the next
//!   character (`´` + `e` → `é`, `~` + `n` → `ñ`, …). A
//!   non-combinable pair emits the dead character on its own.
//! * **AltGr guard**: [`should_suppress_shortcut`] answers whether
//!   a chord is really AltGr text input (`@`, `\`, `{`, …) and must
//!   never be dispatched as a `Ctrl+Alt+<key>` shortcut. It is the
//!   app-facing name for the platform predicate
//!   ([`zug_platform::ime::alt_gr_active`]): extended right Alt
//!   with any Ctrl held.
//!
//! ```text
//! GPUI window proc  --WM_IME_*-->  zug-platform::ime::classify_message
//!                                    |
//!                                    v
//!                               ImeEvent::StartComposition / Composition / EndComposition / Char / DeadChar
//!                                    |
//!                                    v
//!                        ImeInputState::start_composition / update_composition / commit / cancel
//!                                    |
//!                                    v
//!   preedit text + cursor + selection  --rendered under the search bar (GPUI)
//! ```
//!
//! Spec: "Full TSF/IME composition in search bar (CJK), dead keys,
//! AltGr. Never treat AltGr (Ctrl+Alt) as our shortcut."
//! `docs/spec/features/CORE-17.md`. GPUI owns the TSF/IMM32 text
//! sink; this state is the model it renders and the gate the
//! launcher key handler consults.
//!
//! Lab windows are `WS_EX_NOACTIVATE` and never gain focus, so no
//! IME message ever fires in lab mode; the lab scenario
//! (`lab/scenarios/core-17.toml`) proves the shell side (a CJK
//! query stays lint-clean) while the gating matrix below is proved
//! by the unit tests in this module.

use zug_platform::hotkey::ModifierState;
use zug_platform::ime::{
    alt_gr_character_output, byte_offset_for_utf16, clamp_cursor_utf16, utf16_len,
};

/// Re-exported so callers can feed platform events without importing
/// `zug-platform` directly (same pattern as [`crate::focus`]).
pub use zug_platform::ime::ImeEvent as PlatformImeEvent;

/// UTF-16 length of `text` (see [`zug_platform::ime::utf16_len`]).
pub fn text_utf16_len(text: &str) -> usize {
    utf16_len(text)
}

// ── Selection ──

/// A preedit selection in UTF-16 code units (the IMM32
/// `GCS_SELECTION` convention: offsets are UTF-16 positions, and a
/// collapsed selection is a cursor).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CompositionSelection {
    /// Anchor (fixed end) in UTF-16 units, clamped to the text.
    pub anchor_utf16: usize,
    /// Cursor (active end) in UTF-16 units, clamped to the text.
    pub cursor_utf16: usize,
}

impl CompositionSelection {
    /// A cursor with no selection.
    pub fn collapsed(cursor_utf16: usize) -> Self {
        Self {
            anchor_utf16: cursor_utf16,
            cursor_utf16,
        }
    }

    /// `true` when anchor equals cursor (a cursor, not a selection).
    pub fn is_collapsed(self) -> bool {
        self.anchor_utf16 == self.cursor_utf16
    }

    /// Selection range as `(start, end)` UTF-16 positions.
    pub fn range_utf16(self) -> (usize, usize) {
        (
            self.anchor_utf16.min(self.cursor_utf16),
            self.anchor_utf16.max(self.cursor_utf16),
        )
    }

    /// The selected substring of `text`, or `None` when the
    /// selection is collapsed.
    pub fn selected_text(self, text: &str) -> Option<String> {
        if self.is_collapsed() {
            return None;
        }
        let (start, end) = self.range_utf16();
        Some(text[byte_offset_for_utf16(text, start)..byte_offset_for_utf16(text, end)].to_owned())
    }
}

/// Alias so tests written against the plain `Selection` name work too.
pub type Selection = CompositionSelection;

// ── Keys and gates ──

/// One launcher key the gate reasons about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LauncherKey {
    /// `Escape`: cancel the composition, or hide the launcher.
    Escape,
    /// `Enter`: commit the composition, or launch the selected row.
    Enter,
    /// `Down` arrow: candidate navigation or selection move.
    ArrowDown,
    /// `Up` arrow: candidate navigation or selection move.
    ArrowUp,
    /// `Tab`: candidate navigation or selection move.
    Tab,
    /// `Shift+Tab`: candidate navigation or selection move.
    ShiftTab,
    /// `Backspace`: edit the preedit (or delete a query char).
    Backspace,
    /// Any other key.
    Other,
}

/// Alias for [`LauncherKey`].
pub type ImeKey = LauncherKey;

/// What the launcher must do for one [`LauncherKey`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyGate {
    /// Hide the launcher (idle `Escape`).
    HideLauncher,
    /// Launch the selected row (idle `Enter`).
    LaunchSelected,
    /// Move the launcher selection down/up (idle `Down`/`Up`/`Tab`).
    MoveSelection,
    /// Cancel the preedit; the launcher stays open. Returned for
    /// `Escape` while composing — call [`ImeInputState::cancel`].
    CancelComposition,
    /// Commit the preedit (the committed text is the new input);
    /// the launcher stays open and nothing is launched.
    CommitComposition,
    /// `Down`/`Up`/`Tab` navigate the IME candidate window; the
    /// launcher selection does not move.
    CandidateNavigation,
    /// `Backspace` edits the preedit (delete before the cursor).
    EditPreedit,
    /// Pass the key to normal text input handling.
    TextInput,
}

/// Alias for [`KeyGate`].
pub type KeyAction = KeyGate;

// ── IME input state ──

/// The app-side preedit model: composition text, UTF-16 cursor and
/// selection, plus the pending dead character and the
/// candidate-window flag.
///
/// `cursor_utf16` and every [`CompositionSelection`] offset are
/// UTF-16 code-unit positions (IMM32 convention) and are always
/// clamped surrogates-safe via [`clamp_cursor_utf16`]: a position
/// inside a surrogate pair snaps back to the pair's start, so the
/// cursor can never split an emoji or an astral CJK character.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImeInputState {
    composition_text: String,
    cursor_utf16: usize,
    selection: Option<CompositionSelection>,
    composing: bool,
    pending_dead_char: Option<char>,
}

impl ImeInputState {
    /// An idle input: not composing, empty preedit, no selection,
    /// no pending dead character.
    pub fn new() -> Self {
        Self::default()
    }

    /// `true` while a composition is active (the IME candidate word
    /// window is open). `Escape`/`Enter`/`Down` are gated on this.
    pub fn is_composing(&self) -> bool {
        self.composing
    }

    /// Alias for [`Self::is_composing`]: the candidate window is open.
    pub fn candidate_open(&self) -> bool {
        self.composing
    }

    /// The active preedit text (`""` when idle or after commit/cancel).
    pub fn composition_text(&self) -> &str {
        &self.composition_text
    }

    /// Preedit cursor in UTF-16 code units (surrogates-safe).
    pub fn cursor_utf16(&self) -> usize {
        self.cursor_utf16
    }

    /// Active selection (collapsed = cursor), or `None` when idle.
    pub fn selection(&self) -> Option<CompositionSelection> {
        self.selection
    }

    /// The parked dead character, if any.
    pub fn pending_dead_char(&self) -> Option<char> {
        self.pending_dead_char
    }

    /// Byte offset of the cursor in [`Self::composition_text`].
    pub fn cursor_byte_offset(&self) -> usize {
        byte_offset_for_utf16(&self.composition_text, self.cursor_utf16)
    }

    /// Starts a composition (`WM_IME_STARTCOMPOSITION`): snaps to a
    /// fresh preedit with the composition flag up and any dead key
    /// cleared.
    pub fn start_composition(&mut self) {
        self.composing = true;
        self.composition_text.clear();
        self.cursor_utf16 = 0;
        self.selection = None;
        self.pending_dead_char = None;
    }

    /// Updates the preedit (`WM_IME_COMPOSITION` with
    /// `GCS_COMPSTR`): replaces the text and clamps the cursor and
    /// selection surrogates-safe.
    pub fn update_composition(&mut self, text: &str, cursor_utf16: usize) {
        self.composing = true;
        self.composition_text = text.to_owned();
        self.cursor_utf16 = clamp_cursor_utf16(text, cursor_utf16);
        self.selection = None;
    }

    /// Updates the preedit with an explicit selection.
    pub fn update_composition_with_selection(
        &mut self,
        text: &str,
        cursor_utf16: usize,
        selection: Option<CompositionSelection>,
    ) {
        self.update_composition(text, cursor_utf16);
        if let Some(mut sel) = selection {
            let len = utf16_len(text);
            sel.anchor_utf16 = clamp_cursor_utf16(text, sel.anchor_utf16.min(len));
            sel.cursor_utf16 = clamp_cursor_utf16(text, sel.cursor_utf16.min(len));
            self.selection = Some(sel);
        }
    }

    /// Applies one `WM_IME_COMPOSITION` update: replaces the preedit
    /// when `GCS_COMPSTR` is set, returns the committed text when
    /// `GCS_RESULTSTR` is set (and ends the composition), and cancels
    /// when the update is a cancellation (`lParam == 0`).
    ///
    /// `comp_text` / `result_text` are the strings retrieved with
    /// `ImmGetCompositionStringW(GCS_COMPSTR|GCS_RESULTSTR)`.
    pub fn apply_composition_update(
        &mut self,
        flags: u32,
        comp_text: Option<&str>,
        result_text: Option<&str>,
        cursor_utf16: usize,
    ) -> Option<String> {
        let update = zug_platform::ime::CompositionUpdate { flags };
        if update.is_cancellation() {
            self.cancel();
            return None;
        }
        let mut committed = None;
        if update.has_compstr() {
            if let Some(text) = comp_text {
                self.update_composition(text, cursor_utf16);
            } else {
                self.composing = true;
            }
        }
        if update.has_resultstr() {
            committed = Some(result_text.map_or_else(String::new, str::to_owned));
            self.commit();
        }
        committed
    }

    /// Commits the preedit (`GCS_RESULTSTR` / `Enter`): returns the
    /// composed text and resets to idle. Empty when not composing.
    pub fn commit(&mut self) -> String {
        let committed = std::mem::take(&mut self.composition_text);
        self.composing = false;
        self.cursor_utf16 = 0;
        self.selection = None;
        self.pending_dead_char = None;
        committed
    }

    /// Cancels the preedit (composition `Escape` / cancellation
    /// update): discards the text, ends the composition and clears
    /// any pending dead character. The launcher stays open.
    pub fn cancel(&mut self) {
        self.composition_text.clear();
        self.composing = false;
        self.cursor_utf16 = 0;
        self.selection = None;
        self.pending_dead_char = None;
    }

    /// Ends the composition without a result (`WM_IME_ENDCOMPOSITION`):
    /// the preedit is discarded; use [`Self::commit`] first when the
    /// result string must be kept.
    pub fn end_composition(&mut self) {
        self.cancel();
    }

    /// Parks a dead character (`WM_DEADCHAR`).
    pub fn handle_dead_char(&mut self, ch: char) {
        self.pending_dead_char = Some(ch);
    }

    /// Completes a pending dead character with `next` and returns the
    /// text to insert: the composed character when combinable, the
    /// dead character followed by `next` otherwise. With no pending
    /// dead character this returns `next` on its own.
    pub fn handle_char(&mut self, next: char) -> String {
        match self.pending_dead_char.take() {
            Some(dead) => match compose_dead_key(dead, next) {
                Some(composed) => composed.to_string(),
                None => format!("{dead}{next}"),
            },
            None => next.to_string(),
        }
    }

    /// Pure gate for one key: where it goes given the current
    /// composition flag, without mutating state.
    pub fn gate_key(&self, key: LauncherKey) -> KeyGate {
        if self.composing {
            match key {
                LauncherKey::Escape => KeyGate::CancelComposition,
                LauncherKey::Enter => KeyGate::CommitComposition,
                LauncherKey::ArrowDown
                | LauncherKey::ArrowUp
                | LauncherKey::Tab
                | LauncherKey::ShiftTab => KeyGate::CandidateNavigation,
                LauncherKey::Backspace => KeyGate::EditPreedit,
                LauncherKey::Other => KeyGate::TextInput,
            }
        } else {
            match key {
                LauncherKey::Escape => KeyGate::HideLauncher,
                LauncherKey::Enter => KeyGate::LaunchSelected,
                LauncherKey::ArrowDown
                | LauncherKey::ArrowUp
                | LauncherKey::Tab
                | LauncherKey::ShiftTab => KeyGate::MoveSelection,
                LauncherKey::Backspace | LauncherKey::Other => KeyGate::TextInput,
            }
        }
    }

    /// Stateful gate: the same decision as [`Self::gate_key`] plus
    /// the state update it implies (`Escape` cancels, `Enter`
    /// commits). Returns the action the caller must not redo.
    pub fn handle_key(&mut self, key: LauncherKey) -> KeyGate {
        let gate = self.gate_key(key);
        match gate {
            KeyGate::CancelComposition => self.cancel(),
            KeyGate::CommitComposition => {
                let _ = self.commit();
            }
            _ => {}
        }
        gate
    }
}

// ── Dead keys ──

/// Whether `ch` is a known dead (accent) character: acute, grave,
/// circumflex, tilde, diaeresis, ring, cedilla, caron, breve, double
/// acute, macron, ogonek, dot above, hook, horn, dash.
pub fn is_dead_char(ch: char) -> bool {
    matches!(
        ch,
        '´' | '`'
            | '^'
            | '~'
            | '"'
            | '°'
            | '¸'
            | 'ˇ'
            | '˘'
            | '˝'
            | '¯'
            | '˛'
            | '˙'
            | '¨'
            | '˚'
            | '\u{02CB}'
            | '\u{02CA}'
            | '\u{02C6}'
            | '\u{02DC}'
            | '\u{02C4}'
    )
}

/// Composes `dead` + `next` into one character, or `None` when the
/// pair does not combine on the supported accents.
///
/// The base letter's case is preserved (`´` + `E` is `É`, not
/// `é`); non-letter bases pass through [`to_lowercase`] only for
/// matching and their composed case follows the same rule.
pub fn compose_dead_key(dead: char, next: char) -> Option<char> {
    let lower = next.to_lowercase().next().unwrap_or(next);
    let pair = (dead, lower);
    let composed = match pair {
        // Acute: á é í ó ú ý ć ń ś ź
        ('´' | '\u{02CA}', 'a') => 'á',
        ('´' | '\u{02CA}', 'e') => 'é',
        ('´' | '\u{02CA}', 'i') => 'í',
        ('´' | '\u{02CA}', 'o') => 'ó',
        ('´' | '\u{02CA}', 'u') => 'ú',
        ('´' | '\u{02CA}', 'y') => 'ý',
        ('´' | '\u{02CA}', 'c') => 'ć',
        ('´' | '\u{02CA}', 'n') => 'ń',
        ('´' | '\u{02CA}', 's') => 'ś',
        ('´' | '\u{02CA}', 'z') => 'ź',
        ('´' | '\u{02CA}', 'r') => 'ŕ',
        ('´' | '\u{02CA}', 'l') => 'ĺ',
        ('´' | '\u{02CA}', 'g') => 'ǵ',
        // Grave: à è ì ò ù
        ('`' | '\u{02CB}', 'a') => 'à',
        ('`' | '\u{02CB}', 'e') => 'è',
        ('`' | '\u{02CB}', 'i') => 'ì',
        ('`' | '\u{02CB}', 'o') => 'ò',
        ('`' | '\u{02CB}', 'u') => 'ù',
        ('`' | '\u{02CB}', 'n') => 'ǹ',
        // Circumflex: â ê î ô û ĉ ĝ ĥ ĵ ŝ
        ('^' | '\u{02C6}', 'a') => 'â',
        ('^' | '\u{02C6}', 'e') => 'ê',
        ('^' | '\u{02C6}', 'i') => 'î',
        ('^' | '\u{02C6}', 'o') => 'ô',
        ('^' | '\u{02C6}', 'u') => 'û',
        ('^' | '\u{02C6}', 'c') => 'ĉ',
        ('^' | '\u{02C6}', 'g') => 'ĝ',
        ('^' | '\u{02C6}', 'h') => 'ĥ',
        ('^' | '\u{02C6}', 'j') => 'ĵ',
        ('^' | '\u{02C6}', 's') => 'ŝ',
        // Tilde: ã õ ñ õ
        ('~' | '\u{02DC}', 'a') => 'ã',
        ('~' | '\u{02DC}', 'n') => 'ñ',
        ('~' | '\u{02DC}', 'o') => 'õ',
        ('~' | '\u{02DC}', 'i') => 'ĩ',
        ('~' | '\u{02DC}', 'u') => 'ũ',
        // Diaeresis: ä ë ï ö ü ÿ
        ('"' | '\u{00A8}', 'a') => 'ä',
        ('"' | '\u{00A8}', 'e') => 'ë',
        ('"' | '\u{00A8}', 'i') => 'ï',
        ('"' | '\u{00A8}', 'o') => 'ö',
        ('"' | '\u{00A8}', 'u') => 'ü',
        ('"' | '\u{00A8}', 'y') => 'ÿ',
        // Ring above: å ů
        ('°' | '\u{02DA}', 'a') => 'å',
        ('°' | '\u{02DA}', 'u') => 'ů',
        ('°' | '\u{02DA}', 'o') => 'ő',
        // Cedilla: ç ş ţ ģ ĺ ķ ļ ņ
        ('¸', 'c') => 'ç',
        ('¸', 's') => 'ş',
        ('¸', 't') => 'ţ',
        ('¸', 'g') => 'ģ',
        ('¸', 'l') => 'ļ',
        ('¸', 'n') => 'ņ',
        ('¸', 'k') => 'ķ',
        // Caron: č ď ě ň ř š ť ž
        ('ˇ', 'c') => 'č',
        ('ˇ', 'd') => 'ď',
        ('ˇ', 'e') => 'ě',
        ('ˇ', 'n') => 'ň',
        ('ˇ', 'r') => 'ř',
        ('ˇ', 's') => 'š',
        ('ˇ', 't') => 'ť',
        ('ˇ', 'z') => 'ž',
        ('ˇ', 'l') => 'ľ',
        // Breve: ă ĕ ĭ ŏ ŭ
        ('˘', 'a') => 'ă',
        ('˘', 'e') => 'ĕ',
        ('˘', 'i') => 'ĭ',
        ('˘', 'o') => 'ŏ',
        ('˘', 'u') => 'ŭ',
        ('˘', 'g') => 'ğ',
        // Double acute: ő ű
        ('˝', 'o') => 'ő',
        ('˝', 'u') => 'ű',
        // Macron: ā ē ī ō ū
        ('¯' | '\u{02C4}', 'a') => 'ā',
        ('¯' | '\u{02C4}', 'e') => 'ē',
        ('¯' | '\u{02C4}', 'i') => 'ī',
        ('¯' | '\u{02C4}', 'o') => 'ō',
        ('¯' | '\u{02C4}', 'u') => 'ū',
        // Ogonek: ą ę į ų
        ('˛', 'a') => 'ą',
        ('˛', 'e') => 'ę',
        ('˛', 'i') => 'į',
        ('˛', 'u') => 'ų',
        // Dot above: ż ẋ ċ
        ('˙', 'z') => 'ż',
        ('˙', 'x') => 'ẋ',
        ('˙', 'c') => 'ċ',
        _ => return None,
    };
    if next.is_ascii_uppercase() || next.is_uppercase() {
        composed.to_uppercase().next().or(Some(composed))
    } else {
        Some(composed)
    }
}

// ── AltGr shortcut filter ──

/// Whether a shortcut chord must be suppressed because it is
/// AltGr text input.
///
/// `alt_gr_active` is the platform predicate
/// ([`zug_platform::ime::alt_gr_active`]): extended right Alt
/// (`VK_RMENU`, `LLKHF_EXTENDED`) held with any Ctrl. When it is
/// `true` the chord types a character (`@`, `\`, `{`, `[`, `€`,
/// …) and is never a shortcut — even though it looks exactly like
/// `Ctrl+Alt+<key>`.
pub fn should_suppress_shortcut(alt_gr_active: bool) -> bool {
    alt_gr_active
}

/// [`should_suppress_shortcut`] for a full modifier snapshot.
pub fn should_suppress_shortcut_for_modifiers(modifiers: ModifierState) -> bool {
    should_suppress_shortcut(zug_platform::ime::alt_gr_active(modifiers))
}

/// Whether `ch` is a known AltGr output character (diagnostic
/// helper; suppression itself is modifier-based, never char-based).
pub fn is_altgr_output_char(ch: char) -> bool {
    alt_gr_character_output(ch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zug_platform::ime::{GCS_COMPSTR, GCS_RESULTSTR};

    #[test]
    fn new_state_is_idle() {
        let state = ImeInputState::new();
        assert!(!state.is_composing());
        assert!(!state.candidate_open());
        assert_eq!(state.composition_text(), "");
        assert_eq!(state.cursor_utf16(), 0);
        assert_eq!(state.selection(), None);
        assert_eq!(state.pending_dead_char(), None);
        assert_eq!(state.cursor_byte_offset(), 0);
        assert_eq!(state.gate_key(LauncherKey::Escape), KeyGate::HideLauncher);
        assert_eq!(state.gate_key(LauncherKey::Enter), KeyGate::LaunchSelected);
        assert_eq!(
            state.gate_key(LauncherKey::ArrowDown),
            KeyGate::MoveSelection
        );
        assert_eq!(state.gate_key(LauncherKey::Other), KeyGate::TextInput);
    }

    #[test]
    fn composition_update_clamps_cursor_and_selection() {
        let mut state = ImeInputState::new();
        state.start_composition();
        assert!(state.is_composing());
        assert!(state.candidate_open());
        state.update_composition("你好", 2);
        assert_eq!(state.composition_text(), "你好");
        assert_eq!(state.cursor_utf16(), 2);
        assert_eq!(state.cursor_byte_offset(), 6);
        // Past-the-end clamps to the text length; inside a surrogate
        // pair snaps back.
        state.update_composition("a😀b", 99);
        assert_eq!(state.cursor_utf16(), 4);
        state.update_composition("a😀b", 2);
        assert_eq!(state.cursor_utf16(), 1);
        // Selection round-trips through the UTF-16 offsets.
        state.update_composition_with_selection(
            "你好世界",
            3,
            Some(CompositionSelection {
                anchor_utf16: 1,
                cursor_utf16: 3,
            }),
        );
        let sel = state.selection().expect("selection");
        assert!(!sel.is_collapsed());
        assert_eq!(sel.range_utf16(), (1, 3));
        assert_eq!(sel.selected_text("你好世界"), Some("好世".to_owned()));
        assert_eq!(CompositionSelection::collapsed(2).range_utf16(), (2, 2));
        assert!(CompositionSelection::collapsed(2).is_collapsed());
        assert_eq!(
            CompositionSelection::collapsed(2).selected_text("你好"),
            None
        );
    }

    #[test]
    fn commit_returns_preedit_and_ends_composition() {
        let mut state = ImeInputState::new();
        assert_eq!(state.commit(), "");
        state.start_composition();
        state.update_composition("你", 1);
        assert_eq!(state.commit(), "你");
        assert!(!state.is_composing());
        assert_eq!(state.composition_text(), "");
        assert_eq!(state.cursor_utf16(), 0);
        // After commit the keys are launcher keys again.
        assert_eq!(state.gate_key(LauncherKey::Escape), KeyGate::HideLauncher);
    }

    #[test]
    fn cancel_discards_preedit_and_keeps_launcher_open() {
        let mut state = ImeInputState::new();
        state.start_composition();
        state.update_composition("ni", 2);
        state.cancel();
        assert!(!state.is_composing());
        assert_eq!(state.composition_text(), "");
        assert_eq!(state.gate_key(LauncherKey::Escape), KeyGate::HideLauncher);
    }

    #[test]
    fn escape_inside_composition_cancels_instead_of_hiding() {
        let mut state = ImeInputState::new();
        state.start_composition();
        state.update_composition("hao", 3);
        // Pure check first: Escape gates to a cancel, not a hide.
        assert_eq!(
            state.gate_key(LauncherKey::Escape),
            KeyGate::CancelComposition
        );
        assert!(state.is_composing(), "gate_key must not mutate");
        // Stateful: Escape cancels the composition, launcher stays.
        assert_eq!(
            state.handle_key(LauncherKey::Escape),
            KeyGate::CancelComposition
        );
        assert!(!state.is_composing());
        assert_eq!(state.composition_text(), "");
        // Second Escape now hides.
        assert_eq!(state.handle_key(LauncherKey::Escape), KeyGate::HideLauncher);
    }

    #[test]
    fn enter_inside_composition_commits_instead_of_launching() {
        let mut state = ImeInputState::new();
        state.start_composition();
        state.update_composition("你好", 2);
        assert_eq!(
            state.gate_key(LauncherKey::Enter),
            KeyGate::CommitComposition
        );
        assert_eq!(
            state.handle_key(LauncherKey::Enter),
            KeyGate::CommitComposition
        );
        assert!(!state.is_composing());
        // After commit Enter is a launch again.
        assert_eq!(state.gate_key(LauncherKey::Enter), KeyGate::LaunchSelected);
    }

    #[test]
    fn arrows_navigate_candidates_not_launcher_selection() {
        let mut state = ImeInputState::new();
        state.start_composition();
        for key in [
            LauncherKey::ArrowDown,
            LauncherKey::ArrowUp,
            LauncherKey::Tab,
            LauncherKey::ShiftTab,
        ] {
            assert_eq!(state.gate_key(key), KeyGate::CandidateNavigation);
        }
        state.cancel();
        for key in [
            LauncherKey::ArrowDown,
            LauncherKey::ArrowUp,
            LauncherKey::Tab,
            LauncherKey::ShiftTab,
        ] {
            assert_eq!(state.gate_key(key), KeyGate::MoveSelection);
        }
        assert_eq!(
            state.handle_key(LauncherKey::ArrowDown),
            KeyGate::MoveSelection
        );
    }

    #[test]
    fn backspace_edits_preedit_only_while_composing() {
        let mut state = ImeInputState::new();
        state.start_composition();
        assert_eq!(state.gate_key(LauncherKey::Backspace), KeyGate::EditPreedit);
        state.cancel();
        assert_eq!(state.gate_key(LauncherKey::Backspace), KeyGate::TextInput);
    }

    #[test]
    fn dead_keys_compose_accents() {
        assert_eq!(compose_dead_key('´', 'e'), Some('é'));
        assert_eq!(compose_dead_key('`', 'a'), Some('à'));
        assert_eq!(compose_dead_key('^', 'o'), Some('ô'));
        assert_eq!(compose_dead_key('~', 'n'), Some('ñ'));
        assert_eq!(compose_dead_key('"', 'u'), Some('ü'));
        assert_eq!(compose_dead_key('¸', 'c'), Some('ç'));
        assert_eq!(compose_dead_key('ˇ', 'z'), Some('ž'));
        assert_eq!(compose_dead_key('°', 'a'), Some('å'));
        // Non-combinable pairs do not compose.
        assert_eq!(compose_dead_key('´', 'q'), None);
        assert!(is_dead_char('´'));
        assert!(is_dead_char('~'));
        assert!(!is_dead_char('e'));
        // State: park, complete, and the pending char clears.
        let mut state = ImeInputState::new();
        state.handle_dead_char('´');
        assert_eq!(state.pending_dead_char(), Some('´'));
        assert_eq!(state.handle_char('e'), "é");
        assert_eq!(state.pending_dead_char(), None);
        // Non-combinable emits the dead char on its own.
        state.handle_dead_char('´');
        assert_eq!(state.handle_char('q'), "´q");
        // Without a pending dead char the char passes through.
        assert_eq!(state.handle_char('a'), "a");
        // Cancel clears a pending dead char too.
        state.handle_dead_char('~');
        state.cancel();
        assert_eq!(state.pending_dead_char(), None);
    }

    #[test]
    fn altgr_never_dispatches_a_shortcut() {
        assert!(should_suppress_shortcut(true));
        assert!(!should_suppress_shortcut(false));
        let altgr = ModifierState {
            left_ctrl: true,
            right_alt: true,
            right_alt_extended: true,
            ..ModifierState::default()
        };
        assert!(should_suppress_shortcut_for_modifiers(altgr));
        let plain = ModifierState {
            left_ctrl: true,
            left_alt: true,
            ..ModifierState::default()
        };
        assert!(!should_suppress_shortcut_for_modifiers(plain));
        // Diagnostic char check mirrors the platform table.
        assert!(is_altgr_output_char('@'));
        assert!(is_altgr_output_char('{'));
        assert!(is_altgr_output_char('€'));
        assert!(!is_altgr_output_char('a'));
    }

    #[test]
    fn composition_updates_with_result_and_cancellation() {
        let mut state = ImeInputState::new();
        state.start_composition();
        // CompSTR only: preedit updates, nothing committed.
        let committed = state.apply_composition_update(GCS_COMPSTR, Some("ni"), None, 2);
        assert_eq!(committed, None);
        assert!(state.is_composing());
        assert_eq!(state.composition_text(), "ni");
        // RESULTSTR: committed text returned, composition ends.
        let committed = state.apply_composition_update(GCS_RESULTSTR, Some("你"), Some("你"), 1);
        assert_eq!(committed, Some("你".to_owned()));
        assert!(!state.is_composing());
        // Cancellation (lParam == 0): preedit discarded, no commit.
        state.start_composition();
        state.update_composition("hao", 3);
        let committed = state.apply_composition_update(0, None, None, 0);
        assert_eq!(committed, None);
        assert!(!state.is_composing());
        assert_eq!(state.composition_text(), "");
        // ENDCOMPOSITION alias discards too.
        state.start_composition();
        state.update_composition("x", 1);
        state.end_composition();
        assert!(!state.is_composing());
    }

    #[test]
    fn cjk_composition_with_cursor_and_emoji_round_trip() {
        let mut state = ImeInputState::new();
        assert_eq!(text_utf16_len("你好"), 2);
        assert_eq!(text_utf16_len("a😀b"), 4);
        state.start_composition();
        state.update_composition("ni", 2);
        state.update_composition("你", 1);
        assert_eq!(state.composition_text(), "你");
        assert_eq!(state.cursor_byte_offset(), 3);
        assert_eq!(state.commit(), "你");
        assert!(!state.is_composing());
    }

    #[test]
    fn platform_event_alias_and_key_aliases() {
        let event = PlatformImeEvent::Char(0x41);
        assert_eq!(event.code_unit(), Some(0x41));
        let key: ImeKey = LauncherKey::Escape;
        let action: KeyAction = KeyGate::HideLauncher;
        assert_eq!(action, KeyGate::HideLauncher);
        let mut state = ImeInputState::new();
        state.start_composition();
        assert_eq!(state.handle_key(key), KeyGate::CancelComposition);
    }
}
