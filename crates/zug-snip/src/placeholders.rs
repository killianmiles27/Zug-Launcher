//! Dynamic placeholder engine (SNIP-02).
//!
//! Purely testable: every input arrives through [`PlaceholderContext`]
//! — clipboard text, selection, arguments, environment overrides,
//! counters, window/app names, file selection, browser tab, a fixed
//! [`chrono::DateTime<Utc>`] (from `FakeClock` in lab) and a seedable
//! RNG. No Win32, no wall time, no I/O.
//!
//! Syntax: `{name arg1 key=value | modifier | modifier}`. The first
//! token names the placeholder, `key=value` tokens are parameters
//! (double quotes group spaces), a single `|` starts the modifier
//! chain applied left to right.
//!
//! Supported placeholders: `cursor`, `clipboard [offset]`,
//! `snippet <name>` (recursive, cycle-guarded), `date` / `time` /
//! `datetime` / `day` (`format=` chrono spec, `offset=` days,
//! `locale=`), `uuid`, `selection`, `argument <name>
//! [default=..] [options=a,b,..]`, `calculator`, `browser-tab`,
//! `env <NAME>`, `random <min> <max>`, `counter <name>`,
//! `window-title`, `app-name`, `file-selection`.
//! Modifiers: `uppercase`, `lowercase`, `trim`, `percent-encode`,
//! `json-stringify`, `raw`, `slug`, `camelCase`, `snake_case`,
//! `base64`, `sha256`.

use std::collections::HashMap;
use std::fmt;

use chrono::{DateTime, Duration, TimeZone, Utc};

use crate::util::{
    base64_encode, camel_case, percent_encode, sha256_hex, slug, snake_case, SplitMix64,
};

/// Maximum `{snippet}` recursion depth (cycle guard).
pub const MAX_SNIPPET_DEPTH: usize = 16;

/// Inputs every placeholder reads from.
#[derive(Clone, Debug)]
pub struct PlaceholderContext {
    /// Clipboard text (`{clipboard}`).
    pub clipboard: String,
    /// "Now" for `{date}`/`{time}`/`{datetime}`/`{day}`.
    pub now: DateTime<Utc>,
    /// Current text selection.
    pub selection: String,
    /// `{argument}` values by name.
    pub arguments: HashMap<String, String>,
    /// Environment variable overrides (fallback: real process env).
    pub env: HashMap<String, String>,
    /// `{counter}` store, mutated as counters increment.
    pub counters: HashMap<String, u64>,
    /// Foreground window title (`{window-title}`).
    pub window_title: String,
    /// Foreground app name (`{app-name}`).
    pub app_name: String,
    /// Explorer file selection, one path per line.
    pub file_selection: Vec<String>,
    /// Active browser tab title, if any (`{browser-tab}`).
    pub browser_tab: Option<String>,
    /// Snippet templates by name for `{snippet name}` recursion.
    pub snippets: HashMap<String, String>,
    /// Input text for `{calculator}` (falls back to selection, then
    /// clipboard when it parses as an expression).
    pub calculator_input: String,
    /// Seed for `{random}` / `{uuid}` (deterministic in tests).
    pub rng_seed: u64,
}

impl Default for PlaceholderContext {
    fn default() -> Self {
        Self {
            clipboard: String::new(),
            now: Utc.with_ymd_and_hms(2024, 1, 15, 10, 30, 0).unwrap(),
            selection: String::new(),
            arguments: HashMap::new(),
            env: HashMap::new(),
            counters: HashMap::new(),
            window_title: String::new(),
            app_name: String::new(),
            file_selection: Vec::new(),
            browser_tab: None,
            snippets: HashMap::new(),
            calculator_input: String::new(),
            rng_seed: 42,
        }
    }
}

/// Expanded template: output text plus the `{cursor}` position
/// (character offset into the text, `None` when absent).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExpandedTemplate {
    /// Output text.
    pub text: String,
    /// `{cursor}` character offset, if the template placed one.
    pub cursor: Option<usize>,
}

/// Why expansion failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaceError {
    /// Unknown placeholder name.
    UnknownPlaceholder { name: String },
    /// Bad/missing arguments for a placeholder.
    BadArgs { name: String, detail: String },
    /// Unknown modifier.
    UnknownModifier { modifier: String },
    /// `{snippet}` cycle (a snippet expands itself).
    Cycle { chain: Vec<String> },
    /// `{snippet}` recursion exceeded the depth guard.
    DepthLimit { chain: Vec<String> },
    /// `{calculator}` could not evaluate its input.
    Calculator { detail: String },
}

