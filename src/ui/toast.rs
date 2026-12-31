use crate::theme::Theme;
use crate::ui::d2d::{
    apply_acrylic_glass, create_frosted_noise_brush, draw_glass_lens, draw_liquid_glass_panel,
    draw_text, rect, rrect, D2dContext,
};
use std::rc::Rc;
use std::time::Instant;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{ID2D1BitmapBrush, ID2D1HwndRenderTarget, ID2D1RenderTarget};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, ValidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetWindowLongPtrW, KillTimer, RegisterClassW,
    SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    SystemParametersInfoW, CREATESTRUCTW, GWLP_USERDATA, HWND_TOPMOST, LWA_ALPHA, SPI_GETWORKAREA,
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, WM_CREATE, WM_DESTROY,
    WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

const TIMER_HIDE: usize = 1;
const TIMER_ANIM: usize = 2;
const TOAST_CLASS: &str = "MultiCopyToastWindow";

#[inline]
fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToastPhase {
    Hidden,
    Entering,
    Holding,
    Exiting,
}

pub struct ToastWindow {
    hwnd: HWND,
    d2d: Rc<D2dContext>,
    rt: Option<ID2D1HwndRenderTarget>,
    noise_brush: Option<ID2D1BitmapBrush>,
    theme: Theme,
    message: String,
    accent_tag: Option<String>,
    width_dip: f32,
    height_dip: f32,
    base_x_px: i32,
    base_y_px: i32,
    dpi: f32,
    phase: ToastPhase,
    phase_start: Instant,
}

