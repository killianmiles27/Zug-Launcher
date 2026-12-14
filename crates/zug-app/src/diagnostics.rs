//! CORE-24 — Diagnostics panel.
//!
//! Everything the Settings > About diagnostics pane shows (and what
//! `'Copy Debug Report'` copies):
//!
//! * **Hotkey owner conflicts** — the `Alt+Space` combo text, whether
//!   it is currently installable, and the 1409 "already registered"
//!   conflict description naming the usual owners (Win32 never says
//!   *which* app owns the combo, so [`describe_hotkey_conflict`] names
//!   the candidates).
//! * **Hook health** — lab/dry-run state: whether hotkeys and keyboard
//!   hooks are allowed at all, plus the Start-Menu hook install status.
//!   (Read-only probes: building this report NEVER installs a hotkey or
//!   a hook.)
//! * **Index stats snapshot** — catalog size and favorites count.
//! * **Memory footprint** — [`process_memory_bytes`] (working set +
//!   private bytes via `GetProcessMemoryInfo`).
//! * **Log tail** — a bounded in-memory ring buffer ([`LogTail`],
//!   [`LOG_TAIL_CAPACITY`] lines); the report appends the dry-run log
//!   tail too. Lines are recorded through [`record_diagnostic`]; the
//!   About pane shows the same tail.
//!
//! One hard rule: **the report never carries secrets.** [`redact`] masks
//! secret-valued `key=value` pairs and `Bearer …` tokens, and
//! [`build_debug_report`]/[`copy_debug_report`] redact every line they
//! emit (including stored log lines — a line recorded with a secret is
//! still masked on the way out). Environment *values* are never printed,
//! only which keys are set.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::OnceLock;

use crate::start_menu::StartMenuHookStatus;

/// Bounded log-tail capacity in lines (ring buffer, oldest evicted).
pub const LOG_TAIL_CAPACITY: usize = 200;

/// `ERROR_HOTKEY_ALREADY_REGISTERED` (1409) — another app owns the combo.
pub const HOTKEY_CONFLICT_CODE: u32 = 1409;

// ── Hotkey conflict ──

/// The conflict description for the default `Alt+Space` combo, shown on
/// the diagnostics pane when the combo is already owned. Pure (no OS
/// call: probing installability would itself register the hotkey).
pub fn describe_hotkey_conflict() -> String {
    crate::hotkey::describe_conflict(crate::hotkey::default_def(), HOTKEY_CONFLICT_CODE)
}

// ── Hook / hotkey health ──

/// Read-only health of the hotkey/hook surface, without installing
/// anything (building a diagnostics report must never own a hotkey).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookHealth {
    /// Lab mode (`ZUG_LAB`/`--lab`): hotkeys and hooks are refused.
    pub lab_mode: bool,
    /// Dry-run (`ZUG_DRY_RUN=1` or lab): side effects are logged only.
    pub dry_run: bool,
    /// Whether a global hotkey may be installed right now.
    pub hotkeys_allowed: bool,
    /// Whether a keyboard hook may be installed right now.
    pub keyboard_hooks_allowed: bool,
    /// The Start-Menu hook install status for the current config.
    pub start_menu_hook: String,
}

impl HookHealth {
    /// Whether everything is suppressed (lab/dry-run).
    pub fn fully_suppressed(&self) -> bool {
        self.lab_mode || self.dry_run
    }
}

/// The current hotkey/hook health, probed without installing anything.
///
/// The Start-Menu hook entry only reflects the *policy* state: in lab
/// mode it is `SuppressedInLab` (proving `try_install` would refuse);
/// off-Windows or disabled it is `Disabled`. A live install is never
/// attempted from the report — that would own the hook as a side effect.
pub fn hook_health() -> HookHealth {
    let lab = zug_platform::lab_mode();
    let dry_run = zug_platform::dry_run_enabled();
    let start_menu_hook = if lab || !zug_platform::keyboard_hooks_allowed() {
        format!("{:?}", StartMenuHookStatus::SuppressedInLab)
    } else {
        "Disabled (Replace Start Menu not installed)".to_owned()
    };
    HookHealth {
        lab_mode: lab,
        dry_run,
        hotkeys_allowed: zug_platform::hotkeys_allowed(),
        keyboard_hooks_allowed: zug_platform::keyboard_hooks_allowed(),
        start_menu_hook,
    }
}

// ── Index stats ──

/// Index stats snapshot: catalog size, favorites, and the display budget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexStats {
    /// Catalog items (the unified root-search catalog).
    pub catalog_items: usize,
    /// Pinned favorites.
    pub favorites: usize,
    /// Display rows per query (the `MAX_DISPLAY_ROWS` budget).
    pub display_rows: usize,
}

