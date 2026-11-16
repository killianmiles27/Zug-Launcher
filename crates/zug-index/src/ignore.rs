//! FILE-05 — ignore rules (`.gitignore` / `.ignore` / `.rayignore` /
//! `.zugignore` + default excludes).
//!
//! A small gitignore-style matcher: `#` comments, `!` negations,
//! trailing `/` for directories, `*` / `**` / `?` wildcards. The default
//! excludes (dev caches) always apply; patterns can add to or (with `!`)
//! subtract from them. Matching is on the backslash-normalized path
//! relative to the ignore root, case-insensitive (Windows).

use std::path::Path;

use crate::entry::path_to_string;

/// One parsed ignore line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IgnorePattern {
    /// Original line (trimmed).
    pub raw: String,
    /// Glob body without a leading `!` / trailing `/`.
    pub glob: String,
    /// `true` when the line is a negation (`!`).
    pub negate: bool,
    /// `true` when the pattern only matches directories.
    pub dir_only: bool,
}

impl IgnorePattern {
    /// Parses one line; returns `None` for blank / comment lines.
    pub fn parse_line(line: &str) -> Option<Self> {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return None;
        }
        // Escaped `\#` / `\!` start a literal.
        let (negate, body) = if let Some(rest) = trimmed.strip_prefix("\\#") {
            (false, format!("#{rest}"))
        } else if let Some(rest) = trimmed.strip_prefix("\\!") {
            (false, format!("!{rest}"))
        } else if let Some(rest) = trimmed.strip_prefix('!') {
            (true, rest.trim_end().to_owned())
        } else {
            (false, trimmed.to_owned())
        };
        let dir_only = body.ends_with('/');
        let glob = body
            .trim_end_matches('/')
            .trim_start_matches('/')
            .to_owned();
        if glob.is_empty() {
            return None;
        }
        Some(Self {
            raw: trimmed.to_owned(),
            glob,
            negate,
            dir_only,
        })
    }
}

/// Ignore rules for an index scope (FILE-05).
#[derive(Clone, Debug, Default)]
pub struct IgnoreRules {
    /// Parsed gitignore-style patterns, in file order.
    pub patterns: Vec<IgnorePattern>,
    /// Default excludes (always applied, may be negated).
    pub defaults: Vec<String>,
    /// The directory the patterns are relative to (for display).
    pub root: String,
}

/// Default excludes from FILE-05 (dev caches / system churn dirs).
pub fn default_excludes() -> Vec<String> {
    vec![
        "node_modules".to_owned(),
        "target".to_owned(),
        ".venv".to_owned(),
        ".cargo".to_owned(),
        r"AppData\Local\Temp".to_owned(),
        "$Recycle.Bin".to_owned(),
        ".git".to_owned(),
    ]
}

impl IgnoreRules {
    /// Rules with only the default excludes.
    pub fn with_defaults() -> Self {
        Self {
            patterns: Vec::new(),
            defaults: default_excludes(),
            root: String::new(),
        }
    }

    /// Parses a whole ignore file's text (lines, in order).
    pub fn from_text(text: &str, root: impl Into<String>) -> Self {
        let patterns = text.lines().filter_map(IgnorePattern::parse_line).collect();
        Self {
            patterns,
            defaults: default_excludes(),
            root: root.into(),
        }
    }

    /// Merges several ignore files (later files win for negations).
    pub fn from_files(files: &[(&str, &str)], root: impl Into<String>) -> Self {
        let mut patterns = Vec::new();
        for (_, text) in files {
            patterns.extend(text.lines().filter_map(IgnorePattern::parse_line));
        }
        Self {
            patterns,
            defaults: default_excludes(),
            root: root.into(),
        }
    }

    /// Adds one pattern line (used by the settings UI / tests).
    pub fn push_line(&mut self, line: &str) {
        if let Some(pattern) = IgnorePattern::parse_line(line) {
            self.patterns.push(pattern);
        }
    }

