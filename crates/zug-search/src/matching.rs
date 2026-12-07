//! String matching primitives: normalization, acronyms, edit distance,
//! synonym expansion, and per-field token quality.

use crate::score::Sensitivity;

/// Lowercases and folds diacritics (`é` -> `e`, `ß` -> `ss`), per Pipeline 1
/// of `fuzzy-search.md`.
///
/// The fold covers the Latin-1 supplement plus the common ligatures; full
/// NFKD plus full-width folding is intentionally not a dependency in LAB-07
/// (fixture catalog is ASCII). ASCII text round-trips unchanged apart from
/// case.
pub fn normalize(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if let Some(folded) = fold_char(ch) {
            out.push_str(folded);
        } else {
            out.extend(ch.to_lowercase());
        }
    }
    out
}

fn fold_char(ch: char) -> Option<&'static str> {
    match ch {
        'ß' => Some("ss"),
        'Æ' => Some("ae"),
        'æ' => Some("ae"),
        'Œ' => Some("oe"),
        'œ' => Some("oe"),
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => Some("a"),
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => Some("c"),
        'ď' | 'đ' | 'ð' => Some("d"),
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => Some("e"),
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => Some("g"),
        'ĥ' | 'ħ' => Some("h"),
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => Some("i"),
        'ĵ' => Some("j"),
        'ķ' => Some("k"),
        'ł' => Some("l"),
        'ñ' | 'ń' | 'ņ' | 'ň' => Some("n"),
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => Some("o"),
        'ŕ' | 'ř' => Some("r"),
        'ś' | 'ŝ' | 'ş' | 'š' => Some("s"),
        'ţ' | 'ť' => Some("t"),
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => Some("u"),
        'ý' | 'ÿ' | 'ŷ' => Some("y"),
        'ź' | 'ż' | 'ž' => Some("z"),
        _ => None,
    }
}

/// Acronym of a title: first letter of each word plus CamelCase humps
/// (`Visual Studio Code` -> `vsc`; `AutoHotkey` -> `ah`). Used by the
/// acronym field (weight `0.85`).
pub fn acronym(title: &str) -> String {
    let mut out = String::new();
    let mut at_word_start = true;
    let mut prev_lower = false;
    for ch in title.chars() {
        if ch.is_alphanumeric() {
            let is_upper = ch.is_ascii_uppercase();
            if at_word_start || (is_upper && prev_lower) {
                out.push(ch.to_ascii_lowercase());
            }
            prev_lower = ch.is_ascii_lowercase();
            at_word_start = false;
        } else {
            at_word_start = true;
            prev_lower = false;
        }
    }
    out
}

/// Levenshtein edit distance between two short words (typo counting).
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Max typos for a token of `len` characters (Pipeline 3, Medium):
/// `0` for len <= 3, `1` for 4-7, `2` for 8+. `High` forces `0`;
/// `Low` adds one.
pub fn max_typos_for_len(len: usize, sensitivity: Sensitivity) -> u16 {
    match sensitivity {
        Sensitivity::High => 0,
        Sensitivity::Medium => {
            if len <= 3 {
                0
            } else if len <= 7 {
                1
            } else {
                2
            }
        }
        Sensitivity::Low => {
            if len <= 3 {
                0
            } else if len <= 7 {
                2
            } else {
                3
            }
        }
    }
}

/// Synonym alternatives for a token (spec table in `fuzzy-search.md`).
///
/// The first entry is always the token itself; the rest may also match, so
/// `trash` answers to `recycle bin` and `wifi` to `wi-fi`. Fixture keywords
/// already carry most of these terms, so this is a belt-and-braces layer
/// that never subtracts matches.
pub fn expand_token(token: &str) -> Vec<String> {
    let mut out = vec![token.to_owned()];
    let group: &[&str] = match token {
        "shutdown" => &["power off", "shut down"],
        "trash" => &["recycle bin"],
        "wifi" => &["wi-fi", "wireless"],
        "wireless" => &["wifi", "wi-fi"],
        "sound" => &["audio", "volume"],
        "settings" => &["preferences", "options"],
        "kill" => &["force quit", "end task"],
        "screenshot" => &["snip"],
        "dark" => &["dark mode", "theme"],
        "theme" => &["dark mode"],
        _ => &[],
    };
    for alt in group {
        out.push((*alt).to_owned());
    }
    out
}

/// Path segments that mark build/vendor/cache directories (context penalty).
pub fn is_vendor_path(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    [
        "\\target\\",
        "\\node_modules\\",
        "\\.git\\",
        "\\dist\\",
        "\\build\\",
        "\\obj\\",
        "\\packages\\",
        "\\appcache\\",
    ]
    .iter()
    .any(|segment| path.contains(segment))
}