impl ToastWindow {
    pub fn new(d2d: Rc<D2dContext>, theme: Theme) -> Result<Box<Self>, String> {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let class_w: Vec<u16> = TOAST_CLASS.encode_utf16().chain(std::iter::once(0)).collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(toast_wndproc),
                hInstance: hinst,
                lpszClassName: PCWSTR(class_w.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let mut toast = Box::new(Self {
                hwnd: HWND::default(),
                d2d,
                rt: None,
                noise_brush: None,
                theme,
                message: String::new(),
                accent_tag: None,
                width_dip: 260.0,
                height_dip: 38.0,
                base_x_px: 0,
                base_y_px: 0,
                dpi: 96.0,
                phase: ToastPhase::Hidden,
                phase_start: Instant::now(),
            });

            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                PCWSTR(class_w.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                260,
                38,
                None,
                None,
                hinst,
                Some(toast.as_mut() as *mut ToastWindow as *const _),
            )
            .map_err(|e| format!("CreateWindowExW toast: {e}"))?;

            toast.hwnd = hwnd;
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 248, LWA_ALPHA);
            apply_acrylic_glass(hwnd, theme.is_dark);
            toast.dpi = GetDpiForWindow(hwnd).max(96) as f32;
            Ok(toast)
        }
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        self.noise_brush = None;
        apply_acrylic_glass(self.hwnd, theme.is_dark);
    }

    pub fn show(&mut self, tag: Option<&str>, message: &str, duration_ms: u32) {
        self.accent_tag = tag.map(|s| s.to_string());
        self.message = message.to_string();

        let tag_w = self
            .accent_tag
            .as_deref()
            .map(|t| self.d2d.measure_text_width(t, &self.d2d.fmt_badge) + 18.0)
            .unwrap_or(0.0);
        let msg_w = self.d2d.measure_text_width(&self.message, &self.d2d.fmt_small);
        self.width_dip = (tag_w + msg_w + 36.0).clamp(160.0, 440.0);
        self.height_dip = 38.0;

        unsafe {
            self.dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
            let scale = self.dpi / 96.0;
            let w_px = (self.width_dip * scale).round() as i32;
            let h_px = (self.height_dip * scale).round() as i32;

            let mut work = RECT::default();
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut work as *mut _ as *mut _),
                Default::default(),
            );
            let margin = (18.0 * scale).round() as i32;
            let x = work.right - w_px - margin;
            let y = work.bottom - h_px - margin;
            self.base_x_px = x;
            self.base_y_px = y;

            let offset = (10.0 * scale).round() as i32;
            let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), 20, LWA_ALPHA);
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                y + offset,
                w_px,
                h_px,
                SWP_NOACTIVATE,
            );
            self.ensure_rt(w_px as u32, h_px as u32);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            self.render();

            self.phase = ToastPhase::Entering;
            self.phase_start = Instant::now();
            let _ = KillTimer(self.hwnd, TIMER_HIDE);
            let _ = SetTimer(self.hwnd, TIMER_HIDE, duration_ms.max(1200), None);
            let _ = SetTimer(self.hwnd, TIMER_ANIM, 8, None);
        }
    }

    pub fn hide(&mut self) {
        self.phase = ToastPhase::Hidden;
        self.noise_brush = None;
        self.rt = None;
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_HIDE);
            let _ = KillTimer(self.hwnd, TIMER_ANIM);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        crate::trim_working_set();
    }

    fn begin_exit(&mut self) {
        if self.phase == ToastPhase::Hidden || self.phase == ToastPhase::Exiting {
            return;
        }
        self.phase = ToastPhase::Exiting;
        self.phase_start = Instant::now();
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_HIDE);
            let _ = SetTimer(self.hwnd, TIMER_ANIM, 8, None);
        }
    }

    fn tick_anim(&mut self) {
        let elapsed_ms = self.phase_start.elapsed().as_secs_f32() * 1000.0;
        let scale = self.dpi / 96.0;
        match self.phase {
            ToastPhase::Entering => {
                let p = ease_out_cubic(elapsed_ms / 180.0);
                let alpha = (20.0 + (248.0 - 20.0) * p).round().clamp(0.0, 255.0) as u8;
                let offset = ((10.0 * (1.0 - p)) * scale).round() as i32;
                unsafe {
                    let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA);
                    let _ = SetWindowPos(
                        self.hwnd,
                        HWND_TOPMOST,
                        self.base_x_px,
                        self.base_y_px + offset,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
                    );
                }
                if elapsed_ms >= 180.0 {
                    self.phase = ToastPhase::Holding;
                    unsafe {
                        let _ = KillTimer(self.hwnd, TIMER_ANIM);
                    }
                }
            }
            ToastPhase::Exiting => {
                let p = ease_out_cubic(elapsed_ms / 200.0);
                let alpha = (248.0 * (1.0 - p)).round().clamp(0.0, 255.0) as u8;
                let offset = ((8.0 * p) * scale).round() as i32;
                unsafe {
                    let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA);
                    let _ = SetWindowPos(
                        self.hwnd,
                        HWND_TOPMOST,
                        self.base_x_px,
                        self.base_y_px + offset,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
                    );
                }
                if elapsed_ms >= 200.0 {
                    self.hide();
                }
            }
            ToastPhase::Holding | ToastPhase::Hidden => unsafe {
                let _ = KillTimer(self.hwnd, TIMER_ANIM);
            },
        }
    }

    fn ensure_rt(&mut self, w_px: u32, h_px: u32) {
        if let Some(rt) = &self.rt {
            unsafe {
                rt.SetDpi(self.dpi, self.dpi);
                let _ = rt.Resize(&windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U {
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

    fn render(&mut self) {
        let Some(rt) = self.rt.clone() else {
            return;
        };
        let t = &self.theme;
        let w = self.width_dip;
        let h = self.height_dip;
        let base: ID2D1RenderTarget = rt.clone().into();
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            let outer = rrect(0.5, 0.5, w - 0.5, h - 0.5, 11.0);
            draw_liquid_glass_panel(&base, outer, t, self.noise_brush.as_ref(), None);

            let mut x = 12.0;
            if let Some(tag) = &self.accent_tag {
                let tw = self.d2d.measure_text_width(tag, &self.d2d.fmt_badge) + 14.0;
                let pill = rrect(x, 8.0, x + tw, h - 8.0, 6.0);
                draw_glass_lens(&base, pill, t, Some(t.accent_soft), true);
                draw_text(
                    &base,
                    tag,
                    &self.d2d.fmt_badge,
                    rect(x, 8.0, x + tw, h - 8.0),
                    t.accent_fg,
                );
                x += tw + 9.0;
            }

            draw_text(
                &base,
                &self.message,
                &self.d2d.fmt_small,
                rect(x, 0.0, w - 12.0, h),
                t.text_primary,
            );

            if rt.EndDraw(None, None).is_err() {
                self.rt = None;
            }
        }
    }
}

unsafe extern "system" fn toast_wndproc(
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
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ToastWindow;
    if !ptr.is_null() {
        let this = &mut *ptr;
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                this.render();
                let _ = EndPaint(hwnd, &ps);
                let _ = ValidateRect(hwnd, None);
                return LRESULT(0);
            }
            WM_TIMER if wparam.0 == TIMER_HIDE => {
                this.begin_exit();
                return LRESULT(0);
            }
            WM_TIMER if wparam.0 == TIMER_ANIM => {
                this.tick_anim();
                return LRESULT(0);
            }
            WM_DESTROY => {
                this.noise_brush = None;
                this.rt = None;
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
