//! WINT-11 — Focus sessions (block apps & sites).
//!
//! Three pieces, all deterministic and OS-free except the enforcement
//! seam:
//!
//! * [`FocusSession`] — the pure state machine: focus periods
//!   separated by breaks (Pomodoro), driven by an injected clock
//!   (milliseconds since an arbitrary epoch; [`zug_lab::FakeClock`] in
//!   lab) so a scenario replays the same seconds every run.
//! * [`BlockPolicy`] — block list / allow list with a per-app
//!   [`BlockAction`]. [`FocusSession::block_verdict`] answers "should
//!   this app be touched right now?" and is `None` during a break, while
//!   paused, after the end, and for Zug itself.
//! * [`enforce_block`] / [`guard_tick`] — the only side effects
//!   (`ShowWindow SW_MINIMIZE`, `SetForegroundWindow`, and
//!   `TerminateProcess` through [`zug_platform::kill_process`]). Every
//!   call asks [`zug_platform::skip_if_dry_run`] first and records the
//!   real execution through [`zug_platform::applied`], per AGENTS.md
//!   §2.4 — lab instances therefore only ever write dry-run lines.
//!
//! Website blocking (the hosts-file half of WINT-11) lives next door in
//! [`crate::hosts_block`]. The foreground signal (`SetWinEventHook`
//! `EVENT_SYSTEM_FOREGROUND`) and process-start watching belong to the
//! host; this crate only consumes the app id
//! ([`zug_platform::focus::foreground_pid`] resolves the pid).

use serde::{Deserialize, Serialize};
use zug_search::{ItemKind, SearchItem};

/// App id of Zug itself: never blocked, or the launcher would hide its
/// own focus pill mid-session.
pub const SELF_APP_ID: &str = "zug";

/// Which half of a Pomodoro cycle a session is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FocusPhase {
    /// Blocking apps/sites; the timer counts down to a break.
    Focus,
    /// Break: nothing is blocked.
    Break,
}

impl FocusPhase {
    /// Stable lowercase form for state dumps and logs.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Focus => "focus",
            Self::Break => "break",
        }
    }
}

/// What the block list means.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlockMode {
    /// Everything runs except the listed apps.
    Block,
    /// Only the listed apps run; everything else is blocked.
    Allow,
}

impl BlockMode {
    /// Stable lowercase form for config files.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::Allow => "allow",
        }
    }

    /// Parses a config string (case-insensitive, defaults to block).
    pub fn parse(text: &str) -> Self {
        match text.trim().to_ascii_lowercase().as_str() {
            "allow" | "allowlist" | "only" => Self::Allow,
            _ => Self::Block,
        }
    }
}

/// What happens to a blocked app's window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlockAction {
    /// `ShowWindow(SW_MINIMIZE)` — cheapest, keeps the app alive.
    Minimize,
    /// Minimise the offender and re-activate the previous window.
    Redirect,
    /// `TerminateProcess` — no save prompt (Raycast's "quit" block).
    Terminate,
}

impl BlockAction {
    /// Stable lowercase form for config files.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minimize => "minimize",
            Self::Redirect => "redirect",
            Self::Terminate => "terminate",
        }
    }

    /// Parses a config string (case-insensitive, defaults to minimise).
    pub fn parse(text: &str) -> Self {
        match text.trim().to_ascii_lowercase().as_str() {
            "redirect" | "refocus" | "focus" => Self::Redirect,
            "terminate" | "kill" | "quit" => Self::Terminate,
            _ => Self::Minimize,
        }
    }
}

/// One blocked (or allowed, in allow mode) app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedApp {
    /// Stable app id, lowercase (`chrome`, `spotify`).
    pub app_id: String,
    /// Display name (`Google Chrome`).
    pub title: String,
    /// What to do with its window while it is blocked.
    pub action: BlockAction,
}

impl BlockedApp {
    /// A blocked app that gets minimised.
    pub fn new(app_id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            app_id: app_id.into().trim().to_ascii_lowercase(),
            title: title.into(),
            action: BlockAction::Minimize,
        }
    }

    /// Builder: the enforcement action.
    pub fn with_action(mut self, action: BlockAction) -> Self {
        self.action = action;
        self
    }
}

