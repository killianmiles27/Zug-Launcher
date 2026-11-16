//! FILE-01 non-admin fallback: parallel directory walk plus change
//! watching (ReadDirectoryChangesW equivalent via notify).
//!
//! The NTFS USN path needs admin; the fallback walks chosen scopes
//! with threads and never needs elevation. Lab and tests use the
//! fixture tree instead of touching real drives.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::entry::{EntryKind, FileEntry, IndexSnapshot};
use crate::ignore::IgnoreRules;

/// Walk options for the fallback indexer.
#[derive(Clone, Debug)]
pub struct WalkOptions {
    /// Roots to walk.
    pub roots: Vec<PathBuf>,
    /// Maximum depth (None means unlimited).
    pub max_depth: Option<usize>,
    /// Number of worker threads (1 means single-threaded).
    pub threads: usize,
    /// Whether to descend symlinked directories (default false).
    pub follow_symlinks: bool,
}

impl WalkOptions {
    /// Walk roots single-threaded (deterministic for tests).
    pub fn single(roots: Vec<PathBuf>) -> Self {
        Self {
            roots,
            max_depth: None,
            threads: 1,
            follow_symlinks: false,
        }
    }
}

/// Walks the roots in parallel, collecting entries that satisfy the
/// ignore rules. Per-directory errors are skipped.
pub fn walk_roots(options: &WalkOptions, ignore: &IgnoreRules) -> Vec<FileEntry> {
    if options.roots.is_empty() {
        return Vec::new();
    }
    let workers = options.threads.max(1).min(options.roots.len().max(1));
    let mut chunks: Vec<Vec<PathBuf>> = vec![Vec::new(); workers];
    for (index, root) in options.roots.iter().enumerate() {
        chunks[index % workers].push(root.clone());
    }
    let ignore = Arc::new(ignore.clone());
    let mut handles = Vec::new();
    for chunk in chunks {
        if chunk.is_empty() {
            continue;
        }
        let opts = options.clone();
        let ignore = Arc::clone(&ignore);
        handles.push(std::thread::spawn(move || {
            let mut out = Vec::new();
            for root in &chunk {
                walk_one(root, &opts, &ignore, 0, &mut out);
            }
            out
        }));
    }
    let mut out = Vec::new();
    for handle in handles {
        if let Ok(mut entries) = handle.join() {
            out.append(&mut entries);
        }
    }
    out
}

fn walk_one(
    dir: &Path,
    options: &WalkOptions,
    ignore: &IgnoreRules,
    depth: usize,
    out: &mut Vec<FileEntry>,
) {
    let read = match std::fs::read_dir(dir) {
        Ok(read) => read,
        Err(_) => return,
    };
    for entry in read.flatten() {
        let path = entry.path();
        let is_dir = entry.file_type().is_ok_and(|ft| ft.is_dir());
        let display = crate::entry::path_to_string(&path);
        if ignore.is_ignored(&display, is_dir) {
            continue;
        }
        let size = if is_dir {
            0
        } else {
            entry.metadata().map(|m| m.len()).unwrap_or(0)
        };
        out.push(FileEntry::new(
            &path,
            if is_dir {
                EntryKind::Folder
            } else {
                EntryKind::File
            },
            size,
        ));
        if is_dir {
            if let Some(max_depth) = options.max_depth {
                if depth >= max_depth {
                    continue;
                }
            }
            walk_one(&path, options, ignore, depth + 1, out);
        }
    }
}

/// The lab fixture tree as an index snapshot (lab uses fixture tree).
pub fn fixture_tree_snapshot() -> IndexSnapshot {
    let files = zug_lab::fixtures::realistic_tree_files();
    let entries = files
        .iter()
        .map(|file| {
            let kind = match file.kind {
                zug_lab::fixtures::FileKind::Folder => EntryKind::Folder,
                zug_lab::fixtures::FileKind::File => EntryKind::File,
            };
            let mut entry = FileEntry::new(std::path::Path::new(&file.path), kind, file.size_bytes);
            entry.modified_unix = crate::lab_now() - (file.modified_days_ago as i64) * 86_400;
            entry
        })
        .collect::<Vec<_>>();
    IndexSnapshot::new(entries, "C:")
}

/// A live watch handle (fallback ReadDirectoryChangesW equivalent).
pub struct WatchHandle {
    cancel: Arc<AtomicBool>,
    _thread: Option<std::thread::JoinHandle<()>>,
}

impl WatchHandle {
    /// Whether the watcher is still running.
    pub fn is_running(&self) -> bool {
        !self.cancel.load(Ordering::Relaxed)
    }
}

