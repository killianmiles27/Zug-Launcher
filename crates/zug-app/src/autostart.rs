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
    executable: String,
}

impl AutostartController {
    pub fn new(executable: impl Into<String>) -> Self {
        Self {
            executable: executable.into(),
        }
    }

    /// Switch modes, removing the other registration before enabling the selected one.
    pub fn set_mode(&self, mode: AutostartMode) -> io::Result<()> {
        match mode {
            AutostartMode::Disabled => {
                set_run_entry(&self.executable, false)?;
                set_highest_task(&self.executable, false)
            }
            AutostartMode::CurrentUserRun => {
                set_highest_task(&self.executable, false)?;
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use zug_platform::SideEffect;

    #[test]
    fn modes_record_exact_dry_run_intents() {
        let _guard = crate::lab::lab_test_guard();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().take();
        zug_platform::applied().take();
        let controller = AutostartController::new(r"C:\Program Files\Zug\zug.exe");
        controller.set_mode(AutostartMode::CurrentUserRun).unwrap();
        controller
            .set_mode(AutostartMode::HighestPrivilegesTask)
            .unwrap();
        controller.set_mode(AutostartMode::Disabled).unwrap();
        assert!(!controller.current_user_run_enabled().unwrap());
        let run = r#"HKCU\Software\Microsoft\Windows\CurrentVersion\Run value=ZugLauncher command="C:\Program Files\Zug\zug.exe""#;
        let task = r#"name=ZugLauncher path="C:\\Program Files\\Zug\\zug.exe" trigger=logon runlevel=highest"#;
        // The dry-run log is process-wide, and other tests in this binary
        // drive dry-run `ShowWindow`/DWM calls from their own threads. Keep
        // only the autostart intents (registry + task scheduler), which no
        // other test in this binary produces, then assert the exact order.
        let autostart_intents: Vec<SideEffect> = zug_platform::log()
            .take()
            .into_iter()
            .filter(|effect| {
                matches!(
                    effect.api.as_str(),
                    "ITaskService" | "RegSetValueExW" | "RegDeleteValueW" | "RegQueryValueExW"
                )
            })
            .collect();
        assert_eq!(
            autostart_intents,
            vec![
                SideEffect::new("ITaskService", format!("{task} enabled=false")),
                SideEffect::new("RegSetValueExW", format!("{run} enabled=true")),
                SideEffect::new("ITaskService", format!("{task} enabled=true")),
                SideEffect::new("RegDeleteValueW", format!("{run} enabled=false")),
                SideEffect::new("RegDeleteValueW", format!("{run} enabled=false")),
                SideEffect::new("ITaskService", format!("{task} enabled=false")),
                SideEffect::new(
                    "RegQueryValueExW",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run value=ZugLauncher"
                ),
            ]
        );
        assert!(zug_platform::applied().is_empty());
        zug_platform::set_lab_mode(prior);
    }
}
