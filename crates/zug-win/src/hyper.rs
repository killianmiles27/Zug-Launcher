//! WINT-04 — Hyper Key (Caps Lock → Ctrl+Alt+Shift+Win).
//!
//! The behavioural core is a pure state machine ([`HyperMachine`])
//! fed synthetic [`KeyEvent`]s, so taps, chords, repeats, injected
//! events and AltGr are all unit-tested without a keyboard hook.
//! The real `WH_KEYBOARD_LL` hook lives in `zug-platform` callers and
//! is never installed in lab ([`install_guard`] checks
//! [`zug_platform::keyboard_hooks_allowed`]); host-side wiring feeds
//! hook events into the machine and sends chords via
//! [`zug_platform::inject_input`].
//!
//! Windows assigns `Ctrl+Alt+Shift+Win+W/O/P/E` to Office apps. To stop
//! `Hyper+W` launching Word, [`neutralize_office_shortcuts`] overrides
//! the `ms-officeapp` protocol handler (dry-run gated; HKCU only).

// Virtual-key codes (Win32), mirrored as constants so the machine is
// testable on every host.
pub mod vk {
    pub const SHIFT: u16 = 0x10;
    pub const CONTROL: u16 = 0x11;
    pub const MENU: u16 = 0x12;
    pub const CAPITAL: u16 = 0x14;
    pub const ESCAPE: u16 = 0x1B;
    pub const LWIN: u16 = 0x5B;
    pub const RWIN: u16 = 0x5C;
    pub const LCONTROL: u16 = 0xA2;
    pub const RCONTROL: u16 = 0xA3;
    pub const LMENU: u16 = 0xA4;
    pub const RMENU: u16 = 0xA5; // AltGr on international layouts
    pub const LSHIFT: u16 = 0xA0;
    pub const RSHIFT: u16 = 0xA1;
}

/// Quick-press action when the hyper key is tapped alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickPress {
    /// Tap does nothing (pure modifier).
    Nothing,
    /// Tap sends the original key (Caps Lock toggling stays possible).
    OriginalKey,
    /// Tap sends Escape.
    Escape,
}

/// Hyper Key configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HyperConfig {
    /// The key that becomes Hyper (Caps Lock by default).
    pub hyper_key: u16,
    /// Whether Shift joins every chord (Raycast parity).
    pub include_shift: bool,
    /// Quick-press behaviour.
    pub quick_press: QuickPress,
    /// Tap threshold in milliseconds; a shorter press counts as a tap.
    pub tap_threshold_ms: u64,
}

impl Default for HyperConfig {
    fn default() -> Self {
        Self {
            hyper_key: vk::CAPITAL,
            include_shift: true,
            quick_press: QuickPress::OriginalKey,
            tap_threshold_ms: 300,
        }
    }
}

/// One synthetic keyboard event fed to the state machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    /// Virtual-key code.
    pub vk: u16,
    /// `true` for key-up, `false` for key-down.
    pub key_up: bool,
    /// Whether the event was injected by `SendInput` (our own chord):
    /// injected events must pass through, never re-trigger the machine.
    pub injected: bool,
    /// Whether the event is an OS auto-repeat.
    pub repeat: bool,
    /// Whether AltGr (`Ctrl+Alt`) is logically active for this event.
    pub altgr: bool,
    /// Event time in milliseconds.
    pub time_ms: u64,
}

impl KeyEvent {
    /// A plain key-down.
    pub fn down(vk: u16, time_ms: u64) -> Self {
        Self {
            vk,
            key_up: false,
            injected: false,
            repeat: false,
            altgr: false,
            time_ms,
        }
    }

    /// A plain key-up.
    pub fn up(vk: u16, time_ms: u64) -> Self {
        Self {
            vk,
            key_up: true,
            injected: false,
            repeat: false,
            altgr: false,
            time_ms,
        }
    }
}

/// What the machine wants the host to do with one event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HyperAction {
    /// The event is swallowed (hyper key goes down alone).
    Suppress,
    /// Send this chord (modifier downs, key tap, modifier ups).
    SendChord(Vec<u16>),
    /// Send the quick-press key (original hyper key, or Escape).
    SendQuickKey(u16),
    /// Let the event through to the OS unchanged.
    PassThrough,
}

