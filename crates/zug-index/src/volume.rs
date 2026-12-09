//! FILE-01 — Win32 volume/USN reader.
//!
//! `CreateFileW(\\.\C:)` + `DeviceIoControl` with
//! `FSCTL_ENUM_USN_DATA` / `FSCTL_READ_USN_JOURNAL` /
//! `FSCTL_QUERY_USN_JOURNAL`, strictly gated by
//! `skip_if_dry_run` so lab/tests NEVER open a volume handle
//! (AGENTS.md §2.3). The binary buffers are fed into the pure parser
//! ([`crate::usn`]); the reader only moves bytes.
//!
//! Output contracts (verified against Microsoft Learn):
//! * `FSCTL_ENUM_USN_DATA` returns an 8-byte `StartFileReferenceNumber`
//!   continuation cursor followed by records in `output[8..returned]`.
//!   Pagination feeds the cursor back unchanged into
//!   `MFT_ENUM_DATA_V0.StartFileReferenceNumber` (Low/High USN are
//!   filters, not the cursor), until no more records or
//!   `ERROR_HANDLE_EOF`.
//! * `FSCTL_READ_USN_JOURNAL` returns an 8-byte `nextStartUsn` cursor
//!   followed by records; pagination sets `StartUsn = nextStartUsn`.
//! * `FSCTL_QUERY_USN_JOURNAL` returns `USN_JOURNAL_DATA_V0` (56 bytes).

use crate::usn::{parse_usn_buffer, UsnParseError, UsnRecord};

/// `FSCTL_ENUM_USN_DATA` (590003).
pub const FSCTL_ENUM_USN_DATA: u32 = 0x0009_00B3;
/// `FSCTL_READ_USN_JOURNAL` (590011).
pub const FSCTL_READ_USN_JOURNAL: u32 = 0x0009_00BB;
/// `FSCTL_QUERY_USN_JOURNAL` (590068).
pub const FSCTL_QUERY_USN_JOURNAL: u32 = 0x0009_00F4;
/// `ERROR_HANDLE_EOF` (38, end of the USN stream).
pub const ERROR_HANDLE_EOF: u32 = 38;
/// Safety cap on pagination loops (1 MiB pages is plenty).
pub const MAX_PAGES: u32 = 10_000;
/// Size of one `DeviceIoControl` page buffer. Hoisted out of the page loops
/// and allocated once: a rebuild paginates thousands of times, and a fresh
/// 1 MiB allocation per page dominated the scan.
pub const PAGE_BYTES: usize = 1024 * 1024;

/// The `USN_REASON_*` bits the indexer actually reconciles.
///
/// `READ_USN_JOURNAL_DATA_V0.ReasonMask` is set to exactly these, so
/// metadata-only churn (`DATA_OVERWRITE`, `SECURITY_CHANGE`, `CLOSE`, ...)
/// never wakes the tailer or makes it read a batch it would discard. The
/// store handles creates, deletes and both halves of a rename; anything else
/// would be applied as a pointless upsert.
pub const HANDLED_REASON_MASK: u32 = crate::usn::USN_REASON_FILE_CREATE
    | crate::usn::USN_REASON_FILE_DELETE
    | crate::usn::USN_REASON_RENAME_OLD_NAME
    | crate::usn::USN_REASON_RENAME_NEW_NAME;

/// Journal summary (`USN_JOURNAL_DATA_V0`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct JournalInfo {
    /// Journal instance id (persist alongside continuation USNs).
    pub journal_id: u64,
    /// `FirstUsn`: earliest still-readable USN (retention boundary).
    pub first_usn: i64,
    /// `NextUsn`: USN the next written record will get (stream end).
    pub next_usn: i64,
    /// `LowestValidUsn`: first USN of the current journal instance.
    pub lowest_valid_usn: i64,
    /// Largest USN the journal supports.
    pub max_usn: i64,
    /// Maximum journal size in bytes.
    pub maximum_size: u64,
    /// Allocation delta in bytes.
    pub allocation_delta: u64,
}

