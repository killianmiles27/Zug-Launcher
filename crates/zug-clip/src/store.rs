//! SQLite storage for clipboard items (WAL mode, `rusqlite`).
//!
//! Two tables: `clipboard_items` holds one row per copy event (hash is
//! `UNIQUE`, which *is* the dedupe), and `clipboard_formats` holds one
//! row per kept format blob. Inserts run in a transaction; a hash that
//! is already present returns [`InsertOutcome::Duplicate`] and writes
//! nothing.
//!
//! Encrypted storage (CLIP-03) is per-store: [`ClipboardStore::set_encryption`]
//! toggles DPAPI (dry-run test transform in tests/lab) on every blob
//! written after the call. The `data` column then holds ciphertext; old
//! rows stay readable because decryption is attempted only when the
//! current mode expects ciphertext — mixed stores are out of scope.
//! Foreign keys are ON so [`ClipboardStore::prune_older_than`] cascades
//! into `clipboard_formats`.

use crate::crypto::{protect_bytes, unprotect_bytes};
use crate::error::ClipError;
use crate::item::{ClipboardItem, FormatBlob};
use crate::kind::ItemKind;
use rusqlite::{params, Connection};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS clipboard_items (
    id TEXT PRIMARY KEY,
    hash TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL,
    source_app TEXT NOT NULL,
    captured_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_clipboard_items_captured
    ON clipboard_items(captured_at_ms DESC, id ASC);
CREATE TABLE IF NOT EXISTS clipboard_formats (
    item_id TEXT NOT NULL REFERENCES clipboard_items(id) ON DELETE CASCADE,
    format TEXT NOT NULL,
    data BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_clipboard_formats_item
    ON clipboard_formats(item_id, format);
";

/// What one [`ClipboardStore::insert`] call did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InsertOutcome {
    /// The item was stored.
    Inserted,
    /// An item with the same content hash already exists; nothing written.
    Duplicate,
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
                protect_bytes(&blob.data)?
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
            "SELECT hash, kind, source_app, captured_at_ms FROM clipboard_items WHERE id = ?1",
        )?;
        let row = stmt
            .query_row([id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })
            .ok();
        let Some((hash, kind, source_app, captured_at_ms)) = row else {
            return Ok(None);
        };
        Ok(Some(ClipboardItem {
            id: id.to_owned(),
            hash,
            kind: ItemKind::from_db_str(&kind),
            formats: self.formats_for(id)?,
            source_app,
            captured_at_ms,
        }))
    }

    /// Most recent items first, at most `limit`.
    pub fn list_recent(&self, limit: usize) -> Result<Vec<ClipboardItem>, ClipError> {
        let ids: Vec<(String, String, String, String, i64)> = {
            let mut stmt = self.conn.prepare(
                "SELECT id, hash, kind, source_app, captured_at_ms
                 FROM clipboard_items ORDER BY captured_at_ms DESC, id ASC LIMIT ?1",
            )?;
            let rows = stmt.query_map([limit as i64], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let mut items = Vec::with_capacity(ids.len());
        for (id, hash, kind, source_app, captured_at_ms) in ids {
            items.push(ClipboardItem {
                id: id.clone(),
                hash,
                kind: ItemKind::from_db_str(&kind),
                formats: self.formats_for(&id)?,
                source_app,
                captured_at_ms,
            });
        }
        Ok(items)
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
    pub fn prune_older_than(&mut self, cutoff_ms: i64) -> Result<usize, ClipError> {
        let deleted = self.conn.execute(
            "DELETE FROM clipboard_items WHERE captured_at_ms < ?1",
            [cutoff_ms],
        )?;
        Ok(deleted)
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
            let data = if self.encrypt_blobs {
                unprotect_bytes(&blob.data)?
            } else {
                blob.data.clone()
            };
            formats.push(FormatBlob::new(blob.format, data));
        }
        Ok(formats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{build_item, FormatBlob, FORMAT_HTML, FORMAT_UNICODE_TEXT};

    fn text_blob(text: &str) -> FormatBlob {
        FormatBlob::new(
            FORMAT_UNICODE_TEXT,
            text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        )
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
            !raw.windows(plain_bytes.len())
                .any(|window| window == plain_bytes),
            "plaintext must not appear inside the encrypted blob"
        );
        let raw_formats = store.formats_for(&item.id).expect("formats");
        assert_eq!(raw_formats[0].data, plain_bytes);

        // Toggling encryption off does not decrypt what was written.
        store.set_encryption(false);
        assert!(!store.encryption_enabled());

        if !prior_env {
            std::env::remove_var("ZUG_DRY_RUN");
        }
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
}
