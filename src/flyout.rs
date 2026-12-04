use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CLEARTYPE_QUALITY, CreateCompatibleDC,
    CreateDIBSection, CreateFontW, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
    DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, EndPaint,
    FONT_CHARSET, FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FW_MEDIUM, FW_SEMIBOLD, GdiFlush,
    GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    PAINTSTRUCT, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TRACKMOUSEEVENT, TME_LEAVE, TrackMouseEvent, VK_DOWN, VK_ESCAPE,
    VK_LEFT, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetClientRect, GetWindowLongPtrW, IDC_ARROW, KillTimer, LoadCursorW, PostMessageW,
    RegisterClassW, SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, WA_INACTIVE, WHEEL_DELTA, WM_ACTIVATE,
    WM_APP, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY,
    WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, w};

use crate::brightness::{self, DisplaySnapshot};
use crate::theme;

pub const WM_BRIGHTNESS_READY: u32 = WM_APP + 30;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_WHEEL_IDLE: usize = 1;
const WHEEL_IDLE_MS: u32 = 3000;

const LOGICAL_WIDTH: i32 = 264;
const LOGICAL_PAD_X: i32 = 14;
const LOGICAL_PAD_Y: i32 = 10;
const LOGICAL_ROW_H: i32 = 46;
const LOGICAL_LINK_H: i32 = 26;
const LOGICAL_EMPTY_H: i32 = 38;
const LOGICAL_BOTTOM_PAD: i32 = 8;
const LOGICAL_MARGIN: i32 = 12;

#[derive(Clone, Copy)]
struct Rgb {
    r: u8,
    g: u8,
    b: u8,
}

impl Rgb {
    const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    const fn from_colorref(c: u32) -> Self {
        Self {
            r: (c & 0xFF) as u8,
            g: ((c >> 8) & 0xFF) as u8,
            b: ((c >> 16) & 0xFF) as u8,
        }
    }

    const fn to_colorref(self) -> u32 {
        ((self.b as u32) << 16) | ((self.g as u32) << 8) | (self.r as u32)
    }
}

struct Colors {
    bg: Rgb,
    border_cref: u32,
    pill: Rgb,
    pill_hover: Rgb,
    pill_active: Rgb,
    text_cref: u32,
    muted_cref: u32,
    track: Rgb,
    accent: Rgb,
    thumb: Rgb,
    shadow: Rgb,
    pill_active_text_cref: u32,
}

impl Colors {
    fn for_theme(dark: bool) -> Self {
        let accent_cref = theme::accent_colorref(dark);
        let accent = Rgb::from_colorref(accent_cref);
        if dark {
            Self {
                bg: Rgb::new(34, 34, 34),
                border_cref: Rgb::new(64, 64, 64).to_colorref(),
                pill: Rgb::new(52, 52, 52),
                pill_hover: Rgb::new(68, 68, 68),
                pill_active: accent,
                text_cref: Rgb::new(245, 245, 245).to_colorref(),
                muted_cref: Rgb::new(170, 170, 170).to_colorref(),
                track: Rgb::new(78, 78, 78),
                accent,
                thumb: Rgb::new(255, 255, 255),
                shadow: Rgb::new(14, 14, 14),
                pill_active_text_cref: Rgb::new(18, 18, 18).to_colorref(),
            }
        } else {
            Self {
                bg: Rgb::new(244, 244, 244),
                border_cref: Rgb::new(208, 208, 208).to_colorref(),
                pill: Rgb::new(228, 228, 228),
                pill_hover: Rgb::new(212, 212, 212),
                pill_active: accent,
                text_cref: Rgb::new(26, 26, 26).to_colorref(),
                muted_cref: Rgb::new(100, 100, 100).to_colorref(),
                track: Rgb::new(196, 196, 196),
                accent,
                thumb: Rgb::new(255, 255, 255),
                shadow: Rgb::new(170, 170, 170),
                pill_active_text_cref: Rgb::new(255, 255, 255).to_colorref(),
            }
        }
    }
}

fn scale(px: i32, dpi: i32) -> i32 {
    (px * dpi + 48) / 96
}

fn window_dpi(hwnd: HWND) -> i32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) } as i32;
    if dpi >= 96 { dpi } else { 96 }
}

