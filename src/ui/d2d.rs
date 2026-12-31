use crate::capture::{decode_png_to_rgba, rgba_to_bgra};
use crate::theme::{with_alpha, Theme};
use std::collections::{HashMap, VecDeque};
use std::mem::ManuallyDrop;
use std::path::Path;
use windows::core::{Interface, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
    D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1BitmapBrush, ID2D1Factory, ID2D1Geometry,
    ID2D1HwndRenderTarget, ID2D1RenderTarget, ID2D1StrokeStyle,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_BRUSH_PROPERTIES,
    D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_BITMAP_PROPERTIES,
    D2D1_BRUSH_PROPERTIES, D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_EXTEND_MODE_WRAP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_GAMMA_2_2, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_LAYER_OPTIONS_NONE,
    D2D1_LAYER_PARAMETERS, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_LINE_JOIN_ROUND,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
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
    DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::Controls::MARGINS;

pub const MAX_THUMB_CACHE: usize = 24;

pub struct D2dContext {
    pub factory: ID2D1Factory,
    pub dwrite: IDWriteFactory,
    pub round_stroke: ID2D1StrokeStyle,
    pub fmt_body: IDWriteTextFormat,
    pub fmt_row_title: IDWriteTextFormat,
    pub fmt_small: IDWriteTextFormat,
    pub fmt_small_center: IDWriteTextFormat,
    pub fmt_badge: IDWriteTextFormat,
    pub fmt_title: IDWriteTextFormat,
    pub fmt_mono: IDWriteTextFormat,
    pub fmt_mono_small: IDWriteTextFormat,
}

impl D2dContext {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|e| format!("D2D1CreateFactory: {e}"))?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("DWriteCreateFactory: {e}"))?;

            let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            };
            let round_stroke = factory
                .CreateStrokeStyle(&stroke_props, None)
                .map_err(|e| format!("CreateStrokeStyle: {e}"))?;

            let ui = "Segoe UI Variable Text";
            let mono = "Cascadia Mono";

            let fmt_body = make_format(
                &dwrite,
                ui,
                12.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                false,
            )?;
            let fmt_row_title = make_format(
                &dwrite,
                ui,
                12.5,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;
            let fmt_small = make_format(
                &dwrite,
                ui,
                11.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;
            let fmt_small_center = make_format(
                &dwrite,
                ui,
                11.5,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;
            let fmt_badge = make_format(
                &dwrite,
                ui,
                10.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;
            let fmt_title = make_format(
                &dwrite,
                ui,
                14.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;
            let fmt_mono = make_format(
                &dwrite,
                mono,
                11.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                false,
            )?;
            let fmt_mono_small = make_format(
                &dwrite,
                mono,
                10.0,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            )?;
            Ok(Self {
                factory,
                dwrite,
                round_stroke,
                fmt_body,
                fmt_row_title,
                fmt_small,
                fmt_small_center,
                fmt_badge,
                fmt_title,
                fmt_mono,
                fmt_mono_small,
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

        // Hide Windows 11's flat gray OS border so our prismatic specular bevel is the pure edge.
        let no_border = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &no_border as *const _ as *const _,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

/// Generates a tiny 128×128 tileable monochromatic satin frosted grain brush (~64 KB VRAM/RAM).
pub fn create_frosted_noise_brush(
    rt: &ID2D1HwndRenderTarget,
    opacity: f32,
) -> Option<ID2D1BitmapBrush> {
    const N: u32 = 128;
    let mut bgra = vec![0u8; (N * N * 4) as usize];
    let mut seed: u32 = 0x9E37_79B9;
    for px in bgra.chunks_exact_mut(4) {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let v = (seed & 0xFF) as u8;
        // Balanced bright/dark micro-speckles prevent banding and add tactile glass grain.
        if v >= 128 {
            let a = ((v - 128) as u16 * 2).min(255) as u8;
            // Premultiplied white grain
            px[0] = a;
            px[1] = a;
            px[2] = a;
            px[3] = a;
        } else {
            let a = ((127 - v) as u16 * 2).min(255) as u8;
            // Premultiplied dark micro-pore
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
            px[3] = a / 2;
        }
    }
    let bitmap = create_bitmap_from_bgra(rt, &bgra, N, N)?;
    let bmp_props = D2D1_BITMAP_BRUSH_PROPERTIES {
        extendModeX: D2D1_EXTEND_MODE_WRAP,
        extendModeY: D2D1_EXTEND_MODE_WRAP,
        interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
    };
    let brush_props = D2D1_BRUSH_PROPERTIES {
        opacity: opacity.clamp(0.0, 0.15),
        transform: Matrix3x2::identity(),
    };
    unsafe {
        rt.CreateBitmapBrush(&bitmap, Some(&bmp_props), Some(&brush_props))
            .ok()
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

pub fn load_png_bitmap(rt: &ID2D1HwndRenderTarget, path: &Path) -> Option<ID2D1Bitmap> {
    let bytes = std::fs::read(path).ok()?;
    let (rgba, w, h) = decode_png_to_rgba(&bytes).ok()?;
    let mut bgra = rgba_to_bgra(&rgba);
    premultiply_bgra(&mut bgra);
    create_bitmap_from_bgra(rt, &bgra, w, h)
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
        let bm = load_png_bitmap(rt, &thumbs_dir.join(rel_path))?;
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

/// Renders a Windows 11 Fluent Design 2 top-lit specular border using a vertical linear gradient.
pub fn stroke_specular_round_rect(
    rt: &ID2D1RenderTarget,
    r: D2D1_ROUNDED_RECT,
    top_color: D2D1_COLOR_F,
    bottom_color: D2D1_COLOR_F,
    width: f32,
) {
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: top_color,
        },
        D2D1_GRADIENT_STOP {
            position: 0.35,
            color: D2D1_COLOR_F {
                r: top_color.r * 0.5 + bottom_color.r * 0.5,
                g: top_color.g * 0.5 + bottom_color.g * 0.5,
                b: top_color.b * 0.5 + bottom_color.b * 0.5,
                a: top_color.a * 0.45 + bottom_color.a * 0.55,
            },
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: bottom_color,
        },
    ];
    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: D2D_POINT_2F {
            x: r.rect.left,
            y: r.rect.top,
        },
        endPoint: D2D_POINT_2F {
            x: r.rect.left,
            y: r.rect.bottom,
        },
    };
    unsafe {
        let Ok(collection) =
            rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        else {
            return;
        };
        if let Ok(brush) = rt.CreateLinearGradientBrush(&props, None, &collection) {
            rt.DrawRoundedRectangle(&r, &brush, width, None);
        }
    }
}

/// 7-pass optical Liquid Glass panel rendered over native Windows 11 DWM Acrylic blur:
/// 1) 135° crystal body glaze
/// 2) Top-left overhead radial caustic bloom
/// 3) Bottom-right refracted accent bounce
/// 4) Tileable monochromatic satin frost micro-grain
/// 5) Optional interactive pointer-tracking specular shimmer
/// 6) Inner volumetric Fresnel glow + grounding shadow + top hairline highlight
/// 7) 5-stop 135° prismatic specular outer bevel
pub fn draw_liquid_glass_panel(
    rt: &ID2D1RenderTarget,
    outer: D2D1_ROUNDED_RECT,
    t: &Theme,
    noise_brush: Option<&ID2D1BitmapBrush>,
    cursor_pos: Option<(f32, f32)>,
) {
    let l = outer.rect.left;
    let top = outer.rect.top;
    let r = outer.rect.right;
    let b = outer.rect.bottom;
    let w = (r - l).max(1.0);
    let h = (b - top).max(1.0);
    let transparent = D2D1_COLOR_F {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    };

    unsafe {
        // Pass 1: Diagonal 135° crystal body glaze
        let body_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: t.glass_top,
            },
            D2D1_GRADIENT_STOP {
                position: 0.36,
                color: t.glass_mid,
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: t.glass_bot,
            },
        ];
        let diag_props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: D2D_POINT_2F { x: l, y: top },
            endPoint: D2D_POINT_2F { x: r, y: b },
        };
        if let Ok(col) =
            rt.CreateGradientStopCollection(&body_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            if let Ok(brush) = rt.CreateLinearGradientBrush(&diag_props, None, &col) {
                rt.FillRoundedRectangle(&outer, &brush);
            }
        }

        // Pass 2a: Top-left overhead radial specular caustic bloom
        let caustic_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: t.glass_caustic,
            },
            D2D1_GRADIENT_STOP {
                position: 0.48,
                color: with_alpha(t.glass_caustic, t.glass_caustic.a * 0.22),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: with_alpha(t.glass_caustic, 0.0),
            },
        ];
        let caustic_props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
            center: D2D_POINT_2F {
                x: l + w * 0.26,
                y: top - h * 0.06,
            },
            gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
            radiusX: w * 0.72,
            radiusY: h * 0.54,
        };
        if let Ok(col) =
            rt.CreateGradientStopCollection(&caustic_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            if let Ok(brush) = rt.CreateRadialGradientBrush(&caustic_props, None, &col) {
                rt.FillRoundedRectangle(&outer, &brush);
            }
        }

        // Pass 2b: Subtle bottom-right refracted accent bounce
        let bounce_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: t.glass_bounce,
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: with_alpha(t.glass_bounce, 0.0),
            },
        ];
        let bounce_props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
            center: D2D_POINT_2F {
                x: l + w * 0.86,
                y: top + h * 1.04,
            },
            gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
            radiusX: w * 0.58,
            radiusY: h * 0.44,
        };
        if let Ok(col) =
            rt.CreateGradientStopCollection(&bounce_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            if let Ok(brush) = rt.CreateRadialGradientBrush(&bounce_props, None, &col) {
                rt.FillRoundedRectangle(&outer, &brush);
            }
        }

        // Pass 3: Tileable monochromatic satin frosted grain
        if let Some(nb) = noise_brush {
            rt.FillRoundedRectangle(&outer, nb);
        }

        // Pass 4: Interactive pointer-tracking specular shimmer
        if let Some((cx, cy)) = cursor_pos {
            let sheen_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: t.cursor_sheen,
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: with_alpha(t.cursor_sheen, 0.0),
                },
            ];
            let sheen_props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: D2D_POINT_2F { x: cx, y: cy },
                gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
                radiusX: 135.0,
                radiusY: 135.0,
            };
            if let Ok(col) =
                rt.CreateGradientStopCollection(&sheen_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            {
                if let Ok(brush) = rt.CreateRadialGradientBrush(&sheen_props, None, &col) {
                    rt.FillRoundedRectangle(&outer, &brush);
                }
            }
        }

        // Pass 5: Inner volumetric Fresnel glow + grounding shadow + top hairline micro-highlight
        let inner = rrect(l + 1.8, top + 1.8, r - 1.8, b - 1.8, (outer.radiusX - 1.6).max(2.0));
        let inner_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: t.glass_inner_glow,
            },
            D2D1_GRADIENT_STOP {
                position: 0.45,
                color: transparent,
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: t.glass_inner_shadow,
            },
        ];
        if let Ok(col) =
            rt.CreateGradientStopCollection(&inner_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            if let Ok(brush) = rt.CreateLinearGradientBrush(&diag_props, None, &col) {
                rt.DrawRoundedRectangle(&inner, &brush, 2.2, None);
            }
        }

        let hl_x0 = l + outer.radiusX;
        let hl_x1 = r - outer.radiusX;
        if hl_x1 > hl_x0 + 8.0 {
            let hl_color = with_alpha(t.specular_outer_top, t.specular_outer_top.a * 0.62);
            draw_glass_divider(rt, hl_x0, hl_x1, top + 1.0, hl_color);
        }

        // Pass 6: 5-stop 135° prismatic specular outer bevel
        let rim_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: t.specular_outer_top,
            },
            D2D1_GRADIENT_STOP {
                position: 0.24,
                color: with_alpha(t.specular_outer_top, t.specular_outer_top.a * 0.28),
            },
            D2D1_GRADIENT_STOP {
                position: 0.52,
                color: t.specular_outer_mid,
            },
            D2D1_GRADIENT_STOP {
                position: 0.80,
                color: with_alpha(t.specular_outer_bot, t.specular_outer_bot.a * 0.50),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: t.specular_outer_bot,
            },
        ];
        if let Ok(col) =
            rt.CreateGradientStopCollection(&rim_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            if let Ok(brush) = rt.CreateLinearGradientBrush(&diag_props, None, &col) {
                rt.DrawRoundedRectangle(&outer, &brush, 1.15, None);
            }
        }
    }
}