impl fmt::Display for PlaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownPlaceholder { name } => write!(f, "unknown placeholder {{{name}}}"),
            Self::BadArgs { name, detail } => write!(f, "bad arguments for {{{name}}}: {detail}"),
            Self::UnknownModifier { modifier } => write!(f, "unknown modifier | {modifier}"),
            Self::Cycle { chain } => write!(f, "snippet cycle: {}", chain.join(" -> ")),
            Self::DepthLimit { chain } => {
                write!(f, "snippet recursion over depth: {}", chain.join(" -> "))
            }
            Self::Calculator { detail } => write!(f, "calculator: {detail}"),
        }
    }
}

impl std::error::Error for PlaceError {}

// ── Tokenizing ──

/// Split `text` into tokens on spaces, honouring double quotes
/// (`key="some value"` keeps its space).
fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in text.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ch if ch.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            ch => current.push(ch),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Split one placeholder body (`name args | mod1 | mod2`) into
/// (head tokens, modifier names).
fn split_body(body: &str) -> (Vec<String>, Vec<String>) {
    let mut head = String::new();
    let mut modifiers = Vec::new();
    let mut in_head = true;
    for part in body.split('|') {
        if in_head {
            head = part.to_owned();
            in_head = false;
        } else {
            modifiers.push(part.trim().to_owned());
        }
    }
    (tokenize(&head), modifiers)
}

/// Positional args + `key=value` params from a token list.
struct Params {
    positional: Vec<String>,
    named: HashMap<String, String>,
}

impl Params {
    fn parse(tokens: &[String]) -> Self {
        let mut positional = Vec::new();
        let mut named = HashMap::new();
        for token in tokens {
            if let Some((key, value)) = token.split_once('=') {
                if !key.is_empty()
                    && key
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
                {
                    named.insert(key.to_ascii_lowercase(), value.to_owned());
                    continue;
                }
            }
            positional.push(token.clone());
        }
        Self { positional, named }
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.named.get(key).map(String::as_str)
    }

    fn positional(&self, index: usize) -> Option<&str> {
        self.positional.get(index).map(String::as_str)
    }
}

// ── Calculator ──

/// Evaluates a small arithmetic expression (`+ - * / % ^`,
/// parentheses, unary minus, decimals). No functions, no variables:
/// the input is user text from the snippet context, never code.
const MAX_CALC_DEPTH: usize = 64;

/// Evaluates an arithmetic snippet expression safely (bounded recursion).
pub fn evaluate_calculator(input: &str) -> Result<String, PlaceError> {
    let mut parser = CalcParser {
        chars: input.chars().filter(|ch| !ch.is_whitespace()).collect(),
        pos: 0,
        depth: 0,
    };
    let value = parser.expression()?;
    if parser.pos != parser.chars.len() {
        return Err(PlaceError::Calculator {
            detail: format!("unexpected character {:?}", parser.chars[parser.pos]),
        });
    }
    Ok(format_number(value))
}

fn format_number(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 {
            "Infinity".to_owned()
        } else {
            "-Infinity".to_owned()
        };
    }
    if (value - value.trunc()).abs() < f64::EPSILON && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        let text = format!("{value:.6}");
        let trimmed = text.trim_end_matches('0').trim_end_matches('.');
        trimmed.to_owned()
    }
}

struct CalcParser {
    chars: Vec<char>,
    pos: usize,
    depth: usize,
}

impl CalcParser {
    fn enter(&mut self) -> Result<(), PlaceError> {
        if self.depth >= MAX_CALC_DEPTH {
            return Err(self.error("calculator expression exceeds maximum nesting depth"));
        }
        self.depth += 1;
        Ok(())
    }

    fn exit(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek();
        if ch.is_some() {
            self.pos += 1;
        }
        ch
    }

    fn error(&self, detail: &str) -> PlaceError {
        PlaceError::Calculator {
            detail: format!("{detail} at position {}", self.pos),
        }
    }

    fn expression(&mut self) -> Result<f64, PlaceError> {
        self.enter()?;
        let res = (|| {
            let mut value = self.term()?;
            loop {
                match self.peek() {
                    Some('+') => {
                        self.bump();
                        value += self.term()?;
                    }
                    Some('-') => {
                        self.bump();
                        value -= self.term()?;
                    }
                    _ => return Ok(value),
                }
            }
        })();
        self.exit();
        res
    }

    fn term(&mut self) -> Result<f64, PlaceError> {
        let mut value = self.factor()?;
        loop {
            match self.peek() {
                Some('*') => {
                    self.bump();
                    value *= self.factor()?;
                }
                Some('/') => {
                    self.bump();
                    value /= self.factor()?;
                }
                Some('%') => {
                    self.bump();
                    value %= self.factor()?;
                }
                _ => return Ok(value),
            }
        }
    }