pub fn compute_flyout_rect(
    anchor: RECT,
    work_area: RECT,
    width: i32,
    height: i32,
    margin: i32,
) -> RECT {
    let anchor_cx = (anchor.left + anchor.right) / 2;
    let anchor_cy = (anchor.top + anchor.bottom) / 2;

    let (mut left, mut top) = if anchor.right <= work_area.left + 8 {
        (anchor.right + margin, anchor_cy - height / 2)
    } else if anchor.left >= work_area.right - 8 {
        (anchor.left - margin - width, anchor_cy - height / 2)
    } else if anchor.bottom <= work_area.top + 8 {
        (anchor_cx - width / 2, anchor.bottom + margin)
    } else {
        let above = anchor.top - margin - height;
        let y = if above >= work_area.top + margin {
            above
        } else {
            anchor.bottom + margin
        };
        (anchor_cx - width / 2, y)
    };

    let min_x = work_area.left + margin;
    let max_x = (work_area.right - margin - width).max(min_x);
    let min_y = work_area.top + margin;
    let max_y = (work_area.bottom - margin - height).max(min_y);

    left = left.clamp(min_x, max_x);
    top = top.clamp(min_y, max_y);

    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

pub fn step_percent_by_5(cur: u32, notches: i32) -> u32 {
    let mut pct = cur.min(100) as i32;
    if notches > 0 {
        let rem = pct % 5;
        let first = if rem == 0 { 5 } else { 5 - rem };
        pct += first + (notches - 1) * 5;
    } else if notches < 0 {
        let rem = pct % 5;
        let first = if rem == 0 { 5 } else { rem };
        pct -= first + (-notches - 1) * 5;
    }
    pct.clamp(0, 100) as u32
}

struct FlyoutState {
    hwnd: HWND,
    controller_hwnd: HWND,
    tooltip_msg: u32,
    visible: bool,
    wheel_session: bool,
    last_hidden: Option<Instant>,
    last_anchor: Option<RECT>,
    probing: bool,
    pending_wheel_notches: i32,
    wheel_accum: i32,
    linked: bool,
    displays: Vec<DisplaySnapshot>,
    screens: Option<brightness::Screens>,
    dragging: Option<usize>,
    hover_row: Option<usize>,
    hover_link: bool,
    tracking_leave: bool,
    dark: bool,
}

impl FlyoutState {
    fn available_indices(&self) -> Vec<usize> {
        self.displays
            .iter()
            .enumerate()
            .filter_map(|(i, d)| d.available.then_some(i))
            .collect()
    }

    fn desired_size(&self, dpi: i32) -> (i32, i32) {
        let count = self.available_indices().len() as i32;
        let body_h = if count > 0 {
            count * LOGICAL_ROW_H
        } else {
            LOGICAL_EMPTY_H
        };
        let footer_h = if count > 1 { LOGICAL_LINK_H } else { 0 };
        let logical_h = LOGICAL_PAD_Y + body_h + footer_h + LOGICAL_BOTTOM_PAD;
        (scale(LOGICAL_WIDTH, dpi), scale(logical_h, dpi))
    }

    fn link_rect(&self, width: i32, dpi: i32) -> Option<RECT> {
        let count = self.available_indices().len() as i32;
        if count <= 1 {
            return None;
        }
        let pad_x = scale(LOGICAL_PAD_X, dpi);
        let pad_y = scale(LOGICAL_PAD_Y, dpi);
        let pill_w = scale(68, dpi);
        let pill_h = scale(20, dpi);
        let top = pad_y + count * scale(LOGICAL_ROW_H, dpi) + scale(3, dpi);
        Some(RECT {
            left: width - pad_x - pill_w,
            top,
            right: width - pad_x,
            bottom: top + pill_h,
        })
    }

    fn track_rect(&self, row_pos: usize, width: i32, dpi: i32) -> RECT {
        let pad_x = scale(LOGICAL_PAD_X, dpi);
        let pad_y = scale(LOGICAL_PAD_Y, dpi);
        let row_top = pad_y + (row_pos as i32) * scale(LOGICAL_ROW_H, dpi);
        let track_y = row_top + scale(29, dpi);
        let track_h = scale(4, dpi).max(3);
        RECT {
            left: pad_x,
            top: track_y,
            right: width - pad_x,
            bottom: track_y + track_h,
        }
    }

    fn hit_track_row(&self, pt: POINT, width: i32, dpi: i32) -> Option<usize> {
        let avail = self.available_indices();
        let pad_x = scale(LOGICAL_PAD_X, dpi);
        let hit_pad_y = scale(11, dpi);
        for (pos, &disp_idx) in avail.iter().enumerate() {
            let r = self.track_rect(pos, width, dpi);
            if pt.x >= pad_x - scale(8, dpi)
                && pt.x <= width - pad_x + scale(8, dpi)
                && pt.y >= r.top - hit_pad_y
                && pt.y <= r.bottom + hit_pad_y
            {
                return Some(disp_idx);
            }
        }
        None
    }

    fn row_pos_of(&self, disp_idx: usize) -> Option<usize> {
        self.available_indices().iter().position(|&i| i == disp_idx)
    }

    fn notify_tooltip(&self) {
        if !self.controller_hwnd.is_invalid() && self.tooltip_msg != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(self.controller_hwnd),
                    self.tooltip_msg,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    fn set_fraction(&mut self, disp_idx: usize, fraction: f32) {
        let frac = fraction.clamp(0.0, 1.0);
        let mut changed = false;
        if self.linked {
            for (i, d) in self.displays.iter_mut().enumerate() {
                if !d.available {
                    continue;
                }
                let raw = d.value_at(frac);
                if raw != d.value {
                    d.value = raw;
                    changed = true;
                    if let Some(s) = &self.screens {
                        s.set(i, raw);
                    }
                }
            }
        } else if let Some(d) = self.displays.get_mut(disp_idx)
            && d.available
        {
            let raw = d.value_at(frac);
            if raw != d.value {
                d.value = raw;
                changed = true;
                if let Some(s) = &self.screens {
                    s.set(disp_idx, raw);
                }
            }
        }
        if changed {
            self.notify_tooltip();
        }
        if self.visible {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn nudge_notches(&mut self, disp_idx: usize, notches: i32) {
        if notches == 0 {
            return;
        }
        let cur = self
            .displays
            .get(disp_idx)
            .map(|d| d.percent())
            .unwrap_or(50);
        let target = step_percent_by_5(cur, notches);
        self.set_fraction(disp_idx, target as f32 / 100.0);
    }

    fn take_wheel_notches(&mut self, raw_delta: i32) -> i32 {
        let step = WHEEL_DELTA as i32;
        self.wheel_accum += raw_delta;
        let notches = self.wheel_accum / step;
        self.wheel_accum %= step;
        notches
    }

    fn apply_theme_attrs(&mut self) {
        self.dark = theme::system_uses_dark();
        let c = Colors::for_theme(self.dark);
        unsafe {
            let dark_val: BOOL = BOOL::from(self.dark);
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark_val as *const BOOL as *const _,
                size_of::<BOOL>() as u32,
            );
            let round = DWMWCP_ROUND.0 as u32;
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &round as *const u32 as *const _,
                size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_BORDER_COLOR,
                &c.border_cref as *const u32 as *const _,
                size_of::<u32>() as u32,
            );
        }
    }

    fn position_for_anchor(&self, anchor: RECT) {
        let dpi = window_dpi(self.hwnd);
        let (w, h) = self.desired_size(dpi);
        let margin = scale(LOGICAL_MARGIN, dpi);
        let work = monitor_work_area(POINT {
            x: (anchor.left + anchor.right) / 2,
            y: (anchor.top + anchor.bottom) / 2,
        });
        let rect = compute_flyout_rect(anchor, work, w, h, margin);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn start_probe(&mut self) {
        self.probing = true;
        self.screens = None;
        let raw_hwnd = self.hwnd.0 as isize;
        let screens = brightness::open_all(move |list| {
            let boxed = Box::into_raw(Box::new(list));
            unsafe {
                if PostMessageW(
                    Some(HWND(raw_hwnd as *mut _)),
                    WM_BRIGHTNESS_READY,
                    WPARAM(0),
                    LPARAM(boxed as isize),
                )
                .is_err()
                {
                    drop(Box::from_raw(boxed));
                }
            }
        });
        self.screens = Some(screens);
    }

    fn show(&mut self, anchor: RECT) {
        self.apply_theme_attrs();
        self.last_anchor = Some(anchor);
        self.visible = true;
        self.wheel_session = false;
        self.pending_wheel_notches = 0;
        self.wheel_accum = 0;
        self.dragging = None;
        self.hover_row = None;
        self.hover_link = false;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_WHEEL_IDLE);
        }
        self.notify_tooltip();
        self.position_for_anchor(anchor);
        self.start_probe();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        self.wheel_session = false;
        self.pending_wheel_notches = 0;
        self.wheel_accum = 0;
        self.dragging = None;
        self.hover_row = None;
        self.hover_link = false;
        self.screens = None;
        self.last_hidden = Some(Instant::now());
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_WHEEL_IDLE);
            let _ = ReleaseCapture();
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.notify_tooltip();
    }
}

