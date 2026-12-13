//! Live app list updates (APP-03): debounced watcher that emits a
//! refreshed, deduplicated [`App`] list when installs change.
//!
//! The real source is `notify 8` over the Start Menu (user + common)
//! and Desktop directories, plus a MSIX `PackageCatalog` hook.
//! All three are defensive: a closed/missing directory only means
//! "no refresh", never an error to the UI. The debounce decision is a
//! pure [`Debouncer`] so the refresh cadence is unit-testable without
//! sleeping on wall-clock time, and [`scan_dirs`] works against any
//! directory (tempdirs in tests) without touching the real system
//! folders. MSIX installs reach [`AppWatcher::notify_package_event`],
//! which funnels through the same debounce queue.
//!
//! [`spawn`] starts the watcher thread; in dry-run/lab mode the
//! thread is never started and [`spawn`] returns the initial list
//! (recording a `ReadDirectoryChangesW` intent) so tests and lab
//! never watch the real filesystem.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

use notify::Watcher;

use crate::index::{deduplicate, App};

/// Default debounce window between the last change and the refresh.
pub const DEBOUNCE: Duration = Duration::from_millis(150);

/// How long the watcher thread blocks on the ingress channel before it
/// re-checks the stop flag.
///
/// The notify callback closure owns a clone of the ingress sender, so the
/// channel is never disconnected on its own: a blocking `recv()` would wait
/// forever after [`AppWatcher`] was dropped. A short timeout keeps the join in
/// `Drop` bounded (at most this long) without busy-waiting.
const STOP_POLL: Duration = Duration::from_millis(50);

/// User/common Start Menu + Desktop roots on this host.
pub fn watch_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for (var, suffix) in [
        ("APPDATA", "Microsoft\\Windows\\Start Menu\\Programs"),
        ("PROGRAMDATA", "Microsoft\\Windows\\Start Menu\\Programs"),
        ("USERPROFILE", "Desktop"),
        ("PUBLIC", "Desktop"),
    ] {
        if let Some(root) = std::env::var_os(var) {
            dirs.push(PathBuf::from(root).join(suffix));
        }
    }
    dirs
}

/// One MSIX `PackageCatalog` change (mirrors the documented events;
/// extra fields can be ignored by consumers).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageEvent {
    /// Package family name (`Microsoft.WindowsTerminal_8wekyb3d8bbwe`).
    pub family: String,
    /// `Installed` / `Uninstalled` / `Updated`.
    pub kind: String,
}

impl PackageEvent {
    pub fn installed(family: impl Into<String>) -> Self {
        Self {
            family: family.into(),
            kind: "Installed".to_owned(),
        }
    }
}

/// Pure debounce state: coalesces bursts, fires once per quiet period.
#[derive(Clone, Debug)]
pub struct Debouncer {
    debounce: Duration,
    last_event: Option<std::time::Instant>,
}

impl Debouncer {
    pub fn new(debounce: Duration) -> Self {
        Self {
            debounce,
            last_event: None,
        }
    }

    /// Note one change event; returns true when a refresh is due now.
    pub fn push(&mut self, now: std::time::Instant) -> bool {
        if self.due(now) {
            self.last_event = None;
            true
        } else {
            self.last_event = Some(now);
            false
        }
    }

    /// Whether the window started at the last event has quieted by `now`.
    pub fn due(&self, now: std::time::Instant) -> bool {
        match self.last_event {
            Some(start) => now.duration_since(start) >= self.debounce,
            None => false,
        }
    }

    /// Reset after a refresh.
    pub fn reset(&mut self) {
        self.last_event = None;
    }
}

/// Scan `dirs` for launchable shortcuts/exes, mirroring
/// [`crate::index::discover`] but scoped to exactly the given
/// directories so tests never touch real system folders. Returns
/// the deduplicated list in first-seen order.
pub fn scan_dirs(dirs: &[PathBuf]) -> Vec<App> {
    let mut apps = Vec::new();
    for dir in dirs {
        scan_dir(dir, &mut apps);
    }
    deduplicate(apps)
}

fn scan_dir(root: &Path, apps: &mut Vec<App>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            scan_dir(&path, apps);
        } else if kind.is_file() {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if ext == "lnk" {
                let target = std::fs::read(&path)
                    .ok()
                    .and_then(|b| crate::lnk::parse_target(&b))
                    .or_else(|| crate::lnk::resolve(&path));
                if let (Some(target), Some(title)) =
                    (target, path.file_stem().and_then(|s| s.to_str()))
                {
                    apps.push(App {
                        title: title.to_owned(),
                        target: Some(target),
                        aumid: None,
                        launch_args: Vec::new(),
                    });
                }
            } else if ext == "exe" {
                if let Some(title) = path.file_stem().and_then(|s| s.to_str()) {
                    apps.push(App {
                        title: title.to_owned(),
                        target: Some(path.to_string_lossy().into_owned()),
                        aumid: None,
                        launch_args: Vec::new(),
                    });
                }
            }
        }
    }
}

