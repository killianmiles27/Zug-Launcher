//! In-memory 64 px RGBA cache, suitable for polling from the UI.
use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const ICON_BYTES: usize = 64 * 64 * 4;

/// How long a failed extraction is remembered before a retry is queued.
///
/// `get` / `file_icon` are called from every repaint. Without this, a row
/// whose icon extraction returns `None` (a path the shell cannot resolve, a
/// deleted file, an extension with no handler) re-queued an extraction on
/// every frame, keeping the worker busy forever for a glyph that will never
/// arrive. Five minutes is long enough to stop the churn and short enough
/// that a just-installed app is picked up without a restart.
pub const FAILED_ICON_TTL: Duration = Duration::from_secs(300);

pub type Icon = Arc<[u8]>;
type Extract = Box<dyn FnOnce() -> Option<Vec<u8>> + Send>;
type ResultMessage = (String, Option<Vec<u8>>);

/// What the cache knows about one key.
#[derive(Debug)]
enum Entry {
    /// Extraction is queued on (or running in) the worker thread.
    Pending,
    /// Decoded 64 px RGBA image.
    Ready(Icon),
    /// Extraction returned nothing, at this instant. Remembered for
    /// [`FAILED_ICON_TTL`] so repaints cannot re-queue it.
    Failed(Instant),
}

impl Entry {
    /// When this key last failed to extract, if it did.
    fn failed_at(&self) -> Option<Instant> {
        match self {
            Self::Failed(at) => Some(*at),
            Self::Pending | Self::Ready(_) => None,
        }
    }
}

/// Whether a failure recorded at `failed_at` still suppresses a retry at
/// `now`.
fn failure_is_fresh(failed_at: Instant, now: Instant) -> bool {
    now.saturating_duration_since(failed_at) < FAILED_ICON_TTL
}

/// One worker processes extraction requests without blocking the UI.
/// Completed icons are incorporated by `poll`; failures are remembered for
/// [`FAILED_ICON_TTL`] and then retried.
pub struct IconCache {
    icons: HashMap<String, Entry>,
    requests: Sender<(String, Extract)>,
    results: Receiver<ResultMessage>,
}

impl Default for IconCache {
    fn default() -> Self {
        let lab = std::env::var("ZUG_LAB").ok();
        let lab = lab
            .as_deref()
            .or_else(|| zug_platform::lab_mode().then_some("default"));
        Self::with_atlas(atlas_path(lab))
    }
}

impl IconCache {
    pub fn with_atlas(path: Option<std::path::PathBuf>) -> Self {
        let (requests, work) = mpsc::channel::<(String, Extract)>();
        let (completed, results) = mpsc::channel();
        std::thread::spawn(move || {
            let mut atlas = path.and_then(|path| DiskAtlas::open(path).ok());
            while let Ok((key, extract)) = work.recv() {
                let icon = atlas
                    .as_ref()
                    .and_then(|a| a.get(&key).map(|v| v.to_vec()))
                    .or_else(extract);
                if let (Some(atlas), Some(icon)) = (&mut atlas, &icon) {
                    if atlas.get(&key).is_none() && icon.len() == ICON_BYTES {
                        let _ = atlas.insert(&key, icon);
                    }
                }
                if completed.send((key, icon)).is_err() {
                    break;
                }
            }
        });
        Self {
            icons: HashMap::new(),
            requests,
            results,
        }
    }
}

impl IconCache {
    pub fn is_pending(&self, key: &str) -> bool {
        matches!(self.icons.get(key), Some(Entry::Pending))
    }

    pub fn get(&self, key: &str) -> Option<&Icon> {
        match self.icons.get(key) {
            Some(Entry::Ready(icon)) => Some(icon),
            _ => None,
        }
    }

    /// Whether `key` failed recently enough that a retry is suppressed.
    pub fn failed_recently(&self, key: &str) -> bool {
        self.failed_recently_at(key, Instant::now())
    }

