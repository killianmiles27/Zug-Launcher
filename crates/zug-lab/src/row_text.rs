//! Search result labels shared by the GPUI renderer and the lab layout dump.
use crate::state::{Row, StateSnapshot};

/// The human label for a row's internal kind tag.
///
/// Search rows carry lower-case kind ids (`files`, `apps`, `ai`); the type
/// column is user-facing, so it shows `Files`, `Applications`, `Quick AI` —
/// never a raw slug.
pub fn tag_label(tag: &str) -> String {
    let friendly = match tag {
        "files" | "file" => "Files",
        "apps" | "application" => "Applications",
        "ai" => "Quick AI",
        "display" => "Display",
        "audio" => "Audio",
        "clipboard" => "Clipboard",
        "settings" => "Settings",
        "folder" => "Folders",
        "emoji" => "Emoji",
        "browser" => "Browser",
        "extension" => "Extensions",
        "developer" => "Developer",
        "keyboard" => "Keyboard",
        _ => "",
    };
    if !friendly.is_empty() {
        return friendly.to_owned();
    }
    let mut chars = tag.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Filesystem path behind a `File`/`Folder` row, when the row carries one.
///
/// Root File rows keep the full path in their `root-file:<path>` id and in
/// the subtitle (`desktop_shell::publish_root_files`); File Search rows keep
/// it in the subtitle. A subtitle without a path separator is a label
/// (`Documents`), not a path, and any other row kind never asks for a file
/// icon at all.
pub fn row_file_path(row: &Row) -> Option<&str> {
    if let Some(path) = row
        .id
        .strip_prefix("root-file:")
        .filter(|path| !path.trim().is_empty())
    {
        return Some(path);
    }
    if !is_file_tag(&row.tag) {
        return None;
    }
    let path = row.subtitle.trim();
    (path.contains('\\') || path.contains('/')).then_some(path)
}

/// Whether `tag` names a filesystem row (`File`, `Folder`, or the lower-case
/// search-kind slugs).
fn is_file_tag(tag: &str) -> bool {
    matches!(tag, "File" | "files" | "Folder" | "folders")
}

/// One stemmed, lower-cased word of `text` (`Files` → `file`,
/// `app`/`Applications` → `application`): the comparison currency for
/// the quiet-row rules below, so a subtitle or tag that merely restates
/// the title in another inflection still reads as a restatement.
fn stem_word(word: &str) -> String {
    let lower: String = word.chars().flat_map(char::to_lowercase).collect();
    let stemmed = lower
        .strip_suffix('s')
        .filter(|stem| stem.chars().count() > 2)
        .unwrap_or(&lower);
    match stemmed {
        "app" => "application".to_owned(),
        other => other.to_owned(),
    }
}

/// The stemmed words of `text`, split on every non-alphanumeric run.
fn word_tokens(text: &str) -> Vec<String> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(stem_word)
        .collect()
}

/// Words that carry no information in a subtitle: articles, prepositions,
/// the brand, and the generic action verbs every command title already
/// spends (`Find files by name` says no more than `Search Files` once
/// `find`/`by`/`name` are gone). Compared against stemmed tokens.
fn is_generic_subtitle_word(word: &str) -> bool {
    matches!(
        word,
        "a" | "an"
            | "the"
            | "by"
            | "on"
            | "off"
            | "in"
            | "to"
            | "for"
            | "of"
            | "and"
            | "or"
            | "with"
            | "your"
            | "own"
            | "from"
            | "via"
            | "about"
            | "into"
            | "while"
            | "name"
            | "find"
            | "search"
            | "launch"
            | "open"
            | "switch"
            | "toggle"
            | "turn"
            | "ask"
            | "browse"
            | "start"
            | "zug"
    )
}

