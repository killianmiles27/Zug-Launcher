//! Error type for the BYOK AI subsystem.
//!
//! Display strings never include API key material: messages name only the
//! provider / model / file involved. This is deliberate so an error can be
//! logged, shown in the lab transcript, or attached to a bug report without
//! leaking credentials (AGENTS.md §2.9).
//!
//! Defence in depth: every constructor, `Display`, and `Debug` pass the
//! message through [`redact_secrets`], a pattern-based scrubber for the
//! shapes secrets actually take in error text — `Bearer …` credentials,
//! known key prefixes (`sk-…`, `AIza…`, JWTs, …), `key=value` /
//! `"api_key": "…"` assignments, `--flag value` CLI forms, URL query
//! parameters and userinfo. Provider error messages and `reqwest` errors
//! (which embed the request URL) are the realistic leak sources; the
//! scrubber runs on the way into *and* out of this type so even a
//! directly-constructed variant cannot leak through formatting. It is
//! best-effort by design and deliberately does not try to detect
//! arbitrary high-entropy strings.

use std::fmt;

/// Placeholder substituted for redacted secret material.
const REDACTED: &str = "•••";

/// Identifier segments that mark a name (query parameter, header, env
/// var, JSON field, …) as secret-bearing. Matched per `-`/`_` segment so
/// prose like "author" (one segment) never matches "auth".
const SECRETISH_SEGMENTS: &[&str] = &[
    "key",
    "apikey",
    "token",
    "secret",
    "password",
    "passwd",
    "pass",
    "pwd",
    "auth",
    "authorization",
    "credential",
    "credentials",
    "signature",
    "sig",
    "session",
    "cookie",
    "bearer",
];

/// Whether a name looks secret-bearing (`api_key`, `X-Subscription-Token`,
/// `MY_API_KEY`, `access_token`, …). Used for header redaction and env-map
/// scrubbing as well as [`redact_secrets`].
pub(crate) fn is_secretish_key_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower
        .split(['-', '_'])
        .any(|segment| SECRETISH_SEGMENTS.contains(&segment))
    {
        return true;
    }
    // Separator-free spellings: "apikey", "accessToken" (lowercased),
    // "clientsecret", "password". Substring checks on the squashed name
    // only (never "auth"/"sig"/"pass", which hide in ordinary words).
    let squashed: String = lower.chars().filter(|c| *c != '-' && *c != '_').collect();
    [
        "apikey",
        "accesstoken",
        "refreshtoken",
        "idtoken",
        "clientsecret",
        "password",
        "secret",
        "credential",
        "authorization",
        "signature",
    ]
    .iter()
    .any(|needle| squashed.contains(needle))
}

/// Byte is part of a bare identifier run (`api_key`, `x-goog-api-key`,
/// `--token`, `11434`, …).
fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
}

/// End of a bare (unquoted) secret value starting at `from`: runs until
/// whitespace or a structural delimiter. `/`, `.` and `:` stay inside the
/// value so URLs and JWT tails are consumed whole.
fn bare_value_end(bytes: &[u8], from: usize) -> usize {
    let mut end = from;
    while end < bytes.len() {
        match bytes[end] {
            b' ' | b'\t' | b'\n' | b'\r' | b',' | b';' | b'&' | b'"' | b'\'' | b'<' | b'>'
            | b'(' | b')' | b'[' | b']' | b'{' | b'}' | b'|' => break,
            _ => end += 1,
        }
    }
    end
}

/// Whether an identifier run starts with a known API-key/JWT prefix and
/// is long enough to be one (short lookalikes in prose survive). The run
/// must start at a token boundary so "task-force" never matches `sk-`.
fn starts_with_known_key_prefix(ident: &str) -> bool {
    const DASHED_PREFIXES: &[&str] = &[
        "sk-",
        "sk_",
        "rk-",
        "rk_",
        "pk-",
        "pk_",
        "ghp_",
        "gho_",
        "ghs_",
        "ghu_",
        "ghr_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "xoxr-",
        "xoxs-",
        "hf_",
    ];
    if DASHED_PREFIXES
        .iter()
        .any(|prefix| ident.len() >= prefix.len() + 4 && ident.starts_with(prefix))
    {
        return true;
    }
    // AWS access-key id, Google API key, JWT header segment.
    (ident.starts_with("AKIA") && ident.len() >= 12)
        || (ident.starts_with("AIza") && ident.len() >= 16)
        || (ident.starts_with("eyJ") && ident.len() >= 12)
}

