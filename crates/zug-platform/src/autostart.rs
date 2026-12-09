//! Safe, dry-run aware Windows login registration helpers.
use crate::{applied, skip_if_dry_run};
use std::io;

/// Registry subkey holding the per-user login entries.
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Subkey where Explorer/Task Manager store the per-entry enable/disable flag.
const STARTUP_APPROVED_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// Run value written by Zug and by `zug-setup.exe` (single name since v0.4.0).
///
/// The installer used to write `Zug` while the app read and wrote
/// `ZugLauncher`, so Settings showed "Off" while Zug still started, toggling it
/// added a second entry, and turning it off left the installer's entry behind.
pub const RUN_VALUE_NAME: &str = "Zug";
/// Run value written by Zug ≤ v0.3.0. Removed on every enable and disable so an
/// upgrade can never leave two boot entries behind.
pub const LEGACY_RUN_VALUE_NAME: &str = "ZugLauncher";

/// Scheduled-task name for the highest-privilege logon option. Unchanged since
/// v0.2 so an upgrade replaces the same task instead of adding a second one.
const TASK_NAME: &str = "ZugLauncher";

/// Whether a `StartupApproved\Run` blob marks the entry as switched off.
///
/// Explorer stores a 12-byte blob whose first byte carries the enable flags:
/// odd values are disabled (`0x03`, `0x07`, `0x09`), even values enabled
/// (`0x02`, `0x06`). No blob at all means "never toggled", i.e. enabled.
pub(crate) fn task_manager_disabled(blob: &[u8]) -> bool {
    blob.first().is_some_and(|flags| (flags & 1) == 1)
}

/// Pure form of [`run_entry_enabled`].
///
/// One slot per Run value name: `None` when the value is absent, `Some` with
/// the `StartupApproved` blob when it is present. Zug counts as enabled when
/// *any* registered entry is not switched off in Task Manager — two entries are
/// exactly the duplicate-launch bug, so hiding a live legacy entry would make
/// the Settings toggle lie.
pub(crate) fn run_entries_enabled(entries: &[Option<&[u8]>]) -> bool {
    entries
        .iter()
        .any(|entry| entry.is_some_and(|blob| !task_manager_disabled(blob)))
}

/// Maps a Win32/COM failure to an `io::Error`, keeping `E_ACCESSDENIED` visible
/// as [`io::ErrorKind::PermissionDenied`].
///
/// Removing a task that was registered "with highest privileges" fails with
/// `E_ACCESSDENIED` for the normal, non-elevated app; callers need to tell
/// "needs admin" apart from "broken" (v0.4.0 C1).
#[cfg(windows)]
fn io_error(error: windows::core::Error) -> io::Error {
    const E_ACCESSDENIED: i32 = 0x8007_0005u32 as i32;
    if error.code().0 == E_ACCESSDENIED {
        io::Error::new(io::ErrorKind::PermissionDenied, error)
    } else {
        io::Error::other(error)
    }
}

fn validate(path: &str) -> io::Result<()> {
    if path.is_empty() || path.contains(['\0', '"']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid executable path",
        ));
    }
    Ok(())
}

/// Enable or remove the current-user Run entry. The executable is quoted for spaces.
///
/// Enabling goes through `RegCreateKeyExW` so a profile that never had a Run
/// key still gets the entry. Both directions always remove the legacy
/// [`LEGACY_RUN_VALUE_NAME`] value, so upgrading from v0.3.0 cannot leave a
/// duplicate boot entry behind.
pub fn set_run_entry(path: &str, enabled: bool) -> io::Result<()> {
    validate(path)?;
    let api = if enabled {
        "RegSetValueExW"
    } else {
        "RegDeleteValueW"
    };
    let detail = format!(
        "HKCU\\{RUN_KEY} value={RUN_VALUE_NAME} command=\"{path}\" enabled={enabled} legacy={LEGACY_RUN_VALUE_NAME}"
    );
    if skip_if_dry_run(api, detail.clone()) {
        return Ok(());
    }
    #[cfg(windows)]
    {
        use windows::{
            core::w,
            Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::Registry::*},
        };
        let mut key = HKEY::default();
        // The value names below are `w!` literals because registry names must be
        // `PCWSTR`s; `registry_value_names_match_the_public_consts` keeps them in
        // sync with RUN_VALUE_NAME / LEGACY_RUN_VALUE_NAME.
        let open = if enabled {
            // SAFETY: subkey and class literals are terminated and `key` is valid
            // output storage for the created key.
            unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
                    None,
                    w!(""),
                    REG_OPTION_NON_VOLATILE,
                    KEY_SET_VALUE,
                    None,
                    &mut key,
                    None,
                )
            }
        } else {
            // SAFETY: the constant subkey is terminated and key is valid output storage.
            unsafe {
                RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
                    None,
                    KEY_SET_VALUE,
                    &mut key,
                )
            }
        };
        if open == ERROR_FILE_NOT_FOUND {
            // Nothing is registered, so there is nothing to remove.
            applied().record(api, detail);
            return Ok(());
        }
        open.ok().map_err(io_error)?;
        let written = if enabled {
            let value: Vec<u8> = format!("\"{path}\"\0")
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            // SAFETY: key is open, name is terminated and bytes contain a terminated UTF-16 string.
            unsafe { RegSetValueExW(key, w!("Zug"), None, REG_SZ, Some(&value)) }
        } else {
            // SAFETY: key is open and the value name is terminated.
            unsafe { RegDeleteValueW(key, w!("Zug")) }
        };
        // Legacy cleanup is best effort: an absent value returns
        // ERROR_FILE_NOT_FOUND, and a refusal here must not undo the primary write.
        // SAFETY: key is open and the value name is terminated.
        unsafe {
            let _ = RegDeleteValueW(key, w!("ZugLauncher"));
        }
        // SAFETY: key was opened or created above and is closed exactly once.
        unsafe {
            let _ = RegCloseKey(key);
        }
        if written != ERROR_FILE_NOT_FOUND || enabled {
            written.ok().map_err(io_error)?;
        }
        applied().record(api, detail);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (api, detail);
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }
}