impl JournalInfo {
    /// `start_usn` alias: earliest readable USN (`FirstUsn`).
    pub fn start_usn(&self) -> i64 {
        self.first_usn
    }
    /// `max_size` alias (`MaximumSize`).
    pub fn max_size(&self) -> u64 {
        self.maximum_size
    }
}

/// Volume reader errors (Win32 + parse).
#[derive(Clone, Debug, PartialEq)]
pub enum VolumeError {
    /// Win32 failure (`GetLastError` code).
    Win32(u32),
    /// Buffer could not be parsed as USN records.
    Parse(UsnParseError),
    /// Non-Windows build.
    Unsupported,
}

impl std::fmt::Display for VolumeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Win32(code) => write!(f, "USN volume win32 {code}"),
            Self::Parse(err) => write!(f, "USN parse: {err}"),
            Self::Unsupported => write!(f, "USN volume reader requires Windows"),
        }
    }
}

impl std::error::Error for VolumeError {}

/// Enumerates the MFT for `volume` (`FSCTL_ENUM_USN_DATA` from
/// `start_frn`), paginating until empty / `ERROR_HANDLE_EOF`.
/// Dry-run gated: lab returns `Ok(vec![])` and records the
/// `CreateFileW` + `DeviceIoControl` intents.
pub fn enumerate_volume_usn(volume: &str, start_frn: u64) -> Result<Vec<UsnRecord>, VolumeError> {
    let volume_path = format!(r"\\.\{}", normalize_volume(volume));
    if zug_platform::skip_if_dry_run(
        "CreateFileW",
        format!("lpFileName={volume_path:?} dwDesiredAccess=0 share=FILE_SHARE_READ|FILE_SHARE_WRITE dwCreationDisposition=OPEN_EXISTING"),
    ) {
        // Record the DeviceIoControl intent too (lab asserts see both).
        let _ = zug_platform::skip_if_dry_run(
            "DeviceIoControl(FSCTL_ENUM_USN_DATA)",
            format!("volume={volume:?} start_frn={start_frn}"),
        );
        return Ok(Vec::new());
    }
    #[cfg(windows)]
    {
        enumerate_volume_usn_windows(&volume_path, start_frn)
    }
    #[cfg(not(windows))]
    {
        Err(VolumeError::Unsupported)
    }
}

/// Reads journal entries from `start_usn` to the end
/// (`FSCTL_READ_USN_JOURNAL` with `READ_USN_JOURNAL_DATA_V0`),
/// paginating by the returned continuation USN until the cursor
/// stops advancing or `ERROR_HANDLE_EOF`. Dry-run gated like
/// [`enumerate_volume_usn`].
pub fn read_usn_journal(volume: &str, start_usn: i64) -> Result<Vec<UsnRecord>, VolumeError> {
    let volume_path = format!(r"\\.\{}", normalize_volume(volume));
    if zug_platform::skip_if_dry_run(
        "CreateFileW",
        format!("lpFileName={volume_path:?} dwDesiredAccess=0 share=FILE_SHARE_READ|FILE_SHARE_WRITE dwCreationDisposition=OPEN_EXISTING"),
    ) {
        let _ = zug_platform::skip_if_dry_run(
            "DeviceIoControl(FSCTL_READ_USN_JOURNAL)",
            format!(
                "volume={volume:?} start_usn={start_usn} reason_mask=0x{HANDLED_REASON_MASK:08X}"
            ),
        );
        return Ok(Vec::new());
    }
    #[cfg(windows)]
    {
        let journal_id = resolve_journal_id(volume)?;
        // Only the reasons `IndexStore` reconciles: see
        // [`HANDLED_REASON_MASK`].
        read_usn_journal_windows(&volume_path, start_usn, HANDLED_REASON_MASK, journal_id)
    }
    #[cfg(not(windows))]
    {
        Err(VolumeError::Unsupported)
    }
}

