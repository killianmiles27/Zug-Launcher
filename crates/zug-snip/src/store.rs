//! SQLite snippet store (SNIP-03): CRUD, folders, tags, pin,
//! duplicate, the 65K char cap, rich text, counters and fuzzy search
//! over name/keyword/content via `zug-search`.
//!
//! WAL mode like [`zug_search::Store`]/`zug-clip`; the file lives in
//! the lab data dir in lab mode (`%LOCALAPPDATA%\ZugLab\<name>`).
//! Counters back `{counter name}` (SNIP-02) so they persist across
//! runs. `in_memory()` is the test/dry-run constructor.

use std::collections::HashMap;
use std::fmt;

use rusqlite::{params, Connection};

use crate::model::{slug_id, validate_new, NewSnippet, Snippet, SnippetKind, MAX_SNIPPET_CHARS};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS snippets (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    keyword TEXT NOT NULL DEFAULT '',
    body TEXT NOT NULL,
    folder TEXT,
    pinned INTEGER NOT NULL DEFAULT 0,
    kind TEXT NOT NULL DEFAULT 'plain',
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    use_count INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_snippets_keyword ON snippets(keyword, id);
CREATE INDEX IF NOT EXISTS idx_snippets_folder ON snippets(folder, id);
CREATE INDEX IF NOT EXISTS idx_snippets_pinned ON snippets(pinned DESC, updated_at_ms DESC, id ASC);
CREATE TABLE IF NOT EXISTS snippet_tags (
    snippet_id TEXT NOT NULL REFERENCES snippets(id) ON DELETE CASCADE,
    tag TEXT NOT NULL,
    PRIMARY KEY (snippet_id, tag)
);
CREATE TABLE IF NOT EXISTS counters (
    name TEXT PRIMARY KEY,
    value INTEGER NOT NULL DEFAULT 0
);
";

/// Why a store call failed.
#[derive(Debug)]
pub enum StoreError {
    /// Input failed validation (name/cap/tags).
    Validation(String),
    /// No snippet with that id.
    NotFound { id: String },
    /// Keyword already bound to another snippet (or id taken).
    Duplicate(String),
    /// SQLite failure.
    Sqlite(rusqlite::Error),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation(detail) => write!(f, "invalid snippet: {detail}"),
            Self::NotFound { id } => write!(f, "no snippet with id {id:?}"),
            Self::Duplicate(detail) => write!(f, "duplicate: {detail}"),
            Self::Sqlite(err) => write!(f, "sqlite: {err}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

/// What one import batch did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// Snippets inserted.
    pub inserted: usize,
    /// Bindings skipped (duplicate keyword/name).
    pub skipped: usize,
    /// Problems worth showing the user.
    pub warnings: Vec<String>,
}

/// One search hit: the snippet plus its `zug-search` score.
#[derive(Clone, Debug, PartialEq)]
pub struct SnippetHit {
    /// The matched snippet.
    pub snippet: Snippet,
    /// Blended fuzzy score (higher ranks first).
    pub score: f64,
}

/// SQLite-backed snippet store. `Send` so hook threads can own it.
pub struct SnippetStore {
    conn: Connection,
}

impl SnippetStore {
    /// Opens (creating if needed) the store at `path`, in WAL mode.
    pub fn open(path: &std::path::Path) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        Self::init(&conn)?;
        Ok(Self { conn })
    }

    /// Ephemeral store for tests and dry-run flows.
    pub fn in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::init(&conn)?;
        Ok(Self { conn })
    }

    fn init(conn: &Connection) -> Result<(), StoreError> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA)?;
        Ok(())
    }

    fn unique_id(&self, name: &str) -> Result<String, StoreError> {
        let base = slug_id(name);
        let mut candidate = base.clone();
        let mut suffix = 2u32;
        while self.get(&candidate)?.is_some() {
            candidate = format!("{base}-{suffix}");
            suffix += 1;
        }
        Ok(candidate)
    }

    /// Creates a snippet; assigns a unique slug id, stamps times.
    pub fn create(&self, input: &NewSnippet, now_ms: i64) -> Result<Snippet, StoreError> {
        validate_new(input).map_err(StoreError::Validation)?;
        let keyword = input.keyword.trim().to_ascii_lowercase();
        if !keyword.is_empty() && self.get_by_keyword(&keyword)?.is_some() {
            return Err(StoreError::Duplicate(format!(
                "keyword {keyword:?} is already in use"
            )));
        }
        let id = self.unique_id(&input.name)?;
        let snippet = Snippet {
            id: id.clone(),
            name: input.name.trim().to_owned(),
            keyword,
            body: input.body.clone(),
            folder: input
                .folder
                .as_ref()
                .map(|folder| folder.trim().to_owned())
                .filter(|folder| !folder.is_empty()),
            tags: normalize_tags(&input.tags),
            pinned: input.pinned,
            kind: input.kind,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            use_count: 0,
        };
        self.insert(&snippet)?;
        Ok(snippet)
    }

    fn insert(&self, snippet: &Snippet) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO snippets (id, name, keyword, body, folder, pinned, kind,
                                   created_at_ms, updated_at_ms, use_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                snippet.id,
                snippet.name,
                snippet.keyword,
                snippet.body,
                snippet.folder,
                i64::from(snippet.pinned),
                snippet.kind.as_str(),
                snippet.created_at_ms,
                snippet.updated_at_ms,
                snippet.use_count,
            ],
        )?;
        for tag in &snippet.tags {
            self.conn.execute(
                "INSERT INTO snippet_tags (snippet_id, tag) VALUES (?1, ?2)",
                params![snippet.id, tag],
            )?;
        }
        Ok(())
    }

    /// Fetches by id.
    pub fn get(&self, id: &str) -> Result<Option<Snippet>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, keyword, body, folder, pinned, kind,
                    created_at_ms, updated_at_ms, use_count
             FROM snippets WHERE id = ?1",
        )?;
        let Some(row) = stmt.query_row([id], SnippetRow::from_row).ok() else {
            return Ok(None);
        };
        self.hydrate(row).map(Some)
    }

    /// Fetches by (case-insensitive) keyword.
    pub fn get_by_keyword(&self, keyword: &str) -> Result<Option<Snippet>, StoreError> {
        let keyword = keyword.trim().to_ascii_lowercase();
        if keyword.is_empty() {
            return Ok(None);
        }
        let mut stmt = self.conn.prepare(
            "SELECT id, name, keyword, body, folder, pinned, kind,
                    created_at_ms, updated_at_ms, use_count
             FROM snippets WHERE keyword = ?1 ORDER BY id ASC LIMIT 1",
        )?;
        let Some(row) = stmt.query_row([keyword], SnippetRow::from_row).ok() else {
            return Ok(None);
        };
        self.hydrate(row).map(Some)
    }

    /// Fetches by exact name (`{snippet name}`).
    pub fn get_by_name(&self, name: &str) -> Result<Option<Snippet>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, keyword, body, folder, pinned, kind,
                    created_at_ms, updated_at_ms, use_count
             FROM snippets WHERE name = ?1 ORDER BY id ASC LIMIT 1",
        )?;
        let Some(row) = stmt.query_row([name], SnippetRow::from_row).ok() else {
            return Ok(None);
        };
        self.hydrate(row).map(Some)
    }

    /// All snippets, pinned first then most recently updated.
    pub fn list(&self) -> Result<Vec<Snippet>, StoreError> {
        self.list_sorted(
            "SELECT id, name, keyword, body, folder, pinned, kind,
                    created_at_ms, updated_at_ms, use_count
             FROM snippets ORDER BY pinned DESC, updated_at_ms DESC, id ASC",
        )
    }

    /// All snippets in one folder (empty string = no folder).
    pub fn list_by_folder(&self, folder: &str) -> Result<Vec<Snippet>, StoreError> {
        let folder = folder.trim();
        if folder.is_empty() {
            return Ok(self
                .list()?
                .into_iter()
                .filter(|snippet| snippet.folder.is_none())
                .collect());
        }
        let mut stmt = self.conn.prepare(
            "SELECT id, name, keyword, body, folder, pinned, kind,
                    created_at_ms, updated_at_ms, use_count
             FROM snippets WHERE folder = ?1
             ORDER BY pinned DESC, updated_at_ms DESC, id ASC",
        )?;
        let rows = stmt
            .query_map([folder], SnippetRow::from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter().map(|row| self.hydrate(row)).collect()
    }

    /// Distinct folder names, alphabetical.
    pub fn list_folders(&self) -> Result<Vec<String>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT folder FROM snippets WHERE folder IS NOT NULL AND folder != '' ORDER BY folder ASC")?;
        let folders = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(folders)
    }

    fn list_sorted(&self, sql: &str) -> Result<Vec<Snippet>, StoreError> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt
            .query_map([], SnippetRow::from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter().map(|row| self.hydrate(row)).collect()
    }

    fn hydrate(&self, row: SnippetRow) -> Result<Snippet, StoreError> {
        let tags = self.tags_of(&row.id)?;
        Ok(Snippet {
            id: row.id,
            name: row.name,
            keyword: row.keyword,
            body: row.body,
            folder: row.folder,
            tags,
            pinned: row.pinned,
            kind: row.kind,
            created_at_ms: row.created_at_ms,
            updated_at_ms: row.updated_at_ms,
            use_count: row.use_count,
        })
    }

    fn tags_of(&self, id: &str) -> Result<Vec<String>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT tag FROM snippet_tags WHERE snippet_id = ?1 ORDER BY tag ASC")?;
        let tags = stmt
            .query_map([id], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(tags)
    }

    /// Replaces the mutable fields of snippet `id` (name, keyword,
    /// body, folder, tags, pinned, kind) and stamps `updated_at_ms`.
    pub fn update(&self, id: &str, input: &NewSnippet, now_ms: i64) -> Result<Snippet, StoreError> {
        validate_new(input).map_err(StoreError::Validation)?;
        let mut current = self
            .get(id)?
            .ok_or_else(|| StoreError::NotFound { id: id.to_owned() })?;
        let keyword = input.keyword.trim().to_ascii_lowercase();
        if !keyword.is_empty() {
            if let Some(other) = self.get_by_keyword(&keyword)? {
                if other.id != id {
                    return Err(StoreError::Duplicate(format!(
                        "keyword {keyword:?} is already in use"
                    )));
                }
            }
        }
        current.name = input.name.trim().to_owned();
        current.keyword = keyword;
        current.body = input.body.clone();
        current.folder = input
            .folder
            .as_ref()
            .map(|folder| folder.trim().to_owned())
            .filter(|folder| !folder.is_empty());
        current.pinned = input.pinned;
        current.kind = input.kind;
        current.updated_at_ms = now_ms;
        self.conn.execute(
            "UPDATE snippets SET name = ?1, keyword = ?2, body = ?3, folder = ?4,
                                pinned = ?5, kind = ?6, updated_at_ms = ?7
             WHERE id = ?8",
            params![
                current.name,
                current.keyword,
                current.body,
                current.folder,
                i64::from(current.pinned),
                current.kind.as_str(),
                current.updated_at_ms,
                id,
            ],
        )?;
        self.conn
            .execute("DELETE FROM snippet_tags WHERE snippet_id = ?1", [id])?;
        current.tags = normalize_tags(&input.tags);
        for tag in &current.tags {
            self.conn.execute(
                "INSERT INTO snippet_tags (snippet_id, tag) VALUES (?1, ?2)",
                params![id, tag],
            )?;
        }
        Ok(current)
    }

    /// Deletes a snippet (and its tags via cascade). `true` if the
    /// id existed.
    pub fn delete(&self, id: &str) -> Result<bool, StoreError> {
        let removed = self
            .conn
            .execute("DELETE FROM snippets WHERE id = ?1", [id])?;
        Ok(removed > 0)
    }

    /// Duplicates a snippet (`copy` of the name, fresh keyword-free
    /// body so the clone never steals an expansion).
    pub fn duplicate(&self, id: &str, now_ms: i64) -> Result<Snippet, StoreError> {
        let original = self
            .get(id)?
            .ok_or_else(|| StoreError::NotFound { id: id.to_owned() })?;
        let input = NewSnippet {
            name: format!("{} (copy)", original.name),
            keyword: String::new(),
            body: original.body.clone(),
            folder: original.folder.clone(),
            tags: original.tags.clone(),
            pinned: false,
            kind: original.kind,
        };
        self.create(&input, now_ms)
    }

    /// Sets the pinned flag.
    pub fn set_pinned(&self, id: &str, pinned: bool, now_ms: i64) -> Result<Snippet, StoreError> {
        let mut snippet = self
            .get(id)?
            .ok_or_else(|| StoreError::NotFound { id: id.to_owned() })?;
        snippet.pinned = pinned;
        snippet.updated_at_ms = now_ms;
        self.conn.execute(
            "UPDATE snippets SET pinned = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![i64::from(pinned), now_ms, id],
        )?;
        Ok(snippet)
    }

    /// Agents `use_count` (called after a successful expansion).
    pub fn record_use(&self, id: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE snippets SET use_count = use_count + 1 WHERE id = ?1",
            [id],
        )?;
        Ok(())
    }

    /// Increments the `{counter name}` counter and returns its value.
    pub fn increment_counter(&self, name: &str) -> Result<u64, StoreError> {
        self.conn.execute(
            "INSERT INTO counters (name, value) VALUES (?1, 1)
             ON CONFLICT(name) DO UPDATE SET value = value + 1",
            [name],
        )?;
        self.get_counter(name)
    }

    /// Current `{counter name}` value without incrementing.
    pub fn get_counter(&self, name: &str) -> Result<u64, StoreError> {
        let value = self
            .conn
            .query_row(
                "SELECT value FROM counters WHERE name = ?1",
                [name],
                |row| row.get::<_, i64>(0),
            )
            .ok();
        Ok(value.unwrap_or(0).max(0) as u64)
    }

    /// Inserts imported snippets, skipping duplicate keywords/names.
    /// Over-cap bodies are skipped with a warning (never truncated
    /// silently).
    pub fn import_many(
        &self,
        inputs: &[NewSnippet],
        now_ms: i64,
    ) -> Result<ImportReport, StoreError> {
        let mut report = ImportReport::default();
        for input in inputs {
            match self.create(input, now_ms) {
                Ok(_) => report.inserted += 1,
                Err(StoreError::Duplicate(_)) => report.skipped += 1,
                Err(err) => report.warnings.push(err.to_string()),
            }
        }
        Ok(report)
    }

    /// Fuzzy search over name/keyword/content/tags via `zug-search`.
    /// Empty query returns everything (pinned first). Keyword/alias
    /// fields carry the snippet keyword so exact keywords rank as
    /// Tier 0.
    pub fn search(&self, query: &str) -> Result<Vec<SnippetHit>, StoreError> {
        let all = self.list()?;
        Ok(search_snippets(query, &all))
    }
}

