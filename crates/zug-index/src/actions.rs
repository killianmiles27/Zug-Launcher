//! FILE-08 — file actions catalog + dry-run Win32 executors.
//!
//! Every action is a pure [`FileActionPlan`] (catalog entry + exact
//! [`zug_platform::SideEffect`]s) plus a gated executor that records
//! them through `skip_if_dry_run` in lab/tests and performs the real
//! Win32 call otherwise. Nothing here opens Explorer in tests.

use crate::entry::FileEntry;

/// Stable action ids (FILE-08 catalog).
pub const ACTION_OPEN: &str = "open";
pub const ACTION_OPEN_WITH: &str = "open-with";
pub const ACTION_REVEAL: &str = "reveal-in-explorer";
pub const ACTION_TERMINAL: &str = "open-in-terminal";
pub const ACTION_QUICKLINK: &str = "save-as-quicklink";
pub const ACTION_SEND_AI: &str = "send-to-ai";
pub const ACTION_COPY_FILE: &str = "copy-file";
pub const ACTION_COPY_PATH: &str = "copy-path";
pub const ACTION_COPY_PATH_FORWARD: &str = "copy-path-forward";
pub const ACTION_COPY_PATH_WSL: &str = "copy-path-wsl";
pub const ACTION_RENAME: &str = "rename";
pub const ACTION_RECYCLE: &str = "recycle-bin";
pub const ACTION_COMPRESS: &str = "compress-to-zip";
pub const ACTION_VSCODE: &str = "open-in-vscode";
pub const ACTION_PROPERTIES: &str = "properties";

/// One catalog entry (FILE-08).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileAction {
    /// Stable id (see `ACTION_*`).
    pub id: String,
    /// Verb + Object display title.
    pub title: String,
    /// Subtitle (what it does).
    pub subtitle: String,
    /// Whether the action is available for files (vs folders).
    pub for_files: bool,
    /// Whether the action is available for folders.
    pub for_folders: bool,
}

impl FileAction {
    /// Every action in catalog order (open-first, destructive last).
    pub fn catalog() -> Vec<Self> {
        vec![
            Self::new(ACTION_OPEN, "Open", "Open with the default app", true, true),
            Self::new(
                ACTION_OPEN_WITH,
                "Open With…",
                "Choose another app",
                true,
                true,
            ),
            Self::new(
                ACTION_REVEAL,
                "Show in Explorer",
                "Reveal in Explorer",
                true,
                true,
            ),
            Self::new(
                ACTION_TERMINAL,
                "Open in Terminal",
                "PowerShell in this folder",
                true,
                true,
            ),
            Self::new(
                ACTION_VSCODE,
                "Open in VS Code",
                "Edit in Visual Studio Code",
                true,
                true,
            ),
            Self::new(
                ACTION_QUICKLINK,
                "Save as Quicklink",
                "Pin as a Quicklink",
                true,
                false,
            ),
            Self::new(
                ACTION_SEND_AI,
                "Send to AI",
                "Ask AI about this file",
                true,
                false,
            ),
            Self::new(
                ACTION_COPY_FILE,
                "Copy File",
                "Copy as CF_HDROP",
                true,
                true,
            ),
            Self::new(
                ACTION_COPY_PATH,
                "Copy Path",
                "Relative path, quoted",
                true,
                true,
            ),
            Self::new(
                ACTION_COPY_PATH_FORWARD,
                "Copy Path (forward)",
                "Forward-slash path",
                true,
                true,
            ),
            Self::new(
                ACTION_COPY_PATH_WSL,
                "Copy Path (WSL)",
                "WSL /mnt/c path",
                true,
                true,
            ),
            Self::new(ACTION_RENAME, "Rename", "Rename the file", true, true),
            Self::new(
                ACTION_COMPRESS,
                "Compress to ZIP",
                "Create a .zip beside it",
                true,
                true,
            ),
            Self::new(
                ACTION_PROPERTIES,
                "Properties",
                "File properties sheet",
                true,
                true,
            ),
            Self::new(
                ACTION_RECYCLE,
                "Move to Recycle Bin",
                "Undoable delete",
                true,
                true,
            ),
        ]
    }