/// The block/allow list carried by a focus session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockPolicy {
    /// Block mode or allow mode.
    pub mode: BlockMode,
    /// The listed apps (blocked in block mode, permitted in allow mode).
    pub apps: Vec<BlockedApp>,
    /// Action used in allow mode for every unlisted app.
    pub default_action: BlockAction,
}

impl Default for BlockPolicy {
    fn default() -> Self {
        Self {
            mode: BlockMode::Block,
            apps: Vec::new(),
            default_action: BlockAction::Minimize,
        }
    }
}

impl BlockPolicy {
    /// An empty block-mode policy.
    pub fn new(mode: BlockMode) -> Self {
        Self {
            mode,
            ..Self::default()
        }
    }

    /// Builder: the listed apps.
    pub fn with_apps(mut self, apps: impl IntoIterator<Item = BlockedApp>) -> Self {
        self.apps = apps.into_iter().collect();
        self
    }

    /// Builder: the action for unlisted apps in allow mode.
    pub fn with_default_action(mut self, action: BlockAction) -> Self {
        self.default_action = action;
        self
    }

    /// The configured entry for `app_id` (`None` when unlisted).
    pub fn app(&self, app_id: &str) -> Option<&BlockedApp> {
        let needle = app_id.trim().to_ascii_lowercase();
        self.apps.iter().find(|app| app.app_id == needle)
    }

    /// What to do with `app_id` under this policy, ignoring session
    /// state. `None` means "leave it alone".
    ///
    /// Block mode: listed apps are blocked with their own action.
    /// Allow mode: everything *unlisted* gets [`BlockPolicy::default_action`].
    pub fn verdict(&self, app_id: &str) -> Option<BlockAction> {
        let listed = self.app(app_id);
        match self.mode {
            BlockMode::Block => listed.map(|app| app.action),
            BlockMode::Allow => match listed {
                Some(_) => None,
                None => Some(self.default_action),
            },
        }
    }
}

/// One built-in session length (focus + break), matching Raycast's
/// Pomodoro presets plus a long "deep work" option.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PomodoroPreset {
    /// Stable id (`classic`).
    pub id: &'static str,
    /// Display name (`Classic`).
    pub title: &'static str,
    /// Focus minutes per period.
    pub focus_minutes: u32,
    /// Break minutes between focus periods (`0` = no breaks).
    pub break_minutes: u32,
}

impl PomodoroPreset {
    /// Classic pomodoro.
    pub const CLASSIC: Self = Self {
        id: "classic",
        title: "Classic",
        focus_minutes: 25,
        break_minutes: 5,
    };
    /// The deep-work default in most launchers.
    pub const DEEP: Self = Self {
        id: "deep",
        title: "Deep Work",
        focus_minutes: 50,
        break_minutes: 10,
    };
    /// A short sprint.
    pub const SPRINT: Self = Self {
        id: "sprint",
        title: "Sprint",
        focus_minutes: 15,
        break_minutes: 3,
    };
    /// Long haul, one break in two.
    pub const LONG: Self = Self {
        id: "long",
        title: "Long Haul",
        focus_minutes: 90,
        break_minutes: 20,
    };
    /// Every preset, in menu order.
    pub const ALL: [Self; 4] = [Self::CLASSIC, Self::DEEP, Self::SPRINT, Self::LONG];

    /// Focus period length in milliseconds.
    pub fn focus_ms(self) -> u64 {
        u64::from(self.focus_minutes) * 60_000
    }

    /// Break length in milliseconds (`0` = the session ends after one
    /// focus period instead of cycling).
    pub fn break_ms(self) -> u64 {
        u64::from(self.break_minutes) * 60_000
    }

    /// Looks a preset up by id (`classic`, `deep`, `sprint`, `long`).
    pub fn parse(id: &str) -> Option<Self> {
        let needle = id.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|preset| preset.id == needle || preset.title.to_ascii_lowercase() == needle)
    }

    /// Starts a session from this preset at `now_ms`.
    pub fn start(self, label: impl Into<String>, now_ms: u64) -> FocusSession {
        FocusSession::start(self, label, now_ms)
    }

    /// The preset's launcher row: `Start Focus Session: Classic`.
    pub fn search_item(self) -> SearchItem {
        let mut keywords = vec![
            "focus".to_owned(),
            "pomodoro".to_owned(),
            "deep work".to_owned(),
            format!("{} min", self.focus_minutes),
            format!("{} minutes", self.focus_minutes),
            self.id.to_owned(),
            self.title.to_ascii_lowercase(),
        ];
        if self.break_minutes > 0 {
            keywords.push(format!("{} min break", self.break_minutes));
        }
        SearchItem::new(
            format!("focus-session:start:{}", self.id),
            format!("Start Focus Session: {}", self.title),
            ItemKind::Command,
        )
        .subtitle(format!(
            "{} min focus · {} min break · blocks apps & sites",
            self.focus_minutes, self.break_minutes
        ))
        .keywords(keywords)
    }
}

