//! CORE-17 — IME / TSF composition, dead-key and AltGr classification.
//!
//! Three layers live here, deliberately separable like [`crate::hotkey`]
//! and [`crate::focus`]:
//!
//! 1. **Message classification** ([`ImeEvent`], [`classify_message`],
//!    [`CompositionUpdate`]): the raw Win32 message numbers for the
//!    IMM32 composition protocol are mirrored as constants
//!    ([`WM_IME_STARTCOMPOSITION`], [`WM_IME_COMPOSITION`],
//!    [`WM_IME_ENDCOMPOSITION`], [`WM_DEADCHAR`], [`WM_CHAR`]) so the
//!    mapping can be unit-tested on every host without a window. No
//!    Win32, no threads. The `GCS_*` bit values from `imm.h` are
//!    mirrored too ([`GCS_COMPSTR`], [`GCS_RESULTSTR`], and friends):
//!    on `WM_IME_COMPOSITION` the `lParam` is a bitmask of which parts
//!    of the composition string changed, and the parts are retrieved
//!    with `ImmGetCompositionStringW`. Flags are tested independently
//!    with `&`, never with a chain of `else if`, because one message
//!    can carry `GCS_COMPSTR` and `GCS_RESULTSTR` together. An
//!    `lParam` of exactly zero means cancellation: the composition
//!    text being drawn is removed, not committed.
//! 2. **AltGr guard** ([`alt_gr_active`], [`is_altgr_chord`],
//!    [`alt_gr_character_output`], [`ALT_GR_OUTPUT_CHARS`]): on
//!    European layouts the AltGr key is `VK_RMENU` (right Alt, an
//!    extended key) and the layout synthesises a fake `VK_LCONTROL`
//!    down, so the character `@`, `\`, `{`, `}` or `[` arrives as a
//!    `Ctrl+Alt+<key>` chord. Shortcut dispatch must never swallow an
//!    AltGr character chord as a real `Ctrl+Alt+<key>` shortcut.
//!    The predicate is exactly the one [`crate::hotkey`] already
//!    uses in its state machine: extended right Alt *with* any Ctrl
//!    held. Plain right Alt without Ctrl — extended or not — is
//!    ordinary Alt, and left Alt + Ctrl is a distinct `Ctrl+Alt`
//!    chord, not AltGr.
//! 3. **UTF-16 decoding** ([`WCharDecoder`], [`combine_surrogates`],
//!    [`decode_utf16`]): `WM_CHAR` delivers one UTF-16 code unit per
//!    message (the low word of `wParam`). Characters outside the BMP
//!    (emoji, some CJK extensions) arrive as a high-surrogate
//!    `WM_CHAR` immediately followed by a low-surrogate `WM_CHAR`;
//!    the two must be combined and a lone surrogate must never be
//!    rendered or used as a cursor position.
//!
//! **TSF note.** The feature spec names the Windows API as
//! "TSF / IMM32 (GPUI handles)": GPUI owns the Text Services
//! Framework text sink and the IMM32 composition-string retrieval
//! (`ImmGetCompositionStringW`) on its window. This module never
//! calls either — the `windows` features in `Cargo.toml` carry no
//! `Win32_UI_Input_Ime` binding and no new dependency is needed
//! for classification. What Zug owns is the *policy* over the
//! classified stream (see `zug-app`'s `ime` module): preedit text,
//! `Escape`/`Enter`/`Down` gating while a candidate window is open,
//! and the guarantee that an AltGr chord can never fire the
//! launcher shortcut.
//!
//! **Lab mode.** Lab windows are created with `WS_EX_NOACTIVATE`
//! and never gain focus, so no `WM_IME_*`/`WM_CHAR` message ever
//! fires in lab mode (AGENTS.md §2.2). The lab scenario
//! (`lab/scenarios/core-17.toml`) therefore proves the shell side
//! — a Unicode/CJK query through the pipe stays lint-clean and
//! within budget — while the classification, AltGr and surrogate
//! rules below are proved by the unit tests in this module.

// ── Win32 message constants (mirrors `windows::Win32::UI::WindowsAndMessaging`) ──
//
// Kept available on every host so tests can assert on the bit
// patterns, exactly like `crate::hotkey` mirrors the virtual-key
// codes and `crate::focus` mirrors `WM_ACTIVATE`.

