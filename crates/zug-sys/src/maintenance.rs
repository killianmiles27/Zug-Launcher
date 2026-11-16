//! SYS-27 Empty Clipboard / Clear Temp Files.
//!
//! Empty Clipboard owns the system clipboard for one call
//! (`OpenClipboard(NULL)` + `EmptyClipboard` + `CloseClipboard`).
//! Clear Temp Files deletes entries directly under the temp root
//! (`GetTempPathW`) without descending recursively; locked entries
//! are skipped so one busy file does not abort the whole clear.
//!
//! [`crate::exec`] gates every call through
//! [`zug_platform::skip_if_dry_run`] first, so lab/tests only ever
//! see the recorded [`crate::catalog::plan_effects`] rows; the
//! natives gate again so a direct call from a future shell path
//! cannot touch the clipboard or the temp root in dry-run (AGENTS.md
//! §2.4, LAB-09).

/// Whether `path` is safely under `temp_dir` for deletion.
///
/// Pure so the boundary is unit-testable: the path must be a child
/// of the temp root (or the root itself), never an ancestor, never
/// outside it. Uses `Path::starts_with` — the caller canonicalizes
/// or constructs both sides consistently (native builds both from
/// `GetTempPathW` + `FindFirstFileW` full paths).
pub fn is_temp_child(path: &std::path::Path, temp_dir: &std::path::Path) -> bool {
    if path == temp_dir {
        return true;
    }
    path.starts_with(temp_dir) && path.parent() == Some(temp_dir)
}

// ---------------------------------------------------------------------------
// Native (Windows, gated by the caller in `exec`).
// ---------------------------------------------------------------------------

#[cfg(not(windows))]
fn unsupported() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Unsupported, "Windows only")
}

/// Empty the system clipboard (`EmptyClipboard`).
///
/// Gated by the caller in `exec`; gates again here so a direct call
/// never touches the clipboard in dry-run.
#[cfg(windows)]
pub fn empty_clipboard_native() -> std::io::Result<()> {
    if zug_platform::skip_if_dry_run(
        "EmptyClipboard",
        "owner=current process(GetCurrentProcess) source=system clipboard",
    ) {
        return Ok(());
    }
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard};
    // SAFETY: `OpenClipboard(NULL)` owns the clipboard for this process
    // after it succeeds; `EmptyClipboard` is called only after a
    // successful open; `CloseClipboard` balances the open exactly once.
    if unsafe { OpenClipboard(None) }.is_err() {
        return Err(std::io::Error::last_os_error());
    }
    let emptied = unsafe { EmptyClipboard() };
    // SAFETY: balanced with the successful `OpenClipboard` above.
    unsafe {
        let _ = CloseClipboard();
    }
    if emptied.is_ok() {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(windows))]
pub fn empty_clipboard_native() -> std::io::Result<()> {
    Err(unsupported())
}

/// Clear `%TEMP%` entries safely and return the number removed.
///
/// Only entries directly under the temp root are acted on (files go
/// through `DeleteFileW`, directories through `RemoveDirectoryW`, so
/// only empty directories are taken). Per-entry failures are skipped
/// so locked files do not abort the clear. Gated by the caller in
/// `exec`; gates again here (dry-run returns `0` after recording the
/// intent).
#[cfg(windows)]
pub fn clear_temp_files_native() -> std::io::Result<usize> {
    if zug_platform::skip_if_dry_run(
        "DeleteFileW/RemoveDirectoryW",
        "directory=GetTempPathW(%TEMP%) scope=entries-only recursive=false skip-on-error=true",
    ) {
        return Ok(0);
    }
    clear_temp_dir_native()
}

