use std::collections::HashMap;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Devices::Display::{
    DISPLAY_BRIGHTNESS, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, DestroyPhysicalMonitors,
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, GetMonitorBrightness,
    GetNumberOfPhysicalMonitorsFromHMONITOR, GetPhysicalMonitorsFromHMONITOR,
    GetVCPFeatureAndVCPFeatureReply, IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS,
    IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS, PHYSICAL_MONITOR, QDC_ONLY_ACTIVE_PATHS,
    QueryDisplayConfig, SetMonitorBrightness, SetVCPFeature,
};
use windows::Win32::Foundation::{
    CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, LPARAM, POINT, RECT, RPC_E_TOO_LATE,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MONITORINFOEXW, MonitorFromPoint,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    CoInitializeSecurity, CoSetProxyBlanket, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::{
    VARIANT, VT_BSTR, VT_I2, VT_I4, VT_INT, VT_UI1, VT_UI2, VT_UI4, VT_UINT, VariantClear,
};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE, WbemLocator,
};
use windows::core::{BOOL, BSTR, w};

const TRIES: u32 = 3;
const RETRY_AFTER: Duration = Duration::from_millis(250);
const WRITE_GAP: Duration = Duration::from_millis(150);
const VCP_LUMINANCE: u8 = 0x10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayKind {
    InternalLcd,
    InternalWmi,
    ExternalDdc,
}