/// Returns whether Zug is registered to start at login.
///
/// Both [`RUN_VALUE_NAME`] and the legacy [`LEGACY_RUN_VALUE_NAME`] count, and
/// an entry Task Manager switched off (`StartupApproved\Run`, odd first byte)
/// reads as off so the Settings toggle matches the Startup Apps page. Lab
/// always returns false without touching the registry.
pub fn run_entry_enabled() -> io::Result<bool> {
    let detail = format!(
        "HKCU\\{RUN_KEY} values={RUN_VALUE_NAME},{LEGACY_RUN_VALUE_NAME} startup_approved=HKCU\\{STARTUP_APPROVED_KEY}"
    );
    if skip_if_dry_run("RegGetValueW", detail.clone()) {
        return Ok(false);
    }
    #[cfg(windows)]
    {
        let mut entries: [Option<Vec<u8>>; 2] = [None, None];
        for (entry, name) in entries
            .iter_mut()
            .zip([RUN_VALUE_NAME, LEGACY_RUN_VALUE_NAME])
        {
            if read_value(RUN_KEY, name)?.is_none() {
                continue;
            }
            // Missing `StartupApproved` data means "never toggled" → enabled.
            *entry = Some(read_value(STARTUP_APPROVED_KEY, name)?.unwrap_or_default());
        }
        let entries: [Option<&[u8]>; 2] = [entries[0].as_deref(), entries[1].as_deref()];
        applied().record("RegGetValueW", detail);
        Ok(run_entries_enabled(&entries))
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }
}

/// Reads one `HKEY_CURRENT_USER` value as raw bytes.
///
/// `Ok(None)` means the key or value does not exist. Any other Win32 failure is
/// an error, so a policy block cannot masquerade as "not registered".
#[cfg(windows)]
fn read_value(subkey: &str, name: &str) -> io::Result<Option<Vec<u8>>> {
    use windows::{
        core::HSTRING,
        Win32::{
            Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS},
            System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_ANY},
        },
    };
    let subkey = HSTRING::from(subkey);
    let name = HSTRING::from(name);
    let mut size = 0;
    // SAFETY: both names are NUL-terminated by `HSTRING`; `size` is a valid
    // output pointer and a null data pointer only asks for the size.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &subkey,
            &name,
            RRF_RT_ANY,
            None,
            None,
            Some(&mut size),
        )
    };
    match status {
        ERROR_FILE_NOT_FOUND => return Ok(None),
        ERROR_SUCCESS | ERROR_MORE_DATA => {}
        other => return Err(io::Error::other(windows::core::Error::from(other))),
    }
    let mut buffer = vec![0u8; size as usize];
    let data = if buffer.is_empty() {
        None
    } else {
        Some(buffer.as_mut_ptr().cast())
    };
    // SAFETY: `buffer` is valid for `size` bytes and stays alive for the call.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &subkey,
            &name,
            RRF_RT_ANY,
            None,
            data,
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(io::Error::other(windows::core::Error::from(status)));
    }
    buffer.truncate(size as usize);
    Ok(Some(buffer))
}

