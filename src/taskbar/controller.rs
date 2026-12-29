use crate::core::config::TaskbarConfig;
use crate::core::startup::to_wide;
use crate::taskbar::adaptive;
use crate::taskbar::dock::{self, DockVisual};
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::mem::size_of;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{GUID, HRESULT, PCSTR, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, BOOL, GENERIC_READ, GENERIC_WRITE, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM,
    WPARAM,
};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_NONE, OPEN_EXISTING,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::Pipes::{SetNamedPipeHandleState, WaitNamedPipeW, PIPE_READMODE_MESSAGE};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABM_GETSTATE, ABM_GETTASKBARPOS, ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GetClassNameW, GetWindowLongW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, SendMessageTimeoutW,
    GWL_EXSTYLE, SMTO_ABORTIFHUNG, WM_NULL, WM_SETTINGCHANGE, WS_EX_TOOLWINDOW,
};

const CLSID_ALTWALL_TAP: GUID = GUID::from_u128(0x7b8e4c1a_9f2d_4e6b_8a13_5c2e1f9b40a7);
const PIPE_NAME: &str = r"\\.\pipe\altwall_tb_tap_v18";
const LEGACY_PIPES: [&str; 17] = [
    r"\\.\pipe\altwall_tb_tap_v1",
    r"\\.\pipe\altwall_tb_tap_v2",
    r"\\.\pipe\altwall_tb_tap_v3",
    r"\\.\pipe\altwall_tb_tap_v4",
    r"\\.\pipe\altwall_tb_tap_v5",
    r"\\.\pipe\altwall_tb_tap_v6",
    r"\\.\pipe\altwall_tb_tap_v7",
    r"\\.\pipe\altwall_tb_tap_v8",
    r"\\.\pipe\altwall_tb_tap_v9",
    r"\\.\pipe\altwall_tb_tap_v10",
    r"\\.\pipe\altwall_tb_tap_v11",
    r"\\.\pipe\altwall_tb_tap_v12",
    r"\\.\pipe\altwall_tb_tap_v13",
    r"\\.\pipe\altwall_tb_tap_v14",
    r"\\.\pipe\altwall_tb_tap_v15",
    r"\\.\pipe\altwall_tb_tap_v16",
    r"\\.\pipe\altwall_tb_tap_v17",
];
const DWMWA_CLOAKED: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(14);

const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_DISABLED: u32 = 0;
const ACCENT_ENABLE_TRANSPARENTGRADIENT: u32 = 2;

#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32, // AABBGGRR
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut c_void,
    cb_data: usize,
}

type FnSetWindowCompositionAttribute =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> BOOL;

type FnInitializeXamlDiagnosticsEx = unsafe extern "system" fn(
    PCWSTR,
    u32,
    PCWSTR,
    PCWSTR,
    GUID,
    PCWSTR,
) -> HRESULT;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LiveTaskbarState {
    pub edge: String,     // "bottom" | "top" | "left" | "right"
    pub align: String,    // "center" | "left"
    pub auto_hide: bool,
    pub system_light: bool,
    pub widgets_active: bool,
    pub tap_ready: bool,
}

#[derive(Clone)]
struct LiveControllerState {
    cfg: TaskbarConfig,
    tap_dll_path: PathBuf,
    last_explorer_pid: u32,
    last_tap_cmd: [u8; 8],
    last_tap_extra: (u8, u16), // (dock_fps, dock_autohide_delay_ms)
    tap_applied_once: bool,
    tap_was_live: bool,
    tap_miss_streak: u8,
    last_tap_ping_at: Option<Instant>,
    last_wca: Option<(u32, u32, u32)>,
    last_wca_at: Option<Instant>,
    last_attach_try: Option<Instant>,
    reapply_until: Option<Instant>,
    auto_eval_tick: u32,
}

static CONTROLLER: OnceLock<Mutex<LiveControllerState>> = OnceLock::new();
static WORKER_TICK_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static WORKER_STARTED: AtomicBool = AtomicBool::new(false);
static WORKER_ALIVE: AtomicBool = AtomicBool::new(true);

fn tick_lock() -> &'static Mutex<()> {
    WORKER_TICK_LOCK.get_or_init(|| Mutex::new(()))
}

fn resolve_tap_dll_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("altwall_tap.dll");
            if p.exists() {
                return p;
            }
        }
    }
    PathBuf::from("altwall_tap.dll")
}

fn ctrl() -> &'static Mutex<LiveControllerState> {
    CONTROLLER.get_or_init(|| {
        Mutex::new(LiveControllerState {
            cfg: TaskbarConfig::default(),
            tap_dll_path: resolve_tap_dll_path(),
            last_explorer_pid: 0,
            last_tap_cmd: [0u8; 8],
            last_tap_extra: (0, 500),
            tap_applied_once: false,
            tap_was_live: false,
            tap_miss_streak: 0,
            last_tap_ping_at: None,
            last_wca: None,
            last_wca_at: None,
            last_attach_try: None,
            reapply_until: None,
            auto_eval_tick: 0,
        })
    })
}

