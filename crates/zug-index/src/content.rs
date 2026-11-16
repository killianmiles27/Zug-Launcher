use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::{ignore, IndexScope};

/// Maximum file size accepted by the content index.
pub const MAX_CONTENT_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone, Debug)]
struct Document {
    text: String,
    modified: SystemTime,
    tokens: Vec<String>,
}

/// A byte range within the UTF-8 snippet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Highlight {
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ContentHit {
    pub path: PathBuf,
    pub line: usize,
    pub snippet: String,
    pub highlights: Vec<Highlight>,
    pub score: f64,
}

/// In-memory inverted index. Only explicitly configured roots are indexed.
#[derive(Default)]
pub struct ContentIndex {
    documents: BTreeMap<PathBuf, Document>,
    postings: BTreeMap<String, BTreeSet<PathBuf>>,
}

fn tokens(text: &str) -> Vec<(String, usize, usize)> {
    let mut result = Vec::new();
    let mut start = None;
    for (i, c) in text
        .char_indices()
        .chain(std::iter::once((text.len(), ' ')))
    {
        if c.is_alphanumeric() || c == '_' {
            if start.is_none() {
                start = Some(i);
            }
        } else if let Some(s) = start.take() {
            result.push((text[s..i].to_lowercase(), s, i));
        }
    }
    result
}

fn inside(path: &Path, root: &Path) -> bool {
    path.starts_with(root)
}

impl ContentIndex {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn remove(&mut self, path: &Path) -> bool {
        if let Some(doc) = self.documents.remove(path) {
            for term in doc.tokens {
                if let Some(paths) = self.postings.get_mut(&term) {
                    paths.remove(path);
                    if paths.is_empty() {
                        self.postings.remove(&term);
                    }
                }
            }
            true
        } else {
            false
        }
    }
    /// Save indexed text and timestamps to a SQLite database.
    pub fn save(&self, db: &mut rusqlite::Connection) -> rusqlite::Result<()> {
        db.execute_batch("CREATE TABLE IF NOT EXISTS content_documents (path TEXT PRIMARY KEY, text TEXT NOT NULL, seconds INTEGER NOT NULL, nanos INTEGER NOT NULL)")?;
        let tx = db.transaction()?;
        tx.execute("DELETE FROM content_documents", [])?;
        for (path, doc) in &self.documents {
            let time = doc
                .modified
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default();
            tx.execute(
                "INSERT INTO content_documents VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![
                    path.to_string_lossy(),
                    doc.text,
                    time.as_secs() as i64,
                    time.subsec_nanos()
                ],
            )?;
        }
        tx.commit()
    }
    /// Restore an index saved by `save`.
    pub fn load(db: &rusqlite::Connection) -> rusqlite::Result<Self> {
        let mut index = Self::new();
        let mut statement =
            db.prepare("SELECT path, text, seconds, nanos FROM content_documents")?;
        let rows = statement.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, u64>(2)?,
                r.get::<_, u32>(3)?,
            ))
        })?;
        for row in rows {
            let (path, text, seconds, nanos) = row?;
            let path = PathBuf::from(path);
            let words: Vec<String> = tokens(&text).into_iter().map(|t| t.0).collect();
            for word in &words {
                index
                    .postings
                    .entry(word.clone())
                    .or_default()
                    .insert(path.clone());
            }
            index.documents.insert(
                path,
                Document {
                    text,
                    modified: SystemTime::UNIX_EPOCH + std::time::Duration::new(seconds, nanos),
                    tokens: words,
                },
            );
        }
        Ok(index)
    }
    /// Index one file; scope and ignore checks occur before the file is read.
    pub fn index_file(&mut self, path: &Path, scope: &IndexScope) -> io::Result<bool> {
        let root = scope
            .roots
            .iter()
            .map(Path::new)
            .filter(|r| inside(path, r))
            .max_by_key(|r| r.components().count());
        let Some(root) = root else {
            self.remove(path);
            return Ok(false);
        };
        let rules = ignore::load_for_root(root);
        if rules.is_ignored_path(path, false)
            || crate::scopes::is_auto_excluded(
                scope,
                &path.strip_prefix(root).unwrap_or(path).to_string_lossy(),
            )
        {
            self.remove(path);
            return Ok(false);
        }
        let meta = match path.metadata() {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.remove(path);
                return Ok(false);
            }
            Err(e) => return Err(e),
        };
        if !meta.is_file() || meta.len() > MAX_CONTENT_BYTES {
            self.remove(path);
            return Ok(false);
        }
        let modified = meta.modified()?;
        if self
            .documents
            .get(path)
            .is_some_and(|d| d.modified == modified)
        {
            return Ok(false);
        }
        let bytes = std::fs::read(path)?;
        if bytes.len() as u64 > MAX_CONTENT_BYTES || bytes.contains(&0) {
            self.remove(path);
            return Ok(false);
        }
        let Ok(text) = String::from_utf8(bytes) else {
            self.remove(path);
            return Ok(false);
        };
        let words: Vec<String> = tokens(&text).into_iter().map(|t| t.0).collect();
        self.remove(path);
        for word in &words {
            self.postings
                .entry(word.clone())
                .or_default()
                .insert(path.to_path_buf());
        }
        self.documents.insert(
            path.to_path_buf(),
            Document {
                text,
                modified,
                tokens: words,
            },
        );
        Ok(true)
    }
    /// Search all terms (AND); `phrase` additionally requires adjacent tokens.
    pub fn search(&self, query: &str, phrase: bool, root: Option<&Path>) -> Vec<ContentHit> {
        let terms: Vec<String> = tokens(query).into_iter().map(|t| t.0).collect();
        if terms.is_empty() {
            return Vec::new();
        }
        let Some(candidates) = self.postings.get(&terms[0]) else {
            return Vec::new();
        };
        let mut hits = Vec::new();
        for path in candidates {
            if root.is_some_and(|r| !inside(path, r))
                || terms
                    .iter()
                    .any(|t| !self.postings.get(t).is_some_and(|p| p.contains(path)))
            {
                continue;
            }
            let doc = &self.documents[path];
            let phrase_match = doc.tokens.windows(terms.len()).any(|w| w == terms);
            if phrase && !phrase_match {
                continue;
            }
            let score = terms
                .iter()
                .map(|t| {
                    let freq = doc.tokens.iter().filter(|w| *w == t).count() as f64;
                    let df = self.postings[t].len() as f64;
                    (1.0 + freq).ln() * (1.0 + self.documents.len() as f64 / df).ln()
                })
                .sum::<f64>()
                + if phrase_match { 1.0 } else { 0.0 };
            if let Some((line, snippet)) = doc
                .text
                .lines()
                .enumerate()
                .find(|(_, l)| tokens(l).iter().any(|(t, _, _)| terms.contains(t)))
            {
                let highlights = tokens(snippet)
                    .into_iter()
                    .filter(|(t, _, _)| terms.contains(t))
                    .map(|(_, start, end)| Highlight { start, end })
                    .collect();
                hits.push(ContentHit {
                    path: path.clone(),
                    line: line + 1,
                    snippet: snippet.to_owned(),
                    highlights,
                    score,
                });
            }
        }
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.path.cmp(&b.path))
        });
        hits
    }
}

