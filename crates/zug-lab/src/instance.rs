//! Lifecycle of one lab instance: directories, transcript, status file, guards.
//!
//! `zug.exe --lab <name>` calls [`LabInstance::start`] before it creates a
//! window and holds the instance for the whole run. Everything an outside tool
//! needs to know is published to `<data_dir>/status.json`; the human trail goes
//! to `<data_dir>/lab.log`. Exit is requested by creating `<data_dir>/quit`
//! (what `cargo xtask lab --selftest` does instead of killing processes).

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::clock::FakeClock;
use crate::log::{epoch_millis, LabLog};
use crate::{LabConfig, LabError};

/// How often a lab instance looks for the `quit` file.
pub const QUIT_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Instance state published in `status.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LabState {
    /// Directories exist, window not created yet.
    Starting,
    /// Window exists, `WS_EX_NOACTIVATE` applied, fixtures/clock running.
    Ready,
    /// Shutdown requested; the process is about to exit.
    Stopping,
    /// Final state written by [`LabInstance::finish`].
    Stopped,
}

impl LabState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Ready => "ready",
            Self::Stopping => "stopping",
            Self::Stopped => "stopped",
        }
    }
}

/// The deterministic font a lab instance renders with.
///
/// The family comes from `docs/spec/design-tokens.toml`, so lab runs never pick
/// up a different installed font. `bundled` records whether the bytes came from
/// the repo (`assets/fonts/`) or the system font file of that exact family.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabFontPolicy {
    /// Primary family (`type.family` token).
    pub family: String,
    /// Fallback family (`type.family_fallback` token).
    pub fallback: String,
    /// Whether the lab shipped its own font bytes with the binary.
    pub bundled: bool,
}

impl LabFontPolicy {
    /// Pins the family from the design tokens (no OS font enumeration).
    pub fn pinned(family: impl Into<String>, fallback: impl Into<String>) -> Self {
        Self {
            family: family.into(),
            fallback: fallback.into(),
            bundled: false,
        }
    }

    /// Records that the launcher ships these faces in the binary
    /// (`assets/fonts/`) and registers them with GPUI at startup, so the lab
    /// renders the repo's own Archivo instead of an installed look-alike.
    pub fn with_bundled(mut self, bundled: bool) -> Self {
        self.bundled = bundled;
        self
    }
}

/// What the app measured after creating the lab window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowReport {
    /// Window handle as `0x...`.
    pub hwnd: String,
    /// Logical (design) width in px — always the token width in lab.
    pub logical_width: f32,
    /// Logical (design) height in px — always the token height in lab.
    pub logical_height: f32,
    /// Window scale factor reported by the platform.
    pub scale: f32,
    /// `WS_EX_NOACTIVATE` present on the real window.
    pub no_activate: bool,
    /// Full extended style, for evidence.
    pub ex_style: u64,
    /// `IsWindowVisible`.
    pub visible: bool,
    /// Physical desktop rect `(left, top, width, height)`.
    pub rect: Option<(i32, i32, i32, i32)>,
}

impl WindowReport {
    /// The measured logical size, for assertions.
    pub fn logical_size(&self) -> (f32, f32) {
        (self.logical_width, self.logical_height)
    }
}

/// `status.json` — the machine-readable form of a running lab instance.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LabStatus {
    pub name: String,
    pub pid: u32,
    pub state: LabState,
    pub data_dir: String,
    pub config_dir: String,
    pub log_path: String,
    pub status_path: String,
    pub pipe_name: String,
    /// Lab is always dry-run (AGENTS.md §2.4).
    pub dry_run: bool,
    /// Lab never owns a global hotkey.
    pub hotkeys: bool,
    /// Lab never installs a keyboard hook.
    pub hooks: bool,
    /// Fixed layout scale (1.0).
    pub scale: f32,
    pub font: Option<LabFontPolicy>,
    pub clock: ClockStatus,
    pub window: Option<WindowReport>,
    /// Whether the foreground window was the same before/after the lab window
    /// appeared.
    pub foreground_preserved: Option<bool>,
    /// Epoch milliseconds when the instance started.
    pub started_at_ms: u128,
    /// Epoch milliseconds of the last status write.
    pub updated_at_ms: u128,
}

/// Fake-clock state published in `status.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockStatus {
    pub fake: bool,
    pub step_ms: u64,
    pub elapsed_ms: u64,
    pub steps: u64,
}

