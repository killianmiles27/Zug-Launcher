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
/// `GetTempPathW` + `GetFullPathNameW` full paths via `OsString`,
/// preserving UTF-16 without lossy conversion).
pub fn is_temp_child(path: &std::path::Path, temp_dir: &std::path::Path) -> bool {
    if path == temp_dir {
        return true;
    }
    path.starts_with(temp_dir) && path.parent() == Some(temp_dir)
}

/// Whether `path` is a filesystem root (`C:\`, `\\server\share\`).
///
/// A root has a root directory but no parent and no file name.
pub fn is_filesystem_root(path: &std::path::Path) -> bool {
    path.parent().is_none() && path.components().next().is_some()
}

/// Whether `path` is under `root` (or equals it), case-insensitively
/// on Windows semantics. Pure for testing; the native path passes
/// canonicalized absolute paths so prefix comparison is sound.
pub fn is_at_or_under(path: &std::path::Path, root: &std::path::Path) -> bool {
    let path_text = path.to_string_lossy().to_lowercase();
    let root_text = root.to_string_lossy().to_lowercase();
    path_text == root_text || path_text.starts_with(&format!("{root_text}\\"))
}

/// Whether `attributes` (from `WIN32_FIND_DATAW.dwFileAttributes`)
/// mark a reparse point (junction/symlink). Reparse points must be
/// skipped, never followed or recursed into.
pub fn is_reparse_point(attributes: u32) -> bool {
    (attributes & 0x400) != 0
}

/// Validates a canonicalized temp root before any deletion.
///
/// Rejects empty/relative paths, filesystem roots, the system
/// directory and anything at or under the system root, and the
/// user-profile root. Callers pass canonicalized absolute paths
/// (from `GetFullPathNameW`); `system_root` is the parent of
/// `GetSystemDirectoryW` (e.g. `C:\Windows` for `C:\Windows\System32`)
/// and `profile_root` is `%USERPROFILE%`.
pub fn validate_temp_root(
    temp_root: &std::path::Path,
    system_root: &std::path::Path,
    profile_root: &std::path::Path,
) -> Result<(), &'static str> {
    if temp_root.as_os_str().is_empty() {
        return Err("temp root is empty");
    }
    if !temp_root.is_absolute() {
        return Err("temp root must be absolute");
    }
    if is_filesystem_root(temp_root) {
        return Err("temp root must not be a filesystem root");
    }
    if is_at_or_under(temp_root, system_root) {
        return Err("temp root must not be at or under the system root");
    }
    if temp_root == profile_root {
        return Err("temp root must not be the user profile root");
    }
    Ok(())
}

/// Pure junction/reparse guard for one enumerated child: a direct
/// child that is a reparse point is skipped, never deleted or
/// recursed into. Returns `true` when the entry may be acted on.
pub fn is_safe_to_act_on(
    full_path: &std::path::Path,
    temp_dir: &std::path::Path,
    attributes: u32,
) -> bool {
    if is_reparse_point(attributes) {
        return false;
    }
    is_temp_child(full_path, temp_dir)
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
    // `OpenClipboard(NULL)` with a NULL owner window is valid here:
    // the call only empties the clipboard (it does not set owned
    // clipboard data, which would require a window owner). It owns
    // the clipboard for this process until `CloseClipboard`.
    // SAFETY: open, empty, and close are balanced exactly once each;
    // failures surface as `Err`.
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
        "directory=GetTempPathW(%TEMP%) canonicalize=GetFullPathNameW validate=abs+non-root+non-system+non-profile scope=entries-only recursive=false skip-reparse=true skip-on-error=true",
    ) {
        return Ok(0);
    }
    clear_temp_dir_native()
}

