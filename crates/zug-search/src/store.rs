//! Persistent frecency + query-learning store (SRCH-02).
//!
//! SQLite (WAL, `rusqlite` bundled per `docs/spec/stack.md`) backing
//! [`crate::rank::RankConfig`] scores:
//!
//! * `frecency_uses(item_id, used_at)` - every launch. Contribution is
//!   `Σ 0.5^(age_days/7)` scaled by [`FRECENCY_CAP`] and capped at
//!   [`FRECENCY_CAP`] (`0.35`), i.e. a 7-day half-life.
//! * `query_picks(item_id, query_prefix, picked_at)` - every launch for
//!   every non-empty prefix of the typed query (`"t"`, `"te"` when picking
//!   `X` on `"te"`). Contribution for `(query, item)` is
//!   `Σ 0.5^(age_days/30)` scaled by [`QUERY_LEARNING_CAP`] and capped at
//!   [`QUERY_LEARNING_CAP`] (`0.50`), i.e. a 30-day half-life.
//!
//! A single recent pick saturates either cap (raw sum `1.0`), so one
//! launch immediately makes the item win its prefix; extra picks do not
//! add beyond the cap.
//!
//! Two further tables live here:
//!
//! * `search_history` — SRCH-11: the last [`MAX_HISTORY_ENTRIES`] root
//!   queries (trimmed original text plus a normalized dedup key), newest
//!   first. Navigation through it is [`crate::history::SearchHistory`].
//! * `command_states` — SRCH-16: per-command enable/disable overrides.
//!   A command with no row is enabled (default); the ranker skips
//!   disabled ids on every keystroke (see [`crate::rank::rank_with`]).
//!   Learned-signal resets ([`Store::reset_item`] / [`Store::reset_all`])
//!   deliberately do not touch this table: ranking reset and command
//!   enablement are independent user intents.
//!
//! The store is relative-clock-free: every call takes `now_epoch_secs`
//! (`FakeClock` in lab, never wall time in tests). Open on disk with
//! [`Store::open_on_disk`] (`%LOCALAPPDATA%\ZugLab\<name>` in lab mode -
//! the caller supplies an existing directory path) or in memory with
//! [`Store::open_in_memory`] for unit tests. The connection is behind a
//! [`Mutex`] so a `&Store` can be shared across ranking threads and the
//! ranker treats DB errors as empty signals (search never fails because
//! the store did).

use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::Mutex;

use rusqlite::{Connection, TransactionBehavior};

use crate::matching::normalize;

/// Frecency half-life in days (`docs/spec/fuzzy-search.md`).
pub const FRECENCY_HALF_LIFE_DAYS: f64 = 7.0;
/// Query-learning half-life in days.
pub const QUERY_LEARNING_HALF_LIFE_DAYS: f64 = 30.0;
/// Maximum frecency contribution.
pub const FRECENCY_CAP: f64 = 0.35;
/// Maximum query-learning contribution.
pub const QUERY_LEARNING_CAP: f64 = 0.50;
/// Row cap for `frecency_uses` (retention pruning).
///
/// A launch inserts one row, so 5 000 keeps roughly a year of heavy use
/// while bounding the per-keystroke `frecency_map` scan: the oldest rows
/// contribute `0.5^(age/7d)` and are the first to go.
pub const MAX_FRECENCY_ROWS: usize = 5_000;
/// Row cap for `query_picks` (one row per non-empty query prefix per
/// launch, so the cap is looser than [`MAX_FRECENCY_ROWS`]).
pub const MAX_QUERY_PICK_ROWS: usize = 20_000;
/// Learned rows older than this are dropped outright.
///
/// At that age a frecency row contributes `0.5^(365/7) ~ 0` and a query
/// pick `0.5^(365/30) ~ 0.0002` of its cap, i.e. it can no longer move a
/// ranking; keeping it would only slow the bulk maps down.
pub const SIGNAL_RETENTION_DAYS: i64 = 365;
/// Search-history ring size (SRCH-11): at most this many root queries
/// are kept, newest first. The [`SearchHistory`](crate::history::SearchHistory)
/// navigator applies the same cap, so store and navigator cannot drift.
pub const MAX_HISTORY_ENTRIES: usize = 50;
/// Seconds per day for decay math.
const SECS_PER_DAY: f64 = 86_400.0;

/// Store errors (DB failures, poisoned mutex, invalid input).
#[derive(Debug)]
pub enum StoreError {
    /// SQLite error.
    Sql(rusqlite::Error),
    /// Caller passed an empty `item_id`.
    InvalidInput(String),
    /// The mutex was poisoned.
    Poisoned,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sql(err) => write!(f, "store sqlite error: {err}"),
            Self::InvalidInput(msg) => write!(f, "store invalid input: {msg}"),
            Self::Poisoned => write!(f, "store mutex poisoned"),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sql(err) => Some(err),
            Self::InvalidInput(_) | Self::Poisoned => None,
        }
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sql(err)
    }
}

