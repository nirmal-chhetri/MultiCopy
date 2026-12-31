#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
    REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, MessageBoxW, PostMessageW, HWND_MESSAGE, MB_ICONERROR, MB_ICONINFORMATION,
    MB_OK, WM_CLOSE,
};

static APP_BYTES: &[u8] = include_bytes!("../../target/release/multicopy.exe");

const APP_VERSION: &str = "0.2.0";
const MSG_CLASS: &str = "MultiCopyMessageWindow";
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const UNINSTALL_KEY: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\MultiCopy";

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn find_running_msg_window() -> Option<HWND> {
    unsafe {
        let cls = wide_null(MSG_CLASS);
        FindWindowExW(HWND_MESSAGE, None, PCWSTR(cls.as_ptr()), PCWSTR::null())
            .ok()
            .filter(|h| !h.0.is_null())
    }
}

fn stop_running_instance() {
    if let Some(hwnd) = find_running_msg_window() {
        unsafe {
            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(50));
            if find_running_msg_window().is_none() {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(120));
    }
}

fn write_exe_with_retry(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = dest.with_extension("exe.tmp");
    let mut last_err = String::new();
    for attempt in 0..10 {
        match fs::write(&tmp, bytes).and_then(|_| fs::rename(&tmp, dest)) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = e.to_string();
                if attempt < 9 {
                    std::thread::sleep(Duration::from_millis(150));
                }
            }
        }
    }
    let _ = fs::remove_file(&tmp);
    Err(format!(
        "Could not write {} (close MultiCopy and try again): {last_err}",
        dest.display()
    ))
}

fn create_start_menu_shortcut(exe_path: &Path, install_dir: &Path) -> Result<(), String> {
    let appdata = std::env::var_os("APPDATA")
        .ok_or_else(|| "APPDATA environment variable not set".to_string())?;
    let programs_dir = PathBuf::from(appdata)
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs");
    fs::create_dir_all(&programs_dir).map_err(|e| format!("create Programs dir: {e}"))?;
    let lnk_path = programs_dir.join("MultiCopy.lnk");

    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("CoCreateInstance ShellLink: {e}"))?;

        let exe_w = wide_null(&exe_path.to_string_lossy());
        let dir_w = wide_null(&install_dir.to_string_lossy());
        let desc_w = wide_null("MultiCopy - Liquid Glass Clipboard Manager, Queue & OCR");

        link.SetPath(PCWSTR(exe_w.as_ptr()))
            .map_err(|e| format!("SetPath: {e}"))?;
        link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr()))
            .map_err(|e| format!("SetWorkingDirectory: {e}"))?;
        link.SetDescription(PCWSTR(desc_w.as_ptr()))
            .map_err(|e| format!("SetDescription: {e}"))?;
        link.SetIconLocation(PCWSTR(exe_w.as_ptr()), 0)
            .map_err(|e| format!("SetIconLocation: {e}"))?;

        let pf: IPersistFile = link.cast().map_err(|e| format!("cast IPersistFile: {e}"))?;
        let lnk_w = wide_null(&lnk_path.to_string_lossy());
        pf.Save(PCWSTR(lnk_w.as_ptr()), true)
            .map_err(|e| format!("IPersistFile::Save: {e}"))?;
    }
    Ok(())
}

unsafe fn set_reg_sz(hkey: HKEY, name: &str, value: &str) -> Result<(), String> {
    let name_w = wide_null(name);
    let data = wide_null(value);
    let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
    RegSetValueExW(hkey, PCWSTR(name_w.as_ptr()), 0, REG_SZ, Some(bytes))
        .ok()
        .map_err(|e| format!("RegSetValueExW({name}): {e}"))
}

unsafe fn set_reg_dword(hkey: HKEY, name: &str, value: u32) -> Result<(), String> {
    let name_w = wide_null(name);
    let bytes = value.to_le_bytes();
    RegSetValueExW(hkey, PCWSTR(name_w.as_ptr()), 0, REG_DWORD, Some(&bytes))
        .ok()
        .map_err(|e| format!("RegSetValueExW({name}): {e}"))
}

