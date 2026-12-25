<div align="center">

<br/>

<img src="docs/logo.png" alt="altwall app icon" width="144" />

# altwall

### Native Windows Live Wallpaper & Liquid Glass Taskbar Engine

<br/>

[![Latest release](https://img.shields.io/github/v/release/naaltair/altwall?style=for-the-badge&color=1ED760&labelColor=0d1117)](https://github.com/naaltair/altwall/releases/latest)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20x64-0078D6?style=for-the-badge&labelColor=0d1117)](#download)
[![Rust](https://img.shields.io/badge/Built%20with-Rust-orange?style=for-the-badge&logo=rust&labelColor=0d1117)](#build-from-source)
[![License](https://img.shields.io/github/license/naaltair/altwall?style=for-the-badge&labelColor=0d1117)](LICENSE)
[![Downloads](https://img.shields.io/github/downloads/naaltair/altwall/total?style=for-the-badge&labelColor=0d1117)](https://github.com/naaltair/altwall/releases)

<br/>

[**Download**](#download) · [**Screenshots**](#screenshots) · [**Features**](#features) · [**System Requirements**](#system-requirements) · [**Build from Source**](#build-from-source)

<br/>

</div>

> [!IMPORTANT]
> **Windows Only** — `altwall` is built exclusively for **Windows 10 (64-bit)** and **Windows 11 (21H2–26H2+, 64-bit)** using native Win32, DirectX/Media Foundation, DWM, and Windows 11 XAML Diagnostics APIs. No Electron, no background browser process, and no external taskbar tools required.

---

<div align="center">

<img src="docs/screenshots/live-dock-glass.png" alt="altwall Live 4K Wallpaper with OriginOS 7 Realistic Liquid Glass Floating Dock" width="100%" />

<sub><i>Live 4K desktop playback paired with altwall's Floating Dock in OriginOS 7 <b>Realistic</b> Liquid Glass — including Widgets, Utility Dock (Task Manager &amp; Taskbar Settings), centered Apps Dock with 120 fps macOS hover magnification, and System Tray.</i></sub>

</div>

---

<div align="center">

<h1><a id="features"></a>Features</h1>

<table>
  <tr>
    <td width="50%" valign="top">

#### Live Wallpaper Engine
- **Native Rust + Media Foundation (`MFPlay`)** — hardware zero-copy DXVA2 video decoding with seamless pre-EOF looping (zero black flash between loops).
- **Native Quality up to 8K 60fps** — plays videos at original resolution by default, with optional dynamic downscaling (`8K → 144p`, showing only lower tiers) cached cleanly in `cache\media\`.
- **Video, GIF & Image Support** — plays MP4, MKV, MOV, WebM, WMV, AVI, animated GIFs (via native WIC/GDI), PNG, JPG, WebP, and BMP.
- **Two-Mode Visual Cropper** — switch between preset **Ratio** (`This screen`, `16:9`, `16:10`, `21:9`, `32:9`, `4:3`, `9:16`, `Original`) and 8-handle free **Manual** photo-style crop with live playback preview.
- **Playback & Power Controls** — adjustable speed (`0.25×–2.0×`), volume/mute, manual Pause/Resume, **Auto-pause on Fullscreen** (games, YouTube fullscreen, F11 apps), and **Auto-pause on battery**.
- **Fast Boot & Instant Frame** — starts cleanly at login with instant cached frame display to eliminate startup black flash, and auto-stops gracefully if you change Windows' static wallpaper.

    </td>
    <td width="50%" valign="top">

#### Taskbar & Floating Dock Engine
- **Built-In Native Win10 & Win11 Engine** — powered by `altwall_tap.dll` (official XAML Diagnostics `IVisualTreeService`) + DWM layered surfaces. Zero third-party tools needed.
- **OriginOS 7 Liquid Glass Textures** — choose between **Realistic** (crystal-clear optical glass with curved specular rim), **Natural** (balanced satin frost), and **Soft** (velvety cloud-diffused matte frost).
- **6 Taskbar Styles + Maximized Override** — **Normal**, **Clear**, **Blur**, **Acrylic**, **Glass**, and **Opaque**, with independent style/opacity when windows are maximized and **Auto / White / Black** icon text color.
- **Floating Dock Mode** — transforms the taskbar into lifted floating cards with **120 fps macOS-style hover icon magnification**, smooth slide-down **Auto-hide Dock**, automatic **Search bar lift alignment**, and click-through empty space.
- **Utility Dock Card** — quick-access floating card for **Task Manager** and **Taskbar Settings** positioned beside Widgets (or on the left when Widgets are off).
- **Crash-Safe & Clean Exit** — automatically restores native taskbar position, hit-test region, backdrop, and wallpaper on Quit, Uninstall, or even Task Manager End-Task.

    </td>
  </tr>
  <tr>
    <td colspan="2" valign="top">

#### Adaptive UI & Ultra-Low Footprint
- **~23–35 MB Background RAM** — when closed to the system tray, WebView2 is completely destroyed and working-set memory is trimmed while 4K hardware playback keeps running smoothly.
- **Themes & Scaling** — **System**, **Light**, **Dark**, and **Glass** (native Windows 11 translucent backdrop with OriginOS 7 `Realistic` / `Natural` / `Soft` textures), plus **75%–150% UI Scale** (`Ctrl + +/-/0`) and a collapsible/resizable sidebar.
- **14 Languages Built In** — English, Bahasa Indonesia, 中文, 日本語, 한국어, Русский, العربية *(full RTL flip)*, हिन्दी, ไทย, ꦧꦱꦗꦮ *(Aksara Jawa)*, Deutsch, Italiano, Español, and Français.

    </td>
  </tr>
</table>

</div>

---

<div align="center">

<h1><a id="screenshots"></a>Screenshots</h1>

</div>

### 1. Wallpaper Library & Active Preview
<p align="center">
  <img src="docs/screenshots/wallpaper-library.png" alt="altwall Wallpaper Library" width="92%" />
</p>
The main <b>Wallpaper</b> workspace features a large YouTube-style <b>Active</b> preview card (with hover-to-play video preview, quick <b>Settings</b>, <b>Pause</b>, and <b>Stop</b> buttons) above a searchable, filterable <b>Collection</b> grid supporting All, Video, GIF, and Image media.

---

### 2. Wallpaper Settings, Cropper & Auto-Pause
<p align="center">
  <img src="docs/screenshots/wallpaper-setting.png" alt="altwall Wallpaper Settings and Cropper" width="92%" />
</p>
Fine-tune any wallpaper with live video playback scrubbing, preset aspect <b>Ratio</b> or free 8-handle <b>Manual</b> cropping, smart downward-only resolution scaling (keeping native 4K/8K intact by default), playback speed, volume, and instant <b>Auto-pause on Fullscreen</b> / <b>Auto-pause on battery</b> switches.

---

### 3. Taskbar & Floating Dock Customizer
<p align="center">
  <img src="docs/screenshots/taskbar-dock.png" alt="altwall Taskbar and Floating Dock Customizer" width="92%" />
</p>
Configure your live Windows taskbar with real-time desktop-synced preview (automatically detects taskbar edge, alignment, and Widgets state). Switch between <b>Normal</b>, <b>Clear</b>, <b>Blur</b>, <b>Acrylic</b>, <b>Glass</b> (with OriginOS 7 <b>Realistic</b>, <b>Natural</b>, and <b>Soft</b> textures), and <b>Opaque</b>, toggle <b>Dock Style</b>, smooth slide-down <b>Auto-hide Dock</b>, <b>Hide edge border</b>, and optional <b>On Maximized</b> styles.

---

### 4. Settings & OriginOS 7 Glass Theme
<p align="center">
  <img src="docs/screenshots/settings-page.png" alt="altwall Settings with OriginOS 7 Realistic Glass Theme" width="92%" />
</p>
Personalize `altwall` itself across <b>14 languages</b>, <b>System / Light / Dark / Glass</b> themes (shown here in native Windows 11 translucent <b>Glass · Realistic</b> mode), <b>75%–150% UI Scale</b>, <b>Fast Boot at login</b>, <b>Instant Frame</b>, wallpaper folder &amp; cache management, and quick links.

---

<div align="center">

<h1><a id="system-requirements"></a>System Requirements</h1>

<table>
  <thead>
    <tr>
      <th align="left">Component</th>
      <th align="left">Minimum</th>
      <th align="left">Recommended</th>
    </tr>
  </thead>
  <tbody>
    <tr>
      <td><b>Operating System</b></td>
      <td>Windows 10 64-bit (version 1903 / build 18362 or newer)</td>
      <td>Windows 11 64-bit (22H2 – 26H2+) for native XAML TAP &amp; Glass backdrop</td>
    </tr>
    <tr>
      <td><b>Architecture</b></td>
      <td>x86_64 (64-bit)</td>
      <td>x86_64 (64-bit)</td>
    </tr>
    <tr>
      <td><b>Processor (CPU)</b></td>
      <td>Dual-core 1.8 GHz (Intel Core i3 / AMD Ryzen 3 or equivalent)</td>
      <td>Quad-core 2.4 GHz+ (Intel Core i5 / AMD Ryzen 5 or newer)</td>
    </tr>
    <tr>
      <td><b>Memory (RAM)</b></td>
      <td>4 GB system RAM <i>(~25–40 MB used in tray)</i></td>
      <td>8 GB+ system RAM <i>(ideal for 4K / 8K live wallpapers)</i></td>
    </tr>
    <tr>
      <td><b>Graphics (GPU)</b></td>
      <td>DirectX 11 GPU with DXVA2 hardware video decode (1080p)</td>
      <td>DirectX 12 GPU with hardware H.264 / HEVC decode (4K / 8K 60fps)</td>
    </tr>
    <tr>
      <td><b>Runtime</b></td>
      <td>Microsoft Edge WebView2 Runtime <i>(preinstalled on Win11 &amp; updated Win10)</i></td>
      <td>Microsoft Edge WebView2 Runtime (latest)</td>
    </tr>
    <tr>
      <td><b>Storage</b></td>
      <td>50 MB free space (app + thumbnail cache)</td>
      <td>500 MB+ SSD free space (for wallpaper collection &amp; optional downscaled media cache)</td>
    </tr>
  </tbody>
</table>

</div>

---

<div align="center">

<h1><a id="download"></a>Download (Windows Only)</h1>

Grab the latest ready-to-run Windows release from the [**GitHub Releases**](https://github.com/naaltair/altwall/releases/latest) page:

<table>
  <thead>
    <tr>
      <th align="left">Package</th>
      <th align="left">File</th>
      <th align="left">Best For</th>
    </tr>
  </thead>
  <tbody>
    <tr>
      <td><b>Windows Installer</b></td>
      <td><a href="https://github.com/naaltair/altwall/releases/latest"><code>altwall-v1.0-setup.exe</code></a></td>
      <td>Guided zero-UAC install with customizable folders, Desktop &amp; Start Menu shortcuts (OneDrive-aware), Installed Apps registration, and dedicated clean <code>uninstall.exe</code>.</td>
    </tr>
    <tr>
      <td><b>Portable ZIP</b></td>
      <td><a href="https://github.com/naaltair/altwall/releases/latest"><code>altwall-v1.0-windows-x64.zip</code></a></td>
      <td>Extract anywhere and run <code>altwall.exe</code> directly — self-contained portable folder with zero installation required.</td>
    </tr>
  </tbody>
</table>

</div>

### Installation Layout

```text
<Install Location>\ (default: D:\APP\altwall or %LOCALAPPDATA%\altwall)
├── altwall.exe                 # Main native Rust application
├── altwall_tap.dll             # Native Win11 XAML taskbar TAP (Dock, Glass & magnification)
├── uninstall.exe               # Dedicated native uninstaller (never deletes user media)
├── wallpapers\                 # Default portable wallpaper folder
├── config\
│   └── settings.json           # App preferences, crop states & taskbar settings
├── cache\
│   ├── media\                  # Optional downscaled media cache
│   ├── media_meta.json         # Fast startup media metadata cache
│   ├── thumbnails\             # Cached cropped preview thumbnails
│   └── webview2\               # Isolated WebView2 runtime cache
└── backups\
    └── original_wallpaper.jpg  # Backup of your original Windows static wallpaper
```

---

<div align="center">

<h1><a id="build-from-source"></a>Build from Source</h1>

</div>

### Prerequisites
- Windows 10 (1903+) or Windows 11 (21H2–26H2+) 64-bit
- [Rust toolchain](https://rustup.rs/) (`x86_64-pc-windows-msvc`) + Visual Studio C++ Build Tools
- Microsoft Edge WebView2 Runtime

### Build Standalone Installer (`dist\altwall-v1.0-setup.exe`)
```powershell
git clone https://github.com/naaltair/altwall.git
cd altwall
.\scripts\build-installer.ps1
```

### Build Release Binaries Only
```powershell
cargo build --release --manifest-path tap\Cargo.toml
cargo build --release --bin altwall --bin uninstall
```

---

<div align="center">

<h1>License</h1>

Released under the [MIT License](LICENSE).

<br/>

<sub>© 2026 <b>altwall v1.0</b> · Crafted by <a href="https://github.com/naaltair"><b>naaltair</b></a></sub>

</div>
