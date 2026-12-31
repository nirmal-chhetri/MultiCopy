use crate::capture::{is_image_extension, make_image_pair_from_rgba, make_lossless_image_clip};
use crate::clipboard::decode_dib_to_rgba;
use crate::model::{AppEvent, NewClip, NewClipPayload};
use crate::theme::{with_alpha, Theme};
use crate::ui::d2d::{
    apply_acrylic_glass, draw_line_styled, draw_text, fill_glass_surface, fill_round_rect, rect,
    rrect, stroke_specular_round_rect, D2dContext,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, Ordering};
use windows::core::{implement, PCWSTR};
use windows::Win32::Foundation::{
    HGLOBAL, HINSTANCE, HWND, LPARAM, LRESULT, POINT, POINTL, RECT, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    ID2D1HwndRenderTarget, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, MonitorFromPoint, ValidateRect, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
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
    GetWindowRect, PostMessageW, RegisterClassW, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, SetWindowsHookExW, UnhookWindowsHookEx, CREATESTRUCTW,
    GWLP_USERDATA, HHOOK, HWND_TOPMOST, MSLLHOOKSTRUCT, SWP_NOACTIVATE, SW_HIDE,
    SW_SHOWNOACTIVATE, WH_MOUSE_LL, WM_APP, WM_CREATE, WM_DESTROY, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const EDGE_CLASS: &str = "MultiCopyEdgeDropShelf";
pub const WM_EDGE_ARM: u32 = WM_APP + 20;
pub const WM_EDGE_DISARM: u32 = WM_APP + 21;

const SENSOR_W_DIP: f32 = 20.0;
const SENSOR_H_DIP: f32 = 220.0;
const PILL_W_DIP: f32 = 104.0;
const PILL_H_DIP: f32 = 136.0;
const EDGE_TRIGGER_PX: i32 = 26;
const MIN_DRAG_PX: i32 = 24;

// Lock-free atomics for near-zero-cost WH_MOUSE_LL fast path.
static HOOK_MSG_HWND: AtomicIsize = AtomicIsize::new(0);
static LBUTTON_DOWN: AtomicBool = AtomicBool::new(false);
static EDGE_ARMED: AtomicBool = AtomicBool::new(false);
static DOWN_X: AtomicI32 = AtomicI32::new(0);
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

unsafe extern "system" fn mouse_ll_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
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
                    } else if !near && EDGE_ARMED.load(Ordering::Relaxed) && x < mi.rcMonitor.right - 130 {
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

struct ShelfState {
    hwnd: HWND,
    d2d: Option<Rc<D2dContext>>,
    rt: Option<ID2D1HwndRenderTarget>,
    theme: Theme,
    dpi: f32,
    expanded: bool,
    queue_mode: bool,
    anchor_y: i32,
    monitor_right: i32,
    monitor_top: i32,
    monitor_bottom: i32,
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

    fn show_sensor(&mut self, cursor_x: i32, cursor_y: i32) {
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
            self.dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
            let scale = self.dpi / 96.0;
            let w_px = (SENSOR_W_DIP * scale).round() as i32;
            let h_px = (SENSOR_H_DIP * scale).round() as i32;
            let x = self.monitor_right - w_px;
            let y = (cursor_y - h_px / 2).clamp(
                self.monitor_top,
                (self.monitor_bottom - h_px).max(self.monitor_top),
            );
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                y,
                w_px,
                h_px,
                SWP_NOACTIVATE,
            );
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            // Render a whisper-subtle edge strip immediately (zero wait on DragEnter).
            self.render(SENSOR_W_DIP, SENSOR_H_DIP);
        }
    }

    fn expand(&mut self, queue_mode: bool) {
        self.expanded = true;
        self.queue_mode = queue_mode;
        unsafe {
            let scale = self.dpi / 96.0;
            let w_px = (PILL_W_DIP * scale).round() as i32;
            let h_px = (PILL_H_DIP * scale).round() as i32;
            let pad = (6.0 * scale).round() as i32;
            let x = self.monitor_right - w_px - pad;
            let y = (self.anchor_y - h_px / 2).clamp(
                self.monitor_top + pad,
                (self.monitor_bottom - h_px - pad).max(self.monitor_top + pad),
            );
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                y,
                w_px,
                h_px,
                SWP_NOACTIVATE,
            );
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            self.render(PILL_W_DIP, PILL_H_DIP);
        }
    }

    fn hide(&mut self) {
        self.expanded = false;
        self.queue_mode = false;
        self.rt = None;
        self.d2d = None;
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        crate::trim_working_set();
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
                // Nearly invisible right-edge handle so users sense the drop dock without visual noise.
                let bar = rrect(w - 5.0, h * 0.25, w - 1.5, h * 0.75, 2.0);
                fill_round_rect(&base, bar, with_alpha(t.accent_fg, 0.55));
            } else {
                let outer = rrect(0.5, 0.5, w - 0.5, h - 0.5, 14.0);
                fill_glass_surface(&base, outer, t.glass_top, t.glass_mid, t.glass_bot);
                if self.queue_mode {
                    fill_round_rect(&base, outer, with_alpha(t.pin_color, 0.14));
                    stroke_specular_round_rect(
                        &base,
                        outer,
                        with_alpha(t.pin_color, 0.70),
                        with_alpha(t.pin_color, 0.22),
                        1.4,
                    );
                } else {
                    fill_round_rect(&base, outer, with_alpha(t.accent, 0.12));
                    stroke_specular_round_rect(
                        &base,
                        outer,
                        with_alpha(t.accent_fg, 0.72),
                        t.specular_outer_bot,
                        1.4,
                    );
                }

                // Crisp minimalist rounded arrow-into-tray icon
                let cx = w * 0.5;
                let cy = h * 0.40;
                let ic_col = if self.queue_mode {
                    t.pin_color
                } else {
                    t.accent_fg
                };
                draw_line_styled(&base, cx, cy - 12.0, cx, cy + 5.0, ic_col, 2.2, Some(stroke));
                draw_line_styled(&base, cx - 7.0, cy - 1.5, cx, cy + 5.5, ic_col, 2.2, Some(stroke));
                draw_line_styled(&base, cx + 7.0, cy - 1.5, cx, cy + 5.5, ic_col, 2.2, Some(stroke));
                draw_line_styled(&base, cx - 11.0, cy + 12.0, cx + 11.0, cy + 12.0, ic_col, 2.0, Some(stroke));

                let label = if self.queue_mode {
                    "Drop to\nQueue"
                } else {
                    "Drop to\nCopy"
                };
                draw_text(
                    &base,
                    label,
                    &d2d.fmt_small_center,
                    rect(8.0, h * 0.56, w - 8.0, h - 22.0),
                    t.text_primary,
                );
                let hint = if self.queue_mode { "Queue" } else { "Shift Queue" };
                draw_text(
                    &base,
                    hint,
                    &d2d.fmt_small_center,
                    rect(6.0, h - 24.0, w - 6.0, h - 6.0),
                    t.text_muted,
                );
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
        if s.expanded && s.queue_mode != queue_mode {
            s.queue_mode = queue_mode;
            s.render(PILL_W_DIP, PILL_H_DIP);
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
        self.state.borrow_mut().hide();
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
        let extracted = pdataobj.and_then(extract_new_clip);
        let mut s = self.state.borrow_mut();
        s.hide();
        EDGE_ARMED.store(false, Ordering::Relaxed);
        if let Some(clip) = extracted {
            unsafe {
                if !pdweffect.is_null() {
                    *pdweffect = DROPEFFECT_COPY;
                }
            }
            (s.on_event)(AppEvent::EdgeDropCompleted { clip, queue });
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
                WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                PCWSTR(class_w.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                20,
                200,
                None,
                None,
                hinst,
                None,
            )
            .map_err(|e| format!("CreateWindowExW edge shelf: {e}"))?;

            apply_acrylic_glass(hwnd, theme.is_dark);

            let state = Rc::new(RefCell::new(ShelfState {
                hwnd,
                d2d: None,
                rt: None,
                theme,
                dpi: GetDpiForWindow(hwnd).max(96) as f32,
                expanded: false,
                queue_mode: false,
                anchor_y: 0,
                monitor_right: 0,
                monitor_top: 0,
                monitor_bottom: 0,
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
            self.state.borrow_mut().hide();
        }
    }

    pub fn set_theme(&mut self, theme: Theme) {
        let mut s = self.state.borrow_mut();
        s.theme = theme;
        apply_acrylic_glass(s.hwnd, theme.is_dark);
    }

    pub fn arm(&mut self, x: i32, y: i32) {
        self.state.borrow_mut().show_sensor(x, y);
    }

    pub fn disarm(&mut self) {
        if !self.state.borrow().expanded {
            self.state.borrow_mut().hide();
        } else {
            self.state.borrow_mut().hide();
        }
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
    if msg == WM_PAINT {
        let mut ps = PAINTSTRUCT::default();
        let _ = BeginPaint(hwnd, &mut ps);
        let _ = EndPaint(hwnd, &ps);
        let _ = ValidateRect(hwnd, None);
        return LRESULT(0);
    }
    if msg == WM_DESTROY {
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
                // Safety guard: cap virtual stream at 100 MB.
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

fn extract_new_clip(data: &IDataObject) -> Option<NewClip> {
    // 1. Direct PNG stream (100% lossless byte-for-byte).
    if let Some(bytes) = read_hglobal_bytes(data, reg_fmt("PNG"), -1) {
        if let Ok((full_png, thumb_png, w, h)) = make_lossless_image_clip(&bytes) {
            return Some(NewClip {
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
            });
        }
    }

    // 2. CF_DIBV5 / CF_DIB.
    for cf in [CF_DIBV5.0, CF_DIB.0] {
        if let Some(dib) = read_hglobal_bytes(data, cf, -1) {
            if let Ok((rgba, w, h)) = decode_dib_to_rgba(&dib) {
                if let Ok((full_png, thumb_png)) = make_image_pair_from_rgba(&rgba, w, h) {
                    return Some(NewClip {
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
                    });
                }
            }
        }
    }

    // 3. Explorer files (CF_HDROP): single image file -> lossless full-res Image clip!
    if let Some(paths) = read_hdrop_paths(data) {
        if paths.len() == 1 && is_image_extension(&paths[0]) {
            if let Ok(file_bytes) = std::fs::read(&paths[0]) {
                if let Ok((full_png, thumb_png, w, h)) = make_lossless_image_clip(&file_bytes) {
                    let fname = std::path::Path::new(&paths[0])
                        .file_name()
                        .and_then(|s| s.to_str())
                        .map(|s| s.to_string());
                    return Some(NewClip {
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
                    });
                }
            }
        }
        return Some(NewClip {
            payload: NewClipPayload::Files { paths },
            source_app: Some("Edge Drop".to_string()),
            source_title: None,
            pinned: false,
            ocr_text: None,
        });
    }

    // 4. Browser virtual FileContents stream (Chrome/Edge dragged images).
    if let Some(bytes) = read_file_contents_bytes(data) {
        if let Ok((full_png, thumb_png, w, h)) = make_lossless_image_clip(&bytes) {
            return Some(NewClip {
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
                return Some(NewClip {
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
                });
            }
        }
    }

    // 6. Dragged URL (UniformResourceLocatorW).
    if let Some(raw) = read_hglobal_bytes(data, reg_fmt("UniformResourceLocatorW"), -1) {
        let url = utf16_nul_to_string(&raw).trim().to_string();
        if !url.is_empty() {
            return Some(NewClip {
                payload: NewClipPayload::Text {
                    text: url,
                    html: html_opt,
                },
                source_app: Some("Edge Drop".to_string()),
                source_title: None,
                pinned: false,
                ocr_text: None,
            });
        }
    }

    // 7. Highlighted text (CF_UNICODETEXT + optional HTML Format).
    if let Some(raw) = read_hglobal_bytes(data, CF_UNICODETEXT.0, -1) {
        let text = utf16_nul_to_string(&raw);
        if !text.is_empty() {
            return Some(NewClip {
                payload: NewClipPayload::Text {
                    text,
                    html: html_opt,
                },
                source_app: Some("Edge Drop".to_string()),
                source_title: None,
                pinned: false,
                ocr_text: None,
            });
        }
    }

    None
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
        assert!(is_near_right_edge(1910, 1920, 26));
        assert!(is_near_right_edge(1920, 1920, 26));
        assert!(!is_near_right_edge(1850, 1920, 26));

        assert!(!window_rect_moved((0, 0, 800, 600), (1, 0, 800, 600)));
        assert!(window_rect_moved((0, 0, 800, 600), (12, 0, 812, 600)));
        assert!(drag_dist_ok(100, 100, 130, 100));
        assert!(!drag_dist_ok(100, 100, 105, 105));
    }

    #[test]
    fn html_data_uri_base64_decode() {
        let html = r#"<html><body><img src="data:image/png;base64,iVBORw0K" alt="x"></body></html>"#;
        let bytes = extract_data_uri_image_from_html(html).expect("decode data uri");
        assert_eq!(&bytes[..4], b"\x89PNG");
        assert_eq!(decode_base64("SGVsbG8=").unwrap(), b"Hello");
    }
}
