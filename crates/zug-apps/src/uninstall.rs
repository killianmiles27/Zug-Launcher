//! Uninstall app (APP-07).
//!
//! The `Uninstall` action removes the selected app:
//!
//! * **Win32 apps** — the `UninstallString` of the matching
//!   `HKLM`/`HKCU\...\Uninstall` entry (64- and 32-bit views) is
//!   run through the shell.
//! * **MSIX/Store apps** — the matching package family is removed
//!   with `PackageManager::RemovePackageAsync`.
//!
//! Nothing is ever removed on first sight: [`plan_uninstall`]
//! requires an explicit `confirmed = true` and otherwise returns
//! [`UninstallAction::NeedsConfirm`] with **zero** side effects —
//! the UI shows the confirm state, and only the confirmed call
//! plans the uninstaller / `RemovePackageAsync` intents. The
//! decision is pure over injected registry/package lists, so unit
//! tests prove gating without touching the real registry or
//! packages. The wrappers gate every Win32/COM call through
//! [`zug_platform::skip_if_dry_run`] + [`zug_platform::applied`]:
//! lab and tests only ever record intents. (There is no `winreg`
//! dependency in the tree, so enumeration uses the `windows`
//! crate's `Win32_System_Registry` API directly.)

use crate::index::App;
use zug_platform::{applied, skip_if_dry_run, SideEffect};

/// Which registry hive an uninstall entry came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegistryHive {
    Hklm,
    Hkcu,
}

impl RegistryHive {
    /// Stable string form (`HKLM` / `HKCU`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hklm => "HKLM",
            Self::Hkcu => "HKCU",
        }
    }
}

/// One `...\Uninstall\<key>` entry: display name + uninstaller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UninstallEntry {
    pub display_name: String,
    pub uninstall_string: String,
    pub hive: RegistryHive,
    /// Full subkey, e.g.
    /// `SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\<key>`.
    pub subkey: String,
}

/// One installed MSIX/Store package family.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MsixPackage {
    pub family_name: String,
    /// Full package name, as `RemovePackageAsync` expects it.
    pub full_name: String,
}

/// How an uninstall is delivered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UninstallAction {
    /// No matching entry/package, or no uninstall command.
    Unavailable,
    /// The caller must confirm before anything runs. Carries the
    /// display name for the confirm UI. Never has side effects.
    NeedsConfirm { display_name: String },
    /// Run the registry `UninstallString` through the shell.
    RunUninstallString { command: String },
    /// Remove the MSIX package through the package manager.
    RemoveMsixPackage {
        family_name: String,
        full_name: String,
    },
}

/// The outcome of an uninstall decision: action plus exact side
/// effects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UninstallOutcome {
    pub action: UninstallAction,
    pub effects: Vec<SideEffect>,
    /// `true` when the effects were recorded by the dry-run log
    /// instead of applied to the OS.
    pub dry_run: bool,
}

/// The MSIX family name of an AUMID
/// (`Microsoft.WindowsTerminal_8wekyb3d8bbwe!App` →
/// `Microsoft.WindowsTerminal_8wekyb3d8bbwe`), or `None` for an
/// AUMID with no `!` application part.
pub fn family_name_from_aumid(aumid: &str) -> Option<String> {
    let (family, _) = aumid.split_once('!')?;
    let family = family.trim();
    (!family.is_empty()).then(|| family.to_owned())
}

/// Split a registry `UninstallString` into executable + parameter
/// remainder, honouring a quoted exe path:
/// `"C:\Apps\uninstall.exe" /S` → (`C:\Apps\uninstall.exe`, `/S`).
/// `None` for empty input — a row with no uninstall command is
/// unavailable, never a bare shell call.
pub fn parse_uninstall_command(uninstall_string: &str) -> Option<(String, String)> {
    let text = uninstall_string.trim();
    if text.is_empty() {
        return None;
    }
    if let Some(quoted) = text.strip_prefix('"') {
        let end = quoted.find('"')?;
        let file = quoted[..end].trim().to_owned();
        if file.is_empty() {
            return None;
        }
        let params = quoted[end + 1..].trim().to_owned();
        return Some((file, params));
    }
    let mut parts = text.splitn(2, char::is_whitespace);
    let file = parts.next()?.trim().to_owned();
    if file.is_empty() {
        return None;
    }
    let params = parts.next().unwrap_or("").trim().to_owned();
    Some((file, params))
}