/// Informs the adaptive Auto Text Color engine about the active ALTWALL wallpaper preview image
/// (exact cropped JPEG or static image) and whether it is a live video. Pass `None` when ALTWALL
/// wallpaper is stopped so Auto Text Color smoothly falls back to Windows' native desktop wallpaper.
pub fn set_active_wallpaper_source(preview_path: Option<PathBuf>, is_video: bool) {
    adaptive::set_active_wallpaper_source(preview_path, is_video);
}

/// Detects the live Windows 10 / Windows 11 taskbar placement, icon alignment, and auto-hide state.
pub fn detect_live_taskbar() -> LiveTaskbarState {
    let mut edge = "bottom".to_string();
    let auto_hide;

    unsafe {
        let mut abd = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };
        if SHAppBarMessage(ABM_GETTASKBARPOS, &mut abd) != 0 {
            edge = match abd.uEdge {
                0 => "left",
                1 => "top",
                2 => "right",
                _ => "bottom",
            }
            .to_string();
        }
        let state = SHAppBarMessage(ABM_GETSTATE, &mut abd);
        auto_hide = (state & (ABS_AUTOHIDE as usize)) != 0;
    }

    let taskbar_al = read_hkcu_dword(
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "TaskbarAl",
    )
    .unwrap_or(1);
    let align = if taskbar_al == 0 { "left" } else { "center" }.to_string();

    let system_light = read_hkcu_dword(
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "SystemUsesLightTheme",
    )
    .unwrap_or(0)
        != 0;

    let widgets_active = read_hkcu_dword(
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "TaskbarDa",
    )
    .unwrap_or(0)
        != 0;

    LiveTaskbarState {
        edge,
        align,
        auto_hide,
        system_light,
        widgets_active,
        tap_ready: resolve_tap_dll_path().exists(),
    }
}

/// Applies real Clear / Blur / Acrylic / Optical Glass / Opaque + Opacity
/// + Text Color (Auto / White / Black) + Dock Style + Hide Border + Maximized Style/Opacity.
/// NOTE: Never mutates Windows Auto-Hide (`ABM_SETSTATE`) so desktop icons & window layouts are never scrambled!
/// NOTE: Only records/modifies `SystemUsesLightTheme` when user explicitly forces White or Black text!
pub fn apply_taskbar(cfg: &mut TaskbarConfig) {
    // Enforce consistent Dock Style constraints: ONLY Clear cannot be used with Dock Style
    // (Normal, Blur, Acrylic, Glass, and Opaque are ALL supported in Dock Style!)
    if cfg.dock_style {
        if !matches!(cfg.style.as_str(), "normal" | "blur" | "acrylic" | "glass" | "solid") {
            cfg.style = "glass".to_string();
            if cfg.opacity == 0 {
                cfg.opacity = 36;
            }
        }
        if !matches!(
            cfg.maximized_style.as_str(),
            "normal" | "blur" | "acrylic" | "glass" | "solid"
        ) {
            cfg.maximized_style = "acrylic".to_string();
            if cfg.maximized_opacity == 0 {
                cfg.maximized_opacity = 50;
            }
        }
    }

    // Apply Taskbar Text & Tray Icon Color asynchronously so WM_SETTINGCHANGE never stalls the UI,
    // and lock a 1.4s TAP re-apply window so Explorer's theme repaint doesn't overwrite our backdrop.
    let changed_theme = apply_taskbar_text_color_async(cfg);

    if let Ok(mut st) = ctrl().lock() {
        st.cfg = cfg.clone();
        st.tap_applied_once = false;
        st.last_wca = None;
        st.auto_eval_tick = 0;
        if changed_theme {
            st.reapply_until = Some(Instant::now() + Duration::from_millis(650));
        }
    }

    // Apply asynchronously on the dedicated taskbar worker thread so the UI thread NEVER blocks!
    ensure_worker();
}

/// Restores the Windows taskbar to its original default appearance & text theme.
pub fn restore_taskbar(cfg: &TaskbarConfig) {
    let _guard = tick_lock().lock();
    adaptive::reset_state();
    dock::hide_dock();
    if let Ok(mut st) = ctrl().lock() {
        st.cfg.enabled = false;
        st.cfg.style = "normal".to_string();
        st.tap_applied_once = true;
        st.last_tap_cmd = [2, 0, 0, 0, 0, 0, 0, 0];
        st.reapply_until = None;
    }
    let _ = send_tap_cmd([2, 0, 0, 0, 0, 0, 0, 0]);
    apply_wca_to_all_taskbars(ACCENT_DISABLED, 0, 0);
    if let Some(orig_light) = cfg.orig_system_light {
        set_system_light_theme(orig_light);
    }
    broadcast_immersive_color_change();
}