/// A running lab instance.
#[derive(Debug)]
pub struct LabInstance {
    config: LabConfig,
    log: LabLog,
    clock: FakeClock,
    status: Mutex<LabStatus>,
}

impl LabInstance {
    /// Creates the isolated directories, forces dry-run lab mode and writes the
    /// first status file.
    ///
    /// Fails loudly when the safety envelope cannot be honoured: a lab instance
    /// that could register a hotkey or write to the real data dir must never
    /// start.
    pub fn start(config: LabConfig) -> Result<Self, LabError> {
        Self::start_with_clock(config, FakeClock::new())
    }

    /// [`LabInstance::start`] with an explicit animation step (tests).
    pub fn start_with_clock(config: LabConfig, clock: FakeClock) -> Result<Self, LabError> {
        // The only place that flips the process into lab mode. From here on
        // `zug_platform::dry_run_enabled()` is true and hotkeys/hooks are
        // refused, whether the process was started by `--lab` or `ZUG_LAB`.
        zug_platform::set_lab_mode(true);

        if !zug_platform::dry_run_enabled() {
            return Err(LabError::new("lab mode must be dry-run; refusing to start"));
        }
        if zug_platform::hotkeys_allowed() || zug_platform::keyboard_hooks_allowed() {
            return Err(LabError::new(
                "lab mode must refuse global hotkeys and keyboard hooks",
            ));
        }

        fs::create_dir_all(&config.data_dir).map_err(|err| {
            LabError::new(format!(
                "cannot create lab data dir {}: {err}",
                config.data_dir.display()
            ))
        })?;
        fs::create_dir_all(config.config_dir())?;

        // A previous run may have left a quit request or status file behind.
        let _ = fs::remove_file(config.quit_path());
        let _ = fs::remove_file(config.status_path());

        let log = LabLog::create(&config.log_path(), true)?;
        log.info(
            "started",
            &[
                ("name", config.name.clone()),
                ("pid", std::process::id().to_string()),
                ("data_dir", config.data_dir.display().to_string()),
                ("config_dir", config.config_dir().display().to_string()),
                ("pipe", config.pipe_name.clone()),
            ],
        );
        log.info(
            "guards",
            &[
                ("dry_run", "true".to_owned()),
                ("global_hotkeys", "refused".to_owned()),
                ("keyboard_hooks", "refused".to_owned()),
                ("steal_focus", "refused".to_owned()),
            ],
        );
        log.info(
            "clock",
            &[
                ("fake", "true".to_owned()),
                ("step_ms", clock.step().as_millis().to_string()),
                ("epoch_ms", "0".to_owned()),
            ],
        );

        let instance = Self {
            status: Mutex::new(LabStatus {
                name: config.name.clone(),
                pid: std::process::id(),
                state: LabState::Starting,
                data_dir: config.data_dir.display().to_string(),
                config_dir: config.config_dir().display().to_string(),
                log_path: config.log_path().display().to_string(),
                status_path: config.status_path().display().to_string(),
                pipe_name: config.pipe_name.clone(),
                dry_run: true,
                hotkeys: false,
                hooks: false,
                scale: config.scale_factor(),
                font: None,
                clock: ClockStatus {
                    fake: true,
                    step_ms: clock.step().as_millis() as u64,
                    elapsed_ms: 0,
                    steps: 0,
                },
                window: None,
                foreground_preserved: None,
                started_at_ms: epoch_millis(),
                updated_at_ms: epoch_millis(),
            }),
            config,
            log,
            clock,
        };
        instance.publish(LabState::Starting)?;
        Ok(instance)
    }

    /// The instance configuration (paths, pipe name, scale).
    pub fn config(&self) -> &LabConfig {
        &self.config
    }