/// The current index stats snapshot.
pub fn index_stats() -> IndexStats {
    IndexStats {
        catalog_items: crate::search::catalog_arc().len(),
        favorites: crate::search::favorite_ids().len(),
        display_rows: zug_search::MAX_DISPLAY_ROWS,
    }
}

// ── Memory ──

/// Process memory footprint in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessMemory {
    /// Working set (resident set) in bytes.
    pub working_set_bytes: u64,
    /// Private bytes (`PagefileUsage`) in bytes.
    pub private_bytes: u64,
}

/// This process's memory footprint, or `None` when it cannot be queried
/// (off-Windows or `GetProcessMemoryInfo` failed). Never panics.
pub fn process_memory_bytes() -> Option<ProcessMemory> {
    #[cfg(windows)]
    {
        use windows::Win32::System::ProcessStatus::{
            GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
        };
        use windows::Win32::System::Threading::GetCurrentProcess;
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        // SAFETY: `GetCurrentProcess()` is a pseudo-handle (no open/close);
        // `counters` points at valid storage for the call duration.
        let ok = unsafe {
            GetProcessMemoryInfo(GetCurrentProcess(), &mut counters as *mut _, counters.cb).is_ok()
        };
        if !ok {
            return None;
        }
        Some(ProcessMemory {
            working_set_bytes: counters.WorkingSetSize as u64,
            private_bytes: counters.PagefileUsage as u64,
        })
    }
    #[cfg(not(windows))]
    {
        None
    }
}

// ── Log tail ring buffer ──

/// A bounded in-memory log-tail ring buffer: keeps the newest
/// `capacity` lines, evicting the oldest. The diagnostics report (and
/// the About pane) renders from this tail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogTail {
    lines: VecDeque<String>,
    capacity: usize,
}

impl LogTail {
    pub fn new(capacity: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    /// Records one line, evicting the oldest when over capacity.
    pub fn record(&mut self, line: impl Into<String>) {
        self.lines.push_back(line.into());
        while self.lines.len() > self.capacity {
            self.lines.pop_front();
        }
    }

    /// The newest `n` lines, oldest first.
    pub fn tail(&self, n: usize) -> Vec<String> {
        let skip = self.lines.len().saturating_sub(n);
        self.lines.iter().skip(skip).cloned().collect()
    }

    /// All retained lines, oldest first.
    pub fn all(&self) -> Vec<String> {
        self.lines.iter().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }
}

impl Default for LogTail {
    fn default() -> Self {
        Self::new(LOG_TAIL_CAPACITY)
    }
}

/// The process-wide diagnostics log tail (mutex-guarded ring buffer).
pub fn global_log() -> &'static Mutex<LogTail> {
    static LOG: OnceLock<Mutex<LogTail>> = OnceLock::new();
    LOG.get_or_init(|| Mutex::new(LogTail::default()))
}

/// Records one line into the process-wide diagnostics log tail.
///
/// The line is redacted *on the way in* ([`redact`]), not only on the way
/// out, so the retained tail can never hold a secret, a search query,
/// clipboard text, or an absolute file path — whatever a future caller
/// hands us.
pub fn record_diagnostic(line: impl Into<String>) {
    let owned = line.into();
    let cleaned = redact(&owned);
    global_log()
        .lock()
        .expect("diagnostics log lock poisoned")
        .record(cleaned);
}

/// The newest `n` lines of the process-wide diagnostics log tail.
pub fn diagnostic_tail(n: usize) -> Vec<String> {
    global_log()
        .lock()
        .expect("diagnostics log lock poisoned")
        .tail(n)
}

// ── Redaction ──

/// Secret-ish key fragments (lowercase, matched as substrings of the
/// left-hand side of `key=value` / `key: value` pairs).
const SECRET_MARKERS: [&str; 13] = [
    "api_key",
    "api-key",
    "apikey",
    "secret",
    "token",
    "password",
    "passwd",
    "access_key",
    "private_key",
    "auth",
    "bearer",
    "session",
    "cookie",
];

/// Exact (lowercase) keys whose *values* are user content, never log
/// material: a search `query`, copied `text`, a calculator `answer`,
/// forwarded `args`, clipboard content, a prompt. Their values are
/// masked even though they are not credentials.
const SENSITIVE_KEYS: [&str; 9] = [
    "prompt",
    "query",
    "text",
    "answer",
    "input",
    "args",
    "arg",
    "clipboard",
    "content",
];