    fn failed_recently_at(&self, key: &str, now: Instant) -> bool {
        self.icons
            .get(key)
            .and_then(Entry::failed_at)
            .is_some_and(|at| failure_is_fresh(at, now))
    }

    pub fn request<F>(&mut self, key: String, extract: F)
    where
        F: FnOnce() -> Option<Vec<u8>> + Send + 'static,
    {
        self.request_at(key, extract, Instant::now());
    }

    /// [`Self::request`] with the clock injected, so the negative-cache
    /// window can be tested without sleeping for five minutes.
    fn request_at<F>(&mut self, key: String, extract: F, now: Instant)
    where
        F: FnOnce() -> Option<Vec<u8>> + Send + 'static,
    {
        match self.icons.get(&key) {
            // In flight or decoded: nothing to do.
            Some(Entry::Pending | Entry::Ready(_)) => return,
            // Failed recently: a retry would only burn the worker again.
            Some(Entry::Failed(at)) if failure_is_fresh(*at, now) => return,
            Some(Entry::Failed(_)) | None => {}
        }
        if self.requests.send((key.clone(), Box::new(extract))).is_ok() {
            self.icons.insert(key, Entry::Pending);
        }
    }

    pub fn poll(&mut self) {
        while let Ok((key, icon)) = self.results.try_recv() {
            match icon.filter(|bytes| bytes.len() == ICON_BYTES) {
                Some(bytes) => {
                    self.icons.insert(key, Entry::Ready(Arc::from(bytes)));
                }
                // Remember the failure instead of forgetting the key: the
                // next repaint asks again, and must not reach the worker.
                None => {
                    self.icons.insert(key, Entry::Failed(Instant::now()));
                }
            }
        }
    }
}

/// Return the atlas location. Lab names must be a single safe path component.
pub fn atlas_path(lab: Option<&str>) -> Option<std::path::PathBuf> {
    let root = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    match lab {
        Some(name)
            if !name.is_empty()
                && name != "."
                && name != ".."
                && !name.contains(['/', '\\', ':']) =>
        {
            Some(root.join("ZugLab").join(name).join("icons.atlas"))
        }
        Some(_) => None,
        None => Some(root.join("Zug").join("icons.atlas")),
    }
}

/// Decode a package's manifest logo. The caller supplies the installation root.
pub fn manifest_logo(root: &std::path::Path, manifest: &str) -> Option<Vec<u8>> {
    let attr = ["Square44x44Logo=", "Square150x150Logo=", "Logo="]
        .into_iter()
        .find_map(|key| {
            let rest = manifest.split_once(key)?.1.trim_start();
            let quote = rest.chars().next()?;
            if quote != '\'' && quote != '"' {
                return None;
            }
            rest[1..].split_once(quote).map(|x| x.0.to_owned())
        })?;
    let relative = std::path::PathBuf::from(attr.replace('\\', "/"));
    if relative
        .components()
        .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return None;
    }
    let image = image::open(root.join(relative))
        .ok()?
        .resize_exact(64, 64, image::imageops::FilterType::Lanczos3)
        .to_rgba8();
    Some(image.into_raw())
}

/// Cache key for a file-type icon (cached per extension / folder).
///
/// `path_or_ext` may be a full path, a bare filename, or a bare extension
/// (`.txt`, `txt`, `.rs`). The key is `file_icon:.txt` / `file_icon:__folder__`
/// so every file with the same extension shares one 64 px extraction.
pub fn file_icon_cache_key(path_or_ext: &str, is_dir: bool) -> String {
    if is_dir {
        return "file_icon:__folder__".to_owned();
    }
    let stem = path_or_ext
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(path_or_ext);
    let ext = if let Some((_, e)) = stem.rsplit_once('.') {
        e.to_ascii_lowercase()
    } else if !stem.is_empty()
        && !path_or_ext.contains(['\\', '/'])
        && stem.chars().all(|c| c.is_ascii_alphanumeric())
    {
        stem.to_ascii_lowercase()
    } else {
        String::new()
    };
    if ext.is_empty() {
        "file_icon:__file__".to_owned()
    } else {
        format!("file_icon:.{ext}")
    }
}

