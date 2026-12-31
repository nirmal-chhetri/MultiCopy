use crate::capture::{is_image_extension, make_image_pair_from_rgba, make_lossless_image_clip};
use crate::clipboard::decode_dib_to_rgba;
use crate::model::{AppEvent, NewClip, NewClipPayload};
use crate::theme::{with_alpha, Theme};
use crate::ui::d2d::{
    apply_acrylic_glass, create_frosted_noise_brush, draw_line_styled, draw_liquid_glass_panel,
    draw_text, fill_round_rect, rect, rrect, stroke_specular_round_rect, D2dContext,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, Ordering};
use std::time::Instant;
use windows::core::{implement, PCWSTR};
use windows::Win32::Foundation::{
    COLORREF, HGLOBAL, HINSTANCE, HWND, LPARAM, LRESULT, POINT, POINTL, RECT, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    ID2D1BitmapBrush, ID2D1HwndRenderTarget, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, MonitorFromPoint, ValidateRect, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
    WINHTTP_FLAG_SECURE,
};
use windows::Win32::System::Com::{
    IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, CF_DIB,
    CF_DIBV5, CF_HDROP, CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::{MK_SHIFT, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, GetForegroundWindow,
    GetWindowRect, KillTimer, PostMessageW, RegisterClassW, SetLayeredWindowAttributes,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, SetWindowsHookExW,
    UnhookWindowsHookEx, CREATESTRUCTW, GWLP_USERDATA, HHOOK, HWND_TOPMOST, LWA_ALPHA,
    MSLLHOOKSTRUCT, SWP_NOACTIVATE, SW_HIDE, SW_SHOWNOACTIVATE, WH_MOUSE_LL, WM_APP, WM_CREATE,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const EDGE_CLASS: &str = "MultiCopyEdgeDropShelf";
pub const WM_EDGE_ARM: u32 = WM_APP + 20;
pub const WM_EDGE_DISARM: u32 = WM_APP + 21;

const TIMER_DISARM_GRACE: usize = 71;
const TIMER_EDGE_ANIM: usize = 72;

const SENSOR_W_DIP: f32 = 28.0;
const SENSOR_H_DIP: f32 = 260.0;
const PILL_W_DIP: f32 = 122.0;
const PILL_H_DIP: f32 = 156.0;
const EDGE_TRIGGER_PX: i32 = 42;
const MIN_DRAG_PX: i32 = 20;
const DISARM_GRACE_MS: u32 = 280;

// Lock-free atomics for near-zero-cost WH_MOUSE_LL fast path.
static HOOK_MSG_HWND: AtomicIsize = AtomicIsize::new(0);
static LBUTTON_DOWN: AtomicBool = AtomicBool::new(false);
static EDGE_ARMED: AtomicBool = AtomicBool::new(false);
static DRAG_OUT_SUPPRESSED: AtomicBool = AtomicBool::new(false);
static DOWN_X: AtomicI32 = AtomicI32::new(0);

pub fn set_drag_out_suppressed(suppressed: bool) {
    DRAG_OUT_SUPPRESSED.store(suppressed, Ordering::SeqCst);
}
static DOWN_Y: AtomicI32 = AtomicI32::new(0);
static DOWN_FG_HWND: AtomicIsize = AtomicIsize::new(0);
static DOWN_FG_L: AtomicI32 = AtomicI32::new(0);
static DOWN_FG_T: AtomicI32 = AtomicI32::new(0);
static DOWN_FG_R: AtomicI32 = AtomicI32::new(0);
static DOWN_FG_B: AtomicI32 = AtomicI32::new(0);

#[inline]
pub fn is_near_right_edge(cursor_x: i32, monitor_right: i32, threshold_px: i32) -> bool {
    cursor_x >= monitor_right - threshold_px && cursor_x <= monitor_right + 2
}

#[inline]
pub fn window_rect_moved(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> bool {
    (a.0 - b.0).abs() >= 2
        || (a.1 - b.1).abs() >= 2
        || (a.2 - b.2).abs() >= 2
        || (a.3 - b.3).abs() >= 2
}

#[inline]
fn drag_dist_ok(x0: i32, y0: i32, x1: i32, y1: i32) -> bool {
    let dx = x1 - x0;
    let dy = y1 - y0;
    dx * dx + dy * dy >= MIN_DRAG_PX * MIN_DRAG_PX
}

#[inline]
fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

unsafe extern "system" fn mouse_ll_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        if DRAG_OUT_SUPPRESSED.load(Ordering::Relaxed) {
            return CallNextHookEx(HHOOK::default(), code, wparam, lparam);
        }
        let msg = wparam.0 as u32;
        if msg == WM_MOUSEMOVE {
            // Fast path: 1 atomic load when idle (~3ns, 0% CPU).
            if !LBUTTON_DOWN.load(Ordering::Relaxed) {
                return CallNextHookEx(HHOOK::default(), code, wparam, lparam);
            }
            let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            let x = info.pt.x;
            let y = info.pt.y;
            if drag_dist_ok(
                DOWN_X.load(Ordering::Relaxed),
                DOWN_Y.load(Ordering::Relaxed),
                x,
                y,
            ) {
                let hmon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                    let near = is_near_right_edge(x, mi.rcMonitor.right, EDGE_TRIGGER_PX);
                    if near && !EDGE_ARMED.load(Ordering::Relaxed) {
                        // Windows Snap guard: ignore if the foreground window itself is being dragged/resized.
                        let fg = HWND(DOWN_FG_HWND.load(Ordering::Relaxed) as *mut _);
                        let mut now_rect = RECT::default();
                        let moved = if !fg.0.is_null() && GetWindowRect(fg, &mut now_rect).is_ok() {
                            window_rect_moved(
                                (
                                    DOWN_FG_L.load(Ordering::Relaxed),
                                    DOWN_FG_T.load(Ordering::Relaxed),
                                    DOWN_FG_R.load(Ordering::Relaxed),
                                    DOWN_FG_B.load(Ordering::Relaxed),
                                ),
                                (now_rect.left, now_rect.top, now_rect.right, now_rect.bottom),
                            )
                        } else {
                            false
                        };
                        if !moved {
                            EDGE_ARMED.store(true, Ordering::Relaxed);
                            let target = HWND(HOOK_MSG_HWND.load(Ordering::Relaxed) as *mut _);
                            if !target.0.is_null() {
                                let lp = ((y as u16 as usize) << 16) | (x as u16 as usize);
                                let _ = PostMessageW(target, WM_EDGE_ARM, WPARAM(0), LPARAM(lp as isize));
                            }
                        }
                    } else if !near && EDGE_ARMED.load(Ordering::Relaxed) && x < mi.rcMonitor.right - 160 {
                        EDGE_ARMED.store(false, Ordering::Relaxed);
                        let target = HWND(HOOK_MSG_HWND.load(Ordering::Relaxed) as *mut _);
                        if !target.0.is_null() {
                            let _ = PostMessageW(target, WM_EDGE_DISARM, WPARAM(0), LPARAM(0));
                        }
                    }
                }
            }
        } else if msg == WM_LBUTTONDOWN {
            let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            DOWN_X.store(info.pt.x, Ordering::Relaxed);
            DOWN_Y.store(info.pt.y, Ordering::Relaxed);
            let fg = GetForegroundWindow();
            DOWN_FG_HWND.store(fg.0 as isize, Ordering::Relaxed);
            let mut r = RECT::default();
            if !fg.0.is_null() && GetWindowRect(fg, &mut r).is_ok() {
                DOWN_FG_L.store(r.left, Ordering::Relaxed);
                DOWN_FG_T.store(r.top, Ordering::Relaxed);
                DOWN_FG_R.store(r.right, Ordering::Relaxed);
                DOWN_FG_B.store(r.bottom, Ordering::Relaxed);
            }
            EDGE_ARMED.store(false, Ordering::Relaxed);
            LBUTTON_DOWN.store(true, Ordering::Relaxed);
        } else if msg == WM_LBUTTONUP {
            LBUTTON_DOWN.store(false, Ordering::Relaxed);
            if EDGE_ARMED.swap(false, Ordering::Relaxed) {
                let target = HWND(HOOK_MSG_HWND.load(Ordering::Relaxed) as *mut _);
                if !target.0.is_null() {
                    let _ = PostMessageW(target, WM_EDGE_DISARM, WPARAM(0), LPARAM(0));
                }
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShelfAnim {
    None,
    Expanding,
    Closing,
}

struct ShelfState {
    hwnd: HWND,
    d2d: Option<Rc<D2dContext>>,
    rt: Option<ID2D1HwndRenderTarget>,
    noise_brush: Option<ID2D1BitmapBrush>,
    theme: Theme,
    dpi: f32,
    visible: bool,
    expanded: bool,
    queue_mode: bool,
    anchor_y: i32,
    monitor_right: i32,
    monitor_top: i32,
    monitor_bottom: i32,
    anim: ShelfAnim,
    anim_start: Instant,
    curr_w: f32,
    curr_h: f32,
    start_w: f32,
    start_h: f32,
    curr_alpha: u8,
    start_alpha: u8,
    on_event: Box<dyn FnMut(AppEvent)>,
}

impl ShelfState {
    fn ensure_d2d(&mut self) -> Option<Rc<D2dContext>> {
        if let Some(ctx) = &self.d2d {
            return Some(Rc::clone(ctx));
        }
        let ctx = Rc::new(D2dContext::new().ok()?);
        self.d2d = Some(Rc::clone(&ctx));
        Some(ctx)
    }

    fn cancel_grace_timer(&self) {
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_DISARM_GRACE);
        }
    }

    fn start_grace_timer(&self) {
        if !self.visible {
            return;
        }
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_DISARM_GRACE);
            let _ = SetTimer(self.hwnd, TIMER_DISARM_GRACE, DISARM_GRACE_MS, None);
        }
    }

    fn start_anim(&mut self, mode: ShelfAnim) {
        self.anim = mode;
        self.anim_start = Instant::now();
        self.start_w = self.curr_w;
        self.start_h = self.curr_h;
        self.start_alpha = self.curr_alpha;
        unsafe {
            let _ = SetTimer(self.hwnd, TIMER_EDGE_ANIM, 8, None);
        }
    }

    fn stop_anim(&mut self) {
        self.anim = ShelfAnim::None;
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_EDGE_ANIM);
        }
    }

    fn apply_flush_geometry(&self, w_dip: f32, h_dip: f32, alpha: u8) {
        unsafe {
            let scale = self.dpi / 96.0;
            let w_px = (w_dip * scale).round() as i32;
            let h_px = (h_dip * scale).round() as i32;
            // Dock FLUSH against monitor_right (zero gap) so cursor at extreme edge never triggers DragLeave!
            let x = self.monitor_right - w_px;
            let y = (self.anchor_y - h_px / 2).clamp(
                self.monitor_top + 4,
                (self.monitor_bottom - h_px - 4).max(self.monitor_top + 4),
            );
            let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA);
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                y,
                w_px,
                h_px,
                SWP_NOACTIVATE,
            );
        }
    }

    fn show_sensor(&mut self, cursor_x: i32, cursor_y: i32) {
        self.cancel_grace_timer();
        if self.expanded && self.visible {
            return;
        }
        unsafe {
            let hmon = MonitorFromPoint(
                POINT {
                    x: cursor_x,
                    y: cursor_y,
                },
                MONITOR_DEFAULTTONEAREST,
            );
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
                return;
            }
            self.monitor_right = mi.rcMonitor.right;
            self.monitor_top = mi.rcWork.top;
            self.monitor_bottom = mi.rcWork.bottom;
            self.anchor_y = cursor_y;
            self.expanded = false;
            self.queue_mode = false;
            self.visible = true;
            self.stop_anim();
            self.dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
            self.curr_w = SENSOR_W_DIP;
            self.curr_h = SENSOR_H_DIP;
            self.curr_alpha = 200;
            self.apply_flush_geometry(self.curr_w, self.curr_h, self.curr_alpha);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            self.render(self.curr_w, self.curr_h);
        }
    }

    fn expand(&mut self, queue_mode: bool) {
        self.cancel_grace_timer();
        self.visible = true;
        self.expanded = true;
        self.queue_mode = queue_mode;
        if self.curr_w < 36.0 {
            self.curr_w = 42.0;
            self.curr_h = PILL_H_DIP;
            self.curr_alpha = 140;
        }
        self.apply_flush_geometry(self.curr_w, self.curr_h, self.curr_alpha);
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.start_anim(ShelfAnim::Expanding);
        self.render(self.curr_w, self.curr_h);
    }

    fn begin_hide_smooth(&mut self) {
        self.cancel_grace_timer();
        if !self.visible {
            return;
        }
        if !self.expanded {
            self.hide_now();
            return;
        }
        self.start_anim(ShelfAnim::Closing);
    }

    fn hide_now(&mut self) {
        self.cancel_grace_timer();
        self.stop_anim();
        self.visible = false;
        self.expanded = false;
        self.queue_mode = false;
        self.noise_brush = None;
        self.rt = None;
        self.d2d = None;
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        crate::trim_working_set();
    }

    fn tick_anim(&mut self) {
        let elapsed_ms = self.anim_start.elapsed().as_secs_f32() * 1000.0;
        match self.anim {
            ShelfAnim::None => {
                self.stop_anim();
            }
            ShelfAnim::Expanding => {
                let p = ease_out_cubic(elapsed_ms / 220.0);
                self.curr_w = self.start_w + (PILL_W_DIP - self.start_w) * p;
                self.curr_h = self.start_h + (PILL_H_DIP - self.start_h) * p;
                self.curr_alpha =
                    (self.start_alpha as f32 + (255.0 - self.start_alpha as f32) * p).round() as u8;
                self.apply_flush_geometry(self.curr_w, self.curr_h, self.curr_alpha);
                self.render(self.curr_w, self.curr_h);
                if elapsed_ms >= 220.0 {
                    self.curr_w = PILL_W_DIP;
                    self.curr_h = PILL_H_DIP;
                    self.curr_alpha = 255;
                    self.stop_anim();
                }
            }
            ShelfAnim::Closing => {
                let p = ease_out_cubic(elapsed_ms / 180.0);
                self.curr_w = self.start_w + (36.0 - self.start_w) * p;
                self.curr_alpha = (self.start_alpha as f32 * (1.0 - p)).round() as u8;
                self.apply_flush_geometry(self.curr_w, self.curr_h, self.curr_alpha);
                self.render(self.curr_w, self.curr_h);
                if elapsed_ms >= 180.0 {
                    self.hide_now();
                }
            }
        }
    }

    fn ensure_rt(&mut self, d2d: &D2dContext, w_px: u32, h_px: u32) {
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
        self.rt = d2d
            .create_hwnd_target(self.hwnd, w_px, h_px, self.dpi)
            .ok();
        if let Some(rt) = &self.rt {
            self.noise_brush = create_frosted_noise_brush(rt, self.theme.noise_opacity);
        }
    }

    fn render(&mut self, w: f32, h: f32) {
        let Some(d2d) = self.ensure_d2d() else {
            return;
        };
        let scale = self.dpi / 96.0;
        self.ensure_rt(&d2d, (w * scale).round() as u32, (h * scale).round() as u32);
        let Some(rt) = self.rt.clone() else {
            return;
        };
        let t = self.theme;
        let base: ID2D1RenderTarget = rt.clone().into();
        let stroke = &d2d.round_stroke;

        unsafe {
            rt.BeginDraw();
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            if !self.expanded {
                // Soft translucent edge glow bar inviting the drop
                let bar = rrect(w - 7.0, h * 0.22, w - 2.0, h * 0.78, 2.5);
                fill_round_rect(&base, bar, with_alpha(t.accent_fg, 0.72));
            } else {
                // Extend slightly off right edge so left corners are silky rounded, right edge sits flush.
                let outer = rrect(0.5, 0.5, w + 12.0, h - 0.5, 16.0);
                draw_liquid_glass_panel(&base, outer, &t, self.noise_brush.as_ref(), None);
                if self.queue_mode {
                    fill_round_rect(&base, outer, with_alpha(t.pin_color, 0.14));
                    stroke_specular_round_rect(
                        &base,
                        outer,
                        with_alpha(t.pin_color, 0.85),
                        with_alpha(t.pin_color, 0.25),
                        1.4,
                    );
                } else {
                    fill_round_rect(&base, outer, with_alpha(t.accent, 0.12));
                    stroke_specular_round_rect(
                        &base,
                        outer,
                        with_alpha(t.accent_fg, 0.86),
                        t.specular_outer_bot,
                        1.4,
                    );
                }

                if w >= 76.0 {
                    let cx = w * 0.5;
                    let cy = h * 0.39;
                    let ic_col = if self.queue_mode {
                        t.pin_color
                    } else {
                        t.accent_fg
                    };
                    draw_line_styled(&base, cx, cy - 13.0, cx, cy + 5.0, ic_col, 2.2, Some(stroke));
                    draw_line_styled(&base, cx - 7.5, cy - 2.0, cx, cy + 5.5, ic_col, 2.2, Some(stroke));
                    draw_line_styled(&base, cx + 7.5, cy - 2.0, cx, cy + 5.5, ic_col, 2.2, Some(stroke));
                    draw_line_styled(&base, cx - 12.0, cy + 12.5, cx + 12.0, cy + 12.5, ic_col, 2.0, Some(stroke));

                    let label = if self.queue_mode {
                        "Drop to\nQueue"
                    } else {
                        "Drop to\nCopy"
                    };
                    draw_text(
                        &base,
                        label,
                        &d2d.fmt_small_center,
                        rect(8.0, h * 0.55, w - 8.0, h - 24.0),
                        t.text_primary,
                    );
                    let hint = if self.queue_mode { "Queued" } else { "Shift Queue" };
                    draw_text(
                        &base,
                        hint,
                        &d2d.fmt_small_center,
                        rect(6.0, h - 26.0, w - 6.0, h - 8.0),
                        t.text_muted,
                    );
                }
            }

            if rt.EndDraw(None, None).is_err() {
                self.rt = None;
            }
        }
    }
}

