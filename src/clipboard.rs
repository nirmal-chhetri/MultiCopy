use crate::capture::{decode_png_to_rgba, make_lossless_image_clip, rgba_to_bgra};
use crate::model::{ClipItem, ClipKind, NewClip, NewClipPayload};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_BITFIELDS, BI_RGB};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
};
use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    VIRTUAL_KEY, VK_CONTROL, VK_LMENU, VK_LSHIFT, VK_MENU, VK_RMENU, VK_RSHIFT, VK_SHIFT,
};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId, IsWindow, SetForegroundWindow,
};

// Tracks the exact Windows clipboard sequence number produced by our own write
// so fast back-to-back user copies are never dropped.
static SELF_WRITE_PENDING: AtomicU32 = AtomicU32::new(0); // 1 while writing inside OpenClipboard..CloseClipboard
static LAST_SELF_WRITE_SEQ: AtomicU32 = AtomicU32::new(0);

const PASSWORD_MANAGERS: &[&str] = &[
    "keepass",
    "1password",
    "bitwarden",
    "lastpass",
    "dashlane",
    "enpass",
    "roboform",
    "protonpass",
    "nordpass",
];

pub fn mark_self_write_begin() {
    SELF_WRITE_PENDING.store(1, Ordering::SeqCst);
}

pub fn mark_self_write_end() {
    let seq = unsafe { GetClipboardSequenceNumber() };
    LAST_SELF_WRITE_SEQ.store(seq, Ordering::SeqCst);
    SELF_WRITE_PENDING.store(0, Ordering::SeqCst);
}

pub fn should_ignore_seq(current_seq: u32, last_self_seq: u32, pending: bool) -> bool {
    if pending {
        return true;
    }
    last_self_seq != 0 && current_seq == last_self_seq
}

pub fn should_ignore_recent_self_write() -> bool {
    let pending = SELF_WRITE_PENDING.load(Ordering::SeqCst) != 0;
    let last_seq = LAST_SELF_WRITE_SEQ.load(Ordering::SeqCst);
    let current_seq = unsafe { GetClipboardSequenceNumber() };
    if should_ignore_seq(current_seq, last_seq, pending) {
        if !pending && current_seq == last_seq {
            LAST_SELF_WRITE_SEQ.store(0, Ordering::SeqCst);
        }
        true
    } else {
        if last_seq != 0 && current_seq != last_seq {
            LAST_SELF_WRITE_SEQ.store(0, Ordering::SeqCst);
        }
        false
    }
}

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn reg_format(name: &str) -> u32 {
    unsafe {
        let w = wide_null(name);
        RegisterClipboardFormatW(PCWSTR(w.as_ptr()))
    }
}

struct ClipboardGuard;

impl ClipboardGuard {
    fn open(hwnd: HWND) -> Result<Self, String> {
        for attempt in 0..8 {
            unsafe {
                if OpenClipboard(hwnd).is_ok() {
                    return Ok(Self);
                }
            }
            if attempt < 7 {
                std::thread::sleep(Duration::from_millis(8 + attempt * 6));
            }
        }
        Err("OpenClipboard failed after retries".to_string())
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

pub fn get_foreground_source() -> (Option<String>, Option<String>) {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return (None, None);
        }
        get_window_source(hwnd)
    }
}

pub fn get_window_source(hwnd: HWND) -> (Option<String>, Option<String>) {
    unsafe {
        if hwnd.0.is_null() {
            return (None, None);
        }
        let mut title_buf = [0u16; 256];
        let tlen = GetWindowTextW(hwnd, &mut title_buf);
        let title = if tlen > 0 {
            let s = String::from_utf16_lossy(&title_buf[..tlen as usize])
                .trim()
                .to_string();
            if s.is_empty() { None } else { Some(s) }
        } else {
            None
        };

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let app = if pid != 0 {
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
                .ok()
                .and_then(|proc_handle| {
                    let mut path_buf = [0u16; 512];
                    let mut len = path_buf.len() as u32;
                    let ok = QueryFullProcessImageNameW(
                        proc_handle,
                        PROCESS_NAME_WIN32,
                        windows::core::PWSTR(path_buf.as_mut_ptr()),
                        &mut len,
                    )
                    .is_ok();
                    let _ = windows::Win32::Foundation::CloseHandle(proc_handle);
                    if ok && len > 0 {
                        let full = String::from_utf16_lossy(&path_buf[..len as usize]);
                        Path::new(&full)
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .map(|s| s.to_string())
                    } else {
                        None
                    }
                })
        } else {
            None
        };
        (app, title)
    }
}