/// The registry entry that belongs to `app`: exact display-name
/// match against the title first, then an exe-stem match inside
/// the uninstall command (covers publisher-branded display names).
pub fn match_entry<'a>(app: &App, entries: &'a [UninstallEntry]) -> Option<&'a UninstallEntry> {
    entries
        .iter()
        .find(|entry| entry.display_name.eq_ignore_ascii_case(&app.title))
        .or_else(|| {
            let stem = app.target.as_deref().and_then(crate::synonyms::exe_stem)?;
            entries.iter().find(|entry| {
                let command = entry.uninstall_string.to_ascii_lowercase();
                crate::synonyms::exe_stem(&command).as_deref() == Some(stem.as_str())
                    || entry.uninstall_string.to_ascii_lowercase().contains(&stem)
            })
        })
}

/// The MSIX package that belongs to `app`, by family name derived
/// from the AUMID.
pub fn match_msix<'a>(app: &App, packages: &'a [MsixPackage]) -> Option<&'a MsixPackage> {
    let family = app.aumid.as_deref().and_then(family_name_from_aumid)?;
    packages
        .iter()
        .find(|package| package.family_name.eq_ignore_ascii_case(&family))
}

/// The exact side effects the native uninstall performs.
pub fn plan_effects(action: &UninstallAction) -> Vec<SideEffect> {
    match action {
        UninstallAction::RunUninstallString { command } => {
            let (file, params) = parse_uninstall_command(command).unwrap_or_default();
            vec![SideEffect::new(
                "ShellExecuteW",
                format!("verb=open file={file:?} parameters={params:?}"),
            )]
        }
        UninstallAction::RemoveMsixPackage {
            family_name,
            full_name,
        } => vec![SideEffect::new(
            "PackageManager::RemovePackageAsync",
            format!("family={family_name:?} package={full_name:?}"),
        )],
        UninstallAction::Unavailable | UninstallAction::NeedsConfirm { .. } => Vec::new(),
    }
}

/// Pure uninstall decision. `confirmed = false` is the confirm
/// gate: it returns [`UninstallAction::NeedsConfirm`] and **no**
/// effects, so an unconfirmed press can never reach the
/// uninstaller or `RemovePackageAsync`. Win32 entries win over
/// MSIX packages when both match (the registry entry names the
/// full install, the family may be shared by stub packages).
pub fn plan_uninstall(
    app: &App,
    entry: Option<&UninstallEntry>,
    msix: Option<&MsixPackage>,
    confirmed: bool,
) -> UninstallOutcome {
    let action = if let Some(entry) = entry {
        if parse_uninstall_command(&entry.uninstall_string).is_none() {
            UninstallAction::Unavailable
        } else if !confirmed {
            UninstallAction::NeedsConfirm {
                display_name: entry.display_name.clone(),
            }
        } else {
            UninstallAction::RunUninstallString {
                command: entry.uninstall_string.clone(),
            }
        }
    } else if let Some(package) = msix {
        if !confirmed {
            UninstallAction::NeedsConfirm {
                display_name: app.title.clone(),
            }
        } else {
            UninstallAction::RemoveMsixPackage {
                family_name: package.family_name.clone(),
                full_name: package.full_name.clone(),
            }
        }
    } else {
        UninstallAction::Unavailable
    };
    let effects = plan_effects(&action);
    UninstallOutcome {
        action,
        effects,
        dry_run: zug_platform::dry_run_enabled(),
    }
}

