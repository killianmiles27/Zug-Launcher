//! Desktop views for Translator (WINT-10), Calendar (WINT-12), Focus
//! sessions (WINT-11) and Dictation (WINT-15).
//!
//! Each panel is a thin, testable shell around a pure `zug-win` engine
//! ([`zug_win::translator`], [`zug_win::calendar`],
//! [`zug_win::focus_session`], [`zug_win::dictation`]):
//!
//! * the `*ViewState` struct owns every mutable value, so a render is a
//!   pure function of that state;
//! * time only enters through an injected `now_ms` — nothing reads the
//!   wall clock, so lab replays and unit tests see identical frames;
//! * key handling is a pure [`ToolKey`] → action map (`handle_key`), which
//!   keeps the shell's IME layer out of the view logic;
//! * no Win32 call happens here. `copy` / `join` / `paste` are recorded as
//!   intents (`last_copied`, `last_opened`, `last_pasted`) and the shell
//!   applies them with `ZUG_DRY_RUN` set — lab mode always is.
//!
//! Every colour comes from [`active_palette`] and every size from
//! [`Tokens::get`]; the file contains no hex literal and no magic colour.
//! The four renderers (`render_*_view`) clone their display strings out of
//! the state first, so the returned element is `'static` and can be
//! rendered headlessly by the `render_tests` module.

use gpui::{
    div, px, svg, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled,
};
use zug_ui::{active_palette, Rgba, Tokens};
use zug_win::calendar::{self, CalendarEvent, MeetingLink};
use zug_win::dictation::{self, PushToTalk, SttBackend};
use zug_win::focus_session::{
    BlockAction, BlockPolicy, FocusEvent, FocusPhase, FocusSession, FocusSummary, PomodoroPreset,
};
use zug_win::translator::{
    detect_language, FakeTranslator, LangCode, LanguagePair, TranslationClient, TranslationRequest,
    TranslatorConfig,
};

use crate::icons::UiIcon;
use crate::ui_root::{divider, empty_state, kbd_chip, kbd_combo};
use crate::{glass, gpui_color, icons};

// ── Shared keys ──

/// One keyboard event, normalized by the shell's IME/hotkey layer.
///
/// The views never see a raw `WM_KEYDOWN`/GPUI keystroke, so every key map
/// below is testable without a window or an event loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKey {
    /// Previous row / previous preset.
    Up,
    /// Next row / next preset.
    Down,
    /// Primary action.
    Enter,
    /// Secondary toggle (start / pause / record).
    Space,
    /// Leave the panel or clear it.
    Escape,
    /// Apply the selected pinned pair.
    Tab,
    /// Delete the last input character (the shell owns the text; the views
    /// only expose [`ToolKey`] so the mapping stays explicit).
    Backspace,
    /// A printable character (`ToolKey::Char('a')`).
    Char(char),
    /// `Ctrl` + a letter, lowercased (`ToolKey::Ctrl('s')`).
    Ctrl(char),
}

/// A plain two-line display row (focus presets, blocklist, history).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListRow {
    /// Primary label.
    pub title: String,
    /// Secondary line; empty means "title only".
    pub detail: String,
    /// Whether the row paints `accent_soft` + `accent_border`.
    pub selected: bool,
}

/// English display name for a language code (`de` → `German`).
///
/// Unknown codes fall back to their uppercased form, so a detector hit we
/// have no name for still renders (`xx` → `XX`) instead of an empty chip.
pub fn language_name(code: &str) -> String {
    let base = code
        .trim()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let name = match base.as_str() {
        "en" => "English",
        "es" => "Spanish",
        "fr" => "French",
        "de" => "German",
        "it" => "Italian",
        "pt" => "Portuguese",
        "ru" => "Russian",
        "ja" => "Japanese",
        "ko" => "Korean",
        "zh" => "Chinese",
        "ar" => "Arabic",
        "hi" => "Hindi",
        "nl" => "Dutch",
        "pl" => "Polish",
        "sv" => "Swedish",
        "nb" => "Norwegian",
        "da" => "Danish",
        "fi" => "Finnish",
        "el" => "Greek",
        "tr" => "Turkish",
        "uk" => "Ukrainian",
        "cs" => "Czech",
        "hu" => "Hungarian",
        "ro" => "Romanian",
        "bg" => "Bulgarian",
        "hr" => "Croatian",
        "sr" => "Serbian",
        "sk" => "Slovak",
        "sl" => "Slovenian",
        "et" => "Estonian",
        "lv" => "Latvian",
        "lt" => "Lithuanian",
        "he" => "Hebrew",
        "th" => "Thai",
        "vi" => "Vietnamese",
        "id" => "Indonesian",
        "ms" => "Malay",
        "fil" => "Filipino",
        _ => "",
    };
    if name.is_empty() {
        code.trim().to_ascii_uppercase()
    } else {
        name.to_owned()
    }
}

// ── Translator (WINT-10) ──

/// One pinned-pair row as the translator renderer needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranslatorRow {
    /// `English → German`.
    pub label: String,
    /// `en → de` (JetBrains Mono in the renderer).
    pub code: String,
    /// Whether the pinned cursor is on this row.
    pub selected: bool,
}

/// What a translator key press asks the shell to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranslatorAction {
    /// Translate the input through the offline client.
    Translate,
    /// Swap source and target.
    SwapLanguages,
    /// Pin the current direction as a favorite.
    PinPair,
    /// Copy the translation (the shell writes the clipboard).
    CopyOutput,
    /// Drop the input, the output and the direction lock.
    Clear,
    /// Apply the highlighted pinned pair.
    SelectPinnedPair,
    /// The pinned cursor moved (no side effect).
    MovePinnedPair,
}

/// Live translator panel state (WINT-10).
///
/// `whatlang` detection picks the source; a pinned favorite wins over the
/// configured default target; [`TranslatorViewState::swap_languages`] pins
/// an explicit direction that survives further typing until
/// [`TranslatorViewState::clear_direction_lock`] (Escape) releases it.
#[derive(Clone, Debug)]
pub struct TranslatorViewState {
    config: TranslatorConfig,
    input: String,
    output: Option<String>,
    error: Option<String>,
    explicit_source: Option<LangCode>,
    /// A direction the user fixed by swapping; auto-detect does not undo it.
    locked_pair: Option<LanguagePair>,
    pinned_cursor: usize,
    last_copied: Option<String>,
    notice: Option<String>,
}

impl Default for TranslatorViewState {
    fn default() -> Self {
        Self::new()
    }
}

impl TranslatorViewState {
    /// Empty panel over the default [`TranslatorConfig`] (en↔de, en→es pins).
    pub fn new() -> Self {
        Self::with_config(TranslatorConfig::default())
    }

    /// Empty panel over a caller-supplied configuration.
    pub fn with_config(config: TranslatorConfig) -> Self {
        Self {
            config,
            input: String::new(),
            output: None,
            error: None,
            explicit_source: None,
            locked_pair: None,
            pinned_cursor: 0,
            last_copied: None,
            notice: None,
        }
    }

    /// The text being translated.
    pub fn input(&self) -> &str {
        &self.input
    }

    /// Replaces the input text (clears the previous result, keeps the
    /// swapped direction).
    pub fn set_input(&mut self, text: impl Into<String>) {
        self.input = text.into();
        self.output = None;
        self.error = None;
    }

    /// The translation, once [`Self::translate`] succeeded.
    pub fn output(&self) -> Option<&str> {
        self.output.as_deref()
    }

    /// The last translation failure (message only; never key material).
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Transient one-line status (`Copied translation`, `Pinned …`).
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// The clipboard text the shell should write, if any.
    pub fn last_copied(&self) -> Option<&str> {
        self.last_copied.as_deref()
    }

    /// The source language the panel currently believes in.
    pub fn detected_language(&self) -> Option<LangCode> {
        if let Some(pair) = &self.locked_pair {
            return Some(pair.source.clone());
        }
        self.explicit_source
            .clone()
            .or_else(|| detect_language(&self.input))
    }

    /// The resolved pair, or `None` when there is nothing to translate.
    pub fn pair(&self) -> Option<LanguagePair> {
        if self.input.trim().is_empty() {
            return None;
        }
        if let Some(pair) = &self.locked_pair {
            return Some(pair.clone());
        }
        self.config
            .resolve_pair_for(&self.input, self.explicit_source.clone())
    }

    /// The direction the panel displays, even before any text arrives.
    pub fn direction(&self) -> LanguagePair {
        if let Some(pair) = self.pair().or_else(|| self.locked_pair.clone()) {
            return pair;
        }
        if let Some(pin) = self.config.favorites.iter().find(|pair| pair.pinned) {
            return pin.clone();
        }
        let source = self.explicit_source.clone().unwrap_or_default();
        let target = if self.config.default_target.base() == source.base() {
            LangCode::new("de")
        } else {
            self.config.default_target.clone()
        };
        LanguagePair::new(source, target)
    }

