//! Config directory resolution and file names.

use std::fs;
use std::path::{Path, PathBuf};

use crate::ConfigError;

/// Environment variable overriding the config directory (highest priority).
pub const CONFIG_DIR_ENV: &str = "ZUG_CONFIG_DIR";
/// Environment variable naming a lab instance.
pub const LAB_ENV: &str = "ZUG_LAB";
/// App folder name under `%APPDATA%` / `%LOCALAPPDATA%\ZugLab`.
pub const APP_NAME: &str = "Zug";
/// Lab root folder name used by `zug-lab` for isolated instances.
pub const LAB_ROOT_NAME: &str = "ZugLab";

/// One of the four config files managed by [`crate::ConfigStore`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConfigFile {
    /// `%APPDATA%\Zug\config.toml`.
    Config,
    /// `%APPDATA%\Zug\snippets.toml`.
    Snippets,
    /// `%APPDATA%\Zug\quicklinks.toml`.
    Quicklinks,
    /// `%APPDATA%\Zug\providers.toml`.
    Providers,
}

impl ConfigFile {
    /// File name on disk.
    pub fn filename(self) -> &'static str {
        match self {
            Self::Config => "config.toml",
            Self::Snippets => "snippets.toml",
            Self::Quicklinks => "quicklinks.toml",
            Self::Providers => "providers.toml",
        }
    }

    /// All four files, in stable order.
    pub fn all() -> [Self; 4] {
        [
            Self::Config,
            Self::Snippets,
            Self::Quicklinks,
            Self::Providers,
        ]
    }
}

/// Resolved paths for the four config files in one directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigPaths {
    /// Directory holding all four files.
    pub dir: PathBuf,
}

impl ConfigPaths {
    /// Paths for an explicit directory (lab-mode / tests / synced folders).
    pub fn new(dir: impl AsRef<Path>) -> Self {
        Self {
            dir: dir.as_ref().to_owned(),
        }
    }

    /// Path of one config file.
    pub fn file(&self, file: ConfigFile) -> PathBuf {
        self.dir.join(file.filename())
    }

    /// `%APPDATA%\Zug` (falling back to a user config dir off Windows).
    pub fn default_dir() -> PathBuf {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            if !appdata.is_empty() {
                return PathBuf::from(appdata).join(APP_NAME);
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home).join(".config").join("zug");
            }
        }
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(".zug")
    }

    /// `%LOCALAPPDATA%\ZugLab\<name>\config` — isolated lab config dir.
    ///
    /// Mirrors `zug_lab::LabConfig::config_dir` so lab and store agree.
    pub fn lab_dir(name: &str) -> PathBuf {
        let name = name.trim();
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            if !local.is_empty() {
                return PathBuf::from(local)
                    .join(LAB_ROOT_NAME)
                    .join(name)
                    .join("config");
            }
        }
        std::env::temp_dir()
            .join(LAB_ROOT_NAME)
            .join(name)
            .join("config")
    }

    /// Directory chosen from the environment:
    ///
    /// 1. `ZUG_CONFIG_DIR` if set and non-empty.
    /// 2. Lab dir when `ZUG_LAB` names a lab instance.
    /// 3. [`Self::default_dir`] otherwise.
    pub fn from_env() -> Self {
        if let Some(dir) = std::env::var_os(CONFIG_DIR_ENV) {
            if !dir.is_empty() {
                return Self::new(PathBuf::from(dir));
            }
        }
        if let Ok(name) = std::env::var(LAB_ENV) {
            let name = name.trim();
            if !name.is_empty() {
                return Self::new(Self::lab_dir(name));
            }
        }
        Self::new(Self::default_dir())
    }

    /// Creates the directory if it does not exist.
    pub fn ensure_dir(&self) -> Result<(), ConfigError> {
        fs::create_dir_all(&self.dir).map_err(|e| ConfigError::io(self.dir.clone(), e))
    }
}

/// Writes `contents` to `path` atomically via a temp file in the same
/// directory followed by a rename. Readers never see a half-written file.
pub fn atomic_write(path: &Path, contents: &str) -> Result<(), ConfigError> {
    let dir = path
        .parent()
        .map(Path::to_owned)
        .unwrap_or_else(|| PathBuf::from("."));
    fs::create_dir_all(&dir).map_err(|e| ConfigError::io(dir.clone(), e))?;

    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let tmp_path = dir.join(format!(".{file_name}.tmp-{}-{n}", std::process::id()));

    fs::write(&tmp_path, contents).map_err(|e| ConfigError::io(path.to_owned(), e))?;
    fs::rename(&tmp_path, path).map_err(|e| ConfigError::io(path.to_owned(), e))
}

