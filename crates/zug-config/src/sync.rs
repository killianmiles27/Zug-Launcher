//! Folder sync (DATA-02): point the config dir at any synced folder
//! (OneDrive, Dropbox, a git checkout, …) — no account, no service.
//!
//! The four config files ([`ConfigFile::all`]) are synced **per item**:
//! each file is compared and copied independently, so a change to
//! `snippets.toml` never rewrites `config.toml`. Conflicts resolve by
//! **deterministic last-write-wins**: the side with the newer mtime wins
//! (a per-file revision stamp, kept in `zug-sync.toml` inside the sync
//! folder, breaks ties before content comparison does, so the result is
//! the same no matter which machine syncs first). The losing side's bytes
//! are never discarded silently — before any overwrite, the loser is
//! preserved next to itself as a timestamped
//! `<filename>.conflict.<yyyymmdd-hhmmss>.bak` file.
//!
//! This module only copies bytes between two directories. It never parses
//! TOML: a syntactically invalid file on either side still syncs, and the
//! [`crate::ConfigStore`] watcher keeps serving the last valid snapshot
//! (DATA-01). All filesystem access is plain `std`; every function here is
//! safe to call on every startup.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::paths::{atomic_write, atomic_write_bytes, ConfigFile};
use crate::ConfigError;

/// Name of the revision manifest written into the sync folder.
pub const SYNC_MANIFEST_NAME: &str = "zug-sync.toml";
/// Marker infix of conflict backups: `<file>.conflict.<stamp>.bak`.
pub const CONFLICT_INFIX: &str = ".conflict.";
/// Backup suffix: `<file>.conflict.<stamp>.bak`.
pub const CONFLICT_SUFFIX: &str = ".bak";

/// Which side of a sync pair a file came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncSide {
    /// The machine's own config dir.
    Local,
    /// The shared sync folder.
    Remote,
}

/// One side of a per-file comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncCandidate {
    /// Absolute path of the file, for errors and backups.
    pub path: PathBuf,
    /// File contents (bytes are opaque; TOML is never parsed here).
    pub bytes: Vec<u8>,
    /// Last-write time; the primary last-write-wins key.
    pub mtime: SystemTime,
    /// Revision stamp from the sync manifest (0 when unknown).
    pub revision: u64,
}

impl SyncCandidate {
    /// True when both sides hold identical bytes.
    pub fn same_content(&self, other: &Self) -> bool {
        self.bytes == other.bytes
    }
}

/// Outcome for one config file in a sync pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileSyncOutcome {
    /// Both sides already hold the same bytes; nothing copied.
    Unchanged {
        /// Config file that was compared.
        file: ConfigFile,
    },
    /// Only the local side had the file; it was copied to the sync folder.
    Pushed {
        /// Config file that was copied.
        file: ConfigFile,
        /// Bytes written to the sync folder.
        bytes: usize,
    },
    /// Only the sync folder had the file; it was copied locally.
    Pulled {
        /// Config file that was copied.
        file: ConfigFile,
        /// Bytes written locally.
        bytes: usize,
    },
    /// Both sides differed; the winner's bytes were written over the loser
    /// and the loser's bytes were preserved as a conflict backup.
    ConflictResolved {
        /// Config file that conflicted.
        file: ConfigFile,
        /// Side whose bytes won.
        winner: SyncSide,
        /// Path of the `.conflict.*.bak` backup holding the loser's bytes.
        backup: PathBuf,
    },
}

/// Report of one [`sync_dirs`] pass, in [`ConfigFile::all`] order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// Per-file outcomes (skips files absent on both sides).
    pub outcomes: Vec<FileSyncOutcome>,
}

impl SyncReport {
    /// True when every file was already identical (or one-sided copies only,
    /// which are normal first-syncs, not conflicts).
    pub fn has_conflicts(&self) -> bool {
        self.outcomes
            .iter()
            .any(|o| matches!(o, FileSyncOutcome::ConflictResolved { .. }))
    }

    /// Number of files that were copied (pushed, pulled, or resolved).
    pub fn copies(&self) -> usize {
        self.outcomes
            .iter()
            .filter(|o| !matches!(o, FileSyncOutcome::Unchanged { .. }))
            .count()
    }
}