impl DisplayKind {
    pub fn label(self) -> &'static str {
        match self {
            DisplayKind::InternalLcd => "Internal (LCD)",
            DisplayKind::InternalWmi => "Internal (WMI)",
            DisplayKind::ExternalDdc => "External (DDC/CI)",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplaySnapshot {
    pub name: String,
    pub kind: DisplayKind,
    pub available: bool,
    pub min: u32,
    pub value: u32,
    pub max: u32,
}

impl DisplaySnapshot {
    pub fn fraction(&self) -> f32 {
        to_fraction(self.min, self.value, self.max)
    }

    pub fn value_at(&self, fraction: f32) -> u32 {
        from_fraction(self.min, self.max, fraction)
    }

    pub fn percent(&self) -> u32 {
        (self.fraction() * 100.0).round() as u32
    }
}

pub fn to_fraction(min: u32, value: u32, max: u32) -> f32 {
    if max <= min {
        return 0.0;
    }
    (value.clamp(min, max) - min) as f32 / (max - min) as f32
}

pub fn from_fraction(min: u32, max: u32, fraction: f32) -> u32 {
    if max <= min {
        return min;
    }
    let f = if fraction.is_nan() {
        0.0
    } else {
        fraction.clamp(0.0, 1.0)
    };
    min + (f * (max - min) as f32).round() as u32
}

pub fn primary_first<T: PartialEq + Copy>(all: Vec<T>, primary: T) -> Vec<T> {
    let mut out: Vec<T> = all.iter().copied().filter(|m| *m == primary).take(1).collect();
    out.extend(all.into_iter().filter(|m| *m != primary));
    out
}

pub fn lcd_level(on_mains: u8, on_battery: u8, mains_now: bool) -> u32 {
    u32::from(if mains_now { on_mains } else { on_battery }.min(100))
}

enum Msg {
    Write,
    Quit,
}

pub struct Screens {
    queue: Arc<Mutex<Vec<Option<u32>>>>,
    wake: std::sync::mpsc::Sender<Msg>,
}

impl Screens {
    pub fn set(&self, index: usize, value: u32) {
        if let Ok(mut q) = self.queue.lock() {
            if q.len() <= index {
                q.resize(index + 1, None);
            }
            q[index] = Some(value);
        }
        let _ = self.wake.send(Msg::Write);
    }
}

impl Drop for Screens {
    fn drop(&mut self) {
        let _ = self.wake.send(Msg::Quit);
    }
}

pub fn open_all(callback: impl Fn(Vec<DisplaySnapshot>) + Send + 'static) -> Screens {
    let queue = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = channel::<Msg>();
    let q = queue.clone();
    let _ = std::thread::Builder::new()
        .name("brightness-worker".into())
        .spawn(move || worker_main(rx, q, callback));
    Screens { queue, wake: tx }
}

pub fn probe_once() -> Vec<DisplaySnapshot> {
    let (tx, rx) = channel();
    let screens = open_all(move |list| {
        let _ = tx.send(list);
    });
    let res = rx.recv_timeout(Duration::from_secs(10)).unwrap_or_default();
    drop(screens);
    res
}

enum InternalBackend {
    Lcd(Lcd),
    Wmi(WmiPanel),
}

impl InternalBackend {
    fn write(&self, value: u32) {
        match self {
            InternalBackend::Lcd(l) => l.write(value),
            InternalBackend::Wmi(w) => w.write(value),
        }
    }
}

enum SlotBackend {
    Internal(InternalBackend),
    External(Monitors),
}

struct DiscoveredDisplay {
    snapshot: DisplaySnapshot,
    backend: Option<SlotBackend>,
    is_primary: bool,
}

fn worker_main(
    rx: Receiver<Msg>,
    queue: Arc<Mutex<Vec<Option<u32>>>>,
    callback: impl Fn(Vec<DisplaySnapshot>),
) {
    init_mta();
    let mut slots = discover_displays();
    let snaps: Vec<DisplaySnapshot> = slots.iter().map(|d| d.snapshot.clone()).collect();
    let any_available = snaps.iter().any(|s| s.available);
    callback(snaps);
    if !any_available {
        return;
    }

    while let Ok(msg) = rx.recv() {
        if matches!(msg, Msg::Quit) {
            break;
        }
        let asked: Vec<Option<u32>> = queue
            .lock()
            .map(|mut q| q.iter_mut().map(Option::take).collect())
            .unwrap_or_default();
        for (i, v) in asked.into_iter().enumerate() {
            let Some(v) = v else { continue };
            let Some(slot) = slots.get_mut(i) else { continue };
            if !slot.snapshot.available {
                continue;
            }
            let clamped = v.clamp(slot.snapshot.min, slot.snapshot.max);
            if let Some(backend) = &slot.backend {
                match backend {
                    SlotBackend::Internal(b) => b.write(clamped),
                    SlotBackend::External(m) => m.write(clamped),
                }
            }
        }
    }
}

fn discover_displays() -> Vec<DiscoveredDisplay> {
    let path_info = query_display_paths();
    let hmonitors = enumerate_hmonitors();

    // Find whether any active display path is marked internal (laptop panel).
    let internal_meta = path_info.values().find(|m| m.is_internal).cloned();

    // Try laptop internal panel: first \\.\LCD, then WMI ROOT\WMI fallback.
    let internal_slot = try_open_internal(internal_meta.as_ref());
    let has_internal_backend = internal_slot.is_some();

    // Match each HMONITOR to QueryDisplayConfig metadata (friendly name + internal flag).
    let mut ext_candidates: Vec<(usize, HMONITOR, Option<DisplayPathMeta>, bool)> = Vec::new();
    let mut internal_is_primary = false;

    for (idx, &raw_hmon) in hmonitors.iter().enumerate() {
        let hmon = HMONITOR(raw_hmon as *mut _);
        let gdi_name = monitor_gdi_name(hmon);
        let meta = gdi_name.as_deref().and_then(|g| path_info.get(g)).cloned();
        let is_internal = meta.as_ref().is_some_and(|m| m.is_internal);
        let is_primary = idx == 0;
        if is_internal && is_primary {
            internal_is_primary = true;
        }
        if is_internal && has_internal_backend {
            continue;
        }
        ext_candidates.push((idx, hmon, meta, is_primary));
    }

    // Probe external monitors in parallel so one unresponsive monitor doesn't stall others.
    let ext_results: Vec<(usize, DiscoveredDisplay)> = std::thread::scope(|s| {
        let handles: Vec<_> = ext_candidates
            .into_iter()
            .map(|(order_idx, hmon, meta, is_primary)| {
                let raw = hmon.0 as isize;
                s.spawn(move || {
                    init_mta();
                    let h = HMONITOR(raw as *mut _);
                    let (monitors, mut snap) = reading_of(h, meta.as_ref(), order_idx + 1);
                    if !snap.available {
                        snap.kind = DisplayKind::ExternalDdc;
                    }
                    (order_idx, monitors, snap, is_primary)
                })
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|h| h.join().ok())
            .map(|(order_idx, monitors, snap, is_primary)| {
                (
                    order_idx,
                    DiscoveredDisplay {
                        snapshot: snap,
                        backend: monitors.map(SlotBackend::External),
                        is_primary,
                    },
                )
            })
            .collect()
    });

    let mut all: Vec<(usize, DiscoveredDisplay)> = Vec::new();
    if let Some(mut slot) = internal_slot {
        slot.is_primary = internal_is_primary;
        let internal_order = if internal_is_primary { 0 } else { usize::MAX / 2 };
        all.push((internal_order, slot));
    }
    all.extend(ext_results);
    all.sort_by_key(|(order, d)| (!d.is_primary, *order));
    all.into_iter().map(|(_, d)| d).collect()
}

fn try_open_internal(meta: Option<&DisplayPathMeta>) -> Option<DiscoveredDisplay> {
    let default_name = meta
        .map(|m| m.friendly_name.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Built-in Display")
        .to_string();

    if let Some(lcd) = Lcd::open()
        && let Some(mut snap) = lcd.read(&default_name)
    {
        snap.kind = DisplayKind::InternalLcd;
        return Some(DiscoveredDisplay {
            snapshot: snap,
            backend: Some(SlotBackend::Internal(InternalBackend::Lcd(lcd))),
            is_primary: false,
        });
    }

    if let Some((wmi, snap)) = WmiPanel::open(&default_name) {
        return Some(DiscoveredDisplay {
            snapshot: snap,
            backend: Some(SlotBackend::Internal(InternalBackend::Wmi(wmi))),
            is_primary: false,
        });
    }

    None
}

fn init_mta() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().to_string()
}

#[derive(Clone, Debug)]
struct DisplayPathMeta {
    friendly_name: String,
    is_internal: bool,
}

fn query_display_paths() -> HashMap<String, DisplayPathMeta> {
    let mut map = HashMap::new();
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm).is_err() {
            return map;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut np,
            paths.as_mut_ptr(),
            &mut nm,
            modes.as_mut_ptr(),
            None,
        )
        .is_err()
        {
            return map;
        }

        for p in paths.iter().take(np as usize) {
            let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            src.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: p.sourceInfo.adapterId,
                id: p.sourceInfo.id,
            };
            if DisplayConfigGetDeviceInfo(&mut src.header) != 0 {
                continue;
            }
            let gdi_name = from_wide(&src.viewGdiDeviceName);
            if gdi_name.is_empty() {
                continue;
            }

            let mut tgt = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
            tgt.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                adapterId: p.targetInfo.adapterId,
                id: p.targetInfo.id,
            };
            let (friendly_name, is_internal) = if DisplayConfigGetDeviceInfo(&mut tgt.header) == 0 {
                let name = from_wide(&tgt.monitorFriendlyDeviceName);
                let tech = tgt.outputTechnology;
                let internal = tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
                    || tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS
                    || tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
                    || tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED;
                (name, internal)
            } else {
                (String::new(), false)
            };

            map.entry(gdi_name).or_insert(DisplayPathMeta {
                friendly_name,
                is_internal,
            });
        }
    }
    map
}