/// In-memory generation-tracked cache for per-keystroke bulk reads.
/// Invalidated atomically on every mutating store operation so cached
/// maps are linearizable with respect to writes.
#[derive(Default)]
struct StoreCache {
    generation: u64,
    frecency: Option<(u64, i64, HashMap<String, f64>)>,
    disabled: Option<(u64, Vec<String>)>,
    last_prune_at: Option<i64>,
    picks_since_prune: u32,
}

/// Minimum interval (seconds) between automatic retention sweeps inside
/// [`Store::record_pick`], unless the pick counter hits [`PRUNE_EVERY_N_PICKS`].
const AUTO_PRUNE_INTERVAL_SECS: i64 = 3_600;
const PRUNE_EVERY_N_PICKS: u32 = 64;

/// Persistent frecency + query-learning store.
pub struct Store {
    conn: Mutex<Connection>,
    cache: Mutex<StoreCache>,
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store").finish_non_exhaustive()
    }
}

/// Exponential decay `0.5^(age_days/half_life)`; future timestamps count
/// as age `0` (decay `1.0`).
fn decay(now_epoch_secs: i64, at_epoch_secs: i64, half_life_days: f64) -> f64 {
    let age_secs = (now_epoch_secs - at_epoch_secs).max(0) as f64;
    let age_days = age_secs / SECS_PER_DAY;
    0.5_f64.powf(age_days / half_life_days)
}

/// Rows removed by one retention sweep ([`Store::prune_signals`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PruneReport {
    /// `frecency_uses` rows deleted (too old, or beyond the row cap).
    pub frecency_removed: usize,
    /// `query_picks` rows deleted (too old, or beyond the row cap).
    pub query_picks_removed: usize,
}

impl PruneReport {
    /// Total rows deleted by the sweep.
    pub fn total(&self) -> usize {
        self.frecency_removed + self.query_picks_removed
    }

    /// Whether the sweep deleted nothing.
    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }
}

/// Normalized query text used for prefix expansion and lookups.
fn normalized_query(query: &str) -> String {
    normalize(query).trim().to_owned()
}

/// Every non-empty prefix of `query` (`"te"` -> `["t", "te"]`).
fn query_prefixes(query: &str) -> Vec<String> {
    let norm = normalized_query(query);
    if norm.is_empty() {
        return Vec::new();
    }
    let chars: Vec<char> = norm.chars().collect();
    (1..=chars.len())
        .map(|n| chars[..n].iter().collect())
        .collect()
}

/// One retention sweep, inside the caller's transaction.
///
/// Two stages: drop rows past [`SIGNAL_RETENTION_DAYS`], then keep only the
/// newest `max_frecency` / `max_picks` rows. Both feed the per-keystroke
/// bulk maps, so the caps double as a latency bound.
fn prune_locked(
    conn: &Connection,
    now_epoch_secs: i64,
    max_frecency: usize,
    max_picks: usize,
) -> Result<PruneReport, StoreError> {
    let cutoff = now_epoch_secs.saturating_sub(SIGNAL_RETENTION_DAYS.saturating_mul(86_400));
    let mut report = PruneReport::default();
    report.frecency_removed +=
        conn.execute("DELETE FROM frecency_uses WHERE used_at < ?1", [cutoff])?;
    report.query_picks_removed +=
        conn.execute("DELETE FROM query_picks WHERE picked_at < ?1", [cutoff])?;
    report.frecency_removed += trim_rows(conn, "frecency_uses", "used_at", max_frecency)?;
    report.query_picks_removed += trim_rows(conn, "query_picks", "picked_at", max_picks)?;
    Ok(report)
}

/// Deletes the oldest rows of `table` beyond `max_rows`, returning the
/// number removed.
///
/// `table` / `order_col` are compile-time literals from [`prune_locked`]
/// (never user input), so the formatted SQL carries no injection risk.
fn trim_rows(
    conn: &Connection,
    table: &str,
    order_col: &str,
    max_rows: usize,
) -> Result<usize, StoreError> {
    let rows: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
        row.get(0)
    })?;
    let excess = rows.saturating_sub(max_rows as i64);
    if excess <= 0 {
        return Ok(0);
    }
    let removed = conn.execute(
        &format!(
            "DELETE FROM {table} WHERE rowid IN (\n                 SELECT rowid FROM {table} ORDER BY {order_col} ASC, rowid ASC LIMIT ?1\n             )"
        ),
        [excess],
    )?;
    Ok(removed)
}

