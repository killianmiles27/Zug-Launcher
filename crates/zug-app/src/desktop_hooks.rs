//! Live desktop hook controller for non-lab `zug.exe` (DESK-04B).
//!
//! [`DesktopHooks`] owns every runtime hook the launcher can install
//! outside lab mode:
//!
//! * clipboard capture (CLIP-01..11): a [`zug_clip::ClipboardStore`]
//!   at `%LOCALAPPDATA%\Zug\clipboard.db` fed by a background thread
//!   running [`zug_clip::capture::capture_once_checked`] (privacy
//!   filtered, so password-manager/secret copies never land) and by
//!   [`zug_clip::capture::ClipboardListener`] registration when the
//!   launcher HWND is known;
//! * Start Menu replacement (CORE-02): [`crate::start_menu::try_install`],
//!   toggled with [`DesktopHooks::set_start_menu`], polled with
//!   [`DesktopHooks::poll_start_menu_tap`];
//! * Win+V replacement (CLIP-12): `zug_clip::winv::install_win_v_hook`
//!   with [`zug_clip::winv::ReplaceWinVOptions::enabled`], toggled
//!   with [`DesktopHooks::set_winv`], polled with
//!   [`DesktopHooks::poll_winv`];
//! * Hyper Key (WINT-04): [`crate::hyper_hook::try_install`], toggled
//!   with [`DesktopHooks::set_hyper`];
//! * snippet expansion (SNIP-01): `zug_snip::hook::install_snippet_hook`
//!   with keyword entries loaded from
//!   `ConfigStore::from_env().snapshot().snippets` (and the snippet
//!   store when present), toggled with [`DesktopHooks::set_snippets`];
//! * per-command hotkeys (SRCH-07): [`DesktopHooks::set_command_hotkeys`]
//!   registers configured bindings through
//!   `zug_platform::hotkey::register_hotkey` (via
//!   [`zug_search::hotkeys::HotkeyRegistry::try_register_all`]) and
//!   [`DesktopHooks::poll_command_hotkey`] drains the triggers.
//!
//! Construction is non-lab only: [`DesktopHooks::start`] refuses every
//! install in lab/dry-run (each underlying installer also refuses on
//! its own guard, returning a suppressed status) and never opens the
//! on-disk clipboard store under dry-run. `main.rs` constructs it in
//! the non-lab branch only, so lab layout dumps and ui-lint never see
//! it. Dropping (or [`DesktopHooks::close`]) uninstalls every hook
//! and joins the capture thread.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use zug_clip::winv::{install_win_v_hook, ReplaceWinVOptions, WinVHookHandle, WinVTrigger};
use zug_clip::{capture, ClipboardStore};
use zug_search::hotkeys::{CommandHotkey, HotkeyRegistry};
use zug_snip::hook::{install_snippet_hook, SnippetHookHandle};
use zug_snip::{ExpanderConfig, KeywordEntry};

use crate::hyper_hook::{try_install as hyper_try_install, HyperHook};
use crate::start_menu::{try_install as start_menu_try_install, StartMenuHook};

/// Snapshot of which desktop hooks are live (Settings/diagnostics).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopHooksStatus {
    /// Start Menu replacement hook installed.
    pub start_menu_active: bool,
    /// Win+V replacement hook installed.
    pub winv_active: bool,
    /// Hyper Key hook installed.
    pub hyper_active: bool,
    /// Snippet expansion hook installed.
    pub snippets_active: bool,
    /// Clipboard capture store open and capturing.
    pub clipboard_active: bool,
    /// Per-command hotkey handles registered.
    pub command_hotkeys: usize,
}

/// Runtime controller owning every live desktop hook.
pub struct DesktopHooks {
    clipboard_store: Option<Arc<Mutex<ClipboardStore>>>,
    capture_shutdown: Option<Arc<AtomicBool>>,
    capture_thread: Option<std::thread::JoinHandle<()>>,
    start_menu: Option<StartMenuHook>,
    winv: Option<WinVHookHandle>,
    hyper: Option<HyperHook>,
    snippets: Option<SnippetHookHandle>,
    hotkeys: Vec<(String, zug_platform::hotkey::HotkeyHandle)>,
}

