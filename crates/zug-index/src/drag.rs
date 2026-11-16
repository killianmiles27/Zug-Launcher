//! FILE-09 — Drag files out of launcher.
//!
//! Drag a result into Explorer/Discord/browser via
//! `DoDragDrop` + `IDataObject` (`CF_HDROP`). The payload serializes
//! to the `DROPFILES` format (double-null-terminated UTF-16 paths)
//! and the whole drag is gated behind `skip_if_dry_run` — lab never
//! starts a real drag.

/// One drag payload: the files being dragged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DragPayload {
    /// Full paths (backslashes).
    pub files: Vec<String>,
    /// Whether the drag carries folders (`DROPEFFECT_COPY` vs `MOVE`).
    pub has_folders: bool,
}

impl DragPayload {
    /// Single-file payload.
    pub fn single(path: impl Into<String>) -> Self {
        Self {
            files: vec![path.into()],
            has_folders: false,
        }
    }

    /// Multi-file payload.
    pub fn multi(files: Vec<String>, has_folders: bool) -> Self {
        Self { files, has_folders }
    }

    /// Total payload paths.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Build a payload from [`crate::entry::FileEntry`]s.
    pub fn from_entries(entries: &[crate::entry::FileEntry]) -> Self {
        let files = entries
            .iter()
            .map(|entry| entry.path_string())
            .collect::<Vec<_>>();
        let has_folders = entries.iter().any(|entry| entry.is_dir());
        Self { files, has_folders }
    }
}

/// Serializes to `CF_HDROP` (`DROPFILES`): `u32 pFiles` (offset to
/// file list = 20 bytes) + `POINTL pt` (8 bytes) + `fNC` (4 bytes) +
/// `fWide` (4 bytes, 1 = UTF-16), then double-null UTF-16LE paths.
pub fn serialize_cf_hdrop(payload: &DragPayload) -> Vec<u8> {
    let header_len = 20usize;
    let mut list: Vec<u16> = Vec::new();
    for file in &payload.files {
        let normalized = file.replace('/', "\\");
        list.extend(normalized.encode_utf16());
        list.push(0);
    }
    list.push(0);
    let mut out_bytes = vec![0u8; header_len];
    out_bytes[0..4].copy_from_slice(&(header_len as u32).to_le_bytes());
    out_bytes[4..12].copy_from_slice(&[0u8; 8]); // POINTL pt = (0, 0)
    out_bytes[12..16].copy_from_slice(&0u32.to_le_bytes()); // fNC = FALSE
    out_bytes[16..20].copy_from_slice(&1u32.to_le_bytes()); // fWide = TRUE
    for unit in list {
        out_bytes.extend_from_slice(&unit.to_le_bytes());
    }
    out_bytes
}

/// The exact SideEffects a real drag performs.
pub fn drag_effects(payload: &DragPayload) -> Vec<zug_platform::SideEffect> {
    let files = payload.files.join(";");
    vec![
        zug_platform::SideEffect::new(
            "CIDLData_CreateFromIDArray",
            format!("files={files:?} format=CFSTR_SHELLIDLIST"),
        ),
        zug_platform::SideEffect::new(
            "SHDoDragDrop",
            format!("data_object=shellidlist files={files:?} effect=DROPEFFECT_COPY"),
        ),
    ]
}

/// Starts the drag: dry-run gated (lab/tests record intents only).
pub fn begin_drag(payload: &DragPayload) -> io::Result<()> {
    for effect in drag_effects(payload) {
        if zug_platform::skip_if_dry_run(effect.api.clone(), effect.detail.clone()) {
            continue;
        }
        // Non-dry-run Windows would call `DoDragDrop` here via the
        // COM `IDataObject` helper below; a non-Windows build reports
        // `Unsupported` after the gate (lab never reaches it).
        #[cfg(windows)]
        {
            return begin_drag_windows(payload);
        }
        #[cfg(not(windows))]
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "drag requires Windows",
            ));
        }
    }
    Ok(())
}

#[cfg(windows)]
/// RAII PIDL guard: frees with `ILFree` on drop, including error paths.
struct PidGuard {
    pidls: Vec<*mut windows::Win32::UI::Shell::Common::ITEMIDLIST>,
}