/// Masks secrets and user content in `line` so the debug report (and the
/// rolling `zug.log`, which routes through here) can never leak them.
///
/// Rules (all deterministic, no regex):
/// * absolute Windows paths (`C:\…`, `D:/…`, UNC `\\server\…`) →
///   `[path]`, and a leading home-directory prefix (`%USERPROFILE%`,
///   `%LOCALAPPDATA%`, …) → `<home>` so a username never survives;
/// * `Bearer <value>` → `Bearer [redacted]`;
/// * any whitespace-delimited token of the form `key=value` (or
///   `key: value` with `key` ending in `:`) whose key contains a
///   secret marker → `key=[redacted]`, where `key` keeps its original
///   case and separator; a quoted value (`text="two words"`) is masked
///   whole, spaces included (a backslash-escaped quote does not close
///   it). A bare sensitive `key:` value is free-form user content, so
///   it is masked to the next recognised key or the end of the line;
/// * `sk-…`/`sk_…` OpenAI-style tokens are masked wherever they appear.
///
/// Non-sensitive content is preserved verbatim. Stored log lines are
/// redacted on the way in (see [`record_diagnostic`]) and again on the
/// way out (see [`build_debug_report`]), so a line recorded *with* a
/// secret never reaches the report either.
pub fn redact(line: &str) -> String {
    // Paths first: a username inside a profile path is personal data,
    // and masking the path also covers `key=C:\…` forms below.
    let homed = mask_home_prefixes(line);
    let pathed = mask_windows_paths(&homed);
    let mut out = String::with_capacity(pathed.len());
    let mut rest = pathed.as_str();
    // Bearer tokens first (value runs to the next whitespace).
    while let Some((before, after)) = split_before_case_insensitive(rest, "bearer ") {
        out.push_str(&redact_key_values(before));
        out.push_str("Bearer [redacted]");
        let after = after.trim_start();
        let token_end = after.find(char::is_whitespace).unwrap_or(after.len());
        rest = &after[token_end..];
    }
    out.push_str(&redact_key_values(rest));
    // OpenAI-style token shapes anywhere they survived (e.g. inside a
    // JSON string without a `key=` pair nearby).
    mask_token_shapes(&out)
}

fn split_before_case_insensitive<'a>(s: &'a str, needle: &str) -> Option<(&'a str, &'a str)> {
    let lower = s.to_ascii_lowercase();
    let pos = lower.find(needle)?;
    let end = pos + needle.len();
    Some((&s[..pos], &s[end..]))
}

/// Replaces every occurrence of the user's home-directory prefixes
/// (`%USERPROFILE%`, `%LOCALAPPDATA%`, `%APPDATA%`, `%TEMP%`, in either
/// slash direction, ASCII-case-insensitively) with `<home>`, so a log
/// line can keep the useful tail of a path (`<home>\Zug\search.db`)
/// without ever naming the account.
fn mask_home_prefixes(line: &str) -> String {
    let mut out = line.to_owned();
    for var in ["USERPROFILE", "LOCALAPPDATA", "APPDATA", "TEMP"] {
        let Some(home) = std::env::var_os(var).filter(|value| !value.is_empty()) else {
            continue;
        };
        let home = home.to_string_lossy();
        for needle in [home.as_ref(), &home.replace('\\', "/")] {
            out = replace_ascii_case_insensitive(&out, needle, "<home>");
        }
    }
    out
}

fn replace_ascii_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return haystack.to_owned();
    }
    // `to_ascii_lowercase` preserves byte lengths, so offsets found in
    // the lowered copy are valid in the original.
    let lowered_haystack = haystack.to_ascii_lowercase();
    let lowered_needle = needle.to_ascii_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut rest = haystack;
    let mut rest_lowered = lowered_haystack.as_str();
    while let Some(pos) = rest_lowered.find(&lowered_needle) {
        out.push_str(&rest[..pos]);
        out.push_str(replacement);
        let advance = pos + needle.len();
        rest = &rest[advance..];
        rest_lowered = &rest_lowered[advance..];
    }
    out.push_str(rest);
    out
}

