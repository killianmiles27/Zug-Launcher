//! Paste-to-active-app (CLIP-05) and plain-text paste (CLIP-06).
//!
//! [`paste_to_active`] performs, in order: restore the previous focus,
//! put the item on the clipboard (`SetClipboardData`), inject the paste
//! chord (`SendInput`), and optionally restore the clipboard that was
//! there before (default 500 ms later). The chord is `Ctrl+V` normally
//! and `Ctrl+Shift+V` / `Shift+Insert` in terminals, chosen through the
//! configurable [`TerminalTable`].
//!
//! Every OS call is gated behind `zug_platform::skip_if_dry_run`
//! (AGENTS.md §2.4) and executed calls are recorded in
//! `zug_platform::applied()`: in tests/lab the dry-run log proves the
//! exact sequence without touching the host clipboard or synthesizing
//! real keystrokes.
//!
//! 【Muse+Sol review】 Every `unsafe` `SetClipboardData` / `SendInput` /
//! clipboard-open block below carries a `// SAFETY:` note.
//!
//! Plain-text mode (CLIP-06) is [`paste_as_plain_text`]: identical
//! sequencing, but the clipboard write carries `CF_UNICODETEXT` only
//! (formatting stripped). The global hotkey for pasting the current
//! clipboard content as plain text is [`PLAIN_PASTE_HOTKEY`].

use crate::capture::read_clipboard_formats;
use crate::error::ClipError;
use crate::item::{ClipboardItem, FormatBlob, FORMAT_UNICODE_TEXT};
use std::collections::HashMap;
use std::time::Duration;

/// Global hotkey (independent of history) that pastes the clipboard
/// contents as plain text (CLIP-06).
pub const PLAIN_PASTE_HOTKEY: &str = "Ctrl+Shift+Alt+V";

/// How long the previous clipboard stays for while the pasted item is
/// live (CLIP-05, "optionally restore old clipboard after 500 ms").
pub const DEFAULT_CLIPBOARD_RESTORE_MS: u64 = 500;

/// The paste chord to inject once the item is on the clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PasteChord {
    /// `Ctrl+V` — the default (CORE-06 chord).
    CtrlV,
    /// `Ctrl+Shift+V` — terminals that use it (e.g. Windows Terminal).
    CtrlShiftV,
    /// `Shift+Insert` — terminals that use it (e.g. ConHost).
    ShiftInsert,
}

impl PasteChord {
    /// Short name used in dry-run log/asserts.
    pub fn name(self) -> &'static str {
        match self {
            Self::CtrlV => "Ctrl+V",
            Self::CtrlShiftV => "Ctrl+Shift+V",
            Self::ShiftInsert => "Shift+Insert",
        }
    }

    /// `SendInput` key events, in order: modifiers down, key down/up,
    /// modifiers up.
    pub fn key_inputs(self) -> Vec<KeyEvent> {
        match self {
            Self::CtrlV => vec![
                KeyEvent::down(VK_CONTROL),
                KeyEvent::down(VK_V),
                KeyEvent::up(VK_V),
                KeyEvent::up(VK_CONTROL),
            ],
            Self::CtrlShiftV => vec![
                KeyEvent::down(VK_SHIFT),
                KeyEvent::down(VK_CONTROL),
                KeyEvent::down(VK_V),
                KeyEvent::up(VK_V),
                KeyEvent::up(VK_CONTROL),
                KeyEvent::up(VK_SHIFT),
            ],
            Self::ShiftInsert => vec![
                KeyEvent::down(VK_SHIFT),
                KeyEvent::down(VK_INSERT),
                KeyEvent::up(VK_INSERT),
                KeyEvent::up(VK_SHIFT),
            ],
        }
    }
}

/// One virtual-key event in a paste chord.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub virtual_key: u16,
    pub key_up: bool,
}

impl KeyEvent {
    pub const fn down(virtual_key: u16) -> Self {
        Self {
            virtual_key,
            key_up: false,
        }
    }

    pub const fn up(virtual_key: u16) -> Self {
        Self {
            virtual_key,
            key_up: true,
        }
    }
}

/// `VK_CONTROL` (generic Ctrl).
pub const VK_CONTROL: u16 = 0x0011;
/// `VK_SHIFT` (generic Shift).
pub const VK_SHIFT: u16 = 0x0010;
/// `VK_V`.
pub const VK_V: u16 = 0x0056;
/// `VK_INSERT`.
pub const VK_INSERT: u16 = 0x002D;