#[cfg(windows)]
impl PidGuard {
    fn new() -> Self {
        Self { pidls: Vec::new() }
    }
}

#[cfg(windows)]
impl Drop for PidGuard {
    fn drop(&mut self) {
        for pidl in self.pidls.drain(..) {
            if !pidl.is_null() {
                // SAFETY: every entry is an ILCreateFromPathW allocation.
                unsafe {
                    windows::Win32::UI::Shell::ILFree(Some(pidl));
                }
            }
        }
    }
}

#[cfg(windows)]
/// RAII OLE guard: calls `OleUninitialize` on drop, but only when
/// constructed after a successful `OleInitialize` (`S_OK`/`S_FALSE`).
struct OleGuard;

#[cfg(windows)]
impl Drop for OleGuard {
    fn drop(&mut self) {
        // SAFETY: balances the successful OleInitialize in begin_drag_windows.
        unsafe {
            windows::Win32::System::Ole::OleUninitialize();
        }
    }
}

/// Whether an `OleInitialize` result means success (`S_OK`/`S_FALSE`).
#[cfg(windows)]
fn ole_initialized(hr: &windows::core::Result<()>) -> bool {
    hr.is_ok()
}

#[cfg(windows)]
fn begin_drag_windows(payload: &DragPayload) -> io::Result<()> {
    use windows::Win32::System::Ole::OleInitialize;
    if payload.files.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "drag payload is empty",
        ));
    }
    // SAFETY: on failure we return before constructing the guard, so
    // OleUninitialize is never called for a failed initialization.
    let hr = unsafe { OleInitialize(None) };
    if !ole_initialized(&hr) {
        return Err(io::Error::other(format!("OleInitialize failed: {hr:?}")));
    }
    let _ole = OleGuard;
    begin_drag_inner(payload)
}

#[cfg(windows)]
fn begin_drag_inner(payload: &DragPayload) -> io::Result<()> {
    use windows::core::HSTRING;
    use windows::Win32::System::Ole::DROPEFFECT_COPY;
    use windows::Win32::UI::Shell::{
        CIDLData_CreateFromIDArray, ILCreateFromPathW, ILFindLastID, SHDoDragDrop,
    };
    // Create an absolute PIDL per file (freed by the guard on every path,
    // including CIDLData errors via `?`).
    let mut guard = PidGuard::new();
    for file in &payload.files {
        // SAFETY: `file_h` outlives the call.
        let file_h = HSTRING::from(file.as_str());
        let file_pidl = unsafe { ILCreateFromPathW(&file_h) };
        if file_pidl.is_null() {
            return Err(io::Error::other(format!(
                "ILCreateFromPathW failed for {file:?}"
            )));
        }
        guard.pidls.push(file_pidl);
    }
    // Single shared parent -> folder + relative children; mixed parents
    // -> null parent + absolute PIDLs (documented CIDLData alternative).
    let parents: Vec<String> = payload
        .files
        .iter()
        .map(|file| crate::entry::parent_dir_of(file))
        .collect();
    let same_parent = parents.iter().all(|parent| *parent == parents[0]);
    if same_parent && !parents[0].is_empty() {
        // SAFETY: `folder_h` outlives the call.
        let folder_h = HSTRING::from(parents[0].as_str());
        let folder_pidl = unsafe { ILCreateFromPathW(&folder_h) };
        if folder_pidl.is_null() {
            return Err(io::Error::other("ILCreateFromPathW failed for drag folder"));
        }
        // SAFETY: child pointers alias the absolute PIDLs; do not free.
        // (Folder PIDL joins the guard only after children are derived
        // from the per-file PIDLs, so the borrow order is safe.)
        let children: Vec<*const windows::Win32::UI::Shell::Common::ITEMIDLIST> = unsafe {
            guard
                .pidls
                .iter()
                .map(|&pidl| ILFindLastID(pidl) as *const _)
                .collect()
        };
        guard.pidls.push(folder_pidl);
        // SAFETY: reserved.
        let result = unsafe {
            let data = CIDLData_CreateFromIDArray(folder_pidl, Some(&children))
                .map_err(|err| io::Error::other(format!("CIDLData failed: {err}")))?;
            // Vista+ supplies a default IDropSource when passed None.
            SHDoDragDrop(
                None,
                &data,
                None::<&windows::Win32::System::Ole::IDropSource>,
                DROPEFFECT_COPY,
            )
            .map(|_effect| ())
            .map_err(|err| io::Error::other(format!("SHDoDragDrop failed: {err}")))
        };
        result
    } else {
        // SAFETY: null parent + absolute PIDLs (multi-folder drag).
        let absolute_refs: Vec<*const windows::Win32::UI::Shell::Common::ITEMIDLIST> =
            guard.pidls.iter().map(|&pidl| pidl as *const _).collect();
        let result = unsafe {
            let data = CIDLData_CreateFromIDArray(std::ptr::null(), Some(&absolute_refs))
                .map_err(|err| io::Error::other(format!("CIDLData failed: {err}")))?;
            SHDoDragDrop(
                None,
                &data,
                None::<&windows::Win32::System::Ole::IDropSource>,
                DROPEFFECT_COPY,
            )
            .map(|_effect| ())
            .map_err(|err| io::Error::other(format!("SHDoDragDrop failed: {err}")))
        };
        result
    }
}

