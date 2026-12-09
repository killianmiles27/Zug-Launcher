//! Lazy bridge from app/file icon extraction to GPUI images.
//!
//! App icons come from [`zug_apps::icons::extract_shell`] (high-DPI
//! `IShellItemImageFactory` at 64x64, `SIIGBF_BIGGERSIZEOK|ICONONLY`,
//! with manifest fallback for Store apps). File/folder icons come from
//! [`zug_apps::icons::extract_file_icon`] (`SHGetFileInfoW` with
//! `SHGFI_ICON|SHGFI_LARGEICON|SHGFI_USEFILEATTRIBUTES`), cached per
//! extension so `Search Files` and Root File results show real Windows
//! folder / file-type glyphs. Both stay dry-run/lab safe: lab requests
//! return deterministic placeholders without touching the shell.
//!
//! **Launch arguments.** A catalog app id is the executable path (or AUMID)
//! followed by its CLI args — browser profiles look like
//! `C:\…\chrome.exe --profile-directory=Profile 5`, and the old extractor
//! handed that whole string to the shell, which failed and left the profile
//! as a permanent monogram. [`icon_target`] strips the args first, so every
//! Chrome/Edge/Brave/Arc profile extracts the browser's real icon.
//!
//! **Failures are not permanent.** A request that finishes without an icon is
//! retried a bounded number of times (`MAX_ICON_RETRIES`); only then does the
//! deterministic monogram stick. Empty or whitespace-only ids never poison the
//! cache at all.

use gpui::RenderImage;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use zug_apps::icons::{IconCache, ICON_BYTES};

/// How many times a finished-but-empty extraction is retried before the
/// deterministic monogram is accepted (~1 s of frames at 120 Hz).
const MAX_ICON_RETRIES: u8 = 2;

static LAB_NAME: OnceLock<String> = OnceLock::new();

pub fn set_lab_name(name: &str) {
    let _ = LAB_NAME.set(name.to_owned());
}

struct Images {
    cache: IconCache,
    /// Requests already sent (in flight, or finished without an icon).
    attempted: HashSet<String>,
    /// Retries left for a request that finished without an icon.
    retries: HashMap<String, u8>,
    images: HashMap<String, Arc<RenderImage>>,
}

impl Default for Images {
    fn default() -> Self {
        Self {
            cache: IconCache::with_atlas(zug_apps::icons::atlas_path(
                LAB_NAME.get().map(String::as_str),
            )),
            attempted: HashSet::new(),
            retries: HashMap::new(),
            images: HashMap::new(),
        }
    }
}

static IMAGES: OnceLock<Mutex<Images>> = OnceLock::new();

