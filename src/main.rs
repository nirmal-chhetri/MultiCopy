#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod capture;
mod clipboard;
mod config;
mod model;
mod ocr;
mod storage;
mod theme;
mod tray;
mod ui;

use crate::capture::{bgra_to_rgba, make_image_pair_from_rgba};
use crate::clipboard::{
    read_current_clipboard, restore_focus_and_paste, should_ignore_recent_self_write,
    trigger_copy_in_foreground, write_clip_to_clipboard, write_image_to_clipboard,
    write_text_to_clipboard,
};
use crate::config::{load_settings, save_settings, set_startup_enabled, AppPaths, Settings};
use crate::model::{AppEvent, ClipKind, NewClip, NewClipPayload, SnipAction, SnipRequest};
use crate::ocr::WinRtInitGuard;
use crate::storage::Storage;
use crate::theme::Theme;
use crate::tray::{
    TrayIcon, ID_TRAY_CLEAR_UNPINNED, ID_TRAY_OPEN, ID_TRAY_PAUSE, ID_TRAY_QUIT, ID_TRAY_SNIP,
    ID_TRAY_STARTUP, WM_TRAYICON,
};
use crate::ui::d2d::D2dContext;
use crate::ui::palette::PaletteWindow;
use crate::ui::snip_overlay::SnipOverlay;
use crate::ui::toast::ToastWindow;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetForegroundWindow, GetMessageW,
    GetWindowLongPtrW, PostMessageW, PostQuitMessage, RegisterClassW, SetWindowLongPtrW,
    TranslateMessage, CREATESTRUCTW, GWLP_USERDATA, HWND_MESSAGE, MSG, WM_APP,
    WM_CLIPBOARDUPDATE, WM_CREATE, WM_DESTROY, WM_HOTKEY, WM_LBUTTONDBLCLK, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WNDCLASSW,
};

const MSG_CLASS: &str = "MultiCopyMessageWindow";
const WM_APP_EVENT: u32 = WM_APP + 1;

const HK_PALETTE: i32 = 1; // Alt+V
const HK_QUEUE_COPY: i32 = 2; // Ctrl+Shift+C
const HK_QUEUE_PASTE: i32 = 3; // Ctrl+Shift+V
const HK_SNIP: i32 = 4; // Alt+Shift+S

struct OcrJob {
    clip_id: i64,
    png_bytes: Vec<u8>,
}

struct AppCore {
    msg_hwnd: HWND,
    storage: Storage,
    settings: Settings,
    prev_hwnd: HWND,
    queue_capture_until: Option<Instant>,
    ocr_tx: Sender<OcrJob>,
}

struct UiBundle {
    core: Rc<RefCell<AppCore>>,
    event_rx: Receiver<AppEvent>,
    palette: Box<PaletteWindow>,
    snip: Box<SnipOverlay>,
    toast: Box<ToastWindow>,
    tray: TrayIcon,
}

fn main() {
    unsafe {
        // Must be called before creating any window so coordinates and acrylic render sharp at any DPI.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        // Single-instance guard.
        let mutex_name: Vec<u16> = "Global\\MultiCopy_SingleInstance_v1\0"
            .encode_utf16()
            .collect();
        let _mutex = CreateMutexW(None, true, PCWSTR(mutex_name.as_ptr()));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }

        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    if let Err(_err) = run_app() {
        #[cfg(debug_assertions)]
        eprintln!("MultiCopy error: {_err}");
    }

    unsafe {
        CoUninitialize();
    }
}

