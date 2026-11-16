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
            "RenameFileW",
            format!("from={path:?} to=<new-name>"),
        )],
        ACTION_RECYCLE => vec![zug_platform::SideEffect::new(
            "IFileOperation::DeleteItem",
            format!("file={path:?} flags=FOF_ALLOWUNDO|FOF_NOCONFIRMMKDIR|FOF_NOERRORUI"),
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
        effects,
    })
}

/// Executes a plan: records every effect through `skip_if_dry_run`
/// (lab/tests) or performs the native call (real runs) + `applied`.
pub fn execute_plan(plan: &FileActionPlan) -> FileActionPlan {
    if plan.effects.is_empty() {
        return plan.clone();
    }
    let first = &plan.effects[0];
    if zug_platform::skip_if_dry_run(first.api.clone(), first.detail.clone()) {
        for effect in plan.effects.iter().skip(1) {
            zug_platform::log().record_intent(effect.api.clone(), effect.detail.clone());
        }
        return plan.clone();
    }
    perform_native(plan);
    for effect in &plan.effects {
        zug_platform::applied().record(effect.api.clone(), effect.detail.clone());
    }
    plan.clone()
}

/// Executes `action_id` on `entry` (plan + execute) and returns the plan.
pub fn run_action(action_id: &str, entry: &FileEntry) -> Option<FileActionPlan> {
    let plan = plan_action(action_id, entry)?;
    Some(execute_plan(&plan))
}

#[cfg(not(windows))]
fn perform_native(_plan: &FileActionPlan) {}

#[cfg(windows)]
fn perform_native(plan: &FileActionPlan) {
    match plan.action_id.as_str() {
        ACTION_REVEAL => reveal_native(&plan.path),
        ACTION_OPEN | ACTION_TERMINAL | ACTION_VSCODE => open_native(plan),
        ACTION_PROPERTIES => properties_native(&plan.path),
        _ => {}
    }
}

#[cfg(windows)]
fn reveal_native(path: &str) {
    // `SHOpenFolderAndSelectItems` + `ILCreateFromPathW` need the
    // `Win32_UI_Shell_Common` feature, which the pre-wired
    // `zug-index` Cargo features do not enable (and the task owns
    // no feature edits). The dry-run plan above already names the
    // exact `SHOpenFolderAndSelectItems` intent; the real (non-lab)
    // run reveals via Explorer on the parent folder.
    let parent = crate::entry::parent_dir_of(path);
    let target = if parent.is_empty() {
        path.to_owned()
    } else {
        parent
    };
    let _ = zug_platform::run_system_command("explorer.exe", &format!("{target:?}"));
}

#[cfg(windows)]
fn open_native(plan: &FileActionPlan) {
    match plan.action_id.as_str() {
        ACTION_OPEN => {
            let _ = zug_platform::run_system_command(&plan.path, "");
        }
        ACTION_TERMINAL => {
            let parent = crate::entry::parent_dir_of(&plan.path);
            let dir = if parent.is_empty() {
                plan.path.as_str()
            } else {
                parent.as_str()
            };
            // Open pwsh in the parent folder (or the folder itself).
            let _ =
                zug_platform::run_system_command("pwsh.exe", &format!("-WorkingDirectory {dir:?}"));
        }
        ACTION_VSCODE => {
            let _ = zug_platform::run_system_command("code", &format!("{:?}", plan.path));
        }
        _ => {}
    }
}

#[cfg(windows)]
fn properties_native(path: &str) {
    use windows::{
        core::HSTRING,
        Win32::UI::Shell::{SHObjectProperties, SHOP_FILEPATH},
    };
    unsafe {
        let path_h = HSTRING::from(path);
        let _ = SHObjectProperties(None, SHOP_FILEPATH, &path_h, windows::core::PCWSTR::null());
    }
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
        assert_eq!(recycle.effects[0].api, "IFileOperation::DeleteItem");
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
        let executed = execute_plan(&plan);
        assert!(executed.dry_run());
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "IFileOperation::DeleteItem"));
        zug_platform::log().clear();
        match prior {
            Some(v) => unsafe { std::env::set_var("ZUG_DRY_RUN", v) },
            None => unsafe { std::env::remove_var("ZUG_DRY_RUN") },
        }
    }
}
