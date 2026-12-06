//! Screen-question detection (AI-07 companion).
//!
//! [`wants_screen_capture`] is the pure, offline heuristic the Quick AI
//! layer runs before deciding to attach a screen capture: it returns
//! `true` when the user's prompt refers to what is in front of them
//! ("what's on my screen", "read this receipt", "what error is this")
//! and `false` for general coding / how-to questions ("how do I take a
//! screenshot on mac", "what is the capital of france").
//!
//! The capture itself lives in [`crate::context`]; this module only
//! classifies intent so the decision is unit-testable without any OS
//! call, screenshot, or network.

/// Phrases that ask about the current screen content. Matched against the
/// lowercased, apostrophe-normalized, whitespace-collapsed query.
const SCREEN_PHRASES: &[&str] = &[
    "on my screen",
    "on the screen",
    "on screen",
    "my screen",
    "this screen",
    "look at my screen",
    "see my screen",
    "read my screen",
    "what's on",
    "whats on",
    "screenshot",
    "screen shot",
];

/// Deictic ("this" + visible object) phrases: the user is pointing at
/// something they can see — an image, a receipt, an error, a chart.
const DEICTIC_PHRASES: &[&str] = &[
    "what is this",
    "what's this",
    "whats this",
    "what does this",
    "what animal is this",
    "what is this on",
    "what error is this",
    "how much is this",
    "how many is this",
    "how much is the total",
    "read this receipt",
    "read this",
    "translate this",
    "explain this",
    "describe this",
    "what's in this",
    "what is in this",
    "this image",
    "this picture",
    "this photo",
    "this screenshot",
    "this receipt",
    "what am i looking",
    "what does it say",
    "what is this total",
    "what is the total",
    "what's wrong with this",
    "whats wrong with this",
    "what should i do about this",
    "how do i fix this",
    "how does this work",
    "what does this do",
    "what does this mean",
];

/// How-to markers: questions asking *how* to do something generally are
/// not screen requests, even when they mention screenshots.
const HOW_TO_PHRASES: &[&str] = &[
    "how do i",
    "how to",
    "how can i",
    "how do you",
    "how would i",
];

/// Negated capture requests: the user explicitly says **not** to look at
/// or capture the screen. These win over every positive phrase, because
/// silently capturing a desktop the user just vetoed is a privacy bug,
/// not a nice-to-have.
///
/// Matched against the lowercased, apostrophe-stripped, whitespace-
/// collapsed prompt on word boundaries (`dont` never matches inside
/// another word). `no screenshot` / `not take a screenshot` are kept as
/// phrases so a bare "no" does not veto an unrelated screen question.
const NEGATED_CAPTURE_PHRASES: &[&str] = &[
    "dont",
    "do not",
    "without",
    "never",
    "no screenshot",
    "no screen shot",
    "no screen capture",
    "no capture",
    "not screenshot",
    "not take a screenshot",
    "not take screenshot",
    "cant take a screenshot",
    "wont take a screenshot",
    "shouldnt take a screenshot",
];