/// Masks absolute Windows paths (`X:\…`, `X:/…`, `\\server\share\…`)
/// wherever they start at a token boundary. A drive letter only counts
/// at a boundary, so `https://…` URLs and times are never mistaken for
/// paths. The span runs to the next whitespace or delimiter.
fn mask_windows_paths(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut copied_until = 0usize;
    let mut index = 0usize;
    let mut previous: Option<char> = None;
    let char_at = |offset: usize| line[offset..].chars().next();
    while index < line.len() {
        let Some(current) = char_at(index) else { break };
        let at_boundary = previous.is_none_or(|prev| {
            prev.is_whitespace()
                || matches!(prev, '(' | '"' | '\'' | '=' | '[' | '{' | ':' | ';' | ',')
        });
        let is_drive = current.is_ascii_alphabetic()
            && line[index + current.len_utf8()..].starts_with(':')
            && matches!(
                char_at(index + current.len_utf8() + 1),
                Some('\\') | Some('/')
            );
        let is_unc = line[index..].starts_with("\\\\")
            && matches!(char_at(index + 2), Some(next) if !next.is_whitespace());
        if at_boundary && (is_drive || is_unc) {
            // Skip the drive colon / leading `\\` so the delimiter
            // break below does not stop after the first component;
            // any later `:` (the `path: error` separator) still ends it.
            let mut end = index + 2;
            while end < line.len() {
                let Some(ch) = char_at(end) else { break };
                if ch.is_whitespace() {
                    // A spaced path (`C:\Users\Name Smith\file`) continues
                    // past the whitespace when a following fragment
                    // contains a path separator; see the helper.
                    match path_continues_after_spaces(line, end) {
                        Some(continued_end) => {
                            end = continued_end;
                            continue;
                        }
                        None => break,
                    }
                }
                if matches!(ch, '"' | '\'' | ',' | ';' | ')' | ']' | '}' | ':') {
                    break;
                }
                end += ch.len_utf8();
            }
            out.push_str(&line[copied_until..index]);
            out.push_str("[path]");
            copied_until = end;
            index = end;
            previous = line[..end].chars().last();
            continue;
        }
        previous = Some(current);
        index += current.len_utf8();
    }
    out.push_str(&line[copied_until..]);
    out
}

/// If the blank(s) at `at` sit inside a spaced Windows path, returns
/// the end offset of the continuation. A path component may itself
/// contain spaces (`C:\Users\Name Smith\file`), so whitespace only
/// ends the path when no following fragment contains a path
/// separator. Plain name fragments before that separator-bearing
/// fragment are skipped (`Name Smith Jr\file`); at most eight
/// fragments are examined, keeping the lookahead local to the path
/// so following prose is preserved. Only blanks are skipped, never
/// a newline. Returns `None` when the path ends at `at`.
fn path_continues_after_spaces(line: &str, at: usize) -> Option<usize> {
    let mut probe = at;
    for _ in 0..8 {
        while probe < line.len() {
            let ch = line[probe..].chars().next()?;
            if !matches!(ch, ' ' | '\t') {
                break;
            }
            probe += ch.len_utf8();
        }
        let token_start = probe;
        while probe < line.len() {
            let ch = line[probe..].chars().next()?;
            if ch.is_whitespace() || matches!(ch, '"' | '\'' | ',' | ';' | ')' | ']' | '}' | ':') {
                break;
            }
            probe += ch.len_utf8();
        }
        if probe == token_start {
            return None;
        }
        let token = &line[token_start..probe];
        if token.contains('\\') || token.contains('/') {
            return Some(probe);
        }
        let name_like = token
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'));
        if !name_like {
            return None;
        }
    }
    None
}

/// Finds the byte index of the first `quote` in `s` that is not
/// backslash-escaped: in a Debug-formatted value `"say \"hi\" there"`
/// the escaped quotes are content, not the closing delimiter.
fn find_unescaped(s: &str, quote: char) -> Option<usize> {
    let mut indices = s.char_indices();
    while let Some((index, ch)) = indices.next() {
        if ch == '\\' {
            // Skip the escaped character (a quote, a backslash, ...).
            indices.next();
            continue;
        }
        if ch == quote {
            return Some(index);
        }
    }
    None
}

/// The quote character a masked value opens with (`"`/`'`), if any.
fn opening_quote(value: &str) -> Option<char> {
    value.chars().next().filter(|ch| matches!(ch, '"' | '\''))
}