    fn factor(&mut self) -> Result<f64, PlaceError> {
        self.enter()?;
        let res = (|| {
            let base = self.atom()?;
            if self.peek() == Some('^') {
                self.bump();
                let exponent = self.factor()?;
                return Ok(base.powf(exponent));
            }
            Ok(base)
        })();
        self.exit();
        res
    }

    fn atom(&mut self) -> Result<f64, PlaceError> {
        match self.bump() {
            Some('-') => {
                self.enter()?;
                let res = self.atom().map(|v| -v);
                self.exit();
                res
            }
            Some('+') => {
                self.enter()?;
                let res = self.atom();
                self.exit();
                res
            }
            Some('(') => {
                let value = self.expression()?;
                if self.bump() != Some(')') {
                    return Err(self.error("expected ')'"));
                }
                Ok(value)
            }
            Some(ch) if ch.is_ascii_digit() || ch == '.' => {
                let mut text = String::new();
                text.push(ch);
                let mut seen_dot = ch == '.';
                let mut seen_digit = ch.is_ascii_digit();
                while let Some(next) = self.peek() {
                    if next.is_ascii_digit() {
                        seen_digit = true;
                        text.push(next);
                        self.bump();
                    } else if next == '.' && !seen_dot {
                        seen_dot = true;
                        text.push(next);
                        self.bump();
                    } else {
                        break;
                    }
                }
                if !seen_digit {
                    return Err(self.error("expected a number"));
                }
                text.parse::<f64>()
                    .map_err(|_| self.error(&format!("invalid number {text:?}")))
            }
            Some(ch) => Err(self.error(&format!("unexpected character {ch:?}"))),
            None => Err(self.error("unexpected end of expression")),
        }
    }
}

// ── Modifiers ──

/// Applies one modifier to `text`.
fn apply_modifier(text: &str, modifier: &str) -> Result<String, PlaceError> {
    match modifier {
        "uppercase" => Ok(text.to_uppercase()),
        "lowercase" => Ok(text.to_lowercase()),
        "trim" => Ok(text.trim().to_owned()),
        "percent-encode" => Ok(percent_encode(text)),
        "json-stringify" => Ok(serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned())),
        "raw" => Ok(text.to_owned()),
        "slug" => Ok(slug(text)),
        "camelCase" => Ok(camel_case(text)),
        "snake_case" => Ok(snake_case(text)),
        "base64" => Ok(base64_encode(text.as_bytes())),
        "sha256" => Ok(sha256_hex(text.as_bytes())),
        other => Err(PlaceError::UnknownModifier {
            modifier: other.to_owned(),
        }),
    }
}

// ── Date / locale ──

/// Month names for the supported `locale=` values (chrono formats
/// in English; we re-map the English names after formatting).
fn locale_names(locale: &str) -> Option<([&'static str; 12], [&'static str; 7])> {
    match locale.trim().to_ascii_lowercase().as_str() {
        "en-us" | "en-gb" | "en" => Some((
            [
                "January",
                "February",
                "March",
                "April",
                "May",
                "June",
                "July",
                "August",
                "September",
                "October",
                "November",
                "December",
            ],
            [
                "Sunday",
                "Monday",
                "Tuesday",
                "Wednesday",
                "Thursday",
                "Friday",
                "Saturday",
            ],
        )),
        "de-de" | "de" => Some((
            [
                "Januar",
                "Februar",
                "März",
                "April",
                "Mai",
                "Juni",
                "Juli",
                "August",
                "September",
                "Oktober",
                "November",
                "Dezember",
            ],
            [
                "Sonntag",
                "Montag",
                "Dienstag",
                "Mittwoch",
                "Donnerstag",
                "Freitag",
                "Samstag",
            ],
        )),
        "fr-fr" | "fr" => Some((
            [
                "janvier",
                "février",
                "mars",
                "avril",
                "mai",
                "juin",
                "juillet",
                "août",
                "septembre",
                "octobre",
                "novembre",
                "décembre",
            ],
            [
                "dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi",
            ],
        )),
        "es-es" | "es" => Some((
            [
                "enero",
                "febrero",
                "marzo",
                "abril",
                "mayo",
                "junio",
                "julio",
                "agosto",
                "septiembre",
                "octubre",
                "noviembre",
                "diciembre",
            ],
            [
                "domingo",
                "lunes",
                "martes",
                "miércoles",
                "jueves",
                "viernes",
                "sábado",
            ],
        )),
        _ => None,
    }
}