/// Whether `haystack` contains `phrase` delimited by non-word characters
/// on both sides, so `dont` matches "dont screenshot" but not "dontpanic"
/// and `never` matches "never" but not "nevertheless".
fn contains_word_phrase(haystack: &str, phrase: &str) -> bool {
    let mut from = 0;
    while let Some(index) = haystack[from..].find(phrase) {
        let start = from + index;
        let end = start + phrase.len();
        let before_clean = haystack[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let after_clean = haystack[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        if before_clean && after_clean {
            return true;
        }
        from = start + phrase.len().max(1);
    }
    false
}

/// Whether `prompt` asks about what is currently on the user's screen
/// (so a capture should be attached before asking the model).
///
/// Pure and offline. Normalizes case, apostrophes (`what's` ≡ `whats`),
/// and whitespace, then matches [`SCREEN_PHRASES`] / [`DEICTIC_PHRASES`].
/// Three guard rules keep general questions offline:
/// - a negated capture request ("don't screenshot this", "without
///   looking at my screen", "never capture my screen", "no screenshot")
///   is `false` even when a positive phrase also matches;
/// - how-to questions about screenshots ("how do I take a screenshot on
///   mac") are `false` even though they mention "screenshot";
/// - deictic phrases require the literal "this" right after the verb
///   frame ("what is this", "read this"), so "what is the capital of
///   france" never matches.
pub fn wants_screen_capture(prompt: &str) -> bool {
    let normalized = prompt
        .to_ascii_lowercase()
        .replace(['\u{2019}', '\''], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if normalized.trim().is_empty() {
        return false;
    }
    // Guard: an explicit "don't / do not / without / never / no screenshot"
    // wins over every positive phrase below.
    if NEGATED_CAPTURE_PHRASES
        .iter()
        .any(|phrase| contains_word_phrase(&normalized, phrase))
    {
        return false;
    }
    // Guard: "how do i / how to … screenshot" is a how-to question.
    let asks_how = HOW_TO_PHRASES
        .iter()
        .any(|phrase| normalized.contains(phrase));
    let mentions_screenshot = normalized.contains("screenshot")
        || normalized.contains("screen shot")
        || normalized.contains("take a screenshot")
        || normalized.contains("take screenshot");
    if asks_how && mentions_screenshot {
        return false;
    }
    if SCREEN_PHRASES
        .iter()
        .any(|phrase| normalized.contains(phrase))
    {
        return true;
    }
    if DEICTIC_PHRASES
        .iter()
        .any(|phrase| normalized.contains(phrase))
    {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_screen_mentions_and_screenshots() {
        for prompt in [
            "what's on my screen",
            "whats on my screen",
            "what is on my screen right now?",
            "look at my screen and tell me what's wrong",
            "can you see my screen?",
            "read my screen please",
            "what is this screen showing",
            "take a screenshot and explain it",
            "screenshot this for me",
            "what's on screen",
            "is there anything on the screen I should know",
        ] {
            assert!(wants_screen_capture(prompt), "should capture: {prompt}");
        }
    }

    #[test]
    fn detects_deictic_point_at_what_you_see_questions() {
        for prompt in [
            "what animal is this",
            "what is this on my desk",
            "how much is this total?",
            "read this receipt for me",
            "what error is this",
            "what does this say",
            "what does this code do",
            "what is this",
            "what's this icon",
            "explain this image",
            "describe this chart",
            "translate this sign",
            "what am i looking at",
            "how do i fix this error",
            "what does this regex mean",
            "what's wrong with this",
        ] {
            assert!(wants_screen_capture(prompt), "should capture: {prompt}");
        }
    }

    #[test]
    fn ignores_how_to_questions_about_screenshots() {
        for prompt in [
            "how do I take a screenshot on mac",
            "how to take a screenshot on windows",
            "how do i take a screenshot in the terminal",
            "how can I capture a screenshot of just one window",
        ] {
            assert!(
                !wants_screen_capture(prompt),
                "should not capture: {prompt}"
            );
        }
    }

    #[test]
    fn ignores_general_coding_and_knowledge_questions() {
        for prompt in [
            "write a python script to parse csv",
            "what is the capital of france",
            "how do i write a rust function",
            "summarize this article I pasted",
            "what is photosynthesis",
            "help me debug this rust borrow error",
            "translate the word hello to spanish",
            "what is 15 percent of 240",
            "explain how recursion works",
            "how to cook rice",
            "write a haiku about spring",
        ] {
            assert!(
                !wants_screen_capture(prompt),
                "should not capture: {prompt}"
            );
        }
    }

    #[test]
    fn rejects_negated_capture_requests() {
        for prompt in [
            "don't screenshot this",
            "dont take a screenshot",
            "do not screenshot my screen",
            "do not look at my screen",
            "what's on my screen? don't screenshot it",
            "without looking at my screen, tell me what this is",
            "never screenshot my desktop",
            "no screenshot please",
            "no screen capture, just answer from what I typed",
            "I said not take a screenshot",
            "can't take a screenshot right now, what is this?",
            "do not read this receipt",
            "don't look at my screen and tell me what's wrong",
        ] {
            assert!(
                !wants_screen_capture(prompt),
                "should not capture (negated): {prompt}"
            );
        }
        // The negation matcher respects word boundaries: "nevertheless"
        // and "dontpanic" are not negations.
        assert!(wants_screen_capture("nevertheless, what is this"));
        assert!(wants_screen_capture("dontpanic, what is this"));
    }

    #[test]
    fn empty_prompts_do_not_capture() {
        assert!(!wants_screen_capture(""));
        assert!(!wants_screen_capture("   "));
    }

    #[test]
    fn detection_is_case_and_punctuation_tolerant() {
        assert!(wants_screen_capture("WHAT'S ON MY SCREEN?!"));
        assert!(wants_screen_capture("Read This Receipt!!"));
        assert!(!wants_screen_capture("WRITE A PYTHON SCRIPT"));
    }
}