use std::io;

/// Guarded native COM helper surface: the `IDataObject` + `IDropSource`
/// shape a real drag hosts (FILE-09). Pure descriptors (no COM
/// objects) so the guard is testable without OLE.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DragComShape {
    /// `DROPEFFECT_COPY | DROPEFFECT_MOVE`.
    pub effect: u32,
    /// Whether the payload carries folders.
    pub has_folders: bool,
}

/// The COM drag shape for `payload`.
pub fn com_shape(payload: &DragPayload) -> DragComShape {
    DragComShape {
        effect: 0x0000_0001 | 0x0000_0002, // COPY | MOVE
        has_folders: payload.has_folders,
    }
}

/// `DROPFILES` header size (`pFiles` + `pt` + `fNC` + `fWide`).
pub const DROPFILES_SIZE: usize = 20;

/// Decodes a [`serialize_cf_hdrop`] payload back to its file list.
/// Returns `None` for truncated / malformed headers: `pFiles` must be
/// at least [`DROPFILES_SIZE`], within the buffer and 2-byte aligned,
/// `fWide` selects UTF-16 (1) vs ANSI (0), and the list must end with
/// a double NUL.
pub fn decode_cf_hdrop(bytes: &[u8]) -> Option<Vec<String>> {
    if bytes.len() < DROPFILES_SIZE {
        return None;
    }
    let offset = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    if offset < DROPFILES_SIZE || offset > bytes.len() || !offset.is_multiple_of(2) {
        return None;
    }
    let f_wide = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let rest = bytes.get(offset..)?;
    if f_wide == 1 {
        decode_cf_hdrop_wide(rest)
    } else if f_wide == 0 {
        decode_cf_hdrop_ansi(rest)
    } else {
        None
    }
}

fn decode_cf_hdrop_wide(rest: &[u8]) -> Option<Vec<String>> {
    if !rest.len().is_multiple_of(2) {
        return None;
    }
    let units: Vec<u16> = rest
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    // Require a double-NUL terminator at the end.
    if units.len() < 2 || units[units.len() - 2] != 0 || units[units.len() - 1] != 0 {
        return None;
    }
    let mut files = Vec::new();
    let mut current = Vec::new();
    for unit in units {
        if unit == 0 {
            if !current.is_empty() {
                files.push(String::from_utf16(&current).ok()?);
                current.clear();
            } else if !files.is_empty() {
                break;
            } else {
                // Leading NUL is not a valid list.
                return None;
            }
        } else {
            current.push(unit);
        }
    }
    if !current.is_empty() {
        return None;
    }
    Some(files)
}