    /// `English → German` for the direction headline.
    pub fn direction_label(&self) -> String {
        let pair = self.direction();
        format!(
            "{} → {}",
            language_name(pair.source.as_str()),
            language_name(pair.target.as_str())
        )
    }

    /// `en → de`, the mono chip next to the title.
    pub fn direction_code(&self) -> String {
        let pair = self.direction();
        format!("{} → {}", pair.source.as_str(), pair.target.as_str())
    }

    /// The caption over the input field (`Detected German`).
    pub fn detection_label(&self) -> String {
        match self.detected_language() {
            Some(code) => format!("Detected {}", language_name(code.as_str())),
            None if self.input.trim().is_empty() => "Auto-detect waits for text".to_owned(),
            None => "Language not recognised".to_owned(),
        }
    }

    /// Every pinned favorite, in configuration order.
    pub fn pinned_pairs(&self) -> Vec<&LanguagePair> {
        self.config
            .favorites
            .iter()
            .filter(|pair| pair.pinned)
            .collect()
    }

    /// The pinned rows, with the cursor marked.
    pub fn rows(&self) -> Vec<TranslatorRow> {
        self.pinned_pairs()
            .into_iter()
            .enumerate()
            .map(|(index, pair)| TranslatorRow {
                label: format!(
                    "{} → {}",
                    language_name(pair.source.as_str()),
                    language_name(pair.target.as_str())
                ),
                code: format!("{} → {}", pair.source.as_str(), pair.target.as_str()),
                selected: index == self.pinned_cursor,
            })
            .collect()
    }

    /// Moves the pinned cursor, wrapping around the list.
    pub fn move_pinned_cursor(&mut self, delta: isize) {
        let count = self.pinned_pairs().len();
        if count == 0 {
            self.pinned_cursor = 0;
            return;
        }
        let next = (self.pinned_cursor as isize + delta).rem_euclid(count as isize);
        self.pinned_cursor = next as usize;
    }

    /// Translates the input through the offline [`FakeTranslator`].
    pub fn translate(&mut self) -> Option<String> {
        let client = FakeTranslator::default();
        self.translate_with(&client)
    }

    /// Translates through any [`TranslationClient`] (the live DeepL/AI
    /// clients plug in here).
    pub fn translate_with(&mut self, client: &dyn TranslationClient) -> Option<String> {
        let Some(pair) = self.pair() else {
            self.output = None;
            self.error = Some("Type something to translate".to_owned());
            self.notice = None;
            return None;
        };
        let request = TranslationRequest {
            text: self.input.trim().to_owned(),
            pair,
        };
        match client.translate(&request) {
            Ok(result) => {
                self.error = None;
                self.notice = None;
                self.output = Some(result.text.clone());
                Some(result.text)
            }
            Err(err) => {
                self.output = None;
                self.notice = None;
                self.error = Some(err.to_string());
                None
            }
        }
    }

    /// Swaps source and target and locks the swapped direction.
    pub fn swap_languages(&mut self) {
        let pair = self.direction();
        let swapped = LanguagePair::new(pair.target.clone(), pair.source.clone());
        self.notice = Some(format!(
            "Swapped to {} → {}",
            language_name(swapped.source.as_str()),
            language_name(swapped.target.as_str())
        ));
        self.explicit_source = Some(swapped.source.clone());
        self.locked_pair = Some(swapped);
        self.output = None;
        self.error = None;
    }

    /// Releases a swapped direction so auto-detect leads again.
    pub fn clear_direction_lock(&mut self) {
        self.locked_pair = None;
        self.explicit_source = None;
    }

    /// Pins the current direction (replacing any pin for that source).
    pub fn pin_current_pair(&mut self) -> bool {
        let pair = self.direction();
        self.config
            .pin(LanguagePair::new(pair.source.clone(), pair.target.clone()));
        self.pinned_cursor = self.pinned_pairs().len().saturating_sub(1);
        self.notice = Some(format!(
            "Pinned {} → {}",
            language_name(pair.source.as_str()),
            language_name(pair.target.as_str())
        ));
        self.locked_pair = None;
        self.explicit_source = None;
        true
    }

    /// Applies the highlighted pinned pair as the direction.
    pub fn select_pinned_pair(&mut self) -> bool {
        let Some(pair) = self
            .pinned_pairs()
            .into_iter()
            .nth(self.pinned_cursor)
            .cloned()
        else {
            return false;
        };
        self.notice = Some(format!(
            "{} → {}",
            language_name(pair.source.as_str()),
            language_name(pair.target.as_str())
        ));
        self.explicit_source = Some(pair.source.clone());
        self.locked_pair = Some(LanguagePair::new(pair.source, pair.target));
        self.output = None;
        self.error = None;
        true
    }

    /// Records the clipboard write the shell should perform.
    pub fn copy_output(&mut self) -> Option<String> {
        let text = self.output.clone()?;
        self.last_copied = Some(text.clone());
        self.notice = Some("Copied translation".to_owned());
        Some(text)
    }

    /// Drops the text, the result and the direction lock.
    pub fn clear(&mut self) {
        self.input.clear();
        self.output = None;
        self.error = None;
        self.notice = None;
        self.last_copied = None;
        self.explicit_source = None;
        self.locked_pair = None;
    }

    /// The footer line: error, then notice, then a summary.
    pub fn status_line(&self) -> String {
        if let Some(error) = &self.error {
            return error.clone();
        }
        if let Some(notice) = &self.notice {
            return notice.clone();
        }
        match &self.output {
            Some(_) => format!(
                "{} · {} characters",
                self.direction_label(),
                self.input.trim().chars().count()
            ),
            None => format!("{} · Enter to translate", self.direction_label()),
        }
    }

    /// The translator key map.
    pub fn handle_key(&mut self, key: ToolKey) -> Option<TranslatorAction> {
        match key {
            ToolKey::Enter => {
                if self.output.is_some() {
                    self.copy_output();
                    Some(TranslatorAction::CopyOutput)
                } else {
                    self.translate();
                    Some(TranslatorAction::Translate)
                }
            }
            ToolKey::Ctrl('s') => {
                self.swap_languages();
                Some(TranslatorAction::SwapLanguages)
            }
            ToolKey::Ctrl('p') => {
                self.pin_current_pair();
                Some(TranslatorAction::PinPair)
            }
            ToolKey::Ctrl('c') => {
                self.copy_output()?;
                Some(TranslatorAction::CopyOutput)
            }
            ToolKey::Up => {
                self.move_pinned_cursor(-1);
                Some(TranslatorAction::MovePinnedPair)
            }
            ToolKey::Down => {
                self.move_pinned_cursor(1);
                Some(TranslatorAction::MovePinnedPair)
            }
            ToolKey::Tab => {
                self.select_pinned_pair();
                Some(TranslatorAction::SelectPinnedPair)
            }
            ToolKey::Escape => {
                self.clear();
                Some(TranslatorAction::Clear)
            }
            _ => None,
        }
    }
}

// ── Calendar (WINT-12) ──

/// First instant of the Unix epoch as a civil date (proleptic Gregorian).
const UNIX_EPOCH_DAYS_FROM_CIVIL: i64 = 719_468;

/// Days since 1970-01-01 for a civil date (Howard Hinnant's
/// `days_from_civil`, the exact inverse of `zug-links`'
/// `civil_from_epoch_ms`).
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * i64::from(month_index) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - UNIX_EPOCH_DAYS_FROM_CIVIL
}

/// Parses an ISO-8601 event stamp into naive epoch milliseconds.
///
/// Accepts `2024-01-15`, `2024-01-15T14:30`, `…T14:30:00`,
/// fractional seconds and a trailing `Z` / `±hh:mm` offset. The offset is
/// deliberately dropped: the panels compare wall-clock stamps against the
/// injected local clock, which is what "today's events" means for Graph
/// and Google payloads.
pub fn parse_event_ms(stamp: &str) -> Option<i64> {
    let stamp = stamp.trim();
    if stamp.len() < 10 {
        return None;
    }
    let mut date = stamp[..10].split('-');
    let year: i64 = date.next()?.parse().ok()?;
    let month: u32 = date.next()?.parse().ok()?;
    let day: u32 = date.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let clock = stamp[10..]
        .trim_start_matches(['T', 't', ' '])
        .split(['Z', 'z', '+', '-'])
        .next()
        .unwrap_or("");
    let mut parts = clock.split(':');
    let hour: u32 = parts.next().unwrap_or("0").parse().unwrap_or(0);
    let minute: u32 = parts.next().unwrap_or("0").parse().unwrap_or(0);
    let second: u32 = parts
        .next()
        .unwrap_or("0")
        .split('.')
        .next()
        .unwrap_or("0")
        .parse()
        .unwrap_or(0);
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(
        days * 86_400_000
            + i64::from(hour) * 3_600_000
            + i64::from(minute) * 60_000
            + i64::from(second) * 1_000,
    )
}

