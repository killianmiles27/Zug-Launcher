//! SYS-28 Open Task Manager / Restart Explorer.
//!
//! Open launches `taskmgr.exe` through the shell. Restart finds
//! every `explorer.exe` PID via the ToolHelp snapshot
//! (`CreateToolhelp32Snapshot` + `Process32First/Next`), validates each
//! candidate is really the shell (`QueryFullProcessImageNameW` equals
//! `%SystemRoot%\explorer.exe` case-insensitively) in the caller's
//! session (`ProcessIdToSessionId`), terminates it, waits for the
//! handle (`WaitForSingleObject`), and relaunches the shell from the
//! trusted `%SystemRoot%\explorer.exe` path even when no explorer was
//! running or a kill/wait failed.
//!
//! [`crate::exec`] gates every call through
//! [`zug_platform::skip_if_dry_run`] first, so lab/tests only ever
//! see the recorded [`crate::catalog::plan_effects`] rows; the
//! natives gate again so a direct call from a future shell path
//! cannot touch processes or the shell in dry-run (AGENTS.md §2.4,
//! LAB-09).

/// Whether `image_name` is the Explorer shell (`explorer.exe`).
pub fn is_explorer_image(image_name: &str) -> bool {
    image_name.eq_ignore_ascii_case("explorer.exe")
}

/// Whether `image_path` is the trusted Explorer shell under `system_root`
/// (`<system_root>\explorer.exe`), case-insensitively (Windows paths).
///
/// Pure so the boundary is unit-testable without opening processes.
pub fn is_trusted_explorer_path(image_path: &str, system_root: &str) -> bool {
    let expected = format!("{}\\explorer.exe", system_root.trim_end_matches('\\'));
    image_path.eq_ignore_ascii_case(&expected)
}

/// Whether two session IDs match (same interactive session).
pub fn is_same_session(a: u32, b: u32) -> bool {
    a == b
}

/// Picks Explorer PIDs from a snapshot table of `(pid, image)`.
pub fn explorer_pids(snapshot: &[(u32, &str)]) -> Vec<u32> {
    snapshot
        .iter()
        .filter(|(_, image)| is_explorer_image(image))
        .map(|(pid, _)| *pid)
        .collect()
}

// ---------------------------------------------------------------------------
// Native (Windows, gated by the caller in `exec`).
// ---------------------------------------------------------------------------

#[cfg(not(windows))]
fn unsupported() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Unsupported, "Windows only")
}

/// Opens Task Manager (`taskmgr.exe`).
///
/// Gated by the caller in `exec`; the launch itself records its own
/// dry-run intent through `run_system_command`.
#[cfg(windows)]
pub fn open_task_manager_native() -> std::io::Result<()> {
    zug_platform::run_system_command("taskmgr.exe", "")
}

#[cfg(not(windows))]
pub fn open_task_manager_native() -> std::io::Result<()> {
    Err(unsupported())
}

/// Restarts the Explorer shell: terminates the validated `explorer.exe`
/// PID(s) (image + session checked, handles waited) and relaunches it
/// from the trusted `%SystemRoot%\explorer.exe` path. Returns the
/// number of terminated PIDs (may be `0` when no explorer was running;
/// the relaunch still happens).
///
/// Gated by the caller in `exec`; the kill and relaunch gate again
/// here so a direct call cannot touch processes or the shell in
/// dry-run.
#[cfg(windows)]
pub fn restart_explorer_native() -> std::io::Result<usize> {
    if zug_platform::skip_if_dry_run(
        "TerminateProcess",
        "process=explorer.exe signal=TerminateProcess pid=enumerate(CreateToolhelp32Snapshot, Process32First/Next) validate=image(%SystemRoot%\\explorer.exe)+session wait=WaitForSingleObject launch=%SystemRoot%\\explorer.exe",
    ) {
        zug_platform::log().record_intent(
            "ShellExecuteW",
            "hwnd=NULL operation=open file=%SystemRoot%\\explorer.exe parameters empty directory=NULL show=SW_SHOWNORMAL",
        );
        return Ok(0);
    }
    let pids = explorer_pids_snapshot()?;
    let (killed, _first_error) = terminate_validated_explorers(&pids);
    // Always relaunch the shell from the trusted path, even when no
    // explorer was running or every kill/wait failed (recovery).
    launch_trusted_explorer()?;
    Ok(killed)
}

