use crate::model::{compact_whitespace, AppEvent, ClipItem, ClipKind, Tab};
use crate::theme::{rgba, with_alpha, Theme};
use crate::transform::TextTransform;
use crate::ui::d2d::{
    apply_acrylic_glass, create_frosted_noise_brush, draw_bitmap_rounded, draw_glass_divider,
    draw_glass_lens, draw_line, draw_liquid_glass_panel, draw_text, fill_circle, fill_round_rect,
    icon_check, icon_close, icon_folder, icon_image, icon_layers, icon_pin, icon_plus,
    icon_search, icon_snip, icon_tag, rect, rrect, stroke_round_rect, D2dContext, ThumbCache,
    MAX_THUMB_CACHE,
};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    ID2D1BitmapBrush, ID2D1HwndRenderTarget, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, MonitorFromPoint, ScreenToClient, ValidateRect,
    MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_BACK,
    VK_CONTROL, VK_DELETE, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, GetCursorPos,
    GetWindowLongPtrW, GetWindowRect, KillTimer, LoadCursorW, RegisterClassW, SetForegroundWindow,
    SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    TrackPopupMenu, CREATESTRUCTW, GWLP_USERDATA, HMENU, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT,
    HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND_NOTOPMOST,
    HWND_TOPMOST, IDC_ARROW, LWA_ALPHA, MA_ACTIVATE, MA_NOACTIVATE, MF_CHECKED, MF_POPUP,
    MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MINMAXINFO, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TPM_TOPALIGN, WA_INACTIVE, WM_ACTIVATE, WM_CAPTURECHANGED, WM_CHAR, WM_CREATE, WM_DESTROY,
    WM_DPICHANGED, WM_EXITSIZEMOVE, WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_PAINT,
    WM_RBUTTONUP, WM_SIZE, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
const PALETTE_CLASS: &str = "MultiCopyPaletteWindow";
const TIMER_ANIM: usize = 42;

const MIN_W: f32 = 360.0;
const MAX_W: f32 = 820.0;
const MIN_H: f32 = 280.0;
const MAX_H: f32 = 900.0;

const DRAG_BAR_H: f32 = 20.0;
const HEADER_H: f32 = 44.0;
const HEADER_TOP: f32 = DRAG_BAR_H;
const HEADER_BOT: f32 = HEADER_TOP + HEADER_H;
const CAT_BAR_H: f32 = 34.0;
const CAT_BAR_TOP: f32 = HEADER_BOT;
const LIST_TOP: f32 = CAT_BAR_TOP + CAT_BAR_H;
const QUEUE_BAR_H: f32 = 42.0;

const LIST_PAD_X: f32 = 10.0;
const LIST_PAD_Y: f32 = 8.0;
const ROW_GAP: f32 = 5.0;
const ROW_H_TEXT: f32 = 60.0;
const ROW_H_IMAGE: f32 = 100.0;
const ROW_H_FILE: f32 = 52.0;

const RESIZE_EDGE: f32 = 6.5;
const RESIZE_CORNER: f32 = 14.0;
const PASTE_FLASH_MS: f32 = 420.0;

// Popup menu command IDs
const CMD_PASTE: usize = 1;
const CMD_PASTE_PLAIN: usize = 2;
const CMD_TOGGLE_QUEUE: usize = 3;
const CMD_TOGGLE_PIN: usize = 4;
const CMD_DELETE: usize = 5;
const CMD_PREVIEW: usize = 6;
const CMD_COPY_OCR: usize = 7;
const CMD_EDIT: usize = 8;
const CMD_CAT_NONE: usize = 10;
const CMD_CAT_NEW: usize = 11;
const CMD_TRANSFORM_CLEAN_URL: usize = 20;
const CMD_TRANSFORM_SINGLE_LINE: usize = 21;
const CMD_TRANSFORM_TRIM: usize = 22;
const CMD_TRANSFORM_UPPER: usize = 23;
const CMD_TRANSFORM_LOWER: usize = 24;
const CMD_TRANSFORM_TITLE: usize = 25;
const CMD_TRANSFORM_JSON: usize = 26;
const CMD_CAT_BASE: usize = 100;
const CMD_REMOVE_CAT: usize = 200;
const CMD_NEW_SNIPPET: usize = 201;

const DRAG_START_PX: f32 = 7.0;

#[derive(Clone)]
struct RowDragState {
    clip_id: i64,
    label: String,
    start_x: f32,
    start_y: f32,
    cur_x: f32,
    cur_y: f32,
    dragging: bool,
    drop_cat: Option<Option<usize>>,
}

#[inline]
fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoverAction {
    Row(usize),
    TagBtn(usize),
    QueueBtn(usize),
    PinBtn(usize),
    DeleteBtn(usize),
    FilterSaved,
    FilterImages,
    SnipBtn,
    AlwaysOnTopBtn,
    CloseBtn,
    CategoryPill(Option<usize>),
    AddCategoryBtn,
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
    noise_brush: Option<ID2D1BitmapBrush>,
    cursor_pos: Option<(f32, f32)>,
    tracking_leave: bool,
    thumbs: ThumbCache,
    thumbs_dir: PathBuf,
    theme: Theme,
    dpi: f32,
    width_dip: f32,
    height_dip: f32,
    saved_pos: Option<(i32, i32)>,
    base_x_px: i32,
    base_y_px: i32,
    visible: bool,
    is_focused: bool,
    always_on_top: bool,
    row_drag: Option<RowDragState>,
    pub tab: Tab,
    pub search: String,
    categories: Vec<String>,
    active_category: Option<String>,
    creating_category: bool,
    new_cat_input: String,
    pending_assign_clip: Option<i64>,
    items: Vec<ClipItem>,
    counts: (usize, usize, usize, usize),
    selected_idx: usize,
    hover: Option<HoverAction>,
    scroll_y: f32,
    target_scroll_y: f32,
    visual_sel_y: f32,
    visual_sel_h: f32,
    hover_alpha: f32,
    pasted_flash: Option<(i64, Instant)>,
    fade_state: FadeState,
    fade_start: Instant,
    last_tick: Instant,
    anim_running: bool,
    paused: bool,
    on_event: Box<dyn FnMut(AppEvent)>,
    on_query:
        Box<dyn FnMut(Tab, Option<&str>, &str) -> (Vec<ClipItem>, (usize, usize, usize, usize))>,
}

impl PaletteWindow {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        d2d: Rc<D2dContext>,
        thumbs_dir: PathBuf,
        theme: Theme,
        saved_pos: Option<(i32, i32)>,
        width_dip: f32,
        height_dip: f32,
        categories: Vec<String>,
        always_on_top: bool,
        on_event: Box<dyn FnMut(AppEvent)>,
        on_query: Box<
            dyn FnMut(Tab, Option<&str>, &str) -> (Vec<ClipItem>, (usize, usize, usize, usize)),
        >,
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

            let w = width_dip.clamp(MIN_W, MAX_W);
            let h = height_dip.clamp(MIN_H, MAX_H);
            let now = Instant::now();
            let mut win = Box::new(Self {
                hwnd: HWND::default(),
                d2d,
                rt: None,
                noise_brush: None,
                cursor_pos: None,
                tracking_leave: false,
                thumbs: ThumbCache::new(MAX_THUMB_CACHE),
                thumbs_dir,
                theme,
                dpi: 96.0,
                width_dip: w,
                height_dip: h,
                saved_pos,
                base_x_px: 0,
                base_y_px: 0,
                visible: false,
                is_focused: false,
                always_on_top,
                row_drag: None,
                tab: Tab::All,
                search: String::new(),
                categories,
                active_category: None,
                creating_category: false,
                new_cat_input: String::new(),
                pending_assign_clip: None,
                items: Vec::new(),
                counts: (0, 0, 0, 0),
                selected_idx: 0,
                hover: None,
                scroll_y: 0.0,
                target_scroll_y: 0.0,
                visual_sel_y: 0.0,
                visual_sel_h: ROW_H_TEXT,
                hover_alpha: 1.0,
                pasted_flash: None,
                fade_state: FadeState::Idle,
                fade_start: now,
                last_tick: now,
                anim_running: false,
                paused: false,
                on_event,
                on_query,
            });

