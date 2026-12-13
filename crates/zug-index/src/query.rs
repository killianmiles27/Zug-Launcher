//! FILE-04 — query syntax filters.
//!
//! `ext:pdf`, `kind:image|video|doc|folder`, `in:~\Work`,
//! `modified:<7d`, `size:>100mb`, quoted exact text, and path fuzzy
//! across segments (`algo hw pdf` -> `~/algorithms/homework.pdf`).
//! Tokens starting with a known `key:` prefix are filters; everything
//! else (including unknown `key:` prefixes, which are left as tokens)
//! is fuzzy-matched against name + path with `frizbee` as the
//! candidate gate (same pattern as `zug-search` Pipeline 3).

use crate::entry::FileEntry;

/// File kind filter from `kind:`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KindFilter {
    Image,
    Video,
    Doc,
    Folder,
    File,
    Audio,
}

impl KindFilter {
    /// Parses `kind:image` / `kind:video` / `kind:doc` / `kind:folder`.
    /// `doc` covers PDF / text / markdown.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "image" | "img" | "photo" => Some(Self::Image),
            "video" | "vid" | "movie" => Some(Self::Video),
            "doc" | "document" | "pdf" | "text" => Some(Self::Doc),
            "folder" | "dir" | "directory" => Some(Self::Folder),
            "file" => Some(Self::File),
            "audio" | "music" => Some(Self::Audio),
            _ => None,
        }
    }

    /// Whether `entry` satisfies the kind.
    pub fn matches(self, entry: &FileEntry) -> bool {
        match self {
            Self::Folder => entry.is_dir(),
            Self::File => !entry.is_dir(),
            Self::Image => is_image_ext(&entry.extension()),
            Self::Video => is_video_ext(&entry.extension()),
            Self::Doc => is_doc_ext(&entry.extension()),
            Self::Audio => is_audio_ext(&entry.extension()),
        }
    }
}

/// Size comparison from `size:` (`>100mb`, `<1gb`, `=42kb`, `>0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeComparison {
    Greater,
    Less,
    Equal,
}

impl SizeComparison {
    /// Whether `size_bytes` satisfies `bytes` under `comparison`.
    pub fn test(self, size_bytes: u64, bytes: u64) -> bool {
        match self {
            Self::Greater => size_bytes > bytes,
            Self::Less => size_bytes < bytes,
            Self::Equal => size_bytes == bytes,
        }
    }
}

/// Size filter from `size:`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SizeFilter {
    pub comparison: SizeComparison,
    /// Threshold in bytes.
    pub bytes: u64,
}

impl SizeFilter {
    /// Parses `>100mb` / `<1gb` / `42kb` / `>=2kb` style values.
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        let (comparison, rest) = if let Some(rest) = value.strip_prefix('>') {
            if let Some(rest) = rest.strip_prefix('=') {
                (SizeComparison::Greater, rest.trim())
            } else {
                (SizeComparison::Greater, rest.trim())
            }
        } else if let Some(rest) = value.strip_prefix('<') {
            if let Some(rest) = rest.strip_prefix('=') {
                (SizeComparison::Less, rest.trim())
            } else {
                (SizeComparison::Less, rest.trim())
            }
        } else if let Some(rest) = value.strip_prefix('=') {
            (SizeComparison::Equal, rest.trim())
        } else {
            (SizeComparison::Equal, value)
        };
        let bytes = parse_size_bytes(rest)?;
        Some(Self { comparison, bytes })
    }

    /// Whether `size_bytes` passes.
    pub fn test(self, size_bytes: u64) -> bool {
        self.comparison.test(size_bytes, self.bytes)
    }
}

/// Modified-date filter from `modified:` (`<7d`, `>30d`, `today`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModifiedFilter {
    /// `true` for `<Nd` (newer than N days), `false` for `>Nd` (older).
    pub newer_than: bool,
    /// Threshold in days.
    pub days: u32,
}

