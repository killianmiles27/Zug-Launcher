//! In-memory 64 px RGBA cache, suitable for polling from the UI.
use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

pub const ICON_BYTES: usize = 64 * 64 * 4;
pub type Icon = Arc<[u8]>;
type Extract = Box<dyn FnOnce() -> Option<Vec<u8>> + Send>;
type ResultMessage = (String, Option<Vec<u8>>);

/// One worker processes extraction requests without blocking the UI.
/// Completed icons are incorporated by `poll`; failures can be retried.
pub struct IconCache {
    icons: HashMap<String, Option<Icon>>,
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
        matches!(self.icons.get(key), Some(None))
    }

    pub fn get(&self, key: &str) -> Option<&Icon> {
        self.icons.get(key).and_then(Option::as_ref)
    }

    pub fn request<F>(&mut self, key: String, extract: F)
    where
        F: FnOnce() -> Option<Vec<u8>> + Send + 'static,
    {
        if self.icons.contains_key(&key) {
            return;
        }
        if self.requests.send((key.clone(), Box::new(extract))).is_ok() {
            self.icons.insert(key, None);
        }
    }

    pub fn poll(&mut self) {
        while let Ok((key, icon)) = self.results.try_recv() {
            match icon.filter(|bytes| bytes.len() == ICON_BYTES) {
                Some(bytes) => {
                    self.icons.insert(key, Some(Arc::from(bytes)));
                }
                None => {
                    self.icons.remove(&key);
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

/// Extract a shell icon, with all native access suppressed during lab/dry-run.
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
            UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY},
        },
    };
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = (|| {
            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).ok()?;
            let bitmap = factory
                .GetImage(SIZE { cx: 64, cy: 64 }, SIIGBF_ICONONLY)
                .ok()?;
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
                return None;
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