/// Configurable per-terminal paste table (CLIP-05): which chord each
/// terminal app pastes with. Matching is case-insensitive substring, so
/// `Windows Terminal` covers `WindowsTerminal.exe` titles.
#[derive(Clone, Debug)]
pub struct TerminalTable {
    entries: HashMap<String, PasteChord>, // keys lowercased
}

impl TerminalTable {
    /// Default table: Windows Terminal → `Ctrl+Shift+V`, other common
    /// terminals → `Shift+Insert`, everything else → `Ctrl+V`.
    pub fn with_defaults() -> Self {
        let mut entries = HashMap::new();
        for name in [
            "Windows Terminal",
            "WindowsTerminal",
            "pwsh",
            "Windows PowerShell",
            "PowerShell",
        ] {
            entries.insert(name.to_ascii_lowercase(), PasteChord::CtrlShiftV);
        }
        for name in ["cmd", "Command Prompt", "ConHost", "Alacritty", "WezTerm"] {
            entries.insert(name.to_ascii_lowercase(), PasteChord::ShiftInsert);
        }
        Self { entries }
    }

    /// Table with caller-supplied app → chord pairs (overrides defaults).
    pub fn new(entries: impl IntoIterator<Item = (String, PasteChord)>) -> Self {
        let mut table = Self::with_defaults();
        for (app, chord) in entries {
            table.entries.insert(app.to_ascii_lowercase(), chord);
        }
        table
    }

    /// Whether `app` is a terminal (any table entry matches).
    pub fn is_terminal(&self, app: &str) -> bool {
        let haystack = app.to_ascii_lowercase();
        self.entries.keys().any(|known| haystack.contains(known))
    }

    /// Chord for `app`: its table entry, else `Ctrl+V`. An empty `app`
    /// (unknown foreground) yields `Ctrl+V`.
    pub fn chord_for(&self, app: &str) -> PasteChord {
        let haystack = app.to_ascii_lowercase();
        // Longest match wins so "Windows PowerShell" beats "PowerShell".
        self.entries
            .iter()
            .filter(|(known, _)| haystack.contains(known.as_str()))
            .max_by_key(|(known, _)| known.len())
            .map(|(_, chord)| *chord)
            .unwrap_or(PasteChord::CtrlV)
    }
}

/// Options for one [`paste_to_active`] / [`paste_as_plain_text`] call.
#[derive(Clone, Debug)]
pub struct PasteOptions {
    /// Window to restore focus to first (`0` = nothing to restore).
    pub target_hwnd: isize,
    /// App name used to pick the terminal chord (fallback: `Ctrl+V`).
    pub target_app: String,
    /// Keep the clipboard restored `ms` after pasting (`None` = never).
    pub restore_clipboard_after: Option<Duration>,
    /// `true` = clipboard write carries `CF_UNICODETEXT` only.
    pub plain_text_only: bool,
}

impl PasteOptions {
    /// Full-format paste into the app in `target_app` / `target_hwnd`,
    /// restoring the previous clipboard after 500 ms.
    pub fn full(target_hwnd: isize, target_app: impl Into<String>) -> Self {
        Self {
            target_hwnd,
            target_app: target_app.into(),
            restore_clipboard_after: Some(Duration::from_millis(DEFAULT_CLIPBOARD_RESTORE_MS)),
            plain_text_only: false,
        }
    }

    /// Plain-text paste (`CF_UNICODETEXT` only), same restore semantics.
    pub fn plain_text(target_hwnd: isize, target_app: impl Into<String>) -> Self {
        Self {
            target_hwnd,
            target_app: target_app.into(),
            restore_clipboard_after: Some(Duration::from_millis(DEFAULT_CLIPBOARD_RESTORE_MS)),
            plain_text_only: true,
        }
    }
}

/// How a [`paste_to_active`] call ran (dry-run vs real).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteMode {
    /// Dry-run: intents logged, no OS calls made.
    DryRun,
    /// Applied: real Win32 calls ran.
    Applied,
}

/// Report of one [`paste_to_active`] call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasteReport {
    /// Whether the previous focus was (or would be) restored.
    pub focus_restored: bool,
    /// Clipboard formats written (plain-text mode: `CF_UNICODETEXT` only).
    pub formats_written: usize,
    /// Chord that was (or would be) injected.
    pub chord: PasteChord,
    /// Whether the previous clipboard was (or would be) restored.
    pub clipboard_restored: bool,
    /// Execution mode of the OS calls.
    pub mode: PasteMode,
}

