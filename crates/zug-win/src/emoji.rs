//! WINT-09 — Emoji & Symbols picker.
//!
//! Searchable rows from two sources:
//!
//! * [`emojis`] crate iteration (every CLDR emoji with its name and
//!   shortcode as match terms), and
//! * [`SYMBOLS`] — a hand-curated table of arrows, mathematical,
//!   currency, box-drawing, Greek and kaomoji symbols with keywords.
//!
//! Rows export as [`SearchItem`]s ([`search_items`], ranked via
//! [`search`]), so the root shell can rank them with `zug-search`.
//! [`EmojiPicker`] owns the two pieces of memory the spec asks for —
//! the preferred skin tone and the most-recent pick list — with JSON
//! string round-trips for persistence (the caller chooses where the
//! string lives, e.g. a config file). Colored glyphs render through
//! DirectWrite color fonts on Windows (Segoe UI Emoji); this crate
//! only supplies the text, which the shell pastes or inserts.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use zug_search::{ItemKind, SearchItem};

/// Skin-tone preference (wraps the `emojis` crate's tone, keeping our
/// copy serializable and independent of the crate's exact variant set).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SkinTone {
    /// No tone (the base form).
    #[default]
    Default,
    Light,
    MediumLight,
    Medium,
    MediumDark,
    Dark,
}

impl SkinTone {
    /// The `emojis`-crate tone for this preference.
    pub fn as_emojis_tone(self) -> emojis::SkinTone {
        match self {
            Self::Default => emojis::SkinTone::Default,
            Self::Light => emojis::SkinTone::Light,
            Self::MediumLight => emojis::SkinTone::MediumLight,
            Self::Medium => emojis::SkinTone::Medium,
            Self::MediumDark => emojis::SkinTone::MediumDark,
            Self::Dark => emojis::SkinTone::Dark,
        }
    }

    /// Stable lowercase form for config files.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Light => "light",
            Self::MediumLight => "medium-light",
            Self::Medium => "medium",
            Self::MediumDark => "medium-dark",
            Self::Dark => "dark",
        }
    }

    /// Parses a config string (case-insensitive, `_` counts as `-`).
    pub fn parse(text: &str) -> Self {
        match text.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "light" | "light1" | "1f3fb" => Self::Light,
            "medium-light" | "mediumlight" | "medium light" => Self::MediumLight,
            "medium" => Self::Medium,
            "medium-dark" | "mediumdark" | "medium dark" => Self::MediumDark,
            "dark" | "light5" => Self::Dark,
            _ => Self::Default,
        }
    }
}

/// One non-emoji symbol row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolEntry {
    /// The glyph (`→`, `∑`, `(╯°□°）╯`).
    pub glyph: &'static str,
    /// Display name (`rightwards arrow`).
    pub name: &'static str,
    /// Lowercase match keywords.
    pub keywords: &'static [&'static str],
}

impl SymbolEntry {
    const fn new(
        glyph: &'static str,
        name: &'static str,
        keywords: &'static [&'static str],
    ) -> Self {
        Self {
            glyph,
            name,
            keywords,
        }
    }

    /// This symbol as a searchable row.
    pub fn search_item(&self) -> SearchItem {
        SearchItem::new(
            format!("symbol:{}", self.glyph),
            self.name,
            ItemKind::Command,
        )
        .subtitle("Symbol")
        .keywords(self.keywords.iter().map(|k| (*k).to_owned()))
        .aliases([self.glyph.to_owned()])
    }
}

