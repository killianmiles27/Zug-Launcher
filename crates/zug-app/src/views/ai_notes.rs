//! Desktop views for standalone AI Chat (AI-05), AI Commands + Quick Fix
//! (AI-08 / AI-09) and Floating Notes (WINT-13).
//!
//! Each panel is a thin, testable shell around a pure `zug-ai` / `zug-win`
//! engine:
//!
//! * the `*State` struct owns every mutable value, so a render is a pure
//!   function of that state;
//! * time only enters through the chat view's injected `now_ms` (sidebar
//!   stamps) — nothing here reads the wall clock, so lab replays and unit
//!   tests see identical frames;
//! * key handling is a pure [`ViewKey`] → action map (`handle_key`), and
//!   `apply` turns the action into an *outbound intent*
//!   ([`ChatOutbound`], [`CommandsOutbound`], [`NoteOutbound`]) rather than
//!   reaching for the network, the clipboard or the foreground app;
//! * side effects stay behind seams the shell injects
//!   (`&dyn TextSelectionProvider`, `&dyn SelectionReplacer`) or `zug-ai`
//!   already gates (`ZUG_DRY_RUN`, always on in lab): tests and lab assert
//!   on dry-run records, never on a live call;
//! * every colour comes from [`active_palette`] and every size from
//!   [`Tokens::get`] — no hex literal and no magic colour in this file.
//!
//! The renderers clone their display strings out of the state first, so the
//! returned element is `'static` and can be laid out headlessly by the
//! `render_tests` module.

use gpui::{
    div, px, svg, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled,
};
use zug_ai::{
    apply_fix, builtin_commands, parse_markdown, placeholders_in, render_command, AiCommand,
    AiDefaults, AiError, Block, ChatStore, Conversation, MessageRec, ModelRef, OutputMode,
    ProviderRegistry, QuickFixOutcome, QuickFixPlan, RenderedCommand, Role, SelectionReplacer,
    TemplateContext,
};
use zug_ui::{active_palette, Rgba, Tokens};
use zug_win::notes::{
    always_on_top_request, analyze_markdown, build_ai_payload, Note, OutlineHeading, TodoItem,
    WindowRequest,
};
use zug_win::selection::{SelectedText, TextSelectionProvider};

use crate::icons::UiIcon;
use crate::ui_root::{divider, empty_state, kbd_chip, kbd_combo};
use crate::{glass, gpui_color, icons};

// ── Shared keys ──

/// One keyboard event, normalized by the shell's IME/hotkey layer.
///
/// The views never see a raw `WM_KEYDOWN`/GPUI keystroke, so every key map
/// below is testable without a window or an event loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewKey {
    /// Previous row.
    Up,
    /// Next row.
    Down,
    /// Previous row (sidebar / list alias for [`ViewKey::Up`]).
    Left,
    /// Next row (alias for [`ViewKey::Down`]).
    Right,
    /// Primary action.
    Enter,
    /// Space (composer character, notes checkbox).
    Space,
    /// Secondary action (model switcher).
    Tab,
    /// Leave the panel / clear the draft.
    Escape,
    /// Delete the last character.
    Backspace,
    /// Forward delete (same map as [`ViewKey::Backspace`]).
    Delete,
    /// A printable character.
    Char(char),
    /// `Ctrl` + a letter, lowercased.
    Ctrl(char),
}

/// `cursor` clamped into `0..len` (an empty list keeps index 0).
fn clamp_cursor(cursor: usize, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        cursor.min(len - 1)
    }
}

/// `cursor` moved by `delta`, clamped to the list.
fn step_cursor(cursor: usize, delta: isize, len: usize) -> usize {
    let moved = cursor as isize + delta;
    clamp_cursor(moved.max(0) as usize, len)
}

/// `provider/model` (or just the model id when the provider is unknown).
fn short_model(reference: &ModelRef) -> String {
    let provider = reference.provider.trim();
    let model = reference.model.trim();
    if provider.is_empty() {
        model.to_owned()
    } else if model.is_empty() {
        provider.to_owned()
    } else {
        format!("{provider}/{model}")
    }
}

/// Coarse age stamp for a sidebar row (`now`, `12m`, `3h`, `2d`).
fn relative_age(now_ms: i64, then_ms: i64) -> String {
    let delta = (now_ms - then_ms).max(0);
    if delta < 60_000 {
        "now".to_owned()
    } else if delta < 3_600_000 {
        format!("{}m", delta / 60_000)
    } else if delta < 86_400_000 {
        format!("{}h", delta / 3_600_000)
    } else {
        format!("{}d", delta / 86_400_000)
    }
}

// ── Shared chrome ──

fn hairline_px() -> f32 {
    glass::hairline_thickness()
}

/// Embedded SVG tinted from the active palette.
fn palette_icon(icon: UiIcon, size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path(icons::ui_icon_path(icon))
        .size(px(size_px))
        .flex_shrink()
        .text_color(gpui_color(color))
}

/// `palette.card` panel: card radius, 1 px border, token padding.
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

/// [`card`] as a horizontal strip (composer, model bar).
fn card_row() -> Div {
    card().flex_row().items_center().justify_between()
}

/// Muted caption above a value.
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

/// Wrapped body copy in the launcher sans, never clipped mid-word.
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

/// JetBrains Mono copy (prompts, payloads, paths).
fn mono_text(text: &str, color: Rgba) -> impl IntoElement {
    let tokens = Tokens::get();
    div()
        .font_family(tokens.type_.family_mono.clone())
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

/// Right-aligned mono metadata (`now`, `12m`, `openai/gpt-4o`).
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

/// 56 px panel header: palette icon, title, mono badge.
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
                        .flex_1()
                        .min_w(px(0.0))
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(tokens.type_.row_subtitle.size))
                        .font_weight(FontWeight(400.0))
                        .text_color(gpui_color(palette.muted))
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
                .child(kbd_combo(primary_key))
                .child(div().px(px(layout.spacing[0])).child(divider_v()))
                .child(
                    div()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(tokens.type_.type_tag.size))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(palette.muted))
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

/// Scrollable body column inside a panel (children stack, overflow scrolls).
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

/// Filter / composer line: placeholder in `muted`, real text in `ink`.
fn text_line(text: &str, placeholder: &str, color: Rgba) -> impl IntoElement {
    let tokens = Tokens::get();
    let palette = active_palette();
    let (line, ink) = if text.is_empty() {
        (placeholder.to_owned(), palette.muted)
    } else {
        (text.to_owned(), color)
    };
    div()
        .flex_1()
        .min_w(px(0.0))
        .font_family(tokens.type_.family.clone())
        .text_size(px(tokens.type_.row_subtitle.size))
        .font_weight(FontWeight(400.0))
        .text_color(gpui_color(ink))
        .truncate()
        .child(line)
}

// ── AI Chat (AI-05) ──

/// Who speaks in a chat turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatRole {
    /// The person typing.
    User,
    /// The model.
    Assistant,
    /// A system / instruction turn.
    System,
}

impl ChatRole {
    /// Maps a stored [`Role`].
    pub fn from_role(role: Role) -> Self {
        match role {
            Role::User => Self::User,
            Role::Assistant => Self::Assistant,
            Role::System => Self::System,
        }
    }

    /// Display label (`You`, `Assistant`, `System`).
    pub fn label(self) -> &'static str {
        match self {
            Self::User => "You",
            Self::Assistant => "Assistant",
            Self::System => "System",
        }
    }
}

/// One rendered thread turn: plain text plus the parsed markdown blocks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatTurn {
    /// Author.
    pub role: ChatRole,
    /// Verbatim text (composer history, copy, export).
    pub text: String,
    /// Answering model, when known.
    pub model: Option<String>,
    /// Parsed markdown (`Assistant` / `System` only; empty for the user).
    pub blocks: Vec<Block>,
    /// Creation stamp (ms).
    pub at_ms: i64,
}

impl ChatTurn {
    /// Builds a turn, parsing model text into [`Block`]s so the renderer
    /// never touches raw markdown.
    pub fn new(role: ChatRole, text: impl Into<String>, model: Option<String>, at_ms: i64) -> Self {
        let text = text.into();
        let blocks = if role == ChatRole::User {
            Vec::new()
        } else {
            parse_markdown(&text).blocks
        };
        Self {
            role,
            text,
            model,
            blocks,
            at_ms,
        }
    }

    /// Builds a turn from a stored `zug-ai` message.
    pub fn from_message(record: &MessageRec) -> Self {
        Self::new(
            ChatRole::from_role(record.role),
            record.content.clone(),
            record.model.clone(),
            record.created_at_ms,
        )
    }
}

/// One history sidebar row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatSidebarRow {
    /// Conversation title.
    pub title: String,
    /// Coarse age stamp (`now`, `12m`, `3h`).
    pub meta: String,
    /// Whether the conversation is pinned.
    pub pinned: bool,
    /// Whether the sidebar cursor is on this row.
    pub selected: bool,
}

/// What a chat key press asks the view to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatAction {
    /// Send the composer text.
    Send,
    /// Start an empty thread.
    NewChat,
    /// Copy the last answer.
    CopyAnswer,
    /// Re-run the last prompt.
    Regenerate,
    /// Cycle the active model.
    NextModel,
    /// Show / hide the history sidebar (Ctrl+B).
    ToggleSidebar,
    /// Move the sidebar cursor.
    MoveSelection(isize),
    /// Append a character to the composer.
    Char(char),
    /// Drop the last composer character.
    Backspace,
    /// Drop the whole draft.
    ClearComposer,
}

/// What the shell should do after [`AiChatViewState::apply`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatOutbound {
    /// Send `prompt` through `model` and call
    /// [`AiChatViewState::complete_answer`] with the reply.
    Send {
        /// Model the request resolves to (the shell owns the live default).
        model: Option<ModelRef>,
        /// Rendered prompt.
        prompt: String,
    },
    /// Re-run the preceding user prompt.
    Regenerate {
        /// Model the request resolves to.
        model: Option<ModelRef>,
        /// The user prompt to re-send.
        prompt: String,
    },
    /// The shell writes this text to the clipboard.
    Copy(String),
}

/// Live standalone AI Chat state (AI-05).
///
/// Conversations and turns are plain `zug-ai` rows, so the shell loads them
/// with [`AiChatViewState::load_from_store`] and the view stays a pure
/// function of what it was handed. Nothing here opens a socket: a send is a
/// [`ChatOutbound`] intent.
#[derive(Clone, Debug)]
pub struct AiChatViewState {
    conversations: Vec<Conversation>,
    active: Option<i64>,
    turns: Vec<ChatTurn>,
    composer: String,
    filter: String,
    cursor: usize,
    models: Vec<ModelRef>,
    model_cursor: usize,
    sidebar_open: bool,
    pending_prompt: Option<String>,
    last_copied: Option<String>,
    notice: Option<String>,
    now_ms: i64,
}

impl Default for AiChatViewState {
    fn default() -> Self {
        Self::new()
    }
}