            let ex_style = if always_on_top {
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED
            } else {
                WS_EX_TOOLWINDOW | WS_EX_LAYERED
            };
            let hwnd = CreateWindowExW(
                ex_style,
                PCWSTR(class_w.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                w as i32,
                h as i32,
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

    pub fn is_visible(&self) -> bool {
        self.visible && !matches!(self.fade_state, FadeState::Closing { .. })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_always_on_top(&self) -> bool {
        self.always_on_top
    }

    pub fn z_order(&self) -> HWND {
        if self.always_on_top {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        }
    }

    pub fn set_always_on_top(&mut self, on_top: bool) {
        self.always_on_top = on_top;
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                self.z_order(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        if self.visible {
            self.render();
        }
    }

    pub fn bring_to_front(&mut self) {
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                self.z_order(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
            let _ = SetForegroundWindow(self.hwnd);
        }
        self.is_focused = true;
        if self.visible {
            self.render();
        }
    }

    pub fn window_rect_px(&self) -> RECT {
        let mut wr = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut wr);
        }
        wr
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        if self.visible {
            self.render();
        }
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        self.noise_brush = None;
        apply_acrylic_glass(self.hwnd, theme.is_dark);
        if self.visible {
            if let Some(rt) = &self.rt {
                self.noise_brush = create_frosted_noise_brush(rt, self.theme.noise_opacity);
            }
            self.render();
        }
    }

    pub fn set_categories(&mut self, categories: Vec<String>) {
        self.categories = categories;
        if self.visible {
            self.render();
        }
    }

    pub fn set_active_category(&mut self, cat: Option<String>) {
        self.active_category = cat;
        self.selected_idx = 0;
    }

    pub fn clear_active_category_if_eq(&mut self, name: &str) {
        if self
            .active_category
            .as_deref()
            .map(|c| c.eq_ignore_ascii_case(name))
            .unwrap_or(false)
        {
            self.active_category = None;
            self.selected_idx = 0;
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
        let view_h = self.list_bottom() - LIST_TOP - LIST_PAD_Y * 2.0;
        (self.content_height() - view_h).max(0.0)
    }

    pub fn refresh_data(&mut self, preserve_scroll: bool) {
        let (items, counts) =
            (self.on_query)(self.tab, self.active_category.as_deref(), &self.search);
        self.items = items;
        self.counts = counts;
        if self.items.is_empty() {
            self.selected_idx = 0;
        } else {
            self.selected_idx = self.selected_idx.min(self.items.len() - 1);
        }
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

    pub fn show(&mut self) {
        self.refresh_data(false);
        unsafe {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let anchor = if let Some((sx, sy)) = self.saved_pos {
                POINT { x: sx, y: sy }
            } else {
                pt
            };
            let hmon = MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(hmon, &mut mi);
            let work = mi.rcWork;

            self.dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
            let scale = self.dpi / 96.0;
            let w_px = (self.width_dip * scale).round() as i32;
            let h_px = (self.height_dip * scale).round() as i32;
            let pad_px = (14.0 * scale).round() as i32;

            let (mut x, mut y) = if let Some((sx, sy)) = self.saved_pos {
                (sx, sy)
            } else {
                let cx = pt.x - (self.width_dip * 0.42 * scale).round() as i32;
                let mut cy = pt.y + (12.0 * scale).round() as i32;
                if cy + h_px > work.bottom - pad_px {
                    cy = pt.y - h_px - (12.0 * scale).round() as i32;
                }
                (cx, cy)
            };

            x = x.clamp(
                work.left + pad_px,
                (work.right - w_px - pad_px).max(work.left + pad_px),
            );
            y = y.clamp(
                work.top + pad_px,
                (work.bottom - h_px - pad_px).max(work.top + pad_px),
            );

            self.base_x_px = x;
            self.base_y_px = y;

            let start_offset = (10.0 * scale).round() as i32;
            let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), 28, LWA_ALPHA);
            let _ = SetWindowPos(
                self.hwnd,
                self.z_order(),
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
        self.is_focused = true;
        self.hover = None;
        self.hover_alpha = 1.0;
        self.creating_category = false;
        self.new_cat_input.clear();
        self.pending_assign_clip = None;
        self.fade_state = FadeState::Opening;
        self.fade_start = Instant::now();
        self.last_tick = Instant::now();
        self.start_anim();
        self.render();
    }

    pub fn hide(&mut self) {
        if !self.visible || matches!(self.fade_state, FadeState::Closing { .. }) {
            return;
        }
        self.creating_category = false;
        self.new_cat_input.clear();
        self.pending_assign_clip = None;
        self.row_drag = None;
        (self.on_event)(AppEvent::ClosePeek);
        self.fade_state = FadeState::Closing { duration_ms: 135.0 };
        self.fade_start = Instant::now();
        self.last_tick = Instant::now();
        self.start_anim();
    }

    fn finish_hide(&mut self) {
        self.visible = false;
        self.is_focused = false;
        self.fade_state = FadeState::Idle;
        self.pasted_flash = None;
        self.row_drag = None;
        self.stop_anim();
        self.noise_brush = None;
        self.cursor_pos = None;
        self.tracking_leave = false;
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
        if let Some(rt) = &self.rt {
            self.noise_brush = create_frosted_noise_brush(rt, self.theme.noise_opacity);
        }
    }

    fn ensure_selected_visible(&mut self) {
        if self.items.is_empty() {
            return;
        }
        let (y_top, h) = self.row_offset(self.selected_idx);
        let y_bot = y_top + h;
        let view_h = self.list_bottom() - LIST_TOP - LIST_PAD_Y * 2.0;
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
        let dt = now
            .duration_since(self.last_tick)
            .as_secs_f32()
            .clamp(0.001, 0.05);
        self.last_tick = now;

        let mut active = false;
        let mut need_redraw = false;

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
                        self.z_order(),
                        self.base_x_px,
                        self.base_y_px + offset,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER,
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
                        self.z_order(),
                        self.base_x_px,
                        self.base_y_px + offset,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER,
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

        if let Some((_, started)) = self.pasted_flash {
            if started.elapsed().as_secs_f32() * 1000.0 >= PASTE_FLASH_MS {
                self.pasted_flash = None;
                need_redraw = true;
            } else {
                active = true;
                need_redraw = true;
            }
        }

        // Frame-rate-independent critically-damped smooth scroll & selection glide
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

    /// Returns `(pin, img, snip, on_top, close)` header button rects.
    fn header_btn_rects(&self) -> (D2D_RECT_F, D2D_RECT_F, D2D_RECT_F, D2D_RECT_F, D2D_RECT_F) {
        let w = self.width_dip;
        let top = HEADER_TOP + (HEADER_H - 28.0) * 0.5;
        let bot = top + 28.0;
        let close = rect(w - 34.0, top, w - 8.0, bot);
        let on_top = rect(close.left - 28.0, top, close.left - 2.0, bot);
        let snip = rect(on_top.left - 28.0, top, on_top.left - 2.0, bot);
        let img = rect(snip.left - 28.0, top, snip.left - 2.0, bot);
        let pin = rect(img.left - 28.0, top, img.left - 2.0, bot);
        (pin, img, snip, on_top, close)
    }

    fn search_box_rect(&self) -> D2D_RECT_F {
        let (pin, _, _, _, _) = self.header_btn_rects();
        rect(10.0, HEADER_TOP + 2.0, pin.left - 6.0, HEADER_BOT - 2.0)
    }

    /// Returns `(tag, queue, pin, delete)` hover action rects for a row.
    fn row_action_rects(&self, ry: f32, rh: f32) -> (D2D_RECT_F, D2D_RECT_F, D2D_RECT_F, D2D_RECT_F) {
        let right = self.width_dip - LIST_PAD_X - 8.0;
        let top = ry + (rh - 24.0) * 0.5;
        let bot = top + 24.0;
        let del = rect(right - 24.0, top, right, bot);
        let pin = rect(del.left - 26.0, top, del.left - 2.0, bot);
        let q = rect(pin.left - 26.0, top, pin.left - 2.0, bot);
        let tag = rect(q.left - 26.0, top, q.left - 2.0, bot);
        (tag, q, pin, del)
    }

    fn footer_btn_rects(&self) -> (D2D_RECT_F, D2D_RECT_F) {
        let w = self.width_dip;
        let lb = self.list_bottom();
        let clear = rect(w - 38.0, lb + 7.0, w - 12.0, self.height_dip - 7.0);
        let paste = rect(
            clear.left - 84.0,
            lb + 7.0,
            clear.left - 6.0,
            self.height_dip - 7.0,
        );
        (paste, clear)
    }

    fn category_pill_layout(&self) -> (Vec<(Option<usize>, String, D2D_RECT_F)>, D2D_RECT_F) {
        let top = CAT_BAR_TOP + (CAT_BAR_H - 22.0) * 0.5;
        let bot = top + 22.0;
        let max_right = self.width_dip - 38.0;
        let mut pills = Vec::new();
        let mut x = 12.0;

        let all_w = (self.d2d.measure_text_width("All", &self.d2d.fmt_badge) + 18.0).max(36.0);
        if x + all_w <= max_right {
            pills.push((None, "All".to_string(), rect(x, top, x + all_w, bot)));
            x += all_w + 6.0;
        }

        for (i, name) in self.categories.iter().enumerate() {
            let pw = (self.d2d.measure_text_width(name, &self.d2d.fmt_badge) + 18.0).max(40.0);
            if x + pw > max_right {
                break;
            }
            pills.push((Some(i), name.clone(), rect(x, top, x + pw, bot)));
            x += pw + 6.0;
        }

        let add_r = rect(self.width_dip - 34.0, top, self.width_dip - 12.0, bot);
        (pills, add_r)
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<HoverAction> {
        let (pin_r, img_r, snip_r, top_r, close_r) = self.header_btn_rects();
        if in_rect(x, y, close_r) {
            return Some(HoverAction::CloseBtn);
        }
        if in_rect(x, y, top_r) {
            return Some(HoverAction::AlwaysOnTopBtn);
        }
        if in_rect(x, y, snip_r) {
            return Some(HoverAction::SnipBtn);
        }
        if in_rect(x, y, img_r) {
            return Some(HoverAction::FilterImages);
        }
        if in_rect(x, y, pin_r) {
            return Some(HoverAction::FilterSaved);
        }

        if y >= CAT_BAR_TOP && y < LIST_TOP && !self.creating_category {
            let (pills, add_r) = self.category_pill_layout();
            if in_rect(x, y, add_r) {
                return Some(HoverAction::AddCategoryBtn);
            }
            for (idx, _, r) in pills {
                if in_rect(x, y, r) {
                    return Some(HoverAction::CategoryPill(idx));
                }
            }
            return None;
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

        if y >= LIST_TOP && y < lb {
            let mut ry = LIST_TOP + LIST_PAD_Y - self.scroll_y;
            for (i, item) in self.items.iter().enumerate() {
                let h = Self::row_height(item);
                let row_r = rect(LIST_PAD_X, ry, self.width_dip - LIST_PAD_X, ry + h);
                if in_rect(x, y, row_r) {
                    let (t_r, q_r, p_r, d_r) = self.row_action_rects(ry, h);
                    if in_rect(x, y, d_r) {
                        return Some(HoverAction::DeleteBtn(i));
                    }
                    if in_rect(x, y, p_r) {
                        return Some(HoverAction::PinBtn(i));
                    }
                    if in_rect(x, y, q_r) {
                        return Some(HoverAction::QueueBtn(i));
                    }
                    if in_rect(x, y, t_r) {
                        return Some(HoverAction::TagBtn(i));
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
        let w = self.width_dip;
        let h = self.height_dip;
        let lb = self.list_bottom();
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

            // 7-pass optical Liquid Glass body over native Windows 11 DWM Acrylic blur
            let outer = rrect(0.5, 0.5, w - 0.5, h - 0.5, 13.0);
            draw_liquid_glass_panel(
                &base,
                outer,
                &t,
                self.noise_brush.as_ref(),
                self.cursor_pos,
            );

            // ---- Top Drag Handle Pill ----
            let grip_w = 38.0;
            let grip_h = 3.5;
            let grip_x = (w - grip_w) * 0.5;
            let grip_y = (DRAG_BAR_H - grip_h) * 0.5 + 1.0;
            fill_round_rect(
                &base,
                rrect(grip_x, grip_y, grip_x + grip_w, grip_y + grip_h, 1.75),
                with_alpha(t.text_primary, if self.is_focused { 0.30 } else { 0.18 }),
            );

            // ---- Header: Search + Filter/Snip/Close Buttons ----
            let header_cy = HEADER_TOP + HEADER_H * 0.5;
            icon_search(&base, stroke, 24.0, header_cy, t.text_muted);

            let (pin_r, img_r, snip_r, top_r, close_r) = self.header_btn_rects();
            let input_l = 42.0;
            let input_r = pin_r.left - 8.0;

            // Subtle frosted search capsule when focused or typing
            if self.is_focused || !self.search.is_empty() || self.creating_category {
                let s_rr = rrect(10.0, HEADER_TOP + 6.0, pin_r.left - 6.0, HEADER_BOT - 6.0, 9.0);
                draw_glass_lens(&base, s_rr, &t, Some(with_alpha(t.badge_bg, 0.05)), false);
            }

            if self.creating_category {
                if self.new_cat_input.is_empty() {
                    draw_text(
                        &base,
                        "New category name… (Enter)",
                        &self.d2d.fmt_title,
                        rect(input_l, HEADER_TOP, input_r, HEADER_BOT),
                        t.accent_fg,
                    );
                } else {
                    draw_text(
                        &base,
                        &self.new_cat_input,
                        &self.d2d.fmt_title,
                        rect(input_l, HEADER_TOP, input_r, HEADER_BOT),
                        t.text_primary,
                    );
                    let tw = self
                        .d2d
                        .measure_text_width(&self.new_cat_input, &self.d2d.fmt_title);
                    let cx = (input_l + tw + 1.5).min(input_r);
                    draw_line(
                        &base,
                        cx,
                        HEADER_TOP + 12.0,
                        cx,
                        HEADER_BOT - 12.0,
                        t.accent_fg,
                        1.6,
                    );
                }
            } else if self.search.is_empty() {
                let ph = match (self.paused, self.tab, self.active_category.as_deref()) {
                    (true, _, _) => "Capture paused",
                    (_, _, Some(cat)) => cat,
                    (_, Tab::Saved, None) => "Search saved...",
                    (_, Tab::Images, None) => "Search images...",
                    (_, Tab::Queue, None) => "Search queue...",
                    _ => "Search...",
                };
                draw_text(
                    &base,
                    ph,
                    &self.d2d.fmt_title,
                    rect(input_l, HEADER_TOP, input_r, HEADER_BOT),
                    t.text_muted,
                );
            } else {
                draw_text(
                    &base,
                    &self.search,
                    &self.d2d.fmt_title,
                    rect(input_l, HEADER_TOP, input_r, HEADER_BOT),
                    t.text_primary,
                );
                if self.is_focused {
                    let tw = self.d2d.measure_text_width(&self.search, &self.d2d.fmt_title);
                    let cx = (input_l + tw + 1.5).min(input_r);
                    draw_line(
                        &base,
                        cx,
                        HEADER_TOP + 12.0,
                        cx,
                        HEADER_BOT - 12.0,
                        t.accent_fg,
                        1.6,
                    );
                }
            }

            let pin_active = self.tab == Tab::Saved;
            let pin_hov = self.hover == Some(HoverAction::FilterSaved);
            if pin_active || pin_hov {
                let rr = rrect(pin_r.left, pin_r.top, pin_r.right, pin_r.bottom, 7.0);
                draw_glass_lens(
                    &base,
                    rr,
                    &t,
                    Some(if pin_active {
                        with_alpha(t.pin_color, 0.22)
                    } else {
                        t.row_hover
                    }),
                    pin_active,
                );
            }
            icon_pin(
                &base,
                stroke,
                (pin_r.left + pin_r.right) * 0.5,
                header_cy,
                if pin_active {
                    t.pin_color
                } else if pin_hov {
                    t.text_primary
                } else {
                    t.text_muted
                },
                pin_active,
            );

            let img_active = self.tab == Tab::Images;
            let img_hov = self.hover == Some(HoverAction::FilterImages);
            if img_active || img_hov {
                let rr = rrect(img_r.left, img_r.top, img_r.right, img_r.bottom, 7.0);
                draw_glass_lens(
                    &base,
                    rr,
                    &t,
                    Some(if img_active { t.accent_soft } else { t.row_hover }),
                    img_active,
                );
            }
            icon_image(
                &base,
                (img_r.left + img_r.right) * 0.5,
                header_cy,
                if img_active {
                    t.accent_fg
                } else if img_hov {
                    t.text_primary
                } else {
                    t.text_muted
                },
            );

            let snip_hov = self.hover == Some(HoverAction::SnipBtn);
            if snip_hov {
                let rr = rrect(snip_r.left, snip_r.top, snip_r.right, snip_r.bottom, 7.0);
                draw_glass_lens(&base, rr, &t, Some(t.accent_soft), true);
            }
            icon_snip(
                &base,
                stroke,
                (snip_r.left + snip_r.right) * 0.5,
                header_cy,
                if snip_hov { t.accent_fg } else { t.text_muted },
            );

            let top_hov = self.hover == Some(HoverAction::AlwaysOnTopBtn);
            if self.always_on_top || top_hov {
                let rr = rrect(top_r.left, top_r.top, top_r.right, top_r.bottom, 7.0);
                draw_glass_lens(
                    &base,
                    rr,
                    &t,
                    Some(if self.always_on_top {
                        t.accent_soft
                    } else {
                        t.row_hover
                    }),
                    self.always_on_top,
                );
            }
            icon_layers(
                &base,
                stroke,
                (top_r.left + top_r.right) * 0.5,
                header_cy,
                if self.always_on_top {
                    t.accent_fg
                } else if top_hov {
                    t.text_primary
                } else {
                    t.text_muted
                },
                self.always_on_top,
            );

            let close_hov = self.hover == Some(HoverAction::CloseBtn);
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
                header_cy,
                if close_hov {
                    t.danger_color
                } else {
                    t.text_muted
                },
            );

            // ---- Category Pill Strip ----
            let (pills, add_r) = self.category_pill_layout();
            for (idx, label, r) in pills {
                let is_active = match idx {
                    None => self.active_category.is_none(),
                    Some(i) => self
                        .active_category
                        .as_deref()
                        .zip(self.categories.get(i))
                        .map(|(a, b)| a.eq_ignore_ascii_case(b))
                        .unwrap_or(false),
                };
                let is_hov = self.hover == Some(HoverAction::CategoryPill(idx));
                let is_drop = self
                    .row_drag
                    .as_ref()
                    .filter(|d| d.dragging)
                    .and_then(|d| d.drop_cat)
                    == Some(idx);
                let rr = rrect(r.left, r.top, r.right, r.bottom, 11.0);
                if is_drop {
                    draw_glass_lens(&base, rr, &t, Some(with_alpha(t.accent, 0.36)), true);
                    stroke_round_rect(&base, rr, t.accent_fg, 1.3);
                } else if is_active {
                    draw_glass_lens(&base, rr, &t, Some(t.accent_soft), true);
                } else if is_hov {
                    draw_glass_lens(&base, rr, &t, Some(t.row_hover), false);
                } else {
                    draw_glass_lens(&base, rr, &t, None, false);
                }
                draw_text(
                    &base,
                    &label,
                    &self.d2d.fmt_badge,
                    r,
                    if is_active {
                        t.accent_fg
                    } else if is_hov {
                        t.text_primary
                    } else {
                        t.text_secondary
                    },
                );
            }

            let add_hov =
                self.hover == Some(HoverAction::AddCategoryBtn) || self.creating_category;
            let add_rr = rrect(add_r.left, add_r.top, add_r.right, add_r.bottom, 11.0);
            draw_glass_lens(
                &base,
                add_rr,
                &t,
                if add_hov { Some(t.accent_soft) } else { None },
                add_hov,
            );
            icon_plus(
                &base,
                stroke,
                (add_r.left + add_r.right) * 0.5,
                (add_r.top + add_r.bottom) * 0.5,
                if add_hov { t.accent_fg } else { t.text_muted },
            );

            draw_glass_divider(&base, 12.0, w - 12.0, LIST_TOP, t.divider_subtle);

            // ---- Clip List ----
            rt.PushAxisAlignedClip(
                &rect(0.0, LIST_TOP, w, lb),
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );

            if self.items.is_empty() {
                let empty_msg = if let Some(cat) = self.active_category.as_deref() {
                    format!("No items in {cat} — right-click a clip to tag it")
                } else {
                    "Copy something or drag it to the right edge".to_string()
                };
                draw_text(
                    &base,
                    &empty_msg,
                    &self.d2d.fmt_small_center,
                    rect(20.0, LIST_TOP, w - 20.0, lb),
                    t.text_muted,
                );
            } else {
                let sel_y = LIST_TOP + LIST_PAD_Y + self.visual_sel_y - self.scroll_y;
                if sel_y + self.visual_sel_h >= LIST_TOP && sel_y <= lb {
                    let sel_rr = rrect(
                        LIST_PAD_X,
                        sel_y,
                        w - LIST_PAD_X,
                        sel_y + self.visual_sel_h,
                        9.0,
                    );
                    draw_glass_lens(&base, sel_rr, &t, Some(t.row_selected), true);
                }

                let mut ry = LIST_TOP + LIST_PAD_Y - self.scroll_y;
                for (i, item) in self.items.iter().enumerate() {
                    let rh = Self::row_height(item);
                    if ry + rh < LIST_TOP - 6.0 {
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
                                | HoverAction::TagBtn(idx)
                                | HoverAction::QueueBtn(idx)
                                | HoverAction::PinBtn(idx)
                                | HoverAction::DeleteBtn(idx)
                        ) if idx == i
                    );

                    let flash_alpha = self
                        .pasted_flash
                        .filter(|(fid, _)| *fid == item.id)
                        .map(|(_, started)| {
                            let p = (started.elapsed().as_secs_f32() * 1000.0 / PASTE_FLASH_MS)
                                .clamp(0.0, 1.0);
                            1.0 - ease_out_cubic(p)
                        })
                        .unwrap_or(0.0);

                    if is_hov && !is_sel {
                        fill_round_rect(
                            &base,
                            rrect(LIST_PAD_X, ry, w - LIST_PAD_X, ry + rh, 9.0),
                            t.row_hover,
                        );
                    }
                    if flash_alpha > 0.01 {
                        fill_round_rect(
                            &base,
                            rrect(LIST_PAD_X, ry, w - LIST_PAD_X, ry + rh, 9.0),
                            with_alpha(t.accent, 0.24 * flash_alpha),
                        );
                    }

                    let show_cat_pill =
                        !(is_sel || is_hov) && item.collection.is_some();
                    let cat_pill_w = if show_cat_pill {
                        let cname = item.collection.as_deref().unwrap_or("");
                        (self.d2d.measure_text_width(cname, &self.d2d.fmt_badge) + 16.0).min(90.0)
                    } else {
                        0.0
                    };
                    let right_pad = if is_sel || is_hov {
                        120.0
                    } else if show_cat_pill {
                        LIST_PAD_X + cat_pill_w + 18.0
                    } else {
                        18.0
                    };
                    let mut content_l = LIST_PAD_X + 14.0;

                    if flash_alpha > 0.25 {
                        icon_check(
                            &base,
                            stroke,
                            content_l + 6.0,
                            ry + rh * 0.5,
                            with_alpha(t.accent_fg, flash_alpha.max(0.4)),
                        );
                        content_l += 22.0;
                    } else if let Some(qpos) = item.queue_pos {
                        let q_rr = rrect(
                            content_l,
                            ry + (rh - 20.0) * 0.5,
                            content_l + 20.0,
                            ry + (rh + 20.0) * 0.5,
                            5.5,
                        );
                        fill_round_rect(&base, q_rr, t.accent);
                        draw_text(
                            &base,
                            &qpos.to_string(),
                            &self.d2d.fmt_badge,
                            q_rr.rect,
                            t.accent_text,
                        );
                        content_l += 28.0;
                    } else if item.pinned
                        && item.parse_hex_color().is_none()
                        && item.kind != ClipKind::Image
                    {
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
                        let hex = item
                            .text_content
                            .as_deref()
                            .unwrap_or("")
                            .trim()
                            .to_uppercase();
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
                            if is_sel {
                                t.text_primary
                            } else {
                                t.text_secondary
                            },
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
                            if is_sel {
                                t.text_primary
                            } else {
                                t.text_secondary
                            },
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
                                if is_sel {
                                    t.text_primary
                                } else {
                                    t.text_secondary
                                },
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
                                if is_sel {
                                    t.text_primary
                                } else {
                                    t.text_secondary
                                },
                            );
                        }
                    }

                    // Quiet category pill on resting rows when categorized
                    if show_cat_pill {
                        if let Some(cname) = item.collection.as_deref() {
                            let pr = w - LIST_PAD_X - 10.0;
                            let pl = pr - cat_pill_w;
                            let pt = ry + (rh - 19.0) * 0.5;
                            let pb = pt + 19.0;
                            let c_rr = rrect(pl, pt, pr, pb, 9.5);
                            draw_glass_lens(&base, c_rr, &t, None, false);
                            draw_text(&base, cname, &self.d2d.fmt_badge, c_rr.rect, t.text_muted);
                        }
                    }

                    // Hover / selected icon actions: Tag, Queue, Pin, Delete
                    if is_sel || is_hov {
                        let a_mul = if is_sel { self.hover_alpha } else { 1.0 };
                        let (t_r, q_r, p_r, d_r) = self.row_action_rects(ry, rh);
                        let t_hov = self.hover == Some(HoverAction::TagBtn(i));
                        let q_hov = self.hover == Some(HoverAction::QueueBtn(i));
                        let p_hov = self.hover == Some(HoverAction::PinBtn(i));
                        let d_hov = self.hover == Some(HoverAction::DeleteBtn(i));
                        let has_cat = item.collection.is_some();

                        if t_hov {
                            fill_round_rect(
                                &base,
                                rrect(t_r.left, t_r.top, t_r.right, t_r.bottom, 6.0),
                                t.accent_soft,
                            );
                        }
                        let tc = if has_cat || t_hov {
                            t.accent_fg
                        } else {
                            t.text_muted
                        };
                        icon_tag(
                            &base,
                            stroke,
                            (t_r.left + t_r.right) * 0.5,
                            (t_r.top + t_r.bottom) * 0.5,
                            with_alpha(tc, tc.a * a_mul),
                            has_cat,
                        );

                        if q_hov {
                            fill_round_rect(
                                &base,
                                rrect(q_r.left, q_r.top, q_r.right, q_r.bottom, 6.0),
                                t.accent_soft,
                            );
                        }
                        if item.queue_pos.is_some() {
                            icon_check(
                                &base,
                                stroke,
                                (q_r.left + q_r.right) * 0.5,
                                (q_r.top + q_r.bottom) * 0.5,
                                with_alpha(t.accent_fg, t.accent_fg.a * a_mul),
                            );
                        } else {
                            let c = if q_hov { t.accent_fg } else { t.text_muted };
                            icon_plus(
                                &base,
                                stroke,
                                (q_r.left + q_r.right) * 0.5,
                                (q_r.top + q_r.bottom) * 0.5,
                                with_alpha(c, c.a * a_mul),
                            );
                        }

                        if p_hov {
                            fill_round_rect(
                                &base,
                                rrect(p_r.left, p_r.top, p_r.right, p_r.bottom, 6.0),
                                with_alpha(t.pin_color, 0.22),
                            );
                        }
                        let pc = if item.pinned || p_hov {
                            t.pin_color
                        } else {
                            t.text_muted
                        };
                        icon_pin(
                            &base,
                            stroke,
                            (p_r.left + p_r.right) * 0.5,
                            (p_r.top + p_r.bottom) * 0.5,
                            with_alpha(pc, pc.a * a_mul),
                            item.pinned,
                        );

                        if d_hov {
                            fill_round_rect(
                                &base,
                                rrect(d_r.left, d_r.top, d_r.right, d_r.bottom, 6.0),
                                with_alpha(t.danger_color, 0.22),
                            );
                        }
                        let dc = if d_hov {
                            t.danger_color
                        } else {
                            t.text_muted
                        };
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
                let view_h = lb - LIST_TOP - LIST_PAD_Y * 2.0;
                let total_h = self.content_height();
                let track_h = lb - LIST_TOP - 16.0;
                let thumb_h = ((view_h / total_h) * track_h).clamp(24.0, track_h);
                let ratio = (self.scroll_y / max_s).clamp(0.0, 1.0);
                let thumb_y = LIST_TOP + 8.0 + ratio * (track_h - thumb_h);
                fill_round_rect(
                    &base,
                    rrect(w - 5.5, thumb_y, w - 2.5, thumb_y + thumb_h, 1.5),
                    with_alpha(t.text_primary, 0.28),
                );
            }

            // ---- Contextual Queue Strip ----
            if self.counts.3 > 0 {
                draw_glass_divider(&base, 12.0, w - 12.0, lb, t.divider_subtle);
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
                draw_glass_lens(
                    &base,
                    paste_rr,
                    &t,
                    Some(if paste_hov {
                        t.accent
                    } else {
                        with_alpha(t.accent, 0.82)
                    }),
                    true,
                );
                draw_text(&base, "Paste All", &self.d2d.fmt_badge, paste_r, t.accent_text);

                let clear_hov = self.hover == Some(HoverAction::ClearQueueBtn);
                if clear_hov {
                    fill_round_rect(
                        &base,
                        rrect(clear_r.left, clear_r.top, clear_r.right, clear_r.bottom, 7.0),
                        with_alpha(t.danger_color, 0.20),
                    );
                }
                icon_close(
                    &base,
                    stroke,
                    (clear_r.left + clear_r.right) * 0.5,
                    (clear_r.top + clear_r.bottom) * 0.5,
                    if clear_hov {
                        t.danger_color
                    } else {
                        t.text_muted
                    },
                );
            }

            // Subtle bottom-right resize corner indicator
            let gc = with_alpha(t.text_primary, 0.24);
            draw_line(&base, w - 12.0, h - 5.0, w - 5.0, h - 12.0, gc, 1.15);
            draw_line(&base, w - 8.5, h - 5.0, w - 5.0, h - 8.5, gc, 1.15);

            // Subtle floating pill when dragging a clip toward a category or outside the window
            if let Some(drag) = &self.row_drag {
                if drag.dragging {
                    let pill_w = (self
                        .d2d
                        .measure_text_width(&drag.label, &self.d2d.fmt_badge)
                        + 22.0)
                        .clamp(72.0, 200.0);
                    let px = (drag.cur_x + 12.0).clamp(8.0, (w - pill_w - 8.0).max(8.0));
                    let py = (drag.cur_y - 14.0).clamp(8.0, (h - 28.0).max(8.0));
                    let g_rr = rrect(px, py, px + pill_w, py + 24.0, 12.0);
                    fill_round_rect(&base, g_rr, with_alpha(t.toolbar_bg, 0.92));
                    stroke_round_rect(&base, g_rr, t.accent_fg, 1.0);
                    draw_text(&base, &drag.label, &self.d2d.fmt_badge, g_rr.rect, t.text_primary);
                }
            }

            if rt.EndDraw(None, None).is_err() {
                self.rt = None;
            }
        }
    }

    fn trigger_paste(&mut self, id: i64, plain_text: bool) {
        self.pasted_flash = Some((id, Instant::now()));
        self.start_anim();
        self.render();
        (self.on_event)(AppEvent::PasteClip { id, plain_text });
    }

    fn begin_new_category(&mut self, assign_clip_id: Option<i64>) {
        self.creating_category = true;
        self.new_cat_input.clear();
        self.pending_assign_clip = assign_clip_id;
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
        }
        self.is_focused = true;
        self.render();
    }

    fn show_category_picker(&mut self, clip_id: i64, current: Option<&str>) {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            append_menu_item(menu, CMD_CAT_NONE, "None", Some(current.is_none()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            for (i, name) in self.categories.iter().enumerate() {
                let checked = current
                    .map(|c| c.eq_ignore_ascii_case(name))
                    .unwrap_or(false);
                append_menu_item(menu, CMD_CAT_BASE + i, name, Some(checked));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            append_menu_item(menu, CMD_CAT_NEW, "+ New Category…", None);

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);

            let id = cmd.0 as usize;
            if id == CMD_CAT_NONE {
                (self.on_event)(AppEvent::SetCategory {
                    id: clip_id,
                    category: None,
                });
            } else if id == CMD_CAT_NEW {
                self.begin_new_category(Some(clip_id));
            } else if id >= CMD_CAT_BASE {
                if let Some(cat) = self.categories.get(id - CMD_CAT_BASE).cloned() {
                    (self.on_event)(AppEvent::SetCategory {
                        id: clip_id,
                        category: Some(cat),
                    });
                }
            }
        }
    }

    fn show_row_context_menu(&mut self, row_idx: usize) {
        let Some(item) = self.items.get(row_idx).cloned() else {
            return;
        };
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            append_menu_item(menu, CMD_PASTE, "Paste", None);
            append_menu_item(menu, CMD_PASTE_PLAIN, "Paste as Plain Text", None);
            append_menu_item(menu, CMD_PREVIEW, "Preview\tCtrl+Space", None);
            if item.kind == ClipKind::Image
                && item
                    .ocr_text
                    .as_deref()
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false)
            {
                append_menu_item(menu, CMD_COPY_OCR, "Copy OCR Text", None);
            }
            if item.kind == ClipKind::Text {
                append_menu_item(menu, CMD_EDIT, "Edit Clip…", None);
            }
            append_menu_item(
                menu,
                CMD_TOGGLE_QUEUE,
                if item.queue_pos.is_some() {
                    "Remove from Queue"
                } else {
                    "Add to Queue"
                },
                None,
            );
            append_menu_item(
                menu,
                CMD_TOGGLE_PIN,
                if item.pinned {
                    "Remove from Vault"
                } else {
                    "Save to Vault"
                },
                None,
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

            if item.kind == ClipKind::Text {
                if let Ok(tsub) = CreatePopupMenu() {
                    append_menu_item(tsub, CMD_TRANSFORM_CLEAN_URL, "Clean URL", None);
                    append_menu_item(tsub, CMD_TRANSFORM_SINGLE_LINE, "Single Line", None);
                    append_menu_item(tsub, CMD_TRANSFORM_TRIM, "Trim Whitespace", None);
                    let _ = AppendMenuW(tsub, MF_SEPARATOR, 0, PCWSTR::null());
                    append_menu_item(tsub, CMD_TRANSFORM_UPPER, "UPPERCASE", None);
                    append_menu_item(tsub, CMD_TRANSFORM_LOWER, "lowercase", None);
                    append_menu_item(tsub, CMD_TRANSFORM_TITLE, "Title Case", None);
                    let _ = AppendMenuW(tsub, MF_SEPARATOR, 0, PCWSTR::null());
                    append_menu_item(tsub, CMD_TRANSFORM_JSON, "Format JSON", None);
                    let label: Vec<u16> = "Transform\0".encode_utf16().collect();
                    let _ = AppendMenuW(menu, MF_POPUP, tsub.0 as usize, PCWSTR(label.as_ptr()));
                }
            }

            if let Ok(sub) = CreatePopupMenu() {
                append_menu_item(
                    sub,
                    CMD_CAT_NONE,
                    "None",
                    Some(item.collection.is_none()),
                );
                let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
                for (i, name) in self.categories.iter().enumerate() {
                    let checked = item
                        .collection
                        .as_deref()
                        .map(|c| c.eq_ignore_ascii_case(name))
                        .unwrap_or(false);
                    append_menu_item(sub, CMD_CAT_BASE + i, name, Some(checked));
                }
                let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
                append_menu_item(sub, CMD_CAT_NEW, "+ New Category…", None);
                let label: Vec<u16> = "Category\0".encode_utf16().collect();
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(label.as_ptr()));
            }

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            append_menu_item(menu, CMD_DELETE, "Delete", None);

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);

            let id = cmd.0 as usize;
            match id {
                CMD_PASTE => self.trigger_paste(item.id, false),
                CMD_PASTE_PLAIN => self.trigger_paste(item.id, true),
                CMD_PREVIEW => (self.on_event)(AppEvent::OpenPeek { id: item.id }),
                CMD_COPY_OCR => (self.on_event)(AppEvent::CopyOcrText { id: item.id }),
                CMD_EDIT => (self.on_event)(AppEvent::OpenEditClip { id: item.id }),
                CMD_TRANSFORM_CLEAN_URL => (self.on_event)(AppEvent::TransformPaste {
                    id: item.id,
                    transform: TextTransform::CleanUrl,
                }),
                CMD_TRANSFORM_SINGLE_LINE => (self.on_event)(AppEvent::TransformPaste {
                    id: item.id,
                    transform: TextTransform::SingleLine,
                }),
                CMD_TRANSFORM_TRIM => (self.on_event)(AppEvent::TransformPaste {
                    id: item.id,
                    transform: TextTransform::TrimWhitespace,
                }),
                CMD_TRANSFORM_UPPER => (self.on_event)(AppEvent::TransformPaste {
                    id: item.id,
                    transform: TextTransform::UpperCase,
                }),
                CMD_TRANSFORM_LOWER => (self.on_event)(AppEvent::TransformPaste {
                    id: item.id,
                    transform: TextTransform::LowerCase,
                }),
                CMD_TRANSFORM_TITLE => (self.on_event)(AppEvent::TransformPaste {
                    id: item.id,
                    transform: TextTransform::TitleCase,
                }),
                CMD_TRANSFORM_JSON => (self.on_event)(AppEvent::TransformPaste {
                    id: item.id,
                    transform: TextTransform::FormatJson,
                }),
                CMD_TOGGLE_QUEUE => (self.on_event)(AppEvent::ToggleQueue { id: item.id }),
                CMD_TOGGLE_PIN => (self.on_event)(AppEvent::TogglePin { id: item.id }),
                CMD_DELETE => (self.on_event)(AppEvent::DeleteClip { id: item.id }),
                CMD_CAT_NONE => (self.on_event)(AppEvent::SetCategory {
                    id: item.id,
                    category: None,
                }),
                CMD_CAT_NEW => self.begin_new_category(Some(item.id)),
                x if x >= CMD_CAT_BASE => {
                    if let Some(cat) = self.categories.get(x - CMD_CAT_BASE).cloned() {
                        (self.on_event)(AppEvent::SetCategory {
                            id: item.id,
                            category: Some(cat),
                        });
                    }
                }
                _ => {}
            }
        }
    }

    fn show_category_context_menu(&mut self, cat_idx: Option<usize>) {
        let name = cat_idx.and_then(|i| self.categories.get(i).cloned());
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            let new_lbl = match &name {
                Some(n) => format!("New Snippet in \"{n}\"…"),
                None => "New Snippet…".to_string(),
            };
            append_menu_item(menu, CMD_NEW_SNIPPET, &new_lbl, None);
            if let Some(n) = &name {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                append_menu_item(menu, CMD_REMOVE_CAT, &format!("Remove \"{n}\""), None);
            }
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            match cmd.0 as usize {
                CMD_NEW_SNIPPET => {
                    (self.on_event)(AppEvent::OpenNewSnippet { category: name });
                }
                CMD_REMOVE_CAT => {
                    if let Some(n) = name {
                        (self.on_event)(AppEvent::RemoveCategory { name: n });
                    }
                }
                _ => {}
            }
        }
    }

    fn show_empty_context_menu(&mut self) {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            append_menu_item(menu, CMD_NEW_SNIPPET, "New Snippet…\tCtrl+N", None);
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            if cmd.0 as usize == CMD_NEW_SNIPPET {
                (self.on_event)(AppEvent::OpenNewSnippet {
                    category: self.active_category.clone(),
                });
            }
        }
    }

    fn handle_click(&mut self, action: HoverAction) {
        match action {
            HoverAction::Row(i) => {
                if let Some(item) = self.items.get(i) {
                    let id = item.id;
                    let shift = is_down(VK_SHIFT.0);
                    self.trigger_paste(id, shift);
                }
            }
            HoverAction::TagBtn(i) => {
                if let Some(item) = self.items.get(i) {
                    let id = item.id;
                    let cur = item.collection.clone();
                    self.show_category_picker(id, cur.as_deref());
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
                self.tab = if self.tab == Tab::Saved {
                    Tab::All
                } else {
                    Tab::Saved
                };
                self.selected_idx = 0;
                self.refresh_data(false);
            }
            HoverAction::FilterImages => {
                self.tab = if self.tab == Tab::Images {
                    Tab::All
                } else {
                    Tab::Images
                };
                self.selected_idx = 0;
                self.refresh_data(false);
            }
            HoverAction::SnipBtn => {
                self.finish_hide();
                (self.on_event)(AppEvent::StartSnip);
            }
            HoverAction::AlwaysOnTopBtn => {
                (self.on_event)(AppEvent::ToggleAlwaysOnTop);
            }
            HoverAction::CloseBtn => {
                self.hide();
            }
            HoverAction::CategoryPill(idx) => {
                self.active_category = idx.and_then(|i| self.categories.get(i).cloned());
                self.selected_idx = 0;
                self.refresh_data(false);
            }
            HoverAction::AddCategoryBtn => {
                self.begin_new_category(None);
            }
            HoverAction::PasteAllBtn => {
                (self.on_event)(AppEvent::PasteAllQueue);
            }
            HoverAction::ClearQueueBtn => {
                (self.on_event)(AppEvent::ClearQueue);
            }
        }
    }

    fn handle_keydown(&mut self, vk: u16) {
        if self.creating_category {
            match vk {
                x if x == VK_ESCAPE.0 => {
                    self.creating_category = false;
                    self.new_cat_input.clear();
                    self.pending_assign_clip = None;
                    self.render();
                }
                x if x == VK_RETURN.0 => {
                    let name = self.new_cat_input.trim().to_string();
                    let assign = self.pending_assign_clip.take();
                    self.creating_category = false;
                    self.new_cat_input.clear();
                    if !name.is_empty() {
                        (self.on_event)(AppEvent::AddCategory {
                            name,
                            assign_clip_id: assign,
                        });
                    } else {
                        self.render();
                    }
                }
                x if x == VK_BACK.0 => {
                    if self.new_cat_input.pop().is_some() {
                        self.render();
                    }
                }
                _ => {}
            }
            return;
        }

        let ctrl = is_down(VK_CONTROL.0);
        let shift = is_down(VK_SHIFT.0);

        match vk {
            x if x == VK_ESCAPE.0 => {
                if !self.search.is_empty() {
                    self.search.clear();
                    self.refresh_data(false);
                } else if self.active_category.is_some() {
                    self.active_category = None;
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
                    if let Some(item) = self.items.get(self.selected_idx) {
                        (self.on_event)(AppEvent::SyncPeek { id: item.id });
                    }
                }
            }
            x if x == VK_DOWN.0 => {
                if !self.items.is_empty() && self.selected_idx + 1 < self.items.len() {
                    self.selected_idx += 1;
                    self.hover_alpha = 0.25;
                    self.ensure_selected_visible();
                    self.render();
                    if let Some(item) = self.items.get(self.selected_idx) {
                        (self.on_event)(AppEvent::SyncPeek { id: item.id });
                    }
                }
            }
            x if x == VK_TAB.0 => {
                self.tab = if shift {
                    self.tab.prev()
                } else {
                    self.tab.next()
                };
                self.selected_idx = 0;
                self.refresh_data(false);
            }
            x if x == VK_RETURN.0 => {
                if ctrl && self.counts.3 > 0 {
                    (self.on_event)(AppEvent::PasteAllQueue);
                } else if let Some(item) = self.items.get(self.selected_idx) {
                    let id = item.id;
                    self.trigger_paste(id, shift);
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
            x if x == VK_SPACE.0 && ctrl => {
                if let Some(item) = self.items.get(self.selected_idx) {
                    (self.on_event)(AppEvent::OpenPeek { id: item.id });
                }
            }
            x if x == b'P' as u16 && ctrl => {
                if let Some(item) = self.items.get(self.selected_idx) {
                    (self.on_event)(AppEvent::OpenPeek { id: item.id });
                }
            }
            x if x == b'N' as u16 && ctrl => {
                (self.on_event)(AppEvent::OpenNewSnippet {
                    category: self.active_category.clone(),
                });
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
                    self.trigger_paste(id, shift);
                }
            }
            _ => {}
        }
    }

    fn handle_char(&mut self, code: u32) {
        if is_down(VK_CONTROL.0) {
            return;
        }
        if self.creating_category {
            if let Some(ch) = char::from_u32(code) {
                if !ch.is_control() && self.new_cat_input.chars().count() < 24 {
                    self.new_cat_input.push(ch);
                    self.render();
                }
            }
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

unsafe fn append_menu_item(menu: HMENU, id: usize, label: &str, checked: Option<bool>) {
    let wide: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
    let mut flags = MF_STRING;
    if let Some(c) = checked {
        flags |= if c { MF_CHECKED } else { MF_UNCHECKED };
    }
    let _ = AppendMenuW(menu, flags, id, PCWSTR(wide.as_ptr()));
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

unsafe fn cursor_client_dip(hwnd: HWND, dpi: f32) -> (f32, f32) {
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = ScreenToClient(hwnd, &mut pt);
    let scale = dpi / 96.0;
    (pt.x as f32 / scale, pt.y as f32 / scale)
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
                // Manual close ONLY: never hide when clicking outside!
                this.is_focused = (wparam.0 & 0xFFFF) != WA_INACTIVE as usize;
                if this.visible {
                    this.render();
                }
                return LRESULT(0);
            }
            WM_MOUSEACTIVATE => {
                let hit_code = (lparam.0 & 0xFFFF) as u32;
                let (x, y) = cursor_client_dip(hwnd, this.dpi);
                let wants_focus = hit_code == HTCLIENT
                    && (this.creating_category
                        || in_rect(x, y, this.search_box_rect())
                        || matches!(this.hit_test(x, y), Some(HoverAction::AddCategoryBtn)));
                return LRESULT(if wants_focus {
                    MA_ACTIVATE as isize
                } else {
                    MA_NOACTIVATE as isize
                });
            }
            WM_NCHITTEST => {
                let mut pt = POINT {
                    x: (lparam.0 & 0xFFFF) as i16 as i32,
                    y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                };
                let _ = ScreenToClient(hwnd, &mut pt);
                let scale = this.dpi / 96.0;
                let x = pt.x as f32 / scale;
                let y = pt.y as f32 / scale;
                let w = this.width_dip;
                let h = this.height_dip;

                // Corner resize zones first
                if x < RESIZE_CORNER && y < RESIZE_CORNER {
                    return LRESULT(HTTOPLEFT as isize);
                }
                if x > w - RESIZE_CORNER && y < RESIZE_CORNER {
                    return LRESULT(HTTOPRIGHT as isize);
                }
                if x < RESIZE_CORNER && y > h - RESIZE_CORNER {
                    return LRESULT(HTBOTTOMLEFT as isize);
                }
                if x > w - RESIZE_CORNER && y > h - RESIZE_CORNER {
                    return LRESULT(HTBOTTOMRIGHT as isize);
                }
                // Perimeter edge resize zones
                if x < RESIZE_EDGE {
                    return LRESULT(HTLEFT as isize);
                }
                if x > w - RESIZE_EDGE {
                    return LRESULT(HTRIGHT as isize);
                }
                if y < RESIZE_EDGE {
                    return LRESULT(HTTOP as isize);
                }
                if y > h - RESIZE_EDGE {
                    return LRESULT(HTBOTTOM as isize);
                }
                // Top drag handle bar
                if y < DRAG_BAR_H {
                    return LRESULT(HTCAPTION as isize);
                }
                return LRESULT(HTCLIENT as isize);
            }
            WM_GETMINMAXINFO => {
                let mmi = &mut *(lparam.0 as *mut MINMAXINFO);
                let scale = this.dpi / 96.0;
                mmi.ptMinTrackSize.x = (MIN_W * scale).round() as i32;
                mmi.ptMinTrackSize.y = (MIN_H * scale).round() as i32;
                mmi.ptMaxTrackSize.x = (MAX_W * scale).round() as i32;
                mmi.ptMaxTrackSize.y = (MAX_H * scale).round() as i32;
                return LRESULT(0);
            }
            WM_SIZE => {
                let w_px = (lparam.0 & 0xFFFF) as u32;
                let h_px = ((lparam.0 >> 16) & 0xFFFF) as u32;
                if w_px > 0 && h_px > 0 && this.visible {
                    let scale = this.dpi / 96.0;
                    this.width_dip = (w_px as f32 / scale).clamp(MIN_W, MAX_W);
                    this.height_dip = (h_px as f32 / scale).clamp(MIN_H, MAX_H);
                    let max_s = this.max_scroll();
                    this.scroll_y = this.scroll_y.clamp(0.0, max_s);
                    this.target_scroll_y = this.target_scroll_y.clamp(0.0, max_s);
                    this.ensure_rt(w_px, h_px);
                    this.render();
                }
                return LRESULT(0);
            }
            WM_EXITSIZEMOVE => {
                let mut wr = RECT::default();
                if GetWindowRect(hwnd, &mut wr).is_ok() {
                    this.base_x_px = wr.left;
                    this.base_y_px = wr.top;
                    this.saved_pos = Some((wr.left, wr.top));
                    (this.on_event)(AppEvent::SavePaletteGeometry {
                        x: wr.left,
                        y: wr.top,
                        w: this.width_dip,
                        h: this.height_dip,
                    });
                }
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                this.dpi = (wparam.0 & 0xFFFF) as f32;
                let suggested = &*(lparam.0 as *const RECT);
                this.base_x_px = suggested.left;
                this.base_y_px = suggested.top;
                let _ = SetWindowPos(
                    hwnd,
                    this.z_order(),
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

                if let Some(mut drag) = this.row_drag.take() {
                    let dx = x - drag.start_x;
                    let dy = y - drag.start_y;
                    if !drag.dragging && dx * dx + dy * dy >= DRAG_START_PX * DRAG_START_PX {
                        drag.dragging = true;
                    }
                    drag.cur_x = x;
                    drag.cur_y = y;
                    if drag.dragging {
                        let outside =
                            x < 0.0 || y < 0.0 || x > this.width_dip || y > this.height_dip;
                        if outside {
                            let clip_id = drag.clip_id;
                            let _ = ReleaseCapture();
                            this.render();
                            (this.on_event)(AppEvent::StartDragOut { id: clip_id });
                            return LRESULT(0);
                        }
                        drag.drop_cat = if y >= CAT_BAR_TOP && y < LIST_TOP {
                            let (pills, _) = this.category_pill_layout();
                            pills
                                .into_iter()
                                .find(|(_, _, r)| in_rect(x, y, *r))
                                .map(|(idx, _, _)| idx)
                        } else {
                            None
                        };
                        this.row_drag = Some(drag);
                        this.render();
                        return LRESULT(0);
                    }
                    this.row_drag = Some(drag);
                    return LRESULT(0);
                }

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
                }
                // Re-render smoothly so interactive specular shimmer tracks the pointer on glass.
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
                if let Some(action) = this.hit_test(x, y) {
                    if let HoverAction::Row(i) = action {
                        if let Some(item) = this.items.get(i) {
                            let lbl = item.toast_label();
                            this.row_drag = Some(RowDragState {
                                clip_id: item.id,
                                label: lbl,
                                start_x: x,
                                start_y: y,
                                cur_x: x,
                                cur_y: y,
                                dragging: false,
                                drop_cat: None,
                            });
                            SetCapture(hwnd);
                            return LRESULT(0);
                        }
                    }
                    this.handle_click(action);
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                if let Some(drag) = this.row_drag.take() {
                    let _ = ReleaseCapture();
                    if drag.dragging {
                        if let Some(opt_idx) = drag.drop_cat {
                            let category =
                                opt_idx.and_then(|ci| this.categories.get(ci).cloned());
                            (this.on_event)(AppEvent::SetCategory {
                                id: drag.clip_id,
                                category,
                            });
                        }
                        this.render();
                    } else {
                        let shift = is_down(VK_SHIFT.0);
                        this.trigger_paste(drag.clip_id, shift);
                    }
                    return LRESULT(0);
                }
                return LRESULT(0);
            }
            WM_CAPTURECHANGED => {
                if this.row_drag.take().is_some() {
                    this.render();
                }
                return LRESULT(0);
            }
            WM_MBUTTONUP => {
                let (x, y) = mouse_dip(lparam, this.dpi);
                if let Some(HoverAction::Row(i)) = this.hit_test(x, y) {
                    if let Some(item) = this.items.get(i) {
                        (this.on_event)(AppEvent::OpenPeek { id: item.id });
                    }
                }
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let (x, y) = mouse_dip(lparam, this.dpi);
                match this.hit_test(x, y) {
                    Some(
                        HoverAction::Row(i)
                        | HoverAction::TagBtn(i)
                        | HoverAction::QueueBtn(i)
                        | HoverAction::PinBtn(i)
                        | HoverAction::DeleteBtn(i),
                    ) => {
                        this.show_row_context_menu(i);
                    }
                    Some(HoverAction::CategoryPill(ci)) => {
                        this.show_category_context_menu(ci);
                    }
                    None if y >= LIST_TOP && y < this.list_bottom() => {
                        this.show_empty_context_menu();
                    }
                    _ => {}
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
                this.noise_brush = None;
                this.rt = None;
                this.thumbs.clear();
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
