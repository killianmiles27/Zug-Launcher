//! Open file location / properties (APP-06).
//!
//! Two row actions share one resolved target:
//!
//! * **Reveal** — `SHOpenFolderAndSelectItems` opens Explorer on the
//!   parent folder with the target selected. The target is the
//!   resolved `.exe` ([`reveal_target`]), never the `.lnk`: app
//!   discovery in [`crate::index::discover`] already resolves links
//!   through [`crate::lnk::parse_target`] / [`crate::lnk::resolve`],
//!   and a row whose target still ends in `.lnk` is `Unavailable`
//!   here rather than revealing the shortcut.
//! * **Properties** — `SHObjectProperties` opens the shell
//!   properties sheet for the same target.
//!
//! The decision is a pure function ([`plan_reveal`] /
//! [`plan_properties`]) over the [`App`] record, so unit tests
//! prove the exact [`SideEffect`]s without opening Explorer or a
//! properties sheet. The wrappers ([`reveal_in_explorer`],
//! [`open_properties`]) gate every Win32 call through
//! [`zug_platform::skip_if_dry_run`] + [`zug_platform::applied`]:
//! lab and tests only ever record intents, never open windows.

use crate::index::App;
use zug_platform::{applied, skip_if_dry_run, SideEffect};

/// How a file-location action is delivered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileLocationAction {
    /// Reveal the target in Explorer (`SHOpenFolderAndSelectItems`).
    Reveal { target: String },
    /// Open the properties sheet (`SHObjectProperties`).
    Properties { target: String },
    /// Nothing revealable: no target, or the target is a `.lnk`.
    Unavailable,
}

/// The outcome of a file-location decision: action plus exact
/// side effects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileLocationOutcome {
    pub action: FileLocationAction,
    pub effects: Vec<SideEffect>,
    /// `true` when the effects were recorded by the dry-run log
    /// instead of applied to the OS.
    pub dry_run: bool,
}

/// The revealable target of `app`: the resolved `.exe`, or `None`
/// when the row has no target or the target is still a shortcut.
///
/// Discovery resolves `.lnk` files to their exe, so an `.lnk`
/// target here means the link was never resolved and revealing it
/// would show the shortcut instead of the app — report it as
/// unavailable. Quoted targets (`"C:\Apps\Edit.exe"`) are looked
/// at unquoted for the extension check, and the returned path is
/// the bare target.
pub fn reveal_target(app: &App) -> Option<String> {
    let target = app.target.as_deref()?.trim().trim_matches('"').trim();
    if target.to_ascii_lowercase().ends_with(".exe") {
        Some(target.to_owned())
    } else {
        None
    }
}

/// The folder that contains `path` (`C:\Apps\Edit.exe` → `C:\Apps`,
/// `C:\Edit.exe` → `C:\`). `None` when the path has no directory
/// component.
pub fn parent_dir(path: &str) -> Option<String> {
    let trimmed = path.trim_matches('"');
    let slash = trimmed.rfind(['\\', '/'])?;
    let bytes = trimmed.as_bytes();
    if slash == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        // `C:\Edit.exe` — keep the root separator.
        Some(trimmed[..=slash].to_owned())
    } else if slash > 0 {
        Some(trimmed[..slash].to_owned())
    } else {
        None
    }
}

/// The exact side effects the native file-location call performs.
pub fn plan_effects(action: &FileLocationAction) -> Vec<SideEffect> {
    match action {
        FileLocationAction::Reveal { target } => {
            let folder = parent_dir(target).unwrap_or_default();
            vec![SideEffect::new(
                "SHOpenFolderAndSelectItems",
                format!("folder={folder:?} select={target:?}"),
            )]
        }
        FileLocationAction::Properties { target } => vec![SideEffect::new(
            "SHObjectProperties",
            format!("type=SHOP_FILEPATH path={target:?} page=NULL"),
        )],
        FileLocationAction::Unavailable => Vec::new(),
    }
}

/// Pure reveal decision: a resolved `.exe` target reveals in
/// Explorer, anything else is unavailable.
pub fn plan_reveal(app: &App) -> FileLocationOutcome {
    let action = match reveal_target(app) {
        Some(target) => FileLocationAction::Reveal { target },
        None => FileLocationAction::Unavailable,
    };
    let effects = plan_effects(&action);
    FileLocationOutcome {
        action,
        effects,
        dry_run: zug_platform::dry_run_enabled(),
    }
}