/// Cleanly stops the taskbar worker thread, restores native Windows taskbar, and detaches TAP (Quit/Uninstall).
pub fn shutdown_taskbar(cfg: &TaskbarConfig) {
    WORKER_ALIVE.store(false, Ordering::SeqCst);
    let _guard = tick_lock().lock();
    adaptive::reset_state();
    dock::shutdown_dock();
    if let Ok(mut st) = ctrl().lock() {
        st.cfg.enabled = false;
        st.cfg.style = "normal".to_string();
        st.tap_applied_once = true;
        st.last_tap_cmd = [2, 0, 0, 0, 0, 0, 0, 0];
        st.reapply_until = None;
    }
    let _ = send_tap_cmd([2, 0, 0, 0, 0, 0, 0, 0]);
    let _ = send_tap_cmd([9, 0, 0, 0, 0, 0, 0, 0]);
    apply_wca_to_all_taskbars(ACCENT_DISABLED, 0, 0);
    if let Some(orig_light) = cfg.orig_system_light {
        set_system_light_theme(orig_light);
    }
    broadcast_immersive_color_change();
}

/// Sends a detach command to any loaded altwall_tap.dll in explorer.exe (used by uninstaller/installer).
pub fn detach_tap_if_loaded() {
    for legacy in LEGACY_PIPES {
        let _ = send_tap_raw_to(legacy, &[2, 0, 0, 0, 0, 0, 0, 0]);
        let _ = send_tap_raw_to(legacy, &[9, 0, 0, 0, 0, 0, 0, 0]);
    }
    let _ = send_tap_cmd([2, 0, 0, 0, 0, 0, 0, 0]);
    let _ = send_tap_cmd([9, 0, 0, 0, 0, 0, 0, 0]);
    unsafe {
        dock::restore_taskbar_to_edge_now();
    }
    apply_wca_to_all_taskbars(ACCENT_DISABLED, 0, 0);
    broadcast_immersive_color_change();
}

fn ensure_worker() {
    WORKER_ALIVE.store(true, Ordering::SeqCst);
    if WORKER_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    thread::Builder::new()
        .name("altwall-taskbar".to_string())
        .spawn(|| {
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            while WORKER_ALIVE.load(Ordering::Relaxed) {
                let fast_auto = tick_apply_once();
                let sleep_ms = if fast_auto { 250 } else { 500 };
                thread::sleep(Duration::from_millis(sleep_ms));
            }
            WORKER_STARTED.store(false, Ordering::SeqCst);
        })
        .ok();
}