/// Formats `at` with a chrono `format=` (default per placeholder
/// kind) and re-maps month/weekday names for `locale=`.
fn format_date(kind: &str, params: &Params, at: DateTime<Utc>) -> Result<String, PlaceError> {
    let default_format = match kind {
        "date" => "%Y-%m-%d",
        "time" => "%H:%M:%S",
        "datetime" => "%Y-%m-%d %H:%M:%S",
        "day" => "%A",
        _ => "%Y-%m-%d",
    };
    let format = params.get("format").unwrap_or(default_format);
    let mut text = String::new();
    if std::fmt::write(&mut text, format_args!("{}", at.format(format))).is_err() {
        return Err(PlaceError::BadArgs {
            name: kind.to_owned(),
            detail: format!("invalid date format {format:?}"),
        });
    }
    if let Some(locale) = params.get("locale") {
        let Some((months, weekdays)) = locale_names(locale) else {
            return Err(PlaceError::BadArgs {
                name: kind.to_owned(),
                detail: format!("unsupported locale {locale:?} (en-us, de-de, fr-fr, es-es)"),
            });
        };
        for (index, english) in [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ]
        .iter()
        .enumerate()
        {
            text = text.replace(english, months[index]);
        }
        for (index, english) in [
            "Sunday",
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
        ]
        .iter()
        .enumerate()
        {
            text = text.replace(english, weekdays[index]);
        }
    }
    Ok(text)
}

/// Parses `offset=` as whole days (`+3`, `-1`, `2`).
fn parse_offset(params: &Params, kind: &str) -> Result<Duration, PlaceError> {
    let Some(raw) = params.get("offset") else {
        return Ok(Duration::zero());
    };
    let days: i64 = raw.trim().parse().map_err(|_| PlaceError::BadArgs {
        name: kind.to_owned(),
        detail: format!("offset must be whole days, got {raw:?}"),
    })?;
    Duration::try_days(days).ok_or_else(|| PlaceError::BadArgs {
        name: kind.to_owned(),
        detail: format!("day offset out of range: {raw:?}"),
    })
}

// ── Expansion ──

/// One pass of expansion with its snippet-recursion stack.
struct Expansion<'a> {
    ctx: &'a mut PlaceholderContext,
    rng: SplitMix64,
    cursor: Option<usize>,
    stack: Vec<String>,
}

impl<'a> Expansion<'a> {
    fn expand_inner(
        &mut self,
        template: &str,
        out: &mut String,
        out_chars: &mut usize,
    ) -> Result<(), PlaceError> {
        let mut rest = template;
        while let Some(open) = rest.find('{') {
            out.push_str(&rest[..open]);
            *out_chars += rest[..open].chars().count();
            let after_open = &rest[open + 1..];
            let Some(close) = after_open.find('}') else {
                // Unbalanced brace: emit it verbatim and stop parsing.
                out.push_str(&rest[open..]);
                *out_chars += rest[open..].chars().count();
                return Ok(());
            };
            let body = &after_open[..close];
            let (tokens, modifiers) = split_body(body);
            let Some(name) = tokens.first() else {
                out.push_str(&rest[open..open + close + 2]);
                *out_chars += close + 2;
                rest = &after_open[close + 1..];
                continue;
            };
            let params = Params::parse(&tokens[1..]);
            let mut value = self.expand_placeholder(name, &params)?;
            for modifier in &modifiers {
                value = apply_modifier(&value, modifier)?;
            }
            // A nested {cursor} reports the offset in the final text:
            // keep the first one seen.
            if value.is_empty() && name == "cursor" && self.cursor.is_none() {
                self.cursor = Some(*out_chars);
            }
            out.push_str(&value);
            *out_chars += value.chars().count();
            rest = &after_open[close + 1..];
        }
        out.push_str(rest);
        *out_chars += rest.chars().count();
        Ok(())
    }

    fn expand_placeholder(&mut self, name: &str, params: &Params) -> Result<String, PlaceError> {
        match name {
            "cursor" => Ok(String::new()),
            "selection" => Ok(self.ctx.selection.clone()),
            "window-title" => Ok(self.ctx.window_title.clone()),
            "app-name" => Ok(self.ctx.app_name.clone()),
            "file-selection" => Ok(self.ctx.file_selection.join("\n")),
            "browser-tab" => Ok(self.ctx.browser_tab.clone().unwrap_or_default()),
            "clipboard" => self.clipboard_offset(params),
            "uuid" => Ok(self.rng.next_uuid_v4()),
            "random" => self.random_value(params),
            "counter" => self.counter_value(params),
            "env" => self.env_value(params),
            "argument" => self.argument_value(params),
            "snippet" => self.snippet_value(params),
            "calculator" => self.calculator_value(),
            "date" | "time" | "datetime" | "day" => self.date_value(name, params),
            other => Err(PlaceError::UnknownPlaceholder {
                name: other.to_owned(),
            }),
        }
    }

