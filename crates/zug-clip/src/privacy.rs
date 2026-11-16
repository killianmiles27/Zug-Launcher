//! Privacy filters (CLIP-02): what must never reach history.
//!
//! A copy is excluded when any of these holds, in order:
//! 1. the clipboard carries a marker format that opts out entirely —
//!    `ExcludeClipboardContentFromMonitorProcessing` (any value, incl.
//!    `"1"`), `Clipboard Viewer Ignore` (any value), or
//!    `CanIncludeInClipboardHistory` with value `"0"` (Win10 clipboard
//!    history opt-out);
//! 2. the source app is on the denylist (defaults: `1Password`,
//!    `Bitwarden`, `KeePassXC`, case-insensitive substring match);
//! 3. the decoded text matches a secret pattern (`sk-…`, `ghp_…`, and
//!    friends).
//!
//! All checks are pure (no Win32), so they are unit-tested on any host.
//! The Win32 side — registering those format names so the OS hands them
//! to us — lives in [`register_privacy_formats`], gated behind
//! `zug_platform::skip_if_dry_run` (AGENTS.md §2.4) like every other
//! OS call in this crate.

use crate::error::ClipError;
use crate::item::{decode_unicode_text, FormatBlob, FORMAT_UNICODE_TEXT};
use regex::Regex;
use std::sync::OnceLock;

/// Clipboard marker format that opts the copy out of monitor processing
/// entirely. Any data (e.g. `"1"`) means "do not store".
pub const FORMAT_EXCLUDE_MONITOR: &str = "ExcludeClipboardContentFromMonitorProcessing";
/// Clipboard marker format for Windows clipboard history. A value of
/// `"0"` opts out of history; anything else (incl. `"1"`, absent) does
/// not.
pub const FORMAT_CAN_INCLUDE_HISTORY: &str = "CanIncludeInClipboardHistory";
/// Clipboard marker format that asks clipboard viewers to ignore the
/// copy. Any value means "do not store".
pub const FORMAT_VIEWER_IGNORE: &str = "Clipboard Viewer Ignore";

/// Apps excluded by default: password managers never contribute history.
pub const DEFAULT_DENIED_APPS: &[&str] = &["1Password", "Bitwarden", "KeePassXC"];

/// Default secret patterns as `regex` sources: OpenAI `sk-…`, GitHub
/// token prefixes (`ghp_/gho_/ghu_/ghs_/ghr_`), Slack `xox…`, AWS
/// access keys, and PEM private-key headers.
pub const DEFAULT_SECRET_PATTERNS: &[&str] = &[
    r"(?i)sk-[A-Za-z0-9_-]{8,}",
    r"gh[pousr]_[A-Za-z0-9_]{8,}",
    r"xox[baprs]-[A-Za-z0-9-]{8,}",
    r"AKIA[0-9A-Z]{16}",
    r"-----BEGIN (?:[A-Z ]+ )?PRIVATE KEY-----",
];

/// Why a copy was excluded from history (never carries the secret text).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrivacyReason {
    /// A marker format opted out; the payload is the format name.
    ExcludedByFormat(String),
    /// The source app is denylisted; the payload is the conflicting app.
    DeniedApp(String),
    /// The text matched a secret pattern (the match itself is not stored).
    SecretContent,
}

/// Compiled privacy filter: denylisted apps + secret regexes.
#[derive(Clone, Debug)]
pub struct PrivacyFilter {
    denied_apps: Vec<String>, // lowercased for case-insensitive matching
    secret_regexes: Vec<Regex>,
    secret_patterns: Vec<String>, // sources, for display / tests
}

impl PrivacyFilter {
    /// Filter with the default denylist and secret patterns.
    pub fn with_defaults() -> Result<Self, ClipError> {
        Self::new(
            DEFAULT_DENIED_APPS,
            DEFAULT_SECRET_PATTERNS
                .iter()
                .map(|p| p.to_string())
                .collect(),
        )
    }