fn tick_apply_once() -> bool {
    let _guard = tick_lock().lock();
    if !WORKER_ALIVE.load(Ordering::Relaxed) {
        return false;
    }
    let (cfg, dll_path, prev_pid, prev_cmd, prev_extra, applied_once, last_try, mut force_reapply) = {
        let Ok(mut st) = ctrl().lock() else {
            return false;
        };
        let force = st
            .reapply_until
            .map(|until| {
                if Instant::now() < until {
                    true
                } else {
                    st.reapply_until = None;
                    false
                }
            })
            .unwrap_or(false);
        st.auto_eval_tick = st.auto_eval_tick.wrapping_add(1);
        (
            st.cfg.clone(),
            st.tap_dll_path.clone(),
            st.last_explorer_pid,
            st.last_tap_cmd,
            st.last_tap_extra,
            st.tap_applied_once,
            st.last_attach_try,
            force,
        )
    };

    if !cfg.enabled {
        dock::hide_dock();
        if !applied_once || prev_cmd[0] != 2 {
            let had_custom_fill = (prev_cmd[7] & 1) != 0 || (prev_cmd[7] & 2) != 0;
            let _ = send_tap_cmd([2, 0, 0, 0, 0, 0, 0, 0]);
            apply_wca_to_all_taskbars(ACCENT_DISABLED, 0, 0);
            if had_custom_fill {
                thread::spawn(broadcast_immersive_color_change);
            }
            if let Ok(mut st) = ctrl().lock() {
                st.last_tap_cmd = [2, 0, 0, 0, 0, 0, 0, 0];
                st.tap_applied_once = true;
            }
        }
        return false;
    }

    // Maximized override only kicks in when the "Saat Maximized" switch is explicitly ON.
    // Otherwise, the taskbar always keeps its base Style & Opacity (e.g. Clear stays Clear).
    let use_max = cfg.maximized_enabled && has_maximized_window();
    let (eff_style, eff_opacity) = if use_max {
        (cfg.maximized_style.as_str(), cfg.maximized_opacity)
    } else {
        (cfg.style.as_str(), cfg.opacity)
    };

    // Adaptive Auto Text Color ONLY applies to custom/transparent taskbar styles
    // (`clear`, `blur`, `acrylic`, `glass`, `solid`/Opaque).
    // When `eff_style == "normal"`, the taskbar uses Windows' own native themed background, so
    // `auto` restores & follows the user's real Windows Light/Dark theme instead!
    let is_auto = cfg.text_color == "auto";
    let auto_active = is_auto && eff_style != "normal";
    let mut auto_light_bg: Option<bool> = None;

    if auto_active {
        let cur_sys = read_hkcu_dword(
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "SystemUsesLightTheme",
        )
        .unwrap_or(0);
        if let Some(outcome) = adaptive::evaluate_tick(cfg.dock_style, cfg.dock_autohide, cur_sys) {
            auto_light_bg = Some(outcome.is_light_bg);
            if let Some(target_sys) = outcome.apply_system_light {
                write_hkcu_dword(
                    r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
                    "SystemUsesLightTheme",
                    target_sys,
                );
                thread::spawn(broadcast_immersive_color_change);
                if let Ok(mut st) = ctrl().lock() {
                    st.reapply_until = Some(Instant::now() + Duration::from_millis(350));
                }
                force_reapply = true;
            }
        }
    } else if is_auto && eff_style == "normal" {
        // Normal style in Auto mode: keep/restore Windows' genuine system theme!
        adaptive::reset_state();
        if let Some(orig) = cfg.orig_system_light {
            let cur_sys = read_hkcu_dword(
                r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
                "SystemUsesLightTheme",
            );
            if cur_sys != Some(orig) {
                write_hkcu_dword(
                    r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
                    "SystemUsesLightTheme",
                    orig,
                );
                thread::spawn(broadcast_immersive_color_change);
                if let Ok(mut st) = ctrl().lock() {
                    st.reapply_until = Some(Instant::now() + Duration::from_millis(350));
                }
                force_reapply = true;
            }
        }
    }

    // Full-width Normal mode (only when Dock Style is OFF)
    if eff_style == "normal" && !cfg.dock_style {
        dock::hide_dock();
        if !applied_once || prev_cmd[0] != 2 || force_reapply {
            let had_custom_fill = (prev_cmd[7] & 1) != 0 || (prev_cmd[7] & 2) != 0;
            let _ = send_tap_cmd([2, 0, 0, 0, 0, 0, 0, 0]);
            apply_wca_to_all_taskbars(ACCENT_DISABLED, 0, 0);
            if had_custom_fill {
                thread::spawn(broadcast_immersive_color_change);
            }
            if let Ok(mut st) = ctrl().lock() {
                st.last_tap_cmd = [2, 0, 0, 0, 0, 0, 0, 0];
                st.tap_applied_once = true;
            }
        }
        return auto_active;
    }

    // Ensure Windows 11 XAML TAP is attached to the live explorer.exe PID (ping at most every 2s
    // when healthy so idle Explorer named-pipe IPC stays near 0.0% CPU!)
    let cur_pid = get_explorer_pid();
    let mut tap_live = false;
    if cur_pid != 0 && dll_path.exists() {
        let (was_live, ping_due) = ctrl()
            .lock()
            .map(|st| {
                let due = cur_pid != prev_pid
                    || !st.tap_was_live
                    || !applied_once
                    || force_reapply
                    || st
                        .last_tap_ping_at
                        .map(|t| t.elapsed() >= Duration::from_secs(2))
                        .unwrap_or(true);
                (st.tap_was_live, due)
            })
            .unwrap_or((false, true));

        let pipe_ok = if ping_due {
            let ok = send_tap_cmd([3, 0, 0, 0, 0, 0, 0, 0])
                .map(|r| r[0] == 1 && r[1] > 0 && r[3] > 0)
                .unwrap_or(false);
            if let Ok(mut st) = ctrl().lock() {
                st.last_tap_ping_at = Some(Instant::now());
            }
            ok
        } else {
            was_live
        };

        if pipe_ok {
            tap_live = true;
            if let Ok(mut st) = ctrl().lock() {
                st.tap_was_live = true;
                st.tap_miss_streak = 0;
            }
        } else {
            // Absorb up to 2 transient pipe timeouts without flipping `tap_owns_lift` to false
            // (so dock.rs never fights TAP's Auto-Hide subclass during brief Explorer spikes!)
            let keep_assumed = if let Ok(mut st) = ctrl().lock() {
                if cur_pid != prev_pid {
                    st.tap_was_live = false;
                    st.tap_miss_streak = 99;
                    false
                } else {
                    st.tap_miss_streak = st.tap_miss_streak.saturating_add(1);
                    st.tap_was_live && st.tap_miss_streak < 3
                }
            } else {
                false
            };
            tap_live = keep_assumed;
        }
        let can_try = last_try
            .map(|t| t.elapsed() >= Duration::from_secs(5))
            .unwrap_or(true);
        if (cur_pid != prev_pid || !pipe_ok) && can_try && is_explorer_tray_responsive() {
            if let Ok(mut st) = ctrl().lock() {
                st.last_attach_try = Some(Instant::now());
            }
            attach_xaml_tap(cur_pid, &dll_path);
            let now_ok = send_tap_cmd([3, 0, 0, 0, 0, 0, 0, 0])
                .map(|r| r[0] == 1 && r[1] > 0 && r[3] > 0)
                .unwrap_or(false);
            tap_live = now_ok;
            if let Ok(mut st) = ctrl().lock() {
                st.last_explorer_pid = cur_pid;
                st.tap_applied_once = false;
                st.tap_was_live = now_ok;
                st.tap_miss_streak = if now_ok { 0 } else { 3 };
                st.last_tap_ping_at = Some(Instant::now());
            }
        }
    }

    // Neutral surface tone adapts cleanly to taskbar text color (light frost for black text, dark frost for white text)
    let is_light_surface = match cfg.text_color.as_str() {
        "black" => true,
        "white" => false,
        _ => auto_light_bg.unwrap_or_else(|| {
            read_hkcu_dword(
                r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
                "SystemUsesLightTheme",
            )
            .unwrap_or(0)
                != 0
        }),
    };

    // Render BOTH Dock Style (Normal/Blur/Acrylic/Glass/Opaque) AND Full-Bar Blur/Acrylic/Glass/Opaque
    // via our unified layered GPU-blur engine strictly behind Shell_TrayWnd!
    // This eliminates Windows 11's milky-white Acrylic luminosity wash completely so Glass is TRUE
    // crystal-clear Optical Glass and Opacity (0-100%) responds smoothly across every style!
    let use_layered_surface = cfg.dock_style || matches!(eff_style, "blur" | "acrylic" | "glass" | "solid");
    if use_layered_surface {
        let surf_style = if cfg.dock_style && eff_style == "clear" {
            "glass"
        } else {
            eff_style
        };
        let surf_op = if surf_style == "glass" && eff_opacity == 0 {
            36
        } else {
            eff_opacity
        };
        // Bit 2 (4): Dock Mode (Zero-blink subclass lift + 144Hz hover magnification)
        // Bit 3 (8): Smooth Slide-Down Auto-Hide
        let mut dock_flags: u8 = 0;
        if cfg.dock_style {
            dock_flags |= 4;
            if cfg.dock_autohide {
                dock_flags |= 8;
            }
        }
        let tap_cmd = [1, 1, 1, 0, 0, 0, 0, dock_flags];
        let tap_extra = (
            cfg.dock_fps.min(240) as u8,
            cfg.dock_autohide_delay_ms.clamp(100, 5000),
        );
        if !applied_once || tap_cmd != prev_cmd || tap_extra != prev_extra || force_reapply {
            let orig_light_enc = match cfg.orig_system_light {
                Some(0) => 1u8,
                Some(_) => 2u8,
                None => 0u8,
            };
            if send_tap_cmd_with_owner(tap_cmd, orig_light_enc, tap_extra.0, tap_extra.1).is_some() {
                tap_live = true;
                if let Ok(mut st) = ctrl().lock() {
                    st.last_tap_cmd = tap_cmd;
                    st.last_tap_extra = tap_extra;
                    st.tap_applied_once = true;
                }
            }
        }
        dock::update_dock(DockVisual {
            active: true,
            full_bar: !cfg.dock_style,
            style: surf_style.to_string(),
            glass_texture: match cfg.glass_texture.as_str() {
                "natural" | "soft" => cfg.glass_texture.clone(),
                _ => "realistic".to_string(),
            },
            opacity: surf_op,
            is_light_surface,
            hide_border: cfg.hide_border,
            dock_autohide: cfg.dock_style && cfg.dock_autohide,
            dock_shape: match cfg.dock_shape.as_str() {
                "rounded" | "square" => cfg.dock_shape.clone(),
                _ => "round".to_string(),
            },
            dock_fps: cfg.dock_fps,
            tap_owns_lift: cfg.dock_style && tap_live,
        });
        // Keep primary Shell_TrayWnd 100% transparent without hammering DWM every tick
        apply_wca_if_needed(
            ACCENT_ENABLE_TRANSPARENTGRADIENT,
            2,
            0x0000_0000,
            force_reapply || cur_pid != prev_pid,
        );
        return auto_active;
    }

    // Full-bar Clear mode (0% pure crystal transparent taskbar, zero backdrop window needed)
    dock::hide_dock();
    let hide_stroke: u8 = if cfg.hide_border { 1 } else { 0 };
    let (tap_cmd, wca_state, wca_flags, wca_abgr) = match eff_style {
        "clear" => (
            [1, 1, hide_stroke, 0, 0, 0, 0, 0],
            ACCENT_ENABLE_TRANSPARENTGRADIENT,
            2,
            0x0000_0000,
        ),
        _ => ([2, 0, 0, 0, 0, 0, 0, 0], ACCENT_DISABLED, 0, 0),
    };

    // Push XAML update (including owner PID + orig_system_light for End-Task auto-recovery!)
    let tap_extra = (
        cfg.dock_fps.min(240) as u8,
        cfg.dock_autohide_delay_ms.clamp(100, 5000),
    );
    if !applied_once || tap_cmd != prev_cmd || tap_extra != prev_extra || force_reapply {
        let orig_light_enc = match cfg.orig_system_light {
            Some(0) => 1u8,
            Some(_) => 2u8,
            None => 0u8,
        };
        if send_tap_cmd_with_owner(tap_cmd, orig_light_enc, tap_extra.0, tap_extra.1).is_some() {
            if let Ok(mut st) = ctrl().lock() {
                st.last_tap_cmd = tap_cmd;
                st.last_tap_extra = tap_extra;
                st.tap_applied_once = true;
            }
        }
    }

    // Keep DWM SetWindowCompositionAttribute locked on Shell_TrayWnd + secondary monitor taskbars
    apply_wca_if_needed(
        wca_state,
        wca_flags,
        wca_abgr,
        force_reapply || cur_pid != prev_pid,
    );
    auto_active
}

