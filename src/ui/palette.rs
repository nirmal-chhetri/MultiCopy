use crate::model::{compact_whitespace, AppEvent, ClipItem, ClipKind, Tab};
use crate::theme::{rgba, with_alpha, Theme};
use crate::ui::d2d::{
    apply_acrylic_glass, draw_bitmap_rounded, draw_line, draw_text, fill_circle, fill_glass_surface,
    fill_round_rect, icon_check, icon_close, icon_folder, icon_image, icon_pin, icon_plus,
    icon_search, icon_snip, rect, rrect, stroke_round_rect, stroke_specular_round_rect, D2dContext,
    ThumbCache, MAX_THUMB_CACHE,
};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    ID2D1HwndRenderTarget, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, MonitorFromPoint, ValidateRect, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_SPACE,
    VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetCursorPos, GetWindowLongPtrW, KillTimer, LoadCursorW,
    RegisterClassW, SetForegroundWindow, SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, CREATESTRUCTW, GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW, LWA_ALPHA,
    SWP_NOMOVE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, WA_INACTIVE, WM_ACTIVATE, WM_CHAR,
    WM_CREATE, WM_DESTROY, WM_DPICHANGED, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const PALETTE_CLASS: &str = "MultiCopyPaletteWindow";
const TIMER_ANIM: usize = 42;

// Comfortable helper dimensions: roomy enough to read & scan effortlessly without swallowing the screen.
const WIN_W: f32 = 440.0;
const MIN_H: f32 = 240.0;
const MAX_H: f32 = 500.0;
const HEADER_H: f32 = 48.0;
const QUEUE_BAR_H: f32 = 42.0;
const LIST_PAD_X: f32 = 10.0;
const LIST_PAD_Y: f32 = 8.0;
const ROW_GAP: f32 = 5.0;
const ROW_H_TEXT: f32 = 60.0;
const ROW_H_IMAGE: f32 = 100.0;
const ROW_H_FILE: f32 = 52.0;

#[inline]
fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoverAction {
    Row(usize),
    QueueBtn(usize),
    PinBtn(usize),
    DeleteBtn(usize),
    FilterSaved,
    FilterImages,
    SnipBtn,
    PasteAllBtn,
    ClearQueueBtn,
}

#[derive(Clone, Copy, PartialEq)]
enum FadeState {
    Idle,
    Opening,
    Closing { duration_ms: f32 },
}

pub struct PaletteWindow {
    hwnd: HWND,
    d2d: Rc<D2dContext>,
    rt: Option<ID2D1HwndRenderTarget>,
    thumbs: ThumbCache,
    thumbs_dir: PathBuf,
    theme: Theme,
    dpi: f32,
    height_dip: f32,
    base_x_px: i32,
    base_y_px: i32,
    visible: bool,
    pub tab: Tab,
    pub search: String,
    items: Vec<ClipItem>,
    counts: (usize, usize, usize, usize),
    selected_idx: usize,
    hover: Option<HoverAction>,
    scroll_y: f32,
    target_scroll_y: f32,
    visual_sel_y: f32,
    visual_sel_h: f32,
    hover_alpha: f32,
    fade_state: FadeState,
    fade_start: Instant,
    last_tick: Instant,
    anim_running: bool,
    paused: bool,
    on_event: Box<dyn FnMut(AppEvent)>,
    on_query: Box<dyn FnMut(Tab, &str) -> (Vec<ClipItem>, (usize, usize, usize, usize))>,
}