    /// Whether `path` is ignored (defaults + patterns, last match wins).
    /// When `root` is set, matching is relative to the root (gitignore
    /// semantics) so a scope rooted inside `AppData\Local\Temp` can
    /// still index its own tree.
    pub fn is_ignored(&self, path: &str, is_dir: bool) -> bool {
        let full = normalize_path(path);
        let normalized = self.relativize(&full);
        // Defaults are a positive match (ignore) unless negated later.
        let mut ignored = default_matches(&normalized, is_dir);
        for pattern in &self.patterns {
            if pattern_matches(pattern, &normalized, is_dir) {
                ignored = !pattern.negate;
            }
        }
        // A negated line can un-ignore a default-excluded path only when
        // an explicit negation pattern matched above.
        ignored
    }

    /// Whether a [`Path`] is ignored (kind inferred from the name).
    pub fn is_ignored_path(&self, path: &Path, is_dir: bool) -> bool {
        self.is_ignored(&path_to_string(path), is_dir)
    }

    /// Whether `path` should be indexed (negation of [`is_ignored`]).
    pub fn should_index(&self, path: &str, is_dir: bool) -> bool {
        !self.is_ignored(path, is_dir)
    }

    /// Strips the root prefix from a normalized path when possible.
    fn relativize(&self, normalized: &str) -> String {
        if self.root.is_empty() {
            return normalized.to_owned();
        }
        let root = normalize_path(&self.root);
        if normalized == root {
            return String::new();
        }
        if let Some(rest) = normalized.strip_prefix(format!("{root}\\ ").trim_end()) {
            return rest.trim_start_matches('\\').to_owned();
        }
        let _ = &root;
        if let Some(rest) = normalized.strip_prefix(root.as_str()) {
            return rest.trim_start_matches('\\').to_owned();
        }
        normalized.to_owned()
    }
}

/// Normalizes a path for matching: forward slashes -> backslashes,
/// lowercased, leading `.\` stripped.
pub fn normalize_path(path: &str) -> String {
    let mut text = path.replace('/', "\\");
    // Strip drive-relative .\ prefix.
    while text.starts_with(r".\") {
        text.remove(0);
        text.remove(0);
    }
    // Strip a leading \ for relative matching.
    let trimmed = text.trim_start_matches('\\');
    trimmed.to_ascii_lowercase()
}

fn default_matches(normalized: &str, is_dir: bool) -> bool {
    let _ = is_dir;
    for entry in default_excludes() {
        let needle = entry.to_ascii_lowercase().replace('/', "\\");
        if needle.contains('\\') {
            // Multi-segment defaults (e.g. AppData\Local\Temp) match
            // anywhere in the path as a whole segment chain.
            if normalized == needle
                || normalized.contains(&format!("\\{needle}\\"))
                || normalized.starts_with(&format!("{needle}\\"))
                || normalized.ends_with(&needle)
            {
                return true;
            }
        } else if segment_matches(normalized, &needle, is_dir) {
            return true;
        }
    }
    false
}

/// Whether `glob` matches `normalized` (gitignore-ish).
fn pattern_matches(pattern: &IgnorePattern, normalized: &str, is_dir: bool) -> bool {
    if normalized.is_empty() {
        return false;
    }
    // Dir-only patterns never match files.
    if pattern.dir_only && !is_dir {
        // A dir-only pattern still matches a file *under* the directory
        // (gitignore semantics), so fall through for `prefix/` matching.
    }
    let glob = pattern.glob.to_ascii_lowercase();
    // `**/foo`, `foo/**`, `a/**/b` and `*`: delegate to the glob matcher.
    if glob.contains('*') || glob.contains('?') {
        if glob_match(&glob, normalized) {
            return true;
        }
        // Patterns without a directory separator (`*.log`) match the
        // basename in any directory (gitignore semantics).
        if !glob.contains('\\') && !glob.contains('/') {
            let basename = normalized.rsplit('\\').next().unwrap_or(normalized);
            return glob_match(&glob, basename);
        }
        return false;
    }
    // Plain names match the final segment (`foo` ignores `a/foo` and
    // `a/foo/bar` as a prefix).
    let plain = glob.trim_start_matches("./");
    if normalized == plain
        || normalized.ends_with(&format!("\\{plain}"))
        || normalized.starts_with(&format!("{plain}\\"))
        || normalized.contains(&format!("\\{plain}\\"))
    {
        // Dir-only plain patterns match directories and their contents.
        return true;
    }
    // Anchored patterns (containing `\`) match the full relative path.
    if glob.contains('\\') && normalized == glob {
        return true;
    }
    // `*.ext` without `*` handling above is covered by glob_match, but
    // plain suffixes like `foo.txt/` were stripped; re-check suffix.
    normalized.ends_with(&format!("\\{plain}"))
}

