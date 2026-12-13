//! Capability manifest (EXT-01).
//!
//! Every extension declares what it may touch: `net` domains, `fs`
//! scoped paths, `clipboard`, `shell`. The runtime ([`crate::runtime`])
//! enforces the manifest fail-closed: anything undeclared is denied by
//! the host checks, and anything that fails [`CapabilityManifest::validate`]
//! is rejected at load time instead of silently allowed.
//!
//! Manifests are TOML (on disk) or JSON (tooling) and round-trip through
//! [`CapabilityManifest::load_toml`] / [`CapabilityManifest::load_json`]
//! into the same canonical, validated value. [`CapabilityManifest::canonical_bytes`]
//! is the deterministic byte form the store signs (see
//! [`crate::store::manifest_signature`]).

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

/// Why a manifest was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestError {
    /// Invalid TOML/JSON document (`origin` is `toml` or `json`).
    Parse { origin: String, message: String },
    /// A declared value failed normalization (`field` is `net_domains`
    /// or `fs_paths`, `value` is the offending entry).
    InvalidValue { field: String, value: String },
    /// A required field (`id` / `version`) is empty.
    Missing { field: String },
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse { origin, message } => write!(f, "invalid {origin} manifest: {message}"),
            Self::InvalidValue { field, value } => {
                write!(
                    f,
                    "invalid {field} entry {value:?}: must be a plain host or scoped absolute path"
                )
            }
            Self::Missing { field } => write!(f, "manifest field {field:?} is required"),
        }
    }
}

impl std::error::Error for ManifestError {}

/// An extension's declared capabilities. Missing fields default to
/// denied/empty, so a minimal manifest (`id` + `version`) is a fully
/// sandboxed extension with no ambient authority.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CapabilityManifest {
    /// Extension id (`walls`, `gh-prs`).
    pub id: String,
    /// Extension version (`1.2.0`).
    pub version: String,
    /// Allowed network hosts (`api.github.com`, `*.example.com`).
    pub net_domains: Vec<String>,
    /// Allowed filesystem scopes, absolute paths (`C:\Users\…\notes`).
    pub fs_paths: Vec<String>,
    /// Whether the extension may read the clipboard.
    pub clipboard: bool,
    /// Whether the extension may spawn shell processes.
    pub shell: bool,
}

impl CapabilityManifest {
    /// Parses a TOML manifest and canonicalizes + validates it.
    pub fn load_toml(text: &str) -> Result<Self, ManifestError> {
        let mut manifest: Self = toml::from_str(text).map_err(|err| ManifestError::Parse {
            origin: "toml".to_owned(),
            message: err.to_string(),
        })?;
        manifest.canonicalize();
        manifest.validate()?;
        Ok(manifest)
    }

    /// Parses a JSON manifest and canonicalizes + validates it.
    pub fn load_json(text: &str) -> Result<Self, ManifestError> {
        let mut manifest: Self =
            serde_json::from_str(text).map_err(|err| ManifestError::Parse {
                origin: "json".to_owned(),
                message: err.to_string(),
            })?;
        manifest.canonicalize();
        manifest.validate()?;
        Ok(manifest)
    }

    /// Serializes to TOML (the on-disk form).
    pub fn to_toml(&self) -> Result<String, ManifestError> {
        toml::to_string(self).map_err(|err| ManifestError::Parse {
            origin: "toml".to_owned(),
            message: err.to_string(),
        })
    }