fn monitor_work_area(pt: POINT) -> RECT {
    unsafe {
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return mi.rcWork;
        }
    }
    RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    }
}

pub struct Flyout {
    hwnd: HWND,
}

impl Flyout {
    pub fn new(controller_hwnd: HWND, tooltip_msg: u32) -> Self {
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let class = w!("brightness_tray.Flyout");
            let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(flyout_wndproc),
                hInstance: hinst.into(),
                hCursor: cursor,
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class,
                w!("Brightness"),
                WS_POPUP,
                0,
                0,
                LOGICAL_WIDTH,
                64,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("create flyout window");

            let state = Box::new(FlyoutState {
                hwnd,
                controller_hwnd,
                tooltip_msg,
                visible: false,
                wheel_session: false,
                last_hidden: None,
                last_anchor: None,
                probing: false,
                pending_wheel_notches: 0,
                wheel_accum: 0,
                linked: false,
                displays: Vec::new(),
                screens: None,
                dragging: None,
                hover_row: None,
                hover_link: false,
                tracking_leave: false,
                dark: theme::system_uses_dark(),
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
            Self { hwnd }
        }
    }

    fn with_state<R>(&self, f: impl FnOnce(&mut FlyoutState) -> R) -> Option<R> {
        let ptr = unsafe { GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) } as *mut FlyoutState;
        if ptr.is_null() {
            return None;
        }
        Some(f(unsafe { &mut *ptr }))
    }

