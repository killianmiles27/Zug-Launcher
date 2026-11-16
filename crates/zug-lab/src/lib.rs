//! `zug-lab` — lab mode plumbing for isolated, automation-driven instances.
//!
//! **Bootstrap stub.** This crate parses `--lab <name>` / `ZUG_LAB`, derives the
//! isolated data dir and named-pipe name, and states the lab guarantees (no
//! global hotkeys, no keyboard hooks, no focus stealing). The automation pipe,
//! frame capture, layout dump and fake clock are added by LAB-01; `zugctl` and
//! the scenario runner by LAB-02+.

use std::fmt;
use std::path::{Path, PathBuf};

/// Environment variable naming the lab instance (workers set it to their worktree).
pub const LAB_ENV: &str = "ZUG_LAB";
/// CLI flag that starts a lab instance: `zug --lab <name>`.
pub const LAB_FLAG: &str = "--lab";

/// Longest accepted instance name, so pipe names stay well below Windows limits.
const MAX_NAME_LEN: usize = 64;

/// Everything a lab instance needs to stay isolated from the real launcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabConfig {
    /// Instance name, e.g. `bootstrap-skeleton`.
    pub name: String,
    /// `%LOCALAPPDATA%\ZugLab\<name>` — config, SQLite and captures live here.
    pub data_dir: PathBuf,
    /// `\\.\pipe\zug-lab-<name>` — the `zugctl` automation endpoint (LAB-01).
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

    /// What a lab instance is allowed to do. All guarantees are off by design.
    pub fn capabilities(&self) -> LabCapabilities {
        LabCapabilities::LAB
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

/// Whether this process looks like a lab instance (`ZUG_LAB` is set).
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
}
