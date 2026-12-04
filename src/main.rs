#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod brightness;
mod flyout;
mod icon;
mod theme;
mod tray;

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Shell::NIN_SELECT;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, DispatchMessageW, GWLP_USERDATA,
    GetCursorPos, GetMessageW, GetWindowLongPtrW, HICON, MSG, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SetWindowLongPtrW, TranslateMessage, WM_APP, WM_CONTEXTMENU,
    WM_DISPLAYCHANGE, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_MOUSEMOVE, WM_SETTINGCHANGE, WNDCLASSW,
    WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::w;

use flyout::Flyout;
use tray::{GestureFilter, MenuAction, TrayIcon, TrayWheelHook};

const WM_TRAY: u32 = WM_APP + 22;
const WM_TRAY_WHEEL: u32 = WM_APP + 23;
const WM_UPDATE_TOOLTIP: u32 = WM_APP + 24;

struct Controller {
    tray: TrayIcon,
    _wheel_hook: Option<TrayWheelHook>,
    last_rect_sync: Option<Instant>,
    icon: HICON,
    dark_taskbar: bool,
    gesture: GestureFilter,
    flyout: Flyout,
}

impl Controller {
    fn sync_tray_rect(&mut self) {
        if let Some(r) = self.tray.rect() {
            tray::set_cached_tray_rect(r);
            self.last_rect_sync = Some(Instant::now());
        }
    }

    fn sync_tooltip(&self) {
        if self.flyout.is_visible() {
            self.tray.clear_tooltip();
        } else {
            self.tray.update_tooltip(&self.flyout.tooltip_text());
        }
    }

    fn anchor(&self) -> RECT {
        if let Some(r) = self.tray.rect() {
            tray::set_cached_tray_rect(r);
            return r;
        }
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        RECT {
            left: pt.x - 12,
            top: pt.y - 12,
            right: pt.x + 12,
            bottom: pt.y + 12,
        }
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        if !self.icon.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

fn run_probe() {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
    let displays = brightness::probe_once();
    println!("Detected {} display(s):", displays.len());
    for (i, d) in displays.iter().enumerate() {
        println!(
            "  [{i}] name={:?} kind={} available={} value={}/{} (min={})",
            d.name,
            d.kind.label(),
            d.available,
            d.value,
            d.max,
            d.min
        );
    }
}

fn main() {
    if std::env::args().any(|a| a == "--probe") {
        run_probe();
        return;
    }

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mutex = CreateMutexW(None, false, w!("Local\\BrightnessTray.SingleInstance"));
        if mutex.is_ok() && GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }

        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("brightness_tray.Controller");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(controller_wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("create controller window");

        let dark_taskbar = theme::system_uses_dark();
        let hicon = icon::create_sun_icon(dark_taskbar);
        let mut tray_icon = TrayIcon::new(hwnd, WM_TRAY);
        tray_icon.add(hicon, "Screen Brightness");

        let wheel_hook = TrayWheelHook::install(hwnd, WM_TRAY_WHEEL);
        let mut controller = Box::new(Controller {
            tray: tray_icon,
            _wheel_hook: wheel_hook,
            last_rect_sync: None,
            icon: hicon,
            dark_taskbar,
            gesture: GestureFilter::default(),
            flyout: Flyout::new(hwnd, WM_UPDATE_TOOLTIP),
        });
        controller.sync_tray_rect();
        controller.flyout.probe_background();
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *controller as *mut Controller as isize);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(hwnd);
        drop(controller);
        let _ = mutex;
    }
}

unsafe extern "system" fn controller_wndproc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();
    let taskbar_created =
        *TASKBAR_CREATED.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });

    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut Controller;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    let ctrl = unsafe { &mut *ptr };

    match msg {
        WM_TRAY => {
            match (lp.0 as u32) & 0xFFFF {
                x if x == WM_MOUSEMOVE => {
                    if ctrl
                        .last_rect_sync
                        .is_none_or(|t| t.elapsed() >= Duration::from_millis(400))
                    {
                        ctrl.sync_tray_rect();
                    }
                }
                x if x == WM_LBUTTONUP || x == NIN_SELECT || x == WM_LBUTTONDBLCLK => {
                    if ctrl.gesture.accept() {
                        let anchor = ctrl.anchor();
                        ctrl.flyout.toggle(anchor);
                        ctrl.sync_tooltip();
                    }
                }
                x if x == WM_CONTEXTMENU => {
                    let dark = theme::system_uses_dark();
                    let auto = autostart::is_enabled();
                    if let Some(action) =
                        tray::show_context_menu(hwnd, ctrl.flyout.is_linked(), auto, dark)
                    {
                        match action {
                            MenuAction::ToggleLink => ctrl.flyout.toggle_link(),
                            MenuAction::Refresh => {
                                let anchor = ctrl.anchor();
                                ctrl.flyout.refresh_or_open(anchor);
                                ctrl.sync_tooltip();
                            }
                            MenuAction::ToggleAutostart => {
                                let _ = autostart::set_enabled(!auto);
                            }
                            MenuAction::Quit => unsafe {
                                ctrl.tray.remove();
                                PostQuitMessage(0);
                            },
                        }
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_TRAY_WHEEL => {
            let delta = (wp.0 as isize) as i32;
            ctrl.flyout.scroll_from_tray(delta);
            LRESULT(0)
        }
        WM_UPDATE_TOOLTIP => {
            ctrl.sync_tooltip();
            LRESULT(0)
        }
        m if m == taskbar_created && taskbar_created != 0 => {
            let tip = if ctrl.flyout.is_visible() {
                String::new()
            } else {
                ctrl.flyout.tooltip_text()
            };
            ctrl.tray.readd(ctrl.icon, &tip);
            if ctrl.flyout.is_visible() {
                ctrl.tray.clear_tooltip();
            }
            ctrl.sync_tray_rect();
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            let dark_tb = theme::system_uses_dark();
            if dark_tb != ctrl.dark_taskbar {
                ctrl.dark_taskbar = dark_tb;
                let new_icon = icon::create_sun_icon(dark_tb);
                ctrl.tray.update_icon(new_icon);
                if !ctrl.icon.is_invalid() {
                    unsafe {
                        let _ = DestroyIcon(ctrl.icon);
                    }
                }
                ctrl.icon = new_icon;
            }
            ctrl.sync_tray_rect();
            ctrl.flyout.on_theme_change();
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            ctrl.sync_tray_rect();
            ctrl.flyout.on_display_change();
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
