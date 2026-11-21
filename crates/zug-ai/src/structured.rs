//! Lightweight native structured blocks (OpenIntelligentUI-inspired).
//!
//! Instead of walls of plain text, the AI answer is rendered as scannable
//! structured blocks tuned for GPUI: headings, paragraphs, callouts
//! (GitHub-style `> [!TIP]` alerts), key-value cards (receipt totals,
//! weather specs, quick facts) and the usual code / table / list /
//! divider. [`parse_ui_blocks`] upgrades the existing [`MarkdownDoc`]
//! (see [`crate::markdown`]): blockquotes become [`UiBlock::Callout`],
//! compact `Key: Value` runs become [`UiBlock::KeyValueCard`], and
//! everything else maps 1:1.
//!
//! Pure and offline: [`parse_ui_blocks`] takes `&str` and returns blocks,
//! so unit tests feed canned markdown and assert exact structures.

use crate::markdown::{parse_markdown, Block};

/// Alert style for [`UiBlock::Callout`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CalloutKind {
    /// Neutral notice (`[!NOTE]`, `[!IMPORTANT]`, plain blockquotes).
    Info,
    /// Helpful tip (`[!TIP]`).
    Tip,
    /// Attention (`[!WARNING]`).
    Warning,
}

/// One scannable, natively-renderable answer block (zero-overhead: plain
/// owned strings/vectors, ready for GPUI rows).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiBlock {
    /// `# …` heading (`level` 1..=6).
    Heading {
        /// Heading level.
        level: u8,
        /// Plain heading text.
        text: String,
    },
    /// Ordinary prose paragraph.
    Paragraph(String),
    /// Alert callout (blockquoted GitHub alerts + plain blockquotes).
    Callout {
        /// Alert style.
        kind: CalloutKind,
        /// Callout body (prefix stripped).
        text: String,
    },
    /// 2–8 compact `Key: Value` lines promoted to a card.
    KeyValueCard {
        /// `(key, value)` entries in order.
        entries: Vec<(String, String)>,
    },
    /// Fenced/indented code.
    Code {
        /// Fence language, if any.
        language: Option<String>,
        /// Verbatim code.
        code: String,
    },
    /// Markdown table.
    Table {
        /// Header cells.
        headers: Vec<String>,
        /// Body rows.
        rows: Vec<Vec<String>>,
    },
    /// Ordered/unordered list.
    List {
        /// Whether numbered.
        ordered: bool,
        /// Items in order.
        items: Vec<String>,
    },
    /// Thematic break.
    Divider,
}

// ---- parsing ---------------------------------------------------------------

/// Maximum `Key: Value` entries promoted to a card (a 9+-line dump stays a
/// list — it is a log, not a card).
const MAX_KEY_VALUE_ENTRIES: usize = 8;

/// Maximum key length (chars): longer colons are prose, not keys.
const MAX_KEY_LEN: usize = 32;

/// Parses `markdown` into renderable [`UiBlock`]s: markdown blocks (via
/// [`parse_markdown`]) upgraded with callout detection and `Key: Value`
/// card promotion. Pure: never fails on malformed input.
///
/// GitHub alert markers (`> [!TIP]` …) are scanned from the raw source
/// in order, because [`parse_markdown`] drops the kind of a blockquote
/// (its `BlockQuote` carries text only); the markers are then assigned
/// to the blockquote blocks in document order.
pub fn parse_ui_blocks(markdown: &str) -> Vec<UiBlock> {
    let mut alert_kinds = callout_kinds_in_order(markdown);
    parse_markdown(markdown)
        .blocks
        .into_iter()
        .map(|block| match block {
            Block::BlockQuote(text) => {
                let fallback = callout_from_quote(&text);
                let kind = alert_kinds.pop_front().unwrap_or(fallback.0);
                UiBlock::Callout {
                    kind,
                    text: fallback.1,
                }
            }
            other => ui_block_from(other),
        })
        .collect()
}