/// Pure properties decision: same target rule, different sheet.
pub fn plan_properties(app: &App) -> FileLocationOutcome {
    let action = match reveal_target(app) {
        Some(target) => FileLocationAction::Properties { target },
        None => FileLocationAction::Unavailable,
    };
    let effects = plan_effects(&action);
    FileLocationOutcome {
        action,
        effects,
        dry_run: zug_platform::dry_run_enabled(),
    }
}

/// Record `effects` (dry-run log when gated) or perform them (real
/// run), returning the outcome. The native calls are only ever
/// reached when [`zug_platform::dry_run_enabled`] is `false`.
fn execute(app: &App, action: FileLocationAction, effects: Vec<SideEffect>) -> FileLocationOutcome {
    if effects.is_empty() {
        return FileLocationOutcome {
            action,
            effects,
            dry_run: zug_platform::dry_run_enabled(),
        };
    }
    if skip_if_dry_run(
        effects
            .first()
            .map(|e| e.api.clone())
            .unwrap_or_else(|| "no-op".into()),
        effects
            .first()
            .map(|e| e.detail.clone())
            .unwrap_or_default(),
    ) {
        // `skip_if_dry_run` recorded the first intent; record the
        // rest so lab asserts see the whole plan.
        for effect in effects.iter().skip(1) {
            zug_platform::log().record_intent(effect.api.clone(), effect.detail.clone());
        }
        return FileLocationOutcome {
            action,
            effects,
            dry_run: true,
        };
    }
    // Real run: perform the native call, then record for `applied`.
    perform_native(app, &action);
    for effect in &effects {
        applied().record(effect.api.clone(), effect.detail.clone());
    }
    FileLocationOutcome {
        action,
        effects,
        dry_run: false,
    }
}

/// Reveal the resolved `.exe` of `app` in Explorer. Tests and lab
/// run under dry-run, so Explorer is never actually opened.
pub fn reveal_in_explorer(app: &App) -> FileLocationOutcome {
    let planned = plan_reveal(app);
    execute(app, planned.action.clone(), planned.effects.clone())
}

/// Open the properties sheet for the resolved `.exe` of `app`.
pub fn open_properties(app: &App) -> FileLocationOutcome {
    let planned = plan_properties(app);
    execute(app, planned.action.clone(), planned.effects.clone())
}

#[cfg(not(windows))]
fn perform_native(_app: &App, _action: &FileLocationAction) {}

#[cfg(windows)]
fn perform_native(_app: &App, action: &FileLocationAction) {
    // The recorded SideEffect names the API called.
    match action {
        FileLocationAction::Reveal { target } => reveal_native(target),
        FileLocationAction::Properties { target } => open_properties_native(target),
        FileLocationAction::Unavailable => {}
    }
}

#[cfg(windows)]
fn reveal_native(target: &str) {
    use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};
    use windows::{core::HSTRING, Win32::UI::Shell::Common::ITEMIDLIST};
    unsafe {
        let target_h = HSTRING::from(target);
        let folder = parent_dir(target).map(HSTRING::from);
        let file_pidl = ILCreateFromPathW(&target_h);
        if file_pidl.is_null() {
            return;
        }
        let folder_pidl = folder
            .as_ref()
            .map(|f| ILCreateFromPathW(f))
            .unwrap_or(std::ptr::null_mut());
        if folder_pidl.is_null() {
            ILFree(Some(file_pidl as *const ITEMIDLIST));
            return;
        }
        let _ = SHOpenFolderAndSelectItems(
            folder_pidl as *const ITEMIDLIST,
            Some(&[file_pidl as *const ITEMIDLIST]),
            0,
        );
        ILFree(Some(folder_pidl as *const ITEMIDLIST));
        ILFree(Some(file_pidl as *const ITEMIDLIST));
    }
}