/// One transition produced by [`FocusSession::tick`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusEvent {
    /// A focus period ran out; the session is now on a break.
    FocusPeriodComplete {
        /// Focus periods finished so far, including this one.
        completed: u32,
    },
    /// A break ran out; the session is back in a focus period.
    BreakComplete {
        /// Focus periods finished so far.
        completed: u32,
    },
    /// The session has no break configured and ran out: it is over.
    SessionComplete {
        /// Focus periods finished (always `1` for a no-break preset).
        completed: u32,
    },
}

/// What a finished session achieved ([`FocusSession::end`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusSummary {
    /// The user's goal text.
    pub label: String,
    /// Planned focus time per period.
    pub planned_focus_ms: u64,
    /// Focus time actually spent, breaks excluded.
    pub focused_ms: u64,
    /// Focus periods finished.
    pub completed_focus_periods: u32,
    /// Whether the timer (not the user) ended the session.
    pub completed: bool,
}

impl FocusSummary {
    /// `focused_ms` as whole minutes, rounded down (`90_000` → `1`).
    pub fn focused_minutes(&self) -> u64 {
        self.focused_ms / 60_000
    }
}

/// The pure focus-session state machine.
///
/// Time only ever enters through the `now_ms` argument (an injected
/// clock), so every transition is reproducible: lab replays the same
/// scenario with [`zug_lab::FakeClock`] and gets the same frames.
#[derive(Clone, Debug)]
pub struct FocusSession {
    label: String,
    preset: PomodoroPreset,
    policy: BlockPolicy,
    phase: FocusPhase,
    /// Milliseconds accrued in the current phase, excluding the running
    /// segment.
    accrued_ms: u64,
    /// Injected-clock instant the current running segment started;
    /// `None` while paused.
    running_since_ms: Option<u64>,
    /// Whole focus periods finished.
    completed_focus_periods: u32,
    /// Focus time from finished focus periods.
    finished_focus_ms: u64,
    /// Instant the session started.
    started_at_ms: u64,
    /// Set by [`FocusSession::end`] and by a self-ending timer.
    ended: bool,
    /// Set when the timer (not the user) ended the session.
    timed_out: bool,
}

impl FocusSession {
    /// Starts `preset` at `now_ms`, running, with an empty block list.
    pub fn start(preset: PomodoroPreset, label: impl Into<String>, now_ms: u64) -> Self {
        Self {
            label: label.into(),
            preset,
            policy: BlockPolicy::default(),
            phase: FocusPhase::Focus,
            accrued_ms: 0,
            running_since_ms: Some(now_ms),
            completed_focus_periods: 0,
            finished_focus_ms: 0,
            started_at_ms: now_ms,
            ended: false,
            timed_out: false,
        }
    }