/// Hand-curated symbols: arrows, math, currency, box-drawing, Greek and
/// kaomoji. Kept deliberately compact (each row earns its keywords).
pub const SYMBOLS: &[SymbolEntry] = &[
    // Arrows
    SymbolEntry::new("←", "leftwards arrow", &["left", "arrow", "back"]),
    SymbolEntry::new(
        "→",
        "rightwards arrow",
        &["right", "arrow", "forward", "next"],
    ),
    SymbolEntry::new("↑", "upwards arrow", &["up", "arrow"]),
    SymbolEntry::new("↓", "downwards arrow", &["down", "arrow"]),
    SymbolEntry::new("↔", "left-right arrow", &["left", "right", "arrow", "both"]),
    SymbolEntry::new("↕", "up-down arrow", &["up", "down", "arrow", "vertical"]),
    SymbolEntry::new("↖", "north-west arrow", &["northwest", "arrow", "diagonal"]),
    SymbolEntry::new("↗", "north-east arrow", &["northeast", "arrow", "diagonal"]),
    SymbolEntry::new("↘", "south-east arrow", &["southeast", "arrow", "diagonal"]),
    SymbolEntry::new("↙", "south-west arrow", &["southwest", "arrow", "diagonal"]),
    SymbolEntry::new("⇐", "leftwards double arrow", &["left", "double", "arrow"]),
    SymbolEntry::new(
        "⇒",
        "rightwards double arrow",
        &["right", "double", "arrow", "implies"],
    ),
    SymbolEntry::new("⇔", "left-right double arrow", &["both", "double", "arrow"]),
    SymbolEntry::new("⇑", "upwards double arrow", &["up", "double", "arrow"]),
    SymbolEntry::new("⇓", "downwards double arrow", &["down", "double", "arrow"]),
    SymbolEntry::new(
        "↺",
        "anticlockwise open circle arrow",
        &["anticlockwise", "counterclockwise", "undo", "reload"],
    ),
    SymbolEntry::new(
        "↻",
        "clockwise open circle arrow",
        &["clockwise", "redo", "reload", "refresh"],
    ),
    SymbolEntry::new(
        "⤴",
        "arrow pointing rightwards then curving upwards",
        &["up", "curve", "arrow", "share"],
    ),
    SymbolEntry::new(
        "⤵",
        "arrow pointing rightwards then curving downwards",
        &["down", "curve", "arrow", "share"],
    ),
    SymbolEntry::new(
        "↩",
        "leftwards arrow with hook",
        &["undo", "left", "hook", "arrow"],
    ),
    SymbolEntry::new(
        "↪",
        "rightwards arrow with hook",
        &["redo", "right", "hook", "arrow"],
    ),
    SymbolEntry::new(
        "➡",
        "black rightwards arrow",
        &["right", "arrow", "black", "point"],
    ),
    SymbolEntry::new("⬅", "black leftwards arrow", &["left", "arrow", "black"]),
    SymbolEntry::new("⬆", "black up arrow", &["up", "arrow", "black"]),
    SymbolEntry::new("⬇", "black down arrow", &["down", "arrow", "black"]),
    // Mathematics
    SymbolEntry::new("±", "plus-minus sign", &["plus", "minus", "math"]),
    SymbolEntry::new(
        "×",
        "multiplication sign",
        &["multiply", "times", "math", "x"],
    ),
    SymbolEntry::new("÷", "division sign", &["divide", "division", "math"]),
    SymbolEntry::new("√", "square root", &["root", "sqrt", "math"]),
    SymbolEntry::new("∞", "infinity", &["infinity", "forever", "math"]),
    SymbolEntry::new("π", "pi", &["pi", "greek", "math", "constant"]),
    SymbolEntry::new("∑", "summation", &["sum", "sigma", "greek", "math"]),
    SymbolEntry::new("∏", "product", &["product", "math"]),
    SymbolEntry::new("∫", "integral", &["integral", "calculus", "math"]),
    SymbolEntry::new(
        "∂",
        "partial differential",
        &["partial", "derivative", "math"],
    ),
    SymbolEntry::new(
        "Δ",
        "increment",
        &["delta", "increment", "difference", "greek"],
    ),
    SymbolEntry::new(
        "≈",
        "almost equal to",
        &["approximately", "almost", "equal", "math"],
    ),
    SymbolEntry::new("≠", "not equal to", &["not", "equal", "math"]),
    SymbolEntry::new(
        "≤",
        "less-than or equal to",
        &["less", "equal", "math", "smaller"],
    ),
    SymbolEntry::new(
        "≥",
        "greater-than or equal to",
        &["greater", "equal", "math", "larger"],
    ),
    SymbolEntry::new("≡", "identical to", &["identical", "congruent", "math"]),
    SymbolEntry::new("∝", "proportional to", &["proportional", "math"]),
    SymbolEntry::new("∴", "therefore", &["therefore", "hence", "math"]),
    SymbolEntry::new("∵", "because", &["because", "since", "math"]),
    SymbolEntry::new("∩", "intersection", &["intersection", "and", "set", "math"]),
    SymbolEntry::new("∪", "union", &["union", "set", "math"]),
    SymbolEntry::new("⊆", "subset of", &["subset", "set", "math"]),
    SymbolEntry::new("∈", "element of", &["element", "in", "set", "math"]),
    SymbolEntry::new("∉", "not an element of", &["not", "element", "set", "math"]),
    SymbolEntry::new("∅", "empty set", &["empty", "set", "null", "math"]),
    SymbolEntry::new("∠", "angle", &["angle", "math", "geometry"]),
    SymbolEntry::new("°", "degree sign", &["degree", "temperature", "angle"]),
    SymbolEntry::new("•", "bullet", &["bullet", "dot", "list"]),
    SymbolEntry::new(
        "…",
        "horizontal ellipsis",
        &["ellipsis", "dots", "more", "wait"],
    ),
    SymbolEntry::new("′", "prime", &["prime", "minutes", "feet", "math"]),
    SymbolEntry::new(
        "″",
        "double prime",
        &["double", "prime", "seconds", "inches"],
    ),
    // Currency
    SymbolEntry::new("$", "dollar sign", &["dollar", "usd", "money", "cash"]),
    SymbolEntry::new("€", "euro sign", &["euro", "eur", "money"]),
    SymbolEntry::new("£", "pound sign", &["pound", "gbp", "money"]),
    SymbolEntry::new("¥", "yen sign", &["yen", "yuan", "jpy", "money"]),
    SymbolEntry::new("¢", "cent sign", &["cent", "money"]),
    SymbolEntry::new("₽", "rouble sign", &["rouble", "ruble", "money"]),
    SymbolEntry::new("₹", "rupee sign", &["rupee", "inr", "money"]),
    SymbolEntry::new("₩", "won sign", &["won", "krw", "money"]),
    SymbolEntry::new("₺", "turkish lira sign", &["lira", "try", "money"]),
    SymbolEntry::new("₪", "shekel sign", &["shekel", "ils", "money"]),
    SymbolEntry::new("₴", "hryvnia sign", &["hryvnia", "uah", "money"]),
    SymbolEntry::new("₸", "tenge sign", &["tenge", "kzt", "money"]),
    // Box drawing & blocks
    SymbolEntry::new(
        "─",
        "box drawings light horizontal",
        &["box", "line", "horizontal"],
    ),
    SymbolEntry::new(
        "│",
        "box drawings light vertical",
        &["box", "line", "vertical"],
    ),
    SymbolEntry::new(
        "┌",
        "box drawings down and right",
        &["box", "corner", "top", "left"],
    ),
    SymbolEntry::new(
        "┐",
        "box drawings down and left",
        &["box", "corner", "top", "right"],
    ),
    SymbolEntry::new(
        "└",
        "box drawings up and right",
        &["box", "corner", "bottom", "left"],
    ),
    SymbolEntry::new(
        "┘",
        "box drawings up and left",
        &["box", "corner", "bottom", "right"],
    ),
    SymbolEntry::new(
        "├",
        "box drawings vertical and right",
        &["box", "tee", "left"],
    ),
    SymbolEntry::new(
        "┤",
        "box drawings vertical and left",
        &["box", "tee", "right"],
    ),
    SymbolEntry::new(
        "┬",
        "box drawings down and horizontal",
        &["box", "tee", "top"],
    ),
    SymbolEntry::new(
        "┴",
        "box drawings up and horizontal",
        &["box", "tee", "bottom"],
    ),
    SymbolEntry::new(
        "┼",
        "box drawings vertical and horizontal",
        &["box", "cross", "plus"],
    ),
    SymbolEntry::new(
        "═",
        "box drawings double horizontal",
        &["box", "double", "line"],
    ),
    SymbolEntry::new(
        "║",
        "box drawings double vertical",
        &["box", "double", "line"],
    ),
    SymbolEntry::new("█", "full block", &["block", "solid", "fill"]),
    SymbolEntry::new("▒", "medium shade", &["shade", "block", "gray"]),
    SymbolEntry::new("░", "light shade", &["shade", "block", "light"]),
    SymbolEntry::new("▓", "dark shade", &["shade", "block", "dark"]),
    SymbolEntry::new(
        "▦",
        "quad with vertical stripes",
        &["quad", "stripes", "block"],
    ),
    // Greek & misc
    SymbolEntry::new("α", "alpha", &["alpha", "greek"]),
    SymbolEntry::new("β", "beta", &["beta", "greek"]),
    SymbolEntry::new("γ", "gamma", &["gamma", "greek"]),
    SymbolEntry::new("Ω", "omega", &["omega", "greek", "ohm"]),
    SymbolEntry::new("λ", "lambda", &["lambda", "greek"]),
    SymbolEntry::new("θ", "theta", &["theta", "greek"]),
    SymbolEntry::new("μ", "mu", &["mu", "micro", "greek"]),
    SymbolEntry::new("©", "copyright", &["copyright", "c"]),
    SymbolEntry::new("®", "registered", &["registered", "r"]),
    SymbolEntry::new("™", "trade mark", &["trade", "mark", "tm"]),
    SymbolEntry::new("§", "section sign", &["section", "paragraph"]),
    SymbolEntry::new("¶", "pilcrow", &["paragraph", "pilcrow"]),
    SymbolEntry::new("†", "dagger", &["dagger", "obelisk", "footnote"]),
    SymbolEntry::new("‡", "double dagger", &["double", "dagger", "footnote"]),
    SymbolEntry::new("★", "black star", &["star", "favorite", "black"]),
    SymbolEntry::new("☆", "white star", &["star", "favorite", "white"]),
    SymbolEntry::new("✓", "check mark", &["check", "tick", "done", "yes"]),
    SymbolEntry::new("✗", "ballot x", &["cross", "x", "no", "fail"]),
    SymbolEntry::new("⚠", "warning sign", &["warning", "alert", "caution"]),
    SymbolEntry::new("⚡", "high voltage", &["lightning", "electric", "energy"]),
    SymbolEntry::new("✂", "scissors", &["cut", "scissors", "trim"]),
    SymbolEntry::new("✉", "envelope", &["mail", "email", "envelope"]),
    SymbolEntry::new("☎", "telephone", &["telephone", "phone", "call"]),
    SymbolEntry::new("♥", "black heart suit", &["heart", "love"]),
    SymbolEntry::new("♦", "black diamond suit", &["diamond", "card"]),
    SymbolEntry::new("♣", "black club suit", &["club", "card"]),
    SymbolEntry::new("♠", "black spade suit", &["spade", "card"]),
    SymbolEntry::new("●", "black circle", &["circle", "dot", "record"]),
    SymbolEntry::new("○", "white circle", &["circle", "white", "ring"]),
    SymbolEntry::new("■", "black square", &["square", "block"]),
    SymbolEntry::new("□", "white square", &["square", "white"]),
    SymbolEntry::new(
        "▲",
        "black up-pointing triangle",
        &["triangle", "up", "play"],
    ),
    SymbolEntry::new("▼", "black down-pointing triangle", &["triangle", "down"]),
    // Kaomoji
    SymbolEntry::new(
        "(╯°□°）╯",
        "table flip shocked",
        &["table", "flip", "shocked", "kaomoji", "rage"],
    ),
    SymbolEntry::new(
        "(╯▽╰)",
        "table flip neutral",
        &["table", "flip", "neutral", "kaomoji"],
    ),
    SymbolEntry::new(
        "(╯°⊙▃⊙）╯",
        "table flip happy",
        &["table", "flip", "happy", "kaomoji"],
    ),
    SymbolEntry::new(
        "ヽ(ﾟДﾟヽ)",
        "panic shrug",
        &["panic", "shrug", "kaomoji", "surprised"],
    ),
    SymbolEntry::new("(＞﹏＜)", "sad face", &["sad", "crying", "kaomoji"]),
    SymbolEntry::new("(T_T)", "crying face", &["cry", "sad", "kaomoji", "tears"]),
    SymbolEntry::new(
        "(´• ω •`)",
        "blush cat",
        &["blush", "cat", "kaomoji", "cuteness"],
    ),
    SymbolEntry::new("(*´▽`* )", "excited face", &["excited", "happy", "kaomoji"]),
    SymbolEntry::new("(｀-´)", "angry face", &["angry", "mad", "kaomoji"]),
    SymbolEntry::new(
        "(ﾟДﾟ)",
        "surprised face",
        &["surprised", "shocked", "kaomoji"],
    ),
    SymbolEntry::new("(=^･ω･^=)", "cat face", &["cat", "kitty", "kaomoji"]),
    SymbolEntry::new("(^_^)", "smiling eyes", &["smile", "happy", "kaomoji"]),
    SymbolEntry::new(
        "(◕‿◕)",
        "happy eyes",
        &["happy", "eyes", "kaomoji", "kawaii"],
    ),
    SymbolEntry::new(
        "(●´∀｀●)",
        "cheerful face",
        &["cheerful", "happy", "kaomoji"],
    ),
    SymbolEntry::new(
        "(；´Д｀)",
        "worried face",
        &["worried", "anxious", "kaomoji"],
    ),
];

