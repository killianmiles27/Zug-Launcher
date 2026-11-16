//! Markdown / code rendering model (AI-06): `pulldown-cmark` parsed into
//! structured [`Block`]s for the GPUI renderer.
//!
//! The renderer (UI) consumes [`MarkdownDoc`] — headings, paragraphs,
//! ordered/unordered lists, wide tables, fenced/indented code with
//! language + `wrap` toggle, block quotes, Mermaid-with-SVG-stub, and
//! thematic breaks — never raw markdown. Parsing is pure and offline:
//! [`parse_markdown`] takes `&str` and returns blocks, so unit tests feed
//! canned markdown (including the [`zug_lab::FakeAiProvider`] canned
//! answer) and assert on exact strings.
//!
//! Mermaid source (` ```mermaid `) becomes [`Block::Mermaid`] with a
//! deterministic SVG stub from [`render_mermaid_svg`]: one stacked box per
//! non-empty source line. That stub is the layout contract the UI renders
//! until a real Mermaid engine lands; it is byte-stable for goldens.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

/// Column count above which a table is "wide" (horizontal scroll / squeeze).
pub const WIDE_TABLE_THRESHOLD: usize = 6;

/// One rendered markdown block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    /// ATX / setext heading (`level` is 1..=6).
    Heading {
        /// Heading level.
        level: u8,
        /// Plain heading text (inline markup stripped to text).
        text: String,
    },
    /// Paragraph text.
    Paragraph(String),
    /// Ordered (`ordered = true`) or unordered list (item plain texts).
    List {
        /// Whether the list is numbered.
        ordered: bool,
        /// One entry per item, in document order.
        items: Vec<String>,
    },
    /// Fenced or indented code. `wrap` is the UI line-wrap toggle
    /// (default `true`); `language` is `None` for indented / untagged
    /// fenced blocks.
    Code {
        /// Fence info language (first word of the info string).
        language: Option<String>,
        /// Verbatim code, trailing newline trimmed.
        code: String,
        /// Whether the UI wraps long lines.
        wrap: bool,
    },
    /// Wide-or-not table: header cells plus body rows (plain texts).
    Table {
        /// Header cell texts.
        headers: Vec<String>,
        /// Body rows, each with the same arity as `headers` when well formed.
        rows: Vec<Vec<String>>,
    },
    /// Block quote plain text (nested paragraphs joined with `\n`).
    BlockQuote(String),
    /// Mermaid diagram: verbatim `source` plus the SVG stub layout.
    Mermaid {
        /// Verbatim diagram source.
        source: String,
        /// SVG stub from [`render_mermaid_svg`].
        svg: String,
    },
    /// `---` / `***` thematic break.
    ThematicBreak,
}

/// A parsed markdown document: the render order is `blocks` order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MarkdownDoc {
    /// Render order blocks.
    pub blocks: Vec<Block>,
}

impl MarkdownDoc {
    /// Whether the document has no blocks.
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// Number of blocks.
    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    /// Every heading as `(level, text)`, in order.
    pub fn headings(&self) -> Vec<(u8, String)> {
        self.blocks
            .iter()
            .filter_map(|block| match block {
                Block::Heading { level, text } => Some((*level, text.clone())),
                _ => None,
            })
            .collect()
    }

    /// Every code block as `(&language, code, wrap)`, in order.
    pub fn code_blocks(&self) -> Vec<(Option<String>, &str, bool)> {
        self.blocks
            .iter()
            .filter_map(|block| match block {
                Block::Code {
                    language,
                    code,
                    wrap,
                } => Some((language.clone(), code.as_str(), *wrap)),
                _ => None,
            })
            .collect()
    }

    /// Whether the document contains a Mermaid diagram.
    pub fn has_mermaid(&self) -> bool {
        self.blocks
            .iter()
            .any(|block| matches!(block, Block::Mermaid { .. }))
    }

    /// How many tables have more than `threshold` columns.
    pub fn wide_table_count(&self, threshold: usize) -> usize {
        self.blocks
            .iter()
            .filter(|block| match block {
                Block::Table { headers, .. } => headers.len() > threshold,
                _ => false,
            })
            .count()
    }