/// Decides the winner between two differing candidates.
///
/// Deterministic and order-independent: newer mtime wins; ties break by
/// higher revision stamp, then by lexicographically larger bytes. Given the
/// same two candidates, every machine picks the same winner, so two-way
/// sync converges instead of flip-flopping. (`true` = first wins.)
pub fn resolve_winner(first: &SyncCandidate, second: &SyncCandidate) -> bool {
    if first.mtime != second.mtime {
        return first.mtime > second.mtime;
    }
    if first.revision != second.revision {
        return first.revision > second.revision;
    }
    first.bytes >= second.bytes
}

/// Writes `bytes` as a timestamped conflict backup next to `original`.
///
/// The name is `<filename>.conflict.<yyyymmdd-hhmmss>.bak` (local time is
/// deliberately not needed — the stamp is a sortable UTC rendering of
/// `when`, with a numeric suffix if that second already has a backup).
/// Returns the backup path.
pub fn backup_conflict(
    original: &Path,
    bytes: &[u8],
    when: SystemTime,
) -> Result<PathBuf, ConfigError> {
    let stamp = utc_stamp(when);
    let stem = original
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let dir = original
        .parent()
        .map(Path::to_owned)
        .unwrap_or_else(|| PathBuf::from("."));
    let mut candidate = dir.join(format!("{stem}{CONFLICT_INFIX}{stamp}{CONFLICT_SUFFIX}"));
    let mut n = 2u32;
    while candidate.exists() {
        candidate = dir.join(format!(
            "{stem}{CONFLICT_INFIX}{stamp}-{n}{CONFLICT_SUFFIX}"
        ));
        n += 1;
    }
    fs::write(&candidate, bytes).map_err(|e| ConfigError::io(candidate.clone(), e))?;
    Ok(candidate)
}

/// Formats `when` as `yyyymmdd-hhmmss` in UTC (no external clock deps).
fn utc_stamp(when: SystemTime) -> String {
    let secs = when
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| (d.as_secs() % 86_400) as i64)
        .unwrap_or(0);
    // Day count -> civil date (Howard Hinnant's algorithm, days since epoch).
    let days = when
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86_400) as i64)
        .unwrap_or(0);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    let hh = secs / 3600;
    let mm = (secs % 3600) / 60;
    let ss = secs % 60;
    format!("{year:04}{m:02}{d:02}-{hh:02}{mm:02}{ss:02}")
}

/// Syncs the four config files between `local_dir` and `sync_dir`.
///
/// Missing on one side copies to the other (first-sync / new-file case).
/// Differing on both sides resolves via [`resolve_winner`]; the loser is
/// backed up with [`backup_conflict`] before being overwritten, and the
/// revision manifest (`zug-sync.toml` in `sync_dir`) is bumped for every
/// copied file. Returns the per-file report.
pub fn sync_dirs(local_dir: &Path, sync_dir: &Path) -> Result<SyncReport, ConfigError> {
    fs::create_dir_all(sync_dir).map_err(|e| ConfigError::io(sync_dir.to_owned(), e))?;
    let mut manifest = SyncManifest::load(sync_dir);
    let mut manifest_dirty = false;
    let mut outcomes = Vec::new();

    for file in ConfigFile::all() {
        let local_path = local_dir.join(file.filename());
        let remote_path = sync_dir.join(file.filename());
        let local = read_candidate(&local_path, manifest.revision(file))?;
        let remote = read_candidate(&remote_path, manifest.revision(file))?;

        match (local, remote) {
            (None, None) => {}
            (Some(candidate), None) => {
                atomic_write_bytes(&remote_path, &candidate.bytes)?;
                manifest.bump(file);
                manifest_dirty = true;
                outcomes.push(FileSyncOutcome::Pushed {
                    file,
                    bytes: candidate.bytes.len(),
                });
            }
            (None, Some(candidate)) => {
                atomic_write_bytes(&local_path, &candidate.bytes)?;
                manifest.bump(file);
                manifest_dirty = true;
                outcomes.push(FileSyncOutcome::Pulled {
                    file,
                    bytes: candidate.bytes.len(),
                });
            }
            (Some(local_candidate), Some(remote_candidate))
                if local_candidate.same_content(&remote_candidate) =>
            {
                outcomes.push(FileSyncOutcome::Unchanged { file });
            }
            (Some(local_candidate), Some(remote_candidate)) => {
                // Differing on both sides: last write wins, loser is kept.
                let local_wins = resolve_winner(&local_candidate, &remote_candidate);
                let now = SystemTime::now();
                if local_wins {
                    let backup = backup_conflict(&remote_path, &remote_candidate.bytes, now)?;
                    atomic_write_bytes(&remote_path, &local_candidate.bytes)?;
                    manifest.bump(file);
                    manifest_dirty = true;
                    outcomes.push(FileSyncOutcome::ConflictResolved {
                        file,
                        winner: SyncSide::Local,
                        backup,
                    });
                } else {
                    let backup = backup_conflict(&local_path, &local_candidate.bytes, now)?;
                    atomic_write_bytes(&local_path, &remote_candidate.bytes)?;
                    manifest.bump(file);
                    manifest_dirty = true;
                    outcomes.push(FileSyncOutcome::ConflictResolved {
                        file,
                        winner: SyncSide::Remote,
                        backup,
                    });
                }
            }
        }
    }
    if manifest_dirty {
        manifest.save(sync_dir)?;
    }
    Ok(SyncReport { outcomes })
}