/// Ranks `snippets` for `query` without touching SQLite (shared by
/// [`SnippetStore::search`] and tests). Empty/blank query returns
/// pinned-first order.
pub fn search_snippets(query: &str, snippets: &[Snippet]) -> Vec<SnippetHit> {
    let query = query.trim();
    if query.is_empty() {
        return snippets
            .iter()
            .cloned()
            .map(|snippet| SnippetHit {
                snippet,
                score: 0.0,
            })
            .collect();
    }
    let items: Vec<zug_search::SearchItem> = snippets.iter().map(snippet_to_search_item).collect();
    let mut by_id: HashMap<String, &Snippet> = HashMap::new();
    for snippet in snippets {
        by_id.insert(snippet.id.clone(), snippet);
    }
    zug_search::rank(query, &items)
        .into_iter()
        .filter_map(|scored| {
            by_id.get(&scored.item.id).map(|snippet| SnippetHit {
                snippet: (*snippet).clone(),
                score: scored.breakdown.total,
            })
        })
        .collect()
}

/// Converts a snippet to the `zug-search` row used for ranking.
/// Body text goes in the subtitle field so content matches rank too
/// (preview-capped to keep the row small).
fn snippet_to_search_item(snippet: &Snippet) -> zug_search::SearchItem {
    let mut keywords: Vec<String> = snippet
        .tags
        .iter()
        .map(|tag| tag.to_ascii_lowercase())
        .collect();
    if !snippet.keyword.is_empty() {
        keywords.push(snippet.keyword.clone());
    }
    if let Some(folder) = &snippet.folder {
        keywords.push(folder.to_ascii_lowercase());
    }
    let preview: String = snippet.preview().chars().take(240).collect();
    let mut item = zug_search::SearchItem::new(
        snippet.id.clone(),
        snippet.name.clone(),
        zug_search::ItemKind::Command,
    )
    .subtitle(preview)
    .keywords(keywords);
    if !snippet.keyword.is_empty() {
        item = item.aliases([snippet.keyword.clone()]);
    }
    if snippet.pinned {
        item = item.frecency(0.5);
    }
    item
}