    /// Builder: the block list this session enforces.
    pub fn with_policy(mut self, policy: BlockPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Builder: build the block list inline.
    pub fn with_apps(mut self, apps: impl IntoIterator<Item = BlockedApp>) -> Self {
        self.policy = self.policy.with_apps(apps);
        self
    }

    /// The user's goal text.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The preset the session was started from.
    pub fn preset(&self) -> PomodoroPreset {
        self.preset
    }

    /// The block/allow list.
    pub fn policy(&self) -> &BlockPolicy {
        &self.policy
    }

    /// Current phase.
    pub fn phase(&self) -> FocusPhase {
        self.phase
    }

    /// Planned focus period length.
    pub fn focus_ms(&self) -> u64 {
        self.preset.focus_ms()
    }

    /// Planned break length (`0` = no breaks).
    pub fn break_ms(&self) -> u64 {
        self.preset.break_ms()
    }

    /// Instant the session started (injected clock).
    pub fn started_at_ms(&self) -> u64 {
        self.started_at_ms
    }

    /// Whether a timer is currently accruing time.
    pub fn is_running(&self) -> bool {
        !self.ended && self.running_since_ms.is_some()
    }

    /// Whether the session is paused.
    pub fn is_paused(&self) -> bool {
        !self.ended && self.running_since_ms.is_none()
    }

    /// Whether the session is over (user-stopped or timed out).
    pub fn is_ended(&self) -> bool {
        self.ended
    }

    /// Whole focus periods finished so far.
    pub fn completed_focus_periods(&self) -> u32 {
        self.completed_focus_periods
    }

    /// Length of the current phase (focus or break).
    pub fn period_duration_ms(&self) -> u64 {
        match self.phase {
            FocusPhase::Focus => self.focus_ms(),
            FocusPhase::Break => self.break_ms(),
        }
    }

    /// Milliseconds accrued in the current phase at `now_ms`.
    pub fn elapsed_ms(&self, now_ms: u64) -> u64 {
        let running = self
            .running_since_ms
            .map_or(0, |since| now_ms.saturating_sub(since));
        self.accrued_ms.saturating_add(running)
    }

    /// Milliseconds left in the current phase at `now_ms` (saturating at
    /// `0`).
    pub fn remaining_ms(&self, now_ms: u64) -> u64 {
        self.period_duration_ms()
            .saturating_sub(self.elapsed_ms(now_ms))
    }

    /// Fraction of the current phase already elapsed, `0.0..=1.0`.
    pub fn progress(&self, now_ms: u64) -> f32 {
        let duration = self.period_duration_ms();
        if duration == 0 {
            return 1.0;
        }
        let ratio = self.elapsed_ms(now_ms) as f32 / duration as f32;
        ratio.clamp(0.0, 1.0)
    }

    /// `mm:ss` remaining in the current phase (`24:59`).
    pub fn remaining_label(&self, now_ms: u64) -> String {
        let total_seconds = self.remaining_ms(now_ms).div_ceil(1_000);
        format!("{:02}:{:02}", total_seconds / 60, total_seconds % 60)
    }

    /// Total focus time at `now_ms`, breaks excluded.
    pub fn focused_ms(&self, now_ms: u64) -> u64 {
        let current = match self.phase {
            FocusPhase::Focus => self.elapsed_ms(now_ms),
            FocusPhase::Break => 0,
        };
        self.finished_focus_ms.saturating_add(current)
    }

    /// One-line pill text: `Focus · 24:59 left · Classic` (or `Break ·
    /// 04:59 left`).
    pub fn status_line(&self, now_ms: u64) -> String {
        let phase = match self.phase {
            FocusPhase::Focus => "Focus",
            FocusPhase::Break => "Break",
        };
        format!(
            "{phase} · {} left · {}",
            self.remaining_label(now_ms),
            self.preset.title
        )
    }

    /// Pauses the session; the running segment is banked.
    pub fn pause(&mut self, now_ms: u64) {
        if self.ended {
            return;
        }
        if let Some(since) = self.running_since_ms.take() {
            self.accrued_ms = self.accrued_ms.saturating_add(now_ms.saturating_sub(since));
        }
    }

    /// Resumes a paused session.
    pub fn resume(&mut self, now_ms: u64) {
        if self.ended || self.running_since_ms.is_some() {
            return;
        }
        self.running_since_ms = Some(now_ms);
    }

    /// What to do with `app_id` right now.
    ///
    /// `None` during a break (Raycast never blocks on a break), while
    /// paused, after the end, for an empty id, and always for
    /// [`SELF_APP_ID`].
    pub fn block_verdict(&self, app_id: &str) -> Option<BlockAction> {
        if !self.is_running() || self.phase != FocusPhase::Focus {
            return None;
        }
        let app_id = app_id.trim();
        if app_id.is_empty() || app_id.eq_ignore_ascii_case(SELF_APP_ID) {
            return None;
        }
        self.policy.verdict(app_id)
    }

    /// Advances the injected clock to `now_ms`, returning every phase
    /// transition that became due (usually empty).
    ///
    /// At most one period boundary is crossed per call: a tick that
    /// arrives late starts the next period at the tick instant rather
    /// than replaying every skipped boundary. Paused and ended sessions
    /// produce nothing.
    pub fn tick(&mut self, now_ms: u64) -> Vec<FocusEvent> {
        if !self.is_running() {
            return Vec::new();
        }
        let duration = self.period_duration_ms();
        if duration == 0 || self.elapsed_ms(now_ms) < duration {
            return Vec::new();
        }
        // Bank the completed period and restart the cycle at `now_ms`.
        self.accrued_ms = 0;
        self.running_since_ms = Some(now_ms);
        match self.phase {
            FocusPhase::Focus => {
                self.completed_focus_periods = self.completed_focus_periods.saturating_add(1);
                self.finished_focus_ms = self.finished_focus_ms.saturating_add(duration);
                if self.break_ms() == 0 {
                    self.ended = true;
                    self.timed_out = true;
                    self.running_since_ms = None;
                    vec![FocusEvent::SessionComplete {
                        completed: self.completed_focus_periods,
                    }]
                } else {
                    self.phase = FocusPhase::Break;
                    vec![FocusEvent::FocusPeriodComplete {
                        completed: self.completed_focus_periods,
                    }]
                }
            }
            FocusPhase::Break => {
                self.phase = FocusPhase::Focus;
                vec![FocusEvent::BreakComplete {
                    completed: self.completed_focus_periods,
                }]
            }
        }
    }

    /// Ends the session at `now_ms` and returns what it achieved.
    pub fn end(&mut self, now_ms: u64) -> FocusSummary {
        if !self.ended {
            let elapsed = self.elapsed_ms(now_ms);
            if self.phase == FocusPhase::Focus {
                self.finished_focus_ms = self.finished_focus_ms.saturating_add(elapsed);
            }
            self.accrued_ms = 0;
            self.running_since_ms = None;
            self.ended = true;
        }
        FocusSummary {
            label: self.label.clone(),
            planned_focus_ms: self.focus_ms(),
            focused_ms: self.finished_focus_ms,
            completed_focus_periods: self.completed_focus_periods,
            completed: self.timed_out,
        }
    }
}

/// Enforces `action` on one blocked app's window.
///
/// Dry-run: records the exact intent and returns `Ok(action)` without
/// touching the OS. Real runs record through [`zug_platform::applied`].
/// `previous_hwnd` is the window to re-activate for
/// [`BlockAction::Redirect`] (`0` means "no target", which degrades to a
/// plain minimise).
pub fn enforce_block(
    app_id: &str,
    pid: u32,
    hwnd: isize,
    previous_hwnd: isize,
    action: BlockAction,
) -> std::io::Result<BlockAction> {
    match action {
        BlockAction::Minimize | BlockAction::Redirect => {
            let detail = format!("hwnd=0x{hwnd:X} cmd=SW_MINIMIZE app={app_id:?} pid={pid}");
            if !zug_platform::skip_if_dry_run("ShowWindow", detail.clone()) {
                #[cfg(windows)]
                {
                    use windows::Win32::{
                        Foundation::HWND,
                        UI::WindowsAndMessaging::{ShowWindow, SW_MINIMIZE},
                    };
                    // SAFETY: Win32 tolerates a stale HWND (it returns a
                    // BOOL and leaves the window alone).
                    unsafe {
                        let _ = ShowWindow(HWND(hwnd as *mut _), SW_MINIMIZE);
                    }
                    zug_platform::applied().record("ShowWindow", detail);
                }
                #[cfg(not(windows))]
                {
                    return Err(unsupported());
                }
            }
            if action == BlockAction::Redirect {
                return redirect_focus(app_id, hwnd, previous_hwnd);
            }
            Ok(action)
        }
        BlockAction::Terminate => {
            zug_platform::kill_process(pid, 0)?;
            Ok(action)
        }
    }
}

/// Re-activates `target_hwnd` after `blocked_hwnd` was minimised.
///
/// Dry-run: records `SetForegroundWindow` and returns `Ok`.
fn redirect_focus(
    app_id: &str,
    blocked_hwnd: isize,
    target_hwnd: isize,
) -> std::io::Result<BlockAction> {
    let detail =
        format!("target_hwnd=0x{target_hwnd:X} blocked_hwnd=0x{blocked_hwnd:X} app={app_id:?}");
    if !zug_platform::skip_if_dry_run("SetForegroundWindow", detail.clone()) {
        #[cfg(windows)]
        {
            use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::SetForegroundWindow};
            if target_hwnd != 0 {
                // SAFETY: Win32 validates the handle; a stale one returns
                // FALSE and is reported through the applied log below.
                unsafe {
                    let _ = SetForegroundWindow(HWND(target_hwnd as *mut _));
                }
                zug_platform::applied().record("SetForegroundWindow", detail);
            }
        }
        #[cfg(not(windows))]
        {
            return Err(unsupported());
        }
    }
    Ok(BlockAction::Redirect)
}

