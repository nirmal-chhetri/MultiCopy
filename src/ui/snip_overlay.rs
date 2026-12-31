use crate::capture::{capture_virtual_screen, ScreenSnapshot};
use crate::model::{SnipAction, SnipRequest};
use crate::theme::{rgba, Theme};
use crate::ui::d2d::{
    create_bitmap_from_bgra, draw_text, fill_round_rect, rect, rrect, stroke_round_rect, D2dContext,
};
use std::rc::Rc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1HwndRenderTarget, ID2D1RenderTarget, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, ValidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetWindowLongPtrW, LoadCursorW, RegisterClassW, SetCursor,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, CREATESTRUCTW, GWLP_USERDATA,
    HWND_TOPMOST, IDC_ARROW, IDC_CROSS, SWP_SHOWWINDOW, SW_HIDE, WM_CREATE, WM_DESTROY,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR,
    WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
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
        hint: "Enter",
        width: 112.0,
    },
    ToolbarBtn {
        action: SnipAction::CopyOcrText,
        label: "Copy Text",
        hint: "T",
        width: 96.0,
    },
    ToolbarBtn {
        action: SnipAction::SaveImage,
        label: "Save",
        hint: "S",
        width: 72.0,
    },
    ToolbarBtn {
        action: SnipAction::QueueImage,
        label: "Queue",
        hint: "Q",
        width: 80.0,
    },
];

pub struct SnipOverlay {
    hwnd: HWND,
    d2d: Rc<D2dContext>,
    rt: Option<ID2D1HwndRenderTarget>,
    bg_bitmap: Option<ID2D1Bitmap>,
    snapshot: Option<ScreenSnapshot>,
    theme: Theme,
    dragging: bool,
    has_selection: bool,
    start_x: i32,
    start_y: i32,
    curr_x: i32,
    curr_y: i32,
    hover_btn: Option<usize>,
    on_complete: Box<dyn FnMut(SnipRequest)>,
}