fn redact_key_values(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut mask_next = false;
    let mut mask_next_sensitive = false;
    let mut masking_sensitive_value = false;
    // Inside a quoted sensitive value that spans whitespace
    // (`text="two words"`): tokens are dropped until the closing quote.
    let mut masking_quote: Option<char> = None;
    for token in line.split_inclusive(char::is_whitespace) {
        let trimmed_end = token.trim_end_matches(char::is_whitespace).len();
        let (word, tail) = token.split_at(trimmed_end);
        if let Some(quote) = masking_quote {
            if find_unescaped(word, quote).is_some() {
                masking_quote = None;
                // A colon-separated field has already emitted its separator.
                if !out.ends_with(char::is_whitespace) || tail.contains('\n') {
                    out.push_str(tail);
                }
            }
            continue;
        }
        if masking_sensitive_value {
            if token_starts_known_key(word) {
                // A recognised field follows: stop masking and let
                // the branches below process this token normally.
                masking_sensitive_value = false;
            } else {
                if tail.contains('\n') {
                    masking_sensitive_value = false;
                    out.push_str(tail);
                }
                continue;
            }
        }
        if mask_next {
            if word.is_empty() {
                continue;
            }
            mask_next = false;
            let sensitive = mask_next_sensitive;
            mask_next_sensitive = false;
            // The bare value after `key: ` is consumed entirely. The
            // previous token's trailing whitespace already separates it
            // from what follows, so nothing more is emitted.
            if let Some(quote) = opening_quote(word) {
                if find_unescaped(&word[quote.len_utf8()..], quote).is_none() {
                    masking_quote = Some(quote);
                }
            } else if sensitive {
                // A bare sensitive value (`query: two words`) is
                // free-form user content: keep masking following
                // tokens until the next recognised key or end of line.
                masking_sensitive_value = true;
            }
            continue;
        }
        // Bare `key:` with a space after: the following token is the
        // value, so mask it too (“token: abc” → “token: [redacted]”).
        if word.ends_with(':') {
            let key = word.strip_suffix(':').unwrap_or(word);
            if key_is_secret(key) {
                out.push_str(word);
                out.push_str("[redacted]");
                out.push_str(tail);
                mask_next = true;
                mask_next_sensitive = key_is_sensitive(key);
                continue;
            }
        }
        // Find the separator '=' or ':' inside the word.
        if let Some(pos) = word.find(['=', ':']) {
            let key = &word[..pos];
            if key_is_secret(key) {
                out.push_str(&word[..=pos]);
                out.push_str("[redacted]");
                // A quoted value may span whitespace: keep masking
                // until its closing quote instead of leaking the rest.
                let value = &word[pos + 1..];
                if let Some(quote) = opening_quote(value) {
                    let rest = &value[quote.len_utf8()..];
                    if find_unescaped(rest, quote).is_none() {
                        masking_quote = Some(quote);
                        continue;
                    }
                }
                out.push_str(tail);
                continue;
            }
        }
        out.push_str(token);
    }
    if masking_sensitive_value {
        // The value ran to the end of the line: drop the separator
        // space emitted after `key:` (masked tokens emitted nothing).
        let trimmed = out.trim_end_matches(char::is_whitespace).len();
        out.truncate(trimmed);
    }
    out
}

fn normalized_key(key: &str) -> String {
    let lower = key.to_ascii_lowercase();
    // Strip JSON punctuation so `"api_key":` also matches.
    let lower = lower.trim_matches(|c: char| c == '"' || c == '\'' || c == '{' || c == ',');
    lower.to_owned()
}

fn key_is_secret(key: &str) -> bool {
    let lower = normalized_key(key);
    if SENSITIVE_KEYS.contains(&lower.as_str()) {
        return true;
    }
    SECRET_MARKERS.iter().any(|marker| lower.contains(marker))
}

fn key_is_sensitive(key: &str) -> bool {
    SENSITIVE_KEYS.contains(&normalized_key(key).as_str())
}

/// Whether `word` starts a recognised `key=value` / `key:` field
/// (a secret-marker or sensitive key): the point at which masking
/// a bare sensitive colon value stops.
fn token_starts_known_key(word: &str) -> bool {
    match word.find(['=', ':']) {
        Some(pos) => key_is_secret(&word[..pos]),
        None => false,
    }
}

fn mask_token_shapes(s: &str) -> String {
    // Cheap mask for `sk-...` / `sk_...` blobs ( alphanumeric + - ).
    let mut out = String::with_capacity(s.len());
    let mut chars = s.char_indices().peekable();
    while let Some((idx, _)) = chars.peek().copied() {
        if s[idx..].starts_with("sk-") || s[idx..].starts_with("sk_") {
            // Skip the whole blob — already-masked `sk-[redacted]`
            // re-masks to itself, so redaction is idempotent.
            let mut end = idx + 3;
            for (i, c) in s[idx + 3..].char_indices() {
                if c.is_alphanumeric() || matches!(c, '-' | '_' | '[' | ']') {
                    end = idx + 3 + i + c.len_utf8();
                } else {
                    break;
                }
            }
            out.push_str("sk-[redacted]");
            // Advance past the masked blob.
            while let Some(&(i, _)) = chars.peek() {
                if i >= end {
                    break;
                }
                chars.next();
            }
            continue;
        }
        let (_, c) = chars.next().expect("peeked");
        out.push(c);
    }
    out
}

// ── Report ──