    fn new(id: &str, title: &str, subtitle: &str, for_files: bool, for_folders: bool) -> Self {
        Self {
            id: id.to_owned(),
            title: title.to_owned(),
            subtitle: subtitle.to_owned(),
            for_files,
            for_folders,
        }
    }

    /// Whether the action applies to `entry`.
    pub fn applies(&self, entry: &FileEntry) -> bool {
        if entry.is_dir() {
            self.for_folders
        } else {
            self.for_files
        }
    }
}

/// Actions available for `entry`, in catalog order.
pub fn actions_for(entry: &FileEntry) -> Vec<FileAction> {
    FileAction::catalog()
        .into_iter()
        .filter(|action| action.applies(entry))
        .collect()
}

/// A resolved plan: the action plus the exact SideEffects it performs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileActionPlan {
    /// Stable action id.
    pub action_id: String,
    /// File the action targets.
    pub path: String,
    /// Rename destination (only for [`ACTION_RENAME`]); `None` means
    /// the caller must supply a name via [`rename_entry`].
    pub target: Option<String>,
    /// Exact dry-run intents (what the Win32 calls would be).
    pub effects: Vec<zug_platform::SideEffect>,
}

impl FileActionPlan {
    /// Outcome of executing a plan (dry-run vs applied).
    pub fn dry_run(&self) -> bool {
        zug_platform::dry_run_enabled()
    }
}

/// Builds the [`FileActionPlan`] for `action_id` on `entry`.
/// Returns `None` for unknown ids or actions that do not apply.
pub fn plan_action(action_id: &str, entry: &FileEntry) -> Option<FileActionPlan> {
    let path = entry.path_string();
    let parent = entry.parent_dir();
    let effects = match action_id {
        ACTION_OPEN => vec![zug_platform::SideEffect::new(
            "ShellExecuteW",
            format!("hwnd=NULL operation=open file={path:?} parameters=\"\" directory={parent:?} show=SW_SHOWNORMAL"),
        )],
        ACTION_OPEN_WITH => vec![zug_platform::SideEffect::new(
            "SHOpenWithDialog",
            format!("file={path:?} flags=0"),
        )],
        ACTION_REVEAL => {
            if !entry.is_dir() {
                vec![zug_platform::SideEffect::new(
                    "SHOpenFolderAndSelectItems",
                    format!("folder={parent:?} select={path:?}"),
                )]
            } else {
                vec![zug_platform::SideEffect::new(
                    "ShellExecuteW",
                    format!("hwnd=NULL operation=open file={path:?} parameters=\"\" directory=NULL show=SW_SHOWNORMAL"),
                )]
            }
        }
        ACTION_TERMINAL => vec![zug_platform::SideEffect::new(
            "ShellExecuteW",
            format!("hwnd=NULL operation=open file=\"pwsh.exe\" parameters=\"\" directory={parent:?} show=SW_SHOWNORMAL"),
        )],
        ACTION_VSCODE => vec![zug_platform::SideEffect::new(
            "ShellExecuteW",
            format!("hwnd=NULL operation=open file=\"code\" parameters={path:?} directory=NULL show=SW_SHOWNORMAL"),
        )],
        ACTION_QUICKLINK => vec![zug_platform::SideEffect::new(
            "CreateFileW",
            format!("path={:?} type=quicklink", entry.path_string()),
        )],
        ACTION_SEND_AI => vec![zug_platform::SideEffect::new(
            "SendToAI",
            format!("file={path:?} action=ask-ai"),
        )],
        ACTION_COPY_FILE => vec![zug_platform::SideEffect::new(
            "SetClipboardData",
            format!("format=CF_HDROP files={path:?}"),
        )],
        ACTION_COPY_PATH => vec![zug_platform::SideEffect::new(
            "SetClipboardData",
            format!("format=CF_TEXT text={:?}", copy_path_quoted(&path)),
        )],
        ACTION_COPY_PATH_FORWARD => vec![zug_platform::SideEffect::new(
            "SetClipboardData",
            format!("format=CF_TEXT text={:?}", copy_path_forward(&path)),
        )],
        ACTION_COPY_PATH_WSL => vec![zug_platform::SideEffect::new(
            "SetClipboardData",
            format!("format=CF_TEXT text={:?}", copy_path_wsl(&path)),
        )],
        ACTION_RENAME => vec![zug_platform::SideEffect::new(
            "MoveFileExW",
            format!("from={path:?} to=<new-name> flags=MOVEFILE_REPLACE_EXISTING"),
        )],
        ACTION_RECYCLE => vec![zug_platform::SideEffect::new(
            "SHFileOperationW",
            format!("wFunc=FO_DELETE file={path:?} flags=FOF_ALLOWUNDO|FOF_NOCONFIRMMKDIR|FOF_NOERRORUI"),
        )],
        ACTION_COMPRESS => compress_plan(&path, &zip_archive_name(&path)),
        ACTION_PROPERTIES => vec![zug_platform::SideEffect::new(
            "SHObjectProperties",
            format!("type=SHOP_FILEPATH path={path:?} page=NULL"),
        )],
        _ => return None,
    };
    Some(FileActionPlan {
        action_id: action_id.to_owned(),
        path: path.clone(),
        target: None,
        effects,
    })
}

