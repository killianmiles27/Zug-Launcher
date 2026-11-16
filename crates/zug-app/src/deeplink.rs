//! CORE-16 — `zug://` deeplink parser and dispatcher.
//!
//! Handles two entry points:
//!
//! * **Protocol invocation**: the HKCU `zug` protocol handler
//!   (`zug_platform::instance_lock::register_protocol_handler`) registers
//!   `"<zug.exe>" --deeplink "%1"`, so the shell starts `zug.exe` with one
//!   `zug://` argv entry. [`argv_to_deeplink`] finds it.
//! * **Second-instance forwarding**: when another instance is already running,
//!   its `--deeplink` argv arrives in the primary through the named-pipe
//!   framing of `zug_platform::instance_lock`
//!   ([`zug_platform::instance_lock::encode_forwarded_args`]). The URI string
//!   is therefore never rebuilt: it rides the pipe verbatim and is parsed by
//!   [`parse_deeplink`] on arrival (covered by the pipe round-trip tests).
//!
//! Supported forms (scheme and host are case-insensitive):
//!
//! ```text
//! zug://command/<ext>/<cmd>?args=...
//! zug://ai?prompt=...
//! zug://snippet/<name>
//! zug://open            (bare `zug://` means the same: just show the launcher)
//! ```
//!
//! Parsing is strict and pure (no I/O, no threads): unknown hosts, missing
//! segments, empty prompts, bad percent-encoding and oversized URIs are all
//! [`DeeplinkError`]s carrying stable [`DeeplinkError::code`] strings for
//! logging. [`dispatch`] turns an action into a [`DeeplinkOutcome`] — the
//! `query_seed` the launcher should prefill and a one-line `summary` for the
//! footer/toast — without performing the side effect itself.

use std::fmt;

// ── Limits ────────────────────────────────────────────────────────────────

/// URL scheme that identifies a deeplink (checked case-insensitively).
pub const SCHEME: &str = "zug";
/// Colons and slashes after the scheme (`zug://`).
const SCHEME_PREFIX: usize = 6;
/// Caps against multi-kilobyte abuse on the pipe/process command lines.
pub const MAX_URI_BYTES: usize = 8 * 1024;
/// Caps against multi-kilobyte prompts smuggled through the pipe.
pub const MAX_PROMPT_BYTES: usize = 4 * 1024;
/// Caps against query-string bombs.
pub const MAX_QUERY_PAIRS: usize = 128;
/// Maximum summary length (chars) for footer/toast display.
const MAX_SUMMARY_CHARS: usize = 80;

// ── Action ────────────────────────────────────────────────────────────────

/// A parsed `zug://` URI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeeplinkAction {
    /// `zug://command/<ext>/<cmd>?args=...`
    Command {
        extension: String,
        command: String,
        args: Vec<(String, String)>,
    },
    /// `zug://ai?prompt=...`
    AskAi {
        prompt: String,
        args: Vec<(String, String)>,
    },
    /// `zug://snippet/<name>`
    Snippet {
        name: String,
        args: Vec<(String, String)>,
    },
    /// `zug://open` (or bare `zug://`): show the launcher.
    Open { args: Vec<(String, String)> },
}

impl DeeplinkAction {
    /// Query pairs carried by this action, in document order (duplicates
    /// preserved, so `?args=a&args=b` keeps both).
    pub fn args(&self) -> &[(String, String)] {
        match self {
            Self::Command { args, .. }
            | Self::AskAi { args, .. }
            | Self::Snippet { args, .. }
            | Self::Open { args } => args,
        }
    }

    /// First value for `key`, or `None` when absent.
    pub fn first_arg(&self, key: &str) -> Option<&str> {
        self.args()
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Host slug for routing/logging: `command`, `ai`, `snippet` or `open`.
    pub fn host(&self) -> &'static str {
        match self {
            Self::Command { .. } => "command",
            Self::AskAi { .. } => "ai",
            Self::Snippet { .. } => "snippet",
            Self::Open { .. } => "open",
        }
    }
}

// ── Error ─────────────────────────────────────────────────────────────────

