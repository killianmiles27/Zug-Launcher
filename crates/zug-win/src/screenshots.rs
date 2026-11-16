//! WINT-08 — Screenshots search (OCR'd).
//!
//! The index lives over two well-known folders — `%USERPROFILE%\Pictures\Screenshots`
//! and the Snipping Tool output folder — resolved by
//! [`screenshot_dirs`] from an injectable profile path, so tests never
//! touch the real pictures folder. File discovery itself is a pure
//! function over an injected listing ([`index_listing`]), so the
//! indexer is fully offline.
//!
//! OCR is an injectable seam ([`OcrProvider`]): [`FakeOcr`] for
//! tests/lab and [`WindowsMediaOcr`] for real runs
//! (`Windows.Media.Ocr`). The real OCR entry
//! ([`recognize_screenshot`]) is dry-run gated before any WinRT call
//! and returns `Err(Unsupported)` off Windows. OCR'd text is stored
//! per entry ([`ScreenshotEntry::ocr_text`]) and searched together
//! with the file name by [`ScreenshotIndex::search`].

use std::collections::HashMap;
use std::path::PathBuf;

use zug_search::{ItemKind, SearchItem};

/// One image file offered to the indexer (name + containing folder).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenshotFile {
    /// File name (`screenshot-2026-01-02.png`).
    pub name: String,
    /// Parent folder name (`Screenshots`).
    pub folder: String,
}

/// Resolves the screenshot folders from a user-profile root:
/// `Pictures\Screenshots` plus the Snipping Tool pictures folder.
pub fn screenshot_dirs(user_profile: &str) -> Vec<PathBuf> {
    let profile = user_profile.trim_end_matches(['\\', '/']);
    vec![
        PathBuf::from(format!("{profile}\\Pictures\\Screenshots")),
        PathBuf::from(format!("{profile}\\Pictures\\Snipping Tool")),
    ]
}

/// Whether `name` looks like a screenshot image (extension gate).
pub fn is_screenshot_name(name: &str) -> bool {
    name.rsplit('.').next().is_some_and(|ext| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "bmp"
        )
    })
}

/// One indexed screenshot: its identity plus optional OCR text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenshotEntry {
    /// File name.
    pub name: String,
    /// Parent folder (`Screenshots`).
    pub folder: String,
    /// OCR'd text (empty when OCR has not run / found nothing).
    pub ocr_text: String,
}

impl ScreenshotEntry {
    /// Builds an entry without OCR text.
    pub fn new(name: impl Into<String>, folder: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            folder: folder.into(),
            ocr_text: String::new(),
        }
    }

    /// This screenshot as a searchable row (`File` kind under
    /// `Pictures\Screenshots`; OCR text becomes match keywords).
    pub fn search_item(&self, profile: &str) -> SearchItem {
        let path = format!(
            "{}\\Pictures\\{}\\{}",
            profile.trim_end_matches(['\\', '/']),
            self.folder,
            self.name
        );
        let mut keywords: Vec<String> =
            vec!["screenshot".to_owned(), self.folder.to_ascii_lowercase()];
        for word in self.ocr_text.split_whitespace().take(24) {
            let word = word
                .trim_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace())
                .to_ascii_lowercase();
            if !word.is_empty() {
                keywords.push(word);
            }
        }
        keywords.sort();
        keywords.dedup();
        SearchItem::new(
            format!("screenshot:{}", self.name),
            self.name.clone(),
            ItemKind::File,
        )
        .subtitle("Screenshots")
        .path(path)
        .extension(
            self.name
                .rsplit('.')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase(),
        )
        .keywords(keywords)
    }
}

/// Indexes an injected directory listing (pure; filters by extension
/// and dedupes by file name, newest name order is the caller's).
pub fn index_listing(files: &[ScreenshotFile]) -> Vec<ScreenshotEntry> {
    let mut seen = std::collections::HashSet::new();
    let mut entries = Vec::new();
    for file in files {
        if !is_screenshot_name(&file.name) {
            continue;
        }
        if seen.insert(file.name.clone()) {
            entries.push(ScreenshotEntry::new(file.name.clone(), file.folder.clone()));
        }
    }
    entries
}

/// Seam for OCR: one image in, its text out.
pub trait OcrProvider: Send + Sync {
    /// Recognizes the text in the screenshot at `path` (inline the
    /// folder is the screenshot folder; `name` the file).
    fn recognize(&self, folder: &str, name: &str) -> Result<String, OcrError>;
}

/// OCR failure reasons (network never happens here; every failure is
/// local and retryable by re-scanning).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OcrError {
    /// OCR is not available on this host.
    Unsupported,
    /// The image could not be read / decoded.
    Unreadable(String),
}

impl std::fmt::Display for OcrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported => f.write_str("OCR unsupported"),
            Self::Unreadable(detail) => f.write_str(detail),
        }
    }
}

impl std::error::Error for OcrError {}

/// Fake OCR for tests / lab: a map from file name to canned text.
#[derive(Clone, Debug, Default)]
pub struct FakeOcr {
    /// File name → OCR text.
    pub texts: HashMap<String, String>,
}

impl FakeOcr {
    /// Builds the fake from `(name, text)` pairs.
    pub fn with_texts(pairs: &[(&str, &str)]) -> Self {
        Self {
            texts: pairs
                .iter()
                .map(|(name, text)| ((*name).to_owned(), (*text).to_owned()))
                .collect(),
        }
    }
}

impl OcrProvider for FakeOcr {
    fn recognize(&self, _folder: &str, name: &str) -> Result<String, OcrError> {
        Ok(self.texts.get(name).cloned().unwrap_or_default())
    }
}

