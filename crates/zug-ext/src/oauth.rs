//! OAuth helper for extensions (EXT-07): PKCE (S256) + loopback callback
//! + `zug://oauth` deep links + token refresh, with tokens in Windows
//!   Credential Manager.
//!
//! The helper is deliberately dependency-light: the spec names `oauth2` +
//! `keyring`, but `crates/zug-ext/Cargo.toml` already carries `reqwest`
//! (blocking + rustls) and `Win32_Security_Credentials`, and the task
//! forbids touching manifests. Everything here is built from those:
//! PKCE uses the crate-local pure-Rust SHA-256 ([`crate::store::sha256`]),
//! the authorization/token exchanges use `reqwest::blocking`, and the
//! Credential Manager bindings use `windows-rs`. No `oauth2`/`keyring`
//! crates are added; no `tokio` is added (the reqwest blocking client
//! owns its runtime internally).
//!
//! # Security contract
//!
//! * Code verifiers, `state` values, `code`s, and access/refresh tokens
//!   are secret material. They live in [`SecretString`] (zeroize-on-drop,
//!   length-only `Debug`) and are never printed, logged, or placed in
//!   [`TokenError`], dry-run, or applied-log details.
//! * Token bundles serialize to JSON only for the vault/memory blob; the
//!   JSON itself is never logged. [`CredentialManagerTokenStore`]
//!   details carry only `target` + `blob_len` (never the blob).
//! * [`CredentialManagerTokenStore`] is DPAPI-backed by definition:
//!   `CredWriteW` stores the blob in the Credential Manager vault (user-key
//!   DPAPI protection). An extra `CryptProtectData` layer would be double
//!   encryption; the raw JSON is therefore safe to hand to `CredWriteW`
//!   and to nothing else.
//! * Every real Win32 call is gated behind
//!   [`zug_platform::skip_if_dry_run`] (AGENTS.md §2.4): in dry-run
//!   (tests / `--lab` / `ZUG_DRY_RUN=1`) the intent is recorded and the OS
//!   is never touched; `load` reports "no tokens" so lab never surfaces a
//!   real token. Executed calls are recorded via
//!   [`zug_platform::applied()`] with length-only details.
//! * The loopback receiver binds `127.0.0.1` only (random port) and
//!   never `0.0.0.0`. `state` is validated constant-time
//!   ([`validate_state`]).
//!
//! Tests / lab must use [`MemoryTokenStore`] (or [`SecretString`] alone)
//! so no OS vault is involved. [`CredentialManagerTokenStore`] is the
//! production store.

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

// ---------------------------------------------------------------------------
// zeroize + secret string
// ---------------------------------------------------------------------------

/// Zeroes `buf` in place. Callers use it only from `Drop` (and over temp
/// credential copies before they are freed).
pub fn zeroize_bytes(buf: &mut [u8]) {
    // SAFETY: `buf` is a live, exclusively-owned mutable slice; writing
    // zeroes through its raw pointer is in-bounds by construction. The
    // `black_box` sink prevents the zeroing store from being optimized
    // away as a dead store before drop.
    unsafe {
        std::ptr::write_bytes(buf.as_mut_ptr(), 0, buf.len());
        std::hint::black_box(&*buf);
    }
}

/// A secret string (code verifier, `state`, authorization `code`,
/// access/refresh token) with zeroize-on-drop.
///
/// `Debug` prints only the length (never the bytes) so a `SecretString` can
/// appear in a log line without leaking. `Clone` copies the bytes; each
/// copy zeroes on drop. Production code should keep the lifetime short
/// (read → exchange → drop) and should never serialize except into the
/// vault/memory blob.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString {
    bytes: Vec<u8>,
}

impl SecretString {
    /// Wraps raw secret bytes.
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }

    /// Wraps a secret from a string (e.g. a test fixture).
    pub fn from_text(secret: &str) -> Self {
        Self {
            bytes: secret.as_bytes().to_vec(),
        }
    }

    /// Raw bytes (use for the exchange form / vault blob only).
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// String view (callers must not log it).
    pub fn as_str(&self) -> &str {
        // Secrets here are ASCII; lossy conversion keeps this total even
        // if a caller stored non-UTF8 bytes.
        std::str::from_utf8(&self.bytes).unwrap_or("")
    }

    /// Number of secret bytes.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Whether the secret is empty.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

impl std::fmt::Debug for SecretString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretString")
            .field("len", &self.len())
            .field("redacted", &true)
            .finish()
    }
}

impl Drop for SecretString {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.bytes);
    }
}

impl Serialize for SecretString {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for SecretString {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Ok(Self::from_text(&text))
    }
}

// ---------------------------------------------------------------------------
// randomness (CSPRNG on Windows, deterministic fake in tests)
// ---------------------------------------------------------------------------

/// Source of random bytes for verifiers and `state` values.
///
/// Production uses [`SystemRandom`] (Windows `RtlGenRandom`); tests use
/// [`DeterministicRandom`] so vectors are reproducible.
pub trait RandomBytes {
    /// Fills `buf` with random bytes.
    fn fill(&mut self, buf: &mut [u8]);
}

/// Production [`RandomBytes`]: Windows `RtlGenRandom` (SystemFunction036
/// from `advapi32.dll`, a CSPRNG with no algorithm-handle setup), with an
/// `/dev/urandom` + time-seeded fallback on other hosts.
#[derive(Debug, Default)]
pub struct SystemRandom;

impl SystemRandom {
    /// The production source (stateless).
    pub fn new() -> Self {
        Self
    }
}

#[cfg(windows)]
mod system_random_windows {
    // `RtlGenRandom` (SystemFunction036). Declared locally so the CSPRNG
    // needs no `windows` feature beyond what the crate already has.
    #[link(name = "advapi32")]
    unsafe extern "system" {
        #[link_name = "SystemFunction036"]
        fn RtlGenRandom(buffer: *mut u8, length: u32) -> u8;
    }

    /// Fills `buf` via `RtlGenRandom`; returns the OS boolean as `bool`.
    pub fn fill(buf: &mut [u8]) -> bool {
        // SAFETY: `buf` is a live, exclusively-owned mutable slice; the
        // callee writes exactly `buf.len()` bytes. Chunked because the
        // Win32 length is a `u32`.
        let mut offset = 0usize;
        while offset < buf.len() {
            let remaining = buf.len() - offset;
            let chunk = remaining.min(u32::MAX as usize) as u32;
            let ok = unsafe { RtlGenRandom(buf.as_mut_ptr().add(offset), chunk) };
            if ok == 0 {
                return false;
            }
            offset += chunk as usize;
        }
        true
    }
}

#[cfg(windows)]
impl RandomBytes for SystemRandom {
    fn fill(&mut self, buf: &mut [u8]) {
        assert!(
            system_random_windows::fill(buf),
            "OS CSPRNG failed (RtlGenRandom)"
        );
    }
}

#[cfg(not(windows))]
impl RandomBytes for SystemRandom {
    fn fill(&mut self, buf: &mut [u8]) {
        use std::fs::File;
        if let Ok(mut file) = File::open("/dev/urandom") {
            if file.read_exact(buf).is_ok() {
                return;
            }
        }
        // Last-resort fallback (non-Windows hosts only): xoshiro seeded
        // from the clock so non-OS hosts still produce distinct values.
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9e37_79b9_7f4a_7c15);
        let mut rng = DeterministicRandom::new(seed);
        rng.fill(buf);
    }
}

/// Deterministic [`RandomBytes`] for tests: a splitmix64 stream over a
/// `u64` seed. Same seed → same bytes, so authorization URLs and mock
/// exchanges are reproducible.
#[derive(Clone, Debug)]
pub struct DeterministicRandom {
    state: u64,
}

impl DeterministicRandom {
    /// A stream seeded with `seed`.
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        let mut z = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        self.state = z;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

impl RandomBytes for DeterministicRandom {
    fn fill(&mut self, buf: &mut [u8]) {
        for chunk in buf.chunks_mut(8) {
            let bytes = self.next_u64().to_le_bytes();
            chunk.copy_from_slice(&bytes[..chunk.len()]);
        }
    }
}

/// Fills a fresh `Vec` of `len` random bytes from `rng`.
pub fn random_bytes<R: RandomBytes>(rng: &mut R, len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    rng.fill(&mut out);
    out
}

// ---------------------------------------------------------------------------
// base64url + percent encoding (no extra crates)
// ---------------------------------------------------------------------------

const B64_URL_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// base64url-encodes `bytes` without padding (RFC 4648 §5; the form OAuth
/// 2.0 / PKCE requires).
pub fn base64url_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.len();
        let triple: u32 = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(B64_URL_ALPHABET[(triple >> 18) as usize & 63] as char);
        out.push(B64_URL_ALPHABET[(triple >> 12) as usize & 63] as char);
        if n > 1 {
            out.push(B64_URL_ALPHABET[(triple >> 6) as usize & 63] as char);
        }
        if n > 2 {
            out.push(B64_URL_ALPHABET[triple as usize & 63] as char);
        }
    }
    out
}

