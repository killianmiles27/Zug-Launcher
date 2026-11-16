//! Error type for the BYOK AI subsystem.
//!
//! Display strings never include API key material: messages name only the
//! provider / model / file involved. This is deliberate so an error can be
//! logged, shown in the lab transcript, or attached to a bug report without
//! leaking credentials (AGENTS.md §2.9).

use std::fmt;

/// Failure from secrets, providers, transport, config, or model listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiError {
    /// Secret store failure (no key material in the message).
    Secret(String),
    /// Credential Manager is not available on this host / build.
    Unsupported(String),
    /// Live HTTP failed (network, timeout, non-2xx status).
    Network(String),
    /// Provider response JSON did not have the expected shape.
    Parse(String),
    /// `providers.toml` / `providers.yaml` / defaults file is invalid.
    Config(String),
    /// A live call was requested but dry-run / lab mode blocked it.
    Offline(String),
    /// No API key or model is configured for the request.
    NotFound(String),
}

impl AiError {
    /// Secret-store error (message must not contain the secret).
    pub fn secret(message: impl Into<String>) -> Self {
        Self::Secret(message.into())
    }

    /// Credential-manager-unsupported error.
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::Unsupported(message.into())
    }

    /// Network error.
    pub fn network(message: impl Into<String>) -> Self {
        Self::Network(message.into())
    }

    /// Response-parse error.
    pub fn parse(message: impl Into<String>) -> Self {
        Self::Parse(message.into())
    }

    /// Config error.
    pub fn config(message: impl Into<String>) -> Self {
        Self::Config(message.into())
    }

    /// Dry-run blocked a live call.
    pub fn offline(message: impl Into<String>) -> Self {
        Self::Offline(message.into())
    }

    /// Missing key / model.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::NotFound(message.into())
    }
}

impl fmt::Display for AiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Secret(message) => write!(f, "secret store: {message}"),
            Self::Unsupported(message) => write!(f, "unsupported: {message}"),
            Self::Network(message) => write!(f, "network: {message}"),
            Self::Parse(message) => write!(f, "parse: {message}"),
            Self::Config(message) => write!(f, "config: {message}"),
            Self::Offline(message) => write!(f, "offline (dry-run/lab): {message}"),
            Self::NotFound(message) => write!(f, "not found: {message}"),
        }
    }
}

impl std::error::Error for AiError {}

impl From<serde_json::Error> for AiError {
    fn from(err: serde_json::Error) -> Self {
        Self::Parse(err.to_string())
    }
}

impl From<serde_yaml::Error> for AiError {
    fn from(err: serde_yaml::Error) -> Self {
        Self::Config(err.to_string())
    }
}

impl From<toml::de::Error> for AiError {
    fn from(err: toml::de::Error) -> Self {
        Self::Config(err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_never_echoes_secret_values() {
        // Messages are caller-supplied; the type guarantees only that the
        // variant name cannot accidentally format key bytes. This test
        // pins the contract with a provider-only message.
        let err = AiError::secret("target=ZugLauncher/ai/openai blob_len=42");
        assert_eq!(
            err.to_string(),
            "secret store: target=ZugLauncher/ai/openai blob_len=42"
        );
    }

    #[test]
    fn variant_display_prefixes() {
        assert!(AiError::network("down").to_string().starts_with("network:"));
        assert!(AiError::parse("bad json").to_string().starts_with("parse:"));
        assert!(AiError::config("bad yaml")
            .to_string()
            .starts_with("config:"));
        assert!(AiError::offline("blocked")
            .to_string()
            .starts_with("offline"));
        assert!(AiError::not_found("no model")
            .to_string()
            .starts_with("not found:"));
        assert!(AiError::unsupported("no")
            .to_string()
            .starts_with("unsupported:"));
    }
}