#[implement(IDropTarget)]
struct ShelfDropTarget {
    state: Rc<RefCell<ShelfState>>,
}

impl IDropTarget_Impl for ShelfDropTarget_Impl {
    fn DragEnter(
        &self,
        pdataobj: Option<&IDataObject>,
        grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let supported = pdataobj.map(data_object_is_supported).unwrap_or(false);
        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = if supported {
                    DROPEFFECT_COPY
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
        if supported {
            let queue_mode = (grfkeystate.0 & MK_SHIFT.0) != 0;
            self.state.borrow_mut().expand(queue_mode);
        }
        Ok(())
    }

    fn DragOver(
        &self,
        grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let queue_mode = (grfkeystate.0 & MK_SHIFT.0) != 0;
        let mut s = self.state.borrow_mut();
        s.cancel_grace_timer();
        if s.expanded && s.queue_mode != queue_mode {
            s.queue_mode = queue_mode;
            let (w, h) = (s.curr_w, s.curr_h);
            s.render(w, h);
        }
        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = if s.expanded {
                    DROPEFFECT_COPY
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        self.state.borrow_mut().begin_hide_smooth();
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: Option<&IDataObject>,
        grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let queue = (grfkeystate.0 & MK_SHIFT.0) != 0;
        let evt = pdataobj.and_then(|d| extract_drop_event(d, queue));
        let mut s = self.state.borrow_mut();
        s.cancel_grace_timer();
        s.begin_hide_smooth();
        EDGE_ARMED.store(false, Ordering::Relaxed);
        if let Some(event) = evt {
            unsafe {
                if !pdweffect.is_null() {
                    *pdweffect = DROPEFFECT_COPY;
                }
            }
            (s.on_event)(event);
        } else if !pdweffect.is_null() {
            unsafe {
                *pdweffect = DROPEFFECT_NONE;
            }
        }
        Ok(())
    }
}

pub struct EdgeDropShelf {
    state: Rc<RefCell<ShelfState>>,
    _drop_target: IDropTarget,
    hook: HHOOK,
}

impl EdgeDropShelf {
    pub fn new(
        msg_hwnd: HWND,
        theme: Theme,
        on_event: Box<dyn FnMut(AppEvent)>,
    ) -> Result<Self, String> {
        HOOK_MSG_HWND.store(msg_hwnd.0 as isize, Ordering::Relaxed);
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let class_w: Vec<u16> = EDGE_CLASS.encode_utf16().chain(std::iter::once(0)).collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(edge_wndproc),
                hInstance: hinst,
                lpszClassName: PCWSTR(class_w.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                PCWSTR(class_w.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                28,
                240,
                None,
                None,
                hinst,
                None,
            )
            .map_err(|e| format!("CreateWindowExW edge shelf: {e}"))?;

            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 220, LWA_ALPHA);
            apply_acrylic_glass(hwnd, theme.is_dark);

            let state = Rc::new(RefCell::new(ShelfState {
                hwnd,
                d2d: None,
                rt: None,
                noise_brush: None,
                theme,
                dpi: GetDpiForWindow(hwnd).max(96) as f32,
                visible: false,
                expanded: false,
                queue_mode: false,
                anchor_y: 0,
                monitor_right: 0,
                monitor_top: 0,
                monitor_bottom: 0,
                anim: ShelfAnim::None,
                anim_start: Instant::now(),
                curr_w: SENSOR_W_DIP,
                curr_h: SENSOR_H_DIP,
                start_w: SENSOR_W_DIP,
                start_h: SENSOR_H_DIP,
                curr_alpha: 200,
                start_alpha: 200,
                on_event,
            }));
            SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                Rc::as_ptr(&state) as *const ShelfState as isize,
            );

            let drop_target: IDropTarget = ShelfDropTarget {
                state: Rc::clone(&state),
            }
            .into();
            RegisterDragDrop(hwnd, &drop_target)
                .map_err(|e| format!("RegisterDragDrop: {e}"))?;

            Ok(Self {
                state,
                _drop_target: drop_target,
                hook: HHOOK::default(),
            })
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if enabled && self.hook.is_invalid() {
            unsafe {
                let hinst = GetModuleHandleW(None).unwrap_or_default();
                if let Ok(h) = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_ll_proc), hinst, 0) {
                    self.hook = h;
                }
            }
        } else if !enabled && !self.hook.is_invalid() {
            unsafe {
                let _ = UnhookWindowsHookEx(self.hook);
            }
            self.hook = HHOOK::default();
            EDGE_ARMED.store(false, Ordering::Relaxed);
            self.state.borrow_mut().hide_now();
        }
    }

    pub fn set_theme(&mut self, theme: Theme) {
        let mut s = self.state.borrow_mut();
        s.theme = theme;
        s.noise_brush = None;
        apply_acrylic_glass(s.hwnd, theme.is_dark);
    }

    pub fn arm(&mut self, x: i32, y: i32) {
        self.state.borrow_mut().show_sensor(x, y);
    }

    pub fn disarm(&mut self) {
        // Grace period prevents WM_LBUTTONUP from hiding the shelf before OLE calls IDropTarget::Drop().
        self.state.borrow().start_grace_timer();
    }
}

