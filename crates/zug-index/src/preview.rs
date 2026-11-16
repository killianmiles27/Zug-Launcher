//! FILE-07 — Quick Look preview (Ctrl+Y).
//!
//! A dispatcher over native extractors: images (incl. SVG as images),
//! text/code (with a syntax-token hint), markdown (rendered to HTML
//! with `pulldown-cmark`), PDF first-page info, and video poster
//! metadata. When no native extractor applies, the preview falls back
//! to a dry-run `IPreviewHandler` plan (never hosts a COM handler in
//! lab — AGENTS.md §2.4).

use crate::metadata::{count_pdf_pages, image_dimensions};

/// What a Quick Look preview contains.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewKind {
    /// Raster image (PNG/JPEG/GIF/BMP/WebP).
    Image,
    /// SVG rendered as an image (dimensions + title).
    SvgImage,
    /// Plain text / code excerpt.
    Text,
    /// Markdown rendered to HTML.
    Markdown,
    /// PDF first-page info (page count + first-page hint).
    Pdf,
    /// Video poster metadata (duration when the MP4 header carries it).
    Video,
    /// No native extractor: system `IPreviewHandler` fallback.
    HandlerFallback,
}

impl PreviewKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::SvgImage => "svg",
            Self::Text => "text",
            Self::Markdown => "markdown",
            Self::Pdf => "pdf",
            Self::Video => "video",
            Self::HandlerFallback => "handler",
        }
    }
}

/// One Quick Look preview (FILE-07).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickLookPreview {
    /// What kind of preview this is.
    pub kind: PreviewKind,
    /// File name (header).
    pub title: String,
    /// Subtitle line (`1920 × 1080 · 1.8 MB`).
    pub subtitle: String,
    /// Body: image dimensions / text excerpt / markdown HTML / hint.
    pub body: String,
    /// HTML body for markdown previews (empty for other kinds).
    pub html: String,
    /// Image width/height when known.
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Whether the native extractor ran (false for handler fallback).
    pub native: bool,
}

impl QuickLookPreview {
    /// Fallback preview: the system preview handler will render it.
    pub fn handler_fallback(path: &str) -> Self {
        let title = file_name_of(path);
        Self {
            title,
            subtitle: "System preview".to_owned(),
            body: format!("IPreviewHandler will render {path:?}"),
            html: String::new(),
            kind: PreviewKind::HandlerFallback,
            width: None,
            height: None,
            native: false,
        }
    }
}

/// Dispatches a Quick Look preview for `path` given its header bytes.
/// `header` is the first bytes of the file (or empty for stat-only).
pub fn preview_for(path: &str, header: &[u8]) -> QuickLookPreview {
    let title = file_name_of(path);
    let lower = title.to_ascii_lowercase();
    if lower.ends_with(".svg") {
        let (w, h) = image_dimensions(&title, header);
        let subtitle = dimensions_subtitle(w, h, header.len() as u64);
        let (w2, h2) = (w.unwrap_or(0), h.unwrap_or(0));
        return QuickLookPreview {
            kind: PreviewKind::SvgImage,
            title,
            subtitle,
            body: format!("Vector image {w2} × {h2} rendered as bitmap"),
            html: String::new(),
            width: w,
            height: h,
            native: true,
        };
    }
    if lower.ends_with(".md") || lower.ends_with(".markdown") {
        let text = String::from_utf8_lossy(header).to_string();
        let html = render_markdown(&text);
        return QuickLookPreview {
            kind: PreviewKind::Markdown,
            subtitle: first_markdown_heading(&text, &title),
            title,
            body: text.chars().take(2_000).collect(),
            html,
            width: None,
            height: None,
            native: true,
        };
    }
    if lower.ends_with(".pdf") {
        let pages = count_pdf_pages(header).unwrap_or(0);
        let subtitle = if pages > 0 {
            format!("{pages} pages · first page")
        } else {
            "First page".to_owned()
        };
        return QuickLookPreview {
            kind: PreviewKind::Pdf,
            title,
            subtitle,
            body: "PDF first pages rendered by the native thumbnailer".to_owned(),
            html: String::new(),
            width: None,
            height: None,
            native: true,
        };
    }
    if is_image_name(&title) {
        let (w, h) = image_dimensions(&title, header);
        let subtitle = dimensions_subtitle(w, h, header.len() as u64);
        let body = match (w, h) {
            (Some(w), Some(h)) => format!("Image {w} × {h}"),
            _ => "Image without embedded dimensions".to_owned(),
        };
        return QuickLookPreview {
            kind: PreviewKind::Image,
            title,
            subtitle,
            body,
            html: String::new(),
            width: w,
            height: h,
            native: true,
        };
    }
    if is_video_name(&title) {
        let duration_secs = mp4_duration_secs(header);
        let subtitle = match duration_secs {
            Some(secs) => format!("Video · {secs}s poster"),
            None => "Video poster".to_owned(),
        };
        return QuickLookPreview {
            kind: PreviewKind::Video,
            title,
            subtitle,
            body: "Video poster frame".to_owned(),
            html: String::new(),
            width: None,
            height: None,
            native: true,
        };
    }
    if is_text_name(&title) {
        let text = String::from_utf8_lossy(header).to_string();
        let trimmed = text.trim_end();
        // Excerpt: first 40 lines so the preview stays a quick peek.
        let excerpt: String = trimmed.lines().take(40).collect::<Vec<_>>().join("\n");
        let line_count = trimmed.lines().count().max(1);
        return QuickLookPreview {
            kind: PreviewKind::Text,
            title,
            subtitle: format!("{line_count} lines · text"),
            body: excerpt,
            html: String::new(),
            width: None,
            height: None,
            native: true,
        };
    }
    QuickLookPreview::handler_fallback(path)
}

