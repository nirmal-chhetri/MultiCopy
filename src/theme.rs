use windows::core::PCWSTR;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Dwm::DwmGetColorizationColor;
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
};

/// Liquid Glass / Windows 11 Acrylic optical material tokens.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub is_dark: bool,
    /// 3-stop translucent optical sheen layered lightly over DWM hardware Acrylic blur.
    pub glass_top: D2D1_COLOR_F,
    pub glass_mid: D2D1_COLOR_F,
    pub glass_bot: D2D1_COLOR_F,
    /// Top-left overhead radial specular caustic bloom.
    pub glass_caustic: D2D1_COLOR_F,
    /// Subtle bottom-right refracted accent bounce.
    pub glass_bounce: D2D1_COLOR_F,
    /// Volumetric inner Fresnel rim glow and bottom grounding shadow.
    pub glass_inner_glow: D2D1_COLOR_F,
    pub glass_inner_shadow: D2D1_COLOR_F,
    pub row_hover: D2D1_COLOR_F,
    pub row_selected: D2D1_COLOR_F,
    pub divider_subtle: D2D1_COLOR_F,
    pub border_hairline: D2D1_COLOR_F,
    pub border_strong: D2D1_COLOR_F,
    /// Outer beveled crystal specular rim (top-left -> mid-waist -> bottom-right falloff).
    pub specular_outer_top: D2D1_COLOR_F,
    pub specular_outer_mid: D2D1_COLOR_F,
    pub specular_outer_bot: D2D1_COLOR_F,
    /// Inner elevated glass pill specular rim.
    pub specular_ctrl_top: D2D1_COLOR_F,
    pub specular_ctrl_bot: D2D1_COLOR_F,
    /// Interactive pointer-tracking specular shimmer.
    pub cursor_sheen: D2D1_COLOR_F,
    /// Subtle monochromatic satin frost grain opacity.
    pub noise_opacity: f32,
    pub text_primary: D2D1_COLOR_F,
    pub text_secondary: D2D1_COLOR_F,
    pub text_muted: D2D1_COLOR_F,
    pub accent: D2D1_COLOR_F,
    pub accent_fg: D2D1_COLOR_F,
    pub accent_soft: D2D1_COLOR_F,
    pub accent_text: D2D1_COLOR_F,
    pub pin_color: D2D1_COLOR_F,
    pub danger_color: D2D1_COLOR_F,
    pub badge_bg: D2D1_COLOR_F,
    pub overlay_dim: D2D1_COLOR_F,
    pub toolbar_bg: D2D1_COLOR_F,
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
            rgba(96, 165, 250, 1.0)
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
        let accent_fg = D2D1_COLOR_F {
            r: accent.r * 0.55 + 0.45,
            g: accent.g * 0.55 + 0.45,
            b: accent.b * 0.55 + 0.45,
            a: 0.98,
        };
        Self {
            is_dark: true,
            // Crystal-clear optical glaze: lets DWM's native Acrylic blur shine cleanly through the center.
            glass_top: rgba(255, 255, 255, 0.14),
            glass_mid: rgba(255, 255, 255, 0.025),
            glass_bot: rgba(170, 210, 255, 0.055),
            glass_caustic: rgba(255, 255, 255, 0.16),
            glass_bounce: with_alpha(accent_fg, 0.085),
            glass_inner_glow: rgba(255, 255, 255, 0.12),
            glass_inner_shadow: rgba(0, 0, 0, 0.24),
            row_hover: rgba(255, 255, 255, 0.065),
            row_selected: rgba(255, 255, 255, 0.105),
            divider_subtle: rgba(255, 255, 255, 0.10),
            border_hairline: rgba(255, 255, 255, 0.12),
            border_strong: rgba(255, 255, 255, 0.22),
            specular_outer_top: rgba(255, 255, 255, 0.70),
            specular_outer_mid: rgba(255, 255, 255, 0.08),
            specular_outer_bot: rgba(190, 224, 255, 0.30),
            specular_ctrl_top: rgba(255, 255, 255, 0.44),
            specular_ctrl_bot: rgba(190, 224, 255, 0.14),
            cursor_sheen: rgba(255, 255, 255, 0.075),
            noise_opacity: 0.030,
            text_primary: rgba(248, 249, 252, 0.98),
            text_secondary: rgba(212, 217, 226, 0.84),
            text_muted: rgba(164, 171, 184, 0.72),
            accent,
            accent_fg,
            accent_soft: with_alpha(accent, 0.26),
            accent_text: rgba(255, 255, 255, 0.98),
            pin_color: rgba(250, 196, 86, 0.96),
            danger_color: rgba(248, 114, 114, 0.96),
            badge_bg: rgba(255, 255, 255, 0.065),
            overlay_dim: rgba(6, 8, 12, 0.48),
            toolbar_bg: rgba(20, 22, 28, 0.86),
        }
    }

    pub fn light(accent: D2D1_COLOR_F) -> Self {
        let accent_fg = D2D1_COLOR_F {
            r: accent.r * 0.85,
            g: accent.g * 0.85,
            b: accent.b * 0.85,
            a: 0.98,
        };
        Self {
            is_dark: false,
            glass_top: rgba(255, 255, 255, 0.56),
            glass_mid: rgba(255, 255, 255, 0.18),
            glass_bot: rgba(218, 234, 255, 0.28),
            glass_caustic: rgba(255, 255, 255, 0.52),
            glass_bounce: with_alpha(accent, 0.09),
            glass_inner_glow: rgba(255, 255, 255, 0.45),
            glass_inner_shadow: rgba(20, 35, 65, 0.08),
            row_hover: rgba(255, 255, 255, 0.38),
            row_selected: rgba(255, 255, 255, 0.62),
            divider_subtle: rgba(0, 0, 0, 0.08),
            border_hairline: rgba(0, 0, 0, 0.09),
            border_strong: rgba(0, 0, 0, 0.16),
            specular_outer_top: rgba(255, 255, 255, 0.96),
            specular_outer_mid: rgba(255, 255, 255, 0.36),
            specular_outer_bot: rgba(120, 155, 210, 0.24),
            specular_ctrl_top: rgba(255, 255, 255, 0.95),
            specular_ctrl_bot: rgba(80, 110, 160, 0.14),
            cursor_sheen: rgba(255, 255, 255, 0.24),
            noise_opacity: 0.022,
            text_primary: rgba(16, 18, 24, 0.96),
            text_secondary: rgba(54, 60, 72, 0.84),
            text_muted: rgba(96, 104, 118, 0.78),
            accent,
            accent_fg,
            accent_soft: with_alpha(accent, 0.16),
            accent_text: rgba(255, 255, 255, 0.98),
            pin_color: rgba(196, 132, 22, 0.96),
            danger_color: rgba(210, 56, 56, 0.95),
            badge_bg: rgba(255, 255, 255, 0.30),
            overlay_dim: rgba(12, 14, 18, 0.44),
            toolbar_bg: rgba(248, 249, 252, 0.90),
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
            let luma = (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) / 255.0;
            if (0.22..=0.80).contains(&luma) {
                return Some(rgba(r, g, b, 1.0));
            }
        }
        None
    }
}
