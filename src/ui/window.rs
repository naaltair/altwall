use crate::core::paths::AppPaths;
use crate::core::startup::{get_current_windows_wallpaper, is_windows_11_backdrop_supported};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tao::dpi::LogicalSize;
use tao::event_loop::EventLoopWindowTarget;
use tao::platform::windows::WindowExtWindows;
use tao::window::{Icon as WindowIcon, Window, WindowBuilder};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWINDOWATTRIBUTE,
};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::Controls::MARGINS;
use wry::{WebContext, WebView, WebViewBuilder};

const INDEX_HTML: &str = include_str!("../../assets/ui/index.html");
const APP_ICON_RGBA: &[u8] = include_bytes!("../../assets/icons/tray_32.rgba");

const DWMWA_USE_IMMERSIVE_DARK_MODE: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(20);
const DWMWA_SYSTEMBACKDROP_TYPE: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(38);
const DWMSBT_NONE: u32 = 1;
const DWMSBT_TRANSIENTWINDOW: u32 = 3; // Windows 11 Acrylic Glass!

pub struct ActiveUi {
    pub window: Window,
    pub webview: WebView,
    _web_context: WebContext,
}

impl ActiveUi {
    pub fn create<T: 'static>(
        target: &EventLoopWindowTarget<T>,
        paths: &AppPaths,
        theme: &str,
        ui_scale: u16,
        media_map: Arc<Mutex<HashMap<String, PathBuf>>>,
        on_ipc: impl Fn(String) + 'static,
    ) -> Result<Self, String> {
        let win_icon = WindowIcon::from_rgba(APP_ICON_RGBA.to_vec(), 32, 32).ok();

        let init_bg = match theme {
            "glass" => (0, 0, 0, 0),
            "light" => (245, 245, 247, 255),
            "dark" => (17, 17, 17, 255),
            _ => {
                if is_windows_system_light() {
                    (245, 245, 247, 255)
                } else {
                    (17, 17, 17, 255)
                }
            }
        };

        // IMPORTANT: Keep tao's WindowBuilder transparent=false so tao does NOT invoke legacy Win7
        // DwmEnableBlurBehindWindow (which breaks Win11 DWMWA_SYSTEMBACKDROP_TYPE on the client area!).
        // Pair background_color=(0,0,0,0) + WebView2 transparent=true + DwmExtendFrameIntoClientArea(-1)
        // + DWMSBT_TRANSIENTWINDOW for true crystal-clear see-through Acrylic Glass!
        let window = WindowBuilder::new()
            .with_title("ALTWALL")
            .with_inner_size(LogicalSize::new(1120.0, 720.0))
            .with_min_inner_size(LogicalSize::new(780.0, 520.0))
            .with_transparent(false)
            .with_background_color(init_bg)
            .with_window_icon(win_icon)
            .with_visible(false)
            .build(target)
            .map_err(|e| format!("Window build failed: {e}"))?;

        apply_window_theme(HWND(window.hwnd() as *mut _), theme);

        paths.ensure_dirs();
        let mut web_context = WebContext::new(Some(paths.webview2_cache_dir.clone()));
        let thumb_dir = paths.thumb_cache_dir.clone();
        let backups_dir = paths.backups_dir.clone();
        let backup_wall = paths.original_wallpaper_backup.clone();

        let webview = WebViewBuilder::with_web_context(&mut web_context)
            .with_transparent(true)
            .with_background_color((0, 0, 0, 0))
            .with_custom_protocol("altwall".into(), move |_id, request| {
                handle_protocol_request(request, &thumb_dir, &backups_dir, &backup_wall, &media_map)
            })
            .with_ipc_handler(move |req| {
                on_ipc(req.body().to_string());
            })
            .with_url("http://altwall.localhost/")
            .build(&window)
            .map_err(|e| format!("WebView2 build failed: {e}"))?;

        let _ = webview.zoom((ui_scale.clamp(75, 150) as f64) / 100.0);
        window.set_visible(true);
        window.set_focus();

        Ok(Self {
            window,
            webview,
            _web_context: web_context,
        })
    }

    pub fn apply_theme(&self, theme: &str) {
        let bg = match theme {
            "glass" => (0, 0, 0, 0),
            "light" => (245, 245, 247, 255),
            "dark" => (17, 17, 17, 255),
            _ => {
                if is_windows_system_light() {
                    (245, 245, 247, 255)
                } else {
                    (17, 17, 17, 255)
                }
            }
        };
        self.window.set_background_color(Some(bg));
        if theme == "glass" {
            let _ = self.webview.set_background_color((0, 0, 0, 0));
        }
        apply_window_theme(HWND(self.window.hwnd() as *mut _), theme);
        unsafe {
            let _ = InvalidateRect(HWND(self.window.hwnd() as *mut _), None, true);
        }
    }

    pub fn apply_scale(&self, ui_scale: u16) {
        let _ = self
            .webview
            .zoom((ui_scale.clamp(75, 150) as f64) / 100.0);
    }

    pub fn eval_js(&self, js: &str) {
        let _ = self.webview.evaluate_script(js);
    }
}