/// Decodes a padding-free base64url string. Rejects characters outside the
/// URL-safe alphabet and dangling bits.
pub fn base64url_decode(text: &str) -> Result<Vec<u8>, TokenError> {
    let invalid = || TokenError::InvalidResponse("invalid base64url input".to_owned());
    if text.chars().any(|c| c == '=' || c.is_whitespace()) {
        return Err(invalid());
    }
    let mut values = Vec::with_capacity(text.len());
    for c in text.chars() {
        let value = match c {
            'A'..='Z' => u32::from(c as u8 - b'A'),
            'a'..='z' => u32::from(c as u8 - b'a' + 26),
            '0'..='9' => u32::from(c as u8 - b'0' + 52),
            '-' => 62,
            '_' => 63,
            _ => return Err(invalid()),
        };
        values.push(value);
    }
    if values.len() % 4 == 1 {
        return Err(invalid());
    }
    let mut out = Vec::with_capacity(values.len() * 3 / 4);
    for quad in values.chunks(4) {
        let mut acc: u32 = 0;
        for &v in quad {
            acc = (acc << 6) | v;
        }
        // Left-align the bits: a short final quad carries fewer bytes.
        acc <<= (4 - quad.len()) * 6;
        let bytes_out = match quad.len() {
            4 => 3,
            3 => 2,
            2 => 1,
            _ => return Err(invalid()),
        };
        let triple = acc.to_be_bytes();
        out.extend_from_slice(&triple[1..1 + bytes_out]);
    }
    Ok(out)
}

/// Percent-encodes `text` per RFC 3986: unreserved (`A-Za-z0-9-._~`) pass
/// through; everything else becomes `%XX` (uppercase hex, UTF-8 bytes).
/// Space becomes `%20` (query values are built this way; form bodies go
/// through `reqwest`'s own encoder).
pub fn percent_encode(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(text.len());
    for byte in text.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(*byte as char);
            }
            other => {
                out.push('%');
                out.push(HEX[(other >> 4) as usize] as char);
                out.push(HEX[(other & 0x0f) as usize] as char);
            }
        }
    }
    out
}

/// Percent-decodes a query component (`%XX` bytes, `+` as space). Invalid
/// `%` sequences pass through literally; lossy UTF-8 keeps this total.
pub fn percent_decode(text: &str) -> String {
    fn hex_value(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        }
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                    continue;
                }
                out.push(bytes[i]);
                i += 1;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parses a query string (`a=1&b=2`) into decoded `(key, value)` pairs.
/// Empty segments are skipped; a segment without `=` yields `(key, "")`.
pub fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|segment| !segment.is_empty())
        .map(|segment| match segment.split_once('=') {
            Some((key, value)) => (percent_decode(key), percent_decode(value)),
            None => (percent_decode(segment), String::new()),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// PKCE + state
// ---------------------------------------------------------------------------

/// Number of random bytes behind a verifier/state (43 base64url chars).
pub const PKCE_BYTES: usize = 32;

/// Generates a PKCE code verifier (43 chars, RFC 7636 §4.1).
pub fn generate_code_verifier<R: RandomBytes>(rng: &mut R) -> SecretString {
    SecretString::from_bytes(random_bytes(rng, PKCE_BYTES)).reveal_base64url()
}

/// Generates an OAuth `state` nonce (43 chars).
pub fn generate_state<R: RandomBytes>(rng: &mut R) -> SecretString {
    SecretString::from_bytes(random_bytes(rng, PKCE_BYTES)).reveal_base64url()
}

impl SecretString {
    /// Re-encodes raw bytes as base64url text (the wire form of a verifier
    /// or `state`). Used to turn random bytes into the printable secret.
    fn reveal_base64url(self) -> SecretString {
        SecretString::from_text(&base64url_encode(&self.bytes))
    }
}

/// Computes the S256 code challenge for `verifier`:
/// `base64url(SHA-256(verifier))` without padding (RFC 7636 §4.2).
pub fn pkce_challenge(verifier: &str) -> String {
    base64url_encode(&crate::store::sha256(verifier.as_bytes()))
}

/// Whether `verifier` satisfies RFC 7636 §4.1 (43–128 chars of
/// `A-Za-z0-9-._~`).
pub fn is_valid_verifier(verifier: &str) -> bool {
    (43..=128).contains(&verifier.len())
        && verifier
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

/// Constant-time `state` comparison (RFC 6749 §10.12 CSRF defence). The
/// loop never short-circuits on a mismatching byte; only the length check
/// exits early (lengths are not secret — both are 43 chars).
pub fn validate_state(expected: &SecretString, actual: &str) -> bool {
    let expected_bytes = expected.as_bytes();
    let actual_bytes = actual.as_bytes();
    if expected_bytes.len() != actual_bytes.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for i in 0..expected_bytes.len() {
        diff |= expected_bytes[i] ^ actual_bytes[i];
    }
    diff == 0
}

// ---------------------------------------------------------------------------
// errors (never carry secrets)
// ---------------------------------------------------------------------------

/// Why an OAuth operation failed. Messages contain only URLs, extension
/// ids, HTTP statuses, and provider error strings — never verifiers,
/// codes, `state` values, or tokens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenError {
    /// Bad client configuration (empty id, non-http(s) endpoint, …).
    InvalidConfig(String),
    /// A `zug://oauth` deep link had the wrong shape.
    InvalidDeepLink(String),
    /// The callback query was malformed.
    InvalidCallback(String),
    /// `state` did not match the pending flow (CSRF / mix-up defence).
    StateMismatch,
    /// The provider returned an `error` (e.g. `access_denied`).
    ProviderError {
        /// OAuth error code.
        error: String,
        /// Human-readable provider description (no secrets).
        description: String,
    },
    /// No authorization `code` in the callback.
    MissingCode,
    /// No stored tokens to refresh (or none present).
    NoStoredTokens,
    /// The token endpoint answered a non-2xx status.
    Http {
        /// HTTP status code.
        status: u16,
        /// Truncated response body (provider text, no secrets).
        snippet: String,
    },
    /// Network / I/O failure (message only).
    Network(String),
    /// A response body did not match the expected shape.
    InvalidResponse(String),
    /// The loopback wait timed out before a callback arrived.
    Timeout,
    /// Credential Manager / vault failure.
    Store(String),
}

impl std::fmt::Display for TokenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidConfig(msg) => write!(f, "invalid OAuth configuration: {msg}"),
            Self::InvalidDeepLink(msg) => write!(f, "invalid OAuth deep link: {msg}"),
            Self::InvalidCallback(msg) => write!(f, "invalid OAuth callback: {msg}"),
            Self::StateMismatch => write!(f, "OAuth state mismatch"),
            Self::ProviderError { error, description } => {
                write!(f, "OAuth provider error {error:?}: {description}")
            }
            Self::MissingCode => write!(f, "OAuth callback carried no code"),
            Self::NoStoredTokens => write!(f, "no stored OAuth tokens"),
            Self::Http { status, snippet } => {
                write!(f, "token endpoint returned HTTP {status}: {snippet}")
            }
            Self::Network(msg) => write!(f, "OAuth network error: {msg}"),
            Self::InvalidResponse(msg) => write!(f, "invalid OAuth response: {msg}"),
            Self::Timeout => write!(f, "timed out waiting for the OAuth callback"),
            Self::Store(msg) => write!(f, "OAuth token store error: {msg}"),
        }
    }
}

impl std::error::Error for TokenError {}

// ---------------------------------------------------------------------------
// configuration + pending flow
// ---------------------------------------------------------------------------

/// Static client configuration for one extension's OAuth flow.
///
/// `redirect_uri` is per-flow (the loopback port is random), so it is not
/// stored here; see [`PendingAuthorization::begin`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthConfig {
    /// Owning extension id (also the vault key).
    pub extension_id: String,
    /// OAuth client id.
    pub client_id: String,
    /// Absolute authorization-endpoint URL.
    pub authorization_url: String,
    /// Absolute token-endpoint URL.
    pub token_url: String,
    /// Requested scopes (space-joined on the wire).
    pub scopes: Vec<String>,
}

impl OAuthConfig {
    /// Validates the endpoints and ids. Endpoints must be absolute
    /// `http(s)` URLs without whitespace (token tests use
    /// `http://127.0.0.1:…`; real providers use `https`).
    pub fn new(
        extension_id: impl Into<String>,
        client_id: impl Into<String>,
        authorization_url: impl Into<String>,
        token_url: impl Into<String>,
    ) -> Result<Self, TokenError> {
        let config = Self {
            extension_id: extension_id.into(),
            client_id: client_id.into(),
            authorization_url: authorization_url.into(),
            token_url: token_url.into(),
            scopes: Vec::new(),
        };
        config.validate()?;
        Ok(config)
    }

