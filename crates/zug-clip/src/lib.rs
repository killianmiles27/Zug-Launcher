//! Clipboard history crate (`zug-clip`, CLIP-01…11).
//!
//! Captures every format on the Windows clipboard (`CF_UNICODETEXT`,
//! `HTML Format`, `Rich Text Format`, `CF_DIBV5`/`PNG`, `CF_HDROP`),
//! classifies each copy as text / image / files / link / email / color,
//! groups a multi-format copy into a single item, dedupes by content
//! hash, and records the source app + timestamp in SQLite (WAL).
//!
//! On top of capture (CLIP-01):
//! - [`privacy`] (CLIP-02) filters password-manager copies and secret
//!   text out of history before they are stored;
//! - [`crypto`] + [`retention`] (CLIP-03) encrypt blobs at rest (DPAPI
//!   user key) and prune by age (`1d`…`unlimited`);
//! - [`paste`] (CLIP-05/06) restores focus, writes the clipboard and
//!   injects the paste chord, full-format or plain-text only;
//! - [`view`] (CLIP-04) is the Clipboard History query/filter + detail
//!   preview model;
//! - [`sequence`] (CLIP-07) is the sequential paste queue with its
//!   idle timeout;
//! - [`edit`] (CLIP-08) owns pin/rename/edit/delete helpers, with the
//!   SQLite writes in [`store`];
//! - [`ocr`] (CLIP-09) recognises image text on-device and indexes it
//!   for search;
//! - [`qr`] (CLIP-10) extracts QR payloads from image blobs;
//! - [`snippet_ai`] (CLIP-11) turns a clip into a snippet draft or an
//!   AI-chat payload;
//! - [`winv`] (CLIP-12) optionally replaces Win+V with Zug clipboard
//!   history (pure hook state machine + dry-run-gated `WH_KEYBOARD_LL`).
//!
//! The real Win32 paths ([`capture::ClipboardListener`],
//! [`capture::read_clipboard_formats`], [`paste`], [`crypto`]) are
//! strictly gated behind `zug_platform::skip_if_dry_run`: in tests and
//! in lab mode (`ZUG_LAB` / `ZUG_DRY_RUN=1`) they record the intended
//! call and never touch the host clipboard or synthesize real
//! keystrokes (AGENTS.md §2.2/§2.4).

pub mod capture;
pub mod crypto;
pub mod edit;
pub mod error;
pub mod item;
pub mod kind;
pub mod ocr;
pub mod paste;
pub mod privacy;
pub mod qr;
pub mod retention;
pub mod sequence;
pub mod snippet_ai;
pub mod store;
pub mod view;
pub mod winv;

pub use error::ClipError;
pub use item::{
    build_item, content_hash, decode_unicode_text, parse_hdrop_files, ClipboardItem, FormatBlob,
};
pub use kind::{classify, ItemKind};
pub use paste::{paste_as_plain_text, paste_item, paste_to_active, plain_paste_hotkey};
pub use store::{ClipboardStore, InsertOutcome};

// ── Test harness ──────────────────────────────────────────────
//
// `zug_platform::lab_mode()` and the `ZUG_DRY_RUN` env var are
// process-wide, so every zug-clip test that toggles either takes this
// one lock. Keep it that way: parallel `{capture,privacy,crypto,paste}`
// tests mutating the same env must never interleave.

#[cfg(test)]
static ENV_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) fn test_env_lock() -> std::sync::MutexGuard<'static, ()> {
    ENV_MUTEX.lock().expect("zug-clip env lock poisoned")
}

#[cfg(test)]
pub(crate) fn restore_lab_mode(prior_flag: bool) {
    zug_platform::set_lab_mode(prior_flag);
}
