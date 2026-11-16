//! FILE-01 persistence: the SQLite index store (via `rusqlite`).
//!
//! One row per indexed file/folder so the UI (over the named pipe,
//! FILE-01 protocol) can answer name/extension queries without
//! touching the volume, and the keep-removed-volumes cache (FILE-10)
//! survives reboots.

use rusqlite::{Connection, Error as SqliteError};

use crate::entry::{FileEntry, IndexSnapshot};
use crate::usn::{UsnRecord, USN_REASON_CLOSE_DELETE};

/// The persistent file index.
pub struct IndexStore {
    conn: Connection,
}

impl IndexStore {
    /// Opens (creating) the index at `path`.
    pub fn open(path: &std::path::Path) -> Result<Self, SqliteError> {
        let conn = Connection::open(path)?;
        Self::init(&conn)?;
        Ok(Self { conn })
    }

    /// In-memory store (tests, lab fixtures).
    pub fn open_in_memory() -> Result<Self, SqliteError> {
        let conn = Connection::open_in_memory()?;
        Self::init(&conn)?;
        Ok(Self { conn })
    }

    fn init(conn: &Connection) -> Result<(), SqliteError> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS files (
                 path TEXT PRIMARY KEY,
                 file_name TEXT NOT NULL,
                 parent_path TEXT NOT NULL,
                 is_dir INTEGER NOT NULL,
                 size_bytes INTEGER NOT NULL,
                 modified_unix INTEGER NOT NULL,
                 accessed_unix INTEGER NOT NULL,
                 frn INTEGER NOT NULL,
                 parent_frn INTEGER NOT NULL,
                 volume TEXT NOT NULL,
                 extension TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_files_name ON files(file_name);
             CREATE INDEX IF NOT EXISTS idx_files_ext ON files(extension);
             CREATE INDEX IF NOT EXISTS idx_files_volume ON files(volume);
             CREATE TABLE IF NOT EXISTS removed_volumes (
                 volume TEXT PRIMARY KEY,
                 removed_at_unix INTEGER NOT NULL,
                 entry_count INTEGER NOT NULL
             );",
        )?;
        Ok(())
    }

    /// Upserts one entry.
    pub fn upsert(&mut self, entry: &FileEntry) -> Result<(), SqliteError> {
        self.conn.execute(
            "INSERT INTO files (path, file_name, parent_path, is_dir, size_bytes, modified_unix, accessed_unix, frn, parent_frn, volume, extension)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(path) DO UPDATE SET
                 file_name = excluded.file_name,
                 parent_path = excluded.parent_path,
                 is_dir = excluded.is_dir,
                 size_bytes = excluded.size_bytes,
                 modified_unix = excluded.modified_unix,
                 accessed_unix = excluded.accessed_unix,
                 frn = excluded.frn,
                 parent_frn = excluded.parent_frn,
                 volume = excluded.volume,
                 extension = excluded.extension",
            rusqlite::params![
                entry.path_string(),
                entry.file_name(),
                entry.parent_dir(),
                i64::from(entry.is_dir()),
                entry.size_bytes as i64,
                entry.modified_unix,
                entry.accessed_unix,
                entry.frn as i64,
                entry.parent_frn as i64,
                entry.volume,
                entry.extension(),
            ],
        )?;
        Ok(())
    }

    /// Upserts a whole snapshot in one transaction.
    pub fn upsert_snapshot(&mut self, snapshot: &IndexSnapshot) -> Result<(), SqliteError> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO files (path, file_name, parent_path, is_dir, size_bytes, modified_unix, accessed_unix, frn, parent_frn, volume, extension)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(path) DO UPDATE SET
                     file_name = excluded.file_name,
                     parent_path = excluded.parent_path,
                     is_dir = excluded.is_dir,
                     size_bytes = excluded.size_bytes,
                     modified_unix = excluded.modified_unix,
                     accessed_unix = excluded.accessed_unix,
                     frn = excluded.frn,
                     parent_frn = excluded.parent_frn,
                     volume = excluded.volume,
                     extension = excluded.extension",
            )?;
            for entry in &snapshot.entries {
                stmt.execute(rusqlite::params![
                    entry.path_string(),
                    entry.file_name(),
                    entry.parent_dir(),
                    i64::from(entry.is_dir()),
                    entry.size_bytes as i64,
                    entry.modified_unix,
                    entry.accessed_unix,
                    entry.frn as i64,
                    entry.parent_frn as i64,
                    entry.volume,
                    entry.extension(),
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Applies USN journal records for `volume`: creates/renames
    /// upsert, deletes remove. Paths are resolved through the FRN
    /// parent chain (`crate::usn::resolve_path`).
    pub fn apply_usn_records(
        &mut self,
        records: &[UsnRecord],
        volume: &str,
    ) -> Result<usize, SqliteError> {
        use std::collections::HashMap;
        let by_frn: HashMap<u64, UsnRecord> = crate::usn::index_by_frn(records);
        // Seed the map with the known root so `\Users\...` resolves.
        let mut changed = 0usize;
        let volume_prefix = volume.trim_end_matches(':');
        for record in records {
            if record.reason & USN_REASON_CLOSE_DELETE != 0 {
                if let Some(path) = crate::usn::resolve_path(record.frn, &by_frn) {
                    let full = format!("{volume_prefix}:{path}");
                    let deleted = self.conn.execute(
                        "DELETE FROM files WHERE path = ?1 COLLATE NOCASE",
                        rusqlite::params![full],
                    )?;
                    changed += deleted;
                }
                continue;
            }
            if let Some(relative) = crate::usn::resolve_path(record.frn, &by_frn) {
                let full = format!("{volume_prefix}:{relative}");
                let entry = FileEntry::with_times(
                    std::path::Path::new(&full),
                    if record.is_dir() {
                        crate::entry::EntryKind::Folder
                    } else {
                        crate::entry::EntryKind::File
                    },
                    0,
                    record.timestamp_unix(),
                    0,
                    record.frn,
                    record.parent_frn,
                    volume.to_owned(),
                );
                self.upsert(&entry)?;
                changed += 1;
            }
        }
        Ok(changed)
    }

    /// Entry at an exact path, if indexed.
    pub fn get_by_path(&self, path: &str) -> Result<Option<FileEntry>, SqliteError> {
        let mut stmt = self.conn.prepare(
            "SELECT path, file_name, is_dir, size_bytes, modified_unix, accessed_unix, frn, parent_frn, volume
             FROM files WHERE path = ?1 COLLATE NOCASE LIMIT 1",
        )?;
        let row = stmt.query_row(rusqlite::params![path], |row| {
            let path_string: String = row.get(0)?;
            Ok(FileEntry::with_times(
                std::path::Path::new(&path_string),
                if row.get::<_, i64>(2)? != 0 {
                    crate::entry::EntryKind::Folder
                } else {
                    crate::entry::EntryKind::File
                },
                row.get::<_, i64>(3)? as u64,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, u64>(6).unwrap_or(0),
                row.get::<_, u64>(7).unwrap_or(0),
                row.get::<_, String>(8).unwrap_or_default(),
            ))
        });
        match row {
            Ok(entry) => Ok(Some(entry)),
            Err(SqliteError::QueryReturnedNoRows) => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Files whose name starts with `prefix` (case-insensitive).
    pub fn query_by_name_prefix(
        &self,
        prefix: &str,
        limit: usize,
    ) -> Result<Vec<FileEntry>, SqliteError> {
        self.query_files(
            "SELECT path, file_name, is_dir, size_bytes, modified_unix, accessed_unix, frn, parent_frn, volume
             FROM files WHERE file_name LIKE ?1 ESCAPE '\\' ORDER BY file_name LIMIT ?2",
            rusqlite::params![format!("{}%", escape_like(prefix)), limit as i64],
        )
    }

    /// Files with extension `ext` (no dot, case-insensitive).
    pub fn query_by_extension(
        &self,
        ext: &str,
        limit: usize,
    ) -> Result<Vec<FileEntry>, SqliteError> {
        self.query_files(
            "SELECT path, file_name, is_dir, size_bytes, modified_unix, accessed_unix, frn, parent_frn, volume
             FROM files WHERE extension = ?1 COLLATE NOCASE ORDER BY file_name LIMIT ?2",
            rusqlite::params![ext.trim_start_matches('.'), limit as i64],
        )
    }

    /// All entries for `volume` (or every volume when `volume` is empty).
    pub fn query_volume(&self, volume: &str, limit: usize) -> Result<Vec<FileEntry>, SqliteError> {
        if volume.is_empty() {
            self.query_files(
                "SELECT path, file_name, is_dir, size_bytes, modified_unix, accessed_unix, frn, parent_frn, volume
                 FROM files ORDER BY path LIMIT ?1",
                rusqlite::params![limit as i64],
            )
        } else {
            self.query_files(
                "SELECT path, file_name, is_dir, size_bytes, modified_unix, accessed_unix, frn, parent_frn, volume
                 FROM files WHERE volume = ?1 COLLATE NOCASE ORDER BY path LIMIT ?2",
                rusqlite::params![volume, limit as i64],
            )
        }
    }

    fn query_files(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<FileEntry>, SqliteError> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params, |row| {
            let path_string: String = row.get(0)?;
            Ok(FileEntry::with_times(
                std::path::Path::new(&path_string),
                if row.get::<_, i64>(2)? != 0 {
                    crate::entry::EntryKind::Folder
                } else {
                    crate::entry::EntryKind::File
                },
                row.get::<_, i64>(3)? as u64,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, u64>(6).unwrap_or(0),
                row.get::<_, u64>(7).unwrap_or(0),
                row.get::<_, String>(8).unwrap_or_default(),
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Total indexed entries.
    pub fn count(&self) -> Result<i64, SqliteError> {
        self.conn
            .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
    }

    /// Removes every entry for `volume` except when the FILE-10
    /// keep-removed-volumes cache is on (then the removal is recorded).
    pub fn remove_volume(&mut self, volume: &str, keep: bool) -> Result<usize, SqliteError> {
        if keep {
            let count: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM files WHERE volume = ?1 COLLATE NOCASE",
                    rusqlite::params![volume],
                    |row| row.get(0),
                )
                .unwrap_or(0);
            self.conn.execute(
                "INSERT INTO removed_volumes (volume, removed_at_unix, entry_count)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(volume) DO UPDATE SET removed_at_unix = excluded.removed_at_unix, entry_count = excluded.entry_count",
                rusqlite::params![volume, crate::lab_now(), count],
            )?;
            Ok(0)
        } else {
            let deleted = self.conn.execute(
                "DELETE FROM files WHERE volume = ?1 COLLATE NOCASE",
                rusqlite::params![volume],
            )?;
            self.conn.execute(
                "DELETE FROM removed_volumes WHERE volume = ?1 COLLATE NOCASE",
                rusqlite::params![volume],
            )?;
            Ok(deleted)
        }
    }

    /// Removed volumes kept in the cache (FILE-10).
    pub fn removed_volumes(&self) -> Result<Vec<(String, i64, i64)>, SqliteError> {
        let mut stmt = self.conn.prepare(
            "SELECT volume, removed_at_unix, entry_count FROM removed_volumes ORDER BY volume",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

fn escape_like(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn snapshot() -> IndexSnapshot {
        IndexSnapshot::new(
            vec![
                FileEntry::new(
                    Path::new(r"C:\Users\dev\Documents\invoice-2025-01.pdf"),
                    crate::entry::EntryKind::File,
                    48_211,
                ),
                FileEntry::new(
                    Path::new(r"C:\Users\dev\Documents\notes.md"),
                    crate::entry::EntryKind::File,
                    1_204,
                ),
                FileEntry::new(
                    Path::new(r"C:\Users\dev\Documents"),
                    crate::entry::EntryKind::Folder,
                    0,
                ),
                FileEntry::new(
                    Path::new(r"D:\Projects\zug\a.txt"),
                    crate::entry::EntryKind::File,
                    10,
                ),
            ],
            "C:",
        )
    }

    #[test]
    fn upsert_and_query_round_trip() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        store.upsert_snapshot(&snapshot()).expect("upsert");
        assert_eq!(store.count().expect("count"), 4);
        let hit = store
            .get_by_path(r"c:\users\dev\documents\invoice-2025-01.PDF")
            .expect("lookup")
            .expect("stored");
        assert_eq!(hit.size_bytes, 48_211);
        assert_eq!(hit.extension(), "pdf");
        assert!(store.get_by_path(r"C:\missing").expect("lookup").is_none());
    }

    #[test]
    fn prefix_and_extension_queries() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        store.upsert_snapshot(&snapshot()).expect("upsert");
        let prefix = store.query_by_name_prefix("invoice", 10).expect("prefix");
        assert_eq!(prefix.len(), 1);
        assert_eq!(prefix[0].file_name(), "invoice-2025-01.pdf");
        let pdfs = store.query_by_extension("pdf", 10).expect("ext");
        assert_eq!(pdfs.len(), 1);
        let all_c = store.query_volume("C:", 10).expect("vol");
        assert_eq!(all_c.len(), 3);
    }

    #[test]
    fn upsert_updates_in_place() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        let mut entry = FileEntry::new(Path::new(r"C:\A\a.txt"), crate::entry::EntryKind::File, 1);
        store.upsert(&entry).expect("first");
        entry.size_bytes = 99;
        store.upsert(&entry).expect("second");
        assert_eq!(store.count().expect("count"), 1);
        assert_eq!(
            store
                .get_by_path(r"C:\A\a.txt")
                .expect("get")
                .expect("x")
                .size_bytes,
            99
        );
    }
}
