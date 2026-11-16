//! Quick AI session controller (AI-01): multi-turn Quick AI in the root
//! window (Tab from root search), streams in the same window, Enter
//! pastes the answer, follow-ups, regenerate, `Ctrl+J` continue-in-chat.
//!
//! [`QuickAiSession`] is the pure state machine the UI layer drives: it
//! owns the turn list, the current [`ModelRef`] chip, and the inactivity
//! clock. Time comes from an injectable [`zug_lab::FakeClock`] (lab) or a
//! fresh instance clock (production); [`QuickAiSession::check_inactivity`]
//! resets after [`DEFAULT_INACTIVITY_TIMEOUT`]. No HTTP happens here —
//! the UI sends via [`crate::adapter`] / [`crate::transport`] and records
//! the result with [`QuickAiSession::append_exchange`] (tests use
//! [`crate::adapter::FakeAdapter`] text). Errors and exports carry no key
//! material; the log-safe [`QuickAiSession::export_markdown`] is the
//! Ctrl+J hand-off to the AI Chat window ([`crate::chat_store`]).

use std::time::Duration;

use crate::{adapter::Message, picker::ModelRef};

/// Idle time after which Quick AI starts a fresh chat (Raycast parity).
pub const DEFAULT_INACTIVITY_TIMEOUT: Duration = Duration::from_secs(300);

/// One completed user → assistant exchange.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    /// What the user asked.
    pub user: String,
    /// What the model answered (verbatim, markdown inside).
    pub assistant: String,
    /// The model that answered (may differ per turn after a mid-chat chip
    /// switch — the header chip is [`QuickAiSession::model`], the turn
    /// records history).
    pub model: ModelRef,
    /// Clock time the exchange completed (for ordering / sweeps).
    pub at: Duration,
}

/// A multi-turn Quick AI session.
#[derive(Clone, Debug)]
pub struct QuickAiSession {
    /// Stable session id (survives resets as a new id: `quick-ai-<n>`).
    session_id: String,
    /// Current model chip (footer `Ctrl+Shift+M` target).
    model: ModelRef,
    /// Completed exchanges, oldest first.
    turns: Vec<Turn>,
    /// Last activity stamp on the session clock.
    last_activity: Duration,
    /// Idle limit after which the next check starts a new chat.
    inactivity_timeout: Duration,
    /// Session clock (lab steps this; production uses wall offset).
    clock: zug_lab::FakeClock,
    /// Monotonic counter for session ids.
    seq: u64,
}

impl QuickAiSession {
    /// A fresh session on `model` with a new [`zug_lab::FakeClock`] and the
    /// default inactivity timeout.
    pub fn new(model: ModelRef) -> Self {
        Self::with_clock(model, zug_lab::FakeClock::new(), DEFAULT_INACTIVITY_TIMEOUT)
    }

    /// A fresh session sharing `clock` with the lab instance.
    pub fn with_clock(
        model: ModelRef,
        clock: zug_lab::FakeClock,
        inactivity_timeout: Duration,
    ) -> Self {
        let mut session = Self {
            session_id: "quick-ai-1".to_owned(),
            model,
            turns: Vec::new(),
            last_activity: Duration::ZERO,
            inactivity_timeout,
            clock: clock.clone(),
            seq: 1,
        };
        session.last_activity = clock.elapsed();
        session
    }

    /// Stable id of this chat (a reset mints a new id).
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// The current model chip.
    pub fn model(&self) -> &ModelRef {
        &self.model
    }

    /// Switches the model chip mid-chat (footer `Ctrl+Shift+M`).
    /// Counts as activity (the user is present), so it also postpones the
    /// inactivity reset.
    pub fn set_model(&mut self, model: ModelRef) {
        self.model = model;
        self.touch();
    }

    /// Completed exchanges, oldest first.
    pub fn turns(&self) -> &[Turn] {
        &self.turns
    }

    /// Whether the session has no turns yet (empty state).
    pub fn is_empty(&self) -> bool {
        self.turns.is_empty()
    }

    /// The most recent assistant answer (Enter-pastes-this), if any.
    pub fn last_answer(&self) -> Option<&str> {
        self.turns.last().map(|turn| turn.assistant.as_str())
    }

    /// Records one completed exchange stamped at the current clock time.
    /// Counts as activity.
    pub fn append_exchange(&mut self, user: impl Into<String>, assistant: impl Into<String>) {
        let turn = Turn {
            user: user.into(),
            assistant: assistant.into(),
            model: self.model.clone(),
            at: self.clock.elapsed(),
        };
        self.turns.push(turn);
        self.touch();
    }

