//! FILE-01 — `zug-indexer.exe`, the elevated NTFS MFT + USN journal server.
//!
//! The binary that `crates/zug-index/src/service.rs`
//! (`SERVICE_NAME = "zug-indexer"`) launches through the Service
//! Control Manager. It opens `\\.\C:` (admin only), enumerates the MFT
//! with `FSCTL_ENUM_USN_DATA`, tails the USN journal with
//! `FSCTL_READ_USN_JOURNAL`, persists rows in `index.db`, and answers
//! UI queries over `\\.\pipe\zug-indexer` (see
//! [`zug_index::protocol`]) with a pipe DACL that grants Authenticated
//! Users read/write so standard-user `zug.exe` can query the
//! LocalSystem service over the named pipe.
//!
//! Modes (see [`usage`]):
//! * `--scan-once` — one MFT scan, then exit. Prints entries, elapsed
//!   ms and the DB path. Without `--allow-fallback` a volume error is
//!   fatal and is printed verbatim, so an elevated admin run proves
//!   the real `\\.\C:` `FSCTL_ENUM_USN_DATA` call.
//! * `--console` — initial scan + background USN tail + pipe server
//!   until Ctrl+C (interactive debugging without SCM).
//! * no args (or `--service`) — SCM service. Registers
//!   `StartServiceCtrlDispatcherW` + `RegisterServiceCtrlHandlerExW`
//!   with `SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN`, reports
//!   `SERVICE_RUNNING`, serves the pipe, tails the journal, and shuts
//!   down cleanly on `SERVICE_CONTROL_STOP`.
//!
//! Install (elevated, user step — never from tests, AGENTS.md §2.3):
//! `sc.exe create zug-indexer binPath= "zug-indexer.exe" start= auto
//! obj= LocalSystem` (see `ServiceInstallPlan::command_line`).
//!
//! Dry-run / lab (AGENTS.md §2.4): every mode first asks
//! `zug_platform::skip_if_dry_run`. In dry-run the binary records the
//! SCM / `CreateFileW` / `CreateNamedPipeW` intents and exits without
//! touching SCM, `\\.\C:`, or the real DB. Unit tests only exercise
//! the pure helpers ([`parse_args`], [`pipe_security_descriptor`],
//! [`choose_db_path`]) and never start SCM or a volume handle.

// The binary is a Windows GUI-subsystem app so the SCM never flashes a
// console window at boot. `--console` / `--help` attach the launching console
// explicitly (see [`attach_console`]).
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[cfg(windows)]
use windows::Win32::Foundation::HANDLE;
#[cfg(windows)]
use windows::Win32::System::IO::OVERLAPPED;

use zug_index::protocol::{
    answer_request, decode_request, encode_response, read_frame, write_frame, PIPE_NAME,
};
use zug_index::service::SERVICE_NAME;
use zug_index::store::IndexStore;
use zug_index::usn::UsnRecord;
use zug_index::volume::{enumerate_volume_usn, query_usn_journal, read_usn_journal, VolumeError};
use zug_index::walker::{walk_roots, WalkOptions};
use zug_index::{IgnoreRules, IndexSnapshot};

/// Default volume (system drive).
pub const DEFAULT_VOLUME: &str = "C:";
/// `ERROR_ACCESS_DENIED` (5): non-elevated `\\.\C:` open.
pub const ERROR_ACCESS_DENIED: u32 = 5;
/// `ERROR_CALL_NOT_IMPLEMENTED` (120): handler return for unhandled controls.
pub const ERROR_CALL_NOT_IMPLEMENTED: u32 = 120;

/// Short usage (also `--help` output).
pub fn usage() -> &'static str {
    concat!(
        "zug-indexer [--scan-once|--console|--service] [--volume <vol>] [--allow-fallback] [--db <path>]\n",
        "  (no args)  run as Windows service when launched by SCM\n",
        "  --scan-once  one MFT scan, then exit (entries, elapsed_ms, db)\n",
        "  --console    scan + USN tail + pipe server until Ctrl+C\n",
        "  --allow-fallback  on access-denied, index %USERPROFILE% instead\n",
        "  --volume <vol>  NTFS volume (default C:)\n",
        "  --db <path>     override index.db path (default %ProgramData%\\Zug\\index.db)\n",
        "  Pipe: \\\\.\\pipe\\zug-indexer  (Authenticated Users read/write)\n",
    )
}

/// Run mode selected by [`parse_args`].
#[derive(Clone, Debug, PartialEq, Eq)]
enum Mode {
    ScanOnce,
    Console,
    Service,
    Help,
}

/// Parsed CLI (plain value; `--help` wins over every other flag).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Cli {
    mode: Mode,
    volume: String,
    allow_fallback: bool,
    db_path: Option<PathBuf>,
}

impl Default for Cli {
    fn default() -> Self {
        Self {
            mode: Mode::Service,
            volume: DEFAULT_VOLUME.to_owned(),
            allow_fallback: false,
            db_path: None,
        }
    }
}

/// Parses CLI tokens (without the program name). Pure — never reads
/// the environment and never touches SCM or volumes. Errors are the
/// usage text (caller prints them and exits 2).
fn parse_args(args: &[String]) -> Result<Cli, String> {
    let mut cli = Cli::default();
    let mut want_scan = false;
    let mut want_console = false;
    let mut want_service = false;
    let mut want_help = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        index += 1;
        match arg.as_str() {
            "--scan-once" => want_scan = true,
            "--console" => want_console = true,
            "--service" => want_service = true,
            "--allow-fallback" => cli.allow_fallback = true,
            "--help" | "-h" | "/?" => want_help = true,
            "--volume" => {
                let Some(value) = args.get(index) else {
                    return Err(format!("missing value for --volume\n{}", usage()));
                };
                if value.is_empty() {
                    return Err(format!("empty value for --volume\n{}", usage()));
                }
                cli.volume = value.clone();
                index += 1;
            }
            "--db" | "--db-path" => {
                let Some(value) = args.get(index) else {
                    return Err(format!("missing value for {arg}\n{}", usage()));
                };
                if value.is_empty() {
                    return Err(format!("empty value for {arg}\n{}", usage()));
                }
                cli.db_path = Some(PathBuf::from(value));
                index += 1;
            }
            _ => {
                if let Some(value) = arg.strip_prefix("--volume=") {
                    if value.is_empty() {
                        return Err(format!("empty value for --volume\n{}", usage()));
                    }
                    cli.volume = value.to_owned();
                } else if let Some(value) = arg.strip_prefix("--db=") {
                    if value.is_empty() {
                        return Err(format!("empty value for --db\n{}", usage()));
                    }
                    cli.db_path = Some(PathBuf::from(value));
                } else if let Some(value) = arg.strip_prefix("--db-path=") {
                    if value.is_empty() {
                        return Err(format!("empty value for --db-path\n{}", usage()));
                    }
                    cli.db_path = Some(PathBuf::from(value));
                } else {
                    return Err(format!("unknown argument: {arg}\n{}", usage()));
                }
            }
        }
    }
    if want_help {
        cli.mode = Mode::Help;
        return Ok(cli);
    }
    let modes = u8::from(want_scan) + u8::from(want_console) + u8::from(want_service);
    if modes > 1 {
        return Err(format!(
            "--scan-once, --console and --service are exclusive\n{}",
            usage()
        ));
    }
    cli.mode = if want_scan {
        Mode::ScanOnce
    } else if want_console {
        Mode::Console
    } else {
        Mode::Service
    };
    Ok(cli)
}

/// `base\Zug\index.db` (the on-disk layout for both roots).
fn db_path_in(base: &Path) -> PathBuf {
    base.join("Zug").join("index.db")
}

/// Picks the `index.db` path. Pure (writability is an input, not a
/// probe) so tests never touch the filesystem:
/// * `--db` override always wins.
/// * `--console`: `%ProgramData%\Zug\index.db`, falling back to
///   `%LOCALAPPDATA%\Zug\index.db` when ProgramData is not writable.
/// * service: `%ProgramData%\Zug\index.db` whenever `%ProgramData%`
///   exists (the open then surfaces the real Win32 error if the
///   service truly cannot persist there); `%LOCALAPPDATA%` only when
///   ProgramData is unset.
fn choose_db_path(
    program_data: Option<PathBuf>,
    local_app_data: Option<PathBuf>,
    program_data_writable: bool,
    db_override: Option<PathBuf>,
    is_console: bool,
) -> PathBuf {
    if let Some(path) = db_override {
        return path;
    }
    if is_console {
        if program_data_writable {
            if let Some(base) = program_data {
                return db_path_in(&base);
            }
        }
        if let Some(base) = local_app_data {
            return db_path_in(&base);
        }
        if let Some(base) = program_data {
            return db_path_in(&base);
        }
        PathBuf::from("index.db")
    } else {
        if let Some(base) = program_data {
            return db_path_in(&base);
        }
        if let Some(base) = local_app_data {
            return db_path_in(&base);
        }
        PathBuf::from("index.db")
    }
}

/// `%ProgramData%` (None when unset/empty).
fn program_data_dir() -> Option<PathBuf> {
    std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

/// `%LOCALAPPDATA%` (None when unset/empty).
fn local_app_data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

/// Opens (creating) the store at the chosen path. `is_console`
/// selects the ProgramData→LocalAppData fallback (see
/// [`choose_db_path`]); the writable probe is a `create_dir_all` on
/// `%ProgramData%\Zug` (the directory is needed either way).
fn open_store(
    is_console: bool,
    db_override: Option<&Path>,
) -> Result<(IndexStore, PathBuf), String> {
    let program_data = program_data_dir();
    let local_app_data = local_app_data_dir();
    let override_path = db_override.map(PathBuf::from);
    // An override never probes ProgramData: picking it must not
    // create `%ProgramData%\Zug` as a side effect.
    let program_data_writable = override_path.is_none()
        && program_data.as_ref().is_some_and(|base| {
            std::fs::create_dir_all(db_path_in(base).parent().unwrap_or(base)).is_ok()
        });
    let db_path = choose_db_path(
        program_data,
        local_app_data,
        program_data_writable,
        override_path,
        is_console,
    );
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("create {}: {err}", parent.display()))?;
    }
    let store =
        IndexStore::open(&db_path).map_err(|err| format!("open {}: {err}", db_path.display()))?;
    Ok((store, db_path))
}

/// SDDL for `\\.\pipe\zug-indexer`: LocalSystem + Administrators
/// get full control (`GA`), Authenticated Users get an explicit
/// mask `0x0012018B` (`FILE_READ_DATA | FILE_WRITE_DATA |
/// FILE_READ_EA | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES |
/// READ_CONTROL | SYNCHRONIZE`) so standard-user `zug.exe` can
/// query the LocalSystem service without `FILE_CREATE_PIPE_INSTANCE`
/// (`0x0004`) or `FILE_WRITE_EA`/`APPEND_DATA`. The binary feeds
/// this to `ConvertStringSecurityDescriptorToSecurityDescriptorW`
/// and hands the result to `CreateNamedPipeW` (see `PipeSecurity`).
///
/// The last ACE names the account the server itself runs as
/// ([`current_user_sid`]) with `GA`. Every instance after the first is a
/// separate `CreateNamedPipeW` call that is gated on
/// `FILE_CREATE_PIPE_INSTANCE` in the **pipe's own DACL**, and the hardened
/// AU ACE deliberately omits that right: without this ACE a `--console` run
/// by a standard user could create exactly one instance, answer one query
/// and then go deaf (every spare fails with `ERROR_ACCESS_DENIED`, os
/// error 5, and nothing is left listening). It grants the server account
/// nothing it does not already have — `SY`/`BA` already carry `GA`, and a
/// user-run console server is that user's own pipe — while every other
/// standard user stays limited to the AU mask. When the token cannot be
/// queried the ACE is omitted (unchanged, hardened SDDL).
fn pipe_security_descriptor() -> String {
    let mut sddl = String::from("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x0012018b;;;AU)");
    if let Some(sid) = current_user_sid() {
        sddl.push_str(&format!("(A;;GA;;;{sid})"));
    }
    sddl
}

/// SDDL string form of the SID that owns this process's token
/// (`S-1-5-21-…`), or `None` when the token cannot be queried.
///
/// Used only to name the server account in [`pipe_security_descriptor`], so a
/// run that is not LocalSystem can still create the spare pipe instances it
/// owns. Failures are not fatal: the hardened SDDL stays valid without it.
#[cfg(windows)]
fn current_user_sid() -> Option<String> {
    use std::ffi::c_void;

    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // SAFETY: `token` is a real handle owned here and closed exactly once on
    // every path; the `TOKEN_USER` buffer is sized by the first
    // `GetTokenInformation` call and reused for the second; the SID string is
    // allocated by `ConvertSidToStringSidW` and freed exactly once here.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut needed = 0u32;
        // First call only learns the size (it fails with ERROR_INSUFFICIENT_BUFFER).
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        let words = (needed as usize).div_ceil(std::mem::size_of::<usize>());
        if words == 0 {
            let _ = CloseHandle(token);
            return None;
        }
        // `usize` storage keeps `TOKEN_USER` (and the SID behind it) aligned.
        let mut buffer = vec![0usize; words];
        let queried = GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast::<c_void>()),
            needed,
            &mut needed,
        );
        let _ = CloseHandle(token);
        queried.ok()?;
        let user = &*(buffer.as_ptr().cast::<TOKEN_USER>());
        let mut text = PWSTR::null();
        if ConvertSidToStringSidW(user.User.Sid, &mut text).is_err() {
            return None;
        }
        let sid = text.to_string().ok().filter(|sid| !sid.is_empty());
        let _ = LocalFree(Some(HLOCAL(text.0.cast::<c_void>())));
        sid
    }
}