    /// The transcript this instance writes.
    pub fn log(&self) -> &LabLog {
        &self.log
    }

    /// The fake clock every animation in this instance must use.
    pub fn clock(&self) -> &FakeClock {
        &self.clock
    }

    /// A clonable clock handle for views.
    pub fn clock_handle(&self) -> FakeClock {
        self.clock.clone()
    }

    /// Path of the transcript (handy in app logs).
    pub fn log_path(&self) -> &Path {
        self.log.path()
    }

    /// Pins the deterministic font and records it.
    pub fn set_font(&self, font: LabFontPolicy) -> Result<(), LabError> {
        self.log.info(
            "font",
            &[
                ("family", font.family.clone()),
                ("fallback", font.fallback.clone()),
                ("bundled", font.bundled.to_string()),
            ],
        );
        {
            let mut status = self.status.lock().expect("lab status mutex poisoned");
            status.font = Some(font);
        }
        self.touch()
    }

    /// Publishes the measured window and marks the instance ready.
    pub fn window_ready(
        &self,
        window: WindowReport,
        foreground_preserved: bool,
    ) -> Result<(), LabError> {
        self.log.info(
            "window",
            &[
                ("hwnd", window.hwnd.clone()),
                (
                    "logical",
                    format!("{}x{}", window.logical_width, window.logical_height),
                ),
                ("scale", format!("{:.2}", window.scale)),
                ("visible", window.visible.to_string()),
                ("no_activate", window.no_activate.to_string()),
                ("ex_style", format!("0x{:X}", window.ex_style)),
            ],
        );
        self.log.info(
            "focus",
            &[
                ("foreground_preserved", foreground_preserved.to_string()),
                ("note", "WS_EX_NOACTIVATE + SW_SHOWNOACTIVATE".to_owned()),
            ],
        );
        {
            let mut status = self.status.lock().expect("lab status mutex poisoned");
            status.window = Some(window);
            status.foreground_preserved = Some(foreground_preserved);
        }
        self.publish(LabState::Ready)
    }

    /// Records that the instance is shutting down.
    pub fn mark_stopping(&self) -> Result<(), LabError> {
        self.publish(LabState::Stopping)
    }

    /// Final status write + transcript footer.
    pub fn finish(&self) {
        self.log.info(
            "stopped",
            &[
                ("clock_elapsed_ms", self.clock.elapsed_ms().to_string()),
                ("clock_steps", self.clock.steps().to_string()),
            ],
        );
        // Publish last so the final state survives, then drain once more.
        if let Err(err) = self.publish(LabState::Stopped) {
            self.log
                .warn("status", &[("error", err.message().to_owned())]);
        }
        self.log.drain_platform_logs();
        self.log.flush();
    }

    /// Wraps the instance so a watcher thread can request a clean shutdown.
    pub fn shared(self) -> Arc<Self> {
        Arc::new(self)
    }

    /// Whether `quit` exists (checked by the watcher thread).
    pub fn quit_requested(&self) -> bool {
        self.config.quit_path().exists()
    }