    pub fn probe_background(&self) {
        self.with_state(|s| {
            if !s.visible && s.screens.is_none() && !s.probing {
                s.start_probe();
            }
        });
    }

    pub fn is_visible(&self) -> bool {
        self.with_state(|s| s.visible).unwrap_or(false)
    }

    pub fn tooltip_text(&self) -> String {
        self.with_state(|s| crate::tray::format_tooltip(&s.displays))
            .unwrap_or_else(|| "Screen Brightness".to_string())
    }

    pub fn toggle(&self, anchor: RECT) {
        self.with_state(|s| {
            if s.visible {
                s.hide();
            } else if s
                .last_hidden
                .is_some_and(|t| t.elapsed() < Duration::from_millis(250))
            {
                // Click on tray icon just deactivated & hid the flyout; keep it closed.
            } else {
                s.show(anchor);
            }
        });
    }

    pub fn scroll_from_tray(&self, raw_delta: i32) {
        self.with_state(|s| {
            if !s.visible {
                if s.screens.is_none() && !s.probing {
                    s.pending_wheel_notches = 0;
                    s.wheel_session = true;
                    s.start_probe();
                } else {
                    s.wheel_session = true;
                }
                unsafe {
                    let _ = SetTimer(Some(s.hwnd), TIMER_WHEEL_IDLE, WHEEL_IDLE_MS, None);
                }
            }

            let notches = s.take_wheel_notches(raw_delta);
            if notches == 0 {
                return;
            }
            if s.probing {
                s.pending_wheel_notches += notches;
            }
            if let Some(first_avail) = s.available_indices().into_iter().next() {
                s.nudge_notches(first_avail, notches);
            }
        });
    }

    pub fn refresh_or_open(&self, anchor: RECT) {
        self.with_state(|s| {
            if s.visible {
                s.start_probe();
                unsafe {
                    let _ = InvalidateRect(Some(s.hwnd), None, false);
                }
            } else {
                s.show(anchor);
            }
        });
    }

    pub fn on_display_change(&self) {
        self.with_state(|s| {
            if s.visible || s.wheel_session {
                s.start_probe();
            } else if !s.probing {
                s.start_probe();
            }
        });
    }

    pub fn on_theme_change(&self) {
        self.with_state(|s| {
            s.apply_theme_attrs();
            if s.visible {
                unsafe {
                    let _ = InvalidateRect(Some(s.hwnd), None, false);
                }
            }
        });
    }

    pub fn is_linked(&self) -> bool {
        self.with_state(|s| s.linked).unwrap_or(false)
    }

    pub fn toggle_link(&self) {
        self.with_state(|s| {
            s.linked = !s.linked;
            if s.visible {
                unsafe {
                    let _ = InvalidateRect(Some(s.hwnd), None, false);
                }
            }
        });
    }
}

impl Drop for Flyout {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

unsafe extern "system" fn flyout_wndproc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut FlyoutState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    let state = unsafe { &mut *ptr };

