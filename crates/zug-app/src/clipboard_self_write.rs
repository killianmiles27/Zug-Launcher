//! Self-write suppression shared by the paste path and clipboard capture
//! (DESK-04B audit fix).
//!
//! When a paste puts an item on the clipboard, and again when it restores
//! the previous clipboard, Zug itself changes the clipboard. The capture
//! session would otherwise see that change as a fresh copy and store it,
//! attributed to whatever app owns the clipboard at that moment. That can
//! smuggle a clipboard the source-app privacy filter had blocked (or one
//! that predated capture) into history under the paste target's name.
//!
//! The paste path records the `GetClipboardSequenceNumber` value its own
//! writes produce; the capture session asks [`SelfWriteGuard::contains`]
//! before it reads anything. Both sides share one process-wide instance
//! via [`SelfWriteGuard::shared`].

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

/// How many recent self-write sequence numbers are remembered. A paste
/// makes at most a handful of writes, and each one is consumed by at most
/// one capture notification, so a small bound is plenty and keeps memory
/// flat no matter how many pastes run.
const SELF_WRITE_CAPACITY: usize = 32;

/// Sequence numbers produced by Zug's own clipboard writes.
#[derive(Debug, Default)]
pub struct SelfWriteGuard {
    sequences: Mutex<VecDeque<u32>>,
}

impl SelfWriteGuard {
    /// A fresh, empty guard. Production code uses [`Self::shared`]; tests
    /// use a local instance so they cannot see each other's writes.
    pub fn new() -> Self {
        Self::default()
    }

    /// The process-wide guard shared by the paste path and the capture
    /// session.
    pub fn shared() -> Arc<Self> {
        static SHARED: OnceLock<Arc<SelfWriteGuard>> = OnceLock::new();
        Arc::clone(SHARED.get_or_init(|| Arc::new(Self::new())))
    }

    /// Remembers `sequence` as produced by one of our own writes. The
    /// oldest entry is dropped once the bound is reached.
    pub fn record(&self, sequence: u32) {
        let mut sequences = self.lock();
        if sequences.contains(&sequence) {
            return;
        }
        if sequences.len() == SELF_WRITE_CAPACITY {
            sequences.pop_front();
        }
        sequences.push_back(sequence);
    }

    /// Whether `sequence` was produced by one of our own writes.
    pub fn contains(&self, sequence: u32) -> bool {
        self.lock().contains(&sequence)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<u32>> {
        self.sequences.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_and_recognises_our_own_sequences() {
        let guard = SelfWriteGuard::new();
        assert!(!guard.contains(41));
        guard.record(41);
        guard.record(41);
        assert!(guard.contains(41));
        assert!(!guard.contains(42));
    }

    #[test]
    fn the_memory_is_bounded_and_forgets_the_oldest_first() {
        let guard = SelfWriteGuard::new();
        for sequence in 0..(SELF_WRITE_CAPACITY as u32 + 5) {
            guard.record(sequence);
        }
        assert!(!guard.contains(0), "oldest entry evicted");
        assert!(guard.contains(SELF_WRITE_CAPACITY as u32 + 4));
        assert_eq!(guard.lock().len(), SELF_WRITE_CAPACITY);
    }

    #[test]
    fn shared_guard_is_one_instance() {
        let a = SelfWriteGuard::shared();
        let b = SelfWriteGuard::shared();
        assert!(Arc::ptr_eq(&a, &b));
    }
}