    /// Filter with a custom denylist and pattern list. An empty pattern
    /// list disables content sniffing; an empty denylist disables app
    /// exclusion.
    pub fn new(denied_apps: &[&str], patterns: Vec<String>) -> Result<Self, ClipError> {
        let mut secret_regexes = Vec::with_capacity(patterns.len());
        for pattern in &patterns {
            let compiled = Regex::new(pattern).map_err(|err| {
                ClipError::Privacy(format!("bad secret pattern {pattern:?}: {err}"))
            })?;
            secret_regexes.push(compiled);
        }
        Ok(Self {
            denied_apps: denied_apps
                .iter()
                .map(|app| app.to_ascii_lowercase())
                .collect(),
            secret_regexes,
            secret_patterns: patterns,
        })
    }

    /// Denylisted app names (lowercased) this filter excludes.
    pub fn denied_apps(&self) -> &[String] {
        &self.denied_apps
    }

    /// Secret-pattern sources this filter matches against.
    pub fn secret_patterns(&self) -> &[String] {
        &self.secret_patterns
    }

    /// Whether `app` is denylisted. Case-insensitive substring match, so
    /// `"1Password.exe …"` also matches the `1Password` default.
    pub fn is_denied_app(&self, app: &str) -> bool {
        let haystack = app.to_ascii_lowercase();
        self.denied_apps
            .iter()
            .any(|denied| haystack.contains(denied))
    }

    /// Whether `text` looks like a secret / key / token.
    pub fn is_secret_text(&self, text: &str) -> bool {
        self.secret_regexes.iter().any(|re| re.is_match(text))
    }

    /// Exclusion reason for one copy, or `None` when it may be stored.
    /// `formats` are the clipboard formats of the copy (any order) and
    /// `source_app` is the app that owned the copy.
    pub fn exclusion_reason(
        &self,
        formats: &[FormatBlob],
        source_app: &str,
    ) -> Option<PrivacyReason> {
        if let Some(marker) = excluded_by_marker_format(formats) {
            return Some(PrivacyReason::ExcludedByFormat(marker));
        }
        if self.is_denied_app(source_app) {
            return Some(PrivacyReason::DeniedApp(source_app.to_owned()));
        }
        let text = decoded_text(formats);
        if let Some(text) = text.as_deref() {
            if self.is_secret_text(text) {
                return Some(PrivacyReason::SecretContent);
            }
        }
        None
    }

    /// `true` when the copy must be kept out of history.
    pub fn should_ignore(&self, formats: &[FormatBlob], source_app: &str) -> bool {
        self.exclusion_reason(formats, source_app).is_some()
    }
}

/// Name of the marker format that excludes this copy, if any.
///
/// `ExcludeClipboardContentFromMonitorProcessing` and
/// `Clipboard Viewer Ignore` exclude on presence; the same comparison is
/// case-insensitive but not whitespace-tolerant (exactly what the OS
/// sends). `CanIncludeInClipboardHistory` excludes only when its decoded
/// text is `"0"` (the documented opt-out value; `"1"` or empty text
/// means included).
pub fn excluded_by_marker_format(formats: &[FormatBlob]) -> Option<String> {
    for blob in formats {
        if blob.format.eq_ignore_ascii_case(FORMAT_EXCLUDE_MONITOR) {
            return Some(FORMAT_EXCLUDE_MONITOR.to_owned());
        }
        if blob.format.eq_ignore_ascii_case(FORMAT_VIEWER_IGNORE) {
            return Some(FORMAT_VIEWER_IGNORE.to_owned());
        }
        if blob.format.eq_ignore_ascii_case(FORMAT_CAN_INCLUDE_HISTORY) {
            // That format is stored as a text string ("0"/"1"); treat
            // non-UTF-16 payloads as their lossy decoding so a plain
            // ASCII "0" also opts out.
            if marker_text(blob).trim() == "0" {
                return Some(FORMAT_CAN_INCLUDE_HISTORY.to_owned());
            }
        }
    }
    None
}

/// Decoded text of the first `CF_UNICODETEXT` blob, if any and non-empty.
fn decoded_text(formats: &[FormatBlob]) -> Option<String> {
    formats
        .iter()
        .find(|blob| blob.format == FORMAT_UNICODE_TEXT)
        .map(|blob| decode_unicode_text(&blob.data))
        .filter(|text| !text.trim().is_empty())
}

