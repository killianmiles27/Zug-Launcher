//! QR code extraction from image items (CLIP-10).
//!
//! [`decode_image_bytes`] runs `rqrr` over the decoded grayscale image
//! and returns the decoded contents; [`extract_qr_codes`] fans that out
//! over every image blob of an item, so copied QR screenshots surface
//! their links/text next to the image in the detail pane. Everything is
//! pure (no Win32, no dry-run needed); undecodable blobs simply yield
//! no codes.

use crate::item::{ClipboardItem, FORMAT_DIBV5, FORMAT_PNG};

/// One decoded QR code payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedQr {
    /// Decoded content (text or URL).
    pub content: String,
    /// Whether the content looks like a link.
    pub is_link: bool,
    /// Host part when the content is a link.
    pub host: Option<String>,
}

impl DecodedQr {
    /// Classify one payload: `http(s)://` / `www.` prefixes are links.
    pub fn classify(content: String) -> Self {
        let is_link = content.starts_with("http://")
            || content.starts_with("https://")
            || content.starts_with("www.");
        let host = if is_link {
            let rest = content
                .strip_prefix("https://")
                .or_else(|| content.strip_prefix("http://"))
                .unwrap_or(&content);
            rest.split(['/', '?', '#'])
                .next()
                .filter(|host| !host.is_empty())
                .map(str::to_owned)
        } else {
            None
        };
        Self {
            content,
            is_link,
            host,
        }
    }
}

/// Decode every QR code in `image_bytes`. Returns the payloads in
/// detection order; undecodable bytes yield an empty vec.
pub fn decode_image_bytes(image_bytes: &[u8]) -> Vec<String> {
    let Ok(image) = image::load_from_memory(image_bytes) else {
        return Vec::new();
    };
    let gray = image.to_luma8();
    let mut prepared = rqrr::PreparedImage::prepare(gray);
    prepared
        .detect_grids()
        .into_iter()
        .filter_map(|grid| grid.decode().ok().map(|(_, content)| content))
        .collect()
}

