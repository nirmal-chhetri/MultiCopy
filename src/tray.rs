use windows::core::PCWSTR;
use windows::Win32::Foundation::{HANDLE, HWND, POINT};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    GetSystemMetrics, LoadImageW, SetForegroundWindow, TrackPopupMenu, HICON, ICONINFO,
    IMAGE_ICON, LR_DEFAULTCOLOR, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, SM_CXICON,
    SM_CXSMICON, SM_CYICON, SM_CYSMICON, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_APP,
};

pub const WM_TRAYICON: u32 = WM_APP + 10;

pub const ID_TRAY_OPEN: usize = 1001;
pub const ID_TRAY_SNIP: usize = 1002;
pub const ID_TRAY_PAUSE: usize = 1003;
pub const ID_TRAY_STARTUP: usize = 1004;
pub const ID_TRAY_CLEAR_UNPINNED: usize = 1005;
pub const ID_TRAY_QUIT: usize = 1006;
pub const ID_TRAY_EDGE_DROP: usize = 1007;

pub struct TrayIcon {
    hwnd: HWND,
    hicon: HICON,
    added: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND) -> Self {
        let hicon = load_app_icon(true);
        let mut tray = Self {
            hwnd,
            hicon,
            added: false,
        };
        tray.add();
        tray
    }

    fn add(&mut self) {
        unsafe {
            let mut nid = NOTIFYICONDATAW::default();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = self.hwnd;
            nid.uID = 1;
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = WM_TRAYICON;
            nid.hIcon = self.hicon;

            let tip: Vec<u16> = "MultiCopy — Alt+V Palette · Alt+Shift+S Snip\0"
                .encode_utf16()
                .collect();
            let len = tip.len().min(nid.szTip.len());
            nid.szTip[..len].copy_from_slice(&tip[..len]);

            if Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                self.added = true;
            }
        }
    }

    pub fn show_context_menu(
        &self,
        paused: bool,
        startup_enabled: bool,
        edge_drop_enabled: bool,
    ) -> Option<usize> {
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            append_item(menu, ID_TRAY_OPEN, "Open MultiCopy\tAlt+V", None);
            append_item(menu, ID_TRAY_SNIP, "Snip Screen / OCR\tAlt+Shift+S", None);
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            append_item(
                menu,
                ID_TRAY_EDGE_DROP,
                "Right-Edge Drop Zone",
                Some(edge_drop_enabled),
            );
            append_item(menu, ID_TRAY_PAUSE, "Pause Capture", Some(paused));
            append_item(
                menu,
                ID_TRAY_STARTUP,
                "Start with Windows",
                Some(startup_enabled),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            append_item(menu, ID_TRAY_CLEAR_UNPINNED, "Clear Unpinned History", None);
            append_item(menu, ID_TRAY_QUIT, "Quit", None);

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);

            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);

            if cmd.0 != 0 {
                Some(cmd.0 as usize)
            } else {
                None
            }
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        unsafe {
            if self.added {
                let mut nid = NOTIFYICONDATAW::default();
                nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                nid.hWnd = self.hwnd;
                nid.uID = 1;
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            if !self.hicon.is_invalid() {
                let _ = DestroyIcon(self.hicon);
            }
        }
    }
}

unsafe fn append_item(
    menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
    id: usize,
    label: &str,
    checked: Option<bool>,
) {
    let wide: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
    let mut flags = MF_STRING;
    if let Some(c) = checked {
        flags |= if c { MF_CHECKED } else { MF_UNCHECKED };
    }
    let _ = AppendMenuW(menu, flags, id, PCWSTR(wide.as_ptr()));
}

/// Loads the embedded PE application icon resource (ID 1), falling back to a procedural icon.
pub fn load_app_icon(small: bool) -> HICON {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let (cx, cy) = if small {
            (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON))
        } else {
            (GetSystemMetrics(SM_CXICON), GetSystemMetrics(SM_CYICON))
        };
        if let Ok(handle) = LoadImageW(
            hinst,
            PCWSTR(1usize as *const u16),
            IMAGE_ICON,
            cx,
            cy,
            LR_DEFAULTCOLOR,
        ) {
            if !handle.is_invalid() {
                return HICON(handle.0);
            }
        }
        let _ = HANDLE::default();
        build_app_icon()
    }
}

/// Generates a minimal 32x32 fallback icon in memory if PE resource 1 is unavailable.
fn build_app_icon() -> HICON {
    let size = 32usize;
    let mut bgra = vec![0u8; size * size * 4];

    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;

            // Back rounded card (subtle slate-blue)
            let back = in_round_rect(fx, fy, 10.0, 4.0, 29.0, 23.0, 4.5);
            // Front rounded card (crisp bright slate-white)
            let front = in_round_rect(fx, fy, 3.0, 9.0, 22.0, 28.0, 4.5);

            // Inner minimalist lines representing copied items
            let line1 = fx >= 7.0 && fx <= 18.0 && fy >= 14.5 && fy <= 16.5;
            let line2 = fx >= 7.0 && fx <= 15.0 && fy >= 19.5 && fy <= 21.5;

            let i = (y * size + x) * 4;
            if front {
                if line1 || line2 {
                    // Deep slate ink
                    bgra[i] = 46;
                    bgra[i + 1] = 36;
                    bgra[i + 2] = 28;
                    bgra[i + 3] = 255;
                } else {
                    // Crisp off-white card
                    bgra[i] = 252;
                    bgra[i + 1] = 249;
                    bgra[i + 2] = 245;
                    bgra[i + 3] = 255;
                }
            } else if back {
                // Cool slate-blue accent card
                bgra[i] = 246;
                bgra[i + 1] = 160;
                bgra[i + 2] = 90;
                bgra[i + 3] = 245;
            }
        }
    }

    let mask = vec![0u8; (size * size) / 8];
    unsafe {
        let color_bmp = CreateBitmap(
            size as i32,
            size as i32,
            1,
            32,
            Some(bgra.as_ptr() as *const _),
        );
        let mask_bmp = CreateBitmap(
            size as i32,
            size as i32,
            1,
            1,
            Some(mask.as_ptr() as *const _),
        );
        let icon_info = ICONINFO {
            fIcon: windows::Win32::Foundation::BOOL(1),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&icon_info).unwrap_or_default();
        let _ = DeleteObject(color_bmp);
        let _ = DeleteObject(mask_bmp);
        icon
    }
}

fn in_round_rect(x: f32, y: f32, left: f32, top: f32, right: f32, bottom: f32, r: f32) -> bool {
    if x < left || x > right || y < top || y > bottom {
        return false;
    }
    let cx = if x < left + r {
        left + r
    } else if x > right - r {
        right - r
    } else {
        x
    };
    let cy = if y < top + r {
        top + r
    } else if y > bottom - r {
        bottom - r
    } else {
        y
    };
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy <= r * r
}
