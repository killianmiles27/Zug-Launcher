//! Keyword-expansion state machine (SNIP-01), pure core.
//!
//! Deterministic machine fed synthetic [`KeyEvent`]s plus the character
//! each key translates to (the Windows hook translates with
//! `ToUnicodeEx` using the foreground thread's layout; tests feed
//! characters directly). Emits [`ExpandOutcome`] — the hook wrapper
//! in [`crate::hook`] turns an [`Expansion`] into Backspace×n +
//! `KEYEVENTF_UNICODE` (short) or a clipboard paste (long).
//!
//! * **Ring buffer**: last `max_keyword_len` characters, so matching
//!   is O(keyword) per keystroke and a held key cannot grow memory.
//! * **Matcher**: hand-rolled Aho-Corasick over the registered
//!   keywords (no new crate per AGENTS.md §2.7); longest suffix match
//!   wins. Case-insensitive; the backspace count is the keyword length
//!   *as typed*.
//! * **Modes**: [`Mode::Immediate`] expands on the completing
//!   keystroke; [`Mode::AfterDelimiter`] expands when a delimiter
//!   follows the keyword, keeping or discarding it.
//! * **Guards**: injected events (`LLKHF_INJECTED`) never touch
//!   state; Ctrl/Alt/Win chords, AltGr (`VK_RMENU`), Escape, focus
//!   changes and disabled apps reset the buffer; password fields
//!   ([`Expander::set_password_field`], from the UIA `IsPassword`
//!   check) never buffer at all.
//! * **Repeats**: OS auto-repeat of a character key is a normal
//!   typed character (holding `a` types `aaaa`); modifier repeats
//!   are no-ops.
//!
//! Never installs a hook: installation lives in [`crate::hook`]
//! behind the lab/dry-run gate (`zug-platform::keyboard_hooks_allowed`).

use std::collections::VecDeque;

// ── Virtual keys & hook flags (mirrors `windows` / `winv.rs`) ──

/// `VK_ESCAPE`.
pub const VK_ESCAPE: u32 = 0x001B;
/// `VK_BACK` (Backspace — an edit, so the buffer drops one char).
pub const VK_BACK: u32 = 0x0008;
/// `VK_TAB`.
pub const VK_TAB: u32 = 0x0009;
/// `VK_RETURN`.
pub const VK_RETURN: u32 = 0x000D;
/// `VK_SHIFT` (generic).
pub const VK_SHIFT: u32 = 0x0010;
/// `VK_CONTROL` (generic).
pub const VK_CONTROL: u32 = 0x0011;
/// `VK_MENU` (generic Alt).
pub const VK_MENU: u32 = 0x0012;
/// `VK_LSHIFT`.
pub const VK_LSHIFT: u32 = 0x00A0;
/// `VK_RSHIFT`.
pub const VK_RSHIFT: u32 = 0x00A1;
/// `VK_LCONTROL`.
pub const VK_LCONTROL: u32 = 0x00A2;
/// `VK_RCONTROL`.
pub const VK_RCONTROL: u32 = 0x00A3;
/// `VK_LMENU` (left Alt).
pub const VK_LMENU: u32 = 0x00A4;
/// `VK_RMENU` (right Alt / AltGr key on many layouts).
pub const VK_RMENU: u32 = 0x00A5;
/// `VK_LWIN`.
pub const VK_LWIN: u32 = 0x005B;
/// `VK_RWIN`.
pub const VK_RWIN: u32 = 0x005C;

/// `LLKHF_EXTENDED` (extended key, e.g. right Alt).
pub const LLKHF_EXTENDED: u32 = 0x0000_0001;
/// `LLKHF_INJECTED` (synthetic event — never triggers an expansion).
pub const LLKHF_INJECTED: u32 = 0x0000_0010;
/// `LLKHF_ALTDOWN`.
pub const LLKHF_ALTDOWN: u32 = 0x0000_0020;
/// `LLKHF_DOWN`.
pub const LLKHF_DOWN: u32 = 0x0000_0040;
/// `LLKHF_UP`.
pub const LLKHF_UP: u32 = 0x0000_0080;

/// Delimiters that end a word in [`Mode::AfterDelimiter`].
pub fn is_delimiter(ch: char) -> bool {
    matches!(
        ch,
        ' ' | '\t'
            | '\n'
            | '\r'
            | '.'
            | ','
            | ';'
            | ':'
            | '!'
            | '?'
            | '('
            | ')'
            | '['
            | ']'
            | '{'
            | '}'
            | '"'
            | '\''
            | '/'
            | '\\'
            | '|'
    )
}

/// Longest keyword the buffer remembers (ring-buffer cap).
pub const MAX_KEYWORD_LEN: usize = 64;

// ── Synthetic key events ──

/// One key transition: synthetic (tests) or real (`KBDLLHOOKSTRUCT`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    /// Virtual-key code.
    pub vk: u32,
    /// `KBDLLHOOKSTRUCT_FLAGS` bits.
    pub flags: u32,
    /// `true` = keydown, `false` = keyup.
    pub down: bool,
}

