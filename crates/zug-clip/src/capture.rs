//! Clipboard capture: the `WM_CLIPBOARDUPDATE` listener and the reader.
//!
//! Both entry points are gated behind `zug_platform::skip_if_dry_run`
//! *before* any Win32 call: under `ZUG_DRY_RUN=1` / lab mode they record
//! the intended call in the platform dry-run log and return a
//! [`ListenerStatus::DryRunSkipped`] / [`CaptureOutcome::DryRunSkipped`],
//! so tests and lab runs never touch the host clipboard (AGENTS.md
//! §2.2/§2.4). All `unsafe` Win32 blocks carry a `// SAFETY:` note:
//! each is a direct wrapper call whose handles are owned by the caller
//! for the call's duration, or a `GlobalLock` read bounded by
//! `GlobalSize` and copied out before `GlobalUnlock`.

use crate::error::ClipError;
use crate::item::{build_item, FormatBlob, FORMAT_DIBV5, FORMAT_HDROP, FORMAT_UNICODE_TEXT};
use crate::privacy::PrivacyFilter;
use crate::store::{ClipboardStore, InsertOutcome};
use std::time::{SystemTime, UNIX_EPOCH};

/// Standard clipboard format ids (Win32 `CF_*`).
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const CF_DIBV5: u32 = 17;

/// Registered (custom) clipboard format names CLIP-01 must capture.
const FORMAT_HTML_ID: &str = "HTML Format";
const FORMAT_RTF_ID: &str = "Rich Text Format";
const FORMAT_PNG_ID: &str = "PNG";

/// Outcome of one capture attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureOutcome {
    /// A new item was stored.
    Captured,
    /// The copy was already stored (same content hash).
    Duplicate,
    /// The clipboard held no readable formats.
    EmptyClipboard,
    /// Dry-run: the real clipboard was not touched.
    DryRunSkipped,
    /// The privacy filter excluded the copy (CLIP-02): nothing written.
    /// Ask `filter.exclusion_reason(..)` for the reason.
    Filtered,
}

/// Result of starting / stopping the format listener.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListenerStatus {
    /// `AddClipboardFormatListener` / `RemoveClipboardFormatListener` ran.
    Registered,
    /// Dry-run: the real call was recorded, not executed.
    DryRunSkipped,
}

/// Current wall-clock time in Unix milliseconds.
pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|dur| dur.as_millis() as i64)
        .unwrap_or(0)
}

/// Whether this process is in dry-run (tests / lab): the real clipboard
/// must not be touched. Public so callers can skip capture entirely.
pub fn real_clipboard_enabled() -> bool {
    !zug_platform::dry_run_enabled()
}

/// Capture the current clipboard into `store`.
///
/// `source_app` is recorded verbatim; pass [`foreground_app_name`]`()` when
/// the caller has no better source. Pure [`capture_formats`] does the
/// grouping/dedupe without touching Win32 and is what tests drive.
pub fn capture_once(
    store: &mut ClipboardStore,
    source_app: &str,
) -> Result<CaptureOutcome, ClipError> {
    let formats = match read_clipboard_formats() {
        Ok(formats) => formats,
        Err(ClipError::DryRun(_)) => return Ok(CaptureOutcome::DryRunSkipped),
        Err(ClipError::NoData) => return Ok(CaptureOutcome::EmptyClipboard),
        Err(err) => return Err(err),
    };
    capture_formats(store, formats, source_app, now_unix_ms())
}

/// Capture the current clipboard into `store`, honouring `filter`.
///
/// Unlike [`capture_once`] this stores nothing when the privacy filter
/// (CLIP-02) excludes the copy: marker formats, denylisted apps and
/// secret-like text are dropped before any SQLite write. Prefer this
/// on the live path; [`capture_formats`] stays filter-free so storage
/// tests can drive it directly.
pub fn capture_once_checked(
    store: &mut ClipboardStore,
    source_app: &str,
    filter: &PrivacyFilter,
) -> Result<CaptureOutcome, ClipError> {
    let formats = match read_clipboard_formats() {
        Ok(formats) => formats,
        Err(ClipError::DryRun(_)) => return Ok(CaptureOutcome::DryRunSkipped),
        Err(ClipError::NoData) => return Ok(CaptureOutcome::EmptyClipboard),
        Err(err) => return Err(err),
    };
    capture_checked(store, formats, source_app, now_unix_ms(), filter)
}