/// Returns whether the highest-privilege task exists.
pub fn highest_task_enabled() -> io::Result<bool> {
    let detail = format!("name={TASK_NAME}");
    if skip_if_dry_run("ITaskService.GetTask", detail.clone()) {
        return Ok(false);
    }
    #[cfg(windows)]
    {
        use windows::{
            core::BSTR,
            Win32::System::{
                Com::{
                    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
                    COINIT_APARTMENTTHREADED,
                },
                TaskScheduler::{ITaskService, TaskScheduler},
                Variant::VARIANT,
            },
        };
        // SAFETY: COM initialization is balanced on this thread if successful.
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let uninitialize = initialized.is_ok();
        if !uninitialize && initialized.0 != 0x80010106_u32 as i32 {
            return Err(io_error(windows::core::Error::from(initialized)));
        }
        let result = (|| -> windows::core::Result<bool> {
            // SAFETY: the thread has COM initialized and the interfaces own their references.
            unsafe {
                let service: ITaskService =
                    CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
                let empty = VARIANT::default();
                service.Connect(&empty, &empty, &empty, &empty)?;
                let folder = service.GetFolder(&BSTR::from("\\"))?;
                match folder.GetTask(&BSTR::from(TASK_NAME)) {
                    Ok(_) => Ok(true),
                    Err(err) if err.code().0 == 0x80070002_u32 as i32 => Ok(false),
                    Err(err) => Err(err),
                }
            }
        })();
        if uninitialize {
            // SAFETY: balances the successful initialization on this thread.
            unsafe { CoUninitialize() };
        }
        let enabled = result.map_err(io_error)?;
        applied().record("ITaskService.GetTask", detail);
        Ok(enabled)
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }
}

/// Register a highest-privilege logon task for the current user, or remove it.
/// The caller is responsible for arranging any privileges required by Windows.
pub fn set_highest_task(path: &str, enabled: bool) -> io::Result<()> {
    validate(path)?;
    let detail =
        format!("name={TASK_NAME} path={path:?} trigger=logon runlevel=highest enabled={enabled}");
    if skip_if_dry_run("ITaskService", detail.clone()) {
        return Ok(());
    }
    #[cfg(windows)]
    {
        use windows::{
            core::{Interface, BSTR},
            Win32::System::{
                Com::{
                    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
                    COINIT_APARTMENTTHREADED,
                },
                TaskScheduler::{
                    IExecAction, ILogonTrigger, ITaskService, TaskScheduler, TASK_ACTION_EXEC,
                    TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN, TASK_RUNLEVEL_HIGHEST,
                    TASK_TRIGGER_LOGON,
                },
                Variant::VARIANT,
            },
        };
        // SAFETY: COM is initialized on this thread and balanced when initialization succeeds.
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let uninitialize = initialized.is_ok();
        // RPC_E_CHANGED_MODE means COM is already initialized in another apartment model.
        if !uninitialize && initialized.0 != 0x80010106_u32 as i32 {
            return Err(io_error(windows::core::Error::from(initialized)));
        }
        let result = (|| -> windows::core::Result<()> {
            // SAFETY: COM is initialized; all interfaces and input values remain valid for each call.
            unsafe {
                let service: ITaskService =
                    CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
                let empty = VARIANT::default();
                service.Connect(&empty, &empty, &empty, &empty)?;
                let folder = service.GetFolder(&BSTR::from("\\"))?;
                let name = BSTR::from(TASK_NAME);
                if !enabled {
                    match folder.DeleteTask(&name, 0) {
                        Ok(()) => return Ok(()),
                        Err(err) if err.code().0 == 0x80070002_u32 as i32 => return Ok(()),
                        Err(err) => return Err(err),
                    }
                }
                let definition = service.NewTask(0)?;
                let principal = definition.Principal()?;
                let user = BSTR::from(format!(
                    "{}\\{}",
                    service.ConnectedDomain()?,
                    service.ConnectedUser()?
                ));
                principal.SetUserId(&user)?;
                principal.SetLogonType(TASK_LOGON_INTERACTIVE_TOKEN)?;
                principal.SetRunLevel(TASK_RUNLEVEL_HIGHEST)?;
                let trigger: ILogonTrigger =
                    definition.Triggers()?.Create(TASK_TRIGGER_LOGON)?.cast()?;
                trigger.SetUserId(&user)?;
                let action: IExecAction = definition.Actions()?.Create(TASK_ACTION_EXEC)?.cast()?;
                action.SetPath(&BSTR::from(path))?;
                folder.RegisterTaskDefinition(
                    &name,
                    &definition,
                    TASK_CREATE_OR_UPDATE.0,
                    &empty,
                    &empty,
                    TASK_LOGON_INTERACTIVE_TOKEN,
                    &empty,
                )?;
                Ok(())
            }
        })();
        if uninitialize {
            // SAFETY: this balances the successful CoInitializeEx above on this thread.
            unsafe { CoUninitialize() };
        }
        result.map_err(io_error)?;
        applied().record("ITaskService", detail);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }
}