impl AiChatViewState {
    /// Empty chat with the history sidebar open and no model selected.
    pub fn new() -> Self {
        Self {
            conversations: Vec::new(),
            active: None,
            turns: Vec::new(),
            composer: String::new(),
            filter: String::new(),
            cursor: 0,
            models: Vec::new(),
            model_cursor: 0,
            sidebar_open: true,
            pending_prompt: None,
            last_copied: None,
            notice: None,
            now_ms: 0,
        }
    }

    /// Empty chat whose model switcher offers `models` (first one active).
    pub fn with_models(models: Vec<ModelRef>) -> Self {
        let mut state = Self::new();
        state.set_models(models);
        state
    }

    /// The live conversation list (already sorted by the store: pinned
    /// first, then most recently updated).
    pub fn conversations(&self) -> &[Conversation] {
        &self.conversations
    }

    /// The open thread.
    pub fn thread(&self) -> &[ChatTurn] {
        &self.turns
    }

    /// The draft prompt.
    pub fn composer(&self) -> &str {
        &self.composer
    }

    /// The sidebar filter text.
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// One-line status for the footer.
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// The prompt awaiting an answer, when a request is in flight.
    pub fn pending_prompt(&self) -> Option<&str> {
        self.pending_prompt.as_deref()
    }

    /// The last text handed to the clipboard ([`ChatOutbound::Copy`]).
    pub fn last_copied(&self) -> Option<&str> {
        self.last_copied.as_deref()
    }

    /// Whether the history sidebar paints.
    pub fn is_sidebar_open(&self) -> bool {
        self.sidebar_open
    }

    /// Whether an answer is still expected.
    pub fn is_pending(&self) -> bool {
        self.pending_prompt.is_some()
    }

    /// Every model the switcher offers.
    pub fn models(&self) -> &[ModelRef] {
        &self.models
    }

    /// The active model, when one is configured.
    pub fn active_model(&self) -> Option<&ModelRef> {
        self.models.get(self.model_cursor)
    }

    /// `provider/model` of the active model, or `No model`.
    pub fn model_label(&self) -> String {
        self.active_model()
            .map(short_model)
            .unwrap_or_else(|| "No model".to_owned())
    }

    /// Title of the open conversation (`New chat` when none is open).
    pub fn active_title(&self) -> String {
        self.active
            .and_then(|id| self.conversations.iter().find(|row| row.id == id))
            .map(|row| row.title.clone())
            .unwrap_or_else(|| "New chat".to_owned())
    }

    /// Footer status: the last notice, else the request / thread state.
    pub fn status_line(&self) -> String {
        if let Some(notice) = &self.notice {
            return notice.clone();
        }
        if self.pending_prompt.is_some() {
            return "Waiting for the model…".to_owned();
        }
        if self.turns.is_empty() {
            return "No messages yet · Enter sends".to_owned();
        }
        format!("{} turns · {}", self.turns.len(), self.model_label())
    }

    /// Replaces the model switcher contents (first entry becomes active).
    pub fn set_models(&mut self, models: Vec<ModelRef>) {
        self.models = models;
        self.model_cursor = 0;
    }

    /// Injects the clock used for the sidebar age stamps.
    pub fn set_now(&mut self, now_ms: i64) {
        self.now_ms = now_ms;
    }

    /// Replaces the sidebar filter (case-insensitive title match).
    pub fn set_filter(&mut self, filter: impl Into<String>) {
        self.filter = filter.into();
        self.cursor = clamp_cursor(self.cursor, self.filtered().len());
    }

    /// Replaces the draft prompt.
    pub fn set_composer(&mut self, text: impl Into<String>) {
        self.composer = text.into();
    }

    /// Appends one character to the draft.
    pub fn type_char(&mut self, character: char) {
        self.composer.push(character);
        self.notice = None;
    }

    /// Drops the last draft character.
    pub fn backspace(&mut self) {
        self.composer.pop();
        self.notice = None;
    }

    /// Drops the whole draft.
    pub fn clear_composer(&mut self) {
        self.composer.clear();
    }

    /// Conversations matching the sidebar filter, in store order.
    pub fn filtered(&self) -> Vec<&Conversation> {
        let needle = self.filter.trim().to_lowercase();
        self.conversations
            .iter()
            .filter(|row| needle.is_empty() || row.title.to_lowercase().contains(&needle))
            .collect()
    }

    /// The sidebar rows, with the cursor marked.
    pub fn sidebar_rows(&self) -> Vec<ChatSidebarRow> {
        self.filtered()
            .into_iter()
            .enumerate()
            .map(|(index, row)| ChatSidebarRow {
                title: row.title.clone(),
                meta: relative_age(self.now_ms, row.updated_at_ms),
                pinned: row.pinned,
                selected: index == self.cursor,
            })
            .collect()
    }

    /// Starts an empty thread; the conversation list is untouched (the
    /// shell creates the row once the first prompt is sent).
    pub fn new_chat(&mut self) {
        self.active = None;
        self.turns.clear();
        self.composer.clear();
        self.pending_prompt = None;
        self.notice = Some("New chat".to_owned());
    }

    /// Moves the sidebar cursor by `delta`, clamped.
    pub fn move_cursor(&mut self, delta: isize) {
        self.cursor = step_cursor(self.cursor, delta, self.filtered().len());
    }

    /// Selects the sidebar row at `index` and clears the thread; returns the
    /// conversation id so the shell can load it with
    /// [`AiChatViewState::open_conversation`].
    pub fn select_conversation(&mut self, index: usize) -> Option<i64> {
        let filtered = self.filtered();
        let row = filtered.get(index)?;
        let id = row.id;
        let title = row.title.clone();
        self.cursor = index;
        self.active = Some(id);
        self.turns.clear();
        self.pending_prompt = None;
        self.notice = Some(format!("Opened {title}"));
        Some(id)
    }

    /// Cycles to the next model in the switcher.
    pub fn cycle_model(&mut self) {
        if self.models.is_empty() {
            self.notice = Some("No models configured".to_owned());
            return;
        }
        self.model_cursor = (self.model_cursor + 1) % self.models.len();
        self.notice = Some(format!("Model {}", self.model_label()));
    }

    /// Appends the user turn and parks `pending_prompt` until
    /// [`Self::complete_answer`] arrives. Returns the prompt.
    pub fn push_user_turn(&mut self, text: impl Into<String>) -> String {
        let text = text.into();
        self.turns.push(ChatTurn::new(
            ChatRole::User,
            text.clone(),
            None,
            self.now_ms,
        ));
        self.composer.clear();
        self.pending_prompt = Some(text.clone());
        self.notice = None;
        text
    }

    /// Appends the model answer, parsed into markdown blocks.
    pub fn complete_answer(&mut self, model: &str, text: impl Into<String>) {
        let turn = ChatTurn::new(
            ChatRole::Assistant,
            text,
            Some(model.to_owned()),
            self.now_ms,
        );
        self.turns.push(turn);
        self.pending_prompt = None;
        self.notice = Some(format!("Answered by {model}"));
    }

    /// Drops the last answer and returns the prompt to re-run.
    pub fn regenerate_prompt(&mut self) -> Option<String> {
        let index = self
            .turns
            .iter()
            .rposition(|turn| turn.role == ChatRole::User)?;
        let prompt = self.turns[index].text.clone();
        self.turns.truncate(index + 1);
        self.pending_prompt = Some(prompt.clone());
        self.notice = Some("Regenerating".to_owned());
        Some(prompt)
    }

    /// The last assistant answer, if any.
    pub fn last_answer(&self) -> Option<&str> {
        self.turns
            .iter()
            .rev()
            .find(|turn| turn.role == ChatRole::Assistant)
            .map(|turn| turn.text.as_str())
    }

    /// Records the last answer for the clipboard ([`ChatOutbound::Copy`]).
    pub fn copy_last_answer(&mut self) -> Option<String> {
        let answer = self.last_answer()?.to_owned();
        self.last_copied = Some(answer.clone());
        self.notice = Some("Copied answer".to_owned());
        Some(answer)
    }

    /// Reloads the conversation list from the store, keeping the open thread
    /// when its conversation still exists.
    pub fn load_from_store(&mut self, store: &ChatStore) -> Result<(), AiError> {
        self.conversations = store.list_conversations(false)?;
        self.cursor = clamp_cursor(self.cursor, self.filtered().len());
        if let Some(id) = self.active {
            if self.conversations.iter().any(|row| row.id == id) {
                self.reload_thread(store, id)?;
            } else {
                self.active = None;
                self.turns.clear();
            }
        }
        Ok(())
    }

    /// Loads one conversation's thread and marks it active.
    pub fn open_conversation(
        &mut self,
        store: &ChatStore,
        conversation_id: i64,
    ) -> Result<(), AiError> {
        self.reload_thread(store, conversation_id)
    }

    fn reload_thread(&mut self, store: &ChatStore, conversation_id: i64) -> Result<(), AiError> {
        self.turns = store
            .messages_in(conversation_id)?
            .iter()
            .map(ChatTurn::from_message)
            .collect();
        self.active = Some(conversation_id);
        self.pending_prompt = None;
        self.cursor = self
            .filtered()
            .iter()
            .position(|row| row.id == conversation_id)
            .unwrap_or(self.cursor);
        self.cursor = clamp_cursor(self.cursor, self.filtered().len());
        Ok(())
    }

    /// Pure [`ViewKey`] → [`ChatAction`] map (`None` = unhandled).
    pub fn handle_key(&self, key: ViewKey) -> Option<ChatAction> {
        Some(match key {
            ViewKey::Enter => ChatAction::Send,
            ViewKey::Escape => ChatAction::ClearComposer,
            ViewKey::Up | ViewKey::Left => ChatAction::MoveSelection(-1),
            ViewKey::Down | ViewKey::Right => ChatAction::MoveSelection(1),
            ViewKey::Tab => ChatAction::NextModel,
            ViewKey::Space => ChatAction::Char(' '),
            ViewKey::Backspace | ViewKey::Delete => ChatAction::Backspace,
            ViewKey::Char(character) => ChatAction::Char(character),
            ViewKey::Ctrl('n') => ChatAction::NewChat,
            ViewKey::Ctrl('c') => ChatAction::CopyAnswer,
            ViewKey::Ctrl('r') => ChatAction::Regenerate,
            ViewKey::Ctrl('m') => ChatAction::NextModel,
            ViewKey::Ctrl('b') => ChatAction::ToggleSidebar,
            ViewKey::Ctrl(_) => return None,
        })
    }

    /// Applies one action, returning the intent the shell must carry out.
    pub fn apply(&mut self, action: ChatAction) -> Option<ChatOutbound> {
        match action {
            ChatAction::Char(character) => {
                self.type_char(character);
                None
            }
            ChatAction::Backspace => {
                self.backspace();
                None
            }
            ChatAction::ClearComposer => {
                self.clear_composer();
                self.notice = Some("Draft cleared".to_owned());
                None
            }
            ChatAction::MoveSelection(delta) => {
                self.move_cursor(delta);
                None
            }
            ChatAction::NextModel => {
                self.cycle_model();
                None
            }
            ChatAction::ToggleSidebar => {
                self.sidebar_open = !self.sidebar_open;
                None
            }
            ChatAction::NewChat => {
                self.new_chat();
                None
            }
            ChatAction::CopyAnswer => self.copy_last_answer().map(ChatOutbound::Copy),
            ChatAction::Send => {
                let prompt = self.composer.trim().to_owned();
                if prompt.is_empty() {
                    self.notice = Some("Type a prompt first".to_owned());
                    return None;
                }
                let model = self.active_model().cloned();
                let prompt = self.push_user_turn(prompt);
                Some(ChatOutbound::Send { model, prompt })
            }
            ChatAction::Regenerate => {
                let model = self.active_model().cloned();
                self.regenerate_prompt()
                    .map(|prompt| ChatOutbound::Regenerate { model, prompt })
            }
        }
    }
}

