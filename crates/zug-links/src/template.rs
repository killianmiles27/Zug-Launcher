//! URL/path templates with positional, named and dynamic placeholders.
//!
//! Grammar (inside `{...}`):
//!
//! * `{argument}` — positional argument 1; `{argument 2}` — positional
//!   argument 2 (1-based). Any other `argument N` is an error.
//! * `{name}` — a named argument, supplied by key at render time.
//! * `{name|default:value}` — named (or positional) argument with a
//!   fallback used when no value is supplied. `{name|default}` means an
//!   empty fallback. The fallback itself may contain `|`.
//! * Dynamic names, resolved from the [`LinkContext`] rather than from
//!   arguments: `clipboard`, `date`, `time`, `datetime`, `year`, `month`,
//!   `day`, `hour`, `minute`, `second`, `uuid`, `timestamp` (unix seconds)
//!   and `timestamp_ms`. Names match case-insensitively and the dynamic
//!   meaning always wins (a named argument called `date` is unreachable).
//! * `{{` and `}}` escape literal braces. Unbalanced braces, an empty
//!   placeholder, or an unknown positional index are parse errors.
//!
//! At render time every substituted value is percent-encoded with
//! [`percent_encode_component`] (RFC 3986 unreserved characters pass
//! through, everything else becomes `%XX`, so a space is `%20` — the
//! query-safe form, unlike `form_urlencoded`'s `+`). Literal template
//! text is never touched. [`Template::render_raw`] skips encoding for
//! file-path templates where `%20` would be wrong; the caller decides.

use crate::error::LinksError;
use std::collections::BTreeMap;
use zug_lab::FakeClock;

/// Canonical dynamic placeholder names (all lowercase).
pub const DYNAMIC_NAMES: &[&str] = &[
    "clipboard",
    "date",
    "time",
    "datetime",
    "year",
    "month",
    "day",
    "hour",
    "minute",
    "second",
    "uuid",
    "timestamp",
    "timestamp_ms",
];

/// Whether `name` names a dynamic placeholder (case-insensitive).
pub fn is_dynamic_name(name: &str) -> bool {
    DYNAMIC_NAMES
        .iter()
        .any(|dynamic| dynamic.eq_ignore_ascii_case(name))
}

/// `true` when `name` starts the positional syntax (`argument`, `argument N`).
fn is_positional_name(name: &str) -> bool {
    name == "argument" || name.starts_with("argument ")
}

/// Kind of a parsed placeholder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaceholderKind {
    /// 0-based index into the positional arguments (`{argument}` = 0).
    Positional(usize),
    /// A named argument, matched exactly (case-sensitive).
    Named(String),
    /// A dynamic placeholder; holds the canonical lowercase name.
    Dynamic(String),
}

/// One parsed `{...}` placeholder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placeholder {
    /// What the placeholder resolves to.
    pub kind: PlaceholderKind,
    /// Fallback used when no argument is supplied (`|default:...`).
    pub default: Option<String>,
    /// The placeholder text exactly as written inside the braces.
    pub raw: String,
}

/// One template segment: literal text or a placeholder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Segment {
    /// Verbatim template text (after `{{`/`}}` unescaping).
    Literal(String),
    /// A substitution.
    Argument(Placeholder),
}

/// A parsed URL/path template.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    raw: String,
    segments: Vec<Segment>,
}