    fn clipboard_offset(&self, params: &Params) -> Result<String, PlaceError> {
        let Some(raw) = params.positional(0) else {
            return Ok(self.ctx.clipboard.clone());
        };
        let offset: i64 = raw.parse().map_err(|_| PlaceError::BadArgs {
            name: "clipboard".to_owned(),
            detail: format!("offset must be an integer, got {raw:?}"),
        })?;
        let chars: Vec<char> = self.ctx.clipboard.chars().collect();
        let len = chars.len() as i64;
        let start = if offset >= 0 {
            offset.min(len)
        } else {
            (len + offset).clamp(0, len)
        };
        Ok(chars[start as usize..].iter().collect())
    }

    fn random_value(&mut self, params: &Params) -> Result<String, PlaceError> {
        let (min_raw, max_raw) = (
            params.positional(0).unwrap_or("0"),
            params.positional(1).unwrap_or("100"),
        );
        let min: i64 = min_raw.parse().map_err(|_| PlaceError::BadArgs {
            name: "random".to_owned(),
            detail: format!("min must be an integer, got {min_raw:?}"),
        })?;
        let max: i64 = max_raw.parse().map_err(|_| PlaceError::BadArgs {
            name: "random".to_owned(),
            detail: format!("max must be an integer, got {max_raw:?}"),
        })?;
        Ok(self.rng.next_inclusive(min, max).to_string())
    }

    fn counter_value(&mut self, params: &Params) -> Result<String, PlaceError> {
        let Some(label) = params.positional(0) else {
            return Err(PlaceError::BadArgs {
                name: "counter".to_owned(),
                detail: "a counter name is required".to_owned(),
            });
        };
        let entry = self.ctx.counters.entry(label.to_owned()).or_insert(0);
        *entry += 1;
        Ok(entry.to_string())
    }

    fn env_value(&self, params: &Params) -> Result<String, PlaceError> {
        let Some(key) = params.positional(0) else {
            return Err(PlaceError::BadArgs {
                name: "env".to_owned(),
                detail: "a variable name is required".to_owned(),
            });
        };
        if let Some(value) = self.ctx.env.get(key) {
            return Ok(value.clone());
        }
        Ok(std::env::var(key).unwrap_or_default())
    }

    fn argument_value(&self, params: &Params) -> Result<String, PlaceError> {
        let Some(arg_name) = params.positional(0) else {
            return Err(PlaceError::BadArgs {
                name: "argument".to_owned(),
                detail: "an argument name is required".to_owned(),
            });
        };
        let value = self
            .ctx
            .arguments
            .get(arg_name)
            .cloned()
            .or_else(|| params.get("default").map(str::to_owned))
            .unwrap_or_default();
        if let Some(options) = params.get("options") {
            // Options are advisory (a chooser in the UI); a value
            // outside the list still expands verbatim.
            let _ = options.split(',').collect::<Vec<_>>();
        }
        Ok(value)
    }

    fn snippet_value(&mut self, params: &Params) -> Result<String, PlaceError> {
        let Some(snippet_name) = params.positional(0) else {
            return Err(PlaceError::BadArgs {
                name: "snippet".to_owned(),
                detail: "a snippet name is required".to_owned(),
            });
        };
        // Cycle guard: a snippet that (transitively) expands itself.
        if self.stack.iter().any(|name| name == snippet_name) {
            let mut chain = self.stack.clone();
            chain.push(snippet_name.to_owned());
            return Err(PlaceError::Cycle { chain });
        }
        if self.stack.len() >= MAX_SNIPPET_DEPTH {
            let mut chain = self.stack.clone();
            chain.push(snippet_name.to_owned());
            return Err(PlaceError::DepthLimit { chain });
        }
        let Some(template) = self.ctx.snippets.get(snippet_name).cloned() else {
            return Err(PlaceError::BadArgs {
                name: "snippet".to_owned(),
                detail: format!("unknown snippet {snippet_name:?}"),
            });
        };
        self.stack.push(snippet_name.to_owned());
        let mut nested = String::new();
        let mut nested_chars = 0usize;
        let result = self.expand_inner(&template, &mut nested, &mut nested_chars);
        self.stack.pop();
        result?;
        Ok(nested)
    }