/// Queries journal state (`FSCTL_QUERY_USN_JOURNAL` returning real
/// `USN_JOURNAL_DATA_V0`). Dry-run gated.
pub fn query_usn_journal(volume: &str) -> Result<JournalInfo, VolumeError> {
    let volume_path = format!(r"\\.\{}", normalize_volume(volume));
    if zug_platform::skip_if_dry_run(
        "CreateFileW",
        format!("lpFileName={volume_path:?} dwDesiredAccess=0 share=FILE_SHARE_READ|FILE_SHARE_WRITE dwCreationDisposition=OPEN_EXISTING"),
    ) {
        let _ = zug_platform::skip_if_dry_run(
            "DeviceIoControl(FSCTL_QUERY_USN_JOURNAL)",
            format!("volume={volume:?}"),
        );
        return Ok(JournalInfo::default());
    }
    #[cfg(windows)]
    {
        query_usn_journal_windows(&volume_path)
    }
    #[cfg(not(windows))]
    {
        Err(VolumeError::Unsupported)
    }
}

/// Resolves the live journal instance id for `volume`. Dry-run/lab
/// returns 0 (tests never touch a volume handle); real runs query
/// `FSCTL_QUERY_USN_JOURNAL` and return its `UsnJournalID`.
pub fn resolve_journal_id(volume: &str) -> Result<u64, VolumeError> {
    if zug_platform::skip_if_dry_run(
        "DeviceIoControl(FSCTL_QUERY_USN_JOURNAL)",
        format!("volume={volume:?}"),
    ) {
        return Ok(0);
    }
    #[cfg(windows)]
    {
        let volume_path = format!(r"\\.\{}", normalize_volume(volume));
        query_usn_journal_windows(&volume_path).map(|info| info.journal_id)
    }
    #[cfg(not(windows))]
    {
        #[allow(unused_variables)]
        let _ = volume;
        Err(VolumeError::Unsupported)
    }
}

/// Normalizes `C` / `C:` / `c:` to `C:`.
pub fn normalize_volume(volume: &str) -> String {
    let trimmed = volume.trim();
    if (trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':') || trimmed.len() == 1 {
        format!("{}:", (trimmed.as_bytes()[0] as char).to_ascii_uppercase())
    } else {
        trimmed.to_owned()
    }
}

/// Builds an `MFT_ENUM_DATA_V0` input (24 bytes, LE).
pub fn build_enum_input(start_frn: u64, low_usn: i64, high_usn: i64) -> [u8; 24] {
    let mut buf = [0u8; 24];
    buf[0..8].copy_from_slice(&start_frn.to_le_bytes());
    buf[8..16].copy_from_slice(&low_usn.to_le_bytes());
    buf[16..24].copy_from_slice(&high_usn.to_le_bytes());
    buf
}

/// Builds a `READ_USN_JOURNAL_DATA_V0` input (40 bytes, LE).
pub fn build_read_input(start_usn: i64, reason_mask: u32, journal_id: u64) -> [u8; 40] {
    let mut buf = [0u8; 40];
    buf[0..8].copy_from_slice(&start_usn.to_le_bytes());
    buf[8..12].copy_from_slice(&reason_mask.to_le_bytes());
    // 12..16 ReturnOnlyOnClose = 0, 16..24 Timeout = 0,
    // 24..32 BytesToWaitFor = 0 (non-waiting read).
    buf[32..40].copy_from_slice(&journal_id.to_le_bytes());
    buf
}

/// Splits an `FSCTL_ENUM_USN_DATA` output into its FRN cursor and the
/// record bytes (`output[8..]). Returns `None` when shorter than 8.
pub fn split_enum_output(output: &[u8]) -> Option<(u64, &[u8])> {
    if output.len() < 8 {
        return None;
    }
    let cursor = u64::from_le_bytes([
        output[0], output[1], output[2], output[3], output[4], output[5], output[6], output[7],
    ]);
    Some((cursor, &output[8..]))
}