/// How well one token matches one field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TokenMatch {
    /// Match quality `0..=1` before field weighting.
    pub quality: f64,
    /// Position bonuses for this token in this field.
    pub position_bonus: f64,
    /// Typo penalty (negative or zero).
    pub typo_penalty: f64,
    /// Gap penalty (negative or zero). Accepted matches are contiguous, so
    /// this is `0.0` — scattered subsequence matches are rejected instead
    /// (see `match_token_against_field`), which is what keeps `sleep` away
    /// from `Show or Hide File Extensions`.
    pub gap_penalty: f64,
    /// Length penalty (negative or zero).
    pub length_penalty: f64,
}

/// Position bonus for a match at byte offset `at` in `field_norm`.
/// Prefix-of-field and word-start never stack: the stronger prefix form
/// replaces the weaker word-start form.
fn position_bonus(field_norm: &str, at: usize) -> f64 {
    if at > field_norm.len() {
        return 0.0;
    }
    let before_is_boundary = if at == 0 {
        true
    } else {
        let prev_byte = field_norm.as_bytes()[at - 1];
        if prev_byte.is_ascii() {
            !prev_byte.is_ascii_alphanumeric()
        } else {
            field_norm[..at]
                .chars()
                .next_back()
                .is_some_and(|ch| !ch.is_alphanumeric())
        }
    };
    let mut bonus = 0.0;
    if at == 0 {
        bonus += 0.25; // prefix of field (spec: prefix-of-title)
    } else if before_is_boundary {
        bonus += 0.15; // word-start
    }
    bonus + 0.05 // contiguous run (all non-typo matches are contiguous)
}