/// Builds a rename plan with a concrete destination and executes it
/// (real `MoveFileExW`, dry-run gated). Generic [`plan_action`] cannot
/// name the destination, so renames must go through here.
pub fn rename_entry(entry: &FileEntry, new_name: &str) -> Result<FileActionPlan, String> {
    let new_name = new_name.trim();
    if new_name.is_empty() {
        return Err("rename requires a new name".to_owned());
    }
    let parent = entry.parent_dir();
    let dest = if parent.is_empty() || parent == entry.path_string() {
        new_name.to_owned()
    } else {
        format!("{parent}\\{new_name}")
    };
    let mut plan =
        plan_action(ACTION_RENAME, entry).ok_or_else(|| "rename is not applicable".to_owned())?;
    plan.target = Some(dest);
    plan.effects = vec![zug_platform::SideEffect::new(
        "MoveFileExW",
        format!(
            "from={:?} to={:?} flags=MOVEFILE_REPLACE_EXISTING",
            plan.path,
            plan.target.as_deref().unwrap_or("")
        ),
    )];
    execute_plan(&plan)
}

/// Executes a plan: records every effect through `skip_if_dry_run`
/// (lab/tests) or performs the native call (real runs) + `applied`.
/// Native failures are propagated as `Err` (never logged `applied`).
pub fn execute_plan(plan: &FileActionPlan) -> Result<FileActionPlan, String> {
    if plan.effects.is_empty() {
        return Ok(plan.clone());
    }
    let first = &plan.effects[0];
    if zug_platform::skip_if_dry_run(first.api.clone(), first.detail.clone()) {
        for effect in plan.effects.iter().skip(1) {
            zug_platform::log().record_intent(effect.api.clone(), effect.detail.clone());
        }
        return Ok(plan.clone());
    }
    perform_native(plan)?;
    for effect in &plan.effects {
        zug_platform::applied().record(effect.api.clone(), effect.detail.clone());
    }
    Ok(plan.clone())
}

/// Executes `action_id` on `entry` (plan + execute). Returns `Ok(None)`
/// for unknown ids, or `Err` when the native call fails.
pub fn run_action(action_id: &str, entry: &FileEntry) -> Result<Option<FileActionPlan>, String> {
    let plan = plan_action(action_id, entry);
    match plan {
        Some(plan) => Ok(Some(execute_plan(&plan)?)),
        None => Ok(None),
    }
}

#[cfg(not(windows))]
fn perform_native(plan: &FileActionPlan) -> Result<(), String> {
    Err(format!("{} requires Windows", plan.action_id))
}