/// If `input[i..]` is an HTTP auth scheme word (`Bearer`/`Basic`,
/// case-insensitive, at a token boundary, followed by whitespace),
/// returns its length.
fn auth_scheme_at(input: &str, i: usize) -> Option<usize> {
    let bytes = input.as_bytes();
    if i > 0 && is_ident_byte(bytes[i - 1]) {
        return None;
    }
    // Byte-wise compare only: `i` may sit on a multi-byte char, where
    // slicing by scheme length would not be a char boundary.
    for scheme in [b"bearer".as_slice(), b"basic".as_slice()] {
        let end = i + scheme.len();
        if bytes.len() >= end
            && bytes[i..end].eq_ignore_ascii_case(scheme)
            && matches!(bytes.get(end), Some(b' ') | Some(b'\t'))
        {
            return Some(scheme.len());
        }
    }
    None
}

/// Shape of a redacted assignment value located by the scanner.
enum Assignment {
    /// `"value"` / `'value'` — the closing quote is re-emitted.
    Quoted(u8),
    /// Bare token up to a delimiter.
    Bare,
}

/// Matches a secret assignment whose key identifier ends at `ident_end`
/// (starting at `ident_start`): `key=value`, `"key": "value"`,
/// `key: value`, and the CLI `--flag value` form. Returns the value
/// range and the index just past the value (past the closing quote for
/// quoted values). A bare space is a separator only for `--flag` keys,
/// so prose like "no key stored" is never mangled.
fn match_assignment(
    input: &str,
    ident_start: usize,
    ident_end: usize,
) -> Option<(usize, Assignment, usize)> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut rest = ident_end;
    // Optional closing quote of a JSON-ish key (`"api_key": …`).
    if rest < len && (bytes[rest] == b'"' || bytes[rest] == b'\'') {
        rest += 1;
    }
    let mut sep = rest;
    while sep < len && (bytes[sep] == b' ' || bytes[sep] == b'\t') {
        sep += 1;
    }
    let is_flag = input[ident_start..ident_end].starts_with("--");
    let value_start = if sep < len && (bytes[sep] == b'=' || bytes[sep] == b':') {
        let mut value = sep + 1;
        while value < len && (bytes[value] == b' ' || bytes[value] == b'\t') {
            value += 1;
        }
        value
    } else if is_flag && sep > ident_end {
        sep
    } else {
        return None;
    };
    if value_start >= len {
        return None;
    }
    if bytes[value_start] == b'"' || bytes[value_start] == b'\'' {
        let quote = bytes[value_start];
        let mut end = value_start + 1;
        while end < len && bytes[end] != quote {
            end += 1;
        }
        if end == value_start + 1 {
            return None; // empty value: nothing to hide
        }
        let after = if end < len { end + 1 } else { end };
        return Some((value_start, Assignment::Quoted(quote), after));
    }
    let mut end = bare_value_end(bytes, value_start);
    if end == value_start {
        return None;
    }
    // `Authorization: Bearer <token>`: the token follows the scheme word.
    let first = &input[value_start..end];
    if first.eq_ignore_ascii_case("bearer") || first.eq_ignore_ascii_case("basic") {
        let mut token = end;
        while token < len && (bytes[token] == b' ' || bytes[token] == b'\t') {
            token += 1;
        }
        if token > end {
            let token_end = bare_value_end(bytes, token);
            if token_end > token {
                end = token_end;
            }
        }
    }
    Some((value_start, Assignment::Bare, end))
}

