use crate::capture::{capture_virtual_screen, ScreenSnapshot};
use crate::model::{AppEvent, SnipAction, SnipRequest};
use crate::theme::{rgba, with_alpha, Theme};
use crate::ui::d2d::{
    create_bitmap_from_bgra, draw_line, draw_text, fill_circle, fill_round_rect, icon_image,
    icon_ocr, icon_pin, icon_plus, rect, rrect, stroke_round_rect, stroke_specular_round_rect,
    D2dContext,
};
use std::rc::Rc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1HwndRenderTarget, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, ValidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT,
    VK_SHIFT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetWindowLongPtrW, LoadCursorW, RegisterClassW, SetCursor,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, CREATESTRUCTW, GWLP_USERDATA,
    HWND_TOPMOST, IDC_ARROW, IDC_CROSS, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZENESW, IDC_SIZEWE,
    SWP_SHOWWINDOW, SW_HIDE, WM_CREATE, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WNDCLASSW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

const SNIP_CLASS: &str = "MultiCopySnipOverlay";

#[derive(Clone, Copy)]
struct ToolbarBtn {
    action: SnipAction,
    label: &'static str,
    hint: &'static str,
    width: f32,
}

const TOOLBAR_BTNS: [ToolbarBtn; 4] = [
    ToolbarBtn {
        action: SnipAction::CopyImage,
        label: "Copy Image",
        hint: "↵",
        width: 122.0,
    },
    ToolbarBtn {
        action: SnipAction::CopyOcrText,
        label: "OCR Text",
        hint: "T",
        width: 106.0,
    },
    ToolbarBtn {
        action: SnipAction::SaveImage,
        label: "Save",
        hint: "S",
        width: 82.0,
    },
    ToolbarBtn {
        action: SnipAction::QueueImage,
        label: "Queue",
        hint: "Q",
        width: 88.0,
    },
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragMode {
    None,
    NewSelection,
    Handle(HandleKind),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HandleKind {
    TL,
    T,
    TR,
    R,
    BR,
    B,
    BL,
    L,
}

pub struct SnipOverlay {
    hwnd: HWND,
    d2d: Rc<D2dContext>,
    rt: Option<ID2D1HwndRenderTarget>,
    bg_bitmap: Option<ID2D1Bitmap>,
    snapshot: Option<ScreenSnapshot>,
    theme: Theme,
    drag_mode: DragMode,
    has_selection: bool,
    start_x: i32,
    start_y: i32,
    curr_x: i32,
    curr_y: i32,
    mouse_x: i32,
    mouse_y: i32,
    hover_btn: Option<usize>,
    hover_handle: Option<HandleKind>,
    on_event: Box<dyn FnMut(AppEvent)>,
}

impl SnipOverlay {
    pub fn new(
        d2d: Rc<D2dContext>,
        theme: Theme,
        on_event: Box<dyn FnMut(AppEvent)>,
    ) -> Result<Box<Self>, String> {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let class_w: Vec<u16> = SNIP_CLASS.encode_utf16().chain(std::iter::once(0)).collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(snip_wndproc),
                hInstance: hinst,
                lpszClassName: PCWSTR(class_w.as_ptr()),
                hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
                hIcon: crate::tray::load_app_icon(false),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let mut overlay = Box::new(Self {
                hwnd: HWND::default(),
                d2d,
                rt: None,
                bg_bitmap: None,
                snapshot: None,
                theme,
                drag_mode: DragMode::None,
                has_selection: false,
                start_x: 0,
                start_y: 0,
                curr_x: 0,
                curr_y: 0,
                mouse_x: 0,
                mouse_y: 0,
                hover_btn: None,
                hover_handle: None,
                on_event,
            });

            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                PCWSTR(class_w.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                100,
                100,
                None,
                None,
                hinst,
                Some(overlay.as_mut() as *mut SnipOverlay as *const _),
            )
            .map_err(|e| format!("CreateWindowExW snip: {e}"))?;
            overlay.hwnd = hwnd;
            Ok(overlay)
        }
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }

    pub fn start(&mut self) -> Result<(), String> {
        let snap = capture_virtual_screen()?;
        let origin_x = snap.origin_x;
        let origin_y = snap.origin_y;
        let w = snap.width;
        let h = snap.height;

        self.drag_mode = DragMode::None;
        self.has_selection = false;
        self.hover_btn = None;
        self.hover_handle = None;
        self.mouse_x = (w / 2) as i32;
        self.mouse_y = (h / 2) as i32;
        self.snapshot = Some(snap);
        self.bg_bitmap = None;
        self.rt = None;

        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                origin_x,
                origin_y,
                w as i32,
                h as i32,
                SWP_SHOWWINDOW,
            );
            let _ = SetForegroundWindow(self.hwnd);
        }

        // Exact 96 DPI pixel-space coordinates so mouse hits match captured physical pixels 1:1.
        let rt = self.d2d.create_hwnd_target(self.hwnd, w, h, 96.0)?;
        if let Some(s) = &self.snapshot {
            self.bg_bitmap = create_bitmap_from_bgra(&rt, &s.bgra, s.width, s.height);
        }
        self.rt = Some(rt);
        self.render();
        Ok(())
    }

    pub fn cancel(&mut self) {
        unsafe {
            let _ = ReleaseCapture();
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.drag_mode = DragMode::None;
        self.has_selection = false;
        self.hover_btn = None;
        self.hover_handle = None;
        self.bg_bitmap = None;
        self.rt = None;
        self.snapshot = None;
        crate::trim_working_set();
    }

    fn selection_rect(&self) -> (i32, i32, i32, i32) {
        let l = self.start_x.min(self.curr_x);
        let t = self.start_y.min(self.curr_y);
        let r = self.start_x.max(self.curr_x);
        let b = self.start_y.max(self.curr_y);
        (l, t, r, b)
    }

    fn normalize_selection(&mut self) {
        let (l, t, r, b) = self.selection_rect();
        self.start_x = l;
        self.start_y = t;
        self.curr_x = r;
        self.curr_y = b;
    }

    fn handles(&self) -> [(HandleKind, f32, f32); 8] {
        let (sl, st, sr, sb) = self.selection_rect();
        let l = sl as f32;
        let t = st as f32;
        let r = sr as f32;
        let b = sb as f32;
        let mx = (l + r) * 0.5;
        let my = (t + b) * 0.5;
        [
            (HandleKind::TL, l, t),
            (HandleKind::T, mx, t),
            (HandleKind::TR, r, t),
            (HandleKind::R, r, my),
            (HandleKind::BR, r, b),
            (HandleKind::B, mx, b),
            (HandleKind::BL, l, b),
            (HandleKind::L, l, my),
        ]
    }

    fn hit_handle(&self, x: f32, y: f32) -> Option<HandleKind> {
        if !self.has_selection || self.drag_mode != DragMode::None {
            return None;
        }
        for (kind, hx, hy) in self.handles() {
            if (x - hx).abs() <= 8.0 && (y - hy).abs() <= 8.0 {
                return Some(kind);
            }
        }
        None
    }

    fn toolbar_geometry(&self) -> (D2D_RECT_F, Vec<D2D_RECT_F>) {
        let Some(snap) = &self.snapshot else {
            return (rect(0.0, 0.0, 0.0, 0.0), Vec::new());
        };
        let (sl, st, sr, sb) = self.selection_rect();
        let pad = 6.0;
        let gap = 4.0;
        let total_w: f32 = TOOLBAR_BTNS.iter().map(|b| b.width).sum::<f32>()
            + gap * (TOOLBAR_BTNS.len() - 1) as f32
            + pad * 2.0;
        let h = 40.0;

        let mut tx = (sr as f32 - total_w).max(12.0);
        if tx + total_w > snap.width as f32 - 12.0 {
            tx = (snap.width as f32 - total_w - 12.0).max(12.0);
        }
        let mut ty = sb as f32 + 12.0;
        if ty + h > snap.height as f32 - 12.0 {
            ty = (st as f32 - h - 12.0).max(12.0);
        }
        if sl < 0 {
            tx = tx.max(12.0);
        }

        let bar = rect(tx, ty, tx + total_w, ty + h);
        let mut btns = Vec::with_capacity(TOOLBAR_BTNS.len());
        let mut bx = tx + pad;
        for b in TOOLBAR_BTNS {
            btns.push(rect(bx, ty + 5.0, bx + b.width, ty + h - 5.0));
            bx += b.width + gap;
        }
        (bar, btns)
    }

    fn sample_hex_at(&self, x: i32, y: i32) -> (u8, u8, u8, String) {
        let Some(snap) = &self.snapshot else {
            return (0, 0, 0, "#000000".to_string());
        };
        let px = x.clamp(0, snap.width.saturating_sub(1) as i32) as usize;
        let py = y.clamp(0, snap.height.saturating_sub(1) as i32) as usize;
        let idx = (py * snap.width as usize + px) * 4;
        if idx + 2 < snap.bgra.len() {
            let b = snap.bgra[idx];
            let g = snap.bgra[idx + 1];
            let r = snap.bgra[idx + 2];
            (r, g, b, format!("#{r:02X}{g:02X}{b:02X}"))
        } else {
            (0, 0, 0, "#000000".to_string())
        }
    }

    fn commit(&mut self, action: SnipAction) {
        let Some(snap) = self.snapshot.take() else {
            self.cancel();
            return;
        };
        let (l, t, r, b) = self.selection_rect();
        let w = (r - l).max(0) as u32;
        let h = (b - t).max(0) as u32;
        if w < 4 || h < 4 {
            self.snapshot = Some(snap);
            self.cancel();
            return;
        }
        let bgra = snap.crop_bgra(l, t, w, h);
        self.cancel();
        (self.on_event)(AppEvent::SnipCompleted(SnipRequest {
            width: w,
            height: h,
            bgra,
            action,
        }));
    }

    fn copy_color_under_cursor(&mut self) {
        let (_, _, _, hex) = self.sample_hex_at(self.mouse_x, self.mouse_y);
        self.cancel();
        (self.on_event)(AppEvent::CopyColorHex(hex));
    }

    fn render(&mut self) {
        let (Some(rt), Some(snap)) = (self.rt.clone(), &self.snapshot) else {
            return;
        };
        let sw = snap.width as f32;
        let sh = snap.height as f32;
        let t = &self.theme;
        let base: ID2D1RenderTarget = rt.clone().into();
        let stroke = &self.d2d.round_stroke;
        let (sl, st, sr, sb) = self.selection_rect();
        let sel_valid = (sr - sl) >= 4 && (sb - st) >= 4;
        let is_dragging_sel = self.drag_mode != DragMode::None;

        unsafe {
            rt.BeginDraw();
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

            if let Some(bm) = &self.bg_bitmap {
                rt.DrawBitmap(
                    bm,
                    Some(&rect(0.0, 0.0, sw, sh)),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }

            if let Ok(dim_brush) = rt.CreateSolidColorBrush(&t.overlay_dim, None) {
                if is_dragging_sel || (self.has_selection && sel_valid) {
                    let l = sl.max(0) as f32;
                    let top = st.max(0) as f32;
                    let r = (sr.min(snap.width as i32)) as f32;
                    let bot = (sb.min(snap.height as i32)) as f32;

                    // Keep the selected region 100% un-tinted and pixel-exact.
                    rt.FillRectangle(&rect(0.0, 0.0, sw, top), &dim_brush);
                    rt.FillRectangle(&rect(0.0, bot, sw, sh), &dim_brush);
                    rt.FillRectangle(&rect(0.0, top, l, bot), &dim_brush);
                    rt.FillRectangle(&rect(r, top, sw, bot), &dim_brush);

                    // Crisp 1.5px selection frame
                    if let Ok(border_brush) = rt.CreateSolidColorBrush(&t.accent, None) {
                        rt.DrawRectangle(
                            &rect(l - 0.5, top - 0.5, r + 0.5, bot + 0.5),
                            &border_brush,
                            1.5,
                            None,
                        );
                    }

                    // Dimensions pill above selection
                    let dim_text = format!("{} × {}", sr - sl, sb - st);
                    let pill_w =
                        self.d2d.measure_text_width(&dim_text, &self.d2d.fmt_mono_small) + 18.0;
                    let py = if top > 30.0 { top - 28.0 } else { top + 8.0 };
                    let px = l.min(sw - pill_w - 8.0);
                    let dim_rr = rrect(px, py, px + pill_w, py + 22.0, 6.0);
                    fill_round_rect(&base, dim_rr, t.toolbar_bg);
                    stroke_specular_round_rect(
                        &base,
                        dim_rr,
                        t.specular_outer_top,
                        t.specular_outer_bot,
                        0.85,
                    );
                    draw_text(
                        &base,
                        &dim_text,
                        &self.d2d.fmt_mono_small,
                        dim_rr.rect,
                        t.text_primary,
                    );

                    // Precision grab handles after release
                    if self.has_selection && !is_dragging_sel {
                        for (kind, hx, hy) in self.handles() {
                            let rad = if self.hover_handle == Some(kind) { 5.0 } else { 3.8 };
                            fill_round_rect(
                                &base,
                                rrect(hx - rad, hy - rad, hx + rad, hy + rad, 2.0),
                                rgba(255, 255, 255, 0.96),
                            );
                            stroke_round_rect(
                                &base,
                                rrect(hx - rad, hy - rad, hx + rad, hy + rad, 2.0),
                                t.accent,
                                1.2,
                            );
                        }
                    }
                } else {
                    rt.FillRectangle(&rect(0.0, 0.0, sw, sh), &dim_brush);
                    // Top floating hint pill
                    let hint = "Drag to capture  ·  C copy #HEX  ·  Esc cancel";
                    let hw = self.d2d.measure_text_width(hint, &self.d2d.fmt_small_center) + 32.0;
                    let hx = (sw - hw) * 0.5;
                    let hy = 26.0;
                    let pill = rrect(hx, hy, hx + hw, hy + 34.0, 10.0);
                    fill_round_rect(&base, pill, t.toolbar_bg);
                    stroke_specular_round_rect(
                        &base,
                        pill,
                        t.specular_outer_top,
                        t.specular_outer_bot,
                        1.0,
                    );
                    draw_text(&base, hint, &self.d2d.fmt_small_center, pill.rect, t.text_primary);
                }
            }

            // 8x Pixel Magnifier Loupe (CleanShot X / ShareX style) before selection or while dragging
            if !self.has_selection || is_dragging_sel {
                self.render_loupe(&base, snap, t);
            }

            // Floating glass action toolbar on release
            if self.has_selection && !is_dragging_sel && sel_valid {
                let (bar, btn_rects) = self.toolbar_geometry();
                let bar_shadow = rrect(bar.left, bar.top + 3.0, bar.right, bar.bottom + 3.0, 11.0);
                fill_round_rect(&base, bar_shadow, rgba(0, 0, 0, 0.28));

                let bar_rr = rrect(bar.left, bar.top, bar.right, bar.bottom, 10.0);
                fill_round_rect(&base, bar_rr, t.toolbar_bg);
                stroke_specular_round_rect(
                    &base,
                    bar_rr,
                    t.specular_outer_top,
                    t.specular_outer_bot,
                    1.0,
                );

                for (i, (btn, rc)) in TOOLBAR_BTNS.iter().zip(btn_rects.iter()).enumerate() {
                    let is_primary = i == 0;
                    let is_hover = self.hover_btn == Some(i);
                    let rr = rrect(rc.left, rc.top, rc.right, rc.bottom, 7.0);
                    let bg = if is_primary {
                        if is_hover {
                            t.accent
                        } else {
                            with_alpha(t.accent, 0.90)
                        }
                    } else if is_hover {
                        rgba(255, 255, 255, if t.is_dark { 0.14 } else { 0.08 })
                    } else {
                        rgba(255, 255, 255, 0.0)
                    };
                    fill_round_rect(&base, rr, bg);
                    if is_primary {
                        stroke_specular_round_rect(
                            &base,
                            rr,
                            rgba(255, 255, 255, 0.34),
                            rgba(0, 0, 0, 0.12),
                            0.75,
                        );
                    }
                    let fg = if is_primary {
                        t.accent_text
                    } else {
                        t.text_primary
                    };
                    let cy = (rc.top + rc.bottom) * 0.5;
                    let ix = rc.left + 16.0;
                    match btn.action {
                        SnipAction::CopyImage => icon_image(&base, ix, cy, fg),
                        SnipAction::CopyOcrText => icon_ocr(&base, stroke, ix, cy, fg),
                        SnipAction::SaveImage => icon_pin(&base, stroke, ix, cy, fg, false),
                        SnipAction::QueueImage => icon_plus(&base, stroke, ix, cy, fg),
                    }
                    let label_full = format!("{}  {}", btn.label, btn.hint);
                    draw_text(
                        &base,
                        &label_full,
                        &self.d2d.fmt_small_center,
                        rect(rc.left + 26.0, rc.top, rc.right - 4.0, rc.bottom),
                        fg,
                    );
                }
            }

            let _ = rt.EndDraw(None, None);
        }
    }

    fn render_loupe(&self, base: &ID2D1RenderTarget, snap: &ScreenSnapshot, t: &Theme) {
        let Some(bm) = &self.bg_bitmap else {
            return;
        };
        let loupe_w = 126.0;
        let loupe_h = 148.0;
        let zoom_w = 114.0;
        let zoom_h = 90.0;
        let mx = self.mouse_x as f32;
        let my = self.mouse_y as f32;
        let sw = snap.width as f32;
        let sh = snap.height as f32;

        // Flip cleanly if near right/bottom monitor edge.
        let mut lx = mx + 22.0;
        let mut ly = my + 22.0;
        if lx + loupe_w > sw - 10.0 {
            lx = mx - loupe_w - 22.0;
        }
        if ly + loupe_h > sh - 10.0 {
            ly = my - loupe_h - 22.0;
        }

        fill_round_rect(
            base,
            rrect(lx, ly + 3.0, lx + loupe_w, ly + loupe_h + 3.0, 10.0),
            rgba(0, 0, 0, 0.30),
        );
        let card = rrect(lx, ly, lx + loupe_w, ly + loupe_h, 10.0);
        fill_round_rect(base, card, t.toolbar_bg);
        stroke_specular_round_rect(base, card, t.specular_outer_top, t.specular_outer_bot, 1.0);

        let zx = lx + 6.0;
        let zy = ly + 6.0;
        let dst = rect(zx, zy, zx + zoom_w, zy + zoom_h);
        // 15x11 source pixels magnified ~8x with crisp nearest-neighbor pixel blocks.
        let src_half_w = 7.0;
        let src_half_h = 5.5;
        let src = rect(
            (mx - src_half_w).clamp(0.0, sw - 14.0),
            (my - src_half_h).clamp(0.0, sh - 11.0),
            (mx + src_half_w).clamp(14.0, sw),
            (my + src_half_h).clamp(11.0, sh),
        );
        unsafe {
            base.DrawBitmap(
                bm,
                Some(&dst),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                Some(&src),
            );
        }
        stroke_round_rect(base, rrect(zx, zy, zx + zoom_w, zy + zoom_h, 5.0), t.border_strong, 0.8);

        // Center pixel crosshair square
        let px_w = zoom_w / 14.0;
        let px_h = zoom_h / 11.0;
        let cx = zx + zoom_w * 0.5;
        let cy = zy + zoom_h * 0.5;
        stroke_round_rect(
            base,
            rrect(cx - px_w * 0.5, cy - px_h * 0.5, cx + px_w * 0.5, cy + px_h * 0.5, 1.0),
            t.accent,
            1.4,
        );
        // Subtle crosshair guide ticks
        draw_line(base, zx, cy, cx - px_w * 0.5, cy, rgba(255, 255, 255, 0.35), 0.75);
        draw_line(base, cx + px_w * 0.5, cy, zx + zoom_w, cy, rgba(255, 255, 255, 0.35), 0.75);
        draw_line(base, cx, zy, cx, cy - px_h * 0.5, rgba(255, 255, 255, 0.35), 0.75);
        draw_line(base, cx, cy + px_h * 0.5, cx, zy + zoom_h, rgba(255, 255, 255, 0.35), 0.75);

        // Live color swatch + HEX + coordinates
        let (r, g, b, hex) = self.sample_hex_at(self.mouse_x, self.mouse_y);
        let read_y = zy + zoom_h + 15.0;
        fill_circle(base, lx + 16.0, read_y, 6.0, rgba(r, g, b, 1.0));
        unsafe {
            if let Ok(br) = base.CreateSolidColorBrush(&t.border_strong, None) {
                base.DrawEllipse(
                    &windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                        point: windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F {
                            x: lx + 16.0,
                            y: read_y,
                        },
                        radiusX: 6.0,
                        radiusY: 6.0,
                    },
                    &br,
                    0.9,
                    None,
                );
            }
        }
        draw_text(
            base,
            &hex,
            &self.d2d.fmt_mono_small,
            rect(lx + 24.0, zy + zoom_h + 5.0, lx + loupe_w - 8.0, zy + zoom_h + 25.0),
            t.text_primary,
        );
        let coord = format!("{}, {}  ·  C hex", self.mouse_x, self.mouse_y);
        draw_text(
            base,
            &coord,
            &self.d2d.fmt_mono_small,
            rect(lx + 4.0, zy + zoom_h + 24.0, lx + loupe_w - 4.0, ly + loupe_h - 4.0),
            t.text_muted,
        );
    }

    fn hit_toolbar(&self, x: f32, y: f32) -> Option<usize> {
        if !self.has_selection || self.drag_mode != DragMode::None {
            return None;
        }
        let (_, btns) = self.toolbar_geometry();
        for (i, r) in btns.iter().enumerate() {
            if x >= r.left && x <= r.right && y >= r.top && y <= r.bottom {
                return Some(i);
            }
        }
        None
    }

    fn nudge_selection(&mut self, dx: i32, dy: i32) {
        let Some(snap) = &self.snapshot else {
            return;
        };
        let max_x = snap.width as i32;
        let max_y = snap.height as i32;
        let (l, t, r, b) = self.selection_rect();
        let w = r - l;
        let h = b - t;
        let nl = (l + dx).clamp(0, (max_x - w).max(0));
        let nt = (t + dy).clamp(0, (max_y - h).max(0));
        self.start_x = nl;
        self.start_y = nt;
        self.curr_x = nl + w;
        self.curr_y = nt + h;
        self.render();
    }
}

