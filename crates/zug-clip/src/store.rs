//! SQLite storage for clipboard items (WAL mode, `rusqlite`).
//!
//! Two tables: `clipboard_items` holds one row per copy event (hash is
//! `UNIQUE`, which *is* the dedupe), and `clipboard_formats` holds one
//! row per kept format blob. Inserts run in a transaction; a hash that
//! is already present returns [`InsertOutcome::Duplicate`] and writes
//! nothing.
//!
//! Encrypted storage (CLIP-03) is per blob: [`ClipboardStore::set_encryption`]
//! toggles DPAPI (dry-run test transform in tests/lab) for every blob
//! written **after** the call, and each encrypted blob is stamped with
//! [`ENCRYPTED_PREFIX`]. Reads therefore decide per blob whether to
//! decrypt, independent of the current toggle: turning encryption off
//! still reads what was written while it was on, and turning it on still
//! reads rows written while it was off. Rows written before the marker
//! existed fall back to the old behaviour (decrypt only when the store
//! currently expects ciphertext and the bytes really decrypt).
//! Foreign keys are ON so [`ClipboardStore::prune_older_than`] cascades
//! into `clipboard_formats`.

use crate::crypto::{protect_bytes, unprotect_bytes};
use crate::error::ClipError;
use crate::item::{build_item, content_hash, ClipboardItem, FormatBlob, FORMAT_UNICODE_TEXT};
use crate::kind::ItemKind;
use crate::snippet_ai::SnippetDraft;
use rusqlite::{params, Connection};

/// Marker on every DPAPI-encrypted blob (CLIP-03). The marker sits
/// outside the ciphertext, so a read knows per blob whether decryption
/// applies without trusting the store's current `encrypt_blobs` toggle.
const ENCRYPTED_PREFIX: &[u8] = b"ZUG-ENC\x01\x00";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS clipboard_items (
    id TEXT PRIMARY KEY,
    hash TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL,
    source_app TEXT NOT NULL,
    captured_at_ms INTEGER NOT NULL,
    pinned INTEGER NOT NULL DEFAULT 0,
    display_name TEXT
);
CREATE INDEX IF NOT EXISTS idx_clipboard_items_captured
    ON clipboard_items(captured_at_ms DESC, id ASC);
CREATE INDEX IF NOT EXISTS idx_clipboard_items_pinned
    ON clipboard_items(pinned DESC, captured_at_ms DESC, id ASC);
CREATE TABLE IF NOT EXISTS clipboard_formats (
    item_id TEXT NOT NULL REFERENCES clipboard_items(id) ON DELETE CASCADE,
    format TEXT NOT NULL,
    data BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_clipboard_formats_item
    ON clipboard_formats(item_id, format);
CREATE INDEX IF NOT EXISTS idx_clipboard_formats_format
    ON clipboard_formats(format, item_id);
CREATE TABLE IF NOT EXISTS clipboard_ocr (
    item_id TEXT PRIMARY KEY REFERENCES clipboard_items(id) ON DELETE CASCADE,
    text TEXT NOT NULL,
    engine TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS clipboard_snippets (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    source_item TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_clipboard_snippets_created
    ON clipboard_snippets(created_at_ms DESC, id ASC);
";

/// What one [`ClipboardStore::insert`] call did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InsertOutcome {
    /// The item was stored.
    Inserted,
    /// An item with the same content hash already exists; nothing written.
    Duplicate,
}

/// One `clipboard_items` row, before its format blobs are loaded.
struct ItemRow {
    id: String,
    hash: String,
    kind: String,
    source_app: String,
    captured_at_ms: i64,
    pinned: bool,
    display_name: Option<String>,
}

impl ItemRow {
    /// Row order: id, hash, kind, source_app, captured_at_ms, pinned,
    /// display_name (the shared `SELECT` of [`ClipboardStore`]).
    fn from_row(row: &rusqlite::Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            hash: row.get(1)?,
            kind: row.get(2)?,
            source_app: row.get(3)?,
            captured_at_ms: row.get(4)?,
            pinned: row.get::<_, i64>(5)? != 0,
            display_name: row.get(6)?,
        })
    }
}