#[cfg(not(windows))]
fn current_user_sid() -> Option<String> {
    None
}

/// Whether a volume error is the non-elevated open failure that
/// `--allow-fallback` degrades to a `%USERPROFILE%` walk.
fn is_access_denied(error: &VolumeError) -> bool {
    matches!(error, VolumeError::Win32(ERROR_ACCESS_DENIED))
}

/// Where an initial scan got its rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScanSource {
    Mft,
    FallbackWalk,
}

impl ScanSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Mft => "mft",
            Self::FallbackWalk => "fallback-walk",
        }
    }
}

/// Result of one initial scan.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ScanOutcome {
    entries: i64,
    elapsed_ms: u64,
    source: ScanSource,
    db_path: PathBuf,
    /// Journal `(journal_id, next_usn)` sampled BEFORE MFT
    /// enumeration so changes during the scan are not missed when
    /// tailing starts (`None` when unavailable / fallback walk).
    journal: Option<(u64, i64)>,
}

/// Prunes stale rows for `volume`, then applies `records`, in ONE
/// transaction. Used for full MFT rebuilds (initial scan + tailer rebuild):
/// files deleted while the service was offline disappear instead of staying
/// indexed forever, while a rebuild that fails half-way rolls the prune back
/// (the old index survives) instead of wiping the volume.
fn prune_and_apply(
    store: &mut IndexStore,
    records: &[UsnRecord],
    volume: &str,
) -> Result<(), String> {
    store
        .rebuild_volume(volume, records)
        .map(|_| ())
        .map_err(|err| format!("rebuild rows for {volume}: {err}"))
}

/// Runs one MFT enumeration for `volume` (or the fallback walk when
/// the volume open is access-denied and `allow_fallback` is set).
/// Dry-run defensively: records the intents and returns an empty
/// outcome without a volume handle. Non-fallback volume errors are
/// returned as verbatim text (the elevated proof line).
fn run_initial_scan(
    volume: &str,
    allow_fallback: bool,
    store: &mut IndexStore,
    db_path: &Path,
) -> Result<ScanOutcome, String> {
    let started = std::time::Instant::now();
    if zug_platform::skip_if_dry_run(
        "CreateFileW",
        format!("lpFileName=\\\\.\\{volume} dwDesiredAccess=0 share=FILE_SHARE_READ|FILE_SHARE_WRITE dwCreationDisposition=OPEN_EXISTING"),
    ) {
        let _ = zug_platform::skip_if_dry_run(
            "DeviceIoControl(FSCTL_ENUM_USN_DATA)",
            format!("volume={volume:?} start_frn=0"),
        );
        return Ok(ScanOutcome {
            entries: 0,
            elapsed_ms: 0,
            source: ScanSource::Mft,
            db_path: db_path.to_path_buf(),
            journal: None,
        });
    }
    // Sample the journal cursor BEFORE enumerating: changes made
    // during the (seconds-long) enumeration must be tailed, not
    // lost between enumeration and tailer start.
    let journal_before = query_usn_journal(volume).ok();
    match enumerate_volume_usn(volume, 0) {
        Ok(records) => {
            // Full MFT rebuild: prune stale rows for this volume so
            // offline deletions disappear, then apply the snapshot.
            prune_and_apply(store, &records, volume)?;
            let entries = store
                .count()
                .map_err(|err| format!("count after MFT scan: {err}"))?;
            Ok(ScanOutcome {
                entries,
                elapsed_ms: started.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
                source: ScanSource::Mft,
                db_path: db_path.to_path_buf(),
                journal: journal_before.map(|info| (info.journal_id, info.next_usn)),
            })
        }
        Err(error) if allow_fallback && is_access_denied(&error) => {
            let Some(profile) = std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .filter(|path| !path.as_os_str().is_empty())
            else {
                return Err(format!(
                    "MFT scan failed on \\\\.\\{volume}: {error} (access denied) and %USERPROFILE% is unset; run elevated as admin"
                ));
            };
            let walked = walk_roots(
                &WalkOptions::single(vec![profile]),
                &IgnoreRules::with_defaults(),
            );
            let snapshot = IndexSnapshot::new(walked, volume);
            store
                .upsert_snapshot(&snapshot)
                .map_err(|err| format!("upsert fallback walk: {err}"))?;
            let entries = store
                .count()
                .map_err(|err| format!("count after fallback walk: {err}"))?;
            Ok(ScanOutcome {
                entries,
                elapsed_ms: started.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
                source: ScanSource::FallbackWalk,
                db_path: db_path.to_path_buf(),
                // Partial walk (profile only): no prune of the whole
                // volume and no journal to seed the tailer from.
                journal: None,
            })
        }
        Err(error) => {
            let detail = match &error {
                VolumeError::Win32(code) => format!("win32 {code}"),
                VolumeError::Parse(inner) => format!("{inner}"),
                VolumeError::Unsupported => "unsupported platform".to_owned(),
            };
            Err(format!(
                "MFT scan failed on \\\\.\\{volume}: {error} ({detail}) — run elevated as admin to prove FSCTL_ENUM_USN_DATA"
            ))
        }
    }
}

/// `--scan-once`: one scan, one report line, exit.
fn run_scan_once(cli: &Cli) -> Result<(), String> {
    if zug_platform::skip_if_dry_run(
        "CreateFileW",
        format!(
            "lpFileName=\\\\.\\{} dwDesiredAccess=0 (scan-once refused in dry-run)",
            cli.volume
        ),
    ) {
        println!("zug-indexer: dry-run, refusing MFT scan (no volume handle, no DB write)");
        return Ok(());
    }
    let (mut store, db_path) = open_store(false, cli.db_path.as_deref())?;
    let outcome = run_initial_scan(&cli.volume, cli.allow_fallback, &mut store, &db_path)?;
    println!(
        "zug-indexer scan-once volume={} entries={} elapsed_ms={} db={} source={}",
        cli.volume,
        outcome.entries,
        outcome.elapsed_ms,
        outcome.db_path.display(),
        outcome.source.as_str(),
    );
    Ok(())
}

/// Store shared by the pipe server (reads) and the USN tailer
/// (writes). `rusqlite::Connection` is not `Sync`, so every access
/// serializes on this mutex.
type SharedStore = Arc<Mutex<IndexStore>>;

/// Locks `store`, recovering from poison (a panicked tailer must
/// not wedge the pipe server forever).
fn lock_store(store: &SharedStore) -> std::sync::MutexGuard<'_, IndexStore> {
    store
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Process-wide stop flag (Ctrl+C in `--console`, SCM STOP in the
/// service). All pipe/tail loops poll it.
static STOP_REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Process-wide, **level-triggered** STOP event: a manual-reset Win32
/// event that stays signaled until [`clear_stop`]. Every blocking
/// overlapped pipe I/O waits on `[io_event, STOP_EVENT]`, so a STOP
/// that lands *between* two I/O calls is never lost: the next wait
/// returns immediately because the event is still signaled. That is
/// exactly what `CancelSynchronousIo` could not do — it only cancels
/// I/O that is already pending, so a STOP arriving after
/// `ConnectNamedPipe` completed and before `ReadFile` blocked the pipe
/// thread on an idle client forever.
///
/// Stores `HANDLE.0 as isize`; `0` means "not created yet". Created
/// lazily (idempotent) and owned by the process for its lifetime.
#[cfg(windows)]
static STOP_EVENT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

fn stop_requested() -> bool {
    STOP_REQUESTED.load(std::sync::atomic::Ordering::SeqCst)
}

fn request_stop() {
    STOP_REQUESTED.store(true, std::sync::atomic::Ordering::SeqCst);
    signal_stop_event();
}

fn clear_stop() {
    STOP_REQUESTED.store(false, std::sync::atomic::Ordering::SeqCst);
    reset_stop_event();
}

/// Returns (creating on first use) the process-wide manual-reset STOP
/// event. `None` only when `CreateEventW` itself fails.
#[cfg(windows)]
fn stop_event_handle() -> Option<windows::Win32::Foundation::HANDLE> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::CreateEventW;
    fn published(raw: isize) -> windows::Win32::Foundation::HANDLE {
        windows::Win32::Foundation::HANDLE(raw as *mut std::ffi::c_void)
    }
    let existing = STOP_EVENT.load(std::sync::atomic::Ordering::SeqCst);
    if existing != 0 {
        return Some(published(existing));
    }
    // SAFETY: no attributes, **manual reset** (level-triggered),
    // created non-signaled and unnamed. The handle is either published
    // in `STOP_EVENT` (owned by the process, never closed) or closed
    // below when another thread won the race.
    let fresh = unsafe { CreateEventW(None, true, false, None) }.ok()?;
    match STOP_EVENT.compare_exchange(
        0,
        fresh.0 as isize,
        std::sync::atomic::Ordering::SeqCst,
        std::sync::atomic::Ordering::SeqCst,
    ) {
        Ok(_) => Some(fresh),
        Err(winner) => {
            // SAFETY: `fresh` lost the publish race and is closed
            // exactly once here; the winner owns its own handle.
            unsafe {
                let _ = CloseHandle(fresh);
            }
            Some(published(winner))
        }
    }
}

/// Signals [`STOP_EVENT`] (idempotent, handler-safe: one kernel call).
#[cfg(windows)]
fn signal_stop_event() {
    use windows::Win32::System::Threading::SetEvent;
    if let Some(event) = stop_event_handle() {
        // SAFETY: `event` is the process-wide STOP event; it is never
        // closed, so it cannot be freed under this call.
        unsafe {
            let _ = SetEvent(event);
        }
    }
}

/// Re-arms [`STOP_EVENT`] (manual reset → non-signaled) so a new serve
/// run never inherits a stale STOP.
#[cfg(windows)]
fn reset_stop_event() {
    use windows::Win32::System::Threading::ResetEvent;
    if let Some(event) = stop_event_handle() {
        // SAFETY: see `signal_stop_event`.
        unsafe {
            let _ = ResetEvent(event);
        }
    }
}

#[cfg(not(windows))]
fn signal_stop_event() {}

#[cfg(not(windows))]
fn reset_stop_event() {}

/// Full MFT rebuild for the tailer (journal recreated/wrapped, or
/// a journal that only appeared after startup). Enumerates
/// without holding the store lock, then prunes + applies under
/// the lock. Returns the post-rebuild `(journal_id, cursor)`.
fn rebuild_volume(
    store: &SharedStore,
    volume: &str,
    baseline: (u64, i64),
) -> Result<(u64, i64), String> {
    let records =
        enumerate_volume_usn(volume, 0).map_err(|error| format!("enumerate {volume}: {error}"))?;
    {
        let mut guard = lock_store(store);
        prune_and_apply(&mut guard, &records, volume)?;
    }
    Ok(baseline)
}