    /// Records one streamed answer from pre-split chunks (the
    /// [`crate::adapter::FakeAdapter`] / SSE path): chunks join verbatim.
    pub fn append_streamed(&mut self, user: impl Into<String>, chunks: &[String]) {
        let assistant = chunks.concat();
        self.append_exchange(user, assistant);
    }

    /// Regenerates the last answer: switches the chip when `new_model` is
    /// `Some`, and returns the last assistant text so the UI can re-run it
    /// (same model → same text; other model → the UI re-asks). `None`
    /// when the session is empty. Counts as activity.
    pub fn regenerate(&mut self, new_model: Option<ModelRef>) -> Option<String> {
        if self.turns.is_empty() {
            return None;
        }
        if let Some(model) = new_model {
            self.model = model;
        }
        self.touch();
        self.turns.last().map(|turn| turn.assistant.clone())
    }

    /// Replaces the last user prompt (↑ edit): returns the previous text so
    /// the UI can re-run it, or `None` when the session is empty.
    pub fn edit_last_user(&mut self, new_text: impl Into<String>) -> Option<String> {
        let new_text = new_text.into();
        let last = self.turns.last_mut()?;
        let previous = last.user.clone();
        last.user = new_text;
        self.touch();
        Some(previous)
    }

    /// Drops every turn and starts a fresh chat (new session id).
    pub fn reset(&mut self) {
        self.seq += 1;
        self.session_id = format!("quick-ai-{}", self.seq);
        self.turns.clear();
        self.touch();
    }

    /// Checks the inactivity clock: when the session has been idle for
    /// longer than the timeout, resets it and returns `true` (a new chat
    /// starts); otherwise returns `false` and leaves the session alone.
    /// Empty sessions never expire (nothing to reset).
    pub fn check_inactivity(&mut self) -> bool {
        if self.turns.is_empty() {
            return false;
        }
        let idle = self.clock.elapsed().saturating_sub(self.last_activity);
        if idle > self.inactivity_timeout {
            self.reset();
            true
        } else {
            false
        }
    }

    /// How long since the last activity, on the session clock.
    pub fn idle_for(&self) -> Duration {
        self.clock.elapsed().saturating_sub(self.last_activity)
    }

    /// Exports the session as clean markdown for `Ctrl+J` continue-in-chat:
    /// a `# Quick AI session` header plus `## You` / `## Assistant`
    /// sections per turn (the assistant header names the model that
    /// answered that turn). Log-safe: contains only prompts and answers.
    pub fn export_markdown(&self) -> String {
        Self::export_for(&self.session_id, &self.model, &self.turns)
    }

    /// Pure export helper (also the shape the chat store persists).
    pub fn export_for(session_id: &str, chip: &ModelRef, turns: &[Turn]) -> String {
        let mut out = format!("# Quick AI session ({session_id})\n\n");
        out.push_str(&format!("Model: {} / {}\n\n", chip.provider, chip.model));
        for turn in turns {
            out.push_str("## You\n\n");
            out.push_str(&turn.user);
            out.push_str("\n\n## Assistant");
            if turn.model.is_set() {
                out.push_str(&format!(
                    " ({} / {})",
                    turn.model.provider, turn.model.model
                ));
            }
            out.push_str("\n\n");
            out.push_str(&turn.assistant);
            out.push_str("\n\n");
        }
        out
    }

    /// The turn history as LLM messages (system preamble excluded) for the
    /// next request body.
    pub fn messages(&self) -> Vec<Message> {
        let mut messages = Vec::with_capacity(self.turns.len() * 2);
        for turn in &self.turns {
            messages.push(Message::user(turn.user.clone()));
            messages.push(Message::new(
                crate::adapter::Role::Assistant,
                turn.assistant.clone(),
            ));
        }
        messages
    }

