//! Guarded native AppsFolder discovery.
use crate::index::App;

pub fn apps_folder() -> Vec<App> {
    if zug_platform::skip_if_dry_run("FOLDERID_AppsFolder", "enumerate applications") {
        return Vec::new();
    }
    native()
}
#[cfg(not(windows))]
fn native() -> Vec<App> {
    Vec::new()
}
#[cfg(windows)]
fn native() -> Vec<App> {
    use windows::Win32::{
        System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED},
        UI::Shell::{
            BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, SHGetKnownFolderItem,
            KF_FLAG_DEFAULT, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
        },
    };
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let apps = (|| -> windows::core::Result<Vec<App>> {
            let folder: IShellItem =
                SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
            let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
            let mut out = Vec::new();
            loop {
                let mut item = [None];
                let mut fetched = 0;
                if items.Next(&mut item, Some(&mut fetched)).is_err() || fetched == 0 {
                    break;
                }
                if let Some(item) = item[0].take() {
                    let title = item.GetDisplayName(SIGDN_NORMALDISPLAY)?;
                    let id = item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING)?;
                    let title_text = title.to_string().unwrap_or_default();
                    let id_text = id.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(title.0.cast()));
                    CoTaskMemFree(Some(id.0.cast()));
                    if !title_text.is_empty() && !id_text.is_empty() {
                        out.push(App {
                            title: title_text,
                            target: None,
                            aumid: Some(id_text),
                            launch_args: Vec::new(),
                        });
                    }
                }
            }
            Ok(out)
        })()
        .unwrap_or_default();
        if initialized {
            CoUninitialize();
        }
        apps
    }
}

/// Package family names and installation directories for manifest lookup.
pub fn packages() -> Vec<(String, std::path::PathBuf)> {
    if zug_platform::skip_if_dry_run("PackageManager", "enumerate packages") {
        return Vec::new();
    }
    packages_native()
}
#[cfg(not(windows))]
fn packages_native() -> Vec<(String, std::path::PathBuf)> {
    Vec::new()
}
#[cfg(windows)]
fn packages_native() -> Vec<(String, std::path::PathBuf)> {
    use windows::{core::HSTRING, Management::Deployment::PackageManager};
    let Ok(manager) = PackageManager::new() else {
        return Vec::new();
    };
    let Ok(packages) = manager.FindPackagesByUserSecurityId(&HSTRING::new()) else {
        return Vec::new();
    };
    packages
        .into_iter()
        .filter_map(|p| {
            let family = p.Id().ok()?.FamilyName().ok()?.to_string();
            let location = p.InstalledPath().ok()?.to_string();
            Some((family, std::path::PathBuf::from(location)))
        })
        .collect()
}