/// Spawns the USN journal tailer. `journal` is the
/// `(journal_id, next_usn)` sampled BEFORE the initial MFT
/// enumeration (see [`run_initial_scan`]), so changes during the
/// scan are tailed instead of missed. `None` means no journal was
/// present at startup: when one later appears the tailer runs a
/// full MFT rebuild (re-sampling `next_usn` before enumerating)
/// instead of silently skipping from `0` to `next_usn`. A
/// changed journal id or a wrapped (`first_usn > cursor`)
/// journal also triggers a full rebuild, and the cursor only
/// advances after a successful DB commit whose records all
/// resolved (`Ok((_, 0))`); a batch with unresolved records falls
/// back to a rebuild instead of being skipped. Exits when
/// [`request_stop`] fires.
fn spawn_usn_tailer(
    store: SharedStore,
    volume: String,
    journal: Option<(u64, i64)>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("zug-indexer-usn".to_owned())
        .spawn(move || {
            let (mut journal_id, mut cursor, mut have_state) = journal
                .map(|(id, next)| (id, next, true))
                .unwrap_or((0, 0, false));
            loop {
                // 1 s poll in 200 ms slices so STOP is prompt.
                for _ in 0..5 {
                    if stop_requested() {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                if stop_requested() {
                    return;
                }
                if !have_state {
                    match query_usn_journal(&volume) {
                        Ok(info) => {
                            // No journal at startup: adopt the live
                            // journal only via a full rebuild from the
                            // pre-enumerate baseline, never by skipping
                            // from 0 to `next_usn`.
                            let baseline = (info.journal_id, info.next_usn);
                            match rebuild_volume(&store, &volume, baseline) {
                                Ok((id, next)) => {
                                    journal_id = id;
                                    cursor = next;
                                    have_state = true;
                                }
                                Err(error) => {
                                    eprintln!("zug-indexer: USN rebuild failed: {error}");
                                }
                            }
                        }
                        Err(error) => {
                            eprintln!("zug-indexer: USN journal query failed: {error}");
                        }
                    }
                    continue;
                }
                let info = match query_usn_journal(&volume) {
                    Ok(info) => info,
                    Err(error) => {
                        eprintln!("zug-indexer: USN journal query failed: {error}");
                        continue;
                    }
                };
                if info.journal_id != journal_id || cursor < info.first_usn {
                    eprintln!(
                        "zug-indexer: USN journal changed (id {journal_id} -> {}, cursor {cursor} vs first {}) rebuilding",
                        info.journal_id,
                        info.first_usn,
                    );
                    let baseline = (info.journal_id, info.next_usn);
                    match rebuild_volume(&store, &volume, baseline) {
                        Ok((id, next)) => {
                            journal_id = id;
                            cursor = next;
                        }
                        Err(error) => {
                            eprintln!("zug-indexer: USN rebuild failed: {error}");
                        }
                    }
                    continue;
                }
                match read_usn_journal(&volume, cursor) {
                    Ok(records) => {
                        if records.is_empty() {
                            continue;
                        }
                        let max_usn = records.iter().map(|record| record.usn).max();
                        let applied = {
                            let mut guard = lock_store(&store);
                            guard.apply_usn_records_detailed(&records, &volume)
                        };
                        match applied {
                            // Only advance past committed USNs whose records
                            // all resolved. A batch with unresolved records
                            // does not get skipped: the store contract is that
                            // unresolved records are never silently dropped, so
                            // the tailer drops back to a full MFT rebuild (the
                            // one path that re-derives the volume from truth)
                            // instead of advancing past them forever.
                            Ok((_, 0)) => {
                                if let Some(last) = max_usn {
                                    cursor = last.saturating_add(1);
                                }
                            }
                            Ok((_, unresolved)) => {
                                eprintln!(
                                    "zug-indexer: USN batch on {volume} left {unresolved} unresolved record(s); rebuilding the volume instead of skipping them"
                                );
                                // Re-entering the `!have_state` branch resamples
                                // the journal (`next_usn` is taken BEFORE the
                                // enumeration) and prunes + re-applies the
                                // volume in one transaction.
                                have_state = false;
                            }
                            Err(error) => {
                                eprintln!("zug-indexer: USN journal commit failed: {error}");
                            }
                        }
                    }
                    Err(error) => {
                        eprintln!("zug-indexer: USN journal read failed: {error}");
                    }
                }
            }
        })
        .expect("spawn USN tailer thread")
}

/// One overlapped named-pipe server instance: the pipe handle, this
/// instance's own reusable manual-reset I/O completion event, and its
/// own `OVERLAPPED` buffer.
///
/// Every operation is waited for — or cancelled **and reaped** with
/// `CancelIoEx` + `GetOverlappedResult(bwait: true)` — before the
/// buffer is reused or the instance dropped, so a kernel I/O never
/// outlives the memory it writes to.
#[cfg(windows)]
struct OverlappedPipe {
    handle: HANDLE,
    io_event: HANDLE,
    stop: HANDLE,
    overlapped: Mutex<OVERLAPPED>,
}

// SAFETY: `handle`/`io_event` are process-wide kernel handles and the
// `OVERLAPPED` sits behind a mutex, so moving the owner from the thread
// that created it to the single thread that serves it is sound.
#[cfg(windows)]
unsafe impl Send for OverlappedPipe {}

/// How long the server waits for a client to read its response and
/// close, after the answer was written (see
/// [`OverlappedPipe::wait_for_client_close`]). Bounded so a wedged
/// client cannot stall the server; STOP unblocks it immediately.
#[cfg(windows)]
const CLIENT_CLOSE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// How many already-listening pipe instances the server keeps ahead of
/// demand. One instance per accept left a window where a keystroke arriving
/// while the previous query was being answered got `ERROR_PIPE_BUSY`.
#[cfg(windows)]
const SPARE_PIPE_INSTANCES: usize = 2;

/// A `ConnectNamedPipe` that may still be pending.
///
/// Owns the `OVERLAPPED` the kernel is pointed at and reaps it on drop, so a
/// spare instance can be discarded (STOP, pool trim) without the kernel
/// writing into freed memory.
#[cfg(windows)]
struct PendingConnect {
    /// Pipe the connect runs on, borrowed from the owning [`OverlappedPipe`].
    pipe: HANDLE,
    /// The kernel's completion target; must be reaped before it is freed.
    overlapped: Box<OVERLAPPED>,
    /// The connect completed synchronously (nothing pending to reap).
    completed: bool,
}

// SAFETY: the owner ([`Spare`]) moves from the thread that created it to the
// single thread that serves it; the boxed `OVERLAPPED` moves with it.
#[cfg(windows)]
unsafe impl Send for PendingConnect {}

#[cfg(windows)]
impl Drop for PendingConnect {
    fn drop(&mut self) {
        use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult};
        if self.completed {
            return;
        }
        let mut transferred = 0u32;
        // SAFETY: `pipe` is alive — the owning pipe outlives every
        // `PendingConnect` (see [`Spare`]'s field order). `CancelIoEx` on an
        // already-finished operation is a no-op (`ERROR_NOT_FOUND`), and the
        // blocking `GetOverlappedResult` proves the kernel no longer owns the
        // boxed `OVERLAPPED`.
        unsafe {
            let _ = CancelIoEx(self.pipe, Some(self.overlapped.as_ref()));
            let _ =
                GetOverlappedResult(self.pipe, self.overlapped.as_ref(), &mut transferred, true);
        }
    }
}

/// A pre-created pipe instance whose `ConnectNamedPipe` is already pending:
/// it is listening for a client before the loop needs it.
#[cfg(windows)]
struct Spare {
    /// Declared first so it is reaped before `pipe` closes the handle (fields
    /// drop in declaration order).
    pending: PendingConnect,
    pipe: OverlappedPipe,
}

#[cfg(windows)]
impl Spare {
    /// Creates one instance and starts its connect without waiting.
    fn create(
        pipe_name: &[u16],
        stop: HANDLE,
        security: Option<&PipeSecurity>,
    ) -> std::io::Result<Self> {
        let handle = create_pipe_instance(pipe_name, security)?;
        let pipe = OverlappedPipe::new(handle, stop)?;
        let pending = pipe.start_connect()?;
        Ok(Self { pending, pipe })
    }
}

/// Waits until any spare instance has a client, or STOP fires. Returns the
/// index of the instance that signalled.
///
/// Waiting on every instance's completion event (instead of a fixed order) is
/// what makes the pool safe with more than one instance listening: Windows
/// may dispatch a client to any of them, so the server must serve the one that
/// actually reported the connect instead of assuming FIFO order.
#[cfg(windows)]
fn wait_any_connect(spares: &[Spare], stop: HANDLE) -> std::io::Result<Option<usize>> {
    use windows::Win32::Foundation::{WAIT_FAILED, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{WaitForMultipleObjects, INFINITE};
    if spares.is_empty() {
        return Ok(None);
    }
    // A client may have connected between `CreateNamedPipeW` and
    // `ConnectNamedPipe` (`ERROR_PIPE_CONNECTED`), completing synchronously
    // without signalling the reset event. Serve it immediately instead of
    // blocking in `WaitForMultipleObjects`.
    if let Some(index) = spares.iter().position(|spare| spare.pending.completed) {
        return Ok(Some(index));
    }
    let mut handles: Vec<HANDLE> = spares.iter().map(|spare| spare.pipe.io_event).collect();
    handles.push(stop);
    let stop_index = spares.len() as u32;
    // SAFETY: every handle is live for the whole call (each io_event is owned
    // by its spare, STOP by the process) and `handles` outlives the call.
    let waited = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
    if waited == WAIT_FAILED {
        return Err(std::io::Error::last_os_error());
    }
    let index = waited.0.wrapping_sub(WAIT_OBJECT_0.0);
    if index < stop_index {
        return Ok(Some(index as usize));
    }
    // STOP, or an unexpected `WAIT_*` (an abandoned mutex is impossible with
    // events): both mean "stop this iteration", never a spin.
    Ok(None)
}

/// Outcome of one overlapped I/O wait.
#[cfg(windows)]
#[derive(Clone, Copy, Debug)]
enum IoOutcome {
    /// The operation completed; payload is the transferred byte count.
    Done(u32),
    /// STOP woke the wait; the operation was cancelled and reaped.
    Stopped,
    /// The bounded wait expired; the operation was cancelled and reaped.
    TimedOut,
}

/// Win32 code carried by a failed `windows` call. `windows` reports a
/// `BOOL` failure as `HRESULT_FROM_WIN32`, which folds the original
/// code into the low 16 bits.
#[cfg(windows)]
fn win32_error_code(error: &windows::core::Error) -> u32 {
    (error.code().0 as u32) & 0xFFFF
}

/// `windows` error as an `io::Error` that keeps the **original Win32
/// code** (not the `HRESULT_FROM_WIN32` wrapper), so callers can match
/// `ERROR_BROKEN_PIPE` and friends on `raw_os_error`.
#[cfg(windows)]
fn win32_io_error(error: windows::core::Error) -> std::io::Error {
    std::io::Error::from_raw_os_error(win32_error_code(&error) as i32)
}

/// The client is gone (`ERROR_BROKEN_PIPE` / `ERROR_PIPE_NOT_CONNECTED`).
/// An overlapped read only reports this from `GetOverlappedResult`
/// (never from `ReadFile` itself), so EOF is recognised in both places.
#[cfg(windows)]
fn is_client_gone(error: &std::io::Error) -> bool {
    use windows::Win32::Foundation::{ERROR_BROKEN_PIPE, ERROR_PIPE_NOT_CONNECTED};
    matches!(
        error.raw_os_error().map(|code| code as u32),
        Some(code) if code == ERROR_BROKEN_PIPE.0 || code == ERROR_PIPE_NOT_CONNECTED.0
    )
}

#[cfg(windows)]
impl OverlappedPipe {
    /// Takes ownership of a freshly created pipe `handle` and creates
    /// the manual-reset I/O event. `stop` is the process-wide
    /// [`STOP_EVENT`] handle (borrowed, never closed here). The pipe
    /// handle is closed on failure, so the caller never leaks it.
    fn new(handle: HANDLE, stop: HANDLE) -> std::io::Result<Self> {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::CreateEventW;
        // SAFETY: manual reset (re-armed by `begin_io` before every
        // operation), created non-signaled, unnamed, no attributes. The
        // handle is owned by `self` and closed exactly once in `Drop`.
        let io_event = match unsafe { CreateEventW(None, true, false, None) } {
            Ok(event) => event,
            Err(error) => {
                // SAFETY: `handle` was created for this struct and is
                // not stored anywhere else yet, so it is closed exactly
                // once here.
                unsafe {
                    let _ = CloseHandle(handle);
                }
                return Err(win32_io_error(error));
            }
        };
        Ok(Self {
            handle,
            io_event,
            stop,
            overlapped: Mutex::new(OVERLAPPED::default()),
        })
    }

    /// Starts `ConnectNamedPipe` **without waiting**: the instance begins
    /// listening the moment this returns, so the server can keep spare
    /// instances queued and a fast keystroke never finds every instance busy
    /// (`ERROR_PIPE_BUSY`) or gone (`ERROR_FILE_NOT_FOUND`).
    fn start_connect(&self) -> std::io::Result<PendingConnect> {
        use windows::Win32::Foundation::{ERROR_IO_PENDING, ERROR_PIPE_CONNECTED};
        use windows::Win32::System::Pipes::ConnectNamedPipe;
        use windows::Win32::System::Threading::ResetEvent;
        // SAFETY: `io_event` is owned by `self` and no operation is pending on
        // this instance yet (every transfer reaps its own before returning).
        unsafe { ResetEvent(self.io_event)? };
        let mut overlapped = Box::new(OVERLAPPED::default());
        overlapped.hEvent = self.io_event;
        let pointer = &mut *overlapped as *mut OVERLAPPED;
        // SAFETY: `self.handle` is a live, unconnected pipe instance owned by
        // `self`; `pointer` addresses the boxed `OVERLAPPED` that
        // [`PendingConnect`] keeps alive and reaps on drop.
        let started = unsafe { ConnectNamedPipe(self.handle, Some(pointer)) };
        let mut completed = started.is_ok();
        if let Err(error) = started {
            match win32_error_code(&error) {
                // A client connected between `CreateNamedPipeW` and here.
                code if code == ERROR_PIPE_CONNECTED.0 => {
                    completed = true;
                    // SAFETY: `self.io_event` is a valid manual-reset event owned by `self`.
                    let _ = unsafe { windows::Win32::System::Threading::SetEvent(self.io_event) };
                }
                code if code == ERROR_IO_PENDING.0 => {}
                _ => return Err(win32_io_error(error)),
            }
        }
        Ok(PendingConnect {
            pipe: self.handle,
            overlapped,
            completed,
        })
    }

    /// Waits for a connect started by [`Self::start_connect`]: `Ok(true)` when
    /// a client is connected, `Ok(false)` when STOP won.
    fn wait_connect(&self, pending: PendingConnect) -> std::io::Result<bool> {
        use windows::Win32::System::Threading::INFINITE;
        if pending.completed {
            return Ok(true);
        }
        match self.wait_io(&pending.overlapped, INFINITE)? {
            IoOutcome::Done(_) => Ok(true),
            // With `INFINITE` a timeout is impossible; treat it as stop.
            IoOutcome::Stopped | IoOutcome::TimedOut => Ok(false),
        }
    }

    /// Convenience wrapper used by the pipe tests (`start_connect` then
    /// `wait_connect`). The server loop keeps pre-created [`Spare`] instances
    /// instead.
    #[cfg(test)]
    fn connect_or_stop(&self) -> std::io::Result<bool> {
        let pending = self.start_connect()?;
        self.wait_connect(pending)
    }

    /// Overlapped `ReadFile`: `Done(0)` is client EOF, `Stopped` is STOP
    /// (mapped to `ErrorKind::ConnectionAborted` by the `Read` impl).
    fn read_into(&self, buf: &mut [u8], timeout_ms: u32) -> std::io::Result<IoOutcome> {
        use windows::Win32::Foundation::{
            ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_NOT_CONNECTED,
        };
        use windows::Win32::Storage::FileSystem::ReadFile;
        if buf.is_empty() {
            return Ok(IoOutcome::Done(0));
        }
        let mut overlapped = self.begin_io()?;
        let mut transferred = 0u32;
        // SAFETY: `self.handle` is a live connected pipe instance owned
        // by `self`; `buf` and `&mut *overlapped` outlive the operation
        // because a pending read is always waited for (or cancelled and
        // reaped) before this function returns.
        let started = unsafe {
            ReadFile(
                self.handle,
                Some(buf),
                Some(&mut transferred),
                Some(&mut *overlapped as *mut OVERLAPPED),
            )
        };
        match started {
            Ok(()) => return Ok(IoOutcome::Done(transferred)),
            Err(error) if win32_error_code(&error) == ERROR_IO_PENDING.0 => {}
            Err(error) if win32_error_code(&error) == ERROR_BROKEN_PIPE.0 => {
                // The client closed: clean EOF.
                return Ok(IoOutcome::Done(0));
            }
            Err(error) if win32_error_code(&error) == ERROR_PIPE_NOT_CONNECTED.0 => {
                // The client never connected (or is already gone): EOF.
                return Ok(IoOutcome::Done(0));
            }
            Err(error) => return Err(win32_io_error(error)),
        }
        match self.wait_io(&overlapped, timeout_ms) {
            Ok(outcome) => Ok(outcome),
            // A read that was pending when the client closed completes
            // with `ERROR_BROKEN_PIPE` only at reaping time: that is EOF,
            // not an error.
            Err(error) if is_client_gone(&error) => Ok(IoOutcome::Done(0)),
            Err(error) => Err(error),
        }
    }

    /// Overlapped `WriteFile`: `Stopped` is STOP (mapped to
    /// `ErrorKind::ConnectionAborted` by the `Write` impl).
    fn write_from(&self, buf: &[u8], timeout_ms: u32) -> std::io::Result<IoOutcome> {
        use windows::Win32::Foundation::ERROR_IO_PENDING;
        use windows::Win32::Storage::FileSystem::WriteFile;
        if buf.is_empty() {
            return Ok(IoOutcome::Done(0));
        }
        let mut overlapped = self.begin_io()?;
        let mut transferred = 0u32;
        // SAFETY: as in `read_into`; `buf` is only read by the kernel.
        let started = unsafe {
            WriteFile(
                self.handle,
                Some(buf),
                Some(&mut transferred),
                Some(&mut *overlapped as *mut OVERLAPPED),
            )
        };
        match started {
            Ok(()) => return Ok(IoOutcome::Done(transferred)),
            Err(error) if win32_error_code(&error) == ERROR_IO_PENDING.0 => {}
            Err(error) => return Err(win32_io_error(error)),
        }
        self.wait_io(&overlapped, timeout_ms)
    }

    /// Waits (bounded) for the client to read everything the server
    /// wrote and close its end, which is what makes response delivery
    /// safe without `FlushFileBuffers`.
    ///
    /// `FlushFileBuffers` on a pipe blocks until the client has read
    /// every buffered byte, cannot be overlapped, and is therefore
    /// uncancellable: an idle client would wedge STOP forever. Waiting
    /// for the client's EOF has the same delivery guarantee for an
    /// honest client (it closes only after reading the response) and
    /// unblocks immediately on STOP.
    fn wait_for_client_close(&self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        let mut scratch = [0u8; 256];
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let slice_ms = u32::try_from(remaining.as_millis())
                .unwrap_or(u32::MAX)
                .max(1);
            match self.read_into(&mut scratch, slice_ms) {
                // EOF: the client consumed the response and closed.
                Ok(IoOutcome::Done(0)) => return true,
                // Trailing bytes: keep draining until EOF or the deadline.
                Ok(IoOutcome::Done(_)) => {}
                Ok(IoOutcome::Stopped | IoOutcome::TimedOut) | Err(_) => return false,
            }
        }
    }

    /// Locks the reusable `OVERLAPPED`, zeroes it, points it at this
    /// instance's completion event, and re-arms that event. One
    /// overlapped operation at a time per instance; the previous one is
    /// always reaped before this runs.
    fn begin_io(&self) -> std::io::Result<std::sync::MutexGuard<'_, OVERLAPPED>> {
        use windows::Win32::System::Threading::ResetEvent;
        let mut guard = self
            .overlapped
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = OVERLAPPED::default();
        // The kernel signals *this* handle on completion (an
        // `OVERLAPPED` with a null `hEvent` never signals anything, so
        // `wait_io` would time out on every real completion).
        guard.hEvent = self.io_event;
        // SAFETY: `io_event` is owned by `self` (closed in `Drop`); no
        // completion can be pending, because every previous operation
        // was waited for or cancelled + reaped before its lock ended.
        unsafe { ResetEvent(self.io_event)? };
        Ok(guard)
    }

    /// Waits for the operation started by `begin_io` to complete, or
    /// for STOP to fire.
    ///
    /// Because the STOP event is a manual-reset (level-triggered)
    /// event that only [`clear_stop`] resets, a STOP that lands between
    /// two I/O calls is never lost: the next wait returns immediately
    /// even though no I/O was pending at `SetEvent` time. That closes
    /// the `CancelSynchronousIo` race where STOP found nothing pending
    /// and the thread then blocked in the next call.
    fn wait_io(&self, overlapped: &OVERLAPPED, timeout_ms: u32) -> std::io::Result<IoOutcome> {
        use windows::Win32::Foundation::{WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows::Win32::System::Threading::WaitForMultipleObjects;
        let handles = [self.io_event, self.stop];
        // SAFETY: both handles are live for the whole call (`io_event`
        // is owned by `self`; the STOP event lives for the process and
        // is never closed); `WaitForMultipleObjects` only reads them.
        let waited = unsafe { WaitForMultipleObjects(&handles, false, timeout_ms) };
        let mut transferred = 0u32;
        if waited == WAIT_OBJECT_0 {
            self.overlapped_result(overlapped, &mut transferred)?;
            return Ok(IoOutcome::Done(transferred));
        }
        // STOP (index 1), timeout, or a wait failure: cancel and reap
        // the pending operation. `CancelIoEx` may also report
        // `ERROR_NOT_FOUND` when the I/O finished in the same instant;
        // the reap below then just returns the real result, which is
        // exactly why the pair is always safe.
        self.cancel_and_reap(overlapped);
        if waited.0 == WAIT_OBJECT_0.0 + 1 {
            Ok(IoOutcome::Stopped)
        } else if waited == WAIT_TIMEOUT {
            Ok(IoOutcome::TimedOut)
        } else if waited == WAIT_FAILED {
            Err(std::io::Error::last_os_error())
        } else {
            // Any other `WAIT_*` (an abandoned mutex is impossible with
            // an event) counts as a stop, so the loop can never spin.
            Ok(IoOutcome::Stopped)
        }
    }

    /// `GetOverlappedResult(bwait: true)`: waits for the operation to
    /// finish and yields its byte count.
    fn overlapped_result(
        &self,
        overlapped: &OVERLAPPED,
        transferred: &mut u32,
    ) -> std::io::Result<()> {
        use windows::Win32::System::IO::GetOverlappedResult;
        // SAFETY: `overlapped` is the live `OVERLAPPED` this instance
        // started the operation with; `transferred` is valid storage.
        unsafe { GetOverlappedResult(self.handle, overlapped, transferred, true) }
            .map_err(win32_io_error)
    }

    /// Cancels the pending operation (if any) and waits until the
    /// kernel is done with it. Always called before the `OVERLAPPED`
    /// and its I/O buffer may be reused or dropped.
    fn cancel_and_reap(&self, overlapped: &OVERLAPPED) {
        use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult};
        let mut transferred = 0u32;
        // SAFETY: as in `overlapped_result`. Errors are expected
        // (`ERROR_NOT_FOUND` when nothing is pending,
        // `ERROR_OPERATION_ABORTED` for the cancelled operation) and
        // irrelevant: the blocking `GetOverlappedResult` is what proves
        // the kernel no longer owns the buffer.
        unsafe {
            let _ = CancelIoEx(self.handle, Some(overlapped));
            let _ = GetOverlappedResult(self.handle, overlapped, &mut transferred, true);
        }
    }
}

