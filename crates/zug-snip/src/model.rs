//! Snippet data model (SNIP-03): the rows the SQLite store persists,
//! the 65K char cap, slug ids and the rich-text kinds.
//!
//! The struct is `serde`-serializable so SNIP-04 export is a direct
//! dump of these rows and every importer produces [`NewSnippet`]s.

use serde::{Deserialize, Serialize};

/// Maximum snippet body size, in characters (the 65K cap from SNIP-03).
pub const MAX_SNIPPET_CHARS: usize = 65_536;

/// Rich-text flavour of a snippet body.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SnippetKind {
    /// Plain text.
    #[default]
    Plain,
    /// HTML (stored verbatim; pasted as rich text when supported).
    Html,
    /// RTF (stored verbatim).
    Rtf,
}

impl SnippetKind {
    /// Stable string form (`plain` / `html` / `rtf`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Html => "html",
            Self::Rtf => "rtf",
        }
    }

    /// Parse the stable string form; `None` for anything else.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "plain" | "text" | "" => Some(Self::Plain),
            "html" => Some(Self::Html),
            "rtf" => Some(Self::Rtf),
            _ => None,
        }
    }

    /// Whether the body is rich text (HTML/RTF) rather than plain.
    pub fn is_rich(self) -> bool {
        !matches!(self, Self::Plain)
    }
}

impl std::fmt::Display for SnippetKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One snippet row: name + keyword + body + metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    /// Stable id (slug of the name, de-duplicated by the store).
    pub id: String,
    /// Display name (`Email signature`).
    pub name: String,
    /// Expansion keyword (`sig`); empty means "no keyword".
    pub keyword: String,
    /// Body template (may contain `{placeholders}`).
    pub body: String,
    /// Folder name, if any.
    pub folder: Option<String>,
    /// Tags (`work`, `email`).
    pub tags: Vec<String>,
    /// Whether the snippet is pinned to the top of search.
    pub pinned: bool,
    /// Plain / HTML / RTF.
    pub kind: SnippetKind,
    /// Unix epoch millis when created.
    pub created_at_ms: i64,
    /// Unix epoch millis of the last edit.
    pub updated_at_ms: i64,
    /// How many times the snippet was expanded.
    pub use_count: i64,
}

impl Snippet {
    /// Body length in characters.
    pub fn body_char_count(&self) -> usize {
        self.body.chars().count()
    }

    /// Whether the body fits the 65K cap.
    pub fn within_cap(&self) -> bool {
        self.body_char_count() <= MAX_SNIPPET_CHARS
    }

    /// Plain-text preview for search rows (HTML tags stripped).
    pub fn preview(&self) -> String {
        crate::util::plain_preview(&self.body)
    }
}

/// Input for creating a snippet (the store assigns id/timestamps).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewSnippet {
    /// Display name (required).
    pub name: String,
    /// Expansion keyword.
    pub keyword: String,
    /// Body template.
    pub body: String,
    /// Folder name.
    pub folder: Option<String>,
    /// Tags.
    pub tags: Vec<String>,
    /// Pinned at creation.
    pub pinned: bool,
    /// Rich-text flavour.
    pub kind: SnippetKind,
}

impl NewSnippet {
    /// Builder: name + body.
    pub fn new(name: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            body: body.into(),
            ..Self::default()
        }
    }

    /// Builder: keyword.
    pub fn with_keyword(mut self, keyword: impl Into<String>) -> Self {
        self.keyword = keyword.into();
        self
    }

    /// Builder: folder.
    pub fn with_folder(mut self, folder: impl Into<String>) -> Self {
        self.folder = Some(folder.into());
        self
    }

    /// Builder: tags.
    pub fn with_tags(mut self, tags: Vec<String>) -> Self {
        self.tags = tags;
        self
    }

    /// Builder: pinned.
    pub fn with_pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    /// Builder: kind.
    pub fn with_kind(mut self, kind: SnippetKind) -> Self {
        self.kind = kind;
        self
    }

    /// Body length in characters.
    pub fn body_char_count(&self) -> usize {
        self.body.chars().count()
    }
}

/// Validates create/update input: name and body rules + the 65K cap.
/// Returns the first problem as a human-readable string.
pub fn validate_new(input: &NewSnippet) -> Result<(), String> {
    if input.name.trim().is_empty() {
        return Err("snippet name must not be empty".to_owned());
    }
    let count = input.body_char_count();
    if count > MAX_SNIPPET_CHARS {
        return Err(format!(
            "snippet body is {count} characters, over the {MAX_SNIPPET_CHARS} character cap"
        ));
    }
    for tag in &input.tags {
        if tag.trim().is_empty() {
            return Err("snippet tags must not be empty".to_owned());
        }
    }
    Ok(())
}

/// Is `text` over the character cap?
pub fn over_cap(body: &str) -> bool {
    body.chars().count() > MAX_SNIPPET_CHARS
}

/// Slug id for a snippet name (`Email Signature!` -> `email-signature`).
/// Falls back to `snippet` when the name has no alphanumerics.
pub fn slug_id(name: &str) -> String {
    let slug = crate::util::slug(name);
    if slug.is_empty() {
        "snippet".to_owned()
    } else {
        slug
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cap_boundary_is_exactly_max_chars() {
        assert!(
            NewSnippet::new("a", "x".repeat(MAX_SNIPPET_CHARS)).body_char_count()
                <= MAX_SNIPPET_CHARS
        );
        assert!(validate_new(&NewSnippet::new("a", "x".repeat(MAX_SNIPPET_CHARS))).is_ok());
        assert!(validate_new(&NewSnippet::new("a", "x".repeat(MAX_SNIPPET_CHARS + 1))).is_err());
        assert!(over_cap(&"x".repeat(MAX_SNIPPET_CHARS + 1)));
        assert!(!over_cap("short"));
    }

    #[test]
    fn name_is_required_and_empty_tags_rejected() {
        assert!(validate_new(&NewSnippet::new("  ", "body")).is_err());
        assert!(
            validate_new(&NewSnippet::new("n", "body").with_tags(vec![" ".to_owned()])).is_err()
        );
        assert!(validate_new(&NewSnippet::new("n", "body")).is_ok());
    }

    #[test]
    fn slug_id_falls_back_for_punctuation_only_names() {
        assert_eq!(slug_id("Email Signature!"), "email-signature");
        assert_eq!(slug_id("!!!"), "snippet");
    }

    #[test]
    fn kind_round_trips_through_stable_strings() {
        for kind in [SnippetKind::Plain, SnippetKind::Html, SnippetKind::Rtf] {
            assert_eq!(SnippetKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(SnippetKind::parse("bogus"), None);
        assert!(SnippetKind::Html.is_rich());
        assert!(!SnippetKind::default().is_rich());
    }
}