/// `HH:MM` of an event stamp (`2024-01-15T09:05:00` → `09:05`).
///
/// Falls back to the raw stamp when the provider sent something the parser
/// does not understand, so a row is never blank.
pub fn time_label(stamp: &str) -> String {
    match parse_event_ms(stamp) {
        Some(ms) => {
            let minute_of_day = ms.rem_euclid(86_400_000) / 60_000;
            format!("{:02}:{:02}", minute_of_day / 60, minute_of_day % 60)
        }
        None => stamp.trim().to_owned(),
    }
}

/// Whole minutes between two instants, rounding a partial minute up.
fn ceil_minutes(ms: i64) -> i64 {
    (ms + 59_999) / 60_000
}

/// Human countdown for `delta_ms` between now and an event start.
///
/// `starting now` inside a minute, `in 5 min`, `in 1 h 30 min`, `in 2 days`
/// forwards, `started 5 min ago` backwards.
pub fn countdown_label(delta_ms: i64) -> String {
    if delta_ms.abs() < 60_000 {
        return "starting now".to_owned();
    }
    if delta_ms < 0 {
        let minutes = ceil_minutes(delta_ms.saturating_neg());
        return if minutes < 60 {
            format!("started {minutes} min ago")
        } else if minutes < 60 * 24 {
            format!("started {} h ago", minutes / 60)
        } else {
            format!("started {} days ago", minutes / (60 * 24))
        };
    }
    let minutes = ceil_minutes(delta_ms);
    if minutes < 60 {
        format!("in {minutes} min")
    } else if minutes < 60 * 24 {
        let hours = minutes / 60;
        let rest = minutes % 60;
        if rest == 0 {
            format!("in {hours} h")
        } else {
            format!("in {hours} h {rest} min")
        }
    } else {
        let days = minutes / (60 * 24);
        if days == 1 {
            "in 1 day".to_owned()
        } else {
            format!("in {days} days")
        }
    }
}

/// One calendar row as the renderer needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarRow {
    /// Event subject.
    pub title: String,
    /// Mono `HH:MM` start.
    pub time: String,
    /// `in 12 min` / `starting now`.
    pub countdown: String,
    /// `Teams` / `Zoom` / `Meet` when a join link was extracted.
    pub provider: Option<&'static str>,
    /// The join URL, when there is one.
    pub join_url: Option<String>,
    /// Whether this row is the current selection.
    pub selected: bool,
}

/// What a calendar key press asks the shell to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalendarAction {
    /// Open the selected event's join link.
    OpenJoin,
    /// Copy the selected event's join link.
    CopyLink,
    /// Selection moved up.
    SelectPrevious,
    /// Selection moved down.
    SelectNext,
    /// Re-read the provider feed.
    Refresh,
}

/// Live calendar panel state (WINT-12).
#[derive(Clone, Debug)]
pub struct CalendarViewState {
    events: Vec<CalendarEvent>,
    selected: usize,
    now_ms: i64,
    source: &'static str,
    last_opened: Option<String>,
    last_copied: Option<String>,
    notice: Option<String>,
}

impl CalendarViewState {
    /// An empty panel for the injected clock and a provider label.
    pub fn new(now_ms: i64, source: &'static str) -> Self {
        Self {
            events: Vec::new(),
            selected: 0,
            now_ms,
            source,
            last_opened: None,
            last_copied: None,
            notice: None,
        }
    }

    /// A panel over a Microsoft Graph `/me/events` payload.
    pub fn from_graph(json: &str, now_ms: i64) -> Self {
        Self::with_events(calendar::parse_graph_events(json), now_ms).with_source("Microsoft Graph")
    }

    /// A panel over a Google Calendar `events.list` payload.
    pub fn from_google(json: &str, now_ms: i64) -> Self {
        Self::with_events(calendar::parse_google_events(json), now_ms)
            .with_source("Google Calendar")
    }

    /// A panel over already-normalized events.
    pub fn with_events(events: Vec<CalendarEvent>, now_ms: i64) -> Self {
        let mut state = Self::new(now_ms, "Offline");
        state.events = events;
        state.clamp_selection();
        state
    }

    /// Builder: the feed name shown in the header (`Microsoft Graph`).
    pub fn with_source(mut self, source: &'static str) -> Self {
        self.source = source;
        self
    }

    /// The clock this panel compares against.
    pub fn now_ms(&self) -> i64 {
        self.now_ms
    }

    /// Advances the injected clock and clamps the selection.
    pub fn set_now(&mut self, now_ms: i64) {
        self.now_ms = now_ms;
        self.clamp_selection();
    }

    /// The header source label.
    pub fn source(&self) -> &'static str {
        self.source
    }

    /// Every parsed event (past ones included).
    pub fn events(&self) -> &[CalendarEvent] {
        &self.events
    }

    /// The clipboard text the shell should write, if any.
    pub fn last_copied(&self) -> Option<&str> {
        self.last_copied.as_deref()
    }

    /// The join URL the shell should open, if any.
    pub fn last_opened(&self) -> Option<&str> {
        self.last_opened.as_deref()
    }

    /// Transient one-line status.
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// Events that have not started yet, earliest first.
    pub fn upcoming(&self) -> Vec<&CalendarEvent> {
        let mut upcoming: Vec<(i64, &CalendarEvent)> = self
            .events
            .iter()
            .filter_map(|event| {
                let start = event_start_ms(event)?;
                (start >= self.now_ms).then_some((start, event))
            })
            .collect();
        upcoming.sort_by(|(left_ms, left), (right_ms, right)| {
            left_ms
                .cmp(right_ms)
                .then_with(|| left.title.cmp(&right.title))
        });
        upcoming.into_iter().map(|(_, event)| event).collect()
    }

    /// Index of the selection inside [`Self::upcoming`].
    pub fn selection(&self) -> usize {
        self.selected
    }

    /// The event under the cursor.
    pub fn selected_event(&self) -> Option<&CalendarEvent> {
        let upcoming = self.upcoming();
        if upcoming.is_empty() {
            return None;
        }
        upcoming.get(self.selected.min(upcoming.len() - 1)).copied()
    }

    /// Moves the selection, clamping at both ends.
    pub fn move_selection(&mut self, delta: isize) {
        let count = self.upcoming().len();
        if count == 0 {
            self.selected = 0;
            return;
        }
        let last = (count - 1) as isize;
        self.selected = (self.selected as isize + delta).clamp(0, last) as usize;
    }

    /// The join link of the selected event.
    pub fn join_link(&self) -> Option<&MeetingLink> {
        self.selected_event()?.meeting.as_ref()
    }

    /// The join URL of the selected event.
    pub fn join_url(&self) -> Option<String> {
        self.join_link().map(|link| link.url.clone())
    }

    /// Records the "open the meeting" intent (the shell calls
    /// `ShellExecute` under `ZUG_DRY_RUN`).
    pub fn open_selected(&mut self) -> Option<String> {
        match self
            .join_link()
            .map(|link| (link.provider.as_str(), link.url.clone()))
        {
            Some((provider, url)) => {
                self.last_opened = Some(url.clone());
                self.notice = Some(format!("Opening {provider}"));
                Some(url)
            }
            None => {
                self.notice = Some("No meeting link on this event".to_owned());
                None
            }
        }
    }

    /// Records the "copy the join link" intent.
    pub fn copy_link(&mut self) -> Option<String> {
        let url = self.join_url()?;
        self.last_copied = Some(url.clone());
        self.notice = Some("Copied meeting link".to_owned());
        Some(url)
    }

    /// `in 12 min` for the next event, `No upcoming events` otherwise.
    pub fn next_countdown(&self) -> String {
        match self.upcoming().first() {
            Some(event) => countdown_for(event, self.now_ms),
            None => "No upcoming events".to_owned(),
        }
    }

    /// The header badge (`3 upcoming`).
    pub fn header_badge(&self) -> String {
        let count = self.upcoming().len();
        match count {
            0 => "Nothing upcoming".to_owned(),
            1 => "1 upcoming".to_owned(),
            _ => format!("{count} upcoming"),
        }
    }

    /// The footer line.
    pub fn status_line(&self) -> String {
        match (&self.notice, self.selected_event()) {
            (Some(notice), _) => notice.clone(),
            (None, Some(event)) => {
                format!("{} · {}", event.title, countdown_for(event, self.now_ms))
            }
            (None, None) => format!("{} · no upcoming events", self.source),
        }
    }

    /// The rows the renderer paints.
    pub fn rows(&self) -> Vec<CalendarRow> {
        self.upcoming()
            .into_iter()
            .enumerate()
            .map(|(index, event)| CalendarRow {
                title: event.title.clone(),
                time: time_label(&event.start),
                countdown: countdown_for(event, self.now_ms),
                provider: event.meeting.as_ref().map(|link| link.provider.as_str()),
                join_url: event.meeting.as_ref().map(|link| link.url.clone()),
                selected: index == self.selected,
            })
            .collect()
    }

    /// The calendar key map.
    pub fn handle_key(&mut self, key: ToolKey) -> Option<CalendarAction> {
        match key {
            ToolKey::Enter | ToolKey::Space => {
                self.open_selected();
                Some(CalendarAction::OpenJoin)
            }
            ToolKey::Ctrl('c') => {
                self.copy_link()?;
                Some(CalendarAction::CopyLink)
            }
            ToolKey::Up => {
                self.move_selection(-1);
                Some(CalendarAction::SelectPrevious)
            }
            ToolKey::Down => {
                self.move_selection(1);
                Some(CalendarAction::SelectNext)
            }
            ToolKey::Ctrl('r') => Some(CalendarAction::Refresh),
            _ => None,
        }
    }

    fn clamp_selection(&mut self) {
        let count = self.upcoming().len();
        self.selected = if count == 0 {
            0
        } else {
            self.selected.min(count - 1)
        };
    }
}