#[cfg(windows)]
impl Drop for OverlappedPipe {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Pipes::DisconnectNamedPipe;
        // SAFETY: `handle`/`io_event` are owned by `self` and closed
        // exactly once here. `DisconnectNamedPipe` runs first (best
        // effort: it fails harmlessly with `ERROR_PIPE_NOT_CONNECTED`
        // when the client already closed) so a connected instance
        // releases its client before the handle closes.
        unsafe {
            let _ = DisconnectNamedPipe(self.handle);
            let _ = CloseHandle(self.io_event);
            let _ = CloseHandle(self.handle);
        }
    }
}

#[cfg(windows)]
impl std::io::Read for &OverlappedPipe {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use windows::Win32::System::Threading::INFINITE;
        match self.read_into(buf, INFINITE)? {
            IoOutcome::Done(read) => Ok(read as usize),
            // NOT `Interrupted`: `std`'s `read_exact` (used by
            // `protocol::read_frame`) *retries* `Interrupted` forever
            // while STOP keeps it raised, so it would spin. Shutdown is
            // reported as an aborted connection instead; the pipe loop
            // exits on `stop_requested()`.
            IoOutcome::Stopped => Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "stopped",
            )),
            IoOutcome::TimedOut => Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "timed out",
            )),
        }
    }
}

#[cfg(windows)]
impl std::io::Write for &OverlappedPipe {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        use windows::Win32::System::Threading::INFINITE;
        match self.write_from(buf, INFINITE)? {
            IoOutcome::Done(written) => Ok(written as usize),
            // As in `Read::read`: `write_all` retries `Interrupted`.
            IoOutcome::Stopped => Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "stopped",
            )),
            IoOutcome::TimedOut => Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "timed out",
            )),
        }
    }

    /// No-op: delivery is guaranteed by
    /// [`OverlappedPipe::wait_for_client_close`] (a real
    /// `FlushFileBuffers` cannot be overlapped and would wedge STOP on
    /// an idle client that never reads).
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Creates one overlapped pipe instance (`PIPE_ACCESS_DUPLEX |
/// FILE_FLAG_OVERLAPPED`). `security` carries the SDDL-derived DACL
/// that lets standard users connect (see [`PipeSecurity`]); `None`
/// uses the process default (tests).
#[cfg(windows)]
fn create_pipe_instance(
    pipe_name: &[u16],
    security: Option<&PipeSecurity>,
) -> std::io::Result<HANDLE> {
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    let attributes =
        security.map(|guard| &guard.sa as *const windows::Win32::Security::SECURITY_ATTRIBUTES);
    // SAFETY: `pipe_name` is NUL-terminated and alive for the call;
    // `attributes` (when present) points at the live descriptor owned
    // by `PipeSecurity`. The returned HANDLE is validated here and is
    // owned exactly once by the caller.
    let server = unsafe {
        CreateNamedPipeW(
            windows::core::PCWSTR(pipe_name.as_ptr()),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            0,
            0,
            0,
            attributes,
        )
    };
    if server.is_invalid() {
        return Err(last_io_error());
    }
    Ok(server)
}

