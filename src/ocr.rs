use crate::capture::decode_png_to_rgba;
use windows::core::HSTRING;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

pub struct WinRtInitGuard;

impl WinRtInitGuard {
    pub fn multithreaded() -> Self {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        Self
    }
}

impl Drop for WinRtInitGuard {
    fn drop(&mut self) {
        unsafe {
            RoUninitialize();
        }
    }
}

fn create_engine() -> Result<OcrEngine, String> {
    if let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
        return Ok(engine);
    }
    let en_us = Language::CreateLanguage(&HSTRING::from("en-US"))
        .map_err(|e| format!("Language(en-US): {e}"))?;
    OcrEngine::TryCreateFromLanguage(&en_us)
        .map_err(|e| format!("OcrEngine fallback failed: {e}"))
}

pub fn recognize_bgra(bgra: &[u8], width: u32, height: u32) -> Result<String, String> {
    if width == 0 || height == 0 {
        return Ok(String::new());
    }
    let expected = (width as usize) * (height as usize) * 4;
    if bgra.len() < expected {
        return Err("BGRA buffer too small for OCR".to_string());
    }
    let engine = create_engine()?;
    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(4096);
    let (work_bgra, w, h) = if width > max_dim || height > max_dim {
        let rgba = crate::capture::bgra_to_rgba(&bgra[..expected]);
        let (resized, nw, nh) = crate::capture::resize_rgba_fit(&rgba, width, height, max_dim, max_dim);
        (crate::capture::rgba_to_bgra(&resized), nw, nh)
    } else {
        (bgra[..expected].to_vec(), width, height)
    };

    let writer = DataWriter::new().map_err(|e| format!("DataWriter: {e}"))?;
    writer
        .WriteBytes(&work_bgra)
        .map_err(|e| format!("WriteBytes: {e}"))?;
    let buffer = writer
        .DetachBuffer()
        .map_err(|e| format!("DetachBuffer: {e}"))?;

    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        w as i32,
        h as i32,
        BitmapAlphaMode::Ignore,
    )
    .map_err(|e| format!("CreateCopyWithAlphaFromBuffer: {e}"))?;

    let result = engine
        .RecognizeAsync(&bitmap)
        .map_err(|e| format!("RecognizeAsync: {e}"))?
        .get()
        .map_err(|e| format!("RecognizeAsync.get: {e}"))?;

    let lines = result.Lines().map_err(|e| format!("Lines: {e}"))?;
    let mut out_lines = Vec::with_capacity(lines.Size().unwrap_or(0) as usize);
    for line in lines {
        if let Ok(t) = line.Text() {
            let s = t.to_string();
            if !s.trim().is_empty() {
                out_lines.push(s);
            }
        }
    }
    Ok(out_lines.join("\r\n"))
}

pub fn recognize_png(png_bytes: &[u8]) -> Result<String, String> {
    let (rgba, width, height) = decode_png_to_rgba(png_bytes)?;
    let bgra = crate::capture::rgba_to_bgra(&rgba);
    recognize_bgra(&bgra, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
        SelectObject, SetBkColor, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, FW_BOLD,
    };

    #[test]
    fn ocr_recognizes_rendered_text() {
        let _rt = WinRtInitGuard::multithreaded();
        let w = 420i32;
        let h = 120i32;
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let bgra = unsafe {
            let hdc = CreateCompatibleDC(None);
            let hbm = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
                .expect("CreateDIBSection");
            let old_bm = SelectObject(hdc, hbm);

            // Fill white background
            let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
            pixels.fill(255);

            let face: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
            let hfont = CreateFontW(
                48,
                0,
                0,
                0,
                FW_BOLD.0 as i32,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                PCWSTR(face.as_ptr()),
            );
            let old_font = SelectObject(hdc, hfont);
            let _ = SetBkColor(hdc, windows::Win32::Foundation::COLORREF(0x00FFFFFF));
            let _ = SetTextColor(hdc, windows::Win32::Foundation::COLORREF(0x00000000));

            let mut text: Vec<u16> = "HELLO RUST".encode_utf16().collect();
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            DrawTextW(
                hdc,
                &mut text,
                &mut rc,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );

            let out = pixels.to_vec();
            SelectObject(hdc, old_font);
            let _ = DeleteObject(hfont);
            SelectObject(hdc, old_bm);
            let _ = DeleteObject(hbm);
            let _ = DeleteDC(hdc);
            out
        };

        let text = recognize_bgra(&bgra, w as u32, h as u32).expect("OCR call");
        let upper = text.to_uppercase();
        assert!(
            upper.contains("HELLO") && upper.contains("RUST"),
            "unexpected OCR output: {text:?}"
        );
    }
}
