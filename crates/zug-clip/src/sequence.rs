//! Sequential paste queue (CLIP-07).
//!
//! [`PasteSequence`] holds the queued item ids and the cursor of the
//! next item to paste. It expires after an idle timeout ([`SequenceTimeout`],
//! `30s|1m|3m`): once expired, the next paste clears the queue instead of
//! pasting. [`PasteSequence::reset`] is the explicit "Reset Paste
//! Sequence" action.
//!
//! Time is injected (`now_ms`), so tests and lab drive expiry with
//! [`zug_lab::FakeClock`] elapsed virtual time deterministically instead
//! of wall time; the production path passes [`now_unix_ms`](crate::capture::now_unix_ms).

use std::time::Duration;

/// How long a paste sequence stays alive between pastes (CLIP-07).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum SequenceTimeout {
    /// 30 seconds (default).
    #[default]
    Secs30,
    /// 1 minute.
    Min1,
    /// 3 minutes.
    Min3,
}

impl SequenceTimeout {
    /// Parses `"30s"`, `"1m"` and `"3m"` (case-insensitive).
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "30s" => Some(Self::Secs30),
            "1m" => Some(Self::Min1),
            "3m" => Some(Self::Min3),
            _ => None,
        }
    }

    /// Stable string form (`"30s"`, `"1m"`, `"3m"`).
    pub fn label(self) -> &'static str {
        match self {
            Self::Secs30 => "30s",
            Self::Min1 => "1m",
            Self::Min3 => "3m",
        }
    }

    /// Idle time after which the sequence expires.
    pub fn duration(self) -> Duration {
        match self {
            Self::Secs30 => Duration::from_secs(30),
            Self::Min1 => Duration::from_secs(60),
            Self::Min3 => Duration::from_secs(180),
        }
    }

    /// Idle time in milliseconds.
    pub fn as_ms(self) -> i64 {
        self.duration().as_millis() as i64
    }
}

/// A sequential paste queue: items to paste one by one, in order.
#[derive(Clone, Debug)]
pub struct PasteSequence {
    queue: Vec<String>,
    /// Index of the next item to paste (== number of items pasted so far).
    cursor: usize,
    timeout: SequenceTimeout,
    /// When the sequence was created (Unix milliseconds).
    started_ms: i64,
    /// When the last item was pasted; the idle timer runs from here, or
    /// from `started_ms` before the first paste.
    last_paste_ms: Option<i64>,
}

impl PasteSequence {
    /// An empty sequence starting at `now_ms` with `timeout`.
    pub fn new(started_ms: i64, timeout: SequenceTimeout) -> Self {
        Self {
            queue: Vec::new(),
            cursor: 0,
            timeout,
            started_ms,
            last_paste_ms: None,
        }
    }

    /// Append one item id to the queue.
    pub fn enqueue(&mut self, item_id: impl Into<String>) {
        self.queue.push(item_id.into());
    }

    /// Number of queued items (including already-pasted ones).
    pub fn len(&self) -> usize {
        self.queue.len()
    }

    /// Whether the queue holds nothing.
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Items not yet pasted.
    pub fn remaining(&self) -> usize {
        self.queue.len().saturating_sub(self.cursor)
    }

    /// The next item to paste, without consuming it.
    pub fn peek(&self) -> Option<&str> {
        self.queue.get(self.cursor).map(String::as_str)
    }

    /// Whether the sequence expired at `now_ms`: the idle time since the
    /// last paste (or since creation) has passed [`SequenceTimeout`].
    pub fn is_expired(&self, now_ms: i64) -> bool {
        let anchor = self.last_paste_ms.unwrap_or(self.started_ms);
        now_ms - anchor >= self.timeout.as_ms()
    }

    /// Paste the next item at `now_ms`: returns its id and advances the
    /// cursor, restarting the idle timer. An expired or exhausted
    /// sequence returns `None`; an expired sequence is also cleared
    /// (its queue is dead).
    pub fn next(&mut self, now_ms: i64) -> Option<String> {
        if self.is_expired(now_ms) {
            self.reset();
            return None;
        }
        let id = self.queue.get(self.cursor).cloned()?;
        self.cursor += 1;
        self.last_paste_ms = Some(now_ms);
        Some(id)
    }

    /// "Reset Paste Sequence": clear the queue and cursor, restart the
    /// idle timer at `now_ms`.
    pub fn reset_now(&mut self, now_ms: i64) {
        self.queue.clear();
        self.cursor = 0;
        self.started_ms = now_ms;
        self.last_paste_ms = None;
    }