impl Drop for EdgeDropShelf {
    fn drop(&mut self) {
        self.set_enabled(false);
        unsafe {
            let hwnd = self.state.borrow().hwnd;
            let _ = RevokeDragDrop(hwnd);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(hwnd);
        }
    }
}

unsafe extern "system" fn edge_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        if !cs.lpCreateParams.is_null() {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        }
        return LRESULT(0);
    }
    let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA)
        as *const RefCell<ShelfState>;
    if !ptr.is_null() && msg == WM_TIMER {
        let cell = &*ptr;
        if let Ok(mut s) = cell.try_borrow_mut() {
            if wparam.0 == TIMER_DISARM_GRACE {
                s.begin_hide_smooth();
                return LRESULT(0);
            } else if wparam.0 == TIMER_EDGE_ANIM {
                s.tick_anim();
                return LRESULT(0);
            }
        }
    }
    if msg == WM_PAINT {
        let mut ps = PAINTSTRUCT::default();
        let _ = BeginPaint(hwnd, &mut ps);
        let _ = EndPaint(hwnd, &ps);
        let _ = ValidateRect(hwnd, None);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

// ---- OLE IDataObject extraction helpers ----

fn reg_fmt(name: &str) -> u16 {
    let w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { RegisterClipboardFormatW(PCWSTR(w.as_ptr())) as u16 }
}

fn formatetc(cf: u16, tymed: u32, lindex: i32) -> FORMATETC {
    FORMATETC {
        cfFormat: cf,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex,
        tymed,
    }
}

fn has_format(data: &IDataObject, cf: u16, tymed: u32, lindex: i32) -> bool {
    if cf == 0 {
        return false;
    }
    let fmt = formatetc(cf, tymed, lindex);
    unsafe { data.QueryGetData(&fmt).is_ok() }
}

fn data_object_is_supported(data: &IDataObject) -> bool {
    has_format(data, reg_fmt("PNG"), TYMED_HGLOBAL.0 as u32, -1)
        || has_format(data, CF_DIBV5.0, TYMED_HGLOBAL.0 as u32, -1)
        || has_format(data, CF_DIB.0, TYMED_HGLOBAL.0 as u32, -1)
        || has_format(data, CF_HDROP.0, TYMED_HGLOBAL.0 as u32, -1)
        || has_format(
            data,
            reg_fmt("FileContents"),
            (TYMED_ISTREAM.0 | TYMED_HGLOBAL.0) as u32,
            0,
        )
        || has_format(
            data,
            reg_fmt("UniformResourceLocatorW"),
            TYMED_HGLOBAL.0 as u32,
            -1,
        )
        || has_format(data, reg_fmt("HTML Format"), TYMED_HGLOBAL.0 as u32, -1)
        || has_format(data, CF_UNICODETEXT.0, TYMED_HGLOBAL.0 as u32, -1)
}

fn read_hglobal_bytes(data: &IDataObject, cf: u16, lindex: i32) -> Option<Vec<u8>> {
    if cf == 0 {
        return None;
    }
    let fmt = formatetc(cf, TYMED_HGLOBAL.0 as u32, lindex);
    unsafe {
        let mut stg = data.GetData(&fmt).ok()?;
        let out = if stg.tymed == TYMED_HGLOBAL.0 as u32 {
            let h = stg.u.hGlobal;
            let size = GlobalSize(HGLOBAL(h.0));
            if size > 0 {
                let ptr = GlobalLock(HGLOBAL(h.0)) as *const u8;
                if !ptr.is_null() {
                    let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
                    let _ = GlobalUnlock(HGLOBAL(h.0));
                    Some(bytes)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        ReleaseStgMedium(&mut stg);
        out
    }
}

fn read_file_contents_bytes(data: &IDataObject) -> Option<Vec<u8>> {
    let cf = reg_fmt("FileContents");
    if cf == 0 {
        return None;
    }
    let fmt = formatetc(cf, (TYMED_ISTREAM.0 | TYMED_HGLOBAL.0) as u32, 0);
    unsafe {
        let mut stg = data.GetData(&fmt).ok()?;
        let out = if stg.tymed == TYMED_ISTREAM.0 as u32 {
            let stream_ref = stg.u.pstm.as_ref()?;
            let mut all = Vec::new();
            let mut buf = [0u8; 65536];
            loop {
                let mut read = 0u32;
                let hr = stream_ref.Read(
                    buf.as_mut_ptr() as *mut _,
                    buf.len() as u32,
                    Some(&mut read),
                );
                if hr.is_err() || read == 0 {
                    break;
                }
                all.extend_from_slice(&buf[..read as usize]);
                if all.len() > 100 * 1024 * 1024 {
                    all.clear();
                    break;
                }
            }
            if all.is_empty() {
                None
            } else {
                Some(all)
            }
        } else if stg.tymed == TYMED_HGLOBAL.0 as u32 {
            let h = stg.u.hGlobal;
            let size = GlobalSize(HGLOBAL(h.0));
            if size > 0 {
                let ptr = GlobalLock(HGLOBAL(h.0)) as *const u8;
                if !ptr.is_null() {
                    let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
                    let _ = GlobalUnlock(HGLOBAL(h.0));
                    Some(bytes)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        ReleaseStgMedium(&mut stg);
        out
    }
}

fn read_hdrop_paths(data: &IDataObject) -> Option<Vec<String>> {
    let fmt = formatetc(CF_HDROP.0, TYMED_HGLOBAL.0 as u32, -1);
    unsafe {
        let mut stg = data.GetData(&fmt).ok()?;
        let mut paths = Vec::new();
        if stg.tymed == TYMED_HGLOBAL.0 as u32 {
            let hdrop = HDROP(stg.u.hGlobal.0);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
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
        }
        ReleaseStgMedium(&mut stg);
        if paths.is_empty() {
            None
        } else {
            Some(paths)
        }
    }
}

fn utf16_nul_to_string(bytes: &[u8]) -> String {
    let u16s: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&ch| ch != 0)
        .collect();
    String::from_utf16_lossy(&u16s)
}

fn extract_drop_event(data: &IDataObject, queue: bool) -> Option<AppEvent> {
    // 1. Direct PNG stream (100% lossless byte-for-byte).
    if let Some(bytes) = read_hglobal_bytes(data, reg_fmt("PNG"), -1) {
        if let Ok((full_png, thumb_png, w, h)) = make_lossless_image_clip(&bytes) {
            return Some(AppEvent::EdgeDropCompleted {
                clip: NewClip {
                    payload: NewClipPayload::Image {
                        png_bytes: full_png,
                        thumb_png_bytes: thumb_png,
                        width: w,
                        height: h,
                    },
                    source_app: Some("Edge Drop".to_string()),
                    source_title: Some(format!("{w}×{h}")),
                    pinned: false,
                    ocr_text: None,
                },
                queue,
            });
        }
    }

    // 2. CF_DIBV5 / CF_DIB.
    for cf in [CF_DIBV5.0, CF_DIB.0] {
        if let Some(dib) = read_hglobal_bytes(data, cf, -1) {
            if let Ok((rgba, w, h)) = decode_dib_to_rgba(&dib) {
                if let Ok((full_png, thumb_png)) = make_image_pair_from_rgba(&rgba, w, h) {
                    return Some(AppEvent::EdgeDropCompleted {
                        clip: NewClip {
                            payload: NewClipPayload::Image {
                                png_bytes: full_png,
                                thumb_png_bytes: thumb_png,
                                width: w,
                                height: h,
                            },
                            source_app: Some("Edge Drop".to_string()),
                            source_title: Some(format!("{w}×{h}")),
                            pinned: false,
                            ocr_text: None,
                        },
                        queue,
                    });
                }
            }
        }
    }

    // 3. Explorer files (CF_HDROP): single image file -> lossless full-res Image clip.
    if let Some(paths) = read_hdrop_paths(data) {
        if paths.len() == 1 && is_image_extension(&paths[0]) {
            if let Ok(file_bytes) = std::fs::read(&paths[0]) {
                if let Ok((full_png, thumb_png, w, h)) = make_lossless_image_clip(&file_bytes) {
                    let fname = std::path::Path::new(&paths[0])
                        .file_name()
                        .and_then(|s| s.to_str())
                        .map(|s| s.to_string());
                    return Some(AppEvent::EdgeDropCompleted {
                        clip: NewClip {
                            payload: NewClipPayload::Image {
                                png_bytes: full_png,
                                thumb_png_bytes: thumb_png,
                                width: w,
                                height: h,
                            },
                            source_app: Some("Edge Drop".to_string()),
                            source_title: fname,
                            pinned: false,
                            ocr_text: None,
                        },
                        queue,
                    });
                }
            }
        }
        return Some(AppEvent::EdgeDropCompleted {
            clip: NewClip {
                payload: NewClipPayload::Files { paths },
                source_app: Some("Edge Drop".to_string()),
                source_title: None,
                pinned: false,
                ocr_text: None,
            },
            queue,
        });
    }

    // 4. Browser virtual FileContents stream (Chrome/Edge dragged images).
    if let Some(bytes) = read_file_contents_bytes(data) {
        if let Ok((full_png, thumb_png, w, h)) = make_lossless_image_clip(&bytes) {
            return Some(AppEvent::EdgeDropCompleted {
                clip: NewClip {
                    payload: NewClipPayload::Image {
                        png_bytes: full_png,
                        thumb_png_bytes: thumb_png,
                        width: w,
                        height: h,
                    },
                    source_app: Some("Edge Drop".to_string()),
                    source_title: Some(format!("{w}×{h}")),
                    pinned: false,
                    ocr_text: None,
                },
                queue,
            });
        }
    }

    let html_opt = read_hglobal_bytes(data, reg_fmt("HTML Format"), -1).and_then(|b| {
        let nul = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        String::from_utf8(b[..nul].to_vec()).ok()
    });

    // 5. Inline base64 data:image/... inside HTML Format.
    if let Some(html) = &html_opt {
        if let Some(img_bytes) = extract_data_uri_image_from_html(html) {
            if let Ok((full_png, thumb_png, w, h)) = make_lossless_image_clip(&img_bytes) {
                return Some(AppEvent::EdgeDropCompleted {
                    clip: NewClip {
                        payload: NewClipPayload::Image {
                            png_bytes: full_png,
                            thumb_png_bytes: thumb_png,
                            width: w,
                            height: h,
                        },
                        source_app: Some("Edge Drop".to_string()),
                        source_title: Some(format!("{w}×{h}")),
                        pinned: false,
                        ocr_text: None,
                    },
                    queue,
                });
            }
        }
        // 5b. Webpage <img src="https://...">: fetch exact full-res image asynchronously via WinHTTP!
        if let Some(img_url) = extract_img_url_from_html(html) {
            return Some(AppEvent::EdgeDropImageUrl {
                url: img_url,
                queue,
            });
        }
    }

    // 6. Dragged URL (UniformResourceLocatorW).
    if let Some(raw) = read_hglobal_bytes(data, reg_fmt("UniformResourceLocatorW"), -1) {
        let url = utf16_nul_to_string(&raw).trim().to_string();
        if !url.is_empty() {
            return Some(AppEvent::EdgeDropCompleted {
                clip: NewClip {
                    payload: NewClipPayload::Text {
                        text: url,
                        html: html_opt,
                    },
                    source_app: Some("Edge Drop".to_string()),
                    source_title: None,
                    pinned: false,
                    ocr_text: None,
                },
                queue,
            });
        }
    }

    // 7. Highlighted text (CF_UNICODETEXT + optional HTML Format).
    if let Some(raw) = read_hglobal_bytes(data, CF_UNICODETEXT.0, -1) {
        let text = utf16_nul_to_string(&raw);
        if !text.is_empty() {
            return Some(AppEvent::EdgeDropCompleted {
                clip: NewClip {
                    payload: NewClipPayload::Text {
                        text,
                        html: html_opt,
                    },
                    source_app: Some("Edge Drop".to_string()),
                    source_title: None,
                    pinned: false,
                    ocr_text: None,
                },
                queue,
            });
        }
    }

    None
}

/// Extracts the first `<img ... src="http(s)://...">` URL from an HTML fragment.
pub fn extract_img_url_from_html(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find("<img") {
        let tag_start = search_from + rel;
        let tag_end = lower[tag_start..].find('>').map(|o| tag_start + o).unwrap_or(html.len());
        let tag = &html[tag_start..tag_end];
        let tag_l = &lower[tag_start..tag_end];
        if let Some(src_pos) = tag_l.find("src=") {
            let after = tag[src_pos + 4..].trim_start();
            let url = if let Some(q) = after.chars().next().filter(|&c| c == '"' || c == '\'') {
                let inner = &after[1..];
                let end = inner.find(q).unwrap_or(inner.len());
                &inner[..end]
            } else {
                let end = after.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(after.len());
                &after[..end]
            };
            let decoded = url.replace("&amp;", "&");
            let dec_l = decoded.to_ascii_lowercase();
            if dec_l.starts_with("https://") || dec_l.starts_with("http://") {
                return Some(decoded);
            }
        }
        search_from = tag_end.saturating_add(1);
    }
    None
}

/// Parses an HTTP(S) URL into (is_https, host, port, path_and_query).
pub fn parse_http_url(url: &str) -> Option<(bool, String, u16, String)> {
    let (is_https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return None;
    };
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].to_string()),
        None => (rest, "/".to_string()),
    };
    let (host, port) = match authority.rfind(':') {
        Some(idx) if !authority[idx + 1..].contains(']') => {
            let p = authority[idx + 1..].parse::<u16>().ok()?;
            (authority[..idx].to_string(), p)
        }
        _ => (authority.to_string(), if is_https { 443 } else { 80 }),
    };
    if host.is_empty() {
        return None;
    }
    Some((is_https, host, port, path))
}

/// Downloads full-resolution image bytes natively via Windows WinHTTP (zero extra dependencies).
pub fn download_image_bytes_winhttp(url: &str) -> Result<Vec<u8>, String> {
    let (is_https, host, port, path) =
        parse_http_url(url).ok_or_else(|| "unsupported image URL".to_string())?;
    let ua: Vec<u16> = "MultiCopy/1.0\0".encode_utf16().collect();
    let host_w: Vec<u16> = host.encode_utf16().chain(std::iter::once(0)).collect();
    let verb_w: Vec<u16> = "GET\0".encode_utf16().collect();
    let path_w: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();

    unsafe {
        let session = WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err("WinHttpOpen failed".to_string());
        }
        let _ = WinHttpSetTimeouts(session, 5000, 5000, 8000, 10000);

        let connect = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), port, 0);
        if connect.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpConnect failed".to_string());
        }

        let flags = if is_https { WINHTTP_FLAG_SECURE } else { Default::default() };
        let req = WinHttpOpenRequest(
            connect,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        );
        if req.is_null() {
            let _ = WinHttpCloseHandle(connect);
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpOpenRequest failed".to_string());
        }

        let ok = WinHttpSendRequest(req, None, None, 0, 0, 0).is_ok()
            && WinHttpReceiveResponse(req, std::ptr::null_mut()).is_ok();
        let mut out = Vec::new();
        if ok {
            let mut buf = [0u8; 32768];
            loop {
                let mut read = 0u32;
                if WinHttpReadData(req, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut read)
                    .is_err()
                    || read == 0
                {
                    break;
                }
                out.extend_from_slice(&buf[..read as usize]);
                if out.len() > 50 * 1024 * 1024 {
                    out.clear();
                    break;
                }
            }
        }

        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(connect);
        let _ = WinHttpCloseHandle(session);

        if out.is_empty() {
            Err("empty HTTP response".to_string())
        } else {
            Ok(out)
        }
    }
}