fn apply_wca_if_needed(accent_state: u32, accent_flags: u32, gradient_color: u32, force: bool) {
    let target = (accent_state, accent_flags, gradient_color);
    let do_apply = if let Ok(mut st) = ctrl().lock() {
        let stale = st
            .last_wca_at
            .map(|t| t.elapsed() >= Duration::from_secs(4))
            .unwrap_or(true);
        if force || st.last_wca != Some(target) || stale {
            st.last_wca = Some(target);
            st.last_wca_at = Some(Instant::now());
            true
        } else {
            false
        }
    } else {
        true
    };
    if do_apply {
        apply_wca_to_all_taskbars(accent_state, accent_flags, gradient_color);
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn stage_tap_dll_in_temp(src: &PathBuf) -> PathBuf {
    let temp_dir = std::env::temp_dir();
    let hash = std::fs::read(src).map(|b| fnv1a_64(&b)).unwrap_or(0);
    let staged = temp_dir.join(format!("altwall_tap_{hash:016x}.dll"));

    // Best-effort cleanup of older unlocked staged TAP copies in %TEMP%
    if let Ok(entries) = std::fs::read_dir(&temp_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p != staged {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with("altwall_tap_") && name.ends_with(".dll") {
                        let _ = std::fs::remove_file(&p);
                    }
                }
            }
        }
    }

    if staged.exists() {
        return staged;
    }
    if std::fs::copy(src, &staged).is_ok() {
        return staged;
    }
    let pid = unsafe { GetCurrentProcessId() };
    let alt = temp_dir.join(format!("altwall_tap_{hash:016x}_{pid}.dll"));
    if std::fs::copy(src, &alt).is_ok() {
        return alt;
    }
    src.clone()
}

