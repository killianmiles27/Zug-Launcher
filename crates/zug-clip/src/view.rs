//! Clipboard History query/filter view model (CLIP-04).
//!
//! [`HistoryQuery`] drives the history list: free-text search over the
//! decoded text, source app and rename; a [`KindFilter`] per Raycast
//! parity (`Text|Images|Files|Links|Emails|Colors`); and an optional
//! source-app filter. [`matches_query`] is the pure predicate a list
//! renderer folds over the store contents; [`detail_preview`] builds
//! the detail pane model (char/word counts, color swatch, image
//! thumbnail info, link summary) from one item.
//!
//! OCR text (CLIP-09) participates when the caller passes it to
//! [`matches_query`], so image items become searchable once
//! [`crate::ocr`] has run. All helpers are pure and host-independent.

use crate::item::{ClipboardItem, FORMAT_DIBV5, FORMAT_PNG};
use crate::kind::ItemKind;

/// Kind filter for the history list. `All` disables the filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KindFilter {
    /// No kind filter.
    #[default]
    All,
    /// Plain text (also the default when no other kind matches).
    Text,
    /// Images.
    Images,
    /// Files.
    Files,
    /// Links.
    Links,
    /// Emails.
    Emails,
    /// Colors.
    Colors,
}

impl KindFilter {
    /// Parses `"all"`, `"text"`, `"image"`/`"images"`, `"files"`,
    /// `"link"`/`"links"`, `"email"`/`"emails"`, `"color"`/`"colors"`
    /// (case-insensitive).
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "all" => Some(Self::All),
            "text" | "texts" => Some(Self::Text),
            "image" | "images" => Some(Self::Images),
            "files" | "file" => Some(Self::Files),
            "link" | "links" | "url" | "urls" => Some(Self::Links),
            "email" | "emails" | "mail" => Some(Self::Emails),
            "color" | "colors" | "colour" | "colours" => Some(Self::Colors),
            _ => None,
        }
    }

    /// Human label (`"Text"`, `"Images"`, …).
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Text => "Text",
            Self::Images => "Images",
            Self::Files => "Files",
            Self::Links => "Links",
            Self::Emails => "Emails",
            Self::Colors => "Colors",
        }
    }

    /// Whether this filter accepts one item kind.
    pub fn accepts(self, kind: ItemKind) -> bool {
        match self {
            Self::All => true,
            Self::Text => kind == ItemKind::Text,
            Self::Images => kind == ItemKind::Image,
            Self::Files => kind == ItemKind::Files,
            Self::Links => kind == ItemKind::Link,
            Self::Emails => kind == ItemKind::Email,
            Self::Colors => kind == ItemKind::Color,
        }
    }
}

/// Query for the history list: search text + kind + source-app filters.
#[derive(Clone, Debug, Default)]
pub struct HistoryQuery {
    /// Substring search over text, source app, rename and OCR text.
    /// Empty (or whitespace-only) matches everything.
    pub search: String,
    /// Which kinds to show.
    pub kind: KindFilter,
    /// Show only items copied from this app (case-insensitive substring).
    /// `None` shows every app.
    pub source_app: Option<String>,
}

impl HistoryQuery {
    /// A query that matches every item.
    pub fn all() -> Self {
        Self::default()
    }

    /// Match one item. `ocr_text` is the OCR text already extracted for
    /// the item (CLIP-09), when available, so image items are found by
    /// their recognised words.
    pub fn matches(&self, item: &ClipboardItem, ocr_text: Option<&str>) -> bool {
        self.matches_query(item, ocr_text)
    }

