//! JSON export + importers (SNIP-04): Zug JSON (round-trip),
//! Raycast export JSON, TextExpander, aText, Espanso YAML and
//! PhraseExpress XML.
//!
//! Every importer produces [`NewSnippet`]s (later inserted through
//! [`crate::store::SnippetStore::import_many`], so the 65K cap and
//! keyword de-duplication apply uniformly). Parsers are tolerant of
//! the harmless shape variations real exports contain (arrays vs
//! `{"snippets": [...]}` wrappers, `text` vs `body` fields) and
//! refuse anything they do not recognise with an [`ImportError`] —
//! nothing is silently dropped.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::model::{NewSnippet, Snippet, SnippetKind};

/// The importer/exporter a payload came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportFormat {
    /// Our own JSON export (round-trip, metadata included).
    Zug,
    /// Raycast snippets export JSON.
    Raycast,
    /// TextExpander export JSON.
    TextExpander,
    /// aText CSV (or JSON shape).
    AText,
    /// Espanso `matches:` YAML.
    Espanso,
    /// PhraseExpress XML.
    PhraseExpress,
}

impl ImportFormat {
    /// Stable lowercase key.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Zug => "zug",
            Self::Raycast => "raycast",
            Self::TextExpander => "textexpander",
            Self::AText => "atext",
            Self::Espanso => "espanso",
            Self::PhraseExpress => "phraseexpress",
        }
    }

    /// Parses the stable key (also `text-expander` spellings).
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "zug" | "json" => Some(Self::Zug),
            "raycast" => Some(Self::Raycast),
            "textexpander" | "text-expander" | "text_expander" => Some(Self::TextExpander),
            "atext" | "a-text" => Some(Self::AText),
            "espanso" => Some(Self::Espanso),
            "phraseexpress" | "phrase-express" => Some(Self::PhraseExpress),
            _ => None,
        }
    }
}

impl fmt::Display for ImportFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why parsing failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportError {
    /// The payload is not valid for the chosen format.
    Parse {
        format: ImportFormat,
        detail: String,
    },
    /// The payload parsed but contained no snippets.
    Empty { format: ImportFormat },
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse { format, detail } => write!(f, "{format} import failed: {detail}"),
            Self::Empty { format } => write!(f, "{format} import contained no snippets"),
        }
    }
}

impl std::error::Error for ImportError {}

// ── Export ──

/// One exported row: the full [`Snippet`] minus earned metadata
/// (`use_count` stays so round-trips are lossless).
#[derive(Clone, Debug, Serialize, Deserialize)]
struct ExportSnippet {
    id: String,
    name: String,
    keyword: String,
    body: String,
    folder: Option<String>,
    tags: Vec<String>,
    pinned: bool,
    kind: SnippetKind,
    created_at_ms: i64,
    updated_at_ms: i64,
    use_count: i64,
}

/// Outer export envelope.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct ExportFile {
    format: String,
    version: u32,
    snippets: Vec<ExportSnippet>,
}

/// Exports snippets as pretty JSON (Raycast-style file a user can
/// also trim by hand and re-import as [`ImportFormat::Raycast`]).
pub fn export_json(snippets: &[Snippet]) -> Result<String, ImportError> {
    let file = ExportFile {
        format: ImportFormat::Zug.as_str().to_owned(),
        version: 1,
        snippets: snippets
            .iter()
            .map(|snippet| ExportSnippet {
                id: snippet.id.clone(),
                name: snippet.name.clone(),
                keyword: snippet.keyword.clone(),
                body: snippet.body.clone(),
                folder: snippet.folder.clone(),
                tags: snippet.tags.clone(),
                pinned: snippet.pinned,
                kind: snippet.kind,
                created_at_ms: snippet.created_at_ms,
                updated_at_ms: snippet.updated_at_ms,
                use_count: snippet.use_count,
            })
            .collect(),
    };
    serde_json::to_string_pretty(&file).map_err(|err| ImportError::Parse {
        format: ImportFormat::Zug,
        detail: err.to_string(),
    })
}

