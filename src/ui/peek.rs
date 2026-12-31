use crate::capture::{decode_png_to_rgba, rgba_to_bgra};
use crate::model::{AppEvent, ClipItem, ClipKind};
use crate::theme::{rgba, with_alpha, Theme};
use crate::ui::d2d::{
    apply_acrylic_glass, create_frosted_noise_brush, draw_bitmap_rounded, draw_glass_divider,
    draw_glass_lens, draw_liquid_glass_panel, draw_text, fill_round_rect, icon_close,
    icon_edit, rect, rrect, stroke_round_rect, D2dContext,
};
use std::path::PathBuf;
use std::rc::Rc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1BitmapBrush, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, GetMonitorInfoW,
    MonitorFromPoint, SetBkColor, SetTextColor, ValidateRect, CLEARTYPE_QUALITY,
    DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, HBRUSH, HDC, HFONT, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_CONTROL, VK_ESCAPE,
    VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW,
    GetWindowTextLengthW, GetWindowTextW, LoadCursorW, RegisterClassW, SendMessageW,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    CREATESTRUCTW, ES_AUTOVSCROLL, ES_MULTILINE, ES_WANTRETURN, GWLP_USERDATA, GWLP_WNDPROC,
    HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, MA_ACTIVATE, MA_NOACTIVATE, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SW_HIDE, SW_SHOW, WM_CHAR, WM_CREATE, WM_CTLCOLOREDIT, WM_DESTROY,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT,
    WM_SETFONT, WM_USER, WNDCLASSW, WNDPROC, WS_CHILD, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP, WS_VISIBLE, WS_VSCROLL,
};

const PEEK_CLASS: &str = "MultiCopyPeekWindow";
const PEEK_W_DIP: f32 = 360.0;
const PEEK_HEADER_H: f32 = 44.0;
const PEEK_FOOTER_H: f32 = 46.0;
const WM_PEEK_SAVE: u32 = WM_USER + 11;
const WM_PEEK_CANCEL: u32 = WM_USER + 12;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

static mut ORIG_EDIT_PROC: WNDPROC = None;