impl KeyEvent {
    /// Physical keydown.
    pub fn keydown(vk: u32) -> Self {
        Self {
            vk,
            flags: LLKHF_DOWN,
            down: true,
        }
    }

    /// Physical keyup.
    pub fn keyup(vk: u32) -> Self {
        Self {
            vk,
            flags: LLKHF_UP,
            down: false,
        }
    }

    /// Keydown with `LLKHF_EXTENDED`.
    pub fn keydown_extended(vk: u32) -> Self {
        Self {
            vk,
            flags: LLKHF_DOWN | LLKHF_EXTENDED,
            down: true,
        }
    }

    /// Marks the event synthetic (`LLKHF_INJECTED`).
    pub fn injected(mut self) -> Self {
        self.flags |= LLKHF_INJECTED;
        self
    }

    /// Marks the event extended (`LLKHF_EXTENDED`).
    pub fn extended(mut self) -> Self {
        self.flags |= LLKHF_EXTENDED;
        self
    }

    /// Whether the event is synthetic.
    pub fn is_injected(self) -> bool {
        self.flags & LLKHF_INJECTED != 0
    }

    /// Whether the event is extended.
    pub fn is_extended(self) -> bool {
        self.flags & LLKHF_EXTENDED != 0
    }
}

// ── Configuration ──

/// When a keyword expands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Expand on the completing keystroke.
    #[default]
    Immediate,
    /// Expand when a delimiter follows; `keep_delimiter` decides
    /// whether the delimiter is re-typed after the expansion.
    AfterDelimiter { keep_delimiter: bool },
}

/// Expander settings (the shell persists these; the machine reads them).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpanderConfig {
    /// Immediate vs after-delimiter.
    pub mode: Mode,
    /// `true` = a keyword may match inside a longer word
    /// (`xxsig` contains `sig`); `false` = it must start at a word
    /// boundary.
    pub expand_within_words: bool,
    /// App ids / exe names (lowercased) where expansion is off.
    pub disabled_apps: Vec<String>,
    /// Injection delay in ms, reported on [`Expansion`] so the hook
    /// can pause before typing the replacement (own injected events
    /// are ignored by the `LLKHF_INJECTED` rule regardless).
    pub injection_delay_ms: u64,
}

impl Default for ExpanderConfig {
    fn default() -> Self {
        Self {
            mode: Mode::Immediate,
            expand_within_words: false,
            disabled_apps: Vec::new(),
            injection_delay_ms: 0,
        }
    }
}

/// One keyword -> snippet binding the machine matches on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeywordEntry {
    /// Lowercased keyword as registered.
    pub keyword: String,
    /// Snippet id to expand.
    pub snippet_id: String,
    /// Snippet name (for logging / dry-run details).
    pub snippet_name: String,
}

impl KeywordEntry {
    /// New binding (keyword lowercased).
    pub fn new(keyword: impl Into<String>, snippet_id: impl Into<String>) -> Self {
        Self {
            keyword: keyword.into().to_ascii_lowercase(),
            snippet_id: snippet_id.into(),
            snippet_name: String::new(),
        }
    }
}

/// The result of a keyword match: what the hook must replace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expansion {
    /// Snippet to expand.
    pub snippet_id: String,
    /// Keyword as registered (lowercase).
    pub keyword: String,
    /// Backspaces needed to delete the typed keyword (its length
    /// as typed, in characters).
    pub backspace_count: usize,
    /// Delimiter that triggered (`AfterDelimiter` only).
    pub delimiter: Option<char>,
    /// Whether that delimiter must be re-typed (`AfterDelimiter`).
    pub retype_delimiter: bool,
    /// Injection delay (ms) before typing the replacement.
    pub injection_delay_ms: u64,
}

/// What the machine decided for one fed event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExpandOutcome {
    /// Ordinary key — no match, chain it unchanged.
    Passthrough,
    /// Synthetic event — passed through, state untouched.
    InjectedPassthrough,
    /// A modifier / AltGr / Escape reset the buffer (a chord, a
    /// focus change, …); the key itself still chains.
    BufferReset,
    /// Password field focused — characters are never buffered.
    PasswordSuppressed,
    /// Foreground app is in `disabled_apps`.
    DisabledAppSuppressed,
    /// Keyword matched — replace it (see [`Expansion`]).
    Expand(Expansion),
}

// ── Aho-Corasick matcher ──

/// Minimal Aho-Corasick automaton over the registered keywords.
/// `out` at a state lists pattern indices ending there (including
/// via failure links). Longest match wins at the caller.
#[derive(Clone, Debug, Default)]
struct Aho {
    next: Vec<[Option<usize>; 26]>,
    fail: Vec<usize>,
    out: Vec<Vec<usize>>,
}

