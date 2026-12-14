// NEVER allocate a console, not even in a debug build: `zug.exe` is started
// from the Start Menu, from `zug://` links, from the `Check for Updates`
// relaunch and from `--show`, and a cmd window flashing up on every boot is
// worse than losing `println!`. Startup and error diagnostics go to the
// rolling log below; a developer who wants them on screen passes `--console`
// (or runs a lab instance, which attaches the parent console too).
#![cfg_attr(windows, windows_subsystem = "windows")]
//! `zug.exe` — the Zug Launcher binary.
//!
//! Two launch modes:
//!
//! * normal — one pre-warmed hidden glass window (CORE-03): created hidden at
//!   boot and painted once, then shown synchronously on the Alt+Space hotkey
//!   (CORE-01) and hidden again on the next trigger, never destroyed;
//! * **lab** (`zug.exe --lab <name>`, AGENTS.md §4) — an isolated instance that
//!   owns `%LOCALAPPDATA%\ZugLab\<name>`, runs dry-run, owns no hotkey and no
//!   keyboard hook, and never takes focus. See [`zug_app::lab`].

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{App, AppContext, Application, AsyncApp};
use zug_app::{
    assets::ZugAssets,
    desktop_catalog::DesktopCatalog,
    desktop_exec::DesktopExecContext,
    desktop_hooks::{self, CommandHotkeyTrigger, DesktopHooks},
    desktop_shell::RootFileSearch,
    diagnostics::redact as redact_log_line,
    game_mode,
    hotkey::{AnyTriggerWake, AppHotkey, HotkeyStatus, TriggerNotify},
    lab::LabRuntime,
    placement, taskbar,
    tray_host::{self, TrayAction, TrayHost},
    update, window_lifecycle, LauncherView,
};
use zug_config::{ConfigFile, ConfigStore};
use zug_lab::LabAppState;
use zug_platform::instance_lock::{self, InstanceLock};

// ── Console + rolling log ─────────────────────────────────────────────────

/// `%LOCALAPPDATA%\Zug\zug.log` is capped at this size; the previous file
/// rolls to `zug.log.1`, so a support request for "the log" can never return
/// an unbounded file (and the log can never fill a user's disk).
const LOG_MAX_BYTES: u64 = 256 * 1024;
const LOG_FILE_NAME: &str = "zug.log";
const LOG_ROTATED_NAME: &str = "zug.log.1";

/// `ATTACH_PARENT_PROCESS` (`(DWORD)-1`) for `AttachConsole`.
const ATTACH_PARENT_PROCESS: u32 = u32::MAX;

/// Set once the process owns a console (parent attached, or the explicit
/// `--console` allocation). `diag` then echoes to stderr as well as the log.
static CONSOLE_ATTACHED: AtomicBool = AtomicBool::new(false);

/// Where [`append_log`] writes: `None` until [`init_log_file`] runs, and
/// permanently `None` in lab runs (a lab instance owns its own transcript and
/// must never write the production log — AGENTS.md §2.3).
static LOG_FILE: Mutex<Option<PathBuf>> = Mutex::new(None);

/// One startup/error diagnostic: the rolling log always, and stderr only when
/// a console is attached (`--console`/`--lab`). Replaces the raw `eprintln!`s
/// that used to be visible only to whoever happened to launch a debug build.
///
/// Every line is redacted first ([`redact_log_line`]): the rolling log is
/// the file a user attaches to a support request, so it must never carry
/// a secret, a search query, clipboard text, forwarded arguments, or an
/// absolute file path (which names the Windows account), whatever error
/// text a caller interpolated.
fn diag(line: impl AsRef<str>) {
    let line = redact_log_line(line.as_ref());
    if CONSOLE_ATTACHED.load(Ordering::Relaxed) {
        eprintln!("{line}");
    }
    append_log(&line);
}

/// Points the rolling log at `%LOCALAPPDATA%\Zug\zug.log` (falling back to
/// `%TEMP%\Zug\zug.log`), creating the directory. Idempotent.
fn init_log_file() {
    let path = log_path();
    if let Some(path) = path.as_ref() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    if let Ok(mut guard) = LOG_FILE.lock() {
        *guard = path;
    }
}

/// `<LOCALAPPDATA>\Zug\zug.log`, or a temp-dir fallback when the profile has no
/// `LOCALAPPDATA` (portable/test environments).
fn log_path() -> Option<PathBuf> {
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(local).join("Zug").join(LOG_FILE_NAME));
    }
    let temp = std::env::temp_dir();
    if temp.as_os_str().is_empty() {
        return None;
    }
    Some(temp.join("Zug").join(LOG_FILE_NAME))
}

/// Whether appending `incoming` bytes to `current_len` would pass `cap`.
/// Pure so the 256 KiB cap is testable without touching the filesystem.
fn should_rotate(current_len: u64, incoming: usize, cap: u64) -> bool {
    incoming as u64 > cap.saturating_sub(current_len)
}

/// Appends one timestamped line to the rolling log, rotating first when the
/// cap is reached. Every failure is swallowed: diagnostics must never be the
/// reason a launcher fails to start.
fn append_log(line: &str) {
    let path = match LOG_FILE.lock() {
        Ok(guard) => guard.clone(),
        Err(_) => return,
    };
    let Some(path) = path else { return };
    let entry = format!("[{}] {line}\n", local_timestamp());
    let current_len = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
    if should_rotate(current_len, entry.len(), LOG_MAX_BYTES) {
        rotate_log(&path);
    }
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = file.write_all(entry.as_bytes());
    }
}

/// Rolls `path` to `zug.log.1` (replacing the previous one).
fn rotate_log(path: &Path) {
    let rotated = path.with_file_name(LOG_ROTATED_NAME);
    let _ = std::fs::remove_file(&rotated);
    let _ = std::fs::rename(path, &rotated);
}

/// `YYYY-MM-DD hh:mm:ss` in local time (kernel32 `GetLocalTime`), so the log a
/// user pastes into an issue reads as wall clock rather than epoch seconds.
#[cfg(windows)]
fn local_timestamp() -> String {
    // Hand-declared like `zug_sys::exec`: `Win32_System_SystemInformation` is
    // not in this crate's `windows` features and cannot be added here.
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct SystemTimeRaw {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocalTime(st: *mut SystemTimeRaw);
    }
    let mut now = SystemTimeRaw::default();
    // SAFETY: `now` is valid out-storage for one documented SYSTEMTIME
    // (8 x WORD) and outlives the call.
    unsafe { GetLocalTime(&mut now) };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        now.year, now.month, now.day, now.hour, now.minute, now.second
    )
}

#[cfg(not(windows))]
fn local_timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    format!("epoch:{secs}")
}

/// Attaches the launching terminal's console so `--console`/`--lab` diagnostics
/// land on screen. Returns whether a console is usable afterwards.
///
/// `allow_new_console` is only ever `true` for an explicit `--console`: a lab
/// run never gets a fresh console window, and a normal boot never touches this
/// path at all.
#[cfg(windows)]
fn attach_console(allow_new_console: bool) -> bool {
    // Hand-declared (kernel32, always linked) for the same reason as
    // `GetLocalTime`: `Win32_System_Console` is not in this crate's features,
    // and Cargo.toml is not ours to edit in this slice.
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
        fn AllocConsole() -> i32;
    }
    // SAFETY: both calls take no pointers; a non-zero result means success.
    let attached = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } != 0;
    if attached {
        return true;
    }
    if allow_new_console {
        // SAFETY: as above. Only reached for an explicit `--console` launch
        // that has no parent console (e.g. started from Explorer).
        return unsafe { AllocConsole() } != 0;
    }
    false
}

#[cfg(not(windows))]
fn attach_console(_allow_new_console: bool) -> bool {
    false
}

/// How a launch related to the single-instance guard (CORE-16).
enum InstanceStart {
    /// This process owns the mutex and serves forwarded launches.
    Primary(InstanceLock),
    /// Another instance took the arguments: this launch exits successfully.
    Forwarded,
    /// The guard itself failed (system error): keep launching rather than
    /// telling the user their launcher is broken.
    Unlocked,
}

/// Acquires the instance lock for a normal (non-lab) launch, or forwards this
/// launch's arguments to the running instance.
///
/// A second manual launch forwards `--show`, so opening Zug from the Start Menu
/// while it is already running focuses the existing window instead of starting
/// a second `zug.exe` (which used to double the hotkey, the tray icon and the
/// clipboard capture thread). `--console` is a local debugging flag and is
/// never forwarded.
fn acquire_instance(cli_args: &[String], log_enabled: bool) -> InstanceStart {
    // The lock can outlive the process that created it: after a crash or a
    // kill, a stale mutex object with no pipe behind it makes forwarding
    // report `Primary`. Exiting there loses the user's launch, so the mutex
    // is retried a bounded number of times instead (the previous primary may
    // also still be coming up, and its pipe appears within this window).
    let mut retry_logged = false;
    for attempt in 0..=INSTANCE_ACQUIRE_RETRIES {
        match instance_lock::try_acquire_instance() {
            Ok(lock) => return InstanceStart::Primary(lock),
            Err(err) if err.is_already_running() => {
                let args = forwarded_args(cli_args);
                match instance_lock::forward_to_primary(&args) {
                    Ok(instance_lock::ForwardOutcome::Forwarded) => {
                        if log_enabled {
                            diag(forwarded_log_line(&args));
                        }
                        return InstanceStart::Forwarded;
                    }
                    Ok(instance_lock::ForwardOutcome::Primary) => {
                        if attempt < INSTANCE_ACQUIRE_RETRIES {
                            if log_enabled && !retry_logged {
                                diag(
                                    "zug: instance lock held without a pipe; retrying the lock \
                                     instead of losing this launch",
                                );
                                retry_logged = true;
                            }
                            std::thread::sleep(INSTANCE_ACQUIRE_RETRY_DELAY);
                        } else if log_enabled {
                            diag(
                                "zug: another process holds the instance lock without a \
                                 forward pipe; exiting",
                            );
                        }
                    }
                    Err(err) => {
                        if log_enabled {
                            diag(format!(
                                "zug: could not forward to the running instance: {err}"
                            ));
                        }
                        return InstanceStart::Forwarded;
                    }
                }
            }
            Err(err) => {
                if log_enabled {
                    diag(format!("zug: could not take the instance lock: {err}"));
                }
                return InstanceStart::Unlocked;
            }
        }
    }
    InstanceStart::Forwarded
}

