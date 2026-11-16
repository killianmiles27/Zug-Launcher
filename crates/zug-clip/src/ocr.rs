//! On-device OCR for image items (CLIP-09).
//!
//! [`OcrEngine`] is the seam: the real engine ([`WindowsMediaOcrEngine`])
//! runs `Windows.Media.Ocr.OcrEngine` in the background over image blobs,
//! while tests inject a mock. Every real WinRT call is gated behind
//! `zug_platform::skip_if_dry_run` (AGENTS.md §2.4) and executed calls are
//! recorded in `zug_platform::applied()`, so dry-run and lab runs never
//! touch WinRT.
//!
//! Recognised text is indexed with
//! [`store.set_ocr_text`](crate::store::ClipboardStore::set_ocr_text), making
//! the words searchable through [`view::HistoryQuery`](crate::view::HistoryQuery)
//! (`matches_query` takes the stored OCR text as its second argument).

use crate::error::ClipError;
use crate::item::{ClipboardItem, FORMAT_DIBV5, FORMAT_PNG};
use crate::store::ClipboardStore;

/// Extract text from one image's raw bytes.
pub trait OcrEngine {
    /// Short engine name stored alongside the extracted text.
    fn name(&self) -> &'static str;

    /// Recognise text in the image bytes (`png`, `gif`, … the `image`
    /// crate decodes). Returns the extracted text, which may be empty.
    fn recognize(&self, image_bytes: &[u8]) -> Result<String, ClipError>;
}

/// `Windows.Media.Ocr.OcrEngine`, gated behind dry-run.
///
/// Under dry-run the call is recorded and an empty string is returned
/// (no WinRT is loaded in tests/lab); the production path decodes the
/// image with the `image` crate, caps it to
/// [`OcrEngine::MaxImageDimension`], hands the pixels to the Windows
/// on-device recognizer and records the applied call.
#[derive(Clone, Copy, Debug, Default)]
pub struct WindowsMediaOcrEngine;

impl OcrEngine for WindowsMediaOcrEngine {
    fn name(&self) -> &'static str {
        "windows-media-ocr"
    }

    fn recognize(&self, image_bytes: &[u8]) -> Result<String, ClipError> {
        let detail = format!("cbData={} language=user-profile", image_bytes.len());
        if zug_platform::skip_if_dry_run("Windows.Media.Ocr.OcrEngine::RecognizeAsync", detail) {
            return Ok(String::new());
        }
        self.recognize_real(image_bytes)
    }
}

impl WindowsMediaOcrEngine {
    #[cfg(windows)]
    fn recognize_real(&self, image_bytes: &[u8]) -> Result<String, ClipError> {
        use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
        use windows::Media::Ocr::OcrEngine;
        use windows::Storage::Streams::DataWriter;

        let fail = |detail: String, err: windows::core::Error| {
            ClipError::Ocr(format!("{detail}: {err:?}"))
        };

        // Decode + cap to the recognizer's max dimension (WinRT rejects
        // oversize bitmaps). `thumbnail` preserves the aspect ratio.
        let image = image::load_from_memory(image_bytes)
            .map_err(|err| ClipError::Ocr(format!("cannot decode image for OCR: {err}")))?;
        let max_dimension = OcrEngine::MaxImageDimension()
            .map_err(|err| fail("MaxImageDimension".to_owned(), err))?;
        let (width, height) = (image.width(), image.height());
        let image = if max_dimension > 0 && width.max(height) > max_dimension {
            image.thumbnail(max_dimension, max_dimension)
        } else {
            image
        };
        let rgba = image.to_rgba8();
        // WinRT wants BGRA bytes; the `image` crate yields RGBA.
        let mut bgra = Vec::with_capacity(rgba.as_raw().len());
        for pixel in rgba.pixels() {
            bgra.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
        let width = i32::try_from(image.width()).unwrap_or(i32::MAX);
        let height = i32::try_from(image.height()).unwrap_or(i32::MAX);

        let writer = DataWriter::new().map_err(|err| fail("DataWriter".to_owned(), err))?;
        writer
            .WriteBytes(&bgra)
            .map_err(|err| fail("DataWriter::WriteBytes".to_owned(), err))?;
        let buffer = writer
            .DetachBuffer()
            .map_err(|err| fail("DataWriter::DetachBuffer".to_owned(), err))?;
        let bitmap =
            SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, width, height)
                .map_err(|err| fail("SoftwareBitmap::CreateCopyFromBuffer".to_owned(), err))?;
        let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(|err| {
            fail(
                "OcrEngine::TryCreateFromUserProfileLanguages".to_owned(),
                err,
            )
        })?;
        let result = engine
            .RecognizeAsync(&bitmap)
            .map_err(|err| fail("OcrEngine::RecognizeAsync".to_owned(), err))?
            .get()
            .map_err(|err| fail("OcrResult".to_owned(), err))?;
        let text = result
            .Text()
            .map_err(|err| fail("OcrResult::Text".to_owned(), err))?;
        zug_platform::applied().record(
            "Windows.Media.Ocr.OcrEngine::RecognizeAsync",
            format!("cbData={} width={width} height={height}", image_bytes.len()),
        );
        Ok(text.to_string())
    }

