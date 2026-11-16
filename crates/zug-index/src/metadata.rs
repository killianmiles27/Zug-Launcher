//! FILE-02 — Search Files view-model + metadata extractor.
//!
//! `FileDetails` is what the wide Search Files view renders: size,
//! dates, image dimensions, PDF page count, git status, and the
//! recently-used list for the empty query. Everything is read-only
//! (no shell-outs in tests): images are parsed from header bytes,
//! PDFs from a light `/Type /Page` scan, git status from a
//! `git status --porcelain` line parser.

use crate::entry::{path_to_string, FileEntry};

/// Git working-tree state for a file under version control.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GitStatus {
    /// Clean (tracked, no changes).
    /// Note: default is [`GitStatus::NotInRepo`].
    Clean,
    /// Modified in the worktree.
    Modified,
    /// Staged change.
    Staged,
    /// Untracked (`??` in porcelain output).
    Untracked,
    /// Renamed / copied.
    Renamed,
    /// Deleted from the worktree.
    Deleted,
    /// Conflicted (merge conflicts).
    Conflicted,
    /// Not in a repository.
    #[default]
    NotInRepo,
    /// Unknown (e.g. porcelain parse failure).
    Unknown,
}

impl GitStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Modified => "modified",
            Self::Staged => "staged",
            Self::Untracked => "untracked",
            Self::Renamed => "renamed",
            Self::Deleted => "deleted",
            Self::Conflicted => "conflicted",
            Self::NotInRepo => "not-in-repo",
            Self::Unknown => "unknown",
        }
    }
}

/// Recognized git status from `git status --porcelain=v1` XY codes.
pub fn parse_git_porcelain(xy: &str) -> GitStatus {
    let mut chars = xy.chars();
    let x = chars.next().unwrap_or(' ');
    let y = chars.next().unwrap_or(' ');
    parse_git_xy(x, y)
}

/// Maps porcelain XY codes to [`GitStatus`].
pub fn parse_git_xy(x: char, y: char) -> GitStatus {
    match x {
        '?' => GitStatus::Untracked,
        '!' => GitStatus::Deleted,
        'U' => GitStatus::Conflicted,
        'A' | 'M' | 'D' | 'T' => match y {
            'M' | 'D' | 'U' => GitStatus::Conflicted,
            _ => GitStatus::Staged,
        },
        'R' | 'C' => GitStatus::Renamed,
        _ => match y {
            ' ' | '.' => GitStatus::Clean,
            'M' => GitStatus::Modified,
            'D' => GitStatus::Deleted,
            'U' => GitStatus::Conflicted,
            _ => GitStatus::Modified,
        },
    }
}

/// Extracted detail metadata for one file (FILE-02 details panel).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileDetails {
    /// Full path.
    pub path: String,
    /// File name.
    pub file_name: String,
    /// Size formatted for display (`1.8 MB` / `412 B`).
    pub size_display: String,
    /// Size in bytes.
    pub size_bytes: u64,
    /// Last modified as unix seconds (0 = unknown).
    pub modified_unix: i64,
    /// Last modified, formatted (`2 days ago` / `never`).
    pub modified_display: String,
    /// Image width in pixels, when the file is an image.
    pub image_width: Option<u32>,
    /// Image height in pixels, when the file is an image.
    pub image_height: Option<u32>,
    /// PDF page count, when the file is a PDF.
    pub pdf_pages: Option<u32>,
    /// Git status (parsed from porcelain when the caller supplies it).
    pub git_status: GitStatus,
    /// Whether the path is a folder.
    pub is_dir: bool,
}

impl FileDetails {
    /// `1920 × 1080` when dimensions are known.
    pub fn dimensions_display(&self) -> Option<String> {
        match (self.image_width, self.image_height) {
            (Some(w), Some(h)) => Some(format!("{w} × {h}")),
            _ => None,
        }
    }
}

