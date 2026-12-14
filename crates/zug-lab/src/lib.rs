//! `zug-lab` — lab mode plumbing for isolated, automation-driven instances.
//!
//! `zug.exe --lab <name>` (or `ZUG_LAB=<name>`) starts an instance that is safe
//! to run next to the real launcher (AGENTS.md §4):
//!
//! * every instance owns `%LOCALAPPDATA%\ZugLab\<name>` (data + config dirs and
//!   `lab.log`), so parallel worktrees never share state;
//! * its own named-pipe name (`\\.\pipe\zug-lab-<name>`) for `zugctl` (LAB-02);
//! * dry-run is forced on ([`zug_platform::set_lab_mode`]);
//! * no global hotkey and no keyboard hook ([`zug_platform::hotkeys_allowed`]);
//! * the window is created with `WS_EX_NOACTIVATE` and never takes focus;
//! * animations are stepped by a [`FakeClock`], never by wall time;
//! * lifecycle is observable from outside through `status.json` + `lab.log`,
//!   which is what `cargo xtask lab --selftest` asserts on.
//! * a JSON-RPC automation pipe (LAB-02, layout in LAB-04) lets `zugctl`
//!   open/close/type/key/select/action and read [`StateSnapshot`]s plus the
//!   layout element tree ([`layout::LayoutNode`]) through [`call_pipe`],
//!   served by [`rpc::spawn_pipe_server`].
//!
//! [`LabInstance`] is the entry point used by `zug.exe`; the rest of the crate
//! is the small, testable pieces it is built from.

pub mod capture;
pub mod clock;
pub mod fixtures;
pub mod instance;
pub mod layout;
pub mod log;
pub mod perf;
pub mod pipe;
pub mod row_text;
pub mod rpc;
pub mod scenario;
pub mod state;

use std::fmt;
use std::path::{Path, PathBuf};

pub use capture::{CaptureHook, ShotParams, ShotResult};
pub use clock::{FakeClock, MotionClock, FRAME_STEP};
pub use fixtures::{
    catalog_by_id, catalog_by_title, catalog_titles, clipboard_history_public,
    fake_clipboard_history, fake_foreground_window, fake_windows, fake_windows_on_monitor,
    files_by_name_containing, find_file, fixture_clock, install_dry_run_recorder, is_known_fixture,
    known_fixture_ids, most_frequent, realistic_pc_apps, realistic_pc_apps_with_frecency,
    realistic_tree_files, record_dry_run_to, AiChunk, ClipboardEntry, ClipboardKind,
    FakeAiProvider, FixtureFile, FixtureItem, FixtureSet, FixtureWindow, ItemKind, APPS_FIXTURE_ID,
    FILES_FIXTURE_ID, FRECENCY_ARC_HEAVY, REALISTIC_PC_TARGET, REALISTIC_TREE_COUNT,
    REQUIRED_RANKING_TITLES,
};
pub use instance::{ClockStatus, LabFontPolicy, LabInstance, LabState, LabStatus, WindowReport};
pub use layout::{
    build_layout, composite_over, contrast_ratio, intersects, on_grid, parse_hex,
    relative_luminance, Bounds, Font, LayoutNode, WINDOW_RGB,
};
pub use log::LabLog;
pub use perf::{
    global as perf_global, percentile, percentile_95, qpc_frequency, qpc_now, ticks_to_ms,
    BudgetViolation, PerfBudgets, PerfRecorder, PerfSnapshot, ProcessRss, MAX_FRAME_SAMPLES,
    MAX_LATENCY_SAMPLES,
};
pub use rpc::{
    call_pipe, handle_request, parse_duration_ms, read_logs_since, spawn_pipe_server, RpcRequest,
    RpcResponse,
};
pub use scenario::{
    build_contact_sheet, load_dir as load_scenarios, matches_filter, parse_scenario,
    sanitize_lab_name, scenario_files, ContactSheet, ContactSheetOptions, ParsedScenario, Scenario,
    ScenarioAssert, ScenarioStatus, ScenarioStep,
};
pub use state::{LabAppState, LabEvent, Row, ScoreBreakdown, Section, StateSnapshot, Toast};

/// Environment variable naming the lab instance (workers set it to their worktree).
pub const LAB_ENV: &str = "ZUG_LAB";
/// CLI flag that starts a lab instance: `zug --lab <name>`.
pub const LAB_FLAG: &str = "--lab";

/// Longest accepted instance name, so pipe names stay well below Windows limits.
const MAX_NAME_LEN: usize = 64;

/// Lab mode renders at a fixed 100% layout scale (AGENTS.md §4.2).
pub const LAB_SCALE_FACTOR: f32 = 1.0;

#[cfg(test)]
pub(crate) static PLATFORM_TEST_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Everything a lab instance needs to stay isolated from the real launcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabConfig {
    /// Instance name, e.g. `srch-02`.
    pub name: String,
    /// `%LOCALAPPDATA%\ZugLab\<name>` — config, SQLite and captures live here.
    pub data_dir: PathBuf,
    /// `\\.\pipe\zug-lab-<name>` — the `zugctl` automation endpoint (LAB-02).
    pub pipe_name: String,
}

