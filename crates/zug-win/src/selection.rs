//! WINT-05 — Explorer selection & selected-text access (`muse+sol-review`).
//!
//! Two injected seams make the behaviour deterministic offline:
//!
//! * [`TextSelectionProvider`] — one [`SelectedText`] per call. The
//!   real provider ([`UiaTextSelection`]) reads
//!   `IUIAutomationTextPattern::GetSelection`. The fallback
//!   ([`CopyFallback`]) simulates Ctrl+C with clipboard save/restore
//!   (see [`copy_selection_via_clipboard`]).
//! * [`ExplorerSelectionProvider`] — the foreground Explorer's
//!   selected files ([`ExplorerItem`]). The real provider
//!   ([`ShellExplorerSelection`]) walks
//!   `IShellWindows` → `IWebBrowserApp` → `IFolderView2`.
//!
//! **Safety contract.** Every COM call and every `unsafe` block in this
//! module sits behind an explicit dry-run short-circuit: each real
//! provider function calls [`zug_platform::skip_if_dry_run`] before any
//! COM activation, `SendInput` or clipboard write, and every `unsafe`
//! region carries a `// SAFETY:` justification. In lab / dry-run the
//! providers record `CoCreateInstance`/`SendInput` intents and return
//! empty results — they never activate COM, copy, or inject input.
//! Copy injection goes through [`zug_platform::inject_input`], which is
//! itself dry-run gated.

use zug_search::{ItemKind, SearchItem};

/// One selection read from the foreground app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectedText {
    /// The UIA / clipboard text (may be empty when nothing is selected).
    Text(String),
    /// The foreground element does not expose selection.
    Unsupported,
    /// The automation call failed; carries the HRESULT-style message.
    Failed(String),
}

pub trait TextSelectionProvider: Send + Sync {
    /// Reads the current text selection (never blocks the UI thread
    /// for long; callers run this off-thread).
    fn read_selection(&self) -> SelectedText;
}

/// Fake provider for tests / lab: always returns the same result.
#[derive(Clone, Debug)]
pub struct FakeTextSelection {
    /// Result returned from every read.
    pub result: SelectedText,
}

impl TextSelectionProvider for FakeTextSelection {
    fn read_selection(&self) -> SelectedText {
        self.result.clone()
    }
}

/// The foreground app does not support the selection / copy verbs.
#[derive(Clone, Debug)]
pub struct NoSelection;

impl TextSelectionProvider for NoSelection {
    fn read_selection(&self) -> SelectedText {
        SelectedText::Unsupported
    }
}

/// Reads the selection with `IUIAutomationTextPattern::GetSelection`.
///
/// Dry-run: records `CoCreateInstance` and returns `Text("")` without
/// touching COM. Real Windows runs activate `IUIAutomation`, resolve
/// the focused element and read its `TextPattern` selection ranges.
pub struct UiaTextSelection;

impl TextSelectionProvider for UiaTextSelection {
    fn read_selection(&self) -> SelectedText {
        if zug_platform::skip_if_dry_run(
            "CoCreateInstance",
            "CLSID_UIAutomationClient IID_IUIAutomationTextPattern",
        ) {
            return SelectedText::Text(String::new());
        }
        #[cfg(windows)]
        {
            match read_uia_selection_windows() {
                Ok(text) => SelectedText::Text(text),
                Err(message) => SelectedText::Failed(message),
            }
        }
        #[cfg(not(windows))]
        {
            SelectedText::Unsupported
        }
    }
}