/// Group + dedupe + store already-read formats under `filter`.
///
/// When `filter.exclusion_reason` reports a reason, the copy is dropped
/// whole ( [`CaptureOutcome::Filtered`] ) and the reason is not logged
/// (it may be secret content). Pure, no Win32: unit-testable.
pub fn capture_checked(
    store: &mut ClipboardStore,
    formats: Vec<FormatBlob>,
    source_app: &str,
    captured_at_ms: i64,
    filter: &PrivacyFilter,
) -> Result<CaptureOutcome, ClipError> {
    if filter.should_ignore(&formats, source_app) {
        return Ok(CaptureOutcome::Filtered);
    }
    capture_formats(store, formats, source_app, captured_at_ms)
}

/// Group + dedupe + store already-read formats (no Win32, no dry-run).
pub fn capture_formats(
    store: &mut ClipboardStore,
    formats: Vec<FormatBlob>,
    source_app: &str,
    captured_at_ms: i64,
) -> Result<CaptureOutcome, ClipError> {
    let Some(item) = build_item(formats, source_app, captured_at_ms) else {
        return Ok(CaptureOutcome::EmptyClipboard);
    };
    Ok(match store.insert(&item)? {
        InsertOutcome::Inserted => CaptureOutcome::Captured,
        InsertOutcome::Duplicate => CaptureOutcome::Duplicate,
    })
}

/// The `WM_CLIPBOARDUPDATE` listener for one window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipboardListener {
    /// Window that receives `WM_CLIPBOARDUPDATE` (raw `HWND`).
    pub hwnd: isize,
}

impl ClipboardListener {
    /// Register `hwnd` for clipboard updates. Dry-run records the call
    /// and returns [`ListenerStatus::DryRunSkipped`] without any Win32.
    pub fn start(self) -> Result<ListenerStatus, ClipError> {
        if zug_platform::skip_if_dry_run(
            "AddClipboardFormatListener",
            format!("hwnd=0x{hwnd:x}", hwnd = self.hwnd),
        ) {
            return Ok(ListenerStatus::DryRunSkipped);
        }
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::HWND;
            // SAFETY: hwnd is the caller's live window, owned for the call.
            let result = unsafe {
                windows::Win32::System::DataExchange::AddClipboardFormatListener(HWND(
                    self.hwnd as *mut std::ffi::c_void,
                ))
            };
            result.map_err(|err| ClipError::Win32(err.to_string()))?;
            let _ = zug_platform::applied();
            Ok(ListenerStatus::Registered)
        }
        #[cfg(not(windows))]
        {
            Err(ClipError::Unsupported)
        }
    }

    /// Unregister `hwnd`. Same dry-run gate as [`ClipboardListener::start`].
    pub fn stop(self) -> Result<ListenerStatus, ClipError> {
        if zug_platform::skip_if_dry_run(
            "RemoveClipboardFormatListener",
            format!("hwnd=0x{hwnd:x}", hwnd = self.hwnd),
        ) {
            return Ok(ListenerStatus::DryRunSkipped);
        }
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::HWND;
            // SAFETY: hwnd is the caller's live window, owned for the call.
            let result = unsafe {
                windows::Win32::System::DataExchange::RemoveClipboardFormatListener(HWND(
                    self.hwnd as *mut std::ffi::c_void,
                ))
            };
            result.map_err(|err| ClipError::Win32(err.to_string()))?;
            Ok(ListenerStatus::Registered)
        }
        #[cfg(not(windows))]
        {
            Err(ClipError::Unsupported)
        }
    }
}

