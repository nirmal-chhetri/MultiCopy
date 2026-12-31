use crate::capture::{decode_png_to_rgba, rgba_to_bgra};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
    D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWCP_ROUND, DWMSBT_TRANSIENTWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::Controls::MARGINS;

pub const MAX_THUMB_CACHE: usize = 24;

pub struct D2dContext {
    pub factory: ID2D1Factory,
    pub dwrite: IDWriteFactory,
    pub fmt_body: IDWriteTextFormat,
    pub fmt_body_medium: IDWriteTextFormat,
    pub fmt_small: IDWriteTextFormat,
    pub fmt_small_center: IDWriteTextFormat,
    pub fmt_badge: IDWriteTextFormat,
    pub fmt_title: IDWriteTextFormat,
}

impl D2dContext {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|e| format!("D2D1CreateFactory: {e}"))?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("DWriteCreateFactory: {e}"))?;

            // Segoe UI Variable Text ships on Windows 11; DirectWrite falls back cleanly to Segoe UI if absent.
            let family = "Segoe UI Variable Text";
            let fmt_body = make_format(
                &dwrite,
                family,
                13.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                false,
            )?;
            let fmt_body_medium = make_format(
                &dwrite,
                family,
                13.0,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;
            let fmt_small = make_format(
                &dwrite,
                family,
                11.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;
            let fmt_small_center = make_format(
                &dwrite,
                family,
                11.5,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;
            let fmt_badge = make_format(
                &dwrite,
                family,
                10.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;
            let fmt_title = make_format(
                &dwrite,
                family,
                13.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;
            Ok(Self {
                factory,
                dwrite,
                fmt_body,
                fmt_body_medium,
                fmt_small,
                fmt_small_center,
                fmt_badge,
                fmt_title,
            })
        }
    }

    pub fn create_hwnd_target(
        &self,
        hwnd: HWND,
        width_px: u32,
        height_px: u32,
        dpi: f32,
    ) -> Result<ID2D1HwndRenderTarget, String> {
        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            // Software D2D avoids loading d3d11.dll/dxgi.dll/GPU UMDs (~25-35 MB + 15+ threads)
            // while DWM still composites real Windows 11 Acrylic glass behind the premultiplied surface.
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi,
            dpiY: dpi,
            ..Default::default()
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U {
                width: width_px.max(1),
                height: height_px.max(1),
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        unsafe {
            let rt = self
                .factory
                .CreateHwndRenderTarget(&rt_props, &hwnd_props)
                .map_err(|e| format!("CreateHwndRenderTarget: {e}"))?;
            // Critical over transparent DWM Acrylic: ClearType glitches on alpha surfaces; use grayscale AA.
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            Ok(rt)
        }
    }

    pub fn measure_text_width(&self, text: &str, format: &IDWriteTextFormat) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(layout): Result<IDWriteTextLayout, _> =
                self.dwrite.CreateTextLayout(&wide, format, 4000.0, 40.0)
            else {
                return 0.0;
            };
            let mut metrics = Default::default();
            if layout.GetMetrics(&mut metrics).is_ok() {
                metrics.widthIncludingTrailingWhitespace
            } else {
                0.0
            }
        }
    }
}

unsafe fn make_format(
    dwrite: &IDWriteFactory,
    family: &str,
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    h_align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
    v_align: windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT,
    no_wrap: bool,
) -> Result<IDWriteTextFormat, String> {
    let fam_w: Vec<u16> = family.encode_utf16().chain(std::iter::once(0)).collect();
    let loc_w: Vec<u16> = "en-us\0".encode_utf16().collect();
    let fmt = dwrite
        .CreateTextFormat(
            PCWSTR(fam_w.as_ptr()),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            PCWSTR(loc_w.as_ptr()),
        )
        .map_err(|e| format!("CreateTextFormat: {e}"))?;
    let _ = fmt.SetTextAlignment(h_align);
    let _ = fmt.SetParagraphAlignment(v_align);
    let _ = fmt.SetWordWrapping(if no_wrap {
        DWRITE_WORD_WRAPPING_NO_WRAP
    } else {
        DWRITE_WORD_WRAPPING_WRAP
    });
    if let Ok(ellipsis) = dwrite.CreateEllipsisTrimmingSign(&fmt) {
        let trim = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        let _ = fmt.SetTrimming(&trim, &ellipsis);
    }
    Ok(fmt)
}

pub fn apply_acrylic_glass(hwnd: HWND, is_dark: bool) {
    unsafe {
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

        let dark_val: u32 = if is_dark { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const _ as *const _,
            std::mem::size_of::<u32>() as u32,
        );

        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );

        let backdrop = DWMSBT_TRANSIENTWINDOW;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const _ as *const _,
            std::mem::size_of_val(&backdrop) as u32,
        );
    }
}