/// `WM_CHAR`: a character was translated (`wParam` low word is one
/// UTF-16 code unit; see [`WCharDecoder`]).
pub const WM_CHAR: u32 = 0x0102;
/// `WM_DEADCHAR`: a dead key was pressed (`wParam` low word is the
/// dead character; `lParam` carries the modifier state).
pub const WM_DEADCHAR: u32 = 0x0103;
/// `WM_IME_STARTCOMPOSITION`: an IME composition started.
pub const WM_IME_STARTCOMPOSITION: u32 = 0x010D;
/// `WM_IME_ENDCOMPOSITION`: an IME composition ended.
pub const WM_IME_ENDCOMPOSITION: u32 = 0x010E;
/// `WM_IME_COMPOSITION`: the composition string changed (`lParam`
/// is a [`CompositionUpdate`] bitmask).
pub const WM_IME_COMPOSITION: u32 = 0x010F;

// ── GCS_* composition-string indices (mirrors `imm.h`) ──
//
// The same constants serve two roles: the `dwIndex` argument of
// `ImmGetCompositionStringW`, and the bitmask in the `lParam` of
// `WM_IME_COMPOSITION` saying which parts changed.

/// `GCS_COMPREADSTR`: reading string of the current composition.
pub const GCS_COMPREADSTR: u32 = 0x0001;
/// `GCS_COMPREADATTR`: attributes of the composition reading string.
pub const GCS_COMPREADATTR: u32 = 0x0002;
/// `GCS_COMPREADCLAUSE`: clause information for the reading string.
pub const GCS_COMPREADCLAUSE: u32 = 0x0004;
/// `GCS_COMPSTR`: current composition (preedit) string.
pub const GCS_COMPSTR: u32 = 0x0008;
/// `GCS_COMPATTR`: attributes of the composition string.
pub const GCS_COMPATTR: u32 = 0x0010;
/// `GCS_COMPCLAUSE`: clause information for the composition string.
pub const GCS_COMPCLAUSE: u32 = 0x0020;
/// `GCS_CURSORPOS`: cursor position in the composition string.
pub const GCS_CURSORPOS: u32 = 0x0080;
/// `GCS_DELTASTART`: starting position of changes.
pub const GCS_DELTASTART: u32 = 0x0100;
/// `GCS_RESULTREADSTR`: reading string of the composition result.
pub const GCS_RESULTREADSTR: u32 = 0x0200;
/// `GCS_RESULTREADCLAUSE`: clause information for the result reading string.
pub const GCS_RESULTREADCLAUSE: u32 = 0x0400;
/// `GCS_RESULTSTR`: finalized (committed) composition result string.
pub const GCS_RESULTSTR: u32 = 0x0800;
/// `GCS_RESULTCLAUSE`: clause information for the result string.
pub const GCS_RESULTCLAUSE: u32 = 0x1000;

// ── Composition update ──

/// The `lParam` bitmask of a [`WM_IME_COMPOSITION`] message.
///
/// Each flag is tested independently with `&`: a message may carry
/// `GCS_COMPSTR` and `GCS_RESULTSTR` (and cursor position) at once.
/// `lParam == 0` is a cancellation signal, not an empty update.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CompositionUpdate {
    /// Raw `lParam` bitmask.
    pub flags: u32,
}

impl CompositionUpdate {
    /// Decodes a `WM_IME_COMPOSITION` `lParam`.
    pub fn from_lparam(lparam: usize) -> Self {
        Self {
            flags: lparam as u32,
        }
    }

    /// `true` when the preedit string changed ([`GCS_COMPSTR`]).
    pub fn has_compstr(self) -> bool {
        self.flags & GCS_COMPSTR != 0
    }

    /// `true` when a finalized result string is available
    /// ([`GCS_RESULTSTR`]) — the text to commit.
    pub fn has_resultstr(self) -> bool {
        self.flags & GCS_RESULTSTR != 0
    }

    /// `true` when the preedit cursor position changed
    /// ([`GCS_CURSORPOS`]).
    pub fn has_cursorpos(self) -> bool {
        self.flags & GCS_CURSORPOS != 0
    }

    /// `true` when any reading-string part changed
    /// (`GCS_COMPREADSTR` / `GCS_RESULTREADSTR`).
    pub fn has_reading_string(self) -> bool {
        self.flags & (GCS_COMPREADSTR | GCS_RESULTREADSTR) != 0
    }

    /// `true` when the attributes part changed
    /// (`GCS_COMPATTR` / `GCS_COMPREADATTR`).
    pub fn has_attributes(self) -> bool {
        self.flags & (GCS_COMPATTR | GCS_COMPREADATTR) != 0
    }