    match msg {
        WM_BRIGHTNESS_READY => {
            if lp.0 != 0 {
                let new_list = unsafe { *Box::from_raw(lp.0 as *mut Vec<DisplaySnapshot>) };
                state.probing = false;
                for (i, d) in new_list.into_iter().enumerate() {
                    if state.dragging == Some(i) {
                        continue;
                    }
                    if i < state.displays.len() {
                        if d.available || !state.displays[i].available {
                            state.displays[i] = d;
                        }
                    } else {
                        state.displays.push(d);
                    }
                }
                let pending = std::mem::take(&mut state.pending_wheel_notches);
                if pending != 0
                    && let Some(first_avail) = state.available_indices().into_iter().next()
                {
                    state.nudge_notches(first_avail, pending);
                }
                state.notify_tooltip();
                if !state.visible && !state.wheel_session {
                    state.screens = None;
                }
                if state.visible {
                    if let Some(anchor) = state.last_anchor {
                        state.position_for_anchor(anchor);
                    }
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wp.0 == TIMER_WHEEL_IDLE {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_WHEEL_IDLE);
                }
                if !state.visible {
                    state.wheel_session = false;
                    state.pending_wheel_notches = 0;
                    state.wheel_accum = 0;
                    state.screens = None;
                }
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                state.hide();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let pt = point_from_lparam(lp);
            let mut client = RECT::default();
            unsafe {
                let _ = GetClientRect(hwnd, &mut client);
            }
            let dpi = window_dpi(hwnd);
            if let Some(lr) = state.link_rect(client.right, dpi)
                && pt_in_rect(pt, lr)
            {
                state.linked = !state.linked;
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(0);
            }
            if let Some(disp_idx) = state.hit_track_row(pt, client.right, dpi)
                && let Some(row_pos) = state.row_pos_of(disp_idx)
            {
                let tr = state.track_rect(row_pos, client.right, dpi);
                let frac = fraction_at_x(pt.x, tr);
                state.dragging = Some(disp_idx);
                unsafe {
                    SetCapture(hwnd);
                }
                state.set_fraction(disp_idx, frac);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let pt = point_from_lparam(lp);
            let mut client = RECT::default();
            unsafe {
                let _ = GetClientRect(hwnd, &mut client);
            }
            let dpi = window_dpi(hwnd);

            if !state.tracking_leave {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    if TrackMouseEvent(&mut tme).is_ok() {
                        state.tracking_leave = true;
                    }
                }
            }

            if let Some(disp_idx) = state.dragging
                && let Some(row_pos) = state.row_pos_of(disp_idx)
            {
                let tr = state.track_rect(row_pos, client.right, dpi);
                let frac = fraction_at_x(pt.x, tr);
                state.set_fraction(disp_idx, frac);
                return LRESULT(0);
            }

            let new_hover_link = state
                .link_rect(client.right, dpi)
                .is_some_and(|r| pt_in_rect(pt, r));
            let new_hover_row = state.hit_track_row(pt, client.right, dpi);
            if new_hover_link != state.hover_link || new_hover_row != state.hover_row {
                state.hover_link = new_hover_link;
                state.hover_row = new_hover_row;
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if state.dragging.take().is_some() {
                unsafe {
                    let _ = ReleaseCapture();
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.tracking_leave = false;
            if state.hover_row.take().is_some() || std::mem::take(&mut state.hover_link) {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) as i16) as i32;
            let notches = state.take_wheel_notches(delta);
            let target = state
                .hover_row
                .or_else(|| state.available_indices().into_iter().next());
            if notches != 0
                && let Some(idx) = target
            {
                state.nudge_notches(idx, notches);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wp.0 as u16;
            if vk == VK_ESCAPE.0 {
                state.hide();
            } else if vk == VK_LEFT.0 || vk == VK_DOWN.0 {
                if let Some(idx) = state.available_indices().into_iter().next() {
                    state.nudge_notches(idx, -1);
                }
            } else if (vk == VK_RIGHT.0 || vk == VK_UP.0)
                && let Some(idx) = state.available_indices().into_iter().next()
            {
                state.nudge_notches(idx, 1);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            paint_flyout(hwnd, state);
            LRESULT(0)
        }
        WM_NCDESTROY => unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_WHEEL_IDLE);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
            DefWindowProcW(hwnd, msg, wp, lp)
        },
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn point_from_lparam(lp: LPARAM) -> POINT {
    POINT {
        x: (lp.0 as i16) as i32,
        y: ((lp.0 >> 16) as i16) as i32,
    }
}

fn pt_in_rect(pt: POINT, r: RECT) -> bool {
    pt.x >= r.left && pt.x <= r.right && pt.y >= r.top && pt.y <= r.bottom
}

fn fraction_at_x(x: i32, track: RECT) -> f32 {
    let w = (track.right - track.left).max(1) as f32;
    ((x - track.left) as f32 / w).clamp(0.0, 1.0)
}

// ------------------------------------------------------------------ Anti-aliased 32-bit DIB drawing

fn fill_bg(pixels: &mut [u8], c: Rgb) {
    for px in pixels.chunks_exact_mut(4) {
        px[0] = c.b;
        px[1] = c.g;
        px[2] = c.r;
        px[3] = 255;
    }
}

fn blend_pixel(pixels: &mut [u8], idx: usize, c: Rgb, cov: f32) {
    if cov <= 0.0 {
        return;
    }
    if cov >= 1.0 {
        pixels[idx] = c.b;
        pixels[idx + 1] = c.g;
        pixels[idx + 2] = c.r;
        pixels[idx + 3] = 255;
        return;
    }
    let inv = 1.0 - cov;
    pixels[idx] = (f32::from(pixels[idx]) * inv + f32::from(c.b) * cov).round() as u8;
    pixels[idx + 1] = (f32::from(pixels[idx + 1]) * inv + f32::from(c.g) * cov).round() as u8;
    pixels[idx + 2] = (f32::from(pixels[idx + 2]) * inv + f32::from(c.r) * cov).round() as u8;
    pixels[idx + 3] = 255;
}

fn draw_aa_rounded_rect(
    pixels: &mut [u8],
    w: i32,
    h: i32,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    radius: f32,
    color: Rgb,
    alpha: f32,
) {
    if right <= left || bottom <= top {
        return;
    }
    let half_w = (right - left) * 0.5;
    let half_h = (bottom - top) * 0.5;
    let r = radius.min(half_w).min(half_h).max(0.0);
    let cx = (left + right) * 0.5;
    let cy = (top + bottom) * 0.5;
    let inner_w = (half_w - r).max(0.0);
    let inner_h = (half_h - r).max(0.0);

    let x0 = (left.floor() as i32 - 1).max(0);
    let y0 = (top.floor() as i32 - 1).max(0);
    let x1 = (right.ceil() as i32 + 1).min(w);
    let y1 = (bottom.ceil() as i32 + 1).min(h);

    for y in y0..y1 {
        let py = y as f32 + 0.5;
        let dy = (py - cy).abs() - inner_h;
        for x in x0..x1 {
            let px = x as f32 + 0.5;
            let dx = (px - cx).abs() - inner_w;
            let sdf = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - r;
            let cov = (0.5 - sdf).clamp(0.0, 1.0) * alpha;
            if cov > 0.0 {
                let idx = ((y * w + x) * 4) as usize;
                blend_pixel(pixels, idx, color, cov);
            }
        }
    }
}

fn draw_aa_circle(
    pixels: &mut [u8],
    w: i32,
    h: i32,
    cx: f32,
    cy: f32,
    radius: f32,
    color: Rgb,
    alpha: f32,
) {
    if radius <= 0.0 {
        return;
    }
    let x0 = ((cx - radius).floor() as i32 - 1).max(0);
    let y0 = ((cy - radius).floor() as i32 - 1).max(0);
    let x1 = ((cx + radius).ceil() as i32 + 1).min(w);
    let y1 = ((cy + radius).ceil() as i32 + 1).min(h);

    for y in y0..y1 {
        let py = y as f32 + 0.5 - cy;
        for x in x0..x1 {
            let px = x as f32 + 0.5 - cx;
            let sdf = (px * px + py * py).sqrt() - radius;
            let cov = (0.5 - sdf).clamp(0.0, 1.0) * alpha;
            if cov > 0.0 {
                let idx = ((y * w + x) * 4) as usize;
                blend_pixel(pixels, idx, color, cov);
            }
        }
    }
}

fn paint_flyout(hwnd: HWND, state: &FlyoutState) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut client = RECT::default();
        let _ = GetClientRect(hwnd, &mut client);
        let w = client.right.max(1);
        let h = client.bottom.max(1);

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
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let mem_dc = CreateCompatibleDC(Some(hdc));
        let Ok(dib) = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(mem_dc);
            let _ = EndPaint(hwnd, &ps);
            return;
        };
        let old_bmp = SelectObject(mem_dc, dib.into());

        let dpi = window_dpi(hwnd);
        let c = Colors::for_theme(state.dark);
        let avail = state.available_indices();

        if !bits.is_null() {
            let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
            fill_bg(pixels, c.bg);

            // Slider tracks & thumbs
            for (pos, &disp_idx) in avail.iter().enumerate() {
                let d = &state.displays[disp_idx];
                let tr = state.track_rect(pos, w, dpi);
                let th = (tr.bottom - tr.top) as f32;
                let radius = th * 0.5;

                // Full track
                draw_aa_rounded_rect(
                    pixels,
                    w,
                    h,
                    tr.left as f32,
                    tr.top as f32,
                    tr.right as f32,
                    tr.bottom as f32,
                    radius,
                    c.track,
                    1.0,
                );

                // Active fill
                let frac = d.fraction();
                let track_w = (tr.right - tr.left).max(1) as f32;
                let fill_x = tr.left as f32 + track_w * frac;
                if fill_x > tr.left as f32 + 1.0 {
                    draw_aa_rounded_rect(
                        pixels,
                        w,
                        h,
                        tr.left as f32,
                        tr.top as f32,
                        fill_x.min(tr.right as f32),
                        tr.bottom as f32,
                        radius,
                        c.accent,
                        1.0,
                    );
                }

                // Thumb (soft shadow + crisp white ring + inner accent dot)
                let active = state.dragging == Some(disp_idx) || state.hover_row == Some(disp_idx);
                let thumb_r = scale(if active { 8 } else { 7 }, dpi) as f32;
                let inner_r = scale(if active { 4 } else { 3 }, dpi) as f32 + 0.5;
                let thumb_cx = fill_x.clamp(tr.left as f32 + thumb_r * 0.5, tr.right as f32 - thumb_r * 0.5);
                let thumb_cy = (tr.top + tr.bottom) as f32 * 0.5;

                draw_aa_circle(pixels, w, h, thumb_cx, thumb_cy + 0.8, thumb_r + 1.4, c.shadow, 0.35);
                draw_aa_circle(pixels, w, h, thumb_cx, thumb_cy, thumb_r, c.thumb, 1.0);
                draw_aa_circle(pixels, w, h, thumb_cx, thumb_cy, inner_r, c.accent, 1.0);
            }

            // Optional compact "Link all" pill when >1 display is available
            if let Some(lr) = state.link_rect(w, dpi) {
                let pill_color = if state.linked {
                    c.pill_active
                } else if state.hover_link {
                    c.pill_hover
                } else {
                    c.pill
                };
                let pr = (lr.bottom - lr.top) as f32 * 0.5;
                draw_aa_rounded_rect(
                    pixels,
                    w,
                    h,
                    lr.left as f32,
                    lr.top as f32,
                    lr.right as f32,
                    lr.bottom as f32,
                    pr,
                    pill_color,
                    1.0,
                );
            }
        }
        let _ = GdiFlush();

        let _ = SetBkMode(mem_dc, TRANSPARENT);
        let pad_x = scale(LOGICAL_PAD_X, dpi);
        let pad_y = scale(LOGICAL_PAD_Y, dpi);
        let font_label = create_font(scale(13, dpi), FW_MEDIUM.0 as i32);
        let font_pct = create_font(scale(13, dpi), FW_SEMIBOLD.0 as i32);
        let font_small = create_font(scale(11, dpi), FW_SEMIBOLD.0 as i32);
        let old_font = SelectObject(mem_dc, font_label.into());

        if avail.is_empty() {
            let _ = SetTextColor(mem_dc, COLORREF(c.muted_cref));
            let mut empty_r = RECT {
                left: pad_x,
                top: pad_y,
                right: w - pad_x,
                bottom: h - scale(LOGICAL_BOTTOM_PAD, dpi),
            };
            let msg = if state.probing {
                "Detecting displays..."
            } else {
                "No controllable display found"
            };
            draw_text(mem_dc, msg, &mut empty_r, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        } else {
            let pct_w = scale(42, dpi);
            let label_h = scale(20, dpi);
            for (pos, &disp_idx) in avail.iter().enumerate() {
                let d = &state.displays[disp_idx];
                let row_top = pad_y + (pos as i32) * scale(LOGICAL_ROW_H, dpi);

                SelectObject(mem_dc, font_label.into());
                let _ = SetTextColor(mem_dc, COLORREF(c.text_cref));
                let mut name_r = RECT {
                    left: pad_x,
                    top: row_top,
                    right: w - pad_x - pct_w,
                    bottom: row_top + label_h,
                };
                draw_text(
                    mem_dc,
                    &d.name,
                    &mut name_r,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );

                SelectObject(mem_dc, font_pct.into());
                let _ = SetTextColor(mem_dc, COLORREF(c.muted_cref));
                let mut pct_r = RECT {
                    left: w - pad_x - pct_w,
                    top: row_top,
                    right: w - pad_x,
                    bottom: row_top + label_h,
                };
                let pct_txt = format!("{}%", d.percent());
                draw_text(mem_dc, &pct_txt, &mut pct_r, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            }

            if let Some(lr) = state.link_rect(w, dpi) {
                SelectObject(mem_dc, font_small.into());
                let pill_text_col = if state.linked {
                    c.pill_active_text_cref
                } else {
                    c.text_cref
                };
                let _ = SetTextColor(mem_dc, COLORREF(pill_text_col));
                let mut tr = lr;
                let label = if state.linked { "Linked" } else { "Link all" };
                draw_text(mem_dc, label, &mut tr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
        }

        SelectObject(mem_dc, old_font);
        let _ = DeleteObject(font_label.into());
        let _ = DeleteObject(font_pct.into());
        let _ = DeleteObject(font_small.into());

        let _ = BitBlt(hdc, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(dib.into());
        let _ = DeleteDC(mem_dc);
        let _ = EndPaint(hwnd, &ps);
    }
}

unsafe fn create_font(height: i32, weight: i32) -> windows::Win32::Graphics::Gdi::HFONT {
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            FONT_CHARSET(0),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        )
    }
}

unsafe fn draw_text(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    text: &str,
    rect: &mut RECT,
    flags: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT,
) {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        DrawTextW(hdc, &mut wide, rect, flags);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work() -> RECT {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        }
    }

    #[test]
    fn places_above_bottom_taskbar_and_clamps_right_edge() {
        let anchor = RECT {
            left: 1850,
            top: 1032,
            right: 1890,
            bottom: 1080,
        };
        let r = compute_flyout_rect(anchor, work(), 264, 64, 12);
        assert_eq!(r.bottom, 1032 - 12);
        assert_eq!(r.right, 1920 - 12);
        assert_eq!(r.right - r.left, 264);
        assert_eq!(r.bottom - r.top, 64);
    }

    #[test]
    fn places_below_top_taskbar() {
        let work = RECT {
            left: 0,
            top: 48,
            right: 1920,
            bottom: 1080,
        };
        let anchor = RECT {
            left: 1700,
            top: 0,
            right: 1740,
            bottom: 48,
        };
        let r = compute_flyout_rect(anchor, work, 264, 64, 12);
        assert_eq!(r.top, 48 + 12);
    }

    #[test]
    fn places_beside_left_and_right_taskbars() {
        let left_work = RECT {
            left: 60,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let left_anchor = RECT {
            left: 0,
            top: 900,
            right: 60,
            bottom: 940,
        };
        let rl = compute_flyout_rect(left_anchor, left_work, 264, 64, 12);
        assert_eq!(rl.left, 60 + 12);

        let right_work = RECT {
            left: 0,
            top: 0,
            right: 1860,
            bottom: 1080,
        };
        let right_anchor = RECT {
            left: 1860,
            top: 900,
            right: 1920,
            bottom: 940,
        };
        let rr = compute_flyout_rect(right_anchor, right_work, 264, 64, 12);
        assert_eq!(rr.right, 1860 - 12);
    }

    #[test]
    fn aa_circle_draws_center_without_clipping() {
        let mut buf = vec![0u8; 20 * 20 * 4];
        fill_bg(&mut buf, Rgb::new(34, 34, 34));
        draw_aa_circle(&mut buf, 20, 20, 10.0, 10.0, 5.0, Rgb::new(255, 255, 255), 1.0);
        let center_idx = (10 * 20 + 10) * 4;
        assert_eq!(&buf[center_idx..center_idx + 4], &[255, 255, 255, 255]);
        assert_eq!(&buf[0..4], &[34, 34, 34, 255]);
    }

    #[test]
    fn step_percent_by_5_snaps_non_multiples_and_clamps() {
        assert_eq!(step_percent_by_5(23, 1), 25);
        assert_eq!(step_percent_by_5(23, -1), 20);
        assert_eq!(step_percent_by_5(23, 2), 30);
        assert_eq!(step_percent_by_5(23, -2), 15);
        assert_eq!(step_percent_by_5(25, 1), 30);
        assert_eq!(step_percent_by_5(25, -1), 20);
        assert_eq!(step_percent_by_5(2, -1), 0);
        assert_eq!(step_percent_by_5(0, -1), 0);
        assert_eq!(step_percent_by_5(98, 1), 100);
        assert_eq!(step_percent_by_5(100, 1), 100);
        assert_eq!(step_percent_by_5(23, 0), 23);
    }
}