/// Scrubs secret-shaped material from free text (error messages, provider
/// error details, log-bound strings). See the module docs for the shapes
/// covered. Idempotent, and ordinary prose is left untouched.
pub(crate) fn redact_secrets(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;
    while i < len {
        // URL userinfo: `scheme://user:pass@host` — the whole userinfo
        // block goes, the host onward is scanned normally.
        if input[i..].starts_with("://") {
            out.push_str("://");
            i += 3;
            let mut authority_end = i;
            while authority_end < len {
                match bytes[authority_end] {
                    b'/' | b'?' | b'#' | b' ' | b'\t' | b'\n' | b'"' | b'\'' | b')' | b']'
                    | b'}' | b'>' | b',' | b'|' => break,
                    _ => authority_end += 1,
                }
            }
            if let Some(at) = input[i..authority_end].rfind('@') {
                out.push_str(REDACTED);
                out.push('@');
                i += at + 1;
            }
            continue;
        }
        // `Bearer <token>` / `Basic <token>` anywhere in the text.
        if let Some(scheme_len) = auth_scheme_at(input, i) {
            let mut value = i + scheme_len;
            while value < len && (bytes[value] == b' ' || bytes[value] == b'\t') {
                value += 1;
            }
            let value_end = bare_value_end(bytes, value);
            if value_end > value && &input[value..value_end] != REDACTED {
                out.push_str(&input[i..value]);
                out.push_str(REDACTED);
                i = value_end;
                continue;
            }
        }
        if is_ident_byte(bytes[i]) {
            let start = i;
            let mut end = i;
            while end < len && is_ident_byte(bytes[end]) {
                end += 1;
            }
            let ident = &input[start..end];
            // Known key prefixes (`sk-…`, JWT tails joined by `.`).
            if (start == 0 || !is_ident_byte(bytes[start - 1]))
                && starts_with_known_key_prefix(ident)
            {
                let mut tail = end;
                while tail < len
                    && bytes[tail] == b'.'
                    && tail + 1 < len
                    && is_ident_byte(bytes[tail + 1])
                {
                    tail += 1;
                    while tail < len && is_ident_byte(bytes[tail]) {
                        tail += 1;
                    }
                }
                out.push_str(REDACTED);
                i = tail;
                continue;
            }
            // Secret-bearing assignments: `key=value`, `"key": "v"`, `--key v`.
            if is_secretish_key_name(ident) {
                if let Some((value_start, shape, after)) = match_assignment(input, start, end) {
                    out.push_str(&input[start..value_start]);
                    out.push_str(REDACTED);
                    if let Assignment::Quoted(quote) = shape {
                        out.push(quote as char);
                    }
                    i = after;
                    continue;
                }
            }
            out.push_str(ident);
            i = end;
            continue;
        }
        // Ordinary character (UTF-8 safe: copy the whole char).
        let ch_len = input[i..].chars().next().map_or(1, |c| c.len_utf8());
        out.push_str(&input[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// Failure from secrets, providers, transport, config, or model listing.
///
/// `Debug` and `Display` redact the message (see [`redact_secrets`]), so
/// an `AiError` can be logged or formatted however it was constructed.
#[derive(Clone, PartialEq, Eq)]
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
        Self::Secret(redact_secrets(&message.into()))
    }

    /// Credential-manager-unsupported error.
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::Unsupported(redact_secrets(&message.into()))
    }

    /// Network error.
    pub fn network(message: impl Into<String>) -> Self {
        Self::Network(redact_secrets(&message.into()))
    }

    /// Response-parse error.
    pub fn parse(message: impl Into<String>) -> Self {
        Self::Parse(redact_secrets(&message.into()))
    }

    /// Config error.
    pub fn config(message: impl Into<String>) -> Self {
        Self::Config(redact_secrets(&message.into()))
    }

    /// Dry-run blocked a live call.
    pub fn offline(message: impl Into<String>) -> Self {
        Self::Offline(redact_secrets(&message.into()))
    }

    /// Missing key / model.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::NotFound(redact_secrets(&message.into()))
    }

    fn message(&self) -> &str {
        match self {
            Self::Secret(message)
            | Self::Unsupported(message)
            | Self::Network(message)
            | Self::Parse(message)
            | Self::Config(message)
            | Self::Offline(message)
            | Self::NotFound(message) => message,
        }
    }
}

impl fmt::Display for AiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Redact on the way out too: directly-constructed variants (the
        // enum is public) must not leak through formatting either.
        let message = redact_secrets(self.message());
        match self {
            Self::Secret(_) => write!(f, "secret store: {message}"),
            Self::Unsupported(_) => write!(f, "unsupported: {message}"),
            Self::Network(_) => write!(f, "network: {message}"),
            Self::Parse(_) => write!(f, "parse: {message}"),
            Self::Config(_) => write!(f, "config: {message}"),
            Self::Offline(_) => write!(f, "offline (dry-run/lab): {message}"),
            Self::NotFound(_) => write!(f, "not found: {message}"),
        }
    }
}

impl fmt::Debug for AiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = redact_secrets(self.message());
        match self {
            Self::Secret(_) => f.debug_tuple("Secret").field(&message).finish(),
            Self::Unsupported(_) => f.debug_tuple("Unsupported").field(&message).finish(),
            Self::Network(_) => f.debug_tuple("Network").field(&message).finish(),
            Self::Parse(_) => f.debug_tuple("Parse").field(&message).finish(),
            Self::Config(_) => f.debug_tuple("Config").field(&message).finish(),
            Self::Offline(_) => f.debug_tuple("Offline").field(&message).finish(),
            Self::NotFound(_) => f.debug_tuple("NotFound").field(&message).finish(),
        }
    }
}

impl std::error::Error for AiError {}

impl From<serde_json::Error> for AiError {
    fn from(err: serde_json::Error) -> Self {
        Self::parse(err.to_string())
    }
}

impl From<serde_yaml::Error> for AiError {
    fn from(err: serde_yaml::Error) -> Self {
        Self::config(err.to_string())
    }
}