/// Adapter seam for an ISearchQueryHelper / Search.CollatorDSO backend.
/// The caller supplies the COM/OLE DB implementation; it is never invoked in dry-run.
pub fn windows_search_query<T>(
    query: &str,
    execute: impl FnOnce(&str) -> io::Result<T>,
) -> io::Result<Option<T>> {
    if zug_platform::skip_if_dry_run(
        "WindowsSearch.Query",
        "SystemIndex ISearchQueryHelper Search.CollatorDSO",
    ) {
        return Ok(None);
    }
    execute(query).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!(
                "zug-content-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn scope(&self) -> IndexScope {
            IndexScope {
                roots: vec![self.0.to_string_lossy().into_owned()],
                ..Default::default()
            }
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }
    #[test]
    fn sqlite_round_trip() {
        let f = Fixture::new();
        let path = f.0.join("a.txt");
        std::fs::write(&path, "hello glacier").unwrap();
        let mut index = ContentIndex::new();
        index.index_file(&path, &f.scope()).unwrap();
        let mut db = rusqlite::Connection::open_in_memory().unwrap();
        index.save(&mut db).unwrap();
        let loaded = ContentIndex::load(&db).unwrap();
        assert_eq!(
            loaded.search("glacier", false, None)[0].snippet,
            "hello glacier"
        );
    }
    #[test]
    fn tokenization_and_search() {
        let f = Fixture::new();
        let p = f.0.join("a.txt");
        std::fs::write(&p, "first line\nBlue glacier blue").unwrap();
        let mut i = ContentIndex::new();
        assert!(i.index_file(&p, &f.scope()).unwrap());
        let h = i.search("BLUE glacier", true, None);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].line, 2);
        assert_eq!(
            &h[0].snippet[h[0].highlights[0].start..h[0].highlights[0].end],
            "Blue"
        );
        assert!(i.search("glacier first", true, None).is_empty());
        assert_eq!(i.search("glacier first", false, None).len(), 1);
    }
    #[test]
    fn ignore_binary_size_scope_and_removal() {
        let f = Fixture::new();
        std::fs::write(f.0.join(".gitignore"), "*.log\n").unwrap();
        let mut i = ContentIndex::new();
        for (name, data) in [
            ("a.log", vec![65]),
            ("binary", vec![0, 1]),
            ("big", vec![65; MAX_CONTENT_BYTES as usize + 1]),
        ] {
            let p = f.0.join(name);
            std::fs::write(&p, data).unwrap();
            assert!(!i.index_file(&p, &f.scope()).unwrap());
        }
        let p = f.0.join("ok");
        std::fs::write(&p, "alpha").unwrap();
        assert!(!i.index_file(&p, &IndexScope::default()).unwrap());
        assert!(i.index_file(&p, &f.scope()).unwrap());
        assert!(!i.index_file(&p, &f.scope()).unwrap());
        assert!(i
            .search("alpha", false, Some(&f.0.join("other")))
            .is_empty());
        std::fs::remove_file(&p).unwrap();
        assert!(!i.index_file(&p, &f.scope()).unwrap());
        assert!(i.search("alpha", false, None).is_empty());
    }
    #[test]
    fn incremental_update() {
        let f = Fixture::new();
        let p = f.0.join("a");
        std::fs::write(&p, "old").unwrap();
        let mut i = ContentIndex::new();
        i.index_file(&p, &f.scope()).unwrap();
        i.documents.get_mut(&p).unwrap().modified = SystemTime::UNIX_EPOCH;
        std::fs::write(&p, "new").unwrap();
        assert!(i.index_file(&p, &f.scope()).unwrap());
        assert!(i.search("old", false, None).is_empty());
        assert_eq!(i.search("new", false, None).len(), 1);
        assert!(i.remove(&p));
    }
    #[test]
    fn windows_search_is_gated() {
        let _guard = crate::DRY_RUN_TEST_LOCK.lock().unwrap();
        std::env::set_var("ZUG_DRY_RUN", "1");
        let result =
            windows_search_query("secret", |_| -> io::Result<()> { panic!("backend called") })
                .unwrap();
        std::env::remove_var("ZUG_DRY_RUN");
        assert!(result.is_none());
    }
}