/// Nested translucent glass lens for selected cards, pills, search capsule, and CTA buttons.
pub fn draw_glass_lens(
    rt: &ID2D1RenderTarget,
    r: D2D1_ROUNDED_RECT,
    t: &Theme,
    tint: Option<D2D1_COLOR_F>,
    elevated: bool,
) {
    let base_fill = tint.unwrap_or(t.badge_bg);
    let top_fill = if t.is_dark {
        D2D1_COLOR_F {
            r: (base_fill.r + 0.14).min(1.0),
            g: (base_fill.g + 0.14).min(1.0),
            b: (base_fill.b + 0.16).min(1.0),
            a: (base_fill.a + if elevated { 0.055 } else { 0.025 }).min(0.95),
        }
    } else {
        D2D1_COLOR_F {
            r: (base_fill.r * 0.8 + 0.2).min(1.0),
            g: (base_fill.g * 0.8 + 0.2).min(1.0),
            b: (base_fill.b * 0.8 + 0.2).min(1.0),
            a: (base_fill.a + if elevated { 0.14 } else { 0.06 }).min(0.95),
        }
    };
    let bot_fill = D2D1_COLOR_F {
        a: (base_fill.a * 0.82).max(0.02),
        ..base_fill
    };
    let diag_props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: D2D_POINT_2F {
            x: r.rect.left,
            y: r.rect.top,
        },
        endPoint: D2D_POINT_2F {
            x: r.rect.right,
            y: r.rect.bottom,
        },
    };
    let fill_stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: top_fill,
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: bot_fill,
        },
    ];
    let rim_top = if elevated {
        t.specular_ctrl_top
    } else {
        with_alpha(t.specular_ctrl_top, t.specular_ctrl_top.a * 0.48)
    };
    let rim_bot = if elevated {
        t.specular_ctrl_bot
    } else {
        with_alpha(t.specular_ctrl_bot, t.specular_ctrl_bot.a * 0.45)
    };
    let rim_stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: rim_top,
        },
        D2D1_GRADIENT_STOP {
            position: 0.48,
            color: with_alpha(rim_top, rim_top.a * 0.22),
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: rim_bot,
        },
    ];
    unsafe {
        if let Ok(col) =
            rt.CreateGradientStopCollection(&fill_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            if let Ok(brush) = rt.CreateLinearGradientBrush(&diag_props, None, &col) {
                rt.FillRoundedRectangle(&r, &brush);
            }
        }
        if let Ok(col) =
            rt.CreateGradientStopCollection(&rim_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            if let Ok(brush) = rt.CreateLinearGradientBrush(&diag_props, None, &col) {
                rt.DrawRoundedRectangle(&r, &brush, if elevated { 0.9 } else { 0.7 }, None);
            }
        }
        if elevated {
            let hx0 = r.rect.left + r.radiusX;
            let hx1 = r.rect.right - r.radiusX;
            if hx1 > hx0 + 6.0 {
                draw_glass_divider(
                    rt,
                    hx0,
                    hx1,
                    r.rect.top + 0.9,
                    with_alpha(t.specular_ctrl_top, t.specular_ctrl_top.a * 0.55),
                );
            }
        }
    }
}

