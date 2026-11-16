//! Lazy bridge from app icon extraction to GPUI images.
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
/// Returns an uploaded image if ready, and whether a request is still pending.
pub fn get(id: &str) -> (Option<Arc<RenderImage>>, bool) {
    static IMAGES: OnceLock<Mutex<Images>> = OnceLock::new();
    let mut images = IMAGES
        .get_or_init(|| Mutex::new(Images::default()))
        .lock()
        .expect("icon cache");
    images.cache.poll();
    if let Some(image) = images.images.get(id) {
        return (Some(image.clone()), false);
    }
    if let Some(icon) = images.cache.get(id) {
        let mut bytes = icon.to_vec();
        for px in bytes.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        if let Some(buffer) = image::RgbaImage::from_raw(64, 64, bytes) {
            let image = Arc::new(RenderImage::new([image::Frame::new(buffer)]));
            images.images.insert(id.to_owned(), image.clone());
            return (Some(image), false);
        }
    }
    if images.attempted.insert(id.to_owned()) {
        let key = id.to_owned();
        let is_lab = zug_platform::dry_run_enabled();
        images.cache.request(key.clone(), move || {
            if is_lab {
                let mut icon = vec![0; ICON_BYTES];
                for y in 0..64usize {
                    for x in 0..64usize {
                        let px = &mut icon[(y * 64 + x) * 4..][..4];
                        let stroke =
                            (y > 15 && y < 51 && (x.abs_diff(32) * 2).abs_diff(50 - y) < 3)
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
            if key.contains('!') {
                zug_apps::icons::extract_package(&key)
            } else {
                zug_apps::icons::extract_shell(std::path::Path::new(&key))
            }
        });
    }
    (None, images.cache.is_pending(id))
}