fn run_app() -> Result<(), String> {
    let paths = AppPaths::default_dirs();
    let settings = load_settings(&paths.settings_path);
    let storage = Storage::open(paths.clone())?;
    let theme = Theme::detect();
    let d2d = Rc::new(D2dContext::new()?);

    let (event_tx, event_rx) = mpsc::channel::<AppEvent>();
    let (ocr_tx, ocr_rx) = mpsc::channel::<OcrJob>();

    // Hidden message-only window owns clipboard listener, global hotkeys, and tray icon.
    let msg_hwnd = create_message_window()?;

    let core = Rc::new(RefCell::new(AppCore {
        msg_hwnd,
        storage,
        settings,
        prev_hwnd: HWND::default(),
        queue_capture_until: None,
        ocr_tx,
    }));

    // Background offline WinRT OCR worker thread (sleeps with 0% CPU when idle).
    {
        let bg_tx = event_tx.clone();
        let notify_hwnd = msg_hwnd.0 as isize;
        std::thread::Builder::new()
            .name("multicopy-ocr".to_string())
            .spawn(move || {
                let _rt = WinRtInitGuard::multithreaded();
                while let Ok(job) = ocr_rx.recv() {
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
            })
            .map_err(|e| format!("spawn ocr thread: {e}"))?;
    }

    let palette_event_tx = event_tx.clone();
    let palette_query_core = Rc::clone(&core);
    let mut palette = PaletteWindow::new(
        Rc::clone(&d2d),
        paths.thumbs_dir.clone(),
        theme,
        Box::new(move |evt| {
            let _ = palette_event_tx.send(evt);
            unsafe {
                let hwnd = palette_query_core_hwnd(msg_hwnd);
                let _ = PostMessageW(hwnd, WM_APP_EVENT, WPARAM(0), LPARAM(0));
            }
        }),
        Box::new(move |tab, search| {
            let c = palette_query_core.borrow();
            let items = c.storage.query_clips(tab, search, 200).unwrap_or_default();
            let counts = c.storage.total_counts();
            (items, counts)
        }),
    )?;
    palette.set_paused(core.borrow().settings.pause_capture);

    let snip_event_tx = event_tx.clone();
    let snip_notify_hwnd = msg_hwnd;
    let snip = SnipOverlay::new(
        Rc::clone(&d2d),
        theme,
        Box::new(move |req| {
            let _ = snip_event_tx.send(AppEvent::SnipCompleted(req));
            unsafe {
                let _ = PostMessageW(snip_notify_hwnd, WM_APP_EVENT, WPARAM(0), LPARAM(0));
            }
        }),
    )?;

    let toast = ToastWindow::new(Rc::clone(&d2d), theme)?;
    let tray = TrayIcon::new(msg_hwnd);

    let mut bundle = Box::new(UiBundle {
        core,
        event_rx,
        palette,
        snip,
        toast,
        tray,
    });

    unsafe {
        SetWindowLongPtrW(msg_hwnd, GWLP_USERDATA, bundle.as_mut() as *mut UiBundle as isize);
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

    bundle
        .toast
        .show(Some("Ready"), "Alt+V Palette · Alt+Shift+S Snip", 2400);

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
        SetWindowLongPtrW(msg_hwnd, GWLP_USERDATA, 0);
    }

    Ok(())
}

fn palette_query_core_hwnd(h: HWND) -> HWND {
    h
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

fn handle_clipboard_update(bundle: &mut UiBundle) {
    if should_ignore_recent_self_write() {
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

    let Ok(Some(new_clip)) = read_current_clipboard(msg_hwnd) else {
        return;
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
        c.storage.insert_clip(&new_clip, max_unpinned)
    };

    let Ok(out) = outcome else {
        return;
    };

    if out.needs_ocr {
        if let Some(png_bytes) = image_png_for_ocr {
            let _ = bundle.core.borrow().ocr_tx.send(OcrJob {
                clip_id: out.id,
                png_bytes,
            });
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
            bundle.toast.show(Some(&tag), &item.toast_label(), 1600);
        }
    }

    if bundle.palette.is_visible() {
        bundle.palette.refresh_data(true);
    }
}

fn handle_event(bundle: &mut UiBundle, event: AppEvent) {
    match event {
        AppEvent::OpenPalette => {
            if bundle.palette.is_visible() {
                bundle.palette.hide();
            } else {
                unsafe {
                    let fg = GetForegroundWindow();
                    if fg != bundle.palette.hwnd() {
                        bundle.core.borrow_mut().prev_hwnd = fg;
                    }
                }
                bundle.palette.show_near_cursor();
            }
        }
        AppEvent::StartSnip => {
            bundle.palette.hide();
            bundle.toast.hide();
            // Small pause lets acrylic palette disappear cleanly before capturing screen pixels.
            std::thread::sleep(Duration::from_millis(60));
            if let Err(err) = bundle.snip.start() {
                bundle.toast.show(Some("Snip Error"), &err, 2200);
            }
        }
        AppEvent::SnipCompleted(req) => handle_snip_completed(bundle, req),
        AppEvent::PasteClip { id, plain_text } => {
            let (clip_opt, blobs_dir, msg_hwnd, prev_hwnd) = {
                let c = bundle.core.borrow();
                let item = c.storage.get_clip(id).ok().flatten();
                let _ = c.storage.record_paste(id);
                (
                    item,
                    c.storage.paths().blobs_dir.clone(),
                    c.msg_hwnd,
                    c.prev_hwnd,
                )
            };
            if let Some(item) = clip_opt {
                if write_clip_to_clipboard(msg_hwnd, &item, &blobs_dir, plain_text).is_ok() {
                    restore_focus_and_paste(prev_hwnd);
                }
            }
        }
        AppEvent::TogglePin { id } => {
            if let Ok(pinned) = bundle.core.borrow().storage.toggle_pin(id) {
                if bundle.palette.is_visible() {
                    bundle.palette.refresh_data(true);
                }
                let msg = if pinned {
                    "Saved to Vault"
                } else {
                    "Removed from Vault"
                };
                bundle.toast.show(Some(if pinned { "Saved" } else { "Unpinned" }), msg, 1300);
            }
        }
        AppEvent::ToggleQueue { id } => {
            if let Ok((added, len)) = bundle.core.borrow().storage.toggle_queue(id) {
                if bundle.palette.is_visible() {
                    bundle.palette.refresh_data(true);
                }
                let tag = format!("Queue {len}");
                let msg = if added {
                    "Added to paste queue"
                } else {
                    "Removed from queue"
                };
                bundle.toast.show(Some(&tag), msg, 1300);
            }
        }
        AppEvent::DeleteClip { id } => {
            let _ = bundle.core.borrow().storage.delete_clip(id);
            if bundle.palette.is_visible() {
                bundle.palette.refresh_data(true);
            }
        }
        AppEvent::ClearQueue => {
            let _ = bundle.core.borrow().storage.clear_queue();
            if bundle.palette.is_visible() {
                bundle.palette.refresh_data(true);
            }
            bundle.toast.show(Some("Queue"), "Cleared", 1200);
        }
        AppEvent::PasteAllQueue => {
            let (items, sep, blobs_dir, msg_hwnd, prev_hwnd) = {
                let c = bundle.core.borrow();
                let list = c.storage.list_queue().unwrap_or_default();
                let _ = c.storage.clear_queue();
                (
                    list,
                    c.settings.queue_join_separator.clone(),
                    c.storage.paths().blobs_dir.clone(),
                    c.msg_hwnd,
                    c.prev_hwnd,
                )
            };
            if items.is_empty() {
                return;
            }
            let all_text_like = items.iter().all(|it| it.kind != ClipKind::Image);
            if all_text_like {
                let merged: Vec<String> = items
                    .iter()
                    .filter_map(|it| it.plain_text_for_merge())
                    .collect();
                let joined = merged.join(&sep);
                if write_text_to_clipboard(msg_hwnd, &joined, None).is_ok() {
                    restore_focus_and_paste(prev_hwnd);
                    bundle
                        .toast
                        .show(Some("Pasted All"), &format!("{} items merged", items.len()), 1600);
                }
            } else {
                // Mixed queue containing images: paste sequentially with gentle spacing.
                let count = items.len();
                for item in &items {
                    if write_clip_to_clipboard(msg_hwnd, item, &blobs_dir, false).is_ok() {
                        restore_focus_and_paste(prev_hwnd);
                        std::thread::sleep(Duration::from_millis(90));
                    }
                }
                bundle
                    .toast
                    .show(Some("Pasted All"), &format!("{count} items pasted in order"), 1600);
            }
        }
        AppEvent::TogglePause => {
            let paused = {
                let mut c = bundle.core.borrow_mut();
                c.settings.pause_capture = !c.settings.pause_capture;
                let p = c.settings.pause_capture;
                let _ = save_settings(&c.storage.paths().settings_path, &c.settings);
                p
            };
            bundle.palette.set_paused(paused);
            bundle.toast.show(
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
                let mut c = bundle.core.borrow_mut();
                c.settings.start_with_windows = next;
                let _ = save_settings(&c.storage.paths().settings_path, &c.settings);
                bundle.toast.show(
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
            if let Ok(n) = bundle.core.borrow().storage.clear_unpinned() {
                bundle.palette.refresh_data(false);
                bundle.toast.show(
                    Some("Cleared"),
                    &format!("Removed {n} unpinned item{}", if n == 1 { "" } else { "s" }),
                    1600,
                );
            }
        }
        AppEvent::OcrReady { id, text } => {
            let _ = bundle.core.borrow().storage.update_ocr_text(id, &text);
            if bundle.palette.is_visible() {
                bundle.palette.refresh_data(true);
            }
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
        match ocr::recognize_bgra(&req.bgra, req.width, req.height) {
            Ok(text) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    bundle
                        .toast
                        .show(Some("OCR"), "No readable text found in region", 2000);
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
                bundle.toast.show(Some("OCR Copied"), &preview, 2000);
            }
            Err(err) => {
                bundle.toast.show(Some("OCR Error"), &err, 2400);
            }
        }
        return;
    }

    let rgba = bgra_to_rgba(&req.bgra);
    let Ok((full_png, thumb_png)) = make_image_pair_from_rgba(&rgba, req.width, req.height) else {
        bundle.toast.show(Some("Snip Error"), "Failed to encode PNG", 2000);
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
            let _ = bundle.core.borrow().ocr_tx.send(OcrJob {
                clip_id: outcome.id,
                png_bytes: full_png,
            });
        }
        match req.action {
            SnipAction::CopyImage => {
                bundle.toast.show(
                    Some("Snipped"),
                    &format!("{}×{} image copied", req.width, req.height),
                    1600,
                );
            }
            SnipAction::SaveImage => {
                bundle.toast.show(
                    Some("Saved"),
                    &format!("{}×{} saved to Vault", req.width, req.height),
                    1800,
                );
            }
            SnipAction::QueueImage => {
                if let Ok(qlen) = bundle.core.borrow().storage.enqueue(outcome.id) {
                    bundle.toast.show(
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
                bundle.toast.show(Some("Queue"), "Empty — Ctrl+Shift+C to add items", 1500);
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
                bundle
                    .toast
                    .show(Some(&tag), &format!("Pasted: {}", item.toast_label()), 1400);
                if bundle.palette.is_visible() {
                    bundle.palette.refresh_data(true);
                }
            }
        }
        _ => {}
    }
}

fn drain_events(bundle: &mut UiBundle) {
    loop {
        let next = bundle.event_rx.try_recv();
        match next {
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
                handle_clipboard_update(bundle);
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
            WM_SETTINGCHANGE => {
                let theme = Theme::detect();
                bundle.palette.set_theme(theme);
                bundle.snip.set_theme(theme);
                bundle.toast.set_theme(theme);
                return LRESULT(0);
            }
            WM_TRAYICON => {
                let event = (lparam.0 & 0xFFFF) as u32;
                if event == WM_LBUTTONDBLCLK {
                    handle_event(bundle, AppEvent::OpenPalette);
                } else if event == WM_RBUTTONUP {
                    let (paused, startup) = {
                        let c = bundle.core.borrow();
                        (c.settings.pause_capture, c.settings.start_with_windows)
                    };
                    if let Some(cmd) = bundle.tray.show_context_menu(paused, startup) {
                        match cmd {
                            ID_TRAY_OPEN => handle_event(bundle, AppEvent::OpenPalette),
                            ID_TRAY_SNIP => handle_event(bundle, AppEvent::StartSnip),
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
            WM_DESTROY => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
