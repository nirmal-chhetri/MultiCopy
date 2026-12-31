use windows::core::PCWSTR;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Dwm::DwmGetColorizationColor;
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
};

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub is_dark: bool,
    pub surface_tint: D2D1_COLOR_F,
    pub card_bg: D2D1_COLOR_F,
    pub card_hover: D2D1_COLOR_F,
    pub card_selected: D2D1_COLOR_F,
    pub search_bg: D2D1_COLOR_F,
    pub tab_bg: D2D1_COLOR_F,
    pub tab_active_bg: D2D1_COLOR_F,
    pub border_hairline: D2D1_COLOR_F,
    pub border_strong: D2D1_COLOR_F,
    pub text_primary: D2D1_COLOR_F,
    pub text_secondary: D2D1_COLOR_F,
    pub text_muted: D2D1_COLOR_F,
    pub accent: D2D1_COLOR_F,
    pub accent_soft: D2D1_COLOR_F,
    pub accent_text: D2D1_COLOR_F,
    pub pin_color: D2D1_COLOR_F,
    pub danger_color: D2D1_COLOR_F,
    pub badge_bg: D2D1_COLOR_F,
    pub toast_bg: D2D1_COLOR_F,
    pub overlay_dim: D2D1_COLOR_F,
    pub toolbar_bg: D2D1_COLOR_F,
    pub scrim_shadow: D2D1_COLOR_F,
}

pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

pub fn with_alpha(c: D2D1_COLOR_F, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { a, ..c }
}

impl Theme {
    pub fn detect() -> Self {
        let is_dark = is_windows_dark_mode();
        let accent = read_accent_color().unwrap_or(if is_dark {
            rgba(96, 165, 250, 1.0) // calm muted sky blue
        } else {
            rgba(37, 99, 235, 1.0)
        });
        if is_dark {
            Self::dark(accent)
        } else {
            Self::light(accent)
        }
    }

    pub fn dark(accent: D2D1_COLOR_F) -> Self {
        Self {
            is_dark: true,
            // Semi-transparent slate over real DWM Acrylic backdrop
            surface_tint: rgba(20, 22, 26, 0.72),
            card_bg: rgba(255, 255, 255, 0.035),
            card_hover: rgba(255, 255, 255, 0.075),
            card_selected: rgba(255, 255, 255, 0.11),
            search_bg: rgba(255, 255, 255, 0.06),
            tab_bg: rgba(255, 255, 255, 0.045),
            tab_active_bg: rgba(255, 255, 255, 0.14),
            border_hairline: rgba(255, 255, 255, 0.09),
            border_strong: rgba(255, 255, 255, 0.18),
            text_primary: rgba(244, 246, 249, 0.96),
            text_secondary: rgba(196, 202, 212, 0.78),
            text_muted: rgba(148, 155, 168, 0.65),
            accent,
            accent_soft: with_alpha(accent, 0.22),
            accent_text: rgba(255, 255, 255, 0.98),
            pin_color: rgba(245, 184, 72, 0.95),
            danger_color: rgba(244, 108, 108, 0.92),
            badge_bg: rgba(255, 255, 255, 0.08),
            toast_bg: rgba(22, 24, 29, 0.84),
            overlay_dim: rgba(8, 10, 14, 0.48),
            toolbar_bg: rgba(24, 26, 32, 0.92),
            scrim_shadow: rgba(0, 0, 0, 0.35),
        }
    }

    pub fn light(accent: D2D1_COLOR_F) -> Self {
        Self {
            is_dark: false,
            surface_tint: rgba(248, 249, 251, 0.78),
            card_bg: rgba(0, 0, 0, 0.025),
            card_hover: rgba(0, 0, 0, 0.055),
            card_selected: rgba(0, 0, 0, 0.085),
            search_bg: rgba(255, 255, 255, 0.65),
            tab_bg: rgba(0, 0, 0, 0.045),
            tab_active_bg: rgba(255, 255, 255, 0.92),
            border_hairline: rgba(0, 0, 0, 0.08),
            border_strong: rgba(0, 0, 0, 0.16),
            text_primary: rgba(20, 22, 26, 0.96),
            text_secondary: rgba(65, 72, 84, 0.82),
            text_muted: rgba(112, 119, 132, 0.75),
            accent,
            accent_soft: with_alpha(accent, 0.16),
            accent_text: rgba(255, 255, 255, 0.98),
            pin_color: rgba(196, 132, 22, 0.95),
            danger_color: rgba(210, 56, 56, 0.92),
            badge_bg: rgba(0, 0, 0, 0.06),
            toast_bg: rgba(248, 249, 252, 0.88),
            overlay_dim: rgba(12, 14, 18, 0.44),
            toolbar_bg: rgba(248, 249, 252, 0.94),
            scrim_shadow: rgba(0, 0, 0, 0.22),
        }
    }
}

pub fn is_windows_dark_mode() -> bool {
    unsafe {
        let subkey: Vec<u16> =
            "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
                .encode_utf16()
                .collect();
        let value_name: Vec<u16> = "AppsUseLightTheme\0".encode_utf16().collect();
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
            return true;
        }
        let mut data: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(value_name.as_ptr()),
            None,
            None,
            Some(&mut data as *mut u32 as *mut u8),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if ok {
            data == 0
        } else {
            true
        }
    }
}

fn read_accent_color() -> Option<D2D1_COLOR_F> {
    unsafe {
        let mut color: u32 = 0;
        let mut opaque = windows::Win32::Foundation::BOOL(0);
        if DwmGetColorizationColor(&mut color, &mut opaque).is_ok() {
            let r = ((color >> 16) & 0xFF) as u8;
            let g = ((color >> 8) & 0xFF) as u8;
            let b = (color & 0xFF) as u8;
            // Avoid overly dark or washed-out white accents
            let luma = (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) / 255.0;
            if (0.20..=0.82).contains(&luma) {
                return Some(rgba(r, g, b, 1.0));
            }
        }
        None
    }
}
