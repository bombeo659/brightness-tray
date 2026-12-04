use std::sync::atomic::{AtomicU8, Ordering};

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RegGetValueW,
};
use windows::core::{PCSTR, PCWSTR, w};

const PERSONALIZE: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
const ACCENT_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent");

pub fn system_uses_dark() -> bool {
    read_dword(PERSONALIZE, w!("SystemUsesLightTheme"))
        .map(|v| v == 0)
        .unwrap_or(true)
}

fn read_dword(subkey: PCWSTR, value: PCWSTR) -> Option<u32> {
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    (err == ERROR_SUCCESS).then_some(data)
}

/// Shades of Windows accent color as 0xRRGGBB:
/// `[light3, light2, light1, base, dark1, dark2, dark3]`.
pub fn parse_palette(raw: &[u8]) -> Option<[u32; 7]> {
    if raw.len() < 28 {
        return None;
    }
    let mut shades = [0u32; 7];
    for (i, s) in shades.iter_mut().enumerate() {
        let c = &raw[i * 4..i * 4 + 4];
        *s = (u32::from(c[0]) << 16) | (u32::from(c[1]) << 8) | u32::from(c[2]);
    }
    Some(shades)
}

pub fn rgb_to_colorref(rgb: u32) -> u32 {
    let r = (rgb >> 16) & 0xFF;
    let g = (rgb >> 8) & 0xFF;
    let b = rgb & 0xFF;
    (b << 16) | (g << 8) | r
}

pub fn accent_colorref(dark: bool) -> u32 {
    let mut buf = [0u8; 32];
    let mut size = buf.len() as u32;
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            ACCENT_KEY,
            w!("AccentPalette"),
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    if err == ERROR_SUCCESS
        && let Some(shades) = parse_palette(&buf[..size as usize])
    {
        let rgb = if dark { shades[1] } else { shades[4] };
        return rgb_to_colorref(rgb);
    }
    if dark {
        rgb_to_colorref(0x60CDFF)
    } else {
        rgb_to_colorref(0x005FB8)
    }
}

static LAST_MENU_MODE: AtomicU8 = AtomicU8::new(u8::MAX);
const FORCE_DARK: u8 = 2;
const FORCE_LIGHT: u8 = 3;

/// Applies Dark/Light styling to standard Win32 popup menus via undocumented uxtheme ordinals 135 & 136.
pub fn apply_menu_theme(dark: bool) {
    let mode = if dark { FORCE_DARK } else { FORCE_LIGHT };
    if LAST_MENU_MODE.swap(mode, Ordering::Relaxed) == mode {
        return;
    }
    unsafe {
        let Ok(ux) = LoadLibraryW(w!("uxtheme.dll")) else {
            return;
        };
        let set = GetProcAddress(ux, PCSTR(135usize as *const u8));
        let flush = GetProcAddress(ux, PCSTR(136usize as *const u8));
        if let (Some(set), Some(flush)) = (set, flush) {
            let set: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set);
            let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
            set(i32::from(mode));
            flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_windows_accent_palette_and_converts_to_colorref() {
        let mut raw = vec![0u8; 32];
        // index 1 (light2) = #60CDFF
        raw[4] = 0x60;
        raw[5] = 0xCD;
        raw[6] = 0xFF;
        // index 4 (dark1) = #005FB8
        raw[16] = 0x00;
        raw[17] = 0x5F;
        raw[18] = 0xB8;
        let p = parse_palette(&raw).expect("valid 32-byte palette");
        assert_eq!(p[1], 0x60CDFF);
        assert_eq!(p[4], 0x005FB8);
        assert_eq!(rgb_to_colorref(0x60CDFF), 0x00FFCD60);
        assert_eq!(rgb_to_colorref(0x005FB8), 0x00B85F00);
    }

    #[test]
    fn rejects_short_palette() {
        assert_eq!(parse_palette(&[0u8; 27]), None);
    }
}