#[cfg(windows)]
fn clear_temp_dir_native() -> std::io::Result<usize> {
    use windows::Win32::Foundation::MAX_PATH;
    use windows::Win32::Storage::FileSystem::{
        DeleteFileW, FindClose, FindFirstFileW, FindNextFileW, GetTempPathW, RemoveDirectoryW,
        FILE_ATTRIBUTE_DIRECTORY, WIN32_FIND_DATAW,
    };
    let mut buffer = vec![0u16; MAX_PATH as usize];
    // SAFETY: `buffer` is `MAX_PATH` WCHARs of out-storage for the temp path.
    let len = unsafe { GetTempPathW(Some(&mut buffer)) };
    if len == 0 || len as usize >= buffer.len() {
        return Err(std::io::Error::last_os_error());
    }
    buffer.truncate(len as usize);
    let temp_root = String::from_utf16_lossy(&buffer).to_owned();
    let temp_path = std::path::PathBuf::from(&temp_root);
    // `FindFirstFileW` pattern for direct children only.
    let pattern = format!(r"{}\*", temp_root.trim_end_matches('\\'));
    let pattern_wide: Vec<u16> = pattern.encode_utf16().chain(std::iter::once(0)).collect();
    let mut find_data = WIN32_FIND_DATAW::default();
    // SAFETY: `pattern_wide` is NUL-terminated and alive for the call;
    // `find_data` is valid out-storage for one match.
    let handle = match unsafe {
        FindFirstFileW(windows::core::PCWSTR(pattern_wide.as_ptr()), &mut find_data)
    } {
        Ok(handle) => handle,
        Err(_) => return Ok(0),
    };
    let mut removed = 0usize;
    loop {
        let name_len = find_data
            .cFileName
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(find_data.cFileName.len());
        let name = String::from_utf16_lossy(&find_data.cFileName[..name_len]).to_owned();
        if name != "." && name != ".." && !name.is_empty() {
            let full = temp_path.join(&name);
            if is_temp_child(&full, &temp_path) {
                let wide: Vec<u16> = full
                    .to_string_lossy()
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                let is_dir = (find_data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                // SAFETY: `wide` is NUL-terminated and alive for the call;
                // the target was just enumerated under the temp root and
                // re-checked with `is_temp_child` above.
                let outcome = if is_dir {
                    unsafe { RemoveDirectoryW(windows::core::PCWSTR(wide.as_ptr())) }
                } else {
                    unsafe { DeleteFileW(windows::core::PCWSTR(wide.as_ptr())) }
                };
                if outcome.is_ok() {
                    removed += 1;
                }
            }
        }
        // SAFETY: `handle` is open and `find_data` is valid out-storage.
        if unsafe { FindNextFileW(handle, &mut find_data) }.is_err() {
            break;
        }
    }
    // SAFETY: `handle` was returned by `FindFirstFileW` and is closed
    // exactly once here.
    unsafe {
        let _ = FindClose(handle);
    }
    Ok(removed)
}

#[cfg(not(windows))]
pub fn clear_temp_files_native() -> std::io::Result<usize> {
    Err(unsupported())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn only_direct_children_count_as_temp() {
        let temp = PathBuf::from(r"C:\Users\A\AppData\Local\Temp");
        assert!(is_temp_child(&temp, &temp));
        assert!(is_temp_child(&temp.join("a.tmp"), &temp));
        assert!(is_temp_child(&temp.join("dir"), &temp));
        assert!(!is_temp_child(&temp.join("dir").join("nested.tmp"), &temp));
        assert!(!is_temp_child(&PathBuf::from(r"C:\Windows"), &temp));
        assert!(!is_temp_child(&PathBuf::from(r"C:\Users"), &temp));
    }

    #[test]
    fn deletable_filter_keeps_only_direct_children() {
        let temp = PathBuf::from(r"C:\Temp");
        let entries = [
            temp.join("keep.tmp"),
            temp.join("sub").join("drop.tmp"),
            PathBuf::from(r"D:\other.tmp"),
        ];
        let kept: Vec<_> = entries
            .iter()
            .filter(|entry| is_temp_child(entry, &temp))
            .cloned()
            .collect();
        assert_eq!(kept, vec![temp.join("keep.tmp")]);
    }
}