impl PaletteWindow {
    pub fn new(
        d2d: Rc<D2dContext>,
        thumbs_dir: PathBuf,
        theme: Theme,
        on_event: Box<dyn FnMut(AppEvent)>,
        on_query: Box<dyn FnMut(Tab, &str) -> (Vec<ClipItem>, (usize, usize, usize, usize))>,
    ) -> Result<Box<Self>, String> {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let class_w: Vec<u16> = PALETTE_CLASS
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(palette_wndproc),
                hInstance: hinst,
                lpszClassName: PCWSTR(class_w.as_ptr()),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hIcon: crate::tray::load_app_icon(false),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let now = Instant::now();
            let mut win = Box::new(Self {
                hwnd: HWND::default(),
                d2d,
                rt: None,
                thumbs: ThumbCache::new(MAX_THUMB_CACHE),
                thumbs_dir,
                theme,
                dpi: 96.0,
                height_dip: 360.0,
                base_x_px: 0,
                base_y_px: 0,
                visible: false,
                tab: Tab::All,
                search: String::new(),
                items: Vec::new(),
                counts: (0, 0, 0, 0),
                selected_idx: 0,
                hover: None,
                scroll_y: 0.0,
                target_scroll_y: 0.0,
                visual_sel_y: 0.0,
                visual_sel_h: ROW_H_TEXT,
                hover_alpha: 1.0,
                fade_state: FadeState::Idle,
                fade_start: now,
                last_tick: now,
                anim_running: false,
                paused: false,
                on_event,
                on_query,
            });

            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                PCWSTR(class_w.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                WIN_W as i32,
                360,
                None,
                None,
                hinst,
                Some(win.as_mut() as *mut PaletteWindow as *const _),
            )
            .map_err(|e| format!("CreateWindowExW palette: {e}"))?;

            win.hwnd = hwnd;
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            apply_acrylic_glass(hwnd, theme.is_dark);
            win.dpi = GetDpiForWindow(hwnd).max(96) as f32;
            Ok(win)
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_visible(&self) -> bool {
        self.visible && !matches!(self.fade_state, FadeState::Closing { .. })
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        if self.visible {
            self.render();
        }
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        apply_acrylic_glass(self.hwnd, theme.is_dark);
        if self.visible {
            self.render();
        }
    }

    fn row_height(item: &ClipItem) -> f32 {
        match item.kind {
            ClipKind::Text => ROW_H_TEXT,
            ClipKind::Image => ROW_H_IMAGE,
            ClipKind::Files => ROW_H_FILE,
        }
    }

    fn footer_height(&self) -> f32 {
        if self.counts.3 > 0 {
            QUEUE_BAR_H
        } else {
            0.0
        }
    }

    fn list_bottom(&self) -> f32 {
        self.height_dip - self.footer_height()
    }

    fn content_height(&self) -> f32 {
        if self.items.is_empty() {
            return 0.0;
        }
        self.items.iter().map(Self::row_height).sum::<f32>()
            + self.items.len().saturating_sub(1) as f32 * ROW_GAP
    }

    fn ideal_height(&self) -> f32 {
        let body = if self.items.is_empty() {
            160.0
        } else {
            self.content_height() + LIST_PAD_Y * 2.0
        };
        (HEADER_H + body + self.footer_height()).clamp(MIN_H, MAX_H)
    }

    fn row_offset(&self, idx: usize) -> (f32, f32) {
        let mut y = 0.0;
        for (i, item) in self.items.iter().enumerate() {
            let h = Self::row_height(item);
            if i == idx {
                return (y, h);
            }
            y += h + ROW_GAP;
        }
        (y, ROW_H_TEXT)
    }

    fn max_scroll(&self) -> f32 {
        let view_h = self.list_bottom() - HEADER_H - LIST_PAD_Y * 2.0;
        (self.content_height() - view_h).max(0.0)
    }

    fn resize_to_content(&mut self) {
        let new_h = self.ideal_height();
        if (new_h - self.height_dip).abs() < 1.0 {
            return;
        }
        self.height_dip = new_h;
        if self.visible {
            let scale = self.dpi / 96.0;
            let w_px = (WIN_W * scale).round() as i32;
            let h_px = (self.height_dip * scale).round() as i32;
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    w_px,
                    h_px,
                    SWP_NOMOVE | SWP_NOZORDER,
                );
            }
            self.ensure_rt(w_px as u32, h_px as u32);
        }
    }

    pub fn refresh_data(&mut self, preserve_scroll: bool) {
        let (items, counts) = (self.on_query)(self.tab, &self.search);
        self.items = items;
        self.counts = counts;
        if self.items.is_empty() {
            self.selected_idx = 0;
        } else {
            self.selected_idx = self.selected_idx.min(self.items.len() - 1);
        }
        self.resize_to_content();
        let (ty, th) = self.row_offset(self.selected_idx);
        if !preserve_scroll {
            self.scroll_y = 0.0;
            self.target_scroll_y = 0.0;
            self.visual_sel_y = ty;
            self.visual_sel_h = th;
        } else {
            let max_s = self.max_scroll();
            self.target_scroll_y = self.target_scroll_y.clamp(0.0, max_s);
            self.scroll_y = self.scroll_y.clamp(0.0, max_s);
            self.visual_sel_y = ty;
            self.visual_sel_h = th;
        }
        if self.visible {
            self.render();
        }
    }

    pub fn show_near_cursor(&mut self) {
        self.refresh_data(false);
        self.height_dip = self.ideal_height();
        unsafe {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(hmon, &mut mi);
            let work = mi.rcWork;

            self.dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
            let scale = self.dpi / 96.0;
            let w_px = (WIN_W * scale).round() as i32;
            let h_px = (self.height_dip * scale).round() as i32;
            let pad_px = (14.0 * scale).round() as i32;

            // Open near cursor, gently clamped to active monitor work area.
            let mut x = pt.x - (WIN_W * 0.42 * scale).round() as i32;
            let mut y = pt.y + (12.0 * scale).round() as i32;
            if y + h_px > work.bottom - pad_px {
                y = pt.y - h_px - (12.0 * scale).round() as i32;
            }
            x = x.clamp(work.left + pad_px, (work.right - w_px - pad_px).max(work.left + pad_px));
            y = y.clamp(work.top + pad_px, (work.bottom - h_px - pad_px).max(work.top + pad_px));

            self.base_x_px = x;
            self.base_y_px = y;

            let start_offset = (10.0 * scale).round() as i32;
            let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), 28, LWA_ALPHA);
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                y + start_offset,
                w_px,
                h_px,
                SWP_SHOWWINDOW,
            );
            self.ensure_rt(w_px as u32, h_px as u32);
            let _ = SetForegroundWindow(self.hwnd);
        }
        self.visible = true;
        self.hover = None;
        self.hover_alpha = 1.0;
        self.fade_state = FadeState::Opening;
        self.fade_start = Instant::now();
        self.last_tick = Instant::now();
        self.start_anim();
        self.render();
    }

    pub fn hide(&mut self) {
        self.hide_with_duration(135.0);
    }

    pub fn hide_quick(&mut self) {
        self.hide_with_duration(80.0);
    }

    fn hide_with_duration(&mut self, duration_ms: f32) {
        if !self.visible || matches!(self.fade_state, FadeState::Closing { .. }) {
            return;
        }
        self.fade_state = FadeState::Closing { duration_ms };
        self.fade_start = Instant::now();
        self.last_tick = Instant::now();
        self.start_anim();
    }

    fn finish_hide(&mut self) {
        self.visible = false;
        self.fade_state = FadeState::Idle;
        self.stop_anim();
        self.rt = None;
        self.thumbs.clear();
        self.items.clear();
        self.items.shrink_to_fit();
        unsafe {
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
    }

    fn ensure_selected_visible(&mut self) {
        if self.items.is_empty() {
            return;
        }
        let (y_top, h) = self.row_offset(self.selected_idx);
        let y_bot = y_top + h;
        let view_h = self.list_bottom() - HEADER_H - LIST_PAD_Y * 2.0;
        if y_top < self.target_scroll_y {
            self.target_scroll_y = y_top;
        } else if y_bot > self.target_scroll_y + view_h {
            self.target_scroll_y = (y_bot - view_h).clamp(0.0, self.max_scroll());
        }
        self.start_anim();
    }

    fn start_anim(&mut self) {
        if !self.anim_running {
            self.anim_running = true;
            self.last_tick = Instant::now();
            unsafe {
                let _ = SetTimer(self.hwnd, TIMER_ANIM, 8, None);
            }
        }
    }

    fn stop_anim(&mut self) {
        if self.anim_running {
            self.anim_running = false;
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_ANIM);
            }
        }
    }

    fn tick_anim(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f32().clamp(0.001, 0.05);
        self.last_tick = now;

        let mut active = false;
        let mut need_redraw = false;

        // Window open / close calm glide
        let scale = self.dpi / 96.0;
        match self.fade_state {
            FadeState::Idle => {}
            FadeState::Opening => {
                let elapsed_ms = self.fade_start.elapsed().as_secs_f32() * 1000.0;
                let p = ease_out_cubic(elapsed_ms / 185.0);
                let alpha = (28.0 + (255.0 - 28.0) * p).round().clamp(0.0, 255.0) as u8;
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
                        windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE | SWP_NOZORDER,
                    );
                }
                if elapsed_ms >= 185.0 {
                    self.fade_state = FadeState::Idle;
                } else {
                    active = true;
                }
            }
            FadeState::Closing { duration_ms } => {
                let elapsed_ms = self.fade_start.elapsed().as_secs_f32() * 1000.0;
                let p = ease_out_cubic(elapsed_ms / duration_ms);
                let alpha = (255.0 * (1.0 - p)).round().clamp(0.0, 255.0) as u8;
                let offset = ((6.0 * p) * scale).round() as i32;
                unsafe {
                    let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA);
                    let _ = SetWindowPos(
                        self.hwnd,
                        HWND_TOPMOST,
                        self.base_x_px,
                        self.base_y_px + offset,
                        0,
                        0,
                        windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE | SWP_NOZORDER,
                    );
                }
                if elapsed_ms >= duration_ms {
                    self.finish_hide();
                    return;
                } else {
                    active = true;
                }
            }
        }

        // Frame-rate-independent critically-damped smooth scroll & selection glide (human-paced ~200ms)
        let scroll_k = 1.0 - (-11.5 * dt).exp();
        let sel_k = 1.0 - (-14.5 * dt).exp();
        let hover_k = 1.0 - (-16.0 * dt).exp();

        let d_scroll = self.target_scroll_y - self.scroll_y;
        if d_scroll.abs() < 0.25 {
            self.scroll_y = self.target_scroll_y;
        } else {
            self.scroll_y += d_scroll * scroll_k;
            active = true;
            need_redraw = true;
        }

        let (ty, th) = self.row_offset(self.selected_idx);
        let dy = ty - self.visual_sel_y;
        if dy.abs() < 0.25 {
            self.visual_sel_y = ty;
        } else {
            self.visual_sel_y += dy * sel_k;
            active = true;
            need_redraw = true;
        }
        let dh = th - self.visual_sel_h;
        if dh.abs() < 0.25 {
            self.visual_sel_h = th;
        } else {
            self.visual_sel_h += dh * sel_k;
            active = true;
            need_redraw = true;
        }

        if self.hover_alpha < 0.99 {
            self.hover_alpha = (self.hover_alpha + (1.0 - self.hover_alpha) * hover_k).min(1.0);
            active = true;
            need_redraw = true;
        }

        if need_redraw {
            self.render();
        }
        if !active {
            self.stop_anim();
        }
    }

    fn header_btn_rects() -> (D2D_RECT_F, D2D_RECT_F, D2D_RECT_F) {
        let top = (HEADER_H - 28.0) * 0.5;
        let bot = top + 28.0;
        let snip = rect(WIN_W - 38.0, top, WIN_W - 10.0, bot);
        let img = rect(snip.left - 32.0, top, snip.left - 4.0, bot);
        let pin = rect(img.left - 32.0, top, img.left - 4.0, bot);
        (pin, img, snip)
    }

    fn row_action_rects(ry: f32, rh: f32) -> (D2D_RECT_F, D2D_RECT_F, D2D_RECT_F) {
        let right = WIN_W - LIST_PAD_X - 8.0;
        let top = ry + (rh - 24.0) * 0.5;
        let bot = top + 24.0;
        let del = rect(right - 24.0, top, right, bot);
        let pin = rect(del.left - 26.0, top, del.left - 2.0, bot);
        let q = rect(pin.left - 26.0, top, pin.left - 2.0, bot);
        (q, pin, del)
    }

    fn footer_btn_rects(&self) -> (D2D_RECT_F, D2D_RECT_F) {
        let lb = self.list_bottom();
        let clear = rect(WIN_W - 38.0, lb + 7.0, WIN_W - 12.0, self.height_dip - 7.0);
        let paste = rect(clear.left - 84.0, lb + 7.0, clear.left - 6.0, self.height_dip - 7.0);
        (paste, clear)
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<HoverAction> {
        let (pin_r, img_r, snip_r) = Self::header_btn_rects();
        if in_rect(x, y, snip_r) {
            return Some(HoverAction::SnipBtn);
        }
        if in_rect(x, y, img_r) {
            return Some(HoverAction::FilterImages);
        }
        if in_rect(x, y, pin_r) {
            return Some(HoverAction::FilterSaved);
        }

        let lb = self.list_bottom();
        if self.counts.3 > 0 && y >= lb {
            let (paste_r, clear_r) = self.footer_btn_rects();
            if in_rect(x, y, clear_r) {
                return Some(HoverAction::ClearQueueBtn);
            }
            if in_rect(x, y, paste_r) {
                return Some(HoverAction::PasteAllBtn);
            }
            return None;
        }

        if y >= HEADER_H && y < lb {
            let mut ry = HEADER_H + LIST_PAD_Y - self.scroll_y;
            for (i, item) in self.items.iter().enumerate() {
                let h = Self::row_height(item);
                let row_r = rect(LIST_PAD_X, ry, WIN_W - LIST_PAD_X, ry + h);
                if in_rect(x, y, row_r) {
                    let (q_r, p_r, d_r) = Self::row_action_rects(ry, h);
                    if in_rect(x, y, d_r) {
                        return Some(HoverAction::DeleteBtn(i));
                    }
                    if in_rect(x, y, p_r) {
                        return Some(HoverAction::PinBtn(i));
                    }
                    if in_rect(x, y, q_r) {
                        return Some(HoverAction::QueueBtn(i));
                    }
                    return Some(HoverAction::Row(i));
                }
                ry += h + ROW_GAP;
            }
        }
        None
    }

    fn render(&mut self) {
        let Some(rt) = self.rt.clone() else {
            return;
        };
        let t = self.theme;
        let w = WIN_W;
        let h = self.height_dip;
        let lb = self.list_bottom();
        let base: ID2D1RenderTarget = rt.clone().into();
        let stroke = &self.d2d.round_stroke;

        unsafe {
            rt.BeginDraw();
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            // Clear to 100% transparent so Windows 11 DWM Acrylic blur shines through cleanly.
            rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            // 3-stop translucent Liquid Glass optical sheen + crystal top-specular rim
            let outer = rrect(0.5, 0.5, w - 0.5, h - 0.5, 13.0);
            fill_glass_surface(&base, outer, t.glass_top, t.glass_mid, t.glass_bot);
            stroke_specular_round_rect(
                &base,
                outer,
                t.specular_outer_top,
                t.specular_outer_bot,
                1.0,
            );

            // ---- Roomy Minimal Header: Search + 3 Icon Buttons ----
            icon_search(&base, stroke, 24.0, HEADER_H * 0.5, t.text_muted);

            let (pin_r, img_r, snip_r) = Self::header_btn_rects();
            let input_l = 42.0;
            let input_r = pin_r.left - 10.0;
            if self.search.is_empty() {
                let ph = match (self.paused, self.tab) {
                    (true, _) => "Capture paused",
                    (_, Tab::Saved) => "Search saved...",
                    (_, Tab::Images) => "Search images...",
                    (_, Tab::Queue) => "Search queue...",
                    _ => "Search...",
                };
                draw_text(
                    &base,
                    ph,
                    &self.d2d.fmt_title,
                    rect(input_l, 0.0, input_r, HEADER_H),
                    t.text_muted,
                );
            } else {
                draw_text(
                    &base,
                    &self.search,
                    &self.d2d.fmt_title,
                    rect(input_l, 0.0, input_r, HEADER_H),
                    t.text_primary,
                );
                let tw = self.d2d.measure_text_width(&self.search, &self.d2d.fmt_title);
                let cx = (input_l + tw + 1.5).min(input_r);
                draw_line(&base, cx, 14.0, cx, HEADER_H - 14.0, t.accent_fg, 1.6);
            }

            let pin_active = self.tab == Tab::Saved;
            let pin_hov = self.hover == Some(HoverAction::FilterSaved);
            if pin_active || pin_hov {
                let rr = rrect(pin_r.left, pin_r.top, pin_r.right, pin_r.bottom, 7.0);
                fill_round_rect(
                    &base,
                    rr,
                    if pin_active {
                        with_alpha(t.pin_color, 0.22)
                    } else {
                        t.row_hover
                    },
                );
                if pin_active {
                    stroke_specular_round_rect(&base, rr, t.specular_ctrl_top, t.specular_ctrl_bot, 0.75);
                }
            }
            icon_pin(
                &base,
                stroke,
                (pin_r.left + pin_r.right) * 0.5,
                HEADER_H * 0.5,
                if pin_active { t.pin_color } else if pin_hov { t.text_primary } else { t.text_muted },
                pin_active,
            );

            let img_active = self.tab == Tab::Images;
            let img_hov = self.hover == Some(HoverAction::FilterImages);
            if img_active || img_hov {
                let rr = rrect(img_r.left, img_r.top, img_r.right, img_r.bottom, 7.0);
                fill_round_rect(
                    &base,
                    rr,
                    if img_active { t.accent_soft } else { t.row_hover },
                );
                if img_active {
                    stroke_specular_round_rect(&base, rr, t.specular_ctrl_top, t.specular_ctrl_bot, 0.75);
                }
            }
            icon_image(
                &base,
                (img_r.left + img_r.right) * 0.5,
                HEADER_H * 0.5,
                if img_active { t.accent_fg } else if img_hov { t.text_primary } else { t.text_muted },
            );

            let snip_hov = self.hover == Some(HoverAction::SnipBtn);
            if snip_hov {
                let rr = rrect(snip_r.left, snip_r.top, snip_r.right, snip_r.bottom, 7.0);
                fill_round_rect(&base, rr, t.accent_soft);
                stroke_specular_round_rect(&base, rr, t.specular_ctrl_top, t.specular_ctrl_bot, 0.75);
            }
            icon_snip(
                &base,
                stroke,
                (snip_r.left + snip_r.right) * 0.5,
                HEADER_H * 0.5,
                if snip_hov { t.accent_fg } else { t.text_muted },
            );

            draw_line(&base, 12.0, HEADER_H, w - 12.0, HEADER_H, t.divider_subtle, 1.0);

            // ---- Roomy Minimal Clip List ----
            rt.PushAxisAlignedClip(
                &rect(0.0, HEADER_H, w, lb),
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );

            if self.items.is_empty() {
                draw_text(
                    &base,
                    "Copy something or drag it to the right edge",
                    &self.d2d.fmt_small_center,
                    rect(20.0, HEADER_H, w - 20.0, lb),
                    t.text_muted,
                );
            } else {
                let sel_y = HEADER_H + LIST_PAD_Y + self.visual_sel_y - self.scroll_y;
                if sel_y + self.visual_sel_h >= HEADER_H && sel_y <= lb {
                    let sel_rr = rrect(
                        LIST_PAD_X,
                        sel_y,
                        w - LIST_PAD_X,
                        sel_y + self.visual_sel_h,
                        9.0,
                    );
                    fill_round_rect(&base, sel_rr, t.row_selected);
                    stroke_specular_round_rect(
                        &base,
                        sel_rr,
                        t.specular_ctrl_top,
                        t.specular_ctrl_bot,
                        0.85,
                    );
                }

                let mut ry = HEADER_H + LIST_PAD_Y - self.scroll_y;
                for (i, item) in self.items.iter().enumerate() {
                    let rh = Self::row_height(item);
                    if ry + rh < HEADER_H - 6.0 {
                        ry += rh + ROW_GAP;
                        continue;
                    }
                    if ry > lb + 6.0 {
                        break;
                    }

                    let is_sel = i == self.selected_idx;
                    let is_hov = matches!(
                        self.hover,
                        Some(
                            HoverAction::Row(idx)
                                | HoverAction::QueueBtn(idx)
                                | HoverAction::PinBtn(idx)
                                | HoverAction::DeleteBtn(idx)
                        ) if idx == i
                    );

                    if is_hov && !is_sel {
                        fill_round_rect(
                            &base,
                            rrect(LIST_PAD_X, ry, w - LIST_PAD_X, ry + rh, 9.0),
                            t.row_hover,
                        );
                    }

                    let right_pad = if is_sel || is_hov { 94.0 } else { 18.0 };
                    let mut content_l = LIST_PAD_X + 14.0;

                    if let Some(qpos) = item.queue_pos {
                        let q_rr = rrect(
                            content_l,
                            ry + (rh - 20.0) * 0.5,
                            content_l + 20.0,
                            ry + (rh + 20.0) * 0.5,
                            5.5,
                        );
                        fill_round_rect(&base, q_rr, t.accent);
                        draw_text(&base, &qpos.to_string(), &self.d2d.fmt_badge, q_rr.rect, t.accent_text);
                        content_l += 28.0;
                    } else if item.pinned && item.parse_hex_color().is_none() && item.kind != ClipKind::Image {
                        fill_circle(&base, content_l + 4.0, ry + rh * 0.5, 3.0, t.pin_color);
                        content_l += 16.0;
                    }

                    if let Some((r, g, b, a)) = item.parse_hex_color() {
                        let sw_rr = rrect(
                            content_l,
                            ry + (rh - 26.0) * 0.5,
                            content_l + 26.0,
                            ry + (rh + 26.0) * 0.5,
                            6.5,
                        );
                        fill_round_rect(&base, sw_rr, rgba(r, g, b, a as f32 / 255.0));
                        stroke_round_rect(&base, sw_rr, t.border_strong, 1.0);
                        content_l += 36.0;
                        let hex = item.text_content.as_deref().unwrap_or("").trim().to_uppercase();
                        draw_text(
                            &base,
                            &hex,
                            &self.d2d.fmt_row_title,
                            rect(content_l, ry, w - right_pad, ry + rh),
                            t.text_primary,
                        );
                    } else if item.kind == ClipKind::Image {
                        let tw = 138.0;
                        let th = rh - 20.0;
                        let tx = content_l;
                        let ty = ry + 10.0;
                        let thumb_rr = rrect(tx, ty, tx + tw, ty + th, 7.0);
                        if let Some(rel) = &item.thumb_rel_path {
                            if let Some(bm) = self.thumbs.get_or_load(&rt, &self.thumbs_dir, rel) {
                                draw_bitmap_rounded(
                                    &self.d2d.factory,
                                    &base,
                                    &bm,
                                    thumb_rr.rect,
                                    7.0,
                                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                );
                            }
                        } else {
                            fill_round_rect(&base, thumb_rr, t.badge_bg);
                        }
                        stroke_round_rect(&base, thumb_rr, t.border_hairline, 0.85);

                        let info_l = tx + tw + 12.0;
                        let ocr_txt = item
                            .ocr_text
                            .as_deref()
                            .map(|s| s.trim())
                            .filter(|s| !s.is_empty())
                            .map(|s| compact_whitespace(s, 92))
                            .unwrap_or_else(|| match (item.image_width, item.image_height) {
                                (Some(iw), Some(ih)) => format!("{iw} × {ih}"),
                                _ => "Image".to_string(),
                            });
                        draw_text(
                            &base,
                            &ocr_txt,
                            &self.d2d.fmt_body,
                            rect(info_l, ry + 16.0, w - right_pad, ry + rh - 14.0),
                            if is_sel { t.text_primary } else { t.text_secondary },
                        );
                        if item.pinned && item.queue_pos.is_none() {
                            fill_circle(&base, tx + 9.0, ty + 9.0, 3.2, t.pin_color);
                        }
                    } else if item.kind == ClipKind::Files {
                        icon_folder(&base, stroke, content_l + 8.0, ry + rh * 0.5, t.accent_fg);
                        let lbl = item.display_preview();
                        draw_text(
                            &base,
                            &lbl,
                            &self.d2d.fmt_row_title,
                            rect(content_l + 24.0, ry, w - right_pad, ry + rh),
                            if is_sel { t.text_primary } else { t.text_secondary },
                        );
                    } else {
                        let raw = item.text_content.as_deref().unwrap_or("");
                        let text = compact_whitespace(raw, 160);
                        let is_code = item.is_code_like();
                        if is_code {
                            draw_text(
                                &base,
                                &text,
                                &self.d2d.fmt_mono,
                                rect(content_l, ry + 11.0, w - right_pad, ry + rh - 10.0),
                                if is_sel { t.text_primary } else { t.text_secondary },
                            );
                        } else {
                            let is_short = text.chars().count() <= 46;
                            let (fmt, top_off, bot_off) = if is_short {
                                (&self.d2d.fmt_row_title, 0.0, 0.0)
                            } else {
                                (&self.d2d.fmt_body, 11.0, 10.0)
                            };
                            draw_text(
                                &base,
                                &text,
                                fmt,
                                rect(content_l, ry + top_off, w - right_pad, ry + rh - bot_off),
                                if is_sel { t.text_primary } else { t.text_secondary },
                            );
                        }
                    }

                    // Quiet hover/selected icon-only action pills with smooth fade-in.
                    if is_sel || is_hov {
                        let a_mul = if is_sel { self.hover_alpha } else { 1.0 };
                        let (q_r, p_r, d_r) = Self::row_action_rects(ry, rh);
                        let q_hov = self.hover == Some(HoverAction::QueueBtn(i));
                        let p_hov = self.hover == Some(HoverAction::PinBtn(i));
                        let d_hov = self.hover == Some(HoverAction::DeleteBtn(i));

                        if q_hov {
                            fill_round_rect(&base, rrect(q_r.left, q_r.top, q_r.right, q_r.bottom, 6.0), t.accent_soft);
                        }
                        if item.queue_pos.is_some() {
                            icon_check(&base, stroke, (q_r.left + q_r.right) * 0.5, (q_r.top + q_r.bottom) * 0.5, with_alpha(t.accent_fg, t.accent_fg.a * a_mul));
                        } else {
                            let c = if q_hov { t.accent_fg } else { t.text_muted };
                            icon_plus(&base, stroke, (q_r.left + q_r.right) * 0.5, (q_r.top + q_r.bottom) * 0.5, with_alpha(c, c.a * a_mul));
                        }

                        if p_hov {
                            fill_round_rect(&base, rrect(p_r.left, p_r.top, p_r.right, p_r.bottom, 6.0), with_alpha(t.pin_color, 0.22));
                        }
                        let pc = if item.pinned || p_hov { t.pin_color } else { t.text_muted };
                        icon_pin(
                            &base,
                            stroke,
                            (p_r.left + p_r.right) * 0.5,
                            (p_r.top + p_r.bottom) * 0.5,
                            with_alpha(pc, pc.a * a_mul),
                            item.pinned,
                        );

                        if d_hov {
                            fill_round_rect(&base, rrect(d_r.left, d_r.top, d_r.right, d_r.bottom, 6.0), with_alpha(t.danger_color, 0.22));
                        }
                        let dc = if d_hov { t.danger_color } else { t.text_muted };
                        icon_close(
                            &base,
                            stroke,
                            (d_r.left + d_r.right) * 0.5,
                            (d_r.top + d_r.bottom) * 0.5,
                            with_alpha(dc, dc.a * a_mul),
                        );
                    }

                    ry += rh + ROW_GAP;
                }
            }

            rt.PopAxisAlignedClip();

            // Subtle floating scrollbar thumb when overflowing
            let max_s = self.max_scroll();
            if max_s > 1.0 {
                let view_h = lb - HEADER_H - LIST_PAD_Y * 2.0;
                let total_h = self.content_height();
                let track_h = lb - HEADER_H - 16.0;
                let thumb_h = ((view_h / total_h) * track_h).clamp(24.0, track_h);
                let ratio = (self.scroll_y / max_s).clamp(0.0, 1.0);
                let thumb_y = HEADER_H + 8.0 + ratio * (track_h - thumb_h);
                fill_round_rect(
                    &base,
                    rrect(w - 5.5, thumb_y, w - 2.5, thumb_y + thumb_h, 1.5),
                    with_alpha(t.text_primary, 0.28),
                );
            }

            // ---- Contextual Queue Strip (ONLY visible when queue has items) ----
            if self.counts.3 > 0 {
                draw_line(&base, 12.0, lb, w - 12.0, lb, t.divider_subtle, 1.0);
                draw_text(
                    &base,
                    &format!("Queue ({})", self.counts.3),
                    &self.d2d.fmt_small,
                    rect(14.0, lb, 200.0, h),
                    t.text_secondary,
                );
                let (paste_r, clear_r) = self.footer_btn_rects();
                let paste_hov = self.hover == Some(HoverAction::PasteAllBtn);
                let paste_rr = rrect(paste_r.left, paste_r.top, paste_r.right, paste_r.bottom, 7.0);
                fill_round_rect(
                    &base,
                    paste_rr,
                    if paste_hov { t.accent } else { with_alpha(t.accent, 0.90) },
                );
                stroke_specular_round_rect(
                    &base,
                    paste_rr,
                    rgba(255, 255, 255, 0.34),
                    rgba(0, 0, 0, 0.14),
                    0.75,
                );
                draw_text(&base, "Paste All", &self.d2d.fmt_badge, paste_r, t.accent_text);

                let clear_hov = self.hover == Some(HoverAction::ClearQueueBtn);
                if clear_hov {
                    fill_round_rect(&base, rrect(clear_r.left, clear_r.top, clear_r.right, clear_r.bottom, 7.0), with_alpha(t.danger_color, 0.20));
                }
                icon_close(
                    &base,
                    stroke,
                    (clear_r.left + clear_r.right) * 0.5,
                    (clear_r.top + clear_r.bottom) * 0.5,
                    if clear_hov { t.danger_color } else { t.text_muted },
                );
            }

            if rt.EndDraw(None, None).is_err() {
                self.rt = None;
            }
        }
    }

    fn handle_click(&mut self, action: HoverAction) {
        match action {
            HoverAction::Row(i) => {
                if let Some(item) = self.items.get(i) {
                    let id = item.id;
                    let shift = is_down(VK_SHIFT.0);
                    self.hide_quick();
                    (self.on_event)(AppEvent::PasteClip {
                        id,
                        plain_text: shift,
                    });
                }
            }
            HoverAction::QueueBtn(i) => {
                if let Some(item) = self.items.get(i) {
                    (self.on_event)(AppEvent::ToggleQueue { id: item.id });
                }
            }
            HoverAction::PinBtn(i) => {
                if let Some(item) = self.items.get(i) {
                    (self.on_event)(AppEvent::TogglePin { id: item.id });
                }
            }
            HoverAction::DeleteBtn(i) => {
                if let Some(item) = self.items.get(i) {
                    (self.on_event)(AppEvent::DeleteClip { id: item.id });
                }
            }
            HoverAction::FilterSaved => {
                self.tab = if self.tab == Tab::Saved { Tab::All } else { Tab::Saved };
                self.selected_idx = 0;
                self.refresh_data(false);
            }
            HoverAction::FilterImages => {
                self.tab = if self.tab == Tab::Images { Tab::All } else { Tab::Images };
                self.selected_idx = 0;
                self.refresh_data(false);
            }
            HoverAction::SnipBtn => {
                self.finish_hide();
                (self.on_event)(AppEvent::StartSnip);
            }
            HoverAction::PasteAllBtn => {
                self.hide_quick();
                (self.on_event)(AppEvent::PasteAllQueue);
            }
            HoverAction::ClearQueueBtn => {
                (self.on_event)(AppEvent::ClearQueue);
            }
        }
    }

    fn handle_keydown(&mut self, vk: u16) {
        let ctrl = is_down(VK_CONTROL.0);
        let shift = is_down(VK_SHIFT.0);

        match vk {
            x if x == VK_ESCAPE.0 => {
                if !self.search.is_empty() {
                    self.search.clear();
                    self.refresh_data(false);
                } else if self.tab != Tab::All {
                    self.tab = Tab::All;
                    self.refresh_data(false);
                } else {
                    self.hide();
                }
            }
            x if x == VK_UP.0 => {
                if !self.items.is_empty() && self.selected_idx > 0 {
                    self.selected_idx -= 1;
                    self.hover_alpha = 0.25;
                    self.ensure_selected_visible();
                    self.render();
                }
            }
            x if x == VK_DOWN.0 => {
                if !self.items.is_empty() && self.selected_idx + 1 < self.items.len() {
                    self.selected_idx += 1;
                    self.hover_alpha = 0.25;
                    self.ensure_selected_visible();
                    self.render();
                }
            }
            x if x == VK_TAB.0 => {
                self.tab = if shift { self.tab.prev() } else { self.tab.next() };
                self.selected_idx = 0;
                self.refresh_data(false);
            }
            x if x == VK_RETURN.0 => {
                if ctrl && self.counts.3 > 0 {
                    self.hide_quick();
                    (self.on_event)(AppEvent::PasteAllQueue);
                } else if let Some(item) = self.items.get(self.selected_idx) {
                    let id = item.id;
                    self.hide_quick();
                    (self.on_event)(AppEvent::PasteClip {
                        id,
                        plain_text: shift,
                    });
                }
            }
            x if x == VK_BACK.0 => {
                if ctrl {
                    let trimmed = self.search.trim_end();
                    if let Some(pos) = trimmed.rfind(char::is_whitespace) {
                        self.search.truncate(pos + 1);
                    } else {
                        self.search.clear();
                    }
                    self.refresh_data(false);
                } else if self.search.pop().is_some() {
                    self.refresh_data(false);
                }
            }
            x if x == VK_DELETE.0 => {
                if let Some(item) = self.items.get(self.selected_idx) {
                    let id = item.id;
                    (self.on_event)(AppEvent::DeleteClip { id });
                }
            }
            x if x == VK_SPACE.0 && self.search.is_empty() => {
                if let Some(item) = self.items.get(self.selected_idx) {
                    (self.on_event)(AppEvent::ToggleQueue { id: item.id });
                }
            }
            x if x == b'S' as u16 && ctrl => {
                if let Some(item) = self.items.get(self.selected_idx) {
                    (self.on_event)(AppEvent::TogglePin { id: item.id });
                }
            }
            x if x == b'Q' as u16 && ctrl => {
                if let Some(item) = self.items.get(self.selected_idx) {
                    (self.on_event)(AppEvent::ToggleQueue { id: item.id });
                }
            }
            x if (b'1' as u16..=b'9' as u16).contains(&x) && self.search.is_empty() && !ctrl => {
                let idx = (x - b'1' as u16) as usize;
                if let Some(item) = self.items.get(idx) {
                    let id = item.id;
                    self.hide_quick();
                    (self.on_event)(AppEvent::PasteClip {
                        id,
                        plain_text: shift,
                    });
                }
            }
            _ => {}
        }
    }

    fn handle_char(&mut self, code: u32) {
        if is_down(VK_CONTROL.0) {
            return;
        }
        if code == b' ' as u32 && self.search.is_empty() {
            return;
        }
        if self.search.is_empty() && (b'1' as u32..=b'9' as u32).contains(&code) {
            return;
        }
        if let Some(ch) = char::from_u32(code) {
            if !ch.is_control() {
                self.search.push(ch);
                self.selected_idx = 0;
                self.refresh_data(false);
            }
        }
    }
}

