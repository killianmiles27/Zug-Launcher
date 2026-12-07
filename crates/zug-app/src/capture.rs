//! Lab-only capture of GPUI's D3D11 swapchain before Present.
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use zug_lab::capture::{self, ShotParams, ShotResult};
use zug_lab::{LabAppState, LabInstance};

/// Ties a capture to the lab state it is supposed to show.
///
/// [`LabAppState::version`] advances on every mutation (`type`, `key`,
/// `action`, `open`, `close`). [`Freshness::sync`] bumps the capture
/// generation whenever the version it last saw moved, and returns the
/// generation a shot taken *after* that call must reach. The lab watcher
/// calls it immediately before `window.refresh()`, so the frame that the
/// refresh presents is tagged with (at least) the generation the shot is
/// waiting for — `shot` refuses to answer with an older frame instead of
/// returning the previous state's pixels with `ok: true`.
#[derive(Debug)]
pub struct Freshness {
    state: Arc<LabAppState>,
    synced: AtomicU64,
}

impl Freshness {
    /// Freshness tracker for `state` (the same `Arc` the pipe mutates).
    pub fn new(state: Arc<LabAppState>) -> Self {
        let synced = AtomicU64::new(state.version());
        Self { state, synced }
    }

    /// Marks the current state version dirty when it moved, and returns the
    /// capture generation a new shot must reach.
    pub fn sync(&self) -> u64 {
        let version = self.state.version();
        if self.synced.swap(version, Ordering::AcqRel) != version {
            mark_dirty();
        }
        generation()
    }
}

/// Install before GPUI starts rendering, only for a lab instance.
pub fn install_hook(instance: &Arc<LabInstance>, freshness: Arc<Freshness>) {
    #[cfg(windows)]
    if let Err(error) = windows_capture::install() {
        instance.log().error("capture_hook", &[("error", error)]);
    }
    #[cfg(not(windows))]
    let _ = instance;
    let instance = instance.clone();
    capture::install_capture_hook(Arc::new(move |params| {
        // Never answer a shot with a frame older than the state it should
        // show: `sync` bumps the generation the present hook tags frames with.
        let required = freshness.sync();
        let result = shot(params, required)?;
        instance.log().info(
            "shot",
            &[
                ("source", result.source.clone()),
                ("path", result.path.clone()),
                ("generation", required.to_string()),
            ],
        );
        Ok(result)
    }));
}

/// Mark the lab view as needing a newly presented frame.
pub fn mark_dirty() {
    #[cfg(windows)]
    windows_capture::mark_dirty();
}