/// Applies real Windows 11 DWM Acrylic Glass backdrop (when theme == "glass")
/// or clean Light/Dark titlebar styling (with safe fallback on Windows 10).
pub fn apply_window_theme(hwnd: HWND, theme: &str) {
    let win11 = is_windows_11_backdrop_supported();
    let is_light = match theme {
        "light" => true,
        "dark" | "glass" => false,
        _ => is_windows_system_light(),
    };

    unsafe {
        let dark_val: u32 = if is_light { 0 } else { 1 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );

        if theme == "glass" && win11 {
            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
            let backdrop: u32 = DWMSBT_TRANSIENTWINDOW;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &backdrop as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );
        } else {
            if win11 {
                let backdrop: u32 = DWMSBT_NONE;
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_SYSTEMBACKDROP_TYPE,
                    &backdrop as *const u32 as *const _,
                    std::mem::size_of::<u32>() as u32,
                );
            }
            let margins = MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 0,
                cyBottomHeight: 0,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        }
    }
}

fn is_windows_system_light() -> bool {
    use crate::core::startup::to_wide;
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    };
    unsafe {
        let mut hkey = HKEY::default();
        let sub = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return false;
        }
        let val = to_wide("AppsUseLightTheme");
        let mut data = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        let res = RegQueryValueExW(
            hkey,
            PCWSTR(val.as_ptr()),
            None,
            None,
            Some(&mut data as *mut u32 as *mut u8),
            Some(&mut size),
        );
        let _ = RegCloseKey(hkey);
        res.is_ok() && data == 1
    }
}

fn handle_protocol_request(
    request: http::Request<Vec<u8>>,
    thumb_dir: &PathBuf,
    backups_dir: &PathBuf,
    backup_wall: &PathBuf,
    media_map: &Arc<Mutex<HashMap<String, PathBuf>>>,
) -> http::Response<std::borrow::Cow<'static, [u8]>> {
    let path = request.uri().path();

    if path == "/" || path == "/index.html" {
        return http::Response::builder()
            .status(200)
            .header("Content-Type", "text/html; charset=utf-8")
            .header("Cache-Control", "no-store")
            .body(std::borrow::Cow::Borrowed(INDEX_HTML.as_bytes()))
            .unwrap();
    }

    if path == "/win-wallpaper" {
        let candidate = get_current_windows_wallpaper()
            .filter(|p| !p.to_string_lossy().to_lowercase().contains("instant_frame"))
            .or_else(|| {
                let rec = backups_dir.join("original_wallpaper_path.txt");
                std::fs::read_to_string(&rec)
                    .ok()
                    .map(|s| PathBuf::from(s.trim()))
                    .filter(|p| p.exists())
            })
            .or_else(|| {
                if backup_wall.exists() {
                    Some(backup_wall.clone())
                } else {
                    None
                }
            })
            .or_else(|| {
                let def = PathBuf::from(r"C:\Windows\Web\Wallpaper\Windows\img0.jpg");
                if def.exists() { Some(def) } else { None }
            });
        if let Some(wp) = candidate {
            if let Ok(bytes) = std::fs::read(&wp) {
                return http::Response::builder()
                    .status(200)
                    .header("Content-Type", mime_for_path(&wp))
                    .header("Cache-Control", "no-cache")
                    .body(std::borrow::Cow::Owned(bytes))
                    .unwrap();
            }
        }
        return not_found();
    }

    if let Some(fname) = path.strip_prefix("/thumb/") {
        if !fname.contains("..") && !fname.contains('/') && !fname.contains('\\') {
            let full = thumb_dir.join(fname);
            if let Ok(bytes) = std::fs::read(&full) {
                return http::Response::builder()
                    .status(200)
                    .header("Content-Type", "image/jpeg")
                    .header("Cache-Control", "no-cache")
                    .body(std::borrow::Cow::Owned(bytes))
                    .unwrap();
            }
        }
        return not_found();
    }

    if let Some(id) = path.strip_prefix("/media/") {
        let file_path = media_map
            .lock()
            .ok()
            .and_then(|m| m.get(id).cloned());
        if let Some(fp) = file_path {
            return serve_file_with_range(&fp, request.headers().get("range"));
        }
        return not_found();
    }

    not_found()
}