    /// `true` when any clause part changed (`GCS_COMPCLAUSE`,
    /// `GCS_COMPREADCLAUSE`, `GCS_RESULTCLAUSE`).
    pub fn has_clause(self) -> bool {
        self.flags & (GCS_COMPCLAUSE | GCS_COMPREADCLAUSE | GCS_RESULTCLAUSE) != 0
    }

    /// `true` when this is a cancellation (`lParam == 0`): the
    /// preedit being drawn is discarded. This is the `Escape`-path
    /// signal — never a commit.
    pub fn is_cancellation(self) -> bool {
        self.flags == 0
    }
}

// ── Classified IME events ──

/// One classified window message from the IME protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImeEvent {
    /// [`WM_IME_STARTCOMPOSITION`]: begin a preedit.
    StartComposition,
    /// [`WM_IME_ENDCOMPOSITION`]: the composition ended.
    EndComposition,
    /// [`WM_IME_COMPOSITION`]: the preedit changed; see the update.
    Composition(CompositionUpdate),
    /// [`WM_DEADCHAR`]: a dead key; carries the dead character
    /// (the `wParam` low word as a UTF-16 code unit).
    DeadChar(u16),
    /// [`WM_CHAR`]: a character; carries one UTF-16 code unit (the
    /// `wParam` low word). Decode with [`WCharDecoder`] when the
    /// unit may be half of a surrogate pair.
    Char(u16),
    /// Any other message: no IME content.
    Ignored,
}

impl ImeEvent {
    /// `true` for the three composition-protocol messages.
    pub fn is_composition(self) -> bool {
        matches!(
            self,
            Self::StartComposition | Self::EndComposition | Self::Composition(_)
        )
    }

    /// `true` for a [`ImeEvent::Composition`] that is a cancellation
    /// (`lParam == 0`).
    pub fn is_cancellation(self) -> bool {
        matches!(
            self,
            Self::Composition(update) if update.is_cancellation()
        )
    }

    /// `true` when the event carries a dead character.
    pub fn is_dead_char(self) -> bool {
        matches!(self, Self::DeadChar(_))
    }

    /// The carried code unit for [`ImeEvent::DeadChar`] /
    /// [`ImeEvent::Char`], or `None` for the rest.
    pub fn code_unit(self) -> Option<u16> {
        match self {
            Self::DeadChar(unit) | Self::Char(unit) => Some(unit),
            _ => None,
        }
    }
}

/// Classifies one raw Win32 message as an [`ImeEvent`].
///
/// `wparam` is read as a low word capped to `u16` for the two
/// character messages (high bits carry unrelated state); `lparam`
/// is the composition-update bitmask for [`WM_IME_COMPOSITION`].
/// Messages outside the IME protocol yield [`ImeEvent::Ignored`].
pub fn classify_message(msg: u32, wparam: usize, lparam: usize) -> ImeEvent {
    match msg {
        WM_IME_STARTCOMPOSITION => ImeEvent::StartComposition,
        WM_IME_ENDCOMPOSITION => ImeEvent::EndComposition,
        WM_IME_COMPOSITION => ImeEvent::Composition(CompositionUpdate::from_lparam(lparam)),
        WM_DEADCHAR => ImeEvent::DeadChar((wparam & 0xFFFF) as u16),
        WM_CHAR => ImeEvent::Char((wparam & 0xFFFF) as u16),
        _ => ImeEvent::Ignored,
    }
}

/// Whether `msg` is one of the three composition-protocol messages.
pub fn is_composition_message(msg: u32) -> bool {
    matches!(
        msg,
        WM_IME_STARTCOMPOSITION | WM_IME_ENDCOMPOSITION | WM_IME_COMPOSITION
    )
}

/// Whether `msg` carries a character ([`WM_CHAR`]/[`WM_DEADCHAR`]).
pub fn is_character_message(msg: u32) -> bool {
    matches!(msg, WM_CHAR | WM_DEADCHAR)
}

/// The low word of a character message's `wParam` as a UTF-16 code unit.
pub fn character_code_unit(wparam: usize) -> u16 {
    (wparam & 0xFFFF) as u16
}

// ── AltGr guard ──

/// Virtual-key codes the AltGr pattern is built from, re-exported
/// from [`crate::hotkey`] so the values here and there can never
/// drift apart.
pub use crate::hotkey::{VK_CONTROL, VK_LCONTROL, VK_MENU, VK_RMENU};