/// Maximum remembered picks.
pub const MAX_RECENT_PICKS: usize = 24;

/// The picker: skin-tone memory + recent picks + search.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EmojiPicker {
    /// Preferred skin tone for toned emoji.
    pub skin_tone: SkinTone,
    /// Most-recent picks, most recent first.
    pub recent: Vec<String>,
    /// Pick counts, for ranking recents above rarely-used picks.
    pub counts: HashMap<String, usize>,
}

impl EmojiPicker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the preferred skin tone.
    pub fn set_skin_tone(&mut self, tone: SkinTone) {
        self.skin_tone = tone;
    }

    /// Applies the preferred skin tone to `glyph` when the `emojis`
    /// crate knows a toned variant; otherwise returns `glyph`.
    pub fn apply_skin_tone(&self, glyph: &str) -> String {
        self.apply_tone(self.skin_tone, glyph)
    }

    fn apply_tone(&self, tone: SkinTone, glyph: &str) -> String {
        if tone == SkinTone::Default {
            return glyph.to_owned();
        }
        match emojis::get(glyph) {
            Some(emoji) => emoji
                .with_skin_tone(tone.as_emojis_tone())
                .map(|toned| toned.as_str().to_owned())
                .unwrap_or_else(|| glyph.to_owned()),
            None => glyph.to_owned(),
        }
    }

    /// Records a pick (most-recent first, deduped, capped).
    pub fn record_pick(&mut self, glyph: impl Into<String>) {
        let glyph = glyph.into();
        let toned = self.apply_skin_tone(&glyph);
        self.recent.retain(|entry| entry != &toned);
        self.recent.insert(0, toned.clone());
        self.recent.truncate(MAX_RECENT_PICKS);
        *self.counts.entry(toned).or_insert(0) += 1;
    }

    /// Recent picks in order (most recent first).
    pub fn recent_picks(&self) -> &[String] {
        &self.recent
    }

    /// Serializes the picker state as JSON (config storage by caller).
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_owned())
    }

    /// Deserializes picker state (defaults on corrupt input).
    pub fn from_json(text: &str) -> Self {
        serde_json::from_str(text).unwrap_or_default()
    }
}