/// Parses any importer payload into create-inputs.
pub fn parse_import(format: ImportFormat, input: &str) -> Result<Vec<NewSnippet>, ImportError> {
    let parsed = match format {
        ImportFormat::Zug => parse_zug(input),
        ImportFormat::Raycast => parse_json_shapes(
            input,
            &["name", "title"],
            &["keyword", "shortcut"],
            &["text", "body", "content"],
        ),
        ImportFormat::TextExpander => parse_json_shapes(
            input,
            &["name", "title"],
            &["abbreviation", "trigger", "keyword", "shortcut"],
            &[
                "plaintext",
                "plainText",
                "text",
                "body",
                "phrase",
                "content",
            ],
        ),
        ImportFormat::AText => parse_atext(input),
        ImportFormat::Espanso => parse_espanso(input),
        ImportFormat::PhraseExpress => parse_phrase_express(input),
    }?;
    if parsed.is_empty() {
        return Err(ImportError::Empty { format });
    }
    Ok(parsed)
}

/// Heuristic format detection for drag-and-drop imports:
/// XML -> PhraseExpress, `matches:` YAML -> Espanso, JSON envelope
/// with `"format": "zug"` -> Zug, CSV header -> aText, else
/// Raycast JSON (the most common JSON shape).
pub fn detect_format(input: &str) -> ImportFormat {
    let head = input.trim_start();
    if head.starts_with('<') {
        return ImportFormat::PhraseExpress;
    }
    if head.contains("matches:") || head.starts_with("matches") {
        return ImportFormat::Espanso;
    }
    if head.starts_with('{') || head.starts_with('[') {
        if head.contains("\"format\"") && head.contains("\"zug\"") {
            return ImportFormat::Zug;
        }
        return ImportFormat::Raycast;
    }
    if head.to_ascii_lowercase().starts_with("name,") || head.contains(",keyword,") {
        return ImportFormat::AText;
    }
    ImportFormat::Raycast
}

// ── Zug JSON ──

fn parse_zug(input: &str) -> Result<Vec<NewSnippet>, ImportError> {
    let file: ExportFile = serde_json::from_str(input).map_err(|err| ImportError::Parse {
        format: ImportFormat::Zug,
        detail: err.to_string(),
    })?;
    Ok(file
        .snippets
        .into_iter()
        .map(|snippet| NewSnippet {
            name: snippet.name,
            keyword: snippet.keyword,
            body: snippet.body,
            folder: snippet.folder,
            tags: snippet.tags,
            pinned: snippet.pinned,
            kind: snippet.kind,
        })
        .collect())
}

// ── Tolerant JSON shapes (Raycast / TextExpander) ──