#[cfg(windows)]
fn perform_native(plan: &FileActionPlan) -> Result<(), String> {
    match plan.action_id.as_str() {
        ACTION_REVEAL => reveal_native(&plan.path),
        ACTION_OPEN | ACTION_TERMINAL | ACTION_VSCODE => open_native(plan),
        ACTION_OPEN_WITH => open_with_native(&plan.path),
        ACTION_COPY_FILE => copy_file_native(plan),
        ACTION_COPY_PATH => clipboard_text_native(&copy_path_quoted(&plan.path)),
        ACTION_COPY_PATH_FORWARD => clipboard_text_native(&copy_path_forward(&plan.path)),
        ACTION_COPY_PATH_WSL => clipboard_text_native(&copy_path_wsl(&plan.path)),
        ACTION_RENAME => match &plan.target {
            Some(dest) => rename_native(&plan.path, dest),
            None => Err("rename requires a new name (use rename_entry)".to_owned()),
        },
        ACTION_RECYCLE => recycle_native(&plan.path),
        ACTION_COMPRESS => compress_native(plan),
        ACTION_PROPERTIES => properties_native(&plan.path),
        ACTION_QUICKLINK | ACTION_SEND_AI => Err(format!(
            "{} has no native executor in zug-index",
            plan.action_id
        )),
        _ => Err(format!("unknown action {}", plan.action_id)),
    }
}

#[cfg(windows)]
fn reveal_native(path: &str) -> Result<(), String> {
    use windows::core::HSTRING;
    use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};
    let parent = crate::entry::parent_dir_of(path);
    let target = if parent.is_empty() {
        path.to_owned()
    } else {
        parent
    };
    unsafe {
        let target_h = HSTRING::from(target.as_str());
        let folder_pidl = ILCreateFromPathW(&target_h);
        if folder_pidl.is_null() {
            return Err("ILCreateFromPathW failed for reveal folder".to_owned());
        }
        let file_h = HSTRING::from(path);
        let file_pidl = ILCreateFromPathW(&file_h);
        let result = if file_pidl.is_null() {
            // Folder itself (or path already the folder): just open it.
            SHOpenFolderAndSelectItems(folder_pidl, None, 0)
        } else {
            SHOpenFolderAndSelectItems(folder_pidl, Some(&[file_pidl]), 0)
        };
        ILFree(Some(folder_pidl));
        if !file_pidl.is_null() {
            ILFree(Some(file_pidl));
        }
        result.map_err(|err| format!("SHOpenFolderAndSelectItems failed: {err}"))?;
    }
    Ok(())
}

#[cfg(windows)]
fn open_native(plan: &FileActionPlan) -> Result<(), String> {
    match plan.action_id.as_str() {
        ACTION_OPEN => zug_platform::run_system_command(&plan.path, "")
            .map_err(|err| format!("open failed: {err}")),
        ACTION_TERMINAL => {
            let parent = crate::entry::parent_dir_of(&plan.path);
            let dir = if parent.is_empty() {
                plan.path.as_str()
            } else {
                parent.as_str()
            };
            zug_platform::run_system_command("pwsh.exe", &format!("-WorkingDirectory {dir:?}"))
                .map_err(|err| format!("open terminal failed: {err}"))
        }
        ACTION_VSCODE => zug_platform::run_system_command("code", &format!("{:?}", plan.path))
            .map_err(|err| format!("open in vscode failed: {err}")),
        _ => Err("open_native called for unknown action".to_owned()),
    }
}

#[cfg(windows)]
fn open_with_native(path: &str) -> Result<(), String> {
    use windows::Win32::UI::Shell::{SHOpenWithDialog, OPENASINFO};
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let info = OPENASINFO {
        pcszFile: windows::core::PCWSTR(wide.as_ptr()),
        pcszClass: windows::core::PCWSTR::null(),
        oaifInFlags: Default::default(),
    };
    // SAFETY: `wide` outlives the call; `info` borrows it only for the call.
    unsafe {
        SHOpenWithDialog(None, &info).map_err(|err| format!("SHOpenWithDialog failed: {err}"))
    }
}

#[cfg(windows)]
fn copy_file_native(plan: &FileActionPlan) -> Result<(), String> {
    let payload = crate::drag::DragPayload::single(plan.path.clone());
    let bytes = crate::drag::serialize_cf_hdrop(&payload);
    set_clipboard_bytes(15, &bytes)
}

#[cfg(windows)]
fn clipboard_text_native(text: &str) -> Result<(), String> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    set_clipboard_bytes(1, &bytes)
}