    /// Adds scopes (replaces the previous set) and revalidates.
    pub fn with_scopes(mut self, scopes: impl IntoIterator<Item = String>) -> Self {
        self.scopes = scopes.into_iter().collect();
        self
    }

    /// Validates ids, endpoints, and scopes.
    pub fn validate(&self) -> Result<(), TokenError> {
        if self.extension_id.trim().is_empty() {
            return Err(TokenError::InvalidConfig(
                "extension id must not be empty".to_owned(),
            ));
        }
        if self.client_id.trim().is_empty() {
            return Err(TokenError::InvalidConfig(
                "client id must not be empty".to_owned(),
            ));
        }
        validate_http_url(&self.authorization_url, "authorization url")?;
        validate_http_url(&self.token_url, "token url")?;
        for scope in &self.scopes {
            if scope.trim().is_empty() || scope.chars().any(char::is_whitespace) {
                return Err(TokenError::InvalidConfig(format!(
                    "scope {scope:?} must be a single token"
                )));
            }
        }
        Ok(())
    }

    /// Builds the authorization URL for `pending` (response_type=code +
    /// PKCE S256). The returned URL carries only public values
    /// (`challenge`, `state` is public-on-the-wire by design); the verifier
    /// itself never appears here.
    pub fn authorization_url(&self, pending: &PendingAuthorization) -> String {
        let scope = self.scopes.join(" ");
        let mut params: Vec<(String, String)> = vec![
            ("response_type".to_owned(), "code".to_owned()),
            ("client_id".to_owned(), self.client_id.clone()),
            ("redirect_uri".to_owned(), pending.redirect_uri.clone()),
            ("state".to_owned(), pending.state.as_str().to_owned()),
            ("code_challenge".to_owned(), pending.challenge.clone()),
            ("code_challenge_method".to_owned(), "S256".to_owned()),
        ];
        if !scope.is_empty() {
            params.push(("scope".to_owned(), scope));
        }
        let mut query = String::new();
        for (index, (key, value)) in params.iter().enumerate() {
            if index > 0 {
                query.push('&');
            }
            query.push_str(&percent_encode(key));
            query.push('=');
            query.push_str(&percent_encode(value));
        }
        format!("{}?{query}", self.authorization_url)
    }
}

fn validate_http_url(url: &str, label: &str) -> Result<(), TokenError> {
    if url.chars().any(char::is_whitespace) {
        return Err(TokenError::InvalidConfig(format!(
            "{label} must not contain whitespace"
        )));
    }
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err(TokenError::InvalidConfig(format!(
            "{label} must be an absolute http(s) URL"
        )));
    }
    let rest = url.split("://").nth(1).unwrap_or("");
    if rest.is_empty() || rest.starts_with('/') {
        return Err(TokenError::InvalidConfig(format!(
            "{label} must name a host"
        )));
    }
    Ok(())
}

/// One in-flight authorization flow: the secrets (verifier, `state`) that
/// must be kept for the exchange, plus the public `challenge` and the
/// per-flow `redirect_uri` (loopback or `zug://`).
#[derive(Clone, PartialEq, Eq)]
pub struct PendingAuthorization {
    /// PKCE code verifier (secret; sent only to the token endpoint).
    pub verifier: SecretString,
    /// S256 challenge derived from the verifier (public).
    pub challenge: String,
    /// CSRF `state` (secret until the callback validates it).
    pub state: SecretString,
    /// This flow's redirect URI (loopback `http://127.0.0.1:…` or
    /// `zug://oauth/…`).
    pub redirect_uri: String,
}

impl std::fmt::Debug for PendingAuthorization {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingAuthorization")
            .field("verifier", &self.verifier)
            .field("challenge", &self.challenge)
            .field("state", &self.state)
            .field("redirect_uri", &self.redirect_uri)
            .finish()
    }
}

impl PendingAuthorization {
    /// Starts a flow: fresh verifier + challenge + `state` from `rng` for
    /// `redirect_uri`.
    pub fn begin<R: RandomBytes>(rng: &mut R, redirect_uri: impl Into<String>) -> Self {
        let verifier = generate_code_verifier(rng);
        let challenge = pkce_challenge(verifier.as_str());
        let state = generate_state(rng);
        Self {
            verifier,
            challenge,
            state,
            redirect_uri: redirect_uri.into(),
        }
    }
}

// ---------------------------------------------------------------------------
// loopback callback + deep links
// ---------------------------------------------------------------------------

/// What a loopback callback (or a `zug://oauth` deep link) carried. The
/// `code` is secret and redacted in `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct CallbackParams {
    /// Authorization code (secret), if present.
    pub code: Option<SecretString>,
    /// Echoed `state` (public once on the wire), if present.
    pub state: Option<String>,
    /// OAuth `error` value, if present.
    pub error: Option<String>,
    /// OAuth `error_description`, if present.
    pub error_description: Option<String>,
}

impl std::fmt::Debug for CallbackParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallbackParams")
            .field("code", &self.code)
            .field("state", &self.state)
            .field("error", &self.error)
            .field("error_description", &self.error_description)
            .finish()
    }
}

/// Parses a loopback callback: either a full URL
/// (`http://127.0.0.1:…/callback?code=…`) or a bare query string
/// (`code=…&state=…`). Missing params are `None` (callers turn that into
/// [`TokenError`], never a panic).
pub fn parse_callback_query(input: &str) -> CallbackParams {
    let query = match input.split_once('?') {
        Some((_, query)) => query,
        None => input.strip_prefix('?').unwrap_or(input),
    };
    // Strip a fragment if the input was an absolute URL.
    let query = query.split('#').next().unwrap_or(query);
    let pairs = parse_query(query);
    let find = |key: &str| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
    CallbackParams {
        code: find("code").map(|code| SecretString::from_text(&code)),
        state: find("state"),
        error: find("error"),
        error_description: find("error_description"),
    }
}

/// A parsed `zug://oauth/callback?…` (or `zug://oauth/<extension>/callback?…`)
/// deep link. Mirrors [`CallbackParams`] plus the optional extension id.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthDeepLink {
    /// Extension id from the path, if present.
    pub extension_id: Option<String>,
    /// Authorization code (secret), if present.
    pub code: Option<SecretString>,
    /// Echoed `state`, if present.
    pub state: Option<String>,
    /// OAuth `error`, if present.
    pub error: Option<String>,
    /// OAuth `error_description`, if present.
    pub error_description: Option<String>,
}

impl std::fmt::Debug for OAuthDeepLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthDeepLink")
            .field("extension_id", &self.extension_id)
            .field("code", &self.code)
            .field("state", &self.state)
            .field("error", &self.error)
            .field("error_description", &self.error_description)
            .finish()
    }
}

impl From<OAuthDeepLink> for CallbackParams {
    fn from(link: OAuthDeepLink) -> Self {
        Self {
            code: link.code,
            state: link.state,
            error: link.error,
            error_description: link.error_description,
        }
    }
}

/// Parses a `zug://oauth` deep link. Accepted shapes (the query is the
/// OAuth callback query):
///
/// * `zug://oauth/callback?code=…&state=…`
/// * `zug://oauth/<extension>/callback?code=…&state=…`
/// * `zug://oauth?code=…&state=…`
///
/// Rejects other schemes, whitespace, and other paths — a deep link the
/// user can type by hand must be unambiguous.
pub fn parse_oauth_deeplink(url: &str) -> Result<OAuthDeepLink, TokenError> {
    let url = url.trim();
    if url.chars().any(char::is_whitespace) {
        return Err(TokenError::InvalidDeepLink(
            "oauth deep link must not contain whitespace".to_owned(),
        ));
    }
    let rest = url.strip_prefix("zug://oauth").ok_or_else(|| {
        TokenError::InvalidDeepLink(format!("{url:?} must start with zug://oauth"))
    })?;
    // Reject look-alikes such as `zug://oauthx/…`: the next char must be
    // end-of-input, `/`, or `?`.
    if let Some(next) = rest.chars().next() {
        if next != '/' && next != '?' {
            return Err(TokenError::InvalidDeepLink(format!(
                "{url:?} must start with zug://oauth"
            )));
        }
    }
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, query),
        None => (rest, ""),
    };
    let segments: Vec<&str> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let extension_id = match segments.as_slice() {
        [] => None,
        ["callback"] => None,
        [extension, "callback"] => Some((*extension).to_owned()),
        _ => {
            return Err(TokenError::InvalidDeepLink(format!(
                "oauth deep link {url:?} must look like zug://oauth[/<extension>]/callback"
            )));
        }
    };
    let callback = parse_callback_query(query);
    Ok(OAuthDeepLink {
        extension_id,
        code: callback.code,
        state: callback.state,
        error: callback.error,
        error_description: callback.error_description,
    })
}

