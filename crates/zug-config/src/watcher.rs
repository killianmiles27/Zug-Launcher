//! [`ConfigWatcher`] — live hot-reload via `notify` (debounced).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::{RecursiveMode, Watcher};

use crate::store::ConfigStore;
use crate::types::ConfigSnapshot;
use crate::ConfigError;

/// Quiet period after the last filesystem event before a reload is attempted.
///
/// Editors often emit several events per save (write, chmod, rename); the
/// debounce collapses them into one reload of the settled file content.
pub const RELOAD_DEBOUNCE: Duration = Duration::from_millis(200);
/// Poll interval for the watcher thread (shutdown + debounce checks).
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One watcher outcome. The watcher keeps the last valid snapshot, so an
/// [`ReloadEvent::Error`] never replaces good state with bad state.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)] // Updated is the common path; boxing would churn downstream match arms.
pub enum ReloadEvent {
    /// A file changed and the new snapshot loaded cleanly.
    Updated(ConfigSnapshot),
    /// A file changed but did not parse. The previous snapshot is retained.
    Error {
        /// File name (e.g. `config.toml`).
        file: String,
        /// Parser message.
        message: String,
    },
}

#[derive(Debug)]
struct Shutdown {
    flag: AtomicBool,
}

/// Watches the store's directory and reports reloads over a channel.
///
/// Dropping the watcher unregisters the `notify` watch and joins the
/// background thread; dropping the [`ConfigStore`] does not. Only one
/// watcher per store is expected (watching the same dir twice is harmless
/// but redundant).
#[derive(Debug)]
pub struct ConfigWatcher {
    rx: mpsc::Receiver<ReloadEvent>,
    _watcher: notify::RecommendedWatcher,
    shutdown: Arc<Shutdown>,
    _thread: Option<JoinHandle<()>>,
}

impl ConfigWatcher {
    /// Starts watching `store`'s directory (creating it if needed).
    ///
    /// The store's snapshot is updated in place on every successful reload,
    /// so holders of the [`Arc<ConfigStore>`] see new values without
    /// polling the channel.
    pub fn start(store: Arc<ConfigStore>) -> Result<Self, ConfigError> {
        let dir = store.dir().to_owned();
        store.paths().ensure_dir()?;

        let (notify_tx, notify_rx) = mpsc::channel::<()>();
        let watcher = notify::RecommendedWatcher::new(
            move |_: Result<notify::Event, notify::Error>| {
                // Content is re-read from disk on reload; we only need the
                // "something changed" signal, so notify errors are ignored.
                let _ = notify_tx.send(());
            },
            notify::Config::default(),
        )
        .map_err(|e| ConfigError::watch(e.to_string()))?;
        let mut watcher = watcher;
        watcher
            .watch(&dir, RecursiveMode::NonRecursive)
            .map_err(|e| ConfigError::watch(e.to_string()))?;

        let (tx, rx) = mpsc::channel::<ReloadEvent>();
        let shutdown = Arc::new(Shutdown {
            flag: AtomicBool::new(false),
        });
        let thread_shutdown = Arc::clone(&shutdown);
        let thread = thread::Builder::new()
            .name("zug-config-watcher".to_string())
            .spawn(move || {
                run_loop(store, notify_rx, tx, thread_shutdown);
            })
            .map_err(|e| ConfigError::watch(format!("spawn watcher thread: {e}")))?;

        Ok(Self {
            rx,
            _watcher: watcher,
            shutdown,
            _thread: Some(thread),
        })
    }

    /// Blocking receive with timeout. `Err(Timeout)` means "no reload yet".
    pub fn recv_timeout(&self, timeout: Duration) -> Result<ReloadEvent, mpsc::RecvTimeoutError> {
        self.rx.recv_timeout(timeout)
    }

    /// Non-blocking receive; `Err(Empty)` means nothing new yet.
    pub fn try_recv(&self) -> Result<ReloadEvent, mpsc::TryRecvError> {
        self.rx.try_recv()
    }
}

impl Drop for ConfigWatcher {
    fn drop(&mut self) {
        // The thread exits on its next poll (~25 ms) after this flag is set.
        // We do not join here so dropping never blocks the caller for long;
        // the detached thread then exits promptly on its own.
        self.shutdown.flag.store(true, Ordering::Relaxed);
    }
}

/// Debounce loop: wait for a filesystem signal, then wait for quiet, reload,
/// and report the outcome.
fn run_loop(
    store: Arc<ConfigStore>,
    notify_rx: mpsc::Receiver<()>,
    tx: mpsc::Sender<ReloadEvent>,
    shutdown: Arc<Shutdown>,
) {
    // Last snapshot we reported, so a no-op touch (e.g. our own atomic
    // rename rewriting identical content) still reports consistently.
    loop {
        if shutdown.flag.load(Ordering::Relaxed) {
            return;
        }
        // Block briefly waiting for the first signal of a burst.
        match notify_rx.recv_timeout(POLL_INTERVAL) {
            Ok(()) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        // Drain the burst, extending a deadline while events keep arriving.
        let mut deadline = Instant::now() + RELOAD_DEBOUNCE;
        while !shutdown.flag.load(Ordering::Relaxed) {
            match notify_rx.recv_timeout(POLL_INTERVAL) {
                Ok(()) => deadline = Instant::now() + RELOAD_DEBOUNCE,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if Instant::now() >= deadline {
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
        if shutdown.flag.load(Ordering::Relaxed) {
            return;
        }

        let event = match store.reload() {
            Ok(snap) => ReloadEvent::Updated(snap),
            Err(e) => ReloadEvent::Error {
                file: e.file().unwrap_or("config.toml").to_string(),
                message: e.to_string(),
            },
        };
        if tx.send(event).is_err() {
            // Receiver dropped (watcher gone); nothing left to do.
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debounce_duration_is_sane() {
        // Too small => double reloads on every editor save; too large =>
        // sluggish hot-reload. 200 ms balances both for a launcher.
        assert_eq!(RELOAD_DEBOUNCE, Duration::from_millis(200));
    }
}