#[cfg(not(windows))]
pub fn restart_explorer_native() -> std::io::Result<usize> {
    Err(unsupported())
}

/// RAII wrapper closing a Win32 handle exactly once.
#[cfg(windows)]
struct Handle(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: `self.0` was opened by `OpenProcess` and is closed
        // exactly once here.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn ProcessIdToSessionId(dwprocessid: u32, psessionid: *mut u32) -> windows::core::BOOL;
}

/// Session ID for `pid` via `ProcessIdToSessionId` (hand-declared:
/// `Win32_System_RemoteDesktop` is not enabled in this crate).
#[cfg(windows)]
fn session_id_of(pid: u32) -> Option<u32> {
    let mut session = 0u32;
    // SAFETY: `session` is valid out-storage for one DWORD.
    let ok = unsafe { ProcessIdToSessionId(pid, &mut session as *mut u32) };
    if ok.0 != 0 {
        Some(session)
    } else {
        None
    }
}

/// Returns `%SystemRoot%` (e.g. `C:\Windows`). Falls back to `C:\Windows`
/// when the environment is unavailable.
#[cfg(windows)]
fn system_root_string() -> String {
    std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned())
}

/// Whether the open process handle is the trusted shell in the caller's
/// session (image path + session).
#[cfg(windows)]
fn is_validated_explorer(handle: windows::Win32::Foundation::HANDLE, pid: u32) -> bool {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::Threading::{QueryFullProcessImageNameW, PROCESS_NAME_WIN32};
    // Image path (wide, lossless).
    let mut buffer = vec![0u16; 1024];
    let mut size = buffer.len() as u32;
    // SAFETY: `buffer` is 1024 WCHARs; `size` is valid in/out storage;
    // `handle` is an open process handle.
    let queried = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut size as *mut u32,
        )
    };
    if queried.is_err() {
        return false;
    }
    let len = (size as usize).min(buffer.len());
    let image = std::ffi::OsString::from_wide(&buffer[..len]);
    let image_str = image.to_string_lossy().into_owned();
    if !is_trusted_explorer_path(&image_str, &system_root_string()) {
        return false;
    }
    // Same session as the caller.
    let current_pid = unsafe { windows::Win32::System::Threading::GetCurrentProcessId() };
    match (session_id_of(pid), session_id_of(current_pid)) {
        (Some(target), Some(current)) => is_same_session(target, current),
        _ => false,
    }
}

/// Terminates every validated explorer PID, waiting for each handle.
/// Individual failures are skipped (the count covers successes only);
/// the caller still relaunches the shell afterwards.
#[cfg(windows)]
fn terminate_validated_explorers(pids: &[u32]) -> (usize, Option<std::io::Error>) {
    use windows::Win32::Foundation::WAIT_OBJECT_0;
    use windows::Win32::System::Threading::{
        OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    };
    let current_pid = unsafe { windows::Win32::System::Threading::GetCurrentProcessId() };
    // Never terminate ourselves.
    let wanted: Vec<u32> = pids
        .iter()
        .copied()
        .filter(|pid| *pid != current_pid)
        .collect();
    let mut killed = 0usize;
    let mut first_error: Option<std::io::Error> = None;
    for pid in wanted {
        // SAFETY: `PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION |
        // PROCESS_SYNCHRONIZE` is the minimal set for validate + terminate
        // + wait; `pid` comes from the ToolHelp snapshot above.
        let opened = unsafe {
            OpenProcess(
                windows::Win32::System::Threading::PROCESS_ACCESS_RIGHTS(
                    PROCESS_TERMINATE.0
                        | PROCESS_QUERY_LIMITED_INFORMATION.0
                        | PROCESS_SYNCHRONIZE.0,
                ),
                false,
                pid,
            )
        };
        let handle = match opened {
            Ok(handle) => Handle(handle),
            Err(err) => {
                if first_error.is_none() {
                    first_error = Some(std::io::Error::other(err));
                }
                continue;
            }
        };
        if !is_validated_explorer(handle.0, pid) {
            continue;
        }
        // SAFETY: `handle` is an open process handle with
        // `PROCESS_TERMINATE`; exit code 1 is the conventional value.
        let terminated = unsafe { TerminateProcess(handle.0, 1) };
        if terminated.is_err() {
            if first_error.is_none() {
                first_error = Some(std::io::Error::last_os_error());
            }
            continue;
        }
        // SAFETY: `handle` is waitable (`PROCESS_SYNCHRONIZE`); 10 s bound.
        let wait = unsafe { WaitForSingleObject(handle.0, 10_000) };
        if wait != WAIT_OBJECT_0 {
            if first_error.is_none() {
                first_error = Some(std::io::Error::other("explorer wait timed out"));
            }
            continue;
        }
        killed += 1;
    }
    (killed, first_error)
}

