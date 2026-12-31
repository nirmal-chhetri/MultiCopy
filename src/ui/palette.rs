use crate::model::{format_relative_time, now_unix_secs, AppEvent, ClipItem, ClipKind, Tab};
use crate::theme::{with_alpha, Theme};
use crate::ui::d2d::{
    apply_acrylic_glass, draw_line, draw_text, fill_round_rect, icon_check, icon_pin, icon_plus,
    icon_search, icon_snip, icon_trash, rect, rrect, stroke_round_rect, D2dContext, ThumbCache,
    MAX_THUMB_CACHE,
};
use std::path::PathBuf;
use std::rc::Rc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_SIZE_U};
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
    RegisterClassW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    CREATESTRUCTW, GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW, SWP_SHOWWINDOW, SW_HIDE, WA_INACTIVE,
    WM_ACTIVATE, WM_CHAR, WM_CREATE, WM_DESTROY, WM_DPICHANGED, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

const PALETTE_CLASS: &str = "MultiCopyPaletteWindow";
const TIMER_ANIM: usize = 42;

const WIN_W: f32 = 460.0;
const WIN_H: f32 = 540.0;
const PAD: f32 = 12.0;
const SEARCH_H: f32 = 40.0;
const TAB_BAR_Y: f32 = 60.0;
const TAB_BAR_H: f32 = 30.0;
const LIST_TOP: f32 = 100.0;
const FOOTER_H: f32 = 36.0;
const LIST_BOTTOM: f32 = WIN_H - FOOTER_H;
const ROW_GAP: f32 = 6.0;
const ROW_H_TEXT: f32 = 64.0;
const ROW_H_IMAGE: f32 = 96.0;
const ROW_H_FILE: f32 = 56.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoverAction {
    Row(usize),
    QueueBtn(usize),
    PinBtn(usize),
    DeleteBtn(usize),
    Tab(Tab),
    SnipBtn,
    PasteAllBtn,
    ClearQueueBtn,
}

