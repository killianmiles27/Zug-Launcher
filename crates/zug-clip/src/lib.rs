//! Clipboard history crate (`zug-clip`, CLIP-01).
//!
//! Captures every format on the Windows clipboard (`CF_UNICODETEXT`,
//! `HTML Format`, `Rich Text Format`, `CF_DIBV5`/`PNG`, `CF_HDROP`),
//! classifies each copy as text / image / files / link / email / color,
//! groups a multi-format copy into a single item, dedupes by content
//! hash, and records the source app + timestamp in SQLite (WAL).
//!
//! The real Win32 path ([`capture::ClipboardListener`] and
//! [`capture::read_clipboard_formats`]) is strictly gated behind
//! `zug_platform::skip_if_dry_run`: in tests and in lab mode (`ZUG_LAB` /
//! `ZUG_DRY_RUN=1`) it records the intended call and never touches the
//! host clipboard (AGENTS.md §2.2/§2.4).

pub mod capture;
pub mod error;
pub mod item;
pub mod kind;
pub mod store;

pub use error::ClipError;
pub use item::{
    build_item, content_hash, decode_unicode_text, parse_hdrop_files, ClipboardItem, FormatBlob,
};
pub use kind::{classify, ItemKind};
pub use store::{ClipboardStore, InsertOutcome};