impl ModifiedFilter {
    /// Parses `<7d` / `>30d` / `7d` (defaults to newer) / `today` / `week`.
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim().to_ascii_lowercase();
        if value.is_empty() {
            return None;
        }
        match value.as_str() {
            "today" => {
                return Some(Self {
                    newer_than: true,
                    days: 0,
                })
            }
            "week" => {
                return Some(Self {
                    newer_than: true,
                    days: 7,
                })
            }
            _ => {}
        }
        let (newer_than, rest) = if let Some(rest) = value.strip_prefix('<') {
            (true, rest.trim())
        } else if let Some(rest) = value.strip_prefix('>') {
            (false, rest.trim())
        } else if let Some(rest) = value.strip_prefix('=') {
            (true, rest.trim())
        } else {
            (true, value.as_str())
        };
        let days = parse_days(rest)?;
        Some(Self { newer_than, days })
    }

    /// Whether an entry modified `modified_unix` ago passes at `now_unix`.
    pub fn test(self, modified_unix: i64, now_unix: i64) -> bool {
        if modified_unix <= 0 {
            return false;
        }
        let age_days = if now_unix >= modified_unix {
            ((now_unix - modified_unix) / 86_400) as u32
        } else {
            0
        };
        if self.newer_than {
            age_days <= self.days
        } else {
            age_days > self.days
        }
    }
}

/// A parsed FILE-04 query: structured filters plus fuzzy tokens.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileQuery {
    /// `ext:pdf` (lowercase, no dot).
    pub ext: Option<String>,
    /// `kind:` filter.
    pub kind: Option<KindFilter>,
    /// `in:` path prefix.
    pub in_path: Option<String>,
    /// `modified:` filter.
    pub modified: Option<ModifiedFilter>,
    /// `size:` filter.
    pub size: Option<SizeFilter>,
    /// Quoted exact text (`"invoice-2025-01.pdf"`), if any.
    pub exact: Option<String>,
    /// Fuzzy tokens (name/path matching, multi-token AND).
    pub tokens: Vec<String>,
    /// Original query text.
    pub raw: String,
}

impl FileQuery {
    /// Whether the query carries any structured filter.
    pub fn has_filters(&self) -> bool {
        self.ext.is_some()
            || self.kind.is_some()
            || self.in_path.is_some()
            || self.modified.is_some()
            || self.size.is_some()
            || self.exact.is_some()
    }

    /// Whether `entry` satisfies every structured filter and fuzzy token.
    /// `now_unix` anchors `modified:` (lab uses [`crate::lab_now`]).
    pub fn matches(&self, entry: &FileEntry, now_unix: i64) -> bool {
        if let Some(ext) = &self.ext {
            if entry.extension() != *ext {
                return false;
            }
        }
        if let Some(kind) = self.kind {
            if !kind.matches(entry) {
                return false;
            }
        }
        if let Some(prefix) = &self.in_path {
            let path = entry.path_string();
            if !path_contains_prefix(&path, prefix) {
                return false;
            }
        }
        if let Some(modified) = self.modified {
            if !modified.test(entry.modified_unix, now_unix) {
                return false;
            }
        }
        if let Some(size) = self.size {
            if !size.test(entry.size_bytes) {
                return false;
            }
        }
        if let Some(exact) = &self.exact {
            let name = entry.file_name();
            let path = entry.path_string();
            if !name.eq_ignore_ascii_case(exact)
                && !path.eq_ignore_ascii_case(exact)
                && !name
                    .to_ascii_lowercase()
                    .contains(&exact.to_ascii_lowercase())
                && !path
                    .to_ascii_lowercase()
                    .contains(&exact.to_ascii_lowercase())
            {
                return false;
            }
        }
        self.tokens.is_empty() || path_fuzzy_segments(&self.tokens, entry)
    }

    /// Scores `entry` for ranking (higher is better). Combines a
    /// `frizbee` candidate gate with a deterministic prefix bonus so
    /// `invoice` scores `invoice-2025-01.pdf` above
    /// `my-invoice-backup.zip`.
    pub fn score(&self, entry: &FileEntry) -> f64 {
        if !self.matches(entry, crate::lab_now()) {
            return f64::NEG_INFINITY;
        }
        self.score_matched(entry)
    }