fn file_name_of(path: &str) -> String {
    let normalized = path.replace('/', "\\");
    match normalized.rfind('\\') {
        Some(index) => normalized[index + 1..].to_owned(),
        None => normalized,
    }
}

fn dimensions_subtitle(width: Option<u32>, height: Option<u32>, size: u64) -> String {
    let size = crate::metadata::format_bytes(size);
    match (width, height) {
        (Some(w), Some(h)) => format!("{w} × {h} · {size}"),
        _ => size,
    }
}

fn is_image_name(title: &str) -> bool {
    crate::query::is_image_ext(&extension_of(title))
}

fn is_video_name(title: &str) -> bool {
    crate::query::is_video_ext(&extension_of(title))
}

fn is_text_name(title: &str) -> bool {
    matches!(
        extension_of(title).as_str(),
        "txt"
            | "rs"
            | "toml"
            | "json"
            | "js"
            | "ts"
            | "c"
            | "h"
            | "cpp"
            | "py"
            | "log"
            | "xml"
            | "html"
            | "css"
            | ""
    )
}

fn extension_of(title: &str) -> String {
    match title.rfind('.') {
        Some(0) | None => String::new(),
        Some(index) => title[index + 1..].to_ascii_lowercase(),
    }
}

/// Renders markdown to HTML with `pulldown-cmark` (no extensions so
/// the output is stable across runs).
pub fn render_markdown(markdown: &str) -> String {
    let parser = pulldown_cmark::Parser::new_ext(markdown, pulldown_cmark::Options::empty());
    let mut html = String::new();
    pulldown_cmark::html::push_html(&mut html, parser);
    html
}

fn first_markdown_heading(markdown: &str, fallback: &str) -> String {
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix('#') {
            let heading = rest.trim().trim_start_matches('#').trim();
            if !heading.is_empty() {
                return heading.to_owned();
            }
        }
    }
    fallback.to_owned()
}

/// Video duration from an MP4/MOV `mvhd` box, in seconds (0 when the
/// header does not carry a timescale).
pub fn mp4_duration_secs(bytes: &[u8]) -> Option<u64> {
    let text = String::from_utf8_lossy(bytes);
    // Find `mvhd` then read version + timescale/duration fields.
    let mvhd = text.find("mvhd")?;
    let start = mvhd + 4;
    // mvhd v0: version(1)+flags(3)+creation(4)+modification(4)+
    // timescale(4) @ +12, duration(4) @ +16. v1 uses 8-byte dates.
    if start > bytes.len() {
        return None;
    }
    let mvhd_bytes = &bytes[start..];
    if mvhd_bytes.is_empty() {
        return None;
    }
    let version = mvhd_bytes.first().copied().unwrap_or(0);
    let (timescale, duration) = if version == 1 {
        if mvhd_bytes.len() < 28 {
            return None;
        }
        let timescale = u32::from_be_bytes([
            mvhd_bytes[20],
            mvhd_bytes[21],
            mvhd_bytes[22],
            mvhd_bytes[23],
        ]);
        let duration = u32::from_be_bytes([
            mvhd_bytes[24],
            mvhd_bytes[25],
            mvhd_bytes[26],
            mvhd_bytes[27],
        ]);
        (timescale, duration)
    } else {
        if mvhd_bytes.len() < 20 {
            return None;
        }
        let timescale = u32::from_be_bytes([
            mvhd_bytes[12],
            mvhd_bytes[13],
            mvhd_bytes[14],
            mvhd_bytes[15],
        ]);
        let duration = u32::from_be_bytes([
            mvhd_bytes[16],
            mvhd_bytes[17],
            mvhd_bytes[18],
            mvhd_bytes[19],
        ]);
        (timescale, duration)
    };
    if timescale == 0 || duration == 0 {
        return None;
    }
    Some((duration as u64) / (timescale as u64))
}