fn segment_matches(normalized: &str, needle: &str, is_dir: bool) -> bool {
    let _ = is_dir;
    // Single-segment needle: matches any path segment.
    if !needle.contains('\\') {
        return normalized.split('\\').any(|segment| segment == needle);
    }
    // Multi-segment needle (e.g. AppData\Local\Temp): substring match.
    normalized == needle || normalized.starts_with(&format!("{needle}\\"))
}

/// Glob match supporting `*`, `**` and `?` on backslash paths.
/// `*` does not cross `\`; `**` does (and `**/` may match empty).
/// `/` and `\` are treated as equivalent separators.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let pattern = pattern.replace('/', "\\").to_ascii_lowercase();
    let text = text.replace('/', "\\").to_ascii_lowercase();
    glob_match_inner(pattern.as_bytes(), text.as_bytes())
}

fn glob_match_inner(pattern: &[u8], text: &[u8]) -> bool {
    if pattern.is_empty() {
        return text.is_empty();
    }
    if pattern.starts_with(b"**\\") || pattern.starts_with(b"**/") {
        // `**/` matches zero or more directories.
        let rest = &pattern[3..];
        if glob_match_inner(rest, text) {
            return true;
        }
        // Try consuming up to each `\`.
        for split in (0..text.len()).filter(|i| text[*i] == b'\\') {
            if glob_match_inner(rest, &text[split + 1..]) {
                return true;
            }
        }
        return false;
    }
    if pattern.starts_with(b"**") {
        // `**` at end matches everything; `**x` matches any tail.
        if pattern.len() == 2 {
            return true;
        }
        let rest = &pattern[2..];
        for split in 0..=text.len() {
            if glob_match_inner(rest, &text[split..]) {
                return true;
            }
        }
        return false;
    }
    match (pattern[0], text.first().copied()) {
        (b'*', _) => {
            // `*` matches within one segment (not `\`).
            if glob_match_inner(&pattern[1..], text) {
                return true;
            }
            for split in 0..text.len() {
                let next = split + 1;
                if text.get(split) == Some(&b'\\') {
                    break;
                }
                if glob_match_inner(&pattern[1..], &text[next..]) {
                    return true;
                }
            }
            false
        }
        (b'?', Some(ch)) if ch != b'\\' => glob_match_inner(&pattern[1..], &text[1..]),
        (a, Some(b)) if a == b => glob_match_inner(&pattern[1..], &text[1..]),
        _ => false,
    }
}