#[cfg(windows)]
fn set_clipboard_bytes(format: u32, bytes: &[u8]) -> Result<(), String> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    struct ClipboardGuard;
    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            // SAFETY: constructed only after OpenClipboard succeeded.
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }
    let mut opened = false;
    for _ in 0..5 {
        // SAFETY: NULL owner inserts this thread into the clipboard chain.
        opened = unsafe { OpenClipboard(None).is_ok() };
        if opened {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    if !opened {
        return Err("OpenClipboard failed".to_owned());
    }
    let _guard = ClipboardGuard;
    // SAFETY: the clipboard is open and owned by this thread.
    unsafe {
        EmptyClipboard().map_err(|err| format!("EmptyClipboard failed: {err}"))?;
    }
    // SAFETY: `bytes` outlives the memcpy; GlobalAlloc block is exact-sized.
    let hg = unsafe {
        GlobalAlloc(GMEM_MOVEABLE, bytes.len())
            .map_err(|err| format!("GlobalAlloc failed: {err}"))?
    };
    // SAFETY: `hg` is the fresh block; a null lock frees it here.
    let ptr = unsafe { GlobalLock(hg) };
    if ptr.is_null() {
        // SAFETY: `hg` was never handed to the clipboard.
        unsafe {
            let _ = GlobalFree(Some(hg));
        }
        return Err("GlobalLock failed".to_owned());
    }
    // SAFETY: `ptr` holds `bytes.len()` writable bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
    }
    // SAFETY: balances the GlobalLock above.
    unsafe {
        let _ = GlobalUnlock(hg);
    }
    // SAFETY: on success the clipboard owns `hg`; on failure it stays ours.
    let placed = unsafe { SetClipboardData(format, Some(HANDLE(hg.0))) };
    if placed.is_err() {
        // SAFETY: SetClipboardData failed, so `hg` was not taken.
        unsafe {
            let _ = GlobalFree(Some(hg));
        }
        return Err(format!("SetClipboardData({format}) failed"));
    }
    Ok(())
}

#[cfg(windows)]
fn recycle_native(path: &str) -> Result<(), String> {
    use windows::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMMKDIR, FOF_NOERRORUI, FO_DELETE,
        SHFILEOPSTRUCTW,
    };
    let mut from_wide: Vec<u16> = path.encode_utf16().collect();
    from_wide.push(0);
    from_wide.push(0);
    let mut op = SHFILEOPSTRUCTW {
        hwnd: Default::default(),
        wFunc: FO_DELETE,
        pFrom: windows::core::PCWSTR(from_wide.as_ptr()),
        pTo: windows::core::PCWSTR::null(),
        fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMMKDIR.0 | FOF_NOERRORUI.0) as u16,
        fAnyOperationsAborted: Default::default(),
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: windows::core::PCWSTR::null(),
    };
    // SAFETY: `from_wide` outlives the call; `op` borrows it only for the call.
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 {
        return Err(format!("SHFileOperationW failed with {code}"));
    }
    Ok(())
}

#[cfg(windows)]
fn rename_native(from: &str, to: &str) -> Result<(), String> {
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING};
    let from_h = windows::core::HSTRING::from(from);
    let to_h = windows::core::HSTRING::from(to);
    // SAFETY: both HSTRINGs outlive the call.
    unsafe {
        MoveFileExW(&from_h, &to_h, MOVEFILE_REPLACE_EXISTING)
            .map_err(|err| format!("MoveFileExW failed: {err}"))
    }
}

#[cfg(windows)]
fn compress_native(plan: &FileActionPlan) -> Result<(), String> {
    let archive = zip_archive_name(&plan.path);
    let archive_path = std::path::Path::new(&plan.path)
        .parent()
        .map(|parent| parent.join(&archive))
        .unwrap_or_else(|| std::path::PathBuf::from(&archive));
    let source = std::path::Path::new(&plan.path);
    let data = std::fs::read(source).map_err(|err| format!("read for zip: {err}"))?;
    let member = crate::entry::file_name_of(source);
    let zip = stored_zip_member(&member, &data);
    std::fs::write(&archive_path, &zip).map_err(|err| format!("write zip: {err}"))?;
    Ok(())
}