/// Builds the formatted `'Copy Debug Report'` text. Every line is
/// redacted; no environment *values* are ever included (only which
/// keys are set).
pub fn build_debug_report() -> String {
    let health = hook_health();
    let stats = index_stats();
    let memory = process_memory_bytes();
    let mut report = String::new();
    report.push_str("Zug Launcher — Debug Report\n");
    report.push_str(&format!("Version: {}\n", env!("CARGO_PKG_VERSION")));
    report.push_str(&format!("PID: {}\n", std::process::id()));
    report.push_str(&format!(
        "Lab mode: {} (ZUG_LAB set: {})\n",
        health.lab_mode,
        std::env::var_os(zug_platform::LAB_ENV).is_some()
    ));
    report.push_str(&format!("Dry run: {}\n", health.dry_run));
    report.push_str("\n[Hotkeys]\n");
    report.push_str(&format!(
        "Hotkeys allowed: {}, keyboard hooks allowed: {}\n",
        health.hotkeys_allowed, health.keyboard_hooks_allowed
    ));
    report.push_str(&format!("Start Menu hook: {}\n", health.start_menu_hook));
    report.push_str(&format!(
        "Conflict hint (Win32 {HOTKEY_CONFLICT_CODE}): {}\n",
        describe_hotkey_conflict()
    ));
    report.push_str("\n[Index]\n");
    report.push_str(&format!(
        "Catalog items: {}, favorites: {}, display budget: {}\n",
        stats.catalog_items, stats.favorites, stats.display_rows
    ));
    report.push_str("\n[Memory]\n");
    match memory {
        Some(memory) => report.push_str(&format!(
            "Working set: {} bytes, private: {} bytes\n",
            memory.working_set_bytes, memory.private_bytes
        )),
        None => report.push_str("Memory: unavailable\n"),
    }
    report.push_str("\n[Log tail]\n");
    for line in diagnostic_tail(20) {
        report.push_str(&redact(&line));
        report.push('\n');
    }
    // Dry-run evidence tail: what the platform suppressed, in order.
    let dry_run = zug_platform::log().entries();
    if !dry_run.is_empty() {
        report.push_str("\n[Dry-run evidence]\n");
        for entry in dry_run.iter().rev().take(10) {
            report.push_str(&redact(&entry.to_string()));
            report.push('\n');
        }
    }
    // Re-redact the whole report as the final gate: no secret from any
    // interpolated field (conflict text, log lines, dry-run entries)
    // survives, whatever it contained.
    redact(&report)
}

/// The text `'Copy Debug Report'` copies: [`build_debug_report`]. The
/// caller copies this string to the clipboard; the string itself is
/// secret-safe by construction.
pub fn copy_debug_report() -> String {
    build_debug_report()
}

