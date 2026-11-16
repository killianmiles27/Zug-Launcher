//! FILE-01 — pure NTFS USN record buffer parser.
//!
//! `FSCTL_ENUM_USN_DATA` returns a stream of `USN_RECORD_V2` records and
//! `FSCTL_READ_USN_JOURNAL` returns a stream of `USN_RECORD_V3` records.
//! Both are length-prefixed binary records with a UTF-16LE file name.
//! The parser below is pure (no Win32, no heap beyond the decoded name)
//! so it is tested on synthetic fixture buffers in unit tests — lab and
//! tests never open `\\.\C:` (AGENTS.md §2.3/§2.4).
//!
//! Layout (little-endian, offsets in bytes):
//! ```text
//! V2: 0: u32 RecordLength | 4: u16 MajorVersion | 6: u16 MinorVersion
//!     8: u64 FileReferenceNumber | 16: u64 ParentReferenceNumber
//!     24: i64 Usn | 32: i64 TimeStamp (FILETIME) | 40: u32 Reason
//!     44: u32 SourceInfo | 48: u32 SecurityId | 52: u32 FileAttributes
//!     56: u16 FileNameLength | 58: u16 FileNameOffset
//!     60: FileName (UTF-16LE)
//! V3: same prefix but 8: u64 FileReferenceNumber, 16: u64 ParentRef, ...,
//!     60: u16 FileNameLength | 62: u16 FileNameOffset (V3 shifts by 2
//!     because the header is 64 bytes: FileName starts at 64).
//! ```
//! Minor differences are handled per major version; unknown majors are
//! rejected rather than guessed (spec ownership: the parser wins over
//! silent deviation).

use std::collections::HashMap;

/// NTFS root directory FRN (`.` of every volume).
pub const ROOT_FRN: u64 = 5;

/// `USN_REASON_DATA_OVERWRITE`.
pub const USN_REASON_DATA_OVERWRITE: u32 = 0x0000_0001;
/// `USN_REASON_DATA_EXTEND`.
pub const USN_REASON_DATA_EXTEND: u32 = 0x0000_0002;
/// `USN_REASON_DATA_TRUNCATION`.
pub const USN_REASON_DATA_TRUNCATION: u32 = 0x0000_0004;
/// `USN_REASON_NAMED_DATA_OVERWRITE`.
pub const USN_REASON_NAMED_DATA_OVERWRITE: u32 = 0x0000_0010;
/// `USN_REASON_NAMED_DATA_EXTEND`.
pub const USN_REASON_NAMED_DATA_EXTEND: u32 = 0x0000_0020;
/// `USN_REASON_NAMED_DATA_TRUNCATION`.
pub const USN_REASON_NAMED_DATA_TRUNCATION: u32 = 0x0000_0040;
/// `USN_REASON_FILE_CREATE`.
pub const USN_REASON_FILE_CREATE: u32 = 0x0000_0100;
/// `USN_REASON_FILE_DELETE`.
pub const USN_REASON_FILE_DELETE: u32 = 0x0000_0200;
/// `USN_REASON_CLOSE_CREATE`.
pub const USN_REASON_CLOSE_CREATE: u32 = 0x0000_0400;
/// `USN_REASON_CLOSE_MODIFY`.
pub const USN_REASON_CLOSE_MODIFY: u32 = 0x0000_0800;
/// `USN_REASON_CLOSE_DELETE`.
pub const USN_REASON_CLOSE_DELETE: u32 = 0x0000_1000;
/// `USN_REASON_RENAME_OLD_NAME`.
pub const USN_REASON_RENAME_OLD_NAME: u32 = 0x0000_2000;
/// `USN_REASON_RENAME_NEW_NAME`.
pub const USN_REASON_RENAME_NEW_NAME: u32 = 0x0000_4000;
/// `USN_REASON_INDEXABLE_CHANGE`.
pub const USN_REASON_INDEXABLE_CHANGE: u32 = 0x0000_8000;
/// `USN_REASON_SECURITY_CHANGE`.
pub const USN_REASON_SECURITY_CHANGE: u32 = 0x0001_0000;
/// `FILE_ATTRIBUTE_DIRECTORY`.
pub const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x1000_0000;