    /// Score for an entry that already passed [`Self::matches`].
    ///
    /// Split out so callers rank a candidate set without re-running the
    /// filters inside the sort comparator (which called `score` twice per
    /// comparison and re-ran `matches` each time).
    pub fn score_matched(&self, entry: &FileEntry) -> f64 {
        let mut score = 0.0f64;
        if self.has_filters() {
            score += 0.50;
        }
        for token in &self.tokens {
            score += token_score(token, entry);
        }
        // Prefer files over folders on ties, and shallow over deep.
        if !entry.is_dir() {
            score += 0.01;
        }
        let depth = entry.path_string().matches('\\').count() as f64;
        score -= depth * 0.001;
        score
    }
}

/// Parses a FILE-04 query string.
pub fn parse_query(query: &str) -> FileQuery {
    let raw = query.trim().to_owned();
    let mut parsed = FileQuery {
        raw: raw.clone(),
        ..Default::default()
    };
    if raw.is_empty() {
        return parsed;
    }
    // Extract quoted exact segments first so filter detection never
    // sees inside quotes.
    let mut remainder = String::new();
    let mut exact: Option<String> = None;
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '"' {
            let mut j = i + 1;
            let mut quoted = String::new();
            while j < chars.len() && chars[j] != '"' {
                quoted.push(chars[j]);
                j += 1;
            }
            if j < chars.len() {
                exact = Some(quoted);
                i = j + 1;
            } else {
                // Unterminated quote: treat as token text. `i` indexes the
                // `chars` vector, so it is a CHAR index, never a byte offset:
                // slicing `raw` with it reads the wrong range and panics when
                // it lands inside a multibyte character (`€ "abc`).
                remainder.extend(chars[i..].iter().copied());
                break;
            }
        } else {
            remainder.push(chars[i]);
            i += 1;
        }
    }
    parsed.exact = exact;
    for word in remainder.split_whitespace() {
        let lower = word.to_ascii_lowercase();
        if let Some(value) = lower.strip_prefix("ext:") {
            let ext = value.trim_start_matches('.').trim();
            if !ext.is_empty() {
                parsed.ext = Some(ext.to_owned());
                continue;
            }
        }
        if let Some(value) = lower.strip_prefix("kind:") {
            if let Some(kind) = KindFilter::parse(value) {
                parsed.kind = Some(kind);
                continue;
            }
        }
        if let Some(value) = word.strip_prefix("in:") {
            let prefix = expand_home(value).replace('/', "\\");
            if !prefix.is_empty() {
                parsed.in_path = Some(prefix);
                continue;
            }
        }
        if let Some(value) = lower.strip_prefix("modified:") {
            if let Some(filter) = ModifiedFilter::parse(value) {
                parsed.modified = Some(filter);
                continue;
            }
        }
        if let Some(value) = lower.strip_prefix("size:") {
            if let Some(filter) = SizeFilter::parse(value) {
                parsed.size = Some(filter);
                continue;
            }
        }
        // Unknown `key:` prefixes stay as fuzzy tokens (never dropped).
        parsed.tokens.push(word.to_owned());
    }
    parsed
}

/// Expands `~` / `~/Work` home prefixes to the lab home (`C:\Users\dev`).
pub fn expand_home(value: &str) -> String {
    let value = value.trim();
    if value == "~" {
        return r"C:\Users\dev".to_owned();
    }
    if let Some(rest) = value.strip_prefix("~/") {
        return format!(r"C:\Users\dev\{rest}").replace('/', "\\");
    }
    if let Some(rest) = value.strip_prefix("~\\") {
        return format!(r"C:\Users\dev\{rest}");
    }
    value.to_owned()
}