fn mouse_xy(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

unsafe extern "system" fn snip_wndproc(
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
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SnipOverlay;
    if !ptr.is_null() {
        let this = &mut *ptr;
        match msg {
            WM_SETCURSOR => {
                let cursor_id = if this.hover_btn.is_some() {
                    IDC_ARROW
                } else if let Some(h) = this.hover_handle {
                    match h {
                        HandleKind::TL | HandleKind::BR => IDC_SIZENWSE,
                        HandleKind::TR | HandleKind::BL => IDC_SIZENESW,
                        HandleKind::T | HandleKind::B => IDC_SIZENS,
                        HandleKind::L | HandleKind::R => IDC_SIZEWE,
                    }
                } else {
                    IDC_CROSS
                };
                if let Ok(cur) = LoadCursorW(None, cursor_id) {
                    SetCursor(cur);
                }
                return LRESULT(1);
            }
            WM_LBUTTONDOWN => {
                let (x, y) = mouse_xy(lparam);
                this.mouse_x = x;
                this.mouse_y = y;
                if let Some(idx) = this.hit_toolbar(x as f32, y as f32) {
                    this.commit(TOOLBAR_BTNS[idx].action);
                    return LRESULT(0);
                }
                if let Some(handle) = this.hit_handle(x as f32, y as f32) {
                    this.normalize_selection();
                    this.drag_mode = DragMode::Handle(handle);
                    let _ = SetCapture(hwnd);
                    return LRESULT(0);
                }
                this.drag_mode = DragMode::NewSelection;
                this.has_selection = false;
                this.hover_btn = None;
                this.hover_handle = None;
                this.start_x = x;
                this.start_y = y;
                this.curr_x = x;
                this.curr_y = y;
                let _ = SetCapture(hwnd);
                this.render();
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let (x, y) = mouse_xy(lparam);
                this.mouse_x = x;
                this.mouse_y = y;
                match this.drag_mode {
                    DragMode::NewSelection => {
                        this.curr_x = x;
                        this.curr_y = y;
                        this.render();
                    }
                    DragMode::Handle(kind) => {
                        match kind {
                            HandleKind::TL => {
                                this.start_x = x;
                                this.start_y = y;
                            }
                            HandleKind::T => this.start_y = y,
                            HandleKind::TR => {
                                this.curr_x = x;
                                this.start_y = y;
                            }
                            HandleKind::R => this.curr_x = x,
                            HandleKind::BR => {
                                this.curr_x = x;
                                this.curr_y = y;
                            }
                            HandleKind::B => this.curr_y = y,
                            HandleKind::BL => {
                                this.start_x = x;
                                this.curr_y = y;
                            }
                            HandleKind::L => this.start_x = x,
                        }
                        this.render();
                    }
                    DragMode::None => {
                        if this.has_selection {
                            let h_btn = this.hit_toolbar(x as f32, y as f32);
                            let h_hdl = this.hit_handle(x as f32, y as f32);
                            if h_btn != this.hover_btn || h_hdl != this.hover_handle {
                                this.hover_btn = h_btn;
                                this.hover_handle = h_hdl;
                                this.render();
                            }
                        } else {
                            // Keep magnifier loupe live while hovering before drag.
                            this.render();
                        }
                    }
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                if this.drag_mode != DragMode::None {
                    let (x, y) = mouse_xy(lparam);
                    this.mouse_x = x;
                    this.mouse_y = y;
                    if this.drag_mode == DragMode::NewSelection {
                        this.curr_x = x;
                        this.curr_y = y;
                    }
                    this.normalize_selection();
                    this.drag_mode = DragMode::None;
                    let _ = ReleaseCapture();
                    let (l, t, r, b) = this.selection_rect();
                    this.has_selection = (r - l) >= 4 && (b - t) >= 4;
                    this.render();
                }
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                this.cancel();
                return LRESULT(0);
            }
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                let step = if shift { 10 } else { 1 };
                if vk == VK_ESCAPE.0 {
                    this.cancel();
                } else if vk == b'C' as u16 {
                    this.copy_color_under_cursor();
                } else if this.has_selection {
                    match vk {
                        x if x == VK_RETURN.0 => this.commit(SnipAction::CopyImage),
                        x if x == b'T' as u16 => this.commit(SnipAction::CopyOcrText),
                        x if x == b'S' as u16 => this.commit(SnipAction::SaveImage),
                        x if x == b'Q' as u16 => this.commit(SnipAction::QueueImage),
                        x if x == VK_LEFT.0 => this.nudge_selection(-step, 0),
                        x if x == VK_RIGHT.0 => this.nudge_selection(step, 0),
                        x if x == VK_UP.0 => this.nudge_selection(0, -step),
                        x if x == VK_DOWN.0 => this.nudge_selection(0, step),
                        _ => {}
                    }
                }
                return LRESULT(0);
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
                this.rt = None;
                this.bg_bitmap = None;
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