/// Dry-run `IPreviewHandler` fallback plan (FILE-07): the exact
/// SideEffects a real host would perform (`CoCreateInstance(CLSID_-
/// PreviewHandler)` + `SetWindow` + `DoPreview`).
pub fn preview_handler_plan(path: &str) -> Vec<zug_platform::SideEffect> {
    vec![
        zug_platform::SideEffect::new(
            "CoCreateInstance(IPreviewHandler)",
            format!("clsid=PreviewHandler file={path:?}"),
        ),
        zug_platform::SideEffect::new(
            "IPreviewHandler::DoPreview",
            format!("file={path:?} hwnd=<quick-look-parent>"),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        bytes.extend_from_slice(&(13u32).to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 2, 0, 0, 0]);
        bytes.extend_from_slice(&(0u32).to_be_bytes());
        bytes
    }

    #[test]
    fn images_preview_with_dimensions() {
        let preview = preview_for(r"C:\Users\dev\Pictures\sunset.png", &png_header(1920, 1080));
        assert_eq!(preview.kind, PreviewKind::Image);
        assert_eq!((preview.width, preview.height), (Some(1920), Some(1080)));
        assert!(preview.native);
        assert!(preview.subtitle.contains("1920 × 1080"));
    }

    #[test]
    fn svg_previews_as_image() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50" viewBox="0 0 100 50"></svg>"#;
        let preview = preview_for(r"C:\Assets\logo.svg", svg);
        assert_eq!(preview.kind, PreviewKind::SvgImage);
        assert_eq!((preview.width, preview.height), (Some(100), Some(50)));
        assert!(preview.native);
    }

    #[test]
    fn text_and_markdown_previews() {
        let text = preview_for(r"C:\Docs\notes.txt", b"hello\nworld\n");
        assert_eq!(text.kind, PreviewKind::Text);
        assert!(text.body.contains("hello"));
        assert!(text.body.contains("world"));
        assert!(text.subtitle.contains("2 lines"));

        let md = preview_for(r"C:\Docs\spec.md", b"# Hello\n\nSome *text*.\n");
        assert_eq!(md.kind, PreviewKind::Markdown);
        assert!(!md.html.is_empty());
        assert!(md.html.contains("<h1>"));
        assert_eq!(md.subtitle, "Hello");
    }

    #[test]
    fn pdf_preview_carries_page_count() {
        let pdf = b"%PDF-1.7\n1 0 obj << /Type /Page >>\n2 0 obj << /Type /Page >>\n";
        let preview = preview_for(r"C:\Docs\report.pdf", pdf);
        assert_eq!(preview.kind, PreviewKind::Pdf);
        assert!(preview.subtitle.contains("2 pages"));
        assert!(preview.native);
    }

    #[test]
    fn unknown_files_fall_back_to_ipreview_handler() {
        let preview = preview_for(r"C:\Data\dump.bin", b"\x00\x01\x02");
        assert_eq!(preview.kind, PreviewKind::HandlerFallback);
        assert!(!preview.native);
        let plan = preview_handler_plan(r"C:\Data\dump.bin");
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].api, "CoCreateInstance(IPreviewHandler)");
    }

    #[test]
    fn mvhd_duration_is_read_for_video_posters() {
        // Minimal mvhd v0 box: version(1) + flags(3) + creation(4) +
        // modification(4) + timescale + duration. Timescale 1000,
        // duration 9500 -> 9 seconds.
        let mut clean = Vec::new();
        clean.extend_from_slice(&[0u8; 4]); // ftyp-like prefix
        clean.extend_from_slice(b"mvhd");
        clean.push(0); // version 0
        clean.extend_from_slice(&[0u8; 3]); // flags
        clean.extend_from_slice(&(0u32).to_be_bytes()); // creation
        clean.extend_from_slice(&(0u32).to_be_bytes()); // modification
        clean.extend_from_slice(&(1_000u32).to_be_bytes()); // timescale
        clean.extend_from_slice(&(9_500u32).to_be_bytes()); // duration
        assert_eq!(mp4_duration_secs(&clean), Some(9));
        // Zero timescale is rejected, not divided by.
        let mut bad = Vec::new();
        bad.extend_from_slice(b"mvhd");
        bad.push(0);
        bad.extend_from_slice(&[0u8; 3]);
        bad.extend_from_slice(&(0u32).to_be_bytes());
        bad.extend_from_slice(&(0u32).to_be_bytes());
        bad.extend_from_slice(&(0u32).to_be_bytes());
        bad.extend_from_slice(&(9_500u32).to_be_bytes());
        assert_eq!(mp4_duration_secs(&bad), None);
    }
}