    fn matches_query(&self, item: &ClipboardItem, ocr_text: Option<&str>) -> bool {
        if !self.kind.accepts(item.kind) {
            return false;
        }
        if let Some(app) = &self.source_app {
            let app = app.trim();
            if !app.is_empty() && !item.source_app.to_lowercase().contains(&app.to_lowercase()) {
                return false;
            }
        }
        let needle = self.search.trim();
        if needle.is_empty() {
            return true;
        }
        let needle = needle.to_lowercase();
        let title = item.display_title();
        let haystacks = [
            item.preview(),
            title,
            item.source_app.clone(),
            item.display_name.clone().unwrap_or_default(),
            ocr_text.map(str::to_owned).unwrap_or_default(),
        ];
        haystacks
            .iter()
            .any(|text| text.to_lowercase().contains(&needle))
    }
}

/// Filter `items` by `query`, newest first (the history list order).
pub fn filter_history<'a>(
    items: &'a [ClipboardItem],
    query: &HistoryQuery,
) -> Vec<&'a ClipboardItem> {
    let mut out: Vec<&ClipboardItem> = items
        .iter()
        .filter(|item| query.matches(item, None))
        .collect();
    out.sort_by(|a, b| {
        b.captured_at_ms
            .cmp(&a.captured_at_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

/// Color swatch parsed from a `#RGB` / `#RRGGBB` / `rgb(...)` literal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorSwatch {
    /// Canonical `#RRGGBB` (uppercase).
    pub hex: String,
    /// Red, green, blue.
    pub rgb: [u8; 3],
}

impl ColorSwatch {
    /// Parse a color literal; `None` for anything else.
    pub fn parse(text: &str) -> Option<Self> {
        let value = text.trim();
        if let Some(hex) = value.strip_prefix('#') {
            match hex.len() {
                3 => {
                    let short: Vec<char> = hex.chars().collect();
                    let mut rgb = [0u8; 3];
                    for (i, &channel) in short.iter().enumerate() {
                        let v = channel.to_digit(16)? as u8;
                        rgb[i] = v * 16 + v;
                    }
                    return Some(Self {
                        hex: format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]),
                        rgb,
                    });
                }
                6 => {
                    let mut rgb = [0u8; 3];
                    for i in 0..3 {
                        let part = &hex[i * 2..i * 2 + 2];
                        rgb[i] = u8::from_str_radix(part, 16).ok()?;
                    }
                    return Some(Self {
                        hex: format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]),
                        rgb,
                    });
                }
                _ => return None,
            }
        }
        let lower = value.to_ascii_lowercase();
        let inner = lower
            .strip_prefix("rgb(")
            .or_else(|| lower.strip_prefix("rgba("))?;
        let inner = inner.strip_suffix(')')?;
        let mut parts = inner.split(',');
        let mut rgb = [0u8; 3];
        for slot in &mut rgb {
            let part = parts.next()?.trim();
            let part = part.split('.').next().unwrap_or(part);
            *slot = part.parse().ok()?;
        }
        Some(Self {
            hex: format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]),
            rgb,
        })
    }
}

/// Image thumbnail info for the detail pane (dimensions + byte size).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageInfo {
    /// Clipboard format that carried the image (`PNG`, `CF_DIBV5`, …).
    pub format: String,
    /// Decoded width in pixels.
    pub width: u32,
    /// Decoded height in pixels.
    pub height: u32,
    /// Size of the blob in bytes.
    pub bytes: usize,
}

/// Link summary for the detail pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkSummary {
    /// The copied URL as one trimmed token.
    pub url: String,
    /// Host part (`example.com`); empty when it cannot be parsed.
    pub host: String,
    /// Scheme (`https`, `http`, `www`); empty when it cannot be parsed.
    pub scheme: String,
}