#[cfg(not(windows))]
fn serve_pipe_loop(_store: SharedStore, _on_ready: Option<&dyn Fn()>) -> Result<(), String> {
    Err("named pipes require Windows".to_owned())
}

/// Overlapped pipe server loop (Windows): one `CreateNamedPipeW`
/// instance per accept, then one framed exchange.
///
/// Every blocking step — `ConnectNamedPipe`, the request read, the
/// response write and the wait for the client to close — is overlapped
/// and waits on `[io_event, STOP_EVENT]`, so STOP cancels it no matter
/// which I/O transition the loop is in. There is no
/// `CancelSynchronousIo` and no wake-up self-connect any more: a
/// level-triggered STOP event cannot be missed between two calls.
///
/// `on_ready` runs once, after the first pipe instance exists (the SCM
/// service uses it to report `SERVICE_RUNNING` only once MFT + pipe are
/// both ready).
#[cfg(windows)]
fn serve_pipe_loop(store: SharedStore, on_ready: Option<&dyn Fn()>) -> Result<(), String> {
    let security = PipeSecurity::new()?;
    serve_pipe_at(PIPE_NAME, store, on_ready, Some(&security))
}

/// [`serve_pipe_loop`] against an explicit pipe name and DACL (tests
/// use a unique `test` instance with the default security descriptor
/// instead of the production `PIPE_NAME` + [`PipeSecurity`] DACL).
#[cfg(windows)]
fn serve_pipe_at(
    pipe_name_text: &str,
    store: SharedStore,
    on_ready: Option<&dyn Fn()>,
    security: Option<&PipeSecurity>,
) -> Result<(), String> {
    let stop =
        stop_event_handle().ok_or_else(|| format!("CreateEventW failed: {}", last_io_error()))?;
    let pipe_name: Vec<u16> = pipe_name_text.encode_utf16().chain(Some(0)).collect();
    // Instances that are already listening. Created ahead of demand so a
    // keystroke that arrives while the previous query is still being answered
    // connects to a spare instead of racing `CreateNamedPipeW`
    // (`ERROR_PIPE_BUSY` / `ERROR_FILE_NOT_FOUND`).
    let mut spares: Vec<Spare> = Vec::new();
    let mut ready = false;
    // The last `CreateNamedPipeW` failure we already logged, so a pool that
    // can never grow (a DACL that denies this identity
    // `FILE_CREATE_PIPE_INSTANCE`) reports once instead of once per client.
    let mut logged_spare_error: Option<i32> = None;
    while !stop_requested() {
        while spares.len() < SPARE_PIPE_INSTANCES {
            match Spare::create(&pipe_name, stop, security) {
                Ok(spare) => {
                    spares.push(spare);
                    logged_spare_error = None;
                }
                Err(error) => {
                    if stop_requested() {
                        return Ok(());
                    }
                    let code = error.raw_os_error();
                    if logged_spare_error != code {
                        logged_spare_error = code;
                        eprintln!("zug-indexer: CreateNamedPipeW failed: {error}");
                    }
                    break;
                }
            }
        }
        // Nothing listening (instance limit / transient resource error): back
        // off instead of spinning. STOP is re-checked at the top of the loop.
        if spares.is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(200));
            continue;
        }
        // First listening instance: the service may now report RUNNING (MFT
        // + pipe are both ready). Fired exactly once and **before** waiting
        // for a client: a server that only announced itself after its first
        // query would look wedged to the SCM (and to `zugctl`, which waits
        // for readiness) until someone happened to type.
        if !ready {
            ready = true;
            if let Some(done) = on_ready {
                done();
            }
        }
        // Wait for a client on any already-listening instance: while one query
        // is being answered, the next keystroke is already parked on a spare.
        let Some(index) = wait_any_connect(&spares, stop)
            .map_err(|error| format!("WaitForMultipleObjects: {error}"))?
        else {
            break;
        };
        let spare = spares.remove(index);
        let Spare { pending, pipe } = spare;
        match pipe.wait_connect(pending) {
            // Connected: serve exactly one framed exchange below.
            Ok(true) => {}
            // STOP won the connect race: never wait for a client that
            // may never arrive.
            Ok(false) => break,
            Err(error) => {
                if stop_requested() {
                    break;
                }
                eprintln!("zug-indexer: ConnectNamedPipe failed: {error}");
                continue;
            }
        }
        // Read + decode outside the store mutex: the request read is
        // blocking pipe I/O and must never hold the lock the USN
        // tailer needs for writes.
        let decoded = (|| {
            let mut reader: &OverlappedPipe = &pipe;
            let frame = read_frame(&mut reader)?;
            let text = String::from_utf8(frame)
                .map_err(|err| zug_index::protocol::ProtocolError::Json(err.to_string()))?;
            decode_request(&text)
        })();
        match decoded {
            Ok(request) => {
                let answer = {
                    let guard = lock_store(&store);
                    answer_request(&guard, &request)
                };
                match answer {
                    Ok(response) => match encode_response(&response) {
                        Ok(json) => {
                            let mut writer: &OverlappedPipe = &pipe;
                            if let Err(error) = write_frame(&mut writer, json.as_bytes()) {
                                // A STOP mid-write is not a client error.
                                if !stop_requested() {
                                    eprintln!("zug-indexer: write response failed: {error}");
                                }
                            }
                        }
                        Err(error) => {
                            eprintln!("zug-indexer: encode response failed: {error}");
                        }
                    },
                    Err(error) => {
                        eprintln!("zug-indexer: pipe client failed: {error}");
                    }
                }
            }
            Err(error) => {
                if !stop_requested() {
                    eprintln!("zug-indexer: pipe client failed: {error}");
                }
            }
        }
        // Delivery + disconnect. `FlushFileBuffers` is deliberately gone:
        // on a pipe it blocks until the client has read every buffered
        // byte, cannot be overlapped, and would wedge STOP forever on an
        // idle client. Waiting (bounded, STOP-cancellable) for the
        // client's EOF gives the same guarantee — an honest client
        // closes only after reading the response — and dropping `pipe`
        // then disconnects + closes the instance.
        if !pipe.wait_for_client_close(CLIENT_CLOSE_TIMEOUT) {
            if stop_requested() {
                break;
            }
            eprintln!(
                "zug-indexer: pipe client did not close within {} ms, disconnecting",
                CLIENT_CLOSE_TIMEOUT.as_millis(),
            );
        }
    }
    Ok(())
}

/// Last Win32 error as an `io::Error` (read immediately after a
/// failed Win32 call, before any handle close overwrites it).
#[cfg(windows)]
fn last_io_error() -> std::io::Error {
    // SAFETY: `GetLastError` only reads thread-local error state.
    let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
    std::io::Error::from_raw_os_error(code as i32)
}

/// RAII guard for the converted pipe DACL. `sa` points at `sd`;
/// converting once and freeing on `Drop` keeps the descriptor
/// alive for every `CreateNamedPipeW` instance and frees it
/// exactly once.
#[cfg(windows)]
struct PipeSecurity {
    sa: windows::Win32::Security::SECURITY_ATTRIBUTES,
    sd: windows::Win32::Security::PSECURITY_DESCRIPTOR,
}

#[cfg(windows)]
impl PipeSecurity {
    fn new() -> Result<Self, String> {
        use windows::core::HSTRING;
        use windows::Win32::Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        };
        use windows::Win32::Security::PSECURITY_DESCRIPTOR;
        let sddl = HSTRING::from(pipe_security_descriptor());
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `sddl` is NUL-terminated and alive for the call;
        // `sd` is valid storage for the output descriptor, which on
        // success is owned by this guard (freed with `LocalFree` in
        // `Drop`, never aliased and never closed elsewhere).
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &sddl,
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
            .map_err(|error| {
                format!("ConvertStringSecurityDescriptorToSecurityDescriptorW: {error}")
            })?;
        }
        let sa = windows::Win32::Security::SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<windows::Win32::Security::SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: windows::core::BOOL(0),
        };
        Ok(Self { sa, sd })
    }
}

#[cfg(windows)]
impl Drop for PipeSecurity {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{LocalFree, HLOCAL};
        if !self.sd.is_invalid() {
            // SAFETY: `sd` came from
            // `ConvertStringSecurityDescriptorToSecurityDescriptorW`
            // above and is freed exactly once here; every pipe
            // instance was created while this guard was alive.
            unsafe { LocalFree(Some(HLOCAL(self.sd.0))) };
        }
    }
}

/// `--console` Ctrl+C / Ctrl+Close handler. Only sets the atomic
/// stop flag and signals the (level-triggered) STOP event, both
/// handler-safe and allocation-free; the main loop does the real
/// shutdown (joining the tailer and draining the pipe).
#[cfg(windows)]
unsafe extern "system" fn console_ctrl_handler(ctrl_type: u32) -> windows::core::BOOL {
    if ctrl_type == windows::Win32::System::Console::CTRL_C_EVENT
        || ctrl_type == windows::Win32::System::Console::CTRL_CLOSE_EVENT
        || ctrl_type == windows::Win32::System::Console::CTRL_BREAK_EVENT
    {
        request_stop();
    }
    windows::core::BOOL(1)
}

/// `--console`: scan + tail + pipe until Ctrl+C.
fn run_console(cli: &Cli) -> Result<(), String> {
    if zug_platform::skip_if_dry_run(
        "CreateNamedPipeW",
        format!("lpName={PIPE_NAME:?} (console refused in dry-run)"),
    ) {
        println!("zug-indexer: dry-run, refusing console server (no SCM, no volume, no pipe)");
        return Ok(());
    }
    #[cfg(windows)]
    {
        run_console_windows(cli)
    }
    #[cfg(not(windows))]
    {
        let _ = cli;
        Err("console server requires Windows".to_owned())
    }
}

#[cfg(windows)]
fn run_console_windows(cli: &Cli) -> Result<(), String> {
    // Re-arm the stop flag + event BEFORE the handler is installed: a
    // Ctrl+C arriving between install and clear would otherwise be
    // reset here and lost.
    clear_stop();
    // SAFETY: `console_ctrl_handler` is an `extern "system"` callback
    // that only touches an `AtomicBool` (plus one `SetEvent`);
    // installing it performs no allocation and the handler stays
    // installed for the process lifetime.
    unsafe {
        let _ = windows::Win32::System::Console::SetConsoleCtrlHandler(
            Some(console_ctrl_handler),
            true,
        );
    }
    let (store, db_path) = open_store(true, cli.db_path.as_deref())?;
    let mut store = store;
    let outcome = run_initial_scan(&cli.volume, cli.allow_fallback, &mut store, &db_path)?;
    println!(
        "zug-indexer console volume={} entries={} elapsed_ms={} db={} source={}",
        cli.volume,
        outcome.entries,
        outcome.elapsed_ms,
        outcome.db_path.display(),
        outcome.source.as_str(),
    );
    println!("zug-indexer console: serving {PIPE_NAME} (Ctrl+C to stop)");
    let shared: SharedStore = Arc::new(Mutex::new(store));
    let tailer = spawn_usn_tailer(Arc::clone(&shared), cli.volume.clone(), outcome.journal);
    let result = serve_pipe_loop(shared, None);
    request_stop();
    let _ = tailer.join();
    println!("zug-indexer console: stopped");
    result
}

/// All SCM status state behind one mutex: the status handle, the
/// current state + checkpoint (re-reported verbatim on
/// `INTERROGATE` so a query during shutdown never claims
/// `SERVICE_STOPPED` early), and the `stopped_published` flag
/// (so `SERVICE_STOPPED` is published exactly once). Every
/// `SetServiceStatus` runs under this lock, so the handler thread
/// (`INTERROGATE`/`STOP_PENDING`) and the service thread
/// (`RUNNING`/`STOPPED`) can never race or double-publish.
/// `handle` stores `SERVICE_STATUS_HANDLE.0 as usize` (`0` =
/// not yet registered); the service owns exactly one handle for
/// its lifetime.
#[cfg(windows)]
struct ServiceStatusState {
    handle: usize,
    state_raw: u32,
    checkpoint: u32,
    stopped_published: bool,
}

#[cfg(windows)]
static SERVICE_STATUS: Mutex<ServiceStatusState> = Mutex::new(ServiceStatusState {
    handle: 0,
    state_raw: 0,
    checkpoint: 0,
    stopped_published: false,
});

/// CLI captured for the SCM service thread (the dispatcher starts
/// the service long after `run_service` runs, so the arguments
/// are stashed here first).
#[cfg(windows)]
static SERVICE_CLI: Mutex<Option<Cli>> = Mutex::new(None);

