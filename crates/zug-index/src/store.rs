//! FILE-01 persistence: the SQLite index store (via `rusqlite`).
//!
//! One row per indexed file/folder so the UI (over the named pipe,
//! FILE-01 protocol) can answer name/extension queries without
//! touching the volume, and the keep-removed-volumes cache (FILE-10)
//! survives reboots.

use rusqlite::{Connection, Error as SqliteError};

use crate::entry::{FileEntry, IndexSnapshot};
use crate::usn::UsnRecord;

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
             CREATE INDEX IF NOT EXISTS idx_files_frn ON files(frn);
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
    /// parent chain within the batch first, then via the existing
    /// SQLite FRN index for parents from earlier batches (so
    /// incremental nested updates resolve, order-independently).
    /// Rows are keyed by FRN (volume-scoped): a rename deletes the
    /// stale old-path row for the same FRN on the same volume before
    /// upserting, and a directory rename cascades to descendants in
    /// the same transaction. Returns `Err` when any record cannot be
    /// resolved (see [`apply_usn_records_detailed`] for the count).
    pub fn apply_usn_records(
        &mut self,
        records: &[UsnRecord],
        volume: &str,
    ) -> Result<usize, SqliteError> {
        let (changed, unresolved) = self.apply_usn_records_detailed(records, volume)?;
        if unresolved > 0 {
            return Err(SqliteError::InvalidParameterName(format!(
                "unresolved USN records: {unresolved}"
            )));
        }
        Ok(changed)
    }

    /// Detailed apply: returns `(changed, unresolved)` where
    /// `unresolved` counts records whose parent chain could not be
    /// resolved from batch + DB. Resolved records are committed;
    /// unresolved are never silently dropped (caller sees the count).
    pub fn apply_usn_records_detailed(
        &mut self,
        records: &[UsnRecord],
        volume: &str,
    ) -> Result<(usize, usize), SqliteError> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let inner = self.apply_in_transaction(records, volume);
        match inner {
            Ok(outcome) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(outcome)
            }
            Err(err) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(err)
            }
        }
    }

    /// Transaction body for [`apply_usn_records_detailed`].
    fn apply_in_transaction(
        &mut self,
        records: &[UsnRecord],
        volume: &str,
    ) -> Result<(usize, usize), SqliteError> {
        use std::collections::HashMap;
        let volume_prefix = volume.trim_end_matches(':');
        // Existing FRN -> full path for this volume (parent resolution
        // for incremental chains; refreshed as new rows are written).
        let mut db_path: HashMap<u64, String> = HashMap::new();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT frn, path FROM files WHERE volume = ?1 COLLATE NOCASE")?;
            let rows = stmt.query_map(rusqlite::params![volume], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (frn, path) = row?;
                db_path.insert(crate::usn::normalize_frn(frn as u64), path);
            }
        }
        // Fixed-point resolution: chains spanning batch + DB resolve
        // regardless of parent/child order in the batch.
        let resolved = Self::resolve_fixed_point(records, &db_path, volume_prefix);
        let creates: Vec<&UsnRecord> = records
            .iter()
            .filter(|r| !r.is_delete() && crate::usn::normalize_frn(r.frn) != crate::usn::ROOT_FRN)
            .collect();
        let unresolved = creates.len() - resolved.len();
        let mut changed = 0usize;
        // Deletes first (FRN + volume scoped, then path fallback).
        for record in records.iter().filter(|r| r.is_delete()) {
            let key = crate::usn::normalize_frn(record.frn);
            let mut deleted = 0usize;
            if key != 0 {
                deleted += self.conn.execute(
                    "DELETE FROM files WHERE frn = ?1 AND volume = ?2 COLLATE NOCASE",
                    rusqlite::params![key as i64, volume],
                )?;
                db_path.remove(&key);
            }
            let full = resolved
                .get(&key)
                .cloned()
                .or_else(|| db_path.get(&key).cloned());
            if let Some(full) = full {
                deleted += self.conn.execute(
                    "DELETE FROM files WHERE path = ?1 COLLATE NOCASE",
                    rusqlite::params![full],
                )?;
            }
            changed += deleted;
        }
        // Upserts in original batch order (resolved only).
        for record in records.iter().filter(|r| !r.is_delete()) {
            let key = crate::usn::normalize_frn(record.frn);
            let Some(full) = resolved.get(&key).cloned() else {
                continue;
            };
            // Prior path for this FRN on this volume (rename detection).
            let old_path: Option<String> = if key != 0 {
                self.conn
                    .query_row(
                        "SELECT path FROM files WHERE frn = ?1 AND volume = ?2 COLLATE NOCASE LIMIT 1",
                        rusqlite::params![key as i64, volume],
                        |row| row.get(0),
                    )
                    .ok()
            } else {
                None
            };
            // Keyed by FRN (volume-scoped): drop stale rows for this FRN
            // whose path is no longer current (rename ghost).
            if key != 0 {
                self.conn.execute(
                    "DELETE FROM files WHERE frn = ?1 AND volume = ?2 COLLATE NOCASE AND path != ?3 COLLATE NOCASE",
                    rusqlite::params![key as i64, volume, full],
                )?;
            }
            // Directory rename: cascade-update descendants in the same
            // transaction before upserting the directory itself.
            if record.is_dir() {
                if let Some(old) = old_path.as_deref() {
                    if !old.eq_ignore_ascii_case(&full) {
                        Self::cascade_rename(&self.conn, volume, old, &full)?;
                        Self::rewrite_db_prefix(&mut db_path, old, &full);
                    }
                }
            }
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
            db_path.insert(key, full);
            changed += 1;
        }
        Ok((changed, unresolved))
    }

    /// Fixed-point parent resolution over batch records + DB. Returns
    /// `frn -> full path` for every non-delete record that resolves.
    /// Order-independent: parents may appear after children in the batch.
    fn resolve_fixed_point(
        records: &[UsnRecord],
        db_path: &std::collections::HashMap<u64, String>,
        volume_prefix: &str,
    ) -> std::collections::HashMap<u64, String> {
        let mut resolved: std::collections::HashMap<u64, String> = std::collections::HashMap::new();
        let creates: Vec<&UsnRecord> = records
            .iter()
            .filter(|r| !r.is_delete() && crate::usn::normalize_frn(r.frn) != crate::usn::ROOT_FRN)
            .collect();
        loop {
            let mut progress = false;
            for record in &creates {
                let key = crate::usn::normalize_frn(record.frn);
                if resolved.contains_key(&key) {
                    continue;
                }
                let parent_key = crate::usn::normalize_frn(record.parent_frn);
                let parent_full = if parent_key == crate::usn::ROOT_FRN {
                    Some(format!("{volume_prefix}:\\"))
                } else if let Some(parent) = resolved.get(&parent_key) {
                    Some(parent.clone())
                } else {
                    db_path.get(&parent_key).cloned()
                };
                let Some(parent_full) = parent_full else {
                    continue;
                };
                let full = if parent_full.ends_with('\\') {
                    format!("{parent_full}{}", record.file_name)
                } else {
                    format!("{parent_full}\\{}", record.file_name)
                };
                resolved.insert(key, full);
                progress = true;
            }
            if !progress {
                break;
            }
        }
        resolved
    }

    /// Prefix-rewrites descendant rows of a renamed directory
    /// (`old` -> `new`, both full paths) inside the current transaction.
    fn cascade_rename(
        conn: &rusqlite::Connection,
        volume: &str,
        old: &str,
        new: &str,
    ) -> Result<usize, SqliteError> {
        let old_prefix = format!("{old}\\");
        let new_prefix = format!("{new}\\");
        let old_len = old_prefix.len() as i64;
        // path column: rows strictly under the old dir.
        let mut updated = conn.execute(
            "UPDATE files SET path = ?1 || substr(path, ?2 + 1)
             WHERE volume = ?3 COLLATE NOCASE AND substr(path, 1, ?2) = ?4 COLLATE NOCASE",
            rusqlite::params![new_prefix, old_len, volume, old_prefix],
        )?;
        // parent_path column: the old dir itself and its descendants.
        updated += conn.execute(
            "UPDATE files SET parent_path = ?1
             WHERE volume = ?2 COLLATE NOCASE
               AND (parent_path = ?3 COLLATE NOCASE
                    OR substr(parent_path, 1, ?4) = ?5 COLLATE NOCASE)",
            rusqlite::params![new, volume, old, old_len, old_prefix],
        )?;
        Ok(updated)
    }

    /// Rewrites `db_path` entries under `old` to `new` after a cascade.
    fn rewrite_db_prefix(
        db_path: &mut std::collections::HashMap<u64, String>,
        old: &str,
        new: &str,
    ) {
        let old_prefix = format!("{old}\\");
        let new_prefix = format!("{new}\\");
        for path in db_path.values_mut() {
            if path.len() >= old_prefix.len()
                && path[..old_prefix.len()].eq_ignore_ascii_case(&old_prefix)
            {
                // Preserve original case for the suffix.
                let suffix = path[old_prefix.len()..].to_owned();
                *path = format!("{new_prefix}{suffix}");
            }
        }
    }

    /// Entry at an exact path, if indexed.
    pub fn get_by_path(&self, path: &str) -> Result<Option<FileEntry>, SqliteError> {
        let mut stmt = self.conn.prepare(
            "SELECT path, file_name, is_dir, size_bytes, modified_unix, accessed_unix, frn, parent_frn, volume
             FROM files WHERE path = ?1 COLLATE NOCASE LIMIT 1",
        )?;
        let row = stmt.query_row(rusqlite::params![path], |row| {
            let path_string: String = row.get(0)?;
            let volume: String = row.get(8)?;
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
                row.get::<_, i64>(6)? as u64,
                row.get::<_, i64>(7)? as u64,
                volume,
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
            let volume: String = row.get(8)?;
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
                row.get::<_, i64>(6)? as u64,
                row.get::<_, i64>(7)? as u64,
                volume,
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
            let count: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM files WHERE volume = ?1 COLLATE NOCASE",
                rusqlite::params![volume],
                |row| row.get(0),
            )?;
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

    fn usn_record(
        frn: u64,
        parent_frn: u64,
        reason: u32,
        file_name: &str,
        is_dir: bool,
    ) -> UsnRecord {
        UsnRecord {
            record_length: 80,
            major_version: 2,
            frn,
            parent_frn,
            usn: 1,
            timestamp_filetime: crate::usn::unix_to_filetime(crate::lab_now()),
            reason,
            source_info: 0,
            file_attributes: if is_dir {
                crate::usn::FILE_ATTRIBUTE_DIRECTORY
            } else {
                0x20
            },
            file_name: file_name.to_owned(),
        }
    }

    #[test]
    fn incremental_nested_resolves_via_db_parent() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        // Seed the parent folder via a full batch.
        let seed = vec![usn_record(
            200,
            crate::usn::ROOT_FRN,
            crate::usn::USN_REASON_FILE_CREATE,
            "Documents",
            true,
        )];
        store.apply_usn_records(&seed, "C:").expect("seed");
        assert!(store
            .get_by_path(r"C:\Documents")
            .expect("lookup")
            .is_some());
        // Incremental batch contains ONLY the child (parent not in batch).
        let child = vec![usn_record(
            203,
            200,
            crate::usn::USN_REASON_FILE_CREATE,
            "invoice-2025-01.pdf",
            false,
        )];
        let changed = store.apply_usn_records(&child, "C:").expect("incremental");
        assert_eq!(changed, 1);
        let hit = store
            .get_by_path(r"C:\Documents\invoice-2025-01.pdf")
            .expect("lookup")
            .expect("child resolved via DB parent");
        assert_eq!(hit.frn, 203);
    }

    #[test]
    fn incremental_rename_removes_ghost() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        let seed = vec![usn_record(
            300,
            crate::usn::ROOT_FRN,
            crate::usn::USN_REASON_FILE_CREATE,
            "old.txt",
            false,
        )];
        store.apply_usn_records(&seed, "C:").expect("seed");
        assert_eq!(store.count().expect("count"), 1);
        // Rename: same FRN, new name in an incremental batch.
        let rename = vec![usn_record(
            300,
            crate::usn::ROOT_FRN,
            crate::usn::USN_REASON_RENAME_NEW_NAME,
            "new.txt",
            false,
        )];
        store.apply_usn_records(&rename, "C:").expect("rename");
        assert_eq!(store.count().expect("count"), 1);
        assert!(store.get_by_path(r"C:\old.txt").expect("lookup").is_none());
        assert!(store.get_by_path(r"C:\new.txt").expect("lookup").is_some());
        // Delete by FRN removes the renamed row.
        let delete = vec![usn_record(
            300,
            crate::usn::ROOT_FRN,
            crate::usn::USN_REASON_FILE_DELETE,
            "new.txt",
            false,
        )];
        store.apply_usn_records(&delete, "C:").expect("delete");
        assert_eq!(store.count().expect("count"), 0);
    }

    #[test]
    fn rename_is_volume_scoped_same_frn_on_two_volumes() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        // Same FRN, different volumes (mirrors two NTFS volumes whose
        // low-48 record numbers collide).
        store
            .apply_usn_records(
                &[usn_record(
                    300,
                    crate::usn::ROOT_FRN,
                    crate::usn::USN_REASON_FILE_CREATE,
                    "old.txt",
                    false,
                )],
                "C:",
            )
            .expect("c seed");
        store
            .apply_usn_records(
                &[usn_record(
                    300,
                    crate::usn::ROOT_FRN,
                    crate::usn::USN_REASON_FILE_CREATE,
                    "keep.txt",
                    false,
                )],
                "D:",
            )
            .expect("d seed");
        assert_eq!(store.count().expect("count"), 2);
        // Rename the C: copy; the D: copy must survive.
        store
            .apply_usn_records(
                &[usn_record(
                    300,
                    crate::usn::ROOT_FRN,
                    crate::usn::USN_REASON_RENAME_NEW_NAME,
                    "new.txt",
                    false,
                )],
                "C:",
            )
            .expect("rename");
        assert_eq!(store.count().expect("count"), 2);
        assert!(store.get_by_path(r"C:\old.txt").expect("lookup").is_none());
        assert!(store.get_by_path(r"C:\new.txt").expect("lookup").is_some());
        assert!(store.get_by_path(r"D:\keep.txt").expect("lookup").is_some());
    }

    #[test]
    fn directory_rename_cascades_to_descendants() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        // Seed a directory + child + grandchild via batch chain.
        let seed = vec![
            usn_record(
                200,
                crate::usn::ROOT_FRN,
                crate::usn::USN_REASON_FILE_CREATE,
                "Docs",
                true,
            ),
            usn_record(201, 200, crate::usn::USN_REASON_FILE_CREATE, "Sub", true),
            usn_record(202, 201, crate::usn::USN_REASON_FILE_CREATE, "n.txt", false),
        ];
        store.apply_usn_records(&seed, "C:").expect("seed");
        assert_eq!(store.count().expect("count"), 3);
        // Rename the top directory (incremental batch).
        let rename = vec![usn_record(
            200,
            crate::usn::ROOT_FRN,
            crate::usn::USN_REASON_RENAME_NEW_NAME,
            "Renamed",
            true,
        )];
        store.apply_usn_records(&rename, "C:").expect("rename");
        assert_eq!(store.count().expect("count"), 3);
        assert!(store.get_by_path(r"C:\Docs").expect("lookup").is_none());
        assert!(store.get_by_path(r"C:\Renamed").expect("lookup").is_some());
        let child = store
            .get_by_path(r"C:\Renamed\Sub")
            .expect("lookup")
            .expect("child cascaded");
        assert_eq!(child.parent_dir(), r"C:\Renamed");
        let grandchild = store
            .get_by_path(r"C:\Renamed\Sub\n.txt")
            .expect("lookup")
            .expect("grandchild cascaded");
        assert_eq!(grandchild.parent_dir(), r"C:\Renamed\Sub");
    }

    #[test]
    fn resolution_is_order_independent_across_batch_and_db() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        // Existing DB directory.
        let seed = vec![usn_record(
            100,
            crate::usn::ROOT_FRN,
            crate::usn::USN_REASON_FILE_CREATE,
            "Base",
            true,
        )];
        store.apply_usn_records(&seed, "C:").expect("seed");
        // Child appears BEFORE its parent in the batch; the parent's
        // own parent is the existing DB directory. Both must resolve.
        let batch = vec![
            usn_record(
                102,
                101,
                crate::usn::USN_REASON_FILE_CREATE,
                "leaf.txt",
                false,
            ),
            usn_record(101, 100, crate::usn::USN_REASON_FILE_CREATE, "Mid", true),
        ];
        let (changed, unresolved) = store
            .apply_usn_records_detailed(&batch, "C:")
            .expect("apply");
        assert_eq!((changed, unresolved), (2, 0));
        assert!(store
            .get_by_path(r"C:\Base\Mid\leaf.txt")
            .expect("lookup")
            .is_some());
        // An orphan under no known parent is counted, not dropped.
        let orphan = vec![usn_record(
            900,
            9999,
            crate::usn::USN_REASON_FILE_CREATE,
            "orphan.txt",
            false,
        )];
        let (changed, unresolved) = store
            .apply_usn_records_detailed(&orphan, "C:")
            .expect("orphan apply");
        assert_eq!((changed, unresolved), (0, 1));
        assert!(
            store.apply_usn_records(&orphan, "C:").is_err(),
            "wrapper surfaces unresolved as Err"
        );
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