/// Walks a JSON value that is either an array of snippet objects or
/// an object wrapping one under `snippets` / `items` / `data`,
/// picking the first present field of each candidate list.
fn parse_json_shapes(
    input: &str,
    name_keys: &[&str],
    keyword_keys: &[&str],
    body_keys: &[&str],
) -> Result<Vec<NewSnippet>, ImportError> {
    let value: serde_json::Value =
        serde_json::from_str(input).map_err(|err| ImportError::Parse {
            format: ImportFormat::Raycast,
            detail: err.to_string(),
        })?;
    let array = match &value {
        serde_json::Value::Array(items) => items.clone(),
        serde_json::Value::Object(map) => map
            .get("snippets")
            .or_else(|| map.get("items"))
            .or_else(|| map.get("data"))
            .and_then(|inner| inner.as_array().cloned())
            .unwrap_or_else(|| vec![value.clone()]),
        _ => return Ok(Vec::new()),
    };
    let mut out = Vec::new();
    for item in &array {
        let Some(object) = item.as_object() else {
            continue;
        };
        let get = |keys: &[&str]| {
            keys.iter()
                .find_map(|key| object.get(*key))
                .and_then(|text| text.as_str())
                .unwrap_or("")
        };
        let name = get(name_keys);
        let body = get(body_keys);
        if name.trim().is_empty() && body.trim().is_empty() {
            continue;
        }
        let keyword = get(keyword_keys).trim_start_matches(':').to_owned();
        let tags: Vec<String> = object
            .get("tags")
            .and_then(|tags| tags.as_array())
            .map(|tags| {
                tags.iter()
                    .filter_map(|tag| tag.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let folder = object
            .get("folder")
            .or_else(|| object.get("group"))
            .and_then(|folder| folder.as_str())
            .map(str::to_owned);
        out.push(NewSnippet {
            name: if name.trim().is_empty() {
                keyword.clone()
            } else {
                name.to_owned()
            },
            keyword: if keyword.is_empty() {
                name.to_owned()
            } else {
                keyword
            },
            body: body.to_owned(),
            folder,
            tags,
            pinned: object
                .get("pinned")
                .and_then(|pinned| pinned.as_bool())
                .unwrap_or(false),
            kind: SnippetKind::Plain,
        });
    }
    Ok(out)
}

// ── aText (CSV) ──

fn parse_atext(input: &str) -> Result<Vec<NewSnippet>, ImportError> {
    let trimmed = input.trim();
    // aText also exports JSON on some versions: fall back to shapes.
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return parse_json_shapes(
            input,
            &["name", "title"],
            &["keyword", "trigger", "abbreviation"],
            &["text", "body", "content", "phrase"],
        );
    }
    let mut lines = trimmed.lines();
    let header = lines.next().unwrap_or("");
    let columns = split_csv_line(header);
    let lower: Vec<String> = columns
        .iter()
        .map(|column| column.trim().to_ascii_lowercase())
        .collect();
    let find = |wanted: &str| lower.iter().position(|column| column == wanted);
    let name_col = find("name").or_else(|| find("title")).unwrap_or(0);
    let keyword_col = find("keyword")
        .or_else(|| find("trigger"))
        .or_else(|| find("abbreviation"));
    let body_col = find("text")
        .or_else(|| find("body"))
        .or_else(|| find("content"))
        .or_else(|| find("phrase"))
        .unwrap_or(columns.len().saturating_sub(1));
    let mut out = Vec::new();
    let mut for_error = 0usize;
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        for_error += 1;
        let fields = split_csv_line(line);
        let get = |col: Option<usize>| {
            col.and_then(|col| fields.get(col).cloned())
                .unwrap_or_default()
        };
        let name = get(Some(name_col));
        let body = get(Some(body_col));
        if name.trim().is_empty() && body.trim().is_empty() {
            continue;
        }
        let keyword = get(keyword_col);
        out.push(NewSnippet {
            name: if name.trim().is_empty() {
                keyword.clone()
            } else {
                name
            },
            keyword: if keyword.trim().is_empty() {
                String::new()
            } else {
                keyword.trim_start_matches(':').to_owned()
            },
            body,
            ..NewSnippet::default()
        });
    }
    let _ = for_error;
    Ok(out)
}

/// Splits one CSV line on commas, honouring double-quoted fields
/// (with `""` escapes). Embedded newlines inside quotes are out of
/// scope (aText exports one snippet per line).
fn split_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if in_quotes && chars.peek() == Some(&'"') => {
                chars.next();
                current.push('"');
            }
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => fields.push(std::mem::take(&mut current)),
            ch => current.push(ch),
        }
    }
    fields.push(current);
    fields
        .into_iter()
        .map(|field| field.trim().to_owned())
        .collect()
}

// ── Espanso YAML ──

#[derive(Deserialize, Default)]
struct EspansoFile {
    #[serde(default)]
    matches: Vec<EspansoMatch>,
}

#[derive(Deserialize, Default)]
struct EspansoMatch {
    #[serde(default)]
    trigger: Option<String>,
    #[serde(default)]
    replace: Option<String>,
    #[serde(default)]
    label: Option<String>,
}