/// One-line summary rows for the Settings > About diagnostics pane.
pub fn about_lines() -> Vec<String> {
    let health = hook_health();
    let stats = index_stats();
    let memory = process_memory_bytes();
    vec![
        format!(
            "Hotkeys: {} allowed, hooks: {} allowed",
            health.hotkeys_allowed, health.keyboard_hooks_allowed
        ),
        format!("Start Menu hook: {}", health.start_menu_hook),
        format!("Lab: {}, dry run: {}", health.lab_mode, health.dry_run),
        format!(
            "Catalog: {} items, favorites: {}, display budget: {}",
            stats.catalog_items, stats.favorites, stats.display_rows
        ),
        match memory {
            Some(memory) => format!(
                "Memory: {} bytes working set, {} bytes private",
                memory.working_set_bytes, memory.private_bytes
            ),
            None => "Memory: unavailable".to_owned(),
        },
        format!(
            "Log tail: {} of {} lines retained",
            diagnostic_tail(usize::MAX).len(),
            LOG_TAIL_CAPACITY
        ),
        format!("Copy Debug Report: {} bytes", copy_debug_report().len()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_masks_secret_key_values_and_keeps_the_rest() {
        assert_eq!(
            redact("api_key=sk-1234567890abcdef hidden by zug"),
            "api_key=[redacted] hidden by zug"
        );
        assert_eq!(redact("token: abc-def-123 tail"), "token:[redacted] tail");
        assert_eq!(redact("password=\"hunter2\" ok"), "password=[redacted] ok");
        assert_eq!(
            redact("Authorization: Bearer supersecrettoken99 end"),
            "Authorization:[redacted] Bearer [redacted] end"
        );
        assert_eq!(redact("hotkey=Alt+Space ok"), "hotkey=Alt+Space ok");
        assert_eq!(
            redact("access_token=xyz other=1"),
            "access_token=[redacted] other=1"
        );
    }

    #[test]
    fn mixed_credentials_and_whitespace_never_expose_values() {
        for line in [
            "password=canary Bearer abc",
            "token:    canary",
            "prompt:   \"https://canary.example/path with spaces\"",
            "Bearer    canary",
        ] {
            assert!(!redact(line).contains("canary"));
        }
    }

    #[test]
    fn redact_masks_bearer_and_sk_shapes_anywhere() {
        assert_eq!(
            redact("Authorization Bearer abc123 def"),
            "Authorization Bearer [redacted] def"
        );
        assert_eq!(
            redact("the key sk-abcdefgh12345678 here"),
            "the key sk-[redacted] here"
        );
    }

    #[test]
    fn redact_masks_query_and_clipboard_text_values() {
        // The exact shapes the runtime used to log: a tracing `query=`
        // field and a dry-run `text=` clipboard detail, quoted, with
        // spaces inside the value.
        assert_eq!(
            redact("query=\"two secret words\" cooldown_ms=5"),
            "query=[redacted] cooldown_ms=5"
        );
        assert_eq!(
            redact("clipboard-write text=\"my copied secret\" chars=16"),
            "clipboard-write text=[redacted] chars=16"
        );
        // Bare sensitive `key:` values are free-form user content:
        // mask to end of line (or the next recognised key), not just
        // the first token.
        assert_eq!(
            redact("answer: the private result tail"),
            "answer:[redacted]"
        );
        assert_eq!(redact("query: two secret words"), "query:[redacted]");
        assert_eq!(redact("text: my copied words"), "text:[redacted]");
        assert_eq!(
            redact("query: two secret words token: abc end"),
            "query:[redacted] token:[redacted] end"
        );
        // A quoted value after `key: ` is consumed whole too (the
        // bare-`key:` convention keeps the colon glued to the mask).
        assert!(redact("input: \"spread over words\" rest")
            .replace("  ", " ")
            .contains("input:[redacted] rest"));
    }

    #[test]
    fn redact_honours_escaped_quotes_in_masked_values() {
        // `\"` inside a Debug-formatted value does not close it:
        // masking continues to the real closing quote.
        let cleaned = redact(r#"text="say \"hi\" there" chars=16"#);
        assert_eq!(cleaned, "text=[redacted] chars=16");
        assert!(!cleaned.contains("there"));
        assert_eq!(redact(r"text='say \'hi\' there' ok"), "text=[redacted] ok");
        assert_eq!(
            redact(r#"input: "say \"hi\" there" rest"#),
            "input:[redacted] rest"
        );
        assert_eq!(
            redact(r#"password="hunter\"2" ok"#),
            "password=[redacted] ok"
        );
    }

    #[test]
    fn redact_masks_paths_with_spaces() {
        assert_eq!(redact(r"C:\Users\Name Smith\file.txt here"), "[path] here");
        assert_eq!(
            redact(r"opened C:\Users\Name Smith Jr\file.txt: denied"),
            "opened [path]: denied"
        );
        assert_eq!(redact(r"db=C:\My Docs\a.db id=3"), "db=[path] id=3");
        assert_eq!(
            redact(r"share \\server\share name\file.txt here"),
            "share [path] here"
        );
    }

    #[test]
    fn redact_masks_absolute_windows_paths_but_keeps_urls() {
        assert_eq!(
            redact(r"favorites were not saved to C:\Users\alice\Zug\fav.json: denied"),
            "favorites were not saved to [path]: denied"
        );
        assert_eq!(
            redact(r"db=C:\Users\alice\Zug\snippets.db id=3"),
            "db=[path] id=3"
        );
        assert_eq!(
            redact(r"dest=D:/Sync/Zug/file.toml done"),
            "dest=[path] done"
        );
        assert_eq!(
            redact(r"share \\server\share\file.txt here"),
            "share [path] here"
        );
        // URLs and registry paths are not drive paths and survive.
        assert_eq!(
            redact("see https://github.com/owner/repo now"),
            "see https://github.com/owner/repo now"
        );
        assert_eq!(
            redact(r"HKCU\Software\Zug value=Zug"),
            r"HKCU\Software\Zug value=Zug"
        );
    }

    #[test]
    fn redact_masks_the_current_home_prefix() {
        let Some(home) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) else {
            return; // nothing to mask on this machine
        };
        let home = home.to_string_lossy();
        let line = format!(r"store at {home}\Zug\search.db unavailable");
        let cleaned = redact(&line);
        assert!(!cleaned.contains(home.as_ref()), "{cleaned}");
        assert!(cleaned.contains("<home>"), "{cleaned}");
        assert!(cleaned.contains(r"\Zug\search.db"), "{cleaned}");
    }

    #[test]
    fn recorded_diagnostics_never_retain_queries_or_paths() {
        record_diagnostic("query=\"canary-query-123\" text=\"canary-clip-456\"");
        record_diagnostic(r"failed at C:\Users\canaryuser\Zug\zug.log");
        let tail = diagnostic_tail(10).join("\n");
        assert!(!tail.contains("canary-query-123"), "{tail}");
        assert!(!tail.contains("canary-clip-456"), "{tail}");
        assert!(!tail.contains("canaryuser"), "{tail}");
        let report = copy_debug_report();
        assert!(!report.contains("canary-query-123"), "report leaked");
        assert!(!report.contains("canaryuser"), "report leaked a path");
    }

    #[test]
    fn redact_is_idempotent_and_empty_safe() {
        assert_eq!(redact(""), "");
        let once = redact("secret=hunter2 sk-abcdefgh12345678");
        assert_eq!(redact(&once), once, "masking a masked line is stable");
    }

    #[test]
    fn log_tail_ring_buffer_evicts_the_oldest() {
        let mut tail = LogTail::new(3);
        tail.record("one");
        tail.record("two");
        tail.record("three");
        assert_eq!(tail.len(), 3);
        assert_eq!(tail.tail(2), vec!["two", "three"]);
        tail.record("four");
        assert_eq!(tail.all(), vec!["two", "three", "four"]);
        assert!(tail.tail(0).is_empty());
        assert_eq!(tail.capacity(), 3);
        // Capacity never drops below one line.
        let mut one = LogTail::new(0);
        one.record("a");
        one.record("b");
        assert_eq!(one.all(), vec!["b"]);
    }

    #[test]
    fn global_log_records_and_tails() {
        let guard = global_log().lock().expect("log lock");
        drop(guard);
        record_diagnostic("diagnostics self-test line");
        let tail = diagnostic_tail(5);
        assert!(
            tail.iter()
                .any(|line| line.contains("diagnostics self-test")),
            "{tail:?}"
        );
    }

    #[test]
    fn debug_report_never_leaks_a_recorded_secret() {
        record_diagnostic("api_key=sk-DEADBEEFDEADBEEF self-test");
        record_diagnostic("Authorization: Bearer supersecrettoken self-test");
        let report = copy_debug_report();
        assert!(
            !report.contains("sk-DEADBEEFDEADBEEF"),
            "raw sk secret survived"
        );
        assert!(!report.contains("supersecrettoken"), "raw bearer survived");
        assert!(!report.contains("api_key=sk-"), "key=value secret survived");
        assert!(report.contains("[redacted]"), "report should show masks");
        for expected in [
            "Zug Launcher — Debug Report",
            "[Hotkeys]",
            "[Index]",
            "[Memory]",
            "[Log tail]",
            "Catalog items:",
        ] {
            assert!(report.contains(expected), "missing section {expected:?}");
        }
    }

    #[test]
    fn report_contains_no_environment_values() {
        // Presence is reported; values are not. Set a canary and prove it
        // can never appear even though the report names env vars.
        std::env::set_var("ZUG_CANARY_SECRET", "canary-value-123");
        let report = build_debug_report();
        std::env::remove_var("ZUG_CANARY_SECRET");
        assert!(!report.contains("canary-value-123"));
    }

    #[test]
    fn health_and_stats_and_conflict_are_coherent() {
        let health = hook_health();
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        let lab_health = hook_health();
        zug_platform::set_lab_mode(prior_flag);
        assert!(lab_health.lab_mode);
        assert!(lab_health.fully_suppressed());
        assert!(!lab_health.hotkeys_allowed);
        assert!(!lab_health.keyboard_hooks_allowed);
        assert!(lab_health.start_menu_hook.contains("SuppressedInLab"));
        assert!(health.hotkeys_allowed == !health.lab_mode);

        let stats = index_stats();
        assert!(stats.catalog_items > 0);
        assert!(stats.display_rows > 0);

        let conflict = describe_hotkey_conflict();
        assert!(conflict.contains("Alt+Space"), "{conflict}");
        assert!(conflict.contains("1409"), "{conflict}");
        assert!(conflict.contains("Raycast"), "{conflict}");

        let lines = about_lines();
        assert!(lines.iter().any(|line| line.contains("Hotkeys:")));
        assert!(lines.iter().any(|line| line.contains("Copy Debug Report:")));
    }

    #[test]
    fn process_memory_bytes_reports_this_process_when_queryable() {
        // The query either reports real numbers or cleanly says
        // unavailable — never a panic, never zeros-as-data.
        if let Some(memory) = process_memory_bytes() {
            assert!(memory.working_set_bytes > 0, "{memory:?}");
        }
    }

    #[test]
    fn constants_match_the_surface() {
        assert_eq!(LOG_TAIL_CAPACITY, 200);
        assert_eq!(HOTKEY_CONFLICT_CODE, 1409);
    }
}