#[cfg(not(windows))]
fn unsupported() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Unsupported, "Windows only")
}

/// One enforcement decision, for logs and lab assertions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockEnforcement {
    /// The app that was touched.
    pub app_id: String,
    /// Process id (used by `TerminateProcess`).
    pub pid: u32,
    /// Top window handle that was minimised.
    pub hwnd: isize,
    /// What was asked of it.
    pub action: BlockAction,
}

/// Applies one guard step: if `session` says `app_id` must be blocked,
/// enforce its action and report it.
///
/// This is the seam the host calls from its foreground/process-start
/// watcher (`SetWinEventHook` `EVENT_SYSTEM_FOREGROUND` /
/// `Win32_ProcessStartTrace`). It never blocks Zug itself and never
/// touches an app during a break — see
/// [`FocusSession::block_verdict`].
pub fn guard_tick(
    session: &FocusSession,
    app_id: &str,
    pid: u32,
    hwnd: isize,
    previous_hwnd: isize,
) -> Option<BlockEnforcement> {
    let action = session.block_verdict(app_id)?;
    enforce_block(app_id, pid, hwnd, previous_hwnd, action).ok()?;
    Some(BlockEnforcement {
        app_id: app_id.trim().to_ascii_lowercase(),
        pid,
        hwnd,
        action,
    })
}

