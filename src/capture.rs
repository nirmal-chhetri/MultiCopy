use std::io::Cursor;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICImagingFactory,
    WICConvertBitmapSource, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

pub const THUMB_MAX_WIDTH: u32 = 280;
pub const THUMB_MAX_HEIGHT: u32 = 160;

#[derive(Debug, Clone)]
pub struct ScreenSnapshot {
    pub origin_x: i32,
    pub origin_y: i32,
    pub width: u32,
    pub height: u32,
    /// Top-down tightly packed BGRA pixels with alpha forced to 255.
    pub bgra: Vec<u8>,
}

impl ScreenSnapshot {
    pub fn crop_bgra(&self, x: i32, y: i32, w: u32, h: u32) -> Vec<u8> {
        crop_bgra(&self.bgra, self.width, self.height, x, y, w, h)
    }
}

pub fn capture_virtual_screen() -> Result<ScreenSnapshot, String> {
    unsafe {
        let origin_x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let origin_y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if width <= 0 || height <= 0 {
            return Err("Invalid virtual screen dimensions".to_string());
        }

        let hdc_screen = GetDC(None);
        if hdc_screen.is_invalid() {
            return Err("GetDC(NULL) failed".to_string());
        }
        let hdc_mem = CreateCompatibleDC(hdc_screen);
        if hdc_mem.is_invalid() {
            let _ = ReleaseDC(None, hdc_screen);
            return Err("CreateCompatibleDC failed".to_string());
        }
        let hbm = CreateCompatibleBitmap(hdc_screen, width, height);
        if hbm.is_invalid() {
            let _ = DeleteDC(hdc_mem);
            let _ = ReleaseDC(None, hdc_screen);
            return Err("CreateCompatibleBitmap failed".to_string());
        }

        let old = SelectObject(hdc_mem, hbm);
        let blt_ok = BitBlt(
            hdc_mem,
            0,
            0,
            width,
            height,
            hdc_screen,
            origin_x,
            origin_y,
            SRCCOPY,
        );

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // negative => top-down rows
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bgra = vec![0u8; (width as usize) * (height as usize) * 4];
        let lines = GetDIBits(
            hdc_mem,
            hbm,
            0,
            height as u32,
            Some(bgra.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        );

        SelectObject(hdc_mem, old);
        let _ = DeleteObject(hbm);
        let _ = DeleteDC(hdc_mem);
        let _ = ReleaseDC(None, hdc_screen);

        if blt_ok.is_err() || lines == 0 {
            return Err("BitBlt/GetDIBits capture failed".to_string());
        }

        // Critical: GDI BitBlt leaves alpha channel at 0; force opaque 255 for D2D/PNG.
        force_opaque_alpha(&mut bgra);

        Ok(ScreenSnapshot {
            origin_x,
            origin_y,
            width: width as u32,
            height: height as u32,
            bgra,
        })
    }
}

pub fn force_opaque_alpha(bgra: &mut [u8]) {
    for px in bgra.chunks_exact_mut(4) {
        px[3] = 255;
    }
}

pub fn crop_bgra(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
) -> Vec<u8> {
    if src_w == 0 || src_h == 0 || w == 0 || h == 0 {
        return Vec::new();
    }
    let sx = x.clamp(0, src_w.saturating_sub(1) as i32) as u32;
    let sy = y.clamp(0, src_h.saturating_sub(1) as i32) as u32;
    let cw = w.min(src_w.saturating_sub(sx));
    let ch = h.min(src_h.saturating_sub(sy));
    let mut out = vec![0u8; (cw as usize) * (ch as usize) * 4];
    let src_stride = (src_w as usize) * 4;
    let dst_stride = (cw as usize) * 4;
    for row in 0..ch as usize {
        let s_off = ((sy as usize) + row) * src_stride + (sx as usize) * 4;
        let d_off = row * dst_stride;
        out[d_off..d_off + dst_stride].copy_from_slice(&src[s_off..s_off + dst_stride]);
    }
    out
}

pub fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(bgra.len());
    for px in bgra.chunks_exact(4) {
        rgba.push(px[2]);
        rgba.push(px[1]);
        rgba.push(px[0]);
        rgba.push(px[3]);
    }
    rgba
}