fn read_candidate(path: &Path, revision: u64) -> Result<Option<SyncCandidate>, ConfigError> {
    if !path.exists() {
        return Ok(None);
    }
    let bytes = fs::read(path).map_err(|e| ConfigError::io(path.to_owned(), e))?;
    let mtime = fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    Ok(Some(SyncCandidate {
        path: path.to_owned(),
        bytes,
        mtime,
        revision,
    }))
}

/// Per-file revision stamps, persisted as `zug-sync.toml` in the sync folder.
///
/// Revisions are monotonic counters (one bump per copied file) that break
/// mtime ties deterministically — see [`resolve_winner`]. The manifest is
/// best-effort bookkeeping: if it is missing or unparsable, every file
/// simply starts at revision 0 and sync still works.
#[derive(Clone, Debug, Default)]
struct SyncManifest {
    revisions: BTreeMap<String, u64>,
}

impl SyncManifest {
    fn load(dir: &Path) -> Self {
        let path = dir.join(SYNC_MANIFEST_NAME);
        let text = fs::read_to_string(&path).unwrap_or_default();
        if text.trim().is_empty() {
            return Self::default();
        }
        let mut revisions = BTreeMap::new();
        for line in text.lines() {
            let mut parts = line.split('=');
            let key = parts.next().unwrap_or("").trim();
            let value = parts.next().unwrap_or("").trim().trim_matches('"');
            if !key.is_empty() && key != "# Zug Launcher - folder-sync revision stamps" {
                if let Ok(rev) = value.parse::<u64>() {
                    revisions.insert(key.to_owned(), rev);
                }
            }
        }
        Self { revisions }
    }

    fn revision(&self, file: ConfigFile) -> u64 {
        self.revisions.get(file.filename()).copied().unwrap_or(0)
    }

    fn bump(&mut self, file: ConfigFile) {
        *self
            .revisions
            .entry(file.filename().to_owned())
            .or_insert(0) += 1;
    }

