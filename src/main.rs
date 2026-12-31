#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod capture;
mod clipboard;
mod config;
mod drag_out;
mod model;
mod ocr;
mod storage;
mod theme;
mod transform;
mod tray;
mod ui;

use crate::capture::{bgra_to_rgba, make_image_pair_from_rgba};
use crate::clipboard::{
    paste_into_target, read_current_clipboard, restore_focus_and_paste,
    should_ignore_recent_self_write, trigger_copy_in_foreground, write_clip_to_clipboard,
    write_image_to_clipboard, write_text_to_clipboard,
};
use crate::config::{
    load_settings, sanitize_categories, save_settings, set_startup_enabled, AppPaths, Settings,
};
use crate::model::{AppEvent, ClipKind, NewClip, NewClipPayload, SnipAction, SnipRequest};
use crate::ocr::WinRtInitGuard;
use crate::storage::Storage;
use crate::theme::Theme;
use crate::tray::{
    TrayIcon, ID_TRAY_CLEAR_UNPINNED, ID_TRAY_EDGE_DROP, ID_TRAY_OPEN, ID_TRAY_PAUSE, ID_TRAY_QUIT,
    ID_TRAY_SNIP, ID_TRAY_STARTUP, WM_TRAYICON,
};
use crate::ui::d2d::D2dContext;
use crate::ui::edge_drop::{download_image_bytes_winhttp, EdgeDropShelf, WM_EDGE_ARM, WM_EDGE_DISARM};
use crate::ui::palette::PaletteWindow;
use crate::ui::peek::PeekWindow;
use crate::ui::snip_overlay::SnipOverlay;
use crate::ui::toast::ToastWindow;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, RemoveClipboardFormatListener,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, SetProcessWorkingSetSize,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowExW, GetClassNameW,
    GetForegroundWindow, GetMessageW, GetWindowLongPtrW, GetWindowThreadProcessId, IsWindow,
    KillTimer, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassW, SetTimer,
    SetWindowLongPtrW, TranslateMessage, CREATESTRUCTW, EVENT_SYSTEM_FOREGROUND, GWLP_USERDATA,
    HWND_MESSAGE, IDYES, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MSG,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_CLIPBOARDUPDATE, WM_CLOSE,
    WM_CREATE, WM_DESTROY, WM_HOTKEY, WM_LBUTTONDBLCLK, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER,
    WNDCLASSW,
};

const MSG_CLASS: &str = "MultiCopyMessageWindow";
const WM_APP_EVENT: u32 = WM_APP + 1;
const TIMER_CLIP_RETRY: usize = 91;
const OCR_IDLE_TIMEOUT: Duration = Duration::from_secs(10);

const HK_PALETTE: i32 = 1; // Alt+V
const HK_QUEUE_COPY: i32 = 2; // Ctrl+Shift+C
const HK_QUEUE_PASTE: i32 = 3; // Ctrl+Shift+V
const HK_SNIP: i32 = 4; // Alt+Shift+S

static LAST_EXTERNAL_HWND: AtomicIsize = AtomicIsize::new(0);
static OWN_PID: AtomicU32 = AtomicU32::new(0);

fn record_external_hwnd(hwnd: HWND) {
    unsafe {
        if hwnd.0.is_null() || !IsWindow(hwnd).as_bool() {
            return;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == OWN_PID.load(Ordering::Relaxed) {
            return;
        }
        let mut cls_buf = [0u16; 64];
        let len = GetClassNameW(hwnd, &mut cls_buf);
        if len > 0 {
            let cls = String::from_utf16_lossy(&cls_buf[..len as usize]);
            if matches!(
                cls.as_str(),
                "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "NotifyIconOverflowWindow"
                    | "TopLevelWindowForOverflowXamlIsland"
                    | "Progman"
                    | "WorkerW"
            ) {
                return;
            }
        }
        LAST_EXTERNAL_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
    }
}

fn last_external_hwnd() -> HWND {
    HWND(LAST_EXTERNAL_HWND.load(Ordering::SeqCst) as *mut _)
}

unsafe extern "system" fn fg_win_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _id_obj: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    record_external_hwnd(hwnd);
}

fn merged_categories(settings: &Settings, storage: &Storage) -> Vec<String> {
    let mut all = settings.categories.clone();
    if let Ok(db_cols) = storage.list_collections() {
        for c in db_cols {
            if !all.iter().any(|existing| existing.eq_ignore_ascii_case(&c)) {
                all.push(c);
            }
        }
    }
    sanitize_categories(all)
}

struct OcrJob {
    clip_id: i64,
    png_bytes: Vec<u8>,
}

struct AppCore {
    msg_hwnd: HWND,
    storage: Storage,
    settings: Settings,
    queue_capture_until: Option<Instant>,
    ocr_tx: Option<Sender<OcrJob>>,
    event_tx: Sender<AppEvent>,
    clip_retries: u8,
}

