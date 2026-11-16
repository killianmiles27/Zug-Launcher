//! Extension events/hooks (EXT-05).
//!
//! Subscriptions for clipboard change, foreground-app change,
//! file-scope change, cron schedule, hotkey, and `zug://ext/…`
//! deeplinks, routed by the [`EventBus`] dispatcher.
//!
//! Cron expressions are parsed and validated by [`cron::Schedule`]
//! (ordinal sets come from its [`TimeUnitSpec`](cron::TimeUnitSpec));
//! next-fire times are computed against those ordinals with pure
//! integer civil-date math, so scheduling never needs wall-clock time.
//! [`zug_lab::FakeClock`] maps an `elapsed_ms` offset onto an epoch
//! base for deterministic tests. `chrono` is deliberately not named:
//! it is not a direct dependency of this crate (`crates/zug-ext` has
//! no `chrono` in its `Cargo.toml`), and the `TimeUnitSpec` seam
//! covers everything the trigger needs.

use std::fmt;
use std::str::FromStr;

use cron::{Schedule, TimeUnitSpec};
use serde::{Deserialize, Serialize};
use zug_lab::FakeClock;

/// Kinds of events an extension can subscribe to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// Clipboard content changed.
    Clipboard,
    /// Foreground application changed.
    ForegroundApp,
    /// Watched file scope changed.
    FileScope,
    /// A cron schedule fired.
    Cron,
    /// A hotkey was pressed.
    Hotkey,
    /// A `zug://ext/…` deeplink was invoked.
    DeepLink,
}

/// An occurrence fed to the [`EventBus`] dispatcher.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExtensionEvent {
    /// Clipboard content changed (`text` is the new content summary).
    ClipboardChanged {
        /// New clipboard text (or a short summary of it).
        text: String,
    },
    /// Foreground application changed (`exe` is the new front process).
    ForegroundAppChanged {
        /// Executable of the new foreground app.
        exe: String,
    },
    /// Watched file scope changed.
    FileScopeChanged {
        /// Changed path.
        path: String,
    },
    /// A cron schedule fired.
    CronDue {
        /// Trigger id.
        id: String,
        /// Trigger expression.
        expression: String,
    },
    /// A hotkey was pressed.
    HotkeyPressed {
        /// Pressed combo (`ctrl+shift+k`).
        combo: HotkeyCombo,
    },
    /// A `zug://ext/…` deeplink was invoked.
    DeepLink {
        /// Full deeplink URL.
        url: String,
    },
}

impl ExtensionEvent {
    /// The subscription kind this event fans out to.
    pub fn kind(&self) -> EventKind {
        match self {
            Self::ClipboardChanged { .. } => EventKind::Clipboard,
            Self::ForegroundAppChanged { .. } => EventKind::ForegroundApp,
            Self::FileScopeChanged { .. } => EventKind::FileScope,
            Self::CronDue { .. } => EventKind::Cron,
            Self::HotkeyPressed { .. } => EventKind::Hotkey,
            Self::DeepLink { .. } => EventKind::DeepLink,
        }
    }
}

/// One subscription: `extension_id` receives events of `kinds`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subscription {
    /// Unique subscription id.
    pub id: String,
    /// Owning extension id.
    pub extension_id: String,
    /// Event kinds to receive.
    pub kinds: Vec<EventKind>,
}

/// The dispatcher: subscription registry + fan-out. Feeds come from
/// the host (clipboard watcher, foreground watcher, file watcher,
/// [`CronTrigger`], hotkey handler, deeplink handler); delivery is
/// pure fan-out with no I/O.
#[derive(Clone, Debug, Default)]
pub struct EventBus {
    subscriptions: Vec<Subscription>,
}

impl EventBus {
    /// Empty bus.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a subscription (replaces any with the same `id`).
    pub fn subscribe(&mut self, subscription: Subscription) {
        if let Some(existing) = self
            .subscriptions
            .iter_mut()
            .find(|existing| existing.id == subscription.id)
        {
            *existing = subscription;
            return;
        }
        self.subscriptions.push(subscription);
    }