fn images_guard() -> std::sync::MutexGuard<'static, Images> {
    IMAGES
        .get_or_init(|| Mutex::new(Images::default()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn image_from_stored(stored: &[u8]) -> Option<Arc<RenderImage>> {
    let mut bytes = stored.to_vec();
    for px in bytes.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(64, 64, bytes)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

fn cached_image(images: &mut Images, id: &str) -> Option<Arc<RenderImage>> {
    images.cache.poll();
    if let Some(image) = images.images.get(id) {
        return Some(image.clone());
    }
    if let Some(icon) = images.cache.get(id).map(|a| a.to_vec()) {
        if let Some(image) = image_from_stored(&icon) {
            images.images.insert(id.to_owned(), image.clone());
            return Some(image);
        }
    }
    None
}

/// Whether a request that finished without an icon may be retried.
///
/// Keeps the monogram deterministic without pinning a failure forever:
/// `true` spends one retry and clears the attempted latch (so the caller sends
/// a fresh request), `false` means the budget is exhausted and the row keeps
/// its SVG/monogram fallback until the next process start.
fn take_retry(images: &mut Images, key: &str) -> bool {
    let left = images.retries.get(key).copied().unwrap_or(MAX_ICON_RETRIES);
    if left == 0 {
        return false;
    }
    images.retries.insert(key.to_owned(), left - 1);
    images.attempted.remove(key);
    true
}

/// The executable path / AUMID an icon extractor can open, with any CLI
/// launch arguments removed.
///
/// Catalog ids append launch args to the executable
/// (`C:\…\chrome.exe --profile-directory=Profile 5`); passing that whole
/// string to the shell namespace fails, which used to leave every browser
/// profile as a monogram forever. Handles the three shapes we see:
///
/// * `"C:\Program Files\…\chrome.exe" --profile-directory=Profile 5` → the
///   quoted path, up to the closing quote;
/// * `C:\Program Files\…\chrome.exe --profile-directory=Profile 5` → cut at
///   the first ` --` marker, so spaces *inside* the path survive;
/// * a plain path or AUMID (`Microsoft.WindowsCalculator_8wekyb3d8bbwe!App`)
///   → returned unchanged.
pub fn icon_target(id: &str) -> &str {
    let trimmed = id.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        return match rest.find('"') {
            Some(end) => &rest[..end],
            // Unterminated quote: keep everything after it (the extractor
            // will simply fail on a malformed path).
            None => rest,
        };
    }
    for marker in [" --", "\t--"] {
        if let Some(pos) = trimmed.find(marker) {
            return trimmed[..pos].trim_end();
        }
    }
    trimmed
}

fn extract_for_app(key: &str, is_lab: bool) -> Option<Vec<u8>> {
    if is_lab {
        let mut icon = vec![0; ICON_BYTES];
        for y in 0..64usize {
            for x in 0..64usize {
                let px = &mut icon[(y * 64 + x) * 4..][..4];
                let stroke = (y > 15 && y < 51 && (x.abs_diff(32) * 2).abs_diff(50 - y) < 3)
                    || (y > 36 && y < 40 && x > 22 && x < 42);
                px.copy_from_slice(if stroke {
                    &[245, 248, 255, 255]
                } else {
                    &[53, 103, 196, 255]
                });
            }
        }
        return Some(icon);
    }
    if key.starts_with("shell:AppsFolder") || key.contains("AppsFolder") {
        // UWP/MSIX shell namespace: the parsing name itself extracts.
        return zug_apps::icons::extract_shell(std::path::Path::new(key)).or_else(|| {
            if key.contains('!') {
                zug_apps::icons::extract_package(key)
            } else {
                None
            }
        });
    }
    if key.contains('!') {
        // Store/MSIX AUMID: manifest logo first, then shell namespace.
        return zug_apps::icons::extract_package(key).or_else(|| {
            let namespace = format!("shell:AppsFolder\\{key}");
            zug_apps::icons::extract_shell(std::path::Path::new(&namespace))
        });
    }
    if key.to_ascii_lowercase().ends_with(".lnk") {
        // A shortcut file: extract the resolved target's icon.
        let resolved = std::fs::read(key)
            .ok()
            .and_then(|b| zug_apps::lnk::parse_target(&b));
        if let Some(target) = resolved {
            if let Some(icon) = zug_apps::icons::extract_shell(std::path::Path::new(&target)) {
                return Some(icon);
            }
        }
    }
    zug_apps::icons::extract_shell(std::path::Path::new(key))
}

/// Returns an uploaded image if ready, and whether a request is still pending.
pub fn get(id: &str) -> (Option<Arc<RenderImage>>, bool) {
    let mut images = images_guard();
    if let Some(image) = cached_image(&mut images, id) {
        let _ = images.retries.remove(id);
        return (Some(image), false);
    }
    if images.cache.is_pending(id) {
        return (None, true);
    }
    // The request this id already made finished without an icon: retry a
    // bounded number of times (a just-installed app, a slow shell extract)
    // instead of pinning a monogram to the row forever.
    if images.attempted.contains(id) && !take_retry(&mut images, id) {
        return (None, false);
    }
    let target = icon_target(id);
    if target.is_empty() {
        // Nothing an extractor could open: never mark this id attempted, so a
        // later valid id (or a filled-in path) is not poisoned.
        return (None, false);
    }
    if images.attempted.insert(id.to_owned()) {
        let key = target.to_owned();
        let is_lab = zug_platform::dry_run_enabled();
        images
            .cache
            .request(id.to_owned(), move || extract_for_app(&key, is_lab));
    }
    (None, images.cache.is_pending(id))
}

/// Whether an icon request for `id` is still in flight.
pub fn is_pending(id: &str) -> bool {
    let mut images = images_guard();
    images.cache.poll();
    images.cache.is_pending(id)
}

fn lab_file_placeholder(is_dir: bool) -> Vec<u8> {
    let mut icon = vec![0u8; ICON_BYTES];
    for y in 0..64usize {
        for x in 0..64usize {
            let i = (y * 64 + x) * 4;
            let px = &mut icon[i..i + 4];
            if is_dir {
                // Windows folder yellow.
                let in_folder = ((10..54).contains(&x) && (18..48).contains(&y))
                    || ((10..30).contains(&x) && (12..18).contains(&y));
                if in_folder {
                    px.copy_from_slice(&[237, 195, 65, 255]);
                } else {
                    px.copy_from_slice(&[0, 0, 0, 0]);
                }
            } else {
                // White document.
                let in_doc = (12..52).contains(&x) && (10..54).contains(&y);
                if in_doc {
                    px.copy_from_slice(&[233, 238, 248, 255]);
                } else {
                    px.copy_from_slice(&[0, 0, 0, 0]);
                }
            }
        }
    }
    icon
}

/// Real Windows file/folder icon, cached per extension.
///
/// `path_or_ext` may be a full path (`C:\…\notes.txt`), a bare filename, or
/// an extension (`.txt` / `txt`). `is_dir` selects the folder glyph.
/// Uses `SHGetFileInfoW` under the hood; lab returns a deterministic
/// yellow-folder / white-doc placeholder synchronously.
///
/// Returns `None` while the extraction is still in flight (the caller keeps
/// painting the SVG fallback and asks for another frame), then the decoded
/// image once it lands. An empty path is not a request: it returns `None`
/// without touching the cache.
pub fn file_icon(path_or_ext: &str, is_dir: bool) -> Option<Arc<RenderImage>> {
    if path_or_ext.trim().is_empty() {
        return None;
    }
    let key = zug_apps::icons::file_icon_cache_key(path_or_ext, is_dir);
    let mut images = images_guard();
    if let Some(image) = cached_image(&mut images, &key) {
        let _ = images.retries.remove(&key);
        return Some(image);
    }
    if zug_platform::dry_run_enabled() {
        let stored = lab_file_placeholder(is_dir);
        let image = image_from_stored(&stored)?;
        images.images.insert(key, image.clone());
        return Some(image);
    }
    if images.cache.is_pending(&key) {
        return None;
    }
    if images.attempted.contains(&key) && !take_retry(&mut images, &key) {
        return None;
    }
    if images.attempted.insert(key.clone()) {
        let path_owned = path_or_ext.to_owned();
        images.cache.request(key, move || {
            zug_apps::icons::extract_file_icon(&path_owned, is_dir)
        });
    }
    None
}

/// Whether a file-icon request is still in flight (for repaint scheduling).
pub fn is_file_icon_pending(path_or_ext: &str, is_dir: bool) -> bool {
    let key = zug_apps::icons::file_icon_cache_key(path_or_ext, is_dir);
    is_pending(&key)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHROME: &str = r"C:\Program Files\Google\Chrome\Application\chrome.exe";

    #[test]
    fn launch_args_are_stripped_before_extraction() {
        // Browser profiles: the id carries ` --profile-directory=…`.
        assert_eq!(
            icon_target(&format!("{CHROME} --profile-directory=Profile 5")),
            CHROME
        );
        // A quoted path ends at the closing quote, args and their quotes go.
        assert_eq!(
            icon_target(&format!("\"{CHROME}\" --profile-directory=\"Profile 2\"")),
            CHROME
        );
        // A tab before the flag is stripped too.
        assert_eq!(
            icon_target(&format!("{CHROME}\t--app=https://example.test")),
            CHROME
        );
        // Plain executables, shell namespaces and AUMIDs are unchanged.
        for id in [
            r"C:\Windows\System32\notepad.exe",
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
            "",
            "   ",
        ] {
            let expected = id.trim();
            assert_eq!(icon_target(id), expected, "id {id:?}");
        }
        // An unterminated quote keeps the remainder so the extractor can
        // decide; a malformed id must not panic.
        assert_eq!(icon_target("\"unterminated"), "unterminated");
    }

    #[test]
    fn empty_ids_do_not_poison_the_cache() {
        for id in ["", "   "] {
            let (image, pending) = get(id);
            assert!(image.is_none(), "no icon for an empty id");
            assert!(!pending, "an empty id never starts a request");
            assert!(
                !images_guard().attempted.contains(id),
                "empty ids must not be latched as attempted"
            );
        }
        assert!(file_icon("", false).is_none());
        assert!(file_icon("   ", true).is_none());
    }

    #[test]
    fn lab_file_placeholders_are_decodable_and_kind_specific() {
        // `file_icon` serves these synchronously in lab/dry-run, before any
        // real extraction happens: they must decode to a 64x64 frame.
        let folder = lab_file_placeholder(true);
        let file = lab_file_placeholder(false);
        assert_eq!(folder.len(), ICON_BYTES);
        assert_eq!(file.len(), ICON_BYTES);
        assert_ne!(folder, file, "folders and files paint different glyphs");
        assert!(image_from_stored(&folder).is_some());
        assert!(image_from_stored(&file).is_some());
        // A short/garbled buffer is rejected instead of panicking.
        assert!(image_from_stored(&[0u8; 16]).is_none());
    }

    #[test]
    fn a_failed_extraction_is_retried_a_bounded_number_of_times() {
        let key = "file_icon:.probe-for-retry-tests";
        let mut images = images_guard();
        images.attempted.insert(key.to_owned());
        let _ = images.retries.remove(key);

        // Every failure re-opens exactly one retry until the budget is spent.
        let mut retries = 0;
        while take_retry(&mut images, key) {
            retries += 1;
            assert!(!images.attempted.contains(key), "a retry clears the latch");
            // Simulate the retried request finishing without an icon again.
            images.attempted.insert(key.to_owned());
            assert!(
                retries <= usize::from(MAX_ICON_RETRIES) + 1,
                "no retry loop"
            );
        }
        assert_eq!(retries, usize::from(MAX_ICON_RETRIES));
        assert!(!take_retry(&mut images, key), "the budget stays exhausted");

        let _ = images.retries.remove(key);
        images.attempted.remove(key);
    }
}