    /// Waits until `quit` exists or `timeout` elapses; returns whether a quit
    /// was requested.
    pub fn wait_for_quit(&self, timeout: Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            if self.quit_requested() {
                return true;
            }
            std::thread::sleep(QUIT_POLL_INTERVAL);
        }
        false
    }

    /// Spawns the background thread that turns `<data_dir>/quit` into an exit.
    ///
    /// Lab instantiations are meant to be disposable: the watcher writes the
    /// `stopping` status and the `stopped` footer, then ends the process. This
    /// is what lets `cargo xtask lab --selftest` end instances without
    /// `TerminateProcess`.
    pub fn spawn_quit_watcher(instance: Arc<Self>) {
        std::thread::Builder::new()
            .name("zug-lab-quit-watcher".to_owned())
            .spawn(move || {
                while !instance.quit_requested() {
                    std::thread::sleep(QUIT_POLL_INTERVAL);
                }
                instance
                    .log
                    .info("quit", &[("source", "quit file".to_owned())]);
                if let Err(err) = instance.mark_stopping() {
                    instance
                        .log
                        .warn("status", &[("error", err.message().to_owned())]);
                }
                instance.log.drain_platform_logs();
                // Final status (`stopped`, plus the transcript footer) so the
                // exit is observable as a clean shutdown and not a crash.
                instance.finish();
                // The GPUI loop owns the main thread; a lab instance has no
                // unsaved state, so ending the process is the clean exit.
                std::process::exit(0);
            })
            .expect("spawn lab quit watcher");
    }

    /// Copies pending platform log entries into the transcript and rewrites
    /// `status.json` without changing the state.
    pub fn touch(&self) -> Result<(), LabError> {
        let state = {
            let status = self.status.lock().expect("lab status mutex poisoned");
            status.state
        };
        self.publish(state)
    }

    fn publish(&self, state: LabState) -> Result<(), LabError> {
        self.log.drain_platform_logs();
        let mut status = self.status.lock().expect("lab status mutex poisoned");
        status.state = state;
        status.clock = ClockStatus {
            fake: true,
            step_ms: self.clock.step().as_millis() as u64,
            elapsed_ms: self.clock.elapsed_ms(),
            steps: self.clock.steps(),
        };
        status.updated_at_ms = epoch_millis();
        let json = serde_json::to_string_pretty(&*status)
            .map_err(|err| LabError::new(format!("cannot encode lab status: {err}")))?;
        write_atomically(&self.config.status_path(), json.as_bytes())?;
        self.log
            .info("status", &[("state", state.as_str().to_owned())]);
        Ok(())
    }
}