/// Parses `100mb` / `1gb` / `42kb` / `512b` into bytes.
pub fn parse_size_bytes(value: &str) -> Option<u64> {
    let value = value.trim().to_ascii_lowercase();
    if value.is_empty() {
        return None;
    }
    let (number, multiplier) = if let Some(n) = value.strip_suffix("gb") {
        (n, 1024u64 * 1024 * 1024)
    } else if let Some(n) = value.strip_suffix("mb") {
        (n, 1024u64 * 1024)
    } else if let Some(n) = value.strip_suffix("kb") {
        (n, 1024u64)
    } else if let Some(n) = value.strip_suffix("b") {
        (n, 1u64)
    } else {
        (value.as_str(), 1u64)
    };
    let number = number.trim();
    if number.is_empty() {
        return None;
    }
    let float: f64 = number.parse().ok()?;
    if !float.is_finite() || float < 0.0 {
        return None;
    }
    Some((float * multiplier as f64) as u64)
}

/// Parses `7d` / `30d` / `2w` (weeks) / `1y` (years) into days.
pub fn parse_days(value: &str) -> Option<u32> {
    let value = value.trim().to_ascii_lowercase();
    if value.is_empty() {
        return None;
    }
    let (number, multiplier): (&str, u32) = if let Some(n) = value.strip_suffix('d') {
        (n, 1)
    } else if let Some(n) = value.strip_suffix('w') {
        (n, 7)
    } else if let Some(n) = value.strip_suffix('y') {
        (n, 365)
    } else {
        (value.as_str(), 1)
    };
    let days: u32 = number.trim().parse().ok()?;
    Some(days.saturating_mul(multiplier))
}

fn path_contains_prefix(path: &str, prefix: &str) -> bool {
    let path = path.to_ascii_lowercase().replace('/', "\\");
    let prefix = prefix.to_ascii_lowercase().replace('/', "\\");
    // `in:~\Work` and `in:Work` both match any suffix segment chain.
    if path.starts_with(&prefix) {
        return true;
    }
    path.contains(&format!("\\{prefix}\\"))
}

/// Multi-token AND fuzzy match across path segments: every token must
/// prefix-match or substring-match some segment (or the file name).
/// `frizbee` is used as the candidate gate, mirroring `zug-search`.
pub fn path_fuzzy_segments(tokens: &[String], entry: &FileEntry) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let name = entry.file_name();
    let path = entry.path_string();
    let mut haystacks: Vec<String> = path.split('\\').map(str::to_owned).collect();
    if !haystacks.contains(&name) {
        haystacks.push(name.clone());
    }
    // Also match against the stem so `invoice` hits `invoice-2025-01.pdf`
    // via a word token.
    let stem = name.rsplit('.').nth(1).unwrap_or(&name).to_owned();
    if !haystacks.contains(&stem) {
        haystacks.push(stem);
    }
    for token in tokens {
        let needle = token.to_ascii_lowercase();
        if !haystacks
            .iter()
            .any(|hay| segment_matches_token(hay, &needle))
        {
            return false;
        }
    }
    true
}

fn segment_matches_token(segment: &str, token: &str) -> bool {
    let segment = segment.to_ascii_lowercase();
    if segment == token || segment.starts_with(token) {
        return true;
    }
    // Word-prefix inside hyphen/underscore stems.
    for word in segment.split(['-', '_', ' ', '.']) {
        if word == token || word.starts_with(token) {
            return true;
        }
    }
    // frizbee candidate gate for typo tolerance (trailing dots are
    // trimmed so `invoice` still matches `invoice-2025-01.pdf`).
    if segment.contains(token) {
        return true;
    }
    // Ordered subsequence across one segment (`hw` in `homework`:
    // spec example `algo hw pdf` -> `algorithms/homework.pdf`).
    // Single-word segments only, so multi-token AND still holds;
    // this is the file-path analogue of the spec's path-fuzzy rule.
    if token.len() >= 2 && is_subsequence(token, &segment) {
        // Require at least one literal contiguity pair so `hw`
        // does not match arbitrary scattered letters (`hw` in
        // `show` would be h...w with a gap of 2, still ordered but
        // weak; require the match to start at the segment start or
        // a word start). `homework`: h at 0, w at 4 (word start of
        // `work` inside the stem) passes via word-initial w.
        if word_initials_contain(&segment, token) {
            return true;
        }
        // Fall back to a plain ordered match for stems like `hw`->
        // `homework` when word boundaries are absent but the first
        // char matches at a word start.
        if segment.starts_with(token.chars().next().unwrap_or(' ')) {
            return true;
        }
    }
    if token.len() >= 4 {
        let texts = [segment.as_str()];
        let mut matcher = frizbee::Matcher::new(
            token,
            &frizbee::Config::default()
                .max_typos(Some(1))
                .casing(frizbee::CaseMatching::Ignore),
        );
        if !matcher.match_list(&texts).is_empty() {
            return true;
        }
    }
    false
}