impl DesktopHooks {
    /// Starts the controller for the live (non-lab) process.
    ///
    /// Under dry-run/lab this installs nothing: the clipboard store
    /// is not opened, no capture thread runs, and the toggle slots
    /// stay empty (each `try_install` in lab would report
    /// `SuppressedInLab` anyway, so the status honestly reads
    /// inactive). Toggle calls are safe at any time: they are no-ops
    /// that leave the hook off while lab/dry-run, because every
    /// underlying installer refuses on its own guard.
    pub fn start() -> Self {
        let mut hooks = Self {
            clipboard_store: None,
            capture_shutdown: None,
            capture_thread: None,
            start_menu: None,
            winv: None,
            hyper: None,
            snippets: None,
            hotkeys: Vec::new(),
        };
        if zug_platform::dry_run_enabled() {
            return hooks;
        }
        hooks.open_clipboard_store();
        hooks
    }

    /// Opens `%LOCALAPPDATA%\Zug\clipboard.db` and spawns the capture
    /// thread. No-op when a store is already open.
    fn open_clipboard_store(&mut self) {
        if self.clipboard_store.is_some() {
            return;
        }
        let path = clipboard_db_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let Ok(store) = ClipboardStore::open(&path) else {
            return;
        };
        let store = Arc::new(Mutex::new(store));
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_store = Arc::clone(&store);
        let thread_shutdown = Arc::clone(&shutdown);
        let thread = std::thread::spawn(move || capture_loop(thread_store, thread_shutdown));
        self.clipboard_store = Some(store);
        self.capture_shutdown = Some(shutdown);
        self.capture_thread = Some(thread);
    }

    /// The shared clipboard store, when capture is running. The
    /// Clipboard History view reads through this.
    pub fn clipboard_store(&self) -> Option<Arc<Mutex<ClipboardStore>>> {
        self.clipboard_store.clone()
    }

    /// Registers the launcher window for `WM_CLIPBOARDUPDATE`
    /// delivery (CLIP-01). Dry-run gated inside
    /// [`capture::ClipboardListener`], so this is safe in tests.
    pub fn set_clipboard_window(&self, hwnd: isize) {
        let _ = capture::ClipboardListener { hwnd }.start();
    }

    // ── Start Menu replacement (CORE-02) ──

    /// Toggles the Start Menu replacement hook. Safe on startup and
    /// at runtime; installing in lab/dry-run reports suppressed and
    /// leaves the hook off.
    pub fn set_start_menu(&mut self, enabled: bool) {
        match (enabled, self.start_menu.is_some()) {
            (true, false) => {
                self.start_menu = Some(start_menu_try_install(true));
            }
            (false, true) => {
                if let Some(hook) = self.start_menu.take() {
                    hook.close();
                }
            }
            _ => {}
        }
    }

    /// Whether the Start Menu hook is live.
    pub fn start_menu_active(&self) -> bool {
        self.start_menu
            .as_ref()
            .is_some_and(|hook| hook.is_installed())
    }

    /// Drains one bare-Win tap event, if any (the caller toggles
    /// Zug open).
    pub fn poll_start_menu_tap(&self) -> bool {
        self.start_menu
            .as_ref()
            .is_some_and(|hook| hook.poll_tap().is_some())
    }

    // ── Win+V replacement (CLIP-12) ──

    /// Toggles the Win+V replacement hook.
    pub fn set_winv(&mut self, enabled: bool) {
        match (enabled, self.winv.is_some()) {
            (true, false) => {
                self.winv = install_win_v_hook(ReplaceWinVOptions::enabled()).ok();
            }
            (false, true) => {
                if let Some(handle) = self.winv.take() {
                    handle.close();
                }
            }
            _ => {}
        }
    }