    /// The wide tables as `(&headers, &rows)`, in order.
    pub fn wide_tables(&self, threshold: usize) -> Vec<(&Vec<String>, &Vec<Vec<String>>)> {
        self.blocks
            .iter()
            .filter_map(|block| match block {
                Block::Table { headers, rows } if headers.len() > threshold => {
                    Some((headers, rows))
                }
                _ => None,
            })
            .collect()
    }

    /// Toggles the `wrap` flag on the block at `index` when it is code.
    /// Returns the new value, or `None` when `index` is out of range or the
    /// block is not code.
    pub fn toggle_code_wrap(&mut self, index: usize) -> Option<bool> {
        match self.blocks.get_mut(index) {
            Some(Block::Code { wrap, .. }) => {
                *wrap = !*wrap;
                Some(*wrap)
            }
            _ => None,
        }
    }

    /// Plain-text projection: blocks joined with blank lines (headings get
    /// `#` prefixes, lists get `- ` / `1.` markers, code is verbatim). This
    /// is the a11y / copy fallback, not the rendered output.
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for (index, block) in self.blocks.iter().enumerate() {
            if index > 0 {
                out.push_str("\n\n");
            }
            match block {
                Block::Heading { level, text } => {
                    for _ in 0..*level {
                        out.push('#');
                    }
                    out.push(' ');
                    out.push_str(text);
                }
                Block::Paragraph(text) | Block::BlockQuote(text) => out.push_str(text),
                Block::List { ordered, items } => {
                    for (i, item) in items.iter().enumerate() {
                        if i > 0 {
                            out.push('\n');
                        }
                        if *ordered {
                            out.push_str(&format!("{}. ", i + 1));
                        } else {
                            out.push_str("- ");
                        }
                        out.push_str(item);
                    }
                }
                Block::Code { code, .. } => out.push_str(code),
                Block::Table { headers, rows } => {
                    out.push_str(&headers.join(" | "));
                    for row in rows {
                        out.push('\n');
                        out.push_str(&row.join(" | "));
                    }
                }
                Block::Mermaid { source, .. } => out.push_str(source),
                Block::ThematicBreak => out.push_str("---"),
            }
        }
        out
    }
}

/// Whether a table with `columns` columns is wide under `threshold`.
pub fn is_wide_table(columns: usize, threshold: usize) -> bool {
    columns > threshold
}

/// Escapes XML text for the SVG stub (`& < > " '`, `&` first).
pub fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Renders the deterministic Mermaid SVG stub: one stacked box per
/// non-empty source line (the first line, e.g. `graph TD`, is kept as its
/// own box so the layout shows the header too). Boxes are 600×36 with 8 px
/// gaps at `x = 20`; the canvas is 640 wide and grows with line count.
/// Output is byte-stable for goldens (pure function of `source`).
pub fn render_mermaid_svg(source: &str) -> String {
    let lines: Vec<&str> = source
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let count = lines.len().max(1);
    let height = 32 + count * 44;
    let mut svg = String::with_capacity(64 + lines.len() * 160);
    svg.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"640\" height=\"{height}\" viewBox=\"0 0 640 {height}\">"
    ));
    svg.push_str("<rect x=\"0\" y=\"0\" width=\"640\"");
    svg.push_str(&format!(" height=\"{height}\" fill=\"#10162a\"/>"));
    for (i, line) in lines.iter().enumerate() {
        let y = 16 + i * 44;
        let label = escape_xml(line.trim());
        svg.push_str(&format!(
            "<g><rect x=\"20\" y=\"{y}\" width=\"600\" height=\"36\" rx=\"6\" fill=\"#1b2a4a\" stroke=\"#4c8dff\"/>"
        ));
        svg.push_str(&format!(
            "<text x=\"28\" y=\"{}\" font-family=\"monospace\" font-size=\"13\" fill=\"#dbe6ff\">{}</text></g>",
            y + 22,
            label
        ));
    }
    svg.push_str("</svg>");
    svg
}

// ---- parsing internals -----------------------------------------------------

#[derive(Debug)]
struct TableBuilder {
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
    head: Vec<String>,
    row: Option<Vec<String>>,
    in_head: bool,
}