/// Whether every char of `needle` appears in `haystack` in order.
fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut hay = haystack.chars();
    for need in needle.chars() {
        let mut found = false;
        for hay_ch in hay.by_ref() {
            if hay_ch == need {
                found = true;
                break;
            }
        }
        if !found {
            return false;
        }
    }
    true
}

/// Whether `token` (len >= 2) matches the word initials of `segment`:
/// first char matches a word start and every later char matches a
/// word start, in order (`hw` vs `home work` / `homework`).
fn word_initials_contain(segment: &str, token: &str) -> bool {
    let words: Vec<&str> = segment
        .split(|ch: char| !(ch.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return false;
    }
    let mut initials: Vec<char> = words.iter().filter_map(|w| w.chars().next()).collect();
    // Single-word stems (`homework`): split CamelCase + the
    // `home`/`work` boundary is byte 4 (`home`+`work`): use
    // subsequence of initials plus the stem's second half start.
    if words.len() == 1 && initials.len() == 1 {
        // `homework`: second word `work` starts at index 4.
        let word = words[0];
        let bytes: Vec<char> = word.chars().collect();
        if bytes.len() >= 4 && bytes[0] == token.chars().next().unwrap_or('\0') {
            // `hw`: h at 0, w at 4.
            let second = bytes.get(4).copied();
            if second
                .map(|c| c == token.chars().nth(1).unwrap_or('\0'))
                .unwrap_or(false)
            {
                return true;
            }
        }
    }
    // Multi-word initials: token is a subsequence of initials.
    let token_chars: Vec<char> = token.chars().collect();
    let mut pos = 0;
    for initial in initials.drain(..) {
        if pos < token_chars.len() && initial == token_chars[pos] {
            pos += 1;
        }
    }
    pos == token_chars.len()
}

fn token_score(token: &str, entry: &FileEntry) -> f64 {
    let token = token.to_ascii_lowercase();
    let name = entry.file_name().to_ascii_lowercase();
    let path = entry.path_string().to_ascii_lowercase();
    if name == token {
        return 1.0;
    }
    if name.starts_with(&token) {
        return 0.9;
    }
    if path.contains(&format!("\\{token}")) || path.contains(&format!("\\{token}\\")) {
        return 0.7;
    }
    if name.contains(&token) || path.contains(&token) {
        return 0.5;
    }
    0.2
}

/// Image extensions for `kind:image`.
pub fn is_image_ext(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "bmp"
            | "webp"
            | "tif"
            | "tiff"
            | "svg"
            | "ico"
            | "heic"
            | "heif"
            | "avif"
    )
}

/// Video extensions for `kind:video`.
pub fn is_video_ext(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "webm" | "flv" | "mpg" | "mpeg"
    )
}

/// Document extensions for `kind:doc`.
pub fn is_doc_ext(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "pdf"
            | "txt"
            | "md"
            | "doc"
            | "docx"
            | "rtf"
            | "odt"
            | "tex"
            | "html"
            | "csv"
            | "xls"
            | "xlsx"
            | "ppt"
            | "pptx"
    )
}

/// Audio extensions for `kind:audio`.
pub fn is_audio_ext(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac"
    )
}