pub fn create_bitmap_from_bgra(
    rt: &ID2D1HwndRenderTarget,
    bgra: &[u8],
    width: u32,
    height: u32,
) -> Option<ID2D1Bitmap> {
    let expected = (width as usize) * (height as usize) * 4;
    if width == 0 || height == 0 || bgra.len() < expected {
        return None;
    }
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    unsafe {
        rt.CreateBitmap(
            D2D_SIZE_U { width, height },
            Some(bgra.as_ptr() as *const _),
            width * 4,
            &props,
        )
        .ok()
    }
}

pub fn premultiply_bgra(bgra: &mut [u8]) {
    for px in bgra.chunks_exact_mut(4) {
        let a = px[3] as u16;
        if a < 255 {
            px[0] = ((px[0] as u16 * a + 127) / 255) as u8;
            px[1] = ((px[1] as u16 * a + 127) / 255) as u8;
            px[2] = ((px[2] as u16 * a + 127) / 255) as u8;
        }
    }
}

/// Bounded LRU thumbnail bitmap cache; cleared whenever palette hides to keep idle RAM near zero.
pub struct ThumbCache {
    map: HashMap<String, ID2D1Bitmap>,
    order: VecDeque<String>,
    max_entries: usize,
}

impl ThumbCache {
    pub fn new(max_entries: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            max_entries: max_entries.max(4),
        }
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }

    pub fn get_or_load(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        thumbs_dir: &Path,
        rel_path: &str,
    ) -> Option<ID2D1Bitmap> {
        if let Some(bm) = self.map.get(rel_path) {
            self.order.retain(|k| k != rel_path);
            self.order.push_back(rel_path.to_string());
            return Some(bm.clone());
        }
        let bytes = std::fs::read(thumbs_dir.join(rel_path)).ok()?;
        let (rgba, w, h) = decode_png_to_rgba(&bytes).ok()?;
        let mut bgra = rgba_to_bgra(&rgba);
        premultiply_bgra(&mut bgra);
        let bm = create_bitmap_from_bgra(rt, &bgra, w, h)?;

        if self.map.len() >= self.max_entries {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            }
        }
        self.order.push_back(rel_path.to_string());
        self.map.insert(rel_path.to_string(), bm.clone());
        Some(bm)
    }
}

// ---- Drawing primitives ----

pub fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: l,
        top: t,
        right: r,
        bottom: b,
    }
}

pub fn rrect(l: f32, t: f32, r: f32, b: f32, rad: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: rect(l, t, r, b),
        radiusX: rad,
        radiusY: rad,
    }
}

pub fn fill_round_rect(rt: &ID2D1RenderTarget, r: D2D1_ROUNDED_RECT, color: D2D1_COLOR_F) {
    unsafe {
        if let Ok(brush) = rt.CreateSolidColorBrush(&color, None) {
            rt.FillRoundedRectangle(&r, &brush);
        }
    }
}

pub fn stroke_round_rect(
    rt: &ID2D1RenderTarget,
    r: D2D1_ROUNDED_RECT,
    color: D2D1_COLOR_F,
    width: f32,
) {
    unsafe {
        if let Ok(brush) = rt.CreateSolidColorBrush(&color, None) {
            rt.DrawRoundedRectangle(&r, &brush, width, None);
        }
    }
}

pub fn draw_line(
    rt: &ID2D1RenderTarget,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    color: D2D1_COLOR_F,
    width: f32,
) {
    unsafe {
        if let Ok(brush) = rt.CreateSolidColorBrush(&color, None) {
            rt.DrawLine(
                D2D_POINT_2F { x: x0, y: y0 },
                D2D_POINT_2F { x: x1, y: y1 },
                &brush,
                width,
                None,
            );
        }
    }
}