// Helper that cleanly sends or spawns a self-terminating WinRT OCR worker thread.
fn submit_ocr(core: &Rc<RefCell<AppCore>>, clip_id: i64, png_bytes: Vec<u8>) {
    let mut pending = Some(OcrJob { clip_id, png_bytes });
    let mut c = core.borrow_mut();
    if let Some(tx) = &c.ocr_tx {
        let job = pending.take().unwrap();
        match tx.send(job) {
            Ok(()) => return,
            Err(send_err) => {
                pending = Some(send_err.0);
                c.ocr_tx = None;
            }
        }
    }

    let Some(first_job) = pending else {
        return;
    };

    let (tx, rx) = mpsc::channel::<OcrJob>();
    if tx.send(first_job).is_err() {
        return;
    }
    let bg_tx = c.event_tx.clone();
    let notify_hwnd = c.msg_hwnd.0 as isize;
    let spawned = std::thread::Builder::new()
        .name("multicopy-ocr".to_string())
        .spawn(move || {
            let _rt = WinRtInitGuard::multithreaded();
            loop {
                match rx.recv_timeout(OCR_IDLE_TIMEOUT) {
                    Ok(job) => {
                        if let Ok(text) = ocr::recognize_png(&job.png_bytes) {
                            let trimmed = text.trim();
                            if !trimmed.is_empty() {
                                let _ = bg_tx.send(AppEvent::OcrReady {
                                    id: job.clip_id,
                                    text: trimmed.to_string(),
                                });
                                unsafe {
                                    let _ = PostMessageW(
                                        HWND(notify_hwnd as *mut _),
                                        WM_APP_EVENT,
                                        WPARAM(0),
                                        LPARAM(0),
                                    );
                                }
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
            drop(_rt);
            let _ = bg_tx.send(AppEvent::TrimMemory);
            unsafe {
                let _ = PostMessageW(
                    HWND(notify_hwnd as *mut _),
                    WM_APP_EVENT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });
    if spawned.is_ok() {
        c.ocr_tx = Some(tx);
    }
}

struct UiBundle {
    core: Rc<RefCell<AppCore>>,
    event_rx: Receiver<AppEvent>,
    event_tx: Sender<AppEvent>,
    thumbs_dir: std::path::PathBuf,
    theme: Theme,
    d2d: Option<Rc<D2dContext>>,
    palette: Option<Box<PaletteWindow>>,
    peek: Option<Box<PeekWindow>>,
    snip: Option<Box<SnipOverlay>>,
    toast: Option<Box<ToastWindow>>,
    edge_drop: EdgeDropShelf,
    tray: TrayIcon,
}

impl UiBundle {
    fn ensure_d2d(&mut self) -> Result<Rc<D2dContext>, String> {
        if let Some(ctx) = &self.d2d {
            return Ok(Rc::clone(ctx));
        }
        let ctx = Rc::new(D2dContext::new()?);
        self.d2d = Some(Rc::clone(&ctx));
        Ok(ctx)
    }

    fn ensure_palette(&mut self) -> Result<&mut PaletteWindow, String> {
        if self.palette.is_none() {
            let d2d = self.ensure_d2d()?;
            let (msg_hwnd, saved_pos, w, h, cats, paused, on_top) = {
                let c = self.core.borrow();
                let pos = match (c.settings.palette_x, c.settings.palette_y) {
                    (Some(x), Some(y)) => Some((x, y)),
                    _ => None,
                };
                (
                    c.msg_hwnd,
                    pos,
                    c.settings.palette_w,
                    c.settings.palette_h,
                    merged_categories(&c.settings, &c.storage),
                    c.settings.pause_capture,
                    c.settings.always_on_top,
                )
            };
            let palette_event_tx = self.event_tx.clone();
            let palette_query_core = Rc::clone(&self.core);
            let mut palette = PaletteWindow::new(
                d2d,
                self.thumbs_dir.clone(),
                self.theme,
                saved_pos,
                w,
                h,
                cats,
                on_top,
                Box::new(move |evt| {
                    let _ = palette_event_tx.send(evt);
                    unsafe {
                        let _ = PostMessageW(msg_hwnd, WM_APP_EVENT, WPARAM(0), LPARAM(0));
                    }
                }),
                Box::new(move |tab, collection, search| {
                    let c = palette_query_core.borrow();
                    let items = c
                        .storage
                        .query_clips(tab, collection, search, 200)
                        .unwrap_or_default();
                    let counts = c.storage.total_counts();
                    (items, counts)
                }),
            )?;
            palette.set_paused(paused);
            self.palette = Some(palette);
        }
        Ok(self.palette.as_mut().unwrap())
    }

    fn ensure_peek(&mut self) -> Result<&mut PeekWindow, String> {
        if self.peek.is_none() {
            let d2d = self.ensure_d2d()?;
            let (msg_hwnd, blobs_dir, on_top) = {
                let c = self.core.borrow();
                (
                    c.msg_hwnd,
                    c.storage.paths().blobs_dir.clone(),
                    c.settings.always_on_top,
                )
            };
            let peek_tx = self.event_tx.clone();
            let peek = PeekWindow::new(
                d2d,
                blobs_dir,
                self.theme,
                on_top,
                Box::new(move |evt| {
                    let _ = peek_tx.send(evt);
                    unsafe {
                        let _ = PostMessageW(msg_hwnd, WM_APP_EVENT, WPARAM(0), LPARAM(0));
                    }
                }),
            )?;
            self.peek = Some(peek);
        }
        Ok(self.peek.as_mut().unwrap())
    }

    fn ensure_snip(&mut self) -> Result<&mut SnipOverlay, String> {
        if self.snip.is_none() {
            let d2d = self.ensure_d2d()?;
            let msg_hwnd = self.core.borrow().msg_hwnd;
            let snip_event_tx = self.event_tx.clone();
            let snip = SnipOverlay::new(
                d2d,
                self.theme,
                Box::new(move |evt| {
                    let _ = snip_event_tx.send(evt);
                    unsafe {
                        let _ = PostMessageW(msg_hwnd, WM_APP_EVENT, WPARAM(0), LPARAM(0));
                    }
                }),
            )?;
            self.snip = Some(snip);
        }
        Ok(self.snip.as_mut().unwrap())
    }

    fn ensure_toast(&mut self) -> Result<&mut ToastWindow, String> {
        if self.toast.is_none() {
            let d2d = self.ensure_d2d()?;
            self.toast = Some(ToastWindow::new(d2d, self.theme)?);
        }
        Ok(self.toast.as_mut().unwrap())
    }

    fn show_toast(&mut self, tag: Option<&str>, message: &str, duration_ms: u32) {
        if let Ok(toast) = self.ensure_toast() {
            toast.show(tag, message, duration_ms);
        }
    }

    fn hide_toast(&mut self) {
        if let Some(toast) = self.toast.as_mut() {
            toast.hide();
        }
    }

    fn palette_visible(&self) -> bool {
        self.palette.as_ref().map(|p| p.is_visible()).unwrap_or(false)
    }

    fn refresh_palette_if_visible(&mut self, preserve_scroll: bool) {
        if let Some(palette) = self.palette.as_mut() {
            if palette.is_visible() {
                palette.refresh_data(preserve_scroll);
            }
        }
    }
}

pub fn trim_working_set() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

const UNINSTALL_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\MultiCopy";

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn find_existing_msg_window() -> Option<HWND> {
    unsafe {
        let cls = wide_null(MSG_CLASS);
        FindWindowExW(HWND_MESSAGE, None, PCWSTR(cls.as_ptr()), PCWSTR::null())
            .ok()
            .filter(|h| !h.0.is_null())
    }
}

fn run_uninstall() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    unsafe {
        let text = wide_null(
            "Remove MultiCopy from this PC?\n\nYour saved clipboard history in %LOCALAPPDATA%\\MultiCopy will be kept unless you delete it manually.",
        );
        let title = wide_null("Uninstall MultiCopy");
        let answer = MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_YESNO | MB_ICONQUESTION,
        );
        if answer != IDYES {
            return;
        }

        // Gracefully stop any running instance.
        if let Some(existing) = find_existing_msg_window() {
            let _ = PostMessageW(existing, WM_CLOSE, WPARAM(0), LPARAM(0));
            for _ in 0..16 {
                std::thread::sleep(Duration::from_millis(50));
                if find_existing_msg_window().is_none() {
                    break;
                }
            }
        }

        let _ = set_startup_enabled(false);
        let key = wide_null(UNINSTALL_KEY);
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()));

        if let Some(appdata) = std::env::var_os("APPDATA") {
            let lnk = std::path::PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("MultiCopy.lnk");
            let _ = std::fs::remove_file(lnk);
        }

        if let Ok(exe) = std::env::current_exe() {
            let cmd_str = format!("ping 127.0.0.1 -n 2 >nul & del /F /Q \"{}\"", exe.display());
            let _ = std::process::Command::new("cmd.exe")
                .args(["/C", &cmd_str])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }

        let done_text = wide_null("MultiCopy has been uninstalled.");
        let _ = MessageBoxW(
            None,
            PCWSTR(done_text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

fn main() {
    if std::env::args().any(|a| a.eq_ignore_ascii_case("--uninstall")) {
        run_uninstall();
        return;
    }

    unsafe {
        // Must be called before creating any window so coordinates and acrylic render sharp at any DPI.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        // Single-instance guard: re-launching opens the floating palette instead of doing nothing.
        let mutex_name: Vec<u16> = "Global\\MultiCopy_SingleInstance_v1\0"
            .encode_utf16()
            .collect();
        let _mutex = CreateMutexW(None, true, PCWSTR(mutex_name.as_ptr()));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Some(existing) = find_existing_msg_window() {
                let _ = PostMessageW(existing, WM_HOTKEY, WPARAM(HK_PALETTE as usize), LPARAM(0));
            }
            return;
        }

        let _ = OleInitialize(None);
    }

    if let Err(_err) = run_app() {
        #[cfg(debug_assertions)]
        eprintln!("MultiCopy error: {_err}");
    }

    unsafe {
        OleUninitialize();
    }
}

fn run_app() -> Result<(), String> {
    let paths = AppPaths::default_dirs();
    let is_first_run = !paths.settings_path.exists();
    let settings = load_settings(&paths.settings_path);
    let storage = Storage::open(paths.clone())?;
    if is_first_run {
        let _ = save_settings(&paths.settings_path, &settings);
    }
    storage.shrink_memory();
    let theme = Theme::detect();

    let (event_tx, event_rx) = mpsc::channel::<AppEvent>();

    // Hidden message-only window owns clipboard listener, global hotkeys, and tray icon.
    let msg_hwnd = create_message_window()?;

    let core = Rc::new(RefCell::new(AppCore {
        msg_hwnd,
        storage,
        settings,
        queue_capture_until: None,
        ocr_tx: None,
        event_tx: event_tx.clone(),
        clip_retries: 0,
    }));

    OWN_PID.store(std::process::id(), Ordering::SeqCst);
    unsafe {
        record_external_hwnd(GetForegroundWindow());
    }
    let fg_hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(fg_win_event_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    };

    let tray = TrayIcon::new(msg_hwnd);
    let edge_event_tx = event_tx.clone();
    let edge_active = core.borrow().settings.edge_drop_enabled && !core.borrow().settings.pause_capture;
    let mut edge_drop = EdgeDropShelf::new(
        msg_hwnd,
        theme,
        Box::new(move |evt| {
            let _ = edge_event_tx.send(evt);
            unsafe {
                let _ = PostMessageW(msg_hwnd, WM_APP_EVENT, WPARAM(0), LPARAM(0));
            }
        }),
    )?;
    edge_drop.set_enabled(edge_active);

    let mut bundle = Box::new(UiBundle {
        core,
        event_rx,
        event_tx,
        thumbs_dir: paths.thumbs_dir,
        theme,
        d2d: None,
        palette: None,
        peek: None,
        snip: None,
        toast: None,
        edge_drop,
        tray,
    });

    unsafe {
        SetWindowLongPtrW(
            msg_hwnd,
            GWLP_USERDATA,
            bundle.as_mut() as *mut UiBundle as isize,
        );
        let _ = AddClipboardFormatListener(msg_hwnd);
        let _ = RegisterHotKey(msg_hwnd, HK_PALETTE, MOD_ALT | MOD_NOREPEAT, b'V' as u32);
        let _ = RegisterHotKey(
            msg_hwnd,
            HK_QUEUE_COPY,
            MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT,
            b'C' as u32,
        );
        let _ = RegisterHotKey(
            msg_hwnd,
            HK_QUEUE_PASTE,
            MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT,
            b'V' as u32,
        );
        let _ = RegisterHotKey(
            msg_hwnd,
            HK_SNIP,
            MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
            b'S' as u32,
        );
    }

    // Seed whatever is already on the clipboard so Alt+V is immediately useful on launch.
    handle_clipboard_update(&mut bundle, true);

    if is_first_run {
        bundle.show_toast(
            Some("MultiCopy Ready"),
            "Press Alt+V anytime · Drag to right edge to copy",
            4500,
        );
    } else {
        // Boot silently to the system tray with zero D2D/WinRT memory allocated.
        trim_working_set();
    }

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = UnregisterHotKey(msg_hwnd, HK_PALETTE);
        let _ = UnregisterHotKey(msg_hwnd, HK_QUEUE_COPY);
        let _ = UnregisterHotKey(msg_hwnd, HK_QUEUE_PASTE);
        let _ = UnregisterHotKey(msg_hwnd, HK_SNIP);
        let _ = RemoveClipboardFormatListener(msg_hwnd);
        if !fg_hook.is_invalid() {
            let _ = UnhookWinEvent(fg_hook);
        }
        SetWindowLongPtrW(msg_hwnd, GWLP_USERDATA, 0);
    }

    Ok(())
}

fn create_message_window() -> Result<HWND, String> {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class_w: Vec<u16> = MSG_CLASS.encode_utf16().chain(std::iter::once(0)).collect();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(msg_wndproc),
            hInstance: hinst,
            lpszClassName: PCWSTR(class_w.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        CreateWindowExW(
            Default::default(),
            PCWSTR(class_w.as_ptr()),
            PCWSTR::null(),
            Default::default(),
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            None,
            hinst,
            None,
        )
        .map_err(|e| format!("create message window: {e}"))
    }
}

fn handle_clipboard_update(bundle: &mut UiBundle, is_retry_or_seed: bool) {
    if !is_retry_or_seed && should_ignore_recent_self_write() {
        return;
    }

    let (paused, max_unpinned, auto_ocr, queue_armed, msg_hwnd) = {
        let mut c = bundle.core.borrow_mut();
        let armed = c
            .queue_capture_until
            .map(|deadline| Instant::now() <= deadline)
            .unwrap_or(false);
        if armed {
            c.queue_capture_until = None;
        }
        (
            c.settings.pause_capture,
            c.settings.max_unpinned_items,
            c.settings.auto_ocr_images,
            armed,
            c.msg_hwnd,
        )
    };

    if paused {
        return;
    }

    let new_clip = match read_current_clipboard(msg_hwnd) {
        Ok(Some(c)) => {
            bundle.core.borrow_mut().clip_retries = 0;
            unsafe {
                let _ = KillTimer(msg_hwnd, TIMER_CLIP_RETRY);
            }
            c
        }
        Ok(None) => {
            bundle.core.borrow_mut().clip_retries = 0;
            return;
        }
        Err(_) => {
            // Clipboard temporarily locked by source app — schedule up to 3 gentle retries.
            let mut c = bundle.core.borrow_mut();
            if c.clip_retries < 3 {
                c.clip_retries += 1;
                unsafe {
                    let _ = SetTimer(msg_hwnd, TIMER_CLIP_RETRY, 120, None);
                }
            } else {
                c.clip_retries = 0;
            }
            return;
        }
    };

    let image_png_for_ocr = if auto_ocr {
        match &new_clip.payload {
            NewClipPayload::Image { png_bytes, .. } => Some(png_bytes.clone()),
            _ => None,
        }
    } else {
        None
    };

    let outcome = {
        let c = bundle.core.borrow();
        let res = c.storage.insert_clip(&new_clip, max_unpinned);
        c.storage.shrink_memory();
        res
    };

    let Ok(out) = outcome else {
        return;
    };

    if out.needs_ocr {
        if let Some(png_bytes) = image_png_for_ocr {
            submit_ocr(&bundle.core, out.id, png_bytes);
        }
    }

    if queue_armed {
        let q_info = {
            let c = bundle.core.borrow();
            let qlen = c.storage.enqueue(out.id).ok();
            let item = c.storage.get_clip(out.id).ok().flatten();
            (qlen, item)
        };
        if let (Some(qlen), Some(item)) = q_info {
            let tag = format!("Queue {qlen}");
            bundle.show_toast(Some(&tag), &item.toast_label(), 1600);
        }
    }

    bundle.refresh_palette_if_visible(true);
    if !bundle.palette_visible() {
        trim_working_set();
    }
}

fn handle_event(bundle: &mut UiBundle, event: AppEvent) {
    match event {
        AppEvent::OpenPalette => {
            if bundle.palette_visible() {
                let bring_front = bundle.palette.as_ref().map(|p| {
                    !p.is_always_on_top() && unsafe { GetForegroundWindow() != p.hwnd() }
                }).unwrap_or(false);
                if let Some(palette) = bundle.palette.as_mut() {
                    if bring_front {
                        palette.bring_to_front();
                    } else {
                        palette.hide();
                    }
                }
            } else {
                unsafe {
                    record_external_hwnd(GetForegroundWindow());
                }
                if let Ok(palette) = bundle.ensure_palette() {
                    palette.show();
                }
            }
        }
        AppEvent::StartSnip => {
            if let Some(palette) = bundle.palette.as_mut() {
                palette.hide();
            }
            bundle.hide_toast();
            // Small pause lets acrylic palette disappear cleanly before capturing screen pixels.
            std::thread::sleep(Duration::from_millis(60));
            let err = bundle.ensure_snip().and_then(|s| s.start()).err();
            if let Some(err) = err {
                bundle.show_toast(Some("Snip Error"), &err, 2200);
            }
        }
        AppEvent::SnipCompleted(req) => handle_snip_completed(bundle, req),
        AppEvent::CopyColorHex(hex) => {
            let (msg_hwnd, max_unpinned) = {
                let c = bundle.core.borrow();
                (c.msg_hwnd, c.settings.max_unpinned_items)
            };
            let _ = write_text_to_clipboard(msg_hwnd, &hex, None);
            let _ = bundle.core.borrow().storage.insert_clip(
                &NewClip {
                    payload: NewClipPayload::Text {
                        text: hex.clone(),
                        html: None,
                    },
                    source_app: Some("Color Picker".to_string()),
                    source_title: None,
                    pinned: false,
                    ocr_text: None,
                },
                max_unpinned,
            );
            bundle.show_toast(Some("Color"), &format!("Copied {hex}"), 1600);
        }
        AppEvent::EdgeDropCompleted { clip, queue } => {
            let (max_unpinned, auto_ocr, msg_hwnd) = {
                let c = bundle.core.borrow();
                (
                    c.settings.max_unpinned_items,
                    c.settings.auto_ocr_images,
                    c.msg_hwnd,
                )
            };
            let ocr_png = if auto_ocr {
                match &clip.payload {
                    NewClipPayload::Image { png_bytes, .. } => Some(png_bytes.clone()),
                    _ => None,
                }
            } else {
                None
            };
            let kind = match &clip.payload {
                NewClipPayload::Image { .. } => ClipKind::Image,
                NewClipPayload::Files { .. } => ClipKind::Files,
                NewClipPayload::Text { .. } => ClipKind::Text,
            };
            let is_link = match &clip.payload {
                NewClipPayload::Text { text, .. } => {
                    let t = text.trim().to_ascii_lowercase();
                    !t.contains(char::is_whitespace)
                        && (t.starts_with("http://") || t.starts_with("https://"))
                }
                _ => false,
            };
            let out = bundle
                .core
                .borrow()
                .storage
                .insert_clip(&clip, max_unpinned);
            if let Ok(outcome) = out {
                let (saved_item, blobs_dir, qlen) = {
                    let c = bundle.core.borrow();
                    let q = if queue {
                        c.storage.enqueue(outcome.id).ok()
                    } else {
                        None
                    };
                    let item = c.storage.get_clip(outcome.id).ok().flatten();
                    c.storage.shrink_memory();
                    (item, c.storage.paths().blobs_dir.clone(), q)
                };
                if let Some(item) = &saved_item {
                    let _ = write_clip_to_clipboard(msg_hwnd, item, &blobs_dir, false);
                }
                if outcome.needs_ocr {
                    if let Some(png) = ocr_png {
                        submit_ocr(&bundle.core, outcome.id, png);
                    }
                }
                bundle.refresh_palette_if_visible(true);
                if let Some(ql) = qlen {
                    let label = saved_item
                        .as_ref()
                        .map(|i| i.toast_label())
                        .unwrap_or_else(|| "Item queued".to_string());
                    bundle.show_toast(Some(&format!("Queue {ql}")), &label, 1600);
                } else {
                    let (tag, msg) = match kind {
                        ClipKind::Image => (
                            "Image Copied",
                            saved_item
                                .as_ref()
                                .and_then(|i| match (i.image_width, i.image_height) {
                                    (Some(w), Some(h)) => Some(format!("{w}×{h} lossless")),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "Lossless image".to_string()),
                        ),
                        ClipKind::Files => (
                            "Files Copied",
                            saved_item
                                .as_ref()
                                .map(|i| i.toast_label())
                                .unwrap_or_else(|| "Files copied".to_string()),
                        ),
                        ClipKind::Text if is_link => (
                            "Link Copied",
                            saved_item
                                .as_ref()
                                .map(|i| i.toast_label())
                                .unwrap_or_else(|| "Link copied".to_string()),
                        ),
                        ClipKind::Text => (
                            "Copied",
                            saved_item
                                .as_ref()
                                .map(|i| i.toast_label())
                                .unwrap_or_else(|| "Text copied".to_string()),
                        ),
                    };
                    bundle.show_toast(Some(tag), &msg, 1500);
                }
            }
        }
        AppEvent::EdgeDropImageUrl { url, queue } => {
            let bg_tx = bundle.event_tx.clone();
            let notify_hwnd = bundle.core.borrow().msg_hwnd.0 as isize;
            let _ = std::thread::Builder::new()
                .name("multicopy-imgfetch".to_string())
                .spawn(move || {
                    let event = match download_image_bytes_winhttp(&url)
                        .and_then(|bytes| crate::capture::make_lossless_image_clip(&bytes))
                    {
                        Ok((full_png, thumb_png, w, h)) => AppEvent::EdgeDropCompleted {
                            clip: NewClip {
                                payload: NewClipPayload::Image {
                                    png_bytes: full_png,
                                    thumb_png_bytes: thumb_png,
                                    width: w,
                                    height: h,
                                },
                                source_app: Some("Web Drop".to_string()),
                                source_title: Some(format!("{w}×{h}")),
                                pinned: false,
                                ocr_text: None,
                            },
                            queue,
                        },
                        Err(_) => AppEvent::EdgeDropCompleted {
                            clip: NewClip {
                                payload: NewClipPayload::Text {
                                    text: url,
                                    html: None,
                                },
                                source_app: Some("Web Drop".to_string()),
                                source_title: None,
                                pinned: false,
                                ocr_text: None,
                            },
                            queue,
                        },
                    };
                    let _ = bg_tx.send(event);
                    unsafe {
                        let _ = PostMessageW(
                            HWND(notify_hwnd as *mut _),
                            WM_APP_EVENT,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                });
        }
        AppEvent::ToggleEdgeDrop => {
            let (enabled, paused) = {
                let mut c = bundle.core.borrow_mut();
                c.settings.edge_drop_enabled = !c.settings.edge_drop_enabled;
                let e = c.settings.edge_drop_enabled;
                let p = c.settings.pause_capture;
                let _ = save_settings(&c.storage.paths().settings_path, &c.settings);
                (e, p)
            };
            bundle.edge_drop.set_enabled(enabled && !paused);
            bundle.show_toast(
                Some("Edge Drop"),
                if enabled {
                    "Right-edge drop zone enabled"
                } else {
                    "Right-edge drop zone disabled"
                },
                1600,
            );
        }
        AppEvent::PasteClip { id, plain_text } => {
            let (clip_opt, blobs_dir, msg_hwnd) = {
                let c = bundle.core.borrow();
                let item = c.storage.get_clip(id).ok().flatten();
                let _ = c.storage.record_paste(id);
                (item, c.storage.paths().blobs_dir.clone(), c.msg_hwnd)
            };
            if let Some(item) = clip_opt {
                let write_res = if item.kind == ClipKind::Text {
                    let raw = item.text_content.as_deref().unwrap_or("");
                    let expanded = transform::expand_snippet_tokens(raw);
                    let html = if plain_text || expanded != raw {
                        None
                    } else {
                        item.html_content.as_deref()
                    };
                    write_text_to_clipboard(msg_hwnd, &expanded, html)
                } else {
                    write_clip_to_clipboard(msg_hwnd, &item, &blobs_dir, plain_text)
                };
                if write_res.is_ok() {
                    if !paste_into_target(last_external_hwnd(), OWN_PID.load(Ordering::Relaxed)) {
                        bundle.show_toast(Some("Copied"), "Ready to paste (Ctrl+V)", 1200);
                    }
                }
            }
        }
        AppEvent::TogglePin { id } => {
            let res = bundle.core.borrow().storage.toggle_pin(id);
            if let Ok(pinned) = res {
                bundle.refresh_palette_if_visible(true);
                let msg = if pinned {
                    "Saved to Vault"
                } else {
                    "Removed from Vault"
                };
                bundle.show_toast(
                    Some(if pinned { "Saved" } else { "Unpinned" }),
                    msg,
                    1300,
                );
            }
        }
        AppEvent::ToggleQueue { id } => {
            let res = bundle.core.borrow().storage.toggle_queue(id);
            if let Ok((added, len)) = res {
                bundle.refresh_palette_if_visible(true);
                let tag = format!("Queue {len}");
                let msg = if added {
                    "Added to paste queue"
                } else {
                    "Removed from queue"
                };
                bundle.show_toast(Some(&tag), msg, 1300);
            }
        }
        AppEvent::DeleteClip { id } => {
            let _ = bundle.core.borrow().storage.delete_clip(id);
            bundle.refresh_palette_if_visible(true);
        }
        AppEvent::SetCategory { id, category } => {
            let norm = category
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            let cats = {
                let c = bundle.core.borrow();
                let _ = c.storage.set_collection(id, norm.as_deref());
                merged_categories(&c.settings, &c.storage)
            };
            if let Some(palette) = bundle.palette.as_mut() {
                palette.set_categories(cats);
            }
            bundle.refresh_palette_if_visible(true);
            bundle.show_toast(
                Some("Category"),
                norm.as_deref().unwrap_or("Removed"),
                1200,
            );
        }
        AppEvent::AddCategory {
            name,
            assign_clip_id,
        } => {
            let trimmed = name.trim().to_string();
            if trimmed.is_empty() || trimmed.chars().count() > 24 {
                return;
            }
            let cats = {
                let mut c = bundle.core.borrow_mut();
                if !c
                    .settings
                    .categories
                    .iter()
                    .any(|e| e.eq_ignore_ascii_case(&trimmed))
                {
                    c.settings.categories.push(trimmed.clone());
                    let _ = save_settings(&c.storage.paths().settings_path, &c.settings);
                }
                if let Some(cid) = assign_clip_id {
                    let _ = c.storage.set_collection(cid, Some(&trimmed));
                }
                merged_categories(&c.settings, &c.storage)
            };
            if let Some(palette) = bundle.palette.as_mut() {
                palette.set_categories(cats);
                if assign_clip_id.is_none() {
                    palette.set_active_category(Some(trimmed.clone()));
                }
            }
            bundle.refresh_palette_if_visible(true);
            bundle.show_toast(Some("Category"), &trimmed, 1200);
        }
        AppEvent::RemoveCategory { name } => {
            let trimmed = name.trim().to_string();
            let cats = {
                let mut c = bundle.core.borrow_mut();
                c.settings
                    .categories
                    .retain(|e| !e.eq_ignore_ascii_case(&trimmed));
                let _ = save_settings(&c.storage.paths().settings_path, &c.settings);
                let _ = c.storage.clear_collection_name(&trimmed);
                merged_categories(&c.settings, &c.storage)
            };
            if let Some(palette) = bundle.palette.as_mut() {
                palette.set_categories(cats);
                palette.clear_active_category_if_eq(&trimmed);
            }
            bundle.refresh_palette_if_visible(false);
            bundle.show_toast(Some("Category"), &format!("Removed {trimmed}"), 1200);
        }
        AppEvent::SavePaletteGeometry { x, y, w, h } => {
            let mut c = bundle.core.borrow_mut();
            c.settings.palette_x = Some(x);
            c.settings.palette_y = Some(y);
            c.settings.palette_w = w.clamp(360.0, 820.0);
            c.settings.palette_h = h.clamp(280.0, 900.0);
            let _ = save_settings(&c.storage.paths().settings_path, &c.settings);
        }
        AppEvent::ToggleAlwaysOnTop => {
            let on_top = {
                let mut c = bundle.core.borrow_mut();
                c.settings.always_on_top = !c.settings.always_on_top;
                let v = c.settings.always_on_top;
                let _ = save_settings(&c.storage.paths().settings_path, &c.settings);
                v
            };
            if let Some(palette) = bundle.palette.as_mut() {
                palette.set_always_on_top(on_top);
            }
            if let Some(peek) = bundle.peek.as_mut() {
                peek.set_always_on_top(on_top);
            }
            bundle.show_toast(
                Some("Window"),
                if on_top {
                    "Pinned on top"
                } else {
                    "Background mode"
                },
                1300,
            );
        }
        AppEvent::StartDragOut { id } => {
            let (clip_opt, blobs_dir) = {
                let c = bundle.core.borrow();
                (
                    c.storage.get_clip(id).ok().flatten(),
                    c.storage.paths().blobs_dir.clone(),
                )
            };
            if let Some(item) = clip_opt {
                if let Err(err) = drag_out::start_clip_drag_out(&item, &blobs_dir) {
                    bundle.show_toast(Some("Drag"), &err, 1500);
                }
            }
        }
        AppEvent::TransformPaste { id, transform } => {
            let (clip_opt, msg_hwnd) = {
                let c = bundle.core.borrow();
                (c.storage.get_clip(id).ok().flatten(), c.msg_hwnd)
            };
            if let Some(item) = clip_opt {
                let raw = item.text_content.as_deref().unwrap_or("");
                match transform::apply_transform(raw, transform) {
                    Ok(out) => {
                        let expanded = transform::expand_snippet_tokens(&out);
                        if write_text_to_clipboard(msg_hwnd, &expanded, None).is_ok() {
                            if !paste_into_target(
                                last_external_hwnd(),
                                OWN_PID.load(Ordering::Relaxed),
                            ) {
                                bundle.show_toast(
                                    Some(transform.label()),
                                    "Copied — press Ctrl+V",
                                    1300,
                                );
                            } else {
                                bundle.show_toast(Some("Transform"), transform.label(), 1200);
                            }
                        }
                    }
                    Err(msg) => {
                        bundle.show_toast(Some(transform.label()), &msg, 1600);
                    }
                }
            }
        }
        AppEvent::CopyOcrText { id } => {
            let (ocr_opt, msg_hwnd) = {
                let c = bundle.core.borrow();
                let txt = c
                    .storage
                    .get_clip(id)
                    .ok()
                    .flatten()
                    .and_then(|it| it.ocr_text)
                    .filter(|s| !s.trim().is_empty());
                (txt, c.msg_hwnd)
            };
            if let Some(txt) = ocr_opt {
                let _ = write_text_to_clipboard(msg_hwnd, txt.trim(), None);
                bundle.show_toast(Some("OCR Copied"), "Text ready to paste", 1400);
            } else {
                bundle.show_toast(Some("OCR"), "No text detected yet", 1400);
            }
        }
        AppEvent::UpdateClipText { id, text } => {
            let res = bundle.core.borrow().storage.update_clip_text(id, &text);
            match res {
                Ok(()) => {
                    bundle.refresh_palette_if_visible(true);
                    bundle.show_toast(Some("Saved"), "Clip updated", 1300);
                }
                Err(msg) => {
                    bundle.show_toast(Some("Edit"), &msg, 1800);
                }
            }
        }
        AppEvent::CreateSnippet { text, category } => {
            let res = {
                let c = bundle.core.borrow();
                c.storage.insert_manual_snippet(
                    &text,
                    category.as_deref(),
                    true,
                    c.settings.max_unpinned_items,
                )
            };
            match res {
                Ok(_) => {
                    bundle.refresh_palette_if_visible(false);
                    bundle.show_toast(Some("Snippet"), "Saved to Vault", 1300);
                }
                Err(msg) => {
                    bundle.show_toast(Some("Snippet"), &msg, 1800);
                }
            }
        }
        AppEvent::OpenPeek { id } => {
            let (item_opt, pal_rect) = {
                let c = bundle.core.borrow();
                let it = c.storage.get_clip(id).ok().flatten();
                let pr = bundle
                    .palette
                    .as_ref()
                    .map(|p| p.window_rect_px())
                    .unwrap_or_default();
                (it, pr)
            };
            if let Some(item) = item_opt {
                if let Ok(peek) = bundle.ensure_peek() {
                    peek.show_preview(item, pal_rect);
                }
            }
        }
        AppEvent::SyncPeek { id } => {
            let previewing = bundle
                .peek
                .as_ref()
                .map(|p| p.is_previewing())
                .unwrap_or(false);
            if !previewing {
                return;
            }
            let (item_opt, pal_rect) = {
                let c = bundle.core.borrow();
                let it = c.storage.get_clip(id).ok().flatten();
                let pr = bundle
                    .palette
                    .as_ref()
                    .map(|p| p.window_rect_px())
                    .unwrap_or_default();
                (it, pr)
            };
            if let Some(item) = item_opt {
                if let Some(peek) = bundle.peek.as_mut() {
                    peek.show_preview(item, pal_rect);
                }
            }
        }
        AppEvent::ClosePeek => {
            if let Some(peek) = bundle.peek.as_mut() {
                peek.hide();
            }
        }
        AppEvent::OpenEditClip { id } => {
            let (item_opt, pal_rect) = {
                let c = bundle.core.borrow();
                let it = c.storage.get_clip(id).ok().flatten();
                let pr = bundle
                    .palette
                    .as_ref()
                    .map(|p| p.window_rect_px())
                    .unwrap_or_default();
                (it, pr)
            };
            if let Some(item) = item_opt {
                if item.kind == ClipKind::Text {
                    let initial = item.text_content.unwrap_or_default();
                    let cat = item.collection;
                    if let Ok(peek) = bundle.ensure_peek() {
                        peek.show_editor(Some(item.id), &initial, cat, pal_rect);
                    }
                }
            }
        }
        AppEvent::OpenNewSnippet { category } => {
            let pal_rect = bundle
                .palette
                .as_ref()
                .map(|p| p.window_rect_px())
                .unwrap_or_default();
            if let Ok(peek) = bundle.ensure_peek() {
                peek.show_editor(None, "", category, pal_rect);
            }
        }
        AppEvent::ClearQueue => {
            let _ = bundle.core.borrow().storage.clear_queue();
            bundle.refresh_palette_if_visible(true);
            bundle.show_toast(Some("Queue"), "Cleared", 1200);
        }
        AppEvent::PasteAllQueue => {
            let (items, sep, blobs_dir, msg_hwnd) = {
                let c = bundle.core.borrow();
                let list = c.storage.list_queue().unwrap_or_default();
                let _ = c.storage.clear_queue();
                (
                    list,
                    c.settings.queue_join_separator.clone(),
                    c.storage.paths().blobs_dir.clone(),
                    c.msg_hwnd,
                )
            };
            if items.is_empty() {
                return;
            }
            let own_pid = OWN_PID.load(Ordering::Relaxed);
            let target = last_external_hwnd();
            let all_text_like = items.iter().all(|it| it.kind != ClipKind::Image);
            if all_text_like {
                let merged: Vec<String> = items
                    .iter()
                    .filter_map(|it| it.plain_text_for_merge())
                    .map(|s| transform::expand_snippet_tokens(&s))
                    .collect();
                let joined = merged.join(&sep);
                if write_text_to_clipboard(msg_hwnd, &joined, None).is_ok() {
                    if paste_into_target(target, own_pid) {
                        bundle.show_toast(
                            Some("Pasted All"),
                            &format!("{} items merged", items.len()),
                            1600,
                        );
                    } else {
                        bundle.show_toast(
                            Some("Copied All"),
                            &format!("{} items merged — press Ctrl+V", items.len()),
                            1600,
                        );
                    }
                }
            } else {
                // Mixed queue containing images: paste sequentially with gentle spacing.
                let count = items.len();
                for item in &items {
                    if write_clip_to_clipboard(msg_hwnd, item, &blobs_dir, false).is_ok() {
                        let _ = paste_into_target(target, own_pid);
                        std::thread::sleep(Duration::from_millis(90));
                    }
                }
                bundle.show_toast(
                    Some("Pasted All"),
                    &format!("{count} items pasted in order"),
                    1600,
                );
            }
            bundle.refresh_palette_if_visible(true);
        }
        AppEvent::TogglePause => {
            let (paused, edge_enabled) = {
                let mut c = bundle.core.borrow_mut();
                c.settings.pause_capture = !c.settings.pause_capture;
                let p = c.settings.pause_capture;
                let e = c.settings.edge_drop_enabled;
                let _ = save_settings(&c.storage.paths().settings_path, &c.settings);
                (p, e)
            };
            bundle.edge_drop.set_enabled(edge_enabled && !paused);
            if let Some(palette) = bundle.palette.as_mut() {
                palette.set_paused(paused);
            }
            bundle.show_toast(
                Some(if paused { "Paused" } else { "Active" }),
                if paused {
                    "Clipboard capture paused"
                } else {
                    "Clipboard capture resumed"
                },
                1600,
            );
        }
        AppEvent::ToggleStartup => {
            let next = !bundle.core.borrow().settings.start_with_windows;
            if set_startup_enabled(next).is_ok() {
                {
                    let mut c = bundle.core.borrow_mut();
                    c.settings.start_with_windows = next;
                    let _ = save_settings(&c.storage.paths().settings_path, &c.settings);
                }
                bundle.show_toast(
                    Some("Startup"),
                    if next {
                        "Will start with Windows"
                    } else {
                        "Removed from Windows startup"
                    },
                    1600,
                );
            }
        }
        AppEvent::ClearUnpinned => {
            let res = bundle.core.borrow().storage.clear_unpinned();
            if let Ok(n) = res {
                bundle.refresh_palette_if_visible(false);
                bundle.show_toast(
                    Some("Cleared"),
                    &format!("Removed {n} unpinned item{}", if n == 1 { "" } else { "s" }),
                    1600,
                );
            }
        }
        AppEvent::OcrReady { id, text } => {
            let _ = bundle.core.borrow().storage.update_ocr_text(id, &text);
            bundle.refresh_palette_if_visible(true);
        }
        AppEvent::TrimMemory => {
            bundle.core.borrow().storage.shrink_memory();
            trim_working_set();
        }
        AppEvent::ExitApp => unsafe {
            PostQuitMessage(0);
        },
    }
}

fn handle_snip_completed(bundle: &mut UiBundle, req: SnipRequest) {
    let (msg_hwnd, max_unpinned, auto_ocr) = {
        let c = bundle.core.borrow();
        (
            c.msg_hwnd,
            c.settings.max_unpinned_items,
            c.settings.auto_ocr_images,
        )
    };

    if req.action == SnipAction::CopyOcrText {
        // Run offline WinRT OCR right away on the cropped BGRA region.
        let ocr_result = {
            let _rt = WinRtInitGuard::multithreaded();
            ocr::recognize_bgra(&req.bgra, req.width, req.height)
        };
        match ocr_result {
            Ok(text) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    bundle.show_toast(Some("OCR"), "No readable text found in region", 2000);
                    return;
                }
                let _ = write_text_to_clipboard(msg_hwnd, trimmed, None);
                let _ = bundle.core.borrow().storage.insert_clip(
                    &NewClip {
                        payload: NewClipPayload::Text {
                            text: trimmed.to_string(),
                            html: None,
                        },
                        source_app: Some("Screen OCR".to_string()),
                        source_title: None,
                        pinned: false,
                        ocr_text: None,
                    },
                    max_unpinned,
                );
                let preview = crate::model::truncate_chars(&trimmed.replace('\n', " "), 40);
                bundle.show_toast(Some("OCR Copied"), &preview, 2000);
            }
            Err(err) => {
                bundle.show_toast(Some("OCR Error"), &err, 2400);
            }
        }
        trim_working_set();
        return;
    }

    let rgba = bgra_to_rgba(&req.bgra);
    let Ok((full_png, thumb_png)) = make_image_pair_from_rgba(&rgba, req.width, req.height) else {
        bundle.show_toast(Some("Snip Error"), "Failed to encode PNG", 2000);
        return;
    };

    let _ = write_image_to_clipboard(msg_hwnd, &full_png);

    let pinned = req.action == SnipAction::SaveImage;
    let out = bundle.core.borrow().storage.insert_clip(
        &NewClip {
            payload: NewClipPayload::Image {
                png_bytes: full_png.clone(),
                thumb_png_bytes: thumb_png,
                width: req.width,
                height: req.height,
            },
            source_app: Some("Screen Snip".to_string()),
            source_title: Some(format!("{}×{}", req.width, req.height)),
            pinned,
            ocr_text: None,
        },
        max_unpinned,
    );

    if let Ok(outcome) = out {
        if auto_ocr && outcome.needs_ocr {
            submit_ocr(&bundle.core, outcome.id, full_png);
        }
        match req.action {
            SnipAction::CopyImage => {
                bundle.show_toast(
                    Some("Snipped"),
                    &format!("{}×{} image copied", req.width, req.height),
                    1600,
                );
            }
            SnipAction::SaveImage => {
                bundle.show_toast(
                    Some("Saved"),
                    &format!("{}×{} saved to Vault", req.width, req.height),
                    1800,
                );
            }
            SnipAction::QueueImage => {
                let res = bundle.core.borrow().storage.enqueue(outcome.id);
                if let Ok(qlen) = res {
                    bundle.show_toast(
                        Some(&format!("Queue {qlen}")),
                        &format!("{}×{} image queued", req.width, req.height),
                        1600,
                    );
                }
            }
            SnipAction::CopyOcrText => {}
        }
    }
}

fn handle_hotkey(bundle: &mut UiBundle, id: i32) {
    match id {
        HK_PALETTE => handle_event(bundle, AppEvent::OpenPalette),
        HK_SNIP => handle_event(bundle, AppEvent::StartSnip),
        HK_QUEUE_COPY => {
            bundle.core.borrow_mut().queue_capture_until =
                Some(Instant::now() + Duration::from_millis(1200));
            trigger_copy_in_foreground();
        }
        HK_QUEUE_PASTE => {
            let popped = {
                let c = bundle.core.borrow();
                let res = c.storage.pop_queue().ok().flatten();
                (res, c.storage.paths().blobs_dir.clone(), c.msg_hwnd)
            };
            let (Some((item, remaining)), blobs_dir, msg_hwnd) = popped else {
                bundle.show_toast(Some("Queue"), "Empty — Ctrl+Shift+C to add items", 1500);
                return;
            };
            if write_clip_to_clipboard(msg_hwnd, &item, &blobs_dir, false).is_ok() {
                unsafe {
                    let fg = GetForegroundWindow();
                    restore_focus_and_paste(fg);
                }
                let tag = if remaining == 0 {
                    "Done".to_string()
                } else {
                    format!("{remaining} left")
                };
                bundle.show_toast(
                    Some(&tag),
                    &format!("Pasted: {}", item.toast_label()),
                    1400,
                );
                bundle.refresh_palette_if_visible(true);
            }
        }
        _ => {}
    }
}

fn drain_events(bundle: &mut UiBundle) {
    loop {
        match bundle.event_rx.try_recv() {
            Ok(evt) => handle_event(bundle, evt),
            Err(_) => break,
        }
    }
}

unsafe extern "system" fn msg_wndproc(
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
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut UiBundle;
    if !ptr.is_null() {
        let bundle = &mut *ptr;
        match msg {
            WM_CLIPBOARDUPDATE => {
                handle_clipboard_update(bundle, false);
                return LRESULT(0);
            }
            WM_TIMER if wparam.0 == TIMER_CLIP_RETRY => {
                unsafe {
                    let _ = KillTimer(hwnd, TIMER_CLIP_RETRY);
                }
                handle_clipboard_update(bundle, true);
                return LRESULT(0);
            }
            WM_HOTKEY => {
                handle_hotkey(bundle, wparam.0 as i32);
                return LRESULT(0);
            }
            WM_APP_EVENT => {
                drain_events(bundle);
                return LRESULT(0);
            }
            WM_EDGE_ARM => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                bundle.edge_drop.arm(x, y);
                return LRESULT(0);
            }
            WM_EDGE_DISARM => {
                bundle.edge_drop.disarm();
                return LRESULT(0);
            }
            WM_SETTINGCHANGE => {
                let theme = Theme::detect();
                bundle.theme = theme;
                bundle.edge_drop.set_theme(theme);
                if let Some(palette) = bundle.palette.as_mut() {
                    palette.set_theme(theme);
                }
                if let Some(peek) = bundle.peek.as_mut() {
                    peek.set_theme(theme);
                }
                if let Some(snip) = bundle.snip.as_mut() {
                    snip.set_theme(theme);
                }
                if let Some(toast) = bundle.toast.as_mut() {
                    toast.set_theme(theme);
                }
                return LRESULT(0);
            }
            WM_TRAYICON => {
                let event = (lparam.0 & 0xFFFF) as u32;
                if event == WM_LBUTTONDBLCLK {
                    handle_event(bundle, AppEvent::OpenPalette);
                } else if event == WM_RBUTTONUP {
                    let (paused, startup, edge_drop) = {
                        let c = bundle.core.borrow();
                        (
                            c.settings.pause_capture,
                            c.settings.start_with_windows,
                            c.settings.edge_drop_enabled,
                        )
                    };
                    if let Some(cmd) = bundle.tray.show_context_menu(paused, startup, edge_drop) {
                        match cmd {
                            ID_TRAY_OPEN => handle_event(bundle, AppEvent::OpenPalette),
                            ID_TRAY_SNIP => handle_event(bundle, AppEvent::StartSnip),
                            ID_TRAY_EDGE_DROP => handle_event(bundle, AppEvent::ToggleEdgeDrop),
                            ID_TRAY_PAUSE => handle_event(bundle, AppEvent::TogglePause),
                            ID_TRAY_STARTUP => handle_event(bundle, AppEvent::ToggleStartup),
                            ID_TRAY_CLEAR_UNPINNED => handle_event(bundle, AppEvent::ClearUnpinned),
                            ID_TRAY_QUIT => handle_event(bundle, AppEvent::ExitApp),
                            _ => {}
                        }
                    }
                }
                return LRESULT(0);
            }
            WM_CLOSE | WM_DESTROY => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