/// One markdown block as a GPUI element (headings scale, code and tables
/// stay mono, quotes get an accent rule).
fn render_markdown_block(block: &Block) -> Div {
    let tokens = Tokens::get();
    let palette = active_palette();
    match block {
        Block::Heading { level, text } => {
            let size = if *level <= 2 {
                tokens.type_.row_title.size
            } else {
                tokens.type_.row_subtitle.size
            };
            div()
                .flex_shrink_0()
                .font_family(tokens.type_.family.clone())
                .text_size(px(size))
                .font_weight(FontWeight(600.0))
                .text_color(gpui_color(palette.ink))
                .whitespace_normal()
                .child(text.clone())
        }
        Block::Paragraph(text) => div().flex_shrink_0().child(body_text(text, palette.ink)),
        Block::List { ordered, items } => {
            let mut list = div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap(px(tokens.layout.spacing[0]));
            for (index, item) in items.iter().enumerate() {
                let marker = if *ordered {
                    format!("{}.", index + 1)
                } else {
                    "•".to_owned()
                };
                list = list.child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(tokens.layout.spacing[1]))
                        .child(mono_meta(&marker, palette.muted))
                        .child(body_text(item, palette.ink)),
                );
            }
            list
        }
        Block::Code { language, code, .. } => div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(tokens.layout.spacing[0]))
            .p(px(tokens.layout.spacing[1]))
            .rounded(px(tokens.radii.control))
            .bg(gpui_color(palette.surface))
            .child(mono_meta(
                language.as_deref().unwrap_or("code"),
                palette.muted,
            ))
            .child(mono_text(code, palette.ink)),
        Block::Table { headers, rows } => {
            let mut table = div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap(px(tokens.layout.spacing[0]));
            table = table.child(mono_meta(&headers.join(" · "), palette.ink));
            for row in rows {
                table = table.child(mono_text(&row.join(" · "), palette.muted));
            }
            table
        }
        Block::BlockQuote(text) => div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .gap(px(tokens.layout.spacing[1]))
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(2.0))
                    .bg(gpui_color(palette.accent)),
            )
            .child(body_text(text, palette.muted)),
        Block::Mermaid { source, .. } => div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(tokens.layout.spacing[0]))
            .child(chip("Mermaid", palette.accent))
            .child(mono_text(source, palette.muted)),
        Block::ThematicBreak => div()
            .flex_shrink_0()
            .h(px(hairline_px()))
            .bg(gpui_color(palette.divider)),
    }
}

/// One thread turn: role label, model stamp and the parsed body.
fn render_chat_turn(turn: &ChatTurn) -> Div {
    let tokens = Tokens::get();
    let palette = active_palette();
    let assistant = turn.role == ChatRole::Assistant;
    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(tokens.layout.spacing[1]))
        .min_w(px(0.0));
    if assistant && !turn.blocks.is_empty() {
        for block in &turn.blocks {
            body = body.child(render_markdown_block(block));
        }
    } else {
        body = body.child(body_text(&turn.text, palette.ink));
    }
    let model = turn.model.clone().unwrap_or_default();
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap(px(tokens.layout.spacing[1]))
        .p(px(tokens.layout.spacing[2]))
        .rounded(px(tokens.radii.card))
        .bg(gpui_color(if assistant {
            palette.card
        } else {
            palette.surface
        }))
        .border(px(hairline_px()))
        .border_color(gpui_color(palette.border))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(caption(turn.role.label()))
                .child(mono_meta(&model, palette.muted)),
        )
        .child(body)
}

/// Standalone AI Chat window (AI-05): history sidebar, thread, composer.
pub fn render_ai_chat_view(state: &AiChatViewState) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();

    let rows = state.sidebar_rows();
    let turns = state.thread().to_vec();
    let title = state.active_title();
    let model = state.model_label();
    let status = state.status_line();
    let filter = state.filter().to_owned();
    let composer = state.composer().to_owned();
    let pending = state.is_pending();

    let mut history = div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .w(px(layout.window_width * 0.32))
        .min_h(px(0.0))
        .gap(px(layout.spacing[1]))
        .p(px(layout.spacing[2]));
    history = history.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(caption("History"))
            .child(mono_meta(&format!("{}", rows.len()), palette.muted)),
    );
    history = history.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .flex_shrink_0()
            .gap(px(layout.spacing[1]))
            .h(px(layout.row_height))
            .px(px(layout.spacing[1]))
            .rounded(px(tokens.radii.control))
            .bg(gpui_color(palette.surface))
            .child(palette_icon(UiIcon::Search, 12.0, palette.muted))
            .child(text_line(&filter, "Filter chats…", palette.ink)),
    );
    let mut history_list = panel_body("ai-chat-history");
    if rows.is_empty() {
        history_list = history_list.child(empty_state("No chats yet"));
    }
    for row in &rows {
        let base = list_row(row.selected)
            .child(palette_icon(
                if row.pinned {
                    UiIcon::Target
                } else {
                    UiIcon::Sparkles
                },
                13.0,
                if row.pinned {
                    palette.accent
                } else {
                    palette.muted
                },
            ))
            .child(row_title(&row.title))
            .child(mono_meta(&row.meta, palette.muted));
        history_list = history_list.child(base);
    }
    history = history.child(history_list);

    let mut thread = panel_body("ai-chat-thread");
    if turns.is_empty() {
        thread = thread.child(empty_state("No messages yet — ask something below"));
    }
    for turn in &turns {
        thread = thread.child(render_chat_turn(turn));
    }

    let composer_card = card_row()
        .flex_shrink_0()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(layout.spacing[1]))
                .child(palette_icon(UiIcon::Sparkles, 14.0, palette.presence))
                .child(text_line(&composer, "Ask anything…", palette.ink)),
        )
        .child(kbd_chip(if pending { "…" } else { "Enter" }));

    let thread_column = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .gap(px(layout.spacing[1]))
        .p(px(layout.spacing[2]))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .flex_shrink_0()
                .gap(px(layout.spacing[1]))
                .child(row_title(&title))
                .child(chip(&model, palette.muted)),
        )
        .child(thread)
        .child(composer_card);

    let mut body = div()
        .flex()
        .flex_row()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden();
    if state.is_sidebar_open() {
        body = body.child(history).child(divider_v());
    }
    body = body.child(thread_column);

    div()
        .flex()
        .flex_col()
        .size_full()
        .bg(gpui_color(palette.bg))
        .child(view_header(
            UiIcon::Sparkles,
            "AI Chat",
            &model,
            palette.accent,
        ))
        .child(divider())
        .child(body)
        .child(view_footer(
            UiIcon::Sparkles,
            status,
            "Send",
            "Enter",
            "Model",
            "Ctrl+M",
        ))
}

// ── AI Commands / Quick Fix (AI-08, AI-09) ──

/// How the last selection read went (lengths only — never the text).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionStatus {
    /// Nothing was selected.
    Missing,
    /// A selection of this many characters is in the template context.
    Captured(usize),
    /// The foreground app does not expose a selection.
    Unsupported,
    /// The automation call failed.
    Failed,
}

impl SelectionStatus {
    /// Human label for the preview card and the footer.
    pub fn label(self) -> String {
        match self {
            Self::Missing => "No selection".to_owned(),
            Self::Captured(chars) => format!("{chars} chars selected"),
            Self::Unsupported => "App has no selection".to_owned(),
            Self::Failed => "Selection read failed".to_owned(),
        }
    }
}

/// One picker row for an AI command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandRow {
    /// Command title.
    pub title: String,
    /// Short description.
    pub description: String,
    /// Output-mode chip (`Paste`, `Quick AI`, `Copy`).
    pub mode: String,
    /// Whether the template reads `{selection}`.
    pub needs_selection: bool,
    /// Whether the picker cursor is on this row.
    pub selected: bool,
}

/// The prompt preview for the highlighted command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandPreview {
    /// Command title.
    pub title: String,
    /// Short description.
    pub description: String,
    /// Output-mode chip.
    pub mode: String,
    /// Resolved model (`provider/model`) or `Default model`.
    pub model: String,
    /// The rendered prompt.
    pub prompt: String,
    /// Placeholders the template uses.
    pub placeholders: Vec<&'static str>,
}

/// What an AI-command key press asks the view to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandsAction {
    /// Move the picker cursor.
    MoveSelection(isize),
    /// Render and hand the selected command to the shell.
    Run,
    /// Plan a Quick Fix for the current selection.
    QuickFix,
    /// Ask the shell to re-read the foreground selection.
    RefreshSelection,
    /// Copy the rendered prompt.
    CopyPrompt,
    /// Append a character to the filter.
    Char(char),
    /// Drop the last filter character.
    Backspace,
    /// Clear the filter.
    ClearQuery,
}

impl CommandsAction {
    /// The output-mode chip label.
    fn mode_label(mode: OutputMode) -> &'static str {
        match mode {
            OutputMode::ReplaceSelection => "Paste",
            OutputMode::QuickAi => "Quick AI",
            OutputMode::Copy => "Copy",
        }
    }
}

/// What the shell should do after [`AiCommandsViewState::apply`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandsOutbound {
    /// Send this rendered prompt; `mode` says where the answer goes.
    Run {
        /// Command slug.
        command: String,
        /// Rendered prompt.
        prompt: String,
        /// Where the answer goes.
        mode: OutputMode,
        /// Resolved model, when configured.
        model: Option<ModelRef>,
    },
    /// Ask the model for `plan.prompt`, then call
    /// [`AiCommandsViewState::apply_fix`] with the answer.
    QuickFix {
        /// Model + prompt + the original selection.
        plan: QuickFixPlan,
    },
    /// The shell writes this text to the clipboard.
    Copy(String),
    /// Re-read the foreground selection and call
    /// [`AiCommandsViewState::capture_selection`].
    RefreshSelection,
}

/// Live AI Commands / Quick Fix state (AI-08, AI-09).
///
/// The command list is `zug-ai`'s 20 built-ins; the preview is
/// [`render_command`] over the injected [`TemplateContext`]. Nothing here
/// calls a model, injects input or writes the clipboard: an invocation is a
/// [`CommandsOutbound`], and Quick Fix goes through `zug-ai`'s dry-run gate.
#[derive(Clone, Debug)]
pub struct AiCommandsViewState {
    commands: Vec<AiCommand>,
    query: String,
    cursor: usize,
    ctx: TemplateContext,
    defaults: AiDefaults,
    registry: ProviderRegistry,
    selection: SelectionStatus,
    last_rendered: Option<RenderedCommand>,
    last_plan: Option<QuickFixPlan>,
    last_outcome: Option<QuickFixOutcome>,
    last_copied: Option<String>,
    notice: Option<String>,
}