fn serve_file_with_range(
    path: &PathBuf,
    range_hdr: Option<&http::HeaderValue>,
) -> http::Response<std::borrow::Cow<'static, [u8]>> {
    let Ok(mut file) = File::open(path) else {
        return not_found();
    };
    let Ok(meta) = file.metadata() else {
        return not_found();
    };
    let total = meta.len();
    if total == 0 {
        return not_found();
    }
    let mime = mime_for_path(path);
    // Hard-cap every streamed media chunk to 2 MB so the WebView2 UI thread NEVER freezes or spikes RAM
    // even when previewing 200-500 MB 4K/8K videos!
    const MAX_CHUNK: u64 = 2 * 1024 * 1024;
    let is_video = mime.starts_with("video/");

    if let Some(val) = range_hdr.and_then(|v| v.to_str().ok()) {
        if let Some(spec) = val.strip_prefix("bytes=") {
            let parts: Vec<&str> = spec.split('-').collect();
            let start = parts.first().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            let max_end = (start + MAX_CHUNK - 1).min(total.saturating_sub(1));
            let requested_end = parts
                .get(1)
                .and_then(|s| if s.is_empty() { None } else { s.parse::<u64>().ok() })
                .unwrap_or(max_end);
            let end = requested_end.min(max_end);
            if start <= end && start < total {
                let len = (end - start + 1) as usize;
                let mut buf = vec![0u8; len];
                if file.seek(SeekFrom::Start(start)).is_ok() && file.read_exact(&mut buf).is_ok() {
                    return http::Response::builder()
                        .status(206)
                        .header("Content-Type", mime)
                        .header("Accept-Ranges", "bytes")
                        .header("Content-Range", format!("bytes {start}-{end}/{total}"))
                        .header("Content-Length", len.to_string())
                        .body(std::borrow::Cow::Owned(buf))
                        .unwrap();
                }
            }
        }
    }

    // Even when a video request omits Range:, serve only the first 2 MB as 206 Partial Content so Chromium
    // streams subsequent chunks via Range instead of blocking the UI thread reading hundreds of MB!
    if is_video && total > MAX_CHUNK {
        let end = MAX_CHUNK - 1;
        let mut buf = vec![0u8; MAX_CHUNK as usize];
        if file.read_exact(&mut buf).is_ok() {
            return http::Response::builder()
                .status(206)
                .header("Content-Type", mime)
                .header("Accept-Ranges", "bytes")
                .header("Content-Range", format!("bytes 0-{end}/{total}"))
                .header("Content-Length", buf.len().to_string())
                .body(std::borrow::Cow::Owned(buf))
                .unwrap();
        }
    }

    let capped = total.min(16 * 1024 * 1024) as usize;
    let mut buf = vec![0u8; capped];
    if file.read_exact(&mut buf).is_err() {
        buf.clear();
        let _ = file.seek(SeekFrom::Start(0));
        let _ = file.take(16 * 1024 * 1024).read_to_end(&mut buf);
    }
    http::Response::builder()
        .status(200)
        .header("Content-Type", mime)
        .header("Accept-Ranges", "bytes")
        .header("Content-Length", buf.len().to_string())
        .body(std::borrow::Cow::Owned(buf))
        .unwrap()
}

fn mime_for_path(path: &PathBuf) -> &'static str {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .as_deref()
    {
        Some("mp4") | Some("m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        Some("mov") => "video/quicktime",
        Some("wmv") => "video/x-ms-wmv",
        Some("gif") => "image/gif",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("bmp") => "image/bmp",
        _ => "image/jpeg",
    }
}

fn not_found() -> http::Response<std::borrow::Cow<'static, [u8]>> {
    http::Response::builder()
        .status(404)
        .body(std::borrow::Cow::Borrowed(b"Not Found" as &[u8]))
        .unwrap()
}
