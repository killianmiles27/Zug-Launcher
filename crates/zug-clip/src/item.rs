//! One captured copy: the item, its format blobs, hashing and grouping.
//!
//! A single copy event (one `WM_CLIPBOARDUPDATE`) yields one
//! [`ClipboardItem`] holding *every* format the clipboard offered, so a
//! text+HTML+RTF copy is stored once with three blobs. The content hash
//! is FNV-1a over the sorted format names + blob bytes, which is exactly
//! what dedupe compares; no extra crate is needed for it.

use crate::kind::{classify, ItemKind};

/// Standard clipboard format names stored in `FormatBlob::format`.
pub const FORMAT_UNICODE_TEXT: &str = "CF_UNICODETEXT";
pub const FORMAT_HTML: &str = "HTML Format";
pub const FORMAT_RTF: &str = "Rich Text Format";
pub const FORMAT_DIBV5: &str = "CF_DIBV5";
pub const FORMAT_PNG: &str = "PNG";
pub const FORMAT_HDROP: &str = "CF_HDROP";

/// One format blob kept verbatim (CLIP-01: "Store each format blob").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormatBlob {
    /// Format name (`CF_UNICODETEXT`, `HTML Format`, ...).
    pub format: String,
    /// Raw bytes exactly as read from the clipboard.
    pub data: Vec<u8>,
}

impl FormatBlob {
    pub fn new(format: impl Into<String>, data: Vec<u8>) -> Self {
        Self {
            format: format.into(),
            data,
        }
    }
}

/// One clipboard history entry: a single copy event with all its formats.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardItem {
    /// Stable id derived from the content hash (`clip_<16 hex>`).
    ///
    /// The id is derived from [`content_hash`] at capture time and never
    /// changes afterwards: an edit that changes the content hash keeps the
    /// original id (CLIP-08).
    pub id: String,
    /// Content hash (lowercase hex) used for dedupe.
    pub hash: String,
    /// Classified kind (text / image / files / link / email / color).
    pub kind: ItemKind,
    /// All formats from the same copy, sorted by format name.
    pub formats: Vec<FormatBlob>,
    /// App that owned the copy when it happened (best effort).
    pub source_app: String,
    /// Capture time in Unix milliseconds.
    pub captured_at_ms: i64,
    /// Pinned entries float above unpinned ones in history lists (CLIP-08).
    pub pinned: bool,
    /// User rename (CLIP-08); `None` until the entry is renamed.
    pub display_name: Option<String>,
}

impl ClipboardItem {
    /// Short display text: decoded text, else the first file path, else the
    /// format list. Never panics on binary blobs.
    pub fn preview(&self) -> String {
        if let Some(blob) = self
            .formats
            .iter()
            .find(|blob| blob.format == FORMAT_UNICODE_TEXT)
        {
            let text = decode_unicode_text(&blob.data);
            if !text.trim().is_empty() {
                return text;
            }
        }
        if let Some(blob) = self.formats.iter().find(|blob| blob.format == FORMAT_HDROP) {
            let files = parse_hdrop_files(&blob.data);
            if let Some(first) = files.first() {
                return first.clone();
            }
        }
        if self.formats.is_empty() {
            return String::new();
        }
        self.formats
            .iter()
            .map(|blob| blob.format.as_str())
            .collect::<Vec<_>>()
            .join(" + ")
    }

    /// Display title for history rows and detail headers (CLIP-04/08):
    /// the rename wins, else the first non-empty line of [`Self::preview`]
    /// truncated to 60 chars, else the kind label. Never empty.
    pub fn display_title(&self) -> String {
        if let Some(name) = &self.display_name {
            let name = name.trim();
            if !name.is_empty() {
                return name.to_owned();
            }
        }
        let preview = self.preview();
        if let Some(first) = preview.lines().map(str::trim).find(|line| !line.is_empty()) {
            return truncate(first, 60);
        }
        self.kind.label().to_owned()
    }

    /// Decoded `CF_UNICODETEXT` payload, or empty when the item has none.
    /// This is what edit-before-paste (CLIP-08) lets the user change.
    pub fn editable_text(&self) -> String {
        self.formats
            .iter()
            .find(|blob| blob.format == FORMAT_UNICODE_TEXT)
            .map(|blob| decode_unicode_text(&blob.data))
            .unwrap_or_default()
    }
}

