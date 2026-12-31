use crate::model::{
    compact_whitespace, format_bytes, format_relative_time, now_unix_secs, AppEvent, ClipItem,
    ClipKind, Tab,
};
use crate::theme::{rgba, with_alpha, Theme};
use crate::ui::d2d::{
    apply_acrylic_glass, draw_bitmap_fit_rounded, draw_bitmap_rounded, draw_keycap, draw_line,
    draw_text, fill_circle, fill_round_rect, icon_check, icon_code, icon_folder, icon_image,
    icon_link, icon_pin, icon_plus, icon_search, icon_snip, icon_text, icon_trash,
    load_png_bitmap, rect, rrect, stroke_round_rect, stroke_specular_round_rect, D2dContext,
    ThumbCache, MAX_THUMB_CACHE,
};
use std::path::PathBuf;
use std::rc::Rc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1HwndRenderTarget, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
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
    RegisterClassW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    CREATESTRUCTW, GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW, SWP_SHOWWINDOW, SW_HIDE, WA_INACTIVE,
    WM_ACTIVATE, WM_CHAR, WM_CREATE, WM_DESTROY, WM_DPICHANGED, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

const PALETTE_CLASS: &str = "MultiCopyPaletteWindow";
const TIMER_ANIM: usize = 42;

const WIN_W: f32 = 740.0;
const WIN_H: f32 = 490.0;
const HEADER_H: f32 = 52.0;
const FOOTER_H: f32 = 42.0;
const SPLIT_X: f32 = 316.0;
const LIST_TOP: f32 = HEADER_H;
const LIST_BOTTOM: f32 = WIN_H - FOOTER_H;
const LIST_PAD_X: f32 = 8.0;
const LIST_PAD_Y: f32 = 8.0;
const ROW_H: f32 = 44.0;
const ROW_GAP: f32 = 2.0;

// Right pane geometry
const RIGHT_PAD: f32 = 16.0;
const PREVIEW_L: f32 = SPLIT_X + RIGHT_PAD;
const PREVIEW_R: f32 = WIN_W - RIGHT_PAD;
const PREVIEW_T: f32 = HEADER_H + 14.0;
const PREVIEW_B: f32 = HEADER_H + 210.0;
const ACTION_ROW_Y: f32 = PREVIEW_B + 12.0;
const ACTION_ROW_H: f32 = 28.0;
const DETAILS_TOP: f32 = ACTION_ROW_Y + ACTION_ROW_H + 12.0;

// Header segmented tab bar geometry (right side)
const TAB_BAR_W: f32 = 232.0;
const TAB_BAR_H: f32 = 28.0;
const TAB_BAR_R: f32 = WIN_W - 48.0;
const TAB_BAR_L: f32 = TAB_BAR_R - TAB_BAR_W;
const TAB_BAR_T: f32 = (HEADER_H - TAB_BAR_H) * 0.5;
const SNIP_BTN_L: f32 = WIN_W - 40.0;
const SNIP_BTN_R: f32 = WIN_W - 12.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoverAction {
    Row(usize),
    Tab(Tab),
    SnipBtn,
    InspectorQueue,
    InspectorPin,
    InspectorDelete,
    PasteAllBtn,
    ClearQueueBtn,
}

pub struct PaletteWindow {
    hwnd: HWND,
    d2d: Rc<D2dContext>,
    rt: Option<ID2D1HwndRenderTarget>,
    thumbs: ThumbCache,
    preview_cache: Option<(i64, ID2D1Bitmap)>,
    thumbs_dir: PathBuf,
    blobs_dir: PathBuf,
    theme: Theme,
    dpi: f32,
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
    visual_tab_x: f32,
    anim_running: bool,
    paused: bool,
    on_event: Box<dyn FnMut(AppEvent)>,
    on_query: Box<dyn FnMut(Tab, &str) -> (Vec<ClipItem>, (usize, usize, usize, usize))>,
}

