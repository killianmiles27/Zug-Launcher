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

use gpui::RenderImage;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use zug_apps::icons::{IconCache, ICON_BYTES};

static LAB_NAME: OnceLock<String> = OnceLock::new();

pub fn set_lab_name(name: &str) {
    let _ = LAB_NAME.set(name.to_owned());
}

struct Images {
    cache: IconCache,
    attempted: HashSet<String>,
    images: HashMap<String, Arc<RenderImage>>,
}

impl Default for Images {
    fn default() -> Self {
        Self {
            cache: IconCache::with_atlas(zug_apps::icons::atlas_path(
                LAB_NAME.get().map(String::as_str),
            )),
            attempted: HashSet::new(),
            images: HashMap::new(),
        }
    }
}

static IMAGES: OnceLock<Mutex<Images>> = OnceLock::new();

fn images_guard() -> std::sync::MutexGuard<'static, Images> {
    IMAGES
        .get_or_init(|| Mutex::new(Images::default()))
        .lock()
        .expect("icon cache")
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
        return (Some(image), false);
    }
    if images.attempted.insert(id.to_owned()) {
        let key = id.to_owned();
        let is_lab = zug_platform::dry_run_enabled();
        let key2 = key.clone();
        images
            .cache
            .request(key, move || extract_for_app(&key2, is_lab));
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
pub fn file_icon(path_or_ext: &str, is_dir: bool) -> Option<Arc<RenderImage>> {
    let key = zug_apps::icons::file_icon_cache_key(path_or_ext, is_dir);
    let is_lab = zug_platform::dry_run_enabled();
    let mut images = images_guard();
    if let Some(image) = cached_image(&mut images, &key) {
        return Some(image);
    }
    if is_lab {
        let stored = lab_file_placeholder(is_dir);
        if let Some(image) = image_from_stored(&stored) {
            images.images.insert(key, image.clone());
            return Some(image);
        }
        return None;
    }
    if images.attempted.insert(key.clone()) {
        let key2 = key.clone();
        let path_owned = path_or_ext.to_owned();
        let dir = is_dir;
        images.cache.request(key, move || {
            zug_apps::icons::extract_file_icon(&path_owned, dir)
        });
        let _ = key2;
    }
    None
}

/// Whether a file-icon request is still in flight (for repaint scheduling).
pub fn is_file_icon_pending(path_or_ext: &str, is_dir: bool) -> bool {
    let key = zug_apps::icons::file_icon_cache_key(path_or_ext, is_dir);
    is_pending(&key)
}