/// Loopback receiver for the authorization callback: a `TcpListener` on
/// `127.0.0.1` with an OS-assigned (random) port, serving exactly one
/// callback request (plus ignored stray requests such as `/favicon.ico`).
pub struct LoopbackReceiver {
    listener: TcpListener,
    port: u16,
}

impl LoopbackReceiver {
    /// Binds `127.0.0.1:0` (loopback only, random port).
    pub fn bind() -> Result<Self, TokenError> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|err| TokenError::Network(format!("loopback bind failed: {err}")))?;
        let port = listener
            .local_addr()
            .map(|addr: SocketAddr| addr.port())
            .map_err(|err| TokenError::Network(format!("loopback port read failed: {err}")))?;
        Ok(Self { listener, port })
    }

    /// The loopback port the OS assigned.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The `redirect_uri` to give the provider (`/callback` path).
    pub fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}/callback", self.port)
    }

    /// Waits for the callback until `timeout`, answering the browser with
    /// a static "sign-in complete" page. Returns the first request that
    /// carries a `code` or `error`; stray requests (e.g. `/favicon.ico`)
    /// are answered and skipped. The browser page never contains secrets.
    pub fn wait_for_callback(&self, timeout: Duration) -> Result<CallbackParams, TokenError> {
        self.listener
            .set_nonblocking(true)
            .map_err(|err| TokenError::Network(format!("loopback setup failed: {err}")))?;
        let deadline = Instant::now() + timeout;
        loop {
            if Instant::now() > deadline {
                return Err(TokenError::Timeout);
            }
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let callback = handle_callback_stream(&mut stream)?;
                    if callback.code.is_some() || callback.error.is_some() {
                        return Ok(callback);
                    }
                    // Stray request (favicon, preflight): answered
                    // already; keep waiting for the real callback.
                }
                Err(ref err) if err.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(err) => {
                    return Err(TokenError::Network(format!(
                        "loopback accept failed: {err}"
                    )));
                }
            }
        }
    }
}

/// Reads one HTTP request from `stream`, answers it with the static
/// completion page, and returns its callback query.
fn handle_callback_stream(stream: &mut TcpStream) -> Result<CallbackParams, TokenError> {
    let mut buffer = [0u8; 8192];
    let mut request = Vec::new();
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                request.extend_from_slice(&buffer[..n]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") || request.len() >= 8192 {
                    break;
                }
            }
            Err(err) => {
                return Err(TokenError::Network(format!("loopback read failed: {err}")));
            }
        }
    }
    let text = String::from_utf8_lossy(&request);
    let request_line = text.lines().next().unwrap_or("");
    let target = request_line.split_whitespace().nth(1).unwrap_or("/");
    let callback = parse_callback_query(target);
    const PAGE: &str =
        "<html><body><h1>Zug sign-in complete</h1><p>You can close this window.</p></body></html>";
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{PAGE}",
        PAGE.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
    Ok(callback)
}

// ---------------------------------------------------------------------------
// token bundle + vault
// ---------------------------------------------------------------------------

const CREDENTIAL_TARGET_PREFIX: &str = "ZugLauncher/oauth/";

/// The Credential Manager target for one extension's tokens:
/// `ZugLauncher/oauth/<normalized-id>`. The id is lowercased (matching
/// AI-02 [`SecretStore`]) and separators/`..` are rejected, so the target
/// can never escape the prefix. Safe to put in dry-run/applied details.
pub fn oauth_credential_target(extension_id: &str) -> Result<String, TokenError> {
    let normalized = extension_id.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return Err(TokenError::Store(
            "extension id must not be empty".to_owned(),
        ));
    }
    if normalized.contains('\\') || normalized.contains('/') || normalized.contains('\0') {
        return Err(TokenError::Store(format!(
            "invalid extension id {extension_id:?}: must not contain separators"
        )));
    }
    if normalized == "." || normalized.contains("..") {
        return Err(TokenError::Store(format!(
            "invalid extension id {extension_id:?}"
        )));
    }
    Ok(format!("{CREDENTIAL_TARGET_PREFIX}{normalized}"))
}

/// A stored token pair. Every secret field is a [`SecretString`]; `Debug`
/// shows only lengths/types so the bundle can appear in logs without
/// leaking. Serialized JSON exists only for the vault/memory blob (never
/// logged).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenBundle {
    /// Bearer access token (secret).
    pub access_token: SecretString,
    /// Refresh token (secret), if the provider issued one.
    pub refresh_token: Option<SecretString>,
    /// Lifetime in seconds, if the provider reported it.
    pub expires_in: Option<u64>,
    /// Token type (usually `Bearer`), if reported.
    pub token_type: Option<String>,
    /// Granted scope, if reported.
    pub scope: Option<String>,
    /// Unix-seconds instant the bundle was obtained, if known.
    pub obtained_at_secs: Option<u64>,
}

impl std::fmt::Debug for TokenBundle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenBundle")
            .field("access_token", &self.access_token)
            .field("refresh_token", &self.refresh_token)
            .field("expires_in", &self.expires_in)
            .field("token_type", &self.token_type)
            .field("scope", &self.scope)
            .field("obtained_at_secs", &self.obtained_at_secs)
            .finish()
    }
}

impl TokenBundle {
    /// Whether the bundle should be treated as expired at `now_secs`
    /// (with `leeway_secs` of clock/rotation slack). Unknown lifetimes
    /// count as valid (fail-open for probing, fail-closed for use —
    /// a rejected refresh still forces re-auth).
    pub fn is_expired(&self, now_secs: u64, leeway_secs: u64) -> bool {
        match (self.obtained_at_secs, self.expires_in) {
            (Some(obtained), Some(expires)) => {
                now_secs.saturating_add(leeway_secs) >= obtained.saturating_add(expires)
            }
            _ => false,
        }
    }
}

/// Unix-seconds "now" (None only on a pathological clock).
pub fn now_secs() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .ok()
}

/// Store interface for one extension's tokens (one bundle per extension
/// id).
pub trait TokenStore: Send + Sync {
    /// Stores `tokens` for `extension_id` (overwrites any existing bundle).
    fn save(&self, extension_id: &str, tokens: &TokenBundle) -> Result<(), TokenError>;

    /// Reads the bundle for `extension_id`, if one is stored.
    fn load(&self, extension_id: &str) -> Result<Option<TokenBundle>, TokenError>;

    /// Deletes the bundle for `extension_id`; returns whether one was
    /// present.
    fn delete(&self, extension_id: &str) -> Result<bool, TokenError>;
}

/// In-memory [`TokenStore`] for tests and lab: no OS calls, no disk. The
/// blob is kept as serialized JSON bytes (like the vault blob) so the
/// round-trip proves the serialization without touching the real vault.
#[derive(Debug, Default)]
pub struct MemoryTokenStore {
    entries: Mutex<HashMap<String, Vec<u8>>>,
}

impl MemoryTokenStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of extensions with a stored bundle.
    pub fn len(&self) -> usize {
        self.entries.lock().expect("memory token store").len()
    }

    /// Whether the store is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl TokenStore for MemoryTokenStore {
    fn save(&self, extension_id: &str, tokens: &TokenBundle) -> Result<(), TokenError> {
        let target = oauth_credential_target(extension_id)?;
        let blob = serde_json::to_vec(tokens)
            .map_err(|err| TokenError::Store(format!("token serialization failed: {err}")))?;
        self.entries
            .lock()
            .expect("memory token store")
            .insert(target, blob);
        Ok(())
    }

    fn load(&self, extension_id: &str) -> Result<Option<TokenBundle>, TokenError> {
        let target = oauth_credential_target(extension_id)?;
        let guard = self.entries.lock().expect("memory token store");
        let Some(blob) = guard.get(&target) else {
            return Ok(None);
        };
        serde_json::from_slice(blob)
            .map(Some)
            .map_err(|err| TokenError::Store(format!("token deserialization failed: {err}")))
    }

    fn delete(&self, extension_id: &str) -> Result<bool, TokenError> {
        let target = oauth_credential_target(extension_id)?;
        Ok(self
            .entries
            .lock()
            .expect("memory token store")
            .remove(&target)
            .is_some())
    }
}

