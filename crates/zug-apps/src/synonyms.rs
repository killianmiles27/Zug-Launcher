//! Smart app names and synonyms (APP-09).
//!
//! Every installed app answers to more than its display title:
//! its exe stem, its AUMID tokens, an acronym of the title
//! (`Visual Studio Code` → `vsc`), the PE version-resource fields
//! (`FileDescription`, `CompanyName`) and a hand-checked synonym
//! table (`word` → Microsoft Word, `terminal`/`cmd`/`wt` → Windows
//! Terminal, …). Pure string helpers here are host-independent and
//! unit-tested; the only Win32 call ([`file_version_info`]) is gated
//! through [`zug_platform::skip_if_dry_run`] like every other side
//! effect in the repo, so tests and lab never touch the filesystem
//! version API for real.

use crate::index::App;

/// PE version-resource fields for one executable.
///
/// Built by [`file_version_info`] on Windows; plain data elsewhere.
/// Tests construct it directly to prove the search-item merge.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VersionInfo {
    /// `FileDescription`, e.g. `Microsoft Word`.
    pub description: Option<String>,
    /// `CompanyName`, e.g. `Microsoft Corporation`.
    pub company: Option<String>,
}

/// Lowercase exe stem of a target path (`C:\Apps\CODE.exe` → `code`).
/// `None` for empty targets or paths with no stem.
pub fn exe_stem(target: &str) -> Option<String> {
    let stem = target
        .rsplit(['\\', '/'])
        .next()
        .and_then(|name| name.rsplit_once('.').map(|(stem, _)| stem))
        .unwrap_or("");
    let stem = stem.trim();
    (!stem.is_empty()).then(|| stem.to_ascii_lowercase())
}

/// Acronym of a title, from word initials (`Visual Studio Code` → `vsc`).
///
/// Multi-word titles give one initial per word; a single camel-case
/// word splits on lower→upper boundaries (`WindowsTerminal` → `wt`).
/// Single plain words and short results (`My App` → `ma`) are kept
/// only when they are at least 2 initials — 1-letter acronyms would
/// collide with the single-char frecency ranking (SRCH-02).
pub fn acronym(title: &str) -> Option<String> {
    let words: Vec<&str> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let mut out = String::new();
    if words.len() > 1 {
        for word in &words {
            if let Some(first) = word.chars().next() {
                out.push(first.to_ascii_lowercase());
            }
        }
    } else if let Some(word) = words.first() {
        let chars: Vec<char> = word.chars().collect();
        for (i, &c) in chars.iter().enumerate() {
            if c.is_ascii_uppercase() && (i == 0 || chars[i - 1].is_ascii_lowercase()) {
                out.push(c.to_ascii_lowercase());
            }
        }
    }
    (out.len() >= 2).then_some(out)
}

/// Search tokens derived from an AUMID
/// (`Microsoft.WindowsTerminal_8wekyb3d8bbwe!App` →
/// `microsoft`, `windows`, `terminal`, `app`).
/// Pure separators and the publisher-hash suffix are dropped.
pub fn aumid_tokens(aumid: &str) -> Vec<String> {
    let mut seen = Vec::new();
    for token in aumid
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
    {
        let token = token.to_ascii_lowercase();
        if token.len() < 2 || seen.contains(&token) {
            continue;
        }
        // Publisher hash suffixes (8wekyb3d8bbwe) are not search terms.
        if token.len() >= 8 && token.chars().any(|c| c.is_ascii_digit()) {
            continue;
        }
        seen.push(token);
    }
    seen
}

/// The synonym table: entries answer to these extra names.
///
/// Matching happens on the normalized title/exe-stem/AUMID above,
/// so `winword` finds Microsoft Word and `wt` finds Windows
/// Terminal without either title containing the query.
pub fn synonyms_for(app: &App) -> Vec<String> {
    let title = app.title.to_ascii_lowercase();
    let stem = app.target.as_deref().and_then(exe_stem).unwrap_or_default();
    let aumid = app
        .aumid
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut out: Vec<String> = Vec::new();
    let mut push = |terms: &[&str]| {
        for term in terms {
            if !out.iter().any(|t| t == term) {
                out.push((*term).to_owned());
            }
        }
    };
    let is = |needles: &[&str]| {
        needles.iter().any(|n| {
            title.contains(n)
                || (!stem.is_empty() && stem == *n)
                || (!aumid.is_empty() && aumid.contains(n))
        })
    };
    if is(&["microsoft word", "winword"]) {
        push(&["word", "winword", "docs", "writer"]);
    }
    if is(&["windows terminal", "windowsterminal"]) || stem == "wt" {
        push(&["terminal", "cmd", "wt", "console", "powershell"]);
    }
    if is(&["file explorer", "explorer"]) {
        push(&["explorer", "files", "file explorer"]);
    }
    if is(&["calculator", "calc"]) {
        push(&["calc", "calculator"]);
    }
    if is(&["microsoft paint", "paint studio"]) || title == "paint" {
        push(&["paint"]);
    }
    if is(&["visual studio code", "vscode", "code"]) || stem == "vsc" {
        push(&["vs", "vsc", "code", "vscode", "editor"]);
    }
    if is(&["settings"]) || title == "settings" {
        push(&["settings"]);
    }
    if is(&["command prompt"]) || stem == "cmd" {
        push(&["cmd", "command prompt", "console", "terminal"]);
    }
    out
}

