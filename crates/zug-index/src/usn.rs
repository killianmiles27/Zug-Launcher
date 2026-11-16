//! FILE-01 — pure NTFS USN record buffer parser.
//!
//! `FSCTL_ENUM_USN_DATA` returns a stream of `USN_RECORD_V2` records and
//! `FSCTL_READ_USN_JOURNAL` returns a stream of `USN_RECORD_V3` records.
//! Both are length-prefixed binary records with a UTF-16LE file name.
//! The parser below is pure (no Win32, no heap beyond the decoded name)
//! so it is tested on synthetic fixture buffers in unit tests — lab and
//! tests never open `\\.\C:` (AGENTS.md §2.3/§2.4).
//!
//! Layouts (little-endian, offsets in bytes; verified against
//! `windows::Win32::System::Ioctl` `USN_RECORD_V2` / `USN_RECORD_V3` /
//! `USN_RECORD_V4` in `windows-0.61`):
//! ```text
//! V2 (header 60): 0: u32 RecordLength | 4: u16 Major | 6: u16 Minor
//!     8: u64 FileReferenceNumber | 16: u64 ParentReferenceNumber
//!     24: i64 Usn | 32: i64 TimeStamp (FILETIME) | 40: u32 Reason
//!     44: u32 SourceInfo | 48: u32 SecurityId | 52: u32 FileAttributes
//!     56: u16 FileNameLength | 58: u16 FileNameOffset
//!     60: FileName (UTF-16LE)
//! V3 (header 76): FileReferenceNumber and Parent are FILE_ID_128 (16 bytes)
//!     8: FILE_ID_128 FileReferenceNumber | 24: FILE_ID_128 Parent
//!     40: i64 Usn | 48: i64 TimeStamp | 56: u32 Reason | 60: u32 SourceInfo
//!     64: u32 SecurityId | 68: u32 FileAttributes
//!     72: u16 FileNameLength | 74: u16 FileNameOffset | 76: FileName
//! V4 (header 64, no FileName): 0: header(8) | 8: FILE_ID_128 |
//!     24: FILE_ID_128 | 40: i64 Usn | 48: u32 Reason | 52: u32 SourceInfo
//!     56: u32 RemainingExtents | 60: u16 NumberOfExtents |
//!     62: u16 ExtentSize | 64: Extents[]. V4 records are skipped by
//!     `parse_usn_buffer` (they carry extent info, not names).
//! ```
//! Unknown majors are rejected rather than guessed (spec ownership: the
//! parser wins over silent deviation).

use std::collections::{HashMap, HashSet};

/// NTFS root directory FRN (`.` of every volume).
pub const ROOT_FRN: u64 = 5;

/// MFT record-number mask (low 48 bits) for FRN normalization.
pub const FRN_RECORD_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;