/// Extract a real Windows file/folder icon via `SHGetFileInfoW`
/// (`SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES`).
///
/// `path_or_ext` is treated as a logical filename (extension determines the
/// icon) when `USEFILEATTRIBUTES` is set, so `"file.txt"`, `".txt"` and a
/// full `C:\\…\\notes.txt` all resolve to the same `.txt` icon. Lab/dry-run
/// returns `None` without touching the OS.
pub fn extract_file_icon(path_or_ext: &str, is_dir: bool) -> Option<Vec<u8>> {
    if zug_platform::skip_if_dry_run(
        "SHGetFileInfoW",
        if is_dir {
            "<folder>".to_owned()
        } else {
            path_or_ext.to_owned()
        },
    ) {
        return None;
    }
    extract_file_icon_native(path_or_ext, is_dir)
}

fn display_name_for_file(path_or_ext: &str, is_dir: bool) -> String {
    if is_dir {
        return "folder".to_owned();
    }
    let name = path_or_ext
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(path_or_ext);
    if name.is_empty() {
        return "file".to_owned();
    }
    if name.contains('.') {
        return name.to_owned();
    }
    if path_or_ext.starts_with('.') {
        return format!("file{name}");
    }
    if !path_or_ext.contains(['\\', '/']) && name.chars().all(|c| c.is_ascii_alphanumeric()) {
        return format!("file.{name}");
    }
    name.to_owned()
}

#[cfg(not(windows))]
fn extract_file_icon_native(_path_or_ext: &str, _is_dir: bool) -> Option<Vec<u8>> {
    None
}

#[cfg(windows)]
fn extract_file_icon_native(path_or_ext: &str, is_dir: bool) -> Option<Vec<u8>> {
    use windows::{
        core::HSTRING,
        Win32::{
            Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL},
            UI::Shell::{
                SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES,
            },
        },
    };
    unsafe {
        let display = display_name_for_file(path_or_ext, is_dir);
        let attr = if is_dir {
            FILE_ATTRIBUTE_DIRECTORY
        } else {
            FILE_ATTRIBUTE_NORMAL
        };
        let flags = SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES;
        let mut psfi = SHFILEINFOW::default();
        let sz = std::mem::size_of::<SHFILEINFOW>() as u32;
        let ret = SHGetFileInfoW(
            &HSTRING::from(display),
            attr,
            Some(&mut psfi as *mut SHFILEINFOW),
            sz,
            flags,
        );
        if ret == 0 || psfi.hIcon.is_invalid() {
            return None;
        }
        let hicon = psfi.hIcon;
        let bytes = hicon_to_bytes(hicon);
        let _ = windows::Win32::UI::WindowsAndMessaging::DestroyIcon(hicon);
        bytes
    }
}

#[cfg(windows)]
fn hicon_to_bytes(hicon: windows::Win32::UI::WindowsAndMessaging::HICON) -> Option<Vec<u8>> {
    use windows::Win32::{
        Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
        },
        UI::WindowsAndMessaging::{DrawIconEx, DI_NORMAL},
    };
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 64,
                biHeight: -64,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return None;
        };
        if bmp.is_invalid() || bits.is_null() {
            let _ = DeleteObject(HGDIOBJ(bmp.0));
            let _ = DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, HGDIOBJ(bmp.0));
        // Zero-initialised DIB is transparent; DrawIconEx scales the
        // 32 px icon up to 64 px and blends over it.
        if DrawIconEx(dc, 0, 0, hicon, 64, 64, 0, None, DI_NORMAL).is_err() {
            let _ = SelectObject(dc, old);
            let _ = DeleteObject(HGDIOBJ(bmp.0));
            let _ = DeleteDC(dc);
            return None;
        }
        let slice = std::slice::from_raw_parts(bits.cast::<u8>(), ICON_BYTES);
        let mut out = slice.to_vec();
        for px in out.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        let _ = SelectObject(dc, old);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(dc);
        Some(out)
    }
}