impl Default for AiCommandsViewState {
    fn default() -> Self {
        Self::new()
    }
}

impl AiCommandsViewState {
    /// Every built-in command, no filter, empty template context.
    pub fn new() -> Self {
        Self {
            commands: builtin_commands(),
            query: String::new(),
            cursor: 0,
            ctx: TemplateContext::default(),
            defaults: AiDefaults::default(),
            registry: ProviderRegistry::empty(),
            selection: SelectionStatus::Missing,
            last_rendered: None,
            last_plan: None,
            last_outcome: None,
            last_copied: None,
            notice: None,
        }
    }

    /// Overrides the per-surface model defaults.
    pub fn with_defaults(mut self, defaults: AiDefaults) -> Self {
        self.defaults = defaults;
        self
    }

    /// Overrides the provider registry Quick Fix prices against.
    pub fn with_registry(mut self, registry: ProviderRegistry) -> Self {
        self.registry = registry;
        self
    }

    /// Every loaded command, in picker order.
    pub fn commands(&self) -> &[AiCommand] {
        &self.commands
    }

    /// The filter text.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// The template substitution values.
    pub fn context(&self) -> &TemplateContext {
        &self.ctx
    }

    /// How the last selection read went.
    pub fn selection_status(&self) -> SelectionStatus {
        self.selection
    }

    /// Human label for [`Self::selection_status`].
    pub fn selection_label(&self) -> String {
        self.selection.label()
    }

    /// The command the last [`CommandsAction::Run`] rendered.
    pub fn last_rendered(&self) -> Option<&RenderedCommand> {
        self.last_rendered.as_ref()
    }

    /// The plan the last [`CommandsAction::QuickFix`] produced.
    pub fn last_plan(&self) -> Option<&QuickFixPlan> {
        self.last_plan.as_ref()
    }

    /// The outcome of the last [`Self::apply_fix`].
    pub fn last_outcome(&self) -> Option<&QuickFixOutcome> {
        self.last_outcome.as_ref()
    }

    /// The last prompt handed to the clipboard.
    pub fn last_copied(&self) -> Option<&str> {
        self.last_copied.as_deref()
    }

    /// One-line status for the footer.
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// Footer status: the last notice, else the selection state.
    pub fn status_line(&self) -> String {
        if let Some(notice) = &self.notice {
            return notice.clone();
        }
        format!(
            "{} · {} commands",
            self.selection_label(),
            self.filtered().len()
        )
    }

    /// Replaces the filter and re-clamps the cursor.
    pub fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
        self.cursor = clamp_cursor(self.cursor, self.filtered().len());
    }

    /// Appends one filter character.
    pub fn type_char(&mut self, character: char) {
        self.query.push(character);
        self.cursor = clamp_cursor(self.cursor, self.filtered().len());
    }

    /// Drops the last filter character.
    pub fn backspace(&mut self) {
        self.query.pop();
        self.cursor = clamp_cursor(self.cursor, self.filtered().len());
    }

    /// Sets the `{clipboard}` value.
    pub fn set_clipboard(&mut self, text: impl Into<String>) {
        self.ctx.clipboard = text.into();
    }

    /// Sets the `{argument}` value.
    pub fn set_argument(&mut self, text: impl Into<String>) {
        self.ctx.argument = text.into();
    }

    /// Sets the `{browser-tab}` value.
    pub fn set_browser_tab(&mut self, text: impl Into<String>) {
        self.ctx.browser_tab = text.into();
    }

    /// Moves the picker cursor by `delta`, clamped.
    pub fn move_cursor(&mut self, delta: isize) {
        self.cursor = step_cursor(self.cursor, delta, self.filtered().len());
    }

    /// Commands matching the filter (title, description or slug).
    pub fn filtered(&self) -> Vec<&AiCommand> {
        let needle = self.query.trim().to_lowercase();
        self.commands
            .iter()
            .filter(|command| {
                needle.is_empty()
                    || command.title.to_lowercase().contains(&needle)
                    || command.description.to_lowercase().contains(&needle)
                    || command.id.contains(&needle)
            })
            .collect()
    }

    /// The highlighted command.
    pub fn selected_command(&self) -> Option<&AiCommand> {
        self.filtered().get(self.cursor).copied()
    }

    /// The picker rows, with the cursor marked.
    pub fn rows(&self) -> Vec<CommandRow> {
        self.filtered()
            .into_iter()
            .enumerate()
            .map(|(index, command)| CommandRow {
                title: command.title.clone(),
                description: command.description.clone(),
                mode: CommandsAction::mode_label(command.output_mode).to_owned(),
                needs_selection: command.prompt_template.contains("{selection}"),
                selected: index == self.cursor,
            })
            .collect()
    }

    /// The rendered preview for the highlighted command.
    pub fn preview(&self) -> Option<CommandPreview> {
        let command = self.selected_command()?;
        let rendered = render_command(command, &self.ctx, &self.defaults);
        Some(CommandPreview {
            title: command.title.clone(),
            description: command.description.clone(),
            mode: CommandsAction::mode_label(command.output_mode).to_owned(),
            model: rendered
                .model
                .as_ref()
                .map(short_model)
                .unwrap_or_else(|| "Default model".to_owned()),
            prompt: rendered.prompt,
            placeholders: placeholders_in(&command.prompt_template),
        })
    }

    /// Reads the foreground selection through `provider` (lengths only; the
    /// text never reaches a log) and stores it for `{selection}`.
    pub fn capture_selection(&mut self, provider: &dyn TextSelectionProvider) {
        match provider.read_selection() {
            SelectedText::Text(text) if !text.trim().is_empty() => {
                let chars = text.chars().count();
                self.ctx.selection = text;
                self.selection = SelectionStatus::Captured(chars);
                self.notice = Some(format!("Selection read · {chars} chars"));
            }
            SelectedText::Text(_) => {
                self.ctx.selection.clear();
                self.selection = SelectionStatus::Missing;
                self.notice = Some("Nothing selected".to_owned());
            }
            SelectedText::Unsupported => {
                self.ctx.selection.clear();
                self.selection = SelectionStatus::Unsupported;
                self.notice = Some("App has no selection".to_owned());
            }
            SelectedText::Failed(message) => {
                self.ctx.selection.clear();
                self.selection = SelectionStatus::Failed;
                self.notice = Some(format!("Selection read failed: {message}"));
            }
        }
    }

    /// Plans a Quick Fix for the current selection (cheapest model).
    pub fn plan_fix(&mut self) -> Option<QuickFixPlan> {
        match zug_ai::plan_quick_fix(&self.ctx.selection, &self.registry, &self.defaults) {
            Some(plan) => {
                self.notice = Some(format!("Quick Fix · {}", short_model(&plan.model)));
                self.last_plan = Some(plan.clone());
                Some(plan)
            }
            None => {
                self.notice = Some("Nothing selected to fix".to_owned());
                None
            }
        }
    }

    /// Replaces the selection with `fixed` through `replacer`. `zug-ai`
    /// gates this on `ZUG_DRY_RUN`, so lab / tests only record the intent.
    pub fn apply_fix(
        &mut self,
        fixed: &str,
        replacer: &dyn SelectionReplacer,
    ) -> Option<QuickFixOutcome> {
        let original = self
            .last_plan
            .as_ref()
            .map(|plan| plan.original.clone())
            .unwrap_or_else(|| self.ctx.selection.clone());
        if original.trim().is_empty() {
            self.notice = Some("Nothing selected to fix".to_owned());
            return None;
        }
        match apply_fix(&original, fixed, replacer) {
            Ok(outcome) => {
                self.notice = Some(if outcome.dry_run {
                    "Quick Fix queued (dry run)".to_owned()
                } else {
                    "Quick Fix applied".to_owned()
                });
                self.last_outcome = Some(outcome.clone());
                Some(outcome)
            }
            Err(error) => {
                self.notice = Some(format!("Quick Fix failed: {error}"));
                None
            }
        }
    }

    /// Pure [`ViewKey`] → [`CommandsAction`] map (`None` = unhandled).
    pub fn handle_key(&self, key: ViewKey) -> Option<CommandsAction> {
        Some(match key {
            ViewKey::Enter => CommandsAction::Run,
            ViewKey::Escape => CommandsAction::ClearQuery,
            ViewKey::Up | ViewKey::Left => CommandsAction::MoveSelection(-1),
            ViewKey::Down | ViewKey::Right => CommandsAction::MoveSelection(1),
            ViewKey::Space => CommandsAction::Char(' '),
            ViewKey::Backspace | ViewKey::Delete => CommandsAction::Backspace,
            ViewKey::Char(character) => CommandsAction::Char(character),
            ViewKey::Ctrl('f') => CommandsAction::QuickFix,
            ViewKey::Ctrl('r') => CommandsAction::RefreshSelection,
            ViewKey::Ctrl('c') => CommandsAction::CopyPrompt,
            ViewKey::Tab | ViewKey::Ctrl(_) => return None,
        })
    }

    /// Applies one action, returning the intent the shell must carry out.
    pub fn apply(&mut self, action: CommandsAction) -> Option<CommandsOutbound> {
        match action {
            CommandsAction::Char(character) => {
                self.type_char(character);
                None
            }
            CommandsAction::Backspace => {
                self.backspace();
                None
            }
            CommandsAction::ClearQuery => {
                self.query.clear();
                self.cursor = 0;
                None
            }
            CommandsAction::MoveSelection(delta) => {
                self.move_cursor(delta);
                None
            }
            CommandsAction::RefreshSelection => {
                self.notice = Some("Reading selection…".to_owned());
                Some(CommandsOutbound::RefreshSelection)
            }
            CommandsAction::CopyPrompt => {
                let prompt = self.preview()?.prompt;
                self.last_copied = Some(prompt.clone());
                self.notice = Some("Copied prompt".to_owned());
                Some(CommandsOutbound::Copy(prompt))
            }
            CommandsAction::QuickFix => {
                let plan = self.plan_fix()?;
                Some(CommandsOutbound::QuickFix { plan })
            }
            CommandsAction::Run => {
                let command = self.selected_command()?.clone();
                let rendered = render_command(&command, &self.ctx, &self.defaults);
                self.notice = Some(format!(
                    "{} · {}",
                    rendered.command.title,
                    CommandsAction::mode_label(rendered.output_mode)
                ));
                let outbound = CommandsOutbound::Run {
                    command: rendered.command.id.clone(),
                    prompt: rendered.prompt.clone(),
                    mode: rendered.output_mode,
                    model: rendered.model.clone(),
                };
                self.last_rendered = Some(rendered);
                Some(outbound)
            }
        }
    }
}