/// Collects the GitHub alert kinds (`NOTE`/`TIP`/`WARNING`/`IMPORTANT`)
/// of `> [!…]` quote markers in document order.
fn callout_kinds_in_order(markdown: &str) -> std::collections::VecDeque<CalloutKind> {
    let mut kinds = std::collections::VecDeque::new();
    for line in markdown.lines() {
        let line = line.trim_start();
        let Some(rest) = line.strip_prefix('>').map(str::trim_start) else {
            continue;
        };
        if !rest.starts_with("[!") {
            continue;
        }
        let Some(close) = rest.find(']') else {
            continue;
        };
        let kind = match rest[2..close].to_ascii_uppercase().as_str() {
            "TIP" => CalloutKind::Tip,
            "WARNING" => CalloutKind::Warning,
            "NOTE" | "IMPORTANT" => CalloutKind::Info,
            _ => continue,
        };
        kinds.push_back(kind);
    }
    kinds
}

/// Upgrades one markdown [`Block`] to a [`UiBlock`].
fn ui_block_from(block: Block) -> UiBlock {
    match block {
        Block::Heading { level, text } => UiBlock::Heading { level, text },
        Block::Paragraph(text) => paragraph_or_key_value(text),
        Block::BlockQuote(text) => {
            let (kind, text) = callout_from_quote(&text);
            UiBlock::Callout { kind, text }
        }
        Block::List { ordered, items } => {
            if let Some(entries) = key_value_entries(&items) {
                UiBlock::KeyValueCard { entries }
            } else {
                UiBlock::List { ordered, items }
            }
        }
        Block::Code { language, code, .. } => UiBlock::Code { language, code },
        Block::Table { headers, rows } => UiBlock::Table { headers, rows },
        Block::Mermaid { source, .. } => UiBlock::Code {
            language: Some("mermaid".to_owned()),
            code: source,
        },
        Block::ThematicBreak => UiBlock::Divider,
    }
}

/// A paragraph whose every line is `Key: Value` (2–8 lines) becomes a
/// card; anything else stays prose. Lines are split on newlines (hard
/// breaks) and `. ` sentence boundaries, so both a hard-broken dump and
/// a period-joined one are recognized.
fn paragraph_or_key_value(text: String) -> UiBlock {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        for piece in raw.split(". ") {
            let piece = piece.trim().trim_end_matches('.').trim();
            if !piece.is_empty() {
                lines.push(piece.to_owned());
            }
        }
    }
    if lines.len() >= 2 && lines.len() <= MAX_KEY_VALUE_ENTRIES {
        if let Some(entries) = key_value_entries(&lines) {
            return UiBlock::KeyValueCard { entries };
        }
    }
    UiBlock::Paragraph(text)
}

/// Splits a GitHub alert prefix (`[!NOTE]` / `[!TIP]` / `[!WARNING]` /
/// `[!IMPORTANT]`, any case) off blockquote text. `TIP` → [`CalloutKind::Tip`],
/// `WARNING` → [`CalloutKind::Warning`], `NOTE` / `IMPORTANT` / none →
/// [`CalloutKind::Info`].
fn callout_from_quote(text: &str) -> (CalloutKind, String) {
    let trimmed = text.trim();
    let mut body = trimmed;
    let mut kind = CalloutKind::Info;
    if trimmed.starts_with("[!") {
        if let Some(close) = trimmed.find(']') {
            let label = trimmed[2..close].to_ascii_uppercase();
            body = trimmed[close + 1..].trim();
            kind = match label.as_str() {
                "TIP" => CalloutKind::Tip,
                "WARNING" => CalloutKind::Warning,
                _ => CalloutKind::Info,
            };
            if body.is_empty() {
                body = trimmed;
                kind = CalloutKind::Info;
            }
        }
    }
    (kind, body.trim().to_owned())
}