impl PaletteWindow {
    pub fn new(
        d2d: Rc<D2dContext>,
        thumbs_dir: PathBuf,
        blobs_dir: PathBuf,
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
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let mut win = Box::new(Self {
                hwnd: HWND::default(),
                d2d,
                rt: None,
                thumbs: ThumbCache::new(MAX_THUMB_CACHE),
                preview_cache: None,
                thumbs_dir,
                blobs_dir,
                theme,
                dpi: 96.0,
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
                visual_tab_x: 0.0,
                anim_running: false,
                paused: false,
                on_event,
                on_query,
            });

            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                PCWSTR(class_w.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                WIN_W as i32,
                WIN_H as i32,
                None,
                None,
                hinst,
                Some(win.as_mut() as *mut PaletteWindow as *const _),
            )
            .map_err(|e| format!("CreateWindowExW palette: {e}"))?;

            win.hwnd = hwnd;
            apply_acrylic_glass(hwnd, theme.is_dark);
            win.dpi = GetDpiForWindow(hwnd).max(96) as f32;
            Ok(win)
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_visible(&self) -> bool {
        self.visible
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

    fn tab_index(tab: Tab) -> usize {
        match tab {
            Tab::All => 0,
            Tab::Saved => 1,
            Tab::Images => 2,
            Tab::Queue => 3,
        }
    }

    fn target_sel_y(&self) -> f32 {
        self.selected_idx as f32 * (ROW_H + ROW_GAP)
    }

    fn target_tab_x(&self) -> f32 {
        Self::tab_index(self.tab) as f32 * (TAB_BAR_W / 4.0)
    }

    pub fn refresh_data(&mut self, preserve_scroll: bool) {
        let (items, counts) = (self.on_query)(self.tab, &self.search);
        self.items = items;
        self.counts = counts;
        if self.items.is_empty() {
            self.selected_idx = 0;
            self.preview_cache = None;
        } else {
            self.selected_idx = self.selected_idx.min(self.items.len() - 1);
            let active_id = self.items[self.selected_idx].id;
            if let Some((cached_id, _)) = &self.preview_cache {
                if *cached_id != active_id {
                    self.preview_cache = None;
                }
            }
        }
        if !preserve_scroll {
            self.scroll_y = 0.0;
            self.target_scroll_y = 0.0;
            self.visual_sel_y = self.target_sel_y();
        } else {
            let max_s = self.max_scroll();
            self.target_scroll_y = self.target_scroll_y.clamp(0.0, max_s);
            self.scroll_y = self.scroll_y.clamp(0.0, max_s);
            self.visual_sel_y = self.target_sel_y();
        }
        if self.visible {
            self.render();
        }
    }

    pub fn show_near_cursor(&mut self) {
        self.visual_tab_x = self.target_tab_x();
        self.refresh_data(false);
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
            let h_px = (WIN_H * scale).round() as i32;
            let pad_px = (14.0 * scale).round() as i32;

            // Center horizontally on active monitor for Raycast-style commanding balance.
            let work_w = work.right - work.left;
            let work_h = work.bottom - work.top;
            let mut x = work.left + (work_w - w_px) / 2;
            let mut y = work.top + (work_h - h_px) / 3;
            x = x.clamp(work.left + pad_px, (work.right - w_px - pad_px).max(work.left + pad_px));
            y = y.clamp(work.top + pad_px, (work.bottom - h_px - pad_px).max(work.top + pad_px));

            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                y,
                w_px,
                h_px,
                SWP_SHOWWINDOW,
            );
            self.ensure_rt(w_px as u32, h_px as u32);
            let _ = SetForegroundWindow(self.hwnd);
        }
        self.visible = true;
        self.hover = None;
        self.render();
    }

    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        self.stop_anim();
        self.rt = None;
        self.thumbs.clear();
        self.preview_cache = None;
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

    fn content_height(&self) -> f32 {
        if self.items.is_empty() {
            return 0.0;
        }
        self.items.len() as f32 * ROW_H + self.items.len().saturating_sub(1) as f32 * ROW_GAP
    }

    fn max_scroll(&self) -> f32 {
        let view_h = LIST_BOTTOM - LIST_TOP - LIST_PAD_Y * 2.0;
        (self.content_height() - view_h).max(0.0)
    }

    fn ensure_selected_visible(&mut self) {
        if self.items.is_empty() {
            return;
        }
        let y_top = self.selected_idx as f32 * (ROW_H + ROW_GAP);
        let y_bot = y_top + ROW_H;
        let view_h = LIST_BOTTOM - LIST_TOP - LIST_PAD_Y * 2.0;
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
        let mut active = false;

        let d_scroll = self.target_scroll_y - self.scroll_y;
        if d_scroll.abs() < 0.3 {
            self.scroll_y = self.target_scroll_y;
        } else {
            self.scroll_y += d_scroll * 0.28;
            active = true;
        }

        let target_sel = self.target_sel_y();
        let d_sel = target_sel - self.visual_sel_y;
        if d_sel.abs() < 0.3 {
            self.visual_sel_y = target_sel;
        } else {
            self.visual_sel_y += d_sel * 0.36;
            active = true;
        }

        let target_tab = self.target_tab_x();
        let d_tab = target_tab - self.visual_tab_x;
        if d_tab.abs() < 0.3 {
            self.visual_tab_x = target_tab;
        } else {
            self.visual_tab_x += d_tab * 0.34;
            active = true;
        }

        if !active {
            self.stop_anim();
        }
        self.render();
    }

    fn inspector_btn_rects() -> (D2D_RECT_F, D2D_RECT_F, D2D_RECT_F) {
        let q_r = rect(PREVIEW_L, ACTION_ROW_Y, PREVIEW_L + 96.0, ACTION_ROW_Y + ACTION_ROW_H);
        let p_r = rect(q_r.right + 8.0, ACTION_ROW_Y, q_r.right + 98.0, ACTION_ROW_Y + ACTION_ROW_H);
        let d_r = rect(PREVIEW_R - 32.0, ACTION_ROW_Y, PREVIEW_R, ACTION_ROW_Y + ACTION_ROW_H);
        (q_r, p_r, d_r)
    }