/// The diagnostic for a forwarded second launch. Only the argument
/// *count* is logged: the arguments themselves can carry a `zug://`
/// deep link (with its query) or a file path, and the rolling log is a
/// shareable support artifact.
fn forwarded_log_line(args: &[String]) -> String {
    format!(
        "zug: forwarded {} arg(s) to the running instance",
        args.len()
    )
}

/// How many extra times a launch retries the instance mutex when the lock is
/// held but no primary pipe answers.
const INSTANCE_ACQUIRE_RETRIES: u32 = 3;
/// Delay between those retries (each forward attempt already spends up to
/// ~500 ms waiting for a starting primary's pipe).
const INSTANCE_ACQUIRE_RETRY_DELAY: Duration = Duration::from_millis(40);

/// The argv a second instance forwards to the primary: `--show` for a plain
/// second launch, otherwise the user's own arguments without the local
/// `--console` debugging flag.
fn forwarded_args(cli_args: &[String]) -> Vec<String> {
    let mut args: Vec<String> = cli_args
        .iter()
        .filter(|arg| arg.as_str() != "--console")
        .cloned()
        .collect();
    if args.is_empty() {
        args.push("--show".to_owned());
    }
    args
}

/// Whether a forwarded second launch should show the launcher.
///
/// Every forwarding path means "the user wants Zug now" (a plain second launch
/// forwards `--show`), so only an explicit `--no-show` opts out.
fn forwarded_request_shows(args: &[String]) -> bool {
    !args.iter().any(|arg| arg == "--no-show")
}

/// Rebuilds the event-driven wake seam from the currently installed triggers.
///
/// The first `stable` entries belong to the launcher hotkey, Alt+PrintScreen
/// and the desktop-hook controller; the tap chords after them are re-collected
/// whenever `config.toml` reloads (a chord added at runtime must wake the loop
/// too). Returned as `(wakes, stable)`.
fn collect_hotkey_wakes(
    forwarded: &TriggerNotify,
    hotkey: &AppHotkey,
    alt_prtsc: Option<&zug_platform::hotkey::HotkeyHandle>,
    hooks: &Arc<Mutex<DesktopHooks>>,
) -> (Vec<TriggerNotify>, usize) {
    // A forwarded second launch (CORE-16) wakes the hidden loop exactly like a
    // hotkey press, so opening Zug from the Start Menu shows it on the same
    // tick instead of on the next 100 ms housekeeping sweep.
    let mut wakes: Vec<TriggerNotify> = vec![forwarded.clone()];
    if let Some(notify) = hotkey.notify() {
        wakes.push(notify);
    }
    if let Some(handle) = alt_prtsc {
        wakes.push(handle.notify());
    }
    let mut stable = wakes.len();
    if let Ok(hooks) = hooks.lock() {
        wakes.push(hooks.notify());
        stable = wakes.len();
        wakes.extend(hooks.tap_hotkey_notifiers());
    }
    (wakes, stable)
}

/// Balloon copy for a boot hotkey conflict (the notice the tray shows instead
/// of stealing focus with a forced window).
const HOTKEY_CONFLICT_BALLOON_TITLE: &str = "Alt+Space is already in use";
const HOTKEY_CONFLICT_BALLOON_BODY: &str = "Rebind the launcher hotkey in Settings.";

/// Command id the tray's `Check for Updates` item dispatches through the view.
const CHECK_UPDATES_COMMAND_ID: &str = "check-updates";

/// How often the poll loop re-reads `config.toml` for per-command
/// hotkey bindings (SRCH-07). `set_command_hotkeys` ignores an unchanged
/// set, so this costs one small config re-read per tick until the user
/// edits the file.
const COMMAND_HOTKEY_REFRESH: Duration = Duration::from_secs(2);

// Track 2, fix 3 — event-driven wake. The hotkey thread signals a wake
// notifier the moment it queues `Alt+Space` / `Alt+PrintScreen`, so the loop
// below *awaits* those channels instead of re-checking them on a timer: the
// show path starts on the tick the key was pressed on (no 12 ms queue delay)
// and a hidden launcher idles instead of waking 83×/s. The same seam now
// carries the desktop hooks: Win+V, hold-to-show and double-tap signal the
// controller's token from their own hook threads, and every registered tap
// chord brings its own. The hidden tick is therefore only a housekeeping
// sweep for the sources that have no wake channel of their own — tray icon,
// the bare-Win tap hook, game-mode events and the config re-read — so 100 ms
// (10 wake-ups/s) is plenty and invisible next to their own latency budgets.
const HIDDEN_HOUSEKEEPING_INTERVAL: Duration = Duration::from_millis(100);
// Bare-Win tap (CORE-02): `start_menu::try_install` hands back only a polling
// handle (no notifier), so that one source still rides the sweep. While it is
// live the sweep runs inside the 16 ms show budget instead of 100 ms; with the
// replacement off, the lazy interval above applies unchanged.
const BARE_WIN_TAP_POLL_INTERVAL: Duration = Duration::from_millis(12);
// Visible stays at 8 ms: dismissals, focus-loss and file results are measured
// against this cadence, and a visible launcher is expected to be busy.
const VISIBLE_POLL_INTERVAL: Duration = Duration::from_millis(8);
const QUICK_AI_REPAINT_INTERVAL: Duration = Duration::from_millis(16);

/// Grace after a show before clicking outside hides the launcher. Guards
/// against activation racing the hide (Raycast-style focus-loss).
const FOCUS_LOSS_GRACE: Duration = Duration::from_millis(250);

/// Debounce after hiding the launcher from an in-window keydown so a
/// simultaneous in-window `Alt+Space` and global hotkey trigger never
/// double-toggle the window back open.
///
/// Was 80 ms, which made a fast Alt+Space tap-tap-tap feel sticky: the third
/// tap landed inside the debounce and was silently dropped. 25 ms is still
/// comfortably longer than the hole a hide leaves — the duplicate trigger it
/// queues is handled on the very next wake (timerless, see
/// [`wait_for_tick`]), so this now only has to outlast the toggle round trip —
/// while a deliberate reopen is never swallowed
/// (EVALUATION_VS_RAYCAST.md Track 2, fix 1).
const HIDE_TOGGLE_DEBOUNCE: Duration = Duration::from_millis(25);

/// Waits for the next poll tick, event-driven while the launcher is hidden.
///
/// * **Visible** — the unchanged 8 ms cadence: input, focus-loss and repaint
///   all run against it, and a visible launcher is expected to be busy.
/// * **Hidden** — resolves the instant a global hotkey fires: the platform
///   wake notifier is signalled from the hotkey thread as it queues the
///   trigger, so `ShowWindow` is never queued behind a poll interval. Win+V
///   and the SRCH-07 hold/double-tap chords signal the desktop-hook token the
///   same way. The housekeeping timeout then only covers the sources that
///   have no wake channel (tray, the bare-Win tap hook, game mode, config
///   re-read), and it tightens to
///   [`BARE_WIN_TAP_POLL_INTERVAL`] while that hook is installed.
async fn wait_for_tick(
    visible: bool,
    bare_win_tap_active: bool,
    wakes: &[TriggerNotify],
    cx: &AsyncApp,
) {
    use gpui::FutureExt;

    if visible {
        cx.background_executor().timer(VISIBLE_POLL_INTERVAL).await;
        return;
    }
    // `TriggerNotify` is sticky, so a trigger that arrived between two ticks
    // is still pending and resolves this wait immediately: the relaxed
    // housekeeping interval can never swallow a hotkey.
    let _ = AnyTriggerWake::new(wakes.iter().cloned())
        .with_timeout(
            hidden_tick_interval(bare_win_tap_active),
            cx.background_executor(),
        )
        .await;
}

/// The hidden housekeeping interval for this tick.
///
/// Every source with a wake channel resolves [`wait_for_tick`] early, so this
/// only bounds the sources that are polled: the tray host, game-mode events,
/// the config re-read and the bare-Win tap hook. The Start Menu replacement
/// has no notifier, so its owner keeps the sweep inside the 16 ms show budget
/// ([`BARE_WIN_TAP_POLL_INTERVAL`]); otherwise the lazy interval applies.
fn hidden_tick_interval(bare_win_tap_active: bool) -> Duration {
    if bare_win_tap_active {
        BARE_WIN_TAP_POLL_INTERVAL
    } else {
        HIDDEN_HOUSEKEEPING_INTERVAL
    }
}

fn root_files_enabled(config: &ConfigStore, previous: bool) -> bool {
    config
        .read_document(ConfigFile::Config)
        .map_or(previous, |doc| {
            doc.get("include_files_in_root")
                .and_then(|entry| entry.as_bool())
                .unwrap_or(true)
        })
}

/// What woke the launcher on this poll tick.
#[derive(Clone, Debug, PartialEq, Eq)]
enum LauncherEvent {
    /// Alt+Space (CORE-01) or a bare Win tap (CORE-02): toggle.
    Toggle,
    /// Win+V (CLIP-12): show and open Clipboard History.
    OpenClipboardHistory,
    /// Per-command hotkey (SRCH-07): show and run that command id.
    RunCommand(String),
    /// Tray left-click (Open Zug): show and open root search.
    TrayOpen,
    /// Tray Quick AI: show and open Quick AI directly.
    TrayAiChat,
    /// Tray Settings: show and open Settings directly.
    TraySettings,
    /// Tray Check for Updates: show and run the update command.
    TrayCheckForUpdates,
    /// A second `zug.exe` forwarded `--show` (CORE-16): show and focus, never
    /// hide — a second launch is always a request to *see* the launcher.
    ForwardedShow,
    /// Alt+PrintScreen: capture screen before showing, then open Quick AI with it attached.
    AltPrintScreen,
}