pub fn is_password_manager_app(app: Option<&str>) -> bool {
    let Some(name) = app else {
        return false;
    };
    let lower = name.to_lowercase();
    PASSWORD_MANAGERS.iter().any(|pm| lower.contains(pm))
}

unsafe fn read_format_bytes(fmt: u32) -> Option<Vec<u8>> {
    if IsClipboardFormatAvailable(fmt).is_err() {
        return None;
    }
    let handle = GetClipboardData(fmt).ok()?;
    let hglobal = HGLOBAL(handle.0);
    let size = GlobalSize(hglobal);
    if size == 0 {
        return None;
    }
    let ptr = GlobalLock(hglobal) as *const u8;
    if ptr.is_null() {
        return None;
    }
    let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
    let _ = GlobalUnlock(hglobal);
    Some(bytes)
}

unsafe fn read_format_dword(fmt: u32) -> Option<u32> {
    let bytes = read_format_bytes(fmt)?;
    if bytes.len() >= 4 {
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    } else {
        None
    }
}

fn is_clipboard_excluded() -> bool {
    unsafe {
        let fmt_exclude = reg_format("ExcludeClipboardContentFromMonitorProcessing");
        if fmt_exclude != 0 && IsClipboardFormatAvailable(fmt_exclude).is_ok() {
            return true;
        }
        let fmt_history = reg_format("CanIncludeInClipboardHistory");
        if fmt_history != 0 {
            if let Some(val) = read_format_dword(fmt_history) {
                if val == 0 {
                    return true;
                }
            }
        }
        let fmt_cloud = reg_format("CanUploadToCloudClipboard");
        if fmt_cloud != 0 {
            if let Some(val) = read_format_dword(fmt_cloud) {
                if val == 0 {
                    // Respect explicit do-not-sync only when paired with exclude;
                    // allow local-only history otherwise.
                }
            }
        }
        false
    }
}

pub fn read_current_clipboard(hwnd: HWND) -> Result<Option<NewClip>, String> {
    let (source_app, source_title) = get_foreground_source();
    if is_password_manager_app(source_app.as_deref()) {
        return Ok(None);
    }

    let _guard = ClipboardGuard::open(hwnd)?;
    if is_clipboard_excluded() {
        return Ok(None);
    }

    unsafe {
        // 1. Files (CF_HDROP)
        if IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_ok() {
            if let Ok(handle) = GetClipboardData(CF_HDROP.0 as u32) {
                let hdrop = HDROP(handle.0);
                let count = DragQueryFileW(hdrop, u32::MAX, None);
                if count > 0 {
                    let mut paths = Vec::with_capacity(count as usize);
                    for i in 0..count {
                        let len = DragQueryFileW(hdrop, i, None);
                        if len > 0 {
                            let mut buf = vec![0u16; (len + 1) as usize];
                            let got = DragQueryFileW(hdrop, i, Some(&mut buf));
                            if got > 0 {
                                paths.push(String::from_utf16_lossy(&buf[..got as usize]));
                            }
                        }
                    }
                    if !paths.is_empty() {
                        return Ok(Some(NewClip {
                            payload: NewClipPayload::Files { paths },
                            source_app,
                            source_title,
                            pinned: false,
                            ocr_text: None,
                        }));
                    }
                }
            }
        }

        // 2. Images: prefer native PNG stream (100% lossless verbatim via WIC fallback), else CF_DIBV5 / CF_DIB
        let fmt_png = reg_format("PNG");
        if fmt_png != 0 {
            if let Some(png_bytes) = read_format_bytes(fmt_png) {
                if let Ok((full_png, thumb_png, w, h)) = make_lossless_image_clip(&png_bytes) {
                    return Ok(Some(NewClip {
                        payload: NewClipPayload::Image {
                            png_bytes: full_png,
                            thumb_png_bytes: thumb_png,
                            width: w,
                            height: h,
                        },
                        source_app,
                        source_title,
                        pinned: false,
                        ocr_text: None,
                    }));
                }
            }
        }

        for fmt in [CF_DIBV5.0 as u32, CF_DIB.0 as u32] {
            if let Some(dib_bytes) = read_format_bytes(fmt) {
                if let Ok((rgba, w, h)) = decode_dib_to_rgba(&dib_bytes) {
                    if let Ok((full_png, thumb_png)) =
                        crate::capture::make_image_pair_from_rgba(&rgba, w, h)
                    {
                        return Ok(Some(NewClip {
                            payload: NewClipPayload::Image {
                                png_bytes: full_png,
                                thumb_png_bytes: thumb_png,
                                width: w,
                                height: h,
                            },
                            source_app,
                            source_title,
                            pinned: false,
                            ocr_text: None,
                        }));
                    }
                }
            }
        }

        // 3. Text (CF_UNICODETEXT) + optional HTML Format
        if let Some(raw) = read_format_bytes(CF_UNICODETEXT.0 as u32) {
            let text = utf16_bytes_to_string(&raw);
            if !text.is_empty() {
                let fmt_html = reg_format("HTML Format");
                let html = if fmt_html != 0 {
                    read_format_bytes(fmt_html).and_then(|b| {
                        let nul = b.iter().position(|&c| c == 0).unwrap_or(b.len());
                        String::from_utf8(b[..nul].to_vec()).ok()
                    })
                } else {
                    None
                };
                return Ok(Some(NewClip {
                    payload: NewClipPayload::Text { text, html },
                    source_app,
                    source_title,
                    pinned: false,
                    ocr_text: None,
                }));
            }
        }
    }

    Ok(None)
}