#[derive(Clone)]
enum PeekMode {
    Preview(ClipItem),
    Editor {
        edit_id: Option<i64>,
        category: Option<String>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PeekHit {
    Close,
    Paste,
    CopyOcr,
    Edit,
    Save,
    Cancel,
}

pub struct PeekWindow {
    hwnd: HWND,
    edit_hwnd: HWND,
    edit_font: HFONT,
    edit_bg_brush: HBRUSH,
    d2d: Rc<D2dContext>,
    rt: Option<ID2D1HwndRenderTarget>,
    noise_brush: Option<ID2D1BitmapBrush>,
    cursor_pos: Option<(f32, f32)>,
    tracking_leave: bool,
    preview_bitmap: Option<(i64, ID2D1Bitmap, u32, u32)>,
    blobs_dir: PathBuf,
    theme: Theme,
    dpi: f32,
    width_dip: f32,
    height_dip: f32,
    always_on_top: bool,
    visible: bool,
    mode: Option<PeekMode>,
    hover: Option<PeekHit>,
    scroll_y: f32,
    max_scroll_y: f32,
    on_event: Box<dyn FnMut(AppEvent)>,
}

impl PeekWindow {
    pub fn new(
        d2d: Rc<D2dContext>,
        blobs_dir: PathBuf,
        theme: Theme,
        always_on_top: bool,
        on_event: Box<dyn FnMut(AppEvent)>,
    ) -> Result<Box<Self>, String> {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let class_w: Vec<u16> = PEEK_CLASS
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(peek_wndproc),
                hInstance: hinst,
                lpszClassName: PCWSTR(class_w.as_ptr()),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let bg_brush = make_editor_bg_brush(theme.is_dark);
            let mut win = Box::new(Self {
                hwnd: HWND::default(),
                edit_hwnd: HWND::default(),
                edit_font: HFONT::default(),
                edit_bg_brush: bg_brush,
                d2d,
                rt: None,
                noise_brush: None,
                cursor_pos: None,
                tracking_leave: false,
                preview_bitmap: None,
                blobs_dir,
                theme,
                dpi: 96.0,
                width_dip: PEEK_W_DIP,
                height_dip: 440.0,
                always_on_top,
                visible: false,
                mode: None,
                hover: None,
                scroll_y: 0.0,
                max_scroll_y: 0.0,
                on_event,
            });

            let hwnd = CreateWindowExW(
                if always_on_top {
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW
                } else {
                    WS_EX_TOOLWINDOW
                },
                PCWSTR(class_w.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                PEEK_W_DIP as i32,
                440,
                None,
                None,
                hinst,
                Some(win.as_mut() as *mut PeekWindow as *const _),
            )
            .map_err(|e| format!("CreateWindowExW peek: {e}"))?;

            win.hwnd = hwnd;
            apply_acrylic_glass(hwnd, theme.is_dark);
            win.dpi = GetDpiForWindow(hwnd).max(96) as f32;
            Ok(win)
        }
    }

    pub fn is_previewing(&self) -> bool {
        self.visible && matches!(self.mode, Some(PeekMode::Preview(_)))
    }

    pub fn set_always_on_top(&mut self, on_top: bool) {
        self.always_on_top = on_top;
        if self.visible {
            let z = if on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    z,
                    0,
                    0,
                    0,
                    0,
                    windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                        | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE
                        | SWP_NOACTIVATE,
                );
            }
        }
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        self.noise_brush = None;
        unsafe {
            if !self.edit_bg_brush.is_invalid() {
                let _ = DeleteObject(self.edit_bg_brush);
            }
            self.edit_bg_brush = make_editor_bg_brush(theme.is_dark);
        }
        apply_acrylic_glass(self.hwnd, theme.is_dark);
        if self.visible {
            if let Some(rt) = &self.rt {
                self.noise_brush = create_frosted_noise_brush(rt, self.theme.noise_opacity);
            }
            self.render();
        }
    }

    fn ensure_edit_control(&mut self) {
        if !self.edit_hwnd.0.is_null() {
            return;
        }
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let cls: Vec<u16> = "EDIT\0".encode_utf16().collect();
            let style = WS_CHILD
                | WS_VISIBLE
                | WS_VSCROLL
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                    (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32,
                );
            let Ok(eh) = CreateWindowExW(
                Default::default(),
                PCWSTR(cls.as_ptr()),
                PCWSTR::null(),
                style,
                14,
                52,
                332,
                332,
                self.hwnd,
                None,
                hinst,
                None,
            ) else {
                return;
            };
            self.edit_hwnd = eh;
            let font_px = -((13.0 * self.dpi / 96.0).round() as i32);
            let fam: Vec<u16> = "Segoe UI Variable Text\0".encode_utf16().collect();
            self.edit_font = CreateFontW(
                font_px,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET.0 as u32,
                OUT_DEFAULT_PRECIS.0 as u32,
                CLIP_DEFAULT_PRECIS.0 as u32,
                CLEARTYPE_QUALITY.0 as u32,
                (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                PCWSTR(fam.as_ptr()),
            );
            let _ = SendMessageW(eh, WM_SETFONT, WPARAM(self.edit_font.0 as usize), LPARAM(1));
            let prev = SetWindowLongPtrW(
                eh,
                GWLP_WNDPROC,
                edit_subclass_proc as *const () as usize as isize,
            );
            ORIG_EDIT_PROC = std::mem::transmute::<isize, WNDPROC>(prev);
        }
    }

    fn position_edit_control(&self) {
        if self.edit_hwnd.0.is_null() {
            return;
        }
        let scale = self.dpi / 96.0;
        let x = (14.0 * scale).round() as i32;
        let y = ((PEEK_HEADER_H + 10.0) * scale).round() as i32;
        let w = ((self.width_dip - 28.0) * scale).round() as i32;
        let h = ((self.height_dip - PEEK_HEADER_H - PEEK_FOOTER_H - 18.0) * scale).round() as i32;
        unsafe {
            let _ = SetWindowPos(self.edit_hwnd, None, x, y, w.max(60), h.max(60), SWP_NOACTIVATE);
        }
    }