/// Epoch ms of an event's start, when the provider stamp parses.
pub fn event_start_ms(event: &CalendarEvent) -> Option<i64> {
    parse_event_ms(&event.start)
}

/// [`countdown_label`] for one event at `now_ms`.
pub fn countdown_for(event: &CalendarEvent, now_ms: i64) -> String {
    match event_start_ms(event) {
        Some(start) => countdown_label(start - now_ms),
        None => "time unknown".to_owned(),
    }
}

// ── Focus sessions (WINT-11) ──

/// Where the session timer stands, for the badge and the primary action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusRunState {
    /// No session has been started yet.
    Idle,
    /// The timer is accruing time.
    Running,
    /// The user paused the timer.
    Paused,
    /// The session is over (stopped or timed out).
    Ended,
}

impl FocusRunState {
    /// Stable lowercase form for state dumps.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Ended => "ended",
        }
    }

    /// The label on the primary footer action / header badge.
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Ready",
            Self::Running => "Focusing",
            Self::Paused => "Paused",
            Self::Ended => "Done",
        }
    }
}

/// What a focus key press asks the shell to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusAction {
    /// Start a session from the highlighted preset.
    Start,
    /// Pause a running session.
    Pause,
    /// Resume a paused session.
    Resume,
    /// Stop the session and record its summary.
    Stop,
    /// Highlight the previous preset.
    PreviousPreset,
    /// Highlight the next preset.
    NextPreset,
}

/// Live focus-session panel state (WINT-11).
///
/// The Pomodoro state machine itself lives in
/// [`zug_win::focus_session::FocusSession`]; this wrapper owns the injected
/// clock, the preset cursor, the goal label and the block policy, so the
/// timer is deterministic in lab runs.
#[derive(Clone, Debug)]
pub struct FocusSessionViewState {
    session: Option<FocusSession>,
    preset_index: usize,
    label: String,
    policy: BlockPolicy,
    now_ms: u64,
    last_summary: Option<FocusSummary>,
    last_events: Vec<FocusEvent>,
    notice: Option<String>,
}

impl FocusSessionViewState {
    /// A panel with no running session at `now_ms`.
    pub fn new(now_ms: u64) -> Self {
        Self {
            session: None,
            preset_index: 0,
            label: String::new(),
            policy: BlockPolicy::default(),
            now_ms,
            last_summary: None,
            last_events: Vec::new(),
            notice: None,
        }
    }

    /// Builder: the app blocklist this session enforces.
    pub fn with_policy(mut self, policy: BlockPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// The injected clock.
    pub fn now_ms(&self) -> u64 {
        self.now_ms
    }

    /// The goal the session is tracking (`Write the report`).
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Sets the goal text.
    pub fn set_label(&mut self, label: impl Into<String>) {
        self.label = label.into();
    }

    /// Replaces the blocklist (takes effect on the next [`Self::start`]).
    pub fn set_policy(&mut self, policy: BlockPolicy) {
        self.policy = policy;
    }

    /// The blocklist, for the "active blocklist" card.
    pub fn policy(&self) -> &BlockPolicy {
        &self.policy
    }

    /// Every built-in preset, in menu order.
    pub fn presets(&self) -> [PomodoroPreset; 4] {
        PomodoroPreset::ALL
    }

    /// The highlighted preset.
    pub fn preset(&self) -> PomodoroPreset {
        PomodoroPreset::ALL[self.preset_index.min(PomodoroPreset::ALL.len() - 1)]
    }

    /// Highlights a preset by index, wrapping around.
    pub fn move_preset(&mut self, delta: isize) {
        let count = PomodoroPreset::ALL.len() as isize;
        self.preset_index = (self.preset_index as isize + delta).rem_euclid(count) as usize;
    }

    /// Where the timer stands.
    pub fn run_state(&self) -> FocusRunState {
        match &self.session {
            None => FocusRunState::Idle,
            Some(session) if session.is_ended() => FocusRunState::Ended,
            Some(session) if session.is_paused() => FocusRunState::Paused,
            Some(_) => FocusRunState::Running,
        }
    }

    /// The running session, when there is one.
    pub fn session(&self) -> Option<&FocusSession> {
        self.session.as_ref()
    }

    /// The summary of the session that just ended.
    pub fn summary(&self) -> Option<&FocusSummary> {
        self.last_summary.as_ref()
    }

    /// The transitions the last [`Self::tick`] produced.
    pub fn last_events(&self) -> &[FocusEvent] {
        &self.last_events
    }

    /// Transient one-line status.
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// The current phase, when a session exists.
    pub fn phase(&self) -> Option<FocusPhase> {
        self.session.as_ref().map(FocusSession::phase)
    }

    /// `25:00` left in the current period, or `25:00` of the highlighted
    /// preset before the session starts.
    pub fn remaining_label(&self) -> String {
        match &self.session {
            Some(session) => session.remaining_label(self.now_ms),
            None => {
                let seconds = self.preset().focus_ms().div_ceil(1_000);
                format!("{:02}:{:02}", seconds / 60, seconds % 60)
            }
        }
    }

    /// Fraction of the current period elapsed, `0.0..=1.0`.
    pub fn progress(&self) -> f32 {
        self.session
            .as_ref()
            .map_or(0.0, |session| session.progress(self.now_ms))
    }

    /// The header badge (`Focusing` / `Break` / …).
    pub fn header_badge(&self) -> String {
        match (self.run_state(), self.phase()) {
            (FocusRunState::Running, Some(FocusPhase::Break)) => "Break".to_owned(),
            (state, _) => state.label().to_owned(),
        }
    }

    /// The footer line.
    pub fn status_line(&self) -> String {
        if let Some(notice) = &self.notice {
            return notice.clone();
        }
        match (&self.session, self.run_state()) {
            (None, _) => {
                let preset = self.preset();
                format!(
                    "{} · {} min focus · {} min break",
                    preset.title, preset.focus_minutes, preset.break_minutes
                )
            }
            (Some(_), FocusRunState::Ended) => match &self.last_summary {
                Some(summary) => format!(
                    "Complete · {} focused · {} periods",
                    minutes_label(summary.focused_minutes()),
                    summary.completed_focus_periods
                ),
                None => "Session over".to_owned(),
            },
            (Some(session), FocusRunState::Paused) => format!(
                "Paused · {} · {}",
                session.remaining_label(self.now_ms),
                session.preset().title
            ),
            (Some(session), _) => session.status_line(self.now_ms),
        }
    }

    /// The preset chips.
    pub fn preset_rows(&self) -> Vec<ListRow> {
        PomodoroPreset::ALL
            .into_iter()
            .enumerate()
            .map(|(index, preset)| ListRow {
                title: preset.title.to_owned(),
                detail: format!(
                    "{} min · {} min break",
                    preset.focus_minutes, preset.break_minutes
                ),
                selected: index == self.preset_index,
            })
            .collect()
    }

    /// The active blocklist rows (`Chrome · minimize · chrome`).
    pub fn blocked_rows(&self) -> Vec<ListRow> {
        self.policy
            .apps
            .iter()
            .map(|app| ListRow {
                title: app.title.clone(),
                detail: format!("{} · {}", app.action.as_str(), app.app_id),
                selected: false,
            })
            .collect()
    }

    /// What to do with `app_id` right now (never during a break, a pause or
    /// after the end; never with Zug itself).
    pub fn block_verdict(&self, app_id: &str) -> Option<BlockAction> {
        self.session.as_ref()?.block_verdict(app_id)
    }

    /// Starts a session from the highlighted preset at `now_ms`.
    pub fn start(&mut self, now_ms: u64) -> FocusRunState {
        let preset = self.preset();
        let label = if self.label.trim().is_empty() {
            preset.title.to_owned()
        } else {
            self.label.trim().to_owned()
        };
        self.now_ms = now_ms;
        self.session =
            Some(FocusSession::start(preset, label, now_ms).with_policy(self.policy.clone()));
        self.last_summary = None;
        self.last_events.clear();
        self.notice = Some(format!(
            "{} started · {} min focus",
            preset.title, preset.focus_minutes
        ));
        FocusRunState::Running
    }

    /// Pauses a running session; the running segment is banked.
    pub fn pause(&mut self) -> FocusRunState {
        if let Some(session) = self.session.as_mut() {
            session.pause(self.now_ms);
        }
        self.run_state()
    }

    /// Resumes a paused session.
    pub fn resume(&mut self) -> FocusRunState {
        if let Some(session) = self.session.as_mut() {
            session.resume(self.now_ms);
        }
        self.run_state()
    }

    /// Stops the session and records its summary.
    pub fn stop(&mut self) -> Option<FocusSummary> {
        let summary = self.session.as_mut()?.end(self.now_ms);
        self.notice = Some(format!(
            "Stopped · {} focused",
            minutes_label(summary.focused_minutes())
        ));
        self.last_summary = Some(summary.clone());
        Some(summary)
    }

    /// Advances the injected clock, returning every transition that became
    /// due.
    pub fn tick(&mut self, now_ms: u64) -> Vec<FocusEvent> {
        self.now_ms = now_ms;
        let events = self
            .session
            .as_mut()
            .map(|session| session.tick(now_ms))
            .unwrap_or_default();
        for event in &events {
            self.notice = Some(match event {
                FocusEvent::FocusPeriodComplete { completed } => {
                    format!("Focus period {completed} done · take a break")
                }
                FocusEvent::BreakComplete { completed } => {
                    format!("Break over · focus period {}", completed + 1)
                }
                FocusEvent::SessionComplete { completed } => {
                    format!("Session complete · {completed} focus periods")
                }
            });
        }
        self.last_events = events.clone();
        events
    }

    /// The focus key map: Space starts/pauses/resumes, Enter stops,
    /// Up/Down walk the presets.
    pub fn handle_key(&mut self, key: ToolKey) -> Option<FocusAction> {
        match key {
            ToolKey::Space => Some(match self.run_state() {
                FocusRunState::Idle | FocusRunState::Ended => {
                    self.start(self.now_ms);
                    FocusAction::Start
                }
                FocusRunState::Running => {
                    self.pause();
                    FocusAction::Pause
                }
                FocusRunState::Paused => {
                    self.resume();
                    FocusAction::Resume
                }
            }),
            ToolKey::Enter => {
                if self.session.is_some() && self.run_state() != FocusRunState::Ended {
                    self.stop();
                    Some(FocusAction::Stop)
                } else {
                    None
                }
            }
            ToolKey::Up => {
                self.move_preset(-1);
                Some(FocusAction::PreviousPreset)
            }
            ToolKey::Down => {
                self.move_preset(1);
                Some(FocusAction::NextPreset)
            }
            _ => None,
        }
    }
}

/// `0 min` / `1 min` / `25 min` (singular only for one).
fn minutes_label(minutes: u64) -> String {
    if minutes == 1 {
        "1 min".to_owned()
    } else {
        format!("{minutes} min")
    }
}

// ── Dictation (WINT-15) ──

/// The three dictation states the panel paints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DictationPhase {
    /// Not recording.
    Idle,
    /// Microphone open, transcript growing.
    Listening,
    /// Microphone closed, speech-to-text running.
    Transcribing,
}