/// The Hyper Key state machine.
#[derive(Clone, Debug)]
pub struct HyperMachine {
    config: HyperConfig,
    /// Whether the hyper key is currently held.
    held: bool,
    /// When the hyper key went down (for tap detection).
    down_at_ms: u64,
    /// Whether any chord fired during this hold (kills tap semantics).
    chorded: bool,
    /// Whether the hyper key-down was an auto-repeat (ignored).
    was_repeat: bool,
}

impl HyperMachine {
    pub fn new(config: HyperConfig) -> Self {
        Self {
            config,
            held: false,
            down_at_ms: 0,
            chorded: false,
            was_repeat: false,
        }
    }

    /// Feeds one event, returning the host action for it.
    pub fn feed(&mut self, event: KeyEvent) -> HyperAction {
        // Injected events (our own SendInput chords) always pass through:
        // re-interpreting them would recurse into the hook forever.
        if event.injected {
            return HyperAction::PassThrough;
        }
        if event.vk == self.config.hyper_key {
            return self.feed_hyper(event);
        }
        if self.held {
            return self.feed_chord_candidate(event);
        }
        HyperAction::PassThrough
    }

    fn feed_hyper(&mut self, event: KeyEvent) -> HyperAction {
        if !event.key_up {
            // Auto-repeats of the hyper key itself are swallowed; they
            // must not restart tap timing or look like fresh presses.
            if event.repeat {
                self.was_repeat = true;
                return HyperAction::Suppress;
            }
            if self.held {
                return HyperAction::Suppress;
            }
            self.held = true;
            self.chorded = false;
            self.was_repeat = false;
            self.down_at_ms = event.time_ms;
            HyperAction::Suppress
        } else {
            let duration = event.time_ms.saturating_sub(self.down_at_ms);
            let was_hold = self.held;
            self.held = false;
            if !was_hold || self.was_repeat {
                return HyperAction::PassThrough;
            }
            if self.chorded {
                return HyperAction::Suppress;
            }
            // A lone tap: no chord fired while held.
            if duration <= self.config.tap_threshold_ms {
                match self.config.quick_press {
                    QuickPress::Nothing => HyperAction::Suppress,
                    QuickPress::OriginalKey => HyperAction::SendQuickKey(self.config.hyper_key),
                    QuickPress::Escape => HyperAction::SendQuickKey(vk::ESCAPE),
                }
            } else {
                HyperAction::Suppress
            }
        }
    }

    fn feed_chord_candidate(&mut self, event: KeyEvent) -> HyperAction {
        if event.key_up {
            // Other keys' ups pass through; their downs already chorded.
            return HyperAction::PassThrough;
        }
        if event.altgr {
            // International layouts: AltGr is Ctrl+Alt; turning it into
            // Hyper would break special characters. Pass through.
            return HyperAction::PassThrough;
        }
        // Modifier keys held alongside Hyper are part of the chord, not
        // separate keys: swallow them so tap timing keeps working.
        if matches!(
            event.vk,
            vk::SHIFT
                | vk::LSHIFT
                | vk::RSHIFT
                | vk::CONTROL
                | vk::LCONTROL
                | vk::RCONTROL
                | vk::MENU
                | vk::LMENU
                | vk::RMENU
                | vk::LWIN
                | vk::RWIN
        ) {
            return HyperAction::Suppress;
        }
        self.chorded = true;
        let mut chord = Vec::with_capacity(6);
        // Ctrl+Alt+(Shift)+Win, then the key. Both generic and side-
        // specific codes are sent so every layout sees the gesture.
        chord.push(vk::CONTROL);
        chord.push(vk::MENU);
        if self.config.include_shift {
            chord.push(vk::SHIFT);
        }
        chord.push(vk::LWIN);
        chord.push(event.vk);
        HyperAction::SendChord(chord)
    }

    /// Whether the hyper key is currently held (diagnostics).
    pub fn is_held(&self) -> bool {
        self.held
    }