impl Aho {
    fn new() -> Self {
        Self {
            next: vec![[None; 26]],
            fail: vec![0],
            out: vec![Vec::new()],
        }
    }

    fn slot(ch: char) -> Option<usize> {
        let lowered = ch.to_ascii_lowercase();
        if lowered.is_ascii_lowercase() {
            Some(lowered as usize - 'a' as usize)
        } else if lowered.is_ascii_digit() {
            // Map digits into a shared overflow slot space: no real
            // slot, so digit-keywords fall back to suffix compare.
            None
        } else {
            None
        }
    }

    fn insert(&mut self, pattern: &str, index: usize) {
        if pattern.is_empty() {
            return;
        }
        // Only a-z keywords go through the automaton; others are
        // checked by direct suffix compare in `match_suffix`.
        if pattern.chars().any(|ch| Self::slot(ch).is_none()) {
            return;
        }
        let mut state = 0usize;
        for ch in pattern.chars() {
            let s = Self::slot(ch).expect("a-z checked above");
            let next = self.next[state][s];
            let child = match next {
                Some(child) => child,
                None => {
                    let child = self.next.len();
                    self.next[state][s] = Some(child);
                    self.next.push([None; 26]);
                    self.fail.push(0);
                    self.out.push(Vec::new());
                    child
                }
            };
            state = child;
        }
        self.out[state].push(index);
    }

    fn build(&mut self) {
        let mut queue = std::collections::VecDeque::new();
        for s in 0..26 {
            if let Some(child) = self.next[0][s] {
                self.fail[child] = 0;
                queue.push_back(child);
            }
        }
        while let Some(state) = queue.pop_front() {
            // Output of the failure state is inherited.
            let fail_out = std::mem::take(&mut self.out[self.fail[state]]);
            self.out[state].extend(fail_out);
            for s in 0..26 {
                if let Some(child) = self.next[state][s] {
                    let mut f = self.fail[state];
                    while f != 0 && self.next[f][s].is_none() {
                        f = self.fail[f];
                    }
                    self.fail[child] = self.next[f][s].unwrap_or(0);
                    queue.push_back(child);
                }
            }
        }
    }

    /// All pattern indices ending at the end of `text` (via automaton
    /// walk over the suffix starting from state 0 each call — the
    /// buffer is at most `MAX_KEYWORD_LEN` chars, so this is cheap).
    fn match_at_end(&self, text: &str) -> Vec<usize> {
        let mut state = 0usize;
        let mut found = Vec::new();
        for ch in text.chars() {
            let Some(s) = Self::slot(ch) else {
                state = 0;
                continue;
            };
            let mut next = self.next[state][s];
            while next.is_none() && state != 0 {
                state = self.fail[state];
                next = self.next[state][s];
            }
            state = next.unwrap_or(0);
            found.extend(self.out[state].iter().copied());
        }
        found
    }
}

// ── State machine ──

/// Keyword-expansion state machine (SNIP-01 pure core).
pub struct Expander {
    config: ExpanderConfig,
    entries: Vec<KeywordEntry>,
    aho: Aho,
    buffer: VecDeque<char>,
    pressed: Vec<u32>,
    modifier_ctrl: bool,
    modifier_alt: bool,
    modifier_win: bool,
    modifier_shift: bool,
    right_alt: bool,
    password_field: bool,
    foreground_app: Option<String>,
    expansions: u64,
}

impl Expander {
    /// Machine with default config and no keywords.
    pub fn new() -> Self {
        Self::with_config(ExpanderConfig::default())
    }

    /// Machine with `config`.
    pub fn with_config(config: ExpanderConfig) -> Self {
        Self {
            config,
            entries: Vec::new(),
            aho: Aho::new(),
            buffer: VecDeque::new(),
            pressed: Vec::new(),
            modifier_ctrl: false,
            modifier_alt: false,
            modifier_win: false,
            modifier_shift: false,
            right_alt: false,
            password_field: false,
            foreground_app: None,
            expansions: 0,
        }
    }

    /// Current config.
    pub fn config(&self) -> &ExpanderConfig {
        &self.config
    }

    /// Replaces the registered keywords and rebuilds the matcher.
    /// Empty keywords are ignored; the longest match wins.
    pub fn set_keywords(&mut self, entries: Vec<KeywordEntry>) {
        self.entries = entries
            .into_iter()
            .filter(|entry| !entry.keyword.trim().is_empty())
            .collect();
        self.aho = Aho::new();
        for (index, entry) in self.entries.iter().enumerate() {
            self.aho.insert(&entry.keyword, index);
        }
        self.aho.build();
        self.clear_buffer();
    }

    /// Registered keywords.
    pub fn keywords(&self) -> &[KeywordEntry] {
        &self.entries
    }

    /// Sets the foreground app (lowercased exe/app id) used for the
    /// disabled-apps guard. Changing it resets the buffer.
    pub fn set_foreground_app(&mut self, app: Option<String>) {
        let lowered = app.map(|text| text.to_ascii_lowercase());
        if lowered != self.foreground_app {
            self.foreground_app = lowered;
            self.clear_buffer();
        }
    }