impl DictationPhase {
    /// Stable lowercase form for state dumps.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Listening => "listening",
            Self::Transcribing => "transcribing",
        }
    }

    /// The header badge / footer hint label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Ready",
            Self::Listening => "Listening",
            Self::Transcribing => "Transcribing",
        }
    }

    /// Whether the microphone is open.
    pub fn is_recording(self) -> bool {
        matches!(self, Self::Listening)
    }
}

/// What a dictation key press asks the shell to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DictationAction {
    /// Start or stop recording (the shell drives the capture).
    ToggleRecording,
    /// Copy the last transcript.
    CopyTranscript,
    /// Paste the last transcript into the previous foreground window.
    PasteTranscript,
    /// Drop the transcript buffer.
    Clear,
}

/// Live dictation panel state (WINT-15).
///
/// Recording itself (`WASAPI` capture) and the `SendInput` paste live in
/// [`zug_win::dictation`]; this state only owns the phase machine, the live
/// buffer and the transcript ring, so every transition is testable with the
/// injected clock and a fake [`SttBackend`].
#[derive(Debug)]
pub struct DictationViewState {
    phase: DictationPhase,
    push_to_talk: PushToTalk,
    live: String,
    transcript: String,
    history: dictation::History,
    now_ms: u64,
    started_ms: Option<u64>,
    last_copied: Option<String>,
    last_pasted: Option<String>,
    notice: Option<String>,
    error: Option<String>,
}

impl Default for DictationViewState {
    fn default() -> Self {
        Self::new()
    }
}

impl DictationViewState {
    /// An idle panel with a 20-entry transcript ring.
    pub fn new() -> Self {
        Self::with_history_capacity(20)
    }

    /// An idle panel with a caller-sized transcript ring.
    pub fn with_history_capacity(capacity: usize) -> Self {
        Self {
            phase: DictationPhase::Idle,
            push_to_talk: PushToTalk::default(),
            live: String::new(),
            transcript: String::new(),
            history: dictation::History::new(capacity),
            now_ms: 0,
            started_ms: None,
            last_copied: None,
            last_pasted: None,
            notice: None,
            error: None,
        }
    }

    /// The current phase.
    pub fn phase(&self) -> DictationPhase {
        self.phase
    }

    /// The injected clock.
    pub fn now_ms(&self) -> u64 {
        self.now_ms
    }

    /// Advances the injected clock (drives the elapsed label).
    pub fn set_now(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
    }

    /// The live buffer gathered while listening.
    pub fn live(&self) -> &str {
        &self.live
    }

    /// The last finished transcript.
    pub fn transcript(&self) -> &str {
        &self.transcript
    }

    /// The transcript ring, newest first.
    pub fn history(&self) -> Vec<String> {
        self.history.entries().iter().rev().cloned().collect()
    }

    /// The clipboard text the shell should write, if any.
    pub fn last_copied(&self) -> Option<&str> {
        self.last_copied.as_deref()
    }

    /// The text the shell should paste, if any.
    pub fn last_pasted(&self) -> Option<&str> {
        self.last_pasted.as_deref()
    }

    /// Transient one-line status.
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// The last transcription failure.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Opens the microphone at `now_ms`.
    pub fn start_listening(&mut self, now_ms: u64) -> bool {
        if self.phase == DictationPhase::Transcribing {
            return false;
        }
        self.phase = DictationPhase::Listening;
        self.now_ms = now_ms;
        self.started_ms = Some(now_ms);
        self.live.clear();
        self.error = None;
        self.notice = Some("Listening · release to transcribe".to_owned());
        true
    }

    /// Closes the microphone and waits for the backend.
    pub fn stop_and_transcribe(&mut self) -> bool {
        if self.phase != DictationPhase::Listening {
            return false;
        }
        self.phase = DictationPhase::Transcribing;
        self.notice = Some("Transcribing\u{2026}".to_owned());
        true
    }

    /// Idle → listening → transcribing → idle.
    pub fn toggle(&mut self, now_ms: u64) -> DictationPhase {
        self.now_ms = now_ms;
        match self.phase {
            DictationPhase::Idle => {
                self.start_listening(now_ms);
            }
            DictationPhase::Listening => {
                self.stop_and_transcribe();
            }
            DictationPhase::Transcribing => {
                // Cancelling keeps whatever the live buffer captured.
                self.finish(Ok(None));
            }
        }
        self.phase
    }

    /// Push-to-talk: returns the new phase on a press/release edge only.
    pub fn push_to_talk(&mut self, down: bool, now_ms: u64) -> Option<DictationPhase> {
        self.now_ms = now_ms;
        let pressed = self.push_to_talk.key(down)?;
        if pressed {
            if self.phase == DictationPhase::Idle {
                self.start_listening(now_ms);
                return Some(self.phase);
            }
            return None;
        }
        if self.phase == DictationPhase::Listening {
            self.stop_and_transcribe();
            return Some(self.phase);
        }
        None
    }