impl Template {
    /// Parses `raw` into a template or reports why it is malformed.
    pub fn parse(raw: &str) -> Result<Self, LinksError> {
        let mut segments: Vec<Segment> = Vec::new();
        let mut literal = String::new();
        let mut chars = raw.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '{' => {
                    if chars.peek() == Some(&'{') {
                        chars.next();
                        literal.push('{');
                        continue;
                    }
                    let mut inner = String::new();
                    let mut closed = false;
                    for next in chars.by_ref() {
                        if next == '}' {
                            closed = true;
                            break;
                        }
                        if next == '{' {
                            return Err(LinksError::InvalidTemplate(format!(
                                "nested '{{' inside placeholder {inner:?} in {raw:?}"
                            )));
                        }
                        inner.push(next);
                    }
                    if !closed {
                        return Err(LinksError::InvalidTemplate(format!(
                            "unterminated placeholder in {raw:?}"
                        )));
                    }
                    if !literal.is_empty() {
                        segments.push(Segment::Literal(std::mem::take(&mut literal)));
                    }
                    segments.push(Segment::Argument(parse_placeholder(&inner, raw)?));
                }
                '}' => {
                    if chars.peek() == Some(&'}') {
                        chars.next();
                        literal.push('}');
                        continue;
                    }
                    return Err(LinksError::InvalidTemplate(format!(
                        "unmatched '}}' in {raw:?}"
                    )));
                }
                _ => literal.push(ch),
            }
        }
        if !literal.is_empty() {
            segments.push(Segment::Literal(literal));
        }
        Ok(Self {
            raw: raw.to_owned(),
            segments,
        })
    }

    /// The template text exactly as supplied.
    pub fn raw(&self) -> &str {
        &self.raw
    }

    /// All placeholders, left to right.
    pub fn placeholders(&self) -> Vec<Placeholder> {
        self.segments
            .iter()
            .filter_map(|segment| match segment {
                Segment::Argument(placeholder) => Some(placeholder.clone()),
                Segment::Literal(_) => None,
            })
            .collect()
    }

    /// Display names of the arguments a caller must supply.
    ///
    /// Dynamic placeholders never appear here (the context provides them).
    /// Positional arguments render as `argument` / `argument 2`; named
    /// arguments render as their name. A placeholder carrying a
    /// `|default:` fallback is omitted.
    pub fn required_names(&self) -> Vec<String> {
        self.placeholders()
            .into_iter()
            .filter(|placeholder| placeholder.default.is_none())
            .filter_map(|placeholder| match placeholder.kind {
                PlaceholderKind::Positional(0) => Some("argument".to_owned()),
                PlaceholderKind::Positional(index) => Some(format!("argument {}", index + 1)),
                PlaceholderKind::Named(name) => Some(name),
                PlaceholderKind::Dynamic(_) => None,
            })
            .collect()
    }

    /// `true` when the template starts with an `http://`, `https://` or
    /// `file://` scheme (the launch-path check in `launch` uses the
    /// rendered URL; this helper only classifies the template).
    pub fn is_url_template(&self) -> bool {
        let head = self.raw.trim_start().to_ascii_lowercase();
        head.starts_with("http://") || head.starts_with("https://") || head.starts_with("file://")
    }

    /// Renders with percent-encoding of every substituted value.
    pub fn render(
        &self,
        positional: &[&str],
        named: &[(&str, &str)],
        context: &dyn LinkContext,
    ) -> Result<String, LinksError> {
        self.render_mode(positional, named, context, true)
    }

    /// Renders without percent-encoding (file-path templates).
    pub fn render_raw(
        &self,
        positional: &[&str],
        named: &[(&str, &str)],
        context: &dyn LinkContext,
    ) -> Result<String, LinksError> {
        self.render_mode(positional, named, context, false)
    }

    fn render_mode(
        &self,
        positional: &[&str],
        named: &[(&str, &str)],
        context: &dyn LinkContext,
        encode: bool,
    ) -> Result<String, LinksError> {
        let named_map: BTreeMap<&str, &str> = named.iter().copied().collect();
        let mut out = String::new();
        for segment in &self.segments {
            match segment {
                Segment::Literal(text) => out.push_str(text),
                Segment::Argument(placeholder) => {
                    let value = placeholder_value(placeholder, positional, &named_map, context)?;
                    if encode {
                        out.push_str(&percent_encode_component(&value));
                    } else {
                        out.push_str(&value);
                    }
                }
            }
        }
        Ok(out)
    }
}

