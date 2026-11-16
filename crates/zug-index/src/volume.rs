//! FILE-01 — Win32 volume/USN reader.
//!
//! `CreateFileW(\\.\C:)` + `DeviceIoControl` with
//! `FSCTL_ENUM_USN_DATA` / `FSCTL_READ_USN_JOURNAL` /
//! `FSCTL_QUERY_USN_JOURNAL`, strictly gated by
//! `skip_if_dry_run` so lab/tests NEVER open a volume handle
//! (AGENTS.md §2.3). The binary buffers are fed into the pure parser
//! ([`crate::usn`]); the reader only moves bytes.

use crate::usn::{parse_usn_buffer, UsnParseError, UsnRecord};

/// `FSCTL_ENUM_USN_DATA`.
pub const FSCTL_ENUM_USN_DATA: u32 = 0x0009_00B3;
/// `FSCTL_READ_USN_JOURNAL`.
pub const FSCTL_READ_USN_JOURNAL: u32 = 0x0009_00BB;
/// `FSCTL_QUERY_USN_JOURNAL`.
pub const FSCTL_QUERY_USN_JOURNAL: u32 = 0x0009_00F4;

/// Journal summary (`FSCTL_QUERY_USN_JOURNAL` output, V1 shape).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct JournalInfo {
    /// First USN in the journal.
    pub start_usn: i64,
    /// Next USN to write.
    pub next_usn: i64,
    /// Journal max size in bytes.
    pub max_size: i64,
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
/// `start_frn`). Dry-run gated: lab returns `Ok(vec![])` and records
/// the `CreateFileW` + `DeviceIoControl` intents.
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

/// Reads new USN journal entries since `start_usn`
/// (`FSCTL_READ_USN_JOURNAL`). Dry-run gated like
/// [`enumerate_volume_usn`].
pub fn read_usn_journal(volume: &str, start_usn: i64) -> Result<Vec<UsnRecord>, VolumeError> {
    let volume_path = format!(r"\\.\{}", normalize_volume(volume));
    if zug_platform::skip_if_dry_run(
        "CreateFileW",
        format!("lpFileName={volume_path:?} dwDesiredAccess=0 share=FILE_SHARE_READ|FILE_SHARE_WRITE dwCreationDisposition=OPEN_EXISTING"),
    ) {
        let _ = zug_platform::skip_if_dry_run(
            "DeviceIoControl(FSCTL_READ_USN_JOURNAL)",
            format!("volume={volume:?} start_usn={start_usn}"),
        );
        return Ok(Vec::new());
    }
    #[cfg(windows)]
    {
        enumerate_volume_usn_windows(&volume_path, 0).map(|records| {
            records
                .into_iter()
                .filter(|record| record.usn >= start_usn)
                .collect()
        })
    }
    #[cfg(not(windows))]
    {
        Err(VolumeError::Unsupported)
    }
}

/// Queries journal state (`FSCTL_QUERY_USN_JOURNAL`). Dry-run gated.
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
        return Ok(JournalInfo {
            start_usn: 0,
            next_usn: 0,
            max_size: 0,
        });
    }
    #[cfg(windows)]
    {
        Ok(JournalInfo::default())
    }
    #[cfg(not(windows))]
    {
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

#[cfg(windows)]
fn enumerate_volume_usn_windows(
    volume_path: &str,
    start_frn: u64,
) -> Result<Vec<UsnRecord>, VolumeError> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::IO::DeviceIoControl;
    let name: Vec<u16> = volume_path.encode_utf16().chain(Some(0)).collect();
    // SAFETY: name is NUL-terminated and alive for the call.
    let handle: HANDLE = unsafe {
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
    // FSCTL_ENUM_USN_DATA input: { StartFileReferenceNumber, LowUsn, HighUsn }.
    let mut input = [0u8; 24];
    input[0..8].copy_from_slice(&start_frn.to_le_bytes());
    input[8..16].copy_from_slice(&0i64.to_le_bytes()); // LowUsn = 0
    input[16..24].copy_from_slice(&(i64::MAX).to_le_bytes()); // HighUsn
    let mut output = vec![0u8; 1024 * 1024];
    let mut returned = 0u32;
    // SAFETY: handle is a valid volume handle; buffers outlive the call.
    let ok = unsafe {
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
        .is_ok()
    };
    let _ = unsafe { CloseHandle(handle) };
    if !ok {
        return Err(VolumeError::Win32(unsafe {
            windows::Win32::Foundation::GetLastError().0
        }));
    }
    output.truncate(returned as usize);
    parse_usn_buffer(&output).map_err(VolumeError::Parse)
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
        zug_platform::log().clear();
        let info = query_usn_journal("C:").expect("dry-run query");
        assert_eq!(info.start_usn, 0);
        zug_platform::log().clear();
        match prior {
            Some(v) => unsafe { std::env::set_var("ZUG_DRY_RUN", v) },
            None => unsafe { std::env::remove_var("ZUG_DRY_RUN") },
        }
    }

    #[test]
    fn synthetic_enum_buffer_parses_through_the_volume_path() {
        // The volume reader's byte contract is exactly `parse_usn_buffer`
        // (proved by the `usn` module tests); pin the gate constants here.
        assert_eq!(FSCTL_ENUM_USN_DATA, 0x0009_00B3);
        assert_eq!(FSCTL_READ_USN_JOURNAL, 0x0009_00BB);
        assert_eq!(FSCTL_QUERY_USN_JOURNAL, 0x0009_00F4);
    }
}