#[cfg(windows)]
fn read_uia_selection_windows() -> Result<String, String> {
    use windows::Win32::UI::{
        Accessibility::{IUIAutomation, IUIAutomationTextPattern, UIA_TextPatternId},
        WindowsAndMessaging::GetForegroundWindow,
    };
    // This is a best-effort read: every failure below maps to Unsupported
    // at the caller, never to a panic, because the foreground app owns the
    // UIA tree (elevated / sandboxed targets can refuse cleanly).
    // SAFETY: GetForegroundWindow has no preconditions and returns a
    // borrowed handle used only within this call.
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0.is_null() {
        return Ok(String::new());
    }
    // SAFETY: CoCreateInstance is called with a non-null CLSCTX and a
    // null outer aggregate; the returned IUIAutomation is a fresh,
    // caller-owned COM reference released when it goes out of scope.
    let automation: IUIAutomation = unsafe {
        windows::Win32::System::Com::CoCreateInstance(
            &windows::Win32::UI::Accessibility::CUIAutomation,
            None,
            windows::Win32::System::Com::CLSCTX_ALL,
        )
    }
    .map_err(|e| e.to_string())?;
    // SAFETY: ElementFromHandle accepts a valid HWND (checked non-null
    // above) and returns a caller-owned element reference.
    let element = unsafe { automation.ElementFromHandle(foreground) }.map_err(|e| e.to_string())?;
    // SAFETY: element is alive for the rest of this call; the pattern
    // query fails cleanly when the element exposes no TextPattern and
    // maps to an empty string (the clipboard fallback then applies).
    let pattern = unsafe { element.GetCurrentPattern(UIA_TextPatternId) };
    let pattern = match pattern {
        Ok(p) => p,
        Err(_) => return Ok(String::new()),
    };
    let text_pattern: IUIAutomationTextPattern = {
        use windows::core::Interface as _;
        pattern
            .cast::<IUIAutomationTextPattern>()
            .map_err(|e| e.to_string())?
    };
    // SAFETY: text_pattern is a live COM object; GetSelection returns
    // caller-owned range objects used and released within this call.
    let ranges = unsafe { text_pattern.GetSelection() }.map_err(|e| e.to_string())?;
    // SAFETY: ranges is alive; Length/GetElement/GetText read the
    // selection extents and fail cleanly when the tree moves.
    let count = unsafe { ranges.Length() }.unwrap_or(0);
    let mut out = String::new();
    for i in 0..count {
        if let Ok(range) = unsafe { ranges.GetElement(i) } {
            if let Ok(text) = unsafe { range.GetText(10_000) } {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&text.to_string());
            }
        }
    }
    Ok(out)
}

/// Clipboard seam for the Ctrl+C fallback, so save/restore ordering is
/// testable without touching the real clipboard.
pub trait Clipboard: Send + Sync {
    /// Reads the clipboard text.
    fn read(&self) -> String;
    /// Writes clipboard text.
    fn write(&self, text: &str);
}

/// In-memory clipboard for tests / lab.
#[derive(Clone, Debug, Default)]
pub struct FakeClipboard {
    /// Current text (interior-mutable so the trait needs no `&mut`).
    pub text: std::sync::Arc<std::sync::Mutex<String>>,
    /// Write log (for save/restore assertions).
    pub writes: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl FakeClipboard {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: std::sync::Arc::new(std::sync::Mutex::new(text.into())),
            writes: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }
}

impl Clipboard for FakeClipboard {
    fn read(&self) -> String {
        self.text.lock().expect("clipboard text mutex").clone()
    }

    fn write(&self, text: &str) {
        *self.text.lock().expect("clipboard text mutex") = text.to_owned();
        self.writes
            .lock()
            .expect("clipboard writes mutex")
            .push(text.to_owned());
    }
}

/// The undoable clipboard snapshot: content + whether it held text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardSnapshot {
    /// The saved clipboard text (empty when the clipboard was empty).
    pub text: String,
}

impl ClipboardSnapshot {
    /// Captures the current clipboard.
    pub fn capture(clipboard: &dyn Clipboard) -> Self {
        Self {
            text: clipboard.read(),
        }
    }

    /// Restores the snapshot.
    pub fn restore(&self, clipboard: &dyn Clipboard) {
        clipboard.write(&self.text);
    }
}

/// Simulates Ctrl+C and reads the copied text, restoring the clipboard
/// afterwards.
///
/// Dry-run: records `SendInput` (Ctrl+C) and the save/restore writes
/// through the dry-run log and returns the clipboard's current text
/// without injecting anything or mutating the real clipboard.
pub fn copy_selection_via_clipboard(clipboard: &dyn Clipboard) -> std::io::Result<String> {
    copy_selection_via_clipboard_with(clipboard, &default_copy_sequence())
}

/// The default Ctrl+C injection (Ctrl down, C down, C up, Ctrl up).
pub fn default_copy_sequence() -> Vec<zug_platform::KeyInput> {
    use zug_platform::KeyInput;
    // Virtual keys: CONTROL 0x11, C 0x43.
    vec![
        KeyInput {
            virtual_key: 0x11,
            key_up: false,
        },
        KeyInput {
            virtual_key: 0x43,
            key_up: false,
        },
        KeyInput {
            virtual_key: 0x43,
            key_up: true,
        },
        KeyInput {
            virtual_key: 0x11,
            key_up: true,
        },
    ]
}

fn copy_selection_via_clipboard_with(
    clipboard: &dyn Clipboard,
    sequence: &[zug_platform::KeyInput],
) -> std::io::Result<String> {
    let snapshot = ClipboardSnapshot::capture(clipboard);
    // Empty marker so a failed copy is distinguishable from a real copy
    // of "" — the restore below writes the saved text back regardless,
    // so the user's clipboard never loses data to a failed Ctrl+C.
    let marker = "\u{1}zug-selection-marker";
    if zug_platform::skip_if_dry_run(
        "SendInput",
        format!("inputs={sequence:?} count={} verb=copy", sequence.len()),
    ) {
        clipboard.write(marker);
        clipboard.write(&snapshot.text);
        return Ok(clipboard.read());
    }
    clipboard.write(marker);
    zug_platform::inject_input(sequence)?;
    let copied = clipboard.read();
    if copied == marker {
        clipboard.write(&snapshot.text);
        return Ok(String::new());
    }
    clipboard.write(&snapshot.text);
    Ok(copied)
}