/// Why a deeplink could not be parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeeplinkError {
    /// The URI was empty (or only whitespace).
    EmptyUri,
    /// No `://` separator, so no scheme could be read.
    MissingScheme,
    /// A scheme other than `zug` (payload: the lowercased scheme found).
    WrongScheme(String),
    /// A `%` not followed by two hex digits (payload: the offending input).
    InvalidPercentEncoding(String),
    /// Percent-decoded bytes that are not valid UTF-8.
    InvalidUtf8,
    /// A C0 control character (incl. NUL) in the decoded text.
    ControlCharacter,
    /// A required path segment is absent.
    MissingSegment(&'static str),
    /// More path segments than the host accepts.
    TooManySegments { host: String, found: usize },
    /// A decoded path segment is empty.
    EmptySegment(&'static str),
    /// A host other than `command`, `ai`, `snippet` or `open`.
    UnknownHost(String),
    /// `zug://ai` without a `prompt` (or `q`) query param.
    MissingPrompt,
    /// `zug://ai?prompt=` with an empty prompt.
    EmptyPrompt,
    /// A length/count cap was exceeded (`uri`, `prompt`, `query`).
    TooLong(&'static str),
}

impl fmt::Display for DeeplinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyUri => write!(f, "empty deeplink URI"),
            Self::MissingScheme => write!(f, "deeplink has no scheme separator (expected zug://)"),
            Self::WrongScheme(scheme) => {
                write!(f, "unsupported scheme {scheme:?} (expected \"zug\")")
            }
            Self::InvalidPercentEncoding(input) => {
                write!(f, "invalid percent-encoding in {input:?}")
            }
            Self::InvalidUtf8 => write!(f, "percent-decoded bytes are not valid UTF-8"),
            Self::ControlCharacter => write!(f, "decoded text contains a control character"),
            Self::MissingSegment(what) => write!(f, "missing {what} segment in deeplink"),
            Self::TooManySegments { host, found } => {
                write!(f, "too many path segments for {host:?} (found {found})")
            }
            Self::EmptySegment(what) => write!(f, "empty {what} segment in deeplink"),
            Self::UnknownHost(host) => write!(f, "unknown deeplink host {host:?}"),
            Self::MissingPrompt => write!(f, "zug://ai deeplink requires a prompt= query param"),
            Self::EmptyPrompt => write!(f, "zug://ai deeplink prompt must not be empty"),
            Self::TooLong(what) => write!(f, "deeplink {what} exceeds its length cap"),
        }
    }
}

impl std::error::Error for DeeplinkError {}

impl DeeplinkError {
    /// Stable string for logs and assertions (does not promise human wording).
    pub fn code(&self) -> &'static str {
        match self {
            Self::EmptyUri => "empty_uri",
            Self::MissingScheme => "missing_scheme",
            Self::WrongScheme(_) => "wrong_scheme",
            Self::InvalidPercentEncoding(_) => "invalid_percent_encoding",
            Self::InvalidUtf8 => "invalid_utf8",
            Self::ControlCharacter => "control_character",
            Self::MissingSegment(_) => "missing_segment",
            Self::TooManySegments { .. } => "too_many_segments",
            Self::EmptySegment(_) => "empty_segment",
            Self::UnknownHost(_) => "unknown_host",
            Self::MissingPrompt => "missing_prompt",
            Self::EmptyPrompt => "empty_prompt",
            Self::TooLong(_) => "too_long",
        }
    }
}

// ── Decoding ──────────────────────────────────────────────────────────────