/// One decoded USN record (V2/V3/V4 unified).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsnRecord {
    /// Record length in bytes (header + name + padding).
    pub record_length: u32,
    /// Major version (2 for `FSCTL_ENUM_USN_DATA`, 3 for journal reads).
    pub major_version: u16,
    /// File reference number (stable identity of the file/folder).
    pub frn: u64,
    /// Parent file reference number.
    pub parent_frn: u64,
    /// Update sequence number.
    pub usn: i64,
    /// Change timestamp as Windows FILETIME (100-ns intervals since 1601).
    pub timestamp_filetime: i64,
    /// `USN_REASON_*` bit mask.
    pub reason: u32,
    /// `USN_SOURCE_INFO_*` bit mask.
    pub source_info: u32,
    /// File attributes.
    pub file_attributes: u32,
    /// Decoded UTF-16LE file name.
    pub file_name: String,
}

impl UsnRecord {
    /// Whether this record reports a directory.
    pub fn is_dir(&self) -> bool {
        self.file_attributes & FILE_ATTRIBUTE_DIRECTORY != 0
    }

    /// Whether the change is a creation.
    pub fn is_create(&self) -> bool {
        self.reason & USN_REASON_FILE_CREATE != 0
    }

    /// Whether the change is a deletion (close-delete).
    pub fn is_delete(&self) -> bool {
        self.reason & USN_REASON_CLOSE_DELETE != 0 || self.reason & USN_REASON_FILE_DELETE != 0
    }

    /// Whether the change is a rename-away (old name).
    pub fn is_rename_old(&self) -> bool {
        self.reason & USN_REASON_RENAME_OLD_NAME != 0
    }

    /// Whether the change is a rename-to (new name).
    pub fn is_rename_new(&self) -> bool {
        self.reason & USN_REASON_RENAME_NEW_NAME != 0
    }

    /// Whether the change is indexable (name/metadata changed).
    pub fn is_indexable(&self) -> bool {
        self.reason & USN_REASON_INDEXABLE_CHANGE != 0
            || self.is_create()
            || self.is_delete()
            || self.is_rename_old()
            || self.is_rename_new()
    }

    /// Change timestamp as unix seconds (FILETIME -> unix).
    pub fn timestamp_unix(&self) -> i64 {
        filetime_to_unix(self.timestamp_filetime)
    }
}

/// FILETIME (100-ns since 1601-01-01) -> unix seconds.
pub fn filetime_to_unix(filetime: i64) -> i64 {
    const EPOCH_DELTA: i64 = 11_644_473_600;
    if filetime <= 0 {
        // 0 is "unknown" in the index model; keep it 0.
        return 0;
    }
    let secs = filetime / 10_000_000;
    (secs - EPOCH_DELTA).max(0)
}

/// Unix seconds -> FILETIME.
pub fn unix_to_filetime(unix_secs: i64) -> i64 {
    const EPOCH_DELTA: i64 = 11_644_473_600;
    if unix_secs <= 0 {
        return 0;
    }
    (unix_secs + EPOCH_DELTA) * 10_000_000
}

/// Why a USN buffer could not be parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UsnParseError {
    /// Fewer bytes than a header need.
    Truncated { needed: usize, got: usize },
    /// `RecordLength` is zero or runs past the buffer.
    InvalidLength { length: u32, available: usize },
    /// File name offset/length runs past the record.
    InvalidName {
        offset: u16,
        length: u16,
        record: usize,
    },
    /// File name is not valid UTF-16LE.
    InvalidNameEncoding,
    /// Major version is not 2/3/4.
    UnsupportedVersion { major: u16, minor: u16 },
    /// `FileNameLength` is odd (UTF-16 units are 2 bytes).
    OddNameLength(u16),
}

impl std::fmt::Display for UsnParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Truncated { needed, got } => {
                write!(f, "USN buffer truncated: need {needed} bytes, got {got}")
            }
            Self::InvalidLength { length, available } => {
                write!(f, "USN record length {length} exceeds buffer {available}")
            }
            Self::InvalidName {
                offset,
                length,
                record,
            } => {
                write!(
                    f,
                    "USN file name [{offset}..{}] outside record {record}",
                    *offset as usize + *length as usize
                )
            }
            Self::InvalidNameEncoding => write!(f, "USN file name is not valid UTF-16"),
            Self::UnsupportedVersion { major, minor } => {
                write!(f, "unsupported USN major {major}.{minor}")
            }
            Self::OddNameLength(length) => write!(f, "odd USN file name length {length}"),
        }
    }
}