fn utf16_bytes_to_string(bytes: &[u8]) -> String {
    let u16s: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&ch| ch != 0)
        .collect();
    String::from_utf16_lossy(&u16s)
}

/// Decodes CF_DIB / CF_DIBV5 (BITMAPINFOHEADER, BITMAPV4HEADER, BITMAPV5HEADER) into top-down RGBA.
pub fn decode_dib_to_rgba(dib: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    if dib.len() < 40 {
        return Err("DIB smaller than BITMAPINFOHEADER".to_string());
    }
    let header_size = u32::from_le_bytes([dib[0], dib[1], dib[2], dib[3]]) as usize;
    if header_size < 40 || header_size > dib.len() {
        return Err(format!("invalid DIB header size: {header_size}"));
    }
    let width_i = i32::from_le_bytes([dib[4], dib[5], dib[6], dib[7]]);
    let height_i = i32::from_le_bytes([dib[8], dib[9], dib[10], dib[11]]);
    let bit_count = u16::from_le_bytes([dib[14], dib[15]]);
    let compression = u32::from_le_bytes([dib[16], dib[17], dib[18], dib[19]]);
    let clr_used = u32::from_le_bytes([dib[32], dib[33], dib[34], dib[35]]);

    if width_i <= 0 || height_i == 0 {
        return Err("invalid DIB dimensions".to_string());
    }
    let width = width_i as u32;
    let top_down = height_i < 0;
    let height = height_i.unsigned_abs();

    let (r_mask, g_mask, b_mask, a_mask, masks_after_header) = if compression == BI_BITFIELDS.0 {
        if header_size >= 52 {
            // Masks embedded inside V4/V5 header at offset 40..56
            let r = u32::from_le_bytes([dib[40], dib[41], dib[42], dib[43]]);
            let g = u32::from_le_bytes([dib[44], dib[45], dib[46], dib[47]]);
            let b = u32::from_le_bytes([dib[48], dib[49], dib[50], dib[51]]);
            let a = if header_size >= 56 {
                u32::from_le_bytes([dib[52], dib[53], dib[54], dib[55]])
            } else {
                0
            };
            (r, g, b, a, 0usize)
        } else {
            if dib.len() < header_size + 12 {
                return Err("DIB missing bitfield masks".to_string());
            }
            let r = u32::from_le_bytes([
                dib[header_size],
                dib[header_size + 1],
                dib[header_size + 2],
                dib[header_size + 3],
            ]);
            let g = u32::from_le_bytes([
                dib[header_size + 4],
                dib[header_size + 5],
                dib[header_size + 6],
                dib[header_size + 7],
            ]);
            let b = u32::from_le_bytes([
                dib[header_size + 8],
                dib[header_size + 9],
                dib[header_size + 10],
                dib[header_size + 11],
            ]);
            (r, g, b, 0u32, 12usize)
        }
    } else if compression == BI_RGB.0 {
        (0x00FF0000u32, 0x0000FF00u32, 0x000000FFu32, 0u32, 0usize)
    } else {
        return Err(format!("unsupported DIB compression: {compression}"));
    };

    let palette_bytes = (clr_used as usize) * 4;
    let pixel_offset = header_size + masks_after_header + palette_bytes;
    let row_stride = ((width as usize * bit_count as usize + 31) / 32) * 4;
    let needed = pixel_offset + row_stride * height as usize;
    if dib.len() < needed {
        return Err("DIB pixel buffer truncated".to_string());
    }

    let mut out = vec![0u8; (width as usize) * (height as usize) * 4];
    let mut has_nonzero_alpha = false;

    for dy in 0..height {
        let src_row = if top_down { dy } else { height - 1 - dy };
        let row_start = pixel_offset + src_row as usize * row_stride;
        for x in 0..width {
            let dst_i = ((dy * width + x) * 4) as usize;
            match bit_count {
                32 => {
                    let s = row_start + (x as usize) * 4;
                    let px = u32::from_le_bytes([dib[s], dib[s + 1], dib[s + 2], dib[s + 3]]);
                    let (r, g, b, a) = if compression == BI_BITFIELDS.0 {
                        (
                            extract_channel(px, r_mask),
                            extract_channel(px, g_mask),
                            extract_channel(px, b_mask),
                            if a_mask != 0 {
                                extract_channel(px, a_mask)
                            } else {
                                dib[s + 3]
                            },
                        )
                    } else {
                        (dib[s + 2], dib[s + 1], dib[s], dib[s + 3])
                    };
                    if a != 0 {
                        has_nonzero_alpha = true;
                    }
                    out[dst_i] = r;
                    out[dst_i + 1] = g;
                    out[dst_i + 2] = b;
                    out[dst_i + 3] = a;
                }
                24 => {
                    let s = row_start + (x as usize) * 3;
                    out[dst_i] = dib[s + 2];
                    out[dst_i + 1] = dib[s + 1];
                    out[dst_i + 2] = dib[s];
                    out[dst_i + 3] = 255;
                    has_nonzero_alpha = true;
                }
                other => return Err(format!("unsupported DIB bit depth: {other}")),
            }
        }
    }

    // Many Windows apps emit 32-bit DIBs with alpha zeroed out; treat all-zero alpha as opaque.
    if !has_nonzero_alpha {
        for px in out.chunks_exact_mut(4) {
            px[3] = 255;
        }
    }

    Ok((out, width, height))
}