/// Read every format currently on the clipboard.
///
/// Dry-run first: records `OpenClipboard` and returns
/// [`ClipError::DryRun`] without opening the real clipboard.
pub fn read_clipboard_formats() -> Result<Vec<FormatBlob>, ClipError> {
    if zug_platform::skip_if_dry_run("OpenClipboard", "hwnd=NULL") {
        return Err(ClipError::DryRun("OpenClipboard"));
    }
    read_clipboard_formats_real()
}

#[cfg(windows)]
fn is_hglobal_clipboard_format(format: u32) -> bool {
    // Only HGLOBAL-backed standard formats (TEXT=1, OEMTEXT=7, DIB=8,
    // RIFF=11, WAVE=12, UNICODETEXT=13, HDROP=15, LOCALE=16, DIBV5=17) and
    // registered private/named formats (>= 0xC000) may be passed to
    // GlobalSize/GlobalLock; GDI handle formats (CF_BITMAP, CF_PALETTE,
    // CF_ENHMETAFILE, etc.) are excluded.
    matches!(
        format,
        1 | 7 | 8 | 11 | 12 | 13 | 15 | 16 | 17 | 0xC000..=0xFFFF
    )
}

#[cfg(windows)]
fn read_clipboard_formats_real() -> Result<Vec<FormatBlob>, ClipError> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EnumClipboardFormats, GetClipboardData, OpenClipboard,
    };
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    struct ClipboardGuard;
    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            // SAFETY: Constructed only immediately after OpenClipboard succeeded.
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    // OpenClipboard fails while another app holds the clipboard; brief
    // retry is the standard practice before giving up for this update.
    let mut opened = false;
    for _ in 0..5 {
        // SAFETY: NULL owner inserts the caller's thread into the
        // clipboard owner chain atomically; no handle is dereferenced.
        opened = unsafe { OpenClipboard(None).is_ok() };
        if opened {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    if !opened {
        return Err(ClipError::NoData);
    }
    let _clipboard_guard = ClipboardGuard;
    let mut formats: Vec<FormatBlob> = Vec::new();
    let mut format: u32 = 0;
    loop {
        // SAFETY: after OpenClipboard, every returned id is valid until
        // CloseClipboard; 0 terminates the enumeration.
        format = unsafe { EnumClipboardFormats(format) };
        if format == 0 {
            break;
        }
        if !is_hglobal_clipboard_format(format) {
            continue;
        }
        // SAFETY: the format id came from EnumClipboardFormats on the
        // open clipboard and is guaranteed to back an HGLOBAL handle.
        let handle = unsafe { GetClipboardData(format) }.unwrap_or_default();
        if handle.0.is_null() {
            continue;
        }
        let global = HGLOBAL(handle.0);
        // SAFETY: handle is a live HGLOBAL handle on the open clipboard.
        let size = unsafe { GlobalSize(global) };
        if size == 0 {
            continue;
        }
        // SAFETY: GlobalLock returns a pointer valid for `size` bytes
        // (checked non-null and non-empty) until GlobalUnlock.
        let ptr = unsafe { GlobalLock(global) };
        if ptr.is_null() {
            continue;
        }
        // SAFETY: see GlobalLock above; bytes are copied out immediately.
        let data = unsafe { std::slice::from_raw_parts(ptr as *const u8, size).to_vec() };
        // SAFETY: balances the GlobalLock above on the same handle.
        unsafe {
            let _ = GlobalUnlock(global);
        }
        let name = match format {
            CF_UNICODETEXT => FORMAT_UNICODE_TEXT.to_owned(),
            CF_HDROP => FORMAT_HDROP.to_owned(),
            CF_DIBV5 => FORMAT_DIBV5.to_owned(),
            other => {
                let name = format_name(other);
                if name.is_empty() {
                    continue;
                }
                name
            }
        };
        formats.push(FormatBlob::new(name, data));
    }
    drop(_clipboard_guard);
    let _ = (FORMAT_HTML_ID, FORMAT_RTF_ID, FORMAT_PNG_ID);
    if formats.is_empty() {
        Err(ClipError::NoData)
    } else {
        Ok(formats)
    }
}

#[cfg(windows)]
fn format_name(format: u32) -> String {
    use windows::Win32::System::DataExchange::GetClipboardFormatNameW;
    // Fixed-size stack buffer per the Win32 contract.
    let mut buf = [0u16; 256];
    // SAFETY: buf is a live writable buffer; the call writes at most
    // buf.len() UTF-16 code units plus its NUL.
    let len = unsafe { GetClipboardFormatNameW(format, &mut buf) };
    if len == 0 || len as usize >= buf.len() {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

#[cfg(not(windows))]
fn read_clipboard_formats_real() -> Result<Vec<FormatBlob>, ClipError> {
    Err(ClipError::Unsupported)
}

/// Best-effort name of the window that owned the last copy.
///
/// Returns `None` under dry-run (records the call, makes no Win32 call)
/// and whenever the foreground window cannot be read.
pub fn foreground_app_name() -> Option<String> {
    if zug_platform::skip_if_dry_run("GetForegroundWindow", "hwnd_foreground") {
        return None;
    }
    foreground_app_name_real()
}

#[cfg(windows)]
fn foreground_app_name_real() -> Option<String> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW,
    };
    // SAFETY: GetForegroundWindow returns an owned HWND handle; a null
    // HWND is handled by returning None, never dereferenced.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    // SAFETY: hwnd is a live window handle returned above.
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return None;
    }
    let mut buf = vec![0u16; len as usize + 1];
    // SAFETY: buf is a live writable buffer sized len+1; the call writes
    // at most its UTF-16 text plus a NUL terminator.
    let written = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if written <= 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..written as usize]))
}