    fn dock_beside_palette(&mut self, pal_rect: RECT) {
        unsafe {
            let center = POINT {
                x: (pal_rect.left + pal_rect.right) / 2,
                y: (pal_rect.top + pal_rect.bottom) / 2,
            };
            let hmon = MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(hmon, &mut mi);
            let work = mi.rcWork;

            self.dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
            let scale = self.dpi / 96.0;
            let gap = (10.0 * scale).round() as i32;
            let pad = (12.0 * scale).round() as i32;
            let w_px = (self.width_dip * scale).round() as i32;
            let pal_h_dip = ((pal_rect.bottom - pal_rect.top) as f32 / scale).clamp(320.0, 540.0);
            self.height_dip = pal_h_dip;
            let h_px = (self.height_dip * scale).round() as i32;

            let mut x = pal_rect.right + gap;
            if x + w_px > work.right - pad {
                x = pal_rect.left - gap - w_px;
            }
            x = x.clamp(
                work.left + pad,
                (work.right - w_px - pad).max(work.left + pad),
            );
            let y = pal_rect.top.clamp(
                work.top + pad,
                (work.bottom - h_px - pad).max(work.top + pad),
            );

            let z = if self.always_on_top {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            };
            let activate_flag = if matches!(self.mode, Some(PeekMode::Editor { .. })) {
                SWP_SHOWWINDOW
            } else {
                SWP_SHOWWINDOW | SWP_NOACTIVATE
            };
            let _ = SetWindowPos(self.hwnd, z, x, y, w_px, h_px, activate_flag);
            self.ensure_rt(w_px as u32, h_px as u32);
        }
    }

    pub fn show_preview(&mut self, item: ClipItem, pal_rect: RECT) {
        self.preview_bitmap = None;
        self.scroll_y = 0.0;
        self.max_scroll_y = 0.0;
        self.hover = None;
        self.mode = Some(PeekMode::Preview(item));
        if !self.edit_hwnd.0.is_null() {
            unsafe {
                let _ = ShowWindow(self.edit_hwnd, SW_HIDE);
            }
        }
        self.visible = true;
        self.dock_beside_palette(pal_rect);
        self.render();
    }