fn monitor_gdi_name(hmon: HMONITOR) -> Option<String> {
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let ok = unsafe {
        GetMonitorInfoW(hmon, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool()
    };
    if !ok {
        return None;
    }
    let name = from_wide(&mi.szDevice);
    (!name.is_empty()).then_some(name)
}

unsafe extern "system" fn collect_display(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    list: LPARAM,
) -> BOOL {
    unsafe {
        (*(list.0 as *mut Vec<isize>)).push(monitor.0 as isize);
    }
    BOOL(1)
}

fn enumerate_hmonitors() -> Vec<isize> {
    let mut all: Vec<isize> = Vec::new();
    let primary = unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(collect_display),
            LPARAM(&mut all as *mut Vec<isize> as isize),
        );
        MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY).0 as isize
    };
    primary_first(all, primary)
}

// ------------------------------------------------------------------ Laptop LCD IOCTL

struct Lcd(HANDLE);

unsafe impl Send for Lcd {}

impl Lcd {
    fn open() -> Option<Lcd> {
        unsafe {
            CreateFileW(
                w!(r"\\.\LCD"),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }
        .ok()
        .map(Lcd)
    }

    fn read(&self, name: &str) -> Option<DisplaySnapshot> {
        let (mut levels, mut got) = (DISPLAY_BRIGHTNESS::default(), 0u32);
        unsafe {
            DeviceIoControl(
                self.0,
                IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS,
                None,
                0,
                Some(&mut levels as *mut _ as *mut _),
                size_of::<DISPLAY_BRIGHTNESS>() as u32,
                Some(&mut got),
                None,
            )
        }
        .ok()?;
        let mut power = SYSTEM_POWER_STATUS::default();
        let mains = unsafe { GetSystemPowerStatus(&mut power) }.is_ok() && power.ACLineStatus == 1;
        Some(DisplaySnapshot {
            name: name.to_string(),
            kind: DisplayKind::InternalLcd,
            available: true,
            min: 0,
            value: lcd_level(levels.ucACBrightness, levels.ucDCBrightness, mains),
            max: 100,
        })
    }

    fn write(&self, value: u32) {
        const BOTH: u8 = 3;
        let level = value.min(100) as u8;
        let (levels, mut got) = (
            DISPLAY_BRIGHTNESS {
                ucDisplayPolicy: BOTH,
                ucACBrightness: level,
                ucDCBrightness: level,
            },
            0u32,
        );
        unsafe {
            let _ = DeviceIoControl(
                self.0,
                IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS,
                Some(&levels as *const _ as *const _),
                size_of::<DISPLAY_BRIGHTNESS>() as u32,
                None,
                0,
                Some(&mut got),
                None,
            );
        }
    }
}

impl Drop for Lcd {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

// ------------------------------------------------------------------ Laptop WMI fallback

struct WmiPanel {
    services: IWbemServices,
    object_path: BSTR,
    in_params_def: IWbemClassObject,
}

impl WmiPanel {
    fn open(default_name: &str) -> Option<(WmiPanel, DisplaySnapshot)> {
        unsafe {
            if let Err(e) = CoInitializeSecurity(
                None,
                -1,
                None,
                None,
                RPC_C_AUTHN_LEVEL_DEFAULT,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
                None,
            ) && e.code() != RPC_E_TOO_LATE
            {
                return None;
            }

            let locator: IWbemLocator =
                CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
            let services = locator
                .ConnectServer(
                    &BSTR::from("ROOT\\WMI"),
                    &BSTR::new(),
                    &BSTR::new(),
                    &BSTR::new(),
                    0,
                    &BSTR::new(),
                    None,
                )
                .ok()?;
            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                None,
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )
            .ok()?;

            let enumerator = services
                .ExecQuery(
                    &BSTR::from("WQL"),
                    &BSTR::from("SELECT CurrentBrightness, InstanceName FROM WmiMonitorBrightness"),
                    WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                    None,
                )
                .ok()?;

            let mut objs = [None; 1];
            let mut returned = 0u32;
            let _ = enumerator.Next(WBEM_INFINITE, &mut objs, &mut returned);
            if returned == 0 {
                return None;
            }
            let obj = objs[0].take()?;

            let mut cur_var = VARIANT::default();
            obj.Get(w!("CurrentBrightness"), 0, &mut cur_var, None, None)
                .ok()?;
            let current = variant_to_u32(&mut cur_var)?.min(100);

            let mut inst_var = VARIANT::default();
            obj.Get(w!("InstanceName"), 0, &mut inst_var, None, None)
                .ok()?;
            let instance_name = variant_to_string(&mut inst_var)?;
            if instance_name.is_empty() {
                return None;
            }

            let mut methods_class: Option<IWbemClassObject> = None;
            services
                .GetObject(
                    &BSTR::from("WmiMonitorBrightnessMethods"),
                    Default::default(),
                    None,
                    Some(&mut methods_class),
                    None,
                )
                .ok()?;
            let methods_class = methods_class?;

            let mut in_params_def: Option<IWbemClassObject> = None;
            methods_class
                .GetMethod(
                    w!("WmiSetBrightness"),
                    0,
                    &mut in_params_def,
                    std::ptr::null_mut(),
                )
                .ok()?;
            let in_params_def = in_params_def?;

            let escaped = instance_name.replace('\\', "\\\\").replace('\'', "\\'");
            let object_path = BSTR::from(format!("WmiMonitorBrightnessMethods.InstanceName='{escaped}'"));

            let snap = DisplaySnapshot {
                name: default_name.to_string(),
                kind: DisplayKind::InternalWmi,
                available: true,
                min: 0,
                value: current,
                max: 100,
            };

            Some((
                WmiPanel {
                    services,
                    object_path,
                    in_params_def,
                },
                snap,
            ))
        }
    }

