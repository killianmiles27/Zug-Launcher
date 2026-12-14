//! Integration tests for `zug-config` (DATA-01).
//!
//! Every test uses its own temp dir so parallel runs never share state.
//! Temp dirs are left for the OS temp cleaner (they are small; this keeps
//! the tests free of any deletion logic).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use zug_config::{ConfigFile, ConfigStore, ConfigWatcher, ReloadEvent};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Creates a fresh temp dir for one test.
fn temp_dir(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "zug-config-{tag}-{}-{n}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_file(dir: &Path, name: &str, contents: &str) {
    fs::write(dir.join(name), contents).unwrap();
}

fn read_file(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).unwrap()
}

/// Receives the next event, skipping any unrelated burst by looping until a
/// matching predicate holds. Panics on timeout so flakes are obvious.
fn recv_until(
    watcher: &ConfigWatcher,
    mut matches: impl FnMut(&ReloadEvent) -> bool,
    label: &str,
) -> ReloadEvent {
    let deadline = Duration::from_secs(5);
    let start = std::time::Instant::now();
    loop {
        let remaining = deadline
            .checked_sub(start.elapsed())
            .unwrap_or(Duration::from_millis(1));
        match watcher.recv_timeout(remaining) {
            Ok(ev) if matches(&ev) => return ev,
            Ok(_) => {
                if start.elapsed() >= deadline {
                    panic!("timed out waiting for {label}");
                }
            }
            Err(_) => panic!("timed out waiting for {label}"),
        }
    }
}

#[test]
fn missing_files_yield_defaults() {
    let dir = temp_dir("defaults");
    let store = ConfigStore::new(&dir);
    let snap = store.snapshot();
    assert_eq!(snap.app.hotkey, "Alt+Space");
    assert_eq!(snap.app.theme, "system");
    assert!(snap.snippets.is_empty());
    assert!(snap.quicklinks.is_empty());
    assert!(snap.providers.is_empty());
    // Explicit reload agrees.
    let reloaded = store.reload().unwrap();
    assert_eq!(reloaded, snap);
}

#[test]
fn ensure_defaults_creates_templates_without_overwriting() {
    let dir = temp_dir("ensure");
    let store = ConfigStore::new(&dir);
    store.ensure_defaults().unwrap();
    for f in ConfigFile::all() {
        assert!(dir.join(f.filename()).exists(), "missing {}", f.filename());
    }
    // Templates are commented.
    assert!(read_file(&dir, "config.toml").contains("# Zug Launcher"));
    // Customise one file, call again, assert untouched.
    write_file(&dir, "config.toml", "hotkey = \"Ctrl+Space\"\n");
    store.ensure_defaults().unwrap();
    assert_eq!(read_file(&dir, "config.toml"), "hotkey = \"Ctrl+Space\"\n");
    assert_eq!(store.reload().unwrap().app.hotkey, "Ctrl+Space");
}

