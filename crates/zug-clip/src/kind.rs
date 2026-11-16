//! Classification of a captured copy into its display kind.
//!
//! Format presence wins first (files / image); the decoded text is then
//! checked in order: color, email, link, text. All checks are pure
//! string work so they are unit-testable on any host.

/// The kind of a clipboard item, matching the Raycast parity target
/// (CLIP-01: text, images, files, links, emails, colors).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemKind {
    /// Plain text.
    Text,
    /// An image (`CF_DIBV5` / `PNG` present).
    Image,
    /// File paths (`CF_HDROP` present).
    Files,
    /// A URL.
    Link,
    /// An email address.
    Email,
    /// A color literal (`#RRGGBB`, `rgb(...)`, ...).
    Color,
}

impl ItemKind {
    /// Stable string form used in the database and dumps.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
            Self::Files => "files",
            Self::Link => "link",
            Self::Email => "email",
            Self::Color => "color",
        }
    }

    /// Human label used in kind filters and detail headers
    /// (`"Text"`, `"Images"`, …).
    pub fn label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Image => "Images",
            Self::Files => "Files",
            Self::Link => "Links",
            Self::Email => "Emails",
            Self::Color => "Colors",
        }
    }

    /// Inverse of [`ItemKind::as_str`]; `Text` for unknown strings.
    pub fn from_db_str(s: &str) -> Self {
        match s {
            "image" => Self::Image,
            "files" => Self::Files,
            "link" => Self::Link,
            "email" => Self::Email,
            "color" => Self::Color,
            _ => Self::Text,
        }
    }
}

/// Classify `text` (the decoded `CF_UNICODETEXT` payload, if any) given
/// which clipboard formats were present.
pub fn classify(text: Option<&str>, has_image_format: bool, has_file_format: bool) -> ItemKind {
    if has_file_format {
        return ItemKind::Files;
    }
    if has_image_format {
        return ItemKind::Image;
    }
    match text.map(str::trim) {
        Some(value) if !value.is_empty() => classify_text(value),
        _ => ItemKind::Text,
    }
}

fn classify_text(value: &str) -> ItemKind {
    if is_color(value) {
        ItemKind::Color
    } else if is_email(value) {
        ItemKind::Email
    } else if is_link(value) {
        ItemKind::Link
    } else {
        ItemKind::Text
    }
}

/// `#RGB` / `#RRGGBB`, or an `rgb(` / `rgba(` / `hsl(` / `hsla(` function.
pub fn is_color(value: &str) -> bool {
    if let Some(hex) = value.strip_prefix('#') {
        return (hex.len() == 3 || hex.len() == 6) && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    ["rgb(", "rgba(", "hsl(", "hsla("]
        .iter()
        .any(|prefix| value.to_ascii_lowercase().starts_with(prefix))
}

/// A single `@` with a dotted domain and no whitespace.
pub fn is_email(value: &str) -> bool {
    if value.chars().any(char::is_whitespace) {
        return false;
    }
    let mut parts = value.split('@');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(local), Some(domain), None) => {
            !local.is_empty() && domain.contains('.') && !domain.starts_with('.')
        }
        _ => false,
    }
}

/// `http://`, `https://` or `www.` with no whitespace.
pub fn is_link(value: &str) -> bool {
    if value.chars().any(char::is_whitespace) {
        return false;
    }
    value.starts_with("http://") || value.starts_with("https://") || value.starts_with("www.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_text_kinds() {
        assert_eq!(classify(Some("hello"), false, false), ItemKind::Text);
        assert_eq!(
            classify(Some("https://example.com/x"), false, false),
            ItemKind::Link
        );
        assert_eq!(
            classify(Some("www.example.com"), false, false),
            ItemKind::Link
        );
        assert_eq!(
            classify(Some("ada@example.com"), false, false),
            ItemKind::Email
        );
        assert_eq!(classify(Some("#4C8DFF"), false, false), ItemKind::Color);
        assert_eq!(classify(Some("#abc"), false, false), ItemKind::Color);
        assert_eq!(
            classify(Some("rgb(76, 141, 255)"), false, false),
            ItemKind::Color
        );
        assert_eq!(
            classify(Some("hsl(210, 100%, 65%)"), false, false),
            ItemKind::Color
        );
        assert_eq!(
            classify(Some("not an email@x y"), false, false),
            ItemKind::Text
        );
        assert_eq!(
            classify(Some("FFFFFF"), false, false),
            ItemKind::Text,
            "bare hex without # stays text"
        );
    }

    #[test]
    fn classify_format_presence_wins() {
        assert_eq!(classify(None, true, false), ItemKind::Image);
        assert_eq!(classify(Some("https://x"), true, false), ItemKind::Image);
        assert_eq!(classify(None, false, true), ItemKind::Files);
        assert_eq!(classify(Some("#fff"), false, true), ItemKind::Files);
        assert_eq!(classify(None, false, false), ItemKind::Text);
    }

    #[test]
    fn kind_roundtrip() {
        for kind in [
            ItemKind::Text,
            ItemKind::Image,
            ItemKind::Files,
            ItemKind::Link,
            ItemKind::Email,
            ItemKind::Color,
        ] {
            assert_eq!(ItemKind::from_db_str(kind.as_str()), kind);
        }
        assert_eq!(ItemKind::from_db_str("bogus"), ItemKind::Text);
    }
}