    fn calculator_value(&self) -> Result<String, PlaceError> {
        let input = if !self.ctx.calculator_input.trim().is_empty() {
            self.ctx.calculator_input.clone()
        } else if !self.ctx.selection.trim().is_empty() {
            self.ctx.selection.clone()
        } else {
            self.ctx.clipboard.clone()
        };
        evaluate_calculator(&input)
    }

    fn date_value(&self, kind: &str, params: &Params) -> Result<String, PlaceError> {
        let delta = parse_offset(params, kind)?;
        let at = self
            .ctx
            .now
            .checked_add_signed(delta)
            .ok_or_else(|| PlaceError::BadArgs {
                name: kind.to_owned(),
                detail: "date with offset out of representable range".to_owned(),
            })?;
        format_date(kind, params, at)
    }
}

/// Expands every `{placeholder}` in `template` using `ctx`.
/// `{cursor}` yields an empty string and records its character
/// offset in [`ExpandedTemplate::cursor`]; `{env}` falls back to
/// the real environment when the context has no override.
pub fn expand(
    template: &str,
    ctx: &mut PlaceholderContext,
) -> Result<ExpandedTemplate, PlaceError> {
    let mut expansion = Expansion {
        rng: SplitMix64::new(ctx.rng_seed),
        ctx,
        cursor: None,
        stack: Vec::new(),
    };
    let mut text = String::new();
    let mut chars = 0usize;
    expansion.expand_inner(template, &mut text, &mut chars)?;
    Ok(ExpandedTemplate {
        text,
        cursor: expansion.cursor,
    })
}

/// Convenience: expand and return only the text.
pub fn expand_text(template: &str, ctx: &mut PlaceholderContext) -> Result<String, PlaceError> {
    expand(template, ctx).map(|expanded| expanded.text)
}