    /// Marks the session active at the current clock time (keystroke,
    /// stream delta, footer action — all postpone the inactivity reset).
    pub fn touch(&mut self) {
        self.last_activity = self.clock.elapsed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::FakeAdapter;

    fn test_model() -> ModelRef {
        ModelRef::new("openai", "gpt-4o-mini")
    }

    #[test]
    fn multi_turn_session_appends_and_lists() {
        let mut session = QuickAiSession::new(test_model());
        assert!(session.is_empty());
        assert_eq!(session.session_id(), "quick-ai-1");
        session.append_exchange("What is HDR?", "HDR is …");
        session.append_exchange("And SDR?", "SDR is …");
        assert_eq!(session.turns().len(), 2);
        assert_eq!(session.last_answer(), Some("SDR is …"));
        assert_eq!(session.messages().len(), 4);
        assert!(!session.is_empty());
    }

    #[test]
    fn regenerate_same_model_returns_last_and_other_model_switches_chip() {
        let mut session = QuickAiSession::new(test_model());
        assert_eq!(
            session.regenerate(None),
            None,
            "empty session regenerates nothing"
        );
        session.append_exchange("q", "a");
        assert_eq!(session.regenerate(None), Some("a".to_owned()));
        assert_eq!(session.model(), &test_model());
        let other = ModelRef::new("anthropic", "claude-sonnet-4");
        assert_eq!(
            session.regenerate(Some(other.clone())),
            Some("a".to_owned())
        );
        assert_eq!(session.model(), &other, "chip switched mid-chat");
        // History keeps the original answering model on the turn itself.
        assert_eq!(session.turns()[0].model, test_model());
    }

    #[test]
    fn set_model_mid_chat_only_affects_future_turns() {
        let mut session = QuickAiSession::new(test_model());
        session.append_exchange("q1", "a1");
        session.set_model(ModelRef::new("openai", "gpt-4o"));
        session.append_exchange("q2", "a2");
        assert_eq!(session.turns()[0].model.model, "gpt-4o-mini");
        assert_eq!(session.turns()[1].model.model, "gpt-4o");
        assert_eq!(session.messages()[2].content, "q2");
    }

    #[test]
    fn inactivity_reset_via_fake_clock() {
        let clock = zug_lab::FakeClock::new();
        let mut session =
            QuickAiSession::with_clock(test_model(), clock.clone(), Duration::from_secs(60));
        session.append_exchange("q", "a");
        clock.advance(Duration::from_secs(30));
        assert!(!session.check_inactivity(), "30s idle is inside 60s budget");
        clock.advance(Duration::from_secs(31));
        assert!(session.check_inactivity(), "61s idle starts a new chat");
        assert!(session.is_empty());
        assert_eq!(session.session_id(), "quick-ai-2");
        // Empty sessions never expire again.
        clock.advance(Duration::from_secs(3600));
        assert!(!session.check_inactivity());
    }

    #[test]
    fn touch_postpones_inactivity() {
        let clock = zug_lab::FakeClock::new();
        let mut session =
            QuickAiSession::with_clock(test_model(), clock.clone(), Duration::from_secs(60));
        session.append_exchange("q", "a");
        clock.advance(Duration::from_secs(50));
        session.touch();
        clock.advance(Duration::from_secs(50));
        assert!(!session.check_inactivity(), "only 50s since touch");
    }

    #[test]
    fn continue_in_chat_export_is_clean_markdown() {
        let mut session = QuickAiSession::new(test_model());
        session.append_exchange("first?", "first answer");
        session.append_exchange("second?", "second answer");
        let exported = session.export_markdown();
        assert!(exported.contains("# Quick AI session (quick-ai-1)"));
        assert!(exported.contains("## You"));
        assert!(exported.contains("## Assistant"));
        assert!(exported.contains("first?"));
        assert!(exported.contains("second answer"));
        // No key material can appear: the exporter only reads prompts,
        // answers and public model ids.
        assert!(!exported.contains("sk-"));
    }

    #[test]
    fn streamed_chunks_join_verbatim_from_fake_adapter() {
        let adapter = FakeAdapter::canned();
        let mut session = QuickAiSession::new(test_model());
        session.append_streamed("how do I enable HDR?", &adapter.provider().stream());
        assert_eq!(session.last_answer(), Some(adapter.joined().as_str()));
        assert!(session.last_answer().unwrap().contains("## Summary"));
    }

    #[test]
    fn edit_last_user_swaps_prompt_and_returns_previous() {
        let mut session = QuickAiSession::new(test_model());
        assert_eq!(session.edit_last_user("x"), None);
        session.append_exchange("typo", "a");
        assert_eq!(session.edit_last_user("fixed"), Some("typo".to_owned()));
        assert_eq!(session.turns()[0].user, "fixed");
        assert_eq!(session.turns()[0].assistant, "a", "answer kept for re-run");
    }
}