fn attach_xaml_tap(explorer_pid: u32, dll_path: &PathBuf) {
    // Stage DLL into %TEMP% before injecting into explorer.exe so <install_dir>\altwall_tap.dll
    // is NEVER locked during upgrades or clean uninstallation!
    let load_path = stage_tap_dll_in_temp(dll_path);
    unsafe {
        let mod_name = to_wide("Windows.UI.Xaml.dll");
        let Ok(hmod) = LoadLibraryExW(PCWSTR(mod_name.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
        else {
            return;
        };
        let Some(proc_addr) = GetProcAddress(hmod, PCSTR(b"InitializeXamlDiagnosticsEx\0".as_ptr()))
        else {
            return;
        };
        let init_fn: FnInitializeXamlDiagnosticsEx = std::mem::transmute(proc_addr);
        let dll_w = to_wide(&load_path.to_string_lossy());

        for i in 1..=8 {
            let ep = to_wide(&format!("VisualDiagConnection{i}"));
            let hr = init_fn(
                PCWSTR(ep.as_ptr()),
                explorer_pid,
                PCWSTR::null(),
                PCWSTR(dll_w.as_ptr()),
                CLSID_ALTWALL_TAP,
                PCWSTR::null(),
            );
            if hr.is_ok() {
                // Give explorer's XAML UI thread a brief moment to replay visual tree nodes
                thread::sleep(Duration::from_millis(250));
                if let Some(rep) = send_tap_cmd([3, 0, 0, 0, 0, 0, 0, 0]) {
                    if rep[1] > 0 {
                        return;
                    }
                }
            }
        }
    }
}

fn send_tap_cmd(cmd: [u8; 8]) -> Option<[u8; 4]> {
    send_tap_raw(&cmd)
}

fn send_tap_cmd_with_owner(
    cmd: [u8; 8],
    orig_light_enc: u8,
    dock_fps: u8,
    dock_autohide_delay_ms: u16,
) -> Option<[u8; 4]> {
    let pid = unsafe { GetCurrentProcessId() }.to_le_bytes();
    let delay = dock_autohide_delay_ms.clamp(100, 5000).to_le_bytes();
    let mut pkt = [0u8; 16];
    pkt[0..8].copy_from_slice(&cmd);
    pkt[8..12].copy_from_slice(&pid);
    pkt[12] = orig_light_enc;
    pkt[13] = dock_fps;
    pkt[14..16].copy_from_slice(&delay);
    send_tap_raw(&pkt)
}

fn send_tap_raw(pkt: &[u8]) -> Option<[u8; 4]> {
    send_tap_raw_to(PIPE_NAME, pkt)
}

fn send_tap_raw_to(pipe_name: &str, pkt: &[u8]) -> Option<[u8; 4]> {
    unsafe {
        let pipe_w = to_wide(pipe_name);
        // Bounded 250ms wait prevents infinite cross-process deadlock if Explorer is temporarily busy!
        if !WaitNamedPipeW(PCWSTR(pipe_w.as_ptr()), 250).as_bool() {
            return None;
        }
        let Ok(hpipe) = CreateFileW(
            PCWSTR(pipe_w.as_ptr()),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        ) else {
            return None;
        };
        if hpipe == INVALID_HANDLE_VALUE || hpipe == HANDLE::default() {
            return None;
        }
        let mode = PIPE_READMODE_MESSAGE;
        let _ = SetNamedPipeHandleState(hpipe, Some(&mode), None, None);

        let mut written = 0u32;
        let ok_w = WriteFile(hpipe, Some(pkt), Some(&mut written), None).is_ok();
        let mut rep = [0u8; 4];
        let mut read = 0u32;
        let ok_r = ok_w && ReadFile(hpipe, Some(&mut rep), Some(&mut read), None).is_ok() && read >= 4;
        let _ = CloseHandle(hpipe);
        if ok_r {
            Some(rep)
        } else {
            None
        }
    }
}

fn is_explorer_tray_responsive() -> bool {
    unsafe {
        let cls = to_wide("Shell_TrayWnd");
        let Ok(hwnd) = FindWindowW(PCWSTR(cls.as_ptr()), PCWSTR::null()) else {
            return false;
        };
        if hwnd.0.is_null() || !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let mut res = 0usize;
        SendMessageTimeoutW(
            hwnd,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            150,
            Some(&mut res),
        )
        .0 != 0
    }
}

fn get_explorer_pid() -> u32 {
    unsafe {
        let cls = to_wide("Shell_TrayWnd");
        let Ok(hwnd) = FindWindowW(PCWSTR(cls.as_ptr()), PCWSTR::null()) else {
            return 0;
        };
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        pid
    }
}

fn apply_wca_to_all_taskbars(accent_state: u32, accent_flags: u32, gradient_color: u32) {
    unsafe {
        let u32_mod = to_wide("user32.dll");
        let Ok(hmod) = LoadLibraryExW(PCWSTR(u32_mod.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
        else {
            return;
        };
        let Some(proc_addr) =
            GetProcAddress(hmod, PCSTR(b"SetWindowCompositionAttribute\0".as_ptr()))
        else {
            return;
        };
        let set_wca: FnSetWindowCompositionAttribute = std::mem::transmute(proc_addr);

        let mut policy = AccentPolicy {
            accent_state,
            accent_flags,
            gradient_color,
            animation_id: 0,
        };
        let mut data = WindowCompositionAttribData {
            attrib: WCA_ACCENT_POLICY,
            pv_data: &mut policy as *mut AccentPolicy as *mut c_void,
            cb_data: size_of::<AccentPolicy>(),
        };

        // Primary taskbar
        let primary_cls = to_wide("Shell_TrayWnd");
        if let Ok(hwnd) = FindWindowW(PCWSTR(primary_cls.as_ptr()), PCWSTR::null()) {
            let _ = set_wca(hwnd, &mut data);
        }

        // Secondary monitor taskbars
        let sec_cls = to_wide("Shell_SecondaryTrayWnd");
        let mut cur = HWND::default();
        while let Ok(next) = FindWindowExW(HWND::default(), cur, PCWSTR(sec_cls.as_ptr()), PCWSTR::null()) {
            if next.0.is_null() {
                break;
            }
            let _ = set_wca(next, &mut data);
            cur = next;
        }
    }
}

fn has_maximized_window() -> bool {
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || !IsZoomed(hwnd).as_bool() {
            return BOOL(1);
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex & WS_EX_TOOLWINDOW.0) != 0 {
            return BOOL(1);
        }
        // Skip UWP cloaked background windows
        let mut cloaked: u32 = 0;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return BOOL(1);
        }
        let mut cls = [0u16; 96];
        let len = GetClassNameW(hwnd, &mut cls) as usize;
        let name = String::from_utf16_lossy(&cls[..len]);
        if matches!(
            name.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "altwallDesktopHost"
        ) {
            return BOOL(1);
        }
        let found = &mut *(lparam.0 as *mut bool);
        *found = true;
        BOOL(0)
    }

    let mut found = false;
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut found as *mut bool as isize));
    }
    found
}