    /// Serializes to JSON.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("manifest serialization cannot fail")
    }

    /// Normalizes (lowercase, dedup, sort) all capability lists in place.
    pub fn canonicalize(&mut self) {
        let domains: Vec<String> = self
            .net_domains
            .iter()
            .filter_map(|entry| normalize_host(entry))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        self.net_domains = domains;
        let paths: Vec<String> = self
            .fs_paths
            .iter()
            .filter_map(|entry| normalize_path(entry))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        self.fs_paths = paths;
        self.id = self.id.trim().to_owned();
        self.version = self.version.trim().to_owned();
    }

    /// Rejects manifests that declare nothing usable. Anything invalid
    /// never matches an [`CapabilityManifest::allows_net`] /
    /// [`CapabilityManifest::allows_fs`] check, so this is belt-and-
    /// braces: callers fail loudly instead of running half-sandboxed.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.id.trim().is_empty() {
            return Err(ManifestError::Missing {
                field: "id".to_owned(),
            });
        }
        if self.version.trim().is_empty() {
            return Err(ManifestError::Missing {
                field: "version".to_owned(),
            });
        }
        for entry in &self.net_domains {
            if normalize_host(entry).is_none() {
                let field = "net_domains".to_owned();
                let value = entry.clone();
                return Err(ManifestError::InvalidValue { field, value });
            }
        }
        for entry in &self.fs_paths {
            if normalize_path(entry).is_none() {
                let field = "fs_paths".to_owned();
                let value = entry.clone();
                return Err(ManifestError::InvalidValue { field, value });
            }
        }
        Ok(())
    }

    /// Whether the manifest allows network access to `host`. Accepts a
    /// bare host (`api.github.com`) or a full URL
    /// (`https://api.github.com/x?y=1`); the scheme, path and port are
    /// stripped before matching. `*.example.com` matches exactly one
    /// subdomain label (`a.example.com`, not `example.com` itself and
    /// not `a.b.example.com`).
    pub fn allows_net(&self, host: &str) -> bool {
        let Some(candidate) = normalize_host_url(host) else {
            return false;
        };
        self.net_domains.iter().any(|entry| {
            let Some(entry) = normalize_host(entry) else {
                return false;
            };
            if let Some(suffix) = entry.strip_prefix("*.") {
                candidate
                    .strip_suffix(&format!(".{suffix}"))
                    .is_some_and(|label| !label.is_empty() && !label.contains('.'))
            } else {
                candidate == entry
            }
        })
    }

    /// Whether the manifest allows filesystem access under `path`.
    /// Accepts Windows (`C:\Users\…`) and POSIX (`/home/…`) spellings;
    /// `\` is treated as `/` and comparison is case-insensitive. A
    /// `..` segment anywhere makes the candidate invalid (fail-closed),
    /// so `C:\notes\..\secret` never inherits `C:\notes`.
    pub fn allows_fs(&self, path: &str) -> bool {
        let Some(candidate) = normalize_path(path) else {
            return false;
        };
        self.fs_paths.iter().any(|entry| {
            let Some(entry) = normalize_path(entry) else {
                return false;
            };
            candidate == entry || candidate.starts_with(&format!("{entry}/"))
        })
    }

    /// Whether the extension declares clipboard access.
    pub fn allows_clipboard(&self) -> bool {
        self.clipboard
    }

    /// Whether the extension declares shell access.
    pub fn allows_shell(&self) -> bool {
        self.shell
    }

    /// Deterministic byte form used for signing: sorted, normalized
    /// declarations, one per line. Stable across TOML/JSON input and
    /// entry ordering, so signatures survive re-serialization.
    pub fn canonical_bytes(&self) -> String {
        let mut lines = vec![
            format!("id={}", self.id),
            format!("version={}", self.version),
        ];
        let mut domains: Vec<String> = self
            .net_domains
            .iter()
            .filter_map(|entry| normalize_host(entry))
            .collect();
        domains.sort();
        for domain in domains {
            lines.push(format!("net={domain}"));
        }
        let mut paths: Vec<String> = self
            .fs_paths
            .iter()
            .filter_map(|entry| normalize_path(entry))
            .collect();
        paths.sort();
        for path in paths {
            lines.push(format!("fs={path}"));
        }
        lines.push(format!("clipboard={}", self.clipboard));
        lines.push(format!("shell={}", self.shell));
        lines.join("\n")
    }
}