    /// Sets the password-field guard (from the UIA `IsPassword`
    /// check). While set, no character is ever buffered.
    pub fn set_password_field(&mut self, password: bool) {
        if password != self.password_field {
            self.password_field = password;
            self.clear_buffer();
        }
    }

    /// Whether the foreground app disables expansion.
    pub fn is_disabled_app(&self) -> bool {
        self.foreground_app.as_ref().is_some_and(|app| {
            self.config
                .disabled_apps
                .iter()
                .any(|disabled| disabled.to_ascii_lowercase() == *app)
        })
    }

    /// Current ring-buffer contents (for tests / diagnostics).
    pub fn buffer_string(&self) -> String {
        self.buffer.iter().collect()
    }

    /// Buffer length in characters.
    pub fn buffer_len(&self) -> usize {
        self.buffer.len()
    }

    /// How many expansions this machine has emitted.
    pub fn expansion_count(&self) -> u64 {
        self.expansions
    }

    /// Clears the ring buffer and held-key state (focus loss,
    /// uninstall, app switch).
    pub fn reset(&mut self) {
        self.clear_buffer();
        self.pressed.clear();
        self.modifier_ctrl = false;
        self.modifier_alt = false;
        self.modifier_win = false;
        self.modifier_shift = false;
        self.right_alt = false;
    }

    fn clear_buffer(&mut self) {
        self.buffer.clear();
    }

    fn push_char(&mut self, ch: char) {
        self.buffer.push_back(ch);
        while self.buffer.len() > MAX_KEYWORD_LEN {
            self.buffer.pop_front();
        }
    }

    fn any_blocking_modifier(&self) -> bool {
        self.modifier_ctrl || self.modifier_alt || self.modifier_win || self.right_alt
    }

    /// Feeds one key transition plus its translated character
    /// (`None` for keys that produce no text, e.g. modifiers).
    pub fn feed(&mut self, event: KeyEvent, ch: Option<char>) -> ExpandOutcome {
        if event.is_injected() {
            return ExpandOutcome::InjectedPassthrough;
        }
        if !event.down {
            return self.feed_keyup(event);
        }
        self.feed_keydown(event, ch)
    }

    /// Feeds one bare character (test shorthand for a tap whose
    /// keydown carries `ch`; keyup is implied).
    pub fn type_char(&mut self, ch: char) -> ExpandOutcome {
        // Character keys use a synthetic vk (0) — only the char
        // matters to the machine.
        self.feed_keydown(KeyEvent::keydown(0), Some(ch))
    }

    /// Feeds text as a sequence of character taps.
    pub fn type_text(&mut self, text: &str) -> Vec<ExpandOutcome> {
        text.chars().map(|ch| self.type_char(ch)).collect()
    }

    fn feed_keyup(&mut self, event: KeyEvent) -> ExpandOutcome {
        self.pressed.retain(|&vk| vk != event.vk);
        self.apply_modifier(event.vk, false);
        ExpandOutcome::Passthrough
    }

    fn feed_keydown(&mut self, event: KeyEvent, ch: Option<char>) -> ExpandOutcome {
        // Modifier keydowns just update state. Repeats of a held
        // modifier are no-ops (the flag is already set).
        if is_modifier(event.vk) {
            self.apply_modifier(event.vk, true);
            return ExpandOutcome::Passthrough;
        }
        if event.vk == VK_ESCAPE {
            self.clear_buffer();
            return ExpandOutcome::BufferReset;
        }
        if event.vk == VK_BACK {
            self.buffer.pop_back();
            return ExpandOutcome::Passthrough;
        }
        if !self.pressed.contains(&event.vk) {
            self.pressed.push(event.vk);
        }
        // A character repeat (vk already pressed) is still a typed
        // character: holding `a` types `aaaa`.
        let Some(ch) = ch else {
            return ExpandOutcome::Passthrough;
        };
        if self.password_field {
            return ExpandOutcome::PasswordSuppressed;
        }
        if self.is_disabled_app() {
            return ExpandOutcome::DisabledAppSuppressed;
        }
        if self.any_blocking_modifier() {
            // Ctrl/Alt/Win chord or AltGr — never expansion text.
            self.clear_buffer();
            return ExpandOutcome::BufferReset;
        }
        self.on_char(ch)
    }

    fn apply_modifier(&mut self, vk: u32, down: bool) {
        match vk {
            VK_CONTROL | VK_LCONTROL | VK_RCONTROL => self.modifier_ctrl = down,
            VK_MENU | VK_LMENU => self.modifier_alt = down,
            VK_RMENU => {
                self.modifier_alt = down;
                self.right_alt = down;
            }
            VK_LWIN | VK_RWIN => self.modifier_win = down,
            VK_SHIFT | VK_LSHIFT | VK_RSHIFT => self.modifier_shift = down,
            _ => {}
        }
    }