    /// Removes a subscription by id; returns whether one was present.
    pub fn unsubscribe(&mut self, id: &str) -> bool {
        let before = self.subscriptions.len();
        self.subscriptions.retain(|sub| sub.id != id);
        self.subscriptions.len() != before
    }

    /// Subscription ids that want `event`, in registration order.
    pub fn dispatch(&self, event: &ExtensionEvent) -> Vec<String> {
        let kind = event.kind();
        self.subscriptions
            .iter()
            .filter(|sub| sub.kinds.contains(&kind))
            .map(|sub| sub.id.clone())
            .collect()
    }

    /// Owning extension ids that want `event`, deduped in first-seen order.
    pub fn extensions_for(&self, event: &ExtensionEvent) -> Vec<String> {
        let kind = event.kind();
        let mut seen = Vec::new();
        for sub in &self.subscriptions {
            if sub.kinds.contains(&kind) && !seen.iter().any(|id| id == &sub.extension_id) {
                seen.push(sub.extension_id.clone());
            }
        }
        seen
    }

    /// Number of live subscriptions.
    pub fn len(&self) -> usize {
        self.subscriptions.len()
    }

    /// Whether the bus has no subscriptions.
    pub fn is_empty(&self) -> bool {
        self.subscriptions.is_empty()
    }
}

/// A keyboard combo (`ctrl+shift+k`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyCombo {
    /// Modifiers, lowercase, sorted (`ctrl`, `shift`).
    pub modifiers: Vec<String>,
    /// Main key, lowercase (`k`, `space`).
    pub key: String,
}

impl fmt::Display for HotkeyCombo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts: Vec<&str> = self.modifiers.iter().map(String::as_str).collect();
        parts.push(&self.key);
        f.write_str(&parts.join("+"))
    }
}

/// Parses `ctrl+shift+k` (case/space tolerant). The last `+`-separated
/// token is the key; everything before it must be a known modifier
/// (`ctrl`, `alt`, `shift`, `win`/`super`). Empty or dangling (`ctrl+`)
/// input is rejected.
pub fn parse_hotkey(text: &str) -> Result<HotkeyCombo, String> {
    let mut parts: Vec<String> = text
        .split('+')
        .map(|part| part.trim().to_ascii_lowercase())
        .filter(|part| !part.is_empty())
        .collect();
    if parts.is_empty() {
        return Err("empty hotkey".to_owned());
    }
    let key = parts.pop().expect("parts is non-empty");
    if key == "ctrl" || key == "alt" || key == "shift" || key == "win" || key == "super" {
        return Err(format!("hotkey {text:?} has no main key"));
    }
    let mut modifiers = Vec::new();
    for part in parts {
        let normalized = if part == "super" {
            "win".to_owned()
        } else {
            part
        };
        match normalized.as_str() {
            "ctrl" | "alt" | "shift" | "win" => {
                if !modifiers.contains(&normalized) {
                    modifiers.push(normalized);
                }
            }
            other => return Err(format!("unknown hotkey modifier {other:?}")),
        }
    }
    modifiers.sort();
    Ok(HotkeyCombo { modifiers, key })
}

/// A parsed `zug://ext/<extension>/<action>[?query]` deeplink.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeepLinkTarget {
    /// Extension id.
    pub extension_id: String,
    /// Action id.
    pub action: String,
    /// Raw query string (without `?`), empty when absent.
    pub query: String,
}

/// Parses a `zug://ext/<extension>/<action>[?query]` deeplink. Rejects
/// other schemes, missing/empty segments, and whitespace — a deeplink
/// the user can type by hand must be unambiguous.
pub fn parse_deeplink(url: &str) -> Result<DeepLinkTarget, String> {
    let url = url.trim();
    let rest = url
        .strip_prefix("zug://ext/")
        .ok_or_else(|| format!("deeplink {url:?} must start with zug://ext/"))?;
    if rest.chars().any(char::is_whitespace) {
        return Err(format!("deeplink {url:?} must not contain whitespace"));
    }
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, query.to_owned()),
        None => (rest, String::new()),
    };
    let segments: Vec<&str> = path.split('/').collect();
    if segments.len() != 2 || segments.iter().any(|segment| segment.is_empty()) {
        return Err(format!(
            "deeplink {url:?} must look like zug://ext/<extension>/<action>"
        ));
    }
    Ok(DeepLinkTarget {
        extension_id: segments[0].to_owned(),
        action: segments[1].to_owned(),
        query,
    })
}