/// Extract a shell icon, with all native access suppressed during lab/dry-run.
///
/// Uses `IShellItemImageFactory` at 64x64 with
/// `SIIGBF_BIGGERSIZEOK | SIIGBF_ICONONLY` (crisp high-DPI Store/MSIX/Win32
/// icons), falling back to `SHGetFileInfoW` when the shell factory fails
/// (e.g. missing `.ico`).
pub fn extract_shell(path: &std::path::Path) -> Option<Vec<u8>> {
    if zug_platform::skip_if_dry_run(
        "IShellItemImageFactory::GetImage",
        path.display().to_string(),
    ) {
        return None;
    }
    extract_native(path)
}
#[cfg(not(windows))]
fn extract_native(_: &std::path::Path) -> Option<Vec<u8>> {
    None
}
#[cfg(windows)]
fn extract_native(path: &std::path::Path) -> Option<Vec<u8>> {
    use windows::{
        core::HSTRING,
        Win32::{
            Foundation::SIZE,
            Graphics::Gdi::{
                CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, BITMAPINFO,
                BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
            },
            System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
            UI::Shell::{
                IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK,
                SIIGBF_ICONONLY,
            },
        },
    };
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = (|| {
            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).ok()?;
            let bitmap = match factory.GetImage(
                SIZE { cx: 64, cy: 64 },
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
            ) {
                Ok(b) => b,
                Err(_) => return extract_file_icon_native(&path.to_string_lossy(), false),
            };
            let dc = CreateCompatibleDC(None);
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: 64,
                    biHeight: -64,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut pixels = vec![0u8; ICON_BYTES];
            let rows = GetDIBits(
                dc,
                bitmap,
                0,
                64,
                Some(pixels.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            );
            let _ = DeleteDC(dc);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            if rows != 64 {
                return extract_file_icon_native(&path.to_string_lossy(), false);
            }
            for px in pixels.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
            }
            Some(pixels)
        })();
        if initialized {
            CoUninitialize();
        }
        result
    }
}

/// Binary atlas with a hash index; incomplete trailing records are ignored.
/// Construct on the extraction worker, then share its results with the UI.
pub struct DiskAtlas {
    path: std::path::PathBuf,
    entries: HashMap<String, Icon>,
}
impl DiskAtlas {
    pub fn open(path: std::path::PathBuf) -> std::io::Result<Self> {
        use std::io::Read;
        let mut entries = HashMap::new();
        if path.exists() {
            let mut file = std::fs::File::open(&path)?;
            loop {
                let mut length = [0u8; 4];
                if file.read_exact(&mut length).is_err() {
                    break;
                }
                let n = u32::from_le_bytes(length) as usize;
                if n == 0 || n > 32768 {
                    break;
                }
                let mut key = vec![0; n];
                let mut icon = vec![0; ICON_BYTES];
                if file.read_exact(&mut key).is_err() || file.read_exact(&mut icon).is_err() {
                    break;
                }
                if let Ok(key) = String::from_utf8(key) {
                    entries.insert(key, Arc::from(icon));
                }
            }
        }
        Ok(Self { path, entries })
    }
    pub fn get(&self, key: &str) -> Option<&Icon> {
        self.entries.get(key)
    }
    pub fn insert(&mut self, key: &str, icon: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        if key.is_empty() || key.len() > 32768 || icon.len() != ICON_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid icon record",
            ));
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        file.write_all(&(key.len() as u32).to_le_bytes())?;
        file.write_all(key.as_bytes())?;
        file.write_all(icon)?;
        self.entries.insert(key.to_owned(), Arc::from(icon));
        Ok(())
    }
}

