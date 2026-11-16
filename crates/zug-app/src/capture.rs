//! Lab window frame capture.
use std::sync::Arc;
use zug_lab::capture::{self, ShotParams, ShotResult};
use zug_lab::LabInstance;

/// Install the app-side capture implementation before the pipe starts.
pub fn install_hook(_instance: &Arc<LabInstance>) {
    capture::install_capture_hook(Arc::new(shot));
}

/// Identify the window to capture.
pub fn set_window_handle(hwnd: isize) {
    capture::set_window_handle(hwnd);
}

#[cfg(not(windows))]
fn shot(_: &ShotParams) -> Result<ShotResult, String> {
    Err("window capture is only available on Windows".into())
}

#[cfg(windows)]
fn shot(params: &ShotParams) -> Result<ShotResult, String> {
    use image::{imageops::FilterType, RgbaImage};
    use std::time::{Duration, Instant};
    use windows::{
        core::{factory, Interface},
        Graphics::{
            Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem},
            DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        },
        Win32::{
            Foundation::{HMODULE, HWND},
            Graphics::{Direct3D::D3D_DRIVER_TYPE_HARDWARE, Direct3D11::*, Dxgi::IDXGIDevice},
            System::WinRT::{
                Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
                Graphics::Capture::IGraphicsCaptureItemInterop,
            },
        },
    };
    let hwnd = capture::window_handle().ok_or("lab window is not ready")?;
    let (width, height) = capture::output_size(params.scale).ok_or("invalid scale")?;
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // Balance successful initialization on the capture thread.
            unsafe { windows::Win32::System::WinRT::RoUninitialize() };
        }
    }
    let result = (|| -> Result<RgbaImage, String> {
        // All COM interfaces and mapped memory remain on this thread, and the
        // staging resource is unmapped before any of them are released.
        unsafe {
            windows::Win32::System::WinRT::RoInitialize(
                windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
            )
            .map_err(|e| format!("RoInitialize: {e}"))?;
            let _apartment = Apartment;
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(|e| format!("D3D11CreateDevice: {e}"))?;
            let device = device.expect("D3D device");
            let context = context.expect("D3D context");
            let dxgi: IDXGIDevice = device.cast().map_err(|e| format!("DXGI cast: {e}"))?;
            let winrt_device: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)
                .map_err(|e| format!("WinRT device: {e}"))?
                .cast()
                .map_err(|e| format!("device cast: {e}"))?;
            let interop: IGraphicsCaptureItemInterop =
                factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
                    .map_err(|e| format!("capture factory: {e}"))?;
            let item: GraphicsCaptureItem = interop
                .CreateForWindow(HWND(hwnd as *mut _))
                .map_err(|e| format!("CreateForWindow: {e}"))?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &winrt_device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                2,
                item.Size().map_err(|e| format!("item size: {e}"))?,
            )
            .map_err(|e| format!("frame pool: {e}"))?;
            let session = pool
                .CreateCaptureSession(&item)
                .map_err(|e| format!("session: {e}"))?;
            session
                .StartCapture()
                .map_err(|e| format!("StartCapture: {e}"))?;
            let deadline = Instant::now() + Duration::from_secs(5);
            let frame = loop {
                if let Ok(frame) = pool.TryGetNextFrame() {
                    break frame;
                }
                if Instant::now() >= deadline {
                    return Err("timed out waiting for capture frame".into());
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            let surface = frame.Surface().map_err(|e| e.to_string())?;
            let access: IDirect3DDxgiInterfaceAccess = surface.cast().map_err(|e| e.to_string())?;
            let texture: ID3D11Texture2D = access.GetInterface().map_err(|e| e.to_string())?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            desc.MiscFlags = 0;
            let mut staging = None;
            device
                .CreateTexture2D(&desc, None, Some(&mut staging))
                .map_err(|e| e.to_string())?;
            let staging = staging.expect("staging texture");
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
            frame.Close().map_err(|e| e.to_string())?;
            session.Close().map_err(|e| e.to_string())?;
            pool.Close().map_err(|e| e.to_string())?;
            Ok(
                RgbaImage::from_raw(desc.Width, desc.Height, pixels)
                    .expect("matching pixel buffer"),
            )
        }
    })()
    .map_err(|err| format!("capture failed: {err}"))?;
    let filter = if width >= result.width() && height >= result.height() {
        FilterType::Nearest
    } else {
        FilterType::Triangle
    };
    let resized = image::imageops::resize(&result, width, height, filter);
    resized
        .save(&params.path)
        .map_err(|err| format!("PNG write failed: {err}"))?;
    let bytes = std::fs::metadata(&params.path)
        .map_err(|err| err.to_string())?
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