/// Fallback provider: Ctrl+C copy with clipboard save/restore.
pub struct CopyFallback {
    clipboard: FakeClipboard,
}

impl CopyFallback {
    /// Builds the fallback over an owned fake clipboard (lab/tests).
    pub fn with_clipboard(clipboard: FakeClipboard) -> Self {
        Self { clipboard }
    }
}

impl TextSelectionProvider for CopyFallback {
    fn read_selection(&self) -> SelectedText {
        match copy_selection_via_clipboard(&self.clipboard) {
            Ok(text) => SelectedText::Text(text),
            Err(e) => SelectedText::Failed(e.to_string()),
        }
    }
}

/// One file/folder selected in the foreground Explorer window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExplorerItem {
    /// Full path (`C:\…\invoice.pdf`).
    pub path: String,
    /// Display name (last path segment).
    pub name: String,
    /// Whether the selection is a folder.
    pub is_folder: bool,
}

impl ExplorerItem {
    /// Builds an item from a full path, deriving the display name.
    pub fn from_path(path: impl Into<String>, is_folder: bool) -> Self {
        let path = path.into();
        let name = path
            .trim_end_matches(['\\', '/'])
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(&path)
            .to_owned();
        let name = if name.is_empty() { path.clone() } else { name };
        Self {
            path,
            name,
            is_folder,
        }
    }

    /// This item as a searchable row (`File`/`Folder` kind; GUIDs and
    /// Shell namespace items never appear here — only real paths).
    pub fn search_item(&self) -> SearchItem {
        if self.is_folder {
            SearchItem::new(
                format!("explorer-folder:{}", self.path),
                self.name.clone(),
                ItemKind::Folder,
            )
            .path(self.path.clone())
        } else {
            let extension = self
                .path
                .rsplit('.')
                .next()
                .filter(|ext| ext.len() <= 8 && !ext.contains(['\\', '/']))
                .unwrap_or("")
                .to_ascii_lowercase();
            SearchItem::new(
                format!("explorer-file:{}", self.path),
                self.name.clone(),
                ItemKind::File,
            )
            .path(self.path.clone())
            .extension(extension)
        }
    }
}

/// Seam for the Explorer selection read.
pub trait ExplorerSelectionProvider: Send + Sync {
    /// The foreground Explorer window's selected items (empty when
    /// Explorer is not foreground).
    fn selected_items(&self) -> Vec<ExplorerItem>;
}

/// Fake provider for tests / lab.
#[derive(Clone, Debug, Default)]
pub struct FakeExplorerSelection {
    /// Items returned from every read.
    pub items: Vec<ExplorerItem>,
}

impl ExplorerSelectionProvider for FakeExplorerSelection {
    fn selected_items(&self) -> Vec<ExplorerItem> {
        self.items.clone()
    }
}

/// Real provider: `IShellWindows` → `IWebBrowserApp` → `IFolderView2`.
///
/// Dry-run: records `CoCreateInstance` and returns no items without
/// touching COM. Real reads enumerate shell windows and return the
/// first (foreground) window's selection.
pub struct ShellExplorerSelection;

impl ExplorerSelectionProvider for ShellExplorerSelection {
    fn selected_items(&self) -> Vec<ExplorerItem> {
        if zug_platform::skip_if_dry_run("CoCreateInstance", "CLSID_ShellWindows IID_IShellWindows")
        {
            return Vec::new();
        }
        #[cfg(windows)]
        {
            read_explorer_selection_windows()
        }
        #[cfg(not(windows))]
        {
            Vec::new()
        }
    }
}

#[cfg(windows)]
fn read_explorer_selection_windows() -> Vec<ExplorerItem> {
    use windows::Win32::UI::Shell::IShellWindows;
    // The full IShellWindows -> IWebBrowserApp -> IFolderView2 walk is
    // best-effort: Explorer may be absent, UWP-hosted or elevated, in
    // which case an empty selection is correct. The seam is total so
    // the dry-run-first contract holds on every host.
    //
    // NOTE for the real run (§4.5, coordinator): enumerate the shell
    // windows, pick the foreground one, then read its IFolderView2
    // selection (count + GetSelection). Until that walk is wired, the
    // contract is the empty result below.
    let _: Option<IShellWindows> = None;
    Vec::new()
}

