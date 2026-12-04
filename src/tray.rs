use std::sync::atomic::{AtomicI32, AtomicIsize, AtomicU32, Ordering};
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NOTIFYICON_VERSION_4, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CallNextHookEx, CreatePopupMenu, DestroyMenu, GetCursorPos, HC_ACTION, HHOOK,
    HICON, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSLLHOOKSTRUCT, PostMessageW,
    SetForegroundWindow, SetWindowsHookExW, TPM_BOTTOMALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TrackPopupMenu, UnhookWindowsHookEx, WH_MOUSE_LL, WM_MOUSEWHEEL,
};
use windows::core::{GUID, PCWSTR};

use crate::theme;

const ICON_ID: u32 = 1;
const GESTURE_SLACK_MS: u64 = 250;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Refresh,
    ToggleLink,
    ToggleAutostart,
    Quit,
}

pub struct TrayIcon {
    hwnd: HWND,
    callback_msg: u32,
    added: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND, callback_msg: u32) -> Self {
        Self {
            hwnd,
            callback_msg,
            added: false,
        }
    }

    fn base_nid(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: ICON_ID,
            ..Default::default()
        }
    }

    pub fn add(&mut self, icon: HICON, tooltip: &str) -> bool {
        let mut nid = self.base_nid();
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        nid.uCallbackMessage = self.callback_msg;
        nid.hIcon = icon;
        copy_wide(&mut nid.szTip, tooltip);
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
                self.added = true;
                return true;
            }
        }
        false
    }

    pub fn update_icon(&self, icon: HICON) {
        if !self.added {
            return;
        }
        let mut nid = self.base_nid();
        nid.uFlags = NIF_ICON;
        nid.hIcon = icon;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn update_tooltip(&self, tooltip: &str) {
        if !self.added {
            return;
        }
        let mut nid = self.base_nid();
        nid.uFlags = NIF_TIP | NIF_SHOWTIP;
        copy_wide(&mut nid.szTip, tooltip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn clear_tooltip(&self) {
        if !self.added {
            return;
        }
        let mut nid = self.base_nid();
        nid.uFlags = NIF_TIP;
        nid.szTip[0] = 0;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn readd(&mut self, icon: HICON, tooltip: &str) {
        self.added = false;
        self.add(icon, tooltip);
    }

    pub fn remove(&mut self) {
        if !self.added {
            return;
        }
        let nid = self.base_nid();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
        self.added = false;
    }

    pub fn rect(&self) -> Option<RECT> {
        let ident = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: self.hwnd,
            uID: ICON_ID,
            guidItem: GUID::zeroed(),
        };
        unsafe { Shell_NotifyIconGetRect(&ident).ok() }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.remove();
    }
}

fn copy_wide(dst: &mut [u16], s: &str) {
    let v: Vec<u16> = s.encode_utf16().take(dst.len().saturating_sub(1)).collect();
    dst[..v.len()].copy_from_slice(&v);
    if v.len() < dst.len() {
        dst[v.len()] = 0;
    }
}

pub fn format_tooltip(displays: &[crate::brightness::DisplaySnapshot]) -> String {
    let avail: Vec<&crate::brightness::DisplaySnapshot> =
        displays.iter().filter(|d| d.available).collect();
    match avail.as_slice() {
        [] => "Screen Brightness".to_string(),
        [d] => format!("Screen Brightness: {}%", d.percent()),
        many => {
            let first_pct = many[0].percent();
            if many.iter().all(|d| d.percent() == first_pct) {
                format!("Screen Brightness: {first_pct}%")
            } else {
                many.iter()
                    .map(|d| format!("{}: {}%", d.name, d.percent()))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
    }
}

/// Prevents Windows' NOTIFYICON_VERSION_4 burst (WM_LBUTTONUP + NIN_SELECT + WM_LBUTTONDBLCLK)
/// from opening/toggling the flyout multiple times for one user click.
pub fn starts_gesture(since_last_ms: Option<u64>, double_click_ms: u64) -> bool {
    since_last_ms.is_none_or(|ms| ms > double_click_ms + GESTURE_SLACK_MS)
}

#[derive(Default)]
pub struct GestureFilter {
    last_open: Option<Instant>,
}

impl GestureFilter {
    pub fn accept(&mut self) -> bool {
        let double_click = u64::from(unsafe { GetDoubleClickTime() });
        let now = Instant::now();
        let since = self
            .last_open
            .map(|prev| now.duration_since(prev).as_millis() as u64);
        let ok = starts_gesture(since, double_click);
        self.last_open = Some(now);
        ok
    }
}

pub fn show_context_menu(
    hwnd: HWND,
    linked: bool,
    autostart: bool,
    dark: bool,
) -> Option<MenuAction> {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return None;
        };
        let ws = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
        let link_label = ws("Link all displays");
        let refresh_label = ws("Refresh displays");
        let autostart_label = ws("Start with Windows");
        let quit_label = ws("Quit");

        let link_flags = MF_STRING | if linked { MF_CHECKED } else { MF_UNCHECKED };
        let auto_flags = MF_STRING | if autostart { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, link_flags, 1, PCWSTR(link_label.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, 2, PCWSTR(refresh_label.as_ptr()));
        let _ = AppendMenuW(menu, auto_flags, 3, PCWSTR(autostart_label.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, 4, PCWSTR(quit_label.as_ptr()));

        let mut pt = windows::Win32::Foundation::POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        theme::apply_menu_theme(dark);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            Some(0),
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        match cmd.0 {
            1 => Some(MenuAction::ToggleLink),
            2 => Some(MenuAction::Refresh),
            3 => Some(MenuAction::ToggleAutostart),
            4 => Some(MenuAction::Quit),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn single_click_burst_produces_one_gesture() {
        assert!(super::starts_gesture(None, 500));
        for after in [0, 10, 120, 500, 750] {
            assert!(!super::starts_gesture(Some(after), 500));
        }
        assert!(super::starts_gesture(Some(751), 500));
        assert!(super::starts_gesture(Some(60_000), 500));
    }

    #[test]
    fn rect_contains_point_checks_bounds_and_empty_rect() {
        assert!(super::rect_contains_point(100, 200, 130, 230, 115, 215));
        assert!(super::rect_contains_point(100, 200, 130, 230, 100, 200));
        assert!(!super::rect_contains_point(100, 200, 130, 230, 99, 215));
        assert!(!super::rect_contains_point(100, 200, 130, 230, 131, 215));
        assert!(!super::rect_contains_point(0, 0, 0, 0, 0, 0));
    }

    #[test]
    fn format_tooltip_handles_zero_one_and_multiple_displays() {
        use crate::brightness::{DisplayKind, DisplaySnapshot};

        assert_eq!(super::format_tooltip(&[]), "Screen Brightness");

        let one = [DisplaySnapshot {
            name: "DELL E2313H".into(),
            kind: DisplayKind::ExternalDdc,
            available: true,
            min: 0,
            value: 25,
            max: 100,
        }];
        assert_eq!(super::format_tooltip(&one), "Screen Brightness: 25%");

        let same = [
            one[0].clone(),
            DisplaySnapshot {
                name: "Built-in Display".into(),
                kind: DisplayKind::InternalLcd,
                available: true,
                min: 0,
                value: 25,
                max: 100,
            },
        ];
        assert_eq!(super::format_tooltip(&same), "Screen Brightness: 25%");

        let diff = [
            one[0].clone(),
            DisplaySnapshot {
                name: "Built-in Display".into(),
                kind: DisplayKind::InternalLcd,
                available: true,
                min: 0,
                value: 80,
                max: 100,
            },
        ];
        assert_eq!(
            super::format_tooltip(&diff),
            "DELL E2313H: 25%\nBuilt-in Display: 80%"
        );
    }
}

// ------------------------------------------------------------------ Tray icon mouse-wheel hook

static HOOK_TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
static HOOK_WHEEL_MSG: AtomicU32 = AtomicU32::new(0);
static TRAY_LEFT: AtomicI32 = AtomicI32::new(0);
static TRAY_TOP: AtomicI32 = AtomicI32::new(0);
static TRAY_RIGHT: AtomicI32 = AtomicI32::new(0);
static TRAY_BOTTOM: AtomicI32 = AtomicI32::new(0);

pub fn set_cached_tray_rect(r: RECT) {
    const HIT_MARGIN: i32 = 2;
    TRAY_LEFT.store(r.left - HIT_MARGIN, Ordering::Relaxed);
    TRAY_TOP.store(r.top - HIT_MARGIN, Ordering::Relaxed);
    TRAY_RIGHT.store(r.right + HIT_MARGIN, Ordering::Relaxed);
    TRAY_BOTTOM.store(r.bottom + HIT_MARGIN, Ordering::Relaxed);
}

pub fn rect_contains_point(left: i32, top: i32, right: i32, bottom: i32, x: i32, y: i32) -> bool {
    right > left && bottom > top && x >= left && x <= right && y >= top && y <= bottom
}

pub struct TrayWheelHook {
    hook: HHOOK,
}

impl TrayWheelHook {
    pub fn install(hwnd: HWND, wheel_msg: u32) -> Option<Self> {
        HOOK_TARGET_HWND.store(hwnd.0 as isize, Ordering::Release);
        HOOK_WHEEL_MSG.store(wheel_msg, Ordering::Release);
        let hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(ll_mouse_proc), None, 0) }.ok()?;
        Some(Self { hook })
    }
}

impl Drop for TrayWheelHook {
    fn drop(&mut self) {
        HOOK_TARGET_HWND.store(0, Ordering::Release);
        if !self.hook.is_invalid() {
            unsafe {
                let _ = UnhookWindowsHookEx(self.hook);
            }
        }
    }
}

unsafe extern "system" fn ll_mouse_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && wp.0 as u32 == WM_MOUSEWHEEL && lp.0 != 0 {
        let info = unsafe { &*(lp.0 as *const MSLLHOOKSTRUCT) };
        let l = TRAY_LEFT.load(Ordering::Relaxed);
        let t = TRAY_TOP.load(Ordering::Relaxed);
        let r = TRAY_RIGHT.load(Ordering::Relaxed);
        let b = TRAY_BOTTOM.load(Ordering::Relaxed);
        if rect_contains_point(l, t, r, b, info.pt.x, info.pt.y) {
            let delta = ((info.mouseData >> 16) as i16) as i32;
            let target = HOOK_TARGET_HWND.load(Ordering::Acquire);
            let msg = HOOK_WHEEL_MSG.load(Ordering::Acquire);
            if delta != 0 && target != 0 && msg != 0 {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(target as *mut _)),
                        msg,
                        WPARAM(delta as isize as usize),
                        LPARAM(0),
                    );
                }
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}
