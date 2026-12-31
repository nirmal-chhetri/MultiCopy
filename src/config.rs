use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ,
};

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const APP_VALUE_NAME: &str = "MultiCopy";

fn default_true() -> bool {
    true
}

fn default_palette_w() -> f32 {
    440.0
}

fn default_palette_h() -> f32 {
    480.0
}

fn default_categories() -> Vec<String> {
    vec![
        "Work".to_string(),
        "Links".to_string(),
        "Code".to_string(),
        "Social".to_string(),
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub max_unpinned_items: usize,
    pub auto_ocr_images: bool,
    pub pause_capture: bool,
    pub start_with_windows: bool,
    pub dedup_window_secs: i64,
    pub queue_join_separator: String,
    pub strip_formatting_on_paste: bool,
    #[serde(default = "default_true")]
    pub edge_drop_enabled: bool,
    #[serde(default)]
    pub palette_x: Option<i32>,
    #[serde(default)]
    pub palette_y: Option<i32>,
    #[serde(default = "default_palette_w")]
    pub palette_w: f32,
    #[serde(default = "default_palette_h")]
    pub palette_h: f32,
    #[serde(default = "default_categories")]
    pub categories: Vec<String>,
    #[serde(default = "default_true")]
    pub always_on_top: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_unpinned_items: 500,
            auto_ocr_images: true,
            pause_capture: false,
            start_with_windows: false,
            dedup_window_secs: 2,
            queue_join_separator: "\r\n".to_string(),
            strip_formatting_on_paste: false,
            edge_drop_enabled: true,
            palette_x: None,
            palette_y: None,
            palette_w: default_palette_w(),
            palette_h: default_palette_h(),
            categories: default_categories(),
            always_on_top: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub root: PathBuf,
    pub db_path: PathBuf,
    pub blobs_dir: PathBuf,
    pub thumbs_dir: PathBuf,
    pub settings_path: PathBuf,
}

impl AppPaths {
    pub fn default_dirs() -> Self {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        Self::from_root(base.join("MultiCopy"))
    }

    pub fn from_root(root: PathBuf) -> Self {
        let db_path = root.join("multicopy.db");
        let blobs_dir = root.join("blobs");
        let thumbs_dir = root.join("thumbs");
        let settings_path = root.join("settings.json");
        Self {
            root,
            db_path,
            blobs_dir,
            thumbs_dir,
            settings_path,
        }
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        fs::create_dir_all(&self.root)?;
        fs::create_dir_all(&self.blobs_dir)?;
        fs::create_dir_all(&self.thumbs_dir)?;
        Ok(())
    }

    pub fn blob_path(&self, rel: &str) -> PathBuf {
        self.blobs_dir.join(rel)
    }

    pub fn thumb_path(&self, rel: &str) -> PathBuf {
        self.thumbs_dir.join(rel)
    }
}

pub fn load_settings(path: &Path) -> Settings {
    let mut settings = fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Settings>(&s).ok())
        .unwrap_or_default();
    if settings.max_unpinned_items < 25 {
        settings.max_unpinned_items = 25;
    }
    if settings.queue_join_separator.is_empty() {
        settings.queue_join_separator = "\r\n".to_string();
    }
    if !settings.palette_w.is_finite() {
        settings.palette_w = default_palette_w();
    }
    if !settings.palette_h.is_finite() {
        settings.palette_h = default_palette_h();
    }
    settings.palette_w = settings.palette_w.clamp(360.0, 820.0);
    settings.palette_h = settings.palette_h.clamp(280.0, 900.0);
    settings.categories = sanitize_categories(settings.categories);
    settings.start_with_windows = is_startup_enabled();
    settings
}

pub fn sanitize_categories(raw: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in raw {
        let trimmed = item.trim();
        if trimmed.is_empty() || trimmed.chars().count() > 24 {
            continue;
        }
        if !out
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(trimmed))
        {
            out.push(trimmed.to_string());
        }
    }
    out
}

pub fn save_settings(path: &Path, settings: &Settings) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn is_startup_enabled() -> bool {
    unsafe {
        let subkey = wide_null(RUN_KEY);
        let value_name = wide_null(APP_VALUE_NAME);
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let mut data_len = 0u32;
        let status = RegQueryValueExW(
            hkey,
            PCWSTR(value_name.as_ptr()),
            None,
            None,
            None,
            Some(&mut data_len),
        );
        let _ = RegCloseKey(hkey);
        status.is_ok() && data_len > 0
    }
}

pub fn set_startup_enabled(enabled: bool) -> Result<(), String> {
    unsafe {
        let subkey = wide_null(RUN_KEY);
        let value_name = wide_null(APP_VALUE_NAME);
        let mut hkey = HKEY::default();
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
        .ok()
        .map_err(|e| format!("RegOpenKeyExW failed: {e}"))?;

        let result = if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("current_exe failed: {e}"))?;
            let quoted = format!("\"{}\"", exe.display());
            let data = wide_null(&quoted);
            let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
            RegSetValueExW(hkey, PCWSTR(value_name.as_ptr()), 0, REG_SZ, Some(bytes))
                .ok()
                .map_err(|e| format!("RegSetValueExW failed: {e}"))
        } else {
            let _ = RegDeleteValueW(hkey, PCWSTR(value_name.as_ptr()));
            Ok(())
        };
        let _ = RegCloseKey(hkey);
        result
    }
}