/// Splits an `FSCTL_READ_USN_JOURNAL` output into its USN cursor and
/// the record bytes (`output[8..]). Returns `None` when shorter than 8.
pub fn split_journal_output(output: &[u8]) -> Option<(i64, &[u8])> {
    if output.len() < 8 {
        return None;
    }
    let cursor = i64::from_le_bytes([
        output[0], output[1], output[2], output[3], output[4], output[5], output[6], output[7],
    ]);
    Some((cursor, &output[8..]))
}

/// Decodes `USN_JOURNAL_DATA_V0` (56 bytes, LE). Returns `None` when
/// the buffer is shorter than the struct.
pub fn parse_journal_data_v0(buf: &[u8]) -> Option<JournalInfo> {
    if buf.len() < 56 {
        return None;
    }
    let u64_at = |off: usize| -> u64 {
        u64::from_le_bytes([
            buf[off],
            buf[off + 1],
            buf[off + 2],
            buf[off + 3],
            buf[off + 4],
            buf[off + 5],
            buf[off + 6],
            buf[off + 7],
        ])
    };
    let i64_at = |off: usize| -> i64 { u64_at(off) as i64 };
    Some(JournalInfo {
        journal_id: u64_at(0),
        first_usn: i64_at(8),
        next_usn: i64_at(16),
        lowest_valid_usn: i64_at(24),
        max_usn: i64_at(32),
        maximum_size: u64_at(40),
        allocation_delta: u64_at(48),
    })
}

#[cfg(windows)]
fn open_volume(volume_path: &str) -> Result<windows::Win32::Foundation::HANDLE, VolumeError> {
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    let name: Vec<u16> = volume_path.encode_utf16().chain(Some(0)).collect();
    // SAFETY: name is NUL-terminated and alive for the call.
    let handle: windows::Win32::Foundation::HANDLE = unsafe {
        CreateFileW(
            windows::core::PCWSTR(name.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            Default::default(),
            None,
        )
    }
    .map_err(|_| VolumeError::Win32(unsafe { windows::Win32::Foundation::GetLastError().0 }))?;
    Ok(handle)
}

#[cfg(windows)]
fn enumerate_volume_usn_windows(
    volume_path: &str,
    start_frn: u64,
) -> Result<Vec<UsnRecord>, VolumeError> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::IO::DeviceIoControl;
    let handle = open_volume(volume_path)?;
    let mut all = Vec::new();
    let mut current_frn = start_frn;
    let mut fatal: Option<VolumeError> = None;
    // One page buffer for the whole enumeration (see [`PAGE_BYTES`]).
    let mut output = vec![0u8; PAGE_BYTES];
    for _page in 0..MAX_PAGES {
        let input = build_enum_input(current_frn, 0, i64::MAX);
        let mut returned = 0u32;
        // SAFETY: handle is a valid volume handle; buffers outlive the call.
        let result = unsafe {
            DeviceIoControl(
                handle,
                FSCTL_ENUM_USN_DATA,
                Some(input.as_ptr().cast::<std::ffi::c_void>()),
                input.len() as u32,
                Some(output.as_mut_ptr().cast::<std::ffi::c_void>()),
                output.len() as u32,
                Some(&mut returned),
                None,
            )
        };
        if result.is_err() {
            // Capture the error BEFORE CloseHandle overwrites it.
            let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
            if code == ERROR_HANDLE_EOF {
                break;
            }
            fatal = Some(VolumeError::Win32(code));
            break;
        }
        let returned_usize = returned as usize;
        let (cursor, record_bytes) = match split_enum_output(&output[..returned_usize]) {
            Some(pair) => pair,
            None => {
                fatal = Some(VolumeError::Parse(UsnParseError::InvalidLength {
                    length: returned,
                    available: returned_usize,
                }));
                break;
            }
        };
        if record_bytes.is_empty() {
            break;
        }
        let page = parse_usn_buffer(record_bytes).map_err(VolumeError::Parse);
        match page {
            Ok(mut page_records) => {
                let progressed = cursor != current_frn;
                all.append(&mut page_records);
                // Feed the cursor back unchanged (do not increment).
                current_frn = cursor;
                if !progressed {
                    // Re-feeding the same cursor would re-read this page
                    // forever; stop (this page was already collected).
                    break;
                }
            }
            Err(err) => {
                fatal = Some(err);
                break;
            }
        }
    }
    let _ = unsafe { CloseHandle(handle) };
    if let Some(err) = fatal {
        return Err(err);
    }
    Ok(all)
}