/// `Start Focus Session` — the primary command (opens the preset
/// picker, so it carries every preset's keywords).
pub fn start_command() -> SearchItem {
    let mut keywords = vec![
        "focus".to_owned(),
        "focus session".to_owned(),
        "pomodoro".to_owned(),
        "deep work".to_owned(),
        "block apps".to_owned(),
        "block websites".to_owned(),
        "distraction free".to_owned(),
    ];
    for preset in PomodoroPreset::ALL {
        keywords.push(preset.id.to_owned());
        keywords.push(preset.title.to_ascii_lowercase());
    }
    SearchItem::new(
        "focus-session:start".to_owned(),
        "Start Focus Session".to_owned(),
        ItemKind::Command,
    )
    .subtitle("Block apps & sites for a set time")
    .keywords(keywords)
}

/// `End Focus Session` — stops the running session and restores the
/// hosts file.
pub fn end_command() -> SearchItem {
    SearchItem::new(
        "focus-session:end".to_owned(),
        "End Focus Session".to_owned(),
        ItemKind::Command,
    )
    .subtitle("Stop blocking and clear the focus block")
    .keywords(
        [
            "focus",
            "focus session",
            "end",
            "stop",
            "stop focus",
            "quit focus",
            "unblock",
            "unblock websites",
            "pomodoro",
        ]
        .map(str::to_owned),
    )
}

/// Pauses the running focus timer (break-agnostic).
pub fn pause_command() -> SearchItem {
    SearchItem::new(
        "focus-session:pause".to_owned(),
        "Pause Focus Session".to_owned(),
        ItemKind::Command,
    )
    .subtitle("Keep the block list, stop the timer")
    .keywords(["focus", "pause", "resume", "timer", "pomodoro"].map(str::to_owned))
}