    fn footer_btn_rects() -> (D2D_RECT_F, D2D_RECT_F) {
        let clear_r = rect(WIN_W - 62.0, LIST_BOTTOM + 8.0, WIN_W - 14.0, WIN_H - 8.0);
        let paste_r = rect(WIN_W - 168.0, LIST_BOTTOM + 8.0, WIN_W - 68.0, WIN_H - 8.0);
        (paste_r, clear_r)
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<HoverAction> {
        // Header snip button
        let snip_r = rect(SNIP_BTN_L, TAB_BAR_T, SNIP_BTN_R, TAB_BAR_T + TAB_BAR_H);
        if in_rect(x, y, snip_r) {
            return Some(HoverAction::SnipBtn);
        }

        // Header segmented tabs
        if y >= TAB_BAR_T && y <= TAB_BAR_T + TAB_BAR_H && x >= TAB_BAR_L && x <= TAB_BAR_R {
            let tab_w = TAB_BAR_W / 4.0;
            let idx = ((x - TAB_BAR_L) / tab_w).floor().clamp(0.0, 3.0) as usize;
            return Some(HoverAction::Tab(Tab::ALL[idx]));
        }

        // Footer queue buttons
        if self.counts.3 > 0 && y >= LIST_BOTTOM {
            let (paste_r, clear_r) = Self::footer_btn_rects();
            if in_rect(x, y, clear_r) {
                return Some(HoverAction::ClearQueueBtn);
            }
            if in_rect(x, y, paste_r) {
                return Some(HoverAction::PasteAllBtn);
            }
        }

        // Right pane inspector action buttons
        if !self.items.is_empty() && x > SPLIT_X && y >= ACTION_ROW_Y && y <= ACTION_ROW_Y + ACTION_ROW_H {
            let (q_r, p_r, d_r) = Self::inspector_btn_rects();
            if in_rect(x, y, q_r) {
                return Some(HoverAction::InspectorQueue);
            }
            if in_rect(x, y, p_r) {
                return Some(HoverAction::InspectorPin);
            }
            if in_rect(x, y, d_r) {
                return Some(HoverAction::InspectorDelete);
            }
        }

        // Left pane list rows
        if x < SPLIT_X && y >= LIST_TOP && y < LIST_BOTTOM {
            let rel_y = y - (LIST_TOP + LIST_PAD_Y) + self.scroll_y;
            if rel_y >= 0.0 {
                let stride = ROW_H + ROW_GAP;
                let idx = (rel_y / stride).floor() as usize;
                let inside = rel_y - idx as f32 * stride;
                if idx < self.items.len() && inside <= ROW_H {
                    return Some(HoverAction::Row(idx));
                }
            }
        }

        None
    }

    fn get_or_load_preview_bitmap(&mut self, rt: &ID2D1HwndRenderTarget, item: &ClipItem) -> Option<ID2D1Bitmap> {
        if let Some((cid, bm)) = &self.preview_cache {
            if *cid == item.id {
                return Some(bm.clone());
            }
        }
        let rel = item.blob_rel_path.as_deref()?;
        let bm = load_png_bitmap(rt, &self.blobs_dir.join(rel))?;
        self.preview_cache = Some((item.id, bm.clone()));
        Some(bm)
    }

    fn render(&mut self) {
        let Some(rt) = self.rt.clone() else {
            return;
        };
        let t = self.theme;
        let now = now_unix_secs();
        let active_item = self.items.get(self.selected_idx).cloned();
        let preview_bm = active_item
            .as_ref()
            .filter(|it| it.kind == ClipKind::Image)
            .and_then(|it| self.get_or_load_preview_bitmap(&rt, it));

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

            // Outer Fluent 2 Acrylic glass surface + top-lit specular border
            let outer = rrect(0.5, 0.5, WIN_W - 0.5, WIN_H - 0.5, 11.0);
            fill_round_rect(&base, outer, t.surface_tint);
            stroke_specular_round_rect(
                &base,
                outer,
                t.specular_outer_top,
                t.specular_outer_bot,
                1.0,
            );

            // ---- Unified Command Header ----
            icon_search(&base, stroke, 24.0, HEADER_H * 0.5, t.text_muted);

            let input_l = 42.0;
            let input_r = TAB_BAR_L - 14.0;
            if self.search.is_empty() {
                let ph = if self.paused {
                    "Capture paused  ·  Search clips..."
                } else {
                    "Search clips, OCR text, apps..."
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
                draw_line(&base, cx, 16.0, cx, HEADER_H - 16.0, t.accent, 1.6);
            }

            // Segmented tab pill with smooth gliding indicator
            let tab_bar = rrect(TAB_BAR_L, TAB_BAR_T, TAB_BAR_R, TAB_BAR_T + TAB_BAR_H, 7.0);
            fill_round_rect(&base, tab_bar, t.tab_bg);
            stroke_round_rect(&base, tab_bar, t.border_hairline, 0.75);

            let tab_w = TAB_BAR_W / 4.0;
            let pill_l = TAB_BAR_L + self.visual_tab_x + 2.0;
            let pill_rr = rrect(
                pill_l,
                TAB_BAR_T + 2.0,
                pill_l + tab_w - 4.0,
                TAB_BAR_T + TAB_BAR_H - 2.0,
                5.5,
            );
            fill_round_rect(&base, pill_rr, t.tab_active_bg);
            stroke_specular_round_rect(
                &base,
                pill_rr,
                t.specular_ctrl_top,
                t.specular_ctrl_bot,
                0.75,
            );

            for (i, tab) in Tab::ALL.iter().enumerate() {
                let l = TAB_BAR_L + i as f32 * tab_w;
                let r = l + tab_w;
                let active = *tab == self.tab;
                let hovered = self.hover == Some(HoverAction::Tab(*tab));
                let lbl = if *tab == Tab::Queue && self.counts.3 > 0 {
                    format!("Q·{}", self.counts.3)
                } else {
                    tab.label().to_string()
                };
                let fg = if active {
                    t.text_primary
                } else if hovered {
                    t.text_secondary
                } else {
                    t.text_muted
                };
                draw_text(
                    &base,
                    &lbl,
                    &self.d2d.fmt_small_center,
                    rect(l, TAB_BAR_T, r, TAB_BAR_T + TAB_BAR_H),
                    fg,
                );
            }

            // Quick Snip viewfinder button
            let snip_rr = rrect(SNIP_BTN_L, TAB_BAR_T, SNIP_BTN_R, TAB_BAR_T + TAB_BAR_H, 7.0);
            let snip_hov = self.hover == Some(HoverAction::SnipBtn);
            fill_round_rect(
                &base,
                snip_rr,
                if snip_hov { t.accent_soft } else { t.badge_bg },
            );
            stroke_specular_round_rect(
                &base,
                snip_rr,
                t.specular_ctrl_top,
                t.specular_ctrl_bot,
                0.75,
            );
            icon_snip(
                &base,
                stroke,
                (SNIP_BTN_L + SNIP_BTN_R) * 0.5,
                HEADER_H * 0.5,
                if snip_hov { t.accent_fg } else { t.text_secondary },
            );

            // Structural hairline dividers (Raycast two-pane grid)
            draw_line(&base, 0.0, HEADER_H, WIN_W, HEADER_H, t.divider_subtle, 1.0);
            draw_line(&base, SPLIT_X, HEADER_H, SPLIT_X, LIST_BOTTOM, t.divider_subtle, 1.0);
            draw_line(&base, 0.0, LIST_BOTTOM, WIN_W, LIST_BOTTOM, t.divider_subtle, 1.0);

            // ---- Left Pane: Borderless List + Gliding Selection Pill ----
            rt.PushAxisAlignedClip(
                &rect(0.0, LIST_TOP, SPLIT_X, LIST_BOTTOM),
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );

            if self.items.is_empty() {
                let empty_msg = match self.tab {
                    Tab::All => "No clips yet\nPress Ctrl+C anywhere to start",
                    Tab::Saved => "No saved clips yet\nPress Ctrl+S to pin important finds",
                    Tab::Images => "No images captured yet\nPress Alt+Shift+S to snip anything",
                    Tab::Queue => "Queue is empty\nPress Ctrl+Shift+C to collect items",
                };
                draw_text(
                    &base,
                    empty_msg,
                    &self.d2d.fmt_small_center,
                    rect(20.0, LIST_TOP + 120.0, SPLIT_X - 20.0, LIST_TOP + 210.0),
                    t.text_muted,
                );
            } else {
                // Smoothly gliding active selection pill underneath row text
                let sel_y = LIST_TOP + LIST_PAD_Y + self.visual_sel_y - self.scroll_y;
                if sel_y + ROW_H >= LIST_TOP && sel_y <= LIST_BOTTOM {
                    let sel_rr = rrect(
                        LIST_PAD_X,
                        sel_y,
                        SPLIT_X - LIST_PAD_X,
                        sel_y + ROW_H,
                        7.5,
                    );
                    fill_round_rect(&base, sel_rr, t.row_selected);
                    stroke_specular_round_rect(
                        &base,
                        sel_rr,
                        t.specular_ctrl_top,
                        t.specular_ctrl_bot,
                        0.85,
                    );
                    // Crisp 2.5px left accent bar for instant visual anchoring
                    fill_round_rect(
                        &base,
                        rrect(
                            LIST_PAD_X + 3.0,
                            sel_y + 11.0,
                            LIST_PAD_X + 5.5,
                            sel_y + ROW_H - 11.0,
                            1.5,
                        ),
                        t.accent,
                    );
                }

                let mut ry = LIST_TOP + LIST_PAD_Y - self.scroll_y;
                for (i, item) in self.items.iter().enumerate() {
                    if ry + ROW_H < LIST_TOP - 4.0 {
                        ry += ROW_H + ROW_GAP;
                        continue;
                    }
                    if ry > LIST_BOTTOM + 4.0 {
                        break;
                    }

                    let is_sel = i == self.selected_idx;
                    let is_hov = self.hover == Some(HoverAction::Row(i));
                    if is_hov && !is_sel {
                        fill_round_rect(
                            &base,
                            rrect(LIST_PAD_X, ry, SPLIT_X - LIST_PAD_X, ry + ROW_H, 7.5),
                            t.row_hover,
                        );
                    }

                    // Left 24x24 semantic icon / rounded thumbnail / color swatch / queue number
                    let ic_l = LIST_PAD_X + 12.0;
                    let ic_t = ry + (ROW_H - 24.0) * 0.5;
                    let ic_rr = rrect(ic_l, ic_t, ic_l + 24.0, ic_t + 24.0, 5.5);
                    let ic_cx = ic_l + 12.0;
                    let ic_cy = ic_t + 12.0;

                    if let Some(qpos) = item.queue_pos {
                        fill_round_rect(&base, ic_rr, t.accent);
                        draw_text(
                            &base,
                            &qpos.to_string(),
                            &self.d2d.fmt_badge,
                            ic_rr.rect,
                            t.accent_text,
                        );
                    } else if let Some((r, g, b, a)) = item.parse_hex_color() {
                        fill_round_rect(&base, ic_rr, rgba(r, g, b, a as f32 / 255.0));
                        stroke_round_rect(&base, ic_rr, t.border_strong, 1.0);
                    } else if item.kind == ClipKind::Image {
                        let loaded = item
                            .thumb_rel_path
                            .as_deref()
                            .and_then(|rel| self.thumbs.get_or_load(&rt, &self.thumbs_dir, rel));
                        if let Some(bm) = loaded {
                            draw_bitmap_rounded(
                                &self.d2d.factory,
                                &base,
                                &bm,
                                ic_rr.rect,
                                5.0,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            );
                            stroke_round_rect(&base, ic_rr, t.border_hairline, 0.75);
                        } else {
                            fill_round_rect(&base, ic_rr, t.badge_bg);
                            icon_image(&base, ic_cx, ic_cy, t.text_secondary);
                        }
                    } else {
                        fill_round_rect(&base, ic_rr, t.badge_bg);
                        let ic_col = if is_sel { t.text_primary } else { t.text_secondary };
                        if item.kind == ClipKind::Files {
                            icon_folder(&base, stroke, ic_cx, ic_cy, ic_col);
                        } else if item.is_url() {
                            icon_link(&base, stroke, ic_cx, ic_cy, t.accent_fg);
                        } else if item.is_code_like() {
                            icon_code(&base, stroke, ic_cx, ic_cy, ic_col);
                        } else {
                            icon_text(&base, stroke, ic_cx, ic_cy, ic_col);
                        }
                    }

                    // Primary title (single crisp line)
                    let title = compact_whitespace(&item.display_preview(), 48);
                    let title_l = ic_l + 33.0;
                    let right_zone_w = if item.pinned { 48.0 } else { 36.0 };
                    draw_text(
                        &base,
                        &title,
                        &self.d2d.fmt_row_title,
                        rect(title_l, ry, SPLIT_X - LIST_PAD_X - right_zone_w, ry + ROW_H),
                        if is_sel { t.text_primary } else { t.text_secondary },
                    );

                    // Subtle gold dot if saved to Vault
                    if item.pinned {
                        fill_circle(&base, SPLIT_X - LIST_PAD_X - 38.0, ry + ROW_H * 0.5, 2.5, t.pin_color);
                    }

                    // Right-aligned shortcut digit (1..9) or relative time
                    let r_text = if i < 9 && self.search.is_empty() && !is_sel {
                        (i + 1).to_string()
                    } else {
                        format_relative_time(item.updated_at, now)
                    };
                    draw_text(
                        &base,
                        &r_text,
                        &self.d2d.fmt_mono_small,
                        rect(SPLIT_X - LIST_PAD_X - 32.0, ry, SPLIT_X - LIST_PAD_X - 6.0, ry + ROW_H),
                        t.text_muted,
                    );

                    ry += ROW_H + ROW_GAP;
                }
            }

            rt.PopAxisAlignedClip();

            // Subtle floating scrollbar thumb on left pane when overflowing
            let max_s = self.max_scroll();
            if max_s > 1.0 {
                let view_h = LIST_BOTTOM - LIST_TOP - LIST_PAD_Y * 2.0;
                let total_h = self.content_height();
                let track_h = LIST_BOTTOM - LIST_TOP - 16.0;
                let thumb_h = ((view_h / total_h) * track_h).clamp(24.0, track_h);
                let ratio = (self.scroll_y / max_s).clamp(0.0, 1.0);
                let thumb_y = LIST_TOP + 8.0 + ratio * (track_h - thumb_h);
                fill_round_rect(
                    &base,
                    rrect(SPLIT_X - 5.5, thumb_y, SPLIT_X - 2.5, thumb_y + thumb_h, 1.5),
                    with_alpha(t.text_muted, 0.42),
                );
            }

            // ---- Right Pane: Live Preview Well + Action Strip + Metadata Inspector ----
            rt.PushAxisAlignedClip(
                &rect(SPLIT_X + 1.0, LIST_TOP, WIN_W, LIST_BOTTOM),
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
            if let Some(item) = &active_item {
                let well = rrect(PREVIEW_L, PREVIEW_T, PREVIEW_R, PREVIEW_B, 9.0);
                fill_round_rect(&base, well, t.pane_recessed);
                stroke_round_rect(&base, well, t.border_hairline, 0.85);

                if let Some((r, g, b, a)) = item.parse_hex_color() {
                    let swatch_rr = rrect(
                        PREVIEW_L + 16.0,
                        PREVIEW_T + 14.0,
                        PREVIEW_R - 16.0,
                        PREVIEW_T + 104.0,
                        8.0,
                    );
                    fill_round_rect(&base, swatch_rr, rgba(r, g, b, a as f32 / 255.0));
                    stroke_specular_round_rect(
                        &base,
                        swatch_rr,
                        rgba(255, 255, 255, 0.30),
                        rgba(0, 0, 0, 0.18),
                        1.0,
                    );
                    let hex_upper = item.text_content.as_deref().unwrap_or("").trim().to_uppercase();
                    draw_text(
                        &base,
                        &hex_upper,
                        &self.d2d.fmt_title,
                        rect(PREVIEW_L + 16.0, PREVIEW_T + 114.0, PREVIEW_R - 16.0, PREVIEW_T + 140.0),
                        t.text_primary,
                    );
                    let rgb_str = format!("rgb({r}, {g}, {b})  ·  alpha {:.0}%", (a as f32 / 255.0) * 100.0);
                    draw_text(
                        &base,
                        &rgb_str,
                        &self.d2d.fmt_mono,
                        rect(PREVIEW_L + 16.0, PREVIEW_T + 142.0, PREVIEW_R - 16.0, PREVIEW_T + 166.0),
                        t.text_secondary,
                    );
                } else if item.kind == ClipKind::Image {
                    let ocr_opt = item
                        .ocr_text
                        .as_deref()
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty());
                    let img_bottom = if ocr_opt.is_some() {
                        PREVIEW_B - 46.0
                    } else {
                        PREVIEW_B - 12.0
                    };
                    if let Some(bm) = &preview_bm {
                        draw_bitmap_fit_rounded(
                            &self.d2d.factory,
                            &base,
                            bm,
                            rect(PREVIEW_L + 12.0, PREVIEW_T + 12.0, PREVIEW_R - 12.0, img_bottom),
                            6.0,
                        );
                    }
                    if let Some(ocr) = ocr_opt {
                        draw_line(
                            &base,
                            PREVIEW_L + 10.0,
                            img_bottom + 6.0,
                            PREVIEW_R - 10.0,
                            img_bottom + 6.0,
                            t.divider_subtle,
                            1.0,
                        );
                        let line = format!("OCR  ·  {}", compact_whitespace(ocr, 96));
                        draw_text(
                            &base,
                            &line,
                            &self.d2d.fmt_small,
                            rect(PREVIEW_L + 12.0, img_bottom + 8.0, PREVIEW_R - 12.0, PREVIEW_B - 6.0),
                            t.text_secondary,
                        );
                    }
                } else if item.kind == ClipKind::Files {
                    let mut fy = PREVIEW_T + 14.0;
                    for path_str in item.files.iter().take(6) {
                        let p = std::path::Path::new(path_str);
                        let name = p
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or(path_str);
                        icon_folder(&base, stroke, PREVIEW_L + 22.0, fy + 10.0, t.accent_fg);
                        draw_text(
                            &base,
                            name,
                            &self.d2d.fmt_row_title,
                            rect(PREVIEW_L + 36.0, fy, PREVIEW_R - 14.0, fy + 20.0),
                            t.text_primary,
                        );
                        fy += 26.0;
                    }
                    if item.files.len() > 6 {
                        draw_text(
                            &base,
                            &format!("+{} more files", item.files.len() - 6),
                            &self.d2d.fmt_small,
                            rect(PREVIEW_L + 36.0, fy, PREVIEW_R - 14.0, fy + 18.0),
                            t.text_muted,
                        );
                    }
                } else {
                    let body = item.text_content.as_deref().unwrap_or("");
                    let use_mono = item.is_code_like() || item.is_url();
                    draw_text(
                        &base,
                        body,
                        if use_mono { &self.d2d.fmt_mono } else { &self.d2d.fmt_body },
                        rect(PREVIEW_L + 14.0, PREVIEW_T + 12.0, PREVIEW_R - 14.0, PREVIEW_B - 12.0),
                        if item.is_url() { t.accent_fg } else { t.text_primary },
                    );
                }

                // Spacious inspector action pills
                let (q_r, p_r, d_r) = Self::inspector_btn_rects();
                let q_active = item.queue_pos.is_some();
                let q_hov = self.hover == Some(HoverAction::InspectorQueue);
                let q_rr = rrect(q_r.left, q_r.top, q_r.right, q_r.bottom, 6.5);
                fill_round_rect(
                    &base,
                    q_rr,
                    if q_active {
                        t.accent_soft
                    } else if q_hov {
                        t.row_selected
                    } else {
                        t.badge_bg
                    },
                );
                stroke_specular_round_rect(&base, q_rr, t.specular_ctrl_top, t.specular_ctrl_bot, 0.75);
                if q_active {
                    icon_check(&base, stroke, q_r.left + 15.0, (q_r.top + q_r.bottom) * 0.5, t.accent_fg);
                } else {
                    icon_plus(&base, stroke, q_r.left + 15.0, (q_r.top + q_r.bottom) * 0.5, t.text_secondary);
                }
                let q_lbl = if let Some(pos) = item.queue_pos {
                    format!("Queued #{pos}")
                } else {
                    "Queue".to_string()
                };
                draw_text(
                    &base,
                    &q_lbl,
                    &self.d2d.fmt_small_center,
                    rect(q_r.left + 22.0, q_r.top, q_r.right - 6.0, q_r.bottom),
                    if q_active { t.accent_fg } else { t.text_primary },
                );

                let p_hov = self.hover == Some(HoverAction::InspectorPin);
                let p_rr = rrect(p_r.left, p_r.top, p_r.right, p_r.bottom, 6.5);
                fill_round_rect(
                    &base,
                    p_rr,
                    if item.pinned {
                        with_alpha(t.pin_color, 0.16)
                    } else if p_hov {
                        t.row_selected
                    } else {
                        t.badge_bg
                    },
                );
                stroke_specular_round_rect(&base, p_rr, t.specular_ctrl_top, t.specular_ctrl_bot, 0.75);
                icon_pin(
                    &base,
                    stroke,
                    p_r.left + 15.0,
                    (p_r.top + p_r.bottom) * 0.5,
                    if item.pinned { t.pin_color } else { t.text_secondary },
                    item.pinned,
                );
                draw_text(
                    &base,
                    if item.pinned { "Saved" } else { "Save" },
                    &self.d2d.fmt_small_center,
                    rect(p_r.left + 22.0, p_r.top, p_r.right - 6.0, p_r.bottom),
                    if item.pinned { t.pin_color } else { t.text_primary },
                );

                let d_hov = self.hover == Some(HoverAction::InspectorDelete);
                let d_rr = rrect(d_r.left, d_r.top, d_r.right, d_r.bottom, 6.5);
                fill_round_rect(
                    &base,
                    d_rr,
                    if d_hov {
                        with_alpha(t.danger_color, 0.18)
                    } else {
                        t.badge_bg
                    },
                );
                stroke_specular_round_rect(&base, d_rr, t.specular_ctrl_top, t.specular_ctrl_bot, 0.75);
                icon_trash(
                    &base,
                    stroke,
                    (d_r.left + d_r.right) * 0.5,
                    (d_r.top + d_r.bottom) * 0.5,
                    if d_hov { t.danger_color } else { t.text_muted },
                );

                // Structured 2-column Metadata Inspector
                draw_text(
                    &base,
                    "DETAILS",
                    &self.d2d.fmt_section,
                    rect(PREVIEW_L + 2.0, DETAILS_TOP, PREVIEW_R, DETAILS_TOP + 16.0),
                    t.text_muted,
                );

                let source = item.source_app.as_deref().unwrap_or("System");
                let type_lbl = item.type_label();
                let metrics_lbl = match item.kind {
                    ClipKind::Text => {
                        let (w, c) = item.word_and_char_stats();
                        format!("{c} chars · {w} words")
                    }
                    ClipKind::Image => format!("{} · PNG", format_bytes(item.byte_size)),
                    ClipKind::Files => format!("{} item{}", item.files.len(), if item.files.len() == 1 { "" } else { "s" }),
                };
                let time_lbl = format!("{} ago", format_relative_time(item.updated_at, now));
                let meta_rows = [
                    ("Source", source.to_string()),
                    ("Type", type_lbl),
                    ("Size", metrics_lbl),
                    ("Copied", time_lbl),
                ];

                let mut my = DETAILS_TOP + 18.0;
                for (idx, (k, v)) in meta_rows.iter().enumerate() {
                    if idx > 0 {
                        draw_line(&base, PREVIEW_L + 2.0, my, PREVIEW_R - 2.0, my, t.divider_subtle, 0.75);
                    }
                    draw_text(
                        &base,
                        k,
                        &self.d2d.fmt_small,
                        rect(PREVIEW_L + 2.0, my, PREVIEW_L + 100.0, my + 24.0),
                        t.text_muted,
                    );
                    draw_text(
                        &base,
                        v,
                        &self.d2d.fmt_meta_val,
                        rect(PREVIEW_L + 100.0, my, PREVIEW_R - 2.0, my + 24.0),
                        t.text_primary,
                    );
                    my += 24.0;
                }
            } else {
                draw_text(
                    &base,
                    "Select a clip to preview",
                    &self.d2d.fmt_small_center,
                    rect(PREVIEW_L, PREVIEW_T, PREVIEW_R, LIST_BOTTOM),
                    t.text_muted,
                );
            }
            rt.PopAxisAlignedClip();

            // ---- Bottom Action Bar with Tactile Keycaps ----
            let f_cy = LIST_BOTTOM + FOOTER_H * 0.5;
            let mut kx = 14.0;
            let hints = [
                ("Enter", "Paste"),
                ("Shift", "Plain"),
                ("Space", "Queue"),
                ("^S", "Save"),
            ];
            for (key, desc) in hints {
                kx += draw_keycap(&self.d2d, &base, kx, f_cy, key, &t) + 5.0;
                let dw = self.d2d.measure_text_width(desc, &self.d2d.fmt_small);
                draw_text(
                    &base,
                    desc,
                    &self.d2d.fmt_small,
                    rect(kx, LIST_BOTTOM, kx + dw + 2.0, WIN_H),
                    t.text_secondary,
                );
                kx += dw + 14.0;
            }

            if self.counts.3 > 0 {
                let (paste_r, clear_r) = Self::footer_btn_rects();
                let paste_hov = self.hover == Some(HoverAction::PasteAllBtn);
                let paste_rr = rrect(paste_r.left, paste_r.top, paste_r.right, paste_r.bottom, 6.5);
                fill_round_rect(
                    &base,
                    paste_rr,
                    if paste_hov {
                        t.accent
                    } else {
                        with_alpha(t.accent, 0.88)
                    },
                );
                stroke_specular_round_rect(
                    &base,
                    paste_rr,
                    rgba(255, 255, 255, 0.34),
                    rgba(0, 0, 0, 0.14),
                    0.8,
                );
                draw_text(
                    &base,
                    &format!("Paste All ({})", self.counts.3),
                    &self.d2d.fmt_badge,
                    paste_r,
                    t.accent_text,
                );

                let clear_hov = self.hover == Some(HoverAction::ClearQueueBtn);
                let clear_rr = rrect(clear_r.left, clear_r.top, clear_r.right, clear_r.bottom, 6.5);
                if clear_hov {
                    fill_round_rect(&base, clear_rr, with_alpha(t.danger_color, 0.16));
                }
                draw_text(
                    &base,
                    "Clear",
                    &self.d2d.fmt_small_center,
                    clear_r,
                    if clear_hov { t.danger_color } else { t.text_secondary },
                );
            } else {
                let info = format!("{} saved  ·  {} total", self.counts.1, self.counts.0);
                draw_text(
                    &base,
                    &info,
                    &self.d2d.fmt_meta_val,
                    rect(WIN_W - 220.0, LIST_BOTTOM, WIN_W - 14.0, WIN_H),
                    t.text_muted,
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
                    self.hide();
                    (self.on_event)(AppEvent::PasteClip {
                        id,
                        plain_text: shift,
                    });
                }
            }
            HoverAction::InspectorQueue => {
                if let Some(item) = self.items.get(self.selected_idx) {
                    (self.on_event)(AppEvent::ToggleQueue { id: item.id });
                }
            }
            HoverAction::InspectorPin => {
                if let Some(item) = self.items.get(self.selected_idx) {
                    (self.on_event)(AppEvent::TogglePin { id: item.id });
                }
            }
            HoverAction::InspectorDelete => {
                if let Some(item) = self.items.get(self.selected_idx) {
                    (self.on_event)(AppEvent::DeleteClip { id: item.id });
                }
            }
            HoverAction::Tab(t) => {
                if self.tab != t {
                    self.tab = t;
                    self.selected_idx = 0;
                    self.start_anim();
                    self.refresh_data(false);
                }
            }
            HoverAction::SnipBtn => {
                self.hide();
                (self.on_event)(AppEvent::StartSnip);
            }
            HoverAction::PasteAllBtn => {
                self.hide();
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
                } else {
                    self.hide();
                }
            }
            x if x == VK_UP.0 => {
                if !self.items.is_empty() && self.selected_idx > 0 {
                    self.selected_idx -= 1;
                    self.preview_cache = None;
                    self.ensure_selected_visible();
                    self.render();
                }
            }
            x if x == VK_DOWN.0 => {
                if !self.items.is_empty() && self.selected_idx + 1 < self.items.len() {
                    self.selected_idx += 1;
                    self.preview_cache = None;
                    self.ensure_selected_visible();
                    self.render();
                }
            }
            x if x == VK_TAB.0 => {
                self.tab = if shift { self.tab.prev() } else { self.tab.next() };
                self.selected_idx = 0;
                self.start_anim();
                self.refresh_data(false);
            }
            x if x == VK_RETURN.0 => {
                if ctrl && self.counts.3 > 0 {
                    self.hide();
                    (self.on_event)(AppEvent::PasteAllQueue);
                } else if let Some(item) = self.items.get(self.selected_idx) {
                    let id = item.id;
                    self.hide();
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
                    self.hide();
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
                            this.preview_cache = None;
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
                let step = -(delta / 120.0) * 56.0;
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
                this.preview_cache = None;
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