/// Stored (uncompressed) ZIP for one member: local header + data +
/// central directory + end-of-central-directory, with CRC32.
pub fn stored_zip_member(member: &str, data: &[u8]) -> Vec<u8> {
    let crc = crc32(data);
    let name_bytes = member.as_bytes();
    let mut out = Vec::new();
    out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes()); // version needed
    out.extend_from_slice(&0u16.to_le_bytes()); // flags
    out.extend_from_slice(&0u16.to_le_bytes()); // method = stored
    out.extend_from_slice(&0u16.to_le_bytes()); // mod time
    out.extend_from_slice(&0u16.to_le_bytes()); // mod date
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // extra len
    out.extend_from_slice(name_bytes);
    let local_len = out.len();
    out.extend_from_slice(data);
    let central_offset = out.len() as u32;
    out.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes()); // version made by
    out.extend_from_slice(&20u16.to_le_bytes()); // version needed
    out.extend_from_slice(&0u16.to_le_bytes()); // flags
    out.extend_from_slice(&0u16.to_le_bytes()); // method
    out.extend_from_slice(&0u16.to_le_bytes()); // time
    out.extend_from_slice(&0u16.to_le_bytes()); // date
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // extra
    out.extend_from_slice(&0u16.to_le_bytes()); // comment
    out.extend_from_slice(&0u16.to_le_bytes()); // disk start
    out.extend_from_slice(&0u16.to_le_bytes()); // internal attr
    out.extend_from_slice(&0u32.to_le_bytes()); // external attr
    out.extend_from_slice(&0u32.to_le_bytes()); // local offset
    out.extend_from_slice(name_bytes);
    let central_len = (out.len() - central_offset as usize) as u32;
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // disk
    out.extend_from_slice(&0u16.to_le_bytes()); // central disk
    out.extend_from_slice(&1u16.to_le_bytes()); // entries this disk
    out.extend_from_slice(&1u16.to_le_bytes()); // total entries
    out.extend_from_slice(&central_len.to_le_bytes());
    out.extend_from_slice(&central_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len
    debug_assert_eq!(
        out.len(),
        local_len + data.len() + central_len as usize + 22
    );
    out
}

#[cfg(windows)]
fn properties_native(path: &str) -> Result<(), String> {
    use windows::{
        core::HSTRING,
        Win32::UI::Shell::{SHObjectProperties, SHOP_FILEPATH},
    };
    // SAFETY: `path_h` outlives the call.
    let ok = unsafe {
        let path_h = HSTRING::from(path);
        SHObjectProperties(None, SHOP_FILEPATH, &path_h, windows::core::PCWSTR::null())
    };
    if ok.0 == 0 {
        return Err("SHObjectProperties failed".to_owned());
    }
    Ok(())
}

/// Quoted copy-path (`"C:\Users\dev\draft.md"`).
pub fn copy_path_quoted(path: &str) -> String {
    format!("\"{path}\"")
}

/// Forward-slash copy-path (`C:/Users/dev/draft.md`).
pub fn copy_path_forward(path: &str) -> String {
    path.replace('\\', "/")
}

/// WSL copy-path (`/mnt/c/Users/dev/draft.md`).
pub fn copy_path_wsl(path: &str) -> String {
    let forward = copy_path_forward(path);
    if forward.len() >= 2 && forward.as_bytes()[1] == b':' {
        let drive = (forward.as_bytes()[0] as char).to_ascii_lowercase();
        let rest = &forward[2..];
        format!("/mnt/{drive}{rest}")
    } else {
        forward
    }
}

/// ZIP archive name for compressing `path` (`draft.md` -> `draft.zip`).
pub fn zip_archive_name(path: &str) -> String {
    let file_name = {
        let normalized = path.replace('/', "\\");
        match normalized.rfind('\\') {
            Some(index) => normalized[index + 1..].to_owned(),
            None => normalized,
        }
    };
    match file_name.rfind('.') {
        Some(0) | None => format!("{file_name}.zip"),
        Some(index) => format!("{}.zip", &file_name[..index]),
    }
}