/// Lossy text of one marker-format blob (UTF-16LE, falling back to
/// UTF-8/ASCII for non-Unicode marker payloads).
fn marker_text(blob: &FormatBlob) -> String {
    // Marker formats are defined as text; the clipboard may deliver
    // them as UTF-16LE (like CF_UNICODETEXT) or plain ASCII bytes.
    if blob.data.len() >= 2 && blob.data.get(1) == Some(&0) {
        decode_unicode_text(&blob.data)
    } else {
        String::from_utf8_lossy(&blob.data)
            .trim_end_matches('\0')
            .to_owned()
    }
}

/// Compiled default secret regexes (shared, built once).
fn default_secret_regexes() -> &'static Vec<Regex> {
    static RES: OnceLock<Vec<Regex>> = OnceLock::new();
    RES.get_or_init(|| {
        DEFAULT_SECRET_PATTERNS
            .iter()
            .map(|pattern| Regex::new(pattern).expect("default pattern must compile"))
            .collect()
    })
}

/// `true` when `text` matches any default secret pattern. Pure helper
/// for callers that only need the built-ins.
pub fn is_secret_text(text: &str) -> bool {
    default_secret_regexes().iter().any(|re| re.is_match(text))
}

/// Registered format ids for the three privacy marker formats.
///
/// Real path: `RegisterClipboardFormatW` for each name — the call that
/// makes the OS deliver those formats to the monitor at all. Dry-run
/// records the intended call and returns placeholder ids (never
/// touching Win32), exactly like the listener in `capture.rs`.
pub fn register_privacy_formats() -> Result<[u32; 3], ClipError> {
    if zug_platform::skip_if_dry_run(
        "RegisterClipboardFormatW",
        format!(
            "formats={FORMAT_EXCLUDE_MONITOR} | {FORMAT_CAN_INCLUDE_HISTORY} | {FORMAT_VIEWER_IGNORE}"
        ),
    ) {
        return Ok([0xC000, 0xC001, 0xC002]);
    }
    register_privacy_formats_real()
}

#[cfg(windows)]
fn register_privacy_formats_real() -> Result<[u32; 3], ClipError> {
    use windows::core::PCWSTR;
    use windows::Win32::System::DataExchange::RegisterClipboardFormatW;

    // The names are compile-time constants; each widened buffer outlives
    // its RegisterClipboardFormatW call.
    let names: [&str; 3] = [
        FORMAT_EXCLUDE_MONITOR,
        FORMAT_CAN_INCLUDE_HISTORY,
        FORMAT_VIEWER_IGNORE,
    ];
    let mut ids = [0u32; 3];
    for (slot, name) in ids.iter_mut().zip(names.iter()) {
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        // SAFETY: `wide` is a live NUL-terminated buffer; the call only
        // reads it and returns the registered id (0 on failure).
        let id = unsafe { RegisterClipboardFormatW(PCWSTR(wide.as_ptr())) };
        if id == 0 {
            return Err(ClipError::Win32(format!(
                "RegisterClipboardFormatW failed for {name:?}"
            )));
        }
        *slot = id;
    }
    let _ = zug_platform::applied();
    Ok(ids)
}

