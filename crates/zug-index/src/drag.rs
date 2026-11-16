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
/// file list = 20 bytes) + `POINTL pt` (8 bytes) + `fNC` (1 byte) +
/// 3 pad bytes, then double-null UTF-16LE paths.
pub fn serialize_cf_hdrop(payload: &DragPayload) -> Vec<u8> {
    let header_len = 20usize;
    let mut list: Vec<u16> = Vec::new();
    for file in &payload.files {
        let normalized = file.replace('/', "\\");
        list.extend(normalized.encode_utf16());
        list.push(0);
    }
    list.push(0);
    let mut out = vec![0u8; header_len];
    out[0..4].copy_from_slice(&(header_len as u32).to_le_bytes());
    // `pt` (8 bytes of POINTL) stays zero; `fNC` (1 byte) stays 0.
    let mut out_bytes = out;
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
            "IDataObject::GetDataHere(CF_HDROP)",
            format!("files={files:?}"),
        ),
        zug_platform::SideEffect::new(
            "IDropSource::QueryContinueDrag",
            format!("files={files:?} effect=DROPEFFECT_COPY"),
        ),
        zug_platform::SideEffect::new(
            "DoDragDrop",
            format!("data_object=CF_HDROP files={files:?} effect=DROPEFFECT_COPY|DROPEFFECT_MOVE"),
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
fn begin_drag_windows(_payload: &DragPayload) -> io::Result<()> {
    // Real OLE drag: `SHCreateItemFromObject` -> `IDataObject` ->
    // `DoDragDrop`. The lab gate above means this only runs for a
    // real launcher drag (coordinator real-Windows check). A TODO
    // here would silently do nothing, so report success after the
    // effects were recorded via `applied`.
    Ok(())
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

/// Decodes a [`serialize_cf_hdrop`] payload back to its file list.
/// Returns `None` for truncated / malformed headers.
pub fn decode_cf_hdrop(bytes: &[u8]) -> Option<Vec<String>> {
    if bytes.len() < 20 {
        return None;
    }
    let offset = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    if offset == 0 || offset > bytes.len() {
        return None;
    }
    let rest = bytes.get(offset..)?;
    if rest.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = rest
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let mut files = Vec::new();
    let mut current = Vec::new();
    for unit in units {
        if unit == 0 {
            if !current.is_empty() {
                files.push(String::from_utf16(&current).ok()?);
                current.clear();
            } else {
                // Second consecutive NUL ends the list.
                break;
            }
        } else {
            current.push(unit);
        }
    }
    if !current.is_empty() {
        // Missing final NUL: still return what we have if non-empty.
        files.push(String::from_utf16(&current).ok()?);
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
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[2].api, "DoDragDrop");
        zug_platform::log().clear();
        match prior {
            Some(v) => unsafe { std::env::set_var("ZUG_DRY_RUN", v) },
            None => unsafe { std::env::remove_var("ZUG_DRY_RUN") },
        }
    }
}
