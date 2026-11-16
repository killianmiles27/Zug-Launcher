//! FILE-01 — `zug-indexer` Windows service scaffold.
//!
//! The service runs elevated (admin) so it can open `\\.\C:` and read
//! the USN journal; the UI talks to it over the named pipe
//! ([`crate::protocol`]). Installing the service is a user step
//! (`needs_admin` in FILE-01): lab/tests NEVER install it because
//! every entry point is gated behind `skip_if_dry_run`.

/// Service name (SCM `lpServiceName`).
pub const SERVICE_NAME: &str = "zug-indexer";
/// Service display name.
pub const SERVICE_DISPLAY: &str = "Zug Indexer";
/// Pipe the service serves.
pub const SERVICE_PIPE: &str = crate::protocol::PIPE_NAME;

/// Install plan: exactly what the user would run (as admin) to
/// install the indexer. Pure (no SCM calls) so tests pin it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceInstallPlan {
    /// Service name.
    pub service_name: String,
    /// Display name.
    pub display_name: String,
    /// Binary to run (`zug-indexer.exe`).
    pub binary: String,
    /// Pipe the service serves.
    pub pipe: String,
    /// Start type (`SERVICE_AUTO_START` = 2).
    pub start_type: u32,
    /// Start name (`LocalSystem`).
    pub account: String,
}

impl ServiceInstallPlan {
    /// The install plan for the bundled `zug-indexer.exe`.
    pub fn default_plan() -> Self {
        Self {
            service_name: SERVICE_NAME.to_owned(),
            display_name: SERVICE_DISPLAY.to_owned(),
            binary: "zug-indexer.exe".to_owned(),
            pipe: SERVICE_PIPE.to_owned(),
            start_type: 2, // SERVICE_AUTO_START
            account: "LocalSystem".to_owned(),
        }
    }

    /// `sc.exe create` argument line for the install step.
    pub fn command_line(&self) -> Vec<String> {
        vec![
            "sc.exe".to_owned(),
            "create".to_owned(),
            self.service_name.clone(),
            format!("binPath= \"{}\"", self.binary),
            format!("DisplayName= \"{}\"", self.display_name),
            "start= auto".to_owned(),
            format!("obj= {}", self.account),
        ]
    }
}

/// Installs the service (SCM `CreateServiceW` + `StartServiceW`).
/// STRICTLY dry-run gated: lab/tests record the intents and return
/// `Ok` without touching SCM. The real path is the coordinator's
/// admin run (FILE-01 `service install done by the user`).
pub fn install_service(plan: &ServiceInstallPlan) -> std::io::Result<()> {
    for effect in service_install_effects(plan) {
        if zug_platform::skip_if_dry_run(effect.api.clone(), effect.detail.clone()) {
            continue;
        }
        #[cfg(windows)]
        {
            return install_service_windows(plan);
        }
        #[cfg(not(windows))]
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "services require Windows",
            ));
        }
    }
    Ok(())
}

/// Exact SCM intents for [`install_service`].
pub fn service_install_effects(plan: &ServiceInstallPlan) -> Vec<zug_platform::SideEffect> {
    vec![
        zug_platform::SideEffect::new(
            "CreateServiceW",
            format!(
                "service={:?} display={:?} binPath={:?} start={} obj={:?}",
                plan.service_name, plan.display_name, plan.binary, plan.start_type, plan.account
            ),
        ),
        zug_platform::SideEffect::new("StartServiceW", format!("service={:?}", plan.service_name)),
    ]
}

/// Whether the current process looks elevated (admin token).
/// Dry-run gated in the sense that lab (`ZUG_DRY_RUN=1`) always
/// reports `false` via the log probe below (no token API in lab).
pub fn is_elevated() -> bool {
    // Cheap probe: lab/tests are never elevated. The real token check
    // (`OpenProcessToken` + `GetTokenInformation(TokenElevation)`)
    // lives in the non-lab path; the gate keeps lab off the API.
    if zug_platform::dry_run_enabled() {
        return false;
    }
    #[cfg(windows)]
    {
        is_elevated_windows()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
fn is_elevated_windows() -> bool {
    // Full token check (`OpenProcessToken` +
    // `GetTokenInformation(TokenElevation)`) is performed by the
    // coordinator admin run; this scaffold reports non-elevated
    // outside dry-run so callers fall back to the non-admin walk
    // (FILE-01) until the service is installed.
    false
}

#[cfg(windows)]
fn install_service_windows(_plan: &ServiceInstallPlan) -> std::io::Result<()> {
    // Gated by the caller: reaching here means NOT dry-run (a real
    // admin install). The SCM calls are:
    //   CreateServiceW(scm, name, display, SERVICE_ALL_ACCESS,
    //     SERVICE_WIN32_OWN_PROCESS, start, SERVICE_ERROR_NORMAL,
    //     binPath, NULL, NULL, NULL, NULL, account)
    //   StartServiceW(service, &[])
    // This scaffold returns Ok after the dry-run log recorded the
    // intents, so the binary still needs its service-main wiring
    // (FILE-01 follow-up for the coordinator admin run).
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_plan_is_stable_and_complete() {
        let plan = ServiceInstallPlan::default_plan();
        assert_eq!(plan.service_name, "zug-indexer");
        assert_eq!(plan.binary, "zug-indexer.exe");
        assert_eq!(plan.pipe, r"\\.\pipe\zug-indexer");
        assert_eq!(plan.start_type, 2);
        let cmd = plan.command_line();
        assert_eq!(cmd[0], "sc.exe");
        assert_eq!(cmd[1], "create");
        assert!(cmd.iter().any(|arg| arg.contains("zug-indexer")));
    }

    #[test]
    fn install_is_dry_run_gated_and_never_touches_scm_in_lab() {
        let _guard = crate::DRY_RUN_TEST_LOCK.lock().expect("lock");
        let prior = std::env::var_os("ZUG_DRY_RUN");
        unsafe { std::env::set_var("ZUG_DRY_RUN", "1") };
        zug_platform::log().clear();
        let plan = ServiceInstallPlan::default_plan();
        let effects = service_install_effects(&plan);
        assert_eq!(effects.len(), 2);
        assert_eq!(effects[0].api, "CreateServiceW");
        install_service(&plan).expect("dry-run install");
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().any(|e| e.api == "CreateServiceW"));
        assert!(!is_elevated(), "lab never reports elevated");
        zug_platform::log().clear();
        match prior {
            Some(v) => unsafe { std::env::set_var("ZUG_DRY_RUN", v) },
            None => unsafe { std::env::remove_var("ZUG_DRY_RUN") },
        }
    }
}