/// FNV-1a 64-bit over sorted (format, bytes) pairs, as 16 hex digits.
/// Order-independent, so the same copy read in a different enumeration
/// order hashes identically.
pub fn content_hash(formats: &[FormatBlob]) -> String {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let mut sorted: Vec<&FormatBlob> = formats.iter().collect();
    sorted.sort_by(|a, b| a.format.cmp(&b.format));
    let mut hash = OFFSET;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(PRIME);
        }
        hash ^= 0xff; // field separator so ("AB","C") != ("A","BC")
        hash = hash.wrapping_mul(PRIME);
    };
    for blob in sorted {
        feed(blob.format.as_bytes());
        feed(&blob.data);
    }
    format!("{hash:016x}")
}

/// Group one copy event into an item: every format of the copy lands on
/// the same item (multi-item grouping, CLIP-01). Returns `None` when the
/// copy carried no formats at all.
pub fn build_item(
    formats: Vec<FormatBlob>,
    source_app: &str,
    captured_at_ms: i64,
) -> Option<ClipboardItem> {
    if formats.is_empty() {
        return None;
    }
    let mut sorted = formats;
    sorted.sort_by(|a, b| a.format.cmp(&b.format));
    let has_image = sorted
        .iter()
        .any(|blob| blob.format == FORMAT_DIBV5 || blob.format == FORMAT_PNG);
    let has_files = sorted.iter().any(|blob| blob.format == FORMAT_HDROP);
    let text = sorted
        .iter()
        .find(|blob| blob.format == FORMAT_UNICODE_TEXT)
        .map(|blob| decode_unicode_text(&blob.data));
    let kind = classify(text.as_deref(), has_image, has_files);
    let hash = content_hash(&sorted);
    Some(ClipboardItem {
        id: format!("clip_{hash}"),
        hash,
        kind,
        formats: sorted,
        source_app: source_app.to_owned(),
        captured_at_ms,
        pinned: false,
        display_name: None,
    })
}

/// Truncate to at most `max` chars (never splits a char boundary or an
/// emoji); appends `…` when truncation actually happened.
fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        let cut: String = text.chars().take(max - 1).collect();
        format!("{cut}…")
    } else {
        text.to_owned()
    }
}

/// Decode a `CF_UNICODETEXT` blob (UTF-16LE, usually NUL-terminated).
pub fn decode_unicode_text(data: &[u8]) -> String {
    let words: Vec<u16> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let text = String::from_utf16_lossy(&words);
    text.trim_end_matches('\0').to_owned()
}