/// Extracts [`FileDetails`] from an [`FileEntry`] plus optional header
/// bytes. `header` is the first bytes of the file (or `None` for
/// stat-only extraction); the PDF page count also falls back to a
/// light byte scan of `header`.
pub fn extract_details(entry: &FileEntry, header: Option<&[u8]>) -> FileDetails {
    let path = entry.path_string();
    let file_name = entry.file_name();
    let (width, height) = match header {
        Some(bytes) => image_dimensions(&file_name, bytes),
        None => (None, None),
    };
    let pdf_pages = match header {
        Some(bytes) if file_name.to_ascii_lowercase().ends_with(".pdf") => count_pdf_pages(bytes),
        _ => None,
    };
    let modified_display = format_relative_time(entry.modified_unix, crate::lab_now());
    FileDetails {
        path,
        file_name,
        size_display: format_bytes(entry.size_bytes),
        size_bytes: entry.size_bytes,
        modified_unix: entry.modified_unix,
        modified_display,
        image_width: width,
        image_height: height,
        pdf_pages,
        git_status: GitStatus::NotInRepo,
        is_dir: entry.is_dir(),
    }
}

/// Extracts details from a byte header given a file name (for tests
/// that cannot touch the filesystem).
pub fn extract_from_bytes(
    file_name: &str,
    size_bytes: u64,
    modified_unix: i64,
    header: &[u8],
) -> FileDetails {
    let path_string = format!("C:\\Fixture\\{file_name}");
    let entry_path = std::path::Path::new(&path_string);
    let mut entry = FileEntry::new(
        entry_path,
        if file_name.ends_with(['/', '\\']) {
            crate::entry::EntryKind::Folder
        } else {
            crate::entry::EntryKind::File
        },
        size_bytes,
    );
    entry.modified_unix = modified_unix;
    extract_details(&entry, Some(header))
}

/// Formats bytes for display (`412 B`, `1.8 MB`).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value.fract() == 0.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Formats `modified_unix` relative to `now` (`2 days ago`, `3 h ago`).
pub fn format_relative_time(modified_unix: i64, now: i64) -> String {
    if modified_unix <= 0 {
        return "never".to_owned();
    }
    let delta = now.saturating_sub(modified_unix).max(0);
    if delta <= 59 {
        "just now".to_owned()
    } else if delta <= 3_599 {
        format!("{} min ago", delta / 60)
    } else if delta <= 86_399 {
        format!("{} h ago", delta / 3_600)
    } else {
        format!("{} days ago", delta / 86_400)
    }
}

/// Reads image dimensions from header bytes without decoding pixels.
/// PNG goes through the `image` crate when available (PNG feature);
/// JPEG/GIF/BMP/WebP are parsed from their headers directly so the
/// `png`-only workspace `image` feature never blocks dimensions.
pub fn image_dimensions(file_name: &str, bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".png") {
        if let Some(dims) = png_dimensions_via_image(bytes) {
            return dims;
        }
        return png_dimensions_manual(bytes);
    }
    if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        return jpeg_dimensions(bytes);
    }
    if lower.ends_with(".gif") {
        return gif_dimensions(bytes);
    }
    if lower.ends_with(".bmp") {
        return bmp_dimensions(bytes);
    }
    if lower.ends_with(".webp") {
        return webp_dimensions(bytes);
    }
    if lower.ends_with(".svg") {
        return svg_dimensions(bytes);
    }
    (None, None)
}

fn png_dimensions_via_image(bytes: &[u8]) -> Option<(Option<u32>, Option<u32>)> {
    // `image` is PNG-only in the workspace; decoding a header-only
    // slice fails for truncated data, in which case the manual parser
    // below still answers from the IHDR.
    use image::ImageReader;
    let reader = ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let (w, h) = reader.into_dimensions().ok()?;
    Some((Some(w), Some(h)))
}

/// PNG IHDR dimensions (width @ 16, height @ 20, big-endian).
pub fn png_dimensions_manual(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    if bytes.len() < 24 || bytes[0..8] != [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a] {
        return (None, None);
    }
    if bytes.get(12..16) != Some(b"IHDR") {
        return (None, None);
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if w == 0 || h == 0 {
        (None, None)
    } else {
        (Some(w), Some(h))
    }
}

/// JPEG SOF0/SOF2 dimensions (height @ +5, width @ +7 big-endian).
pub fn jpeg_dimensions(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return (None, None);
    }
    let mut offset = 2usize;
    while offset + 9 <= bytes.len() {
        if bytes[offset] != 0xff {
            offset += 1;
            continue;
        }
        let marker = bytes[offset + 1];
        if marker == 0xda {
            break; // Start of scan.
        }
        let is_sof = (0xc0..=0xc2).contains(&marker)
            || (0xc5..=0xc7).contains(&marker)
            || (0xc9..=0xcb).contains(&marker)
            || (0xcd..=0xcf).contains(&marker);
        if is_sof {
            // Height @ +5, width @ +7 (needs 9 bytes, no full segment).
            let h = u16::from_be_bytes([bytes[offset + 5], bytes[offset + 6]]) as u32;
            let w = u16::from_be_bytes([bytes[offset + 7], bytes[offset + 8]]) as u32;
            if w > 0 && h > 0 {
                return (Some(w), Some(h));
            }
            return (None, None);
        }
        let length = u16::from_be_bytes([bytes[offset + 2], bytes[offset + 3]]) as usize;
        if length < 2 || offset + 2 + length > bytes.len() {
            break;
        }
        offset += 2 + length;
    }
    (None, None)
}