    #[cfg(not(windows))]
    fn recognize_real(&self, _image_bytes: &[u8]) -> Result<String, ClipError> {
        Err(ClipError::Unsupported)
    }
}

/// The image blob of one item, when it carries one (`PNG` / `CF_DIBV5`).
pub fn image_bytes_for(item: &ClipboardItem) -> Option<&[u8]> {
    item.formats
        .iter()
        .find(|blob| blob.format == FORMAT_PNG || blob.format == FORMAT_DIBV5)
        .map(|blob| blob.data.as_slice())
}

/// Recognise `item`'s image with `engine` and index the text in `store`
/// under the item id, so the words become searchable (CLIP-09).
/// Returns the indexed text.
pub fn recognize_and_index(
    store: &mut ClipboardStore,
    item: &ClipboardItem,
    engine: &dyn OcrEngine,
    now_ms: i64,
) -> Result<String, ClipError> {
    let text = match image_bytes_for(item) {
        Some(bytes) => engine.recognize(bytes)?,
        None => String::new(),
    };
    store.set_ocr_text(&item.id, &text, engine.name(), now_ms)?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{build_item, FormatBlob, FORMAT_UNICODE_TEXT};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Mock engine: canned text plus a call counter, so tests prove the
    /// seam without WinRT.
    struct MockOcrEngine {
        text: String,
        calls: AtomicUsize,
    }

    impl MockOcrEngine {
        fn new(text: &str) -> Self {
            Self {
                text: text.to_owned(),
                calls: AtomicUsize::new(0),
            }
        }
    }

    impl OcrEngine for MockOcrEngine {
        fn name(&self) -> &'static str {
            "mock-ocr"
        }

        fn recognize(&self, _image_bytes: &[u8]) -> Result<String, ClipError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            Ok(self.text.clone())
        }
    }

    fn text_item(text: &str) -> ClipboardItem {
        build_item(
            vec![FormatBlob::new(
                FORMAT_UNICODE_TEXT,
                text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            )],
            "App",
            1000,
        )
        .expect("item")
    }

    fn png_item() -> ClipboardItem {
        let image = image::GrayImage::from_pixel(4, 4, image::Luma([200u8]));
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .expect("png encode");
        build_item(vec![FormatBlob::new(FORMAT_PNG, bytes)], "ShareX", 2000).expect("item")
    }

    #[test]
    fn mock_engine_indexes_text_into_the_store() {
        let mut store = ClipboardStore::in_memory().expect("store");
        let item = png_item();
        store.insert(&item).expect("insert");

        let engine = MockOcrEngine::new("hello world from ocr");
        let found = recognize_and_index(&mut store, &item, &engine, 5000).expect("ocr");
        assert_eq!(found, "hello world from ocr");
        assert_eq!(engine.calls.load(Ordering::Relaxed), 1);
        assert_eq!(
            store.ocr_text(&item.id).expect("read"),
            Some("hello world from ocr".to_owned())
        );

        // Item without an image stores an empty record, no engine call.
        let text = text_item("just text");
        store.insert(&text).expect("insert");
        let engine = MockOcrEngine::new("unused");
        let found = recognize_and_index(&mut store, &text, &engine, 5001).expect("ocr");
        assert_eq!(found, "");
        assert_eq!(engine.calls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn stored_ocr_text_deleted_with_the_item() {
        let mut store = ClipboardStore::in_memory().expect("store");
        let item = png_item();
        store.insert(&item).expect("insert");
        let engine = MockOcrEngine::new("gone soon");
        recognize_and_index(&mut store, &item, &engine, 1).expect("ocr");
        assert!(store.delete_item(&item.id).expect("delete"));
        assert_eq!(
            store.ocr_text(&item.id).expect("read"),
            None,
            "ocr row cascades with the item"
        );
    }

    #[test]
    fn real_engine_is_dry_run_gated() {
        let _env_guard = crate::test_env_lock();
        let prior_env = std::env::var_os("ZUG_DRY_RUN").is_some();
        std::env::set_var("ZUG_DRY_RUN", "1");
        zug_platform::log().clear();
        let engine = WindowsMediaOcrEngine;
        assert_eq!(engine.name(), "windows-media-ocr");
        // Dry-run records the intent and returns empty; no WinRT loads.
        assert_eq!(engine.recognize(b"\x89PNG-fake").expect("dry-run"), "");
        assert!(
            zug_platform::log()
                .entries()
                .iter()
                .any(|entry| entry.api == "Windows.Media.Ocr.OcrEngine::RecognizeAsync"),
            "the recognition attempt is logged under dry-run"
        );
        zug_platform::log().clear();
        if !prior_env {
            std::env::remove_var("ZUG_DRY_RUN");
        }
    }
}