    pub fn show_editor(
        &mut self,
        edit_id: Option<i64>,
        initial_text: &str,
        category: Option<String>,
        pal_rect: RECT,
    ) {
        self.preview_bitmap = None;
        self.hover = None;
        self.mode = Some(PeekMode::Editor { edit_id, category });
        self.visible = true;
        self.dock_beside_palette(pal_rect);
        self.ensure_edit_control();
        self.position_edit_control();
        unsafe {
            let wide: Vec<u16> = initial_text
                .replace("\r\n", "\n")
                .replace('\n', "\r\n")
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let _ = SetWindowTextW(self.edit_hwnd, PCWSTR(wide.as_ptr()));
            let _ = ShowWindow(self.edit_hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(self.edit_hwnd);
        }
        self.render();
    }

    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        self.mode = None;
        self.preview_bitmap = None;
        self.noise_brush = None;
        self.cursor_pos = None;
        self.tracking_leave = false;
        self.rt = None;
        self.hover = None;
        unsafe {
            if !self.edit_hwnd.0.is_null() {
                let _ = ShowWindow(self.edit_hwnd, SW_HIDE);
            }
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        (self.on_event)(AppEvent::TrimMemory);
    }

    fn ensure_rt(&mut self, w_px: u32, h_px: u32) {
        if let Some(rt) = &self.rt {
            unsafe {
                rt.SetDpi(self.dpi, self.dpi);
                let _ = rt.Resize(&D2D_SIZE_U {
                    width: w_px.max(1),
                    height: h_px.max(1),
                });
            }
            return;
        }
        self.rt = self
            .d2d
            .create_hwnd_target(self.hwnd, w_px, h_px, self.dpi)
            .ok();
        if let Some(rt) = &self.rt {
            self.noise_brush = create_frosted_noise_brush(rt, self.theme.noise_opacity);
        }
    }

    fn ensure_preview_bitmap(&mut self, item: &ClipItem) {
        if item.kind != ClipKind::Image {
            return;
        }
        if let Some((cached_id, _, _, _)) = &self.preview_bitmap {
            if *cached_id == item.id {
                return;
            }
        }
        self.preview_bitmap = None;
        let Some(rt) = &self.rt else {
            return;
        };
        let Some(rel) = item.blob_rel_path.as_deref() else {
            return;
        };
        let Ok(bytes) = std::fs::read(self.blobs_dir.join(rel)) else {
            return;
        };
        let Ok((rgba, w, h)) = decode_png_to_rgba(&bytes) else {
            return;
        };
        let bgra = rgba_to_bgra(&rgba);
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        unsafe {
            if let Ok(bm) = rt.CreateBitmap(
                D2D_SIZE_U {
                    width: w,
                    height: h,
                },
                Some(bgra.as_ptr() as *const _),
                w * 4,
                &props,
            ) {
                self.preview_bitmap = Some((item.id, bm, w, h));
            }
        }
    }

    fn footer_buttons(&self) -> Vec<(PeekHit, &'static str, D2D_RECT_F, bool)> {
        let w = self.width_dip;
        let h = self.height_dip;
        let top = h - PEEK_FOOTER_H + 8.0;
        let bot = h - 8.0;
        let mut out = Vec::new();
        match &self.mode {
            Some(PeekMode::Preview(item)) => {
                let paste_r = rect(w - 86.0, top, w - 12.0, bot);
                out.push((PeekHit::Paste, "Paste", paste_r, true));
                let mut right = paste_r.left - 8.0;
                if item.kind == ClipKind::Image
                    && item
                        .ocr_text
                        .as_deref()
                        .map(|s| !s.trim().is_empty())
                        .unwrap_or(false)
                {
                    let ocr_r = rect(right - 82.0, top, right, bot);
                    out.push((PeekHit::CopyOcr, "Copy OCR", ocr_r, false));
                } else if item.kind == ClipKind::Text {
                    let edit_r = rect(right - 64.0, top, right, bot);
                    out.push((PeekHit::Edit, "Edit", edit_r, false));
                    right = edit_r.left - 8.0;
                    let _ = right;
                }
            }
            Some(PeekMode::Editor { .. }) => {
                let save_r = rect(w - 80.0, top, w - 12.0, bot);
                let cancel_r = rect(save_r.left - 76.0, top, save_r.left - 8.0, bot);
                out.push((PeekHit::Save, "Save", save_r, true));
                out.push((PeekHit::Cancel, "Cancel", cancel_r, false));
            }
            None => {}
        }
        out
    }

    fn close_btn_rect(&self) -> D2D_RECT_F {
        rect(self.width_dip - 36.0, 8.0, self.width_dip - 8.0, 36.0)
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<PeekHit> {
        if in_rect(x, y, self.close_btn_rect()) {
            return Some(PeekHit::Close);
        }
        for (hit, _, r, _) in self.footer_buttons() {
            if in_rect(x, y, r) {
                return Some(hit);
            }
        }
        None
    }

    fn save_editor(&mut self) {
        let Some(PeekMode::Editor { edit_id, category }) = self.mode.clone() else {
            return;
        };
        if self.edit_hwnd.0.is_null() {
            return;
        }
        let text = unsafe {
            let len = GetWindowTextLengthW(self.edit_hwnd);
            if len <= 0 {
                String::new()
            } else {
                let mut buf = vec![0u16; (len + 1) as usize];
                let got = GetWindowTextW(self.edit_hwnd, &mut buf);
                String::from_utf16_lossy(&buf[..got.max(0) as usize])
            }
        };
        if text.trim().is_empty() {
            self.hide();
            return;
        }
        self.hide();
        if let Some(id) = edit_id {
            (self.on_event)(AppEvent::UpdateClipText { id, text });
        } else {
            (self.on_event)(AppEvent::CreateSnippet { text, category });
        }
    }

    fn handle_hit(&mut self, hit: PeekHit) {
        match hit {
            PeekHit::Close | PeekHit::Cancel => self.hide(),
            PeekHit::Save => self.save_editor(),
            PeekHit::Paste => {
                if let Some(PeekMode::Preview(item)) = &self.mode {
                    (self.on_event)(AppEvent::PasteClip {
                        id: item.id,
                        plain_text: false,
                    });
                }
            }
            PeekHit::CopyOcr => {
                if let Some(PeekMode::Preview(item)) = &self.mode {
                    (self.on_event)(AppEvent::CopyOcrText { id: item.id });
                }
            }
            PeekHit::Edit => {
                if let Some(PeekMode::Preview(item)) = self.mode.clone() {
                    if let Some(text) = item.text_content.as_deref() {
                        let mut wr = RECT::default();
                        unsafe {
                            let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(
                                self.hwnd,
                                &mut wr,
                            );
                        }
                        self.mode = Some(PeekMode::Editor {
                            edit_id: Some(item.id),
                            category: item.collection.clone(),
                        });
                        self.preview_bitmap = None;
                        self.ensure_edit_control();
                        self.position_edit_control();
                        unsafe {
                            let wide: Vec<u16> = text
                                .replace("\r\n", "\n")
                                .replace('\n', "\r\n")
                                .encode_utf16()
                                .chain(std::iter::once(0))
                                .collect();
                            let _ = SetWindowTextW(self.edit_hwnd, PCWSTR(wide.as_ptr()));
                            let _ = ShowWindow(self.edit_hwnd, SW_SHOW);
                            let _ = SetForegroundWindow(self.hwnd);
                            let _ = SetFocus(self.edit_hwnd);
                        }
                        let _ = wr;
                        self.render();
                    }
                }
            }
        }
    }

    fn render(&mut self) {
        let Some(mode) = self.mode.clone() else {
            return;
        };
        if let PeekMode::Preview(ref item) = mode {
            self.ensure_preview_bitmap(item);
        }
        let Some(rt) = self.rt.clone() else {
            return;
        };

        let t = self.theme;
        let w = self.width_dip;
        let h = self.height_dip;
        let base: ID2D1RenderTarget = rt.clone().into();
        let stroke = &self.d2d.round_stroke;

        unsafe {
            rt.BeginDraw();
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            let outer = rrect(0.5, 0.5, w - 0.5, h - 0.5, 13.0);
            draw_liquid_glass_panel(
                &base,
                outer,
                &t,
                self.noise_brush.as_ref(),
                self.cursor_pos,
            );

            // Header title
            let header_title = match &mode {
                PeekMode::Preview(item) => match item.kind {
                    ClipKind::Image => match (item.image_width, item.image_height) {
                        (Some(iw), Some(ih)) => format!("Image · {iw}×{ih}"),
                        _ => "Image Preview".to_string(),
                    },
                    ClipKind::Files => {
                        let n = item.files.len();
                        format!("{n} File{}", if n == 1 { "" } else { "s" })
                    }
                    ClipKind::Text => {
                        let words = item
                            .text_content
                            .as_deref()
                            .unwrap_or("")
                            .split_whitespace()
                            .count();
                        if item.parse_hex_color().is_some() {
                            "Color Preview".to_string()
                        } else if item.is_url() {
                            "Link Preview".to_string()
                        } else if item.is_code_like() {
                            format!("Code · {words} words")
                        } else {
                            format!("Text · {words} words")
                        }
                    }
                },
                PeekMode::Editor { edit_id, category } => {
                    let base_lbl = if edit_id.is_some() {
                        "Edit Clip"
                    } else {
                        "New Snippet"
                    };
                    if let Some(cat) = category.as_deref() {
                        format!("{base_lbl} · {cat}")
                    } else {
                        base_lbl.to_string()
                    }
                }
            };
            draw_text(
                &base,
                &header_title,
                &self.d2d.fmt_row_title,
                rect(14.0, 0.0, w - 44.0, PEEK_HEADER_H),
                t.text_primary,
            );

            let close_r = self.close_btn_rect();
            let close_hov = self.hover == Some(PeekHit::Close);
            if close_hov {
                fill_round_rect(
                    &base,
                    rrect(close_r.left, close_r.top, close_r.right, close_r.bottom, 7.0),
                    with_alpha(t.danger_color, 0.24),
                );
            }
            icon_close(
                &base,
                stroke,
                (close_r.left + close_r.right) * 0.5,
                (close_r.top + close_r.bottom) * 0.5,
                if close_hov { t.danger_color } else { t.text_muted },
            );

            draw_glass_divider(&base, 12.0, w - 12.0, PEEK_HEADER_H, t.divider_subtle);

            // Body
            let body_top = PEEK_HEADER_H + 10.0;
            let body_bot = h - PEEK_FOOTER_H - 8.0;
            let body_h = (body_bot - body_top).max(40.0);

            match &mode {
                PeekMode::Editor { .. } => {
                    let frame_rr = rrect(12.0, body_top - 2.0, w - 12.0, body_bot + 2.0, 8.0);
                    fill_round_rect(
                        &base,
                        frame_rr,
                        if t.is_dark {
                            rgba(16, 18, 24, 0.72)
                        } else {
                            rgba(255, 255, 255, 0.78)
                        },
                    );
                    stroke_round_rect(&base, frame_rr, t.border_hairline, 1.0);
                    draw_text(
                        &base,
                        "Ctrl+Enter save · {{date}} {{time}}",
                        &self.d2d.fmt_small,
                        rect(14.0, h - PEEK_FOOTER_H, w - 170.0, h),
                        t.text_muted,
                    );
                }
                PeekMode::Preview(item) => {
                    rt.PushAxisAlignedClip(
                        &rect(10.0, body_top, w - 10.0, body_bot),
                        D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    );
                    if let Some((r, g, b, a)) = item.parse_hex_color() {
                        let sw = rrect(20.0, body_top + 12.0, w - 20.0, body_top + 120.0, 12.0);
                        fill_round_rect(&base, sw, rgba(r, g, b, a as f32 / 255.0));
                        stroke_round_rect(&base, sw, t.border_strong, 1.0);
                        let hex = item.text_content.as_deref().unwrap_or("").trim().to_uppercase();
                        draw_text(
                            &base,
                            &format!("{hex}\nrgb({r}, {g}, {b})"),
                            &self.d2d.fmt_mono,
                            rect(20.0, body_top + 138.0, w - 20.0, body_bot),
                            t.text_primary,
                        );
                        self.max_scroll_y = 0.0;
                    } else if item.kind == ClipKind::Image {
                        let has_ocr = item
                            .ocr_text
                            .as_deref()
                            .map(|s| !s.trim().is_empty())
                            .unwrap_or(false);
                        let img_area_h = if has_ocr { body_h * 0.62 } else { body_h - 8.0 };
                        if let Some((_, bm, bw, bh)) = &self.preview_bitmap {
                            let max_w = w - 28.0;
                            let scale = (max_w / (*bw as f32).max(1.0))
                                .min(img_area_h / (*bh as f32).max(1.0))
                                .min(1.0);
                            let dw = (*bw as f32) * scale;
                            let dh = (*bh as f32) * scale;
                            let dx = (w - dw) * 0.5;
                            let dy = body_top + (img_area_h - dh) * 0.5;
                            let dst = rect(dx, dy, dx + dw, dy + dh);
                            draw_bitmap_rounded(
                                &self.d2d.factory,
                                &base,
                                bm,
                                dst,
                                8.0,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            );
                            stroke_round_rect(
                                &base,
                                rrect(dst.left, dst.top, dst.right, dst.bottom, 8.0),
                                t.border_hairline,
                                0.85,
                            );
                        }
                        if has_ocr {
                            let ocr_top = body_top + img_area_h + 10.0;
                            draw_glass_divider(&base, 14.0, w - 14.0, ocr_top - 4.0, t.divider_subtle);
                            let ocr_txt = item.ocr_text.as_deref().unwrap_or("");
                            let wide: Vec<u16> = ocr_txt.encode_utf16().collect();
                            if let Ok(layout) = self.d2d.dwrite.CreateTextLayout(
                                &wide,
                                &self.d2d.fmt_body,
                                w - 28.0,
                                4000.0,
                            ) {
                                let mut m = DWRITE_TEXT_METRICS::default();
                                if layout.GetMetrics(&mut m).is_ok() {
                                    let avail = (body_bot - ocr_top).max(20.0);
                                    self.max_scroll_y = (m.height - avail).max(0.0);
                                    self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y);
                                }
                                if let Ok(brush) = rt.CreateSolidColorBrush(&t.text_secondary, None) {
                                    rt.DrawTextLayout(
                                        windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F {
                                            x: 14.0,
                                            y: ocr_top - self.scroll_y,
                                        },
                                        &layout,
                                        &brush,
                                        windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                    );
                                }
                            }
                        } else {
                            self.max_scroll_y = 0.0;
                        }
                    } else {
                        let content = match item.kind {
                            ClipKind::Files => item.files.join("\n"),
                            _ => item.text_content.clone().unwrap_or_default(),
                        };
                        let fmt = if item.is_code_like() {
                            &self.d2d.fmt_mono
                        } else {
                            &self.d2d.fmt_body
                        };
                        let wide: Vec<u16> = content.encode_utf16().collect();
                        if let Ok(layout) = self
                            .d2d
                            .dwrite
                            .CreateTextLayout(&wide, fmt, w - 28.0, 12000.0)
                        {
                            let mut m = DWRITE_TEXT_METRICS::default();
                            if layout.GetMetrics(&mut m).is_ok() {
                                self.max_scroll_y = (m.height - body_h).max(0.0);
                                self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y);
                            }
                            if let Ok(brush) = rt.CreateSolidColorBrush(&t.text_primary, None) {
                                rt.DrawTextLayout(
                                    windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F {
                                        x: 14.0,
                                        y: body_top - self.scroll_y,
                                    },
                                    &layout,
                                    &brush,
                                    windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                );
                            }
                        }
                    }
                    rt.PopAxisAlignedClip();
                }
            }

            // Footer
            draw_glass_divider(&base, 12.0, w - 12.0, h - PEEK_FOOTER_H, t.divider_subtle);
            for (hit, label, r, primary) in self.footer_buttons() {
                let hov = self.hover == Some(hit);
                let rr = rrect(r.left, r.top, r.right, r.bottom, 7.0);
                if primary {
                    draw_glass_lens(
                        &base,
                        rr,
                        &t,
                        Some(if hov {
                            t.accent
                        } else {
                            with_alpha(t.accent, 0.82)
                        }),
                        true,
                    );
                    draw_text(&base, label, &self.d2d.fmt_badge, r, t.accent_text);
                } else {
                    draw_glass_lens(
                        &base,
                        rr,
                        &t,
                        if hov { Some(t.row_hover) } else { None },
                        hov,
                    );
                    if hit == PeekHit::Edit {
                        icon_edit(&base, stroke, r.left + 15.0, (r.top + r.bottom) * 0.5, t.text_secondary);
                        draw_text(
                            &base,
                            label,
                            &self.d2d.fmt_badge,
                            rect(r.left + 14.0, r.top, r.right, r.bottom),
                            if hov { t.text_primary } else { t.text_secondary },
                        );
                    } else {
                        draw_text(
                            &base,
                            label,
                            &self.d2d.fmt_badge,
                            r,
                            if hov { t.text_primary } else { t.text_secondary },
                        );
                    }
                }
            }

            if rt.EndDraw(None, None).is_err() {
                self.rt = None;
            }
        }
    }
}