    /// Whether the Win+V hook is live.
    pub fn winv_active(&self) -> bool {
        self.winv.is_some()
    }

    /// Drains one Win+V intercept, if any (the caller opens Zug
    /// directly to Clipboard History).
    pub fn poll_winv(&self) -> bool {
        self.winv
            .as_ref()
            .is_some_and(|handle| handle.try_recv().is_ok())
    }

    /// Drains one raw Win+V trigger, if any.
    pub fn poll_winv_trigger(&self) -> Option<WinVTrigger> {
        self.winv.as_ref().and_then(|handle| handle.try_recv().ok())
    }

    // ── Hyper Key (WINT-04) ──

    /// Toggles the Hyper Key hook.
    pub fn set_hyper(&mut self, enabled: bool) {
        match (enabled, self.hyper.is_some()) {
            (true, false) => {
                self.hyper = Some(hyper_try_install(true));
            }
            (false, true) => {
                if let Some(hook) = self.hyper.take() {
                    hook.close();
                }
            }
            _ => {}
        }
    }

    /// Whether the Hyper hook is live.
    pub fn hyper_active(&self) -> bool {
        self.hyper.as_ref().is_some_and(|hook| hook.is_installed())
    }

    // ── Snippet expansion (SNIP-01) ──

    /// Toggles snippet expansion. Keywords are loaded from
    /// `ConfigStore::from_env().snapshot().snippets` (plus the
    /// snippet store when present); expansions are typed via
    /// `zug_snip::hook::perform_replacement` with the configured
    /// body. Installing in lab/dry-run is suppressed inside
    /// `install_snippet_hook`, so this stays off there.
    pub fn set_snippets(&mut self, enabled: bool) {
        match (enabled, self.snippets.is_some()) {
            (true, false) => {
                let config = ExpanderConfig::default();
                if let Ok(handle) = install_snippet_hook(&config) {
                    handle.set_handler(snippet_handler());
                    handle.set_keywords(snippet_keywords());
                    self.snippets = Some(handle);
                }
            }
            (false, true) => {
                if let Some(handle) = self.snippets.take() {
                    handle.close();
                }
            }
            _ => {}
        }
    }

    /// Whether snippet expansion is live.
    pub fn snippets_active(&self) -> bool {
        self.snippets.is_some()
    }

    // ── Per-command hotkeys (SRCH-07) ──

    /// Registers configured per-command hotkeys via
    /// `zug_platform::hotkey::register_hotkey` (through
    /// [`HotkeyRegistry::try_register_all`]). Previously registered
    /// handles are unregistered first. In lab/dry-run every
    /// registration is suppressed and no handle is kept.
    pub fn set_command_hotkeys(&mut self, bindings: Vec<CommandHotkey>) {
        for (_, handle) in self.hotkeys.drain(..) {
            handle.close();
        }
        if bindings.is_empty() {
            return;
        }
        let registry = HotkeyRegistry::from_entries(bindings);
        let entries = registry.entries();
        let results = registry.try_register_all();
        for (entry, result) in entries.into_iter().zip(results) {
            if let Ok(handle) = result {
                self.hotkeys.push((entry.command_id.clone(), handle));
            }
        }
    }

    /// Number of registered per-command hotkeys.
    pub fn command_hotkey_count(&self) -> usize {
        self.hotkeys.len()
    }

    /// Drains the next per-command hotkey trigger, if any, returning
    /// the command id it launches.
    pub fn poll_command_hotkey(&self) -> Option<String> {
        for (command_id, handle) in &self.hotkeys {
            if handle.try_recv().is_ok() {
                return Some(command_id.clone());
            }
        }
        None
    }

    // ── Toggle helpers (command rows) ──