/// `USN_REASON_DATA_OVERWRITE` (Win32).
pub const USN_REASON_DATA_OVERWRITE: u32 = 0x0000_0001;
/// `USN_REASON_DATA_EXTEND` (Win32).
pub const USN_REASON_DATA_EXTEND: u32 = 0x0000_0002;
/// `USN_REASON_DATA_TRUNCATION` (Win32).
pub const USN_REASON_DATA_TRUNCATION: u32 = 0x0000_0004;
/// `USN_REASON_NAMED_DATA_OVERWRITE` (Win32).
pub const USN_REASON_NAMED_DATA_OVERWRITE: u32 = 0x0000_0010;
/// `USN_REASON_NAMED_DATA_EXTEND` (Win32).
pub const USN_REASON_NAMED_DATA_EXTEND: u32 = 0x0000_0020;
/// `USN_REASON_NAMED_DATA_TRUNCATION` (Win32).
pub const USN_REASON_NAMED_DATA_TRUNCATION: u32 = 0x0000_0040;
/// `USN_REASON_FILE_CREATE` (Win32).
pub const USN_REASON_FILE_CREATE: u32 = 0x0000_0100;
/// `USN_REASON_FILE_DELETE` (Win32).
pub const USN_REASON_FILE_DELETE: u32 = 0x0000_0200;
/// `USN_REASON_EA_CHANGE` (Win32).
pub const USN_REASON_EA_CHANGE: u32 = 0x0000_0400;
/// `USN_REASON_SECURITY_CHANGE` (Win32).
pub const USN_REASON_SECURITY_CHANGE: u32 = 0x0000_0800;
/// `USN_REASON_RENAME_OLD_NAME` (Win32).
pub const USN_REASON_RENAME_OLD_NAME: u32 = 0x0000_1000;
/// `USN_REASON_RENAME_NEW_NAME` (Win32).
pub const USN_REASON_RENAME_NEW_NAME: u32 = 0x0000_2000;
/// `USN_REASON_INDEXABLE_CHANGE` (Win32).
pub const USN_REASON_INDEXABLE_CHANGE: u32 = 0x0000_4000;
/// `USN_REASON_BASIC_INFO_CHANGE` (Win32).
pub const USN_REASON_BASIC_INFO_CHANGE: u32 = 0x0000_8000;
/// `USN_REASON_HARD_LINK_CHANGE` (Win32).
pub const USN_REASON_HARD_LINK_CHANGE: u32 = 0x0001_0000;
/// `USN_REASON_COMPRESSION_CHANGE` (Win32).
pub const USN_REASON_COMPRESSION_CHANGE: u32 = 0x0002_0000;
/// `USN_REASON_ENCRYPTION_CHANGE` (Win32).
pub const USN_REASON_ENCRYPTION_CHANGE: u32 = 0x0004_0000;
/// `USN_REASON_OBJECT_ID_CHANGE` (Win32).
pub const USN_REASON_OBJECT_ID_CHANGE: u32 = 0x0008_0000;
/// `USN_REASON_REPARSE_POINT_CHANGE` (Win32).
pub const USN_REASON_REPARSE_POINT_CHANGE: u32 = 0x0010_0000;
/// `USN_REASON_STREAM_CHANGE` (Win32).
pub const USN_REASON_STREAM_CHANGE: u32 = 0x0020_0000;
/// `USN_REASON_TRANSACTED_CHANGE` (Win32).
pub const USN_REASON_TRANSACTED_CHANGE: u32 = 0x0040_0000;
/// `USN_REASON_INTEGRITY_CHANGE` (Win32).
pub const USN_REASON_INTEGRITY_CHANGE: u32 = 0x0080_0000;
/// `USN_REASON_DESIRED_STORAGE_CLASS_CHANGE` (Win32).
pub const USN_REASON_DESIRED_STORAGE_CLASS_CHANGE: u32 = 0x0100_0000;
/// `USN_REASON_CLOSE` (Win32).
pub const USN_REASON_CLOSE: u32 = 0x8000_0000;
/// `FILE_ATTRIBUTE_DIRECTORY` (Win32).
pub const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;

/// V2 fixed header size (bytes before the file name).
pub const V2_HEADER_SIZE: usize = 60;
/// V3 fixed header size (bytes before the file name).
pub const V3_HEADER_SIZE: usize = 76;
/// V4 fixed header size (bytes before the extents).
pub const V4_HEADER_SIZE: usize = 64;

/// Normalizes an FRN to its MFT record number (low 48 bits), dropping
/// the sequence-number bits in the high 16 bits. Root (5) therefore
/// matches `0x0001_0000_0000_0005` and V3 `FILE_ID_128` low halves.
pub fn normalize_frn(frn: u64) -> u64 {
    frn & FRN_RECORD_MASK
}

/// One decoded USN record (V2/V3 unified; V4 has no name and is skipped
/// by [`parse_usn_buffer`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsnRecord {
    /// Record length in bytes (header + name + padding, 8-aligned).
    pub record_length: u32,
    /// Major version (2 for `FSCTL_ENUM_USN_DATA`, 3 for journal reads).
    pub major_version: u16,
    /// File reference number, normalized to the MFT record number.
    pub frn: u64,
    /// Parent file reference number, normalized likewise.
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

    /// Whether the change is a deletion (`USN_REASON_FILE_DELETE`).
    pub fn is_delete(&self) -> bool {
        self.reason & USN_REASON_FILE_DELETE != 0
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
            || self.reason & USN_REASON_BASIC_INFO_CHANGE != 0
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
    secs.checked_sub(EPOCH_DELTA).unwrap_or(0).max(0)
}