fn register_startup_and_uninstall(exe_path: &Path, install_dir: &Path) -> Result<(), String> {
    let exe_str = exe_path.to_string_lossy();
    let dir_str = install_dir.to_string_lossy();
    let quoted_exe = format!("\"{exe_str}\"");
    let uninstall_cmd = format!("\"{exe_str}\" --uninstall");
    let display_icon = format!("{exe_str},0");
    let est_kb = ((APP_BYTES.len() as u64 + 1023) / 1024).max(1) as u32;

    unsafe {
        let run_w = wide_null(RUN_KEY);
        let mut h_run = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(run_w.as_ptr()),
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut h_run,
            None,
        )
        .ok()
        .map_err(|e| format!("RegCreateKeyExW Run: {e}"))?;
        let run_res = set_reg_sz(h_run, "MultiCopy", &quoted_exe);
        let _ = RegCloseKey(h_run);
        run_res?;

        let uninst_w = wide_null(UNINSTALL_KEY);
        let mut h_un = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(uninst_w.as_ptr()),
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut h_un,
            None,
        )
        .ok()
        .map_err(|e| format!("RegCreateKeyExW Uninstall: {e}"))?;
        let res = (|| -> Result<(), String> {
            set_reg_sz(h_un, "DisplayName", "MultiCopy")?;
            set_reg_sz(h_un, "DisplayVersion", APP_VERSION)?;
            set_reg_sz(h_un, "Publisher", "Nirmal Chhetri")?;
            set_reg_sz(h_un, "DisplayIcon", &display_icon)?;
            set_reg_sz(h_un, "InstallLocation", &dir_str)?;
            set_reg_sz(h_un, "UninstallString", &uninstall_cmd)?;
            set_reg_dword(h_un, "NoModify", 1)?;
            set_reg_dword(h_un, "NoRepair", 1)?;
            set_reg_dword(h_un, "EstimatedSize", est_kb)?;
            Ok(())
        })();
        let _ = RegCloseKey(h_un);
        res?;
    }
    Ok(())
}

fn install() -> Result<(), String> {
    let local_appdata = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| "LOCALAPPDATA environment variable not set".to_string())?;
    let install_dir = PathBuf::from(local_appdata).join("MultiCopy");
    fs::create_dir_all(&install_dir).map_err(|e| format!("create install dir: {e}"))?;
    let exe_path = install_dir.join("MultiCopy.exe");

    stop_running_instance();
    write_exe_with_retry(&exe_path, APP_BYTES)?;
    create_start_menu_shortcut(&exe_path, &install_dir)?;
    register_startup_and_uninstall(&exe_path, &install_dir)?;

    let _ = std::process::Command::new(&exe_path)
        .current_dir(&install_dir)
        .spawn();

    Ok(())
}

fn show_msg(title: &str, text: &str, is_error: bool) {
    unsafe {
        let t = wide_null(title);
        let m = wide_null(text);
        let flags = if is_error {
            MB_OK | MB_ICONERROR
        } else {
            MB_OK | MB_ICONINFORMATION
        };
        let _ = MessageBoxW(None, PCWSTR(m.as_ptr()), PCWSTR(t.as_ptr()), flags);
    }
}

fn main() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    match install() {
        Ok(()) => show_msg(
            "MultiCopy Setup",
            "MultiCopy is installed and running!\n\n\
             • Press Alt+V anytime to open your clipboard\n\
             • Drag text, links, or images to the right screen edge to copy\n\
             • Drag any clip out into Discord, WhatsApp, email, or editors\n\
             • Press Alt+Shift+S to snip screen or extract text (OCR)\n\n\
             To uninstall anytime: Windows Settings → Apps → MultiCopy.",
            false,
        ),
        Err(err) => show_msg("MultiCopy Setup Failed", &err, true),
    }

    unsafe {
        CoUninitialize();
    }
}