#[cfg(windows)]
fn read_usn_journal_windows(
    volume_path: &str,
    start_usn: i64,
    reason_mask: u32,
    journal_id: u64,
) -> Result<Vec<UsnRecord>, VolumeError> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::IO::DeviceIoControl;
    let handle = open_volume(volume_path)?;
    let mut all = Vec::new();
    let mut current_usn = start_usn;
    let mut fatal: Option<VolumeError> = None;
    // One page buffer for the whole read (see [`PAGE_BYTES`]).
    let mut output = vec![0u8; PAGE_BYTES];
    for _page in 0..MAX_PAGES {
        let input = build_read_input(current_usn, reason_mask, journal_id);
        let mut returned = 0u32;
        // SAFETY: handle is a valid volume handle; buffers outlive the call.
        let result = unsafe {
            DeviceIoControl(
                handle,
                FSCTL_READ_USN_JOURNAL,
                Some(input.as_ptr().cast::<std::ffi::c_void>()),
                input.len() as u32,
                Some(output.as_mut_ptr().cast::<std::ffi::c_void>()),
                output.len() as u32,
                Some(&mut returned),
                None,
            )
        };
        if result.is_err() {
            let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
            if code == ERROR_HANDLE_EOF {
                break;
            }
            fatal = Some(VolumeError::Win32(code));
            break;
        }
        let returned_usize = returned as usize;
        let (cursor, record_bytes) = match split_journal_output(&output[..returned_usize]) {
            Some(pair) => pair,
            None => {
                fatal = Some(VolumeError::Parse(UsnParseError::InvalidLength {
                    length: returned,
                    available: returned_usize,
                }));
                break;
            }
        };
        if record_bytes.is_empty() {
            break;
        }
        let page = parse_usn_buffer(record_bytes).map_err(VolumeError::Parse);
        match page {
            Ok(mut page_records) => {
                let progressed = cursor != current_usn;
                all.append(&mut page_records);
                current_usn = cursor;
                if !progressed {
                    break;
                }
            }
            Err(err) => {
                fatal = Some(err);
                break;
            }
        }
    }
    let _ = unsafe { CloseHandle(handle) };
    if let Some(err) = fatal {
        return Err(err);
    }
    Ok(all)
}

