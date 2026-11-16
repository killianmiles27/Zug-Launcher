//! File search & instant MFT/USN indexer (`zug-index`, FILE-01..10).
//!
//! Modules:
//! * [`entry`] — indexed file model (FILE-01/02).
//! * [`usn`] — pure NTFS USN buffer parser (FILE-01, no Win32).
//! * [`volume`] — Win32 volume/USN reader (FILE-01, dry-run gated).
//! * [`walker`] — non-admin parallel walk + change watching (FILE-01).
//! * [`protocol`] — `zug-indexer` named-pipe protocol (FILE-01).
//! * [`service`] — `zug-indexer` SCM service scaffold (FILE-01).
//! * [`store`] — SQLite index persistence (FILE-01/10).
//! * [`metadata`] — Search Files details/metadata extractor (FILE-02).
//! * [`root_rank`] — Files-in-root toggle + ranking gate (FILE-03).
//! * [`query`] — `ext:`/`kind:`/`in:`/`modified:`/`size:` syntax (FILE-04).
//! * [`ignore`] — `.gitignore`/`.zugignore` + defaults (FILE-05).
//! * [`preview`] — Quick Look preview dispatcher (FILE-07).
//! * [`actions`] — File actions catalog + executors (FILE-08).
//! * [`drag`] — Drag out of launcher (FILE-09).
//! * [`scopes`] — Index scopes & removable drives (FILE-10).
//! * [`search`] — Search Files orchestration (FILE-02..05/10).

pub mod actions;
pub mod content;
pub mod drag;
pub mod entry;
pub mod ignore;
pub mod metadata;
pub mod preview;
pub mod protocol;
pub mod query;
pub mod root_rank;
pub mod scopes;
pub mod search;
pub mod service;
pub mod store;
pub mod usn;
pub mod volume;
pub mod walker;

pub use actions::{
    actions_for, compress_plan, copy_path_forward, copy_path_quoted, copy_path_wsl, crc32,
    execute_plan, plan_action, recycle_error, rename_entry, run_action, stored_zip_member,
    utf16_bytes, zip_archive_name, FileAction, FileActionPlan, ACTION_COMPRESS, ACTION_COPY_FILE,
    ACTION_COPY_PATH, ACTION_COPY_PATH_FORWARD, ACTION_COPY_PATH_WSL, ACTION_OPEN,
    ACTION_OPEN_WITH, ACTION_PROPERTIES, ACTION_QUICKLINK, ACTION_RECYCLE, ACTION_RENAME,
    ACTION_REVEAL, ACTION_SEND_AI, ACTION_TERMINAL, ACTION_VSCODE,
};
pub use content::{windows_search_query, ContentHit, ContentIndex, Highlight, MAX_CONTENT_BYTES};
pub use drag::{begin_drag, decode_cf_hdrop, drag_effects, serialize_cf_hdrop, DragPayload};
pub use entry::{extension_of, is_vendor_path, parent_dir_of, EntryKind, FileEntry, IndexSnapshot};
pub use ignore::{default_excludes, glob_match, normalize_path, IgnorePattern, IgnoreRules};
pub use metadata::{
    extract_details, format_bytes, format_relative_time, image_dimensions, parse_git_porcelain,
    recently_used, FileDetails, FileRowViewModel, GitStatus,
};
pub use preview::{mp4_duration_secs, preview_for, render_markdown, PreviewKind, QuickLookPreview};
pub use protocol::{
    answer_request, decode_request, decode_response, encode_request, encode_response,
    handle_stream, pipe_client_query, read_frame, serve_one_client, write_frame, IndexHit,
    IndexRequest, IndexResponse, ProtocolError, MAX_FRAME_BYTES, MAX_LIMIT, MAX_QUERY_BYTES,
    PIPE_NAME, PROTOCOL_VERSION,
};
pub use query::{
    is_audio_ext, is_doc_ext, is_image_ext, is_video_ext, parse_query, parse_size_bytes,
    rank_entries, FileQuery, KindFilter, ModifiedFilter, SizeComparison, SizeFilter,
};
pub use root_rank::{depth_penalty, files_above_commands, root_files_for_query, RootSearchConfig};
pub use scopes::{
    drive_kind_for, enumerate_volumes, parse_device_change, parse_device_change_hdr,
    parse_logical_drives, unit_mask_letters, DeviceChange, DriveKind, IndexScope, VolumeInfo,
};
pub use search::{
    apply_scopes, search_files, search_files_with_headers, SearchFilesHit, SearchFilesOptions,
};
pub use service::{
    install_service, is_elevated, uninstall_service, ServiceInstallPlan, SERVICE_NAME,
};
pub use store::IndexStore;
pub use usn::{
    filetime_to_unix, index_by_frn, normalize_frn, parse_usn_buffer, parse_usn_record,
    resolve_all_paths, resolve_path, unix_to_filetime, UsnParseError, UsnRecord, ROOT_FRN,
};
pub use volume::{
    enumerate_volume_usn, parse_journal_data_v0, query_usn_journal, read_usn_journal, JournalInfo,
    VolumeError,
};
pub use walker::{fixture_tree_snapshot, walk_roots, watch_paths, WalkOptions};

pub fn crate_name() -> &'static str {
    "zug-index"
}

/// Fixed lab clock anchor (unix seconds). Lab never reads the wall
/// clock (AGENTS.md §4.5); callers that need `now` pass it in.
pub const LAB_NOW: i64 = 1_736_000_000;

/// Lab `now` (unix seconds) for deterministic tests/defaults.
pub fn lab_now() -> i64 {
    LAB_NOW
}

/// Test-only lock serializing updates of process-wide `ZUG_DRY_RUN`.
///
/// Mirrors `zug-platform` / `zug-search` test locks: every test that
/// flips `ZUG_DRY_RUN` or `ZUG_LAB` must hold this lock.
#[cfg(test)]
pub(crate) static DRY_RUN_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