fn apply_taskbar_text_color_async(cfg: &mut TaskbarConfig) -> bool {
    if !cfg.enabled {
        adaptive::reset_state();
        let Some(orig) = cfg.orig_system_light.take() else {
            return false;
        };
        let cur = read_hkcu_dword(
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "SystemUsesLightTheme",
        );
        if cur == Some(orig) {
            return false;
        }
        write_hkcu_dword(
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "SystemUsesLightTheme",
            orig,
        );
        thread::spawn(broadcast_immersive_color_change);
        return true;
    }

    let uses_auto_override = cfg.text_color == "auto"
        && (cfg.style != "normal" || (cfg.maximized_enabled && cfg.maximized_style != "normal"));
    let uses_manual_override = cfg.text_color == "white" || cfg.text_color == "black";

    // Normal style with Auto text color follows Windows' native theme (no auto override needed!)
    if !uses_auto_override && !uses_manual_override {
        adaptive::reset_state();
        let Some(orig) = cfg.orig_system_light.take() else {
            return false;
        };
        let cur = read_hkcu_dword(
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "SystemUsesLightTheme",
        );
        if cur == Some(orig) {
            return false;
        }
        write_hkcu_dword(
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "SystemUsesLightTheme",
            orig,
        );
        thread::spawn(broadcast_immersive_color_change);
        return true;
    }

    // Record the user's real Windows SystemUsesLightTheme before ALTWALL manages it
    if cfg.orig_system_light.is_none() {
        cfg.orig_system_light = Some(
            read_hkcu_dword(
                r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
                "SystemUsesLightTheme",
            )
            .unwrap_or(0),
        );
    }

    let forced = match cfg.text_color.as_str() {
        "white" => {
            adaptive::reset_state();
            Some(0u32) // SystemUsesLightTheme = 0 -> crisp WHITE taskbar text & tray icons
        }
        "black" => {
            adaptive::reset_state();
            Some(1u32) // SystemUsesLightTheme = 1 -> crisp BLACK taskbar text & tray icons
        }
        _ => {
            // Adaptive Auto mode: evaluate wallpaper / covering app immediately on the worker thread!
            adaptive::request_immediate_eval();
            None
        }
    };

    let Some(val) = forced else {
        return false;
    };
    let cur = read_hkcu_dword(
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "SystemUsesLightTheme",
    );
    if cur == Some(val) {
        return false;
    }
    write_hkcu_dword(
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "SystemUsesLightTheme",
        val,
    );
    thread::spawn(broadcast_immersive_color_change);
    true
}