impl LinkSummary {
    /// Parse the first URL-looking token out of `text`.
    pub fn parse(text: &str) -> Option<Self> {
        let url = text
            .split_whitespace()
            .find(|token| {
                token.starts_with("http://")
                    || token.starts_with("https://")
                    || token.starts_with("www.")
            })?
            .trim_end_matches(['.', ',', ';', ')', ']'])
            .to_owned();
        let (scheme, rest) = if let Some(rest) = url.strip_prefix("https://") {
            ("https", rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            ("http", rest)
        } else {
            ("www", url.as_str())
        };
        let host = rest.split(['/', '?', '#']).next().unwrap_or("").to_owned();
        Some(Self {
            url,
            host,
            scheme: scheme.to_owned(),
        })
    }
}

/// Detail pane model for one item (CLIP-04).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetailPreview {
    /// Display title (rename-aware, never empty).
    pub title: String,
    /// Kind label (`"Text"`, `"Images"`, …).
    pub kind_label: String,
    /// App the copy came from.
    pub source_app: String,
    /// Capture time in Unix milliseconds.
    pub captured_at_ms: i64,
    /// Characters in the decoded text.
    pub char_count: usize,
    /// Whitespace-separated words in the decoded text.
    pub word_count: usize,
    /// Non-empty lines in the decoded text.
    pub line_count: usize,
    /// Formats stored for the item, sorted by name.
    pub formats: Vec<String>,
    /// Color swatch, when the item holds a color literal.
    pub color: Option<ColorSwatch>,
    /// Image thumbnail info, when the item holds an image.
    pub image: Option<ImageInfo>,
    /// Link summary, when the item holds a link.
    pub link: Option<LinkSummary>,
    /// Pinned (CLIP-08).
    pub pinned: bool,
}

/// Detail pane model for one item: decoded counts, color swatch, image
/// thumbnail info and link summary all derived without Win32.
pub fn detail_preview(item: &ClipboardItem) -> DetailPreview {
    let text = item.preview();
    let char_count = text.chars().count();
    let word_count = text.split_whitespace().count();
    let line_count = text.lines().filter(|line| !line.trim().is_empty()).count();
    let mut formats: Vec<String> = item
        .formats
        .iter()
        .map(|blob| blob.format.clone())
        .collect();
    formats.sort();

    let color = (item.kind == ItemKind::Color)
        .then(|| ColorSwatch::parse(&text))
        .flatten();
    let link = (item.kind == ItemKind::Link)
        .then(|| LinkSummary::parse(&text))
        .flatten();
    let image = image_info_for(item);

    DetailPreview {
        title: item.display_title(),
        kind_label: item.kind.label().to_owned(),
        source_app: item.source_app.clone(),
        captured_at_ms: item.captured_at_ms,
        char_count,
        word_count,
        line_count,
        formats,
        color,
        image,
        link,
        pinned: item.pinned,
    }
}