/// Record `effects` (dry-run log when gated) or perform them (real
/// run), returning the outcome. The native calls are only ever
/// reached when [`zug_platform::dry_run_enabled`] is `false`.
fn execute(action: UninstallAction, effects: Vec<SideEffect>) -> UninstallOutcome {
    if effects.is_empty() {
        return UninstallOutcome {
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
        return UninstallOutcome {
            action,
            effects,
            dry_run: true,
        };
    }
    // Real run: perform the native call, then record for `applied`.
    perform_native(&action);
    for effect in &effects {
        applied().record(effect.api.clone(), effect.detail.clone());
    }
    UninstallOutcome {
        action,
        effects,
        dry_run: false,
    }
}

/// Uninstall `app` against injected registry/package lists.
/// Tests pass synthetic lists and run under dry-run, so nothing
/// real is ever uninstalled.
pub fn uninstall_with(
    app: &App,
    entries: &[UninstallEntry],
    msix: &[MsixPackage],
    confirmed: bool,
) -> UninstallOutcome {
    let planned = plan_uninstall(
        app,
        match_entry(app, entries),
        match_msix(app, msix),
        confirmed,
    );
    execute(planned.action.clone(), planned.effects.clone())
}

/// Uninstall `app` after enumerating the real registry and
/// packages. Enumeration itself is dry-run gated, so lab and
/// tests see no real uninstall entry.
pub fn uninstall_app(app: &App, confirmed: bool) -> UninstallOutcome {
    let entries = enumerate_uninstall_entries();
    let packages = enumerate_msix_packages();
    uninstall_with(app, &entries, &packages, confirmed)
}

/// Enumerate `HKLM` + `HKCU` `...\Uninstall` entries (64-bit view
/// plus the `WOW6432Node` 32-bit view under HKLM). Dry-run/lab
/// records the intent and returns no entries.
pub fn enumerate_uninstall_entries() -> Vec<UninstallEntry> {
    if skip_if_dry_run("RegOpenKeyExW", "enumerate HKLM/HKCU Uninstall entries") {
        return Vec::new();
    }
    enumerate_uninstall_entries_native()
}

/// Enumerate installed MSIX package families + full names
/// (`PackageManager::FindPackagesByUserSecurityId`). Dry-run/lab
/// records the intent and returns no packages.
pub fn enumerate_msix_packages() -> Vec<MsixPackage> {
    if skip_if_dry_run(
        "PackageManager.FindPackagesByUserSecurityId",
        "enumerate MSIX packages",
    ) {
        return Vec::new();
    }
    enumerate_msix_packages_native()
}

#[cfg(not(windows))]
fn enumerate_uninstall_entries_native() -> Vec<UninstallEntry> {
    Vec::new()
}

#[cfg(not(windows))]
fn enumerate_msix_packages_native() -> Vec<MsixPackage> {
    Vec::new()
}

#[cfg(not(windows))]
fn perform_native(_action: &UninstallAction) {}

#[cfg(windows)]
fn perform_native(action: &UninstallAction) {
    match action {
        UninstallAction::RunUninstallString { command } => {
            let Some((file, params)) = parse_uninstall_command(command) else {
                return;
            };
            // Route the process side effect through zug-platform,
            // whose wrapper is itself dry-run gated.
            let _ = zug_platform::run_system_command(&file, &params);
        }
        UninstallAction::RemoveMsixPackage { full_name, .. } => {
            remove_msix_package_native(full_name)
        }
        UninstallAction::Unavailable | UninstallAction::NeedsConfirm { .. } => {}
    }
}

#[cfg(windows)]
fn remove_msix_package_native(full_name: &str) {
    use windows::{core::HSTRING, Management::Deployment::PackageManager};
    let Ok(manager) = PackageManager::new() else {
        return;
    };
    let hstring = HSTRING::from(full_name);
    let Ok(operation) = manager.RemovePackageAsync(&hstring) else {
        return;
    };
    // `RemovePackageAsync` is fire-and-forget-unsafe: dropping the
    // operation cancels the removal, so poll `Status` to completion
    // (Started == 0) before reading the results.
    let mut waited_ms = 0u32;
    loop {
        let status = operation.Status();
        match status {
            Ok(s) if s.0 == 0 => {}
            _ => break,
        }
        if waited_ms >= 60_000 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        waited_ms += 50;
    }
    let _ = operation.GetResults();
}

#[cfg(windows)]
fn enumerate_msix_packages_native() -> Vec<MsixPackage> {
    use windows::{core::HSTRING, Management::Deployment::PackageManager};
    let Ok(manager) = PackageManager::new() else {
        return Vec::new();
    };
    let Ok(packages) = manager.FindPackagesByUserSecurityId(&HSTRING::new()) else {
        return Vec::new();
    };
    packages
        .into_iter()
        .filter_map(|package| {
            let ids = package.Id().ok()?;
            Some(MsixPackage {
                family_name: ids.FamilyName().ok()?.to_string(),
                full_name: ids.FullName().ok()?.to_string(),
            })
        })
        .collect()
}

#[cfg(windows)]
fn enumerate_uninstall_entries_native() -> Vec<UninstallEntry> {
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
        HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, REG_VALUE_TYPE,
    };

    const UNINSTALL_64: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
    const UNINSTALL_32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";

    unsafe fn open_key(hive: HKEY, subkey: &str) -> Option<HKEY> {
        use windows::core::{HSTRING, PCWSTR};
        let path = HSTRING::from(subkey);
        let mut key = HKEY::default();
        let code = RegOpenKeyExW(
            hive,
            PCWSTR(path.as_ptr()),
            None,
            KEY_READ,
            &mut key as *mut HKEY,
        );
        (code.0 == 0 && !key.is_invalid()).then_some(key)
    }

    unsafe fn query_string(key: HKEY, name: &str) -> Option<String> {
        use windows::core::{HSTRING, PCWSTR};
        let value = HSTRING::from(name);
        let mut value_type = REG_VALUE_TYPE::default();
        let mut bytes = [0u8; 4096];
        let mut size = bytes.len() as u32;
        let code = RegQueryValueExW(
            key,
            PCWSTR(value.as_ptr()),
            None,
            Some(&mut value_type as *mut REG_VALUE_TYPE),
            Some(bytes.as_mut_ptr()),
            Some(&mut size as *mut u32),
        );
        if code.0 != 0 || value_type != REG_SZ {
            return None;
        }
        let units = bytes[..size as usize]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect::<Vec<u16>>();
        let text = String::from_utf16_lossy(&units);
        let text = text.trim_end_matches('\0').trim().to_owned();
        (!text.is_empty()).then_some(text)
    }

    unsafe fn enum_entries(
        hive: HKEY,
        hive_tag: RegistryHive,
        base: &str,
        out: &mut Vec<UninstallEntry>,
    ) {
        use windows::core::PWSTR;
        let Some(root) = open_key(hive, base) else {
            return;
        };
        let mut index = 0u32;
        loop {
            let mut name_buf = [0u16; 256];
            let mut name_len = name_buf.len() as u32;
            let code = RegEnumKeyExW(
                root,
                index,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len as *mut u32,
                None,
                None,
                None,
                None,
            );
            if code.0 != 0 {
                break;
            }
            index += 1;
            let key_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let subkey = format!("{base}\\{key_name}");
            let Some(entry_key) = open_key(hive, &subkey) else {
                continue;
            };
            let display = query_string(entry_key, "DisplayName");
            let uninstall = query_string(entry_key, "UninstallString");
            let _ = RegCloseKey(entry_key);
            if let (Some(display_name), Some(uninstall_string)) = (display, uninstall) {
                out.push(UninstallEntry {
                    display_name,
                    uninstall_string,
                    hive: hive_tag,
                    subkey,
                })
            }
        }
        let _ = RegCloseKey(root);
    }

    let mut out = Vec::new();
    unsafe {
        enum_entries(
            HKEY_LOCAL_MACHINE,
            RegistryHive::Hklm,
            UNINSTALL_64,
            &mut out,
        );
        enum_entries(
            HKEY_LOCAL_MACHINE,
            RegistryHive::Hklm,
            UNINSTALL_32,
            &mut out,
        );
        enum_entries(
            HKEY_CURRENT_USER,
            RegistryHive::Hkcu,
            UNINSTALL_64,
            &mut out,
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(title: &str, target: Option<&str>, aumid: Option<&str>) -> App {
        App {
            title: title.to_owned(),
            target: target.map(str::to_owned),
            aumid: aumid.map(str::to_owned),
            launch_args: Vec::new(),
        }
    }

    fn entries() -> Vec<UninstallEntry> {
        vec![UninstallEntry {
            display_name: "Visual Studio Code".to_owned(),
            uninstall_string: r#""C:\VS\unins000.exe" /SILENT"#.to_owned(),
            hive: RegistryHive::Hklm,
            subkey: r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Code".to_owned(),
        }]
    }

    fn packages() -> Vec<MsixPackage> {
        vec![MsixPackage {
            family_name: "Microsoft.WindowsTerminal_8wekyb3d8bbwe".to_owned(),
            full_name: "Microsoft.WindowsTerminal_1.22.0.0_x64__8wekyb3d8bbwe".to_owned(),
        }]
    }

    #[test]
    fn unconfirmed_never_plans_a_side_effect() {
        let code = app("Visual Studio Code", Some(r"C:\VS\Code.exe"), None);
        let outcome = plan_uninstall(&code, match_entry(&code, &entries()), None, false);
        assert_eq!(
            outcome.action,
            UninstallAction::NeedsConfirm {
                display_name: "Visual Studio Code".to_owned()
            }
        );
        assert!(outcome.effects.is_empty(), "confirm gate must plan nothing");
        let terminal = app(
            "Windows Terminal",
            None,
            Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
        );
        let msix = plan_uninstall(&terminal, None, match_msix(&terminal, &packages()), false);
        assert!(matches!(msix.action, UninstallAction::NeedsConfirm { .. }));
        assert!(msix.effects.is_empty());
    }

    #[test]
    fn confirmed_win32_runs_uninstall_string() {
        let code = app("Visual Studio Code", Some(r"C:\VS\Code.exe"), None);
        let list = entries();
        let entry = match_entry(&code, &list).expect("matches by title");
        let outcome = plan_uninstall(&code, Some(entry), None, true);
        assert_eq!(
            outcome.action,
            UninstallAction::RunUninstallString {
                command: r#""C:\VS\unins000.exe" /SILENT"#.to_owned()
            }
        );
        assert_eq!(outcome.effects[0].api, "ShellExecuteW");
        // Silent-carry: the effects are the plan's, dry_run labelled
        // from the environment, never executed by plan_uninstall.
        assert_eq!(outcome.effects, plan_effects(&outcome.action));
    }

    #[test]
    fn confirmed_msix_removes_package() {
        let terminal = app(
            "Windows Terminal",
            None,
            Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
        );
        assert_eq!(
            family_name_from_aumid("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App").as_deref(),
            Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe")
        );
        assert_eq!(family_name_from_aumid("no-bang"), None);
        let list = packages();
        let package = match_msix(&terminal, &list).expect("matches by family");
        let outcome = plan_uninstall(&terminal, None, Some(package), true);
        assert_eq!(
            outcome.action,
            UninstallAction::RemoveMsixPackage {
                family_name: "Microsoft.WindowsTerminal_8wekyb3d8bbwe".to_owned(),
                full_name: "Microsoft.WindowsTerminal_1.22.0.0_x64__8wekyb3d8bbwe".to_owned(),
            }
        );
        assert_eq!(outcome.effects[0].api, "PackageManager::RemovePackageAsync");
    }

    #[test]
    fn unknown_app_is_unavailable_and_gate_still_holds() {
        let word = app("Microsoft Word", Some(r"C:\Office\WINWORD.EXE"), None);
        let list = entries();
        // Word's entry is missing: unavailable, not a silent miss.
        let outcome = plan_uninstall(&word, match_entry(&word, &list), None, true);
        assert_eq!(outcome.action, UninstallAction::Unavailable);
        assert!(outcome.effects.is_empty());
        // An entry with an empty uninstall string is unavailable.
        let mut broken = list.clone();
        broken[0].uninstall_string.clear();
        let code = app("Visual Studio Code", Some(r"C:\VS\Code.exe"), None);
        let outcome = plan_uninstall(&code, match_entry(&code, &broken), None, true);
        assert_eq!(outcome.action, UninstallAction::Unavailable);
    }

    #[test]
    fn uninstall_command_splits_quoted_paths() {
        assert_eq!(
            parse_uninstall_command(r#""C:\Apps\uninstall.exe" /S"#),
            Some((r"C:\Apps\uninstall.exe".to_owned(), "/S".to_owned()))
        );
        assert_eq!(
            parse_uninstall_command(r"C:\Apps\uninstall.exe /S"),
            Some((r"C:\Apps\uninstall.exe".to_owned(), "/S".to_owned()))
        );
        assert_eq!(parse_uninstall_command(""), None);
        assert_eq!(parse_uninstall_command("  "), None);
        assert_eq!(parse_uninstall_command(r#""unterminated"#), None);
    }

    #[test]
    fn dry_run_records_only_after_confirm() {
        let _guard = crate::DRY_RUN_TEST_LOCK.lock().expect("env lock");
        let prior = std::env::var_os("ZUG_DRY_RUN");
        unsafe {
            std::env::set_var("ZUG_DRY_RUN", "1");
        }
        zug_platform::log().clear();
        let code = app("Visual Studio Code", Some(r"C:\VS\Code.exe"), None);
        let list = entries();
        // Unconfirmed: zero entries in the dry-run log.
        let gated = uninstall_with(&code, &list, &[], false);
        assert!(matches!(gated.action, UninstallAction::NeedsConfirm { .. }));
        assert!(zug_platform::log().is_empty(), "unconfirmed must not log");
        // Confirmed: exactly the uninstaller intent.
        let done = uninstall_with(&code, &list, &[], true);
        assert!(done.dry_run);
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "ShellExecuteW"));
        assert!(enumerate_uninstall_entries().is_empty());
        assert!(enumerate_msix_packages().is_empty());
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "RegOpenKeyExW"));
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "PackageManager.FindPackagesByUserSecurityId"));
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