/// SQLite-backed clipboard history. `Send` so capture threads can own it.
pub struct ClipboardStore {
    conn: Connection,
    encrypt_blobs: bool,
}

impl ClipboardStore {
    /// Open (creating if needed) the store at `path`, in WAL mode.
    pub fn open(path: &std::path::Path) -> Result<Self, ClipError> {
        let conn = Connection::open(path)?;
        Self::init(&conn)?;
        Ok(Self {
            conn,
            encrypt_blobs: false,
        })
    }

    /// Ephemeral store for tests and dry-run flows.
    pub fn in_memory() -> Result<Self, ClipError> {
        let conn = Connection::open_in_memory()?;
        Self::init(&conn)?;
        Ok(Self {
            conn,
            encrypt_blobs: false,
        })
    }

    fn init(conn: &Connection) -> Result<(), ClipError> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA)?;
        // Columns added after CLIP-01: older DB files grow them here.
        // `ALTER TABLE ... ADD COLUMN` fails with "duplicate column" when
        // the column already exists, which is exactly the steady state.
        let _ = conn.execute_batch(
            "ALTER TABLE clipboard_items ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;",
        );
        let _ = conn.execute_batch("ALTER TABLE clipboard_items ADD COLUMN display_name TEXT;");
        Ok(())
    }

    /// Whether blobs written from now on are encrypted (CLIP-03).
    pub fn encryption_enabled(&self) -> bool {
        self.encrypt_blobs
    }

    /// Toggle DPAPI encryption for subsequent inserts/reads.
    pub fn set_encryption(&mut self, enabled: bool) {
        self.encrypt_blobs = enabled;
    }

    /// Store `item`, deduping on its content hash. A duplicate inserts
    /// nothing and keeps the original row (original timestamp wins).
    pub fn insert(&mut self, item: &ClipboardItem) -> Result<InsertOutcome, ClipError> {
        // Encrypt outside the transaction so a DPAPI failure never
        // leaves a half-written item.
        let mut stored: Vec<(&str, Vec<u8>)> = Vec::with_capacity(item.formats.len());
        for blob in &item.formats {
            let data = if self.encrypt_blobs {
                // Stamp first: the marker lives outside the ciphertext so
                // the read path can tell per blob what it is looking at.
                let mut stamped = Vec::with_capacity(ENCRYPTED_PREFIX.len() + blob.data.len());
                stamped.extend_from_slice(ENCRYPTED_PREFIX);
                stamped.extend_from_slice(&protect_bytes(&blob.data)?);
                stamped
            } else {
                blob.data.clone()
            };
            stored.push((blob.format.as_str(), data));
        }
        let tx = self.conn.transaction()?;
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO clipboard_items (id, hash, kind, source_app, captured_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                item.id,
                item.hash,
                item.kind.as_str(),
                item.source_app,
                item.captured_at_ms
            ],
        )?;
        if inserted == 0 {
            tx.commit()?;
            return Ok(InsertOutcome::Duplicate);
        }
        for (format, data) in &stored {
            tx.execute(
                "INSERT INTO clipboard_formats (item_id, format, data) VALUES (?1, ?2, ?3)",
                params![item.id, format, data],
            )?;
        }
        tx.commit()?;
        Ok(InsertOutcome::Inserted)
    }

    /// Load one item (with all its format blobs) by id.
    pub fn get(&self, id: &str) -> Result<Option<ClipboardItem>, ClipError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, hash, kind, source_app, captured_at_ms, pinned, display_name
             FROM clipboard_items WHERE id = ?1",
        )?;
        let row = stmt.query_row([id], ItemRow::from_row).ok();
        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some(self.item_from_row(row)?))
    }

    /// Most recent items first, at most `limit`. Pinned items sort first.
    pub fn list_recent(&self, limit: usize) -> Result<Vec<ClipboardItem>, ClipError> {
        self.query_items(
            "SELECT id, hash, kind, source_app, captured_at_ms, pinned, display_name
             FROM clipboard_items
             ORDER BY pinned DESC, captured_at_ms DESC, id ASC LIMIT ?1",
            limit,
        )
    }

    /// Pinned items only, newest first (the pinned section of history).
    pub fn list_pinned(&self) -> Result<Vec<ClipboardItem>, ClipError> {
        self.query_items(
            "SELECT id, hash, kind, source_app, captured_at_ms, pinned, display_name
             FROM clipboard_items WHERE pinned != 0
             ORDER BY captured_at_ms DESC, id ASC LIMIT ?1",
            usize::MAX,
        )
    }

    fn query_items(&self, sql: &str, limit: usize) -> Result<Vec<ClipboardItem>, ClipError> {
        let rows: Vec<ItemRow> = {
            let mut stmt = self.conn.prepare(sql)?;
            let rows = stmt.query_map([limit as i64], ItemRow::from_row)?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            items.push(self.item_from_row(row)?);
        }
        Ok(items)
    }

    fn item_from_row(&self, row: ItemRow) -> Result<ClipboardItem, ClipError> {
        Ok(ClipboardItem {
            formats: self.formats_for(&row.id)?,
            hash: row.hash,
            kind: ItemKind::from_db_str(&row.kind),
            id: row.id,
            source_app: row.source_app,
            captured_at_ms: row.captured_at_ms,
            pinned: row.pinned,
            display_name: row.display_name,
        })
    }

    /// Number of stored items.
    pub fn count(&self) -> Result<usize, ClipError> {
        let count: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM clipboard_items", [], |row| row.get(0))?;
        Ok(count as usize)
    }

    /// Delete every item captured strictly before `cutoff_ms`; format
    /// blobs cascade. Returns how many items were deleted (retention,
    /// CLIP-03).
    ///
    /// Pinned items (`CLIP-08`) are never pruned: a pin is the user's
    /// "keep this forever" signal, so age-based retention stops at it.
    pub fn prune_older_than(&mut self, cutoff_ms: i64) -> Result<usize, ClipError> {
        let deleted = self.conn.execute(
            "DELETE FROM clipboard_items WHERE captured_at_ms < ?1 AND pinned = 0",
            [cutoff_ms],
        )?;
        Ok(deleted)
    }

    /// Delete every *unpinned* item, keeping pinned ones (CLIP-08
    /// "Clear History" — Raycast keeps pinned entries). Returns how many
    /// items were deleted; format blobs cascade.
    pub fn clear_unpinned(&mut self) -> Result<usize, ClipError> {
        let deleted = self
            .conn
            .execute("DELETE FROM clipboard_items WHERE pinned = 0", [])?;
        Ok(deleted)
    }

    /// Delete every item captured at or after `cutoff_ms` (CLIP-08 bulk
    /// "delete last 5m/15m/30m/1h/24h": `cutoff = now_ms - window_ms`).
    /// Pinned items are never bulk-deleted. Returns how many were deleted.
    pub fn delete_within(&mut self, cutoff_ms: i64) -> Result<usize, ClipError> {
        let deleted = self.conn.execute(
            "DELETE FROM clipboard_items WHERE captured_at_ms >= ?1 AND pinned = 0",
            [cutoff_ms],
        )?;
        Ok(deleted)
    }

    /// Pin or unpin one item (CLIP-08). `false` when the id is unknown.
    pub fn set_pinned(&mut self, id: &str, pinned: bool) -> Result<bool, ClipError> {
        Ok(self.conn.execute(
            "UPDATE clipboard_items SET pinned = ?1 WHERE id = ?2",
            params![pinned, id],
        )? == 1)
    }

    /// Rename one item (CLIP-08). `false` when the id is unknown.
    pub fn rename(&mut self, id: &str, display_name: &str) -> Result<bool, ClipError> {
        Ok(self.conn.execute(
            "UPDATE clipboard_items SET display_name = ?1 WHERE id = ?2",
            params![display_name, id],
        )? == 1)
    }

    /// Delete one item (CLIP-08); blobs/OCR rows cascade. `false` when
    /// the id is unknown.
    pub fn delete_item(&mut self, id: &str) -> Result<bool, ClipError> {
        Ok(self
            .conn
            .execute("DELETE FROM clipboard_items WHERE id = ?1", [id])?
            == 1)
    }

    /// Replace the `CF_UNICODETEXT` payload of one item with `new_text`
    /// (edit-before-paste, CLIP-08), keeping the original id, timestamp,
    /// pinned flag and rename. Returns the id of the edited item, or
    /// `None` when the id is unknown or the edit yields no formats.
    ///
    /// The hash is recomputed over all formats, so dedupe keeps working:
    /// if a *different* item already holds the edited content, the edited
    /// row is removed and that item's id is returned (merge, not a
    /// duplicate).
    pub fn edit_text(&mut self, id: &str, new_text: &str) -> Result<Option<String>, ClipError> {
        let Some(item) = self.get(id)? else {
            return Ok(None);
        };
        let mut formats: Vec<FormatBlob> = item
            .formats
            .iter()
            .filter(|blob| blob.format != FORMAT_UNICODE_TEXT)
            .cloned()
            .collect();
        let mut data: Vec<u8> = new_text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        data.extend_from_slice(&[0, 0]);
        formats.push(FormatBlob::new(FORMAT_UNICODE_TEXT, data));
        let Some(edited) = build_item(formats, &item.source_app, item.captured_at_ms) else {
            return Ok(None);
        };
        let new_hash = content_hash(&edited.formats);
        // Merge into an existing item that already holds this content.
        let existing: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM clipboard_items WHERE hash = ?1 AND id != ?2",
                params![new_hash, id],
                |row| row.get(0),
            )
            .ok();
        if let Some(existing) = existing {
            self.delete_item(id)?;
            return Ok(Some(existing));
        }
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE clipboard_items SET hash = ?1, kind = ?2 WHERE id = ?3",
            params![new_hash, edited.kind.as_str(), id],
        )?;
        // Replace only the text blob; every other format stays as captured.
        let text_data = edited
            .formats
            .iter()
            .find(|blob| blob.format == FORMAT_UNICODE_TEXT)
            .map(|blob| blob.data.clone())
            .unwrap_or_default();
        let stored = if self.encrypt_blobs {
            protect_bytes(&text_data)?
        } else {
            text_data
        };
        tx.execute(
            "DELETE FROM clipboard_formats WHERE item_id = ?1 AND format = ?2",
            params![id, FORMAT_UNICODE_TEXT],
        )?;
        tx.execute(
            "INSERT INTO clipboard_formats (item_id, format, data) VALUES (?1, ?2, ?3)",
            params![id, FORMAT_UNICODE_TEXT, stored],
        )?;
        tx.execute(
            "UPDATE clipboard_items SET pinned = ?1, display_name = ?2 WHERE id = ?3",
            params![item.pinned, item.display_name, id],
        )?;
        tx.commit()?;
        Ok(Some(id.to_owned()))
    }

    /// Store extracted OCR text for one item (CLIP-09, one row per item,
    /// `INSERT OR REPLACE`).
    pub fn set_ocr_text(
        &mut self,
        item_id: &str,
        text: &str,
        engine: &str,
        created_at_ms: i64,
    ) -> Result<(), ClipError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO clipboard_ocr (item_id, text, engine, created_at_ms)
             VALUES (?1, ?2, ?3, ?4)",
            params![item_id, text, engine, created_at_ms],
        )?;
        Ok(())
    }

    /// OCR text previously extracted for one item (CLIP-09).
    pub fn ocr_text(&self, item_id: &str) -> Result<Option<String>, ClipError> {
        let text: Option<String> = self
            .conn
            .query_row(
                "SELECT text FROM clipboard_ocr WHERE item_id = ?1",
                [item_id],
                |row| row.get(0),
            )
            .ok();
        Ok(text)
    }

    /// Save a snippet draft (CLIP-11); a draft with the same id is
    /// replaced. Returns the stored id.
    pub fn save_snippet(&mut self, snippet: &SnippetDraft) -> Result<String, ClipError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO clipboard_snippets (id, title, body, source_item, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                snippet.id,
                snippet.title,
                snippet.body,
                snippet.source_item,
                snippet.created_at_ms
            ],
        )?;
        Ok(snippet.id.clone())
    }

    /// Saved snippet drafts, newest first (CLIP-11).
    pub fn list_snippets(&self) -> Result<Vec<SnippetDraft>, ClipError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, body, source_item, created_at_ms FROM clipboard_snippets
             ORDER BY created_at_ms DESC, id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(SnippetDraft {
                id: row.get::<_, String>(0)?,
                title: row.get::<_, String>(1)?,
                body: row.get::<_, String>(2)?,
                source_item: row.get::<_, String>(3)?,
                created_at_ms: row.get::<_, i64>(4)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(ClipError::from)
    }

    fn formats_for(&self, id: &str) -> Result<Vec<FormatBlob>, ClipError> {
        let mut stmt = self.conn.prepare(
            "SELECT format, data FROM clipboard_formats WHERE item_id = ?1 ORDER BY format ASC",
        )?;
        let rows = stmt.query_map([id], |row| {
            Ok(FormatBlob::new(
                row.get::<_, String>(0)?,
                row.get::<_, Vec<u8>>(1)?,
            ))
        })?;
        let mut formats = Vec::new();
        for row in rows {
            let blob = row?;
            let data = self.decode_blob(&blob.data)?;
            formats.push(FormatBlob::new(blob.format, data));
        }
        Ok(formats)
    }

    /// Reverses [`ClipboardStore::insert`]'s per-blob encoding.
    ///
    /// The marker decides, not the current `encrypt_blobs` toggle, so a
    /// store that mixes encrypted and plaintext rows keeps reading both
    /// after the setting is flipped either way. Legacy rows (written
    /// before the marker existed) are decrypted only when the store
    /// currently expects ciphertext *and* the bytes actually decrypt; a
    /// plaintext row is returned untouched.
    fn decode_blob(&self, data: &[u8]) -> Result<Vec<u8>, ClipError> {
        if let Some(payload) = data.strip_prefix(ENCRYPTED_PREFIX) {
            return unprotect_bytes(payload);
        }
        if self.encrypt_blobs {
            if let Ok(plain) = unprotect_bytes(data) {
                return Ok(plain);
            }
        }
        Ok(data.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{build_item, FormatBlob, FORMAT_HTML, FORMAT_UNICODE_TEXT};

    fn text_blob(text: &str) -> FormatBlob {
        let mut data: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        data.extend_from_slice(&[0, 0]); // NUL-terminated, like a real copy
        FormatBlob::new(FORMAT_UNICODE_TEXT, data)
    }

    #[test]
    fn insert_get_list_and_dedupe() {
        let mut store = ClipboardStore::in_memory().expect("in-memory store");
        let first = build_item(vec![text_blob("hello")], "Notepad++", 1000).expect("item");
        assert_eq!(store.insert(&first), Ok(InsertOutcome::Inserted));
        // Same content, later timestamp: hash dedupe keeps the original.
        let again = build_item(vec![text_blob("hello")], "Other", 2000).expect("item");
        assert_eq!(store.insert(&again), Ok(InsertOutcome::Duplicate));
        assert_eq!(store.count(), Ok(1));
        let loaded = store.get(&first.id).expect("get").expect("present");
        assert_eq!(loaded.kind, ItemKind::Text);
        assert_eq!(loaded.source_app, "Notepad++");
        assert_eq!(loaded.captured_at_ms, 1000);
        assert_eq!(loaded.preview(), "hello");
        assert!(store.get("clip_missing").expect("get").is_none());

        let second = build_item(
            vec![
                text_blob("https://example.com"),
                FormatBlob::new(FORMAT_HTML, b"<a>".to_vec()),
            ],
            "Arc",
            3000,
        )
        .expect("item");
        assert_eq!(store.insert(&second), Ok(InsertOutcome::Inserted));
        let recent = store.list_recent(10).expect("list");
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].id, second.id, "newest first");
        assert_eq!(recent[0].kind, ItemKind::Link);
        assert_eq!(recent[0].formats.len(), 2, "multi-format copy kept whole");
        assert_eq!(recent.len(), 2);
    }

    #[test]
    fn file_store_persists_across_reopen() {
        let path = std::env::temp_dir().join(format!("zug-clip-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let mut store = ClipboardStore::open(&path).expect("file store");
            let item = build_item(vec![text_blob("persist me")], "Test", 42).expect("item");
            assert_eq!(store.insert(&item), Ok(InsertOutcome::Inserted));
        }
        // Reopen proves WAL + schema survive on disk.
        let store = ClipboardStore::open(&path).expect("reopen");
        assert_eq!(store.count(), Ok(1));
        let loaded = store.list_recent(1).expect("list");
        assert_eq!(loaded[0].preview(), "persist me");
        drop(store);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn encrypted_store_roundtrips_without_plaintext_at_rest() {
        let _env_guard = crate::test_env_lock();
        let prior_env = std::env::var_os("ZUG_DRY_RUN").is_some();
        std::env::set_var("ZUG_DRY_RUN", "1");
        let mut store = ClipboardStore::in_memory().expect("store");
        store.set_encryption(true);
        assert!(store.encryption_enabled());
        let plain = "todo: hdr calibration screenshots";
        let item = build_item(vec![text_blob(plain)], "Notepad++", 1000).expect("item");
        assert_eq!(store.insert(&item), Ok(InsertOutcome::Inserted));

        // The API still returns the original plaintext (CLIP-03).
        let loaded = store.get(&item.id).expect("get").expect("present");
        assert_eq!(loaded.preview(), plain);
        assert_eq!(loaded.formats, item.formats);

        // ...but the bytes on disk are ciphertext, never the plaintext.
        let raw: Vec<u8> = store
            .conn
            .query_row(
                "SELECT data FROM clipboard_formats WHERE item_id = ?1",
                [&item.id],
                |row| row.get(0),
            )
            .expect("raw blob");
        let plain_bytes = text_blob(plain).data;
        assert_ne!(raw, plain_bytes, "stored blob must be encrypted");
        assert!(
            raw.starts_with(ENCRYPTED_PREFIX),
            "encrypted blobs carry the per-blob marker"
        );
        assert!(
            !raw.windows(plain_bytes.len())
                .any(|window| window == plain_bytes),
            "plaintext must not appear inside the encrypted blob"
        );
        let raw_formats = store.formats_for(&item.id).expect("formats");
        assert_eq!(raw_formats[0].data, plain_bytes);

        // Toggling encryption off keeps the marked blob readable: the
        // marker decides per blob, so reads do not turn into ciphertext.
        store.set_encryption(false);
        assert!(!store.encryption_enabled());
        let after_toggle = store.get(&item.id).expect("get after toggle");
        assert_eq!(after_toggle.expect("present").preview(), plain);

        if !prior_env {
            std::env::remove_var("ZUG_DRY_RUN");
        }
    }

    #[test]
    fn per_blob_marker_decides_decryption_independent_of_the_toggle() {
        let _env_guard = crate::test_env_lock();
        let prior_env = std::env::var_os("ZUG_DRY_RUN").is_some();
        std::env::set_var("ZUG_DRY_RUN", "1");
        let mut store = ClipboardStore::in_memory().expect("store");

        // One encrypted row, then one plaintext row in the same store.
        store.set_encryption(true);
        let secret = build_item(vec![text_blob("secret encrypted")], "A", 1_000).expect("item");
        assert_eq!(store.insert(&secret), Ok(InsertOutcome::Inserted));
        store.set_encryption(false);
        let plain = build_item(vec![text_blob("plain text row")], "B", 2_000).expect("item");
        assert_eq!(store.insert(&plain), Ok(InsertOutcome::Inserted));

        // Whichever way the toggle points, both rows read back as text.
        for encrypted in [true, false] {
            store.set_encryption(encrypted);
            let loaded_secret = store.get(&secret.id).expect("get").expect("present");
            assert_eq!(
                loaded_secret.preview(),
                "secret encrypted",
                "toggle={encrypted}"
            );
            let loaded_plain = store.get(&plain.id).expect("get").expect("present");
            assert_eq!(
                loaded_plain.preview(),
                "plain text row",
                "toggle={encrypted}"
            );
        }

        // On disk only the encrypted row carries the marker.
        let raw_for = |id: &str| -> Vec<u8> {
            store
                .conn
                .query_row(
                    "SELECT data FROM clipboard_formats WHERE item_id = ?1",
                    [id],
                    |row| row.get(0),
                )
                .expect("raw blob")
        };
        assert!(raw_for(&secret.id).starts_with(ENCRYPTED_PREFIX));
        assert!(!raw_for(&plain.id).starts_with(ENCRYPTED_PREFIX));

        if !prior_env {
            std::env::remove_var("ZUG_DRY_RUN");
        }
    }

    #[test]
    fn pin_rename_delete_and_bulk_within_window() {
        let mut store = ClipboardStore::in_memory().expect("store");
        let old = build_item(vec![text_blob("old")], "A", 100).expect("old");
        let recent = build_item(vec![text_blob("recent")], "A", 900).expect("recent");
        let pinned_recent = build_item(vec![text_blob("pinned recent")], "A", 950).expect("pinned");
        store.insert(&old).expect("insert old");
        store.insert(&recent).expect("insert recent");
        store.insert(&pinned_recent).expect("insert pinned");

        // Pin floats to the top of list_recent and lists separately.
        assert!(store.set_pinned(&pinned_recent.id, true).expect("pin"));
        assert!(!store.set_pinned("clip_missing", true).expect("pin missing"));
        let recent_first = store.list_recent(10).expect("list");
        assert_eq!(recent_first[0].id, pinned_recent.id, "pinned first");
        assert!(recent_first[0].pinned);
        assert_eq!(store.list_pinned().expect("pinned").len(), 1);
        // Unpin: the row is still found (idempotent write reports true).
        assert!(store.set_pinned(&pinned_recent.id, false).expect("unpin"));
        assert!(store.list_pinned().expect("pinned").is_empty());
        assert!(store.set_pinned(&pinned_recent.id, true).expect("re-pin"));

        // Rename shows as the display title; unknown ids report false.
        assert!(store.rename(&old.id, "My old clip").expect("rename"));
        assert!(!store.rename("clip_missing", "x").expect("rename missing"));
        let renamed = store.get(&old.id).expect("get").expect("present");
        assert_eq!(renamed.display_name.as_deref(), Some("My old clip"));
        assert_eq!(renamed.display_title(), "My old clip");

        // Bulk delete last 5m: cutoff 500 removes only the 900/950 items,
        // and the pinned one survives the bulk delete.
        assert_eq!(store.delete_within(500).expect("bulk"), 1);
        assert!(store.get(&pinned_recent.id).expect("get pinned").is_some());
        assert!(store.get(&recent.id).expect("get recent").is_none());

        // Delete one item; unknown ids report false.
        assert!(store.delete_item(&old.id).expect("delete"));
        assert!(!store.delete_item(&old.id).expect("delete again"));
        assert_eq!(store.count(), Ok(1));
    }

    #[test]
    fn edit_text_keeps_id_timestamp_and_dedupes() {
        let mut store = ClipboardStore::in_memory().expect("store");
        let original = build_item(
            vec![
                text_blob("original text"),
                FormatBlob::new("HTML Format", b"<b>x</b>".to_vec()),
            ],
            "Notepad++",
            1234,
        )
        .expect("original");
        store.insert(&original).expect("insert original");
        let other = build_item(
            vec![
                text_blob("taken content"),
                FormatBlob::new("HTML Format", b"<b>x</b>".to_vec()),
            ],
            "App",
            2000,
        )
        .expect("other");
        store.insert(&other).expect("insert other");
        store.rename(&original.id, "keep me").expect("rename");
        store.set_pinned(&original.id, true).expect("pin");

        // Unknown id → None, nothing written.
        assert_eq!(store.edit_text("clip_missing", "x"), Ok(None));

        // Edit keeps id/timestamp/pinned/rename, updates text + kind, and
        // the non-text formats stay.
        let id = store
            .edit_text(&original.id, "https://example.com/edited")
            .expect("edit")
            .expect("id");
        assert_eq!(id, original.id);
        let edited = store.get(&original.id).expect("get").expect("present");
        assert_eq!(edited.captured_at_ms, 1234);
        assert!(edited.pinned);
        assert_eq!(edited.display_name.as_deref(), Some("keep me"));
        assert_eq!(edited.preview(), "https://example.com/edited");
        assert_eq!(edited.kind, ItemKind::Link);
        assert_eq!(edited.formats.len(), 2, "HTML format kept, text replaced");
        assert_ne!(edited.hash, original.hash, "hash recomputed");

        // Editing into another item's content merges instead of violating
        // the hash UNIQUE constraint.
        let merged = store
            .edit_text(&original.id, "taken content")
            .expect("merge");
        assert_eq!(merged, Some(other.id.clone()));
        assert!(store.get(&original.id).expect("get merged").is_none());
        assert_eq!(store.count(), Ok(1));
    }

    #[test]
    fn prune_older_than_deletes_and_cascades() {
        let mut store = ClipboardStore::in_memory().expect("store");
        let old = build_item(vec![text_blob("old")], "A", 100).expect("old");
        let recent = build_item(vec![text_blob("recent")], "A", 500).expect("recent");
        store.insert(&old).expect("insert old");
        store.insert(&recent).expect("insert recent");
        assert_eq!(store.prune_older_than(300), Ok(1));
        assert_eq!(store.count(), Ok(1));
        assert!(store.get(&old.id).expect("get old").is_none());
        let left = store.list_recent(1).expect("list");
        assert_eq!(left[0].id, recent.id);
        // The pruned item's blobs are gone with it (FK cascade).
        let orphans: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM clipboard_formats", [], |row| {
                row.get(0)
            })
            .expect("format count");
        assert_eq!(orphans, 1);
    }

    #[test]
    fn pruning_and_clearing_never_delete_pinned_items() {
        let mut store = ClipboardStore::in_memory().expect("store");
        let pinned = build_item(vec![text_blob("pinned")], "A", 100).expect("pinned");
        let old = build_item(vec![text_blob("old unpinned")], "A", 200).expect("old");
        store.insert(&pinned).expect("insert pinned");
        store.insert(&old).expect("insert old");
        assert!(store.set_pinned(&pinned.id, true).expect("pin"));

        // Retention: the old item goes, the pinned one stays even though
        // it is older than the cutoff too.
        assert_eq!(store.prune_older_than(i64::MAX), Ok(1));
        assert_eq!(store.count(), Ok(1));
        assert!(store.get(&pinned.id).expect("get pinned").is_some());

        // Clear History: same rule — pinned survives.
        let recent = build_item(vec![text_blob("recent")], "A", 900).expect("recent");
        store.insert(&recent).expect("insert recent");
        assert_eq!(store.clear_unpinned(), Ok(1));
        assert_eq!(store.count(), Ok(1));
        assert!(store.get(&pinned.id).expect("get pinned").is_some());
    }
}