/// Thumbnail info for the item's image blob, decoding only what the
/// `image` crate can read (PNG today). Image blobs it cannot decode
/// report their byte size with zero dimensions — the detail pane can
/// still render them without panicking.
fn image_info_for(item: &ClipboardItem) -> Option<ImageInfo> {
    let blob = item
        .formats
        .iter()
        .find(|blob| blob.format == FORMAT_PNG || blob.format == FORMAT_DIBV5)?;
    let (width, height) = image::load_from_memory(&blob.data)
        .map(|image| (image.width(), image.height()))
        .unwrap_or((0, 0));
    Some(ImageInfo {
        format: blob.format.clone(),
        width,
        height,
        bytes: blob.data.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{build_item, FormatBlob, FORMAT_HTML, FORMAT_UNICODE_TEXT};

    fn text_blob(text: &str) -> FormatBlob {
        FormatBlob::new(
            FORMAT_UNICODE_TEXT,
            text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        )
    }

    fn text_item(text: &str, app: &str, captured_at_ms: i64) -> ClipboardItem {
        build_item(vec![text_blob(text)], app, captured_at_ms).expect("item")
    }

    fn png_item(app: &str, captured_at_ms: i64) -> ClipboardItem {
        let image = image::GrayImage::from_pixel(8, 4, image::Luma([77u8]));
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .expect("png encode");
        build_item(
            vec![FormatBlob::new(FORMAT_PNG, bytes)],
            app,
            captured_at_ms,
        )
        .expect("item")
    }

    #[test]
    fn kind_filter_parses_and_accepts() {
        assert_eq!(KindFilter::parse("all"), Some(KindFilter::All));
        assert_eq!(KindFilter::parse("Text"), Some(KindFilter::Text));
        assert_eq!(KindFilter::parse("images"), Some(KindFilter::Images));
        assert_eq!(KindFilter::parse("IMAGE"), Some(KindFilter::Images));
        assert_eq!(KindFilter::parse("files"), Some(KindFilter::Files));
        assert_eq!(KindFilter::parse("links"), Some(KindFilter::Links));
        assert_eq!(KindFilter::parse("url"), Some(KindFilter::Links));
        assert_eq!(KindFilter::parse("emails"), Some(KindFilter::Emails));
        assert_eq!(KindFilter::parse("colors"), Some(KindFilter::Colors));
        assert_eq!(KindFilter::parse("nope"), None);
        assert!(KindFilter::All.accepts(ItemKind::Email));
        assert!(KindFilter::Images.accepts(ItemKind::Image));
        assert!(!KindFilter::Text.accepts(ItemKind::Link));
        assert_eq!(KindFilter::Colors.label(), "Colors");
        assert_eq!(KindFilter::default(), KindFilter::All);
    }

    #[test]
    fn query_filters_by_kind_and_source_app() {
        let items = vec![
            text_item("hello world", "Notepad++", 1000),
            text_item("https://example.com/page", "Arc", 2000),
            text_item("ada@example.com", "Mail", 3000),
            png_item("Snipping Tool", 4000),
        ];
        let links = filter_history(
            &items,
            &HistoryQuery {
                search: String::new(),
                kind: KindFilter::Links,
                source_app: None,
            },
        );
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].source_app, "Arc");

        let by_app = filter_history(
            &items,
            &HistoryQuery {
                search: String::new(),
                kind: KindFilter::All,
                source_app: Some("notepad".to_owned()),
            },
        );
        assert_eq!(by_app.len(), 1);
        assert_eq!(by_app[0].source_app, "Notepad++");

        // Newest first.
        let all = filter_history(&items, &HistoryQuery::all());
        assert_eq!(all.len(), 4);
        assert_eq!(all[0].source_app, "Snipping Tool");
    }

    #[test]
    fn query_searches_text_app_rename_and_ocr() {
        let mut item = text_item("todo: hdr calibration screenshots", "Notepad++", 1000);
        item.display_name = Some("HDR checklist".to_owned());
        let image = png_item("Snipping Tool", 2000);

        // Substring search is case-insensitive and crosses fields.
        let query = |search: &str| HistoryQuery {
            search: search.to_owned(),
            kind: KindFilter::All,
            source_app: None,
        };
        assert!(query("HDR").matches(&item, None), "rename matches");
        assert!(query("hdr").matches(&item, None));
        assert!(query("calibration").matches(&item, None), "text matches");
        assert!(query("snip").matches(&image, None), "source app matches");
        assert!(!query("missing").matches(&item, None));
        assert!(HistoryQuery::all().matches(&item, None));

        // OCR text makes image items searchable by their words.
        assert!(
            query("hello").matches(&image, Some("hello world")),
            "ocr words match"
        );
        assert!(!query("hello").matches(&image, None));
        assert!(!query("hello").matches(&image, Some("")));
    }

    #[test]
    fn detail_preview_counts_and_kinds() {
        let item = text_item("one two\nthree\n\nfour", "Notepad++", 5000);
        let detail = detail_preview(&item);
        assert_eq!(detail.title, "one two");
        assert_eq!(detail.kind_label, "Text");
        assert_eq!(detail.source_app, "Notepad++");
        assert_eq!(detail.captured_at_ms, 5000);
        assert_eq!(detail.char_count, "one two\nthree\n\nfour".chars().count());
        assert_eq!(detail.word_count, 4);
        assert_eq!(detail.line_count, 3);
        assert_eq!(detail.formats, vec![FORMAT_UNICODE_TEXT]);
        assert!(detail.color.is_none());
        assert!(detail.image.is_none());
        assert!(detail.link.is_none());
        assert!(!detail.pinned);

        // Multi-format item lists every format.
        let multi = build_item(
            vec![
                text_blob("hello"),
                FormatBlob::new(FORMAT_HTML, b"<b>hello</b>".to_vec()),
            ],
            "Arc",
            6000,
        )
        .expect("item");
        let detail = detail_preview(&multi);
        assert_eq!(detail.formats, vec![FORMAT_UNICODE_TEXT, FORMAT_HTML]);
        assert_eq!(detail.title, "hello");
    }

    #[test]
    fn detail_preview_color_link_and_image() {
        let color = detail_preview(&text_item("#4c8dff", "Palette", 1));
        assert_eq!(
            color.color,
            Some(ColorSwatch {
                hex: "#4C8DFF".to_owned(),
                rgb: [0x4C, 0x8D, 0xFF],
            })
        );

        let link = detail_preview(&text_item("https://example.com/a/b?x=1", "Arc", 2));
        assert_eq!(
            link.link,
            Some(LinkSummary {
                url: "https://example.com/a/b?x=1".to_owned(),
                host: "example.com".to_owned(),
                scheme: "https".to_owned(),
            })
        );

        let image = detail_preview(&png_item("ShareX", 3));
        let info = image.image.expect("png thumbnail info");
        assert_eq!(info.width, 8);
        assert_eq!(info.height, 4);
        assert!(info.bytes > 0);
        assert_eq!(info.format, FORMAT_PNG);
    }

    #[test]
    fn detail_preview_rename_and_truncation() {
        let mut item = text_item(&"a".repeat(200), "App", 1);
        item.display_name = Some("Renamed clip".to_owned());
        assert_eq!(detail_preview(&item).title, "Renamed clip");

        item.display_name = None;
        let title = detail_preview(&item).title;
        assert_eq!(title.chars().count(), 60);
        assert!(title.ends_with('…'));
    }

    #[test]
    fn color_swatch_parses_hex_and_rgb() {
        assert_eq!(
            ColorSwatch::parse("#abc"),
            Some(ColorSwatch {
                hex: "#AABBCC".to_owned(),
                rgb: [0xAA, 0xBB, 0xCC],
            })
        );
        assert_eq!(
            ColorSwatch::parse("#4C8DFF"),
            Some(ColorSwatch {
                hex: "#4C8DFF".to_owned(),
                rgb: [0x4C, 0x8D, 0xFF],
            })
        );
        assert_eq!(
            ColorSwatch::parse("rgb(76, 141, 255)"),
            Some(ColorSwatch {
                hex: "#4C8DFF".to_owned(),
                rgb: [76, 141, 255],
            })
        );
        assert_eq!(ColorSwatch::parse("#12"), None);
        assert_eq!(ColorSwatch::parse("#GGGGGG"), None);
        assert_eq!(ColorSwatch::parse("not a color"), None);
    }

    #[test]
    fn link_summary_parses_host_and_scheme() {
        assert_eq!(
            LinkSummary::parse("see http://example.com/x, ok"),
            Some(LinkSummary {
                url: "http://example.com/x".to_owned(),
                host: "example.com".to_owned(),
                scheme: "http".to_owned(),
            })
        );
        assert_eq!(
            LinkSummary::parse("www.example.com/path"),
            Some(LinkSummary {
                url: "www.example.com/path".to_owned(),
                host: "www.example.com".to_owned(),
                scheme: "www".to_owned(),
            })
        );
        assert_eq!(LinkSummary::parse("no url here"), None);
    }
}