    fn on_char(&mut self, ch: char) -> ExpandOutcome {
        match self.config.mode {
            Mode::Immediate => {
                self.push_char(ch);
                if let Some(expansion) = self.match_at_buffer_end(None) {
                    self.clear_buffer();
                    self.expansions += 1;
                    return ExpandOutcome::Expand(expansion);
                }
                ExpandOutcome::Passthrough
            }
            Mode::AfterDelimiter { keep_delimiter } => {
                if is_delimiter(ch) {
                    // Strip delimiters already in the buffer end so a
                    // keyword followed by two delimiters still fires.
                    let text = self.buffer_string();
                    let word: String = text
                        .chars()
                        .rev()
                        .take_while(|c| !is_delimiter(*c))
                        .collect::<String>()
                        .chars()
                        .rev()
                        .collect();
                    if !word.is_empty() {
                        if let Some(candidate) = self.match_word(&word) {
                            let mut expansion = candidate;
                            expansion.delimiter = Some(ch);
                            expansion.retype_delimiter = keep_delimiter;
                            self.clear_buffer();
                            self.expansions += 1;
                            return ExpandOutcome::Expand(expansion);
                        }
                    }
                    self.push_char(ch);
                    return ExpandOutcome::Passthrough;
                }
                self.push_char(ch);
                ExpandOutcome::Passthrough
            }
        }
    }

    /// Keyword match against the current buffer suffix.
    /// `delimiter` is set for the after-delimiter path.
    fn match_at_buffer_end(&self, _delimiter: Option<char>) -> Option<Expansion> {
        let text = self.buffer_string();
        let lowered = text.to_ascii_lowercase();
        let mut best: Option<usize> = None;
        for index in self.aho.match_at_end(&lowered) {
            let entry = &self.entries[index];
            if lowered.ends_with(&entry.keyword)
                && best
                    .is_none_or(|current| entry.keyword.len() > self.entries[current].keyword.len())
            {
                best = Some(index);
            }
        }
        // Non-a-z keywords (digits, etc.) cannot be in the automaton:
        // fall back to a direct suffix compare for those.
        for (index, entry) in self.entries.iter().enumerate() {
            if entry.keyword.chars().any(|ch| Aho::slot(ch).is_none())
                && lowered.ends_with(&entry.keyword)
                && best
                    .is_none_or(|current| entry.keyword.len() > self.entries[current].keyword.len())
            {
                best = Some(index);
            }
        }
        let index = best?;
        let entry = &self.entries[index];
        if !self.config.expand_within_words {
            let start = lowered.len() - entry.keyword.len();
            if start > 0 {
                let previous = lowered.chars().nth(start - 1).unwrap_or(' ');
                if previous.is_ascii_alphanumeric() {
                    return None;
                }
            }
        }
        Some(Expansion {
            snippet_id: entry.snippet_id.clone(),
            keyword: entry.keyword.clone(),
            backspace_count: entry.keyword.chars().count(),
            delimiter: None,
            retype_delimiter: false,
            injection_delay_ms: self.config.injection_delay_ms,
        })
    }

    /// Keyword match for one whole word (after-delimiter path).
    fn match_word(&self, word: &str) -> Option<Expansion> {
        let lowered = word.to_ascii_lowercase();
        self.entries
            .iter()
            .filter(|entry| entry.keyword == lowered)
            .max_by_key(|entry| entry.keyword.len())
            .map(|entry| Expansion {
                snippet_id: entry.snippet_id.clone(),
                keyword: entry.keyword.clone(),
                backspace_count: entry.keyword.chars().count(),
                delimiter: None,
                retype_delimiter: false,
                injection_delay_ms: self.config.injection_delay_ms,
            })
    }
}

impl Default for Expander {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether `vk` is a modifier key.
fn is_modifier(vk: u32) -> bool {
    matches!(
        vk,
        VK_SHIFT
            | VK_LSHIFT
            | VK_RSHIFT
            | VK_CONTROL
            | VK_LCONTROL
            | VK_RCONTROL
            | VK_MENU
            | VK_LMENU
            | VK_RMENU
            | VK_LWIN
            | VK_RWIN
    )
}

// ── Replacement planning (SNIP-01: Backspace×n + unicode/paste) ──

/// How the hook should type an expanded body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplacementMode {
    /// Short text: `KEYEVENTF_UNICODE` per character.
    Unicode,
    /// Long text: clipboard paste (faster, avoids per-char `SendInput`).
    ClipboardPaste,
}

/// Bodies up to this many characters go through `KEYEVENTF_UNICODE`.
pub const SHORT_UNICODE_MAX_CHARS: usize = 32;

/// Plans the replacement for `body` after deleting `backspace_count`
/// characters of typed keyword (+ optionally re-typing a delimiter).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplacementPlan {
    /// Backspaces to send first.
    pub backspace_count: usize,
    /// Unicode per-char or clipboard paste.
    pub mode: ReplacementMode,
    /// Characters to type/paste.
    pub char_count: usize,
    /// Whether to re-type the delimiter afterwards.
    pub retype_delimiter: bool,
}