impl Drop for PeekWindow {
    fn drop(&mut self) {
        unsafe {
            if !self.edit_font.is_invalid() {
                let _ = DeleteObject(self.edit_font);
            }
            if !self.edit_bg_brush.is_invalid() {
                let _ = DeleteObject(self.edit_bg_brush);
            }
            if !self.hwnd.0.is_null() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

unsafe fn make_editor_bg_brush(is_dark: bool) -> HBRUSH {
    // COLORREF is 0x00BBGGRR
    let cr = if is_dark {
        COLORREF(0x00181210)
    } else {
        COLORREF(0x00FCFAFB)
    };
    CreateSolidBrush(cr)
}

fn in_rect(x: f32, y: f32, r: D2D_RECT_F) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn mouse_dip(lparam: LPARAM, dpi: f32) -> (f32, f32) {
    let scale = dpi / 96.0;
    let x = ((lparam.0 & 0xFFFF) as i16 as f32) / scale;
    let y = (((lparam.0 >> 16) & 0xFFFF) as i16 as f32) / scale;
    (x, y)
}

unsafe extern "system" fn edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_KEYDOWN {
        let vk = wparam.0 as u16;
        let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
        if vk == VK_ESCAPE.0 {
            let parent = windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd).unwrap_or_default();
            let _ = SendMessageW(parent, WM_PEEK_CANCEL, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        }
        if vk == VK_RETURN.0 && ctrl {
            let parent = windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd).unwrap_or_default();
            let _ = SendMessageW(parent, WM_PEEK_SAVE, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        }
    }
    if msg == WM_CHAR && wparam.0 == 10 {
        // Swallow LF produced by Ctrl+Enter in multiline EDIT.
        return LRESULT(0);
    }
    CallWindowProcW(ORIG_EDIT_PROC, hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn peek_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return LRESULT(0);
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PeekWindow;
    if !ptr.is_null() {
        let this = &mut *ptr;
        match msg {
            WM_MOUSEACTIVATE => {
                return LRESULT(if matches!(this.mode, Some(PeekMode::Editor { .. })) {
                    MA_ACTIVATE as isize
                } else {
                    MA_NOACTIVATE as isize
                });
            }
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wparam.0 as *mut _);
                if this.theme.is_dark {
                    let _ = SetTextColor(hdc, COLORREF(0x00F8F4F2));
                    let _ = SetBkColor(hdc, COLORREF(0x00181210));
                } else {
                    let _ = SetTextColor(hdc, COLORREF(0x00181210));
                    let _ = SetBkColor(hdc, COLORREF(0x00FCFAFB));
                }
                return LRESULT(this.edit_bg_brush.0 as isize);
            }
            WM_PEEK_SAVE => {
                this.save_editor();
                return LRESULT(0);
            }
            WM_PEEK_CANCEL => {
                this.hide();
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let (x, y) = mouse_dip(lparam, this.dpi);
                if !this.tracking_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if TrackMouseEvent(&mut tme).is_ok() {
                        this.tracking_leave = true;
                    }
                }
                this.cursor_pos = Some((x, y));
                this.hover = this.hit_test(x, y);
                this.render();
                return LRESULT(0);
            }
            WM_MOUSELEAVE_MSG => {
                this.tracking_leave = false;
                this.cursor_pos = None;
                this.hover = None;
                if this.visible {
                    this.render();
                }
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let (x, y) = mouse_dip(lparam, this.dpi);
                if let Some(hit) = this.hit_test(x, y) {
                    this.handle_hit(hit);
                }
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                if matches!(this.mode, Some(PeekMode::Preview(_))) {
                    let delta = ((wparam.0 >> 16) as u16 as i16) as f32;
                    let step = -(delta / 120.0) * 56.0;
                    this.scroll_y = (this.scroll_y + step).clamp(0.0, this.max_scroll_y);
                    this.render();
                }
                return LRESULT(0);
            }
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                if vk == VK_ESCAPE.0 {
                    this.hide();
                    return LRESULT(0);
                }
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                this.render();
                let _ = EndPaint(hwnd, &ps);
                let _ = ValidateRect(hwnd, None);
                return LRESULT(0);
            }
            WM_DESTROY => {
                this.noise_brush = None;
                this.rt = None;
                this.preview_bitmap = None;
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