impl From<toml::de::Error> for AiError {
    fn from(err: toml::de::Error) -> Self {
        Self::config(err.to_string())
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

    #[test]
    fn redact_strips_auth_schemes_and_header_dump_values() {
        let out = redact_secrets(
            "POST failed with Authorization: Bearer abc123secret and basic dXNlcjpwYXNz",
        );
        assert!(!out.contains("abc123secret"), "{out}");
        assert!(!out.contains("dXNlcjpwYXNz"), "{out}");
        assert!(out.contains("Authorization: •••"), "{out}");
        // Header-shaped dumps and bare assignments.
        assert!(!redact_secrets("x-api-key: abc123secret").contains("abc123secret"));
        assert!(!redact_secrets("X-Subscription-Token: brave-secret-1").contains("brave-secret-1"));
        assert!(!redact_secrets("password=hunter2extra").contains("hunter2extra"));
    }

    #[test]
    fn redact_strips_known_key_prefixes_at_token_boundaries() {
        for sample in [
            "invalid key sk-live-1234567890 rejected",
            "key sk-ant-api03-secretsecret",
            "AIzaSyD12345678901234567890123456789012",
            "AKIAIOSFODNN7EXAMPLE",
            "token eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.signaturepart",
        ] {
            let out = redact_secrets(sample);
            assert!(out.contains(REDACTED), "{sample} -> {out}");
            assert!(!out.contains("1234567890"), "{out}");
        }
        // Prefix lookalikes inside ordinary words survive.
        assert_eq!(
            redact_secrets("task-force skilled author"),
            "task-force skilled author"
        );
    }

    #[test]
    fn redact_strips_assignments_queries_and_cli_flags() {
        let cases = [
            "https://api.example.com/v1?key=querysecret&ok=1",
            "url (https://h/v1/chat?api_key=qsecret&temperature=0.7)",
            r#"{"access_token":"jsonsecret","token_type":"bearer"}"#,
            "api_key = \"tomlsecret\" trailing",
            "--api-key cli-secret-value",
            "--token=flagsecret",
            "https://h/x?X-Amz-Signature=sigsecretvalue&X-Amz-Expires=300",
        ];
        for sample in cases {
            let out = redact_secrets(sample);
            for needle in [
                "querysecret",
                "qsecret",
                "jsonsecret",
                "tomlsecret",
                "cli-secret-value",
                "flagsecret",
                "sigsecretvalue",
            ] {
                assert!(!out.contains(needle), "{sample} -> {out}");
            }
        }
        // Non-secret neighbours survive.
        let out = redact_secrets("https://h/v1?temperature=0.7&model=gpt");
        assert!(out.contains("temperature=0.7"), "{out}");
        assert!(out.contains("model=gpt"), "{out}");
    }

    #[test]
    fn redact_strips_url_userinfo_only() {
        let out = redact_secrets("GET https://user:p4ssw0rd@api.example.com/v1 failed");
        assert!(!out.contains("p4ssw0rd"), "{out}");
        assert!(!out.contains("user"), "{out}");
        assert!(out.contains("api.example.com/v1"), "{out}");
        // URLs without userinfo pass through untouched (path included).
        assert_eq!(
            redact_secrets("https://api.openai.com/v1/chat/completions"),
            "https://api.openai.com/v1/chat/completions"
        );
    }

    #[test]
    fn redact_leaves_ordinary_error_prose_alone() {
        for sample in [
            "no key stored (settings → AI → search)",
            "key must be a string at line 1 column 44",
            "mock transport: no canned body queued",
            "stream stalled: no data for 60000 ms",
            "target=ZugLauncher/ai/openai blob_len=42",
            "expected value at line 1 column 2",
            "no {} search key stored",
        ] {
            assert_eq!(redact_secrets(sample), sample, "prose must survive");
        }
    }

    #[test]
    fn redact_is_idempotent() {
        let sample = "Authorization: Bearer abc123secret?key=qsecret sk-live-1234567890";
        let once = redact_secrets(sample);
        assert_eq!(redact_secrets(&once), once);
    }

    #[test]
    fn error_constructors_redact_secret_shapes() {
        let err = AiError::network("POST https://h/v1?key=ctorsecret failed: Bearer ctorsecret");
        let shown = err.to_string();
        assert!(!shown.contains("ctorsecret"), "{shown}");
        assert!(!format!("{err:?}").contains("ctorsecret"));
        assert!(shown.starts_with("network:"));
    }

    #[test]
    fn error_direct_variant_construction_still_redacts_on_format() {
        // The enum is public, so callers *can* build variants directly;
        // formatting must still not leak.
        let err = AiError::Network("failed for url (https://h/v1?key=variantsecret)".into());
        assert!(!err.to_string().contains("variantsecret"), "{}", err);
        assert!(!format!("{err:?}").contains("variantsecret"), "{err:?}");
        let err = AiError::Parse("bad token sk-directvariantvalue".into());
        assert!(!err.to_string().contains("sk-directvariantvalue"), "{err}");
    }
}