pub fn rgba_to_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut bgra = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        bgra.push(px[2]);
        bgra.push(px[1]);
        bgra.push(px[0]);
        bgra.push(px[3]);
    }
    bgra
}

pub fn encode_png_from_rgba(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err("empty image".to_string());
    }
    let expected = (width as usize) * (height as usize) * 4;
    if rgba.len() < expected {
        return Err("RGBA buffer too small".to_string());
    }
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("png header: {e}"))?;
        writer
            .write_image_data(&rgba[..expected])
            .map_err(|e| format!("png write: {e}"))?;
    }
    Ok(buf)
}

pub fn decode_png_to_rgba(png_bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    let mut decoder = png::Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("png read_info: {e}"))?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("png next_frame: {e}"))?;
    let data = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width as usize) * (info.height as usize) * 4);
            for px in data.chunks_exact(3) {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity((info.width as usize) * (info.height as usize) * 4);
            for px in data.chunks_exact(2) {
                out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity((info.width as usize) * (info.height as usize) * 4);
            for &g in data {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        other => return Err(format!("unsupported PNG color type: {other:?}")),
    };
    Ok((rgba, info.width, info.height))
}

/// Fast bilinear RGBA downscaler preserving aspect ratio inside (max_w, max_h).
pub fn resize_rgba_fit(src: &[u8], src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (Vec<u8>, u32, u32) {
    if src_w == 0 || src_h == 0 || (src_w <= max_w && src_h <= max_h) {
        return (src.to_vec(), src_w, src_h);
    }
    let scale = (max_w as f32 / src_w as f32).min(max_h as f32 / src_h as f32);
    let dst_w = ((src_w as f32 * scale).round() as u32).max(1);
    let dst_h = ((src_h as f32 * scale).round() as u32).max(1);

    let mut dst = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    let x_ratio = (src_w as f32 - 1.0).max(0.0) / (dst_w as f32 - 1.0).max(1.0);
    let y_ratio = (src_h as f32 - 1.0).max(0.0) / (dst_h as f32 - 1.0).max(1.0);

    for dy in 0..dst_h {
        let sy_f = dy as f32 * y_ratio;
        let y0 = sy_f.floor() as u32;
        let y1 = (y0 + 1).min(src_h - 1);
        let wy = sy_f - y0 as f32;

        for dx in 0..dst_w {
            let sx_f = dx as f32 * x_ratio;
            let x0 = sx_f.floor() as u32;
            let x1 = (x0 + 1).min(src_w - 1);
            let wx = sx_f - x0 as f32;

            let i00 = ((y0 * src_w + x0) * 4) as usize;
            let i10 = ((y0 * src_w + x1) * 4) as usize;
            let i01 = ((y1 * src_w + x0) * 4) as usize;
            let i11 = ((y1 * src_w + x1) * 4) as usize;
            let out_i = ((dy * dst_w + dx) * 4) as usize;

            for c in 0..4 {
                let top = src[i00 + c] as f32 * (1.0 - wx) + src[i10 + c] as f32 * wx;
                let bot = src[i01 + c] as f32 * (1.0 - wx) + src[i11 + c] as f32 * wx;
                let val = top * (1.0 - wy) + bot * wy;
                dst[out_i + c] = val.round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    (dst, dst_w, dst_h)
}

pub fn make_image_pair_from_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let full_png = encode_png_from_rgba(rgba, width, height)?;
    let (thumb_rgba, tw, th) = resize_rgba_fit(rgba, width, height, THUMB_MAX_WIDTH, THUMB_MAX_HEIGHT);
    let thumb_png = encode_png_from_rgba(&thumb_rgba, tw, th)?;
    Ok((full_png, thumb_png))
}

/// Decodes PNG, JPEG, WebP, GIF, BMP, TIFF, etc. at 100% native resolution using Windows WIC.
pub fn decode_any_image_to_rgba(bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    if bytes.is_empty() {
        return Err("empty image buffer".to_string());
    }
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WIC factory: {e}"))?;
        let stream = factory
            .CreateStream()
            .map_err(|e| format!("WIC CreateStream: {e}"))?;
        stream
            .InitializeFromMemory(bytes)
            .map_err(|e| format!("WIC InitializeFromMemory: {e}"))?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .map_err(|e| format!("WIC CreateDecoderFromStream: {e}"))?;
        let frame = decoder
            .GetFrame(0)
            .map_err(|e| format!("WIC GetFrame(0): {e}"))?;
        let converted = WICConvertBitmapSource(&GUID_WICPixelFormat32bppRGBA, &frame)
            .map_err(|e| format!("WICConvertBitmapSource: {e}"))?;
        let mut width = 0u32;
        let mut height = 0u32;
        converted
            .GetSize(&mut width, &mut height)
            .map_err(|e| format!("WIC GetSize: {e}"))?;
        if width == 0 || height == 0 {
            return Err("WIC decoded 0x0 image".to_string());
        }
        let stride = width
            .checked_mul(4)
            .ok_or_else(|| "image stride overflow".to_string())?;
        let total = (stride as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| "image buffer overflow".to_string())?;
        let mut rgba = vec![0u8; total];
        converted
            .CopyPixels(std::ptr::null(), stride, &mut rgba)
            .map_err(|e| format!("WIC CopyPixels: {e}"))?;
        Ok((rgba, width, height))
    }
}

/// Builds a 100% lossless full-resolution PNG + 280x160 list thumbnail from any image bytes.
/// Valid PNG inputs are kept verbatim byte-for-byte with zero re-encoding.
pub fn make_lossless_image_clip(
    original_bytes: &[u8],
) -> Result<(Vec<u8>, Vec<u8>, u32, u32), String> {
    let (rgba, width, height) = decode_any_image_to_rgba(original_bytes)?;
    let full_png = if original_bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        original_bytes.to_vec()
    } else {
        encode_png_from_rgba(&rgba, width, height)?
    };
    let (thumb_rgba, tw, th) =
        resize_rgba_fit(&rgba, width, height, THUMB_MAX_WIDTH, THUMB_MAX_HEIGHT);
    let thumb_png = encode_png_from_rgba(&thumb_rgba, tw, th)?;
    Ok((full_png, thumb_png, width, height))
}

pub fn is_image_extension(path: &str) -> bool {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    matches!(
        ext.as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "tif" | "tiff" | "avif")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_and_resize_and_png_roundtrip() {
        let w = 100u32;
        let h = 80u32;
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                bgra[i] = (x * 2) as u8; // B
                bgra[i + 1] = (y * 3) as u8; // G
                bgra[i + 2] = 200; // R
                bgra[i + 3] = 0; // simulate GDI zero alpha
            }
        }
        force_opaque_alpha(&mut bgra);
        let cropped = crop_bgra(&bgra, w, h, 10, 10, 40, 30);
        assert_eq!(cropped.len(), 40 * 30 * 4);
        assert_eq!(cropped[3], 255);
        assert_eq!(cropped[2], 200);
        assert_eq!(cropped[0], 20); // x=10 => B=20

        let rgba = bgra_to_rgba(&cropped);
        let (png_bytes, thumb_bytes) = make_image_pair_from_rgba(&rgba, 40, 30).unwrap();
        let (decoded, dw, dh) = decode_png_to_rgba(&png_bytes).unwrap();
        assert_eq!((dw, dh), (40, 30));
        assert_eq!(decoded, rgba);

        let (big, bw, bh) = resize_rgba_fit(&vec![128u8; 800 * 400 * 4], 800, 400, 280, 160);
        assert_eq!(bw, 280);
        assert_eq!(bh, 140);
        assert_eq!(big.len(), 280 * 140 * 4);
        assert!(!thumb_bytes.is_empty());
    }

    #[test]
    fn wic_lossless_png_and_extensions() {
        assert!(is_image_extension(r"C:\Users\me\photo.JPG"));
        assert!(is_image_extension("shot.webp"));
        assert!(!is_image_extension("report.pdf"));

        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
            );
        }
        let rgba = vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 128,
        ];
        let png = encode_png_from_rgba(&rgba, 2, 2).unwrap();
        let (full, thumb, w, h) = make_lossless_image_clip(&png).unwrap();
        assert_eq!((w, h), (2, 2));
        // PNG bytes preserved verbatim with zero re-encoding.
        assert_eq!(full, png);
        assert!(!thumb.is_empty());
        let (decoded, dw, dh) = decode_any_image_to_rgba(&full).unwrap();
        assert_eq!((dw, dh), (2, 2));
        assert_eq!(decoded, rgba);
    }
}