/// Every emoji row (default-skin form for ranking; the picked glyph
/// gets the preferred tone applied at record time).
pub fn emoji_items() -> Vec<SearchItem> {
    emojis::iter()
        .map(|emoji| {
            let mut keywords = vec![emoji.name().to_owned()];
            if let Some(code) = emoji.shortcode() {
                keywords.push(code.to_owned());
            }
            SearchItem::new(
                format!("emoji:{}", emoji.as_str()),
                emoji.name(),
                ItemKind::Command,
            )
            .subtitle("Emoji")
            .keywords(keywords)
            .aliases([emoji.as_str().to_owned()])
        })
        .collect()
}

/// Every curated symbol row.
pub fn symbol_items() -> Vec<SearchItem> {
    SYMBOLS.iter().map(SymbolEntry::search_item).collect()
}

/// The full picker catalog (emoji + symbols).
pub fn search_items() -> Vec<SearchItem> {
    let mut all = emoji_items();
    all.extend(symbol_items());
    all
}

/// Match tier for one token against a row (lower is better).
///
/// The picker deliberately does not rank through `zug-search`: CLDR
/// emoji names contain multibyte punctuation (curly quotes, accented
/// flags) that the shared ranker's word-offset math cannot slice.
/// This tiered substring matcher is total over Unicode text.
fn token_tier(item: &SearchItem, token: &str) -> Option<u8> {
    let title = item.title.to_lowercase();
    if item
        .aliases
        .iter()
        .any(|alias| alias.to_lowercase() == token)
    {
        return Some(0);
    }
    if title == token {
        return Some(1);
    }
    if title.starts_with(token) {
        return Some(2);
    }
    if title.contains(token) {
        return Some(3);
    }
    let mut keyword_tier = None;
    for keyword in item.keywords.iter().chain(item.aliases.iter()) {
        let word = keyword.to_lowercase();
        if word.starts_with(token) {
            keyword_tier = Some(4);
        } else if word.contains(token) && keyword_tier.is_none() {
            keyword_tier = Some(5);
        }
    }
    keyword_tier
}