#[test]
fn programmatic_save_preserves_comments_and_unknown_keys() {
    let dir = temp_dir("preserve");
    write_file(
        &dir,
        "config.toml",
        "# My header comment\n# Second line\n\nhotkey = \"Alt+Space\"\nunknown_future_key = 42\n",
    );
    let store = ConfigStore::new(&dir);
    let snap = store
        .save_app(&zug_config::AppConfig {
            hotkey: "Ctrl+Space".to_string(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(snap.app.hotkey, "Ctrl+Space");
    let text = read_file(&dir, "config.toml");
    assert!(text.contains("# My header comment"), "{text}");
    assert!(text.contains("# Second line"), "{text}");
    assert!(text.contains("unknown_future_key = 42"), "{text}");
    assert!(text.contains("Ctrl+Space"), "{text}");
}

#[test]
fn clipboard_history_toggle_loads_missing_as_off_and_saves_round_trip() {
    let dir = temp_dir("clipboard-history");
    // Existing config predating the key: comments + unknown key, no toggle.
    write_file(
        &dir,
        "config.toml",
        "# My header comment\n\nhotkey = \"Alt+Space\"\nunknown_future_key = 42\n",
    );
    let store = ConfigStore::new(&dir);
    assert!(
        !store.snapshot().app.clipboard_history_enabled,
        "missing key must load as off"
    );
    // Saving defaults writes the explicit top-level false, preserving the rest.
    let snap = store.save_app(&zug_config::AppConfig::default()).unwrap();
    assert!(!snap.app.clipboard_history_enabled);
    let text = read_file(&dir, "config.toml");
    assert!(text.contains("clipboard_history_enabled = false"), "{text}");
    assert!(text.contains("# My header comment"), "{text}");
    assert!(text.contains("unknown_future_key = 42"), "{text}");
    // Opt in through the General settings binding, save, reopen fresh.
    let entry =
        zug_config::entry_by_id("save-clipboard-history").expect("save-clipboard-history entry");
    assert_eq!(entry.page, zug_config::SettingsPage::General);
    assert_eq!(entry.title, "Save clipboard history");
    let mut model = zug_config::SettingsModel::new(store.snapshot().app);
    assert!(model.apply_bool(entry, true));
    let snap = store.save_app(&model.config).unwrap();
    assert!(snap.app.clipboard_history_enabled);
    let text = read_file(&dir, "config.toml");
    assert!(text.contains("clipboard_history_enabled = true"), "{text}");
    assert!(
        ConfigStore::new(&dir)
            .snapshot()
            .app
            .clipboard_history_enabled,
        "a fresh store reads the saved opt-in back"
    );
    // Opt back out.
    assert!(model.apply_bool(entry, false));
    let snap = store.save_app(&model.config).unwrap();
    assert!(!snap.app.clipboard_history_enabled);
    assert!(read_file(&dir, "config.toml").contains("clipboard_history_enabled = false"));
    assert!(
        !ConfigStore::new(&dir)
            .snapshot()
            .app
            .clipboard_history_enabled
    );
}

#[test]
fn snippet_save_preserves_header_comment() {
    let dir = temp_dir("snip-preserve");
    write_file(
        &dir,
        "snippets.toml",
        "# Keep me\n\n[[snippets]]\nkeyword = \"old\"\ntext = \"Old\"\n",
    );
    let store = ConfigStore::new(&dir);
    let snap = store
        .save_snippets(&[zug_config::Snippet {
            keyword: "new".to_string(),
            text: "New text".to_string(),
            description: "d".to_string(),
        }])
        .unwrap();
    assert_eq!(snap.snippets.len(), 1);
    assert_eq!(snap.snippets[0].keyword, "new");
    let text = read_file(&dir, "snippets.toml");
    assert!(text.contains("# Keep me"), "{text}");
    assert!(text.contains("keyword = \"new\""), "{text}");
    assert!(!text.contains("keyword = \"old\""), "{text}");
}

#[test]
fn quicklink_and_provider_saves_round_trip() {
    let dir = temp_dir("roundtrip");
    let store = ConfigStore::new(&dir);
    let snap = store
        .save_quicklinks(&[zug_config::Quicklink {
            name: "Docs".to_string(),
            url: "https://example.com/{argument}".to_string(),
            description: "".to_string(),
        }])
        .unwrap();
    assert_eq!(snap.quicklinks.len(), 1);
    assert_eq!(snap.quicklinks[0].name, "Docs");

    let snap = store
        .save_providers(&[zug_config::Provider {
            name: "OpenAI".to_string(),
            base_url: "https://api.openai.com/v1".to_string(),
            models: vec!["gpt-x".to_string()],
        }])
        .unwrap();
    assert_eq!(snap.providers.len(), 1);
    assert_eq!(snap.providers[0].base_url, "https://api.openai.com/v1");
    assert_eq!(snap.providers[0].models, vec!["gpt-x".to_string()]);
}

#[test]
fn saves_leave_no_temp_files() {
    let dir = temp_dir("atomic");
    let store = ConfigStore::new(&dir);
    store.ensure_defaults().unwrap();
    store
        .save_app(&zug_config::AppConfig {
            hotkey: "Ctrl+Space".to_string(),
            ..Default::default()
        })
        .unwrap();
    let names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    for n in &names {
        assert!(!n.contains(".tmp"), "leftover temp file {n}");
    }
    // Exactly the four config files (plus nothing else).
    assert_eq!(names.len(), 4, "{names:?}");
}

#[test]
fn update_document_generic_mutation_preserves_formatting() {
    use toml_edit::value;
    let dir = temp_dir("doc-mutate");
    write_file(
        &dir,
        "config.toml",
        "# Header\n\n# Inline comment\nhotkey = \"Alt+Space\" # keep this\n",
    );
    let store = ConfigStore::new(&dir);
    let snap = store
        .update_document(ConfigFile::Config, |doc| {
            doc["hotkey"] = value("Alt+Shift+Space");
        })
        .unwrap();
    assert_eq!(snap.app.hotkey, "Alt+Shift+Space");
    let text = read_file(&dir, "config.toml");
    assert!(text.contains("# Header"), "{text}");
    assert!(text.contains("# Inline comment"), "{text}");
}

#[test]
fn reload_picks_up_external_edits() {
    let dir = temp_dir("reload");
    write_file(&dir, "config.toml", "hotkey = \"Alt+Space\"\n");
    let store = Arc::new(ConfigStore::new(&dir));
    assert_eq!(store.snapshot().app.hotkey, "Alt+Space");
    // Simulated external edit (editor / dotfiles tool).
    write_file(&dir, "config.toml", "hotkey = \"Ctrl+Space\"\n");
    let snap = store.reload().unwrap();
    assert_eq!(snap.app.hotkey, "Ctrl+Space");
    assert_eq!(store.snapshot().app.hotkey, "Ctrl+Space");
}

#[test]
fn invalid_toml_keeps_last_valid_and_surfaces_parse_error() {
    let dir = temp_dir("invalid");
    write_file(&dir, "config.toml", "hotkey = \"Alt+Space\"\n");
    let store = ConfigStore::new(&dir);
    assert_eq!(store.snapshot().app.hotkey, "Alt+Space");
    write_file(&dir, "config.toml", "not = = valid\n[[[oops\n");
    let err = store.reload().unwrap_err();
    assert_eq!(err.file(), Some("config.toml"));
    // Last valid snapshot retained.
    assert_eq!(store.snapshot().app.hotkey, "Alt+Space");
}

#[test]
fn watcher_reloads_external_edits() {
    let dir = temp_dir("watch-reload");
    write_file(&dir, "config.toml", "hotkey = \"Alt+Space\"\n");
    let store = Arc::new(ConfigStore::new(&dir));
    let watcher = ConfigWatcher::start(Arc::clone(&store)).unwrap();
    // External edit.
    write_file(&dir, "config.toml", "hotkey = \"Ctrl+Space\"\n");
    let ev = recv_until(
        &watcher,
        |e| matches!(e, ReloadEvent::Updated(s) if s.app.hotkey == "Ctrl+Space"),
        "Updated with new hotkey",
    );
    match ev {
        ReloadEvent::Updated(s) => assert_eq!(s.app.hotkey, "Ctrl+Space"),
        other => panic!("unexpected event {other:?}"),
    }
    // Shared snapshot updated in place.
    assert_eq!(store.snapshot().app.hotkey, "Ctrl+Space");
}

#[test]
fn watcher_error_then_recovery() {
    let dir = temp_dir("watch-error");
    write_file(&dir, "config.toml", "hotkey = \"Alt+Space\"\n");
    let store = Arc::new(ConfigStore::new(&dir));
    let watcher = ConfigWatcher::start(Arc::clone(&store)).unwrap();

    write_file(&dir, "config.toml", "not = = valid\n[[[oops\n");
    let ev = recv_until(
        &watcher,
        |e| matches!(e, ReloadEvent::Error { .. }),
        "Error on invalid TOML",
    );
    match ev {
        ReloadEvent::Error { file, message } => {
            assert_eq!(file, "config.toml");
            assert!(!message.is_empty());
        }
        other => panic!("unexpected event {other:?}"),
    }
    // Invalid edit must not clobber good state.
    assert_eq!(store.snapshot().app.hotkey, "Alt+Space");

    // Fix the file: watcher recovers.
    write_file(&dir, "config.toml", "hotkey = \"Alt+Shift+Space\"\n");
    let ev = recv_until(
        &watcher,
        |e| matches!(e, ReloadEvent::Updated(s) if s.app.hotkey == "Alt+Shift+Space"),
        "Updated after fixing TOML",
    );
    match ev {
        ReloadEvent::Updated(s) => assert_eq!(s.app.hotkey, "Alt+Shift+Space"),
        other => panic!("unexpected event {other:?}"),
    }
    assert_eq!(store.snapshot().app.hotkey, "Alt+Shift+Space");
}

// --- DATA-02: folder sync (conflict + backup preservation) ---

use zug_config::sync::{sync_dirs, FileSyncOutcome};

/// Writes `contents` to `path` and stamps it with an explicit mtime.
fn write_with_mtime(path: &Path, contents: &str, secs: u64) {
    write_file(
        path.parent().unwrap(),
        path.file_name().unwrap().to_str().unwrap(),
        contents,
    );
    let when = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs);
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

#[test]
fn folder_sync_pushes_new_file_to_synced_folder() {
    let local = temp_dir("sync-push-local");
    let remote = temp_dir("sync-push-remote");
    write_with_mtime(&local.join("config.toml"), "hotkey = \"Alt+Space\"\n", 100);
    let report = sync_dirs(&local, &remote).unwrap();
    assert!(report.outcomes.iter().any(|o| matches!(
        o,
        FileSyncOutcome::Pushed {
            file: zug_config::ConfigFile::Config,
            ..
        }
    )));
    assert_eq!(
        read_file(&remote, "config.toml"),
        "hotkey = \"Alt+Space\"\n"
    );
    assert!(!report.has_conflicts());
}

#[test]
fn folder_sync_pulls_new_remote_file_and_noops_when_identical() {
    let local = temp_dir("sync-pull-local");
    let remote = temp_dir("sync-pull-remote");
    write_with_mtime(
        &remote.join("snippets.toml"),
        "[[snippets]]\nkeyword = \"hi\"\n",
        100,
    );
    let report = sync_dirs(&local, &remote).unwrap();
    assert!(report.outcomes.iter().any(|o| matches!(
        o,
        FileSyncOutcome::Pulled {
            file: zug_config::ConfigFile::Snippets,
            ..
        }
    )));
    assert_eq!(
        read_file(&local, "snippets.toml"),
        "[[snippets]]\nkeyword = \"hi\"\n"
    );
    // Second pass with identical bytes on both sides is a no-op.
    let report = sync_dirs(&local, &remote).unwrap();
    assert_eq!(report.copies(), 0);
    assert!(!report.has_conflicts());
}

#[test]
fn folder_sync_last_write_wins_and_backs_up_the_loser() {
    let local = temp_dir("sync-lww-local");
    let remote = temp_dir("sync-lww-remote");
    // Local is newer, so local wins and the remote loser is backed up.
    write_with_mtime(&local.join("config.toml"), "hotkey = \"Ctrl+Space\"\n", 200);
    write_with_mtime(&remote.join("config.toml"), "hotkey = \"Alt+Space\"\n", 100);
    let report = sync_dirs(&local, &remote).unwrap();
    assert!(report.has_conflicts());
    match &report.outcomes[0] {
        FileSyncOutcome::ConflictResolved {
            file,
            winner,
            backup,
        } => {
            assert_eq!(*file, zug_config::ConfigFile::Config);
            assert_eq!(*winner, zug_config::sync::SyncSide::Local);
            // The loser's bytes survive in the conflict backup.
            assert_eq!(fs::read(backup).unwrap(), b"hotkey = \"Alt+Space\"\n");
            let name = backup.file_name().unwrap().to_string_lossy().into_owned();
            assert!(
                name.contains(".conflict.") && name.ends_with(".bak"),
                "{name}"
            );
        }
        other => panic!("expected conflict, got {other:?}"),
    }
    // Both sides now hold the winner's bytes.
    assert_eq!(
        read_file(&local, "config.toml"),
        "hotkey = \"Ctrl+Space\"\n"
    );
    assert_eq!(
        read_file(&remote, "config.toml"),
        "hotkey = \"Ctrl+Space\"\n"
    );
}

#[test]
fn folder_sync_remote_newer_wins_and_keeps_revision_stamp() {
    let local = temp_dir("sync-remote-local");
    let remote = temp_dir("sync-remote-remote");
    write_with_mtime(&local.join("quicklinks.toml"), "old = true\n", 100);
    write_with_mtime(&remote.join("quicklinks.toml"), "new = true\n", 300);
    let report = sync_dirs(&local, &remote).unwrap();
    assert!(report.has_conflicts());
    assert_eq!(read_file(&local, "quicklinks.toml"), "new = true\n");
    // The loser is preserved next to the local file.
    let backups: Vec<_> = fs::read_dir(&local)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".conflict.") && n.ends_with(".bak"))
        .collect();
    assert_eq!(backups.len(), 1, "one conflict backup: {backups:?}");
    // The revision manifest records the sync for the next resolution round.
    assert!(fs::read_to_string(remote.join("zug-sync.toml"))
        .unwrap()
        .contains("quicklinks.toml"));
}