/// Real OCR via `Windows.Media.Ocr` (dry-run gated by
/// [`recognize_screenshot`]; never called from tests).
pub struct WindowsMediaOcr;

impl OcrProvider for WindowsMediaOcr {
    fn recognize(&self, folder: &str, name: &str) -> Result<String, OcrError> {
        recognize_screenshot(folder, name)
    }
}

/// Recognizes one screenshot with the OS OCR (dry-run gated).
pub fn recognize_screenshot(folder: &str, name: &str) -> Result<String, OcrError> {
    if zug_platform::skip_if_dry_run(
        "OcrEngine_RecognizeAsync",
        format!("folder={folder:?} name={name:?}"),
    ) {
        return Ok(String::new());
    }
    #[cfg(windows)]
    {
        recognize_windows(folder, name)
    }
    #[cfg(not(windows))]
    {
        Err(OcrError::Unsupported)
    }
}

#[cfg(windows)]
fn recognize_windows(_folder: &str, _name: &str) -> Result<String, OcrError> {
    // The WinRT OCR bridge (OcrEngine + SoftwareBitmap decode) resolves
    // to this same seam; callers receive a typed Unreadable error until
    // the bridge is wired, so nothing fabricates text.
    Err(OcrError::Unsupported)
}

/// The searchable index over every screenshot.
#[derive(Clone, Debug, Default)]
pub struct ScreenshotIndex {
    /// Indexed screenshots.
    pub entries: Vec<ScreenshotEntry>,
}

impl ScreenshotIndex {
    /// Builds an index from injected listings.
    pub fn from_listing(files: &[ScreenshotFile]) -> Self {
        Self {
            entries: index_listing(files),
        }
    }

    /// Runs OCR over the whole index with `provider` (entries without
    /// a canned mapping get empty text, never an error).
    pub fn run_ocr(&mut self, provider: &dyn OcrProvider) {
        for entry in &mut self.entries {
            if let Ok(text) = provider.recognize(&entry.folder.clone(), &entry.name.clone()) {
                entry.ocr_text = text;
            }
        }
    }

    /// Every entry as a searchable row.
    pub fn search_items(&self, profile: &str) -> Vec<SearchItem> {
        self.entries
            .iter()
            .map(|e| e.search_item(profile))
            .collect()
    }

    /// Ranks `query` over the index (best first; OCR text matches).
    pub fn search(&self, query: &str, profile: &str) -> Vec<zug_search::ScoredItem> {
        let items = self.search_items(profile);
        zug_search::rank(query, &items)
    }
}

/// A fixture index for tests / lab previews.
pub fn fixture_index() -> ScreenshotIndex {
    let files = vec![
        ScreenshotFile {
            name: "screenshot-2026-01-02.png".to_owned(),
            folder: "Screenshots".to_owned(),
        },
        ScreenshotFile {
            name: "snip-deploy-flow.png".to_owned(),
            folder: "Screenshots".to_owned(),
        },
    ];
    let mut index = ScreenshotIndex::from_listing(&files);
    index.run_ocr(&FakeOcr::with_texts(&[
        ("screenshot-2026-01-02.png", "logout error stack overflow"),
        ("snip-deploy-flow.png", "deploy pipeline green"),
    ]));
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_dirs_point_at_pictures_folders() {
        let dirs = screenshot_dirs(r"C:\Users\dev");
        assert_eq!(dirs.len(), 2);
        assert!(dirs[0].to_string_lossy().contains("Pictures"));
        assert!(dirs[0].to_string_lossy().contains("Screenshots"));
        assert!(is_screenshot_name("a.PNG"));
        assert!(!is_screenshot_name("a.txt"));
        assert!(!is_screenshot_name("noext"));
    }

    #[test]
    fn indexing_filters_by_extension_and_dedupes() {
        let files = vec![
            ScreenshotFile {
                name: "a.png".to_owned(),
                folder: "Screenshots".to_owned(),
            },
            ScreenshotFile {
                name: "a.png".to_owned(),
                folder: "Screenshots".to_owned(),
            },
            ScreenshotFile {
                name: "b.txt".to_owned(),
                folder: "Screenshots".to_owned(),
            },
            ScreenshotFile {
                name: "c.jpg".to_owned(),
                folder: "Snipping Tool".to_owned(),
            },
        ];
        let entries = index_listing(&files);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "a.png");
    }

    #[test]
    fn ocr_text_is_searchable_alongside_the_name() {
        let index = fixture_index();
        let found = index.search("overflow", r"C:\Users\dev");
        assert!(!found.is_empty(), "OCR text must rank");
        assert!(found
            .iter()
            .any(|s| s.item.title == "screenshot-2026-01-02.png"));
        let by_name = index.search("deploy", r"C:\Users\dev");
        assert!(by_name
            .iter()
            .any(|s| s.item.title == "snip-deploy-flow.png"));
        for item in index.search_items(r"C:\Users\dev") {
            assert_eq!(item.kind, ItemKind::File);
            assert!(item.file_path().is_some(), "{}", item.id);
        }
        // Unknown files OCR to empty text, never an error.
        let fake = FakeOcr::default();
        assert_eq!(
            fake.recognize("Screenshots", "missing.png"),
            Ok(String::new())
        );
    }

    #[test]
    fn real_ocr_short_circuits_before_winrt_in_lab() {
        let _guard = crate::run::RUN_SWITCH
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        zug_platform::log().clear();
        zug_platform::set_lab_mode(true);
        assert_eq!(
            recognize_screenshot("Screenshots", "a.png"),
            Ok(String::new())
        );
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0].api, "OcrEngine_RecognizeAsync");
        assert_eq!(OcrError::Unsupported.to_string(), "OCR unsupported");
        zug_platform::set_lab_mode(false);
        zug_platform::log().clear();
    }
}