/// Builds a [`ReplacementPlan`] for an [`Expansion`] + body.
pub fn plan_replacement(expansion: &Expansion, body: &str) -> ReplacementPlan {
    let char_count = body.chars().count();
    ReplacementPlan {
        backspace_count: expansion.backspace_count,
        mode: if char_count <= SHORT_UNICODE_MAX_CHARS {
            ReplacementMode::Unicode
        } else {
            ReplacementMode::ClipboardPaste
        },
        char_count,
        retype_delimiter: expansion.retype_delimiter,
    }
}

/// Whether `body` is short enough for unicode injection.
pub fn uses_unicode_injection(body: &str) -> bool {
    body.chars().count() <= SHORT_UNICODE_MAX_CHARS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine_with(keywords: &[(&str, &str)], config: ExpanderConfig) -> Expander {
        let mut machine = Expander::with_config(config);
        machine.set_keywords(
            keywords
                .iter()
                .map(|(keyword, id)| KeywordEntry::new(*keyword, *id))
                .collect(),
        );
        machine
    }

    fn after_delimiter() -> ExpanderConfig {
        ExpanderConfig {
            mode: Mode::AfterDelimiter {
                keep_delimiter: true,
            },
            ..ExpanderConfig::default()
        }
    }

    fn tap(machine: &mut Expander, vk: u32, ch: Option<char>) -> ExpandOutcome {
        let outcome = machine.feed(KeyEvent::keydown(vk), ch);
        let _ = machine.feed(KeyEvent::keyup(vk), None);
        outcome
    }

    #[test]
    fn immediate_mode_expands_on_completing_keystroke() {
        let mut machine = machine_with(&[("sig", "email-sig")], ExpanderConfig::default());
        assert_eq!(machine.type_char('s'), ExpandOutcome::Passthrough);
        assert_eq!(machine.type_char('i'), ExpandOutcome::Passthrough);
        assert_eq!(
            machine.type_char('g'),
            ExpandOutcome::Expand(Expansion {
                snippet_id: "email-sig".to_owned(),
                keyword: "sig".to_owned(),
                backspace_count: 3,
                delimiter: None,
                retype_delimiter: false,
                injection_delay_ms: 0,
            })
        );
        assert_eq!(machine.buffer_len(), 0, "buffer clears after expansion");
        assert_eq!(machine.expansion_count(), 1);
    }

    #[test]
    fn immediate_mode_is_case_insensitive_but_backspaces_typed_len() {
        let mut machine = machine_with(&[("sig", "s1")], ExpanderConfig::default());
        machine.type_char('S');
        machine.type_char('I');
        match machine.type_char('G') {
            ExpandOutcome::Expand(expansion) => assert_eq!(expansion.backspace_count, 3),
            other => panic!("expected Expand, got {other:?}"),
        }
    }

    #[test]
    fn longest_keyword_wins_over_shorter_suffix() {
        let mut machine = machine_with(
            &[("ab", "short"), ("xab", "long")],
            ExpanderConfig::default(),
        );
        machine.type_char('x');
        machine.type_char('a');
        match machine.type_char('b') {
            ExpandOutcome::Expand(expansion) => assert_eq!(expansion.snippet_id, "long"),
            other => panic!("expected Expand, got {other:?}"),
        }
    }

    #[test]
    fn after_delimiter_expands_and_keeps_delimiter() {
        let mut machine = machine_with(&[("sig", "s1")], after_delimiter());
        machine.type_text("sig");
        match machine.type_char(' ') {
            ExpandOutcome::Expand(expansion) => {
                assert_eq!(expansion.snippet_id, "s1");
                assert_eq!(expansion.delimiter, Some(' '));
                assert!(expansion.retype_delimiter);
                assert_eq!(expansion.backspace_count, 3);
            }
            other => panic!("expected Expand, got {other:?}"),
        }
    }

    #[test]
    fn after_delimiter_can_discard_delimiter() {
        let mut machine = machine_with(
            &[("omw", "s1")],
            ExpanderConfig {
                mode: Mode::AfterDelimiter {
                    keep_delimiter: false,
                },
                ..ExpanderConfig::default()
            },
        );
        machine.type_text("omw");
        match machine.type_char('.') {
            ExpandOutcome::Expand(expansion) => {
                assert_eq!(expansion.delimiter, Some('.'));
                assert!(!expansion.retype_delimiter);
            }
            other => panic!("expected Expand with discard, got {other:?}"),
        }
    }

    #[test]
    fn after_delimiter_does_not_expand_without_keyword() {
        let mut machine = machine_with(&[("sig", "s1")], after_delimiter());
        machine.type_text("hello");
        assert_eq!(machine.type_char(' '), ExpandOutcome::Passthrough);
    }

    #[test]
    fn word_boundary_required_unless_expanding_within_words() {
        // Without within-words: "xsig" must not expand "sig".
        let mut strict = machine_with(&[("sig", "s1")], ExpanderConfig::default());
        assert_eq!(
            strict.type_text("xsig").last(),
            Some(&ExpandOutcome::Passthrough)
        );

        // With within-words: "xsig" expands.
        let mut within = machine_with(
            &[("sig", "s1")],
            ExpanderConfig {
                expand_within_words: true,
                ..ExpanderConfig::default()
            },
        );
        assert!(matches!(
            within.type_text("xsig").last(),
            Some(ExpandOutcome::Expand(_))
        ));

        // A boundary (space) allows expansion even when strict.
        let mut bounded = machine_with(&[("sig", "s1")], ExpanderConfig::default());
        assert!(matches!(
            bounded.type_text(" sig").last(),
            Some(ExpandOutcome::Expand(_))
        ));
    }

    #[test]
    fn disabled_app_suppresses_without_buffering() {
        let mut machine = machine_with(
            &[("sig", "s1")],
            ExpanderConfig {
                disabled_apps: vec!["game.exe".to_owned()],
                ..ExpanderConfig::default()
            },
        );
        machine.set_foreground_app(Some("game.exe".to_owned()));
        machine.type_text("sig");
        assert_eq!(machine.buffer_len(), 0);
        assert_eq!(machine.expansion_count(), 0);
        // Leaving the disabled app re-enables.
        machine.set_foreground_app(Some("notepad.exe".to_owned()));
        assert!(matches!(
            machine.type_text("sig").last(),
            Some(ExpandOutcome::Expand(_))
        ));
    }

    #[test]
    fn password_field_never_buffers() {
        let mut machine = machine_with(&[("sig", "s1")], ExpanderConfig::default());
        machine.set_password_field(true);
        for outcome in machine.type_text("sig") {
            assert_eq!(outcome, ExpandOutcome::PasswordSuppressed);
        }
        assert_eq!(machine.buffer_len(), 0);
        machine.set_password_field(false);
        assert!(matches!(
            machine.type_text("sig").last(),
            Some(ExpandOutcome::Expand(_))
        ));
    }

    #[test]
    fn ctrl_alt_win_chords_reset_the_buffer() {
        for modifier in [VK_LCONTROL, VK_LMENU, VK_LWIN] {
            let mut machine = machine_with(&[("sig", "s1")], ExpanderConfig::default());
            machine.type_char('s');
            machine.type_char('i');
            // Hold the modifier (keydown only) across the chord char.
            assert_eq!(
                machine.feed(KeyEvent::keydown(modifier), None),
                ExpandOutcome::Passthrough
            );
            assert_eq!(
                machine.type_char('g'),
                ExpandOutcome::BufferReset,
                "modifier {modifier:#x} chord must reset"
            );
            assert_eq!(machine.buffer_len(), 0);
            machine.feed(KeyEvent::keyup(modifier), None);
            // Fresh typing still expands.
            assert!(matches!(
                machine.type_text("sig").last(),
                Some(ExpandOutcome::Expand(_))
            ));
        }
    }

    #[test]
    fn plain_taps_via_key_events_match_type_char() {
        let mut machine = machine_with(&[("ab", "s1")], ExpanderConfig::default());
        assert_eq!(
            tap(&mut machine, 0x41, Some('a')),
            ExpandOutcome::Passthrough
        );
        let outcome = tap(&mut machine, 0x42, Some('b'));
        assert!(matches!(outcome, ExpandOutcome::Expand(_)));
    }

    #[test]
    fn injected_events_never_fire_and_do_not_touch_state() {
        let mut machine = machine_with(&[("sig", "s1")], ExpanderConfig::default());
        assert_eq!(
            machine.feed(KeyEvent::keydown(0x53).injected(), Some('s')),
            ExpandOutcome::InjectedPassthrough
        );
        assert_eq!(machine.buffer_len(), 0);
        machine.type_char('s');
        machine.type_char('i');
        // Injected completing char: no expansion.
        assert_eq!(
            machine.feed(KeyEvent::keydown(0x47).injected(), Some('g')),
            ExpandOutcome::InjectedPassthrough
        );
        assert_eq!(machine.buffer_string(), "si");
        // Real completing char still expands.
        assert!(matches!(machine.type_char('g'), ExpandOutcome::Expand(_)));
    }

    #[test]
    fn altgr_rmenu_resets_and_blocks_buffering() {
        let mut machine = machine_with(&[("sig", "s1")], ExpanderConfig::default());
        machine.type_char('s');
        // AltGr keydown (extended RMenu) is a modifier down; the
        // following AltGr-composed character must reset, not buffer.
        assert_eq!(
            machine.feed(KeyEvent::keydown_extended(VK_RMENU), None),
            ExpandOutcome::Passthrough
        );
        assert_eq!(machine.type_char('g'), ExpandOutcome::BufferReset);
        // After releasing, fresh typing expands again.
        machine.feed(KeyEvent::keyup(VK_RMENU), None);
        assert!(matches!(
            machine.type_text("sig").last(),
            Some(ExpandOutcome::Expand(_))
        ));
    }

    #[test]
    fn auto_repeat_types_repeated_characters() {
        let mut machine = machine_with(&[("aaa", "s1")], ExpanderConfig::default());
        // Holding `a`: keydown (no keyup) repeats deliver more `a`s.
        assert_eq!(
            tap_first(&mut machine, 0x41, 'a'),
            ExpandOutcome::Passthrough
        );
        let _ = machine.feed(KeyEvent::keydown(0x41), Some('a'));
        assert_eq!(machine.buffer_string(), "aa");
        machine.reset();
        // Three repeats of `a` complete `aaa` and expand.
        let mut machine = machine_with(&[("aaa", "s1")], ExpanderConfig::default());
        machine.feed(KeyEvent::keydown(0x41), Some('a'));
        machine.feed(KeyEvent::keydown(0x41), Some('a'));
        assert!(matches!(
            machine.feed(KeyEvent::keydown(0x41), Some('a')),
            ExpandOutcome::Expand(_)
        ));
    }

    fn tap_first(machine: &mut Expander, vk: u32, ch: char) -> ExpandOutcome {
        machine.feed(KeyEvent::keydown(vk), Some(ch))
    }

    #[test]
    fn backspace_edits_the_buffer_and_escape_clears() {
        let mut machine = machine_with(&[("si", "s1")], ExpanderConfig::default());
        machine.type_char('s');
        machine.type_char('x');
        assert_eq!(machine.buffer_string(), "sx");
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_BACK), None),
            ExpandOutcome::Passthrough
        );
        assert_eq!(machine.buffer_string(), "s");
        assert!(matches!(machine.type_char('i'), ExpandOutcome::Expand(_)));
        // Escape clears partial input.
        let mut machine = machine_with(&[("si", "s1")], ExpanderConfig::default());
        machine.type_char('s');
        assert_eq!(
            machine.feed(KeyEvent::keydown(VK_ESCAPE), None),
            ExpandOutcome::BufferReset
        );
        assert_eq!(machine.buffer_len(), 0);
        assert_eq!(machine.type_char('i'), ExpandOutcome::Passthrough);
    }

    #[test]
    fn ring_buffer_is_capped_and_cannot_grow() {
        let mut machine = machine_with(&[("zz", "s1")], ExpanderConfig::default());
        machine.type_text(&"a".repeat(500));
        assert_eq!(machine.buffer_len(), MAX_KEYWORD_LEN);
    }

    #[test]
    fn injection_delay_is_reported_on_expansion() {
        let mut machine = machine_with(
            &[("sig", "s1")],
            ExpanderConfig {
                injection_delay_ms: 40,
                ..ExpanderConfig::default()
            },
        );
        machine.type_text("si");
        match machine.type_char('g') {
            ExpandOutcome::Expand(expansion) => assert_eq!(expansion.injection_delay_ms, 40),
            other => panic!("expected Expand, got {other:?}"),
        }
    }

    #[test]
    fn reset_clears_everything() {
        let mut machine = machine_with(&[("sig", "s1")], ExpanderConfig::default());
        machine.type_text("si");
        machine.reset();
        assert_eq!(machine.buffer_len(), 0);
        assert_eq!(machine.type_char('g'), ExpandOutcome::Passthrough);
    }

    #[test]
    fn non_alpha_keywords_match_by_suffix_fallback() {
        let mut machine = machine_with(&[("3d", "s1")], ExpanderConfig::default());
        machine.type_char('3');
        assert!(matches!(machine.type_char('d'), ExpandOutcome::Expand(_)));
    }

    #[test]
    fn replacement_plan_thresholds_unicode_vs_paste() {
        let expansion = Expansion {
            snippet_id: "s1".to_owned(),
            keyword: "sig".to_owned(),
            backspace_count: 3,
            delimiter: Some(' '),
            retype_delimiter: true,
            injection_delay_ms: 0,
        };
        let short = plan_replacement(&expansion, "hi");
        assert_eq!(short.mode, ReplacementMode::Unicode);
        assert_eq!(short.backspace_count, 3);
        assert!(short.retype_delimiter);
        let long = plan_replacement(&expansion, &"x".repeat(SHORT_UNICODE_MAX_CHARS + 1));
        assert_eq!(long.mode, ReplacementMode::ClipboardPaste);
        assert!(uses_unicode_injection("short"));
        assert!(!uses_unicode_injection(&"x".repeat(100)));
    }

    #[test]
    fn delimiters_cover_space_tab_newline_and_punctuation() {
        for delimiter in [' ', '\t', '\n', '.', ',', ';', ':', '!', '?'] {
            assert!(is_delimiter(delimiter), "{delimiter:?}");
        }
        assert!(!is_delimiter('a'));
    }
}
