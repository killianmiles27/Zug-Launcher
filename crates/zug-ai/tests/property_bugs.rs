//! Deterministic property tests for historical `zug-ai` bugs
//! (BUG-06a: screen-capture intent negation veto & word-boundary safety).

use zug_ai::screen_intent::wants_screen_capture;

/// BUG-06a: Any true negation prefix must veto screen-capture detection
/// regardless of the positive phrase, while non-negation lookalikes must not
/// falsely veto, and case/whitespace normalization must be idempotent.
#[test]
fn prop_negation_vetoes_screen_capture_on_word_boundaries() {
    const TRUE_NEGATIONS: &[&str] = &[
        "don't ",
        "dont ",
        "do not ",
        "without ",
        "never ",
        "no screenshot ",
        "no capture ",
    ];
    const LOOKALIKES: &[&str] = &["nevertheless ", "dontpanic "];
    const POSITIVE_CORES: &[&str] = &[
        "look at my screen",
        "what's on my screen",
        "take a screenshot",
        "read my screen",
        "read this receipt",
        "what error is this",
    ];
    const TAILS: &[&str] = &["", " please", " and explain it"];

    for &core in POSITIVE_CORES {
        assert!(
            wants_screen_capture(core),
            "baseline positive phrase {core:?} must match"
        );
        for &tail in TAILS {
            let bare = format!("{core}{tail}");
            let bare_verdict = wants_screen_capture(&bare);
            // Case & doubled-space normalization idempotence.
            assert_eq!(
                bare_verdict,
                wants_screen_capture(&bare.to_uppercase()),
                "case sensitivity broke on {bare:?}"
            );
            assert_eq!(
                bare_verdict,
                wants_screen_capture(&bare.replace(' ', "  ")),
                "whitespace normalization broke on {bare:?}"
            );

            // True negations always veto (deny-by-default).
            for &neg in TRUE_NEGATIONS {
                let prompt = format!("{neg}{core}{tail}");
                assert!(
                    !wants_screen_capture(&prompt),
                    "negation {neg:?} failed to veto {prompt:?}"
                );
            }

            // Lookalike words containing negation substrings must not veto.
            for &lookalike in LOOKALIKES {
                let prompt = format!("{lookalike}{core}{tail}");
                assert_eq!(
                    wants_screen_capture(&prompt),
                    bare_verdict,
                    "lookalike {lookalike:?} unexpectedly altered verdict for {prompt:?}"
                );
            }
        }
    }
}