    fn save(&self, dir: &Path) -> Result<(), ConfigError> {
        let mut out = String::from("# Zug Launcher - folder-sync revision stamps\n");
        for (name, rev) in &self.revisions {
            out.push_str(&format!("{name} = {rev}\n"));
        }
        atomic_write(&dir.join(SYNC_MANIFEST_NAME), &out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(bytes: &str, secs: u64, revision: u64) -> SyncCandidate {
        SyncCandidate {
            path: PathBuf::from(format!("{bytes}.toml")),
            bytes: bytes.as_bytes().to_vec(),
            mtime: SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs),
            revision,
        }
    }

    #[test]
    fn winner_is_newer_mtime_regardless_of_order() {
        let older = candidate("old", 100, 9);
        let newer = candidate("new", 200, 1);
        assert!(resolve_winner(&newer, &older));
        assert!(!resolve_winner(&older, &newer));
    }

    #[test]
    fn winner_tie_breaks_by_revision_then_bytes() {
        let a = candidate("aaa", 100, 3);
        let b = candidate("zzz", 100, 3);
        // Same mtime + revision: larger bytes win, order-independent.
        assert!(resolve_winner(&b, &a));
        assert!(!resolve_winner(&a, &b));
        // Higher revision beats both mtime-equal and byte order.
        let hi = candidate("a", 100, 4);
        assert!(resolve_winner(&hi, &b));
    }

    #[test]
    fn backup_name_carries_timestamp_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!(
            "zug-sync-backup-{}-{}",
            std::process::id(),
            candidate("x", 0, 0)
                .mtime
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_secs()
        ));
        fs::create_dir_all(&dir).unwrap();
        let original = dir.join("config.toml");
        let when = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(0);
        let first = backup_conflict(&original, b"loser-v1", when).unwrap();
        let second = backup_conflict(&original, b"loser-v2", when).unwrap();
        assert_ne!(first, second);
        let name = first.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("config.toml.conflict."), "{name}");
        assert!(name.ends_with(".bak"), "{name}");
        assert_eq!(fs::read(&first).unwrap(), b"loser-v1");
        assert_eq!(fs::read(&second).unwrap(), b"loser-v2");
    }

    /// Two scratch directories that clean themselves up.
    struct Scratch {
        local: PathBuf,
        sync: PathBuf,
    }

    impl Scratch {
        fn new(tag: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("zug-sync-{}-{tag}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let local = root.join("local");
            let sync = root.join("sync");
            fs::create_dir_all(&local).expect("local dir");
            fs::create_dir_all(&sync).expect("sync dir");
            Self { local, sync }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            if let Some(root) = self.local.parent() {
                let _ = fs::remove_dir_all(root);
            }
        }
    }

    #[test]
    fn sync_copies_non_utf8_bytes_verbatim() {
        // Regression (EXT audit F6): every copy used to round-trip through
        // `String::from_utf8_lossy`, so a UTF-16LE config (Notepad's
        // "Unicode") came out full of U+FFFD on both push and pull.
        let scratch = Scratch::new("lossless");
        let utf16 = b"\xFF\xFEh\x00o\x00t\x00k\x00e\x00y\x00\x00\x00";
        let local_config = scratch.local.join(ConfigFile::Config.filename());
        fs::write(&local_config, utf16).expect("seed utf-16 config");

        let report = sync_dirs(&scratch.local, &scratch.sync).expect("sync");
        assert!(matches!(
            report.outcomes.as_slice(),
            [FileSyncOutcome::Pushed { .. }]
        ));
        let remote_config = scratch.sync.join(ConfigFile::Config.filename());
        assert_eq!(fs::read(&remote_config).expect("remote bytes"), utf16);
        assert_eq!(fs::read(&local_config).expect("local bytes"), utf16);

        // Pull direction: delete the local copy, sync restores the same bytes.
        fs::remove_file(&local_config).expect("drop local copy");
        let report = sync_dirs(&scratch.local, &scratch.sync).expect("pull");
        assert!(matches!(
            report.outcomes.as_slice(),
            [FileSyncOutcome::Pulled { .. }]
        ));
        assert_eq!(fs::read(&local_config).expect("restored bytes"), utf16);
    }

    #[test]
    fn sync_conflict_keeps_the_losers_bytes_exactly() {
        let scratch = Scratch::new("conflict-bytes");
        let local_config = scratch.local.join(ConfigFile::Config.filename());
        let remote_config = scratch.sync.join(ConfigFile::Config.filename());
        // Latin-1 bytes (0xE9 is not valid UTF-8) on both sides, local newer.
        let loser = b"theme = 'caf\xE9'\n".to_vec();
        let winner = b"theme = 'caf\xE9 old'\n".to_vec();
        fs::write(&remote_config, &loser).expect("seed remote");
        fs::write(&local_config, &winner).expect("seed local");
        let now = SystemTime::now();
        fs::File::options()
            .write(true)
            .open(&remote_config)
            .and_then(|file| file.set_modified(now - std::time::Duration::from_secs(60)))
            .expect("age the remote file");

        let report = sync_dirs(&scratch.local, &scratch.sync).expect("sync");
        let backup = match report.outcomes.as_slice() {
            [FileSyncOutcome::ConflictResolved {
                winner: SyncSide::Local,
                backup,
                ..
            }] => backup.clone(),
            other => panic!("expected a local-wins conflict, got {other:?}"),
        };
        assert_eq!(fs::read(&remote_config).expect("remote bytes"), winner);
        assert_eq!(fs::read(&backup).expect("backup bytes"), loser);
    }
}