/// GIF logical-screen dimensions (u16 LE @ 6/8).
pub fn gif_dimensions(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    if bytes.len() < 10 || (bytes[0..6] != *b"GIF87a" && bytes[0..6] != *b"GIF89a") {
        return (None, None);
    }
    let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
    let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
    if w == 0 || h == 0 {
        (None, None)
    } else {
        (Some(w), Some(h))
    }
}

/// BMP DIB dimensions (i32 LE @ 18/22).
pub fn bmp_dimensions(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    if bytes.len() < 26 || bytes[0..2] != *b"BM" {
        return (None, None);
    }
    let w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);
    let h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]);
    if w <= 0 || h == 0 {
        (None, None)
    } else {
        (Some(w as u32), Some(h.unsigned_abs()))
    }
}

/// WebP RIFF dimensions (VP8/VP8L/VP8X header).
pub fn webp_dimensions(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    if bytes.len() < 30 || bytes[0..4] != *b"RIFF" || bytes[8..12] != *b"WEBP" {
        return (None, None);
    }
    match bytes.get(12..16) {
        Some(b"VP8 ") => {
            // 14-bit width/height @ 26/29.
            if bytes.len() < 31 {
                return (None, None);
            }
            let w = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3fff) as u32;
            let h = (u16::from_le_bytes([bytes[29], bytes[30]]) & 0x3fff) as u32;
            if w > 0 && h > 0 {
                (Some(w), Some(h))
            } else {
                (None, None)
            }
        }
        Some(b"VP8L") => {
            if bytes.len() < 25 {
                return (None, None);
            }
            let b0 = bytes[21] as u32;
            let b1 = bytes[22] as u32;
            let b2 = bytes[23] as u32;
            let b3 = bytes[24] as u32;
            let w = ((b1 & 0x3f) << 8 | b0) + 1;
            let h = (((b3 & 0x0f) << 10) | (b2 << 2) | ((b1 >> 6) & 0x03)) + 1;
            (Some(w), Some(h))
        }
        Some(b"VP8X") => {
            let w =
                ((bytes[24] as u32) | ((bytes[25] as u32) << 8) | ((bytes[26] as u32) << 16)) + 1;
            let h =
                ((bytes[27] as u32) | ((bytes[28] as u32) << 8) | ((bytes[29] as u32) << 16)) + 1;
            (Some(w), Some(h))
        }
        _ => (None, None),
    }
}

/// SVG dimensions from `width`/`height` attributes or `viewBox`.
pub fn svg_dimensions(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    let text = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    let width = extract_svg_attr(&text, "width");
    let height = extract_svg_attr(&text, "height");
    match (width, height) {
        (Some(w), Some(h)) => (Some(w), Some(h)),
        _ => {
            if let Some(viewbox) = extract_svg_attr_text(&text, "viewbox") {
                let parts: Vec<&str> = viewbox.split([' ', ',']).collect();
                if parts.len() >= 4 {
                    if let (Ok(w), Ok(h)) = (parts[2].parse::<u32>(), parts[3].parse::<u32>()) {
                        return (Some(w), Some(h));
                    }
                }
            }
            (None, None)
        }
    }
}

fn extract_svg_attr(text: &str, name: &str) -> Option<u32> {
    let needle = format!("{name}=\"");
    let start = text.find(&needle)? + needle.len();
    let rest = &text[start..];
    let end = rest.find('"')?;
    let value = rest[..end].trim_end_matches(['p', 'x']);
    value.parse().ok()
}

