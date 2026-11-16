//! Lab-only capture of GPUI's D3D11 swapchain before Present.
use std::sync::Arc;
use zug_lab::capture::{self, ShotParams, ShotResult};
use zug_lab::LabInstance;

/// Install before GPUI starts rendering, only for a lab instance.
pub fn install_hook(instance: &Arc<LabInstance>) {
    #[cfg(windows)]
    if let Err(error) = windows_capture::install() {
        instance.log().error("capture_hook", &[("error", error)]);
    }
    #[cfg(not(windows))]
    let _ = instance;
    let instance = instance.clone();
    capture::install_capture_hook(Arc::new(move |params| {
        let result = shot(params)?;
        instance.log().info(
            "shot",
            &[
                ("source", result.source.clone()),
                ("path", result.path.clone()),
            ],
        );
        Ok(result)
    }));
}

/// Record the lab window before its first frame.
pub fn set_window_handle(hwnd: isize) {
    capture::set_window_handle(hwnd);
}

#[cfg(not(windows))]
fn shot(_: &ShotParams) -> Result<ShotResult, String> {
    Err("window capture is only available on Windows".into())
}

#[cfg(windows)]
fn shot(params: &ShotParams) -> Result<ShotResult, String> {
    windows_capture::shot(params)
}

#[cfg(windows)]
mod windows_capture {
    use super::*;
    use image::{imageops::FilterType, RgbaImage};
    use std::{
        ffi::c_void,
        mem,
        sync::{
            atomic::{AtomicPtr, Ordering},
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
    static FRAME: OnceLock<(Mutex<Option<RgbaImage>>, Condvar)> = OnceLock::new();

    fn frame() -> &'static (Mutex<Option<RgbaImage>>, Condvar) {
        FRAME.get_or_init(|| (Mutex::new(None), Condvar::new()))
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
            ORIGINAL.store(*slot, Ordering::Release);
            *slot = present as *mut c_void;
            let mut ignored = PAGE_PROTECTION_FLAGS(0);
            VirtualProtect(
                slot.cast(),
                mem::size_of::<*mut c_void>(),
                old,
                &mut ignored,
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        }
    }

    unsafe extern "system" fn present(this: *mut c_void, sync: u32, flags: u32) -> HRESULT {
        // No panic may cross the COM ABI; failure to capture must never prevent Present.
        let _ = std::panic::catch_unwind(|| {
            if capture::window_handle().is_some() {
                if let Some(chain) = unsafe { IDXGISwapChain::from_raw_borrowed(&this) } {
                    if let Ok(image) = unsafe { readback(chain) } {
                        if let Ok(mut cached) = frame().0.lock() {
                            *cached = Some(image);
                            frame().1.notify_all();
                        }
                    }
                }
            }
        });
        let original: Present = unsafe { mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
        unsafe { original(this, sync, flags) }
    }

    unsafe fn readback(chain: &IDXGISwapChain) -> Result<RgbaImage, String> {
        unsafe {
            let texture: ID3D11Texture2D = chain.GetBuffer(0).map_err(|e| e.to_string())?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            if desc.Width <= 1 || desc.Height <= 1 || desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
                return Err("not a lab frame".into());
            }
            let device: ID3D11Device = chain.GetDevice().map_err(|e| e.to_string())?;
            let context = device.GetImmediateContext().map_err(|e| e.to_string())?;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            desc.MiscFlags = 0;
            let mut staging = None;
            device
                .CreateTexture2D(&desc, None, Some(&mut staging))
                .map_err(|e| e.to_string())?;
            let staging = staging.ok_or("no staging texture")?;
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

    pub fn shot(params: &ShotParams) -> Result<ShotResult, String> {
        let (width, height) = capture::output_size(params.scale).ok_or("invalid scale")?;
        let cache = frame().0.lock().map_err(|_| "capture cache poisoned")?;
        let (cache, _) = frame()
            .1
            .wait_timeout_while(cache, std::time::Duration::from_secs(5), |image| {
                image.is_none()
            })
            .map_err(|_| "capture cache poisoned")?;
        let image = cache.clone().ok_or("no presented frame available")?;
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