/// Every extra name an [`App`] answers to, deduplicated in order:
/// exe stem, acronym, AUMID tokens, synonym-table entries.
pub fn search_terms(app: &App) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |term: String| {
        if !term.is_empty() && !out.contains(&term) {
            out.push(term);
        }
    };
    if let Some(stem) = app.target.as_deref().and_then(exe_stem) {
        push(stem);
    }
    // Browser-profile entries (`Chrome — Work`): the browser and
    // profile name are the terms users type (`chrome`, `work`), so
    // every title word becomes an alias.
    if !app.launch_args.is_empty() {
        for word in app
            .title
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
        {
            push(word.to_ascii_lowercase());
        }
    }
    if let Some(acronym) = acronym(&app.title) {
        push(acronym);
    }
    if let Some(aumid) = &app.aumid {
        for token in aumid_tokens(aumid) {
            push(token);
        }
    }
    for term in synonyms_for(app) {
        push(term);
    }
    out
}

/// Build a [`zug_search::SearchItem`] for `app`, enriched with
/// [`search_terms`] plus the PE version-resource fields in `info`
/// (description/company become subtitle + keywords, so searching
/// `Microsoft Corporation` finds the app). Version fields are
/// identical to the plain [`App::search_item`] shape otherwise.
pub fn enriched_search_item(app: &App, info: &VersionInfo) -> zug_search::SearchItem {
    let mut item = app.search_item();
    item.aliases = search_terms(app);
    item.keywords = info
        .description
        .as_deref()
        .map(|d| vec![d.to_ascii_lowercase()])
        .unwrap_or_default();
    if let Some(company) = &info.company {
        item.keywords.push(company.to_ascii_lowercase());
    }
    item.subtitle = info
        .description
        .clone()
        .unwrap_or_else(|| item.subtitle.clone());
    item
}

/// Read `FileDescription` / `CompanyName` from the PE version
/// resource of `path`.
///
/// Dry-run/lab records a `GetFileVersionInfoW` intent through
/// [`zug_platform::skip_if_dry_run`] and returns `None`; a real run
/// on Windows calls the version API natively.
pub fn file_version_info(path: &std::path::Path) -> Option<VersionInfo> {
    if zug_platform::skip_if_dry_run("GetFileVersionInfoW", path.display().to_string()) {
        return None;
    }
    version_info_native(path)
}

#[cfg(not(windows))]
fn version_info_native(_path: &std::path::Path) -> Option<VersionInfo> {
    None
}