/// Trims, lowercases and de-duplicates tags (order-preserving).
fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tag in tags {
        let tag = tag.trim().to_ascii_lowercase();
        if !tag.is_empty() && !out.contains(&tag) {
            out.push(tag);
        }
    }
    out
}

struct SnippetRow {
    id: String,
    name: String,
    keyword: String,
    body: String,
    folder: Option<String>,
    pinned: bool,
    kind: SnippetKind,
    created_at_ms: i64,
    updated_at_ms: i64,
    use_count: i64,
}

impl SnippetRow {
    fn from_row(row: &rusqlite::Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            name: row.get(1)?,
            keyword: row.get(2)?,
            body: row.get(3)?,
            folder: row.get(4)?,
            pinned: row.get::<_, i64>(5)? != 0,
            kind: SnippetKind::parse(&row.get::<_, String>(6)?).unwrap_or_default(),
            created_at_ms: row.get(7)?,
            updated_at_ms: row.get(8)?,
            use_count: row.get(9)?,
        })
    }
}

/// Body cap constant re-export for callers that only need the limit.
pub const CAP: usize = MAX_SNIPPET_CHARS;

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> SnippetStore {
        SnippetStore::in_memory().expect("in-memory store")
    }

    fn sig() -> NewSnippet {
        NewSnippet::new("Email signature", "Best regards,\nAda")
            .with_keyword("sig")
            .with_tags(vec!["work".to_owned(), "Email".to_owned()])
            .with_folder("Work")
    }

    #[test]
    fn crud_round_trip_with_tags_and_slugs() {
        let store = store();
        let created = store.create(&sig(), 100).expect("create");
        assert_eq!(created.id, "email-signature");
        assert_eq!(
            created.tags,
            vec!["work", "email"],
            "tags are stored lowercased, in input order"
        );
        assert_eq!(created.folder.as_deref(), Some("Work"));
        assert_eq!(created.created_at_ms, 100);
        assert_eq!(created.use_count, 0);

        let fetched = store.get("email-signature").expect("get").expect("some");
        assert_eq!(
            fetched.tags,
            vec!["email", "work"],
            "reads return tags sorted"
        );
        assert_eq!(fetched.id, created.id);
        assert_eq!(fetched.name, created.name);
        assert_eq!(fetched.body, created.body);
        assert_eq!(fetched.keyword, created.keyword);
        assert_eq!(served_by(&store, "sig"), created.id);
        assert_eq!(
            store
                .get_by_name("Email signature")
                .expect("by name")
                .expect("some")
                .id,
            created.id
        );

        let updated = store
            .update(
                &created.id,
                &NewSnippet::new("Email signature v2", "Regards"),
                200,
            )
            .expect("update");
        assert_eq!(updated.name, "Email signature v2");
        assert_eq!(updated.updated_at_ms, 200);
        assert_eq!(updated.use_count, 0);
        assert!(store.get_by_keyword("sig").expect("old kw").is_none());

        assert!(store.delete(&created.id).expect("delete"));
        assert!(!store.delete(&created.id).expect("delete again"));
        assert!(store.get(&created.id).expect("gone").is_none());
    }

    fn served_by(store: &SnippetStore, keyword: &str) -> String {
        store
            .get_by_keyword(keyword)
            .expect("lookup")
            .expect("found")
            .id
    }

    #[test]
    fn duplicate_keywords_are_refused_but_empty_ones_are_fine() {
        let store = store();
        store
            .create(&NewSnippet::new("One", "1").with_keyword("hi"), 1)
            .expect("one");
        assert!(matches!(
            store.create(&NewSnippet::new("Two", "2").with_keyword("HI"), 2),
            Err(StoreError::Duplicate(_))
        ));
        store
            .create(&NewSnippet::new("Three", "3"), 3)
            .expect("no keyword");
        store
            .create(&NewSnippet::new("Four", "4"), 4)
            .expect("no keyword again");
    }

    #[test]
    fn cap_is_enforced_on_create_and_update() {
        let store = store();
        let big = NewSnippet::new("Big", "x".repeat(MAX_SNIPPET_CHARS + 1));
        assert!(matches!(
            store.create(&big, 1),
            Err(StoreError::Validation(_))
        ));
        let small = store
            .create(&NewSnippet::new("Small", "ok"), 1)
            .expect("small");
        assert!(store.update(&small.id, &big, 2).is_err());
    }

    #[test]
    fn pin_duplicate_and_use_count() {
        let store = store();
        let original = store.create(&sig(), 10).expect("create");
        let pinned = store.set_pinned(&original.id, true, 20).expect("pin");
        assert!(pinned.pinned);
        store.record_use(&original.id).expect("use");
        store.record_use(&original.id).expect("use");
        assert_eq!(
            store
                .get(&original.id)
                .expect("get")
                .expect("some")
                .use_count,
            2
        );

        let copy = store.duplicate(&original.id, 30).expect("duplicate");
        assert_eq!(copy.name, "Email signature (copy)");
        assert_eq!(copy.keyword, "", "clone must not steal the keyword");
        assert_ne!(copy.id, original.id);
        assert!(!copy.pinned);
        assert!(store.duplicate("missing", 30).is_err());
    }

    #[test]
    fn folders_list_and_filter() {
        let store = store();
        store
            .create(&NewSnippet::new("A", "a").with_folder("Work"), 1)
            .expect("a");
        store
            .create(&NewSnippet::new("B", "b").with_folder("Work"), 2)
            .expect("b");
        store
            .create(&NewSnippet::new("C", "c").with_folder("Home"), 3)
            .expect("c");
        assert_eq!(
            store.list_folders().expect("folders"),
            vec!["Home".to_owned(), "Work".to_owned()]
        );
        assert_eq!(store.list_by_folder("Work").expect("work").len(), 2);
        assert_eq!(store.list_by_folder("").expect("none").len(), 0);
    }

    #[test]
    fn rich_text_kinds_persist_verbatim() {
        let store = store();
        let html = store
            .create(
                &NewSnippet::new("Bold", "<b>hi</b>").with_kind(SnippetKind::Html),
                1,
            )
            .expect("html");
        assert_eq!(html.kind, SnippetKind::Html);
        let fetched = store.get(&html.id).expect("get").expect("some");
        assert_eq!(fetched.body, "<b>hi</b>");
        assert_eq!(fetched.preview(), "hi");
        let rtf = store
            .create(
                &NewSnippet::new("Rtf", "{\\rtf1 hi}").with_kind(SnippetKind::Rtf),
                2,
            )
            .expect("rtf");
        assert_eq!(rtf.kind, SnippetKind::Rtf);
    }

    #[test]
    fn counters_persist_across_calls() {
        let store = store();
        assert_eq!(store.get_counter("visits").expect("c"), 0);
        assert_eq!(store.increment_counter("visits").expect("c"), 1);
        assert_eq!(store.increment_counter("visits").expect("c"), 2);
        assert_eq!(store.get_counter("visits").expect("c"), 2);
        assert_eq!(store.increment_counter("other").expect("c"), 1);
    }

    #[test]
    fn search_ranks_by_keyword_then_content() {
        let store = store();
        store
            .create(
                &NewSnippet::new("Email signature", "Best regards").with_keyword("sig"),
                1,
            )
            .expect("sig");
        store
            .create(
                &NewSnippet::new("Birthday", "many happy returns").with_keyword("bday"),
                2,
            )
            .expect("bday");
        let hits = store.search("sig").expect("search");
        assert!(!hits.is_empty());
        assert_eq!(hits[0].snippet.keyword, "sig", "exact keyword ranks first");
        let content = store.search("happy returns").expect("content");
        assert!(!content.is_empty());
        assert_eq!(content[0].snippet.name, "Birthday");
        assert_eq!(store.search("").expect("all").len(), 2);
        assert_eq!(store.search("zzz-no-match").expect("none").len(), 0);
    }

    #[test]
    fn import_many_skips_duplicates_and_over_cap() {
        let store = store();
        store.create(&sig(), 1).expect("seed");
        let inputs = vec![
            NewSnippet::new("Email signature", "other").with_keyword("other"),
            NewSnippet::new("Copy", "c").with_keyword("sig"),
            NewSnippet::new("Huge", "x".repeat(MAX_SNIPPET_CHARS + 1)),
        ];
        let report = store.import_many(&inputs, 2).expect("import");
        assert_eq!(report.inserted, 1);
        assert_eq!(report.skipped, 1);
        assert_eq!(report.warnings.len(), 1);
    }

    #[test]
    fn scored_search_exposes_score_breakdown_path() {
        let snippets = vec![
            Snippet {
                id: "a".to_owned(),
                name: "Deploy".to_owned(),
                keyword: "ship".to_owned(),
                body: "cargo test".to_owned(),
                folder: None,
                tags: Vec::new(),
                pinned: false,
                kind: SnippetKind::Plain,
                created_at_ms: 1,
                updated_at_ms: 1,
                use_count: 0,
            },
            Snippet {
                id: "b".to_owned(),
                name: "Ship it".to_owned(),
                keyword: String::new(),
                body: "deploy today".to_owned(),
                folder: None,
                tags: Vec::new(),
                pinned: false,
                kind: SnippetKind::Plain,
                created_at_ms: 2,
                updated_at_ms: 2,
                use_count: 0,
            },
        ];
        let hits = search_snippets("ship", &snippets);
        assert_eq!(hits[0].snippet.id, "a", "keyword alias matches first");
        assert!(hits.iter().all(|hit| hit.score > 0.0));
    }
}
