//! Retention policies (CLIP-03): how long history lives.
//!
//! `RetentionPolicy` names the same options the spec lists — `1d` up to
//! `1y`, plus `unlimited` (all free; the Raycast tiering is not
//! enforced). Pruning deletes items older than the cutoff
//! (`captured_at_ms < now_ms - age_ms`); the format blobs go with them
//! via the FK cascade. [`prune_with_clock`] is the test seam: it derives
//! `now_ms` from `FakeClock` elapsed virtual time, so pruning is
//! deterministic in tests and lab.

use crate::error::ClipError;
use crate::store::ClipboardStore;
use zug_lab::FakeClock;

/// How long clipboard history is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RetentionPolicy {
    /// 1 day.
    Days(u32),
    /// Kept forever (no age pruning).
    Unlimited,
}

impl RetentionPolicy {
    /// Parses `"1d"`, `"3d"`, `"7d"`, `"30d"`, `"90d"`, `"180d"`,
    /// `"365d"` and `"unlimited"` (case-insensitive).
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "unlimited" => Some(Self::Unlimited),
            "1d" => Some(Self::Days(1)),
            "3d" => Some(Self::Days(3)),
            "7d" => Some(Self::Days(7)),
            "30d" => Some(Self::Days(30)),
            "90d" => Some(Self::Days(90)),
            "180d" | "6mo" => Some(Self::Days(180)),
            "365d" | "1y" => Some(Self::Days(365)),
            _ => None,
        }
    }

    /// Stable string form (`"7d"`, `"unlimited"`, …).
    pub fn label(self) -> String {
        match self {
            Self::Days(days) => format!("{days}d"),
            Self::Unlimited => "unlimited".to_owned(),
        }
    }

    /// Maximum age in milliseconds, or `None` for [`RetentionPolicy::Unlimited`].
    pub fn age_ms(self) -> Option<i64> {
        match self {
            Self::Days(days) => Some(i64::from(days) * 86_400_000),
            Self::Unlimited => None,
        }
    }

    /// Prune `store` of everything older than `now_ms` under this
    /// policy; returns how many items were deleted.
    pub fn prune(self, store: &mut ClipboardStore, now_ms: i64) -> Result<usize, ClipError> {
        let Some(age) = self.age_ms() else {
            return Ok(0);
        };
        store.prune_older_than(now_ms - age)
    }
}

/// Prune using `base_ms + clock.elapsed` as "now" (deterministic tests).
pub fn prune_with_clock(
    policy: RetentionPolicy,
    store: &mut ClipboardStore,
    base_ms: i64,
    clock: &FakeClock,
) -> Result<usize, ClipError> {
    let now_ms = base_ms + clock.elapsed_ms() as i64;
    policy.prune(store, now_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{build_item, FormatBlob, FORMAT_UNICODE_TEXT};
    use std::time::Duration;

    fn blob(text: &str) -> FormatBlob {
        FormatBlob::new(
            FORMAT_UNICODE_TEXT,
            text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        )
    }

    #[test]
    fn policy_parse_and_age() {
        assert_eq!(RetentionPolicy::parse("1d"), Some(RetentionPolicy::Days(1)));
        assert_eq!(RetentionPolicy::parse("7D"), Some(RetentionPolicy::Days(7)));
        assert_eq!(
            RetentionPolicy::parse("180d"),
            Some(RetentionPolicy::Days(180))
        );
        assert_eq!(
            RetentionPolicy::parse("6mo"),
            Some(RetentionPolicy::Days(180))
        );
        assert_eq!(
            RetentionPolicy::parse("1y"),
            Some(RetentionPolicy::Days(365))
        );
        assert_eq!(
            RetentionPolicy::parse("unlimited"),
            Some(RetentionPolicy::Unlimited)
        );
        assert_eq!(RetentionPolicy::parse("bogus"), None);
        assert_eq!(RetentionPolicy::Days(1).age_ms(), Some(86_400_000));
        assert_eq!(RetentionPolicy::Unlimited.age_ms(), None);
        assert_eq!(RetentionPolicy::Days(7).label(), "7d");
        assert_eq!(RetentionPolicy::Unlimited.label(), "unlimited");
    }

    #[test]
    fn fake_clock_pruning_removes_only_expired_items() {
        let mut store = ClipboardStore::in_memory().expect("store");
        let base = 1_700_000_000_000;
        let old = build_item(vec![blob("old copy")], "Notepad++", base).expect("old");
        let fresh =
            build_item(vec![blob("fresh copy")], "Notepad++", base + 86_400_000).expect("fresh");
        store.insert(&old).expect("insert old");
        store.insert(&fresh).expect("insert fresh");
        assert_eq!(store.count(), Ok(2));

        // Day 0: nothing is 1d old yet.
        let clock = FakeClock::new();
        assert_eq!(
            prune_with_clock(RetentionPolicy::Days(1), &mut store, base, &clock),
            Ok(0)
        );
        assert_eq!(store.count(), Ok(2));

        // Advance the fake clock 2 days: the day-0 item expires, the
        // day-1 item is exactly 1 day old and survives (prune is `<`).
        clock.advance(Duration::from_secs(2 * 86_400));
        assert_eq!(
            prune_with_clock(RetentionPolicy::Days(1), &mut store, base, &clock),
            Ok(1)
        );
        assert_eq!(store.count(), Ok(1));
        let [remaining] = store
            .list_recent(10)
            .expect("list")
            .try_into()
            .expect("one left");
        assert_eq!(remaining.id, fresh.id);

        // Unlimited never prunes, even far in the future.
        clock.advance(Duration::from_secs(365 * 86_400));
        assert_eq!(
            prune_with_clock(RetentionPolicy::Unlimited, &mut store, base, &clock),
            Ok(0)
        );
        assert_eq!(store.count(), Ok(1));
    }
}
