//! AI Chat window store (AI-05): SQLite (WAL, `rusqlite` bundled) for
//! conversations, projects, pinned flags, message branching, soft-delete
//! (Recently Deleted) and clean `.md` export.
//!
//! Layout mirrors Raycast's AI Chat window — history sidebar (projects +
//! pinned), search chats, branch-from-message, archive, Recently Deleted —
//! but every chat stays local (device → provider, never proxied; see the
//! crate root docs). Schema:
//!
//! * `projects(id, name, created_at_ms)` — sidebar project folders.
//! * `conversations(id, title, project_id, pinned, archived, deleted,
//!   deleted_at_ms, created_at_ms, updated_at_ms)` — one row per chat.
//!   `deleted != 0` is the soft-delete flag (Recently Deleted); the row
//!   stays until the conversation is expunged.
//! * `messages(id, conversation_id, parent_id, role, content, model,
//!   created_at_ms)` — a tree via `parent_id`: the root has `NULL`, a
//!   branch is a sibling sharing a parent. `path_to_root` reconstructs
//!   one branch's thread; `children_of` lists a message's continuations
//!   (more than one child = a branch point).
//!
//! Search is a case-insensitive `LIKE` over message content + conversation
//! titles (offline, no FTS dependency). Export emits clean markdown.
//! Timestamps are millisecond stamps from [`now_ms`]; ordering tests do
//! not depend on wall time.

use rusqlite::{params, Connection};

use crate::{adapter::Role, AiError};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS projects (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS conversations (
    id INTEGER PRIMARY KEY,
    title TEXT NOT NULL,
    project_id INTEGER REFERENCES projects(id) ON DELETE SET NULL,
    pinned INTEGER NOT NULL DEFAULT 0,
    archived INTEGER NOT NULL DEFAULT 0,
    deleted INTEGER NOT NULL DEFAULT 0,
    deleted_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_conversations_updated
    ON conversations(updated_at_ms DESC, id ASC);
CREATE INDEX IF NOT EXISTS idx_conversations_deleted
    ON conversations(deleted, updated_at_ms DESC, id ASC);
CREATE TABLE IF NOT EXISTS messages (
    id INTEGER PRIMARY KEY,
    conversation_id INTEGER NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    parent_id INTEGER REFERENCES messages(id) ON DELETE SET NULL,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    model TEXT,
    created_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_messages_conv
    ON messages(conversation_id, id);
CREATE INDEX IF NOT EXISTS idx_messages_parent
    ON messages(parent_id, id);
";

/// One `projects` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    /// Primary key.
    pub id: i64,
    /// Display name.
    pub name: String,
    /// Creation stamp (ms).
    pub created_at_ms: i64,
}

/// One `conversations` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversation {
    /// Primary key.
    pub id: i64,
    /// Sidebar title.
    pub title: String,
    /// Owning project, if any.
    pub project_id: Option<i64>,
    /// Pinned conversations float to the top of the sidebar.
    pub pinned: bool,
    /// Archived conversations hide from the sidebar but are kept.
    pub archived: bool,
    /// Soft-deleted (Recently Deleted); kept until expunged.
    pub deleted: bool,
    /// Soft-delete stamp, when deleted.
    pub deleted_at_ms: Option<i64>,
    /// Creation stamp (ms).
    pub created_at_ms: i64,
    /// Last activity stamp (ms).
    pub updated_at_ms: i64,
}

/// One `messages` row (a tree node).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageRec {
    /// Primary key.
    pub id: i64,
    /// Owning conversation.
    pub conversation_id: i64,
    /// Parent message id (`None` = branch root).
    pub parent_id: Option<i64>,
    /// Author role.
    pub role: Role,
    /// Verbatim text.
    pub content: String,
    /// Model that answered, when known (assistant turns).
    pub model: Option<String>,
    /// Creation stamp (ms).
    pub created_at_ms: i64,
}

/// One search hit: the message plus enough context for a result row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    /// Owning conversation.
    pub conversation_id: i64,
    /// Conversation title.
    pub conversation_title: String,
    /// Matched message.
    pub message_id: i64,
    /// The matched message role.
    pub role: Role,
    /// First ~120 chars of the matched content (whole when short).
    pub snippet: String,
}

/// SQLite-backed AI Chat store. `&mut self` writers (like
/// `zug_clip::ClipboardStore`) so the UI thread owns it outright; reads
/// take `&self`.
pub struct ChatStore {
    conn: Connection,
}