impl LabConfig {
    /// Validates `name` and derives the instance paths.
    pub fn new(name: &str) -> Result<Self, LabError> {
        let name = name.trim();
        validate_name(name)?;
        Ok(Self {
            name: name.to_owned(),
            data_dir: data_dir_for(name),
            pipe_name: pipe_name_for(name),
        })
    }

    /// Instance with an explicit data dir instead of `%LOCALAPPDATA%\ZugLab`.
    ///
    /// Used by unit tests and by `xtask`, which gives every selftest run its own
    /// `LOCALAPPDATA` scratch root (so runs never share state or logs).
    pub fn with_data_dir(name: &str, data_dir: impl Into<PathBuf>) -> Result<Self, LabError> {
        let name = name.trim();
        validate_name(name)?;
        Ok(Self {
            name: name.to_owned(),
            data_dir: data_dir.into(),
            pipe_name: pipe_name_for(name),
        })
    }

    /// Reads `ZUG_LAB`; `Ok(None)` means "not a lab run".
    pub fn from_env() -> Result<Option<Self>, LabError> {
        match std::env::var(LAB_ENV) {
            Ok(name) if !name.trim().is_empty() => Self::new(&name).map(Some),
            Ok(_) | Err(std::env::VarError::NotPresent) => Ok(None),
            Err(std::env::VarError::NotUnicode(_)) => {
                Err(LabError::new(format!("{LAB_ENV} is not valid Unicode")))
            }
        }
    }

    /// Scans process arguments for `--lab <name>` or `--lab=<name>`.
    ///
    /// `Ok(None)` means the flag was absent; a flag without a valid name is an
    /// error so a typo never silently launches the real (hotkey-owning) app.
    pub fn from_args<I, S>(args: I) -> Result<Option<Self>, LabError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut args = args.into_iter().map(Into::into);
        while let Some(arg) = args.next() {
            if arg == LAB_FLAG {
                let name = args
                    .next()
                    .ok_or_else(|| LabError::new(format!("{LAB_FLAG} needs an instance name")))?;
                return Self::new(&name).map(Some);
            }
            if let Some(name) = arg.strip_prefix("--lab=") {
                return Self::new(name).map(Some);
            }
        }
        Ok(None)
    }

    /// `--lab <name>` first, then `ZUG_LAB`. Used by `zug.exe` at startup.
    pub fn detect() -> Result<Self, LabError> {
        match Self::from_args(std::env::args())? {
            Some(config) => Ok(config),
            None => match Self::from_env()? {
                Some(config) => Ok(config),
                None => Err(LabError::new(format!(
                    "no lab instance: pass {LAB_FLAG} <name> or set {LAB_ENV}"
                ))),
            },
        }
    }

    /// `<data_dir>\config` — settings and any live-reload TOML.
    pub fn config_dir(&self) -> PathBuf {
        self.data_dir.join("config")
    }

    /// `<data_dir>\lab.log` — the human-readable lab transcript.
    pub fn log_path(&self) -> PathBuf {
        self.data_dir.join("lab.log")
    }

    /// `<data_dir>\status.json` — machine-readable instance state.
    pub fn status_path(&self) -> PathBuf {
        self.data_dir.join("status.json")
    }

    /// `<data_dir>\quit` — create this file to ask a lab instance to exit.
    pub fn quit_path(&self) -> PathBuf {
        self.data_dir.join("quit")
    }

    /// What a lab instance is allowed to do. All guarantees are off by design.
    pub fn capabilities(&self) -> LabCapabilities {
        LabCapabilities::LAB
    }

    /// Layout scale every lab instance uses (fixed 100%).
    pub fn scale_factor(&self) -> f32 {
        LAB_SCALE_FACTOR
    }
}

/// The safety envelope every lab instance runs under (AGENTS.md §2.2 and §4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LabCapabilities {
    /// Lab never calls `RegisterHotKey`.
    pub global_hotkeys: bool,
    /// Lab never calls `SetWindowsHookEx`.
    pub keyboard_hooks: bool,
    /// Lab windows use `WS_EX_NOACTIVATE`, so they never steal focus.
    pub steals_focus: bool,
}

impl LabCapabilities {
    /// The only configuration a lab instance may use.
    pub const LAB: Self = Self {
        global_hotkeys: false,
        keyboard_hooks: false,
        steals_focus: false,
    };
}

/// Whether this process looks like a lab instance (`ZUG_LAB` is set or `--lab`).
pub fn is_lab() -> bool {
    std::env::var_os(LAB_ENV).is_some_and(|value| !value.is_empty())
}

