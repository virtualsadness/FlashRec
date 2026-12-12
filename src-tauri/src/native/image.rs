//! Enregistre une image (PNG ou vignette JPEG) avec le composant d'images de Windows (WIC).

use std::path::Path;

use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{HSTRING, Interface, PCWSTR, Result};

/// `bgra` : pixels serrés. `width` : largeur voulue (None = taille réelle, en PNG ; sinon JPEG réduit).
pub fn save(path: &Path, bgra: &[u8], w: u32, h: u32, width: Option<u32>) -> Result<()> {
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let bmp = f.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppBGRA, w * 4, bgra)?;
        let mut src: IWICBitmapSource = bmp.cast()?;
        let (tw, th) = match width {
            Some(tw) if tw < w => (tw, ((h as u64 * tw as u64 / w as u64) as u32).max(2) & !1),
            _ => (w, h),
        };
        if (tw, th) != (w, h) {
            let sc = f.CreateBitmapScaler()?;
            sc.Initialize(&src, tw, th, WICBitmapInterpolationModeFant)?;
            src = sc.cast()?;
        }
        let conv = f.CreateFormatConverter()?;
        conv.Initialize(&src, &GUID_WICPixelFormat24bppBGR, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let stream = f.CreateStream()?;
        let p = HSTRING::from(path.as_os_str());
        stream.InitializeFromFilename(PCWSTR(p.as_ptr()), GENERIC_WRITE.0)?;
        let kind = if width.is_some() { &GUID_ContainerFormatJpeg } else { &GUID_ContainerFormatPng };
        let enc = f.CreateEncoder(kind, std::ptr::null())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        let mut props = None;
        enc.CreateNewFrame(&mut frame, &mut props)?;
        let frame = frame.unwrap();
        frame.Initialize(props.as_ref())?;
        frame.SetSize(tw, th)?;
        let mut fmt = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut fmt)?;
        frame.WriteSource(&conv, std::ptr::null())?;
        frame.Commit()?;
        enc.Commit()?;
        Ok(())
    }
}

/// Lit une image (PNG…) en pixels BGRA serrés : (pixels, largeur, hauteur).
pub fn load_bgra(path: &Path) -> Result<(Vec<u8>, u32, u32)> {
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let p = HSTRING::from(path.as_os_str());
        let dec = f.CreateDecoderFromFilename(PCWSTR(p.as_ptr()), None, windows::Win32::Foundation::GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = dec.GetFrame(0)?;
        let conv = f.CreateFormatConverter()?;
        conv.Initialize(&frame, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let (mut w, mut h) = (0u32, 0u32);
        conv.GetSize(&mut w, &mut h)?;
        let mut px = vec![0u8; w as usize * h as usize * 4];
        conv.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
        Ok((px, w, h))
    }
}
