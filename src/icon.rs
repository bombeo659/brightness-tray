use std::ffi::c_void;

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, GetSystemMetrics, HICON, ICONINFO, SM_CXSMICON, SM_CYSMICON,
};
use windows::core::BOOL;

/// Renders a crisp anti-aliased sun icon for the system tray matching the taskbar theme.
pub fn create_sun_icon(dark_taskbar: bool) -> HICON {
    unsafe {
        let w = GetSystemMetrics(SM_CXSMICON).max(16);
        let h = GetSystemMetrics(SM_CYSMICON).max(16);

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(color_bmp) = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            return HICON::default();
        };
        if bits.is_null() {
            let _ = DeleteObject(color_bmp.into());
            return HICON::default();
        }

        let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        let (r, g, b): (u8, u8, u8) = if dark_taskbar {
            (255, 255, 255)
        } else {
            (28, 28, 28)
        };

        let size = w.min(h) as f32;
        let cx = w as f32 * 0.5;
        let cy = h as f32 * 0.5;
        let core_r = size * 0.21;
        let ray_inner = size * 0.31;
        let ray_outer = size * 0.45;
        let ray_half_w = (size * 0.055).max(0.8);

        for y in 0..h {
            for x in 0..w {
                let px = x as f32 + 0.5 - cx;
                let py = y as f32 + 0.5 - cy;
                let dist = (px * px + py * py).sqrt();

                // Signed distance to central disc.
                let mut sdf = dist - core_r;

                // Signed distance to 8 radial sun rays.
                for k in 0..8 {
                    let angle = (k as f32) * std::f32::consts::FRAC_PI_4;
                    let (sa, ca) = angle.sin_cos();
                    let along = px * ca + py * sa;
                    let perp = (-px * sa + py * ca).abs();

                    let d_along = (ray_inner - along).max(along - ray_outer);
                    let d_perp = perp - ray_half_w;
                    let d_ray = if d_along > 0.0 && d_perp > 0.0 {
                        (d_along * d_along + d_perp * d_perp).sqrt()
                    } else {
                        d_along.max(d_perp)
                    };
                    sdf = sdf.min(d_ray);
                }

                // Smooth 1px anti-aliasing edge.
                let cov = (0.75 - sdf).clamp(0.0, 1.0);
                let alpha = (cov * 255.0).round() as u8;
                let idx = ((y * w + x) * 4) as usize;
                // Premultiplied BGRA
                pixels[idx] = ((u16::from(b) * u16::from(alpha)) / 255) as u8;
                pixels[idx + 1] = ((u16::from(g) * u16::from(alpha)) / 255) as u8;
                pixels[idx + 2] = ((u16::from(r) * u16::from(alpha)) / 255) as u8;
                pixels[idx + 3] = alpha;
            }
        }

        let mask_bmp = CreateBitmap(w, h, 1, 1, None);
        let icon_info = ICONINFO {
            fIcon: BOOL(1),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&icon_info).unwrap_or_default();
        let _ = DeleteObject(color_bmp.into());
        if !mask_bmp.is_invalid() {
            let _ = DeleteObject(mask_bmp.into());
        }
        icon
    }
}