#[cfg(not(windows))]
fn foreground_app_name_real() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{build_item, FormatBlob, FORMAT_HTML, FORMAT_UNICODE_TEXT};

    // Serializes every zug-clip test that mutates the process-wide
    // dry-run env / lab flag (see `crate::test_env_lock`).
    fn with_dry_run<T>(f: impl FnOnce() -> T) -> T {
        let _guard = crate::test_env_lock();
        std::env::set_var("ZUG_DRY_RUN", "1");
        let out = f();
        std::env::remove_var("ZUG_DRY_RUN");
        out
    }

    #[test]
    fn listener_and_reader_are_dry_run_gated() {
        with_dry_run(|| {
            assert!(!real_clipboard_enabled());
            assert_eq!(
                ClipboardListener { hwnd: 0x1234 }.start(),
                Ok(ListenerStatus::DryRunSkipped)
            );
            assert_eq!(
                ClipboardListener { hwnd: 0x1234 }.stop(),
                Ok(ListenerStatus::DryRunSkipped)
            );
            assert_eq!(
                read_clipboard_formats(),
                Err(ClipError::DryRun("OpenClipboard"))
            );
            assert_eq!(foreground_app_name(), None);
            let mut store = ClipboardStore::in_memory().expect("store");
            assert_eq!(
                capture_once(&mut store, "Test"),
                Ok(CaptureOutcome::DryRunSkipped)
            );
            assert_eq!(store.count(), Ok(0), "dry-run writes nothing");
        });
    }

    #[test]
    fn capture_formats_groups_and_dedupes_without_win32() {
        let mut store = ClipboardStore::in_memory().expect("store");
        let formats = || {
            vec![
                FormatBlob::new(
                    FORMAT_UNICODE_TEXT,
                    "ada@example.com"
                        .encode_utf16()
                        .flat_map(u16::to_le_bytes)
                        .collect(),
                ),
                FormatBlob::new(FORMAT_HTML, b"<p>ada</p>".to_vec()),
            ]
        };
        assert_eq!(
            capture_formats(&mut store, formats(), "Mail", 1000),
            Ok(CaptureOutcome::Captured)
        );
        assert_eq!(
            capture_formats(&mut store, formats(), "Mail", 2000),
            Ok(CaptureOutcome::Duplicate)
        );
        assert_eq!(
            capture_formats(&mut store, vec![], "Mail", 0),
            Ok(CaptureOutcome::EmptyClipboard)
        );
        assert_eq!(store.count(), Ok(1));
        let item = store.list_recent(1).expect("list")[0].clone();
        assert_eq!(
            item.kind,
            crate::kind::ItemKind::Email,
            "grouped copy classified by text"
        );
        // Cross-check against the pure builder used by capture_formats.
        let built = build_item(formats(), "Mail", 1000).expect("item");
        assert_eq!(item.id, built.id);
    }

    #[test]
    fn capture_checked_drops_excluded_copies_before_writing() {
        use crate::privacy::PrivacyFilter;
        let filter = PrivacyFilter::with_defaults().expect("defaults");
        let mut store = ClipboardStore::in_memory().expect("store");
        let text = |text: &str| {
            vec![FormatBlob::new(
                FORMAT_UNICODE_TEXT,
                text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            )]
        };
        // Secret text and denylisted apps never reach SQLite.
        assert_eq!(
            capture_checked(&mut store, text("sk-abcdefgh123"), "Notepad++", 0, &filter),
            Ok(CaptureOutcome::Filtered)
        );
        assert_eq!(
            capture_checked(&mut store, text("hello"), "1Password", 0, &filter),
            Ok(CaptureOutcome::Filtered)
        );
        assert_eq!(store.count(), Ok(0), "excluded copies write nothing");
        // Ordinary copies flow through the normal capture path.
        assert_eq!(
            capture_checked(&mut store, text("hello"), "Notepad++", 0, &filter),
            Ok(CaptureOutcome::Captured)
        );
        assert_eq!(store.count(), Ok(1));
    }

    #[test]
    fn now_unix_ms_is_positive() {
        assert!(now_unix_ms() > 0);
    }

    #[test]
    fn lab_fake_history_maps_to_capture_kinds() {
        // The LAB-10 fake history must classify to the same kinds CLIP-01
        // reports for injected formats of the matching shape.
        for entry in zug_lab::fake_clipboard_history() {
            let formats = match entry.kind {
                zug_lab::ClipboardKind::Text | zug_lab::ClipboardKind::Link => {
                    vec![FormatBlob::new(
                        FORMAT_UNICODE_TEXT,
                        entry
                            .text
                            .encode_utf16()
                            .flat_map(u16::to_le_bytes)
                            .collect(),
                    )]
                }
                zug_lab::ClipboardKind::Image => {
                    vec![FormatBlob::new(
                        crate::item::FORMAT_PNG,
                        entry.text.as_bytes().to_vec(),
                    )]
                }
                zug_lab::ClipboardKind::Sensitive => continue,
            };
            let item = build_item(formats, &entry.source_app, 0).expect("fake item");
            let expected = match entry.kind {
                zug_lab::ClipboardKind::Text => crate::kind::ItemKind::Text,
                zug_lab::ClipboardKind::Link => crate::kind::ItemKind::Link,
                zug_lab::ClipboardKind::Image => crate::kind::ItemKind::Image,
                zug_lab::ClipboardKind::Sensitive => unreachable!(),
            };
            assert_eq!(item.kind, expected, "fake entry {}", entry.id);
        }
    }

    /// BUG-13: Exhaustive check over all 65,536 Win32 clipboard format IDs
    /// proving GDI-handle formats (`CF_BITMAP`, `CF_METAFILEPICT`, `CF_PALETTE`,
    /// `CF_ENHMETAFILE`) are never passed to `GlobalSize`/`GlobalLock`.
    #[cfg(windows)]
    #[test]
    fn prop_hglobal_format_allow_list_exhaustive() {
        for format in 0u32..=0xFFFF {
            let expected = matches!(
                format,
                1 | 7 | 8 | 11 | 12 | 13 | 15 | 16 | 17 | 0xC000..=0xFFFF
            );
            assert_eq!(
                is_hglobal_clipboard_format(format),
                expected,
                "clipboard format {format:#x} misclassified"
            );
        }
        // Explicit guard on dangerous GDI handle formats.
        for gdi in [2u32, 3, 9, 14] {
            assert!(!is_hglobal_clipboard_format(gdi));
        }
    }
}