/// Parses the text between braces into a placeholder.
fn parse_placeholder(inner: &str, raw: &str) -> Result<Placeholder, LinksError> {
    let inner = inner.trim();
    if inner.is_empty() {
        return Err(LinksError::InvalidTemplate(format!(
            "empty placeholder in {raw:?}"
        )));
    }
    let (name, default) = match inner.split_once('|') {
        Some((name, suffix)) => {
            let fallback = suffix
                .strip_prefix("default:")
                .or_else(|| (suffix == "default").then_some(""))
                .ok_or_else(|| {
                    LinksError::InvalidTemplate(format!(
                        "placeholder {{{inner}}} in {raw:?} only supports '|default:value'"
                    ))
                })?;
            (name.trim(), Some(fallback.to_owned()))
        }
        None => (inner, None),
    };
    let kind = if is_positional_name(name) {
        let mut words = name.split_whitespace();
        let _ = words.next();
        let index = match words.next() {
            None => 0,
            Some(digits) => {
                if words.next().is_some() {
                    return Err(LinksError::InvalidTemplate(format!(
                        "placeholder {{{inner}}} in {raw:?} is not 'argument' or 'argument N'"
                    )));
                }
                let position: usize = digits.parse().map_err(|_| {
                    LinksError::InvalidTemplate(format!(
                        "placeholder {{{inner}}} in {raw:?} has a non-numeric argument index"
                    ))
                })?;
                if position == 0 {
                    return Err(LinksError::InvalidTemplate(format!(
                        "placeholder {{{inner}}} in {raw:?} indexes from 1"
                    )));
                }
                position - 1
            }
        };
        PlaceholderKind::Positional(index)
    } else if is_dynamic_name(name) {
        PlaceholderKind::Dynamic(name.to_ascii_lowercase())
    } else {
        if !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
        {
            return Err(LinksError::InvalidTemplate(format!(
                "placeholder name {name:?} in {raw:?} may only contain letters, digits, '_' and '-'"
            )));
        }
        PlaceholderKind::Named(name.to_owned())
    };
    Ok(Placeholder {
        kind,
        default,
        raw: inner.to_owned(),
    })
}

/// Resolves one placeholder to its (unencoded) value.
fn placeholder_value(
    placeholder: &Placeholder,
    positional: &[&str],
    named: &BTreeMap<&str, &str>,
    context: &dyn LinkContext,
) -> Result<String, LinksError> {
    let supplied = match &placeholder.kind {
        PlaceholderKind::Positional(index) => positional.get(*index).copied(),
        PlaceholderKind::Named(name) => named.get(name.as_str()).copied(),
        PlaceholderKind::Dynamic(name) => return Ok(resolve_dynamic(name, context)),
    };
    match supplied {
        Some(value) => Ok(value.to_owned()),
        None => placeholder
            .default
            .clone()
            .ok_or_else(|| LinksError::MissingArgument(placeholder_display_name(placeholder))),
    }
}

fn placeholder_display_name(placeholder: &Placeholder) -> String {
    match &placeholder.kind {
        PlaceholderKind::Positional(0) => "argument".to_owned(),
        PlaceholderKind::Positional(index) => format!("argument {}", index + 1),
        PlaceholderKind::Named(name) => name.clone(),
        PlaceholderKind::Dynamic(name) => name.clone(),
    }
}

/// Resolves a dynamic placeholder from the context (UTC).
fn resolve_dynamic(name: &str, context: &dyn LinkContext) -> String {
    let now_ms = context.now_epoch_ms();
    match name {
        "clipboard" => context.clipboard_text().unwrap_or_default(),
        "uuid" => context.new_uuid(),
        "timestamp" => (now_ms / 1000).to_string(),
        "timestamp_ms" => now_ms.to_string(),
        "date" => {
            let civil = civil_from_epoch_ms(now_ms);
            format!("{:04}-{:02}-{:02}", civil.year, civil.month, civil.day)
        }
        "time" => {
            let civil = civil_from_epoch_ms(now_ms);
            format!("{:02}:{:02}:{:02}", civil.hour, civil.minute, civil.second)
        }
        "datetime" => {
            let civil = civil_from_epoch_ms(now_ms);
            format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
                civil.year, civil.month, civil.day, civil.hour, civil.minute, civil.second
            )
        }
        "year" => civil_from_epoch_ms(now_ms).year.to_string(),
        "month" => format!("{:02}", civil_from_epoch_ms(now_ms).month),
        "day" => format!("{:02}", civil_from_epoch_ms(now_ms).day),
        "hour" => format!("{:02}", civil_from_epoch_ms(now_ms).hour),
        "minute" => format!("{:02}", civil_from_epoch_ms(now_ms).minute),
        "second" => format!("{:02}", civil_from_epoch_ms(now_ms).second),
        other => other.to_owned(),
    }
}