/// Resolve a Store app's package family to its manifest logo.
pub fn extract_package(aumid: &str) -> Option<Vec<u8>> {
    if zug_platform::skip_if_dry_run("AppxManifest logo", aumid) {
        return None;
    }
    let family = aumid.split_once('!')?.0;
    let (_, root) = crate::windows_enum::packages()
        .into_iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(family))?;
    let manifest = std::fs::read_to_string(root.join("AppxManifest.xml")).ok()?;
    manifest_logo(&root, &manifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Polls the cache until the worker answers for `key`.
    fn wait_done(cache: &mut IconCache, key: &str) {
        for _ in 0..400 {
            cache.poll();
            if !cache.is_pending(key) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("icon extraction for {key:?} never finished");
    }

    #[test]
    fn failed_extraction_is_negatively_cached_until_its_ttl_expires() {
        let mut cache = IconCache::with_atlas(None);
        // A key whose extraction fails is remembered, not forgotten.
        cache.request("missing".to_owned(), || None);
        wait_done(&mut cache, "missing");
        assert!(cache.get("missing").is_none());
        assert!(!cache.is_pending("missing"));
        assert!(cache.failed_recently("missing"));

        // The repaint path asks again: no second extraction may be queued.
        let attempted = Arc::new(AtomicUsize::new(0));
        let hits = Arc::clone(&attempted);
        cache.request("missing".to_owned(), move || {
            hits.fetch_add(1, Ordering::Relaxed);
            None
        });
        assert!(
            !cache.is_pending("missing"),
            "negative cache must queue nothing"
        );
        assert_eq!(attempted.load(Ordering::Relaxed), 0);

        // Control: an unseen key is dispatched immediately, so the assertion
        // above is about the failed key, not a dead channel.
        let fresh = Arc::new(AtomicUsize::new(0));
        let hits = Arc::clone(&fresh);
        cache.request("fresh".to_owned(), move || {
            hits.fetch_add(1, Ordering::Relaxed);
            None
        });
        assert!(cache.is_pending("fresh"));
        wait_done(&mut cache, "fresh");
        assert_eq!(fresh.load(Ordering::Relaxed), 1);
        assert!(cache.failed_recently("fresh"));

        // A decoded icon is cached as before.
        cache.request("ok".to_owned(), || Some(vec![7u8; ICON_BYTES]));
        wait_done(&mut cache, "ok");
        assert_eq!(cache.get("ok").map(|icon| icon.len()), Some(ICON_BYTES));
        assert!(!cache.failed_recently("ok"));
    }

    #[test]
    fn failed_icon_negative_cache_expires_after_five_minutes() {
        let mut cache = IconCache::with_atlas(None);
        cache.request("missing".to_owned(), || None);
        wait_done(&mut cache, "missing");
        let failed_at = cache
            .icons
            .get("missing")
            .and_then(Entry::failed_at)
            .expect("failure is remembered with its instant");
        let now = Instant::now();
        assert!(cache.failed_recently_at("missing", now + Duration::from_secs(299)));
        assert!(!cache.failed_recently_at("missing", now + Duration::from_secs(300)));
        assert!(failure_is_fresh(failed_at, failed_at));
        assert!(!failure_is_fresh(
            failed_at,
            failed_at + Duration::from_secs(3600)
        ));
        // Once the window has passed the key may be dispatched again.
        cache.request_at("missing".to_owned(), || None, now + FAILED_ICON_TTL);
        assert!(cache.is_pending("missing"));
    }

    #[test]
    fn atlas_round_trip_and_truncated_tail() {
        let path = std::env::temp_dir().join(format!("zug-atlas-test-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let bytes = vec![42; ICON_BYTES];
        let mut atlas = DiskAtlas::open(path.clone()).unwrap();
        atlas.insert("editor", &bytes).unwrap();
        drop(atlas);
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(&[1, 2])
            .unwrap();
        let loaded = DiskAtlas::open(path.clone()).unwrap();
        assert_eq!(loaded.get("editor").unwrap().as_ref(), bytes.as_slice());
        let _ = std::fs::remove_file(path);
    }
    #[test]
    fn atlas_rejects_invalid_records() {
        let mut atlas = DiskAtlas::open(std::env::temp_dir().join("zug-invalid-atlas")).unwrap();
        assert!(atlas.insert("x", &[1, 2, 3]).is_err());
    }
}
