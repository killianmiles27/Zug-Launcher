//! CORE-23 — pop-to-root inactivity timeout.
//!
//! The `Pop to Root Search` setting: after idle time the launcher
//! clears the query/selection and returns to root. Five global choices
//! ([`InactivityTimeout`]: Immediately, 10 s, 60 s, 5 min, Never) plus
//! a per-command override — e.g. AI Chat pins `Never` so a long
//! conversation is never cleared from under the user.
//!
//! [`InactivityController`] owns the timer with explicit
//! `now_ms` (lab feeds `FakeClock::elapsed_ms`) and no threads:
//! [`InactivityController::activity`] records input/selection and
//! re-arms the deadline; [`InactivityController::tick`] returns
//! `true` exactly once per inactivity period when the deadline is
//! reached — the caller pops to root and the timer stays disarmed
//! until the next [`activity`]. `Immediately` fires on the next tick
//! after any activity (deadline = the activity instant); `Never`
//! never fires.

use std::collections::HashMap;

// ── Timeouts ──

/// One `Pop to Root Search` choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InactivityTimeout {
    /// Pop on the next tick after any activity.
    Immediately,
    /// Pop after 10 s idle.
    TenSeconds,
    /// Pop after 60 s idle.
    #[default]
    SixtySeconds,
    /// Pop after 5 min idle.
    FiveMinutes,
    /// Never pop.
    Never,
}

impl InactivityTimeout {
    /// Every choice, in picker order.
    pub const ALL: [Self; 5] = [
        Self::Immediately,
        Self::TenSeconds,
        Self::SixtySeconds,
        Self::FiveMinutes,
        Self::Never,
    ];

    /// Idle milliseconds before a pop (`None` = never). `Immediately`
    /// is `Some(0)` — the deadline is the activity instant itself.
    pub fn duration_ms(self) -> Option<u64> {
        match self {
            Self::Immediately => Some(0),
            Self::TenSeconds => Some(10_000),
            Self::SixtySeconds => Some(60_000),
            Self::FiveMinutes => Some(300_000),
            Self::Never => None,
        }
    }

    /// Picker label (`Immediately`, `10s`, `60s`, `5m`, `Never`).
    pub fn label(self) -> &'static str {
        match self {
            Self::Immediately => "Immediately",
            Self::TenSeconds => "10s",
            Self::SixtySeconds => "60s",
            Self::FiveMinutes => "5m",
            Self::Never => "Never",
        }
    }

    /// Stable id (`immediately`, `10s`, `60s`, `5m`, `never`).
    pub fn id(self) -> &'static str {
        match self {
            Self::Immediately => "immediately",
            Self::TenSeconds => "10s",
            Self::SixtySeconds => "60s",
            Self::FiveMinutes => "5m",
            Self::Never => "never",
        }
    }

    /// Id/label/seconds-string → timeout. `None` for unknown values
    /// (the caller keeps the current value).
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim().to_ascii_lowercase();
        match raw.as_str() {
            "immediately" | "immediate" | "0" | "0s" => Some(Self::Immediately),
            "10s" | "10" | "10 seconds" => Some(Self::TenSeconds),
            "60s" | "60" | "60 seconds" => Some(Self::SixtySeconds),
            "5m" | "5min" | "5 minutes" | "300" | "300s" => Some(Self::FiveMinutes),
            "never" | "off" => Some(Self::Never),
            _ => None,
        }
    }

    /// `true` when this never pops.
    pub fn is_never(self) -> bool {
        self == Self::Never
    }

    /// `true` when this pops on the next tick.
    pub fn is_immediate(self) -> bool {
        self == Self::Immediately
    }
}

/// Default global timeout: 60 s (long enough to read, short enough to
/// reset a forgotten launcher).
pub fn default_timeout() -> InactivityTimeout {
    InactivityTimeout::SixtySeconds
}

/// Well-known command ids used by the built-in overrides.
pub mod command_id {
    /// Quick AI chat: pinned to `Never` so a conversation is never popped.
    pub const QUICK_AI: &str = "quick-ai";
    /// AI chat (alternate id for the same surface).
    pub const AI_CHAT: &str = "ai-chat";
}

/// Built-in per-command overrides: AI Chat keeps open (`Never`).
pub fn builtin_overrides() -> HashMap<String, InactivityTimeout> {
    let mut map = HashMap::new();
    map.insert(command_id::QUICK_AI.to_owned(), InactivityTimeout::Never);
    map.insert(command_id::AI_CHAT.to_owned(), InactivityTimeout::Never);
    map
}

// ── Controller ──