/// Extract every QR payload from an item's image blobs (`PNG` /
/// `CF_DIBV5` formats), classified via [`DecodedQr`].
pub fn extract_qr_codes(item: &ClipboardItem) -> Vec<DecodedQr> {
    let mut out = Vec::new();
    for blob in &item.formats {
        if blob.format != FORMAT_PNG && blob.format != FORMAT_DIBV5 {
            continue;
        }
        for content in decode_image_bytes(&blob.data) {
            out.push(DecodedQr::classify(content));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{build_item, FormatBlob, FORMAT_UNICODE_TEXT};

    /// The 21×21 module matrix rqrr's own test suite publishes for the
    /// version-1 QR encoding the text `rqrr` (rqrr-0.8.0
    /// tests/test_load.rs, MIT). Rendered to PNG at runtime so the test
    /// decodes a genuine QR symbol through the real code path instead of
    /// depending on an on-disk binary fixture.
    const RQRR_MATRIX: &[[u8; 21]; 21] = &[
        [
            1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 1, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1,
        ],
        [
            1, 0, 0, 0, 0, 0, 1, 0, 1, 1, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1,
        ],
        [
            1, 0, 1, 1, 1, 0, 1, 0, 0, 1, 0, 1, 1, 0, 1, 0, 1, 1, 1, 0, 1,
        ],
        [
            1, 0, 1, 1, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 1, 0, 1, 1, 1, 0, 1,
        ],
        [
            1, 0, 1, 1, 1, 0, 1, 0, 1, 1, 0, 1, 1, 0, 1, 0, 1, 1, 1, 0, 1,
        ],
        [
            1, 0, 0, 0, 0, 0, 1, 0, 0, 1, 1, 1, 0, 0, 1, 0, 0, 0, 0, 0, 1,
        ],
        [
            1, 1, 1, 1, 1, 1, 1, 0, 1, 0, 1, 0, 1, 0, 1, 1, 1, 1, 1, 1, 1,
        ],
        [
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ],
        [
            1, 0, 1, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 1, 0,
        ],
        [
            1, 0, 0, 1, 1, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 1,
        ],
        [
            0, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 1, 0, 1, 1, 1, 0, 1, 1, 1, 1,
        ],
        [
            1, 1, 0, 0, 0, 1, 0, 0, 1, 1, 1, 1, 1, 1, 0, 1, 1, 0, 0, 1, 1,
        ],
        [
            0, 0, 1, 0, 1, 1, 1, 0, 1, 0, 0, 1, 0, 1, 1, 1, 0, 1, 0, 0, 1,
        ],
        [
            0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 0, 0, 0, 1, 0, 0, 1, 0, 0, 1,
        ],
        [
            1, 1, 1, 1, 1, 1, 1, 0, 0, 1, 1, 0, 1, 0, 0, 0, 1, 0, 0, 1, 1,
        ],
        [
            1, 0, 0, 0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0,
        ],
        [
            1, 0, 1, 1, 1, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 1, 1, 0, 1, 1,
        ],
        [
            1, 0, 1, 1, 1, 0, 1, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0,
        ],
        [
            1, 0, 1, 1, 1, 0, 1, 0, 1, 1, 0, 1, 0, 1, 1, 1, 0, 0, 0, 0, 1,
        ],
        [
            1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 1, 1, 1, 0, 1, 1, 1, 0, 1, 0,
        ],
        [
            1, 1, 1, 1, 1, 1, 1, 0, 1, 0, 0, 1, 0, 1, 1, 1, 0, 0, 1, 1, 1,
        ],
    ];

    /// Render the reference matrix to PNG bytes (10 px per module, white
    /// on black, 4-module quiet zone).
    fn render_matrix_png() -> Vec<u8> {
        const MODULE: u32 = 10;
        const QUIET: u32 = 4;
        let size = (21 + 2 * QUIET) * MODULE;
        let mut image = image::GrayImage::from_pixel(size, size, image::Luma([255u8]));
        for (y, row) in RQRR_MATRIX.iter().enumerate() {
            for (x, &module) in row.iter().enumerate() {
                if module == 1 {
                    let px = (QUIET + x as u32) * MODULE;
                    let py = (QUIET + y as u32) * MODULE;
                    for dy in 0..MODULE {
                        for dx in 0..MODULE {
                            image.put_pixel(px + dx, py + dy, image::Luma([0u8]));
                        }
                    }
                }
            }
        }
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .expect("png encode");
        bytes
    }

    #[test]
    fn decodes_a_real_qr_symbol() {
        let png = render_matrix_png();
        assert_eq!(decode_image_bytes(&png), vec!["rqrr".to_owned()]);
    }

    #[test]
    fn extractor_classifies_links_and_text() {
        let png = render_matrix_png();
        let item = build_item(vec![FormatBlob::new(FORMAT_PNG, png)], "ShareX", 100).expect("item");
        let codes = extract_qr_codes(&item);
        assert_eq!(codes.len(), 1);
        assert_eq!(codes[0].content, "rqrr");
        assert!(!codes[0].is_link);
        assert_eq!(codes[0].host, None);

        let url = DecodedQr::classify("https://github.com/WanzenBug/rqrr".to_owned());
        assert!(url.is_link);
        assert_eq!(url.host, Some("github.com".to_owned()));
        let bare = DecodedQr::classify("www.example.com".to_owned());
        assert!(bare.is_link);
        assert_eq!(bare.host, Some("www.example.com".to_owned()));
        let plain = DecodedQr::classify("hello world".to_owned());
        assert!(!plain.is_link);
        assert_eq!(plain.host, None);
    }

    #[test]
    fn non_qr_or_missing_images_yield_no_codes() {
        // Genuine image with no QR symbol.
        let blank = image::GrayImage::from_pixel(64, 64, image::Luma([128u8]));
        let mut bytes = Vec::new();
        blank
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .expect("png encode");
        assert!(decode_image_bytes(&bytes).is_empty());

        // Undecodable bytes never panic.
        assert!(decode_image_bytes(b"not an image").is_empty());
        assert!(decode_image_bytes(&[]).is_empty());

        // Text-only item and non-image blobs extract nothing.
        let text = build_item(
            vec![FormatBlob::new(
                FORMAT_UNICODE_TEXT,
                "hello".encode_utf16().flat_map(u16::to_le_bytes).collect(),
            )],
            "App",
            1,
        )
        .expect("item");
        assert!(extract_qr_codes(&text).is_empty());
    }
}