/// Outcome of [`CronTrigger::poll`]: either nothing fired in the
/// elapsed window or the fire times that did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TriggerOutcome {
    /// No scheduled second in the window.
    Idle,
    /// Scheduled fire times (ascending, at most the poll cap).
    Fired(Vec<i64>),
}

/// A cron schedule with a [`FakeClock`] epoch base. The trigger owns a
/// validated [`Schedule`]; everything else is integer epoch math.
#[derive(Clone, Debug)]
pub struct CronTrigger {
    /// Trigger id (also used in [`ExtensionEvent::CronDue`]).
    pub id: String,
    /// Source expression (7 fields: sec min hour dom month dow year).
    pub expression: String,
    schedule: Schedule,
    /// Epoch second that maps to `FakeClock` elapsed `0 ms`.
    pub base_epoch_secs: i64,
}

impl CronTrigger {
    /// Parses `expression` with [`Schedule::from_str`] and anchors it at
    /// `base_epoch_secs`.
    pub fn parse(id: &str, expression: &str, base_epoch_secs: i64) -> Result<Self, String> {
        let schedule = Schedule::from_str(expression.trim())
            .map_err(|err| format!("invalid cron expression {expression:?}: {err}"))?;
        Ok(Self {
            id: id.to_owned(),
            expression: expression.trim().to_owned(),
            schedule,
            base_epoch_secs,
        })
    }

    /// Ordinal sets owned by the parsed schedule (seconds..years).
    fn ordinals(&self) -> ScheduleOrdinals {
        ScheduleOrdinals {
            years: self.schedule.years().iter().collect(),
            months: self.schedule.months().iter().collect(),
            days: self.schedule.days_of_month().iter().collect(),
            weekdays: self.schedule.days_of_week().iter().collect(),
            hours: self.schedule.hours().iter().collect(),
            minutes: self.schedule.minutes().iter().collect(),
            seconds: self.schedule.seconds().iter().collect(),
        }
    }

    /// Next scheduled epoch second strictly after `epoch_secs`, if any.
    pub fn next_fire_after(&self, epoch_secs: i64) -> Option<i64> {
        let ordinals = self.ordinals();
        if ordinals.seconds.is_empty()
            || ordinals.minutes.is_empty()
            || ordinals.hours.is_empty()
            || ordinals.days.is_empty()
            || ordinals.months.is_empty()
            || ordinals.years.is_empty()
            || ordinals.weekdays.is_empty()
        {
            return None;
        }
        let (after_year, after_month, after_day, _, _, _, _) = epoch_to_parts(epoch_secs);
        for year in &ordinals.years {
            let year = i64::from(*year);
            if year < after_year {
                continue;
            }
            for month in &ordinals.months {
                let month = *month;
                if year == after_year && month < after_month {
                    continue;
                }
                for day in &ordinals.days {
                    let day = *day;
                    if year == after_year && month == after_month && day < after_day {
                        continue;
                    }
                    if day > days_in_month(year, month) {
                        continue;
                    }
                    let weekday = weekday_ordinal(year, month, day);
                    if !ordinals.weekdays.contains(&weekday) {
                        continue;
                    }
                    for hour in &ordinals.hours {
                        for minute in &ordinals.minutes {
                            for second in &ordinals.seconds {
                                let candidate =
                                    parts_to_epoch(year, month, day, *hour, *minute, *second);
                                if candidate > epoch_secs {
                                    return Some(candidate);
                                }
                            }
                        }
                    }
                }
            }
        }
        None
    }

    /// Whether `epoch_secs` is a scheduled fire time.
    pub fn matches(&self, epoch_secs: i64) -> bool {
        let (year, month, day, weekday, hour, minute, second) = epoch_to_parts(epoch_secs);
        self.schedule.years().includes(year as u32)
            && self.schedule.months().includes(month)
            && self.schedule.days_of_month().includes(day)
            && self.schedule.days_of_week().includes(weekday)
            && self.schedule.hours().includes(hour)
            && self.schedule.minutes().includes(minute)
            && self.schedule.seconds().includes(second)
    }