/// Handle to the live watcher. Keep it alive for the lifetime of
/// the watching interest; dropping it stops the thread.
pub struct AppWatcher {
    /// Change ingress: `notify_package_event` funnels through here.
    tx: Option<mpsc::Sender<()>>,
    /// Set on drop; the thread checks it on every [`STOP_POLL`] wake-up.
    stop: Option<Arc<AtomicBool>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl AppWatcher {
    /// Report a MSIX install/uninstall: triggers a debounced
    /// refresh on the watcher thread (no-op without a thread).
    pub fn notify_package_event(&self, event: &PackageEvent) {
        let _ = event;
        if let Some(tx) = &self.tx {
            let _ = tx.send(());
        }
    }
}

impl Drop for AppWatcher {
    /// Stops and joins the watcher thread.
    ///
    /// A disconnected receiver is *not* a shutdown signal here: the `notify`
    /// callback closure owns a clone of the ingress sender and lives on the
    /// spawned thread, so dropping the handle's clone left the old
    /// `while recv().is_ok()` loop blocked forever and leaked one watching
    /// thread (plus its recursive watches) per spawn/drop cycle. The stop flag
    /// plus the bounded `recv_timeout` makes the shutdown deterministic, and
    /// joining means no watcher outlives its handle.
    fn drop(&mut self) {
        if let Some(stop) = &self.stop {
            stop.store(true, Ordering::SeqCst);
        }
        // Wake the loop out of `recv_timeout` right away (may fail if the
        // thread already exited: harmless).
        if let Some(tx) = &self.tx {
            let _ = tx.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Spawn the live watcher over `dirs`.
///
/// Returns (handle, refreshed-list receiver). The receiver gets the
/// first scan immediately, then one list per debounced burst of
/// changes. In dry-run/lab the thread is never started: the initial
/// scan is returned directly and a `ReadDirectoryChangesW` intent is
/// recorded instead — [dry-run](zug_platform::dry_run_enabled).
pub fn spawn(dirs: Vec<PathBuf>, debounce: Duration) -> (AppWatcher, Receiver<Vec<App>>) {
    if zug_platform::skip_if_dry_run(
        "ReadDirectoryChangesW",
        dirs.iter()
            .map(|d| d.display().to_string())
            .collect::<Vec<_>>()
            .join("; "),
    ) {
        let (tx, rx) = mpsc::channel();
        let _ = tx.send(scan_dirs(&dirs));
        return (
            AppWatcher {
                tx: None,
                stop: None,
                thread: None,
            },
            rx,
        );
    }
    let (notify_tx, notify_rx) = mpsc::channel::<()>();
    let (list_tx, list_rx) = mpsc::channel::<Vec<App>>();
    let ingress = notify_tx.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let dirs_clone = dirs.clone();
    let thread = std::thread::spawn(move || {
        let watched = notify::recommended_watcher(move |_: notify::Result<notify::Event>| {
            let _ = notify_tx.send(());
        });
        let mut watcher = match watched {
            Ok(watcher) => watcher,
            Err(_) => {
                // Unavailable FS watcher: poll instead so the loop
                // below still terminates normally on disconnect.
                let _ = list_tx.send(scan_dirs(&dirs_clone));
                while !stop_flag.load(Ordering::SeqCst) {
                    match notify_rx.recv_timeout(STOP_POLL) {
                        Ok(()) => {}
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                    sleep_unless_stopped(debounce, &stop_flag);
                    if stop_flag.load(Ordering::SeqCst) {
                        return;
                    }
                    drain(&notify_rx);
                    if list_tx.send(scan_dirs(&dirs_clone)).is_err() {
                        return;
                    }
                }
                return;
            }
        };
        for dir in &dirs_clone {
            let _ = watcher.watch(dir, notify::RecursiveMode::Recursive);
        }
        let _ = list_tx.send(scan_dirs(&dirs_clone));
        let mut debouncer = Debouncer::new(debounce);
        while !stop_flag.load(Ordering::SeqCst) {
            match notify_rx.recv_timeout(STOP_POLL) {
                Ok(()) => {}
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            }
            debouncer.push(std::time::Instant::now());
            // Wait for the burst to quiet, coalescing hook events. The wait is
            // stop-aware so a drop is never stuck behind a debounce window.
            sleep_unless_stopped(debounce.max(Duration::from_millis(50)), &stop_flag);
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            drain(&notify_rx);
            debouncer.reset();
            if list_tx.send(scan_dirs(&dirs_clone)).is_err() {
                break;
            }
        }
    });
    (
        AppWatcher {
            tx: Some(ingress),
            stop: Some(stop),
            thread: Some(thread),
        },
        list_rx,
    )
}

fn drain(rx: &Receiver<()>) {
    while rx.try_recv().is_ok() {}
}

/// Sleeps up to `total`, waking early when the watcher is being dropped.
fn sleep_unless_stopped(total: Duration, stop: &AtomicBool) {
    let end = std::time::Instant::now() + total;
    while !stop.load(Ordering::SeqCst) {
        let now = std::time::Instant::now();
        if now >= end {
            break;
        }
        std::thread::sleep(STOP_POLL.min(end - now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn debouncer_coalesces_bursts_and_fires_when_quiet() {
        let t0 = Instant::now();
        let mut d = Debouncer::new(Duration::from_millis(100));
        assert!(!d.push(t0));
        assert!(!d.push(t0 + Duration::from_millis(10)));
        assert!(d.due(t0 + Duration::from_millis(110)));
        assert!(d.push(t0 + Duration::from_millis(110)));
        // After firing, the next burst starts fresh.
        assert!(!d.push(t0 + Duration::from_millis(120)));
    }

    #[test]
    fn scan_dirs_finds_exes_and_deduplicates() {
        // Unique temp dir per run; left behind (small) like other
        // existing repo tests, but names never collide across runs.
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let id = N.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!("zug-watch-{}-{}", std::process::id(), id));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("Code.exe"), [0u8]).unwrap();
        std::fs::write(root.join("Notes.txt"), b"x").unwrap();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub").join("Editor.exe"), [0u8]).unwrap();
        // The same exe name in two different dirs is two distinct
        // apps (dedup is by target identity, not title).
        std::fs::write(root.join("Editor.exe"), [0u8]).unwrap();
        let apps = scan_dirs(std::slice::from_ref(&root));
        let titles: Vec<&str> = apps.iter().map(|a| a.title.as_str()).collect();
        assert!(titles.contains(&"Code"), "{apps:?}");
        assert!(titles.contains(&"Editor"), "{apps:?}");
        assert_eq!(apps.len(), 3, "{apps:?}");
        // And the scan is stable across repeats.
        assert_eq!(scan_dirs(std::slice::from_ref(&root)).len(), apps.len());
    }

    #[test]
    fn scan_dirs_ignores_missing_directories() {
        let missing = std::env::temp_dir().join("zug-watch-missing-xyz-never-created");
        assert!(scan_dirs(&[missing]).is_empty());
        assert!(scan_dirs(&[]).is_empty());
    }

    #[test]
    fn package_events_carry_family_and_kind() {
        let event = PackageEvent::installed("Microsoft.WindowsTerminal_8wekyb3d8bbwe");
        assert_eq!(event.kind, "Installed");
        assert!(event.family.contains("WindowsTerminal"));
        // Watcher construction without a running thread is harmless.
        let watcher = AppWatcher {
            tx: None,
            stop: None,
            thread: None,
        };
        watcher.notify_package_event(&event); // must not panic
    }

    /// Dropping the handle must stop the thread.
    ///
    /// The old loop blocked on `recv()` while the notify callback owned a
    /// sender clone, so a drop left the thread watching the directory (and the
    /// join handle was never joined). `Drop` sets the stop flag, wakes the
    /// loop and joins, so the call returns promptly and the list channel is
    /// closed afterwards.
    #[test]
    fn dropping_the_watcher_stops_its_thread() {
        use std::sync::atomic::AtomicUsize;
        static N: AtomicUsize = AtomicUsize::new(0);
        let id = N.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("zug-watch-drop-{}-{}", std::process::id(), id));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("Live.exe"), [0u8]).unwrap();

        let (watcher, rx) = spawn(vec![root.clone()], Duration::from_millis(20));
        // The first scan arrives before the watch loop is entered.
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());

        let started = Instant::now();
        drop(watcher);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "dropping AppWatcher must join the watcher thread, took {:?}",
            started.elapsed()
        );
        // Drain whatever the thread sent, then the channel must be closed:
        // the thread (and with it `list_tx`) is gone.
        while rx.recv_timeout(Duration::from_millis(100)).is_ok() {}
        assert!(
            matches!(
                rx.recv_timeout(Duration::from_secs(2)),
                Err(RecvTimeoutError::Disconnected)
            ),
            "the watcher thread must exit on drop"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