impl std::error::Error for UsnParseError {}

fn u32_at(buf: &[u8], offset: usize) -> Option<u32> {
    buf.get(offset..offset + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn u16_at(buf: &[u8], offset: usize) -> Option<u16> {
    buf.get(offset..offset + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
}

fn u64_at(buf: &[u8], offset: usize) -> Option<u64> {
    buf.get(offset..offset + 8)
        .map(|s| u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
}

fn i64_at(buf: &[u8], offset: usize) -> Option<i64> {
    u64_at(buf, offset).map(|v| v as i64)
}

/// Parses one record at `buf[offset..]`; returns the record and the
/// number of bytes consumed (`record_length`).
pub fn parse_usn_record(buf: &[u8], offset: usize) -> Result<(UsnRecord, usize), UsnParseError> {
    let rest = buf.get(offset..).ok_or(UsnParseError::Truncated {
        needed: offset + 8,
        got: buf.len(),
    })?;
    if rest.len() < 8 {
        return Err(UsnParseError::Truncated {
            needed: offset + 8,
            got: buf.len(),
        });
    }
    let record_length = u32_at(rest, 0).unwrap_or(0);
    let major = u16_at(rest, 4).unwrap_or(0);
    let minor = u16_at(rest, 6).unwrap_or(0);
    match major {
        2 => parse_v2_record(rest, record_length, minor),
        3 | 4 => parse_v3_record(rest, record_length, major, minor),
        _ => Err(UsnParseError::UnsupportedVersion { major, minor }),
    }
}

fn check_record_length(record_length: u32, available: usize) -> Result<(), UsnParseError> {
    if record_length == 0 || (record_length as usize) > available {
        return Err(UsnParseError::InvalidLength {
            length: record_length,
            available,
        });
    }
    Ok(())
}

fn parse_v2_record(
    rest: &[u8],
    record_length: u32,
    _minor: u16,
) -> Result<(UsnRecord, usize), UsnParseError> {
    check_record_length(record_length, rest.len())?;
    if (record_length as usize) < 60 {
        return Err(UsnParseError::Truncated {
            needed: 60,
            got: record_length as usize,
        });
    }
    let record = &rest[..record_length as usize];
    let frn = u64_at(record, 8).unwrap_or(0);
    let parent_frn = u64_at(record, 16).unwrap_or(0);
    let usn = i64_at(record, 24).unwrap_or(0);
    let timestamp_filetime = i64_at(record, 32).unwrap_or(0);
    let reason = u32_at(record, 40).unwrap_or(0);
    let source_info = u32_at(record, 44).unwrap_or(0);
    let file_attributes = u32_at(record, 52).unwrap_or(0);
    let name_len = u16_at(record, 56).unwrap_or(0);
    let name_off = u16_at(record, 58).unwrap_or(0);
    let file_name = decode_name(record, name_off, name_len)?;
    Ok((
        UsnRecord {
            record_length,
            major_version: 2,
            frn,
            parent_frn,
            usn,
            timestamp_filetime,
            reason,
            source_info,
            file_attributes,
            file_name,
        },
        record_length as usize,
    ))
}

fn parse_v3_record(
    rest: &[u8],
    record_length: u32,
    major: u16,
    minor: u16,
) -> Result<(UsnRecord, usize), UsnParseError> {
    check_record_length(record_length, rest.len())?;
    if (record_length as usize) < 64 {
        return Err(UsnParseError::Truncated {
            needed: 64,
            got: record_length as usize,
        });
    }
    let record = &rest[..record_length as usize];
    let frn = u64_at(record, 8).unwrap_or(0);
    let parent_frn = u64_at(record, 16).unwrap_or(0);
    let usn = i64_at(record, 24).unwrap_or(0);
    let timestamp_filetime = i64_at(record, 32).unwrap_or(0);
    let reason = u32_at(record, 40).unwrap_or(0);
    let source_info = u32_at(record, 44).unwrap_or(0);
    let file_attributes = u32_at(record, 52).unwrap_or(0);
    let name_len = u16_at(record, 60).unwrap_or(0);
    let name_off = u16_at(record, 62).unwrap_or(0);
    let file_name = decode_name(record, name_off, name_len)?;
    let _ = minor;
    Ok((
        UsnRecord {
            record_length,
            major_version: major,
            frn,
            parent_frn,
            usn,
            timestamp_filetime,
            reason,
            source_info,
            file_attributes,
            file_name,
        },
        record_length as usize,
    ))
}

fn decode_name(record: &[u8], offset: u16, length: u16) -> Result<String, UsnParseError> {
    if !length.is_multiple_of(2) {
        return Err(UsnParseError::OddNameLength(length));
    }
    let start = offset as usize;
    let end = start + length as usize;
    if end > record.len() {
        return Err(UsnParseError::InvalidName {
            offset,
            length,
            record: record.len(),
        });
    }
    let bytes = &record[start..end];
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    String::from_utf16(&units).map_err(|_| UsnParseError::InvalidNameEncoding)
}

/// Parses a whole `FSCTL_ENUM_USN_DATA` / `FSCTL_READ_USN_JOURNAL`
/// output buffer into records, in buffer order. Trailing zero padding
/// (fewer than a header) is ignored; a length-prefixed record that
/// runs past the buffer is an error.
pub fn parse_usn_buffer(buf: &[u8]) -> Result<Vec<UsnRecord>, UsnParseError> {
    let mut records = Vec::new();
    let mut offset = 0usize;
    while offset < buf.len() {
        // Skip zero padding between records (alignment).
        if buf[offset] == 0 && buf.len() - offset < 8 {
            break;
        }
        let (record, consumed) = parse_usn_record(buf, offset)?;
        if consumed == 0 {
            return Err(UsnParseError::InvalidLength {
                length: 0,
                available: buf.len() - offset,
            });
        }
        records.push(record);
        offset += consumed;
    }
    Ok(records)
}

/// Resolves the full path of `frn` by walking its parent chain in
/// `by_frn` to the volume root (`ROOT_FRN`). Returns a backslash path
/// without the volume prefix (`\Users\dev\...`), or `None` when the
/// chain is broken or cyclic. Cycle-safe (max 64 hops).
pub fn resolve_path(frn: u64, by_frn: &HashMap<u64, UsnRecord>) -> Option<String> {
    if frn == 0 {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    let mut current = frn;
    let mut hops = 0;
    while current != ROOT_FRN {
        hops += 1;
        if hops > 64 {
            return None;
        }
        let record = by_frn.get(&current)?;
        if record.file_name.is_empty() {
            return None;
        }
        parts.push(record.file_name.clone());
        current = record.parent_frn;
        if current == 0 {
            return None;
        }
    }
    parts.reverse();
    let mut path = String::from("\\");
    path.push_str(&parts.join("\\"));
    Some(path)
}

/// Resolves every FRN in `by_frn` to its full path (volume-relative).
/// Unresolvable entries are skipped.
pub fn resolve_all_paths(by_frn: &HashMap<u64, UsnRecord>) -> HashMap<u64, String> {
    let mut out = HashMap::new();
    for frn in by_frn.keys() {
        if let Some(path) = resolve_path(*frn, by_frn) {
            out.insert(*frn, path);
        }
    }
    out
}

/// Convenience: builds the FRN -> record map for a record stream
/// (last write wins for renames).
pub fn index_by_frn(records: &[UsnRecord]) -> HashMap<u64, UsnRecord> {
    let mut map = HashMap::new();
    for record in records {
        map.insert(record.frn, record.clone());
    }
    map
}

/// Builds a synthetic V2 record (test fixture builder).
#[cfg(test)]
pub fn build_v2_record(
    frn: u64,
    parent_frn: u64,
    usn: i64,
    reason: u32,
    file_name: &str,
    is_dir: bool,
) -> Vec<u8> {
    let name_units: Vec<u16> = file_name.encode_utf16().collect();
    let name_bytes = name_units.len() * 2;
    let record_length = (60 + name_bytes + 3) & !3;
    let mut buf = vec![0u8; record_length];
    buf[0..4].copy_from_slice(&(record_length as u32).to_le_bytes());
    buf[4..6].copy_from_slice(&(2u16).to_le_bytes());
    buf[6..8].copy_from_slice(&(0u16).to_le_bytes());
    buf[8..16].copy_from_slice(&frn.to_le_bytes());
    buf[16..24].copy_from_slice(&parent_frn.to_le_bytes());
    buf[24..32].copy_from_slice(&usn.to_le_bytes());
    buf[32..40].copy_from_slice(&unix_to_filetime(1_700_000_000).to_le_bytes());
    buf[40..44].copy_from_slice(&reason.to_le_bytes());
    buf[44..48].copy_from_slice(&0u32.to_le_bytes());
    buf[48..52].copy_from_slice(&0u32.to_le_bytes());
    let attrs = if is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        0x20
    };
    buf[52..56].copy_from_slice(&attrs.to_le_bytes());
    buf[56..58].copy_from_slice(&(name_bytes as u16).to_le_bytes());
    buf[58..60].copy_from_slice(&(60u16).to_le_bytes());
    for (i, unit) in name_units.iter().enumerate() {
        buf[60 + i * 2..62 + i * 2].copy_from_slice(&unit.to_le_bytes());
    }
    buf
}

/// Builds a synthetic V3 record (journal fixture builder).
#[cfg(test)]
pub fn build_v3_record(
    frn: u64,
    parent_frn: u64,
    usn: i64,
    reason: u32,
    file_name: &str,
    is_dir: bool,
) -> Vec<u8> {
    let name_units: Vec<u16> = file_name.encode_utf16().collect();
    let name_bytes = name_units.len() * 2;
    let record_length = (64 + name_bytes + 3) & !3;
    let mut buf = vec![0u8; record_length];
    buf[0..4].copy_from_slice(&(record_length as u32).to_le_bytes());
    buf[4..6].copy_from_slice(&(3u16).to_le_bytes());
    buf[6..8].copy_from_slice(&(0u16).to_le_bytes());
    buf[8..16].copy_from_slice(&frn.to_le_bytes());
    buf[16..24].copy_from_slice(&parent_frn.to_le_bytes());
    buf[24..32].copy_from_slice(&usn.to_le_bytes());
    buf[32..40].copy_from_slice(&unix_to_filetime(1_700_000_000).to_le_bytes());
    buf[40..44].copy_from_slice(&reason.to_le_bytes());
    buf[44..48].copy_from_slice(&0u32.to_le_bytes());
    buf[48..52].copy_from_slice(&0u32.to_le_bytes());
    let attrs = if is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        0x20
    };
    buf[52..56].copy_from_slice(&attrs.to_le_bytes());
    // V3/V4: name length/offset at 60/62, name at 64.
    buf[60..62].copy_from_slice(&(name_bytes as u16).to_le_bytes());
    buf[62..64].copy_from_slice(&(64u16).to_le_bytes());
    for (i, unit) in name_units.iter().enumerate() {
        buf[64 + i * 2..66 + i * 2].copy_from_slice(&unit.to_le_bytes());
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_v2_buffer_round_trip() {
        let mut buf = build_v2_record(100, ROOT_FRN, 7, USN_REASON_FILE_CREATE, "notes.md", false);
        buf.extend_from_slice(&build_v2_record(
            101,
            100,
            8,
            USN_REASON_FILE_CREATE,
            "invoice-2025-01.pdf",
            false,
        ));
        let records = parse_usn_buffer(&buf).expect("parse v2");
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].frn, 100);
        assert_eq!(records[0].major_version, 2);
        assert_eq!(records[0].file_name, "notes.md");
        assert!(!records[0].is_dir());
        assert!(records[0].is_create());
        assert_eq!(records[1].file_name, "invoice-2025-01.pdf");
    }

    #[test]
    fn parses_v3_buffer_and_resolves_parent_chain() {
        let mut buf = build_v3_record(ROOT_FRN, 0, 1, USN_REASON_FILE_CREATE, ".", true);
        // Name "." for the root itself is conventional in fixtures; the
        // resolver stops at ROOT_FRN without reading its name.
        buf.extend_from_slice(&build_v3_record(
            200,
            ROOT_FRN,
            2,
            USN_REASON_FILE_CREATE,
            "Users",
            true,
        ));
        buf.extend_from_slice(&build_v3_record(
            201,
            200,
            3,
            USN_REASON_FILE_CREATE,
            "dev",
            true,
        ));
        buf.extend_from_slice(&build_v3_record(
            202,
            201,
            4,
            USN_REASON_FILE_CREATE,
            "Documents",
            true,
        ));
        buf.extend_from_slice(&build_v3_record(
            203,
            202,
            5,
            USN_REASON_CLOSE_MODIFY,
            "invoice-2025-01.pdf",
            false,
        ));
        let records = parse_usn_buffer(&buf).expect("parse v3");
        assert_eq!(records.len(), 5);
        assert!(records.iter().all(|r| r.major_version == 3));
        let map = index_by_frn(&records);
        assert_eq!(
            resolve_path(203, &map).as_deref(),
            Some(r"\Users\dev\Documents\invoice-2025-01.pdf")
        );
        // Root itself resolves to the volume root.
        assert_eq!(resolve_path(ROOT_FRN, &map).as_deref(), Some("\\"));
        let all = resolve_all_paths(&map);
        assert!(all.contains_key(&203));
        assert!(all.contains_key(&202));
    }

    #[test]
    fn truncated_and_overflowing_buffers_are_rejected() {
        let buf = build_v2_record(1, ROOT_FRN, 1, USN_REASON_FILE_CREATE, "a.txt", false);
        // Truncated mid-record.
        assert!(parse_usn_buffer(&buf[..10]).is_err());
        // Length claims more than the buffer holds.
        let mut bad = buf.clone();
        bad[0..4].copy_from_slice(&(u32::MAX).to_le_bytes());
        assert!(parse_usn_buffer(&bad).is_err());
        // Unknown major version is rejected, not guessed.
        let mut unknown = buf.clone();
        unknown[4..6].copy_from_slice(&(9u16).to_le_bytes());
        match parse_usn_buffer(&unknown) {
            Err(UsnParseError::UnsupportedVersion { major: 9, .. }) => {}
            other => panic!("expected unsupported version, got {other:?}"),
        }
    }

    #[test]
    fn rename_and_delete_flags_are_distinguished() {
        let rename = build_v2_record(
            300,
            ROOT_FRN,
            9,
            USN_REASON_RENAME_OLD_NAME,
            "old.txt",
            false,
        );
        let renamed = parse_usn_buffer(&rename).expect("parse");
        assert!(renamed[0].is_rename_old());
        assert!(renamed[0].is_indexable());
        let delete = build_v2_record(
            301,
            ROOT_FRN,
            10,
            USN_REASON_CLOSE_DELETE,
            "gone.txt",
            false,
        );
        let deleted = parse_usn_buffer(&delete).expect("parse");
        assert!(deleted[0].is_delete());
    }

    #[test]
    fn cyclic_parent_chain_returns_none_instead_of_looping() {
        let mut buf = build_v3_record(1, 2, 1, USN_REASON_FILE_CREATE, "a", false);
        buf.extend_from_slice(&build_v3_record(
            2,
            1,
            2,
            USN_REASON_FILE_CREATE,
            "b",
            false,
        ));
        let records = parse_usn_buffer(&buf).expect("parse");
        let map = index_by_frn(&records);
        assert_eq!(resolve_path(1, &map), None);
        assert_eq!(resolve_path(2, &map), None);
        assert_eq!(resolve_path(999, &map), None);
    }

    #[test]
    fn filetime_unix_round_trip_uses_the_1601_epoch() {
        assert_eq!(filetime_to_unix(0), 0);
        assert_eq!(unix_to_filetime(0), 0);
        let ft = unix_to_filetime(1_700_000_000);
        assert!(ft > 0);
        assert_eq!(filetime_to_unix(ft), 1_700_000_000);
        assert_eq!(filetime_to_unix(-1), 0);
    }

    #[test]
    fn empty_buffer_parses_to_no_records() {
        assert!(parse_usn_buffer(&[]).expect("empty").is_empty());
        assert!(parse_usn_buffer(&[0, 0, 0]).expect("padding").is_empty());
    }
}