/// Percent-decodes `input`. When `plus_as_space` is set (query strings), `+`
/// becomes a space; in path segments it stays a plus. `%` without two hex
/// digits, non-UTF-8 output, and C0 controls (incl. NUL) are all errors.
pub fn percent_decode(input: &str, plus_as_space: bool) -> Result<String, DeeplinkError> {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hi = bytes.get(i + 1);
                let lo = bytes.get(i + 2);
                let (hi, lo) = match (hi, lo) {
                    (Some(hi), Some(lo)) => (*hi, *lo),
                    _ => return Err(DeeplinkError::InvalidPercentEncoding(input.to_owned())),
                };
                let value = match (hex_val(hi), hex_val(lo)) {
                    (Some(hi_val), Some(lo_val)) => hi_val * 16 + lo_val,
                    _ => return Err(DeeplinkError::InvalidPercentEncoding(input.to_owned())),
                };
                out.push(value);
                i += 3;
            }
            b'+' if plus_as_space => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    if out.iter().any(|byte| *byte < 0x20) {
        return Err(DeeplinkError::ControlCharacter);
    }
    String::from_utf8(out).map_err(|_| DeeplinkError::InvalidUtf8)
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Parses a query string (`a=1&b=two+words`) into ordered pairs. `+` means
/// space, `%XX` is decoded, a bare `key` has an empty value, empty parts
/// (`&&`, trailing `&`) are skipped, and a key may be empty (`=v`). More than
/// [`MAX_QUERY_PAIRS`] pairs is [`DeeplinkError::TooLong`].
pub fn parse_query(query: &str) -> Result<Vec<(String, String)>, DeeplinkError> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let mut pairs = Vec::new();
    for part in query.split('&') {
        if part.is_empty() {
            continue;
        }
        let (raw_key, raw_value) = match part.split_once('=') {
            Some((key, value)) => (key, value),
            None => (part, ""),
        };
        pairs.push((
            percent_decode(raw_key, true)?,
            percent_decode(raw_value, true)?,
        ));
    }
    if pairs.len() > MAX_QUERY_PAIRS {
        return Err(DeeplinkError::TooLong("query"));
    }
    Ok(pairs)
}

// ── Parsing ───────────────────────────────────────────────────────────────

/// Whether `text` opens with the `zug://` scheme (case-insensitive).
pub fn is_deeplink(text: &str) -> bool {
    text.get(..SCHEME_PREFIX)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("zug://"))
}

/// Parses one `zug://` URI into an action. Leading/trailing whitespace is
/// trimmed; a `#fragment` suffix is ignored (fragments are caller-local and
/// never part of the command); path segments are percent-decoded with `+`
/// kept literal, query pairs with `+` as space.
pub fn parse_deeplink(uri: &str) -> Result<DeeplinkAction, DeeplinkError> {
    let uri = uri.trim();
    if uri.is_empty() {
        return Err(DeeplinkError::EmptyUri);
    }
    if uri.len() > MAX_URI_BYTES {
        return Err(DeeplinkError::TooLong("uri"));
    }
    let Some(sep) = uri.find("://") else {
        return Err(DeeplinkError::MissingScheme);
    };
    let scheme = &uri[..sep];
    if !scheme.eq_ignore_ascii_case(SCHEME) {
        return Err(DeeplinkError::WrongScheme(scheme.to_ascii_lowercase()));
    }
    let rest = &uri[sep + 3..];
    let rest = rest.split('#').next().unwrap_or_default();
    let (path, query) = match rest.find('?') {
        Some(idx) => (&rest[..idx], Some(&rest[idx + 1..])),
        None => (rest, None),
    };
    let raw_segments: Vec<&str> = path.split('/').filter(|seg| !seg.is_empty()).collect();
    let segments: Vec<String> = raw_segments
        .iter()
        .map(|seg| percent_decode(seg, false))
        .collect::<Result<Vec<_>, _>>()?;
    let args = match query {
        Some(query) => parse_query(query)?,
        None => Vec::new(),
    };

    let Some(host) = segments.first() else {
        return Ok(DeeplinkAction::Open { args });
    };
    let host = host.to_ascii_lowercase();
    let tail = &segments[1..];
    match host.as_str() {
        "command" => {
            let Some(extension) = tail.first() else {
                return Err(DeeplinkError::MissingSegment("command extension"));
            };
            let Some(command) = tail.get(1) else {
                return Err(DeeplinkError::MissingSegment("command name"));
            };
            if tail.len() > 2 {
                return Err(DeeplinkError::TooManySegments {
                    host,
                    found: tail.len(),
                });
            }
            if extension.is_empty() || command.is_empty() {
                return Err(DeeplinkError::EmptySegment("command"));
            }
            Ok(DeeplinkAction::Command {
                extension: extension.clone(),
                command: command.clone(),
                args,
            })
        }
        "ai" => {
            if !tail.is_empty() {
                return Err(DeeplinkError::TooManySegments {
                    host,
                    found: tail.len(),
                });
            }
            let prompt = args
                .iter()
                .find(|(key, _)| key == "prompt" || key == "q")
                .map(|(_, value)| value.clone());
            let Some(prompt) = prompt else {
                return Err(DeeplinkError::MissingPrompt);
            };
            if prompt.trim().is_empty() {
                return Err(DeeplinkError::EmptyPrompt);
            }
            if prompt.len() > MAX_PROMPT_BYTES {
                return Err(DeeplinkError::TooLong("prompt"));
            }
            Ok(DeeplinkAction::AskAi { prompt, args })
        }
        "snippet" => {
            let Some(name) = tail.first() else {
                return Err(DeeplinkError::MissingSegment("snippet name"));
            };
            if tail.len() > 1 {
                return Err(DeeplinkError::TooManySegments {
                    host,
                    found: tail.len(),
                });
            }
            if name.is_empty() {
                return Err(DeeplinkError::EmptySegment("snippet name"));
            }
            Ok(DeeplinkAction::Snippet {
                name: name.clone(),
                args,
            })
        }
        "open" => {
            if !tail.is_empty() {
                return Err(DeeplinkError::TooManySegments {
                    host,
                    found: tail.len(),
                });
            }
            Ok(DeeplinkAction::Open { args })
        }
        _ => Err(DeeplinkError::UnknownHost(host)),
    }
}