fn decode_cf_hdrop_ansi(rest: &[u8]) -> Option<Vec<String>> {
    // Require a double-NUL terminator at the end.
    if rest.len() < 2 || rest[rest.len() - 2] != 0 || rest[rest.len() - 1] != 0 {
        return None;
    }
    let mut files = Vec::new();
    let mut current: Vec<u8> = Vec::new();
    for &byte in rest {
        if byte == 0 {
            if !current.is_empty() {
                files.push(String::from_utf8(std::mem::take(&mut current)).ok()?);
            } else if !files.is_empty() {
                break;
            } else {
                return None;
            }
        } else {
            current.push(byte);
        }
    }
    if !current.is_empty() {
        return None;
    }
    Some(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cf_hdrop_serial_round_trip_double_null() {
        let payload = DragPayload::multi(
            vec![
                r"C:\Users\dev\Documents\invoice-2025-01.pdf".to_owned(),
                r"C:\Users\dev\Desktop\screenshot-2026.png".to_owned(),
            ],
            false,
        );
        let bytes = serialize_cf_hdrop(&payload);
        // Header is 20 bytes; payload ends with two UTF-16 NULs.
        assert!(bytes.len() > 20);
        assert_eq!(bytes[bytes.len() - 4..], [0, 0, 0, 0]);
        let decoded = decode_cf_hdrop(&bytes).expect("decode");
        assert_eq!(decoded, payload.files);
    }

    #[test]
    fn single_file_payload_and_com_shape() {
        let payload = DragPayload::single(r"C:\Users\dev\Documents\notes.md");
        assert_eq!(payload.len(), 1);
        let shape = com_shape(&payload);
        assert_eq!(shape.effect, 0x3);
        assert!(!shape.has_folders);
        let folders = DragPayload::multi(vec![r"C:\Users\dev\Documents".to_owned()], true);
        assert!(com_shape(&folders).has_folders);
    }

    #[test]
    fn truncated_cf_hdrop_is_rejected() {
        assert_eq!(decode_cf_hdrop(&[]), None);
        assert_eq!(decode_cf_hdrop(&[0, 0, 0]), None);
        assert_eq!(decode_cf_hdrop(&[0x99, 0, 0, 0]), None);
        // pFiles < 20, misaligned, or out of bounds.
        let mut short = serialize_cf_hdrop(&DragPayload::single(r"C:\a.txt"));
        short[0..4].copy_from_slice(&(16u32).to_le_bytes());
        assert_eq!(decode_cf_hdrop(&short), None);
        let mut misaligned = serialize_cf_hdrop(&DragPayload::single(r"C:\a.txt"));
        misaligned[0..4].copy_from_slice(&(21u32).to_le_bytes());
        assert_eq!(decode_cf_hdrop(&misaligned), None);
        // Missing double-NUL termination (truncated last unit).
        let payload = DragPayload::single(r"C:\a.txt");
        let mut bytes = serialize_cf_hdrop(&payload);
        bytes.truncate(bytes.len() - 2);
        assert_eq!(decode_cf_hdrop(&bytes), None);
        // Unknown fWide value.
        let mut fwide = serialize_cf_hdrop(&payload);
        fwide[16..20].copy_from_slice(&(7u32).to_le_bytes());
        assert_eq!(decode_cf_hdrop(&fwide), None);
    }

    #[test]
    fn cf_hdrop_sets_fwide_and_decodes_ansi() {
        let payload = DragPayload::single(r"C:\Users\dev\notes.md");
        let bytes = serialize_cf_hdrop(&payload);
        assert_eq!(&bytes[16..20], &1u32.to_le_bytes());
        assert_eq!(&bytes[0..4], &20u32.to_le_bytes());
        // ANSI (fWide = 0) round-trips when double-NUL terminated.
        let ansi_text = b"C:\\Users\\dev\\notes.md\0\0";
        let mut ansi = vec![0u8; 20];
        ansi[0..4].copy_from_slice(&(20u32).to_le_bytes());
        ansi.extend_from_slice(ansi_text);
        assert_eq!(
            decode_cf_hdrop(&ansi),
            Some(vec![r"C:\Users\dev\notes.md".to_owned()])
        );
    }

    #[test]
    fn drag_is_dry_run_gated_and_records_every_effect() {
        let _guard = crate::DRY_RUN_TEST_LOCK.lock().expect("lock");
        let prior = std::env::var_os("ZUG_DRY_RUN");
        unsafe { std::env::set_var("ZUG_DRY_RUN", "1") };
        zug_platform::log().clear();
        let payload = DragPayload::single(r"C:\Users\dev\Documents\notes.md");
        begin_drag(&payload).expect("dry-run drag");
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].api, "SHDoDragDrop");
        zug_platform::log().clear();
        match prior {
            Some(v) => unsafe { std::env::set_var("ZUG_DRY_RUN", v) },
            None => unsafe { std::env::remove_var("ZUG_DRY_RUN") },
        }
    }
}