    fn write(&self, value: u32) {
        let level = value.min(100) as u8;
        unsafe {
            let Ok(in_params) = self.in_params_def.SpawnInstance(0) else {
                return;
            };
            let timeout = variant_u32(0);
            let brightness = variant_u8(level);
            if in_params.Put(w!("Timeout"), 0, &timeout, 0).is_err() {
                return;
            }
            if in_params.Put(w!("Brightness"), 0, &brightness, 0).is_err() {
                return;
            }
            let _ = self.services.ExecMethod(
                &self.object_path,
                &BSTR::from("WmiSetBrightness"),
                Default::default(),
                None,
                &in_params,
                None,
                None,
            );
        }
    }
}

fn variant_u32(v: u32) -> VARIANT {
    let mut var = VARIANT::default();
    let mut inner = windows::Win32::System::Variant::VARIANT_0_0::default();
    inner.vt = VT_UI4;
    inner.Anonymous.ulVal = v;
    var.Anonymous.Anonymous = std::mem::ManuallyDrop::new(inner);
    var
}

fn variant_u8(v: u8) -> VARIANT {
    let mut var = VARIANT::default();
    let mut inner = windows::Win32::System::Variant::VARIANT_0_0::default();
    inner.vt = VT_UI1;
    inner.Anonymous.bVal = v;
    var.Anonymous.Anonymous = std::mem::ManuallyDrop::new(inner);
    var
}

unsafe fn variant_to_u32(var: &mut VARIANT) -> Option<u32> {
    unsafe {
        let vt = var.Anonymous.Anonymous.vt;
        let val = match vt {
            VT_UI1 => Some(u32::from(var.Anonymous.Anonymous.Anonymous.bVal)),
            VT_I2 => u32::try_from(var.Anonymous.Anonymous.Anonymous.iVal).ok(),
            VT_UI2 => Some(u32::from(var.Anonymous.Anonymous.Anonymous.uiVal)),
            VT_I4 => u32::try_from(var.Anonymous.Anonymous.Anonymous.lVal).ok(),
            VT_UI4 => Some(var.Anonymous.Anonymous.Anonymous.ulVal),
            VT_INT => u32::try_from(var.Anonymous.Anonymous.Anonymous.intVal).ok(),
            VT_UINT => Some(var.Anonymous.Anonymous.Anonymous.uintVal),
            _ => None,
        };
        let _ = VariantClear(var);
        val
    }
}

unsafe fn variant_to_string(var: &mut VARIANT) -> Option<String> {
    unsafe {
        let vt = var.Anonymous.Anonymous.vt;
        let val = if vt == VT_BSTR {
            Some(var.Anonymous.Anonymous.Anonymous.bstrVal.to_string())
        } else {
            None
        };
        let _ = VariantClear(var);
        val
    }
}

// ------------------------------------------------------------------ External DDC/CI monitors

struct Monitors {
    all: Vec<PHYSICAL_MONITOR>,
    answered: std::cell::Cell<Option<(usize, bool)>>,
    last_write: std::cell::Cell<Option<Instant>>,
}

unsafe impl Send for Monitors {}

impl Monitors {
    fn of(hmon: HMONITOR) -> Option<Monitors> {
        unsafe {
            let mut n = 0u32;
            GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut n).ok()?;
            if n == 0 {
                return None;
            }
            let mut all = vec![PHYSICAL_MONITOR::default(); n as usize];
            GetPhysicalMonitorsFromHMONITOR(hmon, &mut all).ok()?;
            Some(Monitors {
                all,
                answered: Default::default(),
                last_write: Default::default(),
            })
        }
    }