/// Unix seconds -> FILETIME. Saturates instead of overflowing.
pub fn unix_to_filetime(unix_secs: i64) -> i64 {
    const EPOCH_DELTA: i64 = 11_644_473_600;
    if unix_secs <= 0 {
        return 0;
    }
    unix_secs
        .checked_add(EPOCH_DELTA)
        .and_then(|v| v.checked_mul(10_000_000))
        .unwrap_or(i64::MAX)
}

/// Why a USN buffer could not be parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UsnParseError {
    /// Fewer bytes than a header need.
    Truncated { needed: usize, got: usize },
    /// `RecordLength` is zero, smaller than the header, not 8-aligned,
    /// or runs past the buffer.
    InvalidLength { length: u32, available: usize },
    /// File name offset/length runs past the record.
    InvalidName {
        offset: u16,
        length: u16,
        record: usize,
    },
    /// File name offset lies inside the fixed header.
    NameInsideHeader { offset: u16, header: usize },
    /// `FileNameOffset` is odd (UTF-16 units are 2 bytes).
    OddNameOffset(u16),
    /// File name is not valid UTF-16LE.
    InvalidNameEncoding,
    /// Major version is not 2/3 (V4 is skipped by the buffer parser,
    /// not returned as a record).
    UnsupportedVersion { major: u16, minor: u16 },
    /// `FileNameLength` is odd (UTF-16 units are 2 bytes).
    OddNameLength(u16),
    /// V3 `FILE_ID_128` upper 64 bits are non-zero (this index keys on
    /// the 64-bit low half, so high bits must not truncate silently).
    NonZeroFileIdHigh { high: u64 },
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
            Self::NameInsideHeader { offset, header } => {
                write!(
                    f,
                    "USN file name offset {offset} inside {header}-byte header"
                )
            }
            Self::OddNameOffset(offset) => write!(f, "odd USN file name offset {offset}"),
            Self::NonZeroFileIdHigh { high } => {
                write!(f, "USN FILE_ID_128 high 64 bits are {high:#x}, not zero")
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

/// Low 64 bits of a 16-byte `FILE_ID_128` at `offset` (LE), or `None`.
fn u64_128_low_at(buf: &[u8], offset: usize) -> Option<u64> {
    u64_at(buf, offset)
}

/// Parses one record at `buf[offset..]`; returns the record and the
/// number of bytes consumed (`record_length`). V4 records (no file name)
/// are an error here — [`parse_usn_buffer`] skips them instead.
pub fn parse_usn_record(buf: &[u8], offset: usize) -> Result<(UsnRecord, usize), UsnParseError> {
    let header_end = offset.checked_add(8).ok_or(UsnParseError::Truncated {
        needed: usize::MAX,
        got: buf.len(),
    })?;
    if header_end > buf.len() {
        return Err(UsnParseError::Truncated {
            needed: header_end,
            got: buf.len(),
        });
    }
    let rest = &buf[offset..];
    let record_length = u32_at(rest, 0).unwrap_or(0);
    let major = u16_at(rest, 4).unwrap_or(0);
    let minor = u16_at(rest, 6).unwrap_or(0);
    match major {
        2 => parse_v2_record(rest, record_length),
        3 => parse_v3_record(rest, record_length),
        4 => Err(UsnParseError::UnsupportedVersion { major, minor }),
        _ => Err(UsnParseError::UnsupportedVersion { major, minor }),
    }
}

fn check_record_length(
    record_length: u32,
    available: usize,
    header_size: usize,
) -> Result<(), UsnParseError> {
    if record_length == 0
        || (record_length as usize) < header_size
        || (record_length as usize) > available
        || !record_length.is_multiple_of(8)
    {
        return Err(UsnParseError::InvalidLength {
            length: record_length,
            available,
        });
    }
    Ok(())
}

fn parse_v2_record(rest: &[u8], record_length: u32) -> Result<(UsnRecord, usize), UsnParseError> {
    check_record_length(record_length, rest.len(), V2_HEADER_SIZE)?;
    let record = &rest[..record_length as usize];
    let frn = normalize_frn(u64_at(record, 8).unwrap_or(0));
    let parent_frn = normalize_frn(u64_at(record, 16).unwrap_or(0));
    let usn = i64_at(record, 24).unwrap_or(0);
    let timestamp_filetime = i64_at(record, 32).unwrap_or(0);
    let reason = u32_at(record, 40).unwrap_or(0);
    let source_info = u32_at(record, 44).unwrap_or(0);
    let file_attributes = u32_at(record, 52).unwrap_or(0);
    let name_len = u16_at(record, 56).unwrap_or(0);
    let name_off = u16_at(record, 58).unwrap_or(0);
    let file_name = decode_name(record, name_off, name_len, V2_HEADER_SIZE)?;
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

fn parse_v3_record(rest: &[u8], record_length: u32) -> Result<(UsnRecord, usize), UsnParseError> {
    check_record_length(record_length, rest.len(), V3_HEADER_SIZE)?;
    let record = &rest[..record_length as usize];
    let frn_high = u64_at(record, 16).unwrap_or(0);
    let parent_high = u64_at(record, 32).unwrap_or(0);
    if frn_high != 0 {
        return Err(UsnParseError::NonZeroFileIdHigh { high: frn_high });
    }
    if parent_high != 0 {
        return Err(UsnParseError::NonZeroFileIdHigh { high: parent_high });
    }
    let frn = normalize_frn(u64_128_low_at(record, 8).unwrap_or(0));
    let parent_frn = normalize_frn(u64_128_low_at(record, 24).unwrap_or(0));
    let usn = i64_at(record, 40).unwrap_or(0);
    let timestamp_filetime = i64_at(record, 48).unwrap_or(0);
    let reason = u32_at(record, 56).unwrap_or(0);
    let source_info = u32_at(record, 60).unwrap_or(0);
    let file_attributes = u32_at(record, 68).unwrap_or(0);
    let name_len = u16_at(record, 72).unwrap_or(0);
    let name_off = u16_at(record, 74).unwrap_or(0);
    let file_name = decode_name(record, name_off, name_len, V3_HEADER_SIZE)?;
    Ok((
        UsnRecord {
            record_length,
            major_version: 3,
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

fn decode_name(
    record: &[u8],
    offset: u16,
    length: u16,
    header_size: usize,
) -> Result<String, UsnParseError> {
    if !length.is_multiple_of(2) {
        return Err(UsnParseError::OddNameLength(length));
    }
    if !offset.is_multiple_of(2) {
        return Err(UsnParseError::OddNameOffset(offset));
    }
    let start = offset as usize;
    if start < header_size {
        return Err(UsnParseError::NameInsideHeader {
            offset,
            header: header_size,
        });
    }
    let end = start
        .checked_add(length as usize)
        .ok_or(UsnParseError::InvalidName {
            offset,
            length,
            record: record.len(),
        })?;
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
/// output buffer into records, in buffer order. V4 records (extent
/// lists, no file name) are skipped cleanly; trailing zero padding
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
        // Peek the major version so V4 (no name) can be skipped.
        if buf.len() - offset >= 8 {
            let major = u16_at(&buf[offset..], 4).unwrap_or(0);
            if major == 4 {
                let record_length = u32_at(&buf[offset..], 0).unwrap_or(0);
                check_record_length(record_length, buf.len() - offset, V4_HEADER_SIZE)?;
                offset = offset.checked_add(record_length as usize).ok_or(
                    UsnParseError::InvalidLength {
                        length: record_length,
                        available: buf.len(),
                    },
                )?;
                continue;
            }
        }
        let (record, consumed) = parse_usn_record(buf, offset)?;
        if consumed == 0 {
            return Err(UsnParseError::InvalidLength {
                length: 0,
                available: buf.len() - offset,
            });
        }
        records.push(record);
        offset = offset
            .checked_add(consumed)
            .ok_or(UsnParseError::InvalidLength {
                length: consumed as u32,
                available: buf.len() - offset,
            })?;
    }
    Ok(records)
}

/// Resolves the full path of `frn` by walking its parent chain in
/// `by_frn` to the volume root (`ROOT_FRN`). Returns a backslash path
/// without the volume prefix (`\Users\dev\...`), or `None` when the
/// chain is broken or cyclic. Cycle-safe via a visited set.
pub fn resolve_path(frn: u64, by_frn: &HashMap<u64, UsnRecord>) -> Option<String> {
    let mut current = normalize_frn(frn);
    if current == 0 {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    let mut visited: HashSet<u64> = HashSet::new();
    while current != ROOT_FRN {
        if !visited.insert(current) {
            return None;
        }
        let record = by_frn.get(&current)?;
        if record.file_name.is_empty() {
            return None;
        }
        parts.push(record.file_name.clone());
        current = normalize_frn(record.parent_frn);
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
/// (last write wins for renames). Keys are normalized record numbers.
pub fn index_by_frn(records: &[UsnRecord]) -> HashMap<u64, UsnRecord> {
    let mut map = HashMap::new();
    for record in records {
        map.insert(normalize_frn(record.frn), record.clone());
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
    let name_bytes = (name_units.len() * 2) as u32;
    let record_length = (V2_HEADER_SIZE as u32 + name_bytes + 7) & !7;
    let mut buf = vec![0u8; record_length as usize];
    buf[0..4].copy_from_slice(&record_length.to_le_bytes());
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
    buf[58..60].copy_from_slice(&(V2_HEADER_SIZE as u16).to_le_bytes());
    for (i, unit) in name_units.iter().enumerate() {
        buf[60 + i * 2..62 + i * 2].copy_from_slice(&unit.to_le_bytes());
    }
    buf
}

/// Builds a synthetic V3 record with the real 128-bit `FILE_ID_128`
/// layout (journal fixture builder).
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
    let name_bytes = (name_units.len() * 2) as u32;
    let record_length = (V3_HEADER_SIZE as u32 + name_bytes + 7) & !7;
    let mut buf = vec![0u8; record_length as usize];
    buf[0..4].copy_from_slice(&record_length.to_le_bytes());
    buf[4..6].copy_from_slice(&(3u16).to_le_bytes());
    buf[6..8].copy_from_slice(&(0u16).to_le_bytes());
    // FILE_ID_128: low 8 bytes = MFT reference, high 8 bytes = 0.
    buf[8..16].copy_from_slice(&frn.to_le_bytes());
    buf[16..24].copy_from_slice(&0u64.to_le_bytes());
    buf[24..32].copy_from_slice(&parent_frn.to_le_bytes());
    buf[32..40].copy_from_slice(&0u64.to_le_bytes());
    buf[40..48].copy_from_slice(&usn.to_le_bytes());
    buf[48..56].copy_from_slice(&unix_to_filetime(1_700_000_000).to_le_bytes());
    buf[56..60].copy_from_slice(&reason.to_le_bytes());
    buf[60..64].copy_from_slice(&0u32.to_le_bytes());
    buf[64..68].copy_from_slice(&0u32.to_le_bytes());
    let attrs = if is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        0x20
    };
    buf[68..72].copy_from_slice(&attrs.to_le_bytes());
    buf[72..74].copy_from_slice(&(name_bytes as u16).to_le_bytes());
    buf[74..76].copy_from_slice(&(V3_HEADER_SIZE as u16).to_le_bytes());
    for (i, unit) in name_units.iter().enumerate() {
        buf[76 + i * 2..78 + i * 2].copy_from_slice(&unit.to_le_bytes());
    }
    buf
}

/// Builds a synthetic V4 record (extent list, no file name).
#[cfg(test)]
pub fn build_v4_record(frn: u64, parent_frn: u64, usn: i64, reason: u32) -> Vec<u8> {
    let record_length = V4_HEADER_SIZE as u32;
    let mut buf = vec![0u8; record_length as usize];
    buf[0..4].copy_from_slice(&record_length.to_le_bytes());
    buf[4..6].copy_from_slice(&(4u16).to_le_bytes());
    buf[6..8].copy_from_slice(&(0u16).to_le_bytes());
    buf[8..16].copy_from_slice(&frn.to_le_bytes());
    buf[24..32].copy_from_slice(&parent_frn.to_le_bytes());
    buf[40..48].copy_from_slice(&usn.to_le_bytes());
    buf[48..52].copy_from_slice(&reason.to_le_bytes());
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win32_constants_match_the_windows_crate() {
        assert_eq!(FILE_ATTRIBUTE_DIRECTORY, 0x10);
        assert_eq!(USN_REASON_DATA_OVERWRITE, 0x0000_0001);
        assert_eq!(USN_REASON_FILE_CREATE, 0x0000_0100);
        assert_eq!(USN_REASON_FILE_DELETE, 0x0000_0200);
        assert_eq!(USN_REASON_SECURITY_CHANGE, 0x0000_0800);
        assert_eq!(USN_REASON_RENAME_OLD_NAME, 0x0000_1000);
        assert_eq!(USN_REASON_RENAME_NEW_NAME, 0x0000_2000);
        assert_eq!(USN_REASON_INDEXABLE_CHANGE, 0x0000_4000);
        assert_eq!(USN_REASON_BASIC_INFO_CHANGE, 0x0000_8000);
        // Rename bits must not collide with delete/security.
        assert_eq!(
            USN_REASON_RENAME_OLD_NAME & (USN_REASON_FILE_DELETE | USN_REASON_SECURITY_CHANGE),
            0
        );
        assert_ne!(USN_REASON_RENAME_OLD_NAME, USN_REASON_FILE_DELETE);
        // V3 header is the 128-bit one.
        assert_eq!(V2_HEADER_SIZE, 60);
        assert_eq!(V3_HEADER_SIZE, 76);
        assert_eq!(V4_HEADER_SIZE, 64);
    }

    #[test]
    fn normalizes_frn_sequence_bits() {
        assert_eq!(normalize_frn(5), 5);
        assert_eq!(normalize_frn(0x0001_0000_0000_0005), 5);
        assert_eq!(
            normalize_frn(0xFFFF_0000_0000_0000 | 42),
            0x0000_FFFF_FFFF_FFFF & 42
        );
        assert_eq!(normalize_frn(0xFFFF_FFFF_FFFF_FFFF), 0x0000_FFFF_FFFF_FFFF);
        assert_eq!(normalize_frn(0), 0);
    }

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
        // Records are 8-byte aligned.
        assert!(records.iter().all(|r| r.record_length.is_multiple_of(8)));
    }

    #[test]
    fn parses_v3_buffer_128bit_layout_and_resolves_parent_chain() {
        let mut buf = build_v3_record(ROOT_FRN, 0, 1, USN_REASON_FILE_CREATE, ".", true);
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
            USN_REASON_DATA_OVERWRITE,
            "invoice-2025-01.pdf",
            false,
        ));
        let records = parse_usn_buffer(&buf).expect("parse v3");
        assert_eq!(records.len(), 5);
        assert!(records.iter().all(|r| r.major_version == 3));
        assert!(records[1].is_dir());
        let map = index_by_frn(&records);
        assert_eq!(
            resolve_path(203, &map).as_deref(),
            Some(r"\Users\dev\Documents\invoice-2025-01.pdf")
        );
        assert_eq!(resolve_path(ROOT_FRN, &map).as_deref(), Some("\\"));
        let all = resolve_all_paths(&map);
        assert!(all.contains_key(&203));
        assert!(all.contains_key(&202));
    }

    #[test]
    fn v4_records_are_skipped_cleanly() {
        let mut buf = build_v4_record(500, ROOT_FRN, 99, USN_REASON_FILE_CREATE);
        buf.extend_from_slice(&build_v2_record(
            501,
            ROOT_FRN,
            100,
            USN_REASON_FILE_CREATE,
            "kept.txt",
            false,
        ));
        let records = parse_usn_buffer(&buf).expect("parse with v4");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].file_name, "kept.txt");
        // Single-record API rejects V4 (no name to return).
        let v4 = build_v4_record(500, ROOT_FRN, 99, USN_REASON_FILE_CREATE);
        assert!(matches!(
            parse_usn_record(&v4, 0),
            Err(UsnParseError::UnsupportedVersion { major: 4, .. })
        ));
    }

    #[test]
    fn bounds_and_alignment_are_validated() {
        let buf = build_v2_record(1, ROOT_FRN, 1, USN_REASON_FILE_CREATE, "a.txt", false);
        // Truncated mid-record.
        assert!(parse_usn_buffer(&buf[..10]).is_err());
        // Length claims more than the buffer holds.
        let mut bad = buf.clone();
        bad[0..4].copy_from_slice(&(u32::MAX).to_le_bytes());
        assert!(parse_usn_buffer(&bad).is_err());
        // Record length smaller than the header.
        let mut small = buf.clone();
        small[0..4].copy_from_slice(&(56u32).to_le_bytes());
        assert!(parse_usn_buffer(&small).is_err());
        // Record length not 8-aligned (real records are padded to 8).
        let mut unaligned = buf.clone();
        let len = u32::from_le_bytes([unaligned[0], unaligned[1], unaligned[2], unaligned[3]]);
        unaligned[0..4].copy_from_slice(&(len + 1).to_le_bytes());
        assert!(parse_usn_buffer(&unaligned).is_err());
        // Name offset inside the header.
        let mut hoff = build_v2_record(1, ROOT_FRN, 1, USN_REASON_FILE_CREATE, "a.txt", false);
        hoff[58..60].copy_from_slice(&(40u16).to_le_bytes());
        assert!(parse_usn_buffer(&hoff).is_err());
        // Odd name offset.
        let mut odd_off = build_v2_record(1, ROOT_FRN, 1, USN_REASON_FILE_CREATE, "a.txt", false);
        odd_off[58..60].copy_from_slice(&(61u16).to_le_bytes());
        assert!(parse_usn_buffer(&odd_off).is_err());
        // Odd name length.
        let mut odd_len = build_v2_record(1, ROOT_FRN, 1, USN_REASON_FILE_CREATE, "a.txt", false);
        odd_len[56..58].copy_from_slice(&(11u16).to_le_bytes());
        assert!(parse_usn_buffer(&odd_len).is_err());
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
        assert!(!renamed[0].is_delete());
        assert!(renamed[0].is_indexable());
        let delete = build_v2_record(301, ROOT_FRN, 10, USN_REASON_FILE_DELETE, "gone.txt", false);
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
    fn sequenced_root_parent_still_resolves() {
        // Parent links carry sequence bits in the high 16; the root
        // must still match after normalization.
        let sequenced_root = (1u64 << 48) | ROOT_FRN;
        let mut buf = build_v2_record(ROOT_FRN, 0, 1, USN_REASON_FILE_CREATE, ".", true);
        buf.extend_from_slice(&build_v2_record(
            400,
            sequenced_root,
            2,
            USN_REASON_FILE_CREATE,
            "child.txt",
            false,
        ));
        let records = parse_usn_buffer(&buf).expect("parse");
        let map = index_by_frn(&records);
        assert_eq!(resolve_path(400, &map).as_deref(), Some("\\child.txt"));
        // Sequenced child FRN also normalizes.
        let sequenced_child = (2u64 << 48) | 400;
        assert_eq!(
            resolve_path(sequenced_child, &map).as_deref(),
            Some("\\child.txt")
        );
    }

    #[test]
    fn v3_upper_file_id_bits_are_rejected_not_truncated() {
        let mut buf = build_v3_record(700, ROOT_FRN, 1, USN_REASON_FILE_CREATE, "x.txt", false);
        // Upper 64 of the FRN at bytes 16..24.
        buf[16..24].copy_from_slice(&1u64.to_le_bytes());
        assert!(matches!(
            parse_usn_record(&buf, 0),
            Err(UsnParseError::NonZeroFileIdHigh { .. })
        ));
        let mut buf = build_v3_record(700, ROOT_FRN, 1, USN_REASON_FILE_CREATE, "x.txt", false);
        // Upper 64 of the parent at bytes 32..40.
        buf[32..40].copy_from_slice(&2u64.to_le_bytes());
        assert!(matches!(
            parse_usn_record(&buf, 0),
            Err(UsnParseError::NonZeroFileIdHigh { .. })
        ));
    }

    #[test]
    fn filetime_unix_round_trip_uses_the_1601_epoch() {
        assert_eq!(filetime_to_unix(0), 0);
        assert_eq!(unix_to_filetime(0), 0);
        let ft = unix_to_filetime(1_700_000_000);
        assert!(ft > 0);
        assert_eq!(filetime_to_unix(ft), 1_700_000_000);
        assert_eq!(filetime_to_unix(-1), 0);
        // Extreme values saturate instead of overflowing.
        assert_eq!(unix_to_filetime(i64::MAX), i64::MAX);
        assert_eq!(unix_to_filetime(i64::MAX / 2), i64::MAX);
    }

    #[test]
    fn empty_buffer_parses_to_no_records() {
        assert!(parse_usn_buffer(&[]).expect("empty").is_empty());
        assert!(parse_usn_buffer(&[0, 0, 0]).expect("padding").is_empty());
    }
}