    /// Appends a live (partial) transcript chunk while listening.
    pub fn append_live(&mut self, text: &str) -> bool {
        if self.phase != DictationPhase::Listening {
            return false;
        }
        let chunk = text.trim();
        if chunk.is_empty() {
            return false;
        }
        if !self.live.is_empty() {
            self.live.push(' ');
        }
        self.live.push_str(chunk);
        true
    }

    /// Applies a speech-to-text result and returns to idle.
    pub fn finish(&mut self, result: Result<Option<String>, String>) -> DictationPhase {
        match result {
            Ok(Some(text)) => {
                let text = text.trim().to_owned();
                if text.is_empty() {
                    self.notice = Some("Nothing heard · try again".to_owned());
                } else {
                    self.transcript = text.clone();
                    self.history.push(text);
                    self.error = None;
                    self.notice = Some("Transcribed · Enter to paste".to_owned());
                }
            }
            Ok(None) => {
                self.notice = Some("Nothing heard · try again".to_owned());
            }
            Err(err) => {
                self.notice = None;
                self.error = Some(err);
            }
        }
        self.phase = DictationPhase::Idle;
        self.started_ms = None;
        self.phase
    }

    /// Transcribes `samples` through `backend` (silence is skipped by
    /// [`zug_win::dictation::transcribe`]) and returns to idle.
    pub fn transcribe_buffer(
        &mut self,
        backend: &impl SttBackend,
        samples: &[f32],
        sample_rate: u32,
        threshold: f32,
    ) -> DictationPhase {
        let result = dictation::transcribe(backend, samples, sample_rate, threshold);
        self.finish(result)
    }

    /// Records the clipboard write for the last transcript.
    pub fn copy(&mut self) -> Option<String> {
        if self.transcript.is_empty() {
            return None;
        }
        let text = self.transcript.clone();
        self.last_copied = Some(text.clone());
        self.notice = Some("Copied transcript".to_owned());
        Some(text)
    }

    /// Records the paste intent for the last transcript (the shell calls
    /// `paste_into_active` under `ZUG_DRY_RUN`).
    pub fn paste(&mut self) -> Option<String> {
        if self.transcript.is_empty() {
            self.notice = Some("Nothing to paste yet".to_owned());
            return None;
        }
        let text = self.transcript.clone();
        self.last_pasted = Some(text.clone());
        self.notice = Some("Pasted transcript".to_owned());
        Some(text)
    }

    /// Drops the buffers and returns to idle.
    pub fn clear(&mut self) {
        self.phase = DictationPhase::Idle;
        self.live.clear();
        self.transcript.clear();
        self.started_ms = None;
        self.notice = None;
        self.error = None;
        self.last_copied = None;
        self.last_pasted = None;
    }

    /// `00:07` recorded in the current listening take.
    pub fn elapsed_label(&self) -> String {
        let elapsed = self
            .started_ms
            .map_or(0, |start| self.now_ms.saturating_sub(start));
        let seconds = elapsed / 1_000;
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }

    /// The footer line.
    pub fn status_line(&self) -> String {
        if let Some(error) = &self.error {
            return error.clone();
        }
        if let Some(notice) = &self.notice {
            return notice.clone();
        }
        let words = self.transcript.split_whitespace().count();
        match self.phase {
            DictationPhase::Listening => {
                format!("Listening · {} · Space to stop", self.elapsed_label())
            }
            DictationPhase::Transcribing => "Transcribing\u{2026}".to_owned(),
            DictationPhase::Idle if words > 0 => format!("Idle · {words} words ready to paste"),
            DictationPhase::Idle => "Idle · Space to dictate".to_owned(),
        }
    }

    /// The header badge (`Listening 00:07` while recording).
    pub fn header_badge(&self) -> String {
        match self.phase {
            DictationPhase::Listening => format!("Listening {}", self.elapsed_label()),
            other => other.label().to_owned(),
        }
    }

    /// The transcript history rows, newest first.
    pub fn history_rows(&self) -> Vec<ListRow> {
        self.history()
            .into_iter()
            .enumerate()
            .map(|(index, text)| ListRow {
                title: text,
                detail: if index == 0 {
                    "Latest".to_owned()
                } else {
                    String::new()
                },
                selected: false,
            })
            .collect()
    }

    /// The dictation key map: Space toggles, Enter pastes, Ctrl+C copies,
    /// Escape clears.
    pub fn handle_key(&mut self, key: ToolKey) -> Option<DictationAction> {
        match key {
            ToolKey::Space => {
                self.toggle(self.now_ms);
                Some(DictationAction::ToggleRecording)
            }
            ToolKey::Enter => {
                self.paste()?;
                Some(DictationAction::PasteTranscript)
            }
            ToolKey::Ctrl('c') => {
                self.copy()?;
                Some(DictationAction::CopyTranscript)
            }
            ToolKey::Escape => {
                self.clear();
                Some(DictationAction::Clear)
            }
            _ => None,
        }
    }
}

// ── Shared chrome ──

/// `1 px` hairline thickness from the token grid.
fn hairline_px() -> f32 {
    glass::hairline_thickness()
}

/// `color` at `opacity`, so a muted role can step back without losing the
/// palette's contrast pair.
fn softened(color: Rgba, opacity: f32) -> gpui::Hsla {
    let hsla: gpui::Hsla = gpui_color(color).into();
    hsla.opacity(opacity)
}

/// Embedded SVG tinted from the active palette.
fn palette_icon(icon: UiIcon, size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path(icons::ui_icon_path(icon))
        .size(px(size_px))
        .flex_shrink()
        .text_color(gpui_color(color))
}

/// `palette.card` panel: 8 px radius, 1 px border, token padding.
fn card() -> Div {
    let tokens = Tokens::get();
    let palette = active_palette();
    div()
        .flex()
        .flex_col()
        .gap(px(tokens.layout.spacing[1]))
        .p(px(tokens.layout.spacing[2]))
        .rounded(px(tokens.radii.card))
        .bg(gpui_color(palette.card))
        .border(px(hairline_px()))
        .border_color(gpui_color(palette.border))
}

/// [`card`] as a horizontal strip (`Swap` row, timer header).
fn card_row() -> Div {
    card().flex_row().items_center().justify_between()
}

/// Muted 11.5 px caption above a value (`Detected German`).
fn caption(text: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let palette = active_palette();
    div()
        .flex_shrink_0()
        .font_family(tokens.type_.family.clone())
        .text_size(px(tokens.type_.section_header.size))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(palette.muted))
        .child(text.to_owned())
}

/// Wrapped body copy in the launcher sans (Archivo), never clipped mid-word.
fn body_text(text: &str, color: Rgba) -> impl IntoElement {
    let tokens = Tokens::get();
    div()
        .font_family(tokens.type_.family.clone())
        .text_size(px(tokens.type_.row_subtitle.size))
        .font_weight(FontWeight(400.0))
        .text_color(gpui_color(color))
        .whitespace_normal()
        .child(text.to_owned())
}

/// One-line row title: `flex_1`, ellipsized, `row_title` type.
fn row_title(text: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let palette = active_palette();
    div()
        .flex_1()
        .min_w(px(0.0))
        .font_family(tokens.type_.family.clone())
        .text_size(px(tokens.type_.row_title.size))
        .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
        .text_color(gpui_color(palette.ink))
        .truncate()
        .child(text.to_owned())
}

/// Right-aligned mono metadata (`14:30`, `in 12 min`, `en → de`).
fn mono_meta(text: &str, color: Rgba) -> impl IntoElement {
    let tokens = Tokens::get();
    div()
        .flex_shrink_0()
        .font_family(tokens.type_.family_mono.clone())
        .text_size(px(tokens.type_.type_tag.size))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(color))
        .child(text.to_owned())
}

/// Tag chip on `palette.tag_bg` with the caller's ink.
fn chip(label: &str, ink: Rgba) -> impl IntoElement {
    let tokens = Tokens::get();
    let palette = active_palette();
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .h(px(20.0))
        .px(px(tokens.layout.spacing[1]))
        .rounded(px(tokens.radii.control))
        .bg(gpui_color(palette.tag_bg))
        .font_family(tokens.type_.family_mono.clone())
        .text_size(px(tokens.type_.type_tag.size))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(ink))
        .child(label.to_owned())
}

/// 56 px panel header: palette icon, title, mono direction/status chip.
fn view_header(icon: UiIcon, title: &str, badge: &str, badge_ink: Rgba) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(layout.spacing[2]))
        .h(px(layout.search_bar_height))
        .px(px(layout.spacing[3]))
        .child(palette_icon(icon, 16.0, palette.accent))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .font_family(tokens.type_.family.clone())
                .text_size(px(tokens.type_.row_title.size))
                .font_weight(FontWeight(600.0))
                .text_color(gpui_color(palette.ink))
                .truncate()
                .child(title.to_owned()),
        )
        .child(chip(badge, badge_ink))
}

