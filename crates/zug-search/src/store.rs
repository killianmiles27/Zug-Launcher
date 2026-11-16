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

use rusqlite::Connection;

use crate::matching::normalize;

/// Frecency half-life in days (`docs/spec/fuzzy-search.md`).
pub const FRECENCY_HALF_LIFE_DAYS: f64 = 7.0;
/// Query-learning half-life in days.
pub const QUERY_LEARNING_HALF_LIFE_DAYS: f64 = 30.0;
/// Maximum frecency contribution.
pub const FRECENCY_CAP: f64 = 0.35;
/// Maximum query-learning contribution.
pub const QUERY_LEARNING_CAP: f64 = 0.50;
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

/// Persistent frecency + query-learning store.
pub struct Store {
    conn: Mutex<Connection>,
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

impl Store {
    fn init(conn: &Connection) -> Result<(), StoreError> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS frecency_uses (\n                 item_id TEXT NOT NULL,\n                 used_at INTEGER NOT NULL\n             );\n             CREATE INDEX IF NOT EXISTS idx_frecency_uses_item\n                 ON frecency_uses(item_id);\n             CREATE TABLE IF NOT EXISTS query_picks (\n                 item_id TEXT NOT NULL,\n                 query_prefix TEXT NOT NULL,\n                 picked_at INTEGER NOT NULL\n             );\n             CREATE INDEX IF NOT EXISTS idx_query_picks_prefix_item\n                 ON query_picks(query_prefix, item_id);",
        )?;
        Ok(())
    }

    /// Opens an in-memory store (unit tests, empty recents).
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::init(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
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
        })
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>, StoreError> {
        self.conn.lock().map_err(|_| StoreError::Poisoned)
    }

    /// Records a launch of `item_id` under `query` at `now_epoch_secs`:
    /// one frecency use plus one query pick per non-empty prefix.
    ///
    /// Empty/blank queries record frecency only (no query picks).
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
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO frecency_uses (item_id, used_at) VALUES (?1, ?2)",
            rusqlite::params![item_id, now_epoch_secs],
        )?;
        for prefix in prefixes {
            conn.execute(
                "INSERT INTO query_picks (item_id, query_prefix, picked_at)\n                 VALUES (?1, ?2, ?3)",
                rusqlite::params![item_id, prefix, now_epoch_secs],
            )?;
        }
        Ok(())
    }

    /// Frecency contribution for `item_id` at `now_epoch_secs` (`0..=FRECENCY_CAP`).
    pub fn frecency_contribution(
        &self,
        item_id: &str,
        now_epoch_secs: i64,
    ) -> Result<f64, StoreError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare("SELECT used_at FROM frecency_uses WHERE item_id = ?1")?;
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
        let mut stmt = conn.prepare(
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
    /// `frecency_uses`) instead of one query per item.
    pub fn frecency_map(&self, now_epoch_secs: i64) -> Result<HashMap<String, f64>, StoreError> {
        self.raw_map(
            "SELECT item_id, used_at FROM frecency_uses",
            &[],
            now_epoch_secs,
            FRECENCY_HALF_LIFE_DAYS,
            FRECENCY_CAP,
        )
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
        let mut stmt = conn.prepare(sql)?;
        let mut rows = stmt.query(params)?;
        let mut sums: HashMap<String, f64> = HashMap::new();
        while let Some(row) = rows.next()? {
            let item_id: String = row.get(0)?;
            let at: i64 = row.get(1)?;
            *sums.entry(item_id).or_insert(0.0) += decay(now_epoch_secs, at, half_life_days);
        }
        Ok(sums
            .into_iter()
            .map(|(id, sum)| (id, (sum * cap).min(cap)))
            .collect())
    }

    /// `'Reset Ranking'` for one item: drops its frecency and query picks.
    pub fn reset_item(&self, item_id: &str) -> Result<(), StoreError> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM frecency_uses WHERE item_id = ?1", [item_id])?;
        conn.execute("DELETE FROM query_picks WHERE item_id = ?1", [item_id])?;
        Ok(())
    }

    /// `'Reset Ranking'` globally: drops every frecency and query pick.
    pub fn reset_all(&self) -> Result<(), StoreError> {
        let conn = self.lock()?;
        conn.execute_batch("DELETE FROM frecency_uses; DELETE FROM query_picks;")?;
        Ok(())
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
    fn empty_item_id_is_rejected() {
        let store = Store::open_in_memory().unwrap();
        assert!(store.record_pick("a", "  ", 0).is_err());
    }
}