/// Fading horizontal light hairline that dissolves smoothly at both ends.
pub fn draw_glass_divider(
    rt: &ID2D1RenderTarget,
    x0: f32,
    x1: f32,
    y: f32,
    color: D2D1_COLOR_F,
) {
    let transparent = with_alpha(color, 0.0);
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: transparent,
        },
        D2D1_GRADIENT_STOP {
            position: 0.15,
            color,
        },
        D2D1_GRADIENT_STOP {
            position: 0.85,
            color,
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: transparent,
        },
    ];
    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: D2D_POINT_2F { x: x0, y },
        endPoint: D2D_POINT_2F { x: x1, y },
    };
    unsafe {
        let Ok(col) =
            rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        else {
            return;
        };
        if let Ok(brush) = rt.CreateLinearGradientBrush(&props, None, &col) {
            rt.DrawLine(
                D2D_POINT_2F { x: x0, y },
                D2D_POINT_2F { x: x1, y },
                &brush,
                1.0,
                None,
            );
        }
    }
}

/// Draws a bitmap clipped smoothly to a rounded rectangle using Direct2D geometric mask layer.
pub fn draw_bitmap_rounded(
    factory: &ID2D1Factory,
    rt: &ID2D1RenderTarget,
    bitmap: &ID2D1Bitmap,
    dst: D2D_RECT_F,
    radius: f32,
    interpolation: windows::Win32::Graphics::Direct2D::D2D1_BITMAP_INTERPOLATION_MODE,
) {
    let rr = D2D1_ROUNDED_RECT {
        rect: dst,
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        let Ok(rounded_geo) = factory.CreateRoundedRectangleGeometry(&rr) else {
            rt.DrawBitmap(bitmap, Some(&dst), 1.0, interpolation, None);
            return;
        };
        let Ok(geo) = rounded_geo.cast::<ID2D1Geometry>() else {
            rt.DrawBitmap(bitmap, Some(&dst), 1.0, interpolation, None);
            return;
        };
        let Ok(layer) = rt.CreateLayer(None) else {
            rt.DrawBitmap(bitmap, Some(&dst), 1.0, interpolation, None);
            return;
        };
        let mut params = D2D1_LAYER_PARAMETERS {
            contentBounds: dst,
            geometricMask: ManuallyDrop::new(Some(geo)),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: 1.0,
            opacityBrush: ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS_NONE,
        };
        rt.PushLayer(&params, &layer);
        rt.DrawBitmap(bitmap, Some(&dst), 1.0, interpolation, None);
        rt.PopLayer();
        // Release the ManuallyDrop COM references cleanly.
        ManuallyDrop::drop(&mut params.geometricMask);
        ManuallyDrop::drop(&mut params.opacityBrush);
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
    draw_line_styled(rt, x0, y0, x1, y1, color, width, None);
}

#[allow(clippy::too_many_arguments)]
pub fn draw_line_styled(
    rt: &ID2D1RenderTarget,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    color: D2D1_COLOR_F,
    width: f32,
    style: Option<&ID2D1StrokeStyle>,
) {
    unsafe {
        if let Ok(brush) = rt.CreateSolidColorBrush(&color, None) {
            rt.DrawLine(
                D2D_POINT_2F { x: x0, y: y0 },
                D2D_POINT_2F { x: x1, y: y1 },
                &brush,
                width,
                style,
            );
        }
    }
}

pub fn fill_circle(rt: &ID2D1RenderTarget, cx: f32, cy: f32, rad: f32, color: D2D1_COLOR_F) {
    unsafe {
        if let Ok(brush) = rt.CreateSolidColorBrush(&color, None) {
            let e = D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: rad,
                radiusY: rad,
            };
            rt.FillEllipse(&e, &brush);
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

// ---- Minimal crisp round-capped vector icons ----

pub fn icon_search(
    rt: &ID2D1RenderTarget,
    style: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    color: D2D1_COLOR_F,
) {
    unsafe {
        if let Ok(brush) = rt.CreateSolidColorBrush(&color, None) {
            let e = D2D1_ELLIPSE {
                point: D2D_POINT_2F {
                    x: cx - 1.5,
                    y: cy - 1.5,
                },
                radiusX: 4.8,
                radiusY: 4.8,
            };
            rt.DrawEllipse(&e, &brush, 1.45, style);
            rt.DrawLine(
                D2D_POINT_2F {
                    x: cx + 2.1,
                    y: cy + 2.1,
                },
                D2D_POINT_2F {
                    x: cx + 5.6,
                    y: cy + 5.6,
                },
                &brush,
                1.55,
                style,
            );
        }
    }
}

pub fn icon_pin(
    rt: &ID2D1RenderTarget,
    style: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    color: D2D1_COLOR_F,
    filled: bool,
) {
    let head = rrect(cx - 3.4, cy - 5.0, cx + 3.4, cy - 0.8, 1.3);
    if filled {
        fill_round_rect(rt, head, color);
    } else {
        stroke_round_rect(rt, head, color, 1.25);
    }
    draw_line_styled(rt, cx - 4.5, cy - 0.4, cx + 4.5, cy - 0.4, color, 1.3, Some(style));
    draw_line_styled(rt, cx, cy - 0.4, cx, cy + 5.4, color, 1.3, Some(style));
}

pub fn icon_plus(
    rt: &ID2D1RenderTarget,
    style: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    color: D2D1_COLOR_F,
) {
    draw_line_styled(rt, cx - 4.0, cy, cx + 4.0, cy, color, 1.45, Some(style));
    draw_line_styled(rt, cx, cy - 4.0, cx, cy + 4.0, color, 1.45, Some(style));
}

pub fn icon_check(
    rt: &ID2D1RenderTarget,
    style: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    color: D2D1_COLOR_F,
) {
    draw_line_styled(rt, cx - 4.0, cy + 0.4, cx - 1.0, cy + 3.4, color, 1.55, Some(style));
    draw_line_styled(rt, cx - 1.0, cy + 3.4, cx + 4.4, cy - 2.9, color, 1.55, Some(style));
}

pub fn icon_close(
    rt: &ID2D1RenderTarget,
    style: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    color: D2D1_COLOR_F,
) {
    let s = 3.6;
    draw_line_styled(rt, cx - s, cy - s, cx + s, cy + s, color, 1.4, Some(style));
    draw_line_styled(rt, cx + s, cy - s, cx - s, cy + s, color, 1.4, Some(style));
}

pub fn icon_snip(
    rt: &ID2D1RenderTarget,
    style: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    color: D2D1_COLOR_F,
) {
    let s = 5.0;
    let l = 3.0;
    draw_line_styled(rt, cx - s, cy - s, cx - s + l, cy - s, color, 1.4, Some(style));
    draw_line_styled(rt, cx - s, cy - s, cx - s, cy - s + l, color, 1.4, Some(style));
    draw_line_styled(rt, cx + s, cy - s, cx + s - l, cy - s, color, 1.4, Some(style));
    draw_line_styled(rt, cx + s, cy - s, cx + s, cy - s + l, color, 1.4, Some(style));
    draw_line_styled(rt, cx - s, cy + s, cx - s + l, cy + s, color, 1.4, Some(style));
    draw_line_styled(rt, cx - s, cy + s, cx - s, cy + s - l, color, 1.4, Some(style));
    draw_line_styled(rt, cx + s, cy + s, cx + s - l, cy + s, color, 1.4, Some(style));
    draw_line_styled(rt, cx + s, cy + s, cx + s, cy + s - l, color, 1.4, Some(style));
}

pub fn icon_folder(
    rt: &ID2D1RenderTarget,
    style: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    color: D2D1_COLOR_F,
) {
    draw_line_styled(rt, cx - 5.0, cy - 2.3, cx - 1.0, cy - 2.3, color, 1.25, Some(style));
    draw_line_styled(rt, cx - 5.0, cy - 2.3, cx - 4.2, cy - 4.2, color, 1.25, Some(style));
    draw_line_styled(rt, cx - 4.2, cy - 4.2, cx - 1.2, cy - 4.2, color, 1.25, Some(style));
    stroke_round_rect(rt, rrect(cx - 5.3, cy - 2.0, cx + 5.3, cy + 4.4, 1.3), color, 1.25);
}

pub fn icon_image(rt: &ID2D1RenderTarget, cx: f32, cy: f32, color: D2D1_COLOR_F) {
    stroke_round_rect(rt, rrect(cx - 5.3, cy - 4.3, cx + 5.3, cy + 4.3, 1.5), color, 1.25);
    fill_circle(rt, cx - 2.3, cy - 1.5, 1.05, color);
    draw_line(rt, cx - 4.2, cy + 3.0, cx - 1.0, cy - 0.1, color, 1.15);
    draw_line(rt, cx - 1.0, cy - 0.1, cx + 1.1, cy + 1.9, color, 1.15);
    draw_line(rt, cx + 1.1, cy + 1.9, cx + 2.9, cy + 0.3, color, 1.15);
    draw_line(rt, cx + 2.9, cy + 0.3, cx + 4.4, cy + 3.0, color, 1.15);
}

pub fn icon_ocr(
    rt: &ID2D1RenderTarget,
    style: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    color: D2D1_COLOR_F,
) {
    draw_line_styled(rt, cx - 4.0, cy - 3.6, cx + 4.0, cy - 3.6, color, 1.5, Some(style));
    draw_line_styled(rt, cx, cy - 3.6, cx, cy + 4.2, color, 1.5, Some(style));
    draw_line_styled(rt, cx - 2.0, cy + 4.2, cx + 2.0, cy + 4.2, color, 1.3, Some(style));
}

pub fn icon_tag(
    rt: &ID2D1RenderTarget,
    style: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    color: D2D1_COLOR_F,
    filled: bool,
) {
    // Minimal crisp bookmark/tag outline with top-left pinhole dot
    let pts = [
        (cx - 4.8, cy - 3.8),
        (cx - 0.3, cy - 3.8),
        (cx + 4.8, cy + 1.1),
        (cx + 1.2, cy + 4.7),
        (cx - 4.8, cy - 0.2),
    ];
    if filled {
        let tag_body = rrect(cx - 4.8, cy - 3.5, cx + 4.8, cy + 3.5, 2.2);
        fill_round_rect(rt, tag_body, color);
        fill_circle(rt, cx - 2.2, cy, 1.0, D2D1_COLOR_F { r: 0.08, g: 0.09, b: 0.12, a: 0.85 });
    } else {
        for i in 0..pts.len() {
            let (x0, y0) = pts[i];
            let (x1, y1) = pts[(i + 1) % pts.len()];
            draw_line_styled(rt, x0, y0, x1, y1, color, 1.25, Some(style));
        }
        fill_circle(rt, cx - 2.4, cy - 1.6, 0.9, color);
    }
}

pub fn icon_layers(
    rt: &ID2D1RenderTarget,
    style: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    color: D2D1_COLOR_F,
    active: bool,
) {
    // Stacked window / always-on-top indicator
    let back = rrect(cx - 2.2, cy - 4.8, cx + 5.2, cy + 2.0, 1.5);
    stroke_round_rect(rt, back, color, 1.15);
    let front = rrect(cx - 5.2, cy - 2.0, cx + 2.2, cy + 4.8, 1.5);
    if active {
        fill_round_rect(rt, front, color);
    } else {
        stroke_round_rect(rt, front, color, 1.25);
        draw_line_styled(rt, cx - 3.0, cy + 0.3, cx, cy + 0.3, color, 1.0, Some(style));
    }
}

pub fn icon_edit(
    rt: &ID2D1RenderTarget,
    style: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    color: D2D1_COLOR_F,
) {
    draw_line_styled(rt, cx - 4.0, cy + 4.0, cx + 3.6, cy - 3.6, color, 1.45, Some(style));
    draw_line_styled(rt, cx - 4.6, cy + 4.6, cx - 2.4, cy + 3.8, color, 1.2, Some(style));
    draw_line_styled(rt, cx + 1.8, cy - 4.2, cx + 4.2, cy - 1.8, color, 1.25, Some(style));
}