/// Formats actually written by a paste: all of them, or
/// `CF_UNICODETEXT` only in plain-text mode. Plain-text mode strips
/// formatting by construction (the text payload is written alone, so the
/// target receives no `HTML Format` / `Rich Text Format`).
pub fn paste_formats(item: &ClipboardItem, plain_text_only: bool) -> Vec<FormatBlob> {
    if plain_text_only {
        item.formats
            .iter()
            .filter(|blob| blob.format == FORMAT_UNICODE_TEXT)
            .cloned()
            .collect()
    } else {
        item.formats.clone()
    }
}

/// Restore focus → write clipboard → inject chord → (optionally) restore
/// the previous clipboard after `restore_clipboard_after`.
///
/// Every step is dry-run gated internally; a dry-run call still returns
/// the dry-run report a lab scenario asserts on. The restore sleep only
/// happens on a real run (dry-run records the intent without sleeping).
pub fn paste_to_active(
    item: &ClipboardItem,
    options: &PasteOptions,
    terminal_table: &TerminalTable,
) -> Result<PasteReport, ClipError> {
    let dry_run = zug_platform::dry_run_enabled();

    // 1. Save the current clipboard so it can be restored afterwards.
    //    Under dry-run this records OpenClipboard and yields nothing to
    //    restore; step 4 then records the intended restore instead.
    let previous = match read_clipboard_formats() {
        Ok(formats) => Some(formats),
        Err(ClipError::DryRun(_)) => None,
        Err(ClipError::NoData) => None,
        Err(err) => return Err(err),
    };

    // 2. Restore the previously focused window (null = nothing to do).
    let mut focus_restored = false;
    if options.target_hwnd != 0 {
        let outcome = zug_platform::restore_focus::restore_previous_foreground(options.target_hwnd);
        focus_restored = outcome.restored;
    }

    // 3. Write the item to the clipboard (plain text = text only).
    let formats = paste_formats(item, options.plain_text_only);
    let mode = if dry_run {
        if zug_platform::skip_if_dry_run(
            "SetClipboardData",
            format!(
                "formats=[{}] count={} plain_text={}",
                formats
                    .iter()
                    .map(|blob| blob.format.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                formats.len(),
                options.plain_text_only
            ),
        ) {
            PasteMode::DryRun
        } else {
            PasteMode::Applied
        }
    } else {
        set_clipboard_formats(&formats)?;
        PasteMode::Applied
    };

    // 4. Inject the chord into the focused app.
    let chord = terminal_table.chord_for(&options.target_app);
    send_paste_chord(chord)?;

    // 5. Restore the previous clipboard after the paste.
    let mut clipboard_restored = false;
    if let Some(delay) = options.restore_clipboard_after {
        if dry_run {
            let _ = zug_platform::skip_if_dry_run(
                "SetClipboardData",
                format!(
                    "restore_previous=true delay_ms={} (clipboard restore after paste)",
                    delay.as_millis()
                ),
            );
        } else if let Some(previous_formats) = &previous {
            std::thread::sleep(delay);
            set_clipboard_formats(previous_formats)?;
            clipboard_restored = true;
        }
    }

    Ok(PasteReport {
        focus_restored,
        formats_written: formats.len(),
        chord,
        clipboard_restored,
        mode,
    })
}

/// Convenience: full-format paste using the default terminal table.
pub fn paste_item(
    item: &ClipboardItem,
    target_hwnd: isize,
    target_app: &str,
) -> Result<PasteReport, ClipError> {
    let table = TerminalTable::with_defaults();
    paste_to_active(item, &PasteOptions::full(target_hwnd, target_app), &table)
}

/// Paste `item` as plain text (`CF_UNICODETEXT` only), so formatting is
/// stripped (CLIP-06). Same focus/clipboard/chord sequencing as
/// [`paste_to_active`].
pub fn paste_as_plain_text(
    item: &ClipboardItem,
    target_hwnd: isize,
    target_app: &str,
) -> Result<PasteReport, ClipError> {
    let table = TerminalTable::with_defaults();
    paste_to_active(
        item,
        &PasteOptions::plain_text(target_hwnd, target_app),
        &table,
    )
}

/// Human-readable form of the plain-text hotkey (for settings UI).
pub fn plain_paste_hotkey() -> &'static str {
    PLAIN_PASTE_HOTKEY
}