/// Characters European layouts produce through AltGr on common
/// physical keys: `@` (AltGr+Q on German layouts), `\` (AltGr+ß on
/// German layouts), `{` (AltGr+7), `}` (AltGr+0), `[` (AltGr+8),
/// `]` (AltGr+9), `^` (AltGr+6), `` ` ``/`~` (AltGr+`/`+`), `€`
/// (AltGr+E on French layouts) and `|` (AltGr+7). Whether a given
/// physical key yields one of these depends on the active layout —
/// the chord *pattern* ([`is_altgr_chord`]) is what suppresses the
/// shortcut, not the output character.
pub const ALT_GR_OUTPUT_CHARS: &[char] = &['@', '\\', '{', '}', '[', ']', '^', '`', '~', '€', '|'];

/// Whether `ch` is one of the known AltGr output characters
/// ([`ALT_GR_OUTPUT_CHARS`]).
pub fn alt_gr_character_output(ch: char) -> bool {
    ALT_GR_OUTPUT_CHARS.contains(&ch)
}

/// AltGr for a modifier snapshot: extended right Alt *with* any
/// Ctrl held.
///
/// This is the one predicate both the launcher hotkey state machine
/// ([`crate::hotkey::ModifierState::alt_gr_active`]) and this
/// module share. Right Alt without Ctrl — extended or not — is
/// ordinary Alt. Left Alt + Ctrl is a distinct `Ctrl+Alt` chord,
/// not AltGr.
pub fn alt_gr_active(modifiers: crate::hotkey::ModifierState) -> bool {
    modifiers.alt_gr_active()
}

/// AltGr for partial modifier state (when only the two AltGr-defining
/// keys are known): `ctrl_held` is the any-Ctrl state and
/// `right_alt_extended` says the held right Alt arrived as an
/// extended key (`LLKHF_EXTENDED`, `VK_RMENU`).
pub fn is_altgr_chord(ctrl_held: bool, right_alt_extended: bool) -> bool {
    ctrl_held && right_alt_extended
}

/// Whether a shortcut chord must be suppressed because it is really
/// an AltGr character input: right Alt (extended) held with Ctrl,
/// on any non-modifier key.
///
/// This is the function shortcut dispatch calls before matching a
/// `Ctrl+Alt+<key>` chord: when it returns `true` the chord is text
/// input, not a shortcut. The character key itself (`vk`) is
/// excluded only when it *is* one of the two AltGr modifiers — the
/// modifier transitions themselves are never shortcuts either way.
pub fn suppress_shortcut_for_altgr(modifiers: crate::hotkey::ModifierState, vk: u32) -> bool {
    if vk == VK_RMENU || vk == VK_LCONTROL || vk == VK_CONTROL || vk == VK_MENU {
        return false;
    }
    alt_gr_active(modifiers)
}

/// Whether `vk` is one of the AltGr modifier keys (`VK_RMENU` /
/// `VK_LCONTROL` / generic `VK_MENU` / `VK_CONTROL`).
pub fn is_altgr_modifier(vk: u32) -> bool {
    matches!(vk, VK_RMENU | VK_LCONTROL | VK_MENU | VK_CONTROL)
}

// ── UTF-16 / surrogate decoding ──

/// `true` when `unit` is a high (lead) surrogate (`0xD800..0xDC00`).
pub fn is_high_surrogate(unit: u16) -> bool {
    (0xD800..0xDC00).contains(&u32::from(unit))
}

/// `true` when `unit` is a low (trail) surrogate (`0xDC00..0xE000`).
pub fn is_low_surrogate(unit: u16) -> bool {
    (0xDC00..0xE000).contains(&u32::from(unit))
}

/// `true` when `unit` is either half of a surrogate pair.
pub fn is_surrogate(unit: u16) -> bool {
    is_high_surrogate(unit) || is_low_surrogate(unit)
}

/// Combines a high + low surrogate pair into one character.
///
/// Returns `None` when either unit is not the required half, so a
/// lone surrogate never produces a char.
pub fn combine_surrogates(high: u16, low: u16) -> Option<char> {
    if !is_high_surrogate(high) || !is_low_surrogate(low) {
        return None;
    }
    let high = u32::from(high) - 0xD800;
    let low = u32::from(low) - 0xDC00;
    char::from_u32(0x1_0000 + ((high << 10) | low))
}

/// Decodes one UTF-16 code unit that must stand alone (BMP char).
/// Returns `None` for either surrogate half.
pub fn char_from_unit(unit: u16) -> Option<char> {
    if is_surrogate(unit) {
        None
    } else {
        char::from_u32(u32::from(unit))
    }
}