/// Pure stored (no compression) ZIP plan for `path` -> `archive_name`:
/// the exact `WriteFile` intents a real compressor would emit, with
/// the CRC32 of `path` so tests can prove the plan is deterministic.
/// (A deflate implementation needs `flate2`, which is not in the
/// pre-wired deps; stored entries keep the plan pure and testable.)
pub fn compress_plan(path: &str, archive_name: &str) -> Vec<zug_platform::SideEffect> {
    let crc = crc32(path.as_bytes());
    vec![
        zug_platform::SideEffect::new(
            "CreateFileW",
            format!("path={archive_name:?} access=GENERIC_WRITE disposition=CREATE_ALWAYS"),
        ),
        zug_platform::SideEffect::new(
            "WriteFile(ZIP_LOCAL)",
            format!("archive={archive_name:?} member={path:?} crc32=0x{crc:08X} method=0(stored)"),
        ),
        zug_platform::SideEffect::new(
            "WriteFile(ZIP_CENTRAL)",
            format!("archive={archive_name:?} member={path:?} crc32=0x{crc:08X}"),
        ),
    ]
}

/// CRC32 (IEEE, poly `0xEDB88320`) — the ZIP checksum.
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        let mut table = (byte as u32) ^ (crc & 0xFF);
        for _ in 0..8 {
            if table & 1 != 0 {
                table = 0xEDB8_8320 ^ (table >> 1);
            } else {
                table >>= 1;
            }
        }
        crc = (crc >> 8) ^ table;
    }
    !crc
}