fn extract_channel(pixel: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let max_val = mask >> shift;
    if max_val == 0 {
        return 0;
    }
    let raw = (pixel & mask) >> shift;
    ((raw * 255 + max_val / 2) / max_val) as u8
}

/// Encodes top-down RGBA into a bottom-up 32-bit CF_DIB buffer.
pub fn encode_rgba_to_dib(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    let header_len = std::mem::size_of::<BITMAPINFOHEADER>();
    let row_stride = (width as usize) * 4;
    let img_bytes = row_stride * (height as usize);
    let mut out = vec![0u8; header_len + img_bytes];

    let header = BITMAPINFOHEADER {
        biSize: header_len as u32,
        biWidth: width as i32,
        biHeight: height as i32, // bottom-up for maximum app compatibility
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: img_bytes as u32,
        ..Default::default()
    };
    unsafe {
        std::ptr::copy_nonoverlapping(
            &header as *const _ as *const u8,
            out.as_mut_ptr(),
            header_len,
        );
    }

    let bgra = rgba_to_bgra(rgba);
    for y in 0..height as usize {
        let src_row = (height as usize - 1 - y) * row_stride;
        let dst_row = header_len + y * row_stride;
        out[dst_row..dst_row + row_stride].copy_from_slice(&bgra[src_row..src_row + row_stride]);
    }
    out
}

unsafe fn set_clipboard_bytes(fmt: u32, bytes: &[u8]) -> Result<(), String> {
    let hglobal = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len())
        .map_err(|e| format!("GlobalAlloc: {e}"))?;
    let ptr = GlobalLock(hglobal) as *mut u8;
    if ptr.is_null() {
        return Err("GlobalLock returned null".to_string());
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
    let _ = GlobalUnlock(hglobal);
    SetClipboardData(fmt, HANDLE(hglobal.0)).map_err(|e| format!("SetClipboardData: {e}"))?;
    Ok(())
}