fn validate_name(name: &str) -> Result<(), LabError> {
    if name.is_empty() {
        return Err(LabError::new("lab name must not be empty"));
    }
    if name.len() > MAX_NAME_LEN {
        return Err(LabError::new(format!(
            "lab name must be at most {MAX_NAME_LEN} characters"
        )));
    }
    let mut chars = name.chars();
    let first = chars.next().expect("non-empty name");
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return Err(LabError::new(format!(
            "lab name {name:?} must start with a lowercase letter or digit"
        )));
    }
    if !name
        .chars()
        .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
    {
        return Err(LabError::new(format!(
            "lab name {name:?} may only contain lowercase ASCII letters, digits and '-'"
        )));
    }
    Ok(())
}

fn data_dir_for(name: &str) -> PathBuf {
    let root = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(std::env::temp_dir);
    data_dir_under(&root, name)
}

fn data_dir_under(root: &Path, name: &str) -> PathBuf {
    root.join("ZugLab").join(name)
}

fn pipe_name_for(name: &str) -> String {
    format!(r"\\.\pipe\zug-lab-{name}")
}

/// Invalid lab name or lab CLI arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabError {
    message: String,
}

impl LabError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for LabError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for LabError {}

impl From<std::io::Error> for LabError {
    fn from(err: std::io::Error) -> Self {
        Self::new(err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_worktree_style_names() {
        for name in ["bootstrap-skeleton", "srch-02", "lab1", "a"] {
            let config = LabConfig::new(name).expect("valid lab name");
            assert_eq!(config.name, name);
            assert_eq!(config.pipe_name, format!(r"\\.\pipe\zug-lab-{name}"));
            assert!(config.data_dir.ends_with(Path::new("ZugLab").join(name)));
        }
    }

    #[test]
    fn trims_surrounding_whitespace() {
        let config = LabConfig::new("  srch-02  ").expect("trimmed name is valid");
        assert_eq!(config.name, "srch-02");
    }

    #[test]
    fn rejects_unsafe_names() {
        let too_long = "a".repeat(MAX_NAME_LEN + 1);
        for name in [
            "",
            "   ",
            "My Lab",
            "SRCH-02",
            "srch_02",
            "../escape",
            "-lab",
            "--lab",
            "a/b",
            too_long.as_str(),
        ] {
            assert!(
                LabConfig::new(name).is_err(),
                "{name:?} should be rejected as a lab name"
            );
        }
    }

    #[test]
    fn data_dir_is_under_the_lab_root() {
        let root = Path::new(r"C:\Users\test\AppData\Local");
        assert_eq!(
            data_dir_under(root, "srch-02"),
            root.join("ZugLab").join("srch-02")
        );
    }

    #[test]
    fn instance_paths_live_inside_the_data_dir() {
        let config = LabConfig::new("srch-02").expect("valid name");
        for path in [
            config.config_dir(),
            config.log_path(),
            config.status_path(),
            config.quit_path(),
        ] {
            assert!(
                path.starts_with(&config.data_dir),
                "{path:?} must stay inside {:?}",
                config.data_dir
            );
        }
        assert_eq!(config.config_dir(), config.data_dir.join("config"));
        assert_eq!(config.log_path(), config.data_dir.join("lab.log"));
        assert_eq!(config.status_path(), config.data_dir.join("status.json"));
        assert_eq!(config.quit_path(), config.data_dir.join("quit"));
    }

    #[test]
    fn parses_the_lab_flag_from_args() {
        let config = LabConfig::from_args(["zug.exe", "--lab", "srch-02"])
            .expect("valid args")
            .expect("lab flag present");
        assert_eq!(config.name, "srch-02");

        let config = LabConfig::from_args(["--lab=srch-02"])
            .expect("valid args")
            .expect("lab flag present");
        assert_eq!(config.name, "srch-02");

        assert_eq!(
            LabConfig::from_args(["zug.exe", "--verbose"]).expect("no lab flag"),
            None
        );
    }

    #[test]
    fn rejects_incomplete_or_invalid_lab_args() {
        assert!(LabConfig::from_args(["zug.exe", "--lab"]).is_err());
        assert!(LabConfig::from_args(["zug.exe", "--lab="]).is_err());
        assert!(LabConfig::from_args(["zug.exe", "--lab", "My Lab"]).is_err());
    }

    #[test]
    fn lab_capabilities_disable_hotkeys_hooks_and_focus_stealing() {
        let config = LabConfig::new("bootstrap-skeleton").expect("valid name");
        let capabilities = config.capabilities();
        assert_eq!(capabilities, LabCapabilities::LAB);
        assert!(!capabilities.global_hotkeys);
        assert!(!capabilities.keyboard_hooks);
        assert!(!capabilities.steals_focus);
        assert_eq!(LabCapabilities::default(), LabCapabilities::LAB);
    }

    #[test]
    fn lab_layout_scale_is_fixed_at_one() {
        let config = LabConfig::new("srch-02").expect("valid name");
        assert_eq!(config.scale_factor(), 1.0);
        assert_eq!(LAB_SCALE_FACTOR, 1.0);
    }
}