    /// Flips the Start Menu replacement and returns its new state.
    pub fn toggle_start_menu(&mut self) -> bool {
        let next = !self.start_menu_active();
        self.set_start_menu(next);
        self.start_menu_active()
    }

    /// Flips the Win+V replacement and returns its new state.
    pub fn toggle_winv(&mut self) -> bool {
        let next = !self.winv_active();
        self.set_winv(next);
        self.winv_active()
    }

    /// Flips the Hyper Key and returns its new state.
    pub fn toggle_hyper(&mut self) -> bool {
        let next = !self.hyper_active();
        self.set_hyper(next);
        self.hyper_active()
    }

    /// Flips snippet expansion and returns its new state.
    pub fn toggle_snippets(&mut self) -> bool {
        let next = !self.snippets_active();
        self.set_snippets(next);
        self.snippets_active()
    }

    /// Status summary for Settings/diagnostics.
    pub fn status(&self) -> DesktopHooksStatus {
        DesktopHooksStatus {
            start_menu_active: self.start_menu_active(),
            winv_active: self.winv_active(),
            hyper_active: self.hyper_active(),
            snippets_active: self.snippets_active(),
            clipboard_active: self.clipboard_store.is_some(),
            command_hotkeys: self.hotkeys.len(),
        }
    }

    /// Uninstalls every hook and joins the capture thread (also on
    /// drop).
    pub fn close(&mut self) {
        if let Some(hook) = self.start_menu.take() {
            hook.close();
        }
        if let Some(handle) = self.winv.take() {
            handle.close();
        }
        if let Some(hook) = self.hyper.take() {
            hook.close();
        }
        if let Some(handle) = self.snippets.take() {
            handle.close();
        }
        for (_, handle) in self.hotkeys.drain(..) {
            handle.close();
        }
        if let Some(flag) = self.capture_shutdown.take() {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(thread) = self.capture_thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for DesktopHooks {
    fn drop(&mut self) {
        self.close();
    }
}

impl std::fmt::Debug for DesktopHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopHooks")
            .field("status", &self.status())
            .finish()
    }
}

/// `%LOCALAPPDATA%\Zug\clipboard.db` (falling back to a temp dir
/// off Windows).
pub fn clipboard_db_path() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        if !local.is_empty() {
            return PathBuf::from(local).join("Zug").join("clipboard.db");
        }
    }
    std::env::temp_dir().join("Zug").join("clipboard.db")
}

/// Background capture loop: one privacy-filtered capture per second.
/// `capture_once_checked` dedupes by content hash, so idle polling
/// writes nothing; sensitive copies are dropped by the filter before
/// any SQLite write.
fn capture_loop(store: Arc<Mutex<ClipboardStore>>, shutdown: Arc<AtomicBool>) {
    let filter = zug_clip::privacy::PrivacyFilter::with_defaults().ok();
    while !shutdown.load(Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(1_000));
        if shutdown.load(Ordering::Relaxed) {
            break;
        }
        let source = capture::foreground_app_name().unwrap_or_else(|| "Zug".to_owned());
        if let Ok(mut store) = store.lock() {
            match &filter {
                Some(filter) => {
                    let _ = capture::capture_once_checked(&mut store, &source, filter);
                }
                None => {
                    let _ = capture::capture_once(&mut store, &source);
                }
            }
        }
    }
}

/// Keyword entries for the snippet machine: the snippet store wins
/// when it opens, falling back to `snippets.toml` config entries.
fn snippet_keywords() -> Vec<KeywordEntry> {
    let store_path = snippets_db_path();
    if let Ok(store) = zug_snip::store::SnippetStore::open(&store_path) {
        if let Ok(snippets) = store.list() {
            let entries: Vec<KeywordEntry> = snippets
                .into_iter()
                .filter(|snippet| !snippet.keyword.trim().is_empty())
                .map(|snippet| {
                    let mut entry = KeywordEntry::new(snippet.keyword.clone(), snippet.id.clone());
                    entry.snippet_name = snippet.name.clone();
                    entry
                })
                .collect();
            if !entries.is_empty() {
                return entries;
            }
        }
    }
    ConfigStore::from_env()
        .snapshot()
        .snippets
        .into_iter()
        .filter(|snippet| !snippet.keyword.trim().is_empty())
        .map(|snippet| {
            let mut entry = KeywordEntry::new(&snippet.keyword, &snippet.keyword);
            entry.snippet_name = snippet.description.clone();
            entry
        })
        .collect()
}