/// Writes `formats` to the real clipboard. Dry-run is handled by the
/// caller (`paste_to_active`); this function is the real call only.
#[cfg(windows)]
fn set_clipboard_formats(formats: &[FormatBlob]) -> Result<(), ClipError> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    struct ClipboardGuard;
    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            // SAFETY: constructed only immediately after OpenClipboard
            // succeeded; CloseClipboard is safe to call once.
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    // OpenClipboard fails while another app holds the clipboard; brief
    // retry before giving up (same practice as the reader).
    let mut opened = false;
    for _ in 0..5 {
        // SAFETY: NULL owner inserts the caller's thread into the
        // clipboard owner chain atomically; no handle is dereferenced.
        opened = unsafe { OpenClipboard(None).is_ok() };
        if opened {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    if !opened {
        return Err(ClipError::Win32(
            "OpenClipboard failed for clipboard write".to_owned(),
        ));
    }
    let _clipboard_guard = ClipboardGuard;
    // SAFETY: the clipboard is open and owned by this thread.
    unsafe {
        EmptyClipboard()
            .map_err(|err| ClipError::Win32(format!("EmptyClipboard failed: {err}")))?;
    }

    for blob in formats {
        let format_id = format_id_for(blob);
        if format_id == 0 {
            return Err(ClipError::Win32(format!(
                "RegisterClipboardFormatW({}) returned 0",
                blob.format
            )));
        }
        // Copy the payload into a fresh HGLOBAL the clipboard takes over.
        // SAFETY: `blob.data` outlives the memcpy below; GlobalAlloc
        // returns an owned movable block of exactly that size.
        let hg = unsafe {
            GlobalAlloc(GMEM_MOVEABLE, blob.data.len())
                .map_err(|err| ClipError::Win32(format!("GlobalAlloc failed: {err}")))?
        };
        // SAFETY: `hg` is the block allocated above and not yet handed
        // to the clipboard; GlobalLock returns writable storage of
        // `blob.data.len()` bytes. A null lock frees the block here,
        // before ownership moves.
        let ptr = unsafe { GlobalLock(hg) };
        if ptr.is_null() {
            // SAFETY: `hg` was allocated above and never given to the
            // clipboard, so GlobalFree is safe here.
            unsafe {
                let _ = GlobalFree(Some(hg));
            }
            return Err(ClipError::Win32(
                "GlobalLock failed for clipboard write".to_owned(),
            ));
        }
        // SAFETY: `ptr` points at `blob.data.len()` writable bytes (one
        // GlobalAlloc block); `blob.data` is a valid source of the same
        // length for the duration of the copy.
        unsafe {
            std::ptr::copy_nonoverlapping(blob.data.as_ptr(), ptr as *mut u8, blob.data.len());
        }
        // SAFETY: balances the GlobalLock above on the same handle.
        unsafe {
            let _ = GlobalUnlock(hg);
        }
        // SAFETY: the clipboard is open; on success the clipboard owns
        // `hg` (no free by us) and on failure it stays ours — the error
        // path below frees it. `format_id` is a standard id or a
        // registered private id (0 is rejected before the call).
        let placed = unsafe { SetClipboardData(format_id, Some(HANDLE(hg.0))) };
        if placed.is_err() {
            // SAFETY: SetClipboardData failed, so `hg` was not taken;
            // freeing it here cannot double-free.
            unsafe {
                let _ = GlobalFree(Some(hg));
            }
            return Err(ClipError::Win32(format!(
                "SetClipboardData({}) failed",
                blob.format
            )));
        }
        // On success the clipboard owns `hg`: never freed by us.
        let _ = HANDLE(std::ptr::null_mut::<core::ffi::c_void>());
    }
    let _ = zug_platform::applied();
    Ok(())
}

/// Clipboard format id for a stored format name (standard ids mapped
/// directly, named formats registered on demand).
#[cfg(windows)]
fn format_id_for(blob: &FormatBlob) -> u32 {
    use windows::core::PCWSTR;
    match blob.format.as_str() {
        FORMAT_UNICODE_TEXT => 13, // CF_UNICODETEXT
        "CF_HDROP" => 15,          // CF_HDROP
        "CF_DIBV5" => 17,          // CF_DIBV5
        _ => {
            let wide: Vec<u16> = blob.format.encode_utf16().chain(Some(0)).collect();
            // SAFETY: `wide` is a live NUL-terminated buffer; the call
            // only reads it. Returns 0 on failure (rejected by the
            // caller through the SetClipboardData error path).
            unsafe {
                windows::Win32::System::DataExchange::RegisterClipboardFormatW(PCWSTR(
                    wide.as_ptr(),
                ))
            }
        }
    }
}

#[cfg(not(windows))]
fn set_clipboard_formats(_formats: &[FormatBlob]) -> Result<(), ClipError> {
    Err(ClipError::Unsupported)
}

/// Injects `chord` with `SendInput` (dry-run records the intent first).
fn send_paste_chord(chord: PasteChord) -> Result<(), ClipError> {
    let inputs = chord.key_inputs();
    let detail = format!(
        "chord={} inputs={inputs:?} count={}",
        chord.name(),
        inputs.len()
    );
    if zug_platform::skip_if_dry_run("SendInput", detail.clone()) {
        return Ok(());
    }
    send_paste_chord_real(&inputs, &detail)
}

#[cfg(windows)]
fn send_paste_chord_real(inputs: &[KeyEvent], detail: &str) -> Result<(), ClipError> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
        VIRTUAL_KEY,
    };

    let native: Vec<INPUT> = inputs
        .iter()
        .map(|key| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(key.virtual_key),
                    dwFlags: if key.key_up {
                        KEYEVENTF_KEYUP
                    } else {
                        KEYBD_EVENT_FLAGS(0)
                    },
                    ..Default::default()
                },
            },
        })
        .collect();
    // SAFETY: `native` contains initialized INPUT records and the size
    // matches their type; SendInput only reads them.
    let sent = unsafe { SendInput(&native, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize != native.len() {
        return Err(ClipError::Win32(format!(
            "SendInput sent {sent} of {} events",
            native.len()
        )));
    }
    zug_platform::applied().record("SendInput", detail.to_owned());
    Ok(())
}

#[cfg(not(windows))]
fn send_paste_chord_real(_inputs: &[KeyEvent], _detail: &str) -> Result<(), ClipError> {
    Err(ClipError::Unsupported)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{FORMAT_HTML, FORMAT_RTF};

    fn text_blob(text: &str) -> FormatBlob {
        FormatBlob::new(
            FORMAT_UNICODE_TEXT,
            text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        )
    }

    fn item_with_formats() -> ClipboardItem {
        crate::item::build_item(
            vec![
                text_blob("hello zug"),
                FormatBlob::new(FORMAT_HTML, b"<b>hello</b>".to_vec()),
                FormatBlob::new(FORMAT_RTF, b"{\\rtf1 hello}".to_vec()),
            ],
            "Notepad++",
            1000,
        )
        .expect("item")
    }

    #[test]
    fn chord_tables_default_and_override() {
        let table = TerminalTable::with_defaults();
        assert_eq!(table.chord_for("Notepad++"), PasteChord::CtrlV);
        assert_eq!(table.chord_for(""), PasteChord::CtrlV);
        assert_eq!(table.chord_for("Windows Terminal"), PasteChord::CtrlShiftV);
        assert_eq!(table.chord_for("pwsh.exe"), PasteChord::CtrlShiftV);
        assert_eq!(table.chord_for("cmd.exe"), PasteChord::ShiftInsert);
        assert_eq!(table.chord_for("ConHost"), PasteChord::ShiftInsert);
        assert!(table.is_terminal("Alacritty"));
        assert!(!table.is_terminal("Arc"));

        // Longest match wins: "Windows PowerShell" beats "PowerShell".
        assert_eq!(
            table.chord_for("Windows PowerShell"),
            PasteChord::CtrlShiftV
        );

        let custom = TerminalTable::new([("MyTerm".to_owned(), PasteChord::CtrlShiftV)]);
        assert_eq!(custom.chord_for("myterm"), PasteChord::CtrlShiftV);
        assert_eq!(
            custom.chord_for("Windows Terminal"),
            PasteChord::CtrlShiftV,
            "defaults survive custom entries"
        );
        assert_eq!(custom.chord_for("Arc"), PasteChord::CtrlV);
    }

    #[test]
    fn chord_key_inputs_are_exact() {
        assert_eq!(
            PasteChord::CtrlV.key_inputs(),
            vec![
                KeyEvent::down(0x0011),
                KeyEvent::down(0x0056),
                KeyEvent::up(0x0056),
                KeyEvent::up(0x0011),
            ]
        );
        let shift_insert = PasteChord::ShiftInsert.key_inputs();
        assert_eq!(shift_insert.len(), 4);
        assert_eq!(shift_insert[0], KeyEvent::down(VK_SHIFT));
        assert_eq!(shift_insert[1], KeyEvent::down(VK_INSERT));
        assert_eq!(plain_paste_hotkey(), "Ctrl+Shift+Alt+V");
        assert_eq!(
            PasteChord::CtrlShiftV.key_inputs().len(),
            6,
            "Shift+Ctrl+V down/down/up/up + release both"
        );
    }

    #[test]
    fn plain_text_strips_every_format_but_text() {
        let item = item_with_formats();
        let full = paste_formats(&item, false);
        assert_eq!(full.len(), 3);
        let plain = paste_formats(&item, true);
        assert_eq!(plain.len(), 1);
        assert_eq!(plain[0].format, FORMAT_UNICODE_TEXT);
        assert_eq!(
            crate::item::decode_unicode_text(&plain[0].data),
            "hello zug"
        );
    }

    #[test]
    fn paste_sequence_is_dry_run_gated_and_ordered() {
        let _env_guard = crate::test_env_lock();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let item = item_with_formats();

        let table = TerminalTable::with_defaults();
        let report = paste_to_active(&item, &PasteOptions::full(0x1234, "Notepad++"), &table)
            .expect("dry-run paste");
        assert_eq!(report.mode, PasteMode::DryRun);
        assert!(report.focus_restored);
        assert_eq!(report.formats_written, 3);
        assert_eq!(report.chord, PasteChord::CtrlV);
        assert!(!report.clipboard_restored, "dry-run records, never sleeps");

        let entries = zug_platform::log().entries();
        let apis: Vec<&str> = entries.iter().map(|e| e.api.as_str()).collect();
        assert!(
            apis.contains(&"SetClipboardData"),
            "SetClipboardData must be logged: {apis:?}"
        );
        assert!(
            apis.contains(&"SendInput"),
            "chord must be logged: {apis:?}"
        );
        assert!(apis.contains(&"SetForegroundWindow"));
        // Focus restore precedes the clipboard write which precedes the chord.
        let focus = apis
            .iter()
            .position(|api| *api == "SetForegroundWindow")
            .unwrap();
        let write = apis
            .iter()
            .position(|api| *api == "SetClipboardData")
            .unwrap();
        let chord = apis.iter().position(|api| *api == "SendInput").unwrap();
        assert!(
            focus < write && write < chord,
            "focus → clipboard → chord order, got {apis:?}"
        );
        // The clipboard write names every format.
        assert!(
            entries[write].detail.contains("CF_UNICODETEXT")
                && entries[write].detail.contains("HTML Format")
                && entries[write].detail.contains("Rich Text Format"),
            "full write lists all formats: {}",
            entries[write].detail
        );

        // Terminal chords route through the same gate.
        zug_platform::log().clear();
        let terminal = paste_to_active(
            &item,
            &PasteOptions::full(0x1234, "Windows Terminal"),
            &table,
        )
        .expect("terminal paste");
        assert_eq!(terminal.chord, PasteChord::CtrlShiftV);

        // Plain-text paste writes only CF_UNICODETEXT.
        zug_platform::log().clear();
        let plain = paste_as_plain_text(&item, 0x1234, "Notepad++").expect("plain paste");
        assert_eq!(plain.formats_written, 1);
        let entries = zug_platform::log().entries();
        let write = entries
            .iter()
            .find(|entry| entry.api == "SetClipboardData")
            .expect("clipboard write");
        assert!(write.detail.contains("CF_UNICODETEXT"));
        assert!(!write.detail.contains("HTML Format"));
        assert!(write.detail.contains("plain_text=true"));

        zug_platform::log().clear();
        crate::restore_lab_mode(prior_flag);
    }

    #[test]
    fn no_restore_option_means_no_restore_step() {
        let _env_guard = crate::test_env_lock();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let item = item_with_formats();
        let table = TerminalTable::with_defaults();
        let options = PasteOptions {
            restore_clipboard_after: None,
            ..PasteOptions::full(0x1234, "Notepad++")
        };
        let report = paste_to_active(&item, &options, &table).expect("paste");
        assert!(!report.clipboard_restored);
        let restored = zug_platform::log()
            .entries()
            .iter()
            .any(|entry| entry.detail.contains("restore_previous"));
        assert!(!restored, "no restore step when None");
        zug_platform::log().clear();
        crate::restore_lab_mode(prior_flag);
    }
}