/// Every focus-session command: start, the presets, pause, end.
pub fn commands() -> Vec<SearchItem> {
    let mut items = Vec::with_capacity(PomodoroPreset::ALL.len() + 3);
    items.push(start_command());
    for preset in PomodoroPreset::ALL {
        items.push(preset.search_item());
    }
    items.push(pause_command());
    items.push(end_command());
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    fn focused_session() -> FocusSession {
        PomodoroPreset::CLASSIC
            .start("Ship WINT-11", 1_000)
            .with_apps([
                BlockedApp::new("chrome", "Google Chrome").with_action(BlockAction::Redirect),
                BlockedApp::new("spotify", "Spotify"),
            ])
    }

    #[test]
    fn timer_counts_down_across_pause_and_resume() {
        let mut session = focused_session();
        assert!(session.is_running());
        assert_eq!(session.period_duration_ms(), 1_500_000);
        assert_eq!(session.elapsed_ms(1_000), 0);
        assert_eq!(session.remaining_ms(1_000), 1_500_000);
        assert_eq!(session.remaining_label(61_000), "24:00");
        assert_eq!(session.progress(61_000), 0.04);

        session.pause(61_000);
        assert!(session.is_paused());
        // Paused time never accrues.
        assert_eq!(session.remaining_ms(10_000_000), 1_440_000);
        session.resume(10_000_000);
        assert_eq!(session.remaining_ms(10_060_000), 1_380_000);
        assert_eq!(session.preset(), PomodoroPreset::CLASSIC);
        assert_eq!(session.label(), "Ship WINT-11");
    }

    #[test]
    fn focus_period_transitions_into_breaks_and_back() {
        let mut session = focused_session();
        assert!(session.tick(1_000).is_empty());
        assert_eq!(
            session.tick(1_000 + 1_500_000),
            [FocusEvent::FocusPeriodComplete { completed: 1 }]
        );
        assert_eq!(session.phase(), FocusPhase::Break);
        assert_eq!(session.completed_focus_periods(), 1);
        assert_eq!(session.period_duration_ms(), 300_000);
        // Break back into the next focus period.
        assert_eq!(
            session.tick(1_000 + 1_500_000 + 300_000),
            [FocusEvent::BreakComplete { completed: 1 }]
        );
        assert_eq!(session.phase(), FocusPhase::Focus);
        assert_eq!(session.remaining_ms(1_000 + 1_800_000), 1_500_000);
        assert_eq!(session.focused_ms(1_000 + 1_500_000), 1_500_000);
    }

    #[test]
    fn block_verdict_is_only_active_during_a_running_focus_period() {
        let mut session = focused_session();
        assert_eq!(session.block_verdict("chrome"), Some(BlockAction::Redirect));
        assert_eq!(session.block_verdict("Chrome"), Some(BlockAction::Redirect));
        assert_eq!(
            session.block_verdict("spotify"),
            Some(BlockAction::Minimize)
        );
        assert_eq!(session.block_verdict("arc"), None);
        // Zug itself and empty ids are never blocked.
        assert_eq!(session.block_verdict("zug"), None);
        assert_eq!(session.block_verdict("  "), None);
        // Paused, break, and ended sessions leave every app alone.
        session.pause(2_000);
        assert_eq!(session.block_verdict("chrome"), None);
        session.resume(2_000);
        session.tick(1_000 + 1_500_000);
        assert_eq!(session.phase(), FocusPhase::Break);
        assert_eq!(session.block_verdict("chrome"), None);
        session.end(1_000 + 1_500_100);
        assert_eq!(session.block_verdict("chrome"), None);
    }

    #[test]
    fn allow_mode_blocks_everything_unlisted() {
        let policy = BlockPolicy::new(BlockMode::Allow)
            .with_apps([
                BlockedApp::new("arc", "Arc"),
                BlockedApp::new("code", "Visual Studio Code"),
            ])
            .with_default_action(BlockAction::Terminate);
        let session = PomodoroPreset::SPRINT.start("Write", 0).with_policy(policy);
        assert_eq!(session.block_verdict("arc"), None);
        assert_eq!(session.block_verdict("CODE"), None);
        assert_eq!(session.block_verdict("steam"), Some(BlockAction::Terminate));
        assert_eq!(BlockMode::parse("Allow"), BlockMode::Allow);
        assert_eq!(BlockMode::parse("nonsense"), BlockMode::Block);
    }

    #[test]
    fn no_break_preset_times_out_and_summary_reports_focus_time() {
        let mut session = PomodoroPreset {
            id: "sprint",
            title: "Sprint",
            focus_minutes: 15,
            break_minutes: 0,
        }
        .start("Finish tests", 0);
        assert_eq!(
            session.tick(15 * 60_000),
            [FocusEvent::SessionComplete { completed: 1 }]
        );
        assert!(session.is_ended());
        assert!(!session.is_running());
        assert!(session.tick(20 * 60_000).is_empty());
        let summary = session.end(20 * 60_000);
        assert!(summary.completed);
        assert_eq!(summary.planned_focus_ms, 900_000);
        assert_eq!(summary.focused_ms, 900_000);
        assert_eq!(summary.focused_minutes(), 15);
        assert_eq!(summary.completed_focus_periods, 1);
        assert_eq!(summary.label, "Finish tests");
    }

    #[test]
    fn manual_end_summary_is_not_a_completion() {
        let mut session = focused_session();
        let summary = session.end(1_000 + 60_000);
        assert!(!summary.completed);
        assert_eq!(summary.focused_ms, 60_000);
        assert_eq!(summary.completed_focus_periods, 0);
        // Ending twice is idempotent and never double-counts.
        assert_eq!(session.end(1_000 + 120_000).focused_ms, 60_000);
    }

    #[test]
    fn presets_parse_and_status_line_reads_like_a_pill() {
        assert_eq!(PomodoroPreset::parse("DEEP"), Some(PomodoroPreset::DEEP));
        assert_eq!(
            PomodoroPreset::parse("long haul"),
            Some(PomodoroPreset::LONG)
        );
        assert_eq!(PomodoroPreset::parse("nope"), None);
        assert_eq!(PomodoroPreset::CLASSIC.break_ms(), 300_000);
        assert_eq!(PomodoroPreset::LONG.focus_ms(), 5_400_000);
        let session = PomodoroPreset::CLASSIC.start("Write", 0);
        assert_eq!(session.status_line(60_000), "Focus · 24:00 left · Classic");
        assert_eq!(BlockAction::parse("kill"), BlockAction::Terminate);
        assert_eq!(BlockAction::parse("what"), BlockAction::Minimize);
        assert_eq!(BlockAction::Redirect.as_str(), "redirect");
        assert_eq!(FocusPhase::Focus.as_str(), "focus");
    }

    #[test]
    fn commands_are_verb_object_rows_with_synonyms() {
        let items = commands();
        assert_eq!(items.len(), PomodoroPreset::ALL.len() + 3);
        assert_eq!(items[0].title, "Start Focus Session");
        assert_eq!(items[0].kind, ItemKind::Command);
        assert!(items.iter().all(|item| item.kind == ItemKind::Command));
        assert_eq!(items[1].title, "Start Focus Session: Classic");
        assert!(items[1].subtitle.contains("25 min focus"));
        assert_eq!(items[items.len() - 1].title, "End Focus Session");
        assert!(items.iter().any(|item| item.title == "Pause Focus Session"));
        assert!(items[0].keywords.iter().any(|kw| kw == "pomodoro"));
        assert!(items[items.len() - 1]
            .keywords
            .iter()
            .any(|kw| kw == "unblock"));
    }

    #[test]
    fn enforcement_is_dry_run_gated_and_never_touches_the_os() {
        let _guard = crate::run::RUN_SWITCH
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        zug_platform::log().clear();
        zug_platform::applied().take();
        zug_platform::set_lab_mode(true);

        let session = focused_session();
        let redirect =
            guard_tick(&session, "chrome", 4_242, 0x10, 0x20).expect("chrome is blocked");
        assert_eq!(redirect.action, BlockAction::Redirect);
        let terminate = guard_tick(&session, "spotify", 4_243, 0x30, 0);
        assert_eq!(
            terminate.map(|outcome| outcome.action),
            Some(BlockAction::Minimize)
        );
        // A permitted app and Zug itself produce no side effects at all.
        assert!(guard_tick(&session, "arc", 4_244, 0x40, 0).is_none());
        assert!(guard_tick(&session, SELF_APP_ID, 1, 0x1, 0).is_none());

        let apis: Vec<String> = zug_platform::log()
            .entries()
            .into_iter()
            .map(|entry| entry.api)
            .collect();
        assert_eq!(
            apis,
            ["ShowWindow", "SetForegroundWindow", "ShowWindow"],
            "{apis:?}"
        );
        assert!(zug_platform::applied().is_empty());

        // Terminal action routes through the platform's TerminateProcess gate.
        let killer = PomodoroPreset::SPRINT
            .start("Kill", 0)
            .with_policy(BlockPolicy::new(BlockMode::Block).with_apps([
                BlockedApp::new("steam", "Steam").with_action(BlockAction::Terminate),
            ]));
        let outcome = guard_tick(&killer, "steam", 99, 0x50, 0).expect("steam is blocked");
        assert_eq!(outcome.action, BlockAction::Terminate);
        let apis: Vec<String> = zug_platform::log()
            .entries()
            .into_iter()
            .map(|entry| entry.api)
            .collect();
        assert_eq!(
            apis.last().map(String::as_str),
            Some("OpenProcess"),
            "{apis:?}"
        );

        zug_platform::log().clear();
        zug_platform::applied().take();
        zug_platform::set_lab_mode(false);
    }
}