/// Loads the layered ignore files under `root` (`.gitignore`, `.ignore`,
/// `.rayignore`, `.zugignore`) plus defaults. Missing files are skipped;
/// tests use [`IgnoreRules::from_text`] with in-memory text instead.
pub fn load_for_root(root: &Path) -> IgnoreRules {
    let mut texts: Vec<String> = Vec::new();
    for name in [".gitignore", ".ignore", ".rayignore", ".zugignore"] {
        let path = root.join(name);
        if let Ok(text) = std::fs::read_to_string(&path) {
            texts.push(text);
        }
    }
    let mut patterns = Vec::new();
    for text in &texts {
        patterns.extend(text.lines().filter_map(IgnorePattern::parse_line));
    }
    IgnoreRules {
        patterns,
        defaults: default_excludes(),
        root: path_to_string(root),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_exclude_dev_caches_but_not_documents() {
        let rules = IgnoreRules::with_defaults();
        assert!(rules.is_ignored(r"C:\Projects\zug\target\release\a.h", false));
        assert!(rules.is_ignored(
            r"C:\Users\dev\Projects\hdr-ui\node_modules\react\c.js",
            false
        ));
        assert!(rules.is_ignored(r"C:\Users\dev\.venv\Lib\site.py", false));
        assert!(rules.is_ignored(r"C:\Users\dev\.cargo\registry\x", false));
        assert!(rules.is_ignored(r"C:\Users\dev\AppData\Local\Temp\scratch.txt", false));
        assert!(rules.is_ignored(r"C:\$Recycle.Bin\S-1-5\a.txt", false));
        assert!(rules.is_ignored(r"C:\Projects\zug\.git\config", false));
        assert!(!rules.is_ignored(r"C:\Users\dev\Documents\notes.md", false));
        assert!(!rules.is_ignored(r"C:\Users\dev\Desktop\screenshot-2026.png", false));
        assert!(rules.should_index(r"C:\Users\dev\Documents\notes.md", false));
    }

    #[test]
    fn gitignore_comments_blank_and_negations() {
        let rules = IgnoreRules::from_text(
            "# comment\n\n*.log\n!keep.log\nbuild/\n",
            r"C:\Projects\zug",
        );
        assert!(rules.is_ignored(r"C:\Projects\zug\a.log", false));
        assert!(!rules.is_ignored(r"C:\Projects\zug\keep.log", false));
        assert!(rules.is_ignored(r"C:\Projects\zug\build\out.bin", true));
        assert!(!rules.is_ignored(r"C:\Projects\zug\src\main.rs", false));
    }

    #[test]
    fn double_star_and_question_mark_globs() {
        assert!(glob_match("**/*.pdf", r"a\b\doc.pdf"));
        assert!(glob_match("**/*.pdf", "doc.pdf"));
        assert!(!glob_match("**/*.pdf", r"a\b\doc.txt"));
        assert!(glob_match("a/*/c.txt", r"a\b\c.txt"));
        assert!(!glob_match("a/*/c.txt", r"a\b\d\c.txt"));
        assert!(glob_match("?.txt", "a.txt"));
        assert!(!glob_match("?.txt", "ab.txt"));
    }

    #[test]
    fn escaped_hash_and_bang_are_literals() {
        let pattern = IgnorePattern::parse_line(r"\#not-a-comment").expect("literal hash");
        assert!(!pattern.negate);
        assert_eq!(pattern.glob, "#not-a-comment");
        let bang = IgnorePattern::parse_line(r"\!not-negation").expect("literal bang");
        assert!(!bang.negate);
        assert_eq!(bang.glob, "!not-negation");
    }

    #[test]
    fn zu_ignore_overrides_defaults_with_negation() {
        let mut rules = IgnoreRules::from_text("!target\n", r"C:\Projects\zug");
        rules.push_line("!node_modules");
        // Explicit negation un-ignores the default-excluded path.
        assert!(!rules.is_ignored(r"C:\Projects\zug\target\a.bin", false));
        assert!(!rules.is_ignored(r"C:\Projects\zug\node_modules\a.js", false));
        // Other defaults still apply.
        assert!(rules.is_ignored(r"C:\Projects\zug\.git\config", false));
    }

    #[test]
    fn layering_order_matches_file_list() {
        let rules = IgnoreRules::from_files(
            &[("gitignore", "*.tmp\n"), ("zugignore", "!important.tmp\n")],
            r"C:\Work",
        );
        assert!(rules.is_ignored(r"C:\Work\scratch.tmp", false));
        assert!(!rules.is_ignored(r"C:\Work\important.tmp", false));
        assert_eq!(rules.root, r"C:\Work");
    }
}