/// Normalizes a manifest host entry (`api.github.com`, `*.example.com`).
/// Returns `None` for anything that is not a plain host: schemes,
/// ports, paths, whitespace or wildcard misuse are rejected outright
/// (fail-closed: the entry simply never matches).
pub fn normalize_host(entry: &str) -> Option<String> {
    let entry = entry.trim().to_ascii_lowercase();
    if entry.is_empty() || entry.chars().any(char::is_whitespace) {
        return None;
    }
    if entry.contains('/') || entry.contains(':') || entry.contains('@') {
        return None;
    }
    let host = entry.strip_suffix('.').unwrap_or(&entry);
    let bare = host.strip_prefix("*.").unwrap_or(host);
    if bare.is_empty() {
        return None;
    }
    let valid = |host: &str| {
        host.split('.').all(|label| {
            !label.is_empty()
                && label
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
    };
    if host.starts_with("*.") {
        if valid(bare) {
            return Some(format!("*.{bare}"));
        }
        return None;
    }
    if valid(host) {
        return Some(host.to_owned());
    }
    None
}

/// Normalizes a URL (or bare host) for [`CapabilityManifest::allows_net`].
/// Strips scheme, userinfo, path, query and fragment, lowercases, and
/// drops the port. Returns `None` for undecodable input (fail-closed).
///
/// Every real client (WHATWG `url`, browsers, `reqwest`) treats `\` as a
/// path separator for special schemes, so `https://evil.test\@api.github.com/`
/// fetches `evil.test` while a naive authority split would read
/// `api.github.com`. Input carrying any backslash is therefore rejected
/// outright instead of being authorized under a host it will not reach.
fn normalize_host_url(url: &str) -> Option<String> {
    let url = url.trim();
    // Whitespace and control characters never appear in a URL a client
    // would accept; a host containing one is a parser-confusion attempt.
    if url.is_empty()
        || url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return None;
    }
    // Only a syntactically valid scheme is stripped; anything else is
    // treated as part of the input and will fail the host check below.
    let after_scheme = match url.split_once("://") {
        Some((scheme, rest)) => {
            let mut chars = scheme.chars();
            let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
                && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
            if !valid {
                return None;
            }
            rest
        }
        None => url,
    };
    // The authority ends at the first path, query or fragment delimiter
    // (the scheme is already gone, so `/` here is the authority boundary).
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return None;
    }
    // Userinfo is delimited by the *last* `@` — the same split real
    // clients perform (`https://user:pass@api.github.com/` keeps the
    // host, `https://api.github.com@evil.test/` yields `evil.test`).
    let host_port = match authority.rsplit_once('@') {
        Some((_userinfo, rest)) => rest,
        None => authority,
    };
    let host = match host_port.split_once(':') {
        Some((host, _port)) => host,
        None => host_port,
    };
    normalize_host(host)
}

