//! Error type for the quicklinks crate (`zug-links`).

use std::fmt;

/// Every failure a quicklink operation can produce.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinksError {
    /// A template referenced an argument that was not supplied and has no default.
    MissingArgument(String),
    /// A template is malformed (empty placeholder, bad name, unbalanced braces).
    InvalidTemplate(String),
    /// A rendered (or declared) URL is not a launchable http(s)/file URL or path.
    InvalidUrl(String),
    /// Opening the URL through the shell failed.
    Launch(String),
    /// No favicon is available (no origin, fetch failed, or no icon served).
    Favicon(String),
    /// A network fetch was refused because dry-run/lab mode is active.
    NetworkGated(String),
    /// Raycast-compatible JSON could not be parsed or serialized.
    Import(String),
    /// No Chromium extension bridge is installed, so tabs cannot be listed.
    Bridge(String),
}

impl fmt::Display for LinksError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingArgument(name) => {
                write!(f, "quicklink argument {name:?} was not supplied")
            }
            Self::InvalidTemplate(detail) => write!(f, "invalid quicklink template: {detail}"),
            Self::InvalidUrl(detail) => write!(f, "invalid quicklink URL: {detail}"),
            Self::Launch(detail) => write!(f, "quicklink launch failed: {detail}"),
            Self::Favicon(detail) => write!(f, "quicklink favicon: {detail}"),
            Self::NetworkGated(detail) => {
                write!(f, "quicklink network fetch skipped (dry-run): {detail}")
            }
            Self::Import(detail) => write!(f, "quicklink import/export: {detail}"),
            Self::Bridge(detail) => write!(f, "browser tab bridge: {detail}"),
        }
    }
}

impl std::error::Error for LinksError {}

impl From<url::ParseError> for LinksError {
    fn from(err: url::ParseError) -> Self {
        Self::InvalidUrl(err.to_string())
    }
}

impl From<serde_json::Error> for LinksError {
    fn from(err: serde_json::Error) -> Self {
        Self::Import(err.to_string())
    }
}

impl From<std::io::Error> for LinksError {
    fn from(err: std::io::Error) -> Self {
        Self::Launch(err.to_string())
    }
}