    /// All fire times in `(last_epoch_secs, now_epoch_secs]`, ascending,
    /// capped at `cap` entries (protects against a `* * * * * * *`
    /// trigger over a long window).
    pub fn fire_times_between(
        &self,
        last_epoch_secs: i64,
        now_epoch_secs: i64,
        cap: usize,
    ) -> Vec<i64> {
        let mut fires = Vec::new();
        let mut cursor = last_epoch_secs;
        while fires.len() < cap {
            match self.next_fire_after(cursor) {
                Some(fire) if fire <= now_epoch_secs => {
                    fires.push(fire);
                    cursor = fire;
                }
                _ => break,
            }
        }
        fires
    }

    /// Polls the window between two epochs (usually
    /// [`fake_now_epoch`] readings): fires when a scheduled second
    /// falls inside `(last, now]`.
    pub fn poll(&self, last_epoch_secs: i64, now_epoch_secs: i64) -> TriggerOutcome {
        let fires = self.fire_times_between(last_epoch_secs, now_epoch_secs, 100);
        if fires.is_empty() {
            TriggerOutcome::Idle
        } else {
            TriggerOutcome::Fired(fires)
        }
    }

    /// Builds the dispatcher event for a fire.
    pub fn event(&self) -> ExtensionEvent {
        ExtensionEvent::CronDue {
            id: self.id.clone(),
            expression: self.expression.clone(),
        }
    }
}

/// Maps a [`FakeClock`] reading onto an epoch second given the
/// trigger's [`CronTrigger::base_epoch_secs`].
pub fn fake_now_epoch(clock: &FakeClock, base_epoch_secs: i64) -> i64 {
    base_epoch_secs + (clock.elapsed_ms() / 1000) as i64
}

struct ScheduleOrdinals {
    years: Vec<u32>,
    months: Vec<u32>,
    days: Vec<u32>,
    weekdays: Vec<u32>,
    hours: Vec<u32>,
    minutes: Vec<u32>,
    seconds: Vec<u32>,
}

const SECONDS_PER_DAY: i64 = 86_400;

/// Days from 1970-01-01 to `year-month-day` (proleptic Gregorian,
/// Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = ((month + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`]: `(year, month, day)`.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { y + 1 } else { y }, month, day)
}

/// Length of `month` in `year` (proleptic Gregorian leap rule).
fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 30,
    }
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Cron weekday ordinal for a civil date: `1` = Sunday .. `7` = Saturday
/// (matches `chrono::Weekday::number_from_sunday`, which is what
/// `cron` checks against).
fn weekday_ordinal(year: i64, month: u32, day: u32) -> u32 {
    // 1970-01-01 (days == 0) was a Thursday; (days + 4) % 7 gives
    // 0=Sunday, …, 4=Thursday — matching cron's 1-based ordinals.
    let days = days_from_civil(year, month, day);
    let zero_based = ((days + 4) % 7 + 7) % 7;
    (zero_based + 1) as u32
}