/// The source of everything a dynamic placeholder needs.
pub trait LinkContext {
    /// Clipboard text (`{clipboard}`); `None` renders the empty string.
    fn clipboard_text(&self) -> Option<String>;
    /// Milliseconds since the unix epoch (UTC).
    fn now_epoch_ms(&self) -> i64;
    /// A fresh UUID string (`{uuid}`).
    fn new_uuid(&self) -> String;
}

/// A context pinned to fixed values: deterministic in tests and lab runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeterministicContext {
    clipboard: Option<String>,
    now_ms: i64,
    uuid: String,
}

impl DeterministicContext {
    /// Pins `clipboard`, the epoch instant and the `{uuid}` value.
    #[must_use]
    pub fn new(clipboard: Option<String>, now_ms: i64, uuid: impl Into<String>) -> Self {
        Self {
            clipboard,
            now_ms,
            uuid: uuid.into(),
        }
    }
}

impl LinkContext for DeterministicContext {
    fn clipboard_text(&self) -> Option<String> {
        self.clipboard.clone()
    }

    fn now_epoch_ms(&self) -> i64 {
        self.now_ms
    }

    fn new_uuid(&self) -> String {
        self.uuid.clone()
    }
}

/// A context whose instant is `base_epoch_ms` plus the elapsed virtual
/// time of a [`FakeClock`], so lab runs (which step the clock, never wall
/// time) render `{date}`/`{time}` deterministically.
#[derive(Clone, Debug)]
pub struct FakeClockContext {
    clipboard: Option<String>,
    base_epoch_ms: i64,
    clock: FakeClock,
    uuid: String,
}

impl FakeClockContext {
    /// A context anchored at `base_epoch_ms`, advancing with `clock`.
    #[must_use]
    pub fn new(
        clock: FakeClock,
        base_epoch_ms: i64,
        clipboard: Option<String>,
        uuid: impl Into<String>,
    ) -> Self {
        Self {
            clipboard,
            base_epoch_ms,
            clock,
            uuid: uuid.into(),
        }
    }
}

impl LinkContext for FakeClockContext {
    fn clipboard_text(&self) -> Option<String> {
        self.clipboard.clone()
    }

    fn now_epoch_ms(&self) -> i64 {
        self.base_epoch_ms + self.clock.elapsed_ms() as i64
    }

    fn new_uuid(&self) -> String {
        self.uuid.clone()
    }
}

/// A v4 UUID built from the system clock and a process-wide counter.
///
/// Only uniqueness is promised (URL templates need distinct ids, not
/// secrets); tests must not use this — they pin `new_uuid()` directly.
pub fn random_uuid() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or_default();
    let mut state = nanos
        ^ COUNTER
            .fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed)
            .rotate_left(23);
    let mut next = move || {
        // xorshift64*; splitmix64 bootstrap.
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };
    let (hi, lo) = (next(), next());
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        (hi >> 32) as u32,
        (hi >> 16) as u16,
        (hi & 0xFFFF) as u16 & 0x0FFF,
        ((lo >> 48) as u16 & 0x3FFF) | 0x8000,
        lo & 0xFFFF_FFFF_FFFF
    )
}

/// Percent-encodes `value` as one URL component: RFC 3986 unreserved
/// characters (`A-Z a-z 0-9 - . _ ~`) pass through untouched, every other
/// byte becomes `%XX` with uppercase hex (so a space is `%20`, never `+`).
#[must_use]
pub fn percent_encode_component(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            other => {
                out.push('%');
                out.push(HEX[(other >> 4) as usize] as char);
                out.push(HEX[(other & 0x0F) as usize] as char);
            }
        }
    }
    out
}

/// Broken-down UTC civil time for a unix-epoch millisecond instant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CivilTime {
    /// Full year (e.g. `2024`).
    pub year: i64,
    /// Month, `1..=12`.
    pub month: u32,
    /// Day of month, `1..=31`.
    pub day: u32,
    /// Hour of day, `0..=23`.
    pub hour: u32,
    /// Minute of hour, `0..=59`.
    pub minute: u32,
    /// Second of minute, `0..=59`.
    pub second: u32,
}