#[derive(Debug)]
enum Frame {
    Paragraph(String),
    Heading(u8, String),
    Code {
        language: Option<String>,
        code: String,
    },
    BlockQuote(String),
    ListItem(String),
    List {
        ordered: bool,
        items: Vec<String>,
    },
    TableCell(String),
    Table(TableBuilder),
}

impl Frame {
    /// Appends inline text to the frame's buffer (no-op for `List` / `Table`).
    fn push_text(&mut self, text: &str) {
        match self {
            Self::Paragraph(buf)
            | Self::Code { code: buf, .. }
            | Self::BlockQuote(buf)
            | Self::ListItem(buf)
            | Self::TableCell(buf) => buf.push_str(text),
            Self::Heading(_, buf) => buf.push_str(text),
            Self::List { .. } | Self::Table(_) => {}
        }
    }
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn code_language(kind: &CodeBlockKind<'_>) -> Option<String> {
    match kind {
        CodeBlockKind::Fenced(info) => {
            let language = info.split_whitespace().next().unwrap_or("").trim();
            if language.is_empty() {
                None
            } else {
                Some(language.to_owned())
            }
        }
        CodeBlockKind::Indented => None,
    }
}

fn append_to_top(stack: &mut [Frame], text: &str) {
    if let Some(top) = stack.last_mut() {
        top.push_text(text);
    }
}

/// Parses `source` into a [`MarkdownDoc`]. Pure: never fails — malformed
/// markdown degrades to paragraphs of text.
pub fn parse_markdown(source: &str) -> MarkdownDoc {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_GFM);
    options.insert(Options::ENABLE_FOOTNOTES);
    let parser = Parser::new_ext(source, options);

    let mut blocks: Vec<Block> = Vec::new();
    let mut stack: Vec<Frame> = Vec::new();

