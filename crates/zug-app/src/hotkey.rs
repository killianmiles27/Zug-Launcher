//! App wiring for the global launcher hotkey (CORE-01).
//!
//! Thin layer over [`zug_platform::hotkey`]: checks the lab guard first (lab
//! never installs a hotkey or hook, AGENTS.md §2.2) and otherwise registers
//! the launcher hotkey from `config.toml`. The handle lives inside
//! [`AppHotkey`]; the caller keeps it alive for the app lifetime.
//!
//! Two ways to wait for a trigger, both exposed here so `main.rs` never has
//! to reach into the platform crate:
//!
//! * [`AppHotkey::try_recv`] / [`AppHotkey::recv_timeout`] — poll or block on
//!   the trigger channel itself;
//! * [`AppHotkey::notify`] — a sticky wake notifier the hotkey thread signals
//!   as it queues the trigger, so an event loop can *await* the trigger
//!   instead of polling for it. That is what lets the hidden launcher sleep
//!   with sub-millisecond hotkey→show latency.

pub use zug_platform::hotkey::{
    describe_conflict, AnyTriggerWake, HotkeyDef, HotkeyError, HotkeyHandle, HotkeyTrigger,
    RegistrationKind, TriggerNotify, TriggerWake,
};

use std::sync::mpsc;
use std::time::Duration;

/// Virtual key for the Space bar (`VK_SPACE`), the default launcher chord's key.
const VK_SPACE: u32 = 0x0020;

/// Parses a config chord such as `"Alt+Space"` into a [`HotkeyDef`].
///
/// Accepts the same segment spellings as the settings UI and the command
/// hotkey parser (`Ctrl`/`Control`, `Alt`, `Shift`, `Win`/`Super`/`Meta`),
/// case-insensitively, in any order. Only the key names a launcher chord
/// realistically uses are understood; anything unknown returns `None` so the
/// caller can fall back to `Alt+Space` rather than install a dead chord.
pub fn parse_launcher_chord(chord: &str) -> Option<HotkeyDef> {
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut win = false;
    let mut key: Option<u32> = None;
    for part in chord.split('+') {
        let part = part.trim();
        if part.is_empty() {
            return None;
        }
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" => alt = true,
            "shift" => shift = true,
            "win" | "super" | "meta" => win = true,
            other => {
                if key.is_some() {
                    return None;
                }
                key = Some(vk_for_key_name(other)?);
            }
        }
    }
    let vk = key?;
    // A chord with no modifier would swallow a bare key system-wide.
    if !(ctrl || alt || shift || win) {
        return None;
    }
    Some(HotkeyDef {
        ctrl,
        alt,
        shift,
        win,
        vk,
        no_repeat: true,
    })
}

/// Virtual key for the key segment of a launcher chord (lowercase input).
fn vk_for_key_name(name: &str) -> Option<u32> {
    let named = match name {
        "space" | "spacebar" => Some(VK_SPACE),
        "tab" => Some(0x09),
        "enter" | "return" => Some(0x0D),
        "backspace" => Some(0x08),
        "escape" | "esc" => Some(0x1B),
        "grave" | "backtick" => Some(0xC0),
        "semicolon" => Some(0xBA),
        "quote" => Some(0xDE),
        "comma" => Some(0xBC),
        "period" => Some(0xBE),
        "slash" => Some(0xBF),
        "minus" => Some(0xBD),
        "equals" => Some(0xBB),
        "left" => Some(0x25),
        "up" => Some(0x26),
        "right" => Some(0x27),
        "down" => Some(0x28),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    // A single alphanumeric is its own virtual key (`A` = 0x41, `1` = 0x31).
    if name.len() == 1 {
        let byte = name.as_bytes()[0].to_ascii_uppercase();
        return byte.is_ascii_alphanumeric().then_some(u32::from(byte));
    }
    // F1..=F24.
    let digits = name.strip_prefix('f')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = digits.parse::<u32>().ok()?;
    (1..=24).contains(&n).then_some(0x70 + n - 1)
}

/// Live state of the app-level hotkey slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeyStatus {
    Installed(RegistrationKind),
    SuppressedInLab,
    Conflict(String),
    Failed(String),
}