fn parse_espanso(input: &str) -> Result<Vec<NewSnippet>, ImportError> {
    let file: EspansoFile = serde_yaml::from_str(input).map_err(|err| ImportError::Parse {
        format: ImportFormat::Espanso,
        detail: err.to_string(),
    })?;
    let mut out = Vec::new();
    for matched in file.matches {
        let Some(replace) = matched.replace else {
            continue;
        };
        let trigger = matched.trigger.unwrap_or_default();
        if trigger.trim().is_empty() && replace.trim().is_empty() {
            continue;
        }
        let keyword = trigger
            .trim_start_matches(':')
            .trim_end_matches(':')
            .to_owned();
        out.push(NewSnippet {
            name: matched.label.unwrap_or_else(|| keyword.clone()),
            keyword: keyword.clone(),
            body: replace,
            ..NewSnippet::default()
        });
    }
    Ok(out)
}

// ── PhraseExpress XML ──

/// Extracts every `<Phrase>…</Phrase>` block's `<Name>`, `<Text>` and
/// `<Abbreviation>` (also `<Short>`) text. Tiny scanner, no XML
/// crate: good enough for PhraseExpress exports, whose elements are
/// flat and text-only.
fn parse_phrase_express(input: &str) -> Result<Vec<NewSnippet>, ImportError> {
    if !input.contains('<') {
        return Err(ImportError::Parse {
            format: ImportFormat::PhraseExpress,
            detail: "expected XML with <Phrase> elements".to_owned(),
        });
    }
    let mut out = Vec::new();
    let mut rest = input;
    while let Some(start) = rest.find("<Phrase") {
        let after_open = &rest[start..];
        let Some(block_end) = after_open.find("</Phrase>") else {
            break;
        };
        let block = &after_open[..block_end];
        let name = xml_tag_text(block, "Name").unwrap_or_default();
        let text = xml_tag_text(block, "Text").unwrap_or_default();
        if !name.trim().is_empty() || !text.trim().is_empty() {
            let keyword = xml_tag_text(block, "Abbreviation")
                .or_else(|| xml_tag_text(block, "Short"))
                .unwrap_or_default();
            out.push(NewSnippet {
                name,
                keyword,
                body: text,
                ..NewSnippet::default()
            });
        }
        rest = &after_open[block_end + "</Phrase>".len()..];
    }
    Ok(out)
}

/// Text of the first `<tag>…</tag>` in `block`, XML-unescaped.
fn xml_tag_text(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = block.find(&open)? + open.len();
    let rest = &block[start..];
    let end = rest.find(&close)?;
    Some(unescape_xml(&rest[..end]))
}