/// The subtitle a row actually paints, or `None` when it only restates
/// the title.
///
/// Quiet command rows (`Search Files` / "Find files by name",
/// `Toggle HDR` / "Switch HDR on/off", `Open Settings` / "Zug settings")
/// gain nothing from the echo, so it is dropped. The rule is generic
/// after the known catalog phrases: strip generic verbs, stopwords and
/// the brand, and when every remaining content word already appears in
/// the title the subtitle is a restatement and goes too. Useful context
/// always survives because any word the title does not say (`Pause
/// hotkeys in games`, `Search copied items`, a publisher name) keeps
/// the whole line. File paths are never dropped: a subtitle that is a
/// path (or the [`row_file_path`] behind the row) always paints.
pub fn visible_subtitle(row: &Row) -> Option<&str> {
    let subtitle = row.subtitle.trim();
    if subtitle.is_empty() {
        return None;
    }
    let normalized = subtitle
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    const REDUNDANT_SUBTITLES: [&str; 5] = [
        "find files by name",
        "launch an app",
        "launch an application",
        "switch hdr on/off",
        "zug settings",
    ];
    if REDUNDANT_SUBTITLES.contains(&normalized.as_str()) {
        return None;
    }
    let looks_like_path = subtitle.contains('\\')
        || subtitle.starts_with('/')
        || subtitle.contains("://")
        || (subtitle.contains('/')
            && subtitle
                .rsplit('/')
                .next()
                .is_some_and(|last| last.contains('.')));
    if looks_like_path || row_file_path(row).is_some() {
        return Some(subtitle);
    }
    if normalized == "application" && row.tag.eq_ignore_ascii_case("application") {
        return None;
    }
    let title_words = word_tokens(&row.title);
    let content: Vec<String> = word_tokens(subtitle)
        .into_iter()
        .filter(|word| !is_generic_subtitle_word(word))
        .collect();
    if content.is_empty() || content.iter().all(|word| title_words.contains(word)) {
        return None;
    }
    Some(subtitle)
}

/// The right-aligned type tag a row actually paints, or `None` when the
/// tag merely repeats words the title already says (`Search Files` needs
/// no `Files` tag, `Open Settings` no `Settings` tag). A tag that adds
/// the row's type (`Application` on `Arc`, `Display` on `Toggle HDR`)
/// is kept: it is context, not an echo.
pub fn visible_tag(row: &Row) -> Option<String> {
    let label = tag_label(&row.tag);
    if label.trim().is_empty() {
        return None;
    }
    let title_words = word_tokens(&row.title);
    let tag_words = word_tokens(&label);
    if !tag_words.is_empty() && tag_words.iter().all(|word| title_words.contains(word)) {
        return None;
    }
    Some(label)
}

/// Primary action label for the footer, from the selected row.
///
/// The verb names the selected action, not a generic "open": the
/// well-known commands carry their own titles as the label
/// (`Search Files`, `Toggle HDR`, `Open Settings`), applications and
/// quicklinks open, windows move, and anything else falls back to
/// `Run Command`. File/folder rows and an empty selection read `Open`.
/// Pure so the label table is unit-testable headlessly.
pub fn primary_action_label(row: Option<&Row>) -> &'static str {
    let Some(row) = row else {
        return "Open";
    };
    if row.tag == "Calculator" {
        return "Copy Answer";
    }
    if row.id.starts_with("settings:") || row.id == "open-settings" || row.tag == "Windows Settings"
    {
        return "Open Settings";
    }
    if row.id == "quick-ai" {
        return "Ask AI";
    }
    if row.id == "search-files" {
        return "Search Files";
    }
    if row.id == "toggle-hdr" {
        return "Toggle HDR";
    }
    if row.id == "search-apps" {
        return "Search Applications";
    }
    if row.id == "clipboard-history" {
        return "Open Clipboard History";
    }
    if row.id.starts_with("quicklink:") {
        return "Open Quicklink";
    }
    if row.id.starts_with("window-") {
        return "Move Window";
    }
    match row.tag.as_str() {
        "Application" | "application" | "apps" => "Open Application",
        "File" | "file" | "files" | "Folder" | "folder" | "folders" => "Open",
        _ => "Run Command",
    }
}

/// The footer's quiet status count for `snapshot`.
///
/// A typed query counts results (`1 result`, `6 results`, `0 results`);
/// idle, a single `Commands` section counts commands and anything else
/// counts items. Pure so the singular/plural table is unit-testable
/// headlessly.
pub fn footer_count_label(snapshot: &StateSnapshot) -> String {
    let count = snapshot.rows.len();
    if !snapshot.query.trim().is_empty() {
        return if count == 1 {
            "1 result".to_owned()
        } else {
            format!("{count} results")
        };
    }
    let only_commands = snapshot.sections.len() == 1 && snapshot.sections[0].id == "commands";
    if only_commands {
        if count == 1 {
            "1 command".to_owned()
        } else {
            format!("{count} commands")
        }
    } else if count == 1 {
        "1 item".to_owned()
    } else {
        format!("{count} items")
    }
}
