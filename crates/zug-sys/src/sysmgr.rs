//! SYS-28 Open Task Manager / Restart Explorer.
//!
//! Open launches `taskmgr.exe` through the shell. Restart finds
//! every `explorer.exe` PID via the ToolHelp snapshot
//! (`CreateToolhelp32Snapshot` + `Process32First/Next`), terminates
//! it, and relaunches the shell with `ShellExecuteW`.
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

/// Restarts the Explorer shell: terminates every `explorer.exe` PID
/// and relaunches it. Returns the number of terminated PIDs.
///
/// Gated by the caller in `exec`; the kill and relaunch gate again
/// here so a direct call cannot touch processes or the shell in
/// dry-run.
#[cfg(windows)]
pub fn restart_explorer_native() -> std::io::Result<usize> {
    if zug_platform::skip_if_dry_run(
        "TerminateProcess",
        "process=explorer.exe signal=TerminateProcess pid=enumerate(CreateToolhelp32Snapshot, Process32First/Next)",
    ) {
        zug_platform::log().record_intent(
            "ShellExecuteW",
            "hwnd=NULL operation=open file=explorer.exe parameters empty directory=NULL show=SW_SHOWNORMAL",
        );
        return Ok(0);
    }
    let pids = explorer_pids_snapshot()?;
    let mut killed = 0usize;
    for pid in &pids {
        zug_platform::kill_process(*pid, 1)?;
        killed += 1;
    }
    if killed == 0 {
        return Err(std::io::Error::other("no explorer.exe process found"));
    }
    zug_platform::run_system_command("explorer.exe", "")?;
    Ok(killed)
}

#[cfg(not(windows))]
pub fn restart_explorer_native() -> std::io::Result<usize> {
    Err(unsupported())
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
}