    for event in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => stack.push(Frame::Paragraph(String::new())),
                Tag::Heading { level, .. } => {
                    stack.push(Frame::Heading(heading_level(level), String::new()))
                }
                Tag::CodeBlock(kind) => {
                    let language = code_language(&kind);
                    stack.push(Frame::Code {
                        language,
                        code: String::new(),
                    });
                }
                Tag::BlockQuote(_) => stack.push(Frame::BlockQuote(String::new())),
                Tag::List(start) => stack.push(Frame::List {
                    ordered: start.is_some(),
                    items: Vec::new(),
                }),
                Tag::Item => stack.push(Frame::ListItem(String::new())),
                Tag::Table(_alignments) => stack.push(Frame::Table(TableBuilder {
                    headers: Vec::new(),
                    rows: Vec::new(),
                    head: Vec::new(),
                    row: None,
                    in_head: false,
                })),
                Tag::TableHead => {
                    if let Some(Frame::Table(builder)) = stack.last_mut() {
                        builder.in_head = true;
                        builder.head.clear();
                    }
                }
                Tag::TableRow => {
                    if let Some(Frame::Table(builder)) = stack.last_mut() {
                        builder.row = Some(Vec::new());
                    }
                }
                Tag::TableCell => stack.push(Frame::TableCell(String::new())),
                _ => {}
            },
            Event::End(end) => match end {
                TagEnd::Paragraph => {
                    if let Some(Frame::Paragraph(text)) = stack.pop() {
                        let parent_is_item = matches!(stack.last(), Some(Frame::ListItem(_)));
                        let parent_is_quote = matches!(stack.last(), Some(Frame::BlockQuote(_)));
                        if parent_is_item {
                            if let Some(Frame::ListItem(buf)) = stack.last_mut() {
                                if !buf.is_empty() && !text.is_empty() {
                                    buf.push(' ');
                                }
                                buf.push_str(text.trim());
                            }
                        } else if parent_is_quote {
                            if let Some(Frame::BlockQuote(buf)) = stack.last_mut() {
                                if !buf.is_empty() {
                                    buf.push('\n');
                                }
                                buf.push_str(text.trim());
                            }
                        } else if !text.trim().is_empty() {
                            blocks.push(Block::Paragraph(text.trim().to_owned()));
                        }
                    }
                }
                TagEnd::Heading(_) => {
                    if let Some(Frame::Heading(level, text)) = stack.pop() {
                        blocks.push(Block::Heading {
                            level,
                            text: text.trim().to_owned(),
                        });
                    }
                }
                TagEnd::CodeBlock => {
                    if let Some(Frame::Code { language, code }) = stack.pop() {
                        let code = code.trim_end_matches('\n').to_owned();
                        if language.as_deref() == Some("mermaid") {
                            let svg = render_mermaid_svg(&code);
                            blocks.push(Block::Mermaid { source: code, svg });
                        } else {
                            blocks.push(Block::Code {
                                language,
                                code,
                                wrap: true,
                            });
                        }
                    }
                }
                TagEnd::BlockQuote(_) => {
                    if let Some(Frame::BlockQuote(text)) = stack.pop() {
                        if !text.trim().is_empty() {
                            blocks.push(Block::BlockQuote(text.trim().to_owned()));
                        }
                    }
                }
                TagEnd::Item => {
                    if let Some(Frame::ListItem(text)) = stack.pop() {
                        if let Some(Frame::List { items, .. }) = stack.last_mut() {
                            items.push(text.trim().to_owned());
                        } else if !text.trim().is_empty() {
                            // Stray item (no list frame): keep as paragraph.
                            blocks.push(Block::Paragraph(text.trim().to_owned()));
                        }
                    }
                }
                TagEnd::List(_) => {
                    if let Some(Frame::List { ordered, items }) = stack.pop() {
                        blocks.push(Block::List { ordered, items });
                    }
                }
                TagEnd::TableCell => {
                    if let Some(Frame::TableCell(text)) = stack.pop() {
                        let text = text.trim().to_owned();
                        if let Some(Frame::Table(builder)) = stack.last_mut() {
                            if builder.in_head {
                                builder.head.push(text);
                            } else {
                                if builder.row.is_none() {
                                    builder.row = Some(Vec::new());
                                }
                                if let Some(row) = builder.row.as_mut() {
                                    row.push(text);
                                }
                            }
                        }
                    }
                }
                TagEnd::TableHead => {
                    if let Some(Frame::Table(builder)) = stack.last_mut() {
                        builder.headers = std::mem::take(&mut builder.head);
                        builder.in_head = false;
                    }
                }
                TagEnd::TableRow => {
                    if let Some(Frame::Table(builder)) = stack.last_mut() {
                        if let Some(row) = builder.row.take() {
                            builder.rows.push(row);
                        }
                    }
                }
                TagEnd::Table => {
                    if let Some(Frame::Table(builder)) = stack.pop() {
                        blocks.push(Block::Table {
                            headers: builder.headers,
                            rows: builder.rows,
                        });
                    }
                }
                // Inline starts (Emphasis / Strong / Link / Image / ...) have
                // no frame of their own; their text lands in the block they
                // sit inside. Html / footnote-definition ends carry nothing
                // renderable.
                _ => {}
            },
            Event::Text(text) => append_to_top(&mut stack, &text),
            Event::Code(code) => {
                append_to_top(&mut stack, &format!("`{code}`"));
            }
            Event::InlineMath(tex) | Event::DisplayMath(tex) => {
                append_to_top(&mut stack, &format!("${tex}$"));
            }
            Event::SoftBreak => append_to_top(&mut stack, " "),
            Event::HardBreak => append_to_top(&mut stack, "\n"),
            Event::Rule => blocks.push(Block::ThematicBreak),
            Event::TaskListMarker(checked) => {
                append_to_top(&mut stack, if checked { "[x] " } else { "[ ] " });
            }
            Event::FootnoteReference(label) => {
                append_to_top(&mut stack, &format!("[^{label}]"));
            }
            // Raw HTML carries no render text in this model.
            Event::Html(_) | Event::InlineHtml(_) => {}
        }
    }

    MarkdownDoc { blocks }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_heading_paragraph_and_list() {
        let doc = parse_markdown(
            "## Summary\n\nHello **world**.\n\n- one\n- two\n\n1. first\n2. second\n",
        );
        assert_eq!(doc.headings(), vec![(2, "Summary".to_owned())]);
        assert!(doc
            .blocks
            .contains(&Block::Paragraph("Hello world.".to_owned())));
        assert!(doc.blocks.contains(&Block::List {
            ordered: false,
            items: vec!["one".to_owned(), "two".to_owned()]
        }));
        assert!(doc.blocks.contains(&Block::List {
            ordered: true,
            items: vec!["first".to_owned(), "second".to_owned()]
        }));
    }

    #[test]
    fn parses_fenced_code_with_language_and_wrap_default() {
        let doc = parse_markdown("```rust\nfn main() {}\n```\n\n```\nplain\n```\n");
        let codes = doc.code_blocks();
        assert_eq!(codes.len(), 2);
        assert_eq!(codes[0].0.as_deref(), Some("rust"));
        assert_eq!(codes[0].1, "fn main() {}");
        assert!(codes[0].2, "wrap defaults to true");
        assert_eq!(codes[1].0, None);
        // Toggle flips the flag (UI wrap toggle contract).
        let mut mutable = doc;
        assert_eq!(mutable.toggle_code_wrap(0), Some(false));
        assert_eq!(mutable.toggle_code_wrap(0), Some(true));
        assert_eq!(mutable.toggle_code_wrap(99), None);
    }

    #[test]
    fn indented_code_has_no_language() {
        let doc = parse_markdown("Para.\n\n    indented line\n");
        let codes = doc.code_blocks();
        assert_eq!(codes.len(), 1);
        assert_eq!(codes[0].0, None);
    }

    #[test]
    fn parses_table_and_flags_wide() {
        let md = "| A | B | C | D | E | F | G |\n|---|---|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 | 6 | 7 |\n";
        let doc = parse_markdown(md);
        let wide = doc.wide_tables(WIDE_TABLE_THRESHOLD);
        assert_eq!(wide.len(), 1);
        assert_eq!(wide[0].0.len(), 7);
        assert_eq!(wide[0].1[0].len(), 7);
        assert!(is_wide_table(7, WIDE_TABLE_THRESHOLD));
        assert!(!is_wide_table(2, WIDE_TABLE_THRESHOLD));
        let narrow = parse_markdown("| A | B |\n|---|---|\n| 1 | 2 |\n");
        assert!(narrow.wide_tables(WIDE_TABLE_THRESHOLD).is_empty());
    }

    #[test]
    fn mermaid_becomes_svg_stub_with_escaped_labels() {
        let doc = parse_markdown("```mermaid\ngraph TD\n  A --> B\n```\n");
        assert!(doc.has_mermaid());
        match &doc.blocks[0] {
            Block::Mermaid { source, svg } => {
                assert!(source.contains("A --> B"));
                assert!(svg.starts_with("<svg "));
                assert!(svg.ends_with("</svg>"));
                assert!(svg.contains("&gt;"), "arrow escaped: {svg}");
                assert!(svg.contains("graph TD"));
            }
            other => panic!("expected mermaid block, got {other:?}"),
        }
        assert_eq!(render_mermaid_svg(""), render_mermaid_svg("   \n"));
        assert!(render_mermaid_svg("p&q").contains("p&amp;q"));
    }

    #[test]
    fn parses_canned_fake_answer_end_to_end() {
        let md = zug_lab::FakeAiProvider::canned().joined();
        let doc = parse_markdown(&md);
        assert_eq!(doc.headings(), vec![(2, "Summary".to_owned())]);
        assert_eq!(doc.code_blocks().len(), 1);
        assert_eq!(doc.code_blocks()[0].0.as_deref(), Some("toml"));
        assert_eq!(doc.wide_table_count(WIDE_TABLE_THRESHOLD), 0);
        assert!(doc.plain_text().contains("HDR setup"));
    }

    #[test]
    fn block_quote_and_thematic_break_and_plain_text() {
        let doc = parse_markdown("> quoted\n\n---\n\nBody.\n");
        assert!(doc.blocks.contains(&Block::BlockQuote("quoted".to_owned())));
        assert!(doc.blocks.contains(&Block::ThematicBreak));
        let plain = doc.plain_text();
        assert!(plain.contains("quoted"));
        assert!(plain.contains("---"));
    }

    #[test]
    fn empty_document_has_no_blocks() {
        let doc = parse_markdown("");
        assert!(doc.is_empty());
        assert_eq!(doc.len(), 0);
        assert_eq!(doc.plain_text(), "");
    }
}
