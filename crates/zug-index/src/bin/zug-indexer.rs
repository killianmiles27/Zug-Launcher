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

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use zug_index::protocol::{is_connected_error, PIPE_NAME};
use zug_index::service::SERVICE_NAME;
use zug_index::store::IndexStore;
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

/// SDDL for `\\.\pipe\zug-indexer`: LocalSystem + Administrators +
/// Authenticated Users get full control (`GA`), so standard-user
/// `zug.exe` can query the LocalSystem service. The binary feeds
/// this to `ConvertStringSecurityDescriptorToSecurityDescriptorW`
/// and hands the result to `CreateNamedPipeW` (see `PipeSecurity`).
fn pipe_security_descriptor() -> &'static str {
    "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;AU)"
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
        });
    }
    match enumerate_volume_usn(volume, 0) {
        Ok(records) => {
            store
                .apply_usn_records_detailed(&records, volume)
                .map_err(|err| format!("apply MFT records for {volume}: {err}"))?;
            let entries = store
                .count()
                .map_err(|err| format!("count after MFT scan: {err}"))?;
            Ok(ScanOutcome {
                entries,
                elapsed_ms: started.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
                source: ScanSource::Mft,
                db_path: db_path.to_path_buf(),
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

fn stop_requested() -> bool {
    STOP_REQUESTED.load(std::sync::atomic::Ordering::SeqCst)
}

fn request_stop() {
    STOP_REQUESTED.store(true, std::sync::atomic::Ordering::SeqCst);
}

fn clear_stop() {
    STOP_REQUESTED.store(false, std::sync::atomic::Ordering::SeqCst);
}

/// Spawns the USN journal tailer: polls `read_usn_journal` for
/// `volume` from the journal `next_usn`, applies new records, and
/// advances the cursor. Journal wrap (`first_usn > cursor`) resets
/// the cursor. Exits when [`request_stop`] fires.
fn spawn_usn_tailer(store: SharedStore, volume: String) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("zug-indexer-usn".to_owned())
        .spawn(move || {
            let mut cursor = query_usn_journal(&volume)
                .map(|info| info.next_usn)
                .unwrap_or(0);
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
                if let Ok(info) = query_usn_journal(&volume) {
                    if cursor < info.first_usn {
                        cursor = info.first_usn;
                    }
                }
                match read_usn_journal(&volume, cursor) {
                    Ok(records) => {
                        if records.is_empty() {
                            continue;
                        }
                        let max_usn = records.iter().map(|record| record.usn).max();
                        {
                            let mut guard = lock_store(&store);
                            let _ = guard.apply_usn_records_detailed(&records, &volume);
                        }
                        if let Some(last) = max_usn {
                            cursor = last.saturating_add(1);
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

/// Best-effort self-connect to unblock a synchronous
/// `ConnectNamedPipe`. The handler threads call this after setting
/// the stop flag so the pipe loop wakes, notices the flag, and
/// exits instead of waiting for a real client.
#[cfg(windows)]
fn wake_pipe_server() {
    let _ = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(PIPE_NAME);
}

#[cfg(not(windows))]
fn wake_pipe_server() {}

#[cfg(not(windows))]
fn serve_pipe_loop(_store: SharedStore) -> Result<(), String> {
    Err("named pipes require Windows".to_owned())
}

/// Synchronous pipe server loop (Windows): one `CreateNamedPipeW`
/// instance per accept, then one framed exchange via
/// [`zug_index::protocol::handle_stream`]. The DACL comes from
/// [`PipeSecurity`] so standard users can connect. Every HANDLE is
/// owned exactly once: either closed manually after a failed
/// connect, or adopted by [`std::fs::File`] (whose `Drop` closes it)
/// after a successful one.
#[cfg(windows)]
fn serve_pipe_loop(store: SharedStore) -> Result<(), String> {
    use std::os::windows::io::FromRawHandle;
    use windows::Win32::Storage::FileSystem::FlushFileBuffers;
    use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    let security = PipeSecurity::new()?;
    let pipe_name: Vec<u16> = PIPE_NAME.encode_utf16().chain(Some(0)).collect();
    while !stop_requested() {
        // SAFETY: `pipe_name` is NUL-terminated and alive for the
        // call; `security.sa` points at the live SD owned by
        // `PipeSecurity` (see its `SAFETY` notes). The returned
        // HANDLE is checked for INVALID_HANDLE_VALUE and is closed
        // exactly once below (manually on the error path, via the
        // `File` below otherwise).
        let server = unsafe {
            CreateNamedPipeW(
                windows::core::PCWSTR(pipe_name.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                0,
                0,
                0,
                Some(&security.sa),
            )
        };
        if server.is_invalid() {
            if stop_requested() {
                break;
            }
            eprintln!("zug-indexer: CreateNamedPipeW failed: {}", last_io_error());
            std::thread::sleep(std::time::Duration::from_millis(200));
            continue;
        }
        // SAFETY: `server` is a live pipe handle; blocks until a
        // client connects (or the stop handler's wake-connect).
        let connected = unsafe { ConnectNamedPipe(server, None) };
        if connected.is_err() {
            // SAFETY: `server` is still a live pipe handle here; it
            // is closed before continuing, exactly once.
            let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
            if !is_connected_error(code) {
                // SAFETY: see above; close the unconnected instance.
                unsafe {
                    let _ = windows::Win32::Foundation::CloseHandle(server);
                };
                if stop_requested() {
                    break;
                }
                eprintln!("zug-indexer: ConnectNamedPipe failed: win32 {code}");
                std::thread::sleep(std::time::Duration::from_millis(200));
                continue;
            }
        }
        // SAFETY: `server` is a live, connected pipe handle; `File`
        // takes ownership (closes via CloseHandle in `Drop`). The
        // writer is a `try_clone` dup, so reads and writes may pass
        // through one handle each without aliasing a second close.
        let mut file = unsafe { std::fs::File::from_raw_handle(server.0) };
        let mut writer = match file.try_clone() {
            Ok(writer) => writer,
            Err(error) => {
                eprintln!("zug-indexer: pipe dup failed: {error}");
                continue;
            }
        };
        {
            let guard = lock_store(&store);
            let _ = zug_index::protocol::handle_stream(&mut file, &mut writer, &guard);
        }
        // SAFETY: `server` is still the live pipe handle (the two
        // `File`s own it and outlive these calls; `Disconnect` must
        // run before the `Drop` close).
        unsafe {
            let _ = FlushFileBuffers(server);
        };
        // SAFETY: see above.
        unsafe {
            let _ = DisconnectNamedPipe(server);
        };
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

/// `--console` Ctrl+C / Ctrl+Close handler. Only touches the atomic
/// stop flag and a best-effort pipe wake — no locks, no allocation —
/// so it is safe from signal context; the main loop does the real
/// shutdown (joining the tailer, draining the pipe).
#[cfg(windows)]
unsafe extern "system" fn console_ctrl_handler(ctrl_type: u32) -> windows::core::BOOL {
    if ctrl_type == windows::Win32::System::Console::CTRL_C_EVENT
        || ctrl_type == windows::Win32::System::Console::CTRL_CLOSE_EVENT
        || ctrl_type == windows::Win32::System::Console::CTRL_BREAK_EVENT
    {
        request_stop();
        wake_pipe_server();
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
    // SAFETY: `console_ctrl_handler` is an `extern "system"` callback
    // that only touches an `AtomicBool` and a best-effort pipe open;
    // installing it performs no allocation and the handler stays
    // installed for the process lifetime.
    unsafe {
        let _ = windows::Win32::System::Console::SetConsoleCtrlHandler(
            Some(console_ctrl_handler),
            true,
        );
    }
    clear_stop();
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
    let tailer = spawn_usn_tailer(Arc::clone(&shared), cli.volume.clone());
    let result = serve_pipe_loop(shared);
    request_stop();
    wake_pipe_server();
    let _ = tailer.join();
    println!("zug-indexer console: stopped");
    result
}

/// SCM `SERVICE_STATUS_HANDLE` as `usize` (raw pointer is not
/// `Sync`; the service owns exactly one handle in its lifetime).
#[cfg(windows)]
static SERVICE_HANDLE: Mutex<usize> = Mutex::new(0);

/// CLI captured for the SCM service thread (the dispatcher starts
/// the service long after `run_service` runs, so the arguments
/// are stashed here first).
#[cfg(windows)]
static SERVICE_CLI: Mutex<Option<Cli>> = Mutex::new(None);

/// Reports `SERVICE_STATUS` to SCM (no-op when no handle is
/// registered; failure is logged, never panics).
#[cfg(windows)]
fn report_service_status(state: windows::Win32::System::Services::SERVICE_STATUS_CURRENT_STATE) {
    use windows::Win32::System::Services::{
        SetServiceStatus, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_RUNNING,
        SERVICE_START_PENDING, SERVICE_STATUS_HANDLE, SERVICE_WIN32_OWN_PROCESS,
    };
    let raw = *SERVICE_HANDLE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let handle = SERVICE_STATUS_HANDLE(raw as *mut std::ffi::c_void);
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
        dwWin32ExitCode: 0,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: if state == SERVICE_START_PENDING {
            30_000
        } else {
            0
        },
    };
    // SAFETY: `handle` came from `RegisterServiceCtrlHandlerExW`
    // in `service_main_inner` and is valid until the service exits
    // (it is never closed); `status` outlives the call.
    let result = unsafe { SetServiceStatus(handle, &status) };
    if let Err(error) = result {
        eprintln!("zug-indexer: SetServiceStatus failed: {error}");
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
        SERVICE_RUNNING, SERVICE_STOPPED, SERVICE_STOP_PENDING,
    };
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            request_stop();
            report_service_status(SERVICE_STOP_PENDING);
            wake_pipe_server();
            0
        }
        SERVICE_CONTROL_INTERROGATE => {
            report_service_status(if stop_requested() {
                SERVICE_STOPPED
            } else {
                SERVICE_RUNNING
            });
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
/// start). Reports START_PENDING → RUNNING → STOPPED and serves
/// until `SERVICE_CONTROL_STOP` sets the stop flag.
#[cfg(windows)]
fn service_main_inner() {
    use windows::Win32::System::Services::{
        RegisterServiceCtrlHandlerExW, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STOPPED,
    };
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
    *SERVICE_HANDLE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = handle.0 as usize;
    report_service_status(SERVICE_START_PENDING);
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
                }
                Err(error) => {
                    // The service still goes RUNNING with whatever
                    // is already in `index.db`: the tailer retries
                    // the journal from scratch, and the UI sees the
                    // persisted index instead of a dead service.
                    eprintln!("zug-indexer service: initial scan failed: {error}");
                }
            }
            let shared: SharedStore = Arc::new(Mutex::new(store));
            let tailer = spawn_usn_tailer(Arc::clone(&shared), cli.volume.clone());
            (Some(shared), Some(tailer))
        }
        Err(error) => {
            eprintln!("zug-indexer service: {error}");
            (None, None)
        }
    };
    report_service_status(SERVICE_RUNNING);
    // Serve until `SERVICE_CONTROL_STOP` sets the stop flag (the
    // handler also wakes the pipe loop). Without a store there is
    // nothing to serve, so fall straight through to STOPPED and
    // let the failed start surface in SCM instead of a zombie
    // RUNNING service with no index.
    if let Some(shared) = shared {
        if let Err(error) = serve_pipe_loop(shared) {
            eprintln!("zug-indexer service: {error}");
        }
    }
    if let Some(tailer) = tailer {
        let _ = tailer.join();
    }
    report_service_status(SERVICE_STOPPED);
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
            eprintln!("zug-indexer: {message}");
            std::process::exit(2);
        }
    };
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
            sddl.contains("AU"),
            "authenticated users read/write: {sddl}"
        );
        assert!(sddl.contains("SY"), "local system: {sddl}");
        assert!(sddl.contains("BA"), "administrators: {sddl}");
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
}
