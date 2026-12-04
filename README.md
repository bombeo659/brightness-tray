# Brightness Tray

A lightweight, pure-Win32 Windows system tray utility written in Rust to control screen brightness for both laptop internal panels and external monitors.

## Features

- **Laptop + External Monitor support** (no administrator privileges required):
  - Laptop internal display via `\\.\LCD` IOCTL with automatic `ROOT\WMI` (`WmiMonitorBrightness` / `WmiSetBrightness`) fallback.
  - External monitors via DDC/CI (VCP `0x10` direct luminance with high-level fallback, parallel probing, 150 ms write rate-limit, and friendly model names from `QueryDisplayConfig`).
- **Tray icon mouse-wheel control**: Scroll directly over the tray icon to adjust brightness in 5% steps (snapping non-multiples to the nearest multiple of 5) with live tooltip updates (`Screen Brightness: XX%`).
- **Compact Fluent flyout**: Left-click the tray icon to open a compact slider popup matching the Windows taskbar theme and accent color (tooltip stays hidden while the flyout is open).
- **Multi-monitor linking**: Toggle **Link all** in the flyout or **Link all displays** in the tray context menu to adjust all displays together.
- **Start with Windows**: Toggle autostart (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`) directly from the right-click tray menu.
- **Single-instance & Per-Monitor DPI v2 aware**: Standalone executable (~355 KB release build) with embedded icon generated from `src/brightness.svg`.

## Prerequisites (Windows 10 / 11)

1. **Visual Studio C++ Build Tools** (Desktop development with C++ / Windows SDK):
   ```powershell
   winget install Microsoft.VisualStudio.2022.BuildTools --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
   ```
2. **Rust toolchain** (`rustup`):
   ```powershell
   winget install Rustlang.Rustup
   ```

## Build & Test

Run all unit tests:

```powershell
cargo test
```

Probe connected displays on your machine (laptop panel + external monitors):

```powershell
cargo test probe_displays -- --ignored --nocapture
```

Build the optimized release binary (`target\release\brightness-tray.exe`):

```powershell
cargo build --release
```

## Usage

Run `target\release\brightness-tray.exe`:

- **Hover + Scroll wheel** on the tray icon: adjust brightness in 5% increments and view `Screen Brightness: XX%` in the tooltip.
- **Left-click** the tray icon: open/close the compact brightness slider popup (`Esc` or click outside to close, `Left`/`Right` or mouse wheel to adjust).
- **Right-click** the tray icon: toggle **Link all displays**, **Refresh displays**, **Start with Windows**, or **Quit**.
- **CLI probe**:
  ```powershell
  .\target\release\brightness-tray.exe --probe
  ```