/// Parse an `CF_HDROP` blob into file paths.
///
/// Real clipboard bytes are a `DROPFILES` struct (20-byte header:
/// point, `fNC`, `fWide`, `pFiles` offset, then NUL-separated paths in
/// UTF-16 when `fWide`, else ANSI). A blob that does not look like a
/// `DROPFILES` falls back to NUL-separated UTF-8, which is what
/// in-process fixtures inject.
pub fn parse_hdrop_files(data: &[u8]) -> Vec<String> {
    if data.len() >= 20 {
        let header = |offset: usize| {
            u32::from_le_bytes([
                data[offset],
                data[offset + 1],
                data[offset + 2],
                data[offset + 3],
            ])
        };
        let f_wide = header(12);
        let files_offset = header(16) as usize;
        if files_offset >= 20 && files_offset <= data.len() {
            let list = &data[files_offset..];
            if f_wide != 0 {
                let words: Vec<u16> = list
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                    .collect();
                return String::from_utf16_lossy(&words)
                    .split('\0')
                    .filter(|part| !part.is_empty())
                    .map(str::to_owned)
                    .collect();
            }
            return list
                .split(|byte| *byte == 0)
                .filter(|part| !part.is_empty())
                .map(|part| String::from_utf8_lossy(part).into_owned())
                .collect();
        }
    }
    data.split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_blob(text: &str) -> FormatBlob {
        let mut data: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        data.extend_from_slice(&[0, 0]);
        FormatBlob::new(FORMAT_UNICODE_TEXT, data)
    }

    #[test]
    fn hash_is_stable_and_content_sensitive() {
        let a = vec![
            text_blob("hello"),
            FormatBlob::new(FORMAT_HTML, b"<b>hi</b>".to_vec()),
        ];
        let same = vec![
            FormatBlob::new(FORMAT_HTML, b"<b>hi</b>".to_vec()),
            text_blob("hello"),
        ];
        let different = vec![
            text_blob("hello!"),
            FormatBlob::new(FORMAT_HTML, b"<b>hi</b>".to_vec()),
        ];
        assert_eq!(content_hash(&a), content_hash(&same), "order-independent");
        assert_ne!(content_hash(&a), content_hash(&different));
        assert_eq!(content_hash(&a).len(), 16);
        assert_ne!(
            content_hash(&[
                FormatBlob::new("AB", b"".to_vec()),
                FormatBlob::new("C", b"".to_vec())
            ]),
            content_hash(&[
                FormatBlob::new("A", b"".to_vec()),
                FormatBlob::new("BC", b"".to_vec())
            ])
        );
    }

    #[test]
    fn build_item_groups_multi_format_copy_into_one_item() {
        let item = build_item(
            vec![
                text_blob("todo: hdr calibration screenshots"),
                FormatBlob::new(FORMAT_HTML, b"<p>todo</p>".to_vec()),
                FormatBlob::new(FORMAT_RTF, b"{\\rtf1 hi}".to_vec()),
            ],
            "Notepad++",
            1_700_000_000_000,
        )
        .expect("non-empty copy builds an item");
        assert_eq!(item.formats.len(), 3, "all formats kept on one item");
        assert_eq!(item.kind, ItemKind::Text);
        assert_eq!(item.source_app, "Notepad++");
        assert_eq!(item.preview(), "todo: hdr calibration screenshots");
        assert!(item.id.starts_with("clip_"));
    }

    #[test]
    fn build_item_kinds_from_formats() {
        let image = build_item(
            vec![FormatBlob::new(FORMAT_PNG, vec![1, 2, 3])],
            "Snipping Tool",
            0,
        )
        .expect("image item");
        assert_eq!(image.kind, ItemKind::Image);
        let dib = build_item(vec![FormatBlob::new(FORMAT_DIBV5, vec![4, 5])], "ShareX", 0)
            .expect("dib item");
        assert_eq!(dib.kind, ItemKind::Image);
        let files = build_item(
            vec![FormatBlob::new(
                FORMAT_HDROP,
                b"C:\\a.txt\0C:\\b.txt\0".to_vec(),
            )],
            "Explorer",
            0,
        )
        .expect("files item");
        assert_eq!(files.kind, ItemKind::Files);
        assert_eq!(files.preview(), "C:\\a.txt");
        assert!(build_item(vec![], "x", 0).is_none());
    }

    #[test]
    fn build_item_classifies_text_payloads() {
        let link = build_item(vec![text_blob("https://example.com/invoice.pdf")], "Arc", 0)
            .expect("link item");
        assert_eq!(link.kind, ItemKind::Link);
        let email = build_item(vec![text_blob("ada@example.com")], "Mail", 0).expect("email item");
        assert_eq!(email.kind, ItemKind::Email);
        let color = build_item(vec![text_blob("#4C8DFF")], "Palette", 0).expect("color item");
        assert_eq!(color.kind, ItemKind::Color);
    }

    #[test]
    fn unicode_decode_roundtrip() {
        assert_eq!(decode_unicode_text(&text_blob("héllo").data), "héllo");
        assert_eq!(decode_unicode_text(&[]), "");
        assert_eq!(decode_unicode_text(&[0xff]), "");
    }

    #[test]
    fn hdrop_parse_dropfiles_and_fallback() {
        let mut wide = Vec::new();
        let mut header = [0u8; 20];
        header[12..16].copy_from_slice(&1u32.to_le_bytes()); // fWide
        header[16..20].copy_from_slice(&20u32.to_le_bytes()); // pFiles
        wide.extend_from_slice(&header);
        wide.extend("C:\\a b.txt".encode_utf16().flat_map(u16::to_le_bytes));
        wide.extend_from_slice(&[0, 0]);
        wide.extend("D:\\c.txt".encode_utf16().flat_map(u16::to_le_bytes));
        wide.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(parse_hdrop_files(&wide), vec!["C:\\a b.txt", "D:\\c.txt"]);
        assert_eq!(
            parse_hdrop_files(b"C:\\x.txt\0D:\\y.txt\0"),
            vec!["C:\\x.txt", "D:\\y.txt"]
        );
        assert!(parse_hdrop_files(&[]).is_empty());
    }
}
