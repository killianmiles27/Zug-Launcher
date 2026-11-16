//! Enter-to-confirm toast guard for destructive SYS commands.
//!
//! Raycast arms destructive commands behind a footer toast: the first
//! `Enter` never dispatches, it shows `Press Enter again to <Title> · Esc
//! to cancel` (the unit tests pin this copy), and only a second `Enter` on
//! the *same* command executes. `Esc` disarms. Switching the selection to
//! another destructive command re-arms for the new command (the previous
//! arm is discarded). Non-destructive commands never arm. The armed set
//! is the SYS-04 trio (Restart / Shut Down / Log Out), SYS-19 Empty
//! Recycle Bin, SYS-22 Quit All Apps, SYS-27 Empty Clipboard + Clear
//! Temp Files and SYS-28 Restart Explorer (see
//! [`SystemCommand::is_destructive`]).
//!
//! The state machine is pure (no Win32, no clock), so the two-step flow is
//! proven by unit tests; [`crate::exec::execute`] consumes
//! [`ConfirmationState::on_enter`] before touching any Win32 API.

use crate::catalog::SystemCommand;

/// The guard's verdict for one `Enter` press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnterDecision {
    /// Arm (or re-arm) this command; show the toast, do not execute yet.
    Arm(SystemCommand),
    /// Execute this command now.
    Execute(SystemCommand),
}

/// Idle / armed state for the Enter-to-confirm flow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConfirmationState {
    /// Nothing armed: the next Enter arms a destructive command or
    /// executes an immediate one.
    #[default]
    Idle,
    /// `command` is armed: the next Enter on the same command executes it,
    /// `Esc` cancels, Enter on a different command re-arms.
    AwaitingConfirm(SystemCommand),
}

impl ConfirmationState {
    /// Fresh (idle) guard.
    pub fn new() -> Self {
        Self::Idle
    }

    /// Whether a destructive command is waiting for its second Enter.
    pub fn is_armed(&self) -> bool {
        matches!(self, Self::AwaitingConfirm(_))
    }

    /// The armed command, if any.
    pub fn armed_command(&self) -> Option<SystemCommand> {
        match self {
            Self::AwaitingConfirm(command) => Some(*command),
            Self::Idle => None,
        }
    }

    /// Footer toast copy while armed, `None` while idle.
    ///
    /// Pinned by tests: `Press Enter again to {Title} · Esc to cancel`
    /// (middle dot matches the footer hint style in `docs/spec`).
    pub fn toast_message(&self) -> Option<String> {
        match self {
            Self::AwaitingConfirm(command) => Some(format!(
                "Press Enter again to {} · Esc to cancel",
                command.title()
            )),
            Self::Idle => None,
        }
    }

    /// Handles one `Enter` on `command`.
    ///
    /// * Immediate commands always [`EnterDecision::Execute`] and leave
    ///   the guard idle.
    /// * Destructive commands [`EnterDecision::Arm`] from idle, re-arm
    ///   when the selection moves to a different destructive command, and
    ///   [`EnterDecision::Execute`] when Enter repeats on the armed
    ///   command (the guard returns to idle).
    pub fn on_enter(&mut self, command: SystemCommand) -> EnterDecision {
        if !command.is_destructive() {
            *self = Self::Idle;
            return EnterDecision::Execute(command);
        }
        match self {
            Self::AwaitingConfirm(armed) if *armed == command => {
                *self = Self::Idle;
                EnterDecision::Execute(command)
            }
            _ => {
                *self = Self::AwaitingConfirm(command);
                EnterDecision::Arm(command)
            }
        }
    }