/// 40 px footer on `palette.rail`: status on the left, two keycap hints on
/// the right (primary action first).
fn view_footer(
    icon: UiIcon,
    left_text: String,
    primary_label: &str,
    primary_key: &str,
    secondary_label: &str,
    secondary_key: &str,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .flex_shrink_0()
        .gap(px(layout.spacing[2]))
        .h(px(layout.footer_height))
        .px(px(layout.spacing[3]))
        .bg(gpui_color(palette.rail))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(layout.spacing[1]))
                .child(palette_icon(icon, 14.0, palette.muted))
                .child(
                    div()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(tokens.type_.row_subtitle.size))
                        .font_weight(FontWeight(400.0))
                        .text_color(softened(palette.ink, 0.72))
                        .truncate()
                        .child(left_text),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .gap(px(layout.spacing[1]))
                .child(
                    div()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(tokens.type_.type_tag.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(palette.ink))
                        .child(primary_label.to_owned()),
                )
                .child(kbd_chip(primary_key))
                .child(div().px(px(layout.spacing[0])).child(divider_v()))
                .child(
                    div()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(tokens.type_.type_tag.size))
                        .font_weight(FontWeight(500.0))
                        .text_color(softened(palette.ink, 0.72))
                        .child(secondary_label.to_owned()),
                )
                .child(kbd_combo(secondary_key)),
        )
}

/// Vertical hairline of 14 px (`palette.divider`).
fn divider_v() -> impl IntoElement {
    div()
        .flex_shrink_0()
        .w(px(hairline_px()))
        .h(px(14.0))
        .bg(gpui_color(active_palette().divider))
}

/// One 40 px list row: `accent_soft` + `accent_border` when selected.
fn list_row(selected: bool) -> Div {
    let tokens = Tokens::get();
    let palette = active_palette();
    let base = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(tokens.layout.spacing[2]))
        .h(px(tokens.layout.row_height))
        .px(px(tokens.layout.spacing[2]))
        .rounded(px(tokens.layout.row_radius));
    if selected {
        base.bg(gpui_color(palette.accent_soft))
            .border(px(hairline_px()))
            .border_color(gpui_color(palette.accent_border))
    } else {
        base
    }
}

/// Scrollable body column inside a panel (cards stack, overflow scrolls).
fn panel_body(id: &'static str) -> gpui::Stateful<Div> {
    let tokens = Tokens::get();
    div()
        .id(id)
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .gap(px(tokens.layout.spacing[2]))
        .p(px(tokens.layout.spacing[2]))
        .overflow_y_scroll()
}

// ── Translator renderer ──

/// Translator panel (WINT-10): detection + input, the direction strip,
/// the pinned pairs, and the wrapped translation.
pub fn render_translator_view(state: &TranslatorViewState) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();

    let direction_label = state.direction_label();
    let direction_code = state.direction_code();
    let detection = state.detection_label();
    let status = state.status_line();
    let rows = state.rows();
    let output = state.output().map(str::to_owned);
    let error = state.error().map(str::to_owned);
    let (input_line, input_ink) = if state.input().trim().is_empty() {
        (
            "Type or paste text to translate\u{2026}".to_owned(),
            palette.muted,
        )
    } else {
        (state.input().to_owned(), palette.ink)
    };

    let input_card = card()
        .flex_shrink_0()
        .child(caption(&detection))
        .child(body_text(&input_line, input_ink));

    let swap_chip = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(layout.spacing[1]))
        .child(caption("Swap"))
        .child(kbd_combo("Ctrl+S"));
    let direction_card = card_row()
        .flex_shrink_0()
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .child(caption("Direction"))
                .child(
                    div()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(tokens.type_.row_title.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(palette.ink))
                        .truncate()
                        .child(direction_label.clone()),
                ),
        )
        .child(swap_chip);

    let mut pinned_list = div()
        .id("translator-pinned-list")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .gap(px(layout.spacing[0]))
        .overflow_y_scroll();
    if rows.is_empty() {
        pinned_list = pinned_list.child(empty_state("No pinned pairs yet · Ctrl+P pins one"));
    }
    for row in &rows {
        pinned_list = pinned_list.child(
            list_row(row.selected)
                .child(row_title(&row.label))
                .child(mono_meta(&row.code, palette.muted)),
        );
    }
    let pinned_card = card()
        .flex()
        .flex_shrink_0()
        .w(px(layout.window_width * 0.36))
        .child(caption("Pinned pairs"))
        .child(pinned_list);

    let mut output_card = card()
        .flex()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .overflow_hidden()
        .child(caption("Translation"));
    output_card = match (&error, &output) {
        (Some(error), _) => output_card.child(body_text(error, palette.danger)),
        (None, Some(text)) => output_card.child(body_text(text, palette.ink)),
        (None, None) => output_card.child(empty_state("Press Enter to translate")),
    };

    div()
        .flex()
        .flex_col()
        .size_full()
        .bg(gpui_color(palette.bg))
        .child(view_header(
            UiIcon::Sparkles,
            "Translator",
            &direction_code,
            palette.accent,
        ))
        .child(divider())
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.0))
                .gap(px(layout.spacing[2]))
                .p(px(layout.spacing[3]))
                .overflow_hidden()
                .child(input_card)
                .child(direction_card)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_1()
                        .min_h(px(0.0))
                        .gap(px(layout.spacing[2]))
                        .overflow_hidden()
                        .child(pinned_card)
                        .child(output_card),
                ),
        )
        .child(divider())
        .child(view_footer(
            UiIcon::Sparkles,
            status,
            "Translate",
            "\u{21B5}",
            "Swap",
            "Ctrl+S",
        ))
}

// ── Calendar renderer ──

/// Calendar panel (WINT-12): upcoming events, the countdown and the
/// extracted join URL of the selection.
pub fn render_calendar_view(state: &CalendarViewState) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();

    let badge = state.header_badge();
    let source = state.source();
    let status = state.status_line();
    let next_countdown = state.next_countdown();
    let rows = state.rows();
    let selected = state.selected_event().map(|event| {
        (
            event.title.clone(),
            time_label(&event.start),
            countdown_for(event, state.now_ms()),
            event.meeting.as_ref().map(|link| {
                (
                    link.provider.as_str(),
                    link.url.clone(),
                    event.location.clone(),
                )
            }),
        )
    });

    let mut list = div()
        .id("calendar-event-list")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .gap(px(layout.spacing[0]))
        .overflow_y_scroll();
    if rows.is_empty() {
        list = list.child(
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .py(px(layout.spacing[3]))
                .child(empty_state("No upcoming events today")),
        );
    }
    for row in &rows {
        let mut event_row = list_row(row.selected)
            .child(mono_meta(&row.time, palette.muted))
            .child(row_title(&row.title))
            .child(mono_meta(&row.countdown, palette.muted));
        if let Some(provider) = row.provider {
            event_row = event_row.child(chip(provider, palette.accent));
        }
        list = list.child(event_row);
    }
    let list_card = card()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(caption("Today"))
                .child(mono_meta(source, palette.muted)),
        )
        .child(list);

    let detail_card = match selected {
        Some((title, time, countdown, meeting)) => {
            let link_line = match &meeting {
                Some((provider, url, _)) => {
                    let mut line = div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(layout.spacing[1]))
                        .child(chip(provider, palette.accent))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .font_family(tokens.type_.family_mono.clone())
                                .text_size(px(tokens.type_.type_tag.size))
                                .font_weight(FontWeight(400.0))
                                .text_color(gpui_color(palette.muted))
                                .truncate()
                                .child(url.clone()),
                        );
                    if !meeting
                        .as_ref()
                        .map(|(_, _, place)| place.is_empty())
                        .unwrap_or(true)
                    {
                        line = line.child(mono_meta(
                            meeting
                                .as_ref()
                                .map(|(_, _, place)| place.as_str())
                                .unwrap_or(""),
                            palette.muted,
                        ));
                    }
                    line
                }
                None => div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(layout.spacing[1]))
                    .child(mono_meta("No meeting link", palette.muted)),
            };
            card_row().flex_shrink_0().child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(layout.spacing[0]))
                    .child(caption("Up next"))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(layout.spacing[1]))
                            .child(mono_meta(&time, palette.accent))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .font_family(tokens.type_.family.clone())
                                    .text_size(px(tokens.type_.row_title.size))
                                    .font_weight(FontWeight(600.0))
                                    .text_color(gpui_color(palette.ink))
                                    .truncate()
                                    .child(title),
                            )
                            .child(mono_meta(&countdown, palette.muted)),
                    )
                    .child(link_line),
            )
        }
        None => card_row().flex_shrink_0().child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .child(caption("Up next"))
                .child(body_text(&next_countdown, palette.muted)),
        ),
    };

    div()
        .flex()
        .flex_col()
        .size_full()
        .bg(gpui_color(palette.bg))
        .child(view_header(
            UiIcon::Link,
            "Calendar",
            &badge,
            palette.accent,
        ))
        .child(divider())
        .child(
            panel_body("calendar-view-body")
                .child(list_card)
                .child(detail_card),
        )
        .child(divider())
        .child(view_footer(
            UiIcon::Link,
            status,
            "Join",
            "\u{21B5}",
            "Copy Link",
            "Ctrl+C",
        ))
}