/// Decodes a slice of UTF-16 code units into a `String`,
/// combining surrogate pairs and replacing lone surrogates with
/// U+FFFD (the same lossy rule as [`String::from_utf16_lossy`]).
pub fn decode_utf16(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// Length of `text` in UTF-16 code units (the `cursor_utf16`
/// convention: BMP chars count 1, astral chars count 2).
pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The byte offset in `text` for a UTF-16 position, snapped so it
/// never falls inside a surrogate pair (a position inside a pair
/// moves to the pair's start).
///
/// Positions past the end clamp to `text.len()`.
pub fn byte_offset_for_utf16(text: &str, utf16_pos: usize) -> usize {
    let mut units = 0_usize;
    for (byte, _) in text.char_indices() {
        if units >= utf16_pos {
            return byte;
        }
        let ch = text[byte..].chars().next().expect("char boundary");
        let width = ch.len_utf16();
        if units + width > utf16_pos {
            return byte;
        }
        units += width;
    }
    text.len()
}

/// Clamps a UTF-16 cursor position on `text` to a surrogates-safe
/// boundary: at most the text length, never inside a pair.
pub fn clamp_cursor_utf16(text: &str, utf16_pos: usize) -> usize {
    let mut units = 0_usize;
    let mut last_safe = 0_usize;
    for ch in text.chars() {
        let width = ch.len_utf16();
        if units + width > utf16_pos {
            return last_safe;
        }
        units += width;
        last_safe = units;
    }
    last_safe
}

/// One outcome of feeding a UTF-16 code unit to [`WCharDecoder`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodedUnit {
    /// A complete character (BMP single unit or a combined pair).
    Char(char),
    /// A high surrogate arrived; the low half is still to come.
    NeedLowSurrogate,
    /// A lone surrogate (or a low surrogate with no preceding
    /// high) was dropped; feed the next unit.
    Invalid,
}

/// Incremental `WM_CHAR` decoder: buffers a high surrogate across
/// two consecutive messages until its low half arrives.
///
/// Feed every [`ImeEvent::Char`] code unit through [`Self::push`]
/// in order. CJK and accented Latin arrive as single units;
/// emoji and other astral characters arrive as a pair.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WCharDecoder {
    pending_high: Option<u16>,
}

impl WCharDecoder {
    /// A decoder with nothing buffered.
    pub fn new() -> Self {
        Self { pending_high: None }
    }

    /// Feeds one `WM_CHAR` code unit; see [`DecodedUnit`].
    pub fn push(&mut self, unit: u16) -> DecodedUnit {
        if let Some(high) = self.pending_high {
            if is_low_surrogate(unit) {
                self.pending_high = None;
                match combine_surrogates(high, unit) {
                    Some(ch) => return DecodedUnit::Char(ch),
                    None => return DecodedUnit::Invalid,
                }
            }
            // The pending high never got its low half: drop it and
            // re-feed the current unit as a fresh unit.
            self.pending_high = None;
            if is_high_surrogate(unit) {
                self.pending_high = Some(unit);
                return DecodedUnit::NeedLowSurrogate;
            }
            return match char_from_unit(unit) {
                Some(ch) => DecodedUnit::Char(ch),
                None => DecodedUnit::Invalid,
            };
        }
        if is_high_surrogate(unit) {
            self.pending_high = Some(unit);
            return DecodedUnit::NeedLowSurrogate;
        }
        match char_from_unit(unit) {
            Some(ch) => DecodedUnit::Char(ch),
            None => DecodedUnit::Invalid,
        }
    }

    /// The buffered high surrogate (if any), without flushing it.
    pub fn pending_high(&self) -> Option<u16> {
        self.pending_high
    }

    /// Whether a high surrogate is waiting for its low half.
    pub fn is_waiting(&self) -> bool {
        self.pending_high.is_some()
    }