#[cfg(windows)]
fn open_properties_native(target: &str) {
    use windows::{
        core::HSTRING,
        Win32::UI::Shell::{SHObjectProperties, SHOP_FILEPATH},
    };
    unsafe {
        let path = HSTRING::from(target);
        let _ = SHObjectProperties(None, SHOP_FILEPATH, &path, windows::core::PCWSTR::null());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(title: &str, target: Option<&str>) -> App {
        App {
            title: title.to_owned(),
            target: target.map(str::to_owned),
            aumid: None,
            launch_args: Vec::new(),
        }
    }

    #[test]
    fn reveal_targets_the_exe_not_the_shortcut() {
        let code = app("Visual Studio Code", Some(r"C:\VS\Code.exe"));
        assert_eq!(reveal_target(&code).as_deref(), Some(r"C:\VS\Code.exe"));
        // An unresolved .lnk target must not reveal the shortcut.
        let shortcut = app("Editor link", Some(r"C:\Start Menu\Editor.lnk"));
        assert_eq!(reveal_target(&shortcut), None);
        // No target at all (Store/MSIX rows) is unavailable.
        let store = app("Terminal", None);
        assert_eq!(reveal_target(&store), None);
        // Non-exe targets (documents, folders) are unavailable.
        let doc = app("Notes", Some(r"C:\Docs\notes.txt"));
        assert_eq!(reveal_target(&doc), None);
    }

    #[test]
    fn reveal_plan_records_folder_and_exe() {
        let code = app("Visual Studio Code", Some(r"C:\VS\Code.exe"));
        let outcome = plan_reveal(&code);
        assert_eq!(
            outcome.action,
            FileLocationAction::Reveal {
                target: r"C:\VS\Code.exe".to_owned()
            }
        );
        assert_eq!(outcome.effects.len(), 1);
        assert_eq!(outcome.effects[0].api, "SHOpenFolderAndSelectItems");
        assert!(outcome.effects[0].detail.contains("folder="));
        assert!(outcome.effects[0].detail.contains("VS"));
    }

    #[test]
    fn properties_plan_uses_filepath_sheet() {
        let code = app("Visual Studio Code", Some(r"C:\VS\Code.exe"));
        let outcome = plan_properties(&code);
        assert_eq!(
            outcome.action,
            FileLocationAction::Properties {
                target: r"C:\VS\Code.exe".to_owned()
            }
        );
        assert_eq!(outcome.effects[0].api, "SHObjectProperties");
        assert!(outcome.effects[0].detail.contains("SHOP_FILEPATH"));
        // Unavailable rows plan no effects.
        let shortcut = app("Editor link", Some(r"C:\Start Menu\Editor.lnk"));
        assert_eq!(
            plan_properties(&shortcut).action,
            FileLocationAction::Unavailable
        );
        assert!(plan_properties(&shortcut).effects.is_empty());
        assert!(plan_reveal(&shortcut).effects.is_empty());
    }

    #[test]
    fn parent_dir_reads_last_component() {
        assert_eq!(parent_dir(r"C:\Apps\Edit.exe").as_deref(), Some(r"C:\Apps"));
        assert_eq!(parent_dir(r"C:\Edit.exe").as_deref(), Some("C:\\"));
        assert_eq!(parent_dir("C:/Apps/Edit.exe").as_deref(), Some("C:/Apps"));
        assert_eq!(parent_dir("Edit.exe"), None);
    }

    #[test]
    fn dry_run_records_intents_and_reaches_no_os() {
        let _guard = crate::DRY_RUN_TEST_LOCK.lock().expect("env lock");
        let prior = std::env::var_os("ZUG_DRY_RUN");
        unsafe {
            std::env::set_var("ZUG_DRY_RUN", "1");
        }
        zug_platform::log().clear();
        let code = app("Visual Studio Code", Some(r"C:\VS\Code.exe"));
        let reveal = reveal_in_explorer(&code);
        assert!(reveal.dry_run);
        assert_eq!(
            reveal.action,
            FileLocationAction::Reveal {
                target: r"C:\VS\Code.exe".to_owned()
            }
        );
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "SHOpenFolderAndSelectItems"));
        zug_platform::log().clear();
        let properties = open_properties(&code);
        assert!(properties.dry_run);
        assert_eq!(
            properties.action,
            FileLocationAction::Properties {
                target: r"C:\VS\Code.exe".to_owned()
            }
        );
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "SHObjectProperties"));
        zug_platform::log().clear();
        let shortcut = app("Editor link", Some(r"C:\Start Menu\Editor.lnk"));
        assert_eq!(
            reveal_in_explorer(&shortcut).action,
            FileLocationAction::Unavailable
        );
        assert!(zug_platform::log().is_empty());
        zug_platform::log().clear();
        match prior {
            Some(v) => unsafe {
                std::env::set_var("ZUG_DRY_RUN", v);
            },
            None => unsafe {
                std::env::remove_var("ZUG_DRY_RUN");
            },
        }
    }
}