/// Extracts and decodes the first `data:image/...;base64,...` URI from an HTML fragment.
pub fn extract_data_uri_image_from_html(html: &str) -> Option<Vec<u8>> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("data:image/")?;
    let rest = &html[start..];
    let marker = rest.to_ascii_lowercase().find(";base64,")?;
    let b64_start = &rest[marker + 8..];
    let end = b64_start
        .find(|c: char| matches!(c, '"' | '\'' | '>' | ')' | ' ' | '\r' | '\n'))
        .unwrap_or(b64_start.len());
    decode_base64(&b64_start[..end])
}

pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if clean.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity((clean.len() * 3) / 4);
    for chunk in clean.chunks(4) {
        if chunk.len() < 2 {
            return None;
        }
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk.len() > 2 && chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push(((b & 0x0F) << 4) | (c >> 2));
            if chunk.len() > 3 && chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push(((c & 0x03) << 6) | d);
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_and_snap_guards() {
        assert!(is_near_right_edge(1890, 1920, 42));
        assert!(is_near_right_edge(1920, 1920, 42));
        assert!(!is_near_right_edge(1850, 1920, 42));

        assert!(!window_rect_moved((0, 0, 800, 600), (1, 0, 800, 600)));
        assert!(window_rect_moved((0, 0, 800, 600), (12, 0, 812, 600)));
        assert!(drag_dist_ok(100, 100, 125, 100));
        assert!(!drag_dist_ok(100, 100, 105, 105));
    }

    #[test]
    fn html_data_uri_and_img_url_parsing() {
        let html = r#"<html><body><img src="data:image/png;base64,iVBORw0K" alt="x"></body></html>"#;
        let bytes = extract_data_uri_image_from_html(html).expect("decode data uri");
        assert_eq!(&bytes[..4], b"\x89PNG");
        assert_eq!(decode_base64("SGVsbG8=").unwrap(), b"Hello");

        let img_html = r#"<img alt="pic" src="https://cdn.example.com/a.jpg?w=1200&amp;q=90">"#;
        assert_eq!(
            extract_img_url_from_html(img_html).as_deref(),
            Some("https://cdn.example.com/a.jpg?w=1200&q=90")
        );
        assert_eq!(
            parse_http_url("https://cdn.example.com:8443/a.png?x=1"),
            Some((true, "cdn.example.com".into(), 8443, "/a.png?x=1".into()))
        );
    }
}
