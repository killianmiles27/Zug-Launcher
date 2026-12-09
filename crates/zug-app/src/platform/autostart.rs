//! Open-at-login controller. Registration is performed by zug-platform.
use std::io;
use zug_platform::autostart::{run_entry_enabled, set_highest_task, set_run_entry};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutostartMode {
    Disabled,
    CurrentUserRun,
    HighestPrivilegesTask,
}

pub struct AutostartController {
    /// Path registered for both the Run entry and the scheduled task.
    executable: String,
}

impl AutostartController {
    pub fn new(executable: impl Into<String>) -> Self {
        Self::with_installed(executable, installed_executable())
    }

    /// Test seam for [`new`]: `installed` stands in for the debug-only probe of
    /// `%LOCALAPPDATA%\Programs\Zug\zug.exe`.
    fn with_installed(executable: impl Into<String>, installed: Option<String>) -> Self {
        let executable = executable.into();
        Self {
            executable: registration_executable(&executable, installed.as_deref()),
        }
    }

    /// Switch modes, removing the other registration before enabling the selected one.
    pub fn set_mode(&self, mode: AutostartMode) -> io::Result<()> {
        match mode {
            AutostartMode::Disabled => {
                set_run_entry(&self.executable, false)?;
                clear_highest_task(&self.executable)
            }
            AutostartMode::CurrentUserRun => {
                // A non-elevated app cannot always delete a task that was
                // registered with highest privileges; that must not stop the Run
                // entry from being written (v0.4.0 C1).
                clear_highest_task(&self.executable)?;
                set_run_entry(&self.executable, true)
            }
            AutostartMode::HighestPrivilegesTask => {
                set_highest_task(&self.executable, true)?;
                set_run_entry(&self.executable, false)
            }
        }
    }

    pub fn current_user_run_enabled(&self) -> io::Result<bool> {
        run_entry_enabled()
    }

    /// Path this controller registers (the installed copy in debug builds).
    pub fn executable(&self) -> &str {
        &self.executable
    }
}

/// Removes the highest-privilege logon task, tolerating `E_ACCESSDENIED`.
///
/// `zug.exe` normally runs unelevated, so deleting a task registered "with
/// highest privileges" is refused with access denied. Aborting there used to
/// leave the Run entry untouched, so switching modes silently did nothing.
fn clear_highest_task(executable: &str) -> io::Result<()> {
    match set_highest_task(executable, false) {
        Err(err) if access_denied(&err) => Ok(()),
        other => other,
    }
}

/// Whether `err` is `E_ACCESSDENIED` (`0x8007_0005`), from any layer.
fn access_denied(err: &io::Error) -> bool {
    const E_ACCESSDENIED: i32 = 0x8007_0005u32 as i32;
    err.kind() == io::ErrorKind::PermissionDenied
        || error_code(err).is_some_and(|code| code == E_ACCESSDENIED)
}

/// HRESULT carried by the underlying `windows` error, when it survived.
fn error_code(err: &io::Error) -> Option<i32> {
    #[cfg(windows)]
    {
        err.get_ref()
            .and_then(|inner| inner.downcast_ref::<windows::core::Error>())
            .map(|inner| inner.code().0)
    }
    #[cfg(not(windows))]
    {
        let _ = err;
        None
    }
}

/// Registers the installed copy when it exists: a debug build runs out of
/// `target\debug`, and a login entry pointing there would launch a stale (or
/// mid-link) binary after the next build.
fn registration_executable(configured: &str, installed: Option<&str>) -> String {
    match installed {
        Some(path) if !path.is_empty() => path.to_string(),
        _ => configured.to_string(),
    }
}

