//! FILE-01 persistence: the SQLite index store (via `rusqlite`).
//!
//! One row per indexed file/folder so the UI (over the named pipe,
//! FILE-01 protocol) can answer name/extension queries without
//! touching the volume, and the keep-removed-volumes cache (FILE-10)
//! survives reboots.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::{Connection, Error as SqliteError, TransactionBehavior};

use crate::entry::{FileEntry, IndexSnapshot};
use crate::usn::UsnRecord;

/// The persistent file index.
pub struct IndexStore {
    conn: Connection,
    /// Cached `COUNT(*)`, refreshed on open and after every bulk write. The
    /// pipe answers one query per keystroke, so it must never pay for a full
    /// table count (FILE-01).
    indexed_count: AtomicU64,
}

impl IndexStore {
    /// Opens (creating) the index at `path`.
    pub fn open(path: &std::path::Path) -> Result<Self, SqliteError> {
        let conn = Connection::open(path)?;
        Self::from_connection(conn)
    }

    /// In-memory store (tests, lab fixtures).
    pub fn open_in_memory() -> Result<Self, SqliteError> {
        let conn = Connection::open_in_memory()?;
        Self::from_connection(conn)
    }

    /// Initializes a store on an open connection and primes the cached count.
    fn from_connection(conn: Connection) -> Result<Self, SqliteError> {
        Self::init(&conn)?;
        let store = Self {
            conn,
            indexed_count: AtomicU64::new(0),
        };
        store.refresh_indexed_count()?;
        Ok(store)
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
             -- NOCASE twin of idx_files_name: name-prefix queries compare
             -- `file_name COLLATE NOCASE` so this index answers them instead of
             -- scanning every row on each keystroke.
             CREATE INDEX IF NOT EXISTS idx_files_name_nocase ON files(file_name COLLATE NOCASE);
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
        let existed = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM files WHERE path = ?1)",
            rusqlite::params![entry.path_string()],
            |row| row.get::<_, i64>(0),
        )? != 0;
        Self::upsert_row(&self.conn, entry)?;
        if !existed {
            self.indexed_count.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    /// The USN-path upsert
    ///
    /// A USN record carries no size and no access time, so `0` here means
    /// "unknown", never "the file became empty". That is why a `0` never
    /// overwrites a known value: the shared [`Self::upsert_row`] used to zero
    /// a real MFT size (and accessed time) on every rename, breaking `size:`
    /// filters until the next full rebuild. The plain upsert keeps overwriting
    /// unconditionally because an MFT snapshot does know a 0-byte file.
    fn upsert_row_usn(conn: &Connection, entry: &FileEntry) -> Result<usize, SqliteError> {
        conn.execute(
            "INSERT INTO files (path, file_name, parent_path, is_dir, size_bytes, modified_unix, accessed_unix, frn, parent_frn, volume, extension)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(path) DO UPDATE SET
                 file_name = excluded.file_name,
                 parent_path = excluded.parent_path,
                 is_dir = excluded.is_dir,
                 size_bytes = CASE WHEN excluded.size_bytes = 0
                     THEN files.size_bytes ELSE excluded.size_bytes END,
                 modified_unix = excluded.modified_unix,
                 accessed_unix = CASE WHEN excluded.accessed_unix = 0
                     THEN files.accessed_unix ELSE excluded.accessed_unix END,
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
        )
    }

    /// The one upsert statement (shared by the single, snapshot and USN
    /// paths so their conflict semantics can never drift apart).
    fn upsert_row(conn: &Connection, entry: &FileEntry) -> Result<usize, SqliteError> {
        conn.execute(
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
        )
    }

    /// Upserts a whole snapshot in one transaction.
    pub fn upsert_snapshot(&mut self, snapshot: &IndexSnapshot) -> Result<(), SqliteError> {
        let tx = self.conn.transaction()?;
        {
            for entry in &snapshot.entries {
                Self::upsert_row(&tx, entry)?;
            }
        }
        tx.commit()?;
        self.refresh_indexed_count()?;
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
        // `BEGIN IMMEDIATE` + commit-on-success; the transaction rolls back
        // when dropped, so a panic or an `?` can never leave a half-applied
        // batch behind.
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let outcome = Self::apply_in_transaction(&tx, records, volume)?;
        tx.commit()?;
        self.refresh_indexed_count()?;
        Ok(outcome)
    }

    /// Replaces every row of `volume` with `records` in ONE transaction.
    ///
    /// This is the full-rebuild path (initial MFT scan, journal
    /// recreated/wrapped): the prune and the re-apply commit together, so a
    /// rebuild that fails half-way leaves the previous index intact instead
    /// of wiping the volume. Returns `(changed, unresolved)` like
    /// [`Self::apply_usn_records_detailed`].
    pub fn rebuild_volume(
        &mut self,
        volume: &str,
        records: &[UsnRecord],
    ) -> Result<(usize, usize), SqliteError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM files WHERE volume = ?1 COLLATE NOCASE",
            rusqlite::params![volume],
        )?;
        let outcome = Self::apply_in_transaction(&tx, records, volume)?;
        tx.commit()?;
        self.refresh_indexed_count()?;
        Ok(outcome)
    }

    /// Transaction body for [`Self::apply_usn_records_detailed`] and
    /// [`Self::rebuild_volume`]. Takes the connection (not `&self`) so both
    /// callers can run it inside their own rollback-on-drop transaction.
    fn apply_in_transaction(
        conn: &Connection,
        records: &[UsnRecord],
        volume: &str,
    ) -> Result<(usize, usize), SqliteError> {
        let volume_prefix = volume.trim_end_matches(':');
        // FRN -> full path, resolved per-FRN from the `idx_files_frn` index
        // and cached for the batch. The old code copied the *entire* volume
        // table into a HashMap on every ~1 s poll while holding the store
        // mutex the pipe loop needs to answer keystrokes.
        let mut db_path = ParentResolver::new(conn, volume);
        // Only the newest record per FRN decides its path: a create followed
        // by a rename in one poll must end at the new name (the old code
        // resolved the create first and then applied that stale path to the
        // rename record too). `RENAME_OLD_NAME` records only name what a row
        // is leaving, so they never take part in resolution.
        let targets = Self::resolution_targets(records);
        // Fixed-point resolution: chains spanning batch + DB resolve
        // regardless of parent/child order in the batch.
        let resolved = Self::resolve_fixed_point(&targets, &mut db_path, volume_prefix);
        // Counted over distinct FRNs: a batch holding two records for one FRN
        // (a rename pair) is fully resolved, not `2 - 1 = 1` unresolved.
        let unresolved = targets
            .iter()
            .filter(|record| !resolved.contains_key(&crate::usn::normalize_frn(record.frn)))
            .count();
        let mut changed = 0usize;
        // Reconcile the batch in USN order (stable sort, so equal USNs keep
        // batch order). Windows writes a create before the delete/recreate
        // that supersedes it, so replaying per-FRN events out of order used
        // to resurrect deleted files: "deletes first, then creates" made a
        // create-then-delete pair end up indexed.
        let mut order: Vec<usize> = (0..records.len()).collect();
        order.sort_by_key(|&index| records[index].usn);
        for index in order {
            let record = &records[index];
            let key = crate::usn::normalize_frn(record.frn);
            if record.is_delete() {
                // Deletes are FRN + volume scoped, then path fallback (a row
                // whose FRN changed still disappears by path).
                let prior_path = db_path.get(key);
                let mut deleted = 0usize;
                if key != 0 {
                    deleted += conn.execute(
                        "DELETE FROM files WHERE frn = ?1 AND volume = ?2 COLLATE NOCASE",
                        rusqlite::params![key as i64, volume],
                    )?;
                    db_path.forget(key);
                }
                if let Some(full) = prior_path {
                    deleted += conn.execute(
                        "DELETE FROM files WHERE path = ?1 COLLATE NOCASE",
                        rusqlite::params![full],
                    )?;
                }
                changed += deleted;
                continue;
            }
            // A rename-away (`RENAME_OLD_NAME`) carries the name the row is
            // leaving. The `RENAME_NEW_NAME` record for the same FRN follows
            // it and upserts the new name (dropping the ghost), so upserting
            // the old name would only resurrect it for one batch.
            if record.is_rename_old() && !record.is_create() {
                continue;
            }
            let Some(full) = resolved.get(&key).cloned() else {
                continue;
            };
            // Prior row for this FRN on this volume: its path drives rename
            // detection/cascade, and its size/accessed are carried into the
            // upsert. A USN record carries neither, so writing 0 here turned
            // every rename into a "0-byte file" until the next MFT rebuild.
            let prior: Option<(String, u64, i64)> = if key != 0 {
                conn.query_row(
                    "SELECT path, size_bytes, accessed_unix FROM files
                     WHERE frn = ?1 AND volume = ?2 COLLATE NOCASE LIMIT 1",
                    rusqlite::params![key as i64, volume],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
                            row.get::<_, i64>(2)?,
                        ))
                    },
                )
                .ok()
            } else {
                None
            };
            let (prior_size, prior_accessed) = prior
                .as_ref()
                .map(|(_, size, accessed)| (*size, *accessed))
                .unwrap_or((0, 0));
            let old_path = prior.map(|(path, _, _)| path);
            // Keyed by FRN (volume-scoped): drop stale rows for this FRN
            // whose path is no longer current (rename ghost).
            if key != 0 {
                conn.execute(
                    "DELETE FROM files WHERE frn = ?1 AND volume = ?2 COLLATE NOCASE AND path != ?3 COLLATE NOCASE",
                    rusqlite::params![key as i64, volume, full],
                )?;
            }
            // Directory rename: cascade-update descendants in the same
            // transaction before upserting the directory itself.
            if record.is_dir() {
                if let Some(old) = old_path.as_deref() {
                    if !old.eq_ignore_ascii_case(&full) {
                        Self::cascade_rename(conn, volume, old, &full)?;
                        db_path.rewrite_prefix(old, &full);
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
                prior_size,
                record.timestamp_unix(),
                prior_accessed,
                record.frn,
                record.parent_frn,
                volume.to_owned(),
            );
            Self::upsert_row_usn(conn, &entry)?;
            db_path.remember(key, full);
            changed += 1;
        }
        Ok((changed, unresolved))
    }

    /// The records that decide the final path of their FRN.
    ///
    /// Deletes are handled by their own branch, `RENAME_OLD_NAME` only names
    /// the path a row is leaving, and the root itself has no path to resolve.
    /// For the rest the newest USN wins: Windows emits `CREATE` before the
    /// rename pair for a file created and renamed inside one poll interval,
    /// so resolving every record leaves the old name cached for the FRN and
    /// the rename record then re-applies it.
    fn resolution_targets(records: &[UsnRecord]) -> Vec<&UsnRecord> {
        let mut newest: HashMap<u64, &UsnRecord> = HashMap::new();
        for record in records {
            if record.is_delete() || record.is_rename_old() {
                continue;
            }
            let key = crate::usn::normalize_frn(record.frn);
            if key == crate::usn::ROOT_FRN {
                continue;
            }
            match newest.get(&key) {
                Some(winner) if winner.usn > record.usn => {}
                _ => {
                    newest.insert(key, record);
                }
            }
        }
        newest.into_values().collect()
    }

    /// Fixed-point parent resolution over batch records + DB. Returns
    /// `frn -> full path` for every target that resolves, built from that
    /// record's own `file_name` (a moved + renamed file must not borrow the
    /// old name). Order-independent: parents may appear after children in the
    /// batch.
    fn resolve_fixed_point(
        targets: &[&UsnRecord],
        db_path: &mut ParentResolver<'_>,
        volume_prefix: &str,
    ) -> HashMap<u64, String> {
        let mut resolved: HashMap<u64, String> = HashMap::new();
        loop {
            let mut progress = false;
            for record in targets {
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
                    db_path.get(parent_key)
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
        // SQLite's `substr` counts CHARACTERS, so the prefix length handed to
        // it must be a char count: a byte length cuts a multibyte prefix
        // (`C:\Données`) at the wrong offset and rewrites descendants into
        // garbage. Non-ASCII prefixes therefore stay intact.
        let old_len = old_prefix.chars().count() as i64;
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

    /// One page of files whose name starts with `prefix` (case-insensitive).
    ///
    /// A half-open range scan rather than `LIKE 'prefix%'`: only a range can
    /// use the `file_name COLLATE NOCASE` index
    /// (`idx_files_name_nocase`), and `%` / `_` in the prefix then stay
    /// literal instead of turning into wildcards.
    ///
    /// `limit` / `offset` page the *candidate* set: the protocol filters each
    /// page in memory, so a fixed 500-row page silently hid every hit past row
    /// 500 on a real volume (the alphabetically-first 500 `a*` files are not
    /// the best 10 `a*` hits). `volume` is empty for "every volume".
    pub fn query_by_name_prefix_page(
        &self,
        prefix: &str,
        volume: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<FileEntry>, SqliteError> {
        // Every string that starts with `prefix` sorts below
        // `prefix + char::MAX` (the largest scalar value), so this pair is
        // exactly the prefix range.
        let mut upper = prefix.to_owned();
        upper.push(char::MAX);
        if volume.is_empty() {
            self.query_files(
                NAME_PREFIX_PAGE_SQL,
                rusqlite::params![prefix, upper, limit as i64, offset as i64],
            )
        } else {
            self.query_files(
                NAME_PREFIX_VOLUME_PAGE_SQL,
                rusqlite::params![prefix, upper, volume, limit as i64, offset as i64],
            )
        }
    }

    /// Files whose name starts with `prefix` (first page, every volume).
    pub fn query_by_name_prefix(
        &self,
        prefix: &str,
        limit: usize,
    ) -> Result<Vec<FileEntry>, SqliteError> {
        self.query_by_name_prefix_page(prefix, "", limit, 0)
    }

    /// One page of files whose name contains `needle` (case-insensitive).
    ///
    /// The substring fallback for a name search: prefix hits alone miss
    /// `invoice.pdf` for the query `voice`. This is a full scan by nature
    /// (SQLite cannot index `%needle%`), so callers only run it when the
    /// prefix pages came back short of matches and then cap it with `limit`.
    pub fn query_by_name_contains_page(
        &self,
        needle: &str,
        volume: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<FileEntry>, SqliteError> {
        if needle.is_empty() {
            return Ok(Vec::new());
        }
        let pattern = format!("%{}%", escape_like(needle));
        if volume.is_empty() {
            self.query_files(
                "SELECT path, file_name, is_dir, size_bytes, modified_unix, accessed_unix, frn, parent_frn, volume
                 FROM files WHERE file_name LIKE ?1 ESCAPE '\\' COLLATE NOCASE
                 ORDER BY file_name COLLATE NOCASE LIMIT ?2 OFFSET ?3",
                rusqlite::params![pattern, limit as i64, offset as i64],
            )
        } else {
            self.query_files(
                "SELECT path, file_name, is_dir, size_bytes, modified_unix, accessed_unix, frn, parent_frn, volume
                 FROM files WHERE file_name LIKE ?1 ESCAPE '\\' COLLATE NOCASE
                   AND volume = ?2 COLLATE NOCASE
                 ORDER BY file_name COLLATE NOCASE LIMIT ?3 OFFSET ?4",
                rusqlite::params![pattern, volume, limit as i64, offset as i64],
            )
        }
    }

    /// Files whose name contains `needle` (first page, every volume).
    pub fn query_by_name_contains(
        &self,
        needle: &str,
        limit: usize,
    ) -> Result<Vec<FileEntry>, SqliteError> {
        self.query_by_name_contains_page(needle, "", limit, 0)
    }

    /// One page of files with extension `ext` (no dot, case-insensitive).
    pub fn query_by_extension_page(
        &self,
        ext: &str,
        volume: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<FileEntry>, SqliteError> {
        let ext = ext.trim_start_matches('.');
        if volume.is_empty() {
            self.query_files(
                "SELECT path, file_name, is_dir, size_bytes, modified_unix, accessed_unix, frn, parent_frn, volume
                 FROM files WHERE extension = ?1 COLLATE NOCASE
                 ORDER BY file_name LIMIT ?2 OFFSET ?3",
                rusqlite::params![ext, limit as i64, offset as i64],
            )
        } else {
            self.query_files(
                "SELECT path, file_name, is_dir, size_bytes, modified_unix, accessed_unix, frn, parent_frn, volume
                 FROM files WHERE extension = ?1 COLLATE NOCASE AND volume = ?2 COLLATE NOCASE
                 ORDER BY file_name LIMIT ?3 OFFSET ?4",
                rusqlite::params![ext, volume, limit as i64, offset as i64],
            )
        }
    }

    /// Files with extension `ext` (first page, every volume).
    pub fn query_by_extension(
        &self,
        ext: &str,
        limit: usize,
    ) -> Result<Vec<FileEntry>, SqliteError> {
        self.query_by_extension_page(ext, "", limit, 0)
    }

    /// One page of entries for `volume` (or every volume when empty).
    pub fn query_volume_page(
        &self,
        volume: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<FileEntry>, SqliteError> {
        if volume.is_empty() {
            self.query_files(
                "SELECT path, file_name, is_dir, size_bytes, modified_unix, accessed_unix, frn, parent_frn, volume
                 FROM files ORDER BY path LIMIT ?1 OFFSET ?2",
                rusqlite::params![limit as i64, offset as i64],
            )
        } else {
            self.query_files(
                "SELECT path, file_name, is_dir, size_bytes, modified_unix, accessed_unix, frn, parent_frn, volume
                 FROM files WHERE volume = ?1 COLLATE NOCASE
                 ORDER BY path LIMIT ?2 OFFSET ?3",
                rusqlite::params![volume, limit as i64, offset as i64],
            )
        }
    }

    /// All entries for `volume` (first page).
    pub fn query_volume(&self, volume: &str, limit: usize) -> Result<Vec<FileEntry>, SqliteError> {
        self.query_volume_page(volume, limit, 0)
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

    /// Total indexed entries, served from the cached counter: the pipe
    /// answers one query per keystroke and must never run `SELECT COUNT(*)`
    /// over the whole table.
    pub fn count(&self) -> Result<i64, SqliteError> {
        Ok(i64::try_from(self.indexed_count()).unwrap_or(i64::MAX))
    }

    /// Total indexed entries as `usize` (cached counter).
    pub fn indexed_count(&self) -> usize {
        usize::try_from(self.indexed_count.load(Ordering::Relaxed)).unwrap_or(usize::MAX)
    }

    /// Recounts the table and refreshes the cache: called once on open and
    /// after every bulk write (snapshot, USN batch, rebuild, volume removal).
    fn refresh_indexed_count(&self) -> Result<i64, SqliteError> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))?;
        let count = count.max(0);
        self.indexed_count.store(count as u64, Ordering::Relaxed);
        Ok(count)
    }

    /// Removes every entry for `volume` except when the FILE-10
    /// keep-removed-volumes cache is on (then the removal is recorded).
    ///
    /// One transaction: the delete and the cache bookkeeping commit
    /// together, and a dropped transaction rolls both back.
    pub fn remove_volume(&mut self, volume: &str, keep: bool) -> Result<usize, SqliteError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let deleted = if keep {
            let count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM files WHERE volume = ?1 COLLATE NOCASE",
                rusqlite::params![volume],
                |row| row.get(0),
            )?;
            tx.execute(
                "INSERT INTO removed_volumes (volume, removed_at_unix, entry_count)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(volume) DO UPDATE SET removed_at_unix = excluded.removed_at_unix, entry_count = excluded.entry_count",
                rusqlite::params![volume, crate::lab_now(), count],
            )?;
            0
        } else {
            let deleted = tx.execute(
                "DELETE FROM files WHERE volume = ?1 COLLATE NOCASE",
                rusqlite::params![volume],
            )?;
            tx.execute(
                "DELETE FROM removed_volumes WHERE volume = ?1 COLLATE NOCASE",
                rusqlite::params![volume],
            )?;
            deleted
        };
        tx.commit()?;
        if deleted > 0 {
            self.refresh_indexed_count()?;
        }
        Ok(deleted)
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

/// Lazily resolves `FRN -> full path` for one volume inside an open
/// transaction, with a batch-local cache.
///
/// Each miss is one point query on `idx_files_frn`; the old code copied every
/// row of the volume into a `HashMap` before each batch, so a ~1 s USN poll on
/// a large volume scanned the whole table while holding the store mutex that
/// the pipe loop needs to answer keystrokes.
struct ParentResolver<'a> {
    conn: &'a Connection,
    volume: &'a str,
    /// `Some(path)` once a row/path is known, `None` once a row is gone.
    paths: HashMap<u64, Option<String>>,
}

impl<'a> ParentResolver<'a> {
    fn new(conn: &'a Connection, volume: &'a str) -> Self {
        Self {
            conn,
            volume,
            paths: HashMap::new(),
        }
    }

    /// Cached path for `frn` (indexed point query on first use).
    fn get(&mut self, frn: u64) -> Option<String> {
        if let Some(cached) = self.paths.get(&frn) {
            return cached.clone();
        }
        let path = self
            .conn
            .query_row(
                FRN_PATH_SQL,
                rusqlite::params![frn as i64, self.volume],
                |row| row.get::<_, String>(0),
            )
            .ok();
        self.paths.insert(frn, path.clone());
        path
    }

    /// Records the path this batch just wrote for `frn`.
    fn remember(&mut self, frn: u64, path: String) {
        self.paths.insert(frn, Some(path));
    }

    /// Marks `frn` as gone (its rows were deleted in this batch).
    fn forget(&mut self, frn: u64) {
        self.paths.insert(frn, None);
    }

    /// Rewrites cached paths under `old` to `new` after a directory cascade
    /// (the rows themselves were already rewritten by `cascade_rename`).
    ///
    /// Char-boundary safe: comparing bytes here would panic the moment the old
    /// prefix length lands inside a multibyte character (a rename of `C:\a`
    /// next to any indexed path containing `\u{20ac}` was enough).
    fn rewrite_prefix(&mut self, old: &str, new: &str) {
        let old_prefix = format!("{old}\\");
        let new_prefix = format!("{new}\\");
        for path in self.paths.values_mut().flatten() {
            if let Some(suffix) = strip_prefix_ignore_case(path, &old_prefix) {
                // Preserve the original case of the suffix.
                *path = format!("{new_prefix}{suffix}");
            }
        }
    }
}

fn escape_like(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// Point lookup behind [`ParentResolver::get`]. A `const` so the query-plan
/// test can prove `idx_files_frn` answers it: materialising the whole volume
/// map per ~1 s USN poll was the O(volume) cost this replaced.
const FRN_PATH_SQL: &str =
    "SELECT path FROM files WHERE frn = ?1 AND volume = ?2 COLLATE NOCASE LIMIT 1";

/// SQL for [`IndexStore::query_by_name_prefix_page`] (all volumes). A `const`
/// so the query-plan test can prove `idx_files_name_nocase` answers it (a
/// regression to a plain `LIKE 'prefix%'` would silently scan every row
/// again). `OFFSET` keeps it a single index-ordered window, so paging never
/// materialises the whole prefix range.
const NAME_PREFIX_PAGE_SQL: &str = "SELECT path, file_name, is_dir, size_bytes, modified_unix, accessed_unix, frn, parent_frn, volume
     FROM files
     WHERE file_name COLLATE NOCASE >= ?1 COLLATE NOCASE
       AND file_name COLLATE NOCASE < ?2 COLLATE NOCASE
     ORDER BY file_name COLLATE NOCASE LIMIT ?3 OFFSET ?4";

/// [`NAME_PREFIX_PAGE_SQL`] with the volume predicate the protocol filter
/// needs (the `volume` field used to be a silent no-op on name searches).
const NAME_PREFIX_VOLUME_PAGE_SQL: &str = "SELECT path, file_name, is_dir, size_bytes, modified_unix, accessed_unix, frn, parent_frn, volume
     FROM files
     WHERE file_name COLLATE NOCASE >= ?1 COLLATE NOCASE
       AND file_name COLLATE NOCASE < ?2 COLLATE NOCASE
       AND volume = ?3 COLLATE NOCASE
     ORDER BY file_name COLLATE NOCASE LIMIT ?4 OFFSET ?5";

/// Case-insensitive `strip_prefix` that never panics on a char boundary.
///
/// `str::strip_prefix` is case-sensitive and `path[..len]` panics when the
/// byte offset lands inside a multibyte character; Windows paths are
/// UTF-16 and routinely contain non-ASCII (user folders, `\u{20ac}`), so the
/// comparison has to walk characters instead.
fn strip_prefix_ignore_case<'a>(haystack: &'a str, prefix: &str) -> Option<&'a str> {
    // Fast path: equal byte length, ASCII case folding (the common case).
    if let Some(head) = haystack.get(..prefix.len()) {
        if head.eq_ignore_ascii_case(prefix) {
            return haystack.get(prefix.len()..);
        }
    }
    // Unicode path: compare lowercased char sequences, tracking the byte
    // offset of the end of the matched prefix (always a char boundary).
    let want: Vec<char> = prefix.chars().flat_map(char::to_lowercase).collect();
    let mut got: Vec<char> = Vec::with_capacity(want.len());
    let mut end = 0usize;
    for (index, ch) in haystack.char_indices() {
        got.extend(ch.to_lowercase());
        end = index + ch.len_utf8();
        if got.len() >= want.len() {
            break;
        }
    }
    if got == want {
        haystack.get(end..)
    } else {
        None
    }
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
        usn_record_at(frn, parent_frn, reason, file_name, is_dir, 1)
    }

    fn usn_record_at(
        frn: u64,
        parent_frn: u64,
        reason: u32,
        file_name: &str,
        is_dir: bool,
        usn: i64,
    ) -> UsnRecord {
        UsnRecord {
            record_length: 80,
            major_version: 2,
            frn,
            parent_frn,
            usn,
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

    /// Unicode safety (P0): a directory rename must never panic just because
    /// some other indexed path has a multibyte character at the byte offset
    /// where the old prefix ends. `C:\a` -> `C:\b` used to slice `C:\€uro`
    /// at byte 5, in the middle of the 3-byte `€`.
    #[test]
    fn multibyte_paths_survive_a_directory_rename() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        let seed = vec![
            usn_record(
                200,
                crate::usn::ROOT_FRN,
                crate::usn::USN_REASON_FILE_CREATE,
                "a",
                true,
            ),
            usn_record(
                201,
                200,
                crate::usn::USN_REASON_FILE_CREATE,
                "keep.txt",
                false,
            ),
            usn_record(
                300,
                crate::usn::ROOT_FRN,
                crate::usn::USN_REASON_FILE_CREATE,
                "€uro",
                true,
            ),
            usn_record(
                301,
                300,
                crate::usn::USN_REASON_FILE_CREATE,
                "précis.txt",
                false,
            ),
        ];
        store.apply_usn_records(&seed, "C:").expect("seed");
        // `old_prefix` is 5 bytes; `C:\€uro` has a char boundary at 6 only.
        store
            .apply_usn_records(
                &[usn_record(
                    200,
                    crate::usn::ROOT_FRN,
                    crate::usn::USN_REASON_RENAME_NEW_NAME,
                    "b",
                    true,
                )],
                "C:",
            )
            .expect("rename");
        assert_eq!(store.count().expect("count"), 4);
        assert!(store
            .get_by_path(r"C:\b\keep.txt")
            .expect("lookup")
            .is_some());
        assert!(store.get_by_path(r"C:\a").expect("lookup").is_none());
        // The unrelated multibyte tree is untouched.
        let euro = store
            .get_by_path("C:\\€uro\\précis.txt")
            .expect("lookup")
            .expect("unicode sibling survives the rename");
        assert_eq!(euro.parent_dir(), "C:\\€uro");
    }

    /// Unicode safety: a renamed directory whose own name is multibyte must
    /// cascade with the right offset (SQLite `substr` counts characters, so
    /// the length handed to it has to be a char count, not a byte count).
    #[test]
    fn multibyte_directory_rename_cascades_children() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        let seed = vec![
            usn_record(
                400,
                crate::usn::ROOT_FRN,
                crate::usn::USN_REASON_FILE_CREATE,
                "Données",
                true,
            ),
            usn_record(
                401,
                400,
                crate::usn::USN_REASON_FILE_CREATE,
                "Été.txt",
                false,
            ),
        ];
        store.apply_usn_records(&seed, "C:").expect("seed");
        store
            .apply_usn_records(
                &[usn_record(
                    400,
                    crate::usn::ROOT_FRN,
                    crate::usn::USN_REASON_RENAME_NEW_NAME,
                    "Sauvegardes",
                    true,
                )],
                "C:",
            )
            .expect("rename");
        assert_eq!(store.count().expect("count"), 2);
        assert!(store.get_by_path(r"C:\Données").expect("old").is_none());
        let child = store
            .get_by_path("C:\\Sauvegardes\\Été.txt")
            .expect("lookup")
            .expect("child cascaded with a multibyte parent");
        assert_eq!(child.parent_dir(), "C:\\Sauvegardes");
    }

    /// USN ordering: a create and a delete of the same FRN in one batch must
    /// settle on the later event. "Deletes first, then creates" resurrected
    /// the file the user had just deleted.
    #[test]
    fn create_then_delete_in_one_batch_ends_deleted() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        let batch = vec![
            usn_record_at(
                500,
                crate::usn::ROOT_FRN,
                crate::usn::USN_REASON_FILE_CREATE,
                "temp.log",
                false,
                100,
            ),
            usn_record_at(
                500,
                crate::usn::ROOT_FRN,
                crate::usn::USN_REASON_FILE_DELETE,
                "temp.log",
                false,
                101,
            ),
        ];
        store.apply_usn_records(&batch, "C:").expect("apply");
        assert_eq!(store.count().expect("count"), 0);
        assert!(store.get_by_path(r"C:\temp.log").expect("lookup").is_none());

        // Re-creating the same FRN after a delete ends indexed.
        let recreated = vec![
            usn_record_at(
                500,
                crate::usn::ROOT_FRN,
                crate::usn::USN_REASON_FILE_DELETE,
                "temp.log",
                false,
                200,
            ),
            usn_record_at(
                500,
                crate::usn::ROOT_FRN,
                crate::usn::USN_REASON_FILE_CREATE,
                "temp.log",
                false,
                201,
            ),
        ];
        store.apply_usn_records(&recreated, "C:").expect("apply");
        assert_eq!(store.count().expect("count"), 1);
        assert!(store.get_by_path(r"C:\temp.log").expect("lookup").is_some());
    }

    #[test]
    fn name_prefix_query_is_answered_by_the_nocase_index() {
        let store = IndexStore::open_in_memory().expect("memory store");
        let mut stmt = store
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {NAME_PREFIX_PAGE_SQL}"))
            .expect("prepare plan");
        let plan: Vec<String> = stmt
            .query_map(
                rusqlite::params!["inv", "inv\u{10ffff}", 10i64, 0i64],
                |row| row.get::<_, String>(3),
            )
            .expect("plan rows")
            .collect::<Result<Vec<_>, _>>()
            .expect("plan detail");
        assert!(
            plan.iter()
                .any(|detail| detail.contains("idx_files_name_nocase")),
            "the prefix query must use idx_files_name_nocase, plan: {plan:?}"
        );
    }

    #[test]
    fn substring_query_finds_invoice_for_voice() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        store.upsert_snapshot(&snapshot()).expect("upsert");
        // Prefix hits miss it...
        assert!(store
            .query_by_name_prefix("voice", 10)
            .expect("prefix")
            .is_empty());
        // ...the substring fallback finds it.
        let hits = store.query_by_name_contains("voice", 10).expect("contains");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].file_name(), "invoice-2025-01.pdf");
        // `%` / `_` are literal, not wildcards.
        assert!(store
            .query_by_name_contains("%", 10)
            .expect("literal")
            .is_empty());
        assert!(store
            .query_by_name_contains("", 10)
            .expect("empty")
            .is_empty());
    }

    #[test]
    fn cached_count_tracks_bulk_writes_and_removals() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        store.upsert_snapshot(&snapshot()).expect("upsert");
        assert_eq!(store.indexed_count(), 4);
        assert_eq!(store.count().expect("count"), 4);
        assert_eq!(store.remove_volume("C:", false).expect("prune"), 3);
        assert_eq!(store.indexed_count(), 1, "the cache follows the delete");
        store.remove_volume("D:", false).expect("prune rest");
        assert_eq!(store.indexed_count(), 0);
    }

    /// A rebuild is one transaction: when the apply fails after the prune, the
    /// old rows come back instead of leaving the volume empty.
    #[test]
    fn failed_volume_rebuild_keeps_the_previous_rows() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        store.upsert_snapshot(&snapshot()).expect("upsert");
        store
            .conn
            .execute_batch(
                "CREATE TRIGGER rebuild_boom BEFORE INSERT ON files
                 BEGIN SELECT RAISE(ABORT, 'rebuild boom'); END;",
            )
            .expect("trigger");
        let rebuild = vec![usn_record(
            700,
            crate::usn::ROOT_FRN,
            crate::usn::USN_REASON_FILE_CREATE,
            "freak.txt",
            false,
        )];
        assert!(
            store.rebuild_volume("C:", &rebuild).is_err(),
            "the failing rebuild must surface its error"
        );
        assert_eq!(
            store.indexed_count(),
            4,
            "a failed rebuild rolls the prune back"
        );
        assert!(store
            .get_by_path(r"C:\Users\dev\Documents\notes.md")
            .expect("lookup")
            .is_some());
        assert!(store
            .get_by_path(r"C:\freak.txt")
            .expect("lookup")
            .is_none());
    }

    #[test]
    fn rebuild_volume_replaces_the_volume_atomically() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        store.upsert_snapshot(&snapshot()).expect("upsert");
        let fresh = vec![
            usn_record(
                800,
                crate::usn::ROOT_FRN,
                crate::usn::USN_REASON_FILE_CREATE,
                "fresh.md",
                false,
            ),
            // Same FRN on another volume must not be pruned.
            usn_record(
                801,
                crate::usn::ROOT_FRN,
                crate::usn::USN_REASON_FILE_CREATE,
                "keep.txt",
                false,
            ),
        ];
        let (changed, unresolved) = store.rebuild_volume("C:", &fresh).expect("rebuild");
        assert_eq!((changed, unresolved), (2, 0));
        assert!(store.get_by_path(r"C:\fresh.md").expect("lookup").is_some());
        assert!(store
            .get_by_path(r"C:\Users\dev\Documents\notes.md")
            .expect("lookup")
            .is_none());
        // D: rows were never part of this rebuild.
        assert!(store
            .get_by_path(r"D:\Projects\zug\a.txt")
            .expect("lookup")
            .is_some());
        assert_eq!(store.indexed_count(), 3);
    }

    /// F17: a real rename emits `RENAME_OLD_NAME` then `RENAME_NEW_NAME` for
    /// one FRN. The old name used to win the FRN-keyed resolution map, so the
    /// new record upserted the OLD path and the file stayed searchable only
    /// under the name it no longer had.
    #[test]
    fn rename_pair_in_one_batch_ends_at_the_new_name() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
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
            .expect("seed");
        // Both records of the rename pair, OLD first, exactly as Windows
        // writes them.
        let pair = vec![
            usn_record_at(
                300,
                crate::usn::ROOT_FRN,
                crate::usn::USN_REASON_RENAME_OLD_NAME,
                "old.txt",
                false,
                10,
            ),
            usn_record_at(
                300,
                crate::usn::ROOT_FRN,
                crate::usn::USN_REASON_RENAME_NEW_NAME,
                "new.txt",
                false,
                11,
            ),
        ];
        let (changed, unresolved) = store
            .apply_usn_records_detailed(&pair, "C:")
            .expect("rename pair");
        assert_eq!(unresolved, 0, "a rename pair is fully resolved");
        assert_eq!(changed, 1, "only the new name is written");
        assert_eq!(store.count().expect("count"), 1, "no ghost row");
        assert!(store.get_by_path(r"C:\old.txt").expect("old").is_none());
        assert!(store.get_by_path(r"C:\new.txt").expect("new").is_some());
        // The wrapper (which turns unresolved into Err) accepts the pair too.
        assert!(store.apply_usn_records(&pair, "C:").is_ok());
    }

    /// F17: a directory rename pair must cascade too. The pair used to resolve
    /// to the old name, so the cascade compared old == new and skipped every
    /// descendant.
    #[test]
    fn directory_rename_pair_cascades_to_descendants() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        store
            .apply_usn_records(
                &[
                    usn_record(
                        200,
                        crate::usn::ROOT_FRN,
                        crate::usn::USN_REASON_FILE_CREATE,
                        "Docs",
                        true,
                    ),
                    usn_record(201, 200, crate::usn::USN_REASON_FILE_CREATE, "n.txt", false),
                ],
                "C:",
            )
            .expect("seed");
        let pair = vec![
            usn_record_at(
                200,
                crate::usn::ROOT_FRN,
                crate::usn::USN_REASON_RENAME_OLD_NAME,
                "Docs",
                true,
                20,
            ),
            usn_record_at(
                200,
                crate::usn::ROOT_FRN,
                crate::usn::USN_REASON_RENAME_NEW_NAME,
                "Archive",
                true,
                21,
            ),
        ];
        let (changed, unresolved) = store
            .apply_usn_records_detailed(&pair, "C:")
            .expect("dir rename pair");
        assert_eq!((changed, unresolved), (1, 0));
        assert_eq!(store.count().expect("count"), 2);
        assert!(store.get_by_path(r"C:\Docs").expect("old").is_none());
        assert!(store
            .get_by_path(r"C:\Archive\n.txt")
            .expect("child cascaded")
            .is_some());
    }

    /// F17/F4: `unresolved` counts distinct FRNs, not records. A create plus
    /// its rename inside one 1 s poll is one FRN and fully resolved.
    #[test]
    fn unresolved_counts_distinct_frns_not_records() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        let batch = vec![
            usn_record_at(
                600,
                crate::usn::ROOT_FRN,
                crate::usn::USN_REASON_FILE_CREATE,
                "a.txt",
                false,
                10,
            ),
            usn_record_at(
                600,
                crate::usn::ROOT_FRN,
                crate::usn::USN_REASON_RENAME_NEW_NAME,
                "b.txt",
                false,
                11,
            ),
        ];
        let (_, unresolved) = store
            .apply_usn_records_detailed(&batch, "C:")
            .expect("apply");
        assert_eq!(unresolved, 0, "one FRN, resolved");
        assert!(store.apply_usn_records(&batch, "C:").is_ok());
        // The newest record decides the path: `a.txt` is never indexed.
        assert!(store.get_by_path(r"C:\a.txt").expect("a").is_none());
        assert!(store.get_by_path(r"C:\b.txt").expect("b").is_some());
    }

    /// F32: a USN record carries no size/access time. The upsert used to write
    /// 0 into both columns, so a plain rename turned a real 48 KB PDF into a
    /// 0-byte file (and broke `size:` filters) until the next MFT rebuild.
    #[test]
    fn usn_upsert_preserves_size_and_accessed_time() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        let mut entry = FileEntry::new(
            Path::new(r"C:\budget-2026.pdf"),
            crate::entry::EntryKind::File,
            48_211,
        );
        entry.accessed_unix = 1_700_000_000;
        entry.frn = 300;
        entry.parent_frn = crate::usn::ROOT_FRN;
        store.upsert(&entry).expect("seed");
        store
            .apply_usn_records(
                &[
                    usn_record_at(
                        300,
                        crate::usn::ROOT_FRN,
                        crate::usn::USN_REASON_RENAME_OLD_NAME,
                        "budget-2026.pdf",
                        false,
                        10,
                    ),
                    usn_record_at(
                        300,
                        crate::usn::ROOT_FRN,
                        crate::usn::USN_REASON_RENAME_NEW_NAME,
                        "budget-final.pdf",
                        false,
                        11,
                    ),
                ],
                "C:",
            )
            .expect("rename");
        let hit = store
            .get_by_path(r"C:\budget-final.pdf")
            .expect("lookup")
            .expect("renamed row");
        assert_eq!(hit.size_bytes, 48_211, "the MFT size survives a rename");
        assert_eq!(hit.accessed_unix, 1_700_000_000);
        assert_eq!(store.count().expect("count"), 1);
    }

    /// F32: parent resolution is one indexed point query per unknown FRN, not
    /// a full copy of the volume's rows per batch.
    #[test]
    fn parent_resolution_uses_the_frn_index() {
        let store = IndexStore::open_in_memory().expect("memory store");
        let mut stmt = store
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {FRN_PATH_SQL}"))
            .expect("prepare plan");
        let plan: Vec<String> = stmt
            .query_map(rusqlite::params![200i64, "C:"], |row| {
                row.get::<_, String>(3)
            })
            .expect("plan rows")
            .collect::<Result<Vec<_>, _>>()
            .expect("plan detail");
        assert!(
            plan.iter().any(|detail| detail.contains("idx_files_frn")),
            "parent resolution must be answered by idx_files_frn, plan: {plan:?}"
        );
    }

    /// F32: paging hands out disjoint windows (no repeats, no gaps) and the
    /// volume predicate narrows every page query.
    #[test]
    fn page_queries_are_disjoint_and_volume_scoped() {
        let mut store = IndexStore::open_in_memory().expect("memory store");
        let mut entries = Vec::new();
        for n in 0..12 {
            entries.push(FileEntry::new(
                Path::new(&format!(r"C:\Docs\report-{n:02}.txt")),
                crate::entry::EntryKind::File,
                1,
            ));
            entries.push(FileEntry::new(
                Path::new(&format!(r"D:\Docs\report-{n:02}.txt")),
                crate::entry::EntryKind::File,
                1,
            ));
        }
        entries.push(FileEntry::new(
            Path::new(r"C:\Pictures\sunset.png"),
            crate::entry::EntryKind::File,
            1,
        ));
        entries.push(FileEntry::new(
            Path::new(r"D:\Pictures\sunset.png"),
            crate::entry::EntryKind::File,
            1,
        ));
        store
            .upsert_snapshot(&IndexSnapshot::new(entries, "C:"))
            .expect("upsert");

        // Two pages cover the 24 text files exactly once each.
        let mut names: Vec<String> = Vec::new();
        for page in 0..3 {
            let rows = store
                .query_by_name_prefix_page("report", "", 10, page * 10)
                .expect("page");
            names.extend(rows.iter().map(|entry| entry.path_string()));
        }
        assert_eq!(names.len(), 24, "no repeats across pages: {names:?}");
        let unique: std::collections::HashSet<&String> = names.iter().collect();
        assert_eq!(unique.len(), 24);

        // The volume predicate applies to every page query.
        let d_only = store
            .query_by_name_prefix_page("report", "D:", 100, 0)
            .expect("page");
        assert_eq!(d_only.len(), 12);
        assert!(d_only.iter().all(|entry| entry.volume == "D:"));
        let ext = store
            .query_by_extension_page("png", "C:", 100, 0)
            .expect("ext page");
        assert_eq!(ext.len(), 1);
        assert_eq!(ext[0].path_string(), r"C:\Pictures\sunset.png");
        let volume = store.query_volume_page("D:", 100, 0).expect("volume page");
        assert_eq!(volume.len(), 13);
        assert!(volume.iter().all(|entry| entry.volume == "D:"));
        let contains = store
            .query_by_name_contains_page("report", "D:", 100, 0)
            .expect("contains page");
        assert_eq!(contains.len(), 12);
        assert!(contains.iter().all(|entry| entry.volume == "D:"));
    }
}
