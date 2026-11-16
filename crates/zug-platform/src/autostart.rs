//! Safe, dry-run aware Windows login registration helpers.
use crate::{applied, skip_if_dry_run};
use std::io;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "ZugLauncher";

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
pub fn set_run_entry(path: &str, enabled: bool) -> io::Result<()> {
    validate(path)?;
    let api = if enabled {
        "RegSetValueExW"
    } else {
        "RegDeleteValueW"
    };
    let detail = format!("HKCU\\{RUN_KEY} value={NAME} command=\"{path}\" enabled={enabled}");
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
        .ok()
        .map_err(io::Error::other)?;
        let result = if enabled {
            let value: Vec<u8> = format!("\"{path}\"\0")
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            // SAFETY: key is open, name is terminated and bytes contain a terminated UTF-16 string.
            unsafe { RegSetValueExW(key, w!("ZugLauncher"), None, REG_SZ, Some(&value)) }
        } else {
            // SAFETY: key is open and the value name is terminated.
            unsafe { RegDeleteValueW(key, w!("ZugLauncher")) }
        };
        // SAFETY: key was successfully opened above and is closed once.
        unsafe {
            let _ = RegCloseKey(key);
        }
        if result != ERROR_FILE_NOT_FOUND || enabled {
            result.ok().map_err(io::Error::other)?;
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

/// Returns whether the Run entry exists; lab always returns false without reading the registry.
pub fn run_entry_enabled() -> io::Result<bool> {
    let detail = format!("HKCU\\{RUN_KEY} value={NAME}");
    if skip_if_dry_run("RegQueryValueExW", detail.clone()) {
        return Ok(false);
    }
    #[cfg(windows)]
    {
        use windows::{
            core::w,
            Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::Registry::*},
        };
        let mut key = HKEY::default();
        // SAFETY: constant path and valid output pointer.
        let open = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
                None,
                KEY_QUERY_VALUE,
                &mut key,
            )
        };
        if open == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        open.ok().map_err(io::Error::other)?;
        let mut size = 0;
        // SAFETY: open key and valid size output pointer.
        let result =
            unsafe { RegQueryValueExW(key, w!("ZugLauncher"), None, None, None, Some(&mut size)) };
        // SAFETY: key was opened above.
        unsafe {
            let _ = RegCloseKey(key);
        }
        if result == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        result.ok().map_err(io::Error::other)?;
        applied().record("RegQueryValueExW", detail);
        Ok(true)
    }
    #[cfg(not(windows))]
    {
        let _ = detail;
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }
}

/// Returns whether the highest-privilege task exists.
pub fn highest_task_enabled() -> io::Result<bool> {
    let detail = format!("name={NAME}");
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
            return Err(io::Error::other(windows::core::Error::from(initialized)));
        }
        let result = (|| -> windows::core::Result<bool> {
            // SAFETY: the thread has COM initialized and the interfaces own their references.
            unsafe {
                let service: ITaskService =
                    CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
                let empty = VARIANT::default();
                service.Connect(&empty, &empty, &empty, &empty)?;
                let folder = service.GetFolder(&BSTR::from("\\"))?;
                match folder.GetTask(&BSTR::from(NAME)) {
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
        let enabled = result.map_err(io::Error::other)?;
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
        format!("name={NAME} path={path:?} trigger=logon runlevel=highest enabled={enabled}");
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
            return Err(io::Error::other(windows::core::Error::from(initialized)));
        }
        let result = (|| -> windows::core::Result<()> {
            // SAFETY: COM is initialized; all interfaces and input values remain valid for each call.
            unsafe {
                let service: ITaskService =
                    CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
                let empty = VARIANT::default();
                service.Connect(&empty, &empty, &empty, &empty)?;
                let folder = service.GetFolder(&BSTR::from("\\"))?;
                let name = BSTR::from(NAME);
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
        result.map_err(io::Error::other)?;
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