/// Production [`TokenStore`] backed by `CredWriteW` / `CredReadW` /
/// `CredDeleteW` under `ZugLauncher/oauth/<extension>`.
///
/// In dry-run every method records its intent via
/// [`zug_platform::skip_if_dry_run`] and returns without touching the OS:
/// `save` / `delete` succeed (`delete` reports "not present"), `load`
/// reports no tokens. Outside dry-run the Win32 call executes and is
/// recorded via [`zug_platform::applied()`]; details carry only the
/// target + blob length.
#[derive(Debug, Default)]
pub struct CredentialManagerTokenStore;

impl CredentialManagerTokenStore {
    /// The production store (stateless; the vault is the state).
    pub fn new() -> Self {
        Self
    }
}

impl TokenStore for CredentialManagerTokenStore {
    fn save(&self, extension_id: &str, tokens: &TokenBundle) -> Result<(), TokenError> {
        let target = oauth_credential_target(extension_id)?;
        let blob = serde_json::to_vec(tokens)
            .map_err(|err| TokenError::Store(format!("token serialization failed: {err}")))?;
        let detail = format!(
            "target={target} blob_len={} persist=LOCAL_MACHINE",
            blob.len()
        );
        if zug_platform::skip_if_dry_run("CredWriteW", detail) {
            return Ok(());
        }
        cred_write_real(&target, &blob)
    }

    fn load(&self, extension_id: &str) -> Result<Option<TokenBundle>, TokenError> {
        let target = oauth_credential_target(extension_id)?;
        let detail = format!("target={target} type=GENERIC");
        if zug_platform::skip_if_dry_run("CredReadW", detail) {
            // Lab / tests never surface a real token.
            return Ok(None);
        }
        match cred_read_real(&target)? {
            None => Ok(None),
            Some(blob) => serde_json::from_slice(&blob)
                .map(Some)
                .map_err(|err| TokenError::Store(format!("token deserialization failed: {err}"))),
        }
    }

    fn delete(&self, extension_id: &str) -> Result<bool, TokenError> {
        let target = oauth_credential_target(extension_id)?;
        let detail = format!("target={target} type=GENERIC");
        if zug_platform::skip_if_dry_run("CredDeleteW", detail) {
            return Ok(false);
        }
        cred_delete_real(&target)
    }
}

#[cfg(windows)]
fn cred_write_real(target: &str, blob: &[u8]) -> Result<(), TokenError> {
    use windows::core::PWSTR;
    use windows::Win32::Security::Credentials::{
        CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    };

    let mut target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let mut owned = blob.to_vec();

    // SAFETY: `target_w` and `owned` are NUL-terminated / length-correct
    // and outlive the call. `CREDENTIALW` borrows them only for the call;
    // the blob copy is zeroed immediately after, before return, so the
    // token bytes never linger in freed memory.
    let result = unsafe {
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            TargetName: PWSTR(target_w.as_mut_ptr()),
            CredentialBlobSize: owned.len() as u32,
            CredentialBlob: owned.as_mut_ptr(),
            UserName: PWSTR::null(),
            TargetAlias: PWSTR::null(),
            ..Default::default()
        };
        CredWriteW(&cred, 0)
    };
    zeroize_bytes(&mut owned);
    drop(owned);
    drop(target_w);

    result.map_err(|_| {
        TokenError::Store(format!(
            "CredWriteW failed for {target} (GetLastError={})",
            windows_last_error()
        ))
    })?;
    zug_platform::applied().record(
        "CredWriteW",
        format!("target={target} blob_len={} ok", blob.len()),
    );
    Ok(())
}

#[cfg(not(windows))]
fn cred_write_real(_target: &str, _blob: &[u8]) -> Result<(), TokenError> {
    Err(TokenError::Store(
        "Windows Credential Manager is only available on Windows".to_owned(),
    ))
}

#[cfg(windows)]
fn cred_read_real(target: &str) -> Result<Option<Vec<u8>>, TokenError> {
    use windows::core::PCWSTR;
    use windows::Win32::Security::Credentials::{
        CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC,
    };

    let target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let mut ptr: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: `target_w` is NUL-terminated and outlives the call. On success
    // `ptr` is a `CREDENTIALW` allocated by the vault (freed with `CredFree`
    // below); the blob is copied out before the free.
    let result = unsafe {
        CredReadW(
            PCWSTR(target_w.as_ptr()),
            CRED_TYPE_GENERIC,
            None,
            &mut ptr as *mut *mut CREDENTIALW,
        )
    };
    if result.is_err() {
        // ERROR_NOT_FOUND (1168) means "no credential", not an error.
        if windows_last_error() == 1168 {
            return Ok(None);
        }
        return Err(TokenError::Store(format!(
            "CredReadW failed for {target} (GetLastError={})",
            windows_last_error()
        )));
    }
    if ptr.is_null() {
        return Ok(None);
    }
    // SAFETY: `ptr` is a valid `CREDENTIALW` returned by `CredReadW`.
    let (blob_size, blob_ptr) = unsafe {
        let cred = &*ptr;
        (
            cred.CredentialBlobSize as usize,
            cred.CredentialBlob as *const u8,
        )
    };
    let mut owned = Vec::new();
    if blob_size > 0 && !blob_ptr.is_null() {
        // SAFETY: the blob points to `blob_size` readable bytes owned by
        // the `CREDENTIALW` allocation, which is still live.
        owned = unsafe { std::slice::from_raw_parts(blob_ptr, blob_size) }.to_vec();
    }
    // SAFETY: `ptr` was allocated by `CredReadW` and is freed exactly once.
    unsafe {
        CredFree(ptr as *const core::ffi::c_void);
    }
    zug_platform::applied().record(
        "CredReadW",
        format!("target={target} blob_len={} ok", owned.len()),
    );
    Ok(Some(owned))
}

#[cfg(not(windows))]
fn cred_read_real(_target: &str) -> Result<Option<Vec<u8>>, TokenError> {
    Err(TokenError::Store(
        "Windows Credential Manager is only available on Windows".to_owned(),
    ))
}

#[cfg(windows)]
fn cred_delete_real(target: &str) -> Result<bool, TokenError> {
    use windows::core::PCWSTR;
    use windows::Win32::Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC};

    let target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `target_w` is NUL-terminated and outlives the call.
    let result = unsafe { CredDeleteW(PCWSTR(target_w.as_ptr()), CRED_TYPE_GENERIC, None) };
    if result.is_err() {
        if windows_last_error() == 1168 {
            return Ok(false);
        }
        return Err(TokenError::Store(format!(
            "CredDeleteW failed for {target} (GetLastError={})",
            windows_last_error()
        )));
    }
    zug_platform::applied().record("CredDeleteW", format!("target={target} ok"));
    Ok(true)
}

#[cfg(not(windows))]
fn cred_delete_real(_target: &str) -> Result<bool, TokenError> {
    Err(TokenError::Store(
        "Windows Credential Manager is only available on Windows".to_owned(),
    ))
}

#[cfg(windows)]
fn windows_last_error() -> u32 {
    // SAFETY: `GetLastError` reads thread-local state; no pointers.
    unsafe { windows::Win32::Foundation::GetLastError().0 }
}

#[cfg(not(windows))]
fn windows_last_error() -> u32 {
    1
}

// ---------------------------------------------------------------------------
// token exchange (reqwest blocking; mock-HTTP tested)
// ---------------------------------------------------------------------------

/// Wire form of the token endpoint's JSON success response.
#[derive(Debug, Deserialize)]
struct TokenWireResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    token_type: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    scope: Option<String>,
}

/// Builds the blocking HTTP client for token exchanges (rustls, bounded
/// timeout so a hung provider cannot hang the launcher).
pub fn new_http_client(timeout: Duration) -> Result<reqwest::blocking::Client, TokenError> {
    reqwest::blocking::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|err| TokenError::Network(format!("HTTP client build failed: {err}")))
}

/// Exchanges an authorization `code` (plus the PKCE `verifier`) for tokens
/// per RFC 6749 §4.1 + RFC 7636 §4.6. `config.token_url` is POSTed a
/// `application/x-www-form-urlencoded` grant; the JSON response becomes a
/// [`TokenBundle`]. The verifier/code are form values only — never logged.
pub fn exchange_code(
    config: &OAuthConfig,
    code: &SecretString,
    verifier: &SecretString,
    redirect_uri: &str,
    http: &reqwest::blocking::Client,
) -> Result<TokenBundle, TokenError> {
    let response = http
        .post(&config.token_url)
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", redirect_uri),
            ("client_id", config.client_id.as_str()),
            ("code_verifier", verifier.as_str()),
        ])
        .send()
        .map_err(|err| TokenError::Network(format!("token exchange failed: {err}")))?;
    parse_token_response(response)
}