    /// Whether any chord fired during the current hold.
    pub fn chorded(&self) -> bool {
        self.chorded
    }
}

/// Registry key whose protocol-handler override neutralises the
/// Office-key shortcuts (`Ctrl+Alt+Shift+Win+W/O/P/E`).
pub const OFFICEAPP_KEY: &str = r"Software\Classes\ms-officeapp\Shell\Open\Command";

/// The harmless handler installed in place of Office
/// (`rundll32` no-op) so `Hyper+W` opens nothing.
pub const OFFICEAPP_NEUTRAL_COMMAND: &str = r#""%SystemRoot%\System32\rundll32.exe" -no dll"#;

/// Guard: the hook may never be installed in lab (AGENTS.md §2.2).
pub fn install_guard() -> Result<(), String> {
    if zug_platform::keyboard_hooks_allowed() {
        Ok(())
    } else {
        Err("keyboard hook refused in lab mode (ZUG_LAB is set)".to_owned())
    }
}

/// Neutralises the `ms-officeapp` Office-key shortcuts (dry-run gated).
pub fn neutralize_office_shortcuts() -> std::io::Result<()> {
    if zug_platform::skip_if_dry_run(
        "RegCreateKeyW",
        format!(
            "hKey=HKEY_CURRENT_USER subKey={OFFICEAPP_KEY:?}; \
             RegSetValueExW valueName=\"(default)\" type=REG_SZ data={OFFICEAPP_NEUTRAL_COMMAND:?}"
        ),
    ) {
        return Ok(());
    }
    let bytes: Vec<u8> = OFFICEAPP_NEUTRAL_COMMAND
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .chain([0, 0])
        .collect();
    zug_platform::write_registry_hkcu(OFFICEAPP_KEY, "", 1, &bytes)
}

/// Restores the `ms-officeapp` handler by removing the override
/// (`RegDeleteTreeW` on HKCU only), dry-run gated.
///
/// Deleting the whole `…\ms-officeapp\Shell\Open\Command` key is the undo
/// for [`neutralize_office_shortcuts`]: once the key is gone Windows
/// resolves `ms-officeapp` through its normal registration again, so
/// `Hyper+W/O/P/E` reach Office as they did before. HKCU only, so no
/// elevation and no HKLM write (AGENTS.md §2.3).
pub fn restore_office_shortcuts() -> std::io::Result<()> {
    if zug_platform::skip_if_dry_run(
        "RegDeleteTreeW",
        format!("hKey=HKEY_CURRENT_USER subKey={OFFICEAPP_KEY:?}"),
    ) {
        return Ok(());
    }
    #[cfg(windows)]
    {
        use windows::{
            core::PCWSTR,
            Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER},
        };
        let key_wide: Vec<u16> = OFFICEAPP_KEY.encode_utf16().chain(Some(0)).collect();
        // SAFETY: `key_wide` is NUL-terminated and HKCU is the per-user
        // hive (no elevation).
        let code = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key_wide.as_ptr())) };
        // No override present (never neutralised, or already restored) is the
        // desired end state, not a failure.
        if code.ok().is_err() && code != windows::Win32::Foundation::ERROR_FILE_NOT_FOUND {
            return Err(std::io::Error::other(format!(
                "RegDeleteTreeW(HKCU\\{OFFICEAPP_KEY}) failed: {code:?}"
            )));
        }
        zug_platform::applied().record(
            "RegDeleteTreeW",
            format!("hKey=HKEY_CURRENT_USER subKey={OFFICEAPP_KEY:?}"),
        );
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Windows only",
        ))
    }
}

/// A one-line diagnostics summary of a session (real-run evidence).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HyperDiagnostics {
    /// Taps observed (quick-press actions).
    pub taps: usize,
    /// Chords observed.
    pub chords: usize,
    /// Injected events passed through.
    pub injected: usize,
}

