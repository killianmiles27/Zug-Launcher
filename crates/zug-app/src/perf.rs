//! App-side half of the perf probe (LAB-08).
//!
//! [`zug_lab::perf`] runs the probe (QPC math, recorder, budgets); this module
//! feeds it the two signals only the app can produce:
//!
//! * **cold start** — `cold_start_ms` is process start (`zug.exe` entry) to
//!   the lab window being ready, timed with `Instant` (the same monotonic
//!   source `QueryPerformanceCounter` measures, at coarser resolution).
//! * **frame presents** — each GPUI `on_next_frame` callback records the
//!   inter-frame interval into [`zug_lab::perf::global`], giving
//!   `frame_times_ms`/`frame_p95_ms` on the snapshot. The first interval is
//!   the first-present latency (window creation → first present); the rest
//!   are true inter-frame times.
//!
//! The process-start `Instant` is taken on first touch ([`process_start`]),
//! which `LabRuntime::detect` performs before the GPUI loop starts — close
//! enough to `main` entry for a lab budget that allows 200 ms.
//!
//! Declared from [`crate::lab`] (`#[path = "perf.rs"]`), so `zug_app::lib.rs`
//! never needs an edit for LAB-08.

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// Monotonic process-start instant, taken on first touch.
///
/// Module-level (not function-local) so [`process_start`] and [`started`]
/// observe the same start; two function-local statics would silently never
/// latch and cold start would read `0.0`.
static START: OnceLock<Instant> = OnceLock::new();

/// Monotonic process-start instant.
fn process_start() -> Instant {
    *START.get_or_init(Instant::now)
}

/// Whether the launch instant has been taken yet.
fn started() -> bool {
    START.get().is_some()
}

/// Starts the probe: latches the launch instant and touches the shared
/// recorder. Call once per process before opening the window; harmless to
/// call repeatedly.
pub fn start_probe() {
    let _ = process_start();
    let _ = zug_lab::perf::global();
}

/// Milliseconds since the launch instant (`0.0` before [`start_probe`]).
pub fn cold_start_ms() -> f64 {
    if !started() {
        return 0.0;
    }
    process_start().elapsed().as_secs_f64() * 1_000.0
}

/// Records "process start → now" as the cold-start latency.
pub fn record_cold_start() {
    zug_lab::perf::global().record_cold_start(cold_start_ms());
}

/// Last present instant, primed when the window exists so the first
/// presented frame yields the first-present latency (not process start).
static LAST_FRAME: Mutex<Option<Instant>> = Mutex::new(None);

/// Primes the frame clock at window creation. Call once the window exists,
/// before the first `on_next_frame` can fire; later calls are no-ops.
pub fn prime_frame_clock() {
    let mut last = LAST_FRAME.lock().expect("frame clock mutex poisoned");
    if last.is_none() {
        *last = Some(Instant::now());
    }
}

/// Records the interval since the previous present (the first present is
/// the first-present latency). Called from every GPUI frame callback.
pub fn record_frame_present() {
    let now = Instant::now();
    let mut last = LAST_FRAME.lock().expect("frame clock mutex poisoned");
    let interval = last
        .replace(now)
        .map(|previous| now.duration_since(previous).as_secs_f64() * 1_000.0);
    if let Some(ms) = interval {
        zug_lab::perf::global().record_frame(ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_start_is_idempotent_and_cold_start_grows() {
        start_probe();
        // Second call must not reset the launch instant.
        start_probe();
        let first = cold_start_ms();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let second = cold_start_ms();
        assert!(first >= 0.0, "cold start is non-negative");
        assert!(second > first, "cold start grows: {first} -> {second}");
        // Two presents yield at least one frame sample. (Shares the
        // process-wide recorder, so only non-decreasing properties hold.)
        prime_frame_clock();
        record_frame_present();
        record_frame_present();
        let snapshot = zug_lab::perf::global().snapshot();
        assert!(
            snapshot.frame_count >= 2,
            "presents record frames: {snapshot:?}"
        );
        assert!(
            snapshot.frame_times_ms.iter().all(|ms| *ms >= 0.0),
            "frame intervals are non-negative"
        );
    }
}