impl std::fmt::Debug for ChatStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatStore").finish_non_exhaustive()
    }
}

/// Current time as milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|dur| dur.as_millis() as i64)
        .unwrap_or(0)
}

impl From<rusqlite::Error> for AiError {
    fn from(err: rusqlite::Error) -> Self {
        Self::config(format!("chat store: {err}"))
    }
}

impl ChatStore {
    /// Opens (creating if needed) the store at `path`, in WAL mode.
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self, AiError> {
        let conn = Connection::open(path)?;
        Self::init(&conn)?;
        Ok(Self { conn })
    }

    /// Ephemeral store for tests and dry-run flows.
    pub fn open_in_memory() -> Result<Self, AiError> {
        let conn = Connection::open_in_memory()?;
        Self::init(&conn)?;
        Ok(Self { conn })
    }

    fn init(conn: &Connection) -> Result<(), AiError> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA)?;
        Ok(())
    }

    /// Creates a project; returns its row id.
    pub fn create_project(&mut self, name: impl Into<String>) -> Result<i64, AiError> {
        self.conn.execute(
            "INSERT INTO projects (name, created_at_ms) VALUES (?1, ?2)",
            params![name.into(), now_ms()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Every project, alphabetical (sidebar order).
    pub fn list_projects(&self) -> Result<Vec<Project>, AiError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, created_at_ms FROM projects ORDER BY name, id")?;
        let rows = stmt.query_map([], |row| {
            Ok(Project {
                id: row.get(0)?,
                name: row.get(1)?,
                created_at_ms: row.get(2)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AiError::from)
    }

    /// Creates a conversation; returns its row id.
    pub fn create_conversation(
        &mut self,
        title: impl Into<String>,
        project_id: Option<i64>,
    ) -> Result<i64, AiError> {
        let now = now_ms();
        self.conn.execute(
            "INSERT INTO conversations (title, project_id, created_at_ms, updated_at_ms) VALUES (?1, ?2, ?3, ?4)",
            params![title.into(), project_id, now, now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// One conversation by id.
    pub fn conversation(&self, id: i64) -> Result<Option<Conversation>, AiError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, project_id, pinned, archived, deleted, deleted_at_ms, created_at_ms, updated_at_ms FROM conversations WHERE id = ?1",
        )?;
        let mut rows = stmt.query_map([id], conversation_from_row)?;
        rows.next().transpose().map_err(AiError::from)
    }

    /// Sidebar list: live (non-deleted) conversations, pinned first then
    /// most-recently-updated. Archived rows are excluded unless
    /// `include_archived` is true.
    pub fn list_conversations(&self, include_archived: bool) -> Result<Vec<Conversation>, AiError> {
        let sql = if include_archived {
            "SELECT id, title, project_id, pinned, archived, deleted, deleted_at_ms, created_at_ms, updated_at_ms FROM conversations WHERE deleted = 0 ORDER BY pinned DESC, updated_at_ms DESC, id ASC"
        } else {
            "SELECT id, title, project_id, pinned, archived, deleted, deleted_at_ms, created_at_ms, updated_at_ms FROM conversations WHERE deleted = 0 AND archived = 0 ORDER BY pinned DESC, updated_at_ms DESC, id ASC"
        };
        self.query_conversations(sql, &[])
    }

    /// Conversations in one project (live only), pinned first.
    pub fn list_in_project(&self, project_id: i64) -> Result<Vec<Conversation>, AiError> {
        self.query_conversations(
            "SELECT id, title, project_id, pinned, archived, deleted, deleted_at_ms, created_at_ms, updated_at_ms FROM conversations WHERE deleted = 0 AND project_id = ?1 ORDER BY pinned DESC, updated_at_ms DESC, id ASC",
            &[&project_id as &dyn rusqlite::ToSql],
        )
    }

    /// Pinned live conversations (the sidebar pinned section).
    pub fn list_pinned(&self) -> Result<Vec<Conversation>, AiError> {
        self.query_conversations(
            "SELECT id, title, project_id, pinned, archived, deleted, deleted_at_ms, created_at_ms, updated_at_ms FROM conversations WHERE deleted = 0 AND pinned != 0 ORDER BY updated_at_ms DESC, id ASC",
            &[],
        )
    }

    /// Recently Deleted, newest-deleted first.
    pub fn list_recently_deleted(&self) -> Result<Vec<Conversation>, AiError> {
        self.query_conversations(
            "SELECT id, title, project_id, pinned, archived, deleted, deleted_at_ms, created_at_ms, updated_at_ms FROM conversations WHERE deleted != 0 ORDER BY deleted_at_ms DESC, id ASC",
            &[],
        )
    }

    fn query_conversations(
        &self,
        sql: &str,
        params: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<Conversation>, AiError> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params, conversation_from_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AiError::from)
    }

    /// Renames a conversation. `false` when the id is unknown.
    pub fn rename_conversation(
        &mut self,
        id: i64,
        title: impl Into<String>,
    ) -> Result<bool, AiError> {
        let changed = self.conn.execute(
            "UPDATE conversations SET title = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![title.into(), now_ms(), id],
        )?;
        Ok(changed == 1)
    }

    /// Pins (`true`) or unpins a conversation. `false` when unknown.
    pub fn set_pinned(&mut self, id: i64, pinned: bool) -> Result<bool, AiError> {
        let changed = self.conn.execute(
            "UPDATE conversations SET pinned = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![pinned, now_ms(), id],
        )?;
        Ok(changed == 1)
    }

    /// Archives (`true`) or un-archives a conversation. `false` when unknown.
    pub fn set_archived(&mut self, id: i64, archived: bool) -> Result<bool, AiError> {
        let changed = self.conn.execute(
            "UPDATE conversations SET archived = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![archived, now_ms(), id],
        )?;
        Ok(changed == 1)
    }

    /// Soft-deletes a conversation (Recently Deleted; contents kept).
    /// `false` when the id is unknown.
    pub fn soft_delete_conversation(&mut self, id: i64) -> Result<bool, AiError> {
        let changed = self.conn.execute(
            "UPDATE conversations SET deleted = 1, deleted_at_ms = ?1 WHERE id = ?2",
            params![now_ms(), id],
        )?;
        Ok(changed == 1)
    }

    /// Restores a soft-deleted conversation. `false` when unknown.
    pub fn restore_conversation(&mut self, id: i64) -> Result<bool, AiError> {
        let changed = self.conn.execute(
            "UPDATE conversations SET deleted = 0, deleted_at_ms = NULL, updated_at_ms = ?1 WHERE id = ?2",
            params![now_ms(), id],
        )?;
        Ok(changed == 1)
    }

    /// Permanently removes a conversation and its messages (expunge from
    /// Recently Deleted). `false` when the id is unknown.
    pub fn expunge_conversation(&mut self, id: i64) -> Result<bool, AiError> {
        self.conn
            .execute("DELETE FROM messages WHERE conversation_id = ?1", [id])?;
        let changed = self
            .conn
            .execute("DELETE FROM conversations WHERE id = ?1", [id])?;
        Ok(changed == 1)
    }

    /// Appends a root message (no parent) to `conversation_id`; returns
    /// the message row id.
    pub fn add_root_message(
        &mut self,
        conversation_id: i64,
        role: Role,
        content: impl Into<String>,
        model: Option<String>,
    ) -> Result<i64, AiError> {
        self.add_message_in(conversation_id, None, role, content, model)
    }

    /// Appends a reply under `parent_id` (the branching primitive: two
    /// messages with the same parent are sibling branches). Returns the
    /// message row id.
    pub fn add_message(
        &mut self,
        conversation_id: i64,
        parent_id: i64,
        role: Role,
        content: impl Into<String>,
        model: Option<String>,
    ) -> Result<i64, AiError> {
        self.add_message_in(conversation_id, Some(parent_id), role, content, model)
    }

    /// Branches from `message_id`: appends a child reply under
    /// `message_id` (branching the conversation tree at that message).
    /// Returns the new branch message id, or `None` when the source id
    /// is unknown.
    pub fn branch_from(
        &mut self,
        message_id: i64,
        role: Role,
        content: impl Into<String>,
        model: Option<String>,
    ) -> Result<Option<i64>, AiError> {
        let Some(source) = self.message(message_id)? else {
            return Ok(None);
        };
        let id = self.add_message_in(
            source.conversation_id,
            Some(source.id),
            role,
            content,
            model,
        )?;
        Ok(Some(id))
    }

    fn add_message_in(
        &mut self,
        conversation_id: i64,
        parent_id: Option<i64>,
        role: Role,
        content: impl Into<String>,
        model: Option<String>,
    ) -> Result<i64, AiError> {
        let now = now_ms();
        self.conn.execute(
            "INSERT INTO messages (conversation_id, parent_id, role, content, model, created_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![conversation_id, parent_id, role_str(role), content.into(), model, now],
        )?;
        let id = self.conn.last_insert_rowid();
        let _ = self.conn.execute(
            "UPDATE conversations SET updated_at_ms = ?1 WHERE id = ?2",
            params![now, conversation_id],
        )?;
        Ok(id)
    }

    /// Forks a conversation at `message_id` into a brand-new chat holding
    /// the path from the root down to that message (branch-as-new-chat,
    /// Raycast's branch-from-message). Returns the new conversation id,
    /// or `None` when `message_id` is unknown.
    pub fn fork_at(&mut self, message_id: i64) -> Result<Option<i64>, AiError> {
        let path = self.path_to_root(message_id)?;
        let Some(tip) = path.last() else {
            return Ok(None);
        };
        let source = self
            .conversation(tip.conversation_id)?
            .ok_or_else(|| AiError::config("chat store: fork source conversation missing"))?;
        let new_id =
            self.create_conversation(format!("{} (branch)", source.title), source.project_id)?;
        for node in &path {
            self.add_message_in(
                new_id,
                None,
                node.role,
                node.content.clone(),
                node.model.clone(),
            )?;
        }
        Ok(Some(new_id))
    }

    /// One message by id.
    pub fn message(&self, id: i64) -> Result<Option<MessageRec>, AiError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, conversation_id, parent_id, role, content, model, created_at_ms FROM messages WHERE id = ?1",
        )?;
        let mut rows = stmt.query_map([id], message_from_row)?;
        rows.next().transpose().map_err(AiError::from)
    }

    /// Every message in `conversation_id`, oldest first.
    pub fn messages_in(&self, conversation_id: i64) -> Result<Vec<MessageRec>, AiError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, conversation_id, parent_id, role, content, model, created_at_ms FROM messages WHERE conversation_id = ?1 ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([conversation_id], message_from_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AiError::from)
    }

    /// The thread from the branch root down to `id` (oldest first), by
    /// walking `parent_id` links. Empty when `id` is unknown.
    pub fn path_to_root(&self, id: i64) -> Result<Vec<MessageRec>, AiError> {
        let mut path = Vec::new();
        let mut current = Some(id);
        let mut guard = 0;
        while let Some(next) = current {
            guard += 1;
            if guard > 10_000 {
                return Err(AiError::config("chat store: message parent cycle"));
            }
            let Some(node) = self.message(next)? else {
                break;
            };
            current = node.parent_id;
            path.push(node);
        }
        path.reverse();
        Ok(path)
    }

    /// Direct continuations of `id` (children). More than one child means
    /// the message is a branch point.
    pub fn children_of(&self, id: i64) -> Result<Vec<MessageRec>, AiError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, conversation_id, parent_id, role, content, model, created_at_ms FROM messages WHERE parent_id = ?1 ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([id], message_from_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AiError::from)
    }

    /// Full-text-ish search over message content and conversation titles
    /// (case-insensitive substring). The query is tokenized on whitespace
    /// and every token must match (AND); blank queries yield nothing.
    /// Soft-deleted conversations are excluded.
    pub fn search(&self, query: &str) -> Result<Vec<SearchHit>, AiError> {
        let tokens: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if tokens.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.conversation_id, c.title, m.role, m.content FROM messages m JOIN conversations c ON c.id = m.conversation_id WHERE c.deleted = 0 ORDER BY c.updated_at_ms DESC, m.id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        let mut hits = Vec::new();
        for row in rows {
            let (message_id, conversation_id, title, role_s, content) = row?;
            let haystack = format!("{content} {title}").to_lowercase();
            if tokens.iter().all(|token| haystack.contains(token)) {
                let snippet = if content.chars().count() > 120 {
                    let short: String = content.chars().take(120).collect();
                    format!("{short}…")
                } else {
                    content.clone()
                };
                hits.push(SearchHit {
                    conversation_id,
                    conversation_title: title,
                    message_id,
                    role: role_from_str(&role_s),
                    snippet,
                });
            }
        }
        Ok(hits)
    }

    /// Clean markdown export of one conversation: `# <title>` plus
    /// `## User` / `## Assistant` / `## System` sections in order.
    pub fn export_markdown(&self, conversation_id: i64) -> Result<String, AiError> {
        let conv = self.conversation(conversation_id)?.ok_or_else(|| {
            AiError::config(format!(
                "chat store: unknown conversation {conversation_id}"
            ))
        })?;
        let messages = self.messages_in(conversation_id)?;
        let mut out = format!("# {}\n\n", conv.title);
        for message in &messages {
            let who = match message.role {
                Role::User => "User",
                Role::Assistant => "Assistant",
                Role::System => "System",
            };
            out.push_str(&format!("## {who}\n\n{}\n\n", message.content));
        }
        Ok(out)
    }
}