/// The generation the present hook tags captured frames with.
pub fn generation() -> u64 {
    #[cfg(windows)]
    {
        windows_capture::generation()
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// Record the lab window before its first frame.
pub fn set_window_handle(hwnd: isize) {
    capture::set_window_handle(hwnd);
}

#[cfg(not(windows))]
fn shot(_: &ShotParams, _: u64) -> Result<ShotResult, String> {
    Err("window capture is only available on Windows".into())
}

#[cfg(windows)]
fn shot(params: &ShotParams, required_generation: u64) -> Result<ShotResult, String> {
    windows_capture::shot(params, required_generation)
}

#[cfg(windows)]
mod windows_capture {
    use super::*;
    use image::{imageops::FilterType, RgbaImage};
    use std::{
        cell::RefCell,
        ffi::c_void,
        mem,
        sync::{
            atomic::{AtomicPtr, AtomicU64, Ordering},
            Condvar, Mutex, OnceLock,
        },
    };
    use windows::{
        core::{Interface, HRESULT},
        Win32::{
            Foundation::HMODULE,
            Graphics::{
                Direct3D::D3D_DRIVER_TYPE_HARDWARE,
                Direct3D11::*,
                Dxgi::{Common::*, *},
            },
            System::Memory::{VirtualProtect, PAGE_PROTECTION_FLAGS, PAGE_READWRITE},
        },
    };

    type Present = unsafe extern "system" fn(*mut c_void, u32, u32) -> HRESULT;
    static ORIGINAL: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    static TARGET_CHAIN: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    static DIRTY_GEN: AtomicU64 = AtomicU64::new(1);
    #[derive(Default)]
    struct Frame {
        image: Option<RgbaImage>,
        generation: u64,
    }
    static FRAME: OnceLock<(Mutex<Frame>, Condvar)> = OnceLock::new();

    /// One reusable CPU-readable staging texture: same device and size as
    /// the swapchain buffer it copies, so a steady-size window allocates
    /// nothing per frame. Thread-local because the COM interface is not
    /// `Send`; the readback always runs on the presenting thread.
    struct Staging {
        device: *mut c_void,
        width: u32,
        height: u32,
        texture: ID3D11Texture2D,
    }

    impl Staging {
        fn matches(&self, device: *mut c_void, width: u32, height: u32) -> bool {
            self.device == device && self.width == width && self.height == height
        }
    }

    thread_local! {
        static STAGING: RefCell<Option<Staging>> = const { RefCell::new(None) };
    }

    fn frame() -> &'static (Mutex<Frame>, Condvar) {
        FRAME.get_or_init(|| (Mutex::new(Frame::default()), Condvar::new()))
    }

    pub fn mark_dirty() {
        DIRTY_GEN.fetch_add(1, Ordering::AcqRel);
    }

    /// Reads the generation the hook is currently tagging frames with.
    pub fn generation() -> u64 {
        DIRTY_GEN.load(Ordering::Acquire)
    }

    pub fn install() -> Result<(), String> {
        static INSTALL: OnceLock<Result<(), String>> = OnceLock::new();
        INSTALL.get_or_init(install_once).clone()
    }

    fn install_once() -> Result<(), String> {
        // A composition swapchain matches GPUI's transparent window backend.
        // Its shared DXGI vtable remains loaded for the process lifetime.
        unsafe {
            let mut device = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
            .map_err(|e| e.to_string())?;
            let device = device.ok_or("D3D11 returned no device")?;
            let factory: IDXGIFactory2 =
                CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(|e| e.to_string())?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: 1,
                Height: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let chain = factory
                .CreateSwapChainForComposition(&device, &desc, None)
                .map_err(|e| e.to_string())?;
            let vtable = *(chain.as_raw() as *const *mut *mut c_void);
            let slot = vtable.add(8);
            let mut old = PAGE_PROTECTION_FLAGS(0);
            VirtualProtect(
                slot.cast(),
                mem::size_of::<*mut c_void>(),
                PAGE_READWRITE,
                &mut old,
            )
            .map_err(|e| e.to_string())?;
            let original = *slot;
            ORIGINAL.store(original, Ordering::Release);
            *slot = present as *mut c_void;
            let mut ignored = PAGE_PROTECTION_FLAGS(0);
            if let Err(error) = VirtualProtect(
                slot.cast(),
                mem::size_of::<*mut c_void>(),
                old,
                &mut ignored,
            ) {
                // The page is still writable if restoring protection failed.
                *slot = original;
                return Err(error.to_string());
            }
            // Keep the vtable's owning DXGI objects alive as long as the hook.
            mem::forget((device, factory, chain));
            Ok(())
        }
    }

    unsafe extern "system" fn present(this: *mut c_void, sync: u32, flags: u32) -> HRESULT {
        // No panic may cross the COM ABI; failure to capture must never prevent Present.
        let _ = std::panic::catch_unwind(|| {
            if capture::window_handle().is_some() {
                if let Some(chain) = unsafe { IDXGISwapChain::from_raw_borrowed(&this) } {
                    let generation = DIRTY_GEN.load(Ordering::Acquire);
                    if let Ok(image) = unsafe { readback(chain, this) } {
                        if let Ok(mut cached) = frame().0.lock() {
                            cached.image = Some(image);
                            cached.generation = generation;
                            frame().1.notify_all();
                        }
                    }
                }
            }
        });
        let original: Present = unsafe { mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
        unsafe { original(this, sync, flags) }
    }

    /// The staging texture for `desc`, reused while the device and the
    /// buffer size stay the same (a resize creates a new one).
    unsafe fn staging_texture(
        device: &ID3D11Device,
        desc: &D3D11_TEXTURE2D_DESC,
    ) -> Result<ID3D11Texture2D, String> {
        let device_ptr = device.as_raw();
        STAGING.with(|slot| {
            let mut slot = slot.borrow_mut();
            if let Some(staging) = slot.as_ref() {
                if staging.matches(device_ptr, desc.Width, desc.Height) {
                    return Ok(staging.texture.clone());
                }
            }
            let mut created = None;
            device
                .CreateTexture2D(desc, None, Some(&mut created))
                .map_err(|e| e.to_string())?;
            let texture = created.ok_or("no staging texture")?;
            *slot = Some(Staging {
                device: device_ptr,
                width: desc.Width,
                height: desc.Height,
                texture: texture.clone(),
            });
            Ok(texture)
        })
    }

    unsafe fn readback(chain: &IDXGISwapChain, identity: *mut c_void) -> Result<RgbaImage, String> {
        unsafe {
            let texture: ID3D11Texture2D = chain.GetBuffer(0).map_err(|e| e.to_string())?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            if desc.Width <= 1 || desc.Height <= 1 || desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
                return Err("not a lab frame".into());
            }
            let target = TARGET_CHAIN.load(Ordering::Acquire);
            if target.is_null() {
                let composition: IDXGISwapChain1 = chain.cast().map_err(|e| e.to_string())?;
                let swap_desc = composition.GetDesc1().map_err(|e| e.to_string())?;
                if swap_desc.AlphaMode != DXGI_ALPHA_MODE_PREMULTIPLIED {
                    return Err("not a composition swapchain".into());
                }
                if TARGET_CHAIN
                    .compare_exchange(
                        std::ptr::null_mut(),
                        identity,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .is_ok()
                {
                    // Hold a COM reference so a destroyed window cannot recycle its address.
                    mem::forget(chain.clone());
                }
            }
            if TARGET_CHAIN.load(Ordering::Acquire) != identity {
                return Err("not the lab swapchain".into());
            }
            let device: ID3D11Device = chain.GetDevice().map_err(|e| e.to_string())?;
            let context = device.GetImmediateContext().map_err(|e| e.to_string())?;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            desc.MiscFlags = 0;
            let staging = staging_texture(&device, &desc)?;
            context.CopyResource(&staging, &texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(|e| e.to_string())?;
            let mut pixels = vec![0u8; desc.Width as usize * desc.Height as usize * 4];
            for y in 0..desc.Height as usize {
                let row = std::slice::from_raw_parts(
                    (mapped.pData as *const u8).add(y * mapped.RowPitch as usize),
                    desc.Width as usize * 4,
                );
                for (src, dst) in row.as_chunks::<4>().0.iter().zip(
                    pixels[y * desc.Width as usize * 4..][..desc.Width as usize * 4]
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut(),
                ) {
                    let a = u32::from(src[3]);
                    for (out, input) in [(0, 2), (1, 1), (2, 0)] {
                        dst[out] = (u32::from(src[input]) * 255 + a / 2)
                            .checked_div(a)
                            .unwrap_or(0)
                            .min(255) as u8;
                    }
                    dst[3] = src[3];
                }
            }
            context.Unmap(&staging, 0);
            RgbaImage::from_raw(desc.Width, desc.Height, pixels)
                .ok_or("invalid frame buffer".into())
        }
    }

    /// How long one repaint-and-wait round asks the render loop to answer
    /// before the caller gets to poke it again.
    const STALE_RETRY_WAIT: std::time::Duration = std::time::Duration::from_millis(120);
    /// Bounded retry count for a stale frame: five rounds of 120 ms stay
    /// inside the 1 s a `zugctl shot` may reasonably block, and a frozen
    /// window fails loudly instead of writing the same PNG forever.
    const STALE_RETRY_ROUNDS: usize = 5;
    /// How long one shot waits for the first presented frame at all.
    const FIRST_FRAME_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

    pub fn shot(params: &ShotParams, required_generation: u64) -> Result<ShotResult, String> {
        let (width, height) = capture::output_size(params.scale).ok_or("invalid scale")?;
        let cache = frame().0.lock().map_err(|_| "capture cache poisoned")?;
        // Wait for a frame that is no older than the state this shot must
        // show. `required_generation` came from `Freshness::sync`, which runs
        // after the state mutation and before the watcher's refresh, so only
        // a present started after that mutation can satisfy the wait.
        let (mut cache, _) = frame()
            .1
            .wait_timeout_while(cache, FIRST_FRAME_WAIT, |frame| {
                frame.image.is_none() || frame.generation < required_generation
            })
            .map_err(|_| "capture cache poisoned")?;
        let mut rounds = 0;
        while cache.generation < required_generation {
            if rounds >= STALE_RETRY_ROUNDS {
                return Err(format!(
                    "lab capture is stale: frame generation {} < requested {required_generation} after {rounds} ",
                    cache.generation
                ) + "repaint retries (the window is not presenting new frames)");
            }
            rounds += 1;
            // Poke the render loop: the generation only advances when the
            // window presents, so a paused/parked window needs its own
            // `mark_dirty` + repaint to answer a capture at all.
            mark_dirty();
            let generation = DIRTY_GEN.load(Ordering::Acquire);
            let (next, _) = frame()
                .1
                .wait_timeout_while(cache, STALE_RETRY_WAIT, |frame| {
                    frame.generation < generation
                })
                .map_err(|_| "capture cache poisoned")?;
            cache = next;
        }
        let image = cache.image.clone().ok_or("no presented frame available")?;
        let filter = if width >= image.width() && height >= image.height() {
            FilterType::Nearest
        } else {
            FilterType::Triangle
        };
        image::imageops::resize(&image, width, height, filter)
            .save(&params.path)
            .map_err(|e| format!("PNG write failed: {e}"))?;
        let bytes = std::fs::metadata(&params.path)
            .map_err(|e| e.to_string())?
            .len();
        Ok(ShotResult {
            path: params.path.display().to_string(),
            scale: params.scale,
            pixel_width: width,
            pixel_height: height,
            bytes,
            source: capture::CAPTURE_SOURCE.to_owned(),
        })
    }
}
