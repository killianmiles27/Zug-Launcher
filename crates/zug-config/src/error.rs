//! Error type for config file handling.

use std::fmt;
use std::io;
use std::path::PathBuf;

/// Errors produced when reading, parsing, writing, or watching config files.
#[derive(Debug)]
pub enum ConfigError {
    /// Filesystem I/O failure for a specific path.
    Io {
        /// The path that failed.
        path: PathBuf,
        /// Underlying error.
        source: io::Error,
    },
    /// TOML could not be parsed or decoded into the typed structs.
    Parse {
        /// File name (e.g. `config.toml`), without directory.
        file: String,
        /// Human-readable parser message.
        message: String,
    },
    /// The `notify` watcher could not be created or could not watch a path.
    Watch {
        /// Human-readable message.
        message: String,
    },
}

impl ConfigError {
    /// Filesystem error for `path`.
    pub fn io(path: PathBuf, source: io::Error) -> Self {
        Self::Io { path, source }
    }

    /// Parse error for `file`.
    pub fn parse(file: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Parse {
            file: file.into(),
            message: message.into(),
        }
    }

    /// Watcher error.
    pub fn watch(message: impl Into<String>) -> Self {
        Self::Watch {
            message: message.into(),
        }
    }

    /// The config file name associated with this error, if any.
    pub fn file(&self) -> Option<&str> {
        match self {
            Self::Parse { file, .. } => Some(file.as_str()),
            Self::Io { path, .. } => path.file_name().and_then(|n| n.to_str()),
            Self::Watch { .. } => None,
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "I/O error for {}: {source}", path.display())
            }
            Self::Parse { file, message } => {
                write!(f, "parse error in {file}: {message}")
            }
            Self::Watch { message } => write!(f, "watcher error: {message}"),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Parse { .. } | Self::Watch { .. } => None,
        }
    }
}
