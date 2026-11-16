//! App wiring for the global launcher hotkey (CORE-01).
//!
//! Thin layer over [`zug_platform::hotkey`]: checks the lab guard first (lab
//! never installs a hotkey or hook, AGENTS.md §2.2) and otherwise registers
//! the default `Alt+Space` combo. The handle lives inside [`AppHotkey`]; the
//! caller keeps it alive for the app lifetime and polls for toggle requests.
//! `main.rs` is intentionally untouched by CORE-01: install here when ready
//! in non-lab mode only, never unconditionally at startup during testing.

pub use zug_platform::hotkey::{
    describe_conflict, HotkeyDef, HotkeyError, HotkeyHandle, HotkeyTrigger, RegistrationKind,
};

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
        if is_lab_suppressed() {
            return Self {
                handle: None,
                status: HotkeyStatus::SuppressedInLab,
            };
        }
        match zug_platform::hotkey::register_launcher_hotkey() {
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

/// Convenience alias for install call sites.
pub fn install_launcher_hotkey() -> AppHotkey {
    AppHotkey::try_install()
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
}