/// AI Commands picker (AI-08): filterable list, prompt preview, Quick Fix.
pub fn render_ai_commands_view(state: &AiCommandsViewState) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();

    let rows = state.rows();
    let preview = state.preview();
    let query = state.query().to_owned();
    let selection = state.selection_label();
    let plan = state.last_plan().map(|plan| short_model(&plan.model));
    let status = state.status_line();

    let mut list_card = card()
        .flex_shrink_0()
        .w(px(layout.window_width * 0.44))
        .min_h(px(0.0));
    list_card = list_card.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .flex_shrink_0()
            .child(caption("Prompt templates"))
            .child(mono_meta(&format!("{}", rows.len()), palette.muted)),
    );
    list_card = list_card.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .flex_shrink_0()
            .gap(px(layout.spacing[1]))
            .h(px(layout.row_height))
            .px(px(layout.spacing[1]))
            .rounded(px(tokens.radii.control))
            .bg(gpui_color(palette.surface))
            .child(palette_icon(UiIcon::Search, 12.0, palette.muted))
            .child(text_line(&query, "Filter commands…", palette.ink)),
    );
    let mut list = panel_body("ai-commands-list");
    if rows.is_empty() {
        list = list.child(empty_state("No command matches this filter"));
    }
    for row in &rows {
        list = list.child(
            list_row(row.selected)
                .child(palette_icon(
                    if row.needs_selection {
                        UiIcon::Target
                    } else {
                        UiIcon::Command
                    },
                    13.0,
                    if row.needs_selection {
                        palette.accent
                    } else {
                        palette.muted
                    },
                ))
                .child(row_title(&row.title))
                .child(chip(&row.mode, palette.muted)),
        );
    }
    list_card = list_card.child(list);

    let mut preview_card = card().flex_1().min_w(px(0.0)).min_h(px(0.0));
    match &preview {
        Some(preview) => {
            preview_card = preview_card.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .gap(px(layout.spacing[1]))
                    .child(row_title(&preview.title))
                    .child(chip(&preview.mode, palette.accent)),
            );
            preview_card = preview_card.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .child(caption(&preview.description))
                    .child(mono_meta(&preview.model, palette.muted)),
            );
            let mut placeholders = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .flex_shrink_0()
                .gap(px(layout.spacing[1]));
            for placeholder in &preview.placeholders {
                placeholders = placeholders.child(chip(placeholder, palette.muted));
            }
            if !preview.placeholders.is_empty() {
                preview_card = preview_card.child(placeholders);
            }
            preview_card = preview_card.child(
                div()
                    .id("ai-commands-prompt")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .p(px(layout.spacing[2]))
                    .rounded(px(tokens.radii.control))
                    .bg(gpui_color(palette.surface))
                    .overflow_y_scroll()
                    .child(mono_text(&preview.prompt, palette.ink)),
            );
        }
        None => {
            preview_card = preview_card.child(empty_state("Nothing to preview"));
        }
    }

    let quick_fix = card()
        .flex_shrink_0()
        .gap(px(layout.spacing[1]))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .flex_shrink_0()
                .child(caption("Quick Fix"))
                .child(mono_meta(
                    plan.as_deref().unwrap_or("needs a selection"),
                    palette.muted,
                )),
        )
        .child(body_text(&selection, palette.ink));
    preview_card = preview_card.child(quick_fix);

    div()
        .flex()
        .flex_col()
        .size_full()
        .bg(gpui_color(palette.bg))
        .child(view_header(
            UiIcon::Command,
            "AI Commands",
            &format!("{}", rows.len()),
            palette.accent,
        ))
        .child(divider())
        .child(
            div()
                .flex()
                .flex_row()
                .flex_1()
                .min_h(px(0.0))
                .gap(px(layout.spacing[2]))
                .p(px(layout.spacing[2]))
                .overflow_hidden()
                .child(list_card)
                .child(preview_card),
        )
        .child(view_footer(
            UiIcon::Command,
            status,
            "Run",
            "Enter",
            "Quick Fix",
            "Ctrl+F",
        ))
}

// ── Floating Notes (WINT-13) ──

/// One note's floating window state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteAction {
    /// Move the todo cursor.
    MoveTodo(isize),
    /// Tick / untick the highlighted todo.
    ToggleTodo,
    /// Toggle the always-on-top pin.
    ToggleAlwaysOnTop,
    /// Open the note in its own window.
    PopOut,
    /// Build the Ctrl+J send-to-AI payload.
    SendToAi,
    /// Close the floating card without saving.
    Dismiss,
}

/// What the shell should do after [`FloatingNoteState::apply`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoteOutbound {
    /// Show / re-apply the floating note window.
    Window(WindowRequest),
    /// Open the note in a standalone window.
    PopOut(WindowRequest),
    /// Hand this payload to AI Chat / Quick AI.
    AiPayload(String),
    /// Close the floating card.
    Dismiss,
}

/// Live floating-note state (WINT-13).
///
/// The note is a plain `zug-win` [`Note`] (markdown body + parsed outline and
/// todos). Ticking a todo rewrites the task marker in the body and re-runs
/// [`analyze_markdown`], so the body stays the single source of truth. No
/// window call happens here: pinning and popping out are [`NoteOutbound`]
/// intents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FloatingNoteState {
    note: Note,
    always_on_top: bool,
    cursor: usize,
    dismissed: bool,
    last_request: Option<WindowRequest>,
    ai_payload: Option<String>,
    notice: Option<String>,
}

impl FloatingNoteState {
    /// A note with no body, pinned floating.
    pub fn new(note: Note) -> Self {
        let cursor = 0;
        Self {
            note,
            always_on_top: true,
            cursor,
            dismissed: false,
            last_request: None,
            ai_payload: None,
            notice: None,
        }
    }

    /// Parses `body` into a floating note.
    pub fn from_markdown(file_name: &str, body: &str) -> Self {
        Self::new(analyze_markdown(file_name, body))
    }

    /// The note (body, outline, todos).
    pub fn note(&self) -> &Note {
        &self.note
    }

    /// The parsed task list.
    pub fn todos(&self) -> &[TodoItem] {
        &self.note.todos
    }

    /// The parsed heading outline.
    pub fn outline(&self) -> &[OutlineHeading] {
        &self.note.outline
    }

    /// Whether the floating window stays above other windows.
    pub fn always_on_top(&self) -> bool {
        self.always_on_top
    }

    /// Index of the highlighted todo.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Whether the card has been dismissed.
    pub fn dismissed(&self) -> bool {
        self.dismissed
    }

    /// The last window request handed to the shell.
    pub fn last_request(&self) -> Option<&WindowRequest> {
        self.last_request.as_ref()
    }

    /// The last Ctrl+J payload.
    pub fn ai_payload(&self) -> Option<&str> {
        self.ai_payload.as_deref()
    }

    /// One-line status for the footer.
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// Footer status: the last notice, else the todo progress.
    pub fn status_line(&self) -> String {
        if let Some(notice) = &self.notice {
            return notice.clone();
        }
        let done = self.note.todos.iter().filter(|todo| todo.done).count();
        format!(
            "{} · {done}/{} done",
            if self.always_on_top {
                "Always on top"
            } else {
                "Floating"
            },
            self.note.todos.len()
        )
    }

    /// Moves the todo cursor by `delta`, clamped.
    pub fn move_cursor(&mut self, delta: isize) {
        self.cursor = step_cursor(self.cursor, delta, self.note.todos.len());
    }

    /// Ticks / unticks todo `index` in the markdown body and re-parses.
    pub fn toggle_todo(&mut self, index: usize) -> bool {
        let Some(body) = flip_task_marker(&self.note.body, index) else {
            self.notice = Some("No todo on that row".to_owned());
            return false;
        };
        self.note = analyze_markdown(&self.note.file_name, &body);
        self.cursor = clamp_cursor(self.cursor, self.note.todos.len());
        let done = self
            .note
            .todos
            .get(index)
            .map(|todo| todo.done)
            .unwrap_or(false);
        self.notice = Some(if done {
            "Todo ticked".to_owned()
        } else {
            "Todo reopened".to_owned()
        });
        true
    }

    /// Flips the always-on-top pin and returns the window request.
    pub fn toggle_always_on_top(&mut self) -> WindowRequest {
        self.always_on_top = !self.always_on_top;
        let request = self.window_request();
        self.notice = Some(if self.always_on_top {
            "Pinned always on top".to_owned()
        } else {
            "Unpinned".to_owned()
        });
        request
    }

    /// The window request for the current pin state.
    pub fn window_request(&self) -> WindowRequest {
        let request = always_on_top_request(&self.note);
        WindowRequest {
            always_on_top: self.always_on_top,
            ..request
        }
    }

    /// Opens the note in its own window (keeps the current pin state).
    pub fn pop_out(&mut self) -> WindowRequest {
        let request = self.window_request();
        self.last_request = Some(request.clone());
        self.notice = Some("Popped out".to_owned());
        request
    }

    /// Builds the Ctrl+J send-to-AI payload.
    pub fn send_to_ai(&mut self, extra: &str) -> String {
        let payload = build_ai_payload(&self.note, extra);
        self.ai_payload = Some(payload.clone());
        self.notice = Some("Sent to AI".to_owned());
        payload
    }

    /// Pure [`ViewKey`] → [`NoteAction`] map (`None` = unhandled).
    pub fn handle_key(&self, key: ViewKey) -> Option<NoteAction> {
        Some(match key {
            ViewKey::Up | ViewKey::Left => NoteAction::MoveTodo(-1),
            ViewKey::Down | ViewKey::Right => NoteAction::MoveTodo(1),
            ViewKey::Space | ViewKey::Enter => NoteAction::ToggleTodo,
            ViewKey::Escape => NoteAction::Dismiss,
            ViewKey::Ctrl('t') => NoteAction::ToggleAlwaysOnTop,
            ViewKey::Ctrl('p') => NoteAction::PopOut,
            ViewKey::Ctrl('j') => NoteAction::SendToAi,
            ViewKey::Tab
            | ViewKey::Backspace
            | ViewKey::Delete
            | ViewKey::Char(_)
            | ViewKey::Ctrl(_) => return None,
        })
    }

    /// Applies one action, returning the intent the shell must carry out.
    pub fn apply(&mut self, action: NoteAction) -> Option<NoteOutbound> {
        match action {
            NoteAction::MoveTodo(delta) => {
                self.move_cursor(delta);
                None
            }
            NoteAction::ToggleTodo => {
                let cursor = self.cursor;
                self.toggle_todo(cursor);
                None
            }
            NoteAction::ToggleAlwaysOnTop => {
                Some(NoteOutbound::Window(self.toggle_always_on_top()))
            }
            NoteAction::PopOut => Some(NoteOutbound::PopOut(self.pop_out())),
            NoteAction::SendToAi => Some(NoteOutbound::AiPayload(self.send_to_ai(""))),
            NoteAction::Dismiss => {
                self.dismissed = true;
                self.notice = Some("Dismissed".to_owned());
                Some(NoteOutbound::Dismiss)
            }
        }
    }
}