/// Owns the optional [`HotkeyHandle`]. Dropping it unregisters.
pub struct AppHotkey {
    handle: Option<HotkeyHandle>,
    status: HotkeyStatus,
}

impl AppHotkey {
    /// Attempts to install the default `Alt+Space` hotkey.
    ///
    /// Lab mode (`crate::is_lab_suppressed()` is true) short-circuits to
    /// [`HotkeyStatus::SuppressedInLab`] without calling Win32. Otherwise
    /// delegates to `zug_platform::hotkey::register_launcher_hotkey` and maps
    /// the outcome.
    pub fn try_install() -> Self {
        Self::try_install_def(HotkeyDef::launcher_default())
    }

    /// Installs the launcher hotkey the user configured in `config.toml`.
    ///
    /// Reads `snapshot.app.hotkey` (CORE-22's "Open Zug hotkey" setting) and
    /// falls back to the default `Alt+Space` when it is empty, `"none"`, or
    /// not a launcher chord we can parse — a bad edit should never leave the
    /// launcher unreachable. Lab mode short-circuits exactly like
    /// [`AppHotkey::try_install`].
    pub fn try_install_from_config(snapshot: &zug_config::ConfigSnapshot) -> Self {
        let configured = snapshot.app.hotkey.trim();
        let def = if configured.is_empty()
            || configured.eq_ignore_ascii_case("none")
            || configured.eq_ignore_ascii_case("off")
        {
            HotkeyDef::launcher_default()
        } else {
            match parse_launcher_chord(configured) {
                Some(def) => def,
                None => {
                    eprintln!(
                        "zug: hotkey `{configured}` is not a supported chord; \
                         falling back to {}",
                        HotkeyDef::launcher_default().display_name()
                    );
                    HotkeyDef::launcher_default()
                }
            }
        };
        Self::try_install_def(def)
    }

    /// Installs `def`, mapping the platform outcome to a [`HotkeyStatus`].
    fn try_install_def(def: HotkeyDef) -> Self {
        if is_lab_suppressed() {
            return Self {
                handle: None,
                status: HotkeyStatus::SuppressedInLab,
            };
        }
        match zug_platform::hotkey::register_hotkey(def) {
            Ok(handle) => {
                let kind = handle.kind();
                Self {
                    handle: Some(handle),
                    status: HotkeyStatus::Installed(kind),
                }
            }
            Err(err) => Self {
                handle: None,
                status: match err {
                    HotkeyError::SuppressedInLab { .. } => HotkeyStatus::SuppressedInLab,
                    HotkeyError::Conflict { detail, .. } => HotkeyStatus::Conflict(detail),
                    other => HotkeyStatus::Failed(other.to_string()),
                },
            },
        }
    }

    pub fn status(&self) -> &HotkeyStatus {
        &self.status
    }

    pub fn handle(&self) -> Option<&HotkeyHandle> {
        self.handle.as_ref()
    }

    pub fn is_installed(&self) -> bool {
        matches!(self.status, HotkeyStatus::Installed(_))
    }

    /// Polls for a toggle request without blocking. Returns `None` when no
    /// handle is installed or no event is pending.
    pub fn try_recv(&self) -> Option<HotkeyTrigger> {
        self.handle
            .as_ref()
            .and_then(|handle| handle.try_recv().ok())
    }

    /// Blocks up to `timeout` for a toggle request.
    ///
    /// With no handle installed (lab, or a failed install) there is no
    /// channel to block on, so this reports a timeout immediately: a caller's
    /// wait loop then falls through to its own housekeeping instead of
    /// sleeping for a trigger that can never arrive.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<HotkeyTrigger, mpsc::RecvTimeoutError> {
        match self.handle.as_ref() {
            Some(handle) => handle.recv_timeout(timeout),
            None => Err(mpsc::RecvTimeoutError::Timeout),
        }
    }

    /// Wake notifier for the installed hotkey, or `None` in lab / after a
    /// failed install.
    ///
    /// This is the event-driven half of the seam: an app loop can await
    /// [`TriggerNotify::wake`] (or [`AnyTriggerWake`]) instead of polling
    /// `try_recv` on a timer, so a hotkey press starts the show path on the
    /// tick it was pressed on.
    pub fn notify(&self) -> Option<TriggerNotify> {
        self.handle.as_ref().map(HotkeyHandle::notify)
    }
}