#[cfg(windows)]
fn lock_service_status() -> std::sync::MutexGuard<'static, ServiceStatusState> {
    SERVICE_STATUS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Reports `SERVICE_STATUS` to SCM (no-op when no handle is
/// registered; failure is logged, never panics). Serialized: the
/// caller holds the status lock across `SetServiceStatus`, and
/// `SERVICE_STOPPED` is published at most once ever.
#[cfg(windows)]
fn report_service_status(
    state: windows::Win32::System::Services::SERVICE_STATUS_CURRENT_STATE,
    checkpoint: u32,
    wait_hint: u32,
    exit_code: u32,
) {
    let mut guard = lock_service_status();
    report_with(&mut guard, state, checkpoint, wait_hint, exit_code);
}

#[cfg(windows)]
fn report_with(
    guard: &mut ServiceStatusState,
    state: windows::Win32::System::Services::SERVICE_STATUS_CURRENT_STATE,
    checkpoint: u32,
    wait_hint: u32,
    exit_code: u32,
) {
    use windows::Win32::System::Services::{
        SetServiceStatus, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_RUNNING,
        SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_WIN32_OWN_PROCESS,
    };
    guard.state_raw = state.0;
    guard.checkpoint = checkpoint;
    if state == SERVICE_STOPPED {
        if guard.stopped_published {
            return;
        }
        guard.stopped_published = true;
    }
    if guard.handle == 0 {
        return;
    }
    let handle = SERVICE_STATUS_HANDLE(guard.handle as *mut std::ffi::c_void);
    if handle.is_invalid() {
        return;
    }
    let running = state == SERVICE_RUNNING;
    let status = windows::Win32::System::Services::SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if running {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        dwWin32ExitCode: exit_code,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: checkpoint,
        dwWaitHint: wait_hint,
    };
    // SAFETY: `handle` came from `RegisterServiceCtrlHandlerExW`
    // in `service_main_inner` and is valid until the service exits
    // (it is never closed); `status` outlives the call. The
    // status lock serializes this call against the handler
    // thread's reports.
    let result = unsafe { SetServiceStatus(handle, &status) };
    if let Err(error) = result {
        eprintln!("zug-indexer: SetServiceStatus failed: {error}");
    }
}

#[cfg(windows)]
fn report_start_pending(checkpoint: u32) {
    use windows::Win32::System::Services::SERVICE_START_PENDING;
    report_service_status(SERVICE_START_PENDING, checkpoint, 30_000, 0);
}

#[cfg(windows)]
fn report_running() {
    use windows::Win32::System::Services::SERVICE_RUNNING;
    report_service_status(SERVICE_RUNNING, 0, 0, 0);
}

#[cfg(windows)]
fn report_stop_pending() {
    use windows::Win32::System::Services::SERVICE_STOP_PENDING;
    let mut guard = lock_service_status();
    let next = guard.checkpoint.saturating_add(1);
    report_with(&mut guard, SERVICE_STOP_PENDING, next, 30_000, 0);
}

/// Re-reports the tracked current state (for `INTERROGATE`).
/// Never fabricates `SERVICE_STOPPED`: before the service-thread
/// cleanup finishes the tracked state is `START_PENDING`,
/// `RUNNING`, or `STOP_PENDING`, which is what gets reported.
#[cfg(windows)]
fn report_current_status() {
    use windows::Win32::System::Services::SERVICE_STATUS_CURRENT_STATE;
    use windows::Win32::System::Services::{SERVICE_START_PENDING, SERVICE_STOP_PENDING};
    let mut guard = lock_service_status();
    if guard.state_raw == 0 {
        return;
    }
    let state = SERVICE_STATUS_CURRENT_STATE(guard.state_raw);
    let checkpoint = guard.checkpoint;
    let wait = if state == SERVICE_START_PENDING || state == SERVICE_STOP_PENDING {
        30_000
    } else {
        0
    };
    report_with(&mut guard, state, checkpoint, wait, 0);
}

/// Publishes `SERVICE_STOPPED` exactly once. Lives on the service
/// thread stack: `Drop` covers both normal shutdown and panic
/// unwinding, and a panic forces exit code 1 instead of the
/// clean `NO_ERROR`, so init failures never look clean to SCM.
#[cfg(windows)]
struct ServiceStoppedGuard {
    published: bool,
    exit_code: u32,
}

#[cfg(windows)]
impl ServiceStoppedGuard {
    fn new() -> Self {
        Self {
            published: false,
            exit_code: 0,
        }
    }

    fn publish(&mut self) {
        use windows::Win32::System::Services::SERVICE_STOPPED;
        if self.published {
            return;
        }
        self.published = true;
        let code = if std::thread::panicking() {
            1
        } else {
            self.exit_code
        };
        report_service_status(SERVICE_STOPPED, 0, 0, code);
    }
}

#[cfg(windows)]
impl Drop for ServiceStoppedGuard {
    fn drop(&mut self) {
        self.publish();
    }
}

/// SCM control handler (`RegisterServiceCtrlHandlerExW`). Only
/// sets the stop flag, reports STOP_PENDING, and wakes the pipe
/// loop; the service thread does the actual shutdown. The body
/// calls only safe wrappers around atomics/mutexes — no raw
/// pointers are dereferenced — so no inner `unsafe` is needed.
#[cfg(windows)]
unsafe extern "system" fn service_control_handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut std::ffi::c_void,
    _context: *mut std::ffi::c_void,
) -> u32 {
    use windows::Win32::System::Services::{
        SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP,
    };
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            request_stop();
            report_stop_pending();
            0
        }
        SERVICE_CONTROL_INTERROGATE => {
            report_current_status();
            0
        }
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}

/// SCM service entry (`SERVICE_MAIN_FUNCTIONW`). Must never panic
/// across the FFI boundary: the work runs under `catch_unwind` and
/// any panic still reports STOPPED on the way out.
#[cfg(windows)]
unsafe extern "system" fn service_main(_argc: u32, _argv: *mut windows::core::PWSTR) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        service_main_inner();
    }));
}

/// Body of [`service_main`] (plain Rust; called once per service
/// start). Phases: `START_PENDING` (checkpoint 1 → 2 across the
/// MFT scan) → `RUNNING` only after MFT + first pipe instance →
/// `STOP_PENDING` on STOP → `STOPPED` exactly once via
/// [`ServiceStoppedGuard`] when this function returns.
#[cfg(windows)]
fn service_main_inner() {
    use windows::Win32::System::Services::RegisterServiceCtrlHandlerExW;
    clear_stop();
    let service_name = windows::core::HSTRING::from(SERVICE_NAME);
    // SAFETY: `service_name` outlives the registration call; the
    // handler is the `extern "system"` fn above and takes no
    // context (it only touches the atomic stop flag). The returned
    // handle is stored once and never closed (SCM owns it for the
    // service lifetime).
    let registered = unsafe {
        RegisterServiceCtrlHandlerExW(&service_name, Some(service_control_handler), None)
    };
    let handle = match registered {
        Ok(handle) => handle,
        Err(error) => {
            eprintln!("zug-indexer: RegisterServiceCtrlHandlerExW failed: {error}");
            return;
        }
    };
    lock_service_status().handle = handle.0 as usize;
    // Owns the exactly-once STOPPED publish (normal + panic paths).
    let mut guard = ServiceStoppedGuard::new();
    report_start_pending(1);
    let cli = SERVICE_CLI
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .unwrap_or(Cli {
            mode: Mode::Service,
            volume: DEFAULT_VOLUME.to_owned(),
            allow_fallback: false,
            db_path: None,
        });
    let (shared, tailer) = match open_store(false, cli.db_path.as_deref()) {
        Ok((store, db_path)) => {
            let mut store = store;
            let scan_journal =
                match run_initial_scan(&cli.volume, cli.allow_fallback, &mut store, &db_path) {
                    Ok(outcome) => {
                        eprintln!(
                        "zug-indexer service volume={} entries={} elapsed_ms={} db={} source={}",
                        cli.volume,
                        outcome.entries,
                        outcome.elapsed_ms,
                        outcome.db_path.display(),
                        outcome.source.as_str(),
                    );
                        outcome.journal
                    }
                    Err(error) => {
                        // The service still goes RUNNING with whatever
                        // is already in `index.db`: the tailer retries
                        // the journal from scratch, and the UI sees the
                        // persisted index instead of a dead service.
                        eprintln!("zug-indexer service: initial scan failed: {error}");
                        None
                    }
                };
            report_start_pending(2);
            let shared: SharedStore = Arc::new(Mutex::new(store));
            let tailer = spawn_usn_tailer(Arc::clone(&shared), cli.volume.clone(), scan_journal);
            (Some(shared), Some(tailer))
        }
        Err(error) => {
            eprintln!("zug-indexer service: {error}");
            (None, None)
        }
    };
    // Serve until `SERVICE_CONTROL_STOP` sets the stop flag (the
    // handler also wakes the pipe loop). `RUNNING` fires from the
    // pipe loop's first-instance callback. Without a store there
    // is nothing to serve, so fall straight through to STOPPED and
    // let the failed start surface in SCM instead of a zombie
    // RUNNING service with no index.
    if let Some(shared) = shared {
        let on_ready = || report_running();
        if let Err(error) = serve_pipe_loop(shared, Some(&on_ready)) {
            eprintln!("zug-indexer service: {error}");
            guard.exit_code = 1;
        }
    } else {
        guard.exit_code = 1;
    }
    // If the pipe loop failed to create its pipe, the tailer is
    // still polling the stop flag: signal it BEFORE joining so
    // shutdown can never deadlock waiting for the tailer.
    request_stop();
    if let Some(tailer) = tailer {
        let _ = tailer.join();
    }
}

/// (service) Launches via `StartServiceCtrlDispatcherW`. When not
/// launched by SCM the dispatcher fails with
/// `ERROR_FAILED_SERVICE_CONTROLLER_CONNECT` (1063) and this prints
/// the console/scan-once hint instead of panicking.
fn run_service(cli: &Cli) -> Result<(), String> {
    if zug_platform::skip_if_dry_run(
        "StartServiceCtrlDispatcherW",
        format!("lpServiceName={SERVICE_NAME:?} (service refused in dry-run)"),
    ) {
        println!("zug-indexer: dry-run, refusing SCM service registration");
        return Ok(());
    }
    #[cfg(windows)]
    {
        run_service_windows(cli)
    }
    #[cfg(not(windows))]
    {
        let _ = cli;
        Err("services require Windows".to_owned())
    }
}

#[cfg(windows)]
fn run_service_windows(cli: &Cli) -> Result<(), String> {
    use windows::Win32::System::Services::{StartServiceCtrlDispatcherW, SERVICE_TABLE_ENTRYW};
    *SERVICE_CLI
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(cli.clone());
    let mut name: Vec<u16> = SERVICE_NAME.encode_utf16().chain(Some(0)).collect();
    let entry = SERVICE_TABLE_ENTRYW {
        lpServiceName: windows::core::PWSTR(name.as_mut_ptr()),
        lpServiceProc: Some(service_main),
    };
    let table = [entry, SERVICE_TABLE_ENTRYW::default()];
    // SAFETY: `table` holds one entry for `SERVICE_NAME` pointing
    // at the `extern "system"` `service_main` above, plus the
    // NULL terminator; `name` stays alive for the whole blocking
    // dispatcher call, so the SCM name pointer cannot dangle.
    let result = unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) };
    match result {
        Ok(()) => Ok(()),
        Err(error) => {
            let code = last_io_error();
            Err(format!(
                "StartServiceCtrlDispatcherW failed: {error} (win32 {}) — not launched by SCM? run with --console for interactive use, or install: sc.exe create zug-indexer binPath= \"zug-indexer.exe\" start= auto obj= LocalSystem",
                code.raw_os_error().unwrap_or(-1),
            ))
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = match parse_args(&args) {
        Ok(cli) => cli,
        Err(message) => {
            attach_console();
            eprintln!("zug-indexer: {message}");
            std::process::exit(2);
        }
    };
    // The binary links as a `windows` subsystem app (services must not open a
    // console at boot), so the interactive modes ask for one explicitly.
    if matches!(cli.mode, Mode::Help | Mode::Console) {
        attach_console();
    }
    if cli.mode == Mode::Help {
        print!("{}", usage());
        return;
    }
    let result = match cli.mode {
        Mode::ScanOnce => run_scan_once(&cli),
        Mode::Console => run_console(&cli),
        Mode::Service => run_service(&cli),
        Mode::Help => Ok(()),
    };
    if let Err(message) = result {
        eprintln!("zug-indexer: {message}");
        std::process::exit(1);
    }
}

/// Attaches the launching console (when there is one) and re-binds
/// stdout/stderr to it.
///
/// The binary is linked for the `windows` subsystem, so it starts with no
/// console: `--console` diagnostics and `--help` would otherwise go nowhere.
/// A service start (no parent console) fails `AttachConsole` and stays quiet,
/// which is exactly what the SCM wants.
#[cfg(windows)]
fn attach_console() {
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    };
    use windows::Win32::System::Console::{
        AttachConsole, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
    };
    let name: Vec<u16> = "CONOUT$".encode_utf16().chain(Some(0)).collect();
    // SAFETY: `name` is NUL-terminated and alive for the call; the returned
    // handle is handed to the process std handles (the standard-console
    // contract: the process owns it for its lifetime, so it is not closed).
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
            return;
        }
        let Ok(handle) = CreateFileW(
            windows::core::PCWSTR(name.as_ptr()),
            FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            Default::default(),
            None,
        ) else {
            return;
        };
        let _ = SetStdHandle(STD_OUTPUT_HANDLE, handle);
        let _ = SetStdHandle(STD_ERROR_HANDLE, handle);
    }
}