/// Finds the first `zug://` entry in `argv` and parses it. Returns `None`
/// when there is no deeplink argument (a plain second launch).
pub fn argv_to_deeplink(argv: &[String]) -> Option<Result<DeeplinkAction, DeeplinkError>> {
    argv.iter()
        .find(|arg| is_deeplink(arg.trim()))
        .map(|arg| parse_deeplink(arg))
}

// ── Dispatch ──────────────────────────────────────────────────────────────

/// What the launcher should do for a parsed action. Pure data: the GPUI view
/// and the extension/command runners consume this.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutcomeKind {
    /// Run the extension command `extension`/`command` with `args`.
    RunCommand {
        extension: String,
        command: String,
        args: Vec<(String, String)>,
    },
    /// Open Quick AI seeded with `prompt`.
    AskAi { prompt: String },
    /// Open the snippet named `name` in the search box.
    OpenSnippet { name: String },
    /// Just show the launcher window.
    ShowLauncher,
}

/// Dispatch result: the routed [`OutcomeKind`], the search-box `query_seed`
/// to prefill (`None` for [`OutcomeKind::ShowLauncher`]), and a one-line
/// `summary` for the footer/toast (truncated at [`MAX_SUMMARY_CHARS`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeeplinkOutcome {
    pub kind: OutcomeKind,
    pub query_seed: Option<String>,
    pub summary: String,
}

/// Routes a parsed action. No side effects: it only names what should happen.
pub fn dispatch(action: DeeplinkAction) -> DeeplinkOutcome {
    match action {
        DeeplinkAction::Command {
            extension,
            command,
            args,
        } => DeeplinkOutcome {
            summary: summarize(&format!("Run {extension}/{command}")),
            kind: OutcomeKind::RunCommand {
                extension,
                command: command.clone(),
                args,
            },
            query_seed: Some(command),
        },
        DeeplinkAction::AskAi { prompt, .. } => DeeplinkOutcome {
            summary: summarize(&format!("Ask AI: {prompt}")),
            kind: OutcomeKind::AskAi {
                prompt: prompt.clone(),
            },
            query_seed: Some(prompt),
        },
        DeeplinkAction::Snippet { name, .. } => DeeplinkOutcome {
            summary: summarize(&format!("Open snippet {name}")),
            kind: OutcomeKind::OpenSnippet { name: name.clone() },
            query_seed: Some(name),
        },
        DeeplinkAction::Open { .. } => DeeplinkOutcome {
            summary: "Show Zug launcher".to_owned(),
            kind: OutcomeKind::ShowLauncher,
            query_seed: None,
        },
    }
}