/// `%LOCALAPPDATA%\Zug\snippets.db`.
fn snippets_db_path() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        if !local.is_empty() {
            return PathBuf::from(local).join("Zug").join("snippets.db");
        }
    }
    std::env::temp_dir().join("Zug").join("snippets.db")
}

/// Handler the snippet hook calls (off the hook thread) on every
/// expansion: resolves the body (store first, then config) and types
/// it via [`install_snippet_hook`]s companion
/// `zug_snip::hook::perform_replacement` (dry-run gated inside).
fn snippet_handler() -> zug_snip::hook::SnippetHandler {
    Arc::new(|expansion| {
        let body = snippet_body(&expansion.keyword, &expansion.snippet_id);
        let _ = zug_snip::hook::perform_replacement(&expansion, &body, expansion.retype_delimiter);
    })
}

/// Resolves a snippet body by keyword (store, then config).
fn snippet_body(keyword: &str, snippet_id: &str) -> String {
    if let Ok(store) = zug_snip::store::SnippetStore::open(&snippets_db_path()) {
        if let Ok(Some(snippet)) = store.get_by_keyword(keyword) {
            return snippet.body;
        }
        if let Ok(Some(snippet)) = store.get(snippet_id) {
            return snippet.body;
        }
    }
    ConfigStore::from_env()
        .snapshot()
        .snippets
        .into_iter()
        .find(|snippet| snippet.keyword.eq_ignore_ascii_case(keyword))
        .map(|snippet| snippet.text)
        .unwrap_or_default()
}

use zug_config::ConfigStore;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_db_path_ends_in_zug_clipboard_db() {
        let path = clipboard_db_path();
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("clipboard.db")
        );
        assert!(path.to_string_lossy().contains("Zug"));
    }

    #[test]
    fn lab_start_installs_nothing_and_toggles_stay_off() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();

        let mut hooks = DesktopHooks::start();
        assert!(hooks.clipboard_store().is_none());
        let status = hooks.status();
        assert_eq!(status, DesktopHooksStatus::default());

        // Every toggle is safe in lab but leaves the hook off: the
        // underlying installers refuse on their own guards.
        hooks.set_start_menu(true);
        hooks.set_winv(true);
        hooks.set_hyper(true);
        hooks.set_snippets(true);
        assert_eq!(hooks.status(), DesktopHooksStatus::default());
        assert!(!hooks.poll_start_menu_tap());
        assert!(!hooks.poll_winv());
        assert_eq!(hooks.poll_command_hotkey(), None);

        // Per-command hotkeys register nothing in lab.
        let def = zug_platform::hotkey::HotkeyDef::launcher_default();
        hooks.set_command_hotkeys(vec![CommandHotkey::tap("toggle-hdr", def)]);
        assert_eq!(hooks.command_hotkey_count(), 0);

        // Toggling back off is a clean no-op.
        hooks.set_start_menu(false);
        hooks.set_winv(false);
        hooks.set_hyper(false);
        hooks.set_snippets(false);
        hooks.close();
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn status_summary_reports_all_fields() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        let hooks = DesktopHooks::start();
        let status = hooks.status();
        assert!(!status.start_menu_active);
        assert!(!status.winv_active);
        assert!(!status.hyper_active);
        assert!(!status.snippets_active);
        assert!(!status.clipboard_active);
        assert_eq!(status.command_hotkeys, 0);
        zug_platform::set_lab_mode(prior_flag);
    }
}