/// Matches `token` (already normalized) against one normalized field,
/// returning the best of: exact field, word-exact, word-prefix, field
/// prefix, substring, and (if `max_typos > 0`) word edit-distance.
///
/// The `+0.02` exact-case bonus applies when the raw field contains the raw
/// token with matching case (`field_raw`/`token_raw`; pass `""` to skip).
/// Prefix-of-field and word-start position bonuses (spec position bonuses
/// are title-oriented) only apply when `position_bonuses` is true — the
/// ranker passes true only for the Title field, so a lone keyword like
/// `sleep` can never outrank a title word match through a prefix bonus.
///
/// In `short` mode (1-2 char queries) only exact-field / word-prefix /
/// field-prefix matches count: scattered substring and typo matches are
/// rejected per the spec short-query rule.
pub fn match_token_against_field(
    field_norm: &str,
    token: &str,
    field_raw: &str,
    token_raw: &str,
    max_typos: u16,
    short: bool,
    position_bonuses: bool,
) -> Option<TokenMatch> {
    if token.is_empty() || field_norm.is_empty() {
        return None;
    }
    let length_penalty = -0.002 * (field_norm.len().saturating_sub(token.len()) as f64);
    let finish = |quality: f64, at: usize, typo: f64| {
        let case_bonus = if !token_raw.is_empty() && field_raw.contains(token_raw) {
            0.02
        } else {
            0.0
        };
        TokenMatch {
            quality,
            position_bonus: (if position_bonuses {
                position_bonus(field_norm, at)
            } else {
                0.05 // contiguous run only (non-title fields)
            }) + case_bonus,
            typo_penalty: typo,
            gap_penalty: 0.0,
            length_penalty,
        }
    };

    // Exact field.
    if field_norm == token {
        return Some(finish(1.0, 0, 0.0));
    }
    let substring_at = field_norm.find(token);
    if substring_at.is_none() && (short || max_typos == 0) {
        return None;
    }
    // Word-exact outranks a prefix, even when the prefix appears first.
    let words = || {
        field_norm
            .split(|ch: char| !ch.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(|word| (word.as_ptr() as usize - field_norm.as_ptr() as usize, word))
    };
    let mut word_prefix_at = None;
    for (at, word) in words() {
        if word == token {
            return Some(finish(1.0, at, 0.0));
        }
        if word_prefix_at.is_none() && word.starts_with(token) {
            word_prefix_at = Some(at);
        }
    }
    if let Some(at) = word_prefix_at {
        return Some(finish(0.95, at, 0.0));
    }
    // Field prefix.
    if field_norm.starts_with(token) {
        return Some(finish(1.0, 0, 0.0));
    }
    if short {
        return None;
    }
    // Contiguous substring (no gaps by construction).
    if let Some(at) = substring_at {
        return Some(finish(0.85, at, 0.0));
    }
    // Edit distance is only needed after cheaper contiguous checks fail.
    if max_typos > 0 && token.len() >= 3 {
        let mut best = None;
        let token_chars = token.chars().count();
        for (at, word) in words().filter(|(_, word)| word.len() >= 3) {
            if word.chars().count().abs_diff(token_chars) > usize::from(max_typos) {
                continue;
            }
            let edits = if max_typos == 1 {
                if !one_edit_apart(word, token) {
                    continue;
                }
                1
            } else {
                edit_distance(word, token)
            };
            if edits > 0
                && edits <= usize::from(max_typos)
                && best.is_none_or(|(_, previous)| edits < previous)
            {
                best = Some((at, edits));
                if edits == 1 {
                    break;
                }
            }
        }
        if let Some((at, edits)) = best {
            let penalty = -0.20 * (edits as f64);
            return Some(finish((1.0 + penalty).max(0.0), at, penalty));
        }
    }
    None
}

/// Checks a single insertion, deletion or substitution without allocating.
fn one_edit_apart(a: &str, b: &str) -> bool {
    let mut a = a.chars();
    let mut b = b.chars();
    loop {
        match (a.next(), b.next()) {
            (Some(left), Some(right)) if left == right => {}
            (Some(left), Some(right)) => {
                return a.clone().eq(b.clone())
                    || std::iter::once(left).chain(a.clone()).eq(b.clone())
                    || a.eq(std::iter::once(right).chain(b));
            }
            (Some(_), None) => return a.next().is_none(),
            (None, Some(_)) => return b.next().is_none(),
            (None, None) => return false,
        }
    }
}

/// Matches a token against an acronym string (exact or prefix).
pub fn match_acronym(acronym: &str, token: &str) -> Option<TokenMatch> {
    if token.is_empty() || acronym.is_empty() {
        return None;
    }
    let length_penalty = -0.002 * (acronym.len().saturating_sub(token.len()) as f64);
    if acronym == token {
        Some(TokenMatch {
            quality: 1.0,
            position_bonus: 0.20,
            typo_penalty: 0.0,
            gap_penalty: 0.0,
            length_penalty,
        })
    } else if acronym.starts_with(token) {
        Some(TokenMatch {
            quality: 0.90,
            position_bonus: 0.20,
            typo_penalty: 0.0,
            gap_penalty: 0.0,
            length_penalty,
        })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization_folds_case_and_diacritics() {
        assert_eq!(normalize("Zürich"), "zurich");
        assert_eq!(normalize("STRASSE ß"), "strasse ss");
        assert_eq!(normalize("Wi-Fi"), "wi-fi");
    }

    #[test]
    fn acronyms_take_word_initials_and_camel_humps() {
        assert_eq!(acronym("Visual Studio Code"), "vsc");
        assert_eq!(acronym("AutoHotkey"), "ah");
        assert_eq!(acronym("Wi-Fi"), "wf");
    }

    #[test]
    fn edit_distance_counts_the_tems_typo() {
        assert_eq!(edit_distance("teams", "tems"), 1);
        assert_eq!(edit_distance("sleep", "sleep"), 0);
        assert!(edit_distance("extensions", "sleep") > 1);
        assert_eq!(max_typos_for_len(3, Sensitivity::Medium), 0);
        assert_eq!(max_typos_for_len(4, Sensitivity::Medium), 1);
        assert_eq!(max_typos_for_len(8, Sensitivity::Medium), 2);
        assert_eq!(max_typos_for_len(4, Sensitivity::High), 0);
    }

    #[test]
    fn scattered_letters_do_not_match_sleep() {
        // "Show or Hide File Extensions" must not answer `sleep`.
        assert!(match_token_against_field(
            "show or hide file extensions",
            "sleep",
            "Show or Hide File Extensions",
            "sleep",
            1,
            false,
            true,
        )
        .is_none());
        // But the word itself matches.
        assert!(match_token_against_field(
            "sleep displays",
            "sleep",
            "Sleep Displays",
            "sleep",
            1,
            false,
            true,
        )
        .is_some());
    }

    #[test]
    fn short_queries_reject_substring_only_matches() {
        assert!(match_token_against_field("arc", "a", "Arc", "a", 0, true, true).is_some());
        assert!(
            match_token_against_field(
                "visual studio code",
                "a",
                "Visual Studio Code",
                "a",
                0,
                true,
                true,
            )
            .is_none(),
            "no word starts with a"
        );
    }

    #[test]
    fn synonym_expansion_keeps_the_token_first() {
        let alts = expand_token("trash");
        assert_eq!(alts[0], "trash");
        assert!(alts.contains(&"recycle bin".to_owned()));
        assert_eq!(expand_token("teams")[0], "teams");
    }

    #[test]
    fn vendor_paths_are_flagged() {
        assert!(is_vendor_path(r"C:\x\target\release\a.h"));
        assert!(is_vendor_path(r"C:\x\node_modules\a.js"));
        assert!(!is_vendor_path(r"C:\Users\dev\Documents\notes.md"));
    }

    #[test]
    fn multibyte_cldr_separators_never_panic() {
        let matched = match_token_against_field(
            "person\u{2019}s flag — naïve’s smile",
            "smile",
            "Person’s Flag — Naïve’s Smile",
            "smile",
            1,
            false,
            true,
        );
        assert!(matched.is_some());
    }
}