pub fn write_text_to_clipboard(hwnd: HWND, text: &str, html: Option<&str>) -> Result<(), String> {
    mark_self_write_begin();
    let res = (|| -> Result<(), String> {
        let _guard = ClipboardGuard::open(hwnd)?;
        unsafe {
            EmptyClipboard().map_err(|e| format!("EmptyClipboard: {e}"))?;
            let w = wide_null(text);
            let bytes = std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 2);
            set_clipboard_bytes(CF_UNICODETEXT.0 as u32, bytes)?;
            if let Some(h) = html {
                let fmt_html = reg_format("HTML Format");
                if fmt_html != 0 {
                    let mut hb = h.as_bytes().to_vec();
                    if !hb.ends_with(&[0]) {
                        hb.push(0);
                    }
                    let _ = set_clipboard_bytes(fmt_html, &hb);
                }
            }
        }
        Ok(())
    })();
    mark_self_write_end();
    res
}

pub fn write_image_to_clipboard(hwnd: HWND, png_bytes: &[u8]) -> Result<(), String> {
    let (rgba, width, height) = decode_png_to_rgba(png_bytes)?;
    let dib = encode_rgba_to_dib(&rgba, width, height);

    mark_self_write_begin();
    let res = (|| -> Result<(), String> {
        let _guard = ClipboardGuard::open(hwnd)?;
        unsafe {
            EmptyClipboard().map_err(|e| format!("EmptyClipboard: {e}"))?;
            // Write BOTH PNG (lossless alpha for modern apps) and CF_DIB (universal Windows compatibility).
            let fmt_png = reg_format("PNG");
            if fmt_png != 0 {
                let _ = set_clipboard_bytes(fmt_png, png_bytes);
            }
            set_clipboard_bytes(CF_DIB.0 as u32, &dib)?;
        }
        Ok(())
    })();
    mark_self_write_end();
    res
}

pub fn build_hdrop_bytes(paths: &[String]) -> Vec<u8> {
    // DROPFILES struct: 20 bytes (pFiles=20, pt.x=0, pt.y=0, fNC=0, fWide=1)
    let mut payload = Vec::new();
    payload.extend_from_slice(&20u32.to_le_bytes());
    payload.extend_from_slice(&0i32.to_le_bytes());
    payload.extend_from_slice(&0i32.to_le_bytes());
    payload.extend_from_slice(&0u32.to_le_bytes());
    payload.extend_from_slice(&1u32.to_le_bytes()); // fWide = TRUE
    for p in paths {
        for ch in p.encode_utf16() {
            payload.extend_from_slice(&ch.to_le_bytes());
        }
        payload.extend_from_slice(&0u16.to_le_bytes());
    }
    payload.extend_from_slice(&0u16.to_le_bytes()); // double-null terminator
    payload
}

pub fn write_files_to_clipboard(hwnd: HWND, paths: &[String]) -> Result<(), String> {
    let payload = build_hdrop_bytes(paths);

    mark_self_write_begin();
    let res = (|| -> Result<(), String> {
        let _guard = ClipboardGuard::open(hwnd)?;
        unsafe {
            EmptyClipboard().map_err(|e| format!("EmptyClipboard: {e}"))?;
            set_clipboard_bytes(CF_HDROP.0 as u32, &payload)?;
        }
        Ok(())
    })();
    mark_self_write_end();
    res
}

pub fn write_clip_to_clipboard(
    hwnd: HWND,
    item: &ClipItem,
    blobs_dir: &Path,
    plain_text: bool,
) -> Result<(), String> {
    match item.kind {
        ClipKind::Text => {
            let text = item.text_content.as_deref().unwrap_or("");
            let html = if plain_text {
                None
            } else {
                item.html_content.as_deref()
            };
            write_text_to_clipboard(hwnd, text, html)
        }
        ClipKind::Image => {
            if plain_text {
                if let Some(ocr) = item.ocr_text.as_deref().filter(|s| !s.trim().is_empty()) {
                    return write_text_to_clipboard(hwnd, ocr, None);
                }
            }
            let rel = item
                .blob_rel_path
                .as_deref()
                .ok_or_else(|| "missing image blob path".to_string())?;
            let png_bytes =
                std::fs::read(blobs_dir.join(rel)).map_err(|e| format!("read blob: {e}"))?;
            write_image_to_clipboard(hwnd, &png_bytes)
        }
        ClipKind::Files => {
            if plain_text {
                write_text_to_clipboard(hwnd, &item.files.join("\r\n"), None)
            } else {
                write_files_to_clipboard(hwnd, &item.files)
            }
        }
    }
}