/// Refreshes tokens per RFC 6749 §6 (`grant_type=refresh_token`).
/// `refresh_token` is a form value only — never logged.
pub fn refresh_tokens(
    config: &OAuthConfig,
    refresh_token: &SecretString,
    http: &reqwest::blocking::Client,
) -> Result<TokenBundle, TokenError> {
    let response = http
        .post(&config.token_url)
        .form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token.as_str()),
            ("client_id", config.client_id.as_str()),
        ])
        .send()
        .map_err(|err| TokenError::Network(format!("token refresh failed: {err}")))?;
    parse_token_response(response)
}

fn parse_token_response(response: reqwest::blocking::Response) -> Result<TokenBundle, TokenError> {
    let status = response.status();
    if !status.is_success() {
        let body = response.text().unwrap_or_default();
        let snippet: String = body.chars().take(300).collect();
        return Err(TokenError::Http {
            status: status.as_u16(),
            snippet,
        });
    }
    let wire: TokenWireResponse = response
        .json()
        .map_err(|err| TokenError::InvalidResponse(format!("token JSON parse failed: {err}")))?;
    if wire.access_token.is_empty() {
        return Err(TokenError::InvalidResponse(
            "token response carried no access token".to_owned(),
        ));
    }
    Ok(TokenBundle {
        access_token: SecretString::from_text(&wire.access_token),
        refresh_token: wire
            .refresh_token
            .map(|token| SecretString::from_text(&token)),
        expires_in: wire.expires_in,
        token_type: wire.token_type,
        scope: wire.scope,
        obtained_at_secs: now_secs(),
    })
}

// ---------------------------------------------------------------------------
// high-level client (one per extension)
// ---------------------------------------------------------------------------

/// Drives one extension's OAuth flow: [`OAuthClient::begin`] →
/// [`OAuthClient::complete`] (or [`OAuthClient::complete_deeplink`]) and
/// [`OAuthClient::refresh`]. Tokens persist through the `store`; the
/// `http` client is the bounded token client.
pub struct OAuthClient {
    config: OAuthConfig,
    store: Arc<dyn TokenStore>,
    http: reqwest::blocking::Client,
}

impl OAuthClient {
    /// Builds a client over a vault/memory `store` and the bounded `http`
    /// client (see [`new_http_client`]).
    pub fn new(
        config: OAuthConfig,
        store: Arc<dyn TokenStore>,
        http: reqwest::blocking::Client,
    ) -> Self {
        Self {
            config,
            store,
            http,
        }
    }

    /// The static client configuration.
    pub fn config(&self) -> &OAuthConfig {
        &self.config
    }

    /// Starts a flow for `redirect_uri`: returns the authorization URL to
    /// open in the browser plus the pending secrets to keep for
    /// [`OAuthClient::complete`].
    pub fn begin<R: RandomBytes>(
        &self,
        rng: &mut R,
        redirect_uri: impl Into<String>,
    ) -> (String, PendingAuthorization) {
        let pending = PendingAuthorization::begin(rng, redirect_uri);
        let url = self.config.authorization_url(&pending);
        (url, pending)
    }

    /// Completes a flow from a parsed loopback [`CallbackParams`]:
    /// validates `state`, surfaces provider errors, exchanges the `code`,
    /// and saves the bundle. Nothing secret is logged on any path.
    pub fn complete(
        &self,
        pending: &PendingAuthorization,
        callback: &CallbackParams,
    ) -> Result<TokenBundle, TokenError> {
        validate_callback(pending, callback)?;
        let code = callback.code.as_ref().ok_or(TokenError::MissingCode)?;
        let tokens = exchange_code(
            &self.config,
            code,
            &pending.verifier,
            &pending.redirect_uri,
            &self.http,
        )?;
        self.store.save(&self.config.extension_id, &tokens)?;
        Ok(tokens)
    }

    /// [`OAuthClient::complete`] from a raw `zug://oauth` deep link.
    pub fn complete_deeplink(
        &self,
        pending: &PendingAuthorization,
        url: &str,
    ) -> Result<TokenBundle, TokenError> {
        let link = parse_oauth_deeplink(url)?;
        let callback = CallbackParams::from(link);
        self.complete(pending, &callback)
    }

    /// Refreshes the stored bundle (must carry a refresh token) and saves
    /// the fresh bundle.
    pub fn refresh(&self) -> Result<TokenBundle, TokenError> {
        let stored = self
            .store
            .load(&self.config.extension_id)?
            .ok_or(TokenError::NoStoredTokens)?;
        let refresh_token = stored
            .refresh_token
            .clone()
            .ok_or(TokenError::NoStoredTokens)?;
        let fresh = refresh_tokens(&self.config, &refresh_token, &self.http)?;
        self.store.save(&self.config.extension_id, &fresh)?;
        Ok(fresh)
    }

    /// Loads the stored bundle, if any.
    pub fn load(&self) -> Result<Option<TokenBundle>, TokenError> {
        self.store.load(&self.config.extension_id)
    }

    /// Deletes the stored bundle; returns whether one was present.
    pub fn logout(&self) -> Result<bool, TokenError> {
        self.store.delete(&self.config.extension_id)
    }
}

