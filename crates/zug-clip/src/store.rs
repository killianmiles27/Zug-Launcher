//! SQLite storage for clipboard items (WAL mode, `rusqlite`).
//!
//! Two tables: `clipboard_items` holds one row per copy event (hash is
//! `UNIQUE`, which *is* the dedupe), and `clipboard_formats` holds one
//! row per kept format blob. Inserts run in a transaction; a hash that
//! is already present returns [`InsertOutcome::Duplicate`] and writes
//! nothing.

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
}

impl ClipboardStore {
    /// Open (creating if needed) the store at `path`, in WAL mode.
    pub fn open(path: &std::path::Path) -> Result<Self, ClipError> {
        let conn = Connection::open(path)?;
        Self::init(&conn)?;
        Ok(Self { conn })
    }

    /// Ephemeral store for tests and dry-run flows.
    pub fn in_memory() -> Result<Self, ClipError> {
        let conn = Connection::open_in_memory()?;
        Self::init(&conn)?;
        Ok(Self { conn })
    }

    fn init(conn: &Connection) -> Result<(), ClipError> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch(SCHEMA)?;
        Ok(())
    }

    /// Store `item`, deduping on its content hash. A duplicate inserts
    /// nothing and keeps the original row (original timestamp wins).
    pub fn insert(&mut self, item: &ClipboardItem) -> Result<InsertOutcome, ClipError> {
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
        for blob in &item.formats {
            tx.execute(
                "INSERT INTO clipboard_formats (item_id, format, data) VALUES (?1, ?2, ?3)",
                params![item.id, blob.format, blob.data],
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
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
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
}
