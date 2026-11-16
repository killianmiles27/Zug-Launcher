//! Errors for `zug-clip`.

use std::fmt;

/// Every failure a capture or store call can report.
#[derive(Debug)]
pub enum ClipError {
    /// SQLite failure (open / query / insert).
    Store(rusqlite::Error),
    /// Real clipboard access was suppressed by dry-run (tests / lab).
    DryRun(&'static str),
    /// The clipboard has no formats, or could not be opened, in this call.
    NoData,
    /// A Win32 call failed outside dry-run.
    Win32(String),
    /// Unsupported on a non-Windows host.
    Unsupported,
    /// A privacy filter could not be built (bad custom pattern, …).
    Privacy(String),
    /// DPAPI encryption / decryption failed.
    Crypto(String),
    /// OCR failed (no engine, undecodable image, recognizer error).
    Ocr(String),
}

impl fmt::Display for ClipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(err) => write!(f, "clipboard store: {err}"),
            Self::DryRun(api) => write!(f, "clipboard {api} skipped (dry-run)"),
            Self::NoData => write!(f, "clipboard holds no formats"),
            Self::Win32(detail) => write!(f, "clipboard Win32: {detail}"),
            Self::Unsupported => write!(f, "clipboard capture is Windows-only"),
            Self::Privacy(detail) => write!(f, "clipboard privacy: {detail}"),
            Self::Crypto(detail) => write!(f, "clipboard crypto: {detail}"),
            Self::Ocr(detail) => write!(f, "clipboard OCR: {detail}"),
        }
    }
}

impl std::error::Error for ClipError {}

impl From<rusqlite::Error> for ClipError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Store(err)
    }
}

/// Manual equality so tests can assert on `Result` values: store errors
/// compare by message (rusqlite::Error has no PartialEq), the rest by
/// their payload.
impl PartialEq for ClipError {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Store(a), Self::Store(b)) => a.to_string() == b.to_string(),
            (Self::DryRun(a), Self::DryRun(b)) => a == b,
            (Self::Win32(a), Self::Win32(b)) => a == b,
            (Self::Privacy(a), Self::Privacy(b)) => a == b,
            (Self::Crypto(a), Self::Crypto(b)) => a == b,
            (Self::Ocr(a), Self::Ocr(b)) => a == b,
            (Self::NoData, Self::NoData) | (Self::Unsupported, Self::Unsupported) => true,
            _ => false,
        }
    }
}