/// The pop-to-root timer: global timeout + per-command overrides over
/// one activity/deadline pair. Pure data + explicit `now_ms`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InactivityController {
    global: InactivityTimeout,
    overrides: HashMap<String, InactivityTimeout>,
    last_activity_ms: u64,
    deadline_ms: Option<u64>,
    fired: bool,
    pops: u64,
}

impl InactivityController {
    /// A controller with `global` and no overrides, armed at `0`.
    pub fn new(global: InactivityTimeout) -> Self {
        let mut ctrl = Self {
            global,
            overrides: HashMap::new(),
            last_activity_ms: 0,
            deadline_ms: None,
            fired: false,
            pops: 0,
        };
        ctrl.arm(0);
        ctrl
    }

    /// A controller with `global` + the built-in overrides (AI Chat
    /// pins `Never`).
    pub fn with_builtin_overrides(global: InactivityTimeout) -> Self {
        let mut ctrl = Self::new(global);
        ctrl.overrides = builtin_overrides();
        ctrl.arm(0);
        ctrl
    }

    /// The global timeout.
    pub fn global(&self) -> InactivityTimeout {
        self.global
    }

    /// The per-command overrides.
    pub fn overrides(&self) -> &HashMap<String, InactivityTimeout> {
        &self.overrides
    }

    /// Virtual time of the most recent activity.
    pub fn last_activity_ms(&self) -> u64 {
        self.last_activity_ms
    }

    /// Absolute virtual deadline of the armed timer.
    pub fn deadline_ms(&self) -> Option<u64> {
        self.deadline_ms
    }

    /// How many pops have fired.
    pub fn pops(&self) -> u64 {
        self.pops
    }

    /// Whether the armed period already fired (tick returns `true`
    /// once, then stays `false` until the next activity).
    pub fn has_fired(&self) -> bool {
        self.fired
    }

    /// Effective timeout for `active_command` (`None` = root search,
    /// so the global applies).
    pub fn effective_timeout(&self, active_command: Option<&str>) -> InactivityTimeout {
        match active_command {
            Some(command) => self.overrides.get(command).copied().unwrap_or(self.global),
            None => self.global,
        }
    }

    /// Effective idle duration for `active_command` (`None` = never).
    pub fn effective_duration_ms(&self, active_command: Option<&str>) -> Option<u64> {
        self.effective_timeout(active_command).duration_ms()
    }

    /// Arms the deadline from `now_ms` with the effective duration.
    fn arm(&mut self, now_ms: u64) {
        let duration = self.global.duration_ms();
        self.deadline_ms = duration.map(|d| now_ms.saturating_add(d));
        self.fired = false;
    }

    /// Records activity at `now_ms` (query change, selection move,
    /// window open) and re-arms the global timer. Returns the new
    /// deadline.
    pub fn activity(&mut self, now_ms: u64) -> Option<u64> {
        self.last_activity_ms = now_ms;
        self.arm(now_ms);
        self.deadline_ms
    }

    /// Sets the global timeout and re-arms from the last activity.
    pub fn set_global(&mut self, global: InactivityTimeout) {
        self.global = global;
        self.arm(self.last_activity_ms);
    }

    /// Pins `command` to `timeout` (overrides the global while
    /// `command` is active). Does not re-arm: the running timer keeps
    /// the global deadline until the next activity, but `tick` checks
    /// the effective timeout live, so a `Never` override suppresses a
    /// pop even mid-period.
    pub fn set_override(&mut self, command: impl Into<String>, timeout: InactivityTimeout) {
        self.overrides.insert(command.into(), timeout);
    }

    /// Removes the override for `command` (no-op if absent).
    pub fn clear_override(&mut self, command: &str) -> bool {
        self.overrides.remove(command).is_some()
    }

    /// Virtual milliseconds until the pop for `active_command`
    /// (`None` = never, or already fired/disarmed). A `Never`
    /// override suppresses the pop even mid-period.
    pub fn time_until_pop(&self, now_ms: u64, active_command: Option<&str>) -> Option<u64> {
        let effective = self.effective_timeout(active_command);
        let duration = effective.duration_ms()?;
        // Overrides measure from the last activity so they take effect
        // immediately, even mid-period.
        let deadline = if effective == self.global {
            self.deadline_ms?
        } else {
            self.last_activity_ms.saturating_add(duration)
        };
        if self.fired || now_ms >= deadline {
            return None;
        }
        Some(deadline - now_ms)
    }