// ── Focus renderer ──

/// Focus panel (WINT-11): the big countdown, the phase meter, the preset
/// chips and the active blocklist.
pub fn render_focus_session_view(state: &FocusSessionViewState) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();

    let badge = state.header_badge();
    let status = state.status_line();
    let remaining = state.remaining_label();
    let progress = state.progress();
    let phase_label = match (state.run_state(), state.phase()) {
        (FocusRunState::Running, Some(FocusPhase::Break)) => "Break",
        (FocusRunState::Running, _) => "Focus",
        (FocusRunState::Paused, _) => "Paused",
        (FocusRunState::Ended, _) => "Complete",
        (FocusRunState::Idle, _) => "Ready",
    };
    let preset = state.preset();
    let preset_subtitle = format!(
        "{} · {} min focus · {} min break",
        preset.title, preset.focus_minutes, preset.break_minutes
    );
    let goal = state.label().trim().to_owned();
    let (primary_label, primary_key) = match state.run_state() {
        FocusRunState::Idle | FocusRunState::Ended => ("Start", "Space"),
        FocusRunState::Running => ("Pause", "Space"),
        FocusRunState::Paused => ("Resume", "Space"),
    };
    let accent_ink = if state.run_state() == FocusRunState::Running {
        palette.accent
    } else {
        palette.muted
    };

    let meter_width = layout.window_width - layout.spacing[4] * 2.0 - layout.spacing[2] * 2.0;
    let fill = (meter_width * progress.clamp(0.0, 1.0)).max(hairline_px());
    let meter = div()
        .flex()
        .flex_col()
        .w_full()
        .h(px(6.0))
        .rounded(px(tokens.radii.pill))
        .bg(gpui_color(palette.surface))
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(px(fill))
                .rounded(px(tokens.radii.pill))
                .bg(gpui_color(accent_ink)),
        );

    let timer_card = card()
        .flex_shrink_0()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(caption(phase_label))
                .child(mono_meta(&preset_subtitle, palette.muted)),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_end()
                .gap(px(layout.spacing[1]))
                .child(
                    div()
                        .font_family(tokens.type_.family_mono.clone())
                        .text_size(px(38.0))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(palette.ink))
                        .child(remaining.clone()),
                )
                .child(
                    div()
                        .pb(px(layout.spacing[1]))
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(tokens.type_.type_tag.size))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(palette.muted))
                        .child("left"),
                ),
        )
        .child(meter)
        .child(body_text(&status, palette.muted));
    let timer_card = if goal.is_empty() {
        timer_card
    } else {
        timer_card.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[1]))
                .child(caption("Goal"))
                .child(mono_meta(&goal, palette.ink)),
        )
    };

    let mut preset_strip = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .flex_wrap()
        .gap(px(layout.spacing[1]));
    for row in state.preset_rows() {
        let base = div()
            .flex()
            .flex_col()
            .gap(px(0.0))
            .px(px(layout.spacing[2]))
            .py(px(layout.spacing[0]))
            .rounded(px(tokens.radii.control))
            .bg(gpui_color(if row.selected {
                palette.accent_soft
            } else {
                palette.surface
            }));
        let base = if row.selected {
            base.border(px(hairline_px()))
                .border_color(gpui_color(palette.accent_border))
        } else {
            base
        };
        preset_strip = preset_strip.child(
            base.child(
                div()
                    .font_family(tokens.type_.family.clone())
                    .text_size(px(tokens.type_.type_tag.size))
                    .font_weight(FontWeight(600.0))
                    .text_color(gpui_color(if row.selected {
                        palette.ink
                    } else {
                        palette.muted
                    }))
                    .child(row.title),
            )
            .child(
                div()
                    .font_family(tokens.type_.family_mono.clone())
                    .text_size(px(tokens.type_.type_tag.size))
                    .font_weight(FontWeight(400.0))
                    .text_color(gpui_color(palette.muted))
                    .child(row.detail),
            ),
        );
    }
    let preset_card = card()
        .flex_shrink_0()
        .child(caption("Presets"))
        .child(preset_strip);

    let mut blocked_list = div()
        .id("focus-blocklist")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .gap(px(layout.spacing[0]))
        .overflow_y_scroll();
    let blocked = state.blocked_rows();
    if blocked.is_empty() {
        blocked_list = blocked_list.child(empty_state("No apps blocked · the timer still runs"));
    }
    for row in &blocked {
        blocked_list = blocked_list.child(
            list_row(false)
                .child(row_title(&row.title))
                .child(mono_meta(&row.detail, palette.muted)),
        );
    }
    let blocked_card = card()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(caption("App blocklist"))
                .child(mono_meta(state.policy().mode.as_str(), palette.muted)),
        )
        .child(blocked_list);

    div()
        .flex()
        .flex_col()
        .size_full()
        .bg(gpui_color(palette.bg))
        .child(view_header(
            UiIcon::Target,
            "Focus Session",
            &badge,
            accent_ink,
        ))
        .child(divider())
        .child(
            panel_body("focus-view-body")
                .child(timer_card)
                .child(preset_card)
                .child(blocked_card),
        )
        .child(divider())
        .child(view_footer(
            UiIcon::Target,
            status,
            primary_label,
            primary_key,
            "Stop",
            "\u{21B5}",
        ))
}

// ── Dictation renderer ──

/// Dictation panel (WINT-15): phase badge, live buffer / transcript, and the
/// transcript ring.
pub fn render_dictation_view(state: &DictationViewState) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();

    let badge = state.header_badge();
    let status = state.status_line();
    let phase = state.phase();
    let live = state.live().to_owned();
    let transcript = state.transcript().to_owned();
    let rows = state.history_rows();
    let (primary_label, primary_key, secondary_label, secondary_key) = match phase {
        DictationPhase::Idle => ("Record", "Space", "Paste", "\u{21B5}"),
        DictationPhase::Listening => ("Stop", "Space", "Copy", "Ctrl+C"),
        DictationPhase::Transcribing => ("Cancel", "Space", "Copy", "Ctrl+C"),
    };
    let badge_ink = if phase.is_recording() {
        palette.presence
    } else {
        palette.muted
    };

    let (caption_text, body_line, body_ink) = match phase {
        DictationPhase::Listening if !live.is_empty() => {
            ("Live transcript", live.clone(), palette.ink)
        }
        DictationPhase::Listening => (
            "Live transcript",
            "Listening\u{2026} speak now and release to transcribe".to_owned(),
            palette.muted,
        ),
        DictationPhase::Transcribing => (
            "Live transcript",
            "Transcribing\u{2026}".to_owned(),
            palette.muted,
        ),
        DictationPhase::Idle if !transcript.is_empty() => {
            ("Last transcript", transcript.clone(), palette.ink)
        }
        DictationPhase::Idle => (
            "Last transcript",
            "Hold Space and speak\u{2026}".to_owned(),
            palette.muted,
        ),
    };
    let transcript_card = card()
        .flex_shrink_0()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(caption(caption_text))
                .child(mono_meta(state.elapsed_label().as_str(), palette.muted)),
        )
        .child(
            div()
                .min_h(px(layout.row_height))
                .overflow_hidden()
                .child(body_text(&body_line, body_ink)),
        );

    let mut history_list = div()
        .id("dictation-history")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .gap(px(layout.spacing[0]))
        .overflow_y_scroll();
    if rows.is_empty() {
        history_list = history_list.child(empty_state("No transcripts yet"));
    }
    for row in &rows {
        let mut history_row = list_row(false).child(row_title(&row.title));
        if !row.detail.is_empty() {
            history_row = history_row.child(chip(&row.detail, palette.accent));
        }
        history_list = history_list.child(history_row);
    }
    let history_card = card()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(caption("Recent transcripts"))
                .child(mono_meta(
                    &format!("{} stored", state.history().len()),
                    palette.muted,
                )),
        )
        .child(history_list);

    div()
        .flex()
        .flex_col()
        .size_full()
        .bg(gpui_color(palette.bg))
        .child(view_header(UiIcon::Audio, "Dictation", &badge, badge_ink))
        .child(divider())
        .child(
            panel_body("dictation-view-body")
                .child(transcript_card)
                .child(history_card),
        )
        .child(divider())
        .child(view_footer(
            UiIcon::Audio,
            status,
            primary_label,
            primary_key,
            secondary_label,
            secondary_key,
        ))
}
