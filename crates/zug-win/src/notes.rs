//! WINT-13 - Notes (floating markdown notes).
//! Pure offline logic: markdown outline/todo parsing, an
//! in-memory note store, and payload builders for the floating
//! window and send-to-AI. The host maps the store to real .md
//! files in a user-owned folder (OneDrive/git sync).

use std::collections::BTreeMap;
use std::path::Path;

use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use serde::{Deserialize, Serialize};
use zug_search::{ItemKind, SearchItem};

/// One heading in a note's outline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlineHeading {
    pub level: u8,
    pub text: String,
}

/// One markdown task-list item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoItem {
    pub text: String,
    pub done: bool,
}

/// One note file's parsed shape.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub file_name: String,
    pub title: String,
    pub body: String,
    pub outline: Vec<OutlineHeading>,
    pub todos: Vec<TodoItem>,
}

/// Extracts heading outline + task list with pulldown-cmark.
pub fn analyze_markdown(file_name: &str, body: &str) -> Note {
    let mut headings: Vec<OutlineHeading> = Vec::new();
    let mut todos: Vec<TodoItem> = Vec::new();
    let mut pending_heading: Option<u8> = None;
    let mut pending_task: Option<bool> = None;
    let mut text = String::new();
    let mut in_code = 0usize;
    let mut title = String::new();
    for event in Parser::new(body) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    pending_heading = Some(level as u8);
                    text.clear();
                }
                Tag::Item => {
                    pending_task = Some(false);
                    text.clear();
                }
                Tag::CodeBlock(_) => in_code += 1,
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(_) => {
                    if let Some(level) = pending_heading.take() {
                        let heading = text.trim().to_owned();
                        if !heading.is_empty() {
                            if title.is_empty() && level == 1 {
                                title = heading.clone();
                            }
                            headings.push(OutlineHeading {
                                level,
                                text: heading,
                            });
                        }
                    }
                }
                TagEnd::Item => {
                    if let Some(done) = pending_task.take() {
                        let task = text.trim().to_owned();
                        let (done, task) = peel_task_marker(done, &task);
                        if !task.is_empty() {
                            todos.push(TodoItem { text: task, done });
                        }
                    }
                }
                TagEnd::CodeBlock => in_code = in_code.saturating_sub(1),
                _ => {}
            },
            Event::Text(inner) => {
                if in_code == 0 {
                    text.push_str(&inner);
                }
            }
            Event::Code(inner) => text.push_str(&inner),
            _ => {}
        }
    }
    if title.is_empty() {
        let stem = Path::new(file_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(file_name)
            .replace('-', " ");
        title = stem
            .split_whitespace()
            .map(|w| {
                let mut chars = w.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        if title.is_empty() {
            title = file_name.to_owned();
        }
    }
    Note {
        file_name: file_name.to_owned(),
        title,
        body: body.to_owned(),
        outline: headings,
        todos,
    }
}

/// Without GFM task-list option, markers arrive as text; peel them.
fn peel_task_marker(done: bool, task: &str) -> (bool, String) {
    let trimmed = task.trim_start();
    if let Some(rest) = trimmed
        .strip_prefix("[x]")
        .or_else(|| trimmed.strip_prefix("[X]"))
    {
        return (true, rest.trim().to_owned());
    }
    if let Some(rest) = trimmed.strip_prefix("[ ]") {
        return (done, rest.trim().to_owned());
    }
    (done, task.to_owned())
}

/// The outline only.
pub fn parse_outline(body: &str) -> Vec<OutlineHeading> {
    analyze_markdown("note.md", body).outline
}

/// The task list only.
pub fn parse_todos(body: &str) -> Vec<TodoItem> {
    analyze_markdown("note.md", body).todos
}

impl Note {
    /// This note as a searchable row (subtitle is the file name).
    pub fn search_item(&self, root: &Path) -> SearchItem {
        let path = root
            .join(&self.file_name)
            .to_string_lossy()
            .replace('/', "\\");
        let mut keywords: Vec<String> = vec!["note".to_owned()];
        for heading in &self.outline {
            for word in heading.text.split_whitespace() {
                let word = word
                    .trim_matches(|c: char| c.is_ascii_punctuation())
                    .to_ascii_lowercase();
                if word.len() >= 3 {
                    keywords.push(word);
                }
            }
        }
        for todo in &self.todos {
            if !todo.done {
                keywords.push("todo".to_owned());
            }
        }
        keywords.sort();
        keywords.dedup();
        SearchItem::new(
            format!("note:{}", self.file_name),
            self.title.clone(),
            ItemKind::File,
        )
        .subtitle(self.file_name.clone())
        .path(path)
        .extension("md")
        .keywords(keywords)
    }
}

/// In-memory note store over one user-owned folder.
/// The host maps entries to real .md files under `root`.
#[derive(Clone, Debug, Default)]
pub struct NoteStore {
    /// Folder label (display only; no disk I/O here).
    pub root: String,
    files: BTreeMap<String, String>,
}

impl NoteStore {
    /// Creates an empty store for `root`.
    pub fn new(root: impl Into<String>) -> Self {
        Self {
            root: root.into(),
            files: BTreeMap::new(),
        }
    }

    /// Validates a plain .md file name (no separators / traversal).
    pub fn validate_name(file_name: &str) -> Result<(), String> {
        let name = file_name.trim();
        let bad = name.is_empty()
            || name.contains('/')
            || name.contains('\\')
            || name.contains("..")
            || name.contains('\0');
        if bad {
            return Err("note file name must be a plain .md name".to_owned());
        }
        Ok(())
    }

    /// Creates (or overwrites) one note.
    pub fn write(&mut self, file_name: &str, body: &str) -> Result<Note, String> {
        Self::validate_name(file_name)?;
        self.files.insert(file_name.to_owned(), body.to_owned());
        Ok(analyze_markdown(file_name, body))
    }

    /// Reads one note (`None` when absent).
    pub fn read(&self, file_name: &str) -> Option<Note> {
        self.files
            .get(file_name)
            .map(|body| analyze_markdown(file_name, body))
    }

    /// Lists every note (sorted by file name).
    pub fn list(&self) -> Vec<Note> {
        self.files
            .iter()
            .map(|(name, body)| analyze_markdown(name, body))
            .collect()
    }

    /// Deletes one note (returns whether it existed).
    pub fn delete(&mut self, file_name: &str) -> bool {
        self.files.remove(file_name).is_some()
    }

    /// Every file name (sorted).
    pub fn file_names(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
    }
}

/// Floating-window request the shell shows always-on-top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowRequest {
    pub title: String,
    pub body: String,
    pub always_on_top: bool,
}

/// Builds the always-on-top window request for one note.
pub fn always_on_top_request(note: &Note) -> WindowRequest {
    WindowRequest {
        title: note.title.clone(),
        body: note.body.clone(),
        always_on_top: true,
    }
}

/// Builds the Ctrl+J send-to-AI payload for one note. Pure data.
pub fn build_ai_payload(note: &Note, extra: &str) -> String {
    let mut payload = format!("# {}\n\n", note.title);
    if !note.todos.is_empty() {
        payload.push_str("## Todos\n");
        for todo in &note.todos {
            payload.push_str(if todo.done { "- [x] " } else { "- [ ] " });
            payload.push_str(&todo.text);
            payload.push('\n');
        }
        payload.push('\n');
    }
    payload.push_str(note.body.trim());
    payload.push('\n');
    let extra = extra.trim();
    if !extra.is_empty() {
        payload.push_str("\n---\n");
        payload.push_str(extra);
        payload.push('\n');
    }
    payload
}

/// Every note as a searchable row.
pub fn search_items_for(notes: &[Note], root: &Path) -> Vec<SearchItem> {
    notes.iter().map(|note| note.search_item(root)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str =
        "# Launch plan\n\nIntro paragraph.\n\n## Milestones\n\n- [x] Wire parser\n- [ ] Ship lab tests\n- [ ] Review with coordinator\n";

    #[test]
    fn outline_and_todos_come_from_pulldown_cmark() {
        let note = analyze_markdown("launch-plan.md", SAMPLE);
        assert_eq!(note.title, "Launch plan");
        assert_eq!(note.outline.len(), 2);
        assert_eq!(note.outline[1].text, "Milestones");
        assert_eq!(note.todos.len(), 3);
        assert!(note.todos[0].done);
        assert!(!note.todos[1].done);
        assert_eq!(parse_outline(SAMPLE).len(), 2);
        assert_eq!(parse_todos(SAMPLE).len(), 3);
        let fallback = analyze_markdown("my-ideas.md", "no heading here");
        assert_eq!(fallback.title, "My Ideas");
        let code = analyze_markdown("a.md", "# T\n\n```\n## fake\n```\n\n## Real\n");
        assert_eq!(code.outline.len(), 2);
        assert_eq!(code.outline[1].text, "Real");
    }

    #[test]
    fn store_crud_round_trips() {
        let mut store = NoteStore::new(r"C:\Notes");
        assert!(store.read("launch.md").is_none());
        let written = store.write("launch.md", SAMPLE).expect("write");
        assert_eq!(written.todos.len(), 3);
        let read = store.read("launch.md").expect("note exists");
        assert_eq!(read.body, SAMPLE);
        assert_eq!(store.list().len(), 1);
        assert_eq!(store.file_names(), ["launch.md"]);
        assert!(NoteStore::validate_name("../escape.md").is_err());
        assert!(NoteStore::validate_name("").is_err());
        assert!(store.delete("launch.md"));
        assert!(!store.delete("launch.md"));
        assert!(store.read("launch.md").is_none());
    }

    #[test]
    fn window_and_ai_payloads_carry_title_body_and_todos() {
        let note = analyze_markdown("launch-plan.md", SAMPLE);
        let window = always_on_top_request(&note);
        assert!(window.always_on_top);
        assert_eq!(window.title, "Launch plan");
        assert!(window.body.contains("Milestones"));
        let payload = build_ai_payload(&note, "summarize the open todos");
        assert!(payload.contains("# Launch plan"), "{payload}");
        assert!(payload.contains("[ ] Ship lab tests"), "{payload}");
        assert!(payload.contains("summarize the open todos"), "{payload}");
        let item = note.search_item(Path::new(r"C:\Notes"));
        assert_eq!(item.kind, ItemKind::File);
        assert_eq!(item.extension, "md");
        assert!(item.keywords.contains(&"todo".to_owned()));
        let items = search_items_for(&[note], Path::new(r"C:\Notes"));
        assert_eq!(items.len(), 1);
    }
}