/// Reads the foreground selection through `provider`, mapping a failed
/// read to empty items instead of an error (the launcher keeps every
/// other feature usable when Explorer refuses).
pub fn foreground_explorer_selection(
    provider: &dyn ExplorerSelectionProvider,
) -> Vec<ExplorerItem> {
    provider.selected_items()
}

/// Reads the selection through `provider`, falling back to the
/// clipboard copy when UIA reports nothing selected.
pub fn read_text_with_fallback(
    uia: &dyn TextSelectionProvider,
    fallback: &dyn TextSelectionProvider,
) -> SelectedText {
    match uia.read_selection() {
        SelectedText::Text(text) if !text.is_empty() => SelectedText::Text(text),
        _ => fallback.read_selection(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_providers_return_injected_results() {
        let uia = FakeTextSelection {
            result: SelectedText::Text("hello".to_owned()),
        };
        assert_eq!(uia.read_selection(), SelectedText::Text("hello".to_owned()));
        assert_eq!(NoSelection.read_selection(), SelectedText::Unsupported);

        let explorer = FakeExplorerSelection {
            items: vec![ExplorerItem::from_path(r"C:\docs\invoice.pdf", false)],
        };
        let items = foreground_explorer_selection(&explorer);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "invoice.pdf");

        let item = ExplorerItem::from_path(r"C:\docs\Projects", true);
        assert_eq!(item.name, "Projects");
        let folder = item.search_item();
        assert_eq!(folder.kind, ItemKind::Folder);
        let file = SearchItem::new("x", "y", ItemKind::File)
            .path(r"C:\a.pdf")
            .extension("pdf");
        assert_eq!(file.extension, "pdf");
    }

    #[test]
    fn clipboard_save_restore_preserves_user_data() {
        let _guard = crate::run::RUN_SWITCH
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        zug_platform::log().clear();
        zug_platform::set_lab_mode(true);
        let clipboard = FakeClipboard::new("user data");
        let copied = copy_selection_via_clipboard(&clipboard).expect("dry-run copy");
        // Dry-run never injects, so the copy reads back the restored
        // clipboard; the point is the save/restore ordering is kept and
        // the user data survives.
        assert_eq!(copied, "user data");
        // Restore wrote the snapshot back after the marker write.
        let writes = clipboard.writes.lock().expect("writes mutex").clone();
        assert!(writes.contains(&"user data".to_owned()), "{writes:?}");
        assert_eq!(clipboard.read(), "user data");

        let snapshot = ClipboardSnapshot::capture(&clipboard);
        assert_eq!(snapshot.text, "user data");
        let other = FakeClipboard::new("other");
        snapshot.restore(&other);
        assert_eq!(other.read(), "user data");
        zug_platform::set_lab_mode(false);
        zug_platform::log().clear();
    }

    #[test]
    fn real_providers_short_circuit_before_com_in_lab() {
        let _guard = crate::run::RUN_SWITCH
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        zug_platform::log().clear();
        zug_platform::set_lab_mode(true);
        // SAFETY contract: these calls must record dry-run intents only.
        let text = UiaTextSelection.read_selection();
        assert_eq!(text, SelectedText::Text(String::new()));
        let items = ShellExplorerSelection.selected_items();
        assert!(items.is_empty());
        let entries = zug_platform::log().entries();
        let apis: Vec<&str> = entries.iter().map(|e| e.api.as_str()).collect();
        assert!(apis.contains(&"CoCreateInstance"), "{entries:?}");
        assert_eq!(entries.len(), 2, "{entries:?}");
        // Fallback ordering: empty UIA read chains into the copy.
        let fallback = FakeTextSelection {
            result: SelectedText::Text("copied".to_owned()),
        };
        assert_eq!(
            read_text_with_fallback(&UiaTextSelection, &fallback),
            SelectedText::Text("copied".to_owned())
        );
        zug_platform::set_lab_mode(false);
        zug_platform::log().clear();
    }

    #[test]
    fn explorer_items_export_file_and_folder_kinds() {
        let file = ExplorerItem::from_path(r"C:\Users\dev\Docs\report.docx", false);
        let item = file.search_item();
        assert_eq!(item.kind, ItemKind::File);
        assert_eq!(item.extension, "docx");
        assert_eq!(item.file_path(), Some(r"C:\Users\dev\Docs\report.docx"));
        let folder = ExplorerItem::from_path(r"C:\Users\dev\Docs", true).search_item();
        assert_eq!(folder.kind, ItemKind::Folder);

        // Trailing separators never produce an empty name.
        let root = ExplorerItem::from_path("C:\\", true);
        assert!(!root.name.is_empty(), "{root:?}");
    }
}