    /// Handles `Esc`. Returns `true` when an arm was cancelled.
    pub fn on_escape(&mut self) -> bool {
        match self {
            Self::AwaitingConfirm(_) => {
                *self = Self::Idle;
                true
            }
            Self::Idle => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destructive_needs_two_enters_on_the_same_command() {
        let mut state = ConfirmationState::new();
        assert!(!state.is_armed());
        assert_eq!(state.toast_message(), None);

        // First Enter arms (toast, no execution).
        assert_eq!(
            state.on_enter(SystemCommand::Restart),
            EnterDecision::Arm(SystemCommand::Restart)
        );
        assert!(state.is_armed());
        assert_eq!(state.armed_command(), Some(SystemCommand::Restart));
        assert_eq!(
            state.toast_message().as_deref(),
            Some("Press Enter again to Restart · Esc to cancel")
        );

        // Second Enter on the same command executes and disarms.
        assert_eq!(
            state.on_enter(SystemCommand::Restart),
            EnterDecision::Execute(SystemCommand::Restart)
        );
        assert!(!state.is_armed());
        assert_eq!(state.toast_message(), None);
    }

    #[test]
    fn esc_cancels_and_idle_enter_on_escape_is_noop() {
        let mut state = ConfirmationState::new();
        assert!(!state.on_escape(), "Esc on idle must not report a cancel");
        state.on_enter(SystemCommand::ShutDown);
        assert!(state.is_armed());
        assert!(state.on_escape());
        assert!(!state.is_armed());
        // After cancel, the next Enter arms again (never executes).
        assert_eq!(
            state.on_enter(SystemCommand::ShutDown),
            EnterDecision::Arm(SystemCommand::ShutDown)
        );
    }

    #[test]
    fn switching_commands_rearms_for_the_new_one() {
        let mut state = ConfirmationState::new();
        state.on_enter(SystemCommand::Restart);
        assert_eq!(
            state.on_enter(SystemCommand::LogOut),
            EnterDecision::Arm(SystemCommand::LogOut)
        );
        assert_eq!(state.armed_command(), Some(SystemCommand::LogOut));
        // Restart no longer executes: it arms again.
        assert_eq!(
            state.on_enter(SystemCommand::Restart),
            EnterDecision::Arm(SystemCommand::Restart)
        );
    }

    #[test]
    fn immediate_commands_execute_at_once_and_disarm() {
        let mut state = ConfirmationState::new();
        state.on_enter(SystemCommand::Restart);
        assert!(state.is_armed());
        // An immediate command executes without arming and clears the guard.
        assert_eq!(
            state.on_enter(SystemCommand::LockScreen),
            EnterDecision::Execute(SystemCommand::LockScreen)
        );
        assert!(!state.is_armed());
        for command in [
            SystemCommand::LockScreen,
            SystemCommand::Sleep,
            SystemCommand::Hibernate,
            SystemCommand::SleepDisplays,
            SystemCommand::ShowScreenSaver,
            SystemCommand::ToggleEnergySaver,
            SystemCommand::PlayOrPauseMedia,
            SystemCommand::NextTrack,
            SystemCommand::VolumeUp,
            SystemCommand::VolumeDown,
            SystemCommand::MuteVolume,
            SystemCommand::OpenVolumeMixer,
            SystemCommand::SwitchAudioOutput,
            SystemCommand::ToggleMicrophoneMute,
            SystemCommand::ToggleCameraMute,
            SystemCommand::ShowDesktop,
            SystemCommand::ToggleSystemAppearance,
            SystemCommand::EnableAutoDarkMode,
            SystemCommand::ToggleHdr,
            SystemCommand::ToggleNightLight,
            SystemCommand::BrightnessUp,
            SystemCommand::OpenRecycleBin,
            SystemCommand::EjectAllDisks,
            SystemCommand::ToggleHiddenFiles,
            SystemCommand::HideAllApps,
            SystemCommand::ToggleWifi,
            SystemCommand::ListWifiNetworks,
            SystemCommand::ConnectWifiNetwork,
            SystemCommand::DisconnectWifi,
            SystemCommand::ToggleBluetooth,
            SystemCommand::ConnectBluetoothDevice,
            SystemCommand::PairBluetoothDevice,
            SystemCommand::ToggleAirplaneMode,
            SystemCommand::DismissNotifications,
            SystemCommand::ToggleDoNotDisturb,
            SystemCommand::OpenTaskManager,
        ] {
            let mut fresh = ConfirmationState::new();
            assert_eq!(
                fresh.on_enter(command),
                EnterDecision::Execute(command),
                "{command:?} must be immediate"
            );
            assert!(!fresh.is_armed(), "{command:?} must never arm");
        }
    }

    #[test]
    fn toast_copy_is_pinned_for_every_destructive_command() {
        for command in [
            SystemCommand::Restart,
            SystemCommand::ShutDown,
            SystemCommand::LogOut,
            SystemCommand::EmptyRecycleBin,
            SystemCommand::QuitAllApps,
            SystemCommand::EmptyClipboard,
            SystemCommand::ClearTempFiles,
            SystemCommand::RestartExplorer,
        ] {
            let mut state = ConfirmationState::new();
            state.on_enter(command);
            let expected = format!("Press Enter again to {} · Esc to cancel", command.title());
            assert_eq!(state.toast_message().as_deref(), Some(expected.as_str()));
        }
    }
}