pub fn draw_text(
    rt: &ID2D1RenderTarget,
    text: &str,
    format: &IDWriteTextFormat,
    bounds: D2D_RECT_F,
    color: D2D1_COLOR_F,
) {
    if text.is_empty() {
        return;
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        if let Ok(brush) = rt.CreateSolidColorBrush(&color, None) {
            rt.DrawText(
                &wide,
                format,
                &bounds,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                Default::default(),
            );
        }
    }
}

// ---- Minimal crisp vector icons ----

pub fn icon_search(rt: &ID2D1RenderTarget, cx: f32, cy: f32, color: D2D1_COLOR_F) {
    unsafe {
        if let Ok(brush) = rt.CreateSolidColorBrush(&color, None) {
            let ellipse = windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                point: D2D_POINT_2F {
                    x: cx - 1.5,
                    y: cy - 1.5,
                },
                radiusX: 5.0,
                radiusY: 5.0,
            };
            rt.DrawEllipse(&ellipse, &brush, 1.4, None);
            rt.DrawLine(
                D2D_POINT_2F {
                    x: cx + 2.2,
                    y: cy + 2.2,
                },
                D2D_POINT_2F {
                    x: cx + 6.0,
                    y: cy + 6.0,
                },
                &brush,
                1.5,
                None,
            );
        }
    }
}

pub fn icon_pin(rt: &ID2D1RenderTarget, cx: f32, cy: f32, color: D2D1_COLOR_F, filled: bool) {
    let head = rrect(cx - 4.0, cy - 5.5, cx + 4.0, cy - 1.0, 1.5);
    if filled {
        fill_round_rect(rt, head, color);
    } else {
        stroke_round_rect(rt, head, color, 1.2);
    }
    draw_line(rt, cx - 5.0, cy - 0.5, cx + 5.0, cy - 0.5, color, 1.3);
    draw_line(rt, cx, cy - 0.5, cx, cy + 5.8, color, 1.3);
}

pub fn icon_plus(rt: &ID2D1RenderTarget, cx: f32, cy: f32, color: D2D1_COLOR_F) {
    draw_line(rt, cx - 4.5, cy, cx + 4.5, cy, color, 1.4);
    draw_line(rt, cx, cy - 4.5, cx, cy + 4.5, color, 1.4);
}

pub fn icon_check(rt: &ID2D1RenderTarget, cx: f32, cy: f32, color: D2D1_COLOR_F) {
    draw_line(rt, cx - 4.5, cy + 0.3, cx - 1.2, cy + 3.6, color, 1.5);
    draw_line(rt, cx - 1.2, cy + 3.6, cx + 4.8, cy - 3.2, color, 1.5);
}

pub fn icon_trash(rt: &ID2D1RenderTarget, cx: f32, cy: f32, color: D2D1_COLOR_F) {
    draw_line(rt, cx - 4.5, cy - 3.5, cx + 4.5, cy - 3.5, color, 1.2);
    draw_line(rt, cx - 2.0, cy - 5.3, cx + 2.0, cy - 5.3, color, 1.2);
    stroke_round_rect(rt, rrect(cx - 3.5, cy - 3.2, cx + 3.5, cy + 4.8, 1.0), color, 1.2);
    draw_line(rt, cx - 1.2, cy - 1.2, cx - 1.2, cy + 2.6, color, 1.0);
    draw_line(rt, cx + 1.2, cy - 1.2, cx + 1.2, cy + 2.6, color, 1.0);
}

pub fn icon_snip(rt: &ID2D1RenderTarget, cx: f32, cy: f32, color: D2D1_COLOR_F) {
    let s = 5.0;
    // Four minimal viewfinder corners
    draw_line(rt, cx - s, cy - s, cx - s + 3.2, cy - s, color, 1.4);
    draw_line(rt, cx - s, cy - s, cx - s, cy - s + 3.2, color, 1.4);
    draw_line(rt, cx + s, cy - s, cx + s - 3.2, cy - s, color, 1.4);
    draw_line(rt, cx + s, cy - s, cx + s, cy - s + 3.2, color, 1.4);
    draw_line(rt, cx - s, cy + s, cx - s + 3.2, cy + s, color, 1.4);
    draw_line(rt, cx - s, cy + s, cx - s, cy + s - 3.2, color, 1.4);
    draw_line(rt, cx + s, cy + s, cx + s - 3.2, cy + s, color, 1.4);
    draw_line(rt, cx + s, cy + s, cx + s, cy + s - 3.2, color, 1.4);
}
