//! FILE-01 — `zug-indexer` Windows service (SCM).
//!
//! The service runs elevated (admin) so it can open `\\.\C:` and read
//! the USN journal; the UI talks to it over the named pipe
//! ([`crate::protocol`]). Installing the service is a user step
//! (`needs_admin` in FILE-01): lab/tests NEVER install it because
//! every entry point is gated behind `skip_if_dry_run`. Outside
//! dry-run the real SCM APIs run, so non-admin installs fail with the
//! real Win32 error (e.g. `ACCESS_DENIED`).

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

/// Installs the service (SCM `OpenSCManagerW` / `CreateServiceW` /
/// `OpenServiceW` / `StartServiceW`). STRICTLY dry-run gated:
/// lab/tests record the intents and return `Ok` without touching SCM.
/// The real path is the coordinator's admin run (FILE-01
/// `service install done by the user`); non-admin calls surface the
/// real Win32 error (e.g. `ACCESS_DENIED`).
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

/// Uninstalls the service (SCM `OpenSCManagerW` / `OpenServiceW` /
/// `DeleteService`). Dry-run gated like [`install_service`].
pub fn uninstall_service(plan: &ServiceInstallPlan) -> std::io::Result<()> {
    for effect in service_uninstall_effects(plan) {
        if zug_platform::skip_if_dry_run(effect.api.clone(), effect.detail.clone()) {
            continue;
        }
        #[cfg(windows)]
        {
            return uninstall_service_windows(plan);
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
            "OpenSCManagerW",
            "machine=NULL database=NULL access=SC_MANAGER_CREATE_SERVICE".to_owned(),
        ),
        zug_platform::SideEffect::new(
            "OpenServiceW",
            format!("service={:?} access=SERVICE_ALL_ACCESS", plan.service_name),
        ),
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

/// Exact SCM intents for [`uninstall_service`].
pub fn service_uninstall_effects(plan: &ServiceInstallPlan) -> Vec<zug_platform::SideEffect> {
    vec![
        zug_platform::SideEffect::new(
            "OpenSCManagerW",
            "machine=NULL database=NULL access=SERVICE_ALL_ACCESS".to_owned(),
        ),
        zug_platform::SideEffect::new(
            "OpenServiceW",
            format!("service={:?} access=SERVICE_ALL_ACCESS", plan.service_name),
        ),
        zug_platform::SideEffect::new("DeleteService", format!("service={:?}", plan.service_name)),
    ]
}

/// Whether the current process looks elevated (admin token).
/// In lab (`ZUG_DRY_RUN=1`) always `false` (no token API in lab);
/// otherwise performs the real `OpenProcessToken` +
/// `GetTokenInformation(TokenElevation)` check.
pub fn is_elevated() -> bool {
    if zug_platform::skip_if_dry_run("GetTokenInformation", "class=TokenElevation") {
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
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    // SAFETY: GetCurrentProcess returns a pseudo-handle (no close needed).
    // OpenProcessToken appends a real handle that must be closed.
    unsafe {
        let process = GetCurrentProcess();
        let mut token = HANDLE::default();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut size = 0u32;
        // First call learns the buffer size (expected to fail).
        let _ = GetTokenInformation(token, TokenElevation, None, 0, &mut size);
        let buf_len = (size as usize).max(size_of::<TOKEN_ELEVATION>());
        let mut buf = vec![0u8; buf_len];
        let elevated = GetTokenInformation(
            token,
            TokenElevation,
            Some(buf.as_mut_ptr().cast::<std::ffi::c_void>()),
            buf.len() as u32,
            &mut size,
        )
        .is_ok()
            && buf.len() >= size_of::<TOKEN_ELEVATION>()
            && std::ptr::read(buf.as_ptr().cast::<TOKEN_ELEVATION>()).TokenIsElevated != 0;
        let _ = CloseHandle(token);
        elevated
    }
}

#[cfg(windows)]
fn win32_io_error() -> std::io::Error {
    let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
    std::io::Error::from_raw_os_error(code as i32)
}

#[cfg(windows)]
fn install_service_windows(plan: &ServiceInstallPlan) -> std::io::Result<()> {
    use windows::core::HSTRING;
    use windows::Win32::System::Services::{
        CloseServiceHandle, CreateServiceW, OpenSCManagerW, OpenServiceW, StartServiceW,
        SC_MANAGER_CREATE_SERVICE, SERVICE_ALL_ACCESS, SERVICE_START_TYPE,
        SERVICE_WIN32_OWN_PROCESS,
    };
    // SAFETY: SCM handles are closed exactly once below; strings are
    // NUL-terminated HSTRINGs alive for the calls.
    unsafe {
        let scm =
            OpenSCManagerW(None, None, SC_MANAGER_CREATE_SERVICE).map_err(|_| win32_io_error())?;
        let name = HSTRING::from(plan.service_name.as_str());
        let display = HSTRING::from(plan.display_name.as_str());
        let binary = HSTRING::from(plan.binary.as_str());
        // Idempotent: reuse the service if it already exists.
        let service = match OpenServiceW(scm, &name, SERVICE_ALL_ACCESS) {
            Ok(existing) => existing,
            Err(_) => CreateServiceW(
                scm,
                &name,
                &display,
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_START_TYPE(plan.start_type),
                windows::Win32::System::Services::SERVICE_ERROR_NORMAL,
                &binary,
                windows::core::PCWSTR::null(),
                None,
                windows::core::PCWSTR::null(),
                windows::core::PCWSTR::null(),
                windows::core::PCWSTR::null(),
            )
            .map_err(|_| {
                let err = win32_io_error();
                let _ = CloseServiceHandle(scm);
                err
            })?,
        };
        let started = StartServiceW(service, None);
        let start_result = match started {
            Ok(()) => Ok(()),
            Err(_) => {
                let code = windows::Win32::Foundation::GetLastError().0;
                // Already running (1056) is success, not an error.
                if code == 1056 {
                    Ok(())
                } else {
                    Err(win32_io_error())
                }
            }
        };
        let _ = CloseServiceHandle(service);
        let _ = CloseServiceHandle(scm);
        start_result
    }
}

#[cfg(windows)]
fn uninstall_service_windows(plan: &ServiceInstallPlan) -> std::io::Result<()> {
    use windows::core::HSTRING;
    use windows::Win32::System::Services::{
        CloseServiceHandle, DeleteService, OpenSCManagerW, OpenServiceW, SERVICE_ALL_ACCESS,
    };
    // SAFETY: SCM handles are closed exactly once below.
    unsafe {
        let scm = OpenSCManagerW(None, None, SERVICE_ALL_ACCESS).map_err(|_| win32_io_error())?;
        let name = HSTRING::from(plan.service_name.as_str());
        let service = match OpenServiceW(scm, &name, SERVICE_ALL_ACCESS) {
            Ok(service) => service,
            Err(_) => {
                let err = win32_io_error();
                let _ = CloseServiceHandle(scm);
                return Err(err);
            }
        };
        let deleted = DeleteService(service).map_err(|_| win32_io_error());
        let _ = CloseServiceHandle(service);
        let _ = CloseServiceHandle(scm);
        deleted
    }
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
        assert_eq!(effects.len(), 4);
        assert_eq!(effects[0].api, "OpenSCManagerW");
        assert_eq!(effects[2].api, "CreateServiceW");
        install_service(&plan).expect("dry-run install");
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 4);
        assert!(entries.iter().any(|e| e.api == "CreateServiceW"));
        zug_platform::log().clear();
        assert!(!is_elevated(), "lab never reports elevated");
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "GetTokenInformation"));
        zug_platform::log().clear();
        zug_platform::log().clear();
        uninstall_service(&plan).expect("dry-run uninstall");
        let entries = zug_platform::log().entries();
        assert!(entries.iter().any(|e| e.api == "DeleteService"));
        zug_platform::log().clear();
        match prior {
            Some(v) => unsafe { std::env::set_var("ZUG_DRY_RUN", v) },
            None => unsafe { std::env::remove_var("ZUG_DRY_RUN") },
        }
    }
}