/// Writes `bytes` to `path` through `<path>.tmp`, so a poller never reads a
/// half-written JSON document.
fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), LabError> {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, bytes)
        .map_err(|err| LabError::new(format!("cannot write {}: {err}", tmp.display())))?;
    fs::rename(&tmp, path)
        .map_err(|err| LabError::new(format!("cannot replace {}: {err}", path.display())))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every test gets its own `<temp>\<name>` data dir, so the real
    /// `%LOCALAPPDATA%\ZugLab` is never touched and parallel tests cannot race.
    fn scratch_config(name: &str) -> (LabConfig, std::path::PathBuf) {
        let root =
            std::env::temp_dir().join(format!("zug-lab-instance-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("scratch root");
        let config =
            LabConfig::with_data_dir(name, root.join("ZugLab").join(name)).expect("valid lab name");
        assert!(config.data_dir.starts_with(&root), "isolation broken");
        assert!(
            config.pipe_name.starts_with(r"\\.\pipe\zug-lab-") && config.pipe_name.ends_with(name),
            "unexpected pipe name {:?}",
            config.pipe_name
        );
        (config, root)
    }

    fn report() -> WindowReport {
        WindowReport {
            hwnd: "0xA0B2C".to_owned(),
            logical_width: 750.0,
            logical_height: 474.0,
            scale: 1.0,
            no_activate: true,
            ex_style: zug_platform::windows_ext::WS_EX_NOACTIVATE as u64,
            visible: true,
            rect: Some((100, 100, 750, 474)),
        }
    }

    fn read_status(config: &LabConfig) -> serde_json::Value {
        let raw = fs::read_to_string(config.status_path()).expect("status.json exists");
        serde_json::from_str(&raw).expect("status.json parses")
    }

    #[test]
    fn start_creates_dirs_and_publishes_starting_status() {
        let _guard = crate::PLATFORM_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (config, root) = scratch_config("start");

        let instance = LabInstance::start(config.clone()).expect("instance starts");
        assert!(config.data_dir.is_dir());
        assert!(config.config_dir().is_dir());
        assert!(config.log_path().is_file());

        let status = read_status(&config);
        assert_eq!(status["name"], "start");
        assert_eq!(status["state"], "starting");
        assert_eq!(status["dry_run"], true);
        assert_eq!(status["hotkeys"], false);
        assert_eq!(status["hooks"], false);
        assert_eq!(status["scale"], 1.0);
        assert_eq!(status["clock"]["fake"], true);
        assert_eq!(status["clock"]["step_ms"], 16);
        assert_eq!(status["pipe_name"], r"\\.\pipe\zug-lab-start");
        assert_eq!(status["pid"], std::process::id());

        let log = fs::read_to_string(config.log_path()).expect("log exists");
        assert!(log.contains("info started name=start"), "{log}");
        assert!(log.contains("global_hotkeys=refused"), "{log}");
        assert!(log.contains("dry_run=true"), "{log}");

        instance.finish();
        let status = read_status(&config);
        assert_eq!(status["state"], "stopped");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn window_ready_publishes_the_measured_window() {
        let _guard = crate::PLATFORM_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (config, root) = scratch_config("ready");
        let instance = LabInstance::start(config.clone()).expect("instance starts");
        instance
            .set_font(LabFontPolicy::pinned("Segoe UI Variable Text", "Segoe UI"))
            .expect("font recorded");
        instance
            .window_ready(report(), true)
            .expect("window published");

        let status = read_status(&config);
        assert_eq!(status["state"], "ready");
        assert_eq!(status["window"]["logical_width"], 750.0);
        assert_eq!(status["window"]["logical_height"], 474.0);
        assert_eq!(status["window"]["no_activate"], true);
        assert_eq!(status["window"]["visible"], true);
        assert_eq!(status["foreground_preserved"], true);
        assert_eq!(status["font"]["family"], "Segoe UI Variable Text");
        assert_eq!(status["font"]["bundled"], false);

        let log = fs::read_to_string(config.log_path()).expect("log exists");
        assert!(log.contains("logical=750x474"), "{log}");
        assert!(log.contains("no_activate=true"), "{log}");
        assert!(
            log.contains("font family=\"Segoe UI Variable Text\""),
            "{log}"
        );
        instance.finish();
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn guards_refuse_a_dry_run_free_lab() {
        let _guard = crate::PLATFORM_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (config, root) = scratch_config("guards");
        let instance = LabInstance::start(config).expect("instance starts");
        assert!(zug_platform::dry_run_enabled());
        assert!(!zug_platform::hotkeys_allowed());
        assert!(!zug_platform::keyboard_hooks_allowed());
        instance.finish();
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn quit_file_ends_the_wait_early() {
        let _guard = crate::PLATFORM_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (config, root) = scratch_config("quit");
        let instance = LabInstance::start(config.clone()).expect("instance starts");
        assert!(!instance.quit_requested());
        fs::write(config.quit_path(), b"").expect("write quit file");
        assert!(instance.quit_requested());
        assert!(
            instance.wait_for_quit(Duration::from_millis(200)),
            "quit file is noticed immediately"
        );
        instance.finish();
        assert!(fs::read_to_string(config.log_path())
            .expect("log")
            .contains("info stopped"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn stale_quit_file_from_a_previous_run_is_ignored() {
        let _guard = crate::PLATFORM_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (config, root) = scratch_config("stale");
        fs::create_dir_all(&config.data_dir).expect("data dir");
        fs::write(config.quit_path(), b"").expect("old quit file");
        let instance = LabInstance::start(config.clone()).expect("instance starts");
        assert!(
            !instance.quit_requested(),
            "start must clear a stale quit request"
        );
        instance.finish();
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn platform_evidence_is_drained_into_the_transcript() {
        let _guard = crate::PLATFORM_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (config, root) = scratch_config("evidence");
        let instance = LabInstance::start(config.clone()).expect("instance starts");
        zug_platform::log().record_intent("RegisterHotKey", "id=1 VK_SPACE");
        zug_platform::applied().record("SetWindowLongPtrW", "hwnd=0xA0B2C value=0x08000000");
        instance.touch().expect("status rewritten");

        let log = fs::read_to_string(config.log_path()).expect("log exists");
        assert!(log.contains("dry-run api=RegisterHotKey"), "{log}");
        assert!(log.contains("applied api=SetWindowLongPtrW"), "{log}");
        instance.finish();
        let _ = fs::remove_dir_all(root);
    }
}