/// `epoch_secs` → `(year, month, day, weekday_ordinal, hour, minute, second)`.
fn epoch_to_parts(epoch_secs: i64) -> (i64, u32, u32, u32, u32, u32, u32) {
    let days = epoch_secs.div_euclid(SECONDS_PER_DAY);
    let secs = epoch_secs.rem_euclid(SECONDS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    let weekday = weekday_ordinal(year, month, day);
    let hour = (secs / 3600) as u32;
    let minute = ((secs % 3600) / 60) as u32;
    let second = (secs % 60) as u32;
    (year, month, day, weekday, hour, minute, second)
}

/// `(year, month, day, hour, minute, second)` → epoch seconds.
fn parts_to_epoch(year: i64, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> i64 {
    days_from_civil(year, month, day) * SECONDS_PER_DAY
        + i64::from(hour) * 3600
        + i64::from(minute) * 60
        + i64::from(second)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// 2025-01-06 09:00:00 UTC (a Monday).
    const MONDAY_9AM: i64 = 1_736_154_000;

    #[test]
    fn cron_parses_and_rejects_invalid_expressions() {
        let trigger = CronTrigger::parse("daily", "0 0 9 * * * *", MONDAY_9AM).expect("parse");
        assert_eq!(trigger.expression, "0 0 9 * * * *");
        assert!(CronTrigger::parse("bad", "not a cron", MONDAY_9AM).is_err());
        assert!(CronTrigger::parse("bad", "", MONDAY_9AM).is_err());
        assert!(CronTrigger::parse("bad", "0 0 9 * * * * * extra", MONDAY_9AM).is_err());
    }

    #[test]
    fn civil_math_roundtrips_known_epochs() {
        assert_eq!(parts_to_epoch(1970, 1, 2, 0, 0, 0), 86_400);
        assert_eq!(parts_to_epoch(2025, 1, 6, 9, 0, 0), MONDAY_9AM);
        assert_eq!(epoch_to_parts(MONDAY_9AM).0, 2025);
        assert_eq!(epoch_to_parts(MONDAY_9AM).3, 2, "2025-01-06 is a Monday");
        for epoch in [0, 86_400, MONDAY_9AM, 1_765_058_400] {
            let (y, mo, d, _, h, mi, s) = epoch_to_parts(epoch);
            assert_eq!(parts_to_epoch(y, mo, d, h, mi, s), epoch);
        }
    }

    #[test]
    fn next_fire_after_finds_the_next_daily_morning() {
        let trigger = CronTrigger::parse("daily", "0 0 9 * * * *", MONDAY_9AM).expect("parse");
        assert_eq!(trigger.next_fire_after(MONDAY_9AM - 1), Some(MONDAY_9AM));
        assert_eq!(
            trigger.next_fire_after(MONDAY_9AM),
            Some(MONDAY_9AM + SECONDS_PER_DAY),
            "a fire at exactly `now` rolls to tomorrow"
        );
    }

    #[test]
    fn matches_checks_every_field() {
        let trigger = CronTrigger::parse("daily", "0 0 9 * * * *", MONDAY_9AM).expect("parse");
        assert!(trigger.matches(MONDAY_9AM));
        assert!(!trigger.matches(MONDAY_9AM - 1));
        assert!(!trigger.matches(MONDAY_9AM + 60));
    }

    #[test]
    fn weekday_filter_rolls_to_the_next_monday() {
        // cron weekday `2` is Monday; 2025-01-06 09:00 is a Monday, so
        // the next fire after it is the following Monday.
        let trigger = CronTrigger::parse("weekly", "0 0 9 * * 2 *", MONDAY_9AM).expect("parse");
        assert_eq!(
            trigger.next_fire_after(MONDAY_9AM),
            Some(MONDAY_9AM + 7 * SECONDS_PER_DAY)
        );
        assert_eq!(trigger.next_fire_after(MONDAY_9AM - 1), Some(MONDAY_9AM));
    }

    #[test]
    fn poll_fires_when_the_fake_clock_passes_the_schedule() {
        let base = MONDAY_9AM - 3600;
        let trigger = CronTrigger::parse("daily", "0 0 9 * * * *", base).expect("parse");
        let clock = FakeClock::new();
        clock.advance(Duration::from_secs(1800));
        assert_eq!(fake_now_epoch(&clock, base), MONDAY_9AM - 1800);
        assert_eq!(
            trigger.poll(base, fake_now_epoch(&clock, base)),
            TriggerOutcome::Idle
        );
        clock.advance(Duration::from_secs(1800));
        assert_eq!(
            trigger.poll(base, fake_now_epoch(&clock, base)),
            TriggerOutcome::Fired(vec![MONDAY_9AM])
        );
        assert_eq!(trigger.event().kind(), EventKind::Cron);
    }

    #[test]
    fn fire_times_between_reports_every_fire_in_window() {
        let trigger = CronTrigger::parse("daily", "0 0 9 * * * *", MONDAY_9AM).expect("parse");
        let fires =
            trigger.fire_times_between(MONDAY_9AM - 7200, MONDAY_9AM + SECONDS_PER_DAY + 3600, 10);
        assert_eq!(fires, vec![MONDAY_9AM, MONDAY_9AM + SECONDS_PER_DAY]);
    }

    #[test]
    fn deeplinks_parse_and_reject_bad_shapes() {
        let target = parse_deeplink("zug://ext/walls/select?file=notes.md").expect("parse");
        assert_eq!(target.extension_id, "walls");
        assert_eq!(target.action, "select");
        assert_eq!(target.query, "file=notes.md");

        let bare = parse_deeplink("zug://ext/walls/show").expect("parse");
        assert_eq!(bare.query, "");

        assert!(parse_deeplink("https://walls/select").is_err());
        assert!(parse_deeplink("zug://ext/walls").is_err());
        assert!(parse_deeplink("zug://ext//select").is_err());
        assert!(parse_deeplink("zug://ext/walls/a b").is_err());
    }

    #[test]
    fn hotkeys_parse_normalize_and_display() {
        let combo = parse_hotkey("ctrl+shift+k").expect("parse");
        assert_eq!(combo.modifiers, vec!["ctrl".to_owned(), "shift".to_owned()]);
        assert_eq!(combo.key, "k");
        assert_eq!(combo.to_string(), "ctrl+shift+k");

        let messy = parse_hotkey("SHIFT + CTRL + K").expect("parse");
        assert_eq!(messy.to_string(), "ctrl+shift+k");

        assert_eq!(parse_hotkey("alt+space").expect("parse").key, "space");
        assert!(parse_hotkey("").is_err());
        assert!(parse_hotkey("ctrl+").is_err());
        assert!(parse_hotkey("ctrl").is_err());
        assert!(parse_hotkey("meta+k").is_err());
    }

    #[test]
    fn bus_routes_by_kind_and_dedupes_extensions() {
        let mut bus = EventBus::new();
        bus.subscribe(Subscription {
            id: "clipper".to_owned(),
            extension_id: "clip".to_owned(),
            kinds: vec![EventKind::Clipboard],
        });
        bus.subscribe(Subscription {
            id: "walls".to_owned(),
            extension_id: "clip".to_owned(),
            kinds: vec![EventKind::Clipboard, EventKind::DeepLink],
        });
        let clipboard = ExtensionEvent::ClipboardChanged {
            text: "x".to_owned(),
        };
        assert_eq!(
            bus.dispatch(&clipboard),
            vec!["clipper".to_owned(), "walls".to_owned()]
        );
        assert_eq!(
            bus.extensions_for(&clipboard),
            vec!["clip".to_owned()],
            "deduped"
        );

        let deeplink = ExtensionEvent::DeepLink {
            url: "zug://ext/walls/select".to_owned(),
        };
        assert_eq!(bus.dispatch(&deeplink), vec!["walls".to_owned()]);

        assert!(bus.unsubscribe("clipper"));
        assert!(!bus.unsubscribe("clipper"));
        assert_eq!(bus.dispatch(&clipboard), vec!["walls".to_owned()]);
        assert_eq!(bus.len(), 1);
    }

    #[test]
    fn event_kind_covers_every_variant() {
        assert_eq!(
            ExtensionEvent::ClipboardChanged {
                text: String::new()
            }
            .kind(),
            EventKind::Clipboard
        );
        assert_eq!(
            ExtensionEvent::ForegroundAppChanged {
                exe: "arc.exe".to_owned()
            }
            .kind(),
            EventKind::ForegroundApp
        );
        assert_eq!(
            ExtensionEvent::FileScopeChanged {
                path: "c:/notes".to_owned()
            }
            .kind(),
            EventKind::FileScope
        );
        assert_eq!(
            ExtensionEvent::CronDue {
                id: "d".to_owned(),
                expression: "* * * * * * *".to_owned()
            }
            .kind(),
            EventKind::Cron
        );
        assert_eq!(
            ExtensionEvent::HotkeyPressed {
                combo: HotkeyCombo::default()
            }
            .kind(),
            EventKind::Hotkey
        );
        assert_eq!(
            ExtensionEvent::DeepLink { url: String::new() }.kind(),
            EventKind::DeepLink
        );
    }
}