pub struct PaletteWindow {
    hwnd: HWND,
    d2d: Rc<D2dContext>,
    rt: Option<ID2D1HwndRenderTarget>,
    thumbs: ThumbCache,
    thumbs_dir: PathBuf,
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
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let mut win = Box::new(Self {
                hwnd: HWND::default(),
                d2d,
                rt: None,
                thumbs: ThumbCache::new(MAX_THUMB_CACHE),
                thumbs_dir,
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

    pub fn refresh_data(&mut self, preserve_scroll: bool) {
        let (items, counts) = (self.on_query)(self.tab, &self.search);
        self.items = items;
        self.counts = counts;
        if self.items.is_empty() {
            self.selected_idx = 0;
        } else {
            self.selected_idx = self.selected_idx.min(self.items.len() - 1);
        }
        if !preserve_scroll {
            self.scroll_y = 0.0;
            self.target_scroll_y = 0.0;
        } else {
            let max_s = self.max_scroll();
            self.target_scroll_y = self.target_scroll_y.clamp(0.0, max_s);
            self.scroll_y = self.scroll_y.clamp(0.0, max_s);
        }
        if self.visible {
            self.render();
        }
    }

    pub fn show_near_cursor(&mut self) {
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
            let pad_px = (12.0 * scale).round() as i32;

            // Open centered horizontally on cursor or work area with gentle clamping inside work area.
            let mut x = pt.x - w_px / 2;
            let mut y = pt.y - (36.0 * scale).round() as i32;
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

    fn row_height(item: &ClipItem) -> f32 {
        match item.kind {
            ClipKind::Text => ROW_H_TEXT,
            ClipKind::Image => ROW_H_IMAGE,
            ClipKind::Files => ROW_H_FILE,
        }
    }

    fn content_height(&self) -> f32 {
        if self.items.is_empty() {
            return 0.0;
        }
        self.items.iter().map(Self::row_height).sum::<f32>()
            + (self.items.len().saturating_sub(1) as f32) * ROW_GAP
    }

    fn max_scroll(&self) -> f32 {
        let view_h = LIST_BOTTOM - LIST_TOP - 8.0;
        (self.content_height() - view_h).max(0.0)
    }

    fn ensure_selected_visible(&mut self) {
        if self.items.is_empty() {
            return;
        }
        let mut y_top = 0.0;
        for i in 0..self.selected_idx {
            y_top += Self::row_height(&self.items[i]) + ROW_GAP;
        }
        let y_bot = y_top + Self::row_height(&self.items[self.selected_idx]);
        let view_h = LIST_BOTTOM - LIST_TOP - 8.0;
        if y_top < self.target_scroll_y {
            self.target_scroll_y = y_top;
            self.start_anim();
        } else if y_bot > self.target_scroll_y + view_h {
            self.target_scroll_y = (y_bot - view_h).clamp(0.0, self.max_scroll());
            self.start_anim();
        }
    }

    fn start_anim(&mut self) {
        if !self.anim_running {
            self.anim_running = true;
            unsafe {
                let _ = SetTimer(self.hwnd, TIMER_ANIM, 8, None); // ~120Hz while actively scrolling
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
        let diff = self.target_scroll_y - self.scroll_y;
        if diff.abs() < 0.35 {
            self.scroll_y = self.target_scroll_y;
            self.stop_anim();
        } else {
            // Smooth exponential damping
            self.scroll_y += diff * 0.28;
        }
        self.render();
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<HoverAction> {
        // Snip button inside search bar right edge
        let snip_r = rect(WIN_W - PAD - 34.0, PAD + 4.0, WIN_W - PAD - 4.0, PAD + SEARCH_H - 4.0);
        if in_rect(x, y, snip_r) {
            return Some(HoverAction::SnipBtn);
        }

        // Tabs
        if y >= TAB_BAR_Y && y <= TAB_BAR_Y + TAB_BAR_H {
            let tab_w = (WIN_W - PAD * 2.0) / 4.0;
            for (i, tab) in Tab::ALL.iter().enumerate() {
                let l = PAD + i as f32 * tab_w;
                if x >= l && x <= l + tab_w {
                    return Some(HoverAction::Tab(*tab));
                }
            }
        }

        // Footer buttons when queue non-empty
        if self.counts.3 > 0 && y >= LIST_BOTTOM {
            let clear_r = rect(WIN_W - PAD - 56.0, LIST_BOTTOM + 6.0, WIN_W - PAD, WIN_H - 6.0);
            let paste_r = rect(WIN_W - PAD - 144.0, LIST_BOTTOM + 6.0, WIN_W - PAD - 62.0, WIN_H - 6.0);
            if in_rect(x, y, clear_r) {
                return Some(HoverAction::ClearQueueBtn);
            }
            if in_rect(x, y, paste_r) {
                return Some(HoverAction::PasteAllBtn);
            }
        }

        // List rows
        if y >= LIST_TOP && y < LIST_BOTTOM {
            let mut ry = LIST_TOP - self.scroll_y;
            for (i, item) in self.items.iter().enumerate() {
                let h = Self::row_height(item);
                let row_r = rect(PAD, ry, WIN_W - PAD, ry + h);
                if in_rect(x, y, row_r) {
                    let del_r = rect(row_r.right - 28.0, ry + 6.0, row_r.right - 6.0, ry + 28.0);
                    let pin_r = rect(row_r.right - 54.0, ry + 6.0, row_r.right - 32.0, ry + 28.0);
                    let q_r = rect(row_r.right - 80.0, ry + 6.0, row_r.right - 58.0, ry + 28.0);
                    if in_rect(x, y, del_r) {
                        return Some(HoverAction::DeleteBtn(i));
                    }
                    if in_rect(x, y, pin_r) {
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
        let now = now_unix_secs();
        let base: ID2D1RenderTarget = rt.clone().into();

        unsafe {
            rt.BeginDraw();
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            // Main glass surface + crisp 1px outer hairline
            let outer = rrect(0.5, 0.5, WIN_W - 0.5, WIN_H - 0.5, 12.0);
            fill_round_rect(&base, outer, t.surface_tint);
            stroke_round_rect(&base, outer, t.border_strong, 1.0);

            // Search bar
            let sr = rrect(PAD, PAD, WIN_W - PAD, PAD + SEARCH_H, 9.0);
            fill_round_rect(&base, sr, t.search_bg);
            stroke_round_rect(&base, sr, t.border_hairline, 1.0);
            icon_search(&base, PAD + 18.0, PAD + SEARCH_H * 0.5, t.text_muted);

            let text_left = PAD + 36.0;
            let text_right = WIN_W - PAD - 42.0;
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
                    rect(text_left, PAD, text_right, PAD + SEARCH_H),
                    t.text_muted,
                );
            } else {
                draw_text(
                    &base,
                    &self.search,
                    &self.d2d.fmt_title,
                    rect(text_left, PAD, text_right, PAD + SEARCH_H),
                    t.text_primary,
                );
                let tw = self.d2d.measure_text_width(&self.search, &self.d2d.fmt_title);
                let cx = (text_left + tw + 1.5).min(text_right);
                draw_line(&base, cx, PAD + 10.0, cx, PAD + SEARCH_H - 10.0, t.accent, 1.5);
            }

            // Quick Snip button inside search bar
            let snip_bg = if self.hover == Some(HoverAction::SnipBtn) {
                t.accent_soft
            } else {
                with_alpha(t.text_primary, 0.04)
            };
            let snip_rr = rrect(WIN_W - PAD - 34.0, PAD + 5.0, WIN_W - PAD - 5.0, PAD + SEARCH_H - 5.0, 6.0);
            fill_round_rect(&base, snip_rr, snip_bg);
            let snip_fg = if self.hover == Some(HoverAction::SnipBtn) {
                t.accent
            } else {
                t.text_secondary
            };
            icon_snip(&base, WIN_W - PAD - 19.5, PAD + SEARCH_H * 0.5, snip_fg);

            // Segmented tabs bar
            let tab_bar = rrect(PAD, TAB_BAR_Y, WIN_W - PAD, TAB_BAR_Y + TAB_BAR_H, 8.0);
            fill_round_rect(&base, tab_bar, t.tab_bg);
            let tab_w = (WIN_W - PAD * 2.0) / 4.0;
            let count_arr = [self.counts.0, self.counts.1, self.counts.2, self.counts.3];
            for (i, tab) in Tab::ALL.iter().enumerate() {
                let l = PAD + i as f32 * tab_w + 2.0;
                let r = PAD + (i + 1) as f32 * tab_w - 2.0;
                let tr = rrect(l, TAB_BAR_Y + 2.0, r, TAB_BAR_Y + TAB_BAR_H - 2.0, 6.0);
                let active = *tab == self.tab;
                let hovered = self.hover == Some(HoverAction::Tab(*tab));
                if active {
                    fill_round_rect(&base, tr, t.tab_active_bg);
                } else if hovered {
                    fill_round_rect(&base, tr, with_alpha(t.tab_active_bg, 0.45));
                }
                let lbl = if *tab == Tab::Queue && count_arr[i] > 0 {
                    format!("{} · {}", tab.label(), count_arr[i])
                } else {
                    tab.label().to_string()
                };
                let fg = if active { t.text_primary } else { t.text_secondary };
                draw_text(&base, &lbl, &self.d2d.fmt_small_center, rect(l, TAB_BAR_Y, r, TAB_BAR_Y + TAB_BAR_H), fg);
            }

            // Clipped virtualized list area
            rt.PushAxisAlignedClip(&rect(0.0, LIST_TOP, WIN_W, LIST_BOTTOM), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

            if self.items.is_empty() {
                let msg = match self.tab {
                    Tab::All => "Nothing copied yet — press Ctrl+C anywhere\nor Alt+Shift+S to capture the screen",
                    Tab::Saved => "No saved clips yet — press Ctrl+S or click Pin\nto keep important items forever",
                    Tab::Images => "No images yet — copy a screenshot or press\nAlt+Shift+S to capture anything on screen",
                    Tab::Queue => "Queue is empty — press Space on items or\nCtrl+Shift+C to collect, Ctrl+Shift+V to paste in order",
                };
                draw_text(
                    &base,
                    msg,
                    &self.d2d.fmt_small_center,
                    rect(PAD + 20.0, LIST_TOP + 60.0, WIN_W - PAD - 20.0, LIST_TOP + 140.0),
                    t.text_muted,
                );
            } else {
                let mut ry = LIST_TOP - self.scroll_y;
                for (i, item) in self.items.iter().enumerate() {
                    let h = Self::row_height(item);
                    if ry + h < LIST_TOP - 8.0 {
                        ry += h + ROW_GAP;
                        continue;
                    }
                    if ry > LIST_BOTTOM + 8.0 {
                        break;
                    }

                    let is_sel = i == self.selected_idx;
                    let is_row_hover = matches!(
                        self.hover,
                        Some(
                            HoverAction::Row(idx)
                                | HoverAction::QueueBtn(idx)
                                | HoverAction::PinBtn(idx)
                                | HoverAction::DeleteBtn(idx)
                        ) if idx == i
                    );

                    let card_rr = rrect(PAD, ry, WIN_W - PAD, ry + h, 9.0);
                    let card_bg = if is_sel {
                        t.card_selected
                    } else if is_row_hover {
                        t.card_hover
                    } else {
                        t.card_bg
                    };
                    fill_round_rect(&base, card_rr, card_bg);
                    stroke_round_rect(
                        &base,
                        card_rr,
                        if is_sel {
                            with_alpha(t.accent, 0.55)
                        } else {
                            t.border_hairline
                        },
                        1.0,
                    );

                    // Left badge: Queue position > shortcut 1..9 > subtle dot
                    let badge_x = PAD + 10.0;
                    let badge_y = ry + 10.0;
                    let badge_rr = rrect(badge_x, badge_y, badge_x + 20.0, badge_y + 20.0, 5.0);
                    if let Some(qpos) = item.queue_pos {
                        fill_round_rect(&base, badge_rr, t.accent);
                        draw_text(
                            &base,
                            &qpos.to_string(),
                            &self.d2d.fmt_badge,
                            rect(badge_x, badge_y, badge_x + 20.0, badge_y + 20.0),
                            t.accent_text,
                        );
                    } else if i < 9 && self.search.is_empty() {
                        fill_round_rect(&base, badge_rr, t.badge_bg);
                        draw_text(
                            &base,
                            &(i + 1).to_string(),
                            &self.d2d.fmt_badge,
                            rect(badge_x, badge_y, badge_x + 20.0, badge_y + 20.0),
                            t.text_secondary,
                        );
                    }

                    let content_l = PAD + 38.0;
                    let content_r = WIN_W - PAD - (if is_sel || is_row_hover { 86.0 } else { 14.0 });

                    match item.kind {
                        ClipKind::Image => {
                            let tw = 112.0;
                            let th = h - 16.0;
                            let tx = content_l;
                            let ty = ry + 8.0;
                            let thumb_rr = rrect(tx, ty, tx + tw, ty + th, 6.0);
                            fill_round_rect(&base, thumb_rr, with_alpha(t.scrim_shadow, 0.25));
                            if let Some(rel) = &item.thumb_rel_path {
                                if let Some(bm) = self.thumbs.get_or_load(&rt, &self.thumbs_dir, rel) {
                                    let bsz = bm.GetSize();
                                    let scale = (tw / bsz.width.max(1.0)).min(th / bsz.height.max(1.0));
                                    let dw = bsz.width * scale;
                                    let dh = bsz.height * scale;
                                    let dx = tx + (tw - dw) * 0.5;
                                    let dy = ty + (th - dh) * 0.5;
                                    rt.DrawBitmap(
                                        &bm,
                                        Some(&rect(dx, dy, dx + dw, dy + dh)),
                                        1.0,
                                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                        None,
                                    );
                                }
                            }
                            stroke_round_rect(&base, thumb_rr, t.border_hairline, 1.0);

                            let info_l = tx + tw + 10.0;
                            let dim = match (item.image_width, item.image_height) {
                                (Some(w), Some(h)) => format!("{w}×{h}"),
                                _ => "Image".to_string(),
                            };
                            let ocr_preview = item
                                .ocr_text
                                .as_deref()
                                .map(|s| s.trim())
                                .filter(|s| !s.is_empty())
                                .map(|s| crate::model::compact_whitespace(s, 72))
                                .unwrap_or_else(|| "Screenshot / Image".to_string());
                            draw_text(
                                &base,
                                &ocr_preview,
                                &self.d2d.fmt_body,
                                rect(info_l, ry + 10.0, content_r, ry + h - 24.0),
                                t.text_primary,
                            );
                            let meta = build_meta(item, &dim, now);
                            draw_text(
                                &base,
                                &meta,
                                &self.d2d.fmt_small,
                                rect(info_l, ry + h - 22.0, WIN_W - PAD - 12.0, ry + h - 4.0),
                                t.text_muted,
                            );
                        }
                        ClipKind::Text | ClipKind::Files => {
                            let preview = item.display_preview();
                            draw_text(
                                &base,
                                &preview,
                                if item.kind == ClipKind::Files {
                                    &self.d2d.fmt_body_medium
                                } else {
                                    &self.d2d.fmt_body
                                },
                                rect(content_l, ry + 9.0, content_r, ry + h - 22.0),
                                t.text_primary,
                            );
                            let kind_tag = if item.kind == ClipKind::Files {
                                format!("{} file{}", item.files.len(), if item.files.len() == 1 { "" } else { "s" })
                            } else if item.html_content.is_some() {
                                "Rich text".to_string()
                            } else {
                                "Text".to_string()
                            };
                            let meta = build_meta(item, &kind_tag, now);
                            draw_text(
                                &base,
                                &meta,
                                &self.d2d.fmt_small,
                                rect(content_l, ry + h - 21.0, WIN_W - PAD - 12.0, ry + h - 4.0),
                                t.text_muted,
                            );
                        }
                    }

                    // Pin indicator when resting, full quick actions when hovered or selected.
                    if is_sel || is_row_hover {
                        let q_hov = self.hover == Some(HoverAction::QueueBtn(i));
                        let p_hov = self.hover == Some(HoverAction::PinBtn(i));
                        let d_hov = self.hover == Some(HoverAction::DeleteBtn(i));

                        let q_rr = rrect(WIN_W - PAD - 80.0, ry + 6.0, WIN_W - PAD - 58.0, ry + 28.0, 5.0);
                        let p_rr = rrect(WIN_W - PAD - 54.0, ry + 6.0, WIN_W - PAD - 32.0, ry + 28.0, 5.0);
                        let d_rr = rrect(WIN_W - PAD - 28.0, ry + 6.0, WIN_W - PAD - 6.0, ry + 28.0, 5.0);

                        if q_hov {
                            fill_round_rect(&base, q_rr, t.accent_soft);
                        }
                        if item.queue_pos.is_some() {
                            icon_check(&base, q_rr.rect.left + 11.0, q_rr.rect.top + 11.0, t.accent);
                        } else {
                            icon_plus(&base, q_rr.rect.left + 11.0, q_rr.rect.top + 11.0, if q_hov { t.accent } else { t.text_secondary });
                        }

                        if p_hov {
                            fill_round_rect(&base, p_rr, with_alpha(t.pin_color, 0.2));
                        }
                        icon_pin(
                            &base,
                            p_rr.rect.left + 11.0,
                            p_rr.rect.top + 11.0,
                            if item.pinned { t.pin_color } else if p_hov { t.pin_color } else { t.text_secondary },
                            item.pinned,
                        );

                        if d_hov {
                            fill_round_rect(&base, d_rr, with_alpha(t.danger_color, 0.2));
                        }
                        icon_trash(
                            &base,
                            d_rr.rect.left + 11.0,
                            d_rr.rect.top + 11.0,
                            if d_hov { t.danger_color } else { t.text_muted },
                        );
                    } else if item.pinned {
                        icon_pin(&base, WIN_W - PAD - 16.0, ry + 16.0, t.pin_color, true);
                    }

                    ry += h + ROW_GAP;
                }
            }

            rt.PopAxisAlignedClip();

            // Subtle floating scrollbar thumb when list overflows
            let max_s = self.max_scroll();
            if max_s > 1.0 {
                let view_h = LIST_BOTTOM - LIST_TOP - 8.0;
                let total_h = self.content_height();
                let track_h = LIST_BOTTOM - LIST_TOP - 12.0;
                let thumb_h = ((view_h / total_h) * track_h).clamp(24.0, track_h);
                let ratio = (self.scroll_y / max_s).clamp(0.0, 1.0);
                let thumb_y = LIST_TOP + 6.0 + ratio * (track_h - thumb_h);
                fill_round_rect(
                    &base,
                    rrect(WIN_W - 7.0, thumb_y, WIN_W - 3.5, thumb_y + thumb_h, 2.0),
                    with_alpha(t.text_muted, 0.45),
                );
            }

            // Footer hairline + contextual queue/shortcut bar
            draw_line(&base, PAD, LIST_BOTTOM, WIN_W - PAD, LIST_BOTTOM, t.border_hairline, 1.0);
            if self.counts.3 > 0 {
                let q_info = format!("Queue ({})  ·  Ctrl+Shift+V paste next", self.counts.3);
                draw_text(&base, &q_info, &self.d2d.fmt_small, rect(PAD + 2.0, LIST_BOTTOM, WIN_W - PAD - 150.0, WIN_H), t.text_secondary);

                let paste_rr = rrect(WIN_W - PAD - 144.0, LIST_BOTTOM + 6.0, WIN_W - PAD - 62.0, WIN_H - 6.0, 6.0);
                fill_round_rect(
                    &base,
                    paste_rr,
                    if self.hover == Some(HoverAction::PasteAllBtn) { t.accent } else { t.accent_soft },
                );
                draw_text(
                    &base,
                    "Paste All",
                    &self.d2d.fmt_badge,
                    paste_rr.rect,
                    if self.hover == Some(HoverAction::PasteAllBtn) { t.accent_text } else { t.accent },
                );

                let clear_rr = rrect(WIN_W - PAD - 56.0, LIST_BOTTOM + 6.0, WIN_W - PAD, WIN_H - 6.0, 6.0);
                if self.hover == Some(HoverAction::ClearQueueBtn) {
                    fill_round_rect(&base, clear_rr, with_alpha(t.danger_color, 0.16));
                }
                draw_text(
                    &base,
                    "Clear",
                    &self.d2d.fmt_small_center,
                    clear_rr.rect,
                    if self.hover == Some(HoverAction::ClearQueueBtn) { t.danger_color } else { t.text_muted },
                );
            } else {
                draw_text(
                    &base,
                    "Enter paste · Space queue · Ctrl+S save · Alt+Shift+S snip",
                    &self.d2d.fmt_small,
                    rect(PAD + 2.0, LIST_BOTTOM, WIN_W - PAD, WIN_H),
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
            HoverAction::Tab(t) => {
                if self.tab != t {
                    self.tab = t;
                    self.selected_idx = 0;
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
                    self.ensure_selected_visible();
                    self.render();
                }
            }
            x if x == VK_DOWN.0 => {
                if !self.items.is_empty() && self.selected_idx + 1 < self.items.len() {
                    self.selected_idx += 1;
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
            return; // Space toggles queue when search is empty
        }
        if self.search.is_empty() && (b'1' as u32..=b'9' as u32).contains(&code) {
            return; // 1-9 instant paste when search is empty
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

fn build_meta(item: &ClipItem, kind_label: &str, now_secs: i64) -> String {
    let mut parts = Vec::with_capacity(3);
    if let Some(app) = item.source_app.as_deref().filter(|s| !s.is_empty()) {
        parts.push(app.to_string());
    }
    parts.push(kind_label.to_string());
    parts.push(format_relative_time(item.updated_at, now_secs));
    parts.join("  ·  ")
}

fn in_rect(x: f32, y: f32, r: windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F) -> bool {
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
                        this.selected_idx = i;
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
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