#[cfg(windows)]
fn clear_temp_dir_native() -> std::io::Result<usize> {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::Foundation::MAX_PATH;
    use windows::Win32::Storage::FileSystem::{
        DeleteFileW, FindClose, FindFirstFileW, FindNextFileW, GetFullPathNameW, GetTempPathW,
        RemoveDirectoryW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, WIN32_FIND_DATAW,
    };
    let mut raw = vec![0u16; MAX_PATH as usize];
    // SAFETY: `raw` is `MAX_PATH` WCHARs of out-storage for the temp path.
    let len = unsafe { GetTempPathW(Some(&mut raw)) };
    if len == 0 || len as usize >= raw.len() {
        return Err(std::io::Error::last_os_error());
    }
    raw.truncate(len as usize);
    // Canonicalize via `GetFullPathNameW` (handles `..`, `.`, and trailing
    // slashes). Wide paths are preserved end-to-end with `OsString`, never
    // lossy `String`.
    let mut canonical_wide = vec![0u16; MAX_PATH as usize];
    // SAFETY: `raw` is NUL-terminated and alive for the call; `canonical_wide`
    // is valid out-storage for the full path.
    let canonical_len = unsafe {
        GetFullPathNameW(
            windows::core::PCWSTR(raw.as_ptr()),
            Some(&mut canonical_wide),
            None,
        )
    };
    if canonical_len == 0 || canonical_len as usize >= canonical_wide.len() {
        return Err(std::io::Error::last_os_error());
    }
    canonical_wide.truncate(canonical_len as usize);
    // Trim a trailing backslash unless this is a root (`C:\`).
    if canonical_wide.len() > 1 && canonical_wide.ends_with(&[b'\\' as u16]) {
        canonical_wide.pop();
    }
    let temp_path = std::path::PathBuf::from(std::ffi::OsString::from_wide(&canonical_wide));
    let (system_root, profile_root) = protected_roots();
    validate_temp_root(&temp_path, &system_root, &profile_root)
        .map_err(|why| std::io::Error::other(why.to_string()))?;
    // `FindFirstFileW` pattern for direct children only, built as wide
    // units from the canonical buffer (no lossy intermediate).
    let mut pattern_wide = canonical_wide.clone();
    pattern_wide.push(b'\\' as u16);
    pattern_wide.push(b'*' as u16);
    pattern_wide.push(0);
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
        let name_wide = &find_data.cFileName[..name_len];
        if !name_wide.is_empty()
            && name_wide != [b'.' as u16]
            && name_wide != [b'.' as u16, b'.' as u16]
        {
            // Build the full child path as wide units from the canonical
            // buffer + name, then as `PathBuf` via `OsString` (lossless).
            let mut full_wide = canonical_wide.clone();
            full_wide.push(b'\\' as u16);
            full_wide.extend_from_slice(name_wide);
            let full_path = std::path::PathBuf::from(std::ffi::OsString::from_wide(&full_wide));
            let attributes = find_data.dwFileAttributes;
            // Never follow or delete reparse points (junctions/symlinks):
            // skip them entirely; the enumeration never recurses.
            let is_reparse = (attributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0;
            if is_safe_to_act_on(&full_path, &temp_path, attributes) && !is_reparse {
                let mut wide = full_wide.clone();
                wide.push(0);
                let is_dir = (attributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                // SAFETY: `wide` is NUL-terminated and alive for the call;
                // the target was just enumerated under the canonical root
                // and re-checked with `is_temp_child` + reparse guard.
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

/// System root + `%USERPROFILE%`.
///
/// Both are used only to refuse a maliciously-set `%TEMP%` that points
/// at a protected location. `GetSystemDirectoryW` lives under the
/// `Win32_System_SystemInformation` feature, which is not enabled in
/// this crate (Cargo.toml is outside the owned paths), so the system
/// root is read from `%SystemRoot%` (falling back to `C:\Windows`).
#[cfg(windows)]
fn protected_roots() -> (std::path::PathBuf, std::path::PathBuf) {
    let system_root = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    let profile_root = std::env::var_os("USERPROFILE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Users"));
    (system_root, profile_root)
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

    #[test]
    fn temp_root_rejects_protected_locations() {
        let system = PathBuf::from(r"C:\Windows");
        let profile = PathBuf::from(r"C:\Users\A");
        assert!(validate_temp_root(
            &PathBuf::from(r"C:\Users\A\AppData\Local\Temp"),
            &system,
            &profile
        )
        .is_ok());
        assert!(validate_temp_root(&PathBuf::from(r"C:\"), &system, &profile).is_err());
        assert!(validate_temp_root(&PathBuf::from(r"C:\Windows"), &system, &profile).is_err());
        assert!(
            validate_temp_root(&PathBuf::from(r"C:\Windows\System32"), &system, &profile).is_err()
        );
        assert!(validate_temp_root(&PathBuf::from(r"C:\Windows\Temp"), &system, &profile).is_err());
        assert!(validate_temp_root(&profile, &system, &profile).is_err());
        assert!(validate_temp_root(&PathBuf::from(""), &system, &profile).is_err());
        assert!(validate_temp_root(&PathBuf::from("relative\\temp"), &system, &profile).is_err());
    }

    #[test]
    fn reparse_points_are_never_safe_to_act_on() {
        let temp = PathBuf::from(r"C:\Users\A\AppData\Local\Temp");
        let file = temp.join("a.tmp");
        let dir = temp.join("dir");
        assert!(is_safe_to_act_on(&file, &temp, 0x20));
        assert!(!is_safe_to_act_on(&file, &temp, 0x400));
        // Directory + reparse (junction): must be skipped, never recursed.
        assert!(!is_safe_to_act_on(&dir, &temp, 0x10 | 0x400));
        assert!(is_reparse_point(0x400));
        assert!(!is_reparse_point(0x10));
    }

    #[test]
    fn filesystem_root_is_recognized() {
        // On any platform `C:\` has a root but no parent; on non-Windows
        // the path is still absolute with a root separator.
        let root = PathBuf::from(r"C:\");
        assert!(is_filesystem_root(&root));
        assert!(!is_filesystem_root(&PathBuf::from(r"C:\Temp")));
    }
}