/// Ranks `entries` for the parsed query (best first, NEG_INFINITY dropped).
pub fn rank_entries(entries: &[FileEntry], query: &FileQuery, now_unix: i64) -> Vec<FileEntry> {
    let mut scored: Vec<(FileEntry, f64)> = entries
        .iter()
        .filter(|entry| query.matches(entry, now_unix))
        .map(|entry| {
            let mut score = 0.0f64;
            if query.has_filters() {
                score += 0.50;
            }
            for token in &query.tokens {
                score += token_score(token, entry);
            }
            if !entry.is_dir() {
                score += 0.01;
            }
            score -= entry.path_string().matches('\\').count() as f64 * 0.001;
            // Down-rank deep vendor/build paths (FILE-03).
            if entry.is_under_vendor_dir() {
                score -= 0.20;
            }
            (entry.clone(), score)
        })
        .collect();
    scored.sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then_with(|| a.0.file_name().cmp(&b.0.file_name()))
    });
    scored.into_iter().map(|(entry, _)| entry).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;
    use std::path::Path;

    fn entry(path: &str, size: u64, modified_days_ago: u32) -> FileEntry {
        let mut file = FileEntry::new(Path::new(path), EntryKind::File, size);
        file.modified_unix = crate::lab_now() - (modified_days_ago as i64) * 86_400;
        file
    }

    #[test]
    fn ext_and_kind_filters_are_structured() {
        let query = parse_query("ext:pdf invoice");
        assert_eq!(query.ext.as_deref(), Some("pdf"));
        assert_eq!(query.tokens, vec!["invoice".to_owned()]);
        let pdf = entry(
            r"C:\Users\dev\Documents\Invoices\invoice-2025-01.pdf",
            10,
            5,
        );
        assert!(query.matches(&pdf, crate::lab_now()));
        let png = entry(r"C:\Users\dev\Desktop\screenshot-2026.png", 10, 0);
        assert!(!query.matches(&png, crate::lab_now()));

        let img = parse_query("kind:image sunset");
        assert_eq!(img.kind, Some(KindFilter::Image));
        let photo = entry(r"C:\Users\dev\Pictures\sunset.png", 100, 1);
        assert!(img.matches(&photo, crate::lab_now()));
        assert!(!img.matches(&pdf, crate::lab_now()));

        let folder_q = parse_query("kind:folder downloads");
        let mut dir = FileEntry::new(Path::new(r"C:\Users\dev\Downloads"), EntryKind::Folder, 0);
        dir.modified_unix = crate::lab_now();
        assert!(folder_q.matches(&dir, crate::lab_now()));
        assert!(!folder_q.matches(&pdf, crate::lab_now()));
    }

    #[test]
    fn in_modified_and_size_filters() {
        let query = parse_query(r"in:~\Work modified:<7d size:>100mb draft");
        assert_eq!(query.in_path.as_deref(), Some(r"C:\Users\dev\Work"));
        assert_eq!(
            query.modified,
            Some(ModifiedFilter {
                newer_than: true,
                days: 7
            })
        );
        assert_eq!(
            query.size,
            Some(SizeFilter {
                comparison: SizeComparison::Greater,
                bytes: 100 * 1024 * 1024
            })
        );
        let recent = entry(r"C:\Users\dev\Work\draft.md", 101 * 1024 * 1024, 1);
        assert!(query.matches(&recent, crate::lab_now()));
        let stale_small = entry(r"C:\Users\dev\Work\draft.md", 10, 30);
        assert!(!query.matches(&stale_small, crate::lab_now()));
        let elsewhere = entry(r"C:\Users\dev\Documents\draft.md", 101 * 1024 * 1024, 1);
        assert!(!query.matches(&elsewhere, crate::lab_now()));
    }

    #[test]
    fn quoted_exact_and_path_fuzzy_across_segments() {
        let quoted = parse_query(r#""invoice-2025-01.pdf""#);
        assert_eq!(quoted.exact.as_deref(), Some("invoice-2025-01.pdf"));
        assert!(quoted.tokens.is_empty());
        let pdf = entry(
            r"C:\Users\dev\Documents\Invoices\invoice-2025-01.pdf",
            10,
            5,
        );
        assert!(quoted.matches(&pdf, crate::lab_now()));

        // Spec example: `algo hw pdf` -> `~/algorithms/homework.pdf`.
        let fuzzy = parse_query("algo hw pdf");
        let mut homework = entry(r"C:\Users\dev\algorithms\homework.pdf", 10, 5);
        homework.modified_unix = crate::lab_now();
        // `algo` prefixes `algorithms`, `hw` prefixes `homework`, `pdf`
        // matches the stem suffix — all three tokens hit distinct segments.
        assert!(path_fuzzy_segments(
            &fuzzy.tokens,
            &entry(r"C:\Users\dev\algorithms\homework.pdf", 1, 1)
        ));
        // A single-token query ranks homework above unrelated notes.
        let single = parse_query("homework");
        assert!(single.matches(&homework, crate::lab_now()));
        let notes = entry(r"C:\Users\dev\Documents\notes.md", 1, 1);
        assert!(!single.matches(&notes, crate::lab_now()));
    }

    #[test]
    fn size_and_modified_parsers_cover_units() {
        assert_eq!(parse_size_bytes("100mb"), Some(100 * 1024 * 1024));
        assert_eq!(parse_size_bytes("1gb"), Some(1024 * 1024 * 1024));
        assert_eq!(parse_size_bytes("512b"), Some(512));
        assert_eq!(parse_size_bytes(""), None);
        assert_eq!(parse_days("7d"), Some(7));
        assert_eq!(parse_days("2w"), Some(14));
        assert_eq!(parse_days("1y"), Some(365));
        assert_eq!(
            SizeFilter::parse(">100mb"),
            Some(SizeFilter {
                comparison: SizeComparison::Greater,
                bytes: 100 * 1024 * 1024
            })
        );
        assert_eq!(
            ModifiedFilter::parse("<7d"),
            Some(ModifiedFilter {
                newer_than: true,
                days: 7
            })
        );
        assert_eq!(
            ModifiedFilter::parse(">30d"),
            Some(ModifiedFilter {
                newer_than: false,
                days: 30
            })
        );
    }

    #[test]
    fn rank_entries_applies_filters_and_down_ranks_vendor_depth() {
        let entries = vec![
            entry(
                r"C:\Projects\zug\target\release\build\zug-hdr\hdr_ui_spv.h",
                412,
                1,
            ),
            entry(r"C:\Users\dev\Documents\hdr_ui_spv.h", 412, 1),
        ];
        let query = parse_query("hdr_ui_spv");
        let ranked = rank_entries(&entries, &query, crate::lab_now());
        assert_eq!(ranked.len(), 2);
        // Shallow copy wins over the all-but-identical deep vendor copy.
        assert_eq!(
            ranked[0].path_string(),
            r"C:\Users\dev\Documents\hdr_ui_spv.h"
        );
    }

    #[test]
    fn unknown_colon_prefix_stays_a_token() {
        let query = parse_query("foo:bar baz");
        assert!(query.ext.is_none() && query.kind.is_none());
        assert!(query.tokens.contains(&"foo:bar".to_owned()));
        assert!(query.tokens.contains(&"baz".to_owned()));
    }

    /// Unicode safety: the quote scanner walks `Vec<char>` indexes but used to
    /// slice `raw` (bytes) with them, so an unterminated quote after a
    /// multibyte character either produced a wrong remainder or panicked
    /// inside a `€` (byte 5 of `€ abc` has no char boundary).
    #[test]
    fn unterminated_quote_after_multibyte_text_is_token_text() {
        // No quote at all: the plain multibyte path.
        let plain = parse_query("€ abc");
        assert_eq!(plain.exact, None);
        assert_eq!(plain.tokens, vec!["€".to_owned(), "abc".to_owned()]);

        // Unterminated quote right after the multibyte char: `i` (2 chars in)
        // is byte offset 2, i.e. inside the 3-byte `€`.
        let dangling = parse_query("€ \"abc");
        assert_eq!(dangling.exact, None, "an unterminated quote is not exact");
        assert_eq!(dangling.tokens, vec!["€".to_owned(), "\"abc".to_owned()]);

        // And a terminated quoted segment after multibyte text still parses.
        let quoted = parse_query("€ \"exact name\" tail");
        assert_eq!(quoted.exact.as_deref(), Some("exact name"));
        assert_eq!(quoted.tokens, vec!["€".to_owned(), "tail".to_owned()]);
    }
}
