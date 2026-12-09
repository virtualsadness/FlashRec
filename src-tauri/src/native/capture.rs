//! Carte graphique (Direct3D 11) + capture d'écran ou de fenêtre par Windows (Windows Graphics Capture).
//! L'image reste dans la carte graphique : pas d'aller-retour par le processeur.

use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::{BOOL, Interface, Result, factory};

#[derive(Clone)]
pub struct Gpu {
    pub dev: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    pub winrt: IDirect3DDevice,
}

impl Gpu {
    pub fn new() -> Result<Gpu> {
        unsafe {
            let mut dev = None;
            let mut ctx = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            )?;
            let (dev, ctx): (ID3D11Device, ID3D11DeviceContext) = (dev.unwrap(), ctx.unwrap());
            // l'encodeur utilise la carte depuis son propre fil
            if let Ok(mt) = ctx.cast::<ID3D11Multithread>() {
                let _ = mt.SetMultithreadProtected(true);
            }
            let dxgi: IDXGIDevice = dev.cast()?;
            let winrt: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
            Ok(Gpu { dev, ctx, winrt })
        }
    }

    pub fn texture(&self, w: u32, h: u32, format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT, staging: bool) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: if staging { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
            BindFlags: if staging { 0 } else { (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32 },
            CPUAccessFlags: if staging { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
            MiscFlags: 0,
        };
        let mut t = None;
        unsafe { self.dev.CreateTexture2D(&desc, None, Some(&mut t))? };
        Ok(t.unwrap())
    }

    /// Copie une image BGRA de la carte vers la mémoire : (pixels, largeur, hauteur), lignes serrées.
    pub fn read_bgra(&self, tex: &ID3D11Texture2D) -> Result<(Vec<u8>, u32, u32)> {
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut d);
            let st = self.texture(d.Width, d.Height, DXGI_FORMAT_B8G8R8A8_UNORM, true)?;
            self.ctx.CopyResource(&st, tex);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(&st, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let row = d.Width as usize * 4;
            let mut out = vec![0u8; row * d.Height as usize];
            for y in 0..d.Height as usize {
                let src = std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), row);
                out[y * row..(y + 1) * row].copy_from_slice(src);
            }
            self.ctx.Unmap(&st, 0);
            for px in out.chunks_exact_mut(4) {
                px[3] = 255;
            }
            Ok((out, d.Width, d.Height))
        }
    }
}

unsafe extern "system" fn mon_cb(h: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> BOOL {
    unsafe { (*(l.0 as *mut Vec<HMONITOR>)).push(h) };
    true.into()
}

/// Écrans dans le même ordre que la liste des réglages (system::screens).
fn monitor(index: usize) -> Option<HMONITOR> {
    let mut v: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(mon_cb), LPARAM(&mut v as *mut _ as isize));
    }
    v.get(index).or(v.first()).copied()
}

pub struct Capture {
    gpu: Gpu,
    pool: Direct3D11CaptureFramePool,
    _session: GraphicsCaptureSession,
    size: SizeInt32,
    /// dernière image reçue (copie à nous, la capture réutilise ses tampons)
    pub tex: Option<ID3D11Texture2D>,
    pub w: u32,
    pub h: u32,
}

const FMT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;

impl Capture {
    /// `hwnd` = 0 : l'écran numéro `monitor_index`.
    pub fn new(gpu: &Gpu, hwnd: isize, monitor_index: usize, cursor: bool) -> Result<Capture> {
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = unsafe {
            if hwnd != 0 {
                interop.CreateForWindow(HWND(hwnd as _))?
            } else {
                let m = monitor(monitor_index).ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
                interop.CreateForMonitor(m)?
            }
        };
        let size = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&gpu.winrt, FMT, 2, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        let _ = session.SetIsCursorCaptureEnabled(cursor);
        let _ = session.SetIsBorderRequired(false); // pas de cadre jaune (Windows 11)
        session.StartCapture()?;
        Ok(Capture { gpu: gpu.clone(), pool, _session: session, size, tex: None, w: 0, h: 0 })
    }

    /// Prend la plus récente image arrivée. `true` si une nouvelle image a été copiée dans `tex`.
    pub fn grab(&mut self) -> Result<bool> {
        let mut newest = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            newest = Some(f);
        }
        let Some(frame) = newest else { return Ok(false) };
        let cs = frame.ContentSize()?;
        let src: ID3D11Texture2D = unsafe { frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()? };
        let (w, h) = (cs.Width.max(2) as u32, cs.Height.max(2) as u32);
        if self.tex.is_none() || self.w != w || self.h != h {
            self.tex = Some(self.gpu.texture(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, false)?);
            self.w = w;
            self.h = h;
        }
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            src.GetDesc(&mut d);
            let b = D3D11_BOX { left: 0, top: 0, front: 0, right: w.min(d.Width), bottom: h.min(d.Height), back: 1 };
            self.gpu.ctx.CopySubresourceRegion(self.tex.as_ref().unwrap(), 0, 0, 0, 0, &src, 0, Some(&b));
        }
        let _ = frame.Close();
        if cs.Width != self.size.Width || cs.Height != self.size.Height {
            // la fenêtre a changé de taille
            self.size = cs;
            self.pool.Recreate(&self.gpu.winrt, FMT, 2, cs)?;
        }
        Ok(true)
    }

    /// Attend la première image (jusqu'à `ms` millisecondes).
    pub fn first(&mut self, ms: u64) -> Result<bool> {
        let t = std::time::Instant::now();
        while t.elapsed().as_millis() < ms as u128 {
            if self.grab()? {
                return Ok(true);
            }
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        Ok(false)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self._session.Close();
        let _ = self.pool.Close();
    }
}