/// `%LOCALAPPDATA%\Programs\Zug\zug.exe` when it exists. Release builds already
/// run from the installed location, so only debug builds need the override.
fn installed_executable() -> Option<String> {
    #[cfg(debug_assertions)]
    {
        let local = std::env::var_os("LOCALAPPDATA")?;
        let candidate = std::path::Path::new(&local)
            .join("Programs")
            .join("Zug")
            .join("zug.exe");
        candidate
            .is_file()
            .then(|| candidate.to_string_lossy().into_owned())
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zug_platform::SideEffect;

    /// Forces dry-run (lab) mode for this test and remembers the prior flag.
    fn force_dry_run() -> bool {
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        zug_platform::log().take();
        zug_platform::applied().take();
        prior_flag
    }

    fn autostart_intents() -> Vec<SideEffect> {
        // The dry-run log is process-wide, and other tests in this binary drive
        // dry-run `ShowWindow`/DWM calls from their own threads. Keep only the
        // autostart intents (registry + task scheduler), which no other test in
        // this binary produces, then assert the exact order.
        zug_platform::log()
            .take()
            .into_iter()
            .filter(|effect| {
                matches!(
                    effect.api.as_str(),
                    "ITaskService" | "RegSetValueExW" | "RegDeleteValueW" | "RegGetValueW"
                )
            })
            .collect()
    }

    #[test]
    fn modes_record_exact_dry_run_intents() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        // `None` for the installed copy keeps the assertion independent of the
        // machine this runs on.
        let controller = AutostartController::with_installed(r"C:\Program Files\Zug\zug.exe", None);
        controller.set_mode(AutostartMode::CurrentUserRun).unwrap();
        controller
            .set_mode(AutostartMode::HighestPrivilegesTask)
            .unwrap();
        controller.set_mode(AutostartMode::Disabled).unwrap();
        assert!(!controller.current_user_run_enabled().unwrap());
        let run = r#"HKCU\Software\Microsoft\Windows\CurrentVersion\Run value=Zug command="C:\Program Files\Zug\zug.exe""#;
        let task = r#"name=ZugLauncher path="C:\\Program Files\\Zug\\zug.exe" trigger=logon runlevel=highest"#;
        assert_eq!(
            autostart_intents(),
            vec![
                SideEffect::new("ITaskService", format!("{task} enabled=false")),
                SideEffect::new(
                    "RegSetValueExW",
                    format!("{run} enabled=true legacy=ZugLauncher")
                ),
                SideEffect::new("ITaskService", format!("{task} enabled=true")),
                SideEffect::new(
                    "RegDeleteValueW",
                    format!("{run} enabled=false legacy=ZugLauncher")
                ),
                SideEffect::new(
                    "RegDeleteValueW",
                    format!("{run} enabled=false legacy=ZugLauncher")
                ),
                SideEffect::new("ITaskService", format!("{task} enabled=false")),
                SideEffect::new(
                    "RegGetValueW",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run values=Zug,ZugLauncher startup_approved=HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
                ),
            ]
        );
        assert!(zug_platform::applied().is_empty());
        zug_platform::set_lab_mode(prior);
    }

    #[test]
    fn debug_builds_register_the_installed_copy() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let debug = r"C:\DEV\Zug-Launcher\target\debug\zug.exe";
        let installed = r"C:\Users\Demo\AppData\Local\Programs\Zug\zug.exe";
        let controller = AutostartController::with_installed(debug, Some(installed.to_string()));
        assert_eq!(controller.executable(), installed);
        controller.set_mode(AutostartMode::CurrentUserRun).unwrap();
        let run = autostart_intents()
            .into_iter()
            .find(|effect| effect.api == "RegSetValueExW")
            .expect("Run entry intent");
        assert!(
            run.detail.contains(installed),
            "the Run entry must point at the installed copy: {}",
            run.detail
        );
        assert!(!run.detail.contains(r"target\debug"));
        zug_platform::set_lab_mode(prior);
    }

    #[test]
    fn installed_copy_is_optional_and_never_empty() {
        let debug = r"C:\DEV\Zug-Launcher\target\debug\zug.exe";
        assert_eq!(
            AutostartController::with_installed(debug, None).executable(),
            debug
        );
        assert_eq!(
            AutostartController::with_installed(debug, Some(String::new())).executable(),
            debug
        );
    }

    #[test]
    fn access_denied_is_recognized_but_other_errors_are_not() {
        assert!(access_denied(&io::Error::new(
            io::ErrorKind::PermissionDenied,
            "denied"
        )));
        #[cfg(windows)]
        {
            let denied =
                windows::core::Error::from_hresult(windows::core::HRESULT(0x8007_0005_u32 as i32));
            assert!(access_denied(&io::Error::other(denied)));
            let missing =
                windows::core::Error::from_hresult(windows::core::HRESULT(0x8007_0002_u32 as i32));
            assert!(!access_denied(&io::Error::other(missing)));
        }
        assert!(!access_denied(&io::Error::other("boom")));
        assert!(!access_denied(&io::Error::from(io::ErrorKind::NotFound)));
    }
}