/// Rewrites task marker `index` in `body` (`- [ ]` ⇄ `- [x]`), keeping
/// indentation, bullet style and the rest of every line untouched.
///
/// `None` when the body has fewer task-list items than `index + 1`, so a
/// stale cursor is a no-op instead of a mangled file.
fn flip_task_marker(body: &str, index: usize) -> Option<String> {
    let mut out = String::with_capacity(body.len());
    let mut seen = 0usize;
    let mut flipped = false;
    for line in body.split_inclusive('\n') {
        let (content, newline) = match line.strip_suffix('\n') {
            Some(content) => (content, "\n"),
            None => (line, ""),
        };
        let rewritten = match task_parts(content) {
            Some((prefix, done, rest)) if seen == index => {
                seen += 1;
                flipped = true;
                let marker = if done { "[ ]" } else { "[x]" };
                format!("{prefix}{marker}{rest}")
            }
            Some(_) => {
                seen += 1;
                content.to_owned()
            }
            None => content.to_owned(),
        };
        out.push_str(&rewritten);
        out.push_str(newline);
    }
    if flipped {
        Some(out)
    } else {
        None
    }
}

/// Splits `- [ ] text` into (prefix up to the marker, done, rest).
fn task_parts(line: &str) -> Option<(&str, bool, &str)> {
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    let mut characters = trimmed.char_indices();
    let (_, bullet) = characters.next()?;
    if !matches!(bullet, '-' | '*' | '+') {
        return None;
    }
    let (space_at, _) = characters
        .next()
        .filter(|(_, character)| *character == ' ')?;
    let boxed = space_at + 1;
    let rest = &trimmed[boxed..];
    let (done, after) = match rest.strip_prefix("[ ]") {
        Some(after) => (false, after),
        None => (
            true,
            rest.strip_prefix("[x]")
                .or_else(|| rest.strip_prefix("[X]"))?,
        ),
    };
    let marker_at = indent + boxed;
    Some((&line[..marker_at], done, after))
}

/// One todo row: checkbox plus label, `accent_soft` when highlighted.
fn render_todo_row(done: bool, text: &str, selected: bool) -> Div {
    let tokens = Tokens::get();
    let palette = active_palette();
    let checkbox = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .w(px(14.0))
        .h(px(14.0))
        .rounded(px(tokens.radii.control))
        .border(px(hairline_px()));
    let checkbox = if done {
        checkbox
            .bg(gpui_color(palette.accent))
            .border_color(gpui_color(palette.accent))
            .child(
                div()
                    .font_family(tokens.type_.family_mono.clone())
                    .text_size(px(tokens.type_.section_header.size))
                    .text_color(gpui_color(palette.accent_ink))
                    .child("✓"),
            )
    } else {
        checkbox.border_color(gpui_color(palette.border))
    };
    list_row(selected)
        .child(checkbox)
        .child(row_title(text))
        .child(mono_meta(
            if done { "done" } else { "open" },
            if done { palette.muted } else { palette.accent },
        ))
}