#[cfg(not(windows))]
fn attach_console() {}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(tokens: &[&str]) -> Vec<String> {
        tokens.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn no_args_defaults_to_service() {
        let cli = parse_args(&[]).expect("parse");
        assert_eq!(cli.mode, Mode::Service);
        assert_eq!(cli.volume, "C:");
        assert!(!cli.allow_fallback);
        assert!(cli.db_path.is_none());
    }

    #[test]
    fn scan_once_selects_scan_mode() {
        let cli = parse_args(&args(&["--scan-once"])).expect("parse");
        assert_eq!(cli.mode, Mode::ScanOnce);
    }

    #[test]
    fn console_with_fallback_and_volume() {
        let cli =
            parse_args(&args(&["--console", "--allow-fallback", "--volume", "D:"])).expect("parse");
        assert_eq!(cli.mode, Mode::Console);
        assert!(cli.allow_fallback);
        assert_eq!(cli.volume, "D:");
    }

    #[test]
    fn db_override_and_volume_equals_form() {
        let cli = parse_args(&args(&[
            "--scan-once",
            "--volume=E:",
            "--db",
            r"C:\tmp\idx.db",
        ]))
        .expect("parse");
        assert_eq!(cli.volume, "E:");
        assert_eq!(cli.db_path, Some(PathBuf::from(r"C:\tmp\idx.db")),);
        let cli = parse_args(&args(&["--console", "--db-path=E:\\t\\idx.db"])).expect("parse");
        assert_eq!(cli.db_path, Some(PathBuf::from(r"E:\t\idx.db")));
    }

    #[test]
    fn unknown_argument_is_error() {
        assert!(parse_args(&args(&["--bogus"])).is_err());
        assert!(parse_args(&args(&["positional"])).is_err());
        assert!(parse_args(&args(&["--volume"])).is_err());
    }

    #[test]
    fn conflicting_modes_are_error() {
        assert!(parse_args(&args(&["--scan-once", "--console"])).is_err());
        assert!(parse_args(&args(&["--service", "--console"])).is_err());
    }

    #[test]
    fn help_wins_over_other_flags() {
        for flag in ["--help", "-h", "/?"] {
            let cli = parse_args(&args(&[flag])).expect("parse");
            assert_eq!(cli.mode, Mode::Help, "{flag}");
        }
        let cli = parse_args(&args(&["--scan-once", "--help"])).expect("parse");
        assert_eq!(cli.mode, Mode::Help);
    }

    #[test]
    fn pipe_sddl_grants_authenticated_users() {
        let sddl = pipe_security_descriptor();
        assert!(sddl.starts_with("D:"), "{sddl}");
        assert!(
            sddl.starts_with("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x0012018b;;;AU)"),
            "hardened AU ACE first: {sddl}"
        );
        // Explicit mask: read/write data + EA/read attrs but no
        // FILE_CREATE_PIPE_INSTANCE (0x0004) / FILE_WRITE_EA.
        let mask = 0x0012_018bu32;
        assert_eq!(mask & 0x0004, 0, "no pipe-create");
        assert_ne!(mask & 0x0002, 0, "FILE_WRITE_DATA present");
        // The UI client requests exactly this mask: if the two ever
        // drift apart, a standard user is denied with os error 5.
        assert_eq!(zug_index::protocol::PIPE_CLIENT_ACCESS_MASK, mask);
        assert!(
            sddl.contains(&format!(
                "(A;;0x{:08x};;;AU)",
                zug_index::protocol::PIPE_CLIENT_ACCESS_MASK
            )),
            "AU ACE grants exactly PIPE_CLIENT_ACCESS_MASK: {sddl}"
        );
        // The server's own account owns instance creation: every instance
        // after the first is a `CreateNamedPipeW` gated on
        // FILE_CREATE_PIPE_INSTANCE in the pipe DACL, which the AU ACE above
        // deliberately omits. Without this ACE a non-SYSTEM server can open
        // one instance and then never replenish the pool (os error 5).
        if let Some(sid) = current_user_sid() {
            assert!(
                sddl.ends_with(&format!("(A;;GA;;;{sid})")),
                "the server account may create instances: {sddl}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn pipe_sddl_parses_on_windows() {
        use windows::core::HSTRING;
        use windows::Win32::Foundation::{LocalFree, HLOCAL};
        use windows::Win32::Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        };
        use windows::Win32::Security::PSECURITY_DESCRIPTOR;
        let sddl = HSTRING::from(pipe_security_descriptor());
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: test-only parse of a string literal; `sd` is valid
        // output storage for the converted descriptor, freed below
        // with `LocalFree` exactly once.
        let result = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &sddl,
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
        };
        assert!(result.is_ok(), "SDDL must parse: {result:?}");
        assert!(!sd.is_invalid(), "parsed descriptor must be valid");
        // SAFETY: `sd` came from the converter above.
        unsafe { LocalFree(Some(HLOCAL(sd.0))) };
    }

    #[test]
    fn access_denied_is_only_win32_5() {
        assert!(is_access_denied(&VolumeError::Win32(5)));
        assert!(!is_access_denied(&VolumeError::Win32(38)));
        assert!(!is_access_denied(&VolumeError::Unsupported));
    }

    #[test]
    fn db_path_lands_in_zug_folder() {
        assert_eq!(
            db_path_in(Path::new(r"C:\ProgramData")),
            PathBuf::from(r"C:\ProgramData\Zug\index.db"),
        );
        assert_eq!(
            db_path_in(Path::new(r"C:\Users\dev\AppData\Local")),
            PathBuf::from(r"C:\Users\dev\AppData\Local\Zug\index.db"),
        );
    }

    #[test]
    fn console_prefers_program_data_then_falls_back() {
        let program = PathBuf::from(r"C:\ProgramData");
        let local = PathBuf::from(r"C:\Users\dev\AppData\Local");
        let chosen = choose_db_path(Some(program.clone()), Some(local.clone()), true, None, true);
        assert_eq!(chosen, PathBuf::from(r"C:\ProgramData\Zug\index.db"));
        let chosen = choose_db_path(Some(program), Some(local), false, None, true);
        assert_eq!(
            chosen,
            PathBuf::from(r"C:\Users\dev\AppData\Local\Zug\index.db")
        );
    }

    #[test]
    fn service_stays_on_program_data_even_when_unwritable() {
        // The service surfaces the real open error instead of
        // silently relocating the index; only `--console` falls back.
        let chosen = choose_db_path(
            Some(PathBuf::from(r"C:\ProgramData")),
            Some(PathBuf::from(r"C:\Users\dev\AppData\Local")),
            false,
            None,
            false,
        );
        assert_eq!(chosen, PathBuf::from(r"C:\ProgramData\Zug\index.db"));
    }

    #[test]
    fn db_override_always_wins() {
        let chosen = choose_db_path(
            Some(PathBuf::from(r"C:\ProgramData")),
            Some(PathBuf::from(r"C:\Users\dev\AppData\Local")),
            true,
            Some(PathBuf::from(r"E:\tmp\idx.db")),
            true,
        );
        assert_eq!(chosen, PathBuf::from(r"E:\tmp\idx.db"));
    }

    #[test]
    fn missing_roots_fall_back_to_bare_filename() {
        let chosen = choose_db_path(None, None, false, None, true);
        assert_eq!(chosen, PathBuf::from("index.db"));
        let chosen = choose_db_path(
            None,
            Some(PathBuf::from(r"C:\Users\dev\AppData\Local")),
            false,
            None,
            false,
        );
        assert_eq!(
            chosen,
            PathBuf::from(r"C:\Users\dev\AppData\Local\Zug\index.db")
        );
    }

    #[test]
    fn usage_mentions_every_mode() {
        let text = usage();
        for needle in [
            "--scan-once",
            "--console",
            "--allow-fallback",
            "--volume",
            "--db",
            PIPE_NAME,
        ] {
            assert!(text.contains(needle), "usage mentions {needle}");
        }
    }

    /// Serializes the tests that drive the process-wide STOP event:
    /// they cancel each other's overlapped I/O otherwise.
    #[cfg(windows)]
    static STOP_TEST_LOCK: Mutex<()> = Mutex::new(());

    /// Unique per-process test pipe name (never the production
    /// `\\.\pipe\zug-indexer` instance).
    #[cfg(windows)]
    fn test_pipe_name(tag: &str) -> String {
        format!(r"\\.\pipe\zug-indexer-test-{}-{tag}", std::process::id())
    }

    #[cfg(windows)]
    fn wide(name: &str) -> Vec<u16> {
        name.encode_utf16().chain(Some(0)).collect()
    }

    /// Creates an overlapped test instance (default DACL) wired to the
    /// process-wide STOP event.
    #[cfg(windows)]
    fn test_pipe(name: &str) -> OverlappedPipe {
        let handle = create_pipe_instance(&wide(name), None).expect("CreateNamedPipeW");
        let stop = stop_event_handle().expect("STOP_EVENT");
        OverlappedPipe::new(handle, stop).expect("OverlappedPipe::new")
    }

    /// Opens a test pipe with the **production** client access mask
    /// ([`zug_index::protocol::PIPE_CLIENT_ACCESS_MASK`]) instead of
    /// `GENERIC_READ | GENERIC_WRITE`, so the round-trip tests double as
    /// a check that the rights the UI asks for are inside the server
    /// DACL.
    #[cfg(windows)]
    fn open_test_client(name: &str) -> std::io::Result<std::fs::File> {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .access_mode(zug_index::protocol::PIPE_CLIENT_ACCESS_MASK)
            .open(name)
    }

    #[cfg(windows)]
    fn connect_client(name: &str) -> std::fs::File {
        open_test_client(name).expect("client connects")
    }

    /// Connects to a *server loop* instance, retrying briefly: the loop
    /// creates a fresh instance only after it finished the previous
    /// client, so `CreateFileW` can race it with
    /// `ERROR_FILE_NOT_FOUND`.
    #[cfg(windows)]
    fn connect_client_when_ready(name: &str) -> std::fs::File {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            match open_test_client(name) {
                Ok(client) => return client,
                Err(error) if std::time::Instant::now() >= deadline => {
                    panic!("client never connected to {name}: {error}")
                }
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(10)),
            }
        }
    }

    #[cfg(windows)]
    fn lock_stop_tests() -> std::sync::MutexGuard<'static, ()> {
        STOP_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The overlapped transport really speaks the protocol: framed
    /// request in, framed response out, then client EOF (which is what
    /// replaces `FlushFileBuffers`).
    #[cfg(windows)]
    #[test]
    fn overlapped_pipe_round_trips_a_frame_then_sees_eof() {
        use std::io::Write;
        let _serial = lock_stop_tests();
        clear_stop();
        let name = test_pipe_name("round-trip");
        let pipe = test_pipe(&name);
        let server = std::thread::spawn(move || {
            assert!(pipe.connect_or_stop().expect("connect"), "client connects");
            let mut reader: &OverlappedPipe = &pipe;
            assert_eq!(read_frame(&mut reader).expect("request frame"), b"ping");
            let mut writer: &OverlappedPipe = &pipe;
            write_frame(&mut writer, b"pong").expect("response frame");
            assert!(
                pipe.wait_for_client_close(CLIENT_CLOSE_TIMEOUT),
                "client closes after reading the response"
            );
        });
        let mut client = connect_client(&name);
        write_frame(&mut client, b"ping").expect("write request");
        client.flush().expect("flush client");
        assert_eq!(read_frame(&mut client).expect("read response"), b"pong");
        drop(client);
        server.join().expect("server thread");
        clear_stop();
    }

    /// The production client path end to end: `protocol::pipe_client_query`
    /// must connect to an instance created with the production
    /// [`PipeSecurity`] DACL
    /// (`D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x0012018b;;;AU)`) and complete a
    /// full framed request/response.
    ///
    /// Regression test for the os-error-5 bug: the client used to open the
    /// pipe with `GENERIC_READ | GENERIC_WRITE`, and `GENERIC_WRITE` expands
    /// to `FILE_APPEND_DATA` = `FILE_CREATE_PIPE_INSTANCE` (0x4), which the
    /// AU ACE deliberately withholds (no rogue pipe instances). Requesting
    /// `PIPE_CLIENT_ACCESS_MASK` keeps the open inside the grant, so it
    /// succeeds for a standard-user token (matched by `AU`) and for an
    /// elevated one (matched by `BA`).
    #[cfg(windows)]
    #[test]
    fn pipe_client_query_uses_the_production_dacl() {
        use zug_index::protocol::{
            decode_request, encode_response, pipe_client_query, IndexHit, IndexRequest,
            IndexResponse, PROTOCOL_VERSION,
        };
        // `pipe_client_query` is dry-run gated: with `ZUG_DRY_RUN`/lab it
        // records the intent and never opens a pipe, so there is nothing
        // live to prove here.
        if zug_platform::dry_run_enabled() {
            return;
        }
        let _serial = lock_stop_tests();
        clear_stop();
        let name = test_pipe_name("client-mask-dacl");
        // Created exactly like `serve_pipe_loop` creates the production
        // instance: same SDDL, same overlapped flags.
        let security = PipeSecurity::new().expect("production SDDL");
        let handle = create_pipe_instance(&wide(&name), Some(&security)).expect("CreateNamedPipeW");
        let pipe = OverlappedPipe::new(handle, stop_event_handle().expect("STOP_EVENT"))
            .expect("OverlappedPipe::new");
        let server = std::thread::spawn(move || {
            assert!(pipe.connect_or_stop().expect("connect"), "client connects");
            let mut reader: &OverlappedPipe = &pipe;
            let frame = read_frame(&mut reader).expect("request frame");
            let text = String::from_utf8(frame).expect("utf8 request");
            let request = decode_request(&text).expect("decode request");
            assert_eq!(request.query, "invoice");
            let response = IndexResponse {
                version: PROTOCOL_VERSION,
                hits: vec![IndexHit {
                    path: r"C:\Users\dev\Documents\invoice-2025-01.pdf".to_owned(),
                    file_name: "invoice-2025-01.pdf".to_owned(),
                    is_dir: false,
                    size_bytes: 48_211,
                    modified_unix: 1,
                }],
                indexed_count: 1,
                elapsed_ms: 0,
            };
            let json = encode_response(&response).expect("encode response");
            let mut writer: &OverlappedPipe = &pipe;
            write_frame(&mut writer, json.as_bytes()).expect("response frame");
            assert!(
                pipe.wait_for_client_close(CLIENT_CLOSE_TIMEOUT),
                "client closes after reading the response"
            );
        });
        let request = IndexRequest::new("invoice", 5);
        let response =
            pipe_client_query(&name, &request).expect("pipe_client_query over the production DACL");
        assert_eq!(response.hits.len(), 1, "the response frame arrives");
        assert_eq!(response.hits[0].file_name, "invoice-2025-01.pdf");
        server.join().expect("server thread");
        clear_stop();
    }

    /// Oracle race #1: STOP while a read is already pending on an idle
    /// client (the old code needed `CancelSynchronousIo` for this).
    #[cfg(windows)]
    #[test]
    fn stop_cancels_a_pending_read_on_an_idle_client() {
        use std::io::Read;
        let _serial = lock_stop_tests();
        clear_stop();
        let name = test_pipe_name("idle-stop");
        let pipe = test_pipe(&name);
        let (connected_tx, connected_rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            assert!(pipe.connect_or_stop().expect("connect"));
            connected_tx.send(()).expect("signal connected");
            let mut reader: &OverlappedPipe = &pipe;
            let mut buf = [0u8; 16];
            match reader.read(&mut buf) {
                Ok(read) => panic!("idle client read must block, returned {read} bytes"),
                Err(error) => error.kind(),
            }
        });
        let client = connect_client(&name);
        connected_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("server connected");
        let started = std::time::Instant::now();
        request_stop();
        let kind = server.join().expect("server thread");
        let elapsed = started.elapsed();
        drop(client);
        clear_stop();
        assert_eq!(
            kind,
            std::io::ErrorKind::ConnectionAborted,
            "STOP aborts the pending read"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "STOP must cancel a pending read immediately, took {elapsed:?}"
        );
    }

    /// Oracle race #2 (the finding itself): STOP lands *after*
    /// `ConnectNamedPipe` completed and *before* `ReadFile` is issued.
    /// Nothing is pending when `SetEvent` runs, yet the very next wait
    /// must observe the still-signaled manual-reset event instead of
    /// blocking on the idle client.
    #[cfg(windows)]
    #[test]
    fn stop_between_connect_and_read_is_never_lost() {
        use std::io::Read;
        let _serial = lock_stop_tests();
        clear_stop();
        let name = test_pipe_name("connect-read-gap");
        let pipe = test_pipe(&name);
        let (connected_tx, connected_rx) = std::sync::mpsc::channel();
        let (go_tx, go_rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            assert!(pipe.connect_or_stop().expect("connect"));
            connected_tx.send(()).expect("signal connected");
            // No I/O is pending while `go` arrives: STOP fires in this
            // window, exactly like the oracle finding.
            go_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .expect("go ahead");
            let mut reader: &OverlappedPipe = &pipe;
            let mut buf = [0u8; 16];
            match reader.read(&mut buf) {
                Ok(read) => panic!("read must not return data, got {read} bytes"),
                Err(error) => error.kind(),
            }
        });
        let client = connect_client(&name);
        connected_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("server connected");
        request_stop();
        let started = std::time::Instant::now();
        go_tx.send(()).expect("go ahead");
        let kind = server.join().expect("server thread");
        let elapsed = started.elapsed();
        drop(client);
        clear_stop();
        assert_eq!(
            kind,
            std::io::ErrorKind::ConnectionAborted,
            "a STOP from the connect/read gap is not lost"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "the read must not block on the idle client, took {elapsed:?}"
        );
    }

    /// The real server loop, end to end: it answers one framed request
    /// over an overlapped instance (client gets the full response and
    /// closes), then an idle client + `request_stop()` must end the
    /// loop immediately instead of wedging it in `ConnectNamedPipe`
    /// or `ReadFile`.
    #[cfg(windows)]
    #[test]
    fn pipe_server_loop_answers_a_client_then_exits_on_stop() {
        use std::io::Write;
        let _serial = lock_stop_tests();
        clear_stop();
        let store: SharedStore = Arc::new(Mutex::new(
            IndexStore::open_in_memory().expect("in-memory store"),
        ));
        let name = test_pipe_name("loop-end-to-end");
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let loop_name = name.clone();
        let server = std::thread::spawn(move || {
            let on_ready = || {
                let _ = ready_tx.send(());
            };
            // Production DACL on purpose: the loop only ever talks to a
            // client that requests `PIPE_CLIENT_ACCESS_MASK`, so the
            // hardened AU ACE (no FILE_CREATE_PIPE_INSTANCE) still lets
            // the exchange through.
            let security = PipeSecurity::new().expect("production SDDL");
            serve_pipe_at(&loop_name, store, Some(&on_ready), Some(&security))
        });
        ready_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("loop reports ready");
        // 1. One real request/response round trip.
        let mut client = connect_client_when_ready(&name);
        let request = zug_index::protocol::IndexRequest::new("a", 5);
        let json = zug_index::protocol::encode_request(&request).expect("encode request");
        write_frame(&mut client, json.as_bytes()).expect("write request");
        client.flush().expect("flush request");
        let frame = read_frame(&mut client).expect("read response");
        let text = String::from_utf8(frame).expect("utf8 response");
        let response = zug_index::protocol::decode_response(&text).expect("decode response");
        assert_eq!(
            response.version,
            zug_index::protocol::PROTOCOL_VERSION,
            "the loop answers the framed protocol"
        );
        // Closing is what the loop waits for instead of FlushFileBuffers.
        drop(client);
        // 2. An idle client must not keep the loop alive.
        let idle = connect_client_when_ready(&name);
        std::thread::sleep(std::time::Duration::from_millis(50));
        let started = std::time::Instant::now();
        request_stop();
        let result = server.join().expect("server thread");
        let elapsed = started.elapsed();
        drop(idle);
        clear_stop();
        assert!(result.is_ok(), "loop exits cleanly: {result:?}");
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "STOP must end the pipe loop immediately, took {elapsed:?}"
        );
    }

    /// A STOP that fired before the instance is served at all still
    /// unblocks `ConnectNamedPipe`, so shutdown never waits for a
    /// client that will never arrive.
    #[cfg(windows)]
    #[test]
    fn stop_before_connect_never_waits_for_a_client() {
        let _serial = lock_stop_tests();
        clear_stop();
        request_stop();
        let name = test_pipe_name("stop-first");
        let pipe = test_pipe(&name);
        let started = std::time::Instant::now();
        let connected = pipe.connect_or_stop().expect("connect");
        let elapsed = started.elapsed();
        clear_stop();
        assert!(!connected, "STOP before connect returns stopped");
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "ConnectNamedPipe must not wait for a client, took {elapsed:?}"
        );
    }

    /// A spare instance is already listening before the loop waits on it: the
    /// client's `CreateFileW` succeeds with no retry, which is the whole point
    /// of pre-creating instances (`ERROR_PIPE_BUSY` gaps on rapid keystrokes).
    #[cfg(windows)]
    #[test]
    fn a_spare_instance_listens_before_it_is_waited_on() {
        let _serial = lock_stop_tests();
        clear_stop();
        let name = test_pipe_name("spare-listening");
        let spare = Spare::create(&wide(&name), stop_event_handle().expect("STOP_EVENT"), None)
            .expect("spare instance");
        // No `connect_client_when_ready` retry loop: the instance must accept
        // the client immediately.
        let client = connect_client(&name);
        let Spare { pending, pipe } = spare;
        assert!(
            pipe.wait_connect(pending).expect("connect"),
            "client attached"
        );
        drop(client);
        clear_stop();
    }

    /// Rapid queries must never hit a pipe gap: while one query is being
    /// answered the next client connects to a spare instance that is already
    /// listening, so a burst of keystrokes all get real answers.
    #[cfg(windows)]
    #[test]
    fn rapid_queries_are_answered_without_pipe_gaps() {
        use zug_index::protocol::{pipe_client_query, IndexRequest};
        if zug_platform::dry_run_enabled() {
            return;
        }
        let _serial = lock_stop_tests();
        clear_stop();
        let mut store = IndexStore::open_in_memory().expect("store");
        store
            .upsert_snapshot(&IndexSnapshot::new(
                vec![
                    zug_index::entry::FileEntry::new(
                        Path::new(r"C:\Docs\invoice-2025-01.pdf"),
                        zug_index::entry::EntryKind::File,
                        1,
                    ),
                    zug_index::entry::FileEntry::new(
                        Path::new(r"C:\Docs\notes.md"),
                        zug_index::entry::EntryKind::File,
                        1,
                    ),
                ],
                "C:",
            ))
            .expect("seed");
        let store: SharedStore = Arc::new(Mutex::new(store));
        let name = test_pipe_name("rapid-queries");
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let loop_name = name.clone();
        let server = std::thread::spawn(move || {
            let on_ready = || {
                let _ = ready_tx.send(());
            };
            serve_pipe_at(&loop_name, store, Some(&on_ready), None)
        });
        ready_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("loop reports ready");
        for query in ["invoice", "notes", "invo", "notes.md"] {
            let response = pipe_client_query(&name, &IndexRequest::new(query, 5))
                .unwrap_or_else(|err| panic!("rapid query {query:?} answered: {err}"));
            assert!(
                !response.hits.is_empty(),
                "query {query:?} returns a hit: {response:?}"
            );
            assert_eq!(response.indexed_count, 2);
        }
        request_stop();
        let result = server.join().expect("server thread");
        clear_stop();
        assert!(result.is_ok(), "loop exits cleanly: {result:?}");
    }

    /// A server that accepts but never answers must not wedge the client: the
    /// overlapped exchange gives up on its deadline and Search Files falls back
    /// to the in-process snapshot.
    #[cfg(windows)]
    #[test]
    fn pipe_client_query_abandons_a_stalled_server() {
        use zug_index::protocol::{pipe_client_query, IndexRequest};
        if zug_platform::dry_run_enabled() {
            return;
        }
        let _serial = lock_stop_tests();
        clear_stop();
        let name = test_pipe_name("stalled-server");
        let pipe = test_pipe(&name);
        let server = std::thread::spawn(move || {
            let pending = pipe.start_connect().expect("start connect");
            assert!(pipe.wait_connect(pending).expect("connect"));
            // Read the request, then stall: no response frame.
            let mut reader: &OverlappedPipe = &pipe;
            let _ = read_frame(&mut reader);
            std::thread::sleep(std::time::Duration::from_millis(600));
        });
        let started = std::time::Instant::now();
        let error = pipe_client_query(&name, &IndexRequest::new("invoice", 5))
            .expect_err("a stalled server must not answer");
        let elapsed = started.elapsed();
        server.join().expect("server thread");
        clear_stop();
        assert!(
            error.to_string().contains("timeout"),
            "the client abandons the pipe on its deadline: {error}"
        );
        assert!(
            elapsed < std::time::Duration::from_millis(1500),
            "the query must fail fast, took {elapsed:?}"
        );
    }
}