#[cfg(not(windows))]
fn register_privacy_formats_real() -> Result<[u32; 3], ClipError> {
    Err(ClipError::Unsupported)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blob(format: &str, text: &str) -> FormatBlob {
        FormatBlob::new(
            format,
            text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        )
    }

    #[test]
    fn marker_formats_exclude_the_copy() {
        assert_eq!(
            excluded_by_marker_format(&[blob(FORMAT_EXCLUDE_MONITOR, "1")]),
            Some(FORMAT_EXCLUDE_MONITOR.to_owned())
        );
        assert_eq!(
            excluded_by_marker_format(&[blob(FORMAT_VIEWER_IGNORE, "yes")]),
            Some(FORMAT_VIEWER_IGNORE.to_owned())
        );
        // CanIncludeInClipboardHistory excludes only on "0".
        assert_eq!(
            excluded_by_marker_format(&[blob(FORMAT_CAN_INCLUDE_HISTORY, "0")]),
            Some(FORMAT_CAN_INCLUDE_HISTORY.to_owned())
        );
        assert_eq!(
            excluded_by_marker_format(&[blob(FORMAT_CAN_INCLUDE_HISTORY, "1")]),
            None
        );
        assert_eq!(
            excluded_by_marker_format(&[blob(FORMAT_CAN_INCLUDE_HISTORY, "")]),
            None
        );
        // Ordinary formats never exclude.
        assert_eq!(
            excluded_by_marker_format(&[blob(FORMAT_UNICODE_TEXT, "hello")]),
            None
        );
    }

    #[test]
    fn denylisted_apps_match_case_insensitively() {
        let filter = PrivacyFilter::with_defaults().expect("defaults compile");
        assert!(filter.is_denied_app("1Password"));
        assert!(filter.is_denied_app("Bitwarden"));
        assert!(filter.is_denied_app("keepassxc"));
        assert!(filter.is_denied_app("1Password.exe"));
        assert!(!filter.is_denied_app("Notepad++"));
        assert!(!filter.is_denied_app(""));
    }

    #[test]
    fn secret_patterns_match_api_keys_and_tokens() {
        let filter = PrivacyFilter::with_defaults().expect("defaults compile");
        assert!(filter.is_secret_text("key is sk-abc12345XYZ_abc"));
        assert!(filter.is_secret_text("ghp_1234567890abcdefghij"));
        assert!(filter.is_secret_text("prefix ghp_fake_token_redacted more"));
        assert!(filter.is_secret_text("api_key=sk-fake-redacted"));
        assert!(filter.is_secret_text("AKIAIOSFODNN7EXAMPLE"));
        assert!(filter.is_secret_text("-----BEGIN PRIVATE KEY-----"));
        assert!(is_secret_text("token sk-proj-abcdef1234"));
        assert!(!filter.is_secret_text("todo: hdr calibration screenshots"));
        assert!(!filter.is_secret_text("https://example.com/invoice.pdf"));
        // "sk-" without enough key material is not a secret.
        assert!(!filter.is_secret_text("desk chair"));
    }

    #[test]
    fn exclusion_reason_order_is_marker_then_app_then_secret() {
        let filter = PrivacyFilter::with_defaults().expect("defaults compile");
        let secret = vec![blob(FORMAT_UNICODE_TEXT, "sk-abcdefgh123")];
        assert_eq!(
            filter.exclusion_reason(&secret, "Notepad++"),
            Some(PrivacyReason::SecretContent)
        );
        assert_eq!(
            filter.exclusion_reason(&secret, "Bitwarden"),
            Some(PrivacyReason::DeniedApp("Bitwarden".to_owned()))
        );
        let marked = vec![
            blob(FORMAT_UNICODE_TEXT, "sk-abcdefgh123"),
            blob(FORMAT_EXCLUDE_MONITOR, "1"),
        ];
        assert_eq!(
            filter.exclusion_reason(&marked, "Bitwarden"),
            Some(PrivacyReason::ExcludedByFormat(
                FORMAT_EXCLUDE_MONITOR.to_owned()
            ))
        );
        let plain = vec![blob(FORMAT_UNICODE_TEXT, "hello world")];
        assert_eq!(filter.exclusion_reason(&plain, "Notepad++"), None);
        assert!(!filter.should_ignore(&plain, "Notepad++"));
    }

    // (No env mutation here: pure regex work.)
    #[test]
    fn custom_filter_rejects_a_bad_pattern() {
        let err = PrivacyFilter::new(&[], vec!["[".to_owned()]).expect_err("bad regex");
        assert!(matches!(err, ClipError::Privacy(_)), "{err:?}");
        assert!(format!("{err}").contains("bad secret pattern"));
    }

    #[test]
    fn register_privacy_formats_is_dry_run_gated() {
        let _env_guard = crate::test_env_lock();
        let prior_env = std::env::var_os("ZUG_DRY_RUN").is_some();
        std::env::set_var("ZUG_DRY_RUN", "1");
        let ids = register_privacy_formats().expect("dry-run placeholders");
        assert_eq!(ids, [0xC000, 0xC001, 0xC002]);
        if !prior_env {
            std::env::remove_var("ZUG_DRY_RUN");
        }
    }
}
