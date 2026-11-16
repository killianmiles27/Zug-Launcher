//! Deterministic time for lab instances.
//!
//! Lab mode never lets wall-clock time drive an animation: every duration comes
//! from `docs/spec/design-tokens.toml` and every *step* comes from a
//! [`FakeClock`], so two runs of the same scenario produce identical frames
//! (AGENTS.md §8: "all motion is off under reduced motion and in lab (fake
//! clock)").

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// One animation frame at 60 Hz, in milliseconds.
pub const FRAME_STEP: u64 = 16;

/// A clock that only moves when the lab tells it to.
///
/// Cheap to clone (it is an `Arc` handle) so views can hold one while the lab
/// instance keeps the authority to step time.
#[derive(Clone, Debug, Default)]
pub struct FakeClock {
    inner: std::sync::Arc<FakeClockInner>,
}

#[derive(Debug)]
struct FakeClockInner {
    /// Virtual milliseconds since the instance started; the only source of time.
    elapsed_ms: AtomicU64,
    /// Size of one animation step, in milliseconds.
    step_ms: AtomicU64,
}

impl Default for FakeClockInner {
    fn default() -> Self {
        Self {
            elapsed_ms: AtomicU64::new(0),
            step_ms: AtomicU64::new(FRAME_STEP),
        }
    }
}

impl FakeClock {
    /// A clock at `0 ms` with a 16 ms (`FRAME_STEP`) frame step.
    pub fn new() -> Self {
        Self::with_step(Duration::from_millis(FRAME_STEP))
    }

    /// A clock at `0 ms` with an explicit animation step.
    pub fn with_step(step: Duration) -> Self {
        let clock = Self::default();
        clock
            .inner
            .step_ms
            .store(step.as_millis().max(1) as u64, Ordering::Relaxed);
        clock
    }

    /// Virtual time elapsed since the instance started.
    pub fn elapsed(&self) -> Duration {
        Duration::from_millis(self.inner.elapsed_ms.load(Ordering::Relaxed))
    }

    /// Virtual elapsed milliseconds (what the status dump reports).
    pub fn elapsed_ms(&self) -> u64 {
        self.inner.elapsed_ms.load(Ordering::Relaxed)
    }

    /// Size of one animation step.
    pub fn step(&self) -> Duration {
        Duration::from_millis(self.inner.step_ms.load(Ordering::Relaxed))
    }

    /// Number of animation steps taken so far.
    pub fn steps(&self) -> u64 {
        self.elapsed_ms() / self.step().as_millis().max(1) as u64
    }

    /// Advances virtual time by one animation frame; returns the new time.
    pub fn advance_frame(&self) -> Duration {
        self.advance(self.step())
    }

    /// Advances virtual time; returns the new time.
    pub fn advance(&self, delta: Duration) -> Duration {
        self.inner
            .elapsed_ms
            .fetch_add(delta.as_millis() as u64, Ordering::Relaxed);
        self.elapsed()
    }

    /// Advances until `duration` has been reached (no-op when already past).
    pub fn advance_to(&self, duration: Duration) -> Duration {
        let now = self.elapsed_ms();
        let target = duration.as_millis() as u64;
        if target > now {
            self.advance(Duration::from_millis(target - now));
        }
        self.elapsed()
    }

    /// Number of whole frames needed to cover `duration` (e.g. an animation).
    pub fn frames_for(&self, duration: Duration) -> u64 {
        let step = self.step().as_millis().max(1) as u64;
        let ms = duration.as_millis() as u64;
        ms.div_ceil(step)
    }

    /// Resets virtual time to zero (used between scenario steps).
    pub fn reset(&self) {
        self.inner.elapsed_ms.store(0, Ordering::Relaxed);
    }
}

/// Where a `MotionClock` in this process gets its time from.
#[derive(Clone, Debug)]
pub enum MotionClock {
    /// Lab: only the lab steps time ([`FakeClock`]).
    Fake(FakeClock),
    /// Real launcher: wall time.
    System,
}

impl MotionClock {
    /// Lab constructor from an instance clock.
    pub fn fake(clock: FakeClock) -> Self {
        Self::Fake(clock)
    }

    /// Whether animations are driven by the fake clock.
    pub fn is_fake(&self) -> bool {
        matches!(self, Self::Fake(_))
    }

    /// Current animation time.
    pub fn now(&self) -> Duration {
        match self {
            Self::Fake(clock) => clock.elapsed(),
            Self::System => std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default(),
        }
    }

    /// Advances one frame; no-op on wall time.
    pub fn advance_frame(&self) {
        if let Self::Fake(clock) = self {
            clock.advance_frame();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks_start_at_zero_and_only_move_when_stepped() {
        let clock = FakeClock::new();
        assert_eq!(clock.elapsed(), Duration::ZERO);
        assert_eq!(clock.elapsed_ms(), 0);
        assert_eq!(clock.steps(), 0);

        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(
            clock.elapsed(),
            Duration::ZERO,
            "wall time must not move a fake clock"
        );

        clock.advance_frame();
        assert_eq!(clock.elapsed(), Duration::from_millis(FRAME_STEP));
        assert_eq!(clock.steps(), 1);
    }

    #[test]
    fn steps_cover_the_token_durations_exactly() {
        let clock = FakeClock::new();
        // Motion tokens: open 110 ms, compact expand 180 ms.
        assert_eq!(clock.frames_for(Duration::from_millis(110)), 7);
        assert_eq!(clock.frames_for(Duration::from_millis(180)), 12);
        assert_eq!(clock.frames_for(Duration::ZERO), 0);

        clock.advance_to(Duration::from_millis(110));
        assert_eq!(clock.elapsed_ms(), 110);
        assert_eq!(clock.steps(), 6, "6 complete frames of 16 ms in 110 ms");

        clock.advance_to(Duration::from_millis(50));
        assert_eq!(clock.elapsed_ms(), 110, "advance_to never rewinds");
    }

    #[test]
    fn reset_restarts_the_sequence() {
        let clock = FakeClock::new();
        clock.advance_frame();
        clock.advance_frame();
        assert_eq!(clock.elapsed_ms(), 32);
        clock.reset();
        assert_eq!(clock.elapsed_ms(), 0);
        assert_eq!(
            clock.elapsed(),
            FakeClock::new().elapsed(),
            "a reset clock replays identically"
        );
    }

    #[test]
    fn handles_share_one_virtual_time() {
        let clock = FakeClock::new();
        let view_handle = clock.clone();
        clock.advance_frame();
        assert_eq!(view_handle.elapsed_ms(), FRAME_STEP);
    }

    #[test]
    fn motion_clock_reports_whether_it_is_fake() {
        let fake = MotionClock::fake(FakeClock::new());
        assert!(fake.is_fake());
        assert_eq!(fake.now(), Duration::ZERO);
        fake.advance_frame();
        assert_eq!(fake.now(), Duration::from_millis(FRAME_STEP));

        let system = MotionClock::System;
        assert!(!system.is_fake());
        system.advance_frame();
        assert!(system.now() > Duration::from_secs(1_600_000_000));
    }
}