    /// Whether the timer should pop at `now_ms` for `active_command`.
    /// Pure: does not advance state (see [`tick`](Self::tick)).
    pub fn should_pop(&self, now_ms: u64, active_command: Option<&str>) -> bool {
        if self.fired {
            return false;
        }
        let effective = self.effective_timeout(active_command);
        let Some(duration) = effective.duration_ms() else {
            return false;
        };
        let deadline = if effective == self.global {
            match self.deadline_ms {
                Some(deadline) => deadline,
                None => return false,
            }
        } else {
            self.last_activity_ms.saturating_add(duration)
        };
        now_ms >= deadline
    }

    /// Ticks at `now_ms`: returns `true` exactly once per inactivity
    /// period when the effective deadline is reached (the caller pops
    /// to root). Further ticks return `false` until the next
    /// [`activity`](Self::activity).
    pub fn tick(&mut self, now_ms: u64, active_command: Option<&str>) -> bool {
        if self.fired {
            return false;
        }
        let effective = self.effective_timeout(active_command);
        if effective.is_never() {
            return false;
        }
        let duration = effective.duration_ms().expect("Never handled above");
        let deadline = if effective == self.global {
            match self.deadline_ms {
                Some(deadline) => deadline,
                None => return false,
            }
        } else {
            self.last_activity_ms.saturating_add(duration)
        };
        if now_ms < deadline {
            return false;
        }
        self.fired = true;
        self.pops = self.pops.saturating_add(1);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use zug_lab::FakeClock;

    #[test]
    fn five_choices_map_to_the_spec_durations() {
        assert_eq!(InactivityTimeout::ALL.len(), 5);
        assert_eq!(InactivityTimeout::Immediately.duration_ms(), Some(0));
        assert_eq!(InactivityTimeout::TenSeconds.duration_ms(), Some(10_000));
        assert_eq!(InactivityTimeout::SixtySeconds.duration_ms(), Some(60_000));
        assert_eq!(InactivityTimeout::FiveMinutes.duration_ms(), Some(300_000));
        assert_eq!(InactivityTimeout::Never.duration_ms(), None);
        assert_eq!(default_timeout(), InactivityTimeout::SixtySeconds);
        assert_eq!(
            InactivityTimeout::default(),
            InactivityTimeout::SixtySeconds
        );

        let labels: Vec<&str> = InactivityTimeout::ALL
            .iter()
            .map(|timeout| timeout.label())
            .collect();
        assert_eq!(labels, vec!["Immediately", "10s", "60s", "5m", "Never"]);
        for timeout in InactivityTimeout::ALL {
            assert_eq!(
                InactivityTimeout::parse(timeout.label().to_ascii_lowercase().as_str())
                    .or_else(|| InactivityTimeout::parse(timeout.id())),
                Some(timeout),
                "{timeout:?}"
            );
        }
        assert_eq!(
            InactivityTimeout::parse("never"),
            Some(InactivityTimeout::Never)
        );
        assert_eq!(InactivityTimeout::parse("junk"), None);
        assert!(InactivityTimeout::Never.is_never());
        assert!(!InactivityTimeout::TenSeconds.is_never());
        assert!(InactivityTimeout::Immediately.is_immediate());
    }

    #[test]
    fn global_timeout_fires_at_the_exact_boundary() {
        let mut ctrl = InactivityController::new(InactivityTimeout::SixtySeconds);
        assert_eq!(ctrl.global(), InactivityTimeout::SixtySeconds);
        assert_eq!(ctrl.deadline_ms(), Some(60_000));
        assert_eq!(ctrl.time_until_pop(0, None), Some(60_000));
        ctrl.activity(1_000);
        assert_eq!(ctrl.deadline_ms(), Some(61_000));
        assert!(!ctrl.should_pop(60_999, None));
        assert!(!ctrl.tick(60_999, None));
        assert!(ctrl.should_pop(61_000, None));
        assert!(ctrl.tick(61_000, None));
        assert_eq!(ctrl.pops(), 1);
        assert!(ctrl.has_fired());
        // Exactly once per period.
        assert!(!ctrl.tick(61_001, None));
        assert!(!ctrl.tick(120_000, None));
        assert_eq!(ctrl.pops(), 1);

        // Activity re-arms.
        ctrl.activity(70_000);
        assert!(!ctrl.has_fired());
        assert!(!ctrl.tick(70_000, None));
        assert!(ctrl.tick(130_000, None));
        assert_eq!(ctrl.pops(), 2);
    }

    #[test]
    fn immediately_and_never_are_the_edges() {
        let mut immediate = InactivityController::new(InactivityTimeout::Immediately);
        immediate.activity(500);
        assert!(immediate.tick(500, None), "immediate pops on the next tick");
        assert_eq!(immediate.pops(), 1);
        assert!(!immediate.tick(500, None), "exactly once");

        let mut never = InactivityController::new(InactivityTimeout::Never);
        never.activity(0);
        assert_eq!(never.deadline_ms(), None);
        assert_eq!(never.time_until_pop(999_999_999, None), None);
        assert!(!never.tick(999_999_999, None));
        assert_eq!(never.pops(), 0);
        assert!(!never.should_pop(999_999_999, None));
    }

    #[test]
    fn ten_seconds_and_five_minutes_fire() {
        let mut ten = InactivityController::new(InactivityTimeout::TenSeconds);
        ten.activity(0);
        assert!(!ten.tick(9_999, None));
        assert!(ten.tick(10_000, None));

        let mut five = InactivityController::new(InactivityTimeout::FiveMinutes);
        five.activity(0);
        assert!(!five.tick(299_999, None));
        assert!(five.tick(300_000, None));
    }

    #[test]
    fn per_command_override_wins_over_the_global() {
        let mut ctrl = InactivityController::new(InactivityTimeout::TenSeconds);
        ctrl.activity(0);
        ctrl.set_override(command_id::QUICK_AI, InactivityTimeout::Never);
        assert_eq!(
            ctrl.effective_timeout(Some(command_id::QUICK_AI)),
            InactivityTimeout::Never
        );
        assert_eq!(ctrl.effective_timeout(None), InactivityTimeout::TenSeconds);
        assert_eq!(
            ctrl.effective_timeout(Some("other-command")),
            InactivityTimeout::TenSeconds
        );
        // AI Chat (opposite direction): a global Never with a pinned
        // 10s override fires only inside that command.
        assert!(
            !ctrl.tick(10_000, Some(command_id::QUICK_AI)),
            "pinned Never suppresses"
        );
        assert_eq!(ctrl.pops(), 0);
        assert!(ctrl.tick(10_000, None), "global still fires at root");
        assert_eq!(ctrl.pops(), 1);

        ctrl.clear_override(command_id::QUICK_AI);
        assert_eq!(
            ctrl.effective_timeout(Some(command_id::QUICK_AI)),
            InactivityTimeout::TenSeconds
        );
        assert!(
            !ctrl.clear_override("absent"),
            "removing a missing pin is a no-op"
        );

        // Built-in overrides pin both AI Chat ids to Never.
        let built = InactivityController::with_builtin_overrides(InactivityTimeout::TenSeconds);
        assert_eq!(
            built.effective_timeout(Some(command_id::QUICK_AI)),
            InactivityTimeout::Never
        );
        assert_eq!(
            built.effective_timeout(Some(command_id::AI_CHAT)),
            InactivityTimeout::Never
        );
        let raw = builtin_overrides();
        assert_eq!(
            raw.get(command_id::QUICK_AI),
            Some(&InactivityTimeout::Never)
        );
    }

    #[test]
    fn set_global_rearms_from_the_last_activity() {
        let mut ctrl = InactivityController::new(InactivityTimeout::SixtySeconds);
        ctrl.activity(1_000);
        ctrl.set_global(InactivityTimeout::TenSeconds);
        assert_eq!(ctrl.global(), InactivityTimeout::TenSeconds);
        assert_eq!(ctrl.deadline_ms(), Some(11_000));
        assert_eq!(ctrl.time_until_pop(1_000, None), Some(10_000));
    }

    #[test]
    fn fake_clock_drives_the_timer_deterministically() {
        let clock = FakeClock::new();
        let mut ctrl = InactivityController::new(InactivityTimeout::TenSeconds);
        ctrl.activity(clock.elapsed_ms());
        clock.advance(Duration::from_millis(9_999));
        assert!(!ctrl.tick(clock.elapsed_ms(), None));
        assert_eq!(ctrl.time_until_pop(clock.elapsed_ms(), None), Some(1));
        clock.advance(Duration::from_millis(1));
        assert_eq!(clock.elapsed_ms(), 10_000);
        assert!(ctrl.tick(clock.elapsed_ms(), None));
        assert_eq!(ctrl.pops(), 1);
        // AI Chat override with the fake clock stays silent.
        let mut ai = InactivityController::with_builtin_overrides(InactivityTimeout::TenSeconds);
        clock.reset();
        ai.activity(clock.elapsed_ms());
        clock.advance(Duration::from_millis(60_000));
        assert!(!ai.tick(clock.elapsed_ms(), Some(command_id::QUICK_AI)));
        assert!(ai.tick(clock.elapsed_ms(), None));
    }
}