/// Replays events through a machine and summarises the outcome.
pub fn diagnose(events: &[KeyEvent], config: HyperConfig) -> HyperDiagnostics {
    let mut machine = HyperMachine::new(config);
    let mut diag = HyperDiagnostics {
        taps: 0,
        chords: 0,
        injected: 0,
    };
    for event in events {
        match machine.feed(*event) {
            HyperAction::SendQuickKey(_) => diag.taps += 1,
            HyperAction::SendChord(_) => diag.chords += 1,
            _ => {}
        }
        if event.injected {
            diag.injected += 1;
        }
    }
    diag
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(quick: QuickPress) -> HyperMachine {
        HyperMachine::new(HyperConfig {
            quick_press: quick,
            ..HyperConfig::default()
        })
    }

    #[test]
    fn taps_send_the_configured_quick_key() {
        let mut tap_none = machine(QuickPress::Nothing);
        assert_eq!(
            tap_none.feed(KeyEvent::down(vk::CAPITAL, 0)),
            HyperAction::Suppress
        );
        assert_eq!(
            tap_none.feed(KeyEvent::up(vk::CAPITAL, 100)),
            HyperAction::Suppress
        );

        let mut tap_orig = machine(QuickPress::OriginalKey);
        tap_orig.feed(KeyEvent::down(vk::CAPITAL, 0));
        assert_eq!(
            tap_orig.feed(KeyEvent::up(vk::CAPITAL, 100)),
            HyperAction::SendQuickKey(vk::CAPITAL)
        );

        let mut tap_esc = machine(QuickPress::Escape);
        tap_esc.feed(KeyEvent::down(vk::CAPITAL, 0));
        assert_eq!(
            tap_esc.feed(KeyEvent::up(vk::CAPITAL, 100)),
            HyperAction::SendQuickKey(vk::ESCAPE)
        );

        // A long press with no chord still sends nothing (timing rule).
        let mut long = machine(QuickPress::OriginalKey);
        long.feed(KeyEvent::down(vk::CAPITAL, 0));
        assert_eq!(
            long.feed(KeyEvent::up(vk::CAPITAL, 2_000)),
            HyperAction::Suppress
        );
    }

    #[test]
    fn chords_send_ctrl_alt_shift_win_plus_key() {
        let mut m = machine(QuickPress::OriginalKey);
        m.feed(KeyEvent::down(vk::CAPITAL, 0));
        let action = m.feed(KeyEvent::down(0x57, 50)); // W
        assert_eq!(
            action,
            HyperAction::SendChord(vec![vk::CONTROL, vk::MENU, vk::SHIFT, vk::LWIN, 0x57,])
        );
        // Key-up passes through; the chord already fired.
        assert_eq!(m.feed(KeyEvent::up(0x57, 80)), HyperAction::PassThrough);
        // Releasing Hyper after a chord sends no quick key.
        assert_eq!(
            m.feed(KeyEvent::up(vk::CAPITAL, 120)),
            HyperAction::Suppress
        );
    }

    #[test]
    fn include_shift_can_drop_shift_from_the_chord() {
        let mut m = HyperMachine::new(HyperConfig {
            include_shift: false,
            ..HyperConfig::default()
        });
        m.feed(KeyEvent::down(vk::CAPITAL, 0));
        let action = m.feed(KeyEvent::down(0x41, 10)); // A
        assert_eq!(
            action,
            HyperAction::SendChord(vec![vk::CONTROL, vk::MENU, vk::LWIN, 0x41],)
        );
    }

    #[test]
    fn modifier_keydowns_while_held_are_swallowed() {
        let mut m = machine(QuickPress::OriginalKey);
        m.feed(KeyEvent::down(vk::CAPITAL, 0));
        assert_eq!(
            m.feed(KeyEvent::down(vk::LSHIFT, 10)),
            HyperAction::Suppress
        );
        assert_eq!(
            m.feed(KeyEvent::down(vk::LCONTROL, 10)),
            HyperAction::Suppress
        );
        assert!(m.is_held());
        // …and the tap still works when the chord never fired.
        assert_eq!(
            m.feed(KeyEvent::up(vk::CAPITAL, 100)),
            HyperAction::SendQuickKey(vk::CAPITAL)
        );
    }

    #[test]
    fn repeats_and_held_keyups_never_retrigger() {
        let mut m = machine(QuickPress::OriginalKey);
        m.feed(KeyEvent::down(vk::CAPITAL, 0));
        let mut repeat = KeyEvent::down(vk::CAPITAL, 100);
        repeat.repeat = true;
        assert_eq!(m.feed(repeat), HyperAction::Suppress);
        // The repeat kills the subsequent tap (held key was reused).
        assert_eq!(
            m.feed(KeyEvent::up(vk::CAPITAL, 200)),
            HyperAction::PassThrough
        );
        // A key-down repeat of a chord key still chords once.
        m.feed(KeyEvent::down(vk::CAPITAL, 300));
        let mut rep = KeyEvent::down(0x41, 320);
        rep.repeat = true;
        assert!(matches!(m.feed(rep), HyperAction::SendChord(_)));
        m.feed(KeyEvent::up(vk::CAPITAL, 340));
    }

    #[test]
    fn injected_events_always_pass_through() {
        let mut m = machine(QuickPress::OriginalKey);
        let injected = KeyEvent {
            injected: true,
            ..KeyEvent::down(vk::CAPITAL, 0)
        };
        assert_eq!(m.feed(injected), HyperAction::PassThrough);
        assert!(!m.is_held());
        m.feed(KeyEvent::down(vk::CAPITAL, 0));
        let injected_chord = KeyEvent {
            injected: true,
            ..KeyEvent::down(vk::CONTROL, 10)
        };
        assert_eq!(m.feed(injected_chord), HyperAction::PassThrough);
    }

    #[test]
    fn altgr_passthrough_preserves_special_characters() {
        let mut m = machine(QuickPress::OriginalKey);
        m.feed(KeyEvent::down(vk::CAPITAL, 0));
        let altgr = KeyEvent {
            altgr: true,
            ..KeyEvent::down(0x59, 20)
        };
        assert_eq!(m.feed(altgr), HyperAction::PassThrough);
        assert!(!m.chorded());
        // Ordinary keys still chord afterwards.
        assert!(matches!(
            m.feed(KeyEvent::down(0x58, 30)),
            HyperAction::SendChord(_)
        ));
        m.feed(KeyEvent::up(vk::CAPITAL, 40));
    }

    #[test]
    fn keys_outside_a_hold_pass_through_unchanged() {
        let mut m = machine(QuickPress::OriginalKey);
        assert_eq!(m.feed(KeyEvent::down(0x41, 0)), HyperAction::PassThrough);
        assert_eq!(m.feed(KeyEvent::up(0x41, 50)), HyperAction::PassThrough);
    }

    #[test]
    fn diagnostics_count_taps_chords_and_injected() {
        let events = vec![
            KeyEvent::down(vk::CAPITAL, 0),
            KeyEvent::down(0x41, 10),
            KeyEvent::up(vk::CAPITAL, 100),
            KeyEvent::down(vk::CAPITAL, 200),
            KeyEvent::up(vk::CAPITAL, 250),
            KeyEvent {
                injected: true,
                ..KeyEvent::down(vk::CONTROL, 260)
            },
        ];
        let diag = diagnose(&events, HyperConfig::default());
        assert_eq!(
            diag,
            HyperDiagnostics {
                taps: 1,
                chords: 1,
                injected: 1
            }
        );
    }

    #[test]
    fn install_guard_refuses_lab_and_office_neutralisation_is_dry_run_gated() {
        let _guard = crate::run::RUN_SWITCH
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        zug_platform::log().clear();
        zug_platform::set_lab_mode(true);
        assert!(install_guard().is_err(), "lab must refuse the hook");
        neutralize_office_shortcuts().expect("dry-run neutralize");
        restore_office_shortcuts().expect("dry-run restore");
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert_eq!(entries[0].api, "RegCreateKeyW");
        assert!(
            entries[0].detail.contains("ms-officeapp"),
            "{:?}",
            entries[0]
        );
        assert_eq!(entries[1].api, "RegDeleteTreeW");
        assert!(
            entries[1].detail.contains("HKEY_CURRENT_USER")
                && entries[1].detail.contains("ms-officeapp"),
            "the undo deletes the HKCU override key: {:?}",
            entries[1]
        );
        zug_platform::set_lab_mode(false);
        zug_platform::log().clear();
    }
}