/// Floating note card (WINT-13): title, pin chip, todos, outline, footer.
pub fn render_floating_note_card(state: &FloatingNoteState) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();

    let title = state.note().title.clone();
    let body = state.note().body.clone();
    let todos = state.todos().to_vec();
    let outline = state.outline().to_vec();
    let cursor = state.cursor();
    let pin = if state.always_on_top() {
        "Always on top"
    } else {
        "Floating"
    };
    let status = state.status_line();

    let mut body_column = panel_body("floating-note-body");
    if todos.is_empty() {
        body_column = body_column.child(empty_state("No todos — write `- [ ] task`"));
    }
    for (index, todo) in todos.iter().enumerate() {
        body_column = body_column.child(render_todo_row(todo.done, &todo.text, index == cursor));
    }
    if !outline.is_empty() {
        let mut headings = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .flex_shrink_0()
            .gap(px(layout.spacing[1]));
        for heading in &outline {
            headings = headings.child(chip(&heading.text, palette.muted));
        }
        body_column = body_column.child(headings);
    }
    body_column = body_column.child(
        div()
            .flex_shrink_0()
            .child(body_text(body.trim(), palette.muted)),
    );

    div()
        .flex()
        .flex_col()
        .w(px(layout.window_width * 0.46))
        .h(px(layout.window_height * 0.62))
        .rounded(px(tokens.radii.modal))
        .bg(gpui_color(palette.card))
        .border(px(hairline_px()))
        .border_color(gpui_color(palette.border))
        .overflow_hidden()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .gap(px(layout.spacing[2]))
                .h(px(layout.search_bar_height))
                .px(px(layout.spacing[3]))
                .child(palette_icon(UiIcon::Snippet, 16.0, palette.accent))
                .child(row_title(&title))
                .child(chip(pin, palette.muted)),
        )
        .child(divider())
        .child(body_column)
        .child(view_footer(
            UiIcon::Snippet,
            status,
            "Pop out",
            "Ctrl+P",
            "Pin",
            "Ctrl+T",
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zug_ai::config::{ModelEntry, ModelPricing, ProviderEntry};
    use zug_win::selection::FakeTextSelection;

    /// Runs `body` with lab mode on (so every action is a dry run) and the
    /// dry-run log cleared, restoring both afterwards.
    fn with_lab<T>(body: impl FnOnce() -> T) -> T {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let out = body();
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior_flag);
        out
    }

    /// Records every `replace` call so the dry-run gate is provable.
    #[derive(Default)]
    struct RecordingReplacer {
        calls: std::sync::Mutex<Vec<(String, String)>>,
    }

    impl RecordingReplacer {
        fn calls(&self) -> Vec<(String, String)> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl SelectionReplacer for RecordingReplacer {
        fn replace(&self, original: &str, fixed: &str) -> Result<(), AiError> {
            self.calls
                .lock()
                .unwrap()
                .push((original.to_owned(), fixed.to_owned()));
            Ok(())
        }
    }

    fn registry_with(model: &str, price: f64) -> ProviderRegistry {
        ProviderRegistry::from_entries(vec![ProviderEntry {
            id: "openai".to_owned(),
            name: "OpenAI".to_owned(),
            base_url: String::new(),
            kind: "openai".to_owned(),
            models: vec![ModelEntry {
                id: model.to_owned(),
                capabilities: Default::default(),
                pricing: ModelPricing {
                    input_per_mtok: Some(price),
                    output_per_mtok: Some(price),
                    currency: "USD".to_owned(),
                },
                enabled: true,
            }],
        }])
    }

    fn conversation(id: i64, title: &str, pinned: bool, updated_at_ms: i64) -> Conversation {
        Conversation {
            id,
            title: title.to_owned(),
            project_id: None,
            pinned,
            archived: false,
            deleted: false,
            deleted_at_ms: None,
            created_at_ms: updated_at_ms,
            updated_at_ms,
        }
    }

    fn chat_with_rows() -> AiChatViewState {
        let mut state = AiChatViewState::with_models(vec![
            ModelRef::new("openai", "gpt-4o"),
            ModelRef::new("anthropic", "claude-sonnet-4"),
        ]);
        state.set_now(10 * 60_000);
        state.conversations = vec![
            conversation(1, "Release notes", true, 10 * 60_000 - 30_000),
            conversation(2, "SQLite tuning", false, 10 * 60_000 - 2 * 3_600_000),
        ];
        state
    }

    // ── chat ──

    #[test]
    fn new_chat_clears_thread_and_composer() {
        let mut state = chat_with_rows();
        state.apply(ChatAction::Char('h'));
        state.apply(ChatAction::Char('i'));
        assert_eq!(state.composer(), "hi");
        assert!(state.apply(ChatAction::Send).is_some());
        assert_eq!(state.thread().len(), 1);
        state.apply(ChatAction::NewChat);
        assert!(state.thread().is_empty());
        assert_eq!(state.composer(), "");
        assert_eq!(state.notice(), Some("New chat"));
        assert!(!state.is_pending());
    }

    #[test]
    fn typing_backspace_and_clear_track_the_draft() {
        let mut state = AiChatViewState::new();
        for character in "hello".chars() {
            state.apply(ChatAction::Char(character));
        }
        assert_eq!(state.composer(), "hello");
        state.apply(ChatAction::Backspace);
        assert_eq!(state.composer(), "hell");
        state.apply(ChatAction::ClearComposer);
        assert_eq!(state.composer(), "");
        assert!(state.notice().is_some());
    }

    #[test]
    fn send_records_a_pending_turn_and_outbound_prompt() {
        let mut state = chat_with_rows();
        state.set_composer("  summarize this  ");
        let outbound = state.apply(ChatAction::Send).expect("send is an intent");
        match outbound {
            ChatOutbound::Send { model, prompt } => {
                assert_eq!(prompt, "summarize this", "the prompt is trimmed");
                assert_eq!(model, Some(ModelRef::new("openai", "gpt-4o")));
            }
            other => panic!("unexpected outbound {other:?}"),
        }
        assert_eq!(state.thread().len(), 1);
        assert_eq!(state.thread()[0].role, ChatRole::User);
        assert!(state.is_pending());
        assert_eq!(state.composer(), "");
    }

    #[test]
    fn send_without_a_draft_is_a_no_op() {
        let mut state = AiChatViewState::new();
        assert_eq!(state.apply(ChatAction::Send), None);
        assert!(state.thread().is_empty());
        assert_eq!(state.notice(), Some("Type a prompt first"));
    }

    #[test]
    fn answers_parse_into_markdown_blocks_for_assistant_only() {
        let mut state = AiChatViewState::new();
        state.push_user_turn("what changed?");
        state.complete_answer(
            "openai/gpt-4o",
            "## Summary\n\n- faster\n- smaller\n\n```rust\nlet x = 1;\n```",
        );
        assert_eq!(state.thread().len(), 2);
        assert!(state.thread()[0].blocks.is_empty(), "user text stays plain");
        let blocks = &state.thread()[1].blocks;
        assert!(blocks
            .iter()
            .any(|block| matches!(block, Block::Heading { level: 2, .. })));
        assert!(blocks
            .iter()
            .any(|block| matches!(block, Block::List { .. })));
        assert!(blocks
            .iter()
            .any(|block| matches!(block, Block::Code { .. })));
        assert!(!state.is_pending());
        assert_eq!(state.notice(), Some("Answered by openai/gpt-4o"));
    }

    #[test]
    fn regenerate_drops_the_last_answer_and_returns_the_prompt() {
        let mut state = AiChatViewState::new();
        state.push_user_turn("first");
        state.complete_answer("m", "answer one");
        state.push_user_turn("second");
        state.complete_answer("m", "answer two");
        assert_eq!(state.thread().len(), 4);
        let outbound = state.apply(ChatAction::Regenerate).expect("regen intent");
        match outbound {
            ChatOutbound::Regenerate { prompt, .. } => assert_eq!(prompt, "second"),
            other => panic!("unexpected outbound {other:?}"),
        }
        assert_eq!(state.thread().len(), 3, "only the last answer is dropped");
        assert_eq!(state.last_answer(), Some("answer one"));
        assert!(state.is_pending());
    }

    #[test]
    fn copy_targets_the_last_assistant_answer() {
        let mut state = AiChatViewState::new();
        assert_eq!(state.apply(ChatAction::CopyAnswer), None, "nothing to copy");
        state.push_user_turn("q");
        state.complete_answer("m", "the answer");
        match state.apply(ChatAction::CopyAnswer) {
            Some(ChatOutbound::Copy(text)) => assert_eq!(text, "the answer"),
            other => panic!("unexpected outbound {other:?}"),
        }
        assert_eq!(state.last_copied(), Some("the answer"));
    }

    #[test]
    fn sidebar_filter_selection_and_cursor_stay_in_range() {
        let mut state = chat_with_rows();
        assert_eq!(state.sidebar_rows().len(), 2);
        assert!(state.sidebar_rows()[0].selected);
        assert_eq!(state.sidebar_rows()[0].meta, "now");
        assert_eq!(state.sidebar_rows()[1].meta, "2h");

        state.set_filter("sqlite");
        assert_eq!(state.filtered().len(), 1);
        assert_eq!(state.filtered()[0].id, 2, "the filter narrowed the list");
        assert_eq!(state.sidebar_rows()[0].title, "SQLite tuning");

        // The cursor clamps when the filter shrinks the list.
        state.set_filter("");
        state.move_cursor(9);
        assert_eq!(
            state.sidebar_rows().iter().filter(|r| r.selected).count(),
            1
        );
        assert!(state.sidebar_rows()[1].selected);
        state.move_cursor(9);
        assert!(state.sidebar_rows()[1].selected, "clamped at the end");

        assert_eq!(state.select_conversation(1), Some(2));
        assert_eq!(state.active_title(), "SQLite tuning");
        assert_eq!(state.select_conversation(9), None);
    }

    #[test]
    fn model_switch_cycles_and_reports_the_label() {
        let mut state = chat_with_rows();
        assert_eq!(state.model_label(), "openai/gpt-4o");
        state.apply(ChatAction::NextModel);
        assert_eq!(state.model_label(), "anthropic/claude-sonnet-4");
        state.apply(ChatAction::NextModel);
        assert_eq!(state.model_label(), "openai/gpt-4o", "wraps around");
        let mut bare = AiChatViewState::new();
        bare.apply(ChatAction::NextModel);
        assert_eq!(bare.model_label(), "No model");
        assert_eq!(bare.notice(), Some("No models configured"));
    }

    #[test]
    fn keys_map_to_chat_actions_and_sidebar_toggles() {
        let state = AiChatViewState::new();
        assert_eq!(state.handle_key(ViewKey::Enter), Some(ChatAction::Send));
        assert_eq!(
            state.handle_key(ViewKey::Ctrl('n')),
            Some(ChatAction::NewChat)
        );
        assert_eq!(
            state.handle_key(ViewKey::Ctrl('c')),
            Some(ChatAction::CopyAnswer)
        );
        assert_eq!(
            state.handle_key(ViewKey::Ctrl('r')),
            Some(ChatAction::Regenerate)
        );
        assert_eq!(state.handle_key(ViewKey::Tab), Some(ChatAction::NextModel));
        assert_eq!(
            state.handle_key(ViewKey::Char('q')),
            Some(ChatAction::Char('q'))
        );
        assert_eq!(state.handle_key(ViewKey::Ctrl('x')), None);

        let mut state = AiChatViewState::new();
        assert!(state.is_sidebar_open());
        state.apply(ChatAction::ToggleSidebar);
        assert!(!state.is_sidebar_open());
    }

    #[test]
    fn store_round_trip_lists_and_opens_conversations() {
        let mut store = ChatStore::open_in_memory().expect("in-memory chat store");
        let id = store
            .create_conversation("First chat", None)
            .expect("conversation");
        store
            .add_root_message(id, Role::User, "hello", None)
            .expect("user turn");
        store
            .add_root_message(id, Role::Assistant, "**hi** there", Some("m".to_owned()))
            .expect("assistant turn");

        let mut state = AiChatViewState::new();
        state.load_from_store(&store).expect("list conversations");
        assert_eq!(state.conversations().len(), 1);
        assert!(state.thread().is_empty(), "no thread until one is opened");
        state.open_conversation(&store, id).expect("open thread");
        assert_eq!(state.thread().len(), 2);
        assert_eq!(state.thread()[1].role, ChatRole::Assistant);
        assert_eq!(state.active_title(), "First chat");
        assert!(state.sidebar_rows()[0].selected);
    }

    // ── commands ──

    #[test]
    fn every_builtin_command_is_listed_and_filterable() {
        let mut state = AiCommandsViewState::new();
        assert_eq!(state.rows().len(), 20, "the spec ships 20 built-ins");
        assert!(state.rows()[0].selected);

        state.set_query("grammar");
        let titles: Vec<String> = state.rows().into_iter().map(|row| row.title).collect();
        assert!(titles.iter().any(|title| title == "Fix Grammar"));
        assert!(titles.len() < 20);

        state.set_query("");
        state.set_query("summar");
        assert!(state
            .rows()
            .iter()
            .all(|row| row.title.to_lowercase().contains("summar")));
        state.set_query("zzz-no-command");
        assert!(state.rows().is_empty());
        assert!(state.preview().is_none());
    }

    #[test]
    fn cursor_clamps_and_rows_follow_the_filter() {
        let mut state = AiCommandsViewState::new();
        state.move_cursor(5);
        assert!(state.rows()[5].selected);
        state.move_cursor(-9);
        assert!(state.rows()[0].selected);
        state.move_cursor(99);
        let rows = state.rows();
        assert!(rows[rows.len() - 1].selected);
        state.set_query("translate");
        assert!(state.rows()[0].selected, "the filter re-clamps the cursor");
        let remaining = state.rows().len();
        assert!(remaining > 0);
    }

    #[test]
    fn preview_renders_placeholders_from_the_context() {
        let mut state = AiCommandsViewState::new();
        state.set_query("fix-grammar");
        state.set_argument("2");
        state.set_clipboard("clip text");
        assert_eq!(
            state.selected_command().map(|c| c.id.as_str()),
            Some("fix-grammar")
        );
        state.ctx.selection = "teh cat".to_owned();
        let preview = state.preview().expect("a preview for the selection");
        assert_eq!(preview.mode, "Paste");
        assert!(preview.prompt.contains("teh cat"));
        assert_eq!(preview.placeholders, vec!["{selection}"]);
        assert_eq!(preview.model, "Default model");
    }

    #[test]
    fn capture_selection_reads_the_provider_and_never_logs_text() {
        let mut state = AiCommandsViewState::new();
        let provider = FakeTextSelection {
            result: SelectedText::Text("hello world".to_owned()),
        };
        state.capture_selection(&provider);
        assert_eq!(state.selection_status(), SelectionStatus::Captured(11));
        assert_eq!(state.selection_label(), "11 chars selected");
        assert_eq!(state.context().selection, "hello world");
        assert!(state.notice().unwrap().contains("11 chars"));
        assert!(!state.notice().unwrap().contains("hello"));

        state.capture_selection(&FakeTextSelection {
            result: SelectedText::Text(String::new()),
        });
        assert_eq!(state.selection_status(), SelectionStatus::Missing);

        state.capture_selection(&FakeTextSelection {
            result: SelectedText::Unsupported,
        });
        assert_eq!(state.selection_status(), SelectionStatus::Unsupported);

        state.capture_selection(&FakeTextSelection {
            result: SelectedText::Failed("UIA unavailable".to_owned()),
        });
        assert_eq!(state.selection_status(), SelectionStatus::Failed);
    }

    #[test]
    fn quick_fix_plans_only_with_a_selection_and_prices_the_model() {
        let mut state = AiCommandsViewState::new().with_registry(registry_with("gpt-4o-mini", 1.0));
        assert!(state.plan_fix().is_none(), "blank selection");
        assert_eq!(state.notice(), Some("Nothing selected to fix"));

        state.ctx.selection = "teh cat".to_owned();
        let plan = state.plan_fix().expect("a plan for the selection");
        assert_eq!(plan.model, ModelRef::new("openai", "gpt-4o-mini"));
        assert!(plan.prompt.contains("teh cat"));
        assert_eq!(
            state.last_plan().map(|p| p.original.as_str()),
            Some("teh cat")
        );
    }

    #[test]
    fn apply_fix_is_dry_run_gated_in_lab() {
        with_lab(|| {
            let mut state = AiCommandsViewState::new().with_registry(registry_with("m", 1.0));
            state.ctx.selection = "teh cat".to_owned();
            let plan = state.plan_fix().expect("plan");
            let replacer = RecordingReplacer::default();
            let outcome = state
                .apply_fix("the cat", &replacer)
                .expect("dry-run outcome");
            assert!(outcome.dry_run, "lab never touches the foreground app");
            assert!(!outcome.applied);
            assert!(replacer.calls().is_empty(), "the replacer never runs");
            assert_eq!(plan.original, "teh cat");
            assert_eq!(state.notice(), Some("Quick Fix queued (dry run)"));
            assert_eq!(state.last_outcome(), Some(&outcome));
        });
    }

    #[test]
    fn run_apply_and_copy_produce_outbound_intents() {
        let mut state = AiCommandsViewState::new();
        state.set_query("summarize");
        state.ctx.selection = "a long text".to_owned();
        let outbound = state.apply(CommandsAction::Run).expect("run intent");
        match outbound {
            CommandsOutbound::Run {
                command,
                prompt,
                mode,
                model,
            } => {
                assert_eq!(command, "summarize");
                assert!(prompt.contains("a long text"));
                assert_eq!(mode, OutputMode::QuickAi);
                assert_eq!(model, None);
            }
            other => panic!("unexpected outbound {other:?}"),
        }
        assert!(state.last_rendered().is_some());

        match state.apply(CommandsAction::CopyPrompt) {
            Some(CommandsOutbound::Copy(prompt)) => assert!(prompt.contains("a long text")),
            other => panic!("unexpected outbound {other:?}"),
        }
        assert!(state.last_copied().is_some());

        assert_eq!(
            state.apply(CommandsAction::RefreshSelection),
            Some(CommandsOutbound::RefreshSelection)
        );
        assert_eq!(state.notice(), Some("Reading selection…"));
    }

    #[test]
    fn keys_map_to_command_actions() {
        let state = AiCommandsViewState::new();
        assert_eq!(state.handle_key(ViewKey::Enter), Some(CommandsAction::Run));
        assert_eq!(
            state.handle_key(ViewKey::Ctrl('f')),
            Some(CommandsAction::QuickFix)
        );
        assert_eq!(
            state.handle_key(ViewKey::Ctrl('r')),
            Some(CommandsAction::RefreshSelection)
        );
        assert_eq!(
            state.handle_key(ViewKey::Ctrl('c')),
            Some(CommandsAction::CopyPrompt)
        );
        assert_eq!(
            state.handle_key(ViewKey::Escape),
            Some(CommandsAction::ClearQuery)
        );
        assert_eq!(
            state.handle_key(ViewKey::Down),
            Some(CommandsAction::MoveSelection(1))
        );
        assert_eq!(state.handle_key(ViewKey::Tab), None);

        let mut state = AiCommandsViewState::new();
        for character in "fix".chars() {
            state.apply(CommandsAction::Char(character));
        }
        assert_eq!(state.query(), "fix");
        state.apply(CommandsAction::Backspace);
        assert_eq!(state.query(), "fi");
        state.apply(CommandsAction::ClearQuery);
        assert_eq!(state.query(), "");
        assert_eq!(state.rows().len(), 20);
    }

    // ── notes ──

    const NOTE_BODY: &str = "# Groceries\n\n- [ ] milk\n- [x] eggs\n- [ ] bread\n";

    #[test]
    fn toggling_a_todo_rewrites_the_marker_and_reraises_the_note() {
        let mut state = FloatingNoteState::from_markdown("groceries.md", NOTE_BODY);
        assert_eq!(state.note().title, "Groceries");
        assert_eq!(state.todos().len(), 3);
        assert_eq!(state.todos()[0].text, "milk");
        assert!(!state.todos()[0].done);

        assert!(state.toggle_todo(0));
        assert!(state.todos()[0].done);
        assert!(state.note().body.contains("- [x] milk"));
        assert_eq!(state.notice(), Some("Todo ticked"));

        assert!(state.toggle_todo(1));
        assert!(!state.todos()[1].done, "an existing tick reopens");
        assert!(state.note().body.contains("- [ ] eggs"));
        assert!(
            state.note().body.contains("- [x] milk"),
            "other rows untouched"
        );

        assert_eq!(state.notice(), Some("Todo reopened"));
        let progress =
            FloatingNoteState::from_markdown("g.md", "- [x] milk\n- [ ] eggs\n- [ ] bread\n");
        assert_eq!(progress.status_line(), "Always on top · 1/3 done");
    }

    #[test]
    fn toggling_a_missing_todo_is_a_no_op() {
        let mut state = FloatingNoteState::from_markdown("g.md", NOTE_BODY);
        assert!(!state.toggle_todo(7));
        assert_eq!(state.note().body, NOTE_BODY);
        assert_eq!(state.notice(), Some("No todo on that row"));

        let mut blank = FloatingNoteState::from_markdown("b.md", "# Nothing\n\nplain body\n");
        assert!(blank.todos().is_empty());
        assert!(!blank.toggle_todo(0));
    }

    #[test]
    fn always_on_top_toggles_the_window_request_flag() {
        let mut state = FloatingNoteState::from_markdown("g.md", NOTE_BODY);
        assert!(state.always_on_top());
        let request = state.toggle_always_on_top();
        assert!(!request.always_on_top);
        assert!(!state.always_on_top());
        assert_eq!(request.title, "Groceries");
        assert!(request.body.contains("- [ ] milk"));
        let request = state.toggle_always_on_top();
        assert!(request.always_on_top);
        assert_eq!(state.notice(), Some("Pinned always on top"));
    }

    #[test]
    fn pop_out_keeps_the_pin_state_and_is_recorded() {
        let mut state = FloatingNoteState::from_markdown("g.md", NOTE_BODY);
        state.toggle_always_on_top();
        match state.apply(NoteAction::PopOut) {
            Some(NoteOutbound::PopOut(request)) => {
                assert!(!request.always_on_top, "pop-out honours the unpinned state");
            }
            other => panic!("unexpected outbound {other:?}"),
        }
        assert_eq!(
            state.last_request().map(|r| r.title.clone()),
            Some("Groceries".to_owned())
        );
        assert_eq!(state.notice(), Some("Popped out"));
    }

    #[test]
    fn send_to_ai_builds_the_payload_and_dismiss_closes() {
        let mut state = FloatingNoteState::from_markdown("g.md", NOTE_BODY);
        match state.apply(NoteAction::SendToAi) {
            Some(NoteOutbound::AiPayload(payload)) => {
                assert!(payload.starts_with("# Groceries"));
                assert!(payload.contains("- [ ] milk"));
                assert!(payload.contains("- [x] eggs"));
            }
            other => panic!("unexpected outbound {other:?}"),
        }
        assert!(state.ai_payload().is_some());
        assert!(!state.dismissed());
        assert_eq!(
            state.apply(NoteAction::Dismiss),
            Some(NoteOutbound::Dismiss)
        );
        assert!(state.dismissed());
    }

    #[test]
    fn note_keys_move_the_cursor_and_map_the_actions() {
        let mut state = FloatingNoteState::from_markdown("g.md", NOTE_BODY);
        assert_eq!(
            state.handle_key(ViewKey::Space),
            Some(NoteAction::ToggleTodo)
        );
        assert_eq!(
            state.handle_key(ViewKey::Ctrl('j')),
            Some(NoteAction::SendToAi)
        );
        assert_eq!(
            state.handle_key(ViewKey::Ctrl('t')),
            Some(NoteAction::ToggleAlwaysOnTop)
        );
        assert_eq!(
            state.handle_key(ViewKey::Ctrl('p')),
            Some(NoteAction::PopOut)
        );
        assert_eq!(state.handle_key(ViewKey::Char('x')), None);

        assert_eq!(state.cursor(), 0);
        state.apply(NoteAction::MoveTodo(1));
        assert_eq!(state.cursor(), 1);
        state.apply(NoteAction::MoveTodo(-9));
        assert_eq!(state.cursor(), 0);
        state.apply(NoteAction::MoveTodo(99));
        assert_eq!(state.cursor(), 2, "clamped to the last todo");
        state.apply(NoteAction::ToggleTodo);
        assert!(
            state.todos()[2].done,
            "the keyboard path ticks the cursor row"
        );
    }

    #[test]
    fn task_parts_accepts_bullets_and_rejects_prose() {
        assert_eq!(task_parts("- [ ] milk"), Some(("- ", false, " milk")));
        assert_eq!(task_parts("  * [x] eggs"), Some(("  * ", true, " eggs")));
        assert_eq!(task_parts("+ [X] toast"), Some(("+ ", true, " toast")));
        assert_eq!(task_parts("plain prose"), None);
        assert_eq!(task_parts("-text"), None);
        assert_eq!(flip_task_marker("no tasks", 0), None);
    }

    // ── stamps ──

    #[test]
    fn relative_age_and_short_model_stay_compact() {
        assert_eq!(relative_age(1_000, 0), "now");
        assert_eq!(relative_age(5 * 60_000, 0), "5m");
        assert_eq!(relative_age(3 * 3_600_000, 0), "3h");
        assert_eq!(relative_age(2 * 86_400_000, 0), "2d");
        assert_eq!(relative_age(0, 5_000), "now", "future stamps clamp");
        assert_eq!(short_model(&ModelRef::new("", "m")), "m");
        assert_eq!(short_model(&ModelRef::new("p", "")), "p");
        assert_eq!(short_model(&ModelRef::new("p", "m")), "p/m");
    }
}

#[cfg(test)]
mod render_tests {
    use super::*;
    use gpui::{
        px, AppContext as _, Bounds, IntoElement, Render, TestAppContext, Window, WindowBounds,
        WindowOptions,
    };
    use zug_ui::{ThemeMode, ThemeTestGuard};

    struct ChatSurface {
        state: AiChatViewState,
    }

    impl Render for ChatSurface {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            render_ai_chat_view(&self.state)
        }
    }

    struct CommandsSurface {
        state: AiCommandsViewState,
    }

    impl Render for CommandsSurface {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            render_ai_commands_view(&self.state)
        }
    }

    struct NoteSurface {
        state: FloatingNoteState,
    }

    impl Render for NoteSurface {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            render_floating_note_card(&self.state)
        }
    }

    fn open_surface<T: Render + 'static>(cx: &mut TestAppContext, surface: T) -> (f32, f32) {
        let options = cx.update(|cx| WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                gpui::size(px(750.0), px(474.0)),
                cx,
            ))),
            ..crate::window_options(cx)
        });
        let handle = cx
            .update(|cx| cx.open_window(options, |_, cx| cx.new(|_| surface)))
            .expect("open the AI / notes view headlessly");
        let bounds = handle
            .update(cx, |_, window, _| window.bounds())
            .expect("read the opened window bounds");
        (f32::from(bounds.size.width), f32::from(bounds.size.height))
    }

    fn chat_state() -> AiChatViewState {
        let mut state = AiChatViewState::with_models(vec![ModelRef::new("openai", "gpt-4o")]);
        state.set_now(60 * 60_000);
        let id = 7;
        state.conversations.push(Conversation {
            id,
            title: "Release notes".to_owned(),
            project_id: None,
            pinned: true,
            archived: false,
            deleted: false,
            deleted_at_ms: None,
            created_at_ms: 0,
            updated_at_ms: 60 * 60_000 - 90_000,
        });
        state.active = Some(id);
        state.push_user_turn("Summarize the changelog");
        state.complete_answer(
            "openai/gpt-4o",
            "## Highlights\n\n- Faster search\n- Blue glass\n\n| key | value |\n| --- | --- |\n| rows | 40 |\n\n```rust\nlet rows = 40;\n```\n\n> quoted note\n\n---\n\n**done**",
        );
        state
    }

    #[test]
    fn chat_view_lays_out_populated_and_empty_in_both_themes() {
        let mut cx = TestAppContext::single();
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let _guard = ThemeTestGuard::set(mode);
            assert_eq!(
                open_surface(
                    &mut cx,
                    ChatSurface {
                        state: chat_state()
                    }
                ),
                (750.0, 474.0)
            );
            let mut collapsed = chat_state();
            collapsed.apply(ChatAction::ToggleSidebar);
            collapsed.apply(ChatAction::ClearComposer);
            assert_eq!(
                open_surface(&mut cx, ChatSurface { state: collapsed }),
                (750.0, 474.0)
            );
            assert_eq!(
                open_surface(
                    &mut cx,
                    ChatSurface {
                        state: AiChatViewState::new()
                    }
                ),
                (750.0, 474.0)
            );
        }
    }

    #[test]
    fn commands_view_lays_out_populated_filtered_and_empty() {
        let mut cx = TestAppContext::single();
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let _guard = ThemeTestGuard::set(mode);
            assert_eq!(
                open_surface(
                    &mut cx,
                    CommandsSurface {
                        state: AiCommandsViewState::new()
                    }
                ),
                (750.0, 474.0)
            );
            let mut filtered = AiCommandsViewState::new();
            filtered.set_query("code");
            filtered.ctx.selection = "fn main() {}".to_owned();
            assert_eq!(
                open_surface(&mut cx, CommandsSurface { state: filtered }),
                (750.0, 474.0)
            );
            let mut empty = AiCommandsViewState::new();
            empty.set_query("no-such-command");
            assert_eq!(
                open_surface(&mut cx, CommandsSurface { state: empty }),
                (750.0, 474.0)
            );
        }
    }

    #[test]
    fn floating_note_card_lays_out_with_todos_outline_and_empty() {
        let mut cx = TestAppContext::single();
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let _guard = ThemeTestGuard::set(mode);
            let mut state = FloatingNoteState::from_markdown(
                "groceries.md",
                "# Groceries\n\n## Today\n\n- [ ] milk\n- [x] eggs\n- [ ] bread\n\nBuy the good bread.\n",
            );
            state.apply(NoteAction::MoveTodo(1));
            assert_eq!(open_surface(&mut cx, NoteSurface { state }), (750.0, 474.0));
            let unpinned = {
                let mut state = FloatingNoteState::from_markdown("empty.md", "");
                state.apply(NoteAction::ToggleAlwaysOnTop);
                NoteSurface { state }
            };
            assert_eq!(open_surface(&mut cx, unpinned), (750.0, 474.0));
        }
    }
}