fn role_str(role: Role) -> &'static str {
    match role {
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::System => "system",
    }
}

fn role_from_str(value: &str) -> Role {
    match value {
        "assistant" => Role::Assistant,
        "system" => Role::System,
        _ => Role::User,
    }
}

fn conversation_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Conversation> {
    let project_id: Option<i64> = row.get(2)?;
    let deleted_at_ms: Option<i64> = row.get(6)?;
    Ok(Conversation {
        id: row.get(0)?,
        title: row.get(1)?,
        project_id,
        pinned: row.get::<_, i64>(3)? != 0,
        archived: row.get::<_, i64>(4)? != 0,
        deleted: row.get::<_, i64>(5)? != 0,
        deleted_at_ms,
        created_at_ms: row.get(7)?,
        updated_at_ms: row.get(8)?,
    })
}

fn message_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MessageRec> {
    let role_s: String = row.get(3)?;
    Ok(MessageRec {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        parent_id: row.get(2)?,
        role: role_from_str(&role_s),
        content: row.get(4)?,
        model: row.get(5)?,
        created_at_ms: row.get(6)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded() -> (ChatStore, i64, i64, i64) {
        let mut store = ChatStore::open_in_memory().unwrap();
        let conv = store.create_conversation("HDR setup", None).unwrap();
        let root = store
            .add_root_message(conv, Role::User, "how do I enable hdr?", None)
            .unwrap();
        let answer = store
            .add_message(
                conv,
                root,
                Role::Assistant,
                "Open Settings display.",
                Some("gpt-4o-mini".to_owned()),
            )
            .unwrap();
        (store, conv, root, answer)
    }

    #[test]
    fn conversations_pin_archive_and_list_order() {
        let (mut store, conv, _root, _answer) = seeded();
        let second = store.create_conversation("Second", None).unwrap();
        store
            .add_root_message(second, Role::User, "hi", None)
            .unwrap();
        let live = store.list_conversations(false).unwrap();
        assert_eq!(live.len(), 2);
        assert!(store.set_pinned(conv, true).unwrap());
        let pinned_first = store.list_conversations(false).unwrap();
        assert_eq!(pinned_first[0].id, conv);
        assert_eq!(store.list_pinned().unwrap().len(), 1);
        assert!(store.set_archived(conv, true).unwrap());
        assert_eq!(store.list_conversations(false).unwrap().len(), 1);
        assert_eq!(store.list_conversations(true).unwrap().len(), 2);
        assert!(!store.set_pinned(999_999, true).unwrap());
    }

    #[test]
    fn projects_group_conversations() {
        let mut store = ChatStore::open_in_memory().unwrap();
        let project = store.create_project("Work").unwrap();
        let conv = store.create_conversation("Plan", Some(project)).unwrap();
        let projects = store.list_projects().unwrap();
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].name, "Work");
        let in_project = store.list_in_project(project).unwrap();
        assert_eq!(in_project.len(), 1);
        assert_eq!(in_project[0].id, conv);
    }

    #[test]
    fn soft_delete_recently_deleted_restore_and_expunge() {
        let (mut store, conv, _root, _answer) = seeded();
        assert!(store.soft_delete_conversation(conv).unwrap());
        assert!(store.list_conversations(false).unwrap().is_empty());
        let deleted = store.list_recently_deleted().unwrap();
        assert_eq!(deleted.len(), 1);
        assert_eq!(deleted[0].id, conv);
        assert!(deleted[0].deleted_at_ms.is_some());
        assert!(store.search("hdr").unwrap().is_empty());
        assert!(store.restore_conversation(conv).unwrap());
        assert_eq!(store.list_conversations(false).unwrap().len(), 1);
        assert_eq!(store.search("hdr").unwrap().len(), 2);
        assert!(store.soft_delete_conversation(conv).unwrap());
        assert!(store.expunge_conversation(conv).unwrap());
        assert!(store.list_recently_deleted().unwrap().is_empty());
        assert!(store.messages_in(conv).unwrap().is_empty());
        assert!(!store.expunge_conversation(conv).unwrap());
    }

    #[test]
    fn branching_tree_parent_links_and_branch_point() {
        let (mut store, conv, root, answer) = seeded();
        let sibling = store
            .branch_from(
                answer,
                Role::Assistant,
                "Alternative phrasing.",
                Some("gpt-4o".to_owned()),
            )
            .unwrap()
            .expect("branch");
        assert_ne!(sibling, answer);
        assert_eq!(store.children_of(answer).unwrap().len(), 1);
        let other = store
            .add_message(
                conv,
                root,
                Role::Assistant,
                "HDR needs the calibration app.",
                None,
            )
            .unwrap();
        assert_eq!(store.children_of(root).unwrap().len(), 2, "branch point");
        assert!(store.children_of(other).unwrap().is_empty());
        let path = store.path_to_root(sibling).unwrap();
        assert_eq!(path.len(), 3);
        assert_eq!(path[0].id, root);
        assert_eq!(path[1].id, answer);
        assert_eq!(path[2].id, sibling);
        assert!(store.path_to_root(999_999).unwrap().is_empty());
        assert_eq!(
            store.branch_from(999_999, Role::User, "x", None).unwrap(),
            None
        );
    }

    #[test]
    fn fork_at_copies_thread_into_new_chat() {
        let (mut store, conv, _root, answer) = seeded();
        let forked = store.fork_at(answer).unwrap().expect("forked");
        assert_ne!(forked, conv);
        let messages = store.messages_in(forked).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].content, "how do I enable hdr?");
        assert_eq!(messages[1].content, "Open Settings display.");
        let title = store.conversation(forked).unwrap().unwrap().title;
        assert!(title.contains("branch"));
        assert_eq!(store.fork_at(999_999).unwrap(), None);
    }

    #[test]
    fn search_ands_tokens_over_content_and_titles() {
        let (mut store, conv, _root, _answer) = seeded();
        store
            .add_root_message(
                conv,
                Role::User,
                "calibrate with the windows calibration app",
                None,
            )
            .unwrap();
        let hits = store.search("hdr").unwrap();
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|hit| hit.conversation_id == conv));
        // AND: both tokens must co-occur; a missing token kills the hit.
        let hdr_cal = store.search("hdr calibrate").unwrap();
        assert!(hdr_cal.iter().all(|hit| hit.conversation_id == conv));
        assert!(store.search("hdr zzzmissing").unwrap().is_empty());
        assert!(store.search("   ").unwrap().is_empty());
        let snippet = store.search("calibrate").unwrap()[0].snippet.clone();
        assert!(snippet.contains("calibrate"));
    }

    #[test]
    fn export_markdown_is_clean_and_complete() {
        let (store, conv, _root, _answer) = seeded();
        let exported = store.export_markdown(conv).unwrap();
        assert!(exported.starts_with("# HDR setup"));
        assert!(exported.contains("## User"));
        assert!(exported.contains("## Assistant"));
        assert!(exported.contains("how do I enable hdr?"));
        assert!(store.export_markdown(999_999).is_err());
    }

    #[test]
    fn rename_and_unknown_ids() {
        let (mut store, conv, _root, _answer) = seeded();
        assert!(store
            .rename_conversation(conv, "HDR and calibration")
            .unwrap());
        assert_eq!(
            store.conversation(conv).unwrap().unwrap().title,
            "HDR and calibration"
        );
        assert!(!store.rename_conversation(999_999, "x").unwrap());
        assert!(!store.set_archived(999_999, true).unwrap());
        assert!(!store.restore_conversation(999_999).unwrap());
        assert!(store.conversation(999_999).unwrap().is_none());
    }

    #[test]
    fn file_store_persists_across_reopen_in_wal() {
        let path = std::env::temp_dir().join(format!("zug-ai-chat-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let mut store = ChatStore::open(&path).unwrap();
            let conv = store.create_conversation("Persist me", None).unwrap();
            store
                .add_root_message(conv, Role::User, "hello wal", None)
                .unwrap();
        }
        let store = ChatStore::open(&path).unwrap();
        let live = store.list_conversations(false).unwrap();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].title, "Persist me");
        assert_eq!(store.messages_in(live[0].id).unwrap().len(), 1);
        drop(store);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }
}