/// Launches the trusted `%SystemRoot%\explorer.exe` path.
#[cfg(windows)]
fn launch_trusted_explorer() -> std::io::Result<()> {
    let system_root = system_root_string();
    let wide: Vec<u16> = format!("{}\\explorer.exe", system_root.trim_end_matches('\\'))
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    // SAFETY: `wide` is NUL-terminated and alive for the call; the verb is
    // a static string, args/dir are null, SW_SHOWNORMAL is well-formed.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize > 32 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(windows)]
fn explorer_pids_snapshot() -> std::io::Result<Vec<u32>> {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    // SAFETY: the snapshot handle is closed exactly once below; the entry
    // buffer is zero-initialized before each `Process32*` call and is
    // written by the OS only on success.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .map_err(std::io::Error::other)?;
    let mut pids = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok();
    while more {
        let name_len = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..name_len]);
        if is_explorer_image(&name) {
            pids.push(entry.th32ProcessID);
        }
        more = unsafe { Process32NextW(snapshot, &mut entry) }.is_ok();
    }
    // SAFETY: `snapshot` was returned by `CreateToolhelp32Snapshot` and is
    // closed exactly once here (even when no explorer was found).
    unsafe {
        let _ = windows::Win32::Foundation::CloseHandle(snapshot);
    }
    Ok(pids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_matching_is_case_insensitive() {
        assert!(is_explorer_image("explorer.exe"));
        assert!(is_explorer_image("EXPLORER.EXE"));
        assert!(!is_explorer_image("explorer"));
        assert!(!is_explorer_image("searchhost.exe"));
    }

    #[test]
    fn pids_select_only_explorer() {
        let snapshot = [
            (100u32, "explorer.exe"),
            (200, "chrome.exe"),
            (300, "Explorer.exe"),
        ];
        assert_eq!(explorer_pids(&snapshot), vec![100, 300]);
        assert!(explorer_pids(&[]).is_empty());
    }

    #[test]
    fn trusted_path_is_systemroot_explorer_only() {
        assert!(is_trusted_explorer_path(
            r"C:\Windows\explorer.exe",
            r"C:\Windows"
        ));
        assert!(is_trusted_explorer_path(
            r"c:\windows\EXPLORER.EXE",
            r"C:\Windows"
        ));
        assert!(!is_trusted_explorer_path(
            r"C:\Temp\explorer.exe",
            r"C:\Windows"
        ));
        assert!(!is_trusted_explorer_path(
            r"C:\Windows\System32\explorer.exe",
            r"C:\Windows"
        ));
        assert!(!is_trusted_explorer_path("explorer.exe", r"C:\Windows"));
    }

    #[test]
    fn same_session_requires_equal_ids() {
        assert!(is_same_session(1, 1));
        assert!(!is_same_session(1, 2));
        assert!(!is_same_session(0, 1));
    }
}