fn in_rect(x: f32, y: f32, r: D2D_RECT_F) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn is_down(vk: u16) -> bool {
    unsafe { (GetKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

fn mouse_dip(lparam: LPARAM, dpi: f32) -> (f32, f32) {
    let scale = dpi / 96.0;
    let x = ((lparam.0 & 0xFFFF) as i16 as f32) / scale;
    let y = (((lparam.0 >> 16) & 0xFFFF) as i16 as f32) / scale;
    (x, y)
}

unsafe extern "system" fn palette_wndproc(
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
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PaletteWindow;
    if !ptr.is_null() {
        let this = &mut *ptr;
        match msg {
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) == WA_INACTIVE as usize && this.visible {
                    this.hide();
                }
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                this.dpi = (wparam.0 & 0xFFFF) as f32;
                let suggested = &*(lparam.0 as *const windows::Win32::Foundation::RECT);
                this.base_x_px = suggested.left;
                this.base_y_px = suggested.top;
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    Default::default(),
                );
                this.ensure_rt(
                    (suggested.right - suggested.left).max(1) as u32,
                    (suggested.bottom - suggested.top).max(1) as u32,
                );
                this.render();
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let (x, y) = mouse_dip(lparam, this.dpi);
                let hit = this.hit_test(x, y);
                if hit != this.hover {
                    this.hover = hit;
                    if let Some(HoverAction::Row(i)) = hit {
                        if this.selected_idx != i {
                            this.selected_idx = i;
                            this.hover_alpha = 0.25;
                            this.start_anim();
                        }
                    }
                    this.render();
                }
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let (x, y) = mouse_dip(lparam, this.dpi);
                if let Some(action) = this.hit_test(x, y) {
                    this.handle_click(action);
                }
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as u16 as i16) as f32;
                let step = -(delta / 120.0) * 64.0;
                let max_s = this.max_scroll();
                this.target_scroll_y = (this.target_scroll_y + step).clamp(0.0, max_s);
                this.start_anim();
                return LRESULT(0);
            }
            WM_TIMER if wparam.0 == TIMER_ANIM => {
                this.tick_anim();
                return LRESULT(0);
            }
            WM_KEYDOWN => {
                this.handle_keydown(wparam.0 as u16);
                return LRESULT(0);
            }
            WM_CHAR => {
                this.handle_char(wparam.0 as u32);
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
                this.stop_anim();
                this.rt = None;
                this.thumbs.clear();
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