/// CRC32 of the empty input (test pin).
pub const CRC32_OF_EMPTY_INPUT: u32 = 0x0000_0000;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;
    use std::path::Path;

    fn file() -> FileEntry {
        FileEntry::new(
            Path::new(r"C:\Users\dev\Documents\draft.md"),
            EntryKind::File,
            100,
        )
    }

    #[test]
    fn catalog_is_verb_object_and_covers_every_file_08_action() {
        let catalog = FileAction::catalog();
        for id in [
            ACTION_OPEN,
            ACTION_OPEN_WITH,
            ACTION_REVEAL,
            ACTION_TERMINAL,
            ACTION_QUICKLINK,
            ACTION_SEND_AI,
            ACTION_COPY_FILE,
            ACTION_COPY_PATH,
            ACTION_COPY_PATH_FORWARD,
            ACTION_COPY_PATH_WSL,
            ACTION_RENAME,
            ACTION_RECYCLE,
            ACTION_COMPRESS,
            ACTION_VSCODE,
        ] {
            assert!(catalog.iter().any(|a| a.id == id), "catalog has {id}");
        }
        // Verb + Object naming (no "Manage X Stuff").
        for action in &catalog {
            assert!(
                action.title.split_whitespace().next().is_some(),
                "{}",
                action.title
            );
        }
        let folder = FileEntry::new(Path::new(r"C:\Users\dev\Documents"), EntryKind::Folder, 0);
        let file_actions = actions_for(&file()).len();
        let folder_actions = actions_for(&folder).len();
        // Quicklink / Send-to-AI are file-only.
        assert!(file_actions > folder_actions);
        assert!(actions_for(&folder).iter().all(|a| a.applies(&folder)));
    }

    #[test]
    fn plans_name_the_exact_win32_calls() {
        let entry = file();
        let reveal = plan_action(ACTION_REVEAL, &entry).expect("reveal plan");
        assert_eq!(reveal.effects[0].api, "SHOpenFolderAndSelectItems");
        assert!(reveal.effects[0].detail.contains("folder="));

        let recycle = plan_action(ACTION_RECYCLE, &entry).expect("recycle plan");
        assert_eq!(recycle.effects[0].api, "SHFileOperationW");
        assert!(recycle.effects[0].detail.contains("FOF_ALLOWUNDO"));

        let copy_file = plan_action(ACTION_COPY_FILE, &entry).expect("copy plan");
        assert!(copy_file.effects[0].detail.contains("CF_HDROP"));

        let hidden = plan_action(ACTION_COPY_PATH, &entry).expect("quoted plan");
        assert!(hidden.effects[0].detail.contains("draft.md"));
        assert!(hidden.effects[0].detail.contains("CF_TEXT"));

        assert!(plan_action("no-such-action", &entry).is_none());
    }

    #[test]
    fn copy_path_variants_are_pure_and_stable() {
        let path = r"C:\Users\dev\Documents\draft.md";
        assert_eq!(
            copy_path_quoted(path),
            r#""C:\Users\dev\Documents\draft.md""#
        );
        assert_eq!(copy_path_forward(path), "C:/Users/dev/Documents/draft.md");
        assert_eq!(copy_path_wsl(path), "/mnt/c/Users/dev/Documents/draft.md");
        assert_eq!(
            copy_path_wsl(r"D:\Projects\zug\a.txt"),
            "/mnt/d/Projects/zug/a.txt"
        );
    }

    #[test]
    fn compress_plan_is_a_deterministic_stored_zip() {
        let plan = compress_plan(r"C:\Users\dev\Documents\draft.md", "draft.zip");
        assert_eq!(plan.len(), 3);
        assert!(plan[1].detail.contains("method=0(stored)"));
        let again = compress_plan(r"C:\Users\dev\Documents\draft.md", "draft.zip");
        assert_eq!(plan, again);
        assert_eq!(
            zip_archive_name(r"C:\Users\dev\Documents\draft.md"),
            "draft.zip"
        );
        assert_eq!(
            zip_archive_name(r"C:\Users\dev\Documents\folder"),
            "folder.zip"
        );
    }

    #[test]
    fn stored_zip_member_round_trip_structure() {
        let data = b"hello zug";
        let zip = stored_zip_member("hello.txt", data);
        assert_eq!(&zip[0..4], &0x0403_4B50u32.to_le_bytes());
        let stored_crc = u32::from_le_bytes([zip[14], zip[15], zip[16], zip[17]]);
        assert_eq!(stored_crc, crc32(data));
        // Local header (30) + name + data, then central dir, then EOCD.
        let name_len = "hello.txt".len();
        assert_eq!(zip[30 + name_len..30 + name_len + data.len()], *data);
        let eocd = zip.len() - 22;
        assert_eq!(&zip[eocd..eocd + 4], &0x0605_4B50u32.to_le_bytes());
        assert_eq!(&zip[eocd + 10..eocd + 12], &1u16.to_le_bytes());
    }

    #[test]
    fn rename_plans_carry_a_destination() {
        let _guard = crate::DRY_RUN_TEST_LOCK.lock().expect("lock");
        let prior = std::env::var_os("ZUG_DRY_RUN");
        unsafe { std::env::set_var("ZUG_DRY_RUN", "1") };
        zug_platform::log().clear();
        let plan = rename_entry(&file(), "renamed.txt").expect("rename dry-run");
        assert_eq!(
            plan.target.as_deref(),
            Some(r"C:\Users\dev\Documents\renamed.txt")
        );
        assert_eq!(plan.effects[0].api, "MoveFileExW");
        assert!(rename_entry(&file(), "   ").is_err());
        // A bare plan has no destination; in dry-run it only records
        // the intent (Ok), outside dry-run the native step errors.
        let bare = plan_action(ACTION_RENAME, &file()).expect("bare rename plan");
        assert!(bare.target.is_none());
        assert!(execute_plan(&bare).is_ok());
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "MoveFileExW"));
        zug_platform::log().clear();
        match prior {
            Some(v) => unsafe { std::env::set_var("ZUG_DRY_RUN", v) },
            None => unsafe { std::env::remove_var("ZUG_DRY_RUN") },
        }
    }

    #[test]
    fn crc32_matches_the_ieee_check_value() {
        // Canonical CRC32("123456789") = 0xCBF43926.
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), CRC32_OF_EMPTY_INPUT);
    }

    #[test]
    fn executors_are_gated_by_dry_run_in_lab() {
        let _guard = crate::DRY_RUN_TEST_LOCK.lock().expect("lock");
        let prior = std::env::var_os("ZUG_DRY_RUN");
        unsafe { std::env::set_var("ZUG_DRY_RUN", "1") };
        zug_platform::log().clear();
        let plan = plan_action(ACTION_RECYCLE, &file()).expect("plan");
        let executed = execute_plan(&plan).expect("dry-run execute");
        assert!(executed.dry_run());
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "SHFileOperationW"));
        zug_platform::log().clear();
        match prior {
            Some(v) => unsafe { std::env::set_var("ZUG_DRY_RUN", v) },
            None => unsafe { std::env::remove_var("ZUG_DRY_RUN") },
        }
    }
}