/// Normalizes a scoped filesystem path to `drive:/segments` (lowercase,
/// `/` separators). Returns `None` when the path is empty, relative
/// without scope, or escapes its scope via `..` — all fail-closed.
pub fn normalize_path(path: &str) -> Option<String> {
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    let unified = path.replace('\\', "/");
    // Only absolute spellings are scopes: `/…` or `X:/…`. The drive test
    // works on bytes (never `&unified[..1]`), so a multi-byte first
    // character (`é:/…`, `日本/x`) fails closed instead of panicking on a
    // non-char-boundary slice — both manifests and guest `fs_read` args
    // reach this function.
    let bytes = unified.as_bytes();
    let (prefix_len, rest) = if let Some(rest) = unified.strip_prefix('/') {
        (1usize, rest.to_owned())
    } else if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2] == b'/'
    {
        // Bytes 0..3 are ASCII by the check above, so index 3 is a
        // char boundary and this slice cannot panic.
        (3usize, unified[3..].to_owned())
    } else {
        return None;
    };
    let prefix = unified[..prefix_len].to_ascii_lowercase();
    let mut segments: Vec<String> = Vec::new();
    for segment in rest.split('/') {
        let segment = segment.trim();
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return None;
        }
        segments.push(segment.to_ascii_lowercase());
    }
    if segments.is_empty() && prefix_len == 1 {
        // Bare root `/` carries no scope; nobody can declare it, and
        // nothing can match it — the most fail-closed choice.
        return None;
    }
    let joined = segments.join("/");
    Some(format!("{prefix}{joined}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> CapabilityManifest {
        CapabilityManifest {
            id: "walls".to_owned(),
            version: "1.0.0".to_owned(),
            net_domains: vec!["api.github.com".to_owned(), "*.example.com".to_owned()],
            fs_paths: vec![r"C:\Users\Sam\notes".to_owned()],
            clipboard: false,
            shell: false,
        }
    }

    #[test]
    fn empty_manifest_is_fully_sandboxed() {
        let manifest = CapabilityManifest::default();
        assert!(!manifest.allows_net("api.github.com"));
        assert!(!manifest.allows_fs(r"C:\Users\Sam\notes"));
        assert!(!manifest.allows_clipboard());
        assert!(!manifest.allows_shell());
    }

    #[test]
    fn net_exact_and_case_insensitive() {
        let manifest = manifest();
        assert!(manifest.allows_net("api.github.com"));
        assert!(manifest.allows_net("API.GitHub.COM"));
        assert!(manifest.allows_net("https://api.github.com/repos/x"));
        assert!(!manifest.allows_net("github.com"));
        assert!(!manifest.allows_net("api.github.com.evil.test"));
    }

    #[test]
    fn net_wildcard_matches_one_label_only() {
        let manifest = manifest();
        assert!(manifest.allows_net("a.example.com"));
        assert!(!manifest.allows_net("example.com"));
        assert!(!manifest.allows_net("a.b.example.com"));
        assert!(!manifest.allows_net("example.com.evil.test"));
    }

    #[test]
    fn fs_prefix_and_separator_boundary() {
        let manifest = manifest();
        assert!(manifest.allows_fs(r"C:\Users\Sam\notes"));
        assert!(manifest.allows_fs(r"C:\Users\Sam\notes\daily.md"));
        assert!(manifest.allows_fs("c:/users/sam/notes/deep/x.txt"));
        assert!(!manifest.allows_fs(r"C:\Users\Sam\notes2"));
        assert!(!manifest.allows_fs(r"C:\Users\Sam"));
    }

    #[test]
    fn fs_dotdot_never_escapes_scope() {
        let manifest = manifest();
        assert!(!manifest.allows_fs(r"C:\Users\Sam\notes\..\secret"));
        assert!(!manifest.allows_fs("notes/daily.md"));
    }

    #[test]
    fn invalid_entries_never_match() {
        let mut manifest = manifest();
        manifest.net_domains.push("https://evil.test/x".to_owned());
        manifest.fs_paths.push("relative/path".to_owned());
        assert!(manifest.validate().is_err());
        assert!(!manifest.allows_net("evil.test"));
        assert!(!manifest.allows_fs("relative/path"));
    }

    #[test]
    fn validate_requires_id_and_version() {
        let err = CapabilityManifest::default()
            .validate()
            .expect_err("empty must fail");
        assert!(matches!(err, ManifestError::Missing { .. }));
    }

    #[test]
    fn toml_roundtrip_preserves_capabilities() {
        let source = "id = \"walls\"\nversion = \"1.2.0\"\nnet_domains = [\"API.GitHub.com\", \"api.github.com\"]\nfs_paths = [\"C:\\\\Users\\\\Sam\\\\notes\"]\nclipboard = true\nshell = false\n";
        let manifest = CapabilityManifest::load_toml(source).expect("parse");
        assert_eq!(manifest.id, "walls");
        assert_eq!(manifest.version, "1.2.0");
        assert_eq!(manifest.net_domains, vec!["api.github.com".to_owned()]);
        assert!(manifest.allows_clipboard());
        assert!(!manifest.allows_shell());
        let reloaded =
            CapabilityManifest::load_toml(&manifest.to_toml().expect("serialize")).expect("reload");
        assert_eq!(manifest, reloaded);
    }

    #[test]
    fn json_roundtrip_preserves_capabilities() {
        let manifest = manifest();
        let json = manifest.to_json();
        let reloaded = CapabilityManifest::load_json(&json).expect("reload");
        assert_eq!(manifest.id, reloaded.id);
        assert!(reloaded.allows_net("sub.example.com"));
        assert!(reloaded.allows_fs(r"c:\users\sam\notes\x.md"));
    }

    #[test]
    fn canonical_bytes_are_order_stable() {
        let first = manifest();
        let mut second = manifest();
        second.net_domains.reverse();
        second.fs_paths.reverse();
        assert_eq!(first.canonical_bytes(), second.canonical_bytes());
    }

    #[test]
    fn normalize_helpers_cover_spellings() {
        assert_eq!(
            normalize_host("API.Example.COM"),
            Some("api.example.com".to_owned())
        );
        assert_eq!(normalize_host("https://api.example.com"), None);
        assert_eq!(normalize_path(r"C:\A\B"), Some("c:/a/b".to_owned()));
        assert_eq!(normalize_path("c:/a/./b"), Some("c:/a/b".to_owned()));
        assert_eq!(normalize_path("/home/sam"), Some("/home/sam".to_owned()));
        assert_eq!(normalize_path("a/b"), None);
    }

    #[test]
    fn multi_byte_paths_fail_closed_without_panicking() {
        // Regression (EXT audit F1): `normalize_path` used to slice
        // `unified[..1]`, which panics ("byte index 1 is not a char
        // boundary") on any multi-byte first character. Manifests and
        // guest `fs_read` arguments both reach this function.
        for path in ["é:/x", "é:/notes", "π", "é", "日本/x", "日本:/x"] {
            assert_eq!(normalize_path(path), None, "{path:?} must not panic");
        }
        // A non-ASCII drive letter is not a scope, so nothing matches it.
        let manifest = manifest();
        assert!(!manifest.allows_fs("é:/notes"));
        assert!(!manifest.allows_fs("日本/x"));
        assert!(!manifest.allows_fs(r"\é\x"));
    }

    #[test]
    fn a_manifest_declaring_multi_byte_paths_loads_without_panicking() {
        let source = "id = \"walls\"\nversion = \"1.0.0\"\nfs_paths = [\"é:/notes\", \"日本/x\"]\n";
        let loaded = CapabilityManifest::load_toml(source).expect("parse must not panic");
        assert!(
            loaded.fs_paths.is_empty(),
            "unscoped multi-byte paths are dropped, got: {:?}",
            loaded.fs_paths
        );
        assert!(!loaded.allows_fs("é:/notes/x.md"));
    }

    #[test]
    fn net_authority_parsing_is_client_equivalent() {
        // Regression (EXT audit F19): a backslash is a path separator for
        // every real client, so the declared host must not be read from
        // the part after it.
        let manifest = manifest();
        assert!(!manifest.allows_net(r"https://evil.test\@api.github.com/"));
        assert!(!manifest.allows_net(r"https://api.github.com\@evil.test/"));
        assert!(!manifest.allows_net(r"api.github.com\"));
        // Userinfo keeps the host it is attached to (last `@` wins).
        assert!(manifest.allows_net("https://user:pass@api.github.com/repos"));
        assert!(!manifest.allows_net("https://api.github.com@evil.test/repos"));
        // Empty authorities, control characters and bogus schemes fail closed.
        assert!(!manifest.allows_net("//api.github.com/x"));
        assert!(!manifest.allows_net("https://"));
        assert!(!manifest.allows_net("1bad://api.github.com"));
        assert!(!manifest.allows_net("https://api.github.com\u{0}/x"));
    }
}