/// Applies the per-command hotkeys (SRCH-07) for `snapshot`.
///
/// `DesktopHooks::set_command_hotkeys` closes the previous handles first
/// and is a no-op for an unchanged set, so this is safe to call from the
/// startup path and from the poll loop's config re-read.
fn apply_command_hotkeys(hooks: &Arc<Mutex<DesktopHooks>>, snapshot: &zug_config::ConfigSnapshot) {
    let bindings = desktop_hooks::command_hotkeys_from_config(snapshot);
    if let Ok(mut guard) = hooks.lock() {
        guard.set_command_hotkeys(bindings);
    }
}

/// Maps `config.toml`'s `show_on_screen` (CORE-22 "Show on screen") to the
/// [`MonitorTarget`] placement uses.
///
/// Raycast's setting is `mouse` | `focused window` | `primary`. Anything
/// unrecognised keeps the mouse (`Cursor`) behaviour, which is the setting's
/// own default.
fn monitor_target_for(setting: &str) -> zug_platform::monitor::MonitorTarget {
    use zug_platform::monitor::MonitorTarget;
    match setting
        .trim()
        .to_ascii_lowercase()
        .replace(' ', "_")
        .as_str()
    {
        "primary" | "main" => MonitorTarget::Primary,
        "active" | "active_window" | "focused" | "focused_window" | "window" => {
            MonitorTarget::ActiveWindow
        }
        _ => MonitorTarget::Cursor,
    }
}

/// The user's interface scale in whole percent, clamped to the token range
/// `50..=200` by `placement::clamp_scale_pct`. A zero/garbage value means
/// "default", i.e. 100%.
fn interface_scale_pct(snapshot: &zug_config::ConfigSnapshot) -> u32 {
    match snapshot.app.interface_scale_pct {
        0 => 100,
        pct => pct,
    }
}

/// Places the pre-warmed popup on the configured screen at the configured
/// interface scale (CORE-04 + CORE-22).
///
/// This is the one placement call every show path runs — boot (`--show` and
/// the conflict fallback), the `Alt+Space` toggle and the Quick AI
/// screen-capture re-show. `target` and `scale_pct` come from the config
/// snapshot; a host without a live monitor query (headless tests) reports
/// `NotFound` and leaves the window alone.
///
/// `cache` remembers the last applied bounds, so a show whose screen and zoom
/// are unchanged skips the positioning `SetWindowPos` entirely
/// (EVALUATION_VS_RAYCAST.md Track 2, fix 2). A user drag, a monitor move or
/// a `WM_DPICHANGED` re-pin still moves: the cache checks the live window
/// rect before skipping. Topmost is *not* pinned here any more — the window
/// is still hidden at this point and the instant-show sequence
/// (`set_foreground_window` → `SetWindowPos(HWND_TOPMOST, … SWP_SHOWWINDOW)`)
/// plus the post-show `set_topmost` calls below do it once the frame is up.
fn place_and_resize(
    hwnd: isize,
    target: zug_platform::monitor::MonitorTarget,
    scale_pct: u32,
    cache: &mut placement::PlacementCache,
) {
    if hwnd == 0 {
        return;
    }
    // DESK-03: pin exact DPI-scaled bounds before showing (no redundant GPUI
    // `window.resize`, which caused a visible jump on launch).
    if let Err(err) = placement::place_target_scaled_cached(hwnd, target, scale_pct, cache) {
        diag(format!(
            "zug: could not place launcher on {target:?}: {err}"
        ));
    }
}

/// Sets (or clears) the window's clip region to `clip_px` of content height.
///
/// Returns whether the Win32 call actually succeeded, so the caller only
/// caches a height it really applied — caching a failed one would skip the
/// retry on the next poll tick and leave the window unclipped.
///
/// A compact clip is drawn as a **rounded** region using the design token's
/// `window_radius` (12 px, DPI-scaled) so the bar keeps the glass card's
/// rounded bottom corners instead of the flat 90° cut `CreateRectRgn` used to
/// produce (EVALUATION_VS_RAYCAST.md §1.2).
fn apply_clip_region(hwnd: isize, clip_px: Option<i32>) -> bool {
    if hwnd == 0 {
        return false;
    }
    let dpi_scale = zug_platform::window_lifecycle::window_dpi_scale(hwnd);
    let width_px = (zug_app::window_mode::container_width() * dpi_scale).round() as i32;
    let call = match clip_px {
        Some(_) => zug_platform::window_lifecycle::set_window_clip_rect_rounded(
            hwnd,
            width_px,
            clip_px,
            window_radius_px(dpi_scale),
        ),
        None => zug_platform::window_lifecycle::set_window_clip_rect(hwnd, width_px, None),
    };
    if !call.ok {
        diag(format!(
            "zug: could not apply window clip region ({}): {:?}",
            call.effect.detail, call.mode
        ));
    }
    call.ok
}

/// The window's corner radius in physical pixels at `dpi_scale`.
///
/// Comes from the design tokens (`[layout].window_radius` = 12 logical px) so
/// the clipped compact bar and the real window edges share one radius.
fn window_radius_px(dpi_scale: f32) -> i32 {
    (zug_ui::Tokens::get().layout.window_radius * dpi_scale).round() as i32
}

/// The clip region a show is about to land on, so it can be applied *before*
/// `ShowWindow` instead of one frame late (the user saw the full 474 px glass
/// collapse to the compact bar after it was already on screen).
///
/// Only a root landing in compact mode clips; Quick AI, Settings, Clipboard
/// History and command surfaces all need the full window. The launcher's
/// query is empty on every open, which is exactly when compact mode collapses.
fn pre_show_clip_px(hwnd: isize, compact_mode: bool, event: &LauncherEvent) -> Option<i32> {
    let lands_on_root = matches!(event, LauncherEvent::Toggle | LauncherEvent::TrayOpen);
    if hwnd == 0 || !lands_on_root || !compact_mode {
        return None;
    }
    let dip = zug_app::window_mode::target_height(zug_app::window_mode::WindowMode::Compact);
    let dpi_scale = zug_platform::window_lifecycle::window_dpi_scale(hwnd);
    Some((dip * dpi_scale).round() as i32)
}

/// Hides a visible launcher: close the view state, hide the warm window
/// (which restores the app the user came from, CORE-06) and put the
/// taskbar back. This is the one hide path the Toggle trigger and a
/// hold-to-show release both use.
///
/// The focus restore lives in [`window_lifecycle::PreWarmWindow`] alone:
/// `show_now` captures the previous foreground and `hide_now` restores it,
/// so the shell must not run a second tracker over the same hide (that
/// restored the target twice).
///
/// The compact clip region is cleared **before** the hide: a hidden window
/// keeps its region, and a stale compact clip would crop the next full-size
/// show for a frame.
fn hide_visible_launcher(
    desktop_state: &LabAppState,
    warm: &mut window_lifecycle::PreWarmWindow,
    taskbar_controller: &mut taskbar::TaskbarController,
    hwnd: isize,
) {
    desktop_state.close();
    apply_clip_region(hwnd, None);
    let _ = warm.toggle();
    let _ = taskbar_controller.on_launcher_close();
}

/// Hides a visible launcher after focus loss (the user clicked another
/// window, e.g. a tray menu, a Settings dialog or a paste target).
///
/// Restoring the app the user came from would steal focus back from the
/// window they just picked, so this path hides **without** a restore and
/// discards the recorded target as part of the hide.
fn hide_after_focus_loss(
    desktop_state: &LabAppState,
    warm: &mut window_lifecycle::PreWarmWindow,
    taskbar_controller: &mut taskbar::TaskbarController,
    hwnd: isize,
) {
    desktop_state.close();
    apply_clip_region(hwnd, None);
    let _ = warm.hide_without_restoring_focus();
    let _ = taskbar_controller.on_launcher_close();
}

/// Copies the paste target `warm` captured on the last show (the app the
/// user came from) into the exec context, so a paste action knows where to
/// send `Ctrl+V`.
fn sync_paste_target(
    warm: &window_lifecycle::PreWarmWindow,
    exec_ctx: &Arc<Mutex<DesktopExecContext>>,
) {
    if let Ok(mut guard) = exec_ctx.lock() {
        guard.target_hwnd = warm.previous_focus().previous();
    }
}

/// Whether a poll tick should probe `config.toml` for hotkey/settings edits.
///
/// `wanted` is set once per show; `since_last` is the time since the previous
/// probe. Only transitions request a probe while hidden, which is
/// what keeps an idle launcher off the filesystem (Track 2, fix 1).
fn config_check_due(visible: bool, since_last: Duration, wanted: bool) -> bool {
    wanted || (visible && since_last >= COMMAND_HOTKEY_REFRESH)
}

/// Whether a poll tick's hold-to-show release hides the launcher: only a
/// release of a launcher that is currently visible does anything, and a
/// release never dispatches a command.
fn hold_release_hides(released: bool, visible: bool) -> bool {
    released && visible
}

/// Whether clicking outside should hide a visible launcher: only after the
/// grace period (so activation never races the hide), only with a real
/// foreground window different from ours. `None` (no foreground, e.g. a
/// lock/sleep transition) never hides.
fn should_hide_on_focus_loss(
    visible: bool,
    elapsed_since_show: Duration,
    foreground_hwnd: Option<isize>,
    own_hwnd: isize,
) -> bool {
    if !visible || own_hwnd == 0 {
        return false;
    }
    if elapsed_since_show < FOCUS_LOSS_GRACE {
        return false;
    }
    matches!(foreground_hwnd, Some(foreground) if foreground != own_hwnd)
}