    /// "Reset Paste Sequence" without a time reference (the next
    /// [`Self::is_expired`] check measures from the last known time).
    pub fn reset(&mut self) {
        self.reset_now(self.last_paste_ms.unwrap_or(self.started_ms));
    }

    /// Deadlines/expiry test seam for lab: `base_ms + clock.elapsed`.
    pub fn is_expired_with_clock(&self, base_ms: i64, clock: &zug_lab::FakeClock) -> bool {
        self.is_expired(base_ms + clock.elapsed_ms() as i64)
    }

    /// [`Self::next`] with a [`zug_lab::FakeClock`] time source.
    pub fn next_with_clock(&mut self, base_ms: i64, clock: &zug_lab::FakeClock) -> Option<String> {
        self.next(base_ms + clock.elapsed_ms() as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn timeout_parses_and_lingers() {
        assert_eq!(SequenceTimeout::parse("30s"), Some(SequenceTimeout::Secs30));
        assert_eq!(SequenceTimeout::parse("1m"), Some(SequenceTimeout::Min1));
        assert_eq!(SequenceTimeout::parse("3m"), Some(SequenceTimeout::Min3));
        assert_eq!(SequenceTimeout::parse("5m"), None);
        assert_eq!(SequenceTimeout::parse(""), None);
        assert_eq!(SequenceTimeout::Secs30.label(), "30s");
        assert_eq!(SequenceTimeout::Min1.label(), "1m");
        assert_eq!(SequenceTimeout::Min3.label(), "3m");
        assert_eq!(SequenceTimeout::Secs30.as_ms(), 30_000);
        assert_eq!(SequenceTimeout::Min1.as_ms(), 60_000);
        assert_eq!(SequenceTimeout::Min3.as_ms(), 180_000);
        assert_eq!(SequenceTimeout::default(), SequenceTimeout::Secs30);
    }

    #[test]
    fn pastes_in_order_then_exhausts() {
        let mut sequence = PasteSequence::new(10_000, SequenceTimeout::Secs30);
        sequence.enqueue("clip_a");
        sequence.enqueue("clip_b");
        sequence.enqueue("clip_c");
        assert_eq!(sequence.len(), 3);
        assert_eq!(sequence.remaining(), 3);
        assert_eq!(sequence.peek(), Some("clip_a"));

        assert_eq!(sequence.next(10_001), Some("clip_a".to_owned()));
        // The idle timer restarts on every paste.
        assert_eq!(sequence.next(10_001 + 29_000), Some("clip_b".to_owned()));
        assert_eq!(sequence.remaining(), 1);
        assert_eq!(sequence.peek(), Some("clip_c"));
        assert_eq!(
            sequence.next(10_001 + 29_000 + 29_999),
            Some("clip_c".to_owned())
        );
        assert_eq!(sequence.remaining(), 0);
        assert_eq!(sequence.next(10_001 + 29_000 + 29_999 + 1), None);
    }

    #[test]
    fn expiry_clears_the_queue() {
        let mut sequence = PasteSequence::new(0, SequenceTimeout::Secs30);
        sequence.enqueue("clip_a");
        assert!(!sequence.is_expired(29_999));
        assert!(sequence.is_expired(30_000));
        assert_eq!(
            sequence.next(30_000),
            None,
            "expired sequence pastes nothing"
        );
        assert!(sequence.is_empty(), "expiry clears the queue");
        assert_eq!(sequence.remaining(), 0);
    }

    #[test]
    fn reset_clears_and_restarts() {
        let mut sequence = PasteSequence::new(100, SequenceTimeout::Min1);
        sequence.enqueue("a");
        sequence.enqueue("b");
        assert_eq!(sequence.next(200), Some("a".to_owned()));

        sequence.reset_now(900);
        assert!(sequence.is_empty());
        assert_eq!(sequence.remaining(), 0);
        assert!(!sequence.is_expired(900 + 59_999));
        assert!(sequence.is_expired(900 + 60_000));

        sequence.enqueue("c");
        assert_eq!(sequence.next(900 + 1), Some("c".to_owned()));
    }

    #[test]
    fn fake_clock_drives_expiry_deterministically() {
        let clock = zug_lab::FakeClock::new();
        let base_ms = 1_700_000_000_000;
        let mut sequence = PasteSequence::new(base_ms, SequenceTimeout::Min3);
        sequence.enqueue("x");
        assert_eq!(
            sequence.next_with_clock(base_ms, &clock),
            Some("x".to_owned())
        );

        clock.advance(Duration::from_secs(179));
        assert!(!sequence.is_expired_with_clock(base_ms, &clock));
        clock.advance(Duration::from_secs(1));
        assert!(sequence.is_expired_with_clock(base_ms, &clock));
    }
}