fn extract_svg_attr_text(text: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = text.find(&needle)? + needle.len();
    let rest = &text[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

/// Light PDF page count: counts `/Type\s*/Page` (not `/Pages`) objects.
/// This is deliberately not a full PDF parser — it is enough for the
/// details panel on real-world PDFs and for fixtures.
pub fn count_pdf_pages(bytes: &[u8]) -> Option<u32> {
    if bytes.len() < 8 || bytes[0..5] != *b"%PDF-" {
        return None;
    }
    let text = String::from_utf8_lossy(bytes);
    count_pdf_pages_in_text(&text)
}

/// Page count from PDF text (extracted for testability).
pub fn count_pdf_pages_in_text(text: &str) -> Option<u32> {
    let mut count = 0u32;
    for window in text.match_indices("/Type") {
        // `text[window.0..]` starts with `/Type` (to the end; never
        // fall off early on tails shorter than a look-ahead window).
        let rest = &text[window.0..];
        // Skip `/Type` + whitespace.
        let after = rest.strip_prefix("/Type").unwrap_or("");
        let trimmed = after.trim_start();
        if let Some(page) = trimmed.strip_prefix("/Page") {
            // `/Pages` (plural) is the page-tree root, not a page.
            if page.starts_with('s') {
                continue;
            }
            count += 1;
        }
    }
    if count == 0 {
        // Fall back to the page-tree `/Count` value.
        if let Some(count_value) = extract_pdf_count(text) {
            return Some(count_value);
        }
        return None;
    }
    Some(count)
}

fn extract_pdf_count(text: &str) -> Option<u32> {
    // Find `/Count <n>` nearest a `/Type /Pages` root.
    let mut search = text;
    while let Some(found) = search.find("/Pages") {
        let after = &search[found..];
        if let Some(count_at) = after.find("/Count") {
            let rest = after[count_at + "/Count".len()..].trim_start();
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(value) = digits.parse() {
                return Some(value);
            }
        }
        search = &search[found + 6..];
    }
    None
}

/// Recently-used entries for the empty query (FILE-02): most recently
/// modified files first, capped at `limit`.
pub fn recently_used(entries: &[FileEntry], limit: usize) -> Vec<FileEntry> {
    let mut files: Vec<&FileEntry> = entries.iter().filter(|entry| !entry.is_dir()).collect();
    files.sort_by(|a, b| {
        b.modified_unix
            .cmp(&a.modified_unix)
            .then_with(|| a.file_name().cmp(&b.file_name()))
    });
    files.into_iter().take(limit).cloned().collect()
}

/// Wide-view row for Search Files (FILE-02): title, subtitle (parent
/// dir), tag (kind/size), and the frecency the ranker uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRowViewModel {
    /// File/folder name (row title).
    pub title: String,
    /// Parent directory (row subtitle).
    pub subtitle: String,
    /// Right-side tag (`PDF · 48 KB` / `Folder`).
    pub tag: String,
    /// Full path (id + open target).
    pub path: String,
    /// Whether this is a folder.
    pub is_dir: bool,
    /// Sort key: negative modified time (newest first).
    pub recency_key: i64,
}

impl FileRowViewModel {
    /// Builds the view model from an entry + its details.
    pub fn from_details(details: &FileDetails) -> Self {
        let subtitle = parent_of(&details.path);
        let tag = if details.is_dir {
            "Folder".to_owned()
        } else if let Some(pages) = details.pdf_pages {
            format!("PDF · {pages} pages · {}", details.size_display)
        } else if details.dimensions_display().is_some() {
            format!(
                "{} · {}",
                details.dimensions_display().unwrap_or_default(),
                details.size_display
            )
        } else {
            details.size_display.clone()
        };
        Self {
            title: details.file_name.clone(),
            subtitle,
            tag,
            path: details.path.clone(),
            is_dir: details.is_dir,
            recency_key: -details.modified_unix,
        }
    }
}

/// Parent directory of a display path (for the row subtitle).
pub fn parent_of(path: &str) -> String {
    crate::entry::parent_dir_of(path)
}

/// Display path for an entry (helper for callers holding [`PathBuf`]s).
pub fn display_path(path: &std::path::Path) -> String {
    path_to_string(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;
    use std::path::Path;

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        bytes.extend_from_slice(&(13u32).to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 2, 0, 0, 0]); // bit depth, color, etc.
        bytes.extend_from_slice(&(0u32).to_be_bytes());
        bytes
    }

    #[test]
    fn png_dimensions_come_from_ihdr() {
        let bytes = png_header(1920, 1080);
        assert_eq!(png_dimensions_manual(&bytes), (Some(1920), Some(1080)));
        assert_eq!(
            image_dimensions("shot.png", &bytes),
            (Some(1920), Some(1080))
        );
        // Truncated PNG does not panic.
        assert_eq!(png_dimensions_manual(&bytes[..4]), (None, None));
    }

    #[test]
    fn jpeg_gif_bmp_headers_are_parsed() {
        // Minimal JPEG with SOF0.
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xc0, 0, 17, 8, 0x04, 0x38, 0x07, 0x80];
        jpeg.extend_from_slice(&[0; 8]);
        assert_eq!(jpeg_dimensions(&jpeg), (Some(1920), Some(1080)));
        let gif = b"GIF89a\x80\x07\x38\x04";
        assert_eq!(gif_dimensions(gif), (Some(1920), Some(1080)));
        // BMP 320x200.
        let mut bmp = vec![0u8; 26];
        bmp[0] = b'B';
        bmp[1] = b'M';
        bmp[18] = 0x40;
        bmp[19] = 0x01;
        bmp[22] = 0xc8;
        assert_eq!(bmp_dimensions(&bmp), (Some(320), Some(200)));
    }

    #[test]
    fn pdf_page_count_is_light_and_exact() {
        let text = "%PDF-1.7\n1 0 obj << /Type /Page /Parent 2 0 R >>\n2 0 obj << /Type /Pages /Kids [1 0 R] /Count 1 >>\n";
        assert_eq!(count_pdf_pages_in_text(text), Some(1));
        let two_pages = "%PDF-1.7\n1 0 obj << /Type /Page >>\n2 0 obj << /Type /Page >>\n3 0 obj << /Type /Pages /Count 2 >>\n";
        // Two /Page objects win over the /Count fallback.
        assert_eq!(count_pdf_pages_in_text(two_pages), Some(2));
        assert_eq!(count_pdf_pages_in_text("not a pdf"), None);
        assert_eq!(
            count_pdf_pages_in_text("%PDF-1.7\n3 0 obj << /Type /Pages /Count 7 >>\n"),
            Some(7)
        );
    }

    #[test]
    fn git_porcelain_codes_map_to_statuses() {
        assert_eq!(parse_git_porcelain(" M"), GitStatus::Modified);
        assert_eq!(parse_git_porcelain("M "), GitStatus::Staged);
        assert_eq!(parse_git_porcelain("??"), GitStatus::Untracked);
        assert_eq!(parse_git_porcelain("R "), GitStatus::Renamed);
        assert_eq!(parse_git_porcelain(" D"), GitStatus::Deleted);
        assert_eq!(parse_git_porcelain("UU"), GitStatus::Conflicted);
        assert_eq!(parse_git_porcelain("  "), GitStatus::Clean);
    }

    #[test]
    fn search_files_details_carry_every_panel_field() {
        let mut entry = FileEntry::new(
            Path::new(r"C:\Users\dev\Documents\Invoices\invoice-2025-01.pdf"),
            EntryKind::File,
            48_211,
        );
        entry.modified_unix = crate::lab_now() - 2 * 86_400;
        let pdf = b"%PDF-1.7\n1 0 obj << /Type /Page >>\n2 0 obj << /Type /Page >>\n";
        let details = extract_details(&entry, Some(pdf));
        assert_eq!(details.pdf_pages, Some(2));
        assert_eq!(details.size_display, "47.1 KB");
        assert_eq!(details.modified_display, "2 days ago");
        let row = FileRowViewModel::from_details(&details);
        assert_eq!(row.title, "invoice-2025-01.pdf");
        assert_eq!(row.subtitle, r"C:\Users\dev\Documents\Invoices");
        assert!(row.tag.contains("2 pages"));
    }

    #[test]
    fn recently_used_sorts_newest_first_and_caps() {
        let now = crate::lab_now();
        let mut old = FileEntry::new(Path::new(r"C:\A\old.txt"), EntryKind::File, 1);
        old.modified_unix = now - 30 * 86_400;
        let mut fresh = FileEntry::new(Path::new(r"C:\A\fresh.txt"), EntryKind::File, 1);
        fresh.modified_unix = now - 86_400;
        let dir = FileEntry::new(Path::new(r"C:\A"), EntryKind::Folder, 0);
        let recent = recently_used(&[old, fresh, dir], 1);
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].file_name(), "fresh.txt");
    }

    #[test]
    fn byte_formatting_uses_binary_units() {
        assert_eq!(format_bytes(412), "412 B");
        assert_eq!(format_bytes(48_211), "47.1 KB");
        assert_eq!(format_bytes(1_842_311), "1.8 MB");
    }
}
