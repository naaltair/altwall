<div align="center">

<img src="docs/logo.png" alt="ALTWALL" width="112" />

# ALTWALL

Native Windows live wallpaper and taskbar customization engine built in Rust.

[![Release](https://img.shields.io/github/v/release/naaltair/altwall?style=flat-square&color=1ED760&labelColor=0d1117)](https://github.com/naaltair/altwall/releases/latest)
[![Platform](https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D6?style=flat-square&labelColor=0d1117)](#download)
[![Rust](https://img.shields.io/badge/Rust-Native-orange?style=flat-square&logo=rust&labelColor=0d1117)](#build-from-source)
[![License](https://img.shields.io/github/license/naaltair/altwall?style=flat-square&labelColor=0d1117)](LICENSE)

[**Download**](#download) · [**Showcase**](#showcase) · [**Features**](#features) · [**Interface**](#interface) · [**Requirements**](#system-requirements) · [**Build**](#build-from-source)

</div>

---

## Showcase

**Transparent Taskbar (Clear)**
![ALTWALL Transparent Clear Taskbar](docs/screenshots/live-taskbar-clear.png)

**Full-Width Optical Glass Taskbar**
![ALTWALL Full-Width Glass Taskbar](docs/screenshots/live-taskbar-glass.png)

**Floating Glass Dock**
![ALTWALL Floating Glass Dock](docs/screenshots/live-dock-glass.png)

---

## Features

### Live Wallpaper
- Hardware-accelerated video playback (`MP4`, `MKV`, `MOV`, `WebM`, `WMV`, `AVI`) via Media Foundation (`MFPlay`) with seamless looping, plus animated `GIF` and static image support.
- Plays at native resolution up to 8K 60fps by default, with optional downward scaling and caching.
- Preset aspect ratio and free manual cropping with live playback preview, speed (`0.25×–2.0×`), and audio controls.
- Master Wallpaper ON/OFF toggle, pause/resume, auto-pause on fullscreen apps, and auto-pause on battery.

### Taskbar & Floating Dock
- Native Windows 10 & 11 engine powered by Win32, DWM, and XAML Diagnostics (`altwall_tap.dll`) — no external taskbar tools required.
- Six taskbar styles: **Normal**, **Clear**, **Blur**, **Acrylic**, **Glass** (**Realistic**, **Natural**, and **Soft** textures), and **Opaque**, plus optional per-state styling on maximized windows.
- Adaptive **Auto / White / Black** taskbar text color that tracks desktop wallpaper and active window brightness.
- **Floating Dock** mode with selectable corner shapes (**Round**, **Rounded**, **Square**), smooth hover icon magnification (30–144 Hz / VSync), configurable slide-down auto-hide, and an integrated right-dock drawer for **Show Desktop**, **Task Manager**, and **Taskbar Settings**.
- Automatic restoration of the native Windows taskbar and wallpaper on exit, uninstall, or forced termination.

### Lightweight & Native
- Single native Rust binary with ~25–60 MB background RAM in the system tray (WebView2 is destroyed when the settings window closes).
- Deferred cold-boot startup to keep Windows login smooth and responsive.
- **System**, **Light**, **Dark**, and **Glass** app themes, `75%–150%` UI scaling, and 14 built-in languages.

---

## Interface

**Wallpaper Library**
![ALTWALL Wallpaper Library](docs/screenshots/wallpaper-library.png)

**Wallpaper Editor & Cropper**
![ALTWALL Wallpaper Settings](docs/screenshots/wallpaper-setting.png)

**Taskbar & Dock Settings**
![ALTWALL Taskbar and Dock](docs/screenshots/taskbar-dock.png)

**Application Settings**
![ALTWALL Settings](docs/screenshots/settings-page.png)

---

## Download

Get the latest Windows x64 binaries from [**GitHub Releases**](https://github.com/naaltair/altwall/releases/latest):

- **[`altwall-v2.0-setup.exe`](https://github.com/naaltair/altwall/releases/latest)** — Guided Windows installer (no UAC required, custom install path, Desktop/Start Menu shortcuts, and clean uninstaller).
- **[`altwall-v2.0-windows-x64.zip`](https://github.com/naaltair/altwall/releases/latest)** — Portable archive; extract anywhere and run `altwall.exe`.

---

## System Requirements

- **Minimum**: Windows 10 64-bit (1903+), x64 dual-core CPU (1.8 GHz), 4 GB RAM, DirectX 11 GPU (DXVA2 decode), Microsoft Edge WebView2 Runtime, 50 MB free disk space.
- **Recommended**: Windows 11 64-bit (22H2–26H2+), quad-core CPU (2.4 GHz+), 8 GB+ RAM, DirectX 12 GPU (hardware 4K/8K H.264/HEVC decode), 500 MB+ SSD free space.

---

## Build from Source

Requires Windows 10/11 x64, [Rust](https://rustup.rs/) (`x86_64-pc-windows-msvc`), Visual Studio C++ Build Tools, and WebView2 Runtime.

```powershell
git clone https://github.com/naaltair/altwall.git
cd altwall
.\scripts\build-installer.ps1
```

Outputs `dist\altwall-v2.0-setup.exe`.

---

## License

Released under the [MIT License](LICENSE) · © 2026 **ALTWALL v2.0** by [naaltair](https://github.com/naaltair).