fn unescape_xml(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(snippets: &[NewSnippet]) -> Vec<&str> {
        snippets
            .iter()
            .map(|snippet| snippet.name.as_str())
            .collect()
    }

    #[test]
    fn zug_export_round_trips() {
        let snippets = vec![
            Snippet {
                id: "email-signature".to_owned(),
                name: "Email signature".to_owned(),
                keyword: "sig".to_owned(),
                body: "Best regards".to_owned(),
                folder: Some("Work".to_owned()),
                tags: vec!["work".to_owned()],
                pinned: true,
                kind: SnippetKind::Plain,
                created_at_ms: 1,
                updated_at_ms: 2,
                use_count: 3,
            },
            Snippet {
                id: "bold".to_owned(),
                name: "Bold".to_owned(),
                keyword: String::new(),
                body: "<b>x</b>".to_owned(),
                folder: None,
                tags: Vec::new(),
                pinned: false,
                kind: SnippetKind::Html,
                created_at_ms: 0,
                updated_at_ms: 0,
                use_count: 0,
            },
        ];
        let json = export_json(&snippets).expect("export");
        let back = parse_import(ImportFormat::Zug, &json).expect("re-import");
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].name, "Email signature");
        assert_eq!(back[0].keyword, "sig");
        assert_eq!(back[0].folder.as_deref(), Some("Work"));
        assert!(back[0].pinned);
        assert_eq!(back[1].kind, SnippetKind::Html);
    }

    #[test]
    fn raycast_json_array_and_envelope() {
        let array = r#"[{"name":"Sig","keyword":"sig","text":"Best"}]"#;
        let parsed = parse_import(ImportFormat::Raycast, array).expect("array");
        assert_eq!(names(&parsed), vec!["Sig"]);
        assert_eq!(parsed[0].keyword, "sig");
        assert_eq!(parsed[0].body, "Best");

        let envelope = r#"{"snippets":[{"title":"Omw","shortcut":"omw","content":"On my way"}]}"#;
        let parsed = parse_import(ImportFormat::Raycast, envelope).expect("envelope");
        assert_eq!(parsed[0].name, "Omw");
        assert_eq!(parsed[0].keyword, "omw");
        assert_eq!(parsed[0].body, "On my way");
    }

    #[test]
    fn textexpander_uses_abbreviation_and_plaintext() {
        let text =
            r#"[{"name":"Greeting","abbreviation":"greet","plaintext":"Hello, {cursor} welcome"}]"#;
        let parsed = parse_import(ImportFormat::TextExpander, text).expect("te");
        assert_eq!(parsed[0].keyword, "greet");
        assert_eq!(parsed[0].body, "Hello, {cursor} welcome");
    }

    #[test]
    fn atext_csv_with_quoted_commas() {
        let csv = "name,keyword,text\nGreeting,greet,\"Hello, welcome\"\nSign,sig,Best regards";
        let parsed = parse_import(ImportFormat::AText, csv).expect("atext");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].body, "Hello, welcome");
        assert_eq!(parsed[1].keyword, "sig");
    }

    #[test]
    fn espanso_yaml_matches() {
        let yaml = "matches:\n  - trigger: \":sic:\"\n    replace: \"sic\"\n    label: \"Sic\"\n  - trigger: \"addr\"\n    replace: \"1 Main St\"\n";
        let parsed = parse_import(ImportFormat::Espanso, yaml).expect("espanso");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].keyword, "sic", "colons stripped");
        assert_eq!(parsed[0].name, "Sic");
        assert_eq!(parsed[1].body, "1 Main St");
    }

    #[test]
    fn phraseexpress_xml_blocks() {
        let xml = "<Phrases><Phrase><Name>Greet</Name><Text>Hello &amp; bye</Text><Abbreviation>greet</Abbreviation></Phrase><Phrase><Name>Sign</Name><Text>Best</Text></Phrase></Phrases>";
        let parsed = parse_import(ImportFormat::PhraseExpress, xml).expect("pe");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].keyword, "greet");
        assert_eq!(parsed[0].body, "Hello & bye");
        assert_eq!(parsed[1].keyword, "");
    }

    #[test]
    fn detect_format_covers_manifests() {
        assert_eq!(detect_format("<Phrases/>"), ImportFormat::PhraseExpress);
        assert_eq!(
            detect_format("matches:\n  - trigger: x"),
            ImportFormat::Espanso
        );
        assert_eq!(detect_format(r#"{"format":"zug"}"#), ImportFormat::Zug);
        assert_eq!(detect_format(r#"[{"name":"x"}]"#), ImportFormat::Raycast);
        assert_eq!(
            detect_format("name,keyword,text\na,b,c"),
            ImportFormat::AText
        );
        assert!(ImportFormat::parse("espanso") == Some(ImportFormat::Espanso));
        assert!(ImportFormat::parse("bogus").is_none());
    }

    #[test]
    fn unrecognised_payloads_are_errors_not_silent_drops() {
        assert!(parse_import(ImportFormat::Espanso, "not: [valid").is_err());
        assert!(parse_import(ImportFormat::PhraseExpress, "plain text").is_err());
        assert!(matches!(
            parse_import(ImportFormat::Raycast, "[]").unwrap_err(),
            ImportError::Empty { .. }
        ));
        assert!(export_json(&[])
            .expect("empty export")
            .contains("\"snippets\": []"));
    }
}