fn summarize(text: &str) -> String {
    if text.chars().count() <= MAX_SUMMARY_CHARS {
        text.to_owned()
    } else {
        let mut truncated: String = text.chars().take(MAX_SUMMARY_CHARS - 1).collect();
        truncated.push('…');
        truncated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn parses_command_deeplinks() {
        let action = parse_deeplink("zug://command/window-management/toggle-hdr?a=1&args=b=2")
            .expect("command link");
        assert_eq!(
            action,
            DeeplinkAction::Command {
                extension: "window-management".to_owned(),
                command: "toggle-hdr".to_owned(),
                args: vec![
                    ("a".to_owned(), "1".to_owned()),
                    ("args".to_owned(), "b=2".to_owned()),
                ],
            }
        );
        assert_eq!(action.host(), "command");
        assert_eq!(action.first_arg("a"), Some("1"));
    }

    #[test]
    fn parses_ai_deeplinks_with_query_decoding() {
        let action = parse_deeplink("zug://ai?prompt=hello+world%21").expect("ai link");
        assert_eq!(
            action,
            DeeplinkAction::AskAi {
                prompt: "hello world!".to_owned(),
                args: vec![("prompt".to_owned(), "hello world!".to_owned())],
            }
        );
        // `q=` is an alias, and `+` in the query means space.
        let alias = parse_deeplink("zug://ai?q=fix+my+code").expect("alias link");
        assert_eq!(
            alias,
            DeeplinkAction::AskAi {
                prompt: "fix my code".to_owned(),
                args: vec![("q".to_owned(), "fix my code".to_owned())],
            }
        );
    }

    #[test]
    fn parses_snippet_and_open_links() {
        assert_eq!(
            parse_deeplink("zug://snippet/greeting").expect("snippet"),
            DeeplinkAction::Snippet {
                name: "greeting".to_owned(),
                args: vec![],
            }
        );
        assert_eq!(
            parse_deeplink("zug://").expect("bare"),
            DeeplinkAction::Open { args: vec![] }
        );
        assert_eq!(
            parse_deeplink("zug://open?view=launcher").expect("open"),
            DeeplinkAction::Open {
                args: vec![("view".to_owned(), "launcher".to_owned())],
            }
        );
    }

    #[test]
    fn scheme_and_host_are_case_insensitive() {
        let action = parse_deeplink("ZUG://AI?prompt=Hi").expect("uppercase");
        assert_eq!(
            action,
            DeeplinkAction::AskAi {
                prompt: "Hi".to_owned(),
                args: vec![("prompt".to_owned(), "Hi".to_owned())],
            }
        );
        assert!(is_deeplink("ZUG://snippet/x"));
        assert!(!is_deeplink("https://example.com"));
        assert!(!is_deeplink("zugx://snippet/x"));
    }

    #[test]
    fn path_segments_decode_plus_as_literal_and_keep_slashes() {
        let action = parse_deeplink("zug://snippet/hello+world%2Fteam").expect("path decode");
        assert_eq!(
            action,
            DeeplinkAction::Snippet {
                name: "hello+world/team".to_owned(),
                args: vec![],
            }
        );
    }

    #[test]
    fn fragments_are_ignored_and_whitespace_trimmed() {
        let action = parse_deeplink("  zug://snippet/hi#local  ").expect("fragment");
        assert_eq!(
            action,
            DeeplinkAction::Snippet {
                name: "hi".to_owned(),
                args: vec![],
            }
        );
    }

    #[test]
    fn duplicate_keys_and_bare_keys_survive() {
        let action = parse_deeplink("zug://command/e/c?args=a&args=b&flag").expect("dupes");
        assert_eq!(
            action.args(),
            [
                ("args".to_owned(), "a".to_owned()),
                ("args".to_owned(), "b".to_owned()),
                ("flag".to_owned(), String::new()),
            ]
        );
    }

    #[test]
    fn rejects_unknown_hosts_and_wrong_schemes() {
        assert_eq!(
            parse_deeplink("zug://window-management/toggle-hdr"),
            Err(DeeplinkError::UnknownHost("window-management".to_owned()))
        );
        assert_eq!(
            parse_deeplink("https://command/e/c"),
            Err(DeeplinkError::WrongScheme("https".to_owned()))
        );
        assert_eq!(
            parse_deeplink("not a uri"),
            Err(DeeplinkError::MissingScheme)
        );
        assert_eq!(parse_deeplink(""), Err(DeeplinkError::EmptyUri));
        assert_eq!(
            parse_deeplink("zug://command/e/c").unwrap().host(),
            "command"
        );
    }

    #[test]
    fn rejects_missing_and_extra_segments() {
        assert_eq!(
            parse_deeplink("zug://command"),
            Err(DeeplinkError::MissingSegment("command extension"))
        );
        assert_eq!(
            parse_deeplink("zug://command/ext"),
            Err(DeeplinkError::MissingSegment("command name"))
        );
        assert_eq!(
            parse_deeplink("zug://command/ext/cmd/extra"),
            Err(DeeplinkError::TooManySegments {
                host: "command".to_owned(),
                found: 3,
            })
        );
        assert_eq!(
            parse_deeplink("zug://snippet"),
            Err(DeeplinkError::MissingSegment("snippet name"))
        );
        assert_eq!(
            parse_deeplink("zug://snippet/a/b"),
            Err(DeeplinkError::TooManySegments {
                host: "snippet".to_owned(),
                found: 2,
            })
        );
        assert_eq!(
            parse_deeplink("zug://ai/extra?prompt=x"),
            Err(DeeplinkError::TooManySegments {
                host: "ai".to_owned(),
                found: 1,
            })
        );
    }

    #[test]
    fn rejects_missing_and_empty_prompts() {
        assert_eq!(
            parse_deeplink("zug://ai"),
            Err(DeeplinkError::MissingPrompt)
        );
        assert_eq!(
            parse_deeplink("zug://ai?prompt="),
            Err(DeeplinkError::EmptyPrompt)
        );
        assert_eq!(
            parse_deeplink("zug://ai?prompt=+++"),
            Err(DeeplinkError::EmptyPrompt)
        );
        assert_eq!(
            parse_deeplink("zug://ai?other=x").unwrap_err().code(),
            "missing_prompt"
        );
    }

    #[test]
    fn rejects_bad_percent_encoding_and_non_utf8() {
        for bad in [
            "zug://ai?prompt=%zz",
            "zug://ai?prompt=%1",
            "zug://ai?prompt=100%",
            "zug://snippet/%zz",
        ] {
            let err = parse_deeplink(bad).expect_err(bad);
            assert_eq!(err.code(), "invalid_percent_encoding", "{bad}");
        }
        assert_eq!(
            parse_deeplink("zug://ai?prompt=%ff"),
            Err(DeeplinkError::InvalidUtf8)
        );
        assert_eq!(
            parse_deeplink("zug://snippet/%00nul"),
            Err(DeeplinkError::ControlCharacter)
        );
    }

    #[test]
    fn rejects_oversized_uris() {
        let big = format!("zug://snippet/{}", "a".repeat(MAX_URI_BYTES));
        assert_eq!(parse_deeplink(&big), Err(DeeplinkError::TooLong("uri")));
        let big_prompt = format!("zug://ai?prompt={}", "a".repeat(MAX_PROMPT_BYTES + 1));
        assert_eq!(
            parse_deeplink(&big_prompt),
            Err(DeeplinkError::TooLong("prompt"))
        );
        let big_query = format!("zug://snippet/x?{}", "k=v&".repeat(MAX_QUERY_PAIRS + 1));
        assert_eq!(
            parse_deeplink(&big_query),
            Err(DeeplinkError::TooLong("query"))
        );
    }

    #[test]
    fn percent_decode_unit_contract() {
        assert_eq!(percent_decode("%20", false).expect("space"), " ");
        assert_eq!(percent_decode("a+b", false).expect("plus"), "a+b");
        assert_eq!(percent_decode("a+b", true).expect("plus-query"), "a b");
        assert_eq!(percent_decode("caf%C3%A9", false).expect("utf8"), "café");
    }

    #[test]
    fn argv_to_deeplink_finds_the_first_zug_entry() {
        assert_eq!(argv_to_deeplink(&strings(&["zug.exe"])), None);
        let argv = strings(&[
            "zug.exe",
            "--deeplink",
            "zug://snippet/hi",
            "zug://ai?prompt=x",
        ]);
        assert_eq!(
            argv_to_deeplink(&argv),
            Some(Ok(DeeplinkAction::Snippet {
                name: "hi".to_owned(),
                args: vec![],
            }))
        );
        let invalid = strings(&["zug.exe", "zug://ai"]);
        assert_eq!(
            argv_to_deeplink(&invalid),
            Some(Err(DeeplinkError::MissingPrompt))
        );
    }

    #[test]
    fn dispatch_seeds_the_search_box_and_summarizes() {
        let command = dispatch(parse_deeplink("zug://command/wm/toggle-hdr").expect("parse"));
        assert_eq!(command.query_seed.as_deref(), Some("toggle-hdr"));
        assert_eq!(command.summary, "Run wm/toggle-hdr");
        assert_eq!(
            command.kind,
            OutcomeKind::RunCommand {
                extension: "wm".to_owned(),
                command: "toggle-hdr".to_owned(),
                args: vec![],
            }
        );

        let ai = dispatch(parse_deeplink("zug://ai?prompt=hi").expect("parse"));
        assert_eq!(ai.query_seed.as_deref(), Some("hi"));
        assert_eq!(ai.summary, "Ask AI: hi");
        assert_eq!(
            ai.kind,
            OutcomeKind::AskAi {
                prompt: "hi".to_owned()
            }
        );

        let snippet = dispatch(parse_deeplink("zug://snippet/hi").expect("parse"));
        assert_eq!(snippet.query_seed.as_deref(), Some("hi"));
        assert_eq!(snippet.summary, "Open snippet hi");
        assert_eq!(
            snippet.kind,
            OutcomeKind::OpenSnippet {
                name: "hi".to_owned()
            }
        );

        let open = dispatch(parse_deeplink("zug://open").expect("parse"));
        assert_eq!(open.query_seed, None);
        assert_eq!(open.kind, OutcomeKind::ShowLauncher);
    }

    #[test]
    fn dispatch_truncates_long_summaries() {
        // The prompt cap keeps summaries bounded, but a 4 KiB prompt would
        // still overflow a footer: exercise the truncation directly.
        let prompt = "a".repeat(MAX_SUMMARY_CHARS * 2);
        let outcome = dispatch(DeeplinkAction::AskAi {
            prompt,
            args: vec![],
        });
        assert_eq!(outcome.summary.chars().count(), MAX_SUMMARY_CHARS);
        assert!(outcome.summary.ends_with('…'));
    }

    // ── Pipe round trips ──────────────────────────────────────────────────

    #[test]
    fn deeplink_uri_survives_the_forward_framing() {
        use zug_platform::instance_lock::{decode_forwarded_args, encode_forwarded_args};

        let uris = [
            "zug://command/wm/toggle-hdr?a=1&args=b=2",
            "zug://ai?prompt=hello+world%21",
            "zug://snippet/hi",
            "zug://open",
        ];
        for uri in uris {
            let framed = encode_forwarded_args(&strings(&["--deeplink", uri])).expect("encode");
            let decoded = decode_forwarded_args(&framed).expect("decode");
            assert_eq!(decoded[1], uri);
            let parsed = parse_deeplink(&decoded[1]).expect("parse after pipe");
            assert_eq!(parse_deeplink(uri).expect("original"), parsed);
        }
    }

    #[cfg(windows)]
    #[test]
    fn deeplink_round_trips_over_the_real_named_pipe() {
        use zug_platform::instance_lock::{
            forward_to_primary_named, serve_forward_once, ForwardOutcome,
        };

        let pipe = format!(r"\\.\pipe\zug-test-deeplink-{}", std::process::id());
        let (tx, rx) = std::sync::mpsc::channel();
        let server_pipe = pipe.clone();
        let server = std::thread::spawn(move || {
            serve_forward_once(&server_pipe, move |args| {
                let _ = tx.send(args);
            })
        });

        let uri = "zug://ai?prompt=hello+world%21";
        let outcome =
            forward_to_primary_named(&pipe, &strings(&["--deeplink", uri])).expect("forward");
        assert_eq!(outcome, ForwardOutcome::Forwarded);
        let received = rx.recv().expect("primary received the frame");
        assert_eq!(received, vec!["--deeplink".to_owned(), uri.to_owned()]);
        let parsed = parse_deeplink(&received[1]).expect("parse forwarded uri");
        assert_eq!(
            parsed,
            DeeplinkAction::AskAi {
                prompt: "hello world!".to_owned(),
                args: vec![("prompt".to_owned(), "hello world!".to_owned())],
            }
        );
        server.join().expect("server thread").expect("serve once");
        let outcome = dispatch(parsed);
        assert_eq!(outcome.query_seed.as_deref(), Some("hello world!"));
    }
}