impl SnipOverlay {
    pub fn new(
        d2d: Rc<D2dContext>,
        theme: Theme,
        on_complete: Box<dyn FnMut(SnipRequest)>,
    ) -> Result<Box<Self>, String> {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let class_w: Vec<u16> = SNIP_CLASS.encode_utf16().chain(std::iter::once(0)).collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(snip_wndproc),
                hInstance: hinst,
                lpszClassName: PCWSTR(class_w.as_ptr()),
                hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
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
                dragging: false,
                has_selection: false,
                start_x: 0,
                start_y: 0,
                curr_x: 0,
                curr_y: 0,
                hover_btn: None,
                on_complete,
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

        self.dragging = false;
        self.has_selection = false;
        self.hover_btn = None;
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

        // Use exact 96 DPI pixel-space coordinates so mouse coordinates match captured physical pixels 1:1.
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
        self.dragging = false;
        self.has_selection = false;
        self.hover_btn = None;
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

    fn toolbar_geometry(&self) -> (D2D_RECT_F, Vec<D2D_RECT_F>) {
        let Some(snap) = &self.snapshot else {
            return (rect(0.0, 0.0, 0.0, 0.0), Vec::new());
        };
        let (sl, st, sr, sb) = self.selection_rect();
        let pad = 6.0;
        let gap = 4.0;
        let total_w: f32 =
            TOOLBAR_BTNS.iter().map(|b| b.width).sum::<f32>() + gap * (TOOLBAR_BTNS.len() - 1) as f32 + pad * 2.0;
        let h = 38.0;

        let mut tx = (sr as f32 - total_w).max(12.0);
        if tx + total_w > snap.width as f32 - 12.0 {
            tx = (snap.width as f32 - total_w - 12.0).max(12.0);
        }
        let mut ty = sb as f32 + 10.0;
        if ty + h > snap.height as f32 - 12.0 {
            ty = (st as f32 - h - 10.0).max(12.0);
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
        (self.on_complete)(SnipRequest {
            width: w,
            height: h,
            bgra,
            action,
        });
    }

    fn render(&mut self) {
        let (Some(rt), Some(snap)) = (self.rt.clone(), &self.snapshot) else {
            return;
        };
        let sw = snap.width as f32;
        let sh = snap.height as f32;
        let t = &self.theme;
        let base: ID2D1RenderTarget = rt.clone().into();
        let (sl, st, sr, sb) = self.selection_rect();
        let sel_valid = (sr - sl) >= 4 && (sb - st) >= 4;

        unsafe {
            rt.BeginDraw();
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
                if self.dragging || (self.has_selection && sel_valid) {
                    let l = sl.max(0) as f32;
                    let top = st.max(0) as f32;
                    let r = (sr.min(snap.width as i32)) as f32;
                    let bot = (sb.min(snap.height as i32)) as f32;
                    // Four dim bands leaving the selected region 100% pixel-exact & un-tinted.
                    rt.FillRectangle(&rect(0.0, 0.0, sw, top), &dim_brush);
                    rt.FillRectangle(&rect(0.0, bot, sw, sh), &dim_brush);
                    rt.FillRectangle(&rect(0.0, top, l, bot), &dim_brush);
                    rt.FillRectangle(&rect(r, top, sw, bot), &dim_brush);

                    // Crisp 1.5px selection frame
                    if let Ok(border_brush) = rt.CreateSolidColorBrush(&t.accent, None) {
                        rt.DrawRectangle(&rect(l - 0.5, top - 0.5, r + 0.5, bot + 0.5), &border_brush, 1.5, None);
                    }

                    // Dimensions pill
                    let dim_text = format!("{} × {}", sr - sl, sb - st);
                    let pill_w = self.d2d.measure_text_width(&dim_text, &self.d2d.fmt_badge) + 16.0;
                    let py = if top > 28.0 { top - 26.0 } else { top + 6.0 };
                    let px = l.min(sw - pill_w - 6.0);
                    fill_round_rect(&base, rrect(px, py, px + pill_w, py + 20.0, 5.0), t.toolbar_bg);
                    draw_text(&base, &dim_text, &self.d2d.fmt_badge, rect(px, py, px + pill_w, py + 20.0), t.text_primary);
                } else {
                    rt.FillRectangle(&rect(0.0, 0.0, sw, sh), &dim_brush);
                    let hint = "Drag to capture any region  ·  Esc to cancel";
                    let hw = self.d2d.measure_text_width(hint, &self.d2d.fmt_title) + 32.0;
                    let hx = (sw - hw) * 0.5;
                    let hy = 28.0;
                    let pill = rrect(hx, hy, hx + hw, hy + 36.0, 10.0);
                    fill_round_rect(&base, pill, t.toolbar_bg);
                    stroke_round_rect(&base, pill, t.border_strong, 1.0);
                    draw_text(&base, hint, &self.d2d.fmt_small_center, rect(hx, hy, hx + hw, hy + 36.0), t.text_primary);
                }
            }

            if self.has_selection && !self.dragging && sel_valid {
                let (bar, btn_rects) = self.toolbar_geometry();
                let bar_rr = rrect(bar.left, bar.top, bar.right, bar.bottom, 10.0);
                fill_round_rect(&base, bar_rr, t.toolbar_bg);
                stroke_round_rect(&base, bar_rr, t.border_strong, 1.0);

                for (i, (btn, rc)) in TOOLBAR_BTNS.iter().zip(btn_rects.iter()).enumerate() {
                    let is_primary = i == 0;
                    let is_hover = self.hover_btn == Some(i);
                    let bg = if is_primary {
                        if is_hover { t.accent } else { rgba((t.accent.r * 255.0) as u8, (t.accent.g * 255.0) as u8, (t.accent.b * 255.0) as u8, 0.88) }
                    } else if is_hover {
                        rgba(255, 255, 255, if t.is_dark { 0.14 } else { 0.08 })
                    } else {
                        rgba(255, 255, 255, 0.0)
                    };
                    fill_round_rect(&base, rrect(rc.left, rc.top, rc.right, rc.bottom, 7.0), bg);
                    let fg = if is_primary { t.accent_text } else { t.text_primary };
                    let label_full = format!("{}  {}", btn.label, btn.hint);
                    draw_text(&base, &label_full, &self.d2d.fmt_small_center, *rc, fg);
                }
            }

            let _ = rt.EndDraw(None, None);
        }
    }

    fn hit_toolbar(&self, x: f32, y: f32) -> Option<usize> {
        if !self.has_selection || self.dragging {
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
                if let Some(idx) = this.hit_toolbar(x as f32, y as f32) {
                    this.commit(TOOLBAR_BTNS[idx].action);
                    return LRESULT(0);
                }
                this.dragging = true;
                this.has_selection = false;
                this.hover_btn = None;
                this.start_x = x;
                this.start_y = y;
                this.curr_x = x;
                this.curr_y = y;
                let _ = SetCapture(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let (x, y) = mouse_xy(lparam);
                if this.dragging {
                    this.curr_x = x;
                    this.curr_y = y;
                    this.render();
                } else if this.has_selection {
                    let hit = this.hit_toolbar(x as f32, y as f32);
                    if hit != this.hover_btn {
                        this.hover_btn = hit;
                        this.render();
                    }
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                if this.dragging {
                    let (x, y) = mouse_xy(lparam);
                    this.curr_x = x;
                    this.curr_y = y;
                    this.dragging = false;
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
                if vk == VK_ESCAPE.0 {
                    this.cancel();
                } else if this.has_selection {
                    match vk {
                        x if x == VK_RETURN.0 => this.commit(SnipAction::CopyImage),
                        x if x == b'T' as u16 => this.commit(SnipAction::CopyOcrText),
                        x if x == b'S' as u16 => this.commit(SnipAction::SaveImage),
                        x if x == b'Q' as u16 => this.commit(SnipAction::QueueImage),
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
