//! Result-card model and copy/paste intents (CALC-01).
//!
//! Raycast's contract: `Enter` copies the answer, `Ctrl+Enter` pastes it
//! into the query. [`CalcIntent`] describes the action (so lab and UI can
//! stay dumb) and [`CalcCard`] is the whole card `LauncherView` renders —
//! the coordinator wires it in after Batch 7 merges.

use serde::{Deserialize, Serialize};

/// What a calculator result does on `Enter` / `Ctrl+Enter`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntentKind {
    /// `Enter`: copy [`CalcIntent::text`] to the clipboard.
    Copy,
    /// `Ctrl+Enter`: paste [`CalcIntent::text`] into the query field.
    Paste,
}

/// One copy/paste intent: a kind plus the text it carries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalcIntent {
    /// Which key carries it.
    pub kind: IntentKind,
    /// The text to copy or paste (the numeric display value).
    pub text: String,
}

impl CalcIntent {
    /// `Enter` — copy `text` to the clipboard.
    pub fn copy(text: String) -> Self {
        Self {
            kind: IntentKind::Copy,
            text,
        }
    }

    /// `Ctrl+Enter` — paste `text` into the query.
    pub fn paste(text: String) -> Self {
        Self {
            kind: IntentKind::Paste,
            text,
        }
    }

    /// The hint shown on the card (`Enter to copy`).
    pub fn hint(&self) -> &'static str {
        match self.kind {
            IntentKind::Copy => "Enter to copy",
            IntentKind::Paste => "Ctrl+Enter to paste",
        }
    }
}

/// The live result card: query on top, answer, and the two key hints.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalcCard {
    /// The query as typed (`52% of 900`).
    pub query: String,
    /// The answer (`468`).
    pub result: String,
    /// Clipboard text (`Enter`).
    pub copy_text: String,
    /// Paste text (`Ctrl+Enter`); same as [`CalcCard::copy_text`].
    pub paste_text: String,
    /// Hint on the right of the card: `Enter to copy`.
    pub enter_hint: String,
    /// Hint on the right of the card: `Ctrl+Enter to paste`.
    pub ctrl_enter_hint: String,
    /// Row tag shown on the right (`Calculator`).
    pub tag: String,
}

impl CalcCard {
    /// Builds the card for a finished evaluation.
    pub fn from_result(result: &crate::CalResult) -> Self {
        Self {
            query: result.query.clone(),
            result: result.display.clone(),
            copy_text: result.copy_text.clone(),
            paste_text: result.copy_text.clone(),
            enter_hint: CalcIntent::copy(String::new()).hint().to_owned(),
            ctrl_enter_hint: CalcIntent::paste(String::new()).hint().to_owned(),
            tag: crate::CALC_ROW_TAG.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intents_carry_kind_and_text() {
        let copy = CalcIntent::copy("468".to_owned());
        assert_eq!(copy.kind, IntentKind::Copy);
        assert_eq!(copy.hint(), "Enter to copy");
        let paste = CalcIntent::paste("468".to_owned());
        assert_eq!(paste.kind, IntentKind::Paste);
        assert_eq!(paste.hint(), "Ctrl+Enter to paste");
        assert_eq!(copy.text, paste.text);
    }

    #[test]
    fn card_from_result_keeps_both_texts() {
        let result = crate::CalResult {
            query: "52% of 900".to_owned(),
            normalized: "52% of 900".to_owned(),
            display: "468".to_owned(),
            copy_text: "468".to_owned(),
            value: Some(468.0),
            is_conversion: false,
            source_unit: None,
            target_unit: None,
        };
        let card = CalcCard::from_result(&result);
        assert_eq!(card.query, "52% of 900");
        assert_eq!(card.result, "468");
        assert_eq!(card.copy_text, "468");
        assert_eq!(card.paste_text, "468");
        assert_eq!(card.tag, "Calculator");
        assert_eq!(card.enter_hint, "Enter to copy");
        assert_eq!(card.ctrl_enter_hint, "Ctrl+Enter to paste");
    }
}