/// `now` derived from a [`zug_lab::FakeClock`]: the clock's virtual
/// elapsed time added to `anchor` (lab instances never read wall
/// time for snippets either).
pub fn now_from_fake_clock(anchor: DateTime<Utc>, clock: &zug_lab::FakeClock) -> DateTime<Utc> {
    anchor + Duration::milliseconds(clock.elapsed_ms() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> PlaceholderContext {
        PlaceholderContext::default()
    }

    #[test]
    fn clipboard_and_offset() {
        let mut c = ctx();
        c.clipboard = "hello world".to_owned();
        assert_eq!(expand_text("{clipboard}", &mut c).unwrap(), "hello world");
        assert_eq!(expand_text("{clipboard 6}", &mut c).unwrap(), "world");
        assert_eq!(expand_text("{clipboard -5}", &mut c).unwrap(), "world");
        assert_eq!(expand_text("{clipboard 99}", &mut c).unwrap(), "");
        assert!(expand_text("{clipboard abc}", &mut c)
            .unwrap_err()
            .to_string()
            .contains("clipboard"));
    }

    #[test]
    fn cursor_records_char_offset() {
        let mut c = ctx();
        let expanded = expand("hi {cursor} there", &mut c).unwrap();
        assert_eq!(expanded.text, "hi  there");
        assert_eq!(expanded.cursor, Some(3));
        let no_cursor = expand("plain", &mut c).unwrap();
        assert_eq!(no_cursor.cursor, None);
    }

    #[test]
    fn dates_use_ctx_now_not_wall_time() {
        let mut c = ctx(); // 2024-01-15 10:30:00 UTC
        assert_eq!(expand_text("{date}", &mut c).unwrap(), "2024-01-15");
        assert_eq!(expand_text("{time}", &mut c).unwrap(), "10:30:00");
        assert_eq!(
            expand_text("{datetime}", &mut c).unwrap(),
            "2024-01-15 10:30:00"
        );
        assert_eq!(expand_text("{day}", &mut c).unwrap(), "Monday");
        assert_eq!(expand_text("{day offset=1}", &mut c).unwrap(), "Tuesday");
        assert_eq!(
            expand_text("{date format=%Y/%m/%d}", &mut c).unwrap(),
            "2024/01/15"
        );
        assert_eq!(
            expand_text("{date locale=de-de format=%B}", &mut c).unwrap(),
            "Januar"
        );
        assert!(expand_text("{date locale=xx-xx}", &mut c)
            .unwrap_err()
            .to_string()
            .contains("locale"));
    }

    #[test]
    fn uuid_is_v4_shaped_and_seeded() {
        let mut a = ctx();
        let mut b = ctx();
        let first = expand_text("{uuid}", &mut a).unwrap();
        assert_eq!(first, expand_text("{uuid}", &mut b).unwrap());
        assert_eq!(first.len(), 36);
        assert!(first.split('-').nth(2).unwrap().starts_with('4'));
    }

    #[test]
    fn random_is_seeded_and_in_range() {
        let mut a = ctx();
        let mut b = ctx();
        let va = expand_text("{random 1 6}", &mut a)
            .unwrap()
            .parse::<i64>()
            .unwrap();
        let vb = expand_text("{random 1 6}", &mut b)
            .unwrap()
            .parse::<i64>()
            .unwrap();
        assert_eq!(va, vb);
        assert!((1..=6).contains(&va));
        assert_eq!(expand_text("{random 7 7}", &mut a).unwrap(), "7");
    }

    #[test]
    fn counter_increments_deterministically() {
        let mut c = ctx();
        assert_eq!(expand_text("{counter visits}", &mut c).unwrap(), "1");
        assert_eq!(expand_text("{counter visits}", &mut c).unwrap(), "2");
        assert_eq!(expand_text("{counter other}", &mut c).unwrap(), "1");
    }

    #[test]
    fn env_prefers_ctx_override_then_process_env() {
        let mut c = ctx();
        c.env
            .insert("ZUG_TEST_SNIP".to_owned(), "override".to_owned());
        assert_eq!(
            expand_text("{env ZUG_TEST_SNIP}", &mut c).unwrap(),
            "override"
        );
        assert_eq!(
            expand_text("{env ZUG_MISSING_SNIP_XYZ}", &mut c).unwrap(),
            ""
        );
        assert!(expand_text("{env}", &mut c).is_err());
    }

    #[test]
    fn argument_default_and_options() {
        let mut c = ctx();
        c.arguments.insert("name".to_owned(), "Ada".to_owned());
        assert_eq!(expand_text("{argument name}", &mut c).unwrap(), "Ada");
        assert_eq!(
            expand_text("{argument name default=World}", &mut c).unwrap(),
            "Ada"
        );
        assert_eq!(
            expand_text("{argument mood default=happy}", &mut c).unwrap(),
            "happy"
        );
        assert_eq!(
            expand_text("{argument mood default=happy options=happy,sad}", &mut c).unwrap(),
            "happy"
        );
        assert!(expand_text("{argument}", &mut c).is_err());
    }

    #[test]
    fn snippet_recursion_and_cycle_guard() {
        let mut c = ctx();
        c.snippets
            .insert("inner".to_owned(), "i-{selection}".to_owned());
        c.snippets
            .insert("outer".to_owned(), "o-{snippet inner}".to_owned());
        c.selection = "S".to_owned();
        assert_eq!(expand_text("{snippet outer}", &mut c).unwrap(), "o-i-S");
        // Self-cycle and mutual cycle are refused, not hung.
        c.snippets
            .insert("loop".to_owned(), "x {snippet loop}".to_owned());
        let err = expand_text("{snippet loop}", &mut c).unwrap_err();
        assert!(matches!(err, PlaceError::Cycle { .. }), "{err}");
        c.snippets.insert("a".to_owned(), "{snippet b}".to_owned());
        c.snippets.insert("b".to_owned(), "{snippet a}".to_owned());
        assert!(matches!(
            expand_text("{snippet a}", &mut c).unwrap_err(),
            PlaceError::Cycle { .. }
        ));
        assert!(expand_text("{snippet missing}", &mut c).is_err());
    }

    #[test]
    fn snippet_depth_guard_stops_long_chains() {
        let mut c = ctx();
        for i in 0..40 {
            c.snippets
                .insert(format!("s{i}"), format!("{{snippet s{}}}", i + 1));
        }
        c.snippets.insert("s40".to_owned(), "end".to_owned());
        assert!(matches!(
            expand_text("{snippet s0}", &mut c).unwrap_err(),
            PlaceError::DepthLimit { .. }
        ));
    }

    #[test]
    fn window_app_file_and_tab_placeholders() {
        let mut c = ctx();
        c.window_title = "doc.md — Editor".to_owned();
        c.app_name = "Notepad".to_owned();
        c.file_selection = vec!["C:\\a.txt".to_owned(), "C:\\b.txt".to_owned()];
        c.browser_tab = Some("Tabs".to_owned());
        assert_eq!(
            expand_text("{window-title}", &mut c).unwrap(),
            "doc.md — Editor"
        );
        assert_eq!(expand_text("{app-name}", &mut c).unwrap(), "Notepad");
        assert_eq!(
            expand_text("{file-selection}", &mut c).unwrap(),
            "C:\\a.txt\nC:\\b.txt"
        );
        assert_eq!(expand_text("{browser-tab}", &mut c).unwrap(), "Tabs");
        c.browser_tab = None;
        assert_eq!(expand_text("{browser-tab}", &mut c).unwrap(), "");
    }

    #[test]
    fn calculator_arithmetic() {
        assert_eq!(evaluate_calculator("2 + 3 * 4").unwrap(), "14");
        assert_eq!(evaluate_calculator("(2 + 3) * 4").unwrap(), "20");
        assert_eq!(evaluate_calculator("2^10").unwrap(), "1024");
        assert_eq!(evaluate_calculator("7 / 2").unwrap(), "3.5");
        assert_eq!(evaluate_calculator("-5 + 3").unwrap(), "-2");
        assert_eq!(evaluate_calculator("10 % 3").unwrap(), "1");
        assert!(evaluate_calculator("2 +").is_err());
        assert!(evaluate_calculator("abc").is_err());
        assert!(evaluate_calculator("2 ** 3").is_err());

        let mut c = ctx();
        c.calculator_input = "2*21".to_owned();
        assert_eq!(expand_text("{calculator}", &mut c).unwrap(), "42");
        c.selection = "3+4".to_owned();
        c.calculator_input.clear();
        assert_eq!(expand_text("{calculator}", &mut c).unwrap(), "7");
    }

    #[test]
    fn modifiers_apply_left_to_right() {
        let mut c = ctx();
        c.clipboard = " Hello World ".to_owned();
        assert_eq!(
            expand_text("{clipboard | trim | uppercase}", &mut c).unwrap(),
            "HELLO WORLD"
        );
        assert_eq!(
            expand_text("{clipboard | trim | lowercase}", &mut c).unwrap(),
            "hello world"
        );
        assert_eq!(
            expand_text("{clipboard | trim | slug}", &mut c).unwrap(),
            "hello-world"
        );
        assert_eq!(
            expand_text("{clipboard | trim | snake_case}", &mut c).unwrap(),
            "hello_world"
        );
        assert_eq!(
            expand_text("{clipboard | trim | camelCase}", &mut c).unwrap(),
            "helloWorld"
        );
        assert_eq!(
            expand_text("{selection | percent-encode}", &mut c).unwrap(),
            ""
        );
        c.selection = "a b".to_owned();
        assert_eq!(
            expand_text("{selection | percent-encode}", &mut c).unwrap(),
            "a%20b"
        );
        assert_eq!(
            expand_text("{selection | json-stringify}", &mut c).unwrap(),
            "\"a b\""
        );
        assert_eq!(expand_text("{selection | raw}", &mut c).unwrap(), "a b");
        assert_eq!(expand_text("{selection | base64}", &mut c).unwrap(), "YSBi");
        assert_eq!(
            expand_text("{selection | sha256}", &mut c).unwrap(),
            sha256_hex(b"a b")
        );
        assert!(expand_text("{selection | bogus}", &mut c).is_err());
    }

    #[test]
    fn unknown_placeholder_and_unbalanced_braces() {
        let mut c = ctx();
        assert!(matches!(
            expand_text("{nope}", &mut c).unwrap_err(),
            PlaceError::UnknownPlaceholder { .. }
        ));
        // An unbalanced brace is literal text, never an error.
        assert_eq!(expand_text("price: {5", &mut c).unwrap(), "price: {5");
        assert_eq!(expand_text("{}", &mut c).unwrap(), "{}");
    }

    #[test]
    fn fake_clock_anchor_moves_dates() {
        let clock = zug_lab::FakeClock::new();
        clock.advance(std::time::Duration::from_secs(86_400));
        let now = now_from_fake_clock(Utc.with_ymd_and_hms(2024, 1, 15, 0, 0, 0).unwrap(), &clock);
        let mut c = ctx();
        c.now = now;
        assert_eq!(expand_text("{date}", &mut c).unwrap(), "2024-01-16");
    }

    #[test]
    fn malformed_date_format_offset_and_deep_calc_do_not_panic() {
        let mut c = ctx();
        assert!(matches!(
            expand_text("{date format=%Q}", &mut c),
            Err(PlaceError::BadArgs { .. })
        ));
        assert!(matches!(
            expand_text("{date offset=999999999999}", &mut c),
            Err(PlaceError::BadArgs { .. })
        ));
        let deep = format!("{}1{}", "(".repeat(128), ")".repeat(128));
        assert!(matches!(
            evaluate_calculator(&deep),
            Err(PlaceError::Calculator { .. })
        ));
        let deep_pow = "2^".repeat(128) + "2";
        assert!(matches!(
            evaluate_calculator(&deep_pow),
            Err(PlaceError::Calculator { .. })
        ));
    }
}