#[cfg(windows)]
fn version_info_native(path: &std::path::Path) -> Option<VersionInfo> {
    use std::ffi::OsStr;
    use windows::{
        core::HSTRING,
        Win32::Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
        },
    };
    unsafe fn query(block: *mut std::ffi::c_void, sub: &str, out: &mut Option<String>) -> bool {
        use windows::core::HSTRING;
        let sub_h = HSTRING::from(sub);
        let mut len = 0u32;
        let mut raw: *mut std::ffi::c_void = std::ptr::null_mut();
        if !VerQueryValueW(block, &sub_h, &mut raw, &mut len).as_bool() || raw.is_null() || len == 0
        {
            return false;
        }
        let mut buf = vec![0u16; len as usize];
        std::ptr::copy_nonoverlapping(raw.cast::<u16>(), buf.as_mut_ptr(), len as usize);
        let s = String::from_utf16_lossy(&buf);
        let s = s.trim_end_matches('\0').trim().to_owned();
        if s.is_empty() {
            false
        } else {
            *out = Some(s);
            true
        }
    }
    unsafe {
        let name = HSTRING::from(OsStr::new(path.as_os_str()));
        let size = GetFileVersionInfoSizeW(&name, None);
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        let ptr = block.as_mut_ptr().cast::<std::ffi::c_void>();
        if GetFileVersionInfoW(&name, None, size, ptr).is_err() {
            return None;
        }
        let mut description = None;
        let mut company = None;
        let _ = query(
            ptr,
            "\\StringFileInfo\\040904b0\\FileDescription",
            &mut description,
        );
        let _ = query(ptr, "\\StringFileInfo\\040904b0\\CompanyName", &mut company);
        if description.is_none() && company.is_none() {
            // Fall back to the translation-independent query shape.
            let _ = query(ptr, "\\StringFileInfo\\FileDescription", &mut description);
            let _ = query(ptr, "\\StringFileInfo\\CompanyName", &mut company);
        }
        (description.is_some() || company.is_some()).then_some(VersionInfo {
            description,
            company,
        })
    }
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

    #[test]
    fn exe_stem_reads_last_path_component() {
        assert_eq!(exe_stem(r"C:\Apps\CODE.exe").as_deref(), Some("code"));
        assert_eq!(exe_stem("C:/Apps/WinWord.EXE").as_deref(), Some("winword"));
        assert_eq!(exe_stem("").as_deref(), None);
        assert_eq!(exe_stem(r"C:\Apps\noext").as_deref(), None);
    }

    #[test]
    fn acronym_covers_words_and_camel_case() {
        assert_eq!(acronym("Visual Studio Code").as_deref(), Some("vsc"));
        assert_eq!(acronym("Windows Terminal").as_deref(), Some("wt"));
        assert_eq!(acronym("WindowsTerminal").as_deref(), Some("wt"));
        assert_eq!(acronym("Arc").as_deref(), None);
    }

    #[test]
    fn aumid_tokens_drop_separators_and_publisher_hash() {
        assert_eq!(
            aumid_tokens("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
            ["microsoft", "windowsterminal", "app"]
        );
    }

    #[test]
    fn synonym_table_answers_to_raycast_names() {
        let word = app("Microsoft Word", Some(r"C:\Office\WINWORD.EXE"), None);
        for term in ["word", "winword"] {
            assert!(search_terms(&word).contains(&term.to_owned()), "{term}");
        }
        let terminal = app("Windows Terminal", Some(r"C:\WT\wt.exe"), None);
        for term in ["terminal", "cmd", "wt"] {
            assert!(
                search_terms(&terminal).contains(&term.to_owned()),
                "{term} in {:?}",
                search_terms(&terminal)
            );
        }
        let explorer = app("File Explorer", Some(r"C:\Windows\explorer.exe"), None);
        for term in ["explorer", "files"] {
            assert!(search_terms(&explorer).contains(&term.to_owned()), "{term}");
        }
        let calc = app("Calculator", Some(r"C:\Windows\System32\calc.exe"), None);
        assert!(search_terms(&calc).contains(&"calc".to_owned()));
        let paint = app("Paint", Some(r"C:\Windows\PaintStudio.exe"), None);
        assert!(search_terms(&paint).contains(&"paint".to_owned()));
        let code = app("Visual Studio Code", Some(r"C:\VS\Code.exe"), None);
        for term in ["vs", "vsc", "code"] {
            assert!(search_terms(&code).contains(&term.to_owned()), "{term}");
        }
    }

    #[test]
    fn profile_title_words_become_search_terms() {
        let work = crate::profiles::app_for_profile(
            "Chrome",
            r"C:\Chrome\chrome.exe",
            "Profile 1",
            "Work",
        );
        let terms = search_terms(&work);
        for term in ["chrome", "work"] {
            assert!(terms.contains(&term.to_owned()), "{term} in {terms:?}");
        }
    }

    #[test]
    fn version_info_merges_into_search_item() {
        let word = app("WINWORD", Some(r"C:\Office\WINWORD.EXE"), None);
        let info = VersionInfo {
            description: Some("Microsoft Word".to_owned()),
            company: Some("Microsoft Corporation".to_owned()),
        };
        let item = enriched_search_item(&word, &info);
        assert!(item.keywords.contains(&"microsoft word".to_owned()));
        assert!(item.keywords.contains(&"microsoft corporation".to_owned()));
        assert_eq!(item.subtitle, "Microsoft Word");
        assert!(item.aliases.contains(&"word".to_owned()));
    }

    #[test]
    fn version_info_is_recorded_not_read_in_dry_run() {
        let _guard = crate::DRY_RUN_TEST_LOCK.lock().expect("env lock");
        let prior = std::env::var_os("ZUG_DRY_RUN");
        unsafe {
            std::env::set_var("ZUG_DRY_RUN", "1");
        }
        zug_platform::log().clear();
        let info = file_version_info(std::path::Path::new(r"C:\Office\WINWORD.EXE"));
        assert!(info.is_none(), "dry-run must not read version info");
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "GetFileVersionInfoW"));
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