/// Searches the full picker catalog (best first, deterministic).
///
/// Every query token must match (AND); ties break by title length
/// then title, so `rocket` finds 🚀 before `rocket ship`
/// siblings and repeated searches are stable.
pub fn search(query: &str) -> Vec<SearchItem> {
    let tokens: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let items = search_items();
    if tokens.is_empty() {
        return items;
    }
    let mut scored: Vec<(u8, usize, String, SearchItem)> = Vec::new();
    for item in items {
        let mut worst = 0u8;
        let mut matched = true;
        for token in &tokens {
            match token_tier(&item, token) {
                Some(tier) => worst = worst.max(tier),
                None => {
                    matched = false;
                    break;
                }
            }
        }
        if matched {
            scored.push((worst, item.title.len(), item.title.clone(), item));
        }
    }
    scored.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    scored.into_iter().map(|(_, _, _, item)| item).collect()
}

/// Searches `query` and floats recent picks to the top (most recent first).
pub fn search_with_recents(query: &str, picker: &EmojiPicker) -> Vec<SearchItem> {
    let ranked = search(query);
    if picker.recent.is_empty() {
        return ranked;
    }
    let mut order: HashMap<&str, usize> = HashMap::new();
    for (index, glyph) in picker.recent.iter().enumerate() {
        order.insert(glyph.as_str(), index);
    }
    let mut front: Vec<(usize, SearchItem)> = Vec::new();
    let mut rest = Vec::with_capacity(ranked.len());
    for item in ranked {
        let glyph = item.id.strip_prefix("emoji:").unwrap_or("");
        match order.get(glyph) {
            Some(index) => front.push((*index, item)),
            None => {
                let symbol_hit = item
                    .aliases
                    .iter()
                    .find_map(|alias| order.get(alias.as_str()).copied());
                match symbol_hit {
                    Some(index) => front.push((index, item)),
                    None => rest.push(item),
                }
            }
        }
    }
    front.sort_by_key(|(index, _)| *index);
    front
        .into_iter()
        .map(|(_, item)| item)
        .chain(rest)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_catalog_covers_emoji_and_symbols() {
        let items = search_items();
        assert!(
            items.len() > 1_000,
            "crate ships the default-skin CLDR emoji"
        );
        assert!(items.iter().any(|i| i.subtitle == "Emoji"));
        assert!(items.iter().any(|i| i.subtitle == "Symbol"));
        assert_eq!(symbol_items().len(), SYMBOLS.len());
        assert_eq!(SYMBOLS.len(), 134);
    }

    #[test]
    fn search_finds_emoji_by_name_and_shortcode() {
        let found = search("rocket");
        assert!(found.iter().any(|s| s.title == "rocket"), "{found:?}");
        let found = search("smile");
        assert!(found.iter().any(|s| s.title.contains("smiling")));
    }

    #[test]
    fn search_finds_arrows_currency_and_kaomoji() {
        assert!(search("rightwards arrow")
            .iter()
            .any(|s| s.title == "rightwards arrow"));
        assert!(search("euro sign").iter().any(|s| s.title == "euro sign"));
        assert!(search("table flip")
            .iter()
            .any(|s| s.title.contains("table flip")));
        assert!(search("box corner")
            .iter()
            .any(|s| s.title.contains("box drawings")));
        assert!(search("cat face").iter().any(|s| s.title == "cat face"));
    }

    #[test]
    fn skin_tone_memory_applies_and_parses() {
        let mut picker = EmojiPicker::new();
        picker.set_skin_tone(SkinTone::Medium);
        let toned = picker.apply_skin_tone("👍");
        assert_ne!(toned, "👍");
        assert!(toned.ends_with('\u{1F3FD}'), "{toned}");
        assert_eq!(picker.apply_skin_tone("🚀"), "🚀");
        assert_eq!(picker.apply_skin_tone("→"), "→");

        assert_eq!(SkinTone::parse("medium-light"), SkinTone::MediumLight);
        assert_eq!(SkinTone::parse("MEDIUM_LIGHT"), SkinTone::MediumLight);
        assert_eq!(SkinTone::parse("dark"), SkinTone::Dark);
        assert_eq!(SkinTone::parse("nonsense"), SkinTone::Default);
        assert_eq!(SkinTone::Dark.as_str(), "dark");
    }

    #[test]
    fn recent_picks_dedupe_and_cap() {
        let mut picker = EmojiPicker::new();
        for glyph in ["😀", "🚀", "😀", "⭐"] {
            picker.record_pick(glyph);
        }
        assert_eq!(picker.recent_picks(), ["⭐", "😀", "🚀"]);
        let mut picker = EmojiPicker::new();
        for i in 0..(MAX_RECENT_PICKS + 5) {
            picker.record_pick(format!("glyph-{i}"));
        }
        assert_eq!(picker.recent_picks().len(), MAX_RECENT_PICKS);
        assert_eq!(picker.recent_picks()[0], "glyph-28");
        assert!(!picker.recent_picks().iter().any(|g| g == "glyph-0"));
    }

    #[test]
    fn search_with_recents_floats_picks_first() {
        let mut picker = EmojiPicker::new();
        picker.record_pick("🚀");
        picker.record_pick("😀");
        let ranked = search_with_recents("rocket", &picker);
        assert_eq!(ranked[0].title, "rocket");
        let found = search_with_recents("grinning", &picker);
        assert_eq!(found[0].title, "grinning face");
    }

    #[test]
    fn picker_state_round_trips_through_json() {
        let mut picker = EmojiPicker::new();
        picker.set_skin_tone(SkinTone::Dark);
        picker.record_pick("👋");
        picker.record_pick("🎉");
        let json = picker.to_json();
        let back = EmojiPicker::from_json(&json);
        assert_eq!(back.skin_tone, SkinTone::Dark);
        assert_eq!(back.recent, picker.recent);
        let fallback = EmojiPicker::from_json("not json");
        assert!(fallback.recent_picks().is_empty());
    }
}