#[cfg(test)]
mod autostart_tests {
    use super::*;
    use crate::SideEffect;

    /// `StartupApproved\Run` blob for an entry the user has never toggled.
    const NEVER_TOGGLED: &[u8] = &[];
    /// Blob Explorer writes when the entry is enabled in Task Manager.
    const TASK_MANAGER_ON: &[u8] = &[0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    /// Blob Explorer writes when the entry is disabled in Task Manager.
    const TASK_MANAGER_OFF: &[u8] = &[0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

    #[test]
    fn registry_value_names_match_the_public_consts() {
        // The `w!` literals in `set_run_entry` are what really reach the registry.
        assert_eq!(RUN_VALUE_NAME, "Zug");
        assert_eq!(LEGACY_RUN_VALUE_NAME, "ZugLauncher");
        assert_ne!(RUN_VALUE_NAME, LEGACY_RUN_VALUE_NAME);
    }

    #[test]
    fn task_manager_flag_marks_the_entry_disabled() {
        assert!(!task_manager_disabled(NEVER_TOGGLED));
        assert!(!task_manager_disabled(TASK_MANAGER_ON));
        assert!(!task_manager_disabled(&[0x06]));
        assert!(task_manager_disabled(TASK_MANAGER_OFF));
        assert!(task_manager_disabled(&[0x07]));
        assert!(task_manager_disabled(&[0x09]));
    }

    #[test]
    fn any_live_run_entry_keeps_autostart_on() {
        assert!(!run_entries_enabled(&[None, None]));
        // Only the current value, never toggled → on.
        assert!(run_entries_enabled(&[Some(NEVER_TOGGLED), None]));
        // Task Manager shows the entry as On.
        assert!(run_entries_enabled(&[Some(TASK_MANAGER_ON), None]));
        // Task Manager shows the entry as Off.
        assert!(!run_entries_enabled(&[Some(TASK_MANAGER_OFF), None]));
        // Both entries switched off.
        assert!(!run_entries_enabled(&[
            Some(TASK_MANAGER_OFF),
            Some(TASK_MANAGER_OFF)
        ]));
        // Legacy entry still live while the current one is off → still starts.
        assert!(run_entries_enabled(&[
            Some(TASK_MANAGER_OFF),
            Some(TASK_MANAGER_ON)
        ]));
        // Legacy entry only, never toggled.
        assert!(run_entries_enabled(&[None, Some(NEVER_TOGGLED)]));
    }

    #[test]
    fn dry_run_logs_both_run_values_and_reports_off() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();
        let prior_flag = crate::lab_mode() && !prior_env;
        crate::set_lab_mode(true);
        crate::log().clear();

        set_run_entry(r"C:\Program Files\Zug\zug.exe", true).expect("dry-run enable");
        set_run_entry(r"C:\Program Files\Zug\zug.exe", false).expect("dry-run disable");
        assert!(!run_entry_enabled().expect("dry-run query"));

        let intents: Vec<SideEffect> = crate::log()
            .entries()
            .into_iter()
            .filter(|effect| {
                matches!(
                    effect.api.as_str(),
                    "RegSetValueExW" | "RegDeleteValueW" | "RegGetValueW"
                )
            })
            .collect();
        let run = r#"HKCU\Software\Microsoft\Windows\CurrentVersion\Run value=Zug command="C:\Program Files\Zug\zug.exe""#;
        assert_eq!(
            intents,
            vec![
                SideEffect::new(
                    "RegSetValueExW",
                    format!("{run} enabled=true legacy={LEGACY_RUN_VALUE_NAME}")
                ),
                SideEffect::new(
                    "RegDeleteValueW",
                    format!("{run} enabled=false legacy={LEGACY_RUN_VALUE_NAME}")
                ),
                SideEffect::new(
                    "RegGetValueW",
                    format!(
                        "HKCU\\{RUN_KEY} values={RUN_VALUE_NAME},{LEGACY_RUN_VALUE_NAME} startup_approved=HKCU\\{STARTUP_APPROVED_KEY}"
                    )
                ),
            ],
            "both directions must clear the legacy value and the query must read StartupApproved"
        );
        assert!(
            crate::applied().is_empty(),
            "lab must not touch the registry"
        );

        crate::log().clear();
        crate::set_lab_mode(prior_flag);
    }

    #[test]
    fn autostart_rejects_invalid_paths_before_any_side_effect() {
        assert_eq!(
            set_highest_task("", true).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            set_highest_task("bad\"path", false).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}