/// Commented starter templates for first-run files.
pub mod templates {
    /// `config.toml` starter.
    pub const CONFIG: &str = "# Zug Launcher - main settings.\n# Edit freely; changes hot-reload without a restart.\n# Settings UI writes this same file.\n\n# Launcher hotkey (CORE-01). Examples: \"Alt+Space\", \"Ctrl+Space\".\nhotkey = \"Alt+Space\"\n\n# UI theme: \"system\", \"dark\", or \"light\".\ntheme = \"system\"\n\n# Disable window open/selection motion (also forced off in lab mode).\nreduce_motion = false\n\n# Show the \"Quick AI  Tab\" hint in the search bar.\nshow_quick_ai_hint = true\n\n# Start Zug at Windows logon.\nlaunch_at_login = false\n\n# Window inset in px (CORE-22 \"gap\" setting), 0..=64.\nwindow_gap_px = 8\n\n# Search sensitivity as a whole percent, 1..=100 (CORE-22).\nsearch_sensitivity_pct = 60\n\n# Interface scale as a whole percent, 50..=200 (CORE-22).\ninterface_scale_pct = 100\n\n# Compact (bar-only) window mode.\ncompact_mode = false\n\n# Sync config files to a folder (DATA-02 owns the sync itself).\ncloud_sync_enabled = false\nsync_folder = \"\"\n\n# Quick AI chord shown in the search bar hint.\nquick_ai_hotkey = \"Tab\"\n\n# Actions menu chord.\nactions_hotkey = \"Ctrl+K\"\n\n# Full keyboard navigation of the result list.\nkeyboard_navigation = true\n";

    /// `snippets.toml` starter.
    pub const SNIPPETS: &str = "# Zug Launcher - snippets (text expander).\n# One [[snippets]] entry per snippet. Changes hot-reload.\n\n[[snippets]]\nkeyword = \"hello\"\ntext = \"Hello, world!\"\ndescription = \"Greeting example\"\n";

    /// `quicklinks.toml` starter.
    pub const QUICKLINKS: &str = "# Zug Launcher - quicklinks (URL/path templates).\n# One [[quicklinks]] entry per quicklink. Changes hot-reload.\n\n[[quicklinks]]\nname = \"GitHub search\"\nurl = \"https://github.com/search?q={argument}\"\ndescription = \"Search GitHub for the query\"\n";

    /// `providers.toml` starter.
    pub const PROVIDERS: &str = "# Zug Launcher - AI providers (BYOK).\n# API keys are stored in Windows Credential Manager, never in this file.\n# Changes hot-reload.\n\n[[providers]]\nname = \"OpenAI\"\nbase_url = \"https://api.openai.com/v1\"\n";

    /// Template for `file`.
    pub fn for_file(file: super::ConfigFile) -> &'static str {
        match file {
            super::ConfigFile::Config => CONFIG,
            super::ConfigFile::Snippets => SNIPPETS,
            super::ConfigFile::Quicklinks => QUICKLINKS,
            super::ConfigFile::Providers => PROVIDERS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_are_stable() {
        assert_eq!(ConfigFile::Config.filename(), "config.toml");
        assert_eq!(ConfigFile::Snippets.filename(), "snippets.toml");
        assert_eq!(ConfigFile::Quicklinks.filename(), "quicklinks.toml");
        assert_eq!(ConfigFile::Providers.filename(), "providers.toml");
        assert_eq!(ConfigFile::all().len(), 4);
    }

    #[test]
    fn explicit_dir_joins_filenames() {
        let p = ConfigPaths::new("C:/tmp/zug");
        assert_eq!(
            p.file(ConfigFile::Config),
            Path::new("C:/tmp/zug/config.toml")
        );
        assert_eq!(p.dir, Path::new("C:/tmp/zug"));
    }

    #[test]
    fn lab_dir_shape_matches_zug_lab() {
        let dir = ConfigPaths::lab_dir("data-01");
        let s = dir.to_string_lossy().replace('\\', "/");
        assert!(s.ends_with("ZugLab/data-01/config"), "{s}");
    }
}