/// If every item parses as a short `Key: Value` line (and there are 2–8),
/// returns the entries; otherwise `None`.
fn key_value_entries(items: &[String]) -> Option<Vec<(String, String)>> {
    if items.len() < 2 || items.len() > MAX_KEY_VALUE_ENTRIES {
        return None;
    }
    let mut entries = Vec::with_capacity(items.len());
    for item in items {
        entries.push(parse_key_value(item)?);
    }
    Some(entries)
}

/// Parses one `Key: Value` line. The key is short (≤ [`MAX_KEY_LEN`]
/// chars, no colon), the value is non-empty and the whole line is short —
/// so prose sentences containing a colon never become card entries.
fn parse_key_value(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    // Bullets/order markers stripped by the markdown parser, but a raw
    // "- " can survive in paragraphs; drop it for the card check.
    let line = line.strip_prefix("- ").unwrap_or(line);
    let (key, value) = line.split_once(':')?;
    let key = key.trim();
    let value = value.trim();
    if key.is_empty()
        || value.is_empty()
        || key.chars().count() > MAX_KEY_LEN
        || value.chars().count() > 80
        || line.chars().count() > 100
        || key
            .chars()
            .any(|ch| !(ch.is_alphanumeric() || " -_()/".contains(ch)))
    {
        return None;
    }
    // URLs (scheme colons) and sentence-y values are not card material.
    if key.to_ascii_lowercase().starts_with("http") {
        return None;
    }
    Some((key.to_owned(), value.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_paragraphs_and_divider() {
        let blocks = parse_ui_blocks("## Weather\n\nIt will be sunny.\n\n---\n\nDone.\n");
        assert_eq!(
            blocks[0],
            UiBlock::Heading {
                level: 2,
                text: "Weather".to_owned()
            }
        );
        assert_eq!(
            blocks[1],
            UiBlock::Paragraph("It will be sunny.".to_owned())
        );
        assert_eq!(blocks[2], UiBlock::Divider);
        assert_eq!(blocks[3], UiBlock::Paragraph("Done.".to_owned()));
    }

    #[test]
    fn promotes_github_alerts_to_callouts() {
        let blocks = parse_ui_blocks("> [!TIP]\n> Turn on HDR for the best look.\n");
        assert_eq!(
            blocks,
            vec![UiBlock::Callout {
                kind: CalloutKind::Tip,
                text: "Turn on HDR for the best look.".to_owned()
            }]
        );
        let warning = parse_ui_blocks("> [!WARNING] Disk almost full.\n");
        assert_eq!(
            warning,
            vec![UiBlock::Callout {
                kind: CalloutKind::Warning,
                text: "Disk almost full.".to_owned()
            }]
        );
        let note = parse_ui_blocks("> [!NOTE] Just so you know.\n");
        assert_eq!(
            note,
            vec![UiBlock::Callout {
                kind: CalloutKind::Info,
                text: "Just so you know.".to_owned()
            }]
        );
        let important = parse_ui_blocks("> [!IMPORTANT] Read first.\n");
        assert_eq!(
            important,
            vec![UiBlock::Callout {
                kind: CalloutKind::Info,
                text: "Read first.".to_owned()
            }]
        );
        // Plain blockquotes are info callouts too.
        let plain = parse_ui_blocks("> a plain quote\n");
        assert_eq!(
            plain,
            vec![UiBlock::Callout {
                kind: CalloutKind::Info,
                text: "a plain quote".to_owned()
            }]
        );
    }

    #[test]
    fn promotes_receipt_list_to_key_value_card() {
        let md = "- Subtotal: $18.50\n- Tax: $1.48\n- Total: $19.98\n";
        let blocks = parse_ui_blocks(md);
        assert_eq!(
            blocks,
            vec![UiBlock::KeyValueCard {
                entries: vec![
                    ("Subtotal".to_owned(), "$18.50".to_owned()),
                    ("Tax".to_owned(), "$1.48".to_owned()),
                    ("Total".to_owned(), "$19.98".to_owned()),
                ]
            }]
        );
    }

    #[test]
    fn promotes_paragraph_key_values_to_card() {
        // Hard-broken lines (two trailing spaces) in one paragraph.
        let md = "Temperature: 21 C  \nHumidity: 40%  \nWind: 12 km/h\n";
        let blocks = parse_ui_blocks(md);
        assert_eq!(blocks.len(), 1, "{blocks:?}");
        match &blocks[0] {
            UiBlock::KeyValueCard { entries } => {
                assert_eq!(entries.len(), 3);
                assert_eq!(entries[0], ("Temperature".to_owned(), "21 C".to_owned()));
            }
            other => panic!("expected key-value card, got {other:?}"),
        }
        // Soft-joined lines with sentence punctuation also promote.
        let joined = parse_ui_blocks("Temperature: 21 C. Humidity: 40%. Wind: 12 km/h.\n");
        assert_eq!(joined.len(), 1, "{joined:?}");
        assert!(
            matches!(joined[0], UiBlock::KeyValueCard { .. }),
            "{joined:?}"
        );
    }

    #[test]
    fn long_or_prose_lines_stay_as_list_or_paragraph() {
        // One Key: Value line alone is prose, not a card.
        let single = parse_ui_blocks("- Total: $5\n");
        assert_eq!(
            single,
            vec![UiBlock::List {
                ordered: false,
                items: vec!["Total: $5".to_owned()]
            }]
        );
        // Nine lines exceeds the card budget — stays a list.
        let nine = parse_ui_blocks(
            "- A: 1\n- B: 2\n- C: 3\n- D: 4\n- E: 5\n- F: 6\n- G: 7\n- H: 8\n- I: 9\n",
        );
        assert!(matches!(nine[0], UiBlock::List { .. }), "{nine:?}");
        // A normal prose list is untouched.
        let prose = parse_ui_blocks("- buy milk\n- call mom\n- write report\n");
        assert_eq!(
            prose,
            vec![UiBlock::List {
                ordered: false,
                items: vec![
                    "buy milk".to_owned(),
                    "call mom".to_owned(),
                    "write report".to_owned()
                ]
            }]
        );
        // Ordered lists keep their ordering.
        let ordered = parse_ui_blocks("1. first\n2. second\n");
        assert_eq!(
            ordered,
            vec![UiBlock::List {
                ordered: true,
                items: vec!["first".to_owned(), "second".to_owned()]
            }]
        );
    }

    #[test]
    fn parses_code_and_table() {
        let md = "```rust\nfn main() {}\n```\n\n| City | Temp |\n|---|---|\n| Oslo | -2 |\n";
        let blocks = parse_ui_blocks(md);
        assert_eq!(
            blocks[0],
            UiBlock::Code {
                language: Some("rust".to_owned()),
                code: "fn main() {}".to_owned()
            }
        );
        assert_eq!(
            blocks[1],
            UiBlock::Table {
                headers: vec!["City".to_owned(), "Temp".to_owned()],
                rows: vec![vec!["Oslo".to_owned(), "-2".to_owned()]]
            }
        );
    }

    #[test]
    fn mermaid_maps_to_code_block() {
        let blocks = parse_ui_blocks("```mermaid\ngraph TD\n```\n");
        assert_eq!(
            blocks,
            vec![UiBlock::Code {
                language: Some("mermaid".to_owned()),
                code: "graph TD".to_owned()
            }]
        );
    }

    #[test]
    fn key_value_parser_rejects_non_keys() {
        assert_eq!(
            parse_key_value("Total: $5"),
            Some(("Total".to_owned(), "$5".to_owned()))
        );
        assert_eq!(parse_key_value("no colon here"), None);
        assert_eq!(parse_key_value("Note: this is a very long sentence that keeps going and going past the limit for card material here"), None);
        assert_eq!(parse_key_value(": orphan value"), None);
        assert_eq!(parse_key_value("Key:"), None);
    }
}