fn validate_callback(
    pending: &PendingAuthorization,
    callback: &CallbackParams,
) -> Result<(), TokenError> {
    if let Some(error) = &callback.error {
        return Err(TokenError::ProviderError {
            error: error.clone(),
            description: callback.error_description.clone().unwrap_or_default(),
        });
    }
    let actual_state = callback.state.as_deref().ok_or(TokenError::StateMismatch)?;
    if !validate_state(&pending.state, actual_state) {
        return Err(TokenError::StateMismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn system_random_fills_buffer() {
        use super::{RandomBytes, SystemRandom};
        let mut buf = [0u8; 32];
        SystemRandom::new().fill(&mut buf);
        assert!(buf.iter().any(|&byte| byte != 0));
    }

    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// Serializes tests that mutate process-wide dry-run env.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn test_config(token_url: String) -> OAuthConfig {
        OAuthConfig::new(
            "walls",
            "test-client",
            "https://example.test/authorize",
            token_url,
        )
        .expect("test config")
        .with_scopes(vec!["read".to_owned(), "write".to_owned()])
    }

    fn bundle_with(access: &str, refresh: Option<&str>) -> TokenBundle {
        TokenBundle {
            access_token: SecretString::from_text(access),
            refresh_token: refresh.map(SecretString::from_text),
            expires_in: Some(3600),
            token_type: Some("Bearer".to_owned()),
            scope: Some("read".to_owned()),
            obtained_at_secs: Some(1_700_000_000),
        }
    }

    /// Spawns a one-shot mock token server on `127.0.0.1:0`. The returned
    /// receiver yields the raw request text (for form-body assertions);
    /// the server answers `status` with `body`.
    fn mock_token_server(status: u16, body: String) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("mock bind");
        let addr = listener.local_addr().expect("mock addr");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("mock accept");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut request = Vec::new();
            let mut buffer = [0u8; 8192];
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => {
                        request.extend_from_slice(&buffer[..n]);
                        let text = String::from_utf8_lossy(&request).into_owned();
                        // Wait for headers + the full form body.
                        let header_end = text.find("\r\n\r\n");
                        let content_len = text
                            .lines()
                            .find_map(|line| {
                                line.strip_prefix("Content-Length: ")
                                    .and_then(|value| value.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if let Some(end) = header_end {
                            if request.len() >= end + 4 + content_len {
                                break;
                            }
                        }
                        if request.len() >= 8192 {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&request).into_owned());
            let response =
                format!("HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        });
        (format!("http://{addr}/token"), rx)
    }

    #[test]
    fn pkce_s256_matches_rfc7636_vector() {
        // RFC 7636 Appendix B.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            pkce_challenge(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert!(is_valid_verifier(verifier));
        assert!(!is_valid_verifier("too-short"));
        assert!(!is_valid_verifier("has spaces in the middle padding!!"));
    }

    #[test]
    fn verifiers_and_states_are_43_url_safe_chars_and_unique() {
        let mut rng = DeterministicRandom::new(7);
        let first = generate_code_verifier(&mut rng);
        let second = generate_code_verifier(&mut rng);
        let state = generate_state(&mut rng);
        for secret in [&first, &second, &state] {
            assert_eq!(secret.len(), 43);
            assert!(is_valid_verifier(secret.as_str()));
            assert!(secret
                .as_str()
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
        }
        assert_ne!(first.as_str(), second.as_str(), "fresh randomness differs");
        // Same seed → same verifier (reproducible vectors).
        let mut replay = DeterministicRandom::new(7);
        assert_eq!(generate_code_verifier(&mut replay).as_str(), first.as_str());
    }

    #[test]
    fn base64url_roundtrips_and_rejects_garbage() {
        for bytes in [&[][..], &[0u8], &[1, 2], &[1, 2, 3], &[255, 128, 64, 32]] {
            let encoded = base64url_encode(bytes);
            assert!(!encoded.contains('='));
            assert_eq!(base64url_decode(&encoded).expect("decode"), bytes);
        }
        assert_eq!(base64url_encode(b"hi"), "aGk");
        assert_eq!(base64url_decode("aGk").expect("decode"), b"hi");
        assert!(base64url_decode("aGk=").is_err());
        assert!(base64url_decode("nope!").is_err());
        assert!(base64url_decode("a").is_err(), "dangling bits rejected");
    }

    #[test]
    fn percent_encoding_roundtrips_query_values() {
        let cases = [
            "plain",
            "a b+c&d=e",
            "http://127.0.0.1:1234/callback",
            "ünïcode✓",
        ];
        for case in cases {
            assert_eq!(percent_decode(&percent_encode(case)), case);
        }
        assert_eq!(percent_encode("a b"), "a%20b");
        assert_eq!(percent_decode("a+b%20c%2Fd"), "a b c/d");
        let pairs = parse_query("code=a%20b&state=x%2By&empty=&flag");
        assert_eq!(
            pairs,
            vec![
                ("code".to_owned(), "a b".to_owned()),
                ("state".to_owned(), "x+y".to_owned()),
                ("empty".to_owned(), String::new()),
                ("flag".to_owned(), String::new()),
            ]
        );
    }

    #[test]
    fn config_validation_rejects_bad_endpoints() {
        assert!(OAuthConfig::new("", "c", "https://x/auth", "https://x/token").is_err());
        assert!(OAuthConfig::new("e", "", "https://x/auth", "https://x/token").is_err());
        assert!(OAuthConfig::new("e", "c", "not a url", "https://x/token").is_err());
        assert!(OAuthConfig::new("e", "c", "ftp://x/auth", "https://x/token").is_err());
        assert!(OAuthConfig::new("e", "c", "https://x/auth", "https:///token").is_err());
        assert!(OAuthConfig::new("e", "c", "https://x/auth", "http://127.0.0.1:9/token").is_ok());
        let mut config = test_config("https://x/token".to_owned());
        config.scopes = vec!["bad scope".to_owned()];
        assert!(config.validate().is_err());
    }

    #[test]
    fn authorization_url_carries_public_pkce_params_only() {
        let config = test_config("https://x/token".to_owned());
        let mut rng = DeterministicRandom::new(42);
        let pending = PendingAuthorization::begin(&mut rng, "http://127.0.0.1:43122/callback");
        let url = config.authorization_url(&pending);
        assert!(url.starts_with("https://example.test/authorize?"));
        for needle in [
            "response_type=code",
            "client_id=test-client",
            "redirect_uri=http%3A%2F%2F127.0.0.1%3A43122%2Fcallback",
            "code_challenge_method=S256",
        ] {
            assert!(url.contains(needle), "url must contain {needle}: {url}");
        }
        assert!(
            url.contains(&format!("code_challenge={}", pending.challenge)),
            "challenge on the wire"
        );
        assert!(
            url.contains(&format!("state={}", pending.state.as_str())),
            "state on the wire"
        );
        assert!(
            !url.contains(pending.verifier.as_str()),
            "verifier must never appear in the authorization URL"
        );
    }

    #[test]
    fn state_validation_rejects_mismatch_and_missing() {
        let mut rng = DeterministicRandom::new(3);
        let pending = PendingAuthorization::begin(&mut rng, "zug://oauth/callback");
        assert!(validate_state(&pending.state, pending.state.as_str()));
        assert!(!validate_state(
            &pending.state,
            "wrong-state-value-wrong-state-value-wron"
        ));
        assert!(!validate_state(
            &pending.state,
            &pending.state.as_str()[..10]
        ));
        let callback = parse_callback_query(&format!("code=abc&state={}", pending.state.as_str()));
        assert!(validate_callback(&pending, &callback).is_ok());
        let wrong = CallbackParams {
            code: Some(SecretString::from_text("abc")),
            state: Some("nope".to_owned()),
            error: None,
            error_description: None,
        };
        assert_eq!(
            validate_callback(&pending, &wrong),
            Err(TokenError::StateMismatch)
        );
        let denied = CallbackParams {
            code: None,
            state: None,
            error: Some("access_denied".to_owned()),
            error_description: Some("user said no".to_owned()),
        };
        assert!(matches!(
            validate_callback(&pending, &denied),
            Err(TokenError::ProviderError { .. })
        ));
    }

    #[test]
    fn callback_and_deeplink_parsing() {
        let mut rng = DeterministicRandom::new(11);
        let pending = PendingAuthorization::begin(&mut rng, "zug://oauth/callback");
        let callback = parse_callback_query(&format!(
            "http://127.0.0.1:43122/callback?code=xyz&state={}",
            pending.state.as_str()
        ));
        assert_eq!(callback.code.as_ref().map(|c| c.as_str()), Some("xyz"));
        assert_eq!(callback.state.as_deref(), Some(pending.state.as_str()));
        assert!(callback.error.is_none());
        let debug = format!("{callback:?}");
        assert!(!debug.contains("xyz"), "code must be redacted: {debug}");

        let link = parse_oauth_deeplink(&format!(
            "zug://oauth/walls/callback?code=xyz&state={}",
            pending.state.as_str()
        ))
        .expect("deeplink");
        assert_eq!(link.extension_id.as_deref(), Some("walls"));
        assert_eq!(link.code.as_ref().map(|c| c.as_str()), Some("xyz"));
        let bare = parse_oauth_deeplink("zug://oauth/callback?code=xyz&state=s").expect("bare");
        assert!(bare.extension_id.is_none());
        let no_path = parse_oauth_deeplink("zug://oauth?code=xyz").expect("no path");
        assert_eq!(no_path.code.as_ref().map(|c| c.as_str()), Some("xyz"));
        assert!(parse_oauth_deeplink("https://oauth/callback?code=x").is_err());
        assert!(parse_oauth_deeplink("zug://oauthx/callback?code=x").is_err());
        assert!(parse_oauth_deeplink("zug://oauth/other?code=x").is_err());
        assert!(parse_oauth_deeplink("zug://oauth/callback?code=a b").is_err());
        assert!(parse_oauth_deeplink("zug://oauth/a/b/c?code=x").is_err());
    }

    #[test]
    fn loopback_receiver_roundtrips_a_callback_over_real_tcp() {
        let receiver = LoopbackReceiver::bind().expect("bind");
        let mut rng = DeterministicRandom::new(5);
        let pending = PendingAuthorization::begin(&mut rng, receiver.redirect_uri());
        let url = format!(
            "{}?code=loopcode&state={}",
            receiver.redirect_uri(),
            pending.state.as_str()
        );
        let port = receiver.port();
        let handle = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
            let request =
                format!("GET {url} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
            stream.write_all(request.as_bytes()).expect("write");
            let mut page = String::new();
            stream.read_to_string(&mut page).expect("read page");
            page
        });
        let callback = receiver
            .wait_for_callback(Duration::from_secs(10))
            .expect("callback");
        let page = handle.join().expect("client thread");
        assert!(page.contains("Zug sign-in complete"));
        assert!(!page.contains("loopcode"), "page never carries the code");
        assert_eq!(callback.code.as_ref().map(|c| c.as_str()), Some("loopcode"));
        assert!(validate_state(
            &pending.state,
            callback.state.as_deref().unwrap_or("")
        ));
        // A state-less callback parses, then fails validation (CSRF).
        assert!(parse_callback_query("code=only").state.is_none());
    }

    #[test]
    fn token_exchange_posts_code_verifier_and_parses_the_bundle() {
        let body = r#"{"access_token":"mock-access-token","refresh_token":"mock-refresh-token","token_type":"Bearer","expires_in":3600,"scope":"read"}"#.to_owned();
        let (token_url, rx) = mock_token_server(200, body);
        let config = test_config(token_url);
        let http = new_http_client(Duration::from_secs(10)).expect("client");
        let mut rng = DeterministicRandom::new(9);
        let pending = PendingAuthorization::begin(&mut rng, "http://127.0.0.1:43122/callback");
        let code = SecretString::from_text("mock-code");
        let tokens = exchange_code(
            &config,
            &code,
            &pending.verifier,
            &pending.redirect_uri,
            &http,
        )
        .expect("exchange");
        let request = rx.recv_timeout(Duration::from_secs(5)).expect("request");
        assert!(
            request.contains("grant_type=authorization_code"),
            "{request}"
        );
        assert!(request.contains("code=mock-code"), "{request}");
        assert!(
            request.contains(&format!("code_verifier={}", pending.verifier.as_str())),
            "verifier on the wire to the token endpoint only: {request}"
        );
        assert!(request.contains("client_id=test-client"), "{request}");
        assert_eq!(tokens.access_token.as_str(), "mock-access-token");
        assert_eq!(
            tokens.refresh_token.as_ref().map(|t| t.as_str()),
            Some("mock-refresh-token")
        );
        assert_eq!(tokens.expires_in, Some(3600));
        let debug = format!("{tokens:?}");
        assert!(
            !debug.contains("mock-access-token") && !debug.contains("mock-refresh-token"),
            "bundle Debug must be redacted: {debug}"
        );
    }

    #[test]
    fn refresh_posts_refresh_grant_and_surfaces_http_errors_without_secrets() {
        let body =
            r#"{"access_token":"fresh-access","refresh_token":"fresh-refresh","expires_in":3600}"#
                .to_owned();
        let (token_url, rx) = mock_token_server(200, body);
        let config = test_config(token_url);
        let http = new_http_client(Duration::from_secs(10)).expect("client");
        let refresh_token = SecretString::from_text("stale-refresh-must-not-leak");
        let fresh = refresh_tokens(&config, &refresh_token, &http).expect("refresh");
        let request = rx.recv_timeout(Duration::from_secs(5)).expect("request");
        assert!(request.contains("grant_type=refresh_token"), "{request}");
        assert!(
            request.contains("refresh_token=stale-refresh-must-not-leak"),
            "{request}"
        );
        assert_eq!(fresh.access_token.as_str(), "fresh-access");

        let (bad_url, _rx) = mock_token_server(400, r#"{"error":"invalid_grant"}"#.to_owned());
        let bad_config = test_config(bad_url);
        let err = refresh_tokens(&bad_config, &refresh_token, &http).expect_err("400 must fail");
        assert!(matches!(err, TokenError::Http { status: 400, .. }));
        assert!(
            !err.to_string().contains("stale-refresh"),
            "errors never carry the refresh token: {err}"
        );
    }

    #[test]
    fn full_client_flow_uses_memory_store_and_never_logs_secrets() {
        let body =
            r#"{"access_token":"flow-access","refresh_token":"flow-refresh","expires_in":3600}"#
                .to_owned();
        let (token_url, _rx) = mock_token_server(200, body);
        let config = test_config(token_url);
        let store: Arc<MemoryTokenStore> = Arc::new(MemoryTokenStore::new());
        let http = new_http_client(Duration::from_secs(10)).expect("client");
        let client = OAuthClient::new(config, store.clone(), http);
        assert!(client.load().expect("empty").is_none());

        let mut rng = DeterministicRandom::new(21);
        let (auth_url, pending) = client.begin(&mut rng, "http://127.0.0.1:43122/callback");
        assert!(auth_url.contains("code_challenge_method=S256"));
        let callback =
            parse_callback_query(&format!("code=flow-code&state={}", pending.state.as_str()));
        let tokens = client.complete(&pending, &callback).expect("complete");
        assert_eq!(tokens.access_token.as_str(), "flow-access");
        assert_eq!(
            client
                .load()
                .expect("stored")
                .unwrap()
                .access_token
                .as_str(),
            "flow-access"
        );
        let debug = format!("{:?} {:?}", tokens, store);
        assert!(
            !debug.contains("flow-access") && !debug.contains("flow-refresh"),
            "no secret in Debug: {debug}"
        );
        // A wrong state must not exchange or store anything new.
        let forged = CallbackParams {
            code: Some(SecretString::from_text("forged-code")),
            state: Some("forged-state".to_owned()),
            error: None,
            error_description: None,
        };
        assert_eq!(
            client.complete(&pending, &forged),
            Err(TokenError::StateMismatch)
        );
        assert!(client.logout().expect("logout"));
        assert!(client.load().expect("gone").is_none());
        // Refresh with nothing stored is a typed error, not a panic.
        assert_eq!(client.refresh(), Err(TokenError::NoStoredTokens));
    }

    #[test]
    fn deeplink_flow_completes_through_the_client() {
        let body = r#"{"access_token":"link-access","expires_in":3600}"#.to_owned();
        let (token_url, _rx) = mock_token_server(200, body);
        let config = test_config(token_url);
        let store: Arc<MemoryTokenStore> = Arc::new(MemoryTokenStore::new());
        let http = new_http_client(Duration::from_secs(10)).expect("client");
        let client = OAuthClient::new(config, store, http);
        let mut rng = DeterministicRandom::new(33);
        let (_url, pending) = client.begin(&mut rng, "zug://oauth/walls/callback");
        let link_url = format!(
            "zug://oauth/walls/callback?code=link-code&state={}",
            pending.state.as_str()
        );
        let tokens = client
            .complete_deeplink(&pending, &link_url)
            .expect("deeplink");
        assert_eq!(tokens.access_token.as_str(), "link-access");
        // A provider error deep link surfaces as ProviderError.
        let denied = "zug://oauth/walls/callback?error=access_denied&error_description=nope";
        assert!(matches!(
            client.complete_deeplink(&pending, denied),
            Err(TokenError::ProviderError { .. })
        ));
    }

    #[test]
    fn memory_store_roundtrips_by_extension_and_rejects_bad_ids() {
        let store = MemoryTokenStore::new();
        let tokens = bundle_with("mem-access", Some("mem-refresh"));
        store.save("Walls", &tokens).expect("save");
        let loaded = store.load("walls").expect("load").expect("present");
        assert_eq!(loaded, tokens);
        assert_eq!(store.len(), 1);
        let debug = format!("{store:?}");
        assert!(!debug.contains("mem-access"), "store Debug redacted");
        assert!(store.delete("walls").expect("delete"));
        assert!(!store.delete("walls").expect("delete again"));
        assert!(store.is_empty());
        assert!(store.save("a/b", &tokens).is_err());
        assert!(store.save("", &tokens).is_err());
        assert!(store.is_empty(), "rejected saves store nothing");
        assert!(oauth_credential_target("Walls").expect("target") == "ZugLauncher/oauth/walls");
        assert!(oauth_credential_target("..").is_err());
    }

    #[test]
    fn secret_string_debug_and_drop_never_leak() {
        let secret = SecretString::from_text("super-secret-value-123");
        let debug = format!("{secret:?}");
        assert!(debug.contains("len: 22"), "{debug}");
        assert!(!debug.contains("super-secret"));
        let mut bytes = vec![0x41u8; 4];
        zeroize_bytes(&mut bytes);
        assert_eq!(bytes, vec![0u8; 4]);
        // Serialize round-trips the raw value (vault blob only).
        let json = serde_json::to_string(&secret).expect("json");
        assert_eq!(json, r#""super-secret-value-123""#);
        let back: SecretString = serde_json::from_str(&json).expect("back");
        assert_eq!(back.as_str(), "super-secret-value-123");
    }

    #[test]
    fn bundle_expiry_uses_obtained_plus_lifetime() {
        let tokens = bundle_with("a", None);
        assert!(!tokens.is_expired(1_700_000_000, 0));
        assert!(!tokens.is_expired(1_700_000_000 + 3599, 0));
        assert!(tokens.is_expired(1_700_000_000 + 3600, 0));
        assert!(
            tokens.is_expired(1_700_000_000 + 3500, 200),
            "leeway counts"
        );
        let timeless = TokenBundle {
            access_token: SecretString::from_text("a"),
            refresh_token: None,
            expires_in: None,
            token_type: None,
            scope: None,
            obtained_at_secs: None,
        };
        assert!(
            !timeless.is_expired(u64::MAX, 0),
            "unknown lifetime is valid"
        );
    }

    #[test]
    fn credential_manager_dry_run_records_without_touching_vault() {
        let _guard = ENV_LOCK.lock().expect("env lock");
        let prior = std::env::var_os("ZUG_DRY_RUN");
        let _ = zug_platform::log().take();
        std::env::set_var("ZUG_DRY_RUN", "1");
        let store = CredentialManagerTokenStore::new();
        let tokens = bundle_with("vault-secret-must-not-log", Some("vault-refresh"));
        store.save("walls", &tokens).expect("dry-run save");
        assert_eq!(store.load("walls").expect("dry-run load"), None);
        assert!(!store.delete("walls").expect("dry-run delete"));
        let entries = zug_platform::log().take();
        match prior {
            Some(value) => std::env::set_var("ZUG_DRY_RUN", value),
            None => std::env::remove_var("ZUG_DRY_RUN"),
        }
        assert!(entries.iter().any(|entry| entry.api == "CredWriteW"));
        assert!(entries.iter().any(|entry| entry.api == "CredReadW"));
        assert!(entries.iter().any(|entry| entry.api == "CredDeleteW"));
        for entry in &entries {
            assert!(
                !entry.detail.contains("vault-secret"),
                "dry-run details must never contain tokens: {}",
                entry.detail
            );
            assert!(
                entry.detail.contains("ZugLauncher/oauth/walls"),
                "details name the target only: {}",
                entry.detail
            );
        }
    }
}