    /// Discards any buffered high surrogate (e.g. on `Escape`).
    pub fn clear(&mut self) {
        self.pending_high = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkey::{KeyEvent, ModifierState};

    fn modifiers_with(ctrl: bool, rmenu_extended: bool) -> ModifierState {
        ModifierState {
            left_ctrl: ctrl,
            right_alt: rmenu_extended,
            right_alt_extended: rmenu_extended,
            ..ModifierState::default()
        }
    }

    #[test]
    fn constants_match_win32() {
        assert_eq!(WM_CHAR, 0x0102);
        assert_eq!(WM_DEADCHAR, 0x0103);
        assert_eq!(WM_IME_STARTCOMPOSITION, 0x010D);
        assert_eq!(WM_IME_ENDCOMPOSITION, 0x010E);
        assert_eq!(WM_IME_COMPOSITION, 0x010F);
        // Composition-index values from imm.h.
        assert_eq!(GCS_COMPREADSTR, 0x0001);
        assert_eq!(GCS_COMPREADATTR, 0x0002);
        assert_eq!(GCS_COMPREADCLAUSE, 0x0004);
        assert_eq!(GCS_COMPSTR, 0x0008);
        assert_eq!(GCS_COMPATTR, 0x0010);
        assert_eq!(GCS_COMPCLAUSE, 0x0020);
        assert_eq!(GCS_CURSORPOS, 0x0080);
        assert_eq!(GCS_DELTASTART, 0x0100);
        assert_eq!(GCS_RESULTREADSTR, 0x0200);
        assert_eq!(GCS_RESULTREADCLAUSE, 0x0400);
        assert_eq!(GCS_RESULTSTR, 0x0800);
        assert_eq!(GCS_RESULTCLAUSE, 0x1000);
        assert_eq!(crate::hotkey::VK_RMENU, VK_RMENU);
        assert_eq!(crate::hotkey::VK_LCONTROL, VK_LCONTROL);
    }

    #[test]
    fn classify_maps_every_ime_message() {
        assert_eq!(
            classify_message(WM_IME_STARTCOMPOSITION, 0, 0),
            ImeEvent::StartComposition
        );
        assert_eq!(
            classify_message(WM_IME_ENDCOMPOSITION, 0, 0),
            ImeEvent::EndComposition
        );
        assert_eq!(
            classify_message(WM_IME_COMPOSITION, 0, GCS_COMPSTR as usize),
            ImeEvent::Composition(CompositionUpdate { flags: GCS_COMPSTR })
        );
        assert_eq!(
            classify_message(WM_DEADCHAR, 0x00B4, 0),
            ImeEvent::DeadChar(0x00B4)
        );
        assert_eq!(classify_message(WM_CHAR, 0x0041, 0), ImeEvent::Char(0x0041));
        assert!(classify_message(WM_IME_STARTCOMPOSITION, 0, 0).is_composition());
        assert!(classify_message(WM_IME_ENDCOMPOSITION, 0, 0).is_composition());
        assert!(classify_message(WM_IME_COMPOSITION, 0, 0).is_composition());
        assert!(!classify_message(WM_CHAR, 0x41, 0).is_composition());
        assert_eq!(
            classify_message(WM_DEADCHAR, 0xB4, 0).code_unit(),
            Some(0xB4)
        );
        assert_eq!(classify_message(WM_CHAR, 0x41, 0).code_unit(), Some(0x41));
        assert!(!classify_message(WM_CHAR, 0x41, 0).is_dead_char());
        assert!(classify_message(WM_DEADCHAR, 0xB4, 0).is_dead_char());
    }

    #[test]
    fn classify_ignores_non_ime_messages() {
        // WM_KEYDOWN, WM_ACTIVATE and any other message carry no IME content.
        assert_eq!(classify_message(0x0100, 0x41, 0), ImeEvent::Ignored);
        assert_eq!(
            classify_message(crate::focus::WM_ACTIVATE, 1, 0),
            ImeEvent::Ignored
        );
        assert_eq!(classify_message(0, 0, 0), ImeEvent::Ignored);
        assert_eq!(classify_message(0x02E0, 0, 0), ImeEvent::Ignored);
        assert!(!is_composition_message(WM_CHAR));
        assert!(is_composition_message(WM_IME_COMPOSITION));
        assert!(is_character_message(WM_CHAR));
        assert!(is_character_message(WM_DEADCHAR));
        assert!(!is_character_message(WM_IME_COMPOSITION));
        // High wParam bits never leak into the code unit.
        assert_eq!(character_code_unit(0xFFFF_0041), 0x0041);
        assert_eq!(
            classify_message(WM_CHAR, 0xFFFF_0041, 0),
            ImeEvent::Char(0x0041)
        );
    }

    #[test]
    fn composition_update_tests_each_flag_independently() {
        let update = CompositionUpdate {
            flags: GCS_COMPSTR | GCS_RESULTSTR | GCS_CURSORPOS,
        };
        assert!(update.has_compstr());
        assert!(update.has_resultstr());
        assert!(update.has_cursorpos());
        // Combined flags are not mistaken for equality with one flag.
        assert!(!update.is_cancellation());
        // Each flag alone.
        assert!(CompositionUpdate { flags: GCS_COMPSTR }.has_compstr());
        assert!(CompositionUpdate {
            flags: GCS_RESULTSTR
        }
        .has_resultstr());
        assert!(CompositionUpdate {
            flags: GCS_CURSORPOS
        }
        .has_cursorpos());
        assert!(!CompositionUpdate {
            flags: GCS_RESULTSTR
        }
        .has_compstr());
        assert!(CompositionUpdate {
            flags: GCS_COMPREADSTR
        }
        .has_reading_string());
        assert!(CompositionUpdate {
            flags: GCS_RESULTREADSTR
        }
        .has_reading_string());
        assert!(CompositionUpdate {
            flags: GCS_COMPATTR
        }
        .has_attributes());
        assert!(CompositionUpdate {
            flags: GCS_COMPREADATTR
        }
        .has_attributes());
        assert!(CompositionUpdate {
            flags: GCS_COMPCLAUSE
        }
        .has_clause());
        assert!(CompositionUpdate {
            flags: GCS_RESULTCLAUSE
        }
        .has_clause());
        // Cancellation is exactly zero.
        assert!(CompositionUpdate::from_lparam(0).is_cancellation());
        assert!(CompositionUpdate::default().is_cancellation());
        assert!(classify_message(WM_IME_COMPOSITION, 0, 0).is_cancellation());
        assert!(!classify_message(WM_IME_COMPOSITION, 0, GCS_COMPSTR as usize).is_cancellation());
    }

    #[test]
    fn altgr_needs_extended_rmenu_with_ctrl() {
        // Synthetic AltGr pair: LCONTROL + extended RMENU.
        assert!(alt_gr_active(modifiers_with(true, true)));
        assert!(is_altgr_chord(true, true));
        // Plain right Alt (extended or not) without Ctrl is ordinary Alt.
        assert!(!alt_gr_active(modifiers_with(false, true)));
        assert!(!is_altgr_chord(false, true));
        assert!(!is_altgr_chord(true, false));
        assert!(!alt_gr_active(modifiers_with(true, false)));
        assert!(!alt_gr_active(ModifierState::default()));
    }

    #[test]
    fn left_alt_with_ctrl_is_not_altgr() {
        let m = ModifierState {
            left_ctrl: true,
            left_alt: true,
            ..ModifierState::default()
        };
        assert!(!alt_gr_active(m));
        // Generic Ctrl + RMENU handled through the generic flags too.
        let g = ModifierState {
            generic_ctrl: true,
            right_alt: true,
            right_alt_extended: true,
            ..ModifierState::default()
        };
        assert!(alt_gr_active(g));
    }

    #[test]
    fn suppress_shortcut_only_for_character_chords() {
        let altgr = modifiers_with(true, true);
        // A character key (Q = AltGr+Q for @ on German layouts) is suppressed.
        assert!(suppress_shortcut_for_altgr(altgr, 0x51));
        // The modifier transitions themselves are not character chords.
        assert!(!suppress_shortcut_for_altgr(altgr, VK_RMENU));
        assert!(!suppress_shortcut_for_altgr(altgr, VK_LCONTROL));
        assert!(!suppress_shortcut_for_altgr(altgr, VK_MENU));
        assert!(!suppress_shortcut_for_altgr(altgr, VK_CONTROL));
        // Without AltGr, no suppression.
        let plain = modifiers_with(false, true);
        assert!(!suppress_shortcut_for_altgr(plain, 0x51));
        let empty = ModifierState::default();
        assert!(!suppress_shortcut_for_altgr(empty, 0x51));
        assert!(is_altgr_modifier(VK_RMENU));
        assert!(is_altgr_modifier(VK_LCONTROL));
        assert!(!is_altgr_modifier(0x51));
    }

    #[test]
    fn altgr_output_characters_match_euro_layouts() {
        for ch in ['@', '\\', '{', '}', '[', ']', '^', '`', '~', '€', '|'] {
            assert!(
                alt_gr_character_output(ch),
                "{ch:?} must be an AltGr output"
            );
        }
        assert!(!alt_gr_character_output('a'));
        assert!(!alt_gr_character_output('q'));
        assert!(!alt_gr_character_output(' '));
        assert_eq!(ALT_GR_OUTPUT_CHARS.len(), 11);
    }

    #[test]
    fn synthetic_altgr_sequence_suppresses_through_state_machine() {
        // Mirrors the hotkey state machine's AltGr path: synthetic
        // LCONTROL down + extended RMENU down + Q (AltGr+Q => @).
        let mut machine = crate::hotkey::HotkeyStateMachine::launcher();
        assert_eq!(
            machine.feed(KeyEvent::keydown(crate::hotkey::VK_LCONTROL)),
            crate::hotkey::HotkeyOutcome::Ignored
        );
        assert_eq!(
            machine.feed(KeyEvent::keydown_extended(VK_RMENU)),
            crate::hotkey::HotkeyOutcome::Ignored
        );
        assert!(machine.modifiers().alt_gr_active());
        assert!(suppress_shortcut_for_altgr(machine.modifiers(), 0x51));
    }

    #[test]
    fn surrogates_classify_and_combine() {
        assert!(is_high_surrogate(0xD83D));
        assert!(is_high_surrogate(0xD800));
        assert!(!is_high_surrogate(0xDC00));
        assert!(is_low_surrogate(0xDE00));
        assert!(is_low_surrogate(0xDC00));
        assert!(!is_low_surrogate(0xD800));
        assert!(is_surrogate(0xD83D));
        assert!(is_surrogate(0xDE00));
        assert!(!is_surrogate(0x0041));
        assert!(!is_surrogate(0x4E2D));
        // 😀 U+1F600 is D83D DE00.
        assert_eq!(combine_surrogates(0xD83D, 0xDE00), Some('😀'));
        assert_eq!(combine_surrogates(0xD800, 0xDC00), Some('\u{10000}'));
        assert_eq!(combine_surrogates(0xDC00, 0xD800), None);
        assert_eq!(combine_surrogates(0x0041, 0xDE00), None);
        assert_eq!(char_from_unit(0x0041), Some('A'));
        assert_eq!(char_from_unit(0x4E2D), Some('中'));
        assert_eq!(char_from_unit(0xD800), None);
        assert_eq!(char_from_unit(0xDC00), None);
    }

    #[test]
    fn wchar_decoder_buffers_high_across_two_messages() {
        let mut decoder = WCharDecoder::new();
        assert_eq!(decoder.push(0x0041), DecodedUnit::Char('A'));
        assert_eq!(decoder.push(0x4E2D), DecodedUnit::Char('中'));
        assert_eq!(decoder.push(0xD83D), DecodedUnit::NeedLowSurrogate);
        assert!(decoder.is_waiting());
        assert_eq!(decoder.pending_high(), Some(0xD83D));
        assert_eq!(decoder.push(0xDE00), DecodedUnit::Char('😀'));
        assert!(!decoder.is_waiting());
        assert_eq!(decoder.pending_high(), None);
        // A lone high is dropped when a BMP unit follows it.
        assert_eq!(decoder.push(0xD800), DecodedUnit::NeedLowSurrogate);
        assert_eq!(decoder.push(0x0041), DecodedUnit::Char('A'));
        // A lone low is invalid, not a char.
        assert_eq!(decoder.push(0xDC00), DecodedUnit::Invalid);
        decoder.clear();
        assert!(!decoder.is_waiting());
    }

    #[test]
    fn utf16_helpers_count_and_snap() {
        assert_eq!(utf16_len("hello"), 5);
        assert_eq!(utf16_len("你好"), 2);
        assert_eq!(utf16_len("a😀b"), 4);
        assert_eq!(decode_utf16(&[0x4F60, 0x597D]), "你好");
        assert_eq!(decode_utf16(&[0xD83D, 0xDE00]), "😀");
        // Byte offset for a position inside a surrogate pair snaps back.
        assert_eq!(byte_offset_for_utf16("a😀b", 0), 0);
        assert_eq!(byte_offset_for_utf16("a😀b", 1), 1);
        assert_eq!(byte_offset_for_utf16("a😀b", 2), 1);
        assert_eq!(byte_offset_for_utf16("a😀b", 3), 5);
        assert_eq!(byte_offset_for_utf16("a😀b", 4), 6);
        assert_eq!(byte_offset_for_utf16("a😀b", 99), 6);
        // Cursor clamping never lands inside a pair.
        assert_eq!(clamp_cursor_utf16("a😀b", 0), 0);
        assert_eq!(clamp_cursor_utf16("a😀b", 1), 1);
        assert_eq!(clamp_cursor_utf16("a😀b", 2), 1);
        assert_eq!(clamp_cursor_utf16("a😀b", 3), 3);
        assert_eq!(clamp_cursor_utf16("a😀b", 99), 4);
        assert_eq!(clamp_cursor_utf16("", 10), 0);
    }
}