impl std::fmt::Debug for AppHotkey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppHotkey")
            .field("status", &self.status)
            .field("handle", &self.handle)
            .finish()
    }
}

/// Whether registration must be refused (lab mode per AGENTS.md §2.2).
pub fn is_lab_suppressed() -> bool {
    !zug_platform::hotkeys_allowed() || !zug_platform::keyboard_hooks_allowed()
}

/// Game-mode guard for the launcher hotkey (CORE-15).
///
/// The launcher shortcut is paused while a game is active unless the
/// detector config exempts it (`never_pause_launcher`). Lab mode never
/// reaches this decision — nothing is installed there at all — so this is
/// the runtime guard the real window consults before toggling.
pub fn paused_by_game_mode(
    game: &crate::game_mode::GameModeStateMachine,
    launcher_hotkey: bool,
) -> bool {
    crate::game_mode::should_pause_hotkey(game, launcher_hotkey)
}

/// Convenience alias for install call sites.
pub fn install_launcher_hotkey() -> AppHotkey {
    AppHotkey::try_install()
}

/// Convenience alias for install call sites that have a config snapshot.
pub fn install_configured_hotkey(snapshot: &zug_config::ConfigSnapshot) -> AppHotkey {
    AppHotkey::try_install_from_config(snapshot)
}

/// The default `Alt+Space` definition this wiring installs.
pub fn default_def() -> HotkeyDef {
    HotkeyDef::launcher_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_def_is_alt_space_norepeat() {
        let def = default_def();
        assert_eq!(def, HotkeyDef::launcher_default());
        assert_eq!(def.display_name(), "Alt+Space");
        assert!(def.no_repeat);
    }

    #[test]
    fn lab_try_install_is_suppressed() {
        let _guard = crate::lab::lab_test_guard();
        // Force lab mode so the suppressed branch is exercised even in a
        // non-lab test binary. Restore the flag afterwards; a `ZUG_LAB`
        // environment still keeps the process in lab regardless of the flag.
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        assert!(is_lab_suppressed());
        let hotkey = AppHotkey::try_install();
        assert_eq!(hotkey.status(), &HotkeyStatus::SuppressedInLab);
        assert!(!hotkey.is_installed());
        assert!(hotkey.handle().is_none());
        assert!(hotkey.try_recv().is_none());
        zug_platform::set_lab_mode(prior_flag);
        if !prior_env && !prior_flag {
            assert!(!is_lab_suppressed());
        }
    }

    #[test]
    fn app_hotkey_debug_is_quiet() {
        let hotkey = AppHotkey {
            handle: None,
            status: HotkeyStatus::SuppressedInLab,
        };
        let rendered = format!("{hotkey:?}");
        assert!(rendered.contains("SuppressedInLab"));
    }

    #[test]
    fn uninstalled_hotkey_never_blocks_or_wakes() {
        // No handle (lab / failed install): no wake seam, and a blocking read
        // reports a timeout instead of sleeping for an event that cannot come.
        let hotkey = AppHotkey {
            handle: None,
            status: HotkeyStatus::SuppressedInLab,
        };
        assert!(hotkey.notify().is_none());
        assert_eq!(
            hotkey.recv_timeout(Duration::from_millis(1)),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
    }

    #[test]
    fn game_mode_guard_pauses_only_while_active() {
        use crate::game_mode::{ForegroundGame, GameModeStateMachine};
        let mut game = GameModeStateMachine::default();
        assert!(!paused_by_game_mode(&game, true));
        game.foreground_changed(&ForegroundGame {
            executable: "game.exe".into(),
            d3d_fullscreen: true,
            ..Default::default()
        });
        assert!(paused_by_game_mode(&game, true));
        assert!(paused_by_game_mode(&game, false));
        game.config.never_pause_launcher = true;
        assert!(!paused_by_game_mode(&game, true));
        assert!(paused_by_game_mode(&game, false));
        game.toggle();
        assert!(!paused_by_game_mode(&game, false));
    }
}