impl Drop for WatchHandle {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Watches paths for changes, invoking the callback with changed paths.
pub fn watch_paths<F>(paths: &[PathBuf], on_change: F) -> WatchHandle
where
    F: Fn(Vec<PathBuf>) + Send + Sync + 'static,
{
    use notify::{Config, PollWatcher, RecursiveMode, Watcher};
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_flag = Arc::clone(&cancel);
    let on_change = Arc::new(on_change);
    let callback = Arc::clone(&on_change);
    let paths = paths.to_owned();
    let thread = std::thread::Builder::new()
        .name("zug-index-watcher".to_owned())
        .spawn(move || {
            let (tx, rx) = std::sync::mpsc::channel();
            let tx = Arc::new(tx);
            let tx_clone = Arc::clone(&tx);
            let config = Config::default().with_poll_interval(std::time::Duration::from_secs(1));
            let mut watcher = match PollWatcher::new(
                move |result| {
                    if let Ok(event) = result {
                        let _ = tx_clone.send(event);
                    }
                },
                config,
            ) {
                Ok(watcher) => watcher,
                Err(_) => return,
            };
            for path in &paths {
                let _ = watcher.watch(path, RecursiveMode::Recursive);
            }
            while !cancel_flag.load(Ordering::Relaxed) {
                let mut changed = Vec::new();
                let deadline = std::time::Instant::now() + std::time::Duration::from_millis(200);
                while std::time::Instant::now() < deadline {
                    match rx.recv_timeout(std::time::Duration::from_millis(50)) {
                        Ok(event) => {
                            for path in event.paths {
                                changed.push(path);
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            if cancel_flag.load(Ordering::Relaxed) {
                                break;
                            }
                            if changed.is_empty() {
                                continue;
                            }
                            break;
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                            return;
                        }
                    }
                }
                if !changed.is_empty() {
                    let mut seen = std::collections::HashSet::new();
                    changed.retain(|p| seen.insert(p.clone()));
                    callback(changed);
                }
            }
        })
        .ok();
    WatchHandle {
        cancel,
        _thread: thread,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn temp_dir(tag: &str) -> PathBuf {
        // Unique per test (tag + pid + tick) so parallel tests never
        // share a directory. Tests do not delete their directories:
        // the OS temp dir is the scratch space and the contents are
        // tiny (a handful of files per test).
        let dir = std::env::temp_dir().join(format!(
            "zug-index-walker-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn write(dir: &Path, name: &str, contents: &str) {
        let mut file = std::fs::File::create(dir.join(name)).expect("create");
        file.write_all(contents.as_bytes()).expect("write");
    }

    fn rooted_defaults(dir: &Path) -> IgnoreRules {
        // Rooted at the fixture dir so the `AppData\\Local\\Temp`
        // default never swallows the fixture tree itself (temp dirs
        // live under Temp by construction).
        let mut rules = IgnoreRules::with_defaults();
        rules.root = crate::entry::path_to_string(dir);
        rules
    }

    #[test]
    fn walk_collects_files_and_folders() {
        let dir = temp_dir("walk-basic");
        write(&dir, "a.txt", "a");
        std::fs::create_dir_all(dir.join("sub")).expect("subdir");
        write(&dir.join("sub"), "b.txt", "bb");
        let options = WalkOptions::single(vec![dir.clone()]);
        let entries = walk_roots(&options, &rooted_defaults(&dir));
        let names: Vec<String> = entries.iter().map(|e| e.file_name()).collect();
        assert!(names.contains(&"a.txt".to_owned()));
        assert!(names.contains(&"sub".to_owned()));
        assert!(names.contains(&"b.txt".to_owned()));
    }

    #[test]
    fn walk_respects_ignore_and_max_depth() {
        let dir = temp_dir("walk-ignore");
        write(&dir, "keep.txt", "k");
        std::fs::create_dir_all(dir.join("target")).expect("target");
        write(&dir.join("target"), "skip.bin", "s");
        std::fs::create_dir_all(dir.join("deep").join("deeper")).expect("deep");
        write(&dir.join("deep").join("deeper"), "deep.txt", "d");
        let options = WalkOptions {
            roots: vec![dir.clone()],
            max_depth: Some(1),
            threads: 1,
            follow_symlinks: false,
        };
        let entries = walk_roots(&options, &rooted_defaults(&dir));
        let names: Vec<String> = entries.iter().map(|e| e.file_name()).collect();
        assert!(names.contains(&"keep.txt".to_owned()));
        assert!(!names.contains(&"skip.bin".to_owned()));
        assert!(!names.contains(&"deep.txt".to_owned()));
    }

    #[test]
    fn fixture_tree_has_fifty_thousand_entries() {
        let snapshot = fixture_tree_snapshot();
        assert_eq!(snapshot.len(), zug_lab::fixtures::REALISTIC_TREE_COUNT);
        assert!(snapshot.file_count() > 0);
        assert!(snapshot
            .find_by_path(r"C:\Users\dev\Documents\Invoices\invoice-2025-01.pdf")
            .is_some());
    }

    #[test]
    fn watch_handle_starts_running() {
        let dir = temp_dir("watch");
        let handle = watch_paths(std::slice::from_ref(&dir), |_| {});
        assert!(handle.is_running());
        drop(handle);
    }
}