fn key_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if key_up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Focus-safe synthetic Ctrl+C / Ctrl+V helper that clears held Alt/Shift modifiers first.
pub fn send_ctrl_key(vk: VIRTUAL_KEY) {
    unsafe {
        let inputs = [
            // Release any held modifiers from global hotkeys (e.g. Alt+V or Ctrl+Shift+V)
            key_input(VK_MENU, true),
            key_input(VK_LMENU, true),
            key_input(VK_RMENU, true),
            key_input(VK_SHIFT, true),
            key_input(VK_LSHIFT, true),
            key_input(VK_RSHIFT, true),
            // Inject clean Ctrl + <vk>
            key_input(VK_CONTROL, false),
            key_input(vk, false),
            key_input(vk, true),
            key_input(VK_CONTROL, true),
        ];
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

pub fn restore_focus_and_paste(target_hwnd: HWND) {
    unsafe {
        if !target_hwnd.0.is_null() {
            let _ = SetForegroundWindow(target_hwnd);
        }
    }
    std::thread::sleep(Duration::from_millis(30));
    send_ctrl_key(VIRTUAL_KEY(b'V' as u16));
}

/// Pastes into the user's currently focused external window immediately (when MA_NOACTIVATE
/// preserved focus), or restores focus to the last tracked external window before pasting.
pub fn paste_into_target(target_hwnd: HWND, own_pid: u32) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if !fg.0.is_null() {
            let mut fg_pid = 0u32;
            GetWindowThreadProcessId(fg, Some(&mut fg_pid));
            if fg_pid != 0 && fg_pid != own_pid {
                std::thread::sleep(Duration::from_millis(12));
                send_ctrl_key(VIRTUAL_KEY(b'V' as u16));
                return true;
            }
        }
        if !target_hwnd.0.is_null() && IsWindow(target_hwnd).as_bool() {
            let _ = SetForegroundWindow(target_hwnd);
            std::thread::sleep(Duration::from_millis(35));
            send_ctrl_key(VIRTUAL_KEY(b'V' as u16));
            return true;
        }
    }
    false
}

pub fn trigger_copy_in_foreground() {
    send_ctrl_key(VIRTUAL_KEY(b'C' as u16));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dib_rgba_roundtrip_bottom_up() {
        let w = 4u32;
        let h = 3u32;
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                rgba.push((x * 50) as u8);
                rgba.push((y * 70) as u8);
                rgba.push(180);
                rgba.push(255);
            }
        }
        let dib = encode_rgba_to_dib(&rgba, w, h);
        let (decoded, dw, dh) = decode_dib_to_rgba(&dib).expect("decode_dib");
        assert_eq!((dw, dh), (w, h));
        assert_eq!(decoded, rgba);
    }

    #[test]
    fn dib_24bit_and_zero_alpha_32bit() {
        let w = 2u32;
        let h = 2u32;
        // 32-bit top-down with alpha=0 should be promoted to 255
        let header = BITMAPINFOHEADER {
            biSize: 40,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let mut dib = vec![0u8; 40 + (w * h * 4) as usize];
        unsafe {
            std::ptr::copy_nonoverlapping(&header as *const _ as *const u8, dib.as_mut_ptr(), 40);
        }
        // Pixel (0,0): B=10, G=20, R=30, A=0
        dib[40] = 10;
        dib[41] = 20;
        dib[42] = 30;
        dib[43] = 0;

        let (rgba, dw, dh) = decode_dib_to_rgba(&dib).unwrap();
        assert_eq!((dw, dh), (2, 2));
        assert_eq!(&rgba[0..4], &[30, 20, 10, 255]);
    }

    #[test]
    fn password_manager_detection() {
        assert!(is_password_manager_app(Some("KeePassXC")));
        assert!(is_password_manager_app(Some("1Password")));
        assert!(!is_password_manager_app(Some("Code")));
        assert!(!is_password_manager_app(None));
    }

    #[test]
    fn exact_sequence_self_write_filter() {
        assert!(should_ignore_seq(12, 10, true));
        assert!(should_ignore_seq(10, 10, false));
        // Rapid consecutive user copy increments sequence number -> MUST be captured!
        assert!(!should_ignore_seq(11, 10, false));
        assert!(!should_ignore_seq(11, 0, false));
    }
}