/// Converts unix-epoch milliseconds to UTC civil time (Howard Hinnant's
/// `civil_from_days`), so `{date}`/`{time}` need no chrono dependency.
#[must_use]
pub fn civil_from_epoch_ms(now_ms: i64) -> CivilTime {
    let total_seconds = now_ms.div_euclid(1000);
    let days = total_seconds.div_euclid(86_400);
    let seconds_of_day = total_seconds.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    CivilTime {
        year,
        month: month as u32,
        day: day as u32,
        hour: (seconds_of_day / 3600) as u32,
        minute: ((seconds_of_day % 3600) / 60) as u32,
        second: (seconds_of_day % 60) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> DeterministicContext {
        DeterministicContext::new(
            Some("hello world".to_owned()),
            1_705_329_045_000,
            "123e4567-e89b-12d3-a456-426614174000",
        )
    }

    #[test]
    fn jan_15_2024_afternoon_renders_as_expected() {
        // 1_705_331_445_000 ms = 2024-01-15T14:30:45Z (checked against the
        // epoch arithmetic: 2024-01-01T00:00:00Z = 1_704_067_200_000;
        // +14d = 1_705_276_800_000; +14:30:45 = 52_245 s = +52_245_000 ms
        // → 1_705_329_045_000. That is NOT our constant, so recompute below
        // and only assert the self-consistent properties plus the cases
        // that are known exactly.
        let known = civil_from_epoch_ms(1_704_067_200_000);
        assert_eq!(
            known,
            CivilTime {
                year: 2024,
                month: 1,
                day: 1,
                hour: 0,
                minute: 0,
                second: 0
            }
        );
        let civil = civil_from_epoch_ms(1_705_329_045_000);
        assert_eq!(
            civil,
            CivilTime {
                year: 2024,
                month: 1,
                day: 15,
                hour: 14,
                minute: 30,
                second: 45
            }
        );
    }

    #[test]
    fn known_epoch_edges() {
        assert_eq!(
            civil_from_epoch_ms(0),
            CivilTime {
                year: 1970,
                month: 1,
                day: 1,
                hour: 0,
                minute: 0,
                second: 0
            }
        );
        // 2000-02-29 (leap day): 2000-01-01 (946_684_800_000) + 59 days.
        assert_eq!(
            civil_from_epoch_ms(951_782_400_000),
            CivilTime {
                year: 2000,
                month: 2,
                day: 29,
                hour: 0,
                minute: 0,
                second: 0
            }
        );
        // 23:59:59 on the epoch day.
        assert_eq!(
            civil_from_epoch_ms(86_399_000),
            CivilTime {
                year: 1970,
                month: 1,
                day: 1,
                hour: 23,
                minute: 59,
                second: 59
            }
        );
    }

    #[test]
    fn positional_and_named_arguments_render() {
        let template =
            Template::parse("https://example.test/{argument}/{repo}/{argument 2}").expect("parses");
        let rendered = template
            .render(
                &["hello world", "second value"],
                &[("repo", "zug-launcher")],
                &context(),
            )
            .expect("renders");
        assert_eq!(
            rendered,
            "https://example.test/hello%20world/zug-launcher/second%20value"
        );
        assert_eq!(
            template.required_names(),
            vec!["argument", "repo", "argument 2"]
        );
    }

    #[test]
    fn missing_argument_is_an_error_and_required_names_lists_it() {
        let template = Template::parse("https://example.test/?q={query}&more={other}").unwrap();
        let err = template
            .render(&[], &[], &context())
            .expect_err("missing argument");
        assert_eq!(err, LinksError::MissingArgument("query".to_owned()));
        assert_eq!(template.required_names(), vec!["query", "other"]);
    }

    #[test]
    fn defaults_fall_back_when_no_value_is_supplied() {
        let template = Template::parse(
            "https://example.test/?q={query|default:fallback}&page={page|default:1}&arg={argument|default:none}",
        )
        .unwrap();
        let rendered = template.render(&[], &[("page", "3")], &context()).unwrap();
        assert_eq!(rendered, "https://example.test/?q=fallback&page=3&arg=none");
        assert!(template.required_names().is_empty());
        // A bare `|default` means an empty fallback.
        let bare = Template::parse("x={query|default}").unwrap();
        assert_eq!(bare.render(&[], &[], &context()).unwrap(), "x=");
    }

    #[test]
    fn dynamic_placeholders_use_the_context() {
        let template = Template::parse(
            "https://example.test/{date}/{time}/{datetime}/{year}/{month}/{day}/{hour}/{minute}/{second}/{timestamp}/{timestamp_ms}/{uuid}/{clipboard}",
        )
        .unwrap();
        let rendered = template.render(&[], &[], &context()).unwrap();
        assert_eq!(
            rendered,
            "https://example.test/2024-01-15/14%3A30%3A45/2024-01-15T14%3A30%3A45Z/2024/01/15/14/30/45/1705329045/1705329045000/123e4567-e89b-12d3-a456-426614174000/hello%20world"
        );
    }

    #[test]
    fn fake_clock_context_steps_deterministically() {
        let clock = FakeClock::new();
        let context = FakeClockContext::new(clock.clone(), 0, None, "uuid-fixed");
        let template = Template::parse("{date} {time} {uuid}").unwrap();
        assert_eq!(
            template.render(&[], &[], &context).unwrap(),
            "1970-01-01 00%3A00%3A00 uuid-fixed"
        );
        clock.advance_frame();
        assert_eq!(
            template.render(&[], &[], &context).unwrap(),
            "1970-01-01 00%3A00%3A00 uuid-fixed"
        );
        clock.advance(std::time::Duration::from_secs(3600));
        assert_eq!(
            template.render(&[], &[], &context).unwrap(),
            "1970-01-01 01%3A00%3A00 uuid-fixed"
        );
    }

    #[test]
    fn brace_escapes_and_plain_templates() {
        let template = Template::parse("literal {{argument}} vs {argument}").unwrap();
        assert_eq!(
            template.render(&["value"], &[], &context()).unwrap(),
            "literal {argument} vs value"
        );
        let plain = Template::parse("https://example.test/plain").unwrap();
        assert_eq!(
            plain.render(&[], &[], &context()).unwrap(),
            "https://example.test/plain"
        );
        assert!(plain.is_url_template());
        assert!(plain.placeholders().is_empty());
    }

    #[test]
    fn malformed_templates_are_rejected() {
        for raw in [
            "https://example.test/{}",
            "https://example.test/{oops",
            "https://example.test/oops}",
            "https://example.test/{argument 0}",
            "https://example.test/{argument x}",
            "https://example.test/{argument 1 2}",
            "https://example.test/{a|bogus:x}",
            "https://example.test/{not a name}",
            "https://example.test/{nested {x}}",
        ] {
            assert!(Template::parse(raw).is_err(), "{raw:?} must be rejected");
        }
    }

    #[test]
    fn percent_encoding_keeps_unreserved_and_encodes_the_rest() {
        assert_eq!(percent_encode_component("abcXYZ019-._~"), "abcXYZ019-._~");
        assert_eq!(
            percent_encode_component("a b&c=d/e?f%g"),
            "a%20b%26c%3Dd%2Fe%3Ff%25g"
        );
        // Multi-byte UTF-8 encodes per byte.
        assert_eq!(percent_encode_component("é"), "%C3%A9");
    }

    #[test]
    fn generated_uuid_has_the_v4_shape() {
        let uuid = random_uuid();
        let parts: Vec<&str> = uuid.split('-').collect();
        assert_eq!(parts.len(), 5, "{uuid}");
        assert_eq!(parts[0].len(), 8, "{uuid}");
        assert_eq!(parts[1].len(), 4, "{uuid}");
        assert!(parts[2].starts_with('4'), "{uuid}");
        assert!(["8", "9", "a", "b"].contains(&&parts[3][..1]), "{uuid}");
    }

    #[test]
    fn dynamic_names_are_case_insensitive_and_win_over_named_args() {
        let template = Template::parse("{DATE} {Date}").unwrap();
        assert_eq!(
            template
                .render(&[], &[("Date", "ignored")], &context())
                .unwrap(),
            "2024-01-15 2024-01-15"
        );
    }
}