#[cfg(windows)]
fn query_usn_journal_windows(volume_path: &str) -> Result<JournalInfo, VolumeError> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::IO::DeviceIoControl;
    let handle = open_volume(volume_path)?;
    let mut output = vec![0u8; 56];
    let mut returned = 0u32;
    // SAFETY: handle is a valid volume handle; output outlives the call.
    let result = unsafe {
        DeviceIoControl(
            handle,
            FSCTL_QUERY_USN_JOURNAL,
            None,
            0,
            Some(output.as_mut_ptr().cast::<std::ffi::c_void>()),
            output.len() as u32,
            Some(&mut returned),
            None,
        )
    };
    if result.is_err() {
        let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
        let _ = unsafe { CloseHandle(handle) };
        return Err(VolumeError::Win32(code));
    }
    let _ = unsafe { CloseHandle(handle) };
    parse_journal_data_v0(&output[..returned as usize]).ok_or(VolumeError::Parse(
        UsnParseError::InvalidLength {
            length: returned,
            available: returned as usize,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_names_normalize_to_a_letter_and_colon() {
        assert_eq!(normalize_volume("C"), "C:");
        assert_eq!(normalize_volume("c:"), "C:");
        assert_eq!(normalize_volume("D:"), "D:");
    }

    #[test]
    fn enum_and_read_input_layouts_match_win32() {
        let input = build_enum_input(123, 1, 2);
        assert_eq!(input.len(), 24);
        assert_eq!(&input[0..8], &123u64.to_le_bytes());
        assert_eq!(&input[8..16], &1i64.to_le_bytes());
        assert_eq!(&input[16..24], &2i64.to_le_bytes());

        let read = build_read_input(456, 0xFF, 789);
        assert_eq!(read.len(), 40);
        assert_eq!(&read[0..8], &456i64.to_le_bytes());
        assert_eq!(&read[8..12], &0xFFu32.to_le_bytes());
        assert_eq!(&read[32..40], &789u64.to_le_bytes());
        // Timeout / BytesToWaitFor are zero (non-waiting).
        assert_eq!(read[16..32], [0u8; 16]);
    }

    #[test]
    fn output_split_reads_the_eight_byte_cursor() {
        let mut page = 999u64.to_le_bytes().to_vec();
        page.extend_from_slice(b"records...");
        let (cursor, rest) = split_enum_output(&page).expect("split enum");
        assert_eq!(cursor, 999);
        assert_eq!(rest, b"records...");
        let (cursor, rest) = split_journal_output(&page).expect("split journal");
        assert_eq!(cursor, 999);
        assert_eq!(rest, b"records...");
        assert!(split_enum_output(&[0u8; 4]).is_none());
        assert!(split_journal_output(&[0u8; 4]).is_none());
    }

    #[test]
    fn journal_data_v0_decodes_all_fields() {
        let mut buf = vec![0u8; 56];
        buf[0..8].copy_from_slice(&7u64.to_le_bytes());
        buf[8..16].copy_from_slice(&100i64.to_le_bytes());
        buf[16..24].copy_from_slice(&200i64.to_le_bytes());
        buf[24..32].copy_from_slice(&50i64.to_le_bytes());
        buf[32..40].copy_from_slice(&900i64.to_le_bytes());
        buf[40..48].copy_from_slice(&1_048_576u64.to_le_bytes());
        buf[48..56].copy_from_slice(&65_536u64.to_le_bytes());
        let info = parse_journal_data_v0(&buf).expect("v0");
        assert_eq!(info.journal_id, 7);
        assert_eq!(info.first_usn, 100);
        assert_eq!(info.next_usn, 200);
        assert_eq!(info.lowest_valid_usn, 50);
        assert_eq!(info.max_usn, 900);
        assert_eq!(info.maximum_size, 1_048_576);
        assert_eq!(info.allocation_delta, 65_536);
        assert_eq!(info.start_usn(), 100);
        assert!(parse_journal_data_v0(&buf[..40]).is_none());
    }

    #[test]
    fn volume_reader_is_dry_run_gated_and_never_opens_a_handle_in_lab() {
        let _guard = crate::DRY_RUN_TEST_LOCK.lock().expect("lock");
        let prior = std::env::var_os("ZUG_DRY_RUN");
        unsafe { std::env::set_var("ZUG_DRY_RUN", "1") };
        zug_platform::log().clear();
        let records = enumerate_volume_usn("C:", 0).expect("dry-run enumerate");
        assert!(records.is_empty());
        let entries = zug_platform::log().entries();
        assert!(entries.iter().any(|e| e.api == "CreateFileW"));
        assert!(entries.iter().any(|e| e.api.contains("FSCTL_ENUM_USN")));
        zug_platform::log().clear();
        let journal = read_usn_journal("C:", 42).expect("dry-run journal");
        assert!(journal.is_empty());
        assert!(zug_platform::log().entries().len() >= 2);
        assert!(
            zug_platform::log()
                .entries()
                .iter()
                .any(|entry| entry.api.contains("FSCTL_READ_USN_JOURNAL")
                    && entry.detail.contains("reason_mask=0x")),
            "the journal read intent records the handled reason mask"
        );
        zug_platform::log().clear();
        let info = query_usn_journal("C:").expect("dry-run query");
        assert_eq!(info.first_usn, 0);
        assert_eq!(info.next_usn, 0);
        zug_platform::log().clear();
        match prior {
            Some(v) => unsafe { std::env::set_var("ZUG_DRY_RUN", v) },
            None => unsafe { std::env::remove_var("ZUG_DRY_RUN") },
        }
    }

    #[test]
    fn fsctl_codes_match_the_windows_crate() {
        assert_eq!(FSCTL_ENUM_USN_DATA, 590003);
        assert_eq!(FSCTL_READ_USN_JOURNAL, 590011);
        assert_eq!(FSCTL_QUERY_USN_JOURNAL, 590068);
        assert_eq!(ERROR_HANDLE_EOF, 38);
    }

    #[test]
    fn only_the_handled_reasons_are_requested_from_the_journal() {
        use crate::usn::{
            USN_REASON_CLOSE, USN_REASON_DATA_OVERWRITE, USN_REASON_FILE_CREATE,
            USN_REASON_FILE_DELETE, USN_REASON_RENAME_NEW_NAME, USN_REASON_RENAME_OLD_NAME,
            USN_REASON_SECURITY_CHANGE,
        };
        assert_eq!(
            HANDLED_REASON_MASK,
            USN_REASON_FILE_CREATE
                | USN_REASON_FILE_DELETE
                | USN_REASON_RENAME_OLD_NAME
                | USN_REASON_RENAME_NEW_NAME
        );
        for unhandled in [
            USN_REASON_DATA_OVERWRITE,
            USN_REASON_SECURITY_CHANGE,
            USN_REASON_CLOSE,
        ] {
            assert_eq!(
                HANDLED_REASON_MASK & unhandled,
                0,
                "0x{unhandled:08X} is not reconciled by the store"
            );
        }
        // The mask is what actually goes on the wire.
        let input = build_read_input(1, HANDLED_REASON_MASK, 0);
        assert_eq!(&input[8..12], &HANDLED_REASON_MASK.to_le_bytes());
        assert_eq!(PAGE_BYTES, 1024 * 1024);
    }

    #[test]
    fn read_input_uses_queried_journal_id() {
        // A journal queried (56B V0) carries the instance id that the
        // live read must pass back in READ_USN_JOURNAL_DATA_V0.
        let mut v0 = vec![0u8; 56];
        v0[0..8].copy_from_slice(&42u64.to_le_bytes());
        let queried = parse_journal_data_v0(&v0).expect("v0");
        let input = build_read_input(1000, u32::MAX, queried.journal_id);
        assert_eq!(&input[32..40], &42u64.to_le_bytes());
    }

    #[test]
    fn resolve_journal_id_in_lab_is_zero() {
        let _guard = crate::DRY_RUN_TEST_LOCK.lock().expect("lock");
        let prior = std::env::var_os("ZUG_DRY_RUN");
        unsafe { std::env::set_var("ZUG_DRY_RUN", "1") };
        zug_platform::log().clear();
        assert_eq!(resolve_journal_id("C:"), Ok(0));
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "DeviceIoControl(FSCTL_QUERY_USN_JOURNAL)"));
        zug_platform::log().clear();
        match prior {
            Some(v) => unsafe { std::env::set_var("ZUG_DRY_RUN", v) },
            None => unsafe { std::env::remove_var("ZUG_DRY_RUN") },
        }
    }
}