impl Store {
    fn init(conn: &Connection) -> Result<(), StoreError> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS frecency_uses (\n                 item_id TEXT NOT NULL,\n                 used_at INTEGER NOT NULL\n             );\n             CREATE INDEX IF NOT EXISTS idx_frecency_uses_item\n                 ON frecency_uses(item_id);\n             CREATE INDEX IF NOT EXISTS idx_frecency_uses_used\n                 ON frecency_uses(used_at);\n             CREATE TABLE IF NOT EXISTS query_picks (\n                 item_id TEXT NOT NULL,\n                 query_prefix TEXT NOT NULL,\n                 picked_at INTEGER NOT NULL\n             );\n             CREATE INDEX IF NOT EXISTS idx_query_picks_prefix_item\n                 ON query_picks(query_prefix, item_id);\n             CREATE INDEX IF NOT EXISTS idx_query_picks_picked\n                 ON query_picks(picked_at);
             CREATE TABLE IF NOT EXISTS search_history (
                 query TEXT NOT NULL,
                 query_norm TEXT NOT NULL,
                 searched_at INTEGER NOT NULL
             );
             CREATE UNIQUE INDEX IF NOT EXISTS idx_search_history_norm
                 ON search_history(query_norm);
             CREATE TABLE IF NOT EXISTS command_states (
                 command_id TEXT PRIMARY KEY,
                 enabled INTEGER NOT NULL DEFAULT 1
             );
             CREATE INDEX IF NOT EXISTS idx_command_states_enabled
                 ON command_states(enabled);
             CREATE TABLE IF NOT EXISTS file_opens (
                 path TEXT PRIMARY KEY,
                 name TEXT NOT NULL,
                 opened_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_file_opens_opened
                 ON file_opens(opened_at);", 
        )?;
        Ok(())
    }

    /// Opens an in-memory store (unit tests, empty recents).
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::init(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            cache: Mutex::new(StoreCache::default()),
        })
    }

    /// Opens (creating) a WAL-backed file store at `path`.
    ///
    /// The parent directory must already exist (the lab caller creates
    /// `%LOCALAPPDATA%\ZugLab\<name>` before opening). WAL is enabled on
    /// disk; in-memory databases ignore the mode.
    pub fn open_on_disk(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
        Self::init(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            cache: Mutex::new(StoreCache::default()),
        })
    }

    fn invalidate_cache(&self) {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.generation = cache.generation.wrapping_add(1);
        cache.frecency = None;
        cache.disabled = None;
    }

    fn should_auto_prune(&self, now_epoch_secs: i64) -> bool {
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        match cache.last_prune_at {
            None => true,
            Some(last) => {
                now_epoch_secs.saturating_sub(last).abs() >= AUTO_PRUNE_INTERVAL_SECS
                    || cache.picks_since_prune >= PRUNE_EVERY_N_PICKS
            }
        }
    }

    fn mark_pick_recorded(&self, pruned_at: Option<i64>) {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.generation = cache.generation.wrapping_add(1);
        cache.frecency = None;
        if let Some(at) = pruned_at {
            cache.last_prune_at = Some(at);
            cache.picks_since_prune = 0;
        } else {
            cache.picks_since_prune = cache.picks_since_prune.saturating_add(1);
        }
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>, StoreError> {
        self.conn.lock().map_err(|_| StoreError::Poisoned)
    }

    /// Records a launch of `item_id` under `query` at `now_epoch_secs`:
    /// one frecency use plus one query pick per non-empty prefix.
    ///
    /// Empty/blank queries record frecency only (no query picks).
    ///
    /// Track 2: every row for one launch lands in a single
    /// `BEGIN IMMEDIATE`..`COMMIT` transaction, so a pick is atomic (a
    /// crash can never leave a frecency row without its query picks) and
    /// the WAL is fsynced once per launch instead of once per prefix. The
    /// same transaction trims the learned tables ([`MAX_FRECENCY_ROWS`] /
    /// [`MAX_QUERY_PICK_ROWS`] and [`SIGNAL_RETENTION_DAYS`]), so
    /// `frecency_uses` / `query_picks` cannot grow without bound.
    pub fn record_pick(
        &self,
        query: &str,
        item_id: &str,
        now_epoch_secs: i64,
    ) -> Result<(), StoreError> {
        let item_id = item_id.trim();
        if item_id.is_empty() {
            return Err(StoreError::InvalidInput(
                "item_id must not be empty".to_owned(),
            ));
        }
        let prefixes = query_prefixes(query);
        let mut conn = self.lock()?;
        // IMMEDIATE takes the write lock up front (no deferred upgrade
        // failure under a concurrent reader) and batches the WAL commit.
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut frecency =
                tx.prepare_cached("INSERT INTO frecency_uses (item_id, used_at) VALUES (?1, ?2)")?;
            frecency.execute(rusqlite::params![item_id, now_epoch_secs])?;
            let mut pick = tx.prepare_cached(
                "INSERT INTO query_picks (item_id, query_prefix, picked_at)\n                 VALUES (?1, ?2, ?3)",
            )?;
            for prefix in &prefixes {
                pick.execute(rusqlite::params![item_id, prefix, now_epoch_secs])?;
            }
        }
        let do_prune = self.should_auto_prune(now_epoch_secs);
        if do_prune {
            prune_locked(&tx, now_epoch_secs, MAX_FRECENCY_ROWS, MAX_QUERY_PICK_ROWS)?;
        }
        tx.commit()?;
        self.mark_pick_recorded(do_prune.then_some(now_epoch_secs));
        Ok(())
    }

    /// Trims the learned-signal tables (Track 2 retention).
    ///
    /// Drops rows older than [`SIGNAL_RETENTION_DAYS`] at
    /// `now_epoch_secs`, then keeps at most [`MAX_FRECENCY_ROWS`] frecency
    /// rows and [`MAX_QUERY_PICK_ROWS`] query picks (newest win). Both
    /// tables feed the per-keystroke bulk maps, so the caps are also a
    /// latency bound. [`Store::record_pick`] runs the same sweep in its
    /// own transaction; this entry point is for the shell's periodic
    /// maintenance tick.
    pub fn prune_signals(&self, now_epoch_secs: i64) -> Result<PruneReport, StoreError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let report = prune_locked(&tx, now_epoch_secs, MAX_FRECENCY_ROWS, MAX_QUERY_PICK_ROWS)?;
        tx.commit()?;
        self.invalidate_cache();
        Ok(report)
    }

    /// Frecency contribution for `item_id` at `now_epoch_secs` (`0..=FRECENCY_CAP`).
    pub fn frecency_contribution(
        &self,
        item_id: &str,
        now_epoch_secs: i64,
    ) -> Result<f64, StoreError> {
        let conn = self.lock()?;
        let mut stmt =
            conn.prepare_cached("SELECT used_at FROM frecency_uses WHERE item_id = ?1")?;
        let rows = stmt.query_map([item_id], |row| row.get::<_, i64>(0))?;
        let mut sum = 0.0;
        for used_at in rows {
            sum += decay(now_epoch_secs, used_at?, FRECENCY_HALF_LIFE_DAYS);
        }
        Ok((sum * FRECENCY_CAP).min(FRECENCY_CAP))
    }

    /// Query-learning contribution for picking `item_id` on the exact
    /// (normalized) `query` at `now_epoch_secs` (`0..=QUERY_LEARNING_CAP`).
    ///
    /// `query` is the full typed query, normalized; the lookup key is that
    /// string itself, so `record_pick("te", X)` boosts `"t"` and `"te"`
    /// through the stored prefixes.
    pub fn query_learning_contribution(
        &self,
        query: &str,
        item_id: &str,
        now_epoch_secs: i64,
    ) -> Result<f64, StoreError> {
        let prefix = normalized_query(query);
        if prefix.is_empty() {
            return Ok(0.0);
        }
        let conn = self.lock()?;
        let mut stmt = conn.prepare_cached(
            "SELECT picked_at FROM query_picks\n             WHERE query_prefix = ?1 AND item_id = ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![prefix, item_id], |row| {
            row.get::<_, i64>(0)
        })?;
        let mut sum = 0.0;
        for picked_at in rows {
            sum += decay(now_epoch_secs, picked_at?, QUERY_LEARNING_HALF_LIFE_DAYS);
        }
        Ok((sum * QUERY_LEARNING_CAP).min(QUERY_LEARNING_CAP))
    }

    /// Frecency contributions for every known item at `now_epoch_secs`.
    ///
    /// The ranker calls this once per keystroke (a single scan of
    /// `frecency_uses`) instead of one query per item; repeated reads at the
    /// same timestamp with no intervening writes are served from cache.
    pub fn frecency_map(&self, now_epoch_secs: i64) -> Result<HashMap<String, f64>, StoreError> {
        let generation = {
            let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((gen, at, map)) = &cache.frecency {
                if *gen == cache.generation && *at == now_epoch_secs {
                    return Ok(map.clone());
                }
            }
            cache.generation
        };
        let map = self.raw_map(
            "SELECT item_id, used_at FROM frecency_uses",
            &[],
            now_epoch_secs,
            FRECENCY_HALF_LIFE_DAYS,
            FRECENCY_CAP,
        )?;
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if cache.generation == generation {
            cache.frecency = Some((generation, now_epoch_secs, map.clone()));
        }
        Ok(map)
    }

    /// Query-learning contributions for every item picked on `query`
    /// (normalized) at `now_epoch_secs`.
    pub fn query_learning_map(
        &self,
        query: &str,
        now_epoch_secs: i64,
    ) -> Result<HashMap<String, f64>, StoreError> {
        let prefix = normalized_query(query);
        if prefix.is_empty() {
            return Ok(HashMap::new());
        }
        self.raw_map(
            "SELECT item_id, picked_at FROM query_picks WHERE query_prefix = ?1",
            &[&prefix as &dyn rusqlite::ToSql],
            now_epoch_secs,
            QUERY_LEARNING_HALF_LIFE_DAYS,
            QUERY_LEARNING_CAP,
        )
    }

    fn raw_map(
        &self,
        sql: &str,
        params: &[&dyn rusqlite::ToSql],
        now_epoch_secs: i64,
        half_life_days: f64,
        cap: f64,
    ) -> Result<HashMap<String, f64>, StoreError> {
        let conn = self.lock()?;
        // `sql` is always one of the two literals the callers pass, so the
        // per-call cache key is stable (that is what makes the cached
        // statement reusable at all).
        let mut stmt = conn.prepare_cached(sql)?;
        let mut rows = stmt.query(params)?;
        let mut sums: HashMap<String, f64> = HashMap::new();
        while let Some(row) = rows.next()? {
            let item_id = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
            let at: i64 = row.get(1)?;
            let delta = decay(now_epoch_secs, at, half_life_days);
            if let Some(slot) = sums.get_mut(item_id) {
                *slot += delta;
            } else {
                sums.insert(item_id.to_owned(), delta);
            }
        }
        for sum in sums.values_mut() {
            *sum = (*sum * cap).min(cap);
        }
        Ok(sums)
    }

    /// Records a root query in the search-history ring (SRCH-11) at
    /// `now_epoch_secs`. Returns `false` (no-op) for blank queries.
    ///
    /// The trimmed original text is stored (so `Up` restores what the
    /// user typed); dedup is on the normalized form, so re-running
    /// `HDR` moves it back to the front with the newest text instead
    /// of leaving a stale duplicate behind. The ring never holds more
    /// than [`MAX_HISTORY_ENTRIES`] rows: the insert prunes the oldest.
    pub fn record_query(&self, query: &str, now_epoch_secs: i64) -> Result<bool, StoreError> {
        let text = query.trim().to_owned();
        if text.is_empty() {
            return Ok(false);
        }
        let norm = normalized_query(&text);
        let conn = self.lock()?;
        conn.execute(
            "DELETE FROM search_history WHERE query_norm = ?1",
            rusqlite::params![norm],
        )?;
        conn.execute(
            "INSERT INTO search_history (query, query_norm, searched_at)
             VALUES (?1, ?2, ?3)",
            rusqlite::params![text, norm, now_epoch_secs],
        )?;
        conn.execute(
            "DELETE FROM search_history
             WHERE rowid NOT IN (
                 SELECT rowid FROM search_history
                 ORDER BY searched_at DESC, rowid DESC LIMIT ?1
             )",
            rusqlite::params![MAX_HISTORY_ENTRIES as i64],
        )?;
        Ok(true)
    }

    /// The history ring, most-recent first, capped at `limit`
    /// (clamped to [`MAX_HISTORY_ENTRIES`]; `0` yields empty).
    pub fn recent_queries(&self, limit: usize) -> Result<Vec<String>, StoreError> {
        let cap = limit.min(MAX_HISTORY_ENTRIES) as i64;
        let conn = self.lock()?;
        let mut stmt = conn.prepare_cached(
            "SELECT query FROM search_history
             ORDER BY searched_at DESC, rowid DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([cap], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for query in rows {
            out.push(query?);
        }
        Ok(out)
    }

    /// Number of rows in the history ring (`0..=MAX_HISTORY_ENTRIES`).
    pub fn history_count(&self) -> Result<usize, StoreError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare_cached("SELECT COUNT(*) FROM search_history")?;
        let count: i64 = stmt.query_row([], |row| row.get(0))?;
        Ok(count.max(0) as usize)
    }

    /// Drops the whole history ring (explicit user reset).
    pub fn clear_history(&self) -> Result<(), StoreError> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM search_history", [])?;
        Ok(())
    }

    /// Enables (`true`) or disables (`false`) a command (SRCH-16).
    ///
    /// Blank ids are rejected. Until a row exists the command counts
    /// as enabled, so [`Store::command_enabled`] is the single source
    /// of truth for 'is it on' and the ranker can skip disabled ids.
    pub fn set_command_enabled(&self, command_id: &str, enabled: bool) -> Result<(), StoreError> {
        let command_id = command_id.trim();
        if command_id.is_empty() {
            return Err(StoreError::InvalidInput(
                "command_id must not be empty".to_owned(),
            ));
        }
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO command_states (command_id, enabled)
             VALUES (?1, ?2)
             ON CONFLICT(command_id) DO UPDATE SET enabled = excluded.enabled",
            rusqlite::params![command_id, enabled as i64],
        )?;
        self.invalidate_cache();
        Ok(())
    }

    /// Whether `command_id` is enabled. Unknown ids default to `true`.
    pub fn command_enabled(&self, command_id: &str) -> Result<bool, StoreError> {
        let conn = self.lock()?;
        let mut stmt =
            conn.prepare_cached("SELECT enabled FROM command_states WHERE command_id = ?1")?;
        let found: Option<i64> = stmt.query_row([command_id.trim()], |row| row.get(0)).ok();
        Ok(found.is_none_or(|enabled| enabled != 0))
    }

    /// Ids of commands the user disabled, sorted for stable dumps.
    pub fn disabled_command_ids(&self) -> Result<Vec<String>, StoreError> {
        let generation = {
            let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((gen, ids)) = &cache.disabled {
                if *gen == cache.generation {
                    return Ok(ids.clone());
                }
            }
            cache.generation
        };
        let conn = self.lock()?;
        let mut stmt = conn.prepare_cached(
            "SELECT command_id FROM command_states
             WHERE enabled = 0 ORDER BY command_id",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for id in rows {
            out.push(id?);
        }
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if cache.generation == generation {
            cache.disabled = Some((generation, out.clone()));
        }
        Ok(out)
    }

    /// `'Reset Ranking'` for one item: drops its frecency and query picks.
    pub fn reset_item(&self, item_id: &str) -> Result<(), StoreError> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM frecency_uses WHERE item_id = ?1", [item_id])?;
        conn.execute("DELETE FROM query_picks WHERE item_id = ?1", [item_id])?;
        self.invalidate_cache();
        Ok(())
    }

    /// `'Reset Ranking'` globally: drops every frecency and query pick.
    pub fn reset_all(&self) -> Result<(), StoreError> {
        let conn = self.lock()?;
        conn.execute_batch("DELETE FROM frecency_uses; DELETE FROM query_picks;")?;
        self.invalidate_cache();
        Ok(())
    }

    /// Records one file open (SRCH-15 own open history) at
    /// `opened_at`: upserts the path to the newest open time.
    ///
    /// Blank paths are rejected. The display name is derived from the
    /// path's last segment and stored alongside.
    pub fn record_file_open(&self, path: &str, opened_at: i64) -> Result<(), StoreError> {
        let path = path.trim();
        if path.is_empty() {
            return Err(StoreError::InvalidInput(
                "path must not be empty".to_owned(),
            ));
        }
        let name = crate::recent::file_name_of(path);
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO file_opens (path, name, opened_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(path) DO UPDATE SET name = excluded.name,
                 opened_at = excluded.opened_at",
            rusqlite::params![path, name, opened_at],
        )?;
        Ok(())
    }

    /// Own open history, newest first, capped at `limit` (`0`
    /// yields empty), as [`crate::recent::RecentEntry`]s.
    pub fn recent_files(
        &self,
        limit: usize,
    ) -> Result<Vec<crate::recent::RecentEntry>, StoreError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.lock()?;
        let mut stmt = conn.prepare_cached(
            "SELECT path, name, opened_at FROM file_opens
             ORDER BY opened_at DESC, path LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (path, name, opened_at) = row?;
            out.push(crate::recent::RecentEntry {
                path,
                name,
                opened_at: Some(opened_at),
                modified_at: None,
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(n: i64) -> i64 {
        n * 86_400
    }

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn single_recent_pick_saturates_frecency_cap() {
        let store = Store::open_in_memory().unwrap();
        store.record_pick("a", "arc", 0).unwrap();
        let at = store.frecency_contribution("arc", 0).unwrap();
        assert!(approx(at, FRECENCY_CAP), "got {at}");
        store.record_pick("a", "arc", 0).unwrap();
        assert!(approx(
            store.frecency_contribution("arc", 0).unwrap(),
            FRECENCY_CAP
        ));
        assert!(approx(
            store.frecency_contribution("other", 0).unwrap(),
            0.0
        ));
    }

    #[test]
    fn frecency_half_life_is_seven_days() {
        let store = Store::open_in_memory().unwrap();
        store.record_pick("", "arc", 0).unwrap();
        assert!(approx(
            store.frecency_contribution("arc", day(7)).unwrap(),
            0.175
        ));
        assert!(approx(
            store.frecency_contribution("arc", day(14)).unwrap(),
            0.0875
        ));
        let store2 = Store::open_in_memory().unwrap();
        store2.record_pick("", "arc", day(10)).unwrap();
        assert!(approx(
            store2.frecency_contribution("arc", 0).unwrap(),
            FRECENCY_CAP
        ));
    }

    #[test]
    fn record_pick_propagates_every_prefix() {
        let store = Store::open_in_memory().unwrap();
        store.record_pick("te", "next-track", 100).unwrap();
        for prefix in ["t", "te"] {
            assert!(approx(
                store
                    .query_learning_contribution(prefix, "next-track", 100)
                    .unwrap(),
                QUERY_LEARNING_CAP
            ));
        }
        assert!(approx(
            store
                .query_learning_contribution("tem", "next-track", 100)
                .unwrap(),
            0.0
        ));
        assert!(approx(
            store
                .query_learning_contribution(" TE ", "next-track", 100)
                .unwrap(),
            QUERY_LEARNING_CAP
        ));
    }

    #[test]
    fn query_learning_half_life_is_thirty_days() {
        let store = Store::open_in_memory().unwrap();
        store.record_pick("te", "next-track", 0).unwrap();
        assert!(approx(
            store
                .query_learning_contribution("te", "next-track", day(30))
                .unwrap(),
            0.25
        ));
        assert!(approx(
            store
                .query_learning_contribution("te", "next-track", day(60))
                .unwrap(),
            0.125
        ));
        assert!(store.frecency_contribution("next-track", day(30)).unwrap() < 0.02);
    }

    #[test]
    fn empty_query_records_frecency_only() {
        let store = Store::open_in_memory().unwrap();
        store.record_pick("   ", "arc", 0).unwrap();
        assert!(approx(
            store.frecency_contribution("arc", 0).unwrap(),
            FRECENCY_CAP
        ));
        assert!(approx(
            store.query_learning_contribution("", "arc", 0).unwrap(),
            0.0
        ));
        assert!(store.query_learning_map("", 0).unwrap().is_empty());
    }

    #[test]
    fn reset_item_and_reset_all_clear_signals() {
        let store = Store::open_in_memory().unwrap();
        store.record_pick("arc", "arc", 0).unwrap();
        store.record_pick("hdr", "toggle-hdr", 0).unwrap();
        store.reset_item("arc").unwrap();
        assert!(approx(store.frecency_contribution("arc", 0).unwrap(), 0.0));
        assert!(approx(
            store.query_learning_contribution("a", "arc", 0).unwrap(),
            0.0
        ));
        assert!(approx(
            store.frecency_contribution("toggle-hdr", 0).unwrap(),
            FRECENCY_CAP
        ));
        store.reset_all().unwrap();
        assert!(approx(
            store.frecency_contribution("toggle-hdr", 0).unwrap(),
            0.0
        ));
        assert!(store.frecency_map(0).unwrap().is_empty());
    }

    #[test]
    fn bulk_maps_match_scalar_lookups() {
        let store = Store::open_in_memory().unwrap();
        store.record_pick("te", "next-track", 0).unwrap();
        store.record_pick("a", "arc", 0).unwrap();
        let frec = store.frecency_map(0).unwrap();
        assert!(approx(frec["arc"], FRECENCY_CAP));
        assert!(approx(frec["next-track"], FRECENCY_CAP));
        assert!(!frec.contains_key("missing"));
        let learn = store.query_learning_map("te", 0).unwrap();
        assert!(approx(learn["next-track"], QUERY_LEARNING_CAP));
        assert!(!learn.contains_key("arc"));
        let learn_t = store.query_learning_map("t", 0).unwrap();
        assert!(approx(learn_t["next-track"], QUERY_LEARNING_CAP));
    }

    #[test]
    fn on_disk_store_persists_across_reopen() {
        // Parent (the temp dir) already exists, so no directory creation is
        // needed. The file is intentionally left in place (unique name).
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("zug-store-{}-{}.db", std::process::id(), stamp));
        {
            let store = Store::open_on_disk(&path).unwrap();
            store.record_pick("te", "next-track", 0).unwrap();
        }
        assert!(path.exists());
        let reopened = Store::open_on_disk(&path).unwrap();
        assert!(approx(
            reopened.frecency_contribution("next-track", 0).unwrap(),
            FRECENCY_CAP
        ));
        assert!(approx(
            reopened
                .query_learning_contribution("t", "next-track", 0)
                .unwrap(),
            QUERY_LEARNING_CAP
        ));
    }

    #[test]
    fn history_ring_keeps_last_fifty_deduped_newest_first() {
        let store = Store::open_in_memory().unwrap();
        for n in 0..(MAX_HISTORY_ENTRIES + 10) {
            assert!(store.record_query(&format!("q{n}"), n as i64).unwrap());
        }
        assert_eq!(store.history_count().unwrap(), MAX_HISTORY_ENTRIES);
        let recent = store.recent_queries(usize::MAX).unwrap();
        assert_eq!(recent.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(recent[0], "q59", "newest first");
        assert_eq!(recent[MAX_HISTORY_ENTRIES - 1], "q10");
        // Limit clamps to the ring size; 0 yields empty.
        assert_eq!(store.recent_queries(2).unwrap(), ["q59", "q58"]);
        assert!(store.recent_queries(0).unwrap().is_empty());
    }

    #[test]
    fn history_dedups_on_normalized_form_then_clear_drops_all() {
        let store = Store::open_in_memory().unwrap();
        assert!(!store.record_query("   ", 0).unwrap());
        assert!(store.record_query("  hdr ", 0).unwrap());
        assert!(store.record_query("HDR", 1).unwrap());
        assert!(store.record_query("code", 2).unwrap());
        assert_eq!(store.history_count().unwrap(), 2);
        // Newest text wins; ring order is newest-first.
        assert_eq!(store.recent_queries(10).unwrap(), ["code", "HDR"]);
        store.clear_history().unwrap();
        assert_eq!(store.history_count().unwrap(), 0);
        assert!(store.recent_queries(10).unwrap().is_empty());
    }

    #[test]
    fn command_states_default_enabled_and_round_trip() {
        let store = Store::open_in_memory().unwrap();
        assert!(store.command_enabled("toggle-hdr").unwrap());
        store.set_command_enabled("toggle-hdr", false).unwrap();
        assert!(!store.command_enabled("toggle-hdr").unwrap());
        store.set_command_enabled("toggle-hdr", true).unwrap();
        assert!(store.command_enabled("toggle-hdr").unwrap());
        assert!(store.set_command_enabled("   ", false).is_err());
    }

    #[test]
    fn disabled_command_ids_lists_only_disabled_sorted() {
        let store = Store::open_in_memory().unwrap();
        store.set_command_enabled("b-cmd", false).unwrap();
        store.set_command_enabled("a-cmd", false).unwrap();
        store.set_command_enabled("c-cmd", true).unwrap();
        assert_eq!(
            store.disabled_command_ids().unwrap(),
            vec!["a-cmd".to_owned(), "b-cmd".to_owned()]
        );
    }

    #[test]
    fn empty_item_id_is_rejected() {
        let store = Store::open_in_memory().unwrap();
        assert!(store.record_pick("a", "  ", 0).is_err());
    }

    #[test]
    fn file_opens_round_trip_newest_first() {
        let store = Store::open_in_memory().unwrap();
        store.record_file_open(r"C:\Docs\a.txt", 10).unwrap();
        store.record_file_open(r"C:\Docs\b.txt", 20).unwrap();
        // Re-opening moves the path to the newest open time.
        store.record_file_open(r"C:\Docs\a.txt", 30).unwrap();
        let recent = store.recent_files(10).unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].path, r"C:\Docs\a.txt");
        assert_eq!(recent[0].name, "a.txt");
        assert_eq!(recent[0].opened_at, Some(30));
        assert_eq!(recent[1].path, r"C:\Docs\b.txt");
        assert_eq!(store.recent_files(1).unwrap().len(), 1);
        assert!(store.recent_files(0).unwrap().is_empty());
        assert!(store.record_file_open("   ", 0).is_err());
    }

    /// Track 2 retention: rows past [`SIGNAL_RETENTION_DAYS`] are dropped,
    /// so the per-keystroke bulk maps stay bounded.
    #[test]
    fn prune_signals_drops_rows_past_retention() {
        let store = Store::open_in_memory().unwrap();
        store.record_pick("a", "arc", 0).unwrap();
        let old = (SIGNAL_RETENTION_DAYS + 1) * 86_400;
        let report = store.prune_signals(old).unwrap();
        assert_eq!(report.frecency_removed, 1);
        assert_eq!(report.query_picks_removed, 1);
        assert_eq!(report.total(), 2);
        assert!(!report.is_empty());
        assert!(store.frecency_map(old).unwrap().is_empty());
        assert!(store.query_learning_map("a", old).unwrap().is_empty());
        // A sweep with nothing to drop reports empty and deletes nothing.
        assert!(store.prune_signals(old).unwrap().is_empty());
    }

    /// Track 2 retention: the row caps keep the newest rows only.
    #[test]
    fn prune_locked_caps_rows_and_keeps_newest() {
        let store = Store::open_in_memory().unwrap();
        let conn = store.lock().unwrap();
        for n in 0..8_i64 {
            conn.execute(
                "INSERT INTO frecency_uses (item_id, used_at) VALUES (?1, ?2)",
                rusqlite::params![format!("i{n}"), n],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO query_picks (item_id, query_prefix, picked_at)\n                 VALUES (?1, 'q', ?2)",
                rusqlite::params![format!("p{n}"), n],
            )
            .unwrap();
        }
        let report = prune_locked(&conn, 100, 3, 2).unwrap();
        assert_eq!(report.frecency_removed, 5);
        assert_eq!(report.query_picks_removed, 6);
        let surviving = |table: &str, column: &str| -> Vec<String> {
            let mut stmt = conn
                .prepare_cached(&format!("SELECT {column} FROM {table} ORDER BY 1"))
                .unwrap();
            let rows = stmt.query_map([], |row| row.get::<_, String>(0)).unwrap();
            rows.map(|row| row.unwrap()).collect()
        };
        assert_eq!(surviving("frecency_uses", "item_id"), ["i5", "i6", "i7"]);
        assert_eq!(surviving("query_picks", "item_id"), ["p6", "p7"]);
    }

    /// Track 2: `record_pick` runs the sweep inside its own transaction, so
    /// an aged store is trimmed on the launch path too.
    #[test]
    fn record_pick_prunes_expired_rows_in_the_same_transaction() {
        let store = Store::open_in_memory().unwrap();
        store.record_pick("", "stale", 0).unwrap();
        let now = (SIGNAL_RETENTION_DAYS + 1) * 86_400;
        store.record_pick("", "fresh", now).unwrap();
        let map = store.frecency_map(now).unwrap();
        assert!(!map.contains_key("stale"), "aged row pruned: {map:?}");
        assert!(map.contains_key("fresh"));
    }

    #[test]
    fn rejected_pick_writes_nothing() {
        let store = Store::open_in_memory().unwrap();
        assert!(store.record_pick("a", "   ", 0).is_err());
        assert!(store.frecency_map(0).unwrap().is_empty());
        assert!(store.query_learning_map("a", 0).unwrap().is_empty());
    }
}