    fn description(&self, index: usize) -> String {
        self.all
            .get(index)
            .map(|m| {
                let desc = m.szPhysicalMonitorDescription;
                from_wide(&desc)
            })
            .unwrap_or_default()
    }

    fn read(&self, fallback_name: &str) -> Option<DisplaySnapshot> {
        for (i, m) in self.all.iter().enumerate() {
            let handle = m.hPhysicalMonitor;
            let (mut cur, mut max) = (0u32, 0u32);
            if unsafe {
                GetVCPFeatureAndVCPFeatureReply(handle, VCP_LUMINANCE, None, &mut cur, Some(&mut max))
            } != 0
                && max > 0
            {
                self.answered.set(Some((i, true)));
                return Some(DisplaySnapshot {
                    name: choose_name(fallback_name, &self.description(i)),
                    kind: DisplayKind::ExternalDdc,
                    available: true,
                    min: 0,
                    value: cur.min(max),
                    max,
                });
            }
        }
        for (i, m) in self.all.iter().enumerate() {
            let handle = m.hPhysicalMonitor;
            let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
            if unsafe { GetMonitorBrightness(handle, &mut min, &mut cur, &mut max) } != 0
                && max > min
            {
                self.answered.set(Some((i, false)));
                return Some(DisplaySnapshot {
                    name: choose_name(fallback_name, &self.description(i)),
                    kind: DisplayKind::ExternalDdc,
                    available: true,
                    min,
                    value: cur.clamp(min, max),
                    max,
                });
            }
        }
        None
    }