fn main() -> ExitCode {
    // Console/log wiring first: the GUI subsystem owns no console, so every
    // diagnostic below (including a lab-detect failure) has somewhere to go.
    // `--lab` and `--console` attach the launching terminal; everything else
    // is logged to `%LOCALAPPDATA%\Zug\zug.log` only.
    let cli_args: Vec<String> = std::env::args().skip(1).collect();
    let console_arg = cli_args.iter().any(|arg| arg == "--console");
    let lab_arg = cli_args
        .iter()
        .any(|arg| arg == "--lab" || arg.starts_with("--lab="))
        || std::env::var_os(zug_platform::LAB_ENV).is_some_and(|value| !value.is_empty());
    let console_attached = if console_arg || lab_arg {
        attach_console(console_arg)
    } else {
        false
    };
    CONSOLE_ATTACHED.store(console_attached, Ordering::Relaxed);

    let lab = match LabRuntime::detect() {
        Ok(lab) => lab.map(Arc::new),
        Err(err) => {
            diag(format!("zug: {err}"));
            return ExitCode::from(2);
        }
    };
    // A lab instance owns `%LOCALAPPDATA%\ZugLab\<name>` and its own
    // transcript: it must never append to the production log (AGENTS.md §2.3).
    if lab.is_none() {
        init_log_file();
    }

    // CORE-16: one Zug per session. Taken before GPUI/window creation so a
    // second launch can never open a second window, hotkey, tray icon or
    // clipboard capture thread; it forwards instead and exits 0.
    //
    // Both handles are held for the whole process: dropping the lock would let
    // a second instance boot, and dropping the server handle would detach the
    // thread that answers forwarded launches.
    let mut _instance_lock: Option<InstanceLock> = None;
    let forward_request = Arc::new(AtomicBool::new(false));
    // The forwarded-launch wake seam: signalled from the forward thread and
    // awaited by the poll loop (see `collect_hotkey_wakes`).
    let forward_notify = TriggerNotify::new();
    let mut _forward_server: Option<std::thread::JoinHandle<()>> = None;
    if lab.is_none() {
        match acquire_instance(&cli_args, true) {
            InstanceStart::Primary(lock) => {
                // The primary serves every later launch: a forwarded `--show`
                // sets the flag the poll loop below turns into a show.
                let flag = Arc::clone(&forward_request);
                let notify = forward_notify.clone();
                _forward_server = Some(instance_lock::spawn_forward_server(
                    instance_lock::pipe_name(),
                    move |args| {
                        if forwarded_request_shows(&args) {
                            flag.store(true, Ordering::Relaxed);
                            notify.signal();
                        }
                    },
                ));
                _instance_lock = Some(lock);
            }
            InstanceStart::Forwarded => return ExitCode::SUCCESS,
            InstanceStart::Unlocked => {}
        }
    }

    // CORE-19: crash-at-start marker must bracket startup before GPUI/window creation.
    let rollback_guard = if lab.is_none() {
        let guard = update::RollbackGuard::with_default_path();
        if guard.begin_startup() {
            // The previous launch died before it proved healthy, typically
            // right after the swap helper replaced `zug.exe`. Restore the
            // `zug.exe.bak` undo file now, so the *next* launch runs the build
            // that worked instead of crash-looping the bad one.
            diag("zug: previous start crashed at start; restoring the update backup");
            match update::restore_backup_after_crash_at_start() {
                Ok(detail) => diag(format!("zug: rollback check: {detail}")),
                Err(err) => diag(format!("zug: no update rollback applied: {err}")),
            }
        }
        Some(guard)
    } else {
        None
    };

    let runner = lab.clone();
    let forward_request = Arc::clone(&forward_request);
    Application::new()
        .with_assets(ZugAssets)
        .run(move |cx: &mut App| {
            // W1: the bundled faces (Archivo, Newsreader, JetBrains Mono) must
            // be registered before the first window exists, in lab and in the
            // desktop launcher alike, or GPUI's text system falls back to the
            // system UI font for the whole first paint.
            zug_app::assets::register_bundled_fonts(cx);

            // Theme: Birch Paper is the default. `ZUG_THEME` (`light`/`dark`)
            // pins the palette — that is how a lab capture exercises both
            // themes — and otherwise `config.toml`'s `theme` decides. Applied
            // before any window paints.
            let theme_env = std::env::var("ZUG_THEME").ok();
            let startup_config = ConfigStore::from_env();
            let mut applied_theme = zug_app::apply_startup_theme(
                theme_env.as_deref(),
                &startup_config.snapshot().app.theme,
            );

            if let Some(lab) = runner.as_ref() {
                if !lab.open_window(cx) {
                    diag(format!(
                        "zug: lab instance {} could not open its window",
                        lab.instance().config().name
                    ));
                    std::process::exit(1);
                }
                // No `cx.activate(true)`: a lab window must never take focus.
                return;
            }

            // DESK-02: live desktop backend. The catalog is built once,
            // the shared state ranks through it, and the executor rows are
            // dispatched from the view. Lab mode returned above, so none of
            // this ever runs in lab.
            let show_requested = std::env::args().any(|arg| arg == "--show");
            // One config store for hotkeys, tray, root files and the theme
            // re-read on reload.
            let hotkey_config = startup_config;
            let initial_config = hotkey_config.snapshot();
            let catalog = Arc::new(DesktopCatalog::build(&initial_config.quicklinks));
            let desktop_state = Arc::new(LabAppState::new());
            desktop_state.set_search_evaluator(DesktopCatalog::evaluator(Arc::clone(&catalog)));
            let exec_ctx = Arc::new(Mutex::new(DesktopExecContext::new(Arc::clone(&catalog))));
            // DESK-04B: live desktop hooks (clipboard capture, Start
            // Menu / Win+V / Hyper / snippets, command hotkeys).
            // Non-lab only — lab returned above, so none of this
            // installs while testing (AGENTS.md §2.2).
            let desktop_hooks = Arc::new(Mutex::new(DesktopHooks::start(
                initial_config.app.clipboard_history_enabled,
            )));
            if let Ok(mut guard) = exec_ctx.lock() {
                guard.desktop_hooks = Some(Arc::clone(&desktop_hooks));
            }
            // CORE-02: the Start-Menu replacement is a *setting*, not a
            // given. Honour it on boot (it used to be reachable only after a
            // toggle) — `set_start_menu` is idempotent, so the config re-read
            // below can call it again without churning hooks.
            if let Ok(mut hooks) = desktop_hooks.lock() {
                hooks.set_start_menu(initial_config.app.replace_start_menu);
            }
            let hide_requested = Arc::new(AtomicBool::new(false));
            let quit_requested = Arc::new(AtomicBool::new(false));

            // CORE-03: pre-warmed hidden window. `open_window` with
            // `show: false` allocates the swapchain and paints the first frame
            // during creation — the frame is ready, the OS window never appears —
            // and `warm_up()` parks it hidden for the first hotkey show. The
            // window is never activated at boot: showing happens on the hotkey
            // trigger via `PreWarmWindow::toggle`, which performs the synchronous
            // `ShowWindow` + `SetForegroundWindow` sequence (the present hint is
            // non-blocking: no `DwmFlush` on the hot path).
            // Lab mode returns before this branch, so no hotkey or hook is ever
            // installed while testing (AGENTS.md §2.2).
            // CORE-22: the very first painted frame already lands on the
            // configured screen at the configured zoom, instead of the old
            // hardcoded cursor-screen/100% that the first `place_and_resize`
            // then visibly snapped out of.
            let prewarm_target = monitor_target_for(&initial_config.app.show_on_screen);
            let prewarm_scale_pct = interface_scale_pct(&initial_config);
            let handle = cx
                .open_window(
                    window_lifecycle::prewarm_window_options_for(
                        cx,
                        prewarm_target,
                        prewarm_scale_pct,
                    ),
                    {
                        let desktop_state = Arc::clone(&desktop_state);
                        let exec_ctx = Arc::clone(&exec_ctx);
                        let hide_requested = Arc::clone(&hide_requested);
                        let quit_requested = Arc::clone(&quit_requested);
                        let compact_mode = initial_config.app.compact_mode;
                        move |_, cx| {
                            cx.new(move |cx| {
                                LauncherView::desktop(
                                    desktop_state,
                                    exec_ctx,
                                    hide_requested,
                                    quit_requested,
                                    compact_mode,
                                    cx,
                                )
                            })
                        }
                    },
                )
                .expect("failed to open the pre-warmed Zug launcher window");
            cx.intercept_keystrokes(move |event, window, cx| {
                if window.window_handle() != handle.into() {
                    return;
                }
                if let Some(view) = window.root::<LauncherView>().flatten() {
                    let handled = view.update(cx, |view, cx| {
                        view.handle_root_keystroke(&event.keystroke, cx)
                    });
                    if handled {
                        cx.stop_propagation();
                    }
                }
            })
            .detach();
            let hwnd = window_lifecycle::discover_main_hwnd().unwrap_or(0);
            // DESK-04B: register the launcher window for clipboard
            // updates (CLIP-01) once the HWND is known, register our own
            // window so a window command can never move the launcher
            // itself, and install the per-command hotkeys (SRCH-07).
            if let Ok(mut hooks) = desktop_hooks.lock() {
                hooks.set_clipboard_window(hwnd);
            }
            if let Ok(mut guard) = exec_ctx.lock() {
                guard.own_hwnd = Some(hwnd);
            }
            apply_command_hotkeys(&desktop_hooks, &initial_config);
            let mut include_root_files = root_files_enabled(&hotkey_config, true);
            // CORE-22: the settings that pick the screen and the zoom level.
            // Read once here and refreshed whenever the config re-loads below,
            // so every show path (boot, hotkey, tray) uses the current values.
            let mut monitor_target = prewarm_target;
            let mut scale_pct = prewarm_scale_pct;
            // Placement cache (Track 2, fix 2): remembers the last applied
            // bounds so a show on an unchanged screen/zoom skips the
            // positioning `SetWindowPos`. Shared with the poll loop below.
            let mut placement_cache = placement::PlacementCache::new();
            // DESK-03: pin the 750x474 popup (see `place_and_resize` note).
            place_and_resize(hwnd, monitor_target, scale_pct, &mut placement_cache);
            let hotkey = AppHotkey::try_install_from_config(&initial_config);
            // The chord actually installed; the config re-read below compares
            // against this so an unchanged `hotkey =` line never churns the
            // registration (and never re-opens a conflict). The poll loop owns
            // the mutable copy.
            let applied_hotkey_chord = initial_config.app.hotkey.clone();
            // Lab mode already returned; registration is dry-run gated inside
            // `zug_platform::hotkey::register_hotkey`.
            let alt_prtsc_hotkey =
                zug_platform::hotkey::register_hotkey(zug_platform::hotkey::HotkeyDef {
                    ctrl: false,
                    alt: true,
                    shift: false,
                    win: false,
                    vk: 0x2C, // VK_SNAPSHOT (PrintScreen)
                    no_repeat: true,
                })
                .ok();
            // CORE-15: foreground game detection. The WinEvent hook is installed
            // here (non-lab only) and polled on foreground-change events in the
            // loop below; the monitor itself is dry-run gated, so even a caller
            // mistake in lab could not install it.
            let mut game_monitor =
                game_mode::ForegroundGameMonitor::new(game_mode::GameModeStateMachine::default());
            game_monitor.install_foreground_hook();
            game_monitor.poll();
            // CORE-14: auto-show the taskbar while the launcher is open
            // (Raycast parity). Non-lab only — lab returns before this branch
            // and the controller's queries are dry-run-aware regardless.
            // CORE-22: this is the user's `auto_show_taskbar`, not a
            // hardcoded `true` — the setting was previously unreachable.
            let mut taskbar_controller =
                taskbar::TaskbarController::new(initial_config.app.auto_show_taskbar);
            let mut warm = window_lifecycle::PreWarmWindow::new(hwnd);
            // GPUI already drew one frame inside `open_window`, so the swapchain
            // is warm before the window is parked hidden.
            warm.mark_painted();
            let _ = warm.warm_up();
            // Real Windows tray (Hidden Icons host): dry-run/lab safe —
            // lab never reaches this branch, and the host itself stubs in
            // dry-run so no OS call is ever made while testing.
            let initial_show_tray = initial_config.app.show_in_system_tray;
            let mut tray_host = Some(TrayHost::start(initial_show_tray));
            // The hover copy follows the live chord, not the compiled default.
            if let Some(host) = tray_host.as_ref() {
                host.set_tooltip(&tray_host::tooltip_for(&applied_hotkey_chord, false));
            }
            // Grace clock for the Raycast-style focus-loss hide below.
            let mut last_shown_at = Instant::now();
            // Debounce clock so in-window Alt+Space close + global hotkey never re-open.
            let mut last_hide_at: Option<Instant> = None;
            // CORE-01: a boot hotkey conflict must not steal focus.
            //
            // This used to force-show the launcher, which popped a window on
            // top of whatever the user was doing at every logon. Now the
            // conflict is logged and (for a real tray icon) announced once via
            // a balloon; `--show` still shows, because the user asked for it.
            let hotkey_conflict = matches!(hotkey.status(), HotkeyStatus::Conflict(_));
            match hotkey.status() {
                HotkeyStatus::Conflict(detail) => {
                    diag(format!("zug: launcher hotkey conflict ({detail})"))
                }
                HotkeyStatus::Failed(msg) => diag(format!("zug: launcher hotkey failed ({msg})")),
                _ => {}
            }
            if hotkey_conflict && !show_requested {
                // The balloon rides the tray icon. With the icon switched off
                // there is nowhere to put it, so the conflict stays in the log
                // rather than forcing an icon the user turned off.
                match tray_host.as_ref() {
                    Some(host) if host.is_visible() => {
                        host.show_balloon(
                            HOTKEY_CONFLICT_BALLOON_TITLE,
                            HOTKEY_CONFLICT_BALLOON_BODY,
                        );
                    }
                    _ => diag("zug: hotkey conflict notice skipped (tray icon hidden)"),
                }
            }
            let show_immediately = show_requested;
            if show_immediately {
                desktop_state.open();
                place_and_resize(hwnd, monitor_target, scale_pct, &mut placement_cache);
                // `show_now` captures the previous foreground itself (CORE-06),
                // so the paste target is read after the show.
                let _ = warm.toggle();
                sync_paste_target(&warm, &exec_ctx);
                // The boot `--show` path is a show like any other: pin topmost
                // after the frame is up, or the launcher can be covered by the
                // window that activated last.
                let topmost = zug_platform::window_lifecycle::set_topmost(hwnd);
                if !topmost.ok {
                    diag(format!(
                        "zug: could not keep launcher topmost: {}",
                        topmost.effect.detail
                    ));
                }
                let _ = taskbar_controller.on_launcher_open();
                let _ = handle.update(cx, |view, window, cx| {
                    window.activate_window();
                    view.focus_desktop(window);
                    cx.notify();
                });
            } else {
                // Boot diagnostics go to the rolling log, never to a console
                // window (see the `windows_subsystem` note at the top).
                diag("zug: ready (Alt+Space to toggle)");
            }
            // Kept alive by the App registry; handed to the poll loop below,
            // which flips the marker to healthy only after a full tick.
            let mut rollback_guard = rollback_guard;
            let quick_ai_signals = handle
                .update(cx, |view, _, _| view.quick_ai_signals())
                .expect("launcher window is initialized")
                .expect("desktop launcher supplies Quick AI signals");
            // Track 2, fix 3: the wake seam for the hidden loop. Every
            // installed global hotkey contributes one notifier; the loop
            // awaits all of them at once (`AnyTriggerWake`), so a hidden
            // launcher reacts to a press instead of to the next tick.
            // Sources without a notifier (tray, the bare-Win tap hook) stay on
            // the housekeeping interval inside `wait_for_tick`.
            let (hotkey_wakes, stable_wake_count) = collect_hotkey_wakes(
                &forward_notify,
                &hotkey,
                alt_prtsc_hotkey.as_ref(),
                &desktop_hooks,
            );
            cx.spawn(move |cx: &mut AsyncApp| {
                // Clone the async context so the future owns it ('static).
                // `mut` is needed for `handle.update(&mut cx, …)` focus calls.
                let mut cx = cx.clone();
                // CORE-22: the show-path settings this loop reads (compact
                // landing pre-clip) plus the CORE-04/CORE-22 placement pair,
                // refreshed whenever the config reloads.
                let mut compact_mode = initial_config.app.compact_mode;
                // CORE-01: the launcher hotkey and its wake seam are rebuilt
                // when `config.toml`'s `hotkey =` line changes (a rebind used
                // to require a restart).
                let mut hotkey = hotkey;
                let mut hotkey_wakes = hotkey_wakes;
                let mut stable_wake_count = stable_wake_count;
                let mut applied_hotkey_chord = applied_hotkey_chord;
                // SRCH-07: when the per-command hotkeys were last checked
                // against `config.toml` (only re-parses when mtime changes).
                //
                // Track 2, fix 1: this is no longer an unconditional 2 s timer.
                // The mtime probe runs only while the launcher is on screen
                // (that is when a hotkey/command edit is visible to the user)
                // plus once right after every show (`config_check_wanted`), so
                // an edit made while Zug was hidden still lands before the
                // first keystroke. A hidden launcher therefore does zero file
                // metadata syscalls instead of 0.5/s forever.
                //
                // (`zug_config::watcher::ConfigWatcher` would remove the probe
                // entirely, but its `notify` thread polls every 25 ms — more
                // idle wake-ups than the lazy probe it would replace.)
                let mut last_hotkey_refresh = Instant::now();
                let mut config_check_wanted = true;
                let mut config_was_visible = false;
                let config_path = hotkey_config.paths().file(ConfigFile::Config);
                let mut last_config_mtime = std::fs::metadata(&config_path)
                    .and_then(|meta| meta.modified())
                    .ok();
                async move {
                    let mut root_files = RootFileSearch::default();
                    let mut last_quick_ai_repaint = Instant::now();
                    let mut last_clip_height: Option<Option<i32>> = None;
                    loop {
                        // Track 2, fix 3: hidden ticks sleep on the hotkey
                        // wake seam (sub-millisecond show latency, ≈10
                        // housekeeping wake-ups/s instead of 83), while the
                        // visible cadence stays 8 ms. The bare-Win tap hook
                        // has no notifier, so the sweep tightens while it is
                        // installed.
                        let bare_win_tap_active = desktop_hooks
                            .lock()
                            .is_ok_and(|hooks| hooks.start_menu_active());
                        wait_for_tick(
                            warm.state().is_visible(),
                            bare_win_tap_active,
                            &hotkey_wakes,
                            &cx,
                        )
                        .await;
                        // CORE-16: a second launch forwarded `--show`. The
                        // handler only set a flag (it runs on the forward
                        // thread), so the show itself happens here, on the
                        // poll thread that owns the Win32 window.
                        let forwarded_show = forward_request.swap(false, Ordering::Relaxed);
                        if game_monitor.take_foreground_event() {
                            game_monitor.poll();
                        }
                        if quit_requested.swap(false, Ordering::Relaxed) {
                            // Drop the tray host so NIM_DELETE removes the
                            // icon and no ghost lingers in the tray.
                            drop(tray_host.take());
                            // Let an in-flight paste finish its clipboard restore,
                            // within a bounded wait.
                            if let Ok(guard) = exec_ctx.lock() {
                                let detached = guard.shutdown_pastes();
                                if detached > 0 {
                                    diag(format!(
                                        "zug: {detached} paste worker(s) still running at quit"
                                    ));
                                }
                            }
                            let _ = cx.update(|cx| cx.quit());
                            break;
                        }
                        // Esc / Enter set `hide_requested` in the view;
                        // hide + restore focus here so the Win32 hide stays
                        // on the poll thread. Guarded to visible so a stale
                        // flag can never re-show the window via `toggle`.
                        if hide_requested.swap(false, Ordering::Relaxed)
                            && warm.state().is_visible()
                        {
                            apply_clip_region(hwnd, None);
                            let _ = warm.toggle();
                            let _ = taskbar_controller.on_launcher_close();
                            last_hide_at = Some(Instant::now());
                            last_clip_height = None;
                        }
                        // Tray (Hidden Icons host): one action per tick.
                        // Show-type actions win the tick so the hotkey
                        // below never hides a launcher the tray just
                        // showed.
                        let tray_action = tray_host.as_ref().and_then(|host| host.try_recv());
                        let mut event: Option<LauncherEvent> = None;
                        match tray_action {
                            Some(TrayAction::Quit) => {
                                quit_requested.store(true, Ordering::Relaxed);
                            }
                            Some(TrayAction::PauseHotkeys) => {
                                let paused = exec_ctx.lock().map(|mut guard| {
                                    guard.game_mode_paused = !guard.game_mode_paused;
                                    guard.game_mode_paused
                                });
                                if let (Some(host), Ok(paused)) = (tray_host.as_ref(), paused) {
                                    host.set_paused(paused);
                                    // Label, checkmark and tooltip all follow
                                    // the paused flag, so the tray never claims
                                    // hotkeys are live while they are muted.
                                    host.set_tooltip(&tray_host::tooltip_for(
                                        &applied_hotkey_chord,
                                        paused,
                                    ));
                                }
                            }
                            Some(TrayAction::Open) => event = Some(LauncherEvent::TrayOpen),
                            Some(TrayAction::AiChat) => {
                                event = Some(LauncherEvent::TrayAiChat);
                            }
                            Some(TrayAction::Settings) => {
                                event = Some(LauncherEvent::TraySettings);
                            }
                            Some(TrayAction::CheckForUpdates) => {
                                event = Some(LauncherEvent::TrayCheckForUpdates);
                            }
                            None => {}
                        }
                        if forwarded_show && event.is_none() {
                            event = Some(LauncherEvent::ForwardedShow);
                        }
                        // A queued `Alt+Space` must not steal the tick the tray
                        // just claimed: `TraySettings` / `TrayAiChat` have to
                        // reach the view or the user's click looks ignored and
                        // a stale toggle eats it. The trigger is dropped for
                        // this tick only (the next poll picks up a fresh one).
                        let tray_won_the_tick = event.is_some();
                        // "Pause Hotkeys" (tray) mutes every trigger that comes
                        // from the system: the launcher chord, Alt+PrintScreen,
                        // the bare-Win tap, Win+V and per-command chords. Tray
                        // clicks stay live — they are the user's own hands.
                        let paused = exec_ctx.lock().is_ok_and(|guard| guard.game_mode_paused);
                        // One trigger per tick, in priority order: the
                        // launcher hotkey (CORE-01), a bare Win tap
                        // (CORE-02), Win+V (CLIP-12), then a
                        // per-command hotkey (SRCH-07). All of them are
                        // no-ops unless the matching hook is live (never
                        // in lab: lab returned before this branch).
                        // SRCH-07 hold-to-show: a hold's release arrives as
                        // `Hide` from the same ordered queue as its `Show`,
                        // so it is only ever taken after that show.
                        let mut hold_released = false;
                        if !tray_won_the_tick
                            // Drained even while paused: a trigger queued
                            // during a pause must not fire on resume.
                            && hotkey.try_recv().is_some()
                            && !paused
                            && !game_monitor.should_pause_hotkey(true)
                        {
                            let debounced_reopen = !warm.state().is_visible()
                                && last_hide_at.is_some_and(|t| t.elapsed() < HIDE_TOGGLE_DEBOUNCE);
                            if !debounced_reopen {
                                event = Some(LauncherEvent::Toggle);
                            }
                        }
                        if !tray_won_the_tick
                            && event.is_none()
                            && alt_prtsc_hotkey
                                .as_ref()
                                .is_some_and(|h| h.try_recv().is_ok())
                            && !paused
                        {
                            event = Some(LauncherEvent::AltPrintScreen);
                        }
                        if !tray_won_the_tick && event.is_none() {
                            if let Ok(hooks) = desktop_hooks.lock() {
                                // All three sources are drained whatever the
                                // pause state; the pause only decides whether
                                // the drained trigger acts.
                                let tapped = hooks.poll_start_menu_tap();
                                let winv = hooks.poll_winv();
                                let command = hooks.poll_command_hotkey();
                                if !paused {
                                    if tapped {
                                        event = Some(LauncherEvent::Toggle);
                                    } else if winv {
                                        event = Some(LauncherEvent::OpenClipboardHistory);
                                    } else {
                                        match command {
                                            Some(CommandHotkeyTrigger::Show(command_id)) => {
                                                event = Some(LauncherEvent::RunCommand(command_id));
                                            }
                                            Some(CommandHotkeyTrigger::Hide(_)) => {
                                                hold_released = true;
                                            }
                                            None => {}
                                        }
                                    }
                                }
                            }
                        }
                        // SRCH-07: pick up a config edit (it may add or
                        // disable per-command chords) — while visible, and once
                        // right after a show (see `config_check_wanted`).
                        // A parse error keeps the last good snapshot;
                        // `set_command_hotkeys` ignores an unchanged set, so no
                        // handles churn.
                        // Recheck once on hide, including a privacy toggle saved
                        // just before Esc. Subsequent hidden ticks stay idle.
                        let visible = warm.state().is_visible();
                        config_check_wanted |= config_was_visible && !visible;
                        config_was_visible = visible;
                        let config_due = config_check_due(
                            warm.state().is_visible(),
                            last_hotkey_refresh.elapsed(),
                            config_check_wanted,
                        );
                        if config_due {
                            config_check_wanted = false;
                            last_hotkey_refresh = Instant::now();
                            let mtime = std::fs::metadata(&config_path)
                                .and_then(|meta| meta.modified())
                                .ok();
                            if mtime != last_config_mtime {
                                last_config_mtime = mtime;
                                if let Ok(snapshot) = hotkey_config.reload() {
                                    apply_command_hotkeys(&desktop_hooks, &snapshot);
                                    // CORE-02: the Start-Menu replacement follows
                                    // the setting on reload, not just at boot.
                                    if let Ok(mut hooks) = desktop_hooks.lock() {
                                        hooks.set_start_menu(snapshot.app.replace_start_menu);
                                        // Apply opt-out on reload. Only startup can enable capture.
                                        if !snapshot.app.clipboard_history_enabled {
                                            hooks.stop_clipboard_capture();
                                        }
                                    }
                                    // CORE-01: a `hotkey =` edit rebinds the
                                    // launcher chord live. Re-registering is
                                    // only worth it when the chord changed;
                                    // the old handle is dropped (unregistered)
                                    // by the assignment itself.
                                    if snapshot.app.hotkey != applied_hotkey_chord {
                                        applied_hotkey_chord = snapshot.app.hotkey.clone();
                                        hotkey = AppHotkey::try_install_from_config(&snapshot);
                                        match hotkey.status() {
                                            HotkeyStatus::Conflict(detail) => diag(format!(
                                                "zug: rebind `{}` conflicts ({detail})",
                                                applied_hotkey_chord
                                            )),
                                            HotkeyStatus::Failed(msg) => diag(format!(
                                                "zug: rebind `{}` failed ({msg})",
                                                applied_hotkey_chord
                                            )),
                                            _ => diag(format!(
                                                "zug: launcher hotkey rebound to `{}`",
                                                applied_hotkey_chord
                                            )),
                                        }
                                        // The wake seam follows the live
                                        // handles, or the old notifier would
                                        // keep waking a removed hotkey.
                                        let (wakes, stable) = collect_hotkey_wakes(
                                            &forward_notify,
                                            &hotkey,
                                            alt_prtsc_hotkey.as_ref(),
                                            &desktop_hooks,
                                        );
                                        hotkey_wakes = wakes;
                                        stable_wake_count = stable;
                                    }
                                    // The tap-chord wakes follow the handles
                                    // `set_command_hotkeys` just (re)registered:
                                    // truncating to the stable prefix and
                                    // re-collecting keeps `hotkey_wakes` in
                                    // step with the live chords.
                                    hotkey_wakes.truncate(stable_wake_count);
                                    if let Ok(hooks) = desktop_hooks.lock() {
                                        hotkey_wakes.extend(hooks.tap_hotkey_notifiers());
                                    }
                                    include_root_files =
                                        root_files_enabled(&hotkey_config, include_root_files);
                                    if let Some(host) = tray_host.as_ref() {
                                        host.set_visible(snapshot.app.show_in_system_tray);
                                        // Hotkey and pause state both feed the
                                        // hover copy, so refresh it here too.
                                        let paused = exec_ctx
                                            .lock()
                                            .is_ok_and(|guard| guard.game_mode_paused);
                                        host.set_tooltip(&tray_host::tooltip_for(
                                            &applied_hotkey_chord,
                                            paused,
                                        ));
                                    }
                                    // CORE-14 / CORE-22: the taskbar reveal
                                    // follows `auto_show_taskbar` live.
                                    taskbar_controller.set_enabled(snapshot.app.auto_show_taskbar);
                                    // A `theme` edit switches the palette live;
                                    // `reduce_motion` re-arms the animation gate
                                    // (the Windows flag is re-queried with it).
                                    let theme = zug_app::apply_startup_theme(
                                        theme_env.as_deref(),
                                        &snapshot.app.theme,
                                    );
                                    let theme_changed = theme != applied_theme;
                                    applied_theme = theme;
                                    let motion = snapshot.app.reduce_motion;
                                    compact_mode = snapshot.app.compact_mode;
                                    // CORE-22: a settings edit that only moves
                                    // the window or changes the zoom takes
                                    // effect on the next show, not mid-frame.
                                    monitor_target =
                                        monitor_target_for(&snapshot.app.show_on_screen);
                                    scale_pct = interface_scale_pct(&snapshot);
                                    let _ = handle.update(&mut cx, |view, _, cx| {
                                        view.refresh_motion(motion);
                                        view.refresh_window_mode(compact_mode);
                                        if theme_changed {
                                            cx.notify();
                                        }
                                    });
                                }
                            }
                        }
                        match event {
                            // A toggle on a visible launcher hides it.
                            // Do not arm `last_hide_at` here: global hotkey
                            // toggles should allow rapid repeat open/close
                            // while holding Alt and tapping Space.
                            Some(LauncherEvent::Toggle) if warm.state().is_visible() => {
                                hide_visible_launcher(
                                    &desktop_state,
                                    &mut warm,
                                    &mut taskbar_controller,
                                    hwnd,
                                );
                            }
                            Some(event) => {
                                // For Alt+PrintScreen, capture the screen BEFORE
                                // showing Zug (or briefly hide Zug if visible) so
                                // Zug never blocks what the user wants to ask about.
                                let captured_screenshot =
                                    if matches!(&event, LauncherEvent::AltPrintScreen) {
                                        if warm.state().is_visible() {
                                            let _ = warm.toggle();
                                            cx.background_executor()
                                                .timer(Duration::from_millis(70))
                                                .await;
                                        }
                                        zug_ai::context::capture_active_monitor_png(1280).ok()
                                    } else {
                                        None
                                    };
                                if !warm.state().is_visible() {
                                    desktop_state.open();
                                    // One lazy config probe per show: an edit
                                    // made while hidden applies before the
                                    // first keystroke.
                                    config_check_wanted = true;
                                    if let Some(clip_px) =
                                        pre_show_clip_px(hwnd, compact_mode, &event)
                                    {
                                        // Compact landing: crop to the bar
                                        // BEFORE the window becomes visible.
                                        if apply_clip_region(hwnd, Some(clip_px)) {
                                            last_clip_height = Some(Some(clip_px));
                                        } else {
                                            last_clip_height = None;
                                        }
                                    } else {
                                        // Full-height landing: drop any stale
                                        // compact clip from an earlier show.
                                        // `last_clip_height = None` is the
                                        // "full window" cache entry, so a
                                        // failed clear costs one retry, never
                                        // a stuck crop.
                                        apply_clip_region(hwnd, None);
                                        last_clip_height = None;
                                    }
                                    // DESK-03 + CORE-22: pin the configured
                                    // screen at the configured scale before
                                    // showing (no redundant GPUI
                                    // `window.resize`, which caused a visible
                                    // jump on launch). The placement cache
                                    // skips the `SetWindowPos` when the window
                                    // already sits exactly there.
                                    place_and_resize(
                                        hwnd,
                                        monitor_target,
                                        scale_pct,
                                        &mut placement_cache,
                                    );
                                    // `show_now` captures the previous foreground
                                    // (CORE-06), so the paste target comes after.
                                    let _ = warm.toggle();
                                    sync_paste_target(&warm, &exec_ctx);
                                    let topmost = zug_platform::window_lifecycle::set_topmost(hwnd);
                                    if !topmost.ok {
                                        diag(format!(
                                            "zug: could not keep launcher topmost: {}",
                                            topmost.effect.detail
                                        ));
                                    }
                                    let _ = taskbar_controller.on_launcher_open();
                                    last_shown_at = Instant::now();
                                }
                                // Shows that come from outside the launcher
                                // (tray, a forwarded second launch) need the
                                // post-show topmost pin and a fresh grace
                                // clock, exactly like a hotkey show.
                                let external_show = matches!(
                                    &event,
                                    LauncherEvent::TrayOpen
                                        | LauncherEvent::TrayAiChat
                                        | LauncherEvent::TraySettings
                                        | LauncherEvent::TrayCheckForUpdates
                                        | LauncherEvent::ForwardedShow
                                );
                                // The view owns the routing: a Toggle
                                // always lands on root search, Win+V on
                                // Clipboard History, and a command id
                                // through `dispatch_command_hotkey`
                                // (sub-views, Settings, Quick AI, apps,
                                // system commands, quit). Tray shows land
                                // directly on their surface.
                                let _ = handle.update(&mut cx, move |view, window, cx| {
                                    let keep_visible = match event {
                                        LauncherEvent::Toggle
                                        | LauncherEvent::TrayOpen
                                        | LauncherEvent::ForwardedShow => {
                                            view.enter_root();
                                            true
                                        }
                                        LauncherEvent::TrayAiChat => {
                                            view.enter_quick_ai("");
                                            true
                                        }
                                        LauncherEvent::AltPrintScreen => {
                                            if let Some(png) = captured_screenshot {
                                                view.enter_quick_ai_with_screenshot(png);
                                            } else {
                                                view.enter_quick_ai("");
                                            }
                                            true
                                        }
                                        LauncherEvent::TraySettings => {
                                            view.open_settings();
                                            true
                                        }
                                        LauncherEvent::TrayCheckForUpdates => {
                                            // Same command the palette row runs,
                                            // so the toast/relaunch behaviour
                                            // is identical either way.
                                            view.dispatch_command_hotkey(
                                                CHECK_UPDATES_COMMAND_ID,
                                                cx,
                                            )
                                        }
                                        LauncherEvent::OpenClipboardHistory => {
                                            view.open_clipboard_history();
                                            true
                                        }
                                        LauncherEvent::RunCommand(command_id) => {
                                            view.dispatch_command_hotkey(&command_id, cx)
                                        }
                                    };
                                    if keep_visible {
                                        window.activate_window();
                                        view.focus_desktop(window);
                                    }
                                    cx.notify();
                                });
                                if external_show {
                                    let topmost = zug_platform::window_lifecycle::set_topmost(hwnd);
                                    if !topmost.ok {
                                        diag(format!(
                                            "zug: could not keep launcher topmost: {}",
                                            topmost.effect.detail
                                        ));
                                    }
                                    last_shown_at = Instant::now();
                                }
                            }
                            None => {}
                        }
                        // SRCH-07 hold-to-show: the release of a held chord
                        // hides a visible launcher. It never dispatches a
                        // command.
                        if hold_release_hides(hold_released, warm.state().is_visible()) {
                            hide_visible_launcher(
                                &desktop_state,
                                &mut warm,
                                &mut taskbar_controller,
                                hwnd,
                            );
                        }
                        // Focus-loss jank fix (Raycast parity): clicking
                        // outside hides a visible launcher. The foreground
                        // query only yields a window on Windows, so other
                        // platforms never hide here; lab never reaches
                        // this loop, and the lab guard makes that explicit.
                        #[cfg(windows)]
                        let foreground = if warm.state().is_visible()
                            && last_shown_at.elapsed() >= FOCUS_LOSS_GRACE
                        {
                            zug_platform::foreground_window()
                        } else {
                            None
                        };
                        #[cfg(not(windows))]
                        let foreground = None;
                        #[cfg(windows)]
                        let screenshot_overlay_active =
                            foreground.is_some_and(zug_platform::is_screenshot_overlay_window);
                        #[cfg(not(windows))]
                        let screenshot_overlay_active = false;
                        if !zug_platform::lab_mode()
                            && !screenshot_overlay_active
                            && should_hide_on_focus_loss(
                                warm.state().is_visible(),
                                last_shown_at.elapsed(),
                                foreground,
                                hwnd,
                            )
                        {
                            // The user clicked another window: never steal
                            // focus back from it (CORE-06).
                            hide_after_focus_loss(
                                &desktop_state,
                                &mut warm,
                                &mut taskbar_controller,
                                hwnd,
                            );
                        }
                        if warm.state().is_visible() {
                            // Automatic screen capture when the user asks Quick AI
                            // "what's on my screen?": hide Zug briefly so it doesn't
                            // block the screen, capture PNG, re-show, and submit!
                            let wants_capture = quick_ai_signals
                                .screen_capture_requested
                                .swap(false, Ordering::Relaxed);
                            if wants_capture {
                                let _ = warm.toggle();
                                cx.background_executor()
                                    .timer(Duration::from_millis(70))
                                    .await;
                                let captured =
                                    zug_ai::context::capture_active_monitor_png(1280).ok();
                                let _ = warm.toggle();
                                let topmost = zug_platform::window_lifecycle::set_topmost(hwnd);
                                if !topmost.ok {
                                    diag(format!(
                                        "zug: could not keep launcher topmost: {}",
                                        topmost.effect.detail
                                    ));
                                }
                                last_shown_at = Instant::now();
                                let _ = handle.update(&mut cx, move |view, window, cx| {
                                    view.deliver_screen_capture_and_submit(captured, cx);
                                    window.activate_window();
                                    view.focus_desktop(window);
                                });
                            }
                            let repaint_stream = last_quick_ai_repaint.elapsed()
                                >= QUICK_AI_REPAINT_INTERVAL
                                && quick_ai_signals.stream_updated.load(Ordering::Relaxed)
                                && quick_ai_signals
                                    .stream_updated
                                    .swap(false, Ordering::Relaxed);
                            if repaint_stream {
                                last_quick_ai_repaint = Instant::now();
                            }
                            let mut desired_clip_dip: Option<f32> = None;
                            let _ = handle.update(&mut cx, |view, _, cx| {
                                // Async AI work (OAuth, model discovery, key
                                // storage) finishes on a worker thread; this
                                // flag is the only thing that repaints for it.
                                let ai_dirty = zug_app::ai_settings::take_dirty();
                                root_files.poll(view, include_root_files, cx);
                                if repaint_stream {
                                    view.refresh_quick_ai_stream(cx);
                                }
                                if ai_dirty {
                                    cx.notify();
                                }
                                desired_clip_dip = view.visible_clip_height();
                            });
                            let dpi_scale = zug_platform::window_lifecycle::window_dpi_scale(hwnd);
                            let clip_px =
                                desired_clip_dip.map(|dip| (dip * dpi_scale).round() as i32);
                            if last_clip_height != Some(clip_px) {
                                // Only claim the height once Win32 accepted it:
                                // a failed call retries on the next tick.
                                if apply_clip_region(hwnd, clip_px) {
                                    last_clip_height = Some(clip_px);
                                } else {
                                    last_clip_height = None;
                                }
                            }
                        } else {
                            last_clip_height = None;
                            root_files.cancel();
                        }
                        // CORE-19: only now — after a complete poll tick, a
                        // window that painted and every startup side effect —
                        // is this launch healthy. Marking it before the loop
                        // ran (the old behaviour) meant a build that crashed
                        // on its first tick or first show was never detected
                        // as a crash-at-start on the next launch.
                        if let Some(guard) = rollback_guard.take() {
                            guard.mark_healthy();
                        }
                    }
                }
            })
            .detach();
        });

    if let Some(lab) = lab.as_ref() {
        lab.finish();
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_rotates_exactly_at_the_256_kib_cap() {
        // A line that still fits is appended to the current file...
        assert!(!should_rotate(0, 1024, LOG_MAX_BYTES));
        assert!(!should_rotate(LOG_MAX_BYTES - 1024, 1024, LOG_MAX_BYTES));
        // ...one byte past it rolls to `zug.log.1` first.
        assert!(should_rotate(LOG_MAX_BYTES - 1024, 1025, LOG_MAX_BYTES));
        assert!(should_rotate(LOG_MAX_BYTES, 1, LOG_MAX_BYTES));
        // A file already over the cap (hand-edited, older build) rotates.
        assert!(should_rotate(LOG_MAX_BYTES * 4, 1, LOG_MAX_BYTES));
        assert_eq!(LOG_MAX_BYTES, 256 * 1024);
    }

    #[test]
    fn append_log_rolls_the_file_over_the_cap() {
        // Real filesystem round trip through the same code path `diag` uses.
        let dir = std::env::temp_dir().join(format!("zug-log-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join(LOG_FILE_NAME);
        {
            let mut guard = LOG_FILE.lock().expect("log path lock");
            *guard = Some(path.clone());
        }
        // A file already at the cap must roll before the first new line.
        let filler = vec![b'x'; LOG_MAX_BYTES as usize];
        std::fs::write(&path, &filler).expect("seed log");
        append_log("zug: ready (Alt+Space to toggle)");

        let current = std::fs::read_to_string(&path).expect("rotated log");
        assert!(current.contains("zug: ready (Alt+Space to toggle)"));
        assert!(current.len() < 200, "fresh log holds only the new line");
        let rotated = std::fs::metadata(dir.join(LOG_ROTATED_NAME)).expect("zug.log.1");
        assert_eq!(rotated.len(), LOG_MAX_BYTES);

        // Appending under the cap keeps everything in one file.
        append_log("zug: second line");
        let current = std::fs::read_to_string(&path).expect("appended log");
        assert_eq!(current.matches("zug: ready").count(), 1);
        assert_eq!(current.matches("zug: second line").count(), 1);

        {
            let mut guard = LOG_FILE.lock().expect("log path lock");
            *guard = None;
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_lives_in_the_local_app_data_profile() {
        let path = log_path().expect("a writable log path is always resolvable");
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some(LOG_FILE_NAME)
        );
        assert_eq!(
            path.parent()
                .and_then(|dir| dir.file_name())
                .and_then(|dir| dir.to_str()),
            Some("Zug")
        );
        assert_eq!(LOG_ROTATED_NAME, "zug.log.1");
    }

    #[test]
    fn forwarded_log_line_never_carries_the_arguments() {
        // A forwarded deep link can embed a prompt/query or a path; the
        // rolling log line it produces must contain none of it.
        let args = vec![
            "--deeplink".to_owned(),
            "zug://search?q=canary-query-789".to_owned(),
            r"C:\Users\alice\secret.txt".to_owned(),
        ];
        let line = forwarded_log_line(&args);
        assert_eq!(line, "zug: forwarded 3 arg(s) to the running instance");
        assert!(!line.contains("canary-query-789"), "{line}");
        assert!(!line.contains("alice"), "{line}");
        assert!(!line.contains("zug://"), "{line}");
    }

    #[test]
    fn second_launch_forwards_show_and_drops_local_flags() {
        let none: Vec<String> = Vec::new();
        // A plain second launch means "show me Zug".
        assert_eq!(forwarded_args(&none), vec!["--show".to_owned()]);
        // `--console` is this process's debugging flag, never forwarded.
        assert_eq!(
            forwarded_args(&["--console".to_owned()]),
            vec!["--show".to_owned()]
        );
        // Real arguments ride the pipe unchanged.
        let deeplink = vec![
            "--deeplink".to_owned(),
            "zug://ai?prompt=hi".to_owned(),
            "--console".to_owned(),
        ];
        assert_eq!(
            forwarded_args(&deeplink),
            vec!["--deeplink".to_owned(), "zug://ai?prompt=hi".to_owned()]
        );
        // An explicit `--show` is preserved, never duplicated.
        let show = vec!["--show".to_owned()];
        assert_eq!(forwarded_args(&show), show);
    }

    #[test]
    fn forwarded_launches_show_unless_explicitly_told_not_to() {
        let strings = |args: &[&str]| args.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert!(forwarded_request_shows(&strings(&["--show"])));
        assert!(forwarded_request_shows(&strings(&[])));
        assert!(forwarded_request_shows(&strings(&[
            "--deeplink",
            "zug://open"
        ])));
        assert!(!forwarded_request_shows(&strings(&["--no-show"])));
        assert!(!forwarded_request_shows(&strings(&[
            "--deeplink",
            "zug://open",
            "--no-show"
        ])));
    }

    #[test]
    fn hide_toggle_debounce_stays_short_enough_for_fast_taps() {
        // Track 2, fix 1: 80 ms swallowed a deliberate re-open (tap-tap-tap
        // felt sticky). 25 ms still covers the duplicate trigger a hide
        // queues — which the wake seam now delivers on the next wake, not on
        // the next interval — while a deliberate fast reopen survives.
        assert_eq!(HIDE_TOGGLE_DEBOUNCE, Duration::from_millis(25));
        assert!(HIDE_TOGGLE_DEBOUNCE < Duration::from_millis(80));
        assert!(HIDE_TOGGLE_DEBOUNCE >= Duration::from_millis(20));
    }

    #[test]
    fn hidden_idle_wake_ups_stay_at_or_below_ten_per_second() {
        // Track 2, fix 3: the hidden tick no longer polls the hotkey channel
        // (that is event-driven now), so it only sweeps the sources without a
        // wake channel. 100 ms = 10 wake-ups/s, down from 83/s, and the
        // visible cadence is untouched.
        assert_eq!(HIDDEN_HOUSEKEEPING_INTERVAL, Duration::from_millis(100));
        assert!(1_000 / HIDDEN_HOUSEKEEPING_INTERVAL.as_millis() <= 10);
        assert_eq!(VISIBLE_POLL_INTERVAL, Duration::from_millis(8));
        // The housekeeping sweep must stay slower than the visible cadence,
        // or the event-driven wake would be pointless.
        assert!(HIDDEN_HOUSEKEEPING_INTERVAL > VISIBLE_POLL_INTERVAL);
    }

    #[test]
    fn bare_win_tap_tightens_the_hidden_sweep_to_the_show_budget() {
        // Everything with a wake channel resolves `wait_for_tick` early; the
        // bare-Win tap hook is the one source that can only be polled, so its
        // sweep has to stay inside the 16 ms show budget. With the replacement
        // off, the lazy 100 ms interval applies unchanged.
        assert_eq!(hidden_tick_interval(false), HIDDEN_HOUSEKEEPING_INTERVAL);
        assert_eq!(hidden_tick_interval(true), BARE_WIN_TAP_POLL_INTERVAL);
        assert!(BARE_WIN_TAP_POLL_INTERVAL <= Duration::from_millis(16));
        assert!(BARE_WIN_TAP_POLL_INTERVAL < HIDDEN_HOUSEKEEPING_INTERVAL);
    }

    #[test]
    fn config_probe_is_lazy_while_hidden() {
        // Hidden and nothing asked: never probe `config.toml`.
        assert!(!config_check_due(false, Duration::ZERO, false));
        assert!(!config_check_due(false, Duration::from_secs(600), false));
        // A show sets `wanted`, so the next tick probes exactly once.
        assert!(config_check_due(false, Duration::ZERO, true));
        // Visible: the 2 s cadence applies like before.
        assert!(!config_check_due(true, Duration::ZERO, false));
        assert!(config_check_due(true, COMMAND_HOTKEY_REFRESH, false));
    }

    #[test]
    fn window_radius_scales_with_dpi() {
        // The token radius is 12 logical px, so the compact clip keeps the
        // glass card's corner shape at every zoom level.
        assert_eq!(window_radius_px(1.0), 12);
        assert_eq!(window_radius_px(1.25), 15);
        assert_eq!(window_radius_px(1.5), 18);
        assert_eq!(window_radius_px(2.0), 24);
        assert_eq!(window_radius_px(0.0), 0);
    }

    #[test]
    fn hold_release_hides_only_a_visible_launcher() {
        // A release of a visible launcher hides it.
        assert!(hold_release_hides(true, true));
        // A release while hidden (already closed by Esc, say) does nothing.
        assert!(!hold_release_hides(true, false));
        // No release, no hide, visible or not.
        assert!(!hold_release_hides(false, true));
        assert!(!hold_release_hides(false, false));
    }

    #[test]
    fn focus_loss_hides_only_outside_after_grace() {
        // Visible + outside + past grace hides (the Raycast path).
        assert!(should_hide_on_focus_loss(
            true,
            Duration::from_millis(251),
            Some(0x222),
            0x111
        ));
        // Still foreground (Settings / Quick AI stay open) never hides.
        assert!(!should_hide_on_focus_loss(
            true,
            Duration::from_millis(5_000),
            Some(0x111),
            0x111
        ));
        // Inside the 250 ms grace, activation never races the hide.
        assert!(!should_hide_on_focus_loss(
            true,
            Duration::from_millis(249),
            Some(0x222),
            0x111
        ));
        assert!(!should_hide_on_focus_loss(
            true,
            Duration::from_millis(0),
            Some(0x222),
            0x111
        ));
        // Hidden, null hwnd, or no foreground never hides.
        assert!(!should_hide_on_focus_loss(
            false,
            Duration::from_millis(5_000),
            Some(0x222),
            0x111
        ));
        assert!(!should_hide_on_focus_loss(
            true,
            Duration::from_millis(5_000),
            Some(0x222),
            0
        ));
        assert!(!should_hide_on_focus_loss(
            true,
            Duration::from_millis(5_000),
            None,
            0x111
        ));
        assert_eq!(FOCUS_LOSS_GRACE, Duration::from_millis(250));
    }
}