/// Sends targeted `WM_SETTINGCHANGE("ImmersiveColorSet")` ONLY to `Shell_TrayWnd` and
/// `Shell_SecondaryTrayWnd` (~75ms) — NEVER `HWND_BROADCAST`!
/// This avoids notifying Desktop Explorer (`Progman`) or normal maximized applications,
/// completely eliminating maximized app resize stutter and desktop icon shifting!
fn broadcast_immersive_color_change() {
    unsafe {
        let param = to_wide("ImmersiveColorSet");
        let primary_cls = to_wide("Shell_TrayWnd");
        if let Ok(hwnd) = FindWindowW(PCWSTR(primary_cls.as_ptr()), PCWSTR::null()) {
            if !hwnd.0.is_null() {
                let _ = SendMessageTimeoutW(
                    hwnd,
                    WM_SETTINGCHANGE,
                    WPARAM(0),
                    LPARAM(param.as_ptr() as isize),
                    SMTO_ABORTIFHUNG,
                    350,
                    None,
                );
            }
        }
        let sec_cls = to_wide("Shell_SecondaryTrayWnd");
        let mut cur = HWND::default();
        while let Ok(next) = FindWindowExW(HWND::default(), cur, PCWSTR(sec_cls.as_ptr()), PCWSTR::null()) {
            if next.0.is_null() {
                break;
            }
            let _ = SendMessageTimeoutW(
                next,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(param.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                350,
                None,
            );
            cur = next;
        }
    }
}

fn set_system_light_theme(val: u32) {
    let cur = read_hkcu_dword(
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "SystemUsesLightTheme",
    );
    if cur == Some(val) {
        return;
    }
    write_hkcu_dword(
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "SystemUsesLightTheme",
        val,
    );
    broadcast_immersive_color_change();
}

fn write_hkcu_dword(subkey: &str, value_name: &str, value: u32) {
    unsafe {
        let mut hkey = HKEY::default();
        let sub = to_wide(subkey);
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
        .is_ok()
        {
            let val = to_wide(value_name);
            let bytes = value.to_le_bytes();
            let _ = RegSetValueExW(hkey, PCWSTR(val.as_ptr()), 0, REG_DWORD, Some(&bytes));
            let _ = RegCloseKey(hkey);
        }
    }
}

fn read_hkcu_dword(subkey: &str, value_name: &str) -> Option<u32> {
    unsafe {
        let mut hkey = HKEY::default();
        let sub = to_wide(subkey);
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let val = to_wide(value_name);
        let mut data = 0u32;
        let mut size = size_of::<u32>() as u32;
        let res = RegQueryValueExW(
            hkey,
            PCWSTR(val.as_ptr()),
            None,
            None,
            Some(&mut data as *mut u32 as *mut u8),
            Some(&mut size),
        );
        let _ = RegCloseKey(hkey);
        if res.is_ok() {
            Some(data)
        } else {
            None
        }
    }
}