    fn write(&self, value: u32) {
        let Some((i, direct)) = self.answered.get() else {
            return;
        };
        let Some(m) = self.all.get(i) else {
            return;
        };
        if let Some(wait) = self.last_write.get().and_then(|t| WRITE_GAP.checked_sub(t.elapsed())) {
            std::thread::sleep(wait);
        }
        let handle = m.hPhysicalMonitor;
        unsafe {
            if direct {
                let _ = SetVCPFeature(handle, VCP_LUMINANCE, value);
            } else {
                let _ = SetMonitorBrightness(handle, value);
            }
        }
        self.last_write.set(Some(Instant::now()));
    }
}

impl Drop for Monitors {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyPhysicalMonitors(&self.all);
        }
    }
}

fn choose_name(qdc_name: &str, ddc_desc: &str) -> String {
    let qdc = qdc_name.trim();
    if !qdc.is_empty() {
        return qdc.to_string();
    }
    let desc = ddc_desc.trim();
    if !desc.is_empty() && !desc.eq_ignore_ascii_case("Generic PnP Monitor") {
        return desc.to_string();
    }
    "External Display".to_string()
}

fn reading_of(
    hmon: HMONITOR,
    meta: Option<&DisplayPathMeta>,
    display_num: usize,
) -> (Option<Monitors>, DisplaySnapshot) {
    let preferred = meta
        .map(|m| m.friendly_name.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    let fallback_label = if preferred.is_empty() {
        format!("Display {display_num}")
    } else {
        preferred.to_string()
    };

    let mut monitors = Monitors::of(hmon);
    for attempt in 0..TRIES {
        if attempt > 0 {
            std::thread::sleep(RETRY_AFTER);
            monitors = Monitors::of(hmon);
        }
        if let Some(snap) = monitors.as_ref().and_then(|m| m.read(preferred)) {
            let name = if snap.name == "External Display" {
                fallback_label
            } else {
                snap.name
            };
            return (
                monitors,
                DisplaySnapshot {
                    name,
                    ..snap
                },
            );
        }
    }
    (
        monitors,
        DisplaySnapshot {
            name: fallback_label,
            kind: DisplayKind::ExternalDdc,
            available: false,
            min: 0,
            value: 0,
            max: 100,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lcd_level_selects_ac_or_dc_and_clamps() {
        assert_eq!(lcd_level(80, 40, true), 80);
        assert_eq!(lcd_level(80, 40, false), 40);
        assert_eq!(lcd_level(250, 0, true), 100);
    }

    #[test]
    fn primary_first_keeps_rest_order() {
        assert_eq!(primary_first(vec![7, 3, 9], 3), [3, 7, 9]);
        assert_eq!(primary_first(vec![3, 7, 9], 3), [3, 7, 9]);
        assert_eq!(primary_first(vec![7, 9], 3), [7, 9]);
        assert_eq!(primary_first(Vec::<i32>::new(), 3), Vec::<i32>::new());
    }

    #[test]
    fn slider_and_monitor_range_roundtrip() {
        for (min, max) in [(0u32, 100u32), (10, 90), (0, 255), (5, 6)] {
            let s = |value| DisplaySnapshot {
                name: "Test".into(),
                kind: DisplayKind::ExternalDdc,
                available: true,
                min,
                value,
                max,
            };
            assert_eq!(s(min).fraction(), 0.0);
            assert_eq!(s(max).fraction(), 1.0);
            for v in min..=max {
                assert_eq!(s(0).value_at(s(v).fraction()), v);
            }
        }
    }

    #[test]
    fn out_of_range_and_empty_range() {
        assert_eq!(to_fraction(0, 150, 100), 1.0);
        assert_eq!(to_fraction(10, 3, 100), 0.0);
        assert_eq!(to_fraction(50, 50, 50), 0.0);
        assert_eq!(from_fraction(0, 100, 2.0), 100);
        assert_eq!(from_fraction(0, 100, -1.0), 0);
        assert_eq!(from_fraction(0, 100, f32::NAN), 0);
        assert_eq!(from_fraction(50, 50, 0.5), 50);
        assert_eq!(from_fraction(20, 80, 0.5), 50);
    }

    #[test]
    #[ignore = "probes real laptop and external monitors attached to this PC"]
    fn probe_displays() {
        let displays = probe_once();
        println!("Found {} display(s):", displays.len());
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
        assert!(
            displays.iter().any(|d| d.available),
            "expected at least one controllable display"
        );
    }
}
