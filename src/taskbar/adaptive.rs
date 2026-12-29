//! Adaptive Auto Taskbar Text Color Engine
//!
//! Computes the optimal taskbar text / icon polarity (`false` = dark background -> WHITE text,
//! `true` = light background -> BLACK text) with Schmitt-trigger hysteresis, debounce, and
//! zero feedback loops from ALTWALL's own Glass / Acrylic Dock cards:
//!
//! - **Non-Auto-Hide mode** (`!dock_style || !dock_autohide`):
//!   Always adapts to the **wallpaper** along the taskbar edge (live unobstructed video strips
//!   around the Floating Dock when available, otherwise WIC edge-band analysis of the active
//!   cropped wallpaper or Windows' native desktop wallpaper / desktop solid color).
//! - **Auto-Hide mode** (`dock_style && dock_autohide`):
//!   - **On Desktop** (no visible app window covering the Dock edge): follows the non-hide
//!     wallpaper rule.
//!   - **Inside an App** (a visible app window covers the Dock edge): adapts to that app's
//!     unobstructed pixel brightness (sampling directly over the Dock zone while hidden, or
//!     strictly outside the Dock card while risen so our own Glass card never causes feedback!).

use crate::core::startup::to_wide;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, GENERIC_READ, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW,
    GetSysColor, MonitorFromWindow, ReleaseDC, SelectObject, SetStretchBltMode, StretchBlt,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, COLORONCOLOR, COLOR_DESKTOP, DIB_RGB_COLORS, HGDIOBJ,
    MONITORINFO, MONITOR_DEFAULTTOPRIMARY, SRCCOPY,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect,
    IsIconic, IsWindowVisible, IsZoomed, SystemParametersInfoW, GWL_EXSTYLE, GWL_STYLE,
    SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WS_CAPTION, WS_EX_TOOLWINDOW,
    WS_MAXIMIZEBOX, WS_THICKFRAME,
};

const DWMWA_EXTENDED_FRAME_BOUNDS: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(9);
const DWMWA_CLOAKED: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(14);
const DOCK_LIFT_DIP: f32 = 12.0;
const DOCK_EXPAND_V_DIP: f32 = 4.0;

/// Initial perceived luminance split (BT.709, 0..255): >= 132 -> light bg (black text).
pub const LUM_INITIAL_THRESHOLD: f32 = 132.0;
/// Hysteresis upper threshold: dark -> light (white -> black text) only when lum >= 146.
pub const LUM_TO_LIGHT_THRESHOLD: f32 = 146.0;
/// Hysteresis lower threshold: light -> dark (black -> white text) only when lum <= 118.
pub const LUM_TO_DARK_THRESHOLD: f32 = 118.0;

#[derive(Clone, Default)]
struct ActiveWallpaperSource {
    preview_path: Option<PathBuf>,
    is_video: bool,
    generation: u64,
}

#[derive(Clone, Default)]
struct WallpaperLumCache {
    path: PathBuf,
    mtime: Option<SystemTime>,
    edge: u32,
    lum: f32,
}

#[derive(Default)]
struct AdaptiveTracker {
    source: ActiveWallpaperSource,
    wp_cache: Option<WallpaperLumCache>,
    last_decision: Option<bool>,
    pending_decision: Option<bool>,
    pending_streak: u8,
    last_broadcast_at: Option<Instant>,
    last_seen_gen: u64,
    last_seen_mode: Option<(bool, bool)>, // (dock_style, dock_autohide)
    last_seen_app_hwnd: isize,
    last_hidden_app_sample: Option<(isize, f32)>,
    last_fg_hwnd: isize,
    last_fg_rect: RECT,
    last_fg_zoomed: bool,
    last_transition_at: Option<Instant>,
    last_screen_sample_at: Option<Instant>,
    last_dock_risen: bool,
    force_immediate: bool,
}

static TRACKER: OnceLock<Mutex<AdaptiveTracker>> = OnceLock::new();

fn tracker() -> &'static Mutex<AdaptiveTracker> {
    TRACKER.get_or_init(|| Mutex::new(AdaptiveTracker::default()))
}

/// Registers the active ALTWALL wallpaper preview image (exact cropped JPEG or static image)
/// and whether it is a live video. Passing `None` falls back to Windows' native desktop wallpaper.
pub fn set_active_wallpaper_source(preview_path: Option<PathBuf>, is_video: bool) {
    if let Ok(mut st) = tracker().lock() {
        st.source.preview_path = preview_path;
        st.source.is_video = is_video;
        st.source.generation = st.source.generation.wrapping_add(1);
        st.wp_cache = None;
        st.force_immediate = true;
    }
}

/// Requests an immediate evaluation on the next taskbar worker tick (e.g. when switching to Auto
/// or toggling Dock / Auto-hide).
pub fn request_immediate_eval() {
    if let Ok(mut st) = tracker().lock() {
        st.force_immediate = true;
        st.pending_decision = None;
        st.pending_streak = 0;
    }
}

/// Clears cached auto-decision state when Auto Text Color is turned off or taskbar is restored.
pub fn reset_state() {
    if let Ok(mut st) = tracker().lock() {
        st.last_decision = None;
        st.pending_decision = None;
        st.pending_streak = 0;
        st.last_seen_mode = None;
        st.last_seen_app_hwnd = 0;
        st.last_hidden_app_sample = None;
        st.last_fg_hwnd = 0;
        st.last_fg_rect = RECT::default();
        st.last_fg_zoomed = false;
        st.last_transition_at = None;
        st.last_screen_sample_at = None;
        st.last_dock_risen = false;
        st.force_immediate = true;
    }
}

/// Returns true if an immediate re-evaluation was requested (e.g. wallpaper or mode change).
pub fn is_immediate_pending() -> bool {
    tracker().lock().map(|st| st.force_immediate).unwrap_or(false)
}

/// Returns the last committed auto background polarity (`true` = light bg -> black text,
/// `false` = dark bg -> white text) if available.
pub fn last_resolved_light_bg() -> Option<bool> {
    tracker().lock().ok().and_then(|st| st.last_decision)
}

/// BT.709 perceptual luminance in `[0.0, 255.0]`.
#[inline]
pub fn rgb_luminance(r: u8, g: u8, b: u8) -> f32 {
    0.2126 * (r as f32) + 0.7152 * (g as f32) + 0.0722 * (b as f32)
}

/// Schmitt-trigger hysteresis decision (`true` = light background -> BLACK text,
/// `false` = dark background -> WHITE text).
#[inline]
pub fn decide_light_bg(lum: f32, prev_light_bg: Option<bool>) -> bool {
    match prev_light_bg {
        None => lum >= LUM_INITIAL_THRESHOLD,
        Some(false) => lum >= LUM_TO_LIGHT_THRESHOLD,
        Some(true) => lum > LUM_TO_DARK_THRESHOLD,
    }
}

/// Outcome of an adaptive evaluation tick.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AdaptiveTickOutcome {
    /// Current surface polarity for Glass/Utility Dock cards (`true` = light / black text).
    pub is_light_bg: bool,
    /// `Some(0 | 1)` when `SystemUsesLightTheme` should be updated & broadcast right now.
    pub apply_system_light: Option<u32>,
}

/// Evaluates adaptive taskbar text polarity for the current mode and live screen/wallpaper state.
///
/// - When `dock_style && dock_autohide`:
///   - On Desktop -> adapts to wallpaper luminance (same as non-hide).
///   - Inside an app covering the Dock edge -> adapts to that app's unobstructed brightness.
/// - Otherwise (non-hide Dock or Full-Bar):
///   - Always adapts to the wallpaper luminance along the taskbar edge.
pub fn evaluate_tick(
    dock_style: bool,
    dock_autohide: bool,
    current_sys_light: u32,
) -> Option<AdaptiveTickOutcome> {
    let (
        src_preview,
        src_is_video,
        src_gen,
        prev_decision,
        prev_mode,
        prev_app_hwnd,
        prev_hidden_sample,
        force_imm,
        cached_wp,
        elapsed_since_flip_ms,
        prev_fg_hwnd,
        prev_fg_rect,
        prev_fg_zoomed,
        prev_trans_at,
        prev_sample_at,
        prev_dock_risen,
    ) = {
        let Ok(st) = tracker().lock() else {
            return None;
        };
        let elapsed_ms = st
            .last_broadcast_at
            .map(|t| t.elapsed().as_millis() as u64)
            .unwrap_or(u64::MAX);
        (
            st.source.preview_path.clone(),
            st.source.is_video,
            st.source.generation,
            st.last_decision,
            st.last_seen_mode,
            st.last_seen_app_hwnd,
            st.last_hidden_app_sample,
            st.force_immediate,
            st.wp_cache.clone(),
            elapsed_ms,
            st.last_fg_hwnd,
            st.last_fg_rect,
            st.last_fg_zoomed,
            st.last_transition_at,
            st.last_screen_sample_at,
            st.last_dock_risen,
        )
    };

    // Detect active app switch / maximize / minimize / restore transition and defer GDI
    // StretchBlt (which forces a 7ms DWM GPU sync!) + ImmersiveColorSet until ~380ms AFTER
    // Windows' 144Hz window animation finishes cleanly!
    let now = Instant::now();
    let (fg_hwnd_raw, fg_rc, fg_zoom) = unsafe {
        let fg = GetForegroundWindow();
        if !fg.0.is_null() {
            let mut r = RECT::default();
            let _ = GetWindowRect(fg, &mut r);
            (fg.0 as isize, r, IsZoomed(fg).as_bool())
        } else {
            (0, RECT::default(), false)
        }
    };
    let fg_changed =
        fg_hwnd_raw != prev_fg_hwnd || fg_rc != prev_fg_rect || fg_zoom != prev_fg_zoomed;
    let trans_at = if fg_changed {
        if let Ok(mut st) = tracker().lock() {
            st.last_fg_hwnd = fg_hwnd_raw;
            st.last_fg_rect = fg_rc;
            st.last_fg_zoomed = fg_zoom;
            st.last_transition_at = Some(now);
        }
        Some(now)
    } else {
        prev_trans_at
    };

    let mode_changed_pre = prev_mode != Some((dock_style, dock_autohide));
    if !force_imm && !mode_changed_pre {
        if let Some(t) = trans_at {
            if now.duration_since(t).as_millis() < 380 {
                return prev_decision.map(|b| AdaptiveTickOutcome {
                    is_light_bg: b,
                    apply_system_light: None,
                });
            }
        }
    }

    // Never flip Windows System Theme while a shell popup (Start, Quick Settings, Notifications,
    // Widgets, Search, context menu) or a fullscreen game/video is open!
    if unsafe { is_shell_popup_open() } {
        return prev_decision.map(|b| AdaptiveTickOutcome {
            is_light_bg: b,
            apply_system_light: None,
        });
    }

    let Some(env) = (unsafe { query_taskbar_env() }) else {
        return prev_decision.map(|b| AdaptiveTickOutcome {
            is_light_bg: b,
            apply_system_light: None,
        });
    };

    if unsafe { is_monitor_fullscreen(env.mon_rc, env.work_rc) } {
        return prev_decision.map(|b| AdaptiveTickOutcome {
            is_light_bg: b,
            apply_system_light: None,
        });
    }

    let mode_autohide = dock_style && dock_autohide;
    let expand_v = (DOCK_EXPAND_V_DIP * env.dpi_scale).round() as i32;
    let dock_risen = !is_slid_offscreen(env.edge, env.tb_rc, env.mon_rc, expand_v);
    let dock_just_rose = dock_risen && !prev_dock_risen;
    let covering_app = unsafe { find_covering_app_on_dock_edge(env.mon_rc, env.edge, env.dpi_scale) };

    let mut new_hidden_sample = prev_hidden_sample;
    let mut new_wp_cache = cached_wp.clone();
    let cur_app_hwnd = covering_app.map(|(h, _)| h.0 as isize).unwrap_or(0);

    // Throttle live StretchBlt(GetDC(NULL)) aggressively so DWM 144Hz composition never drops frames:
    // - Same app while Auto-Hide Dock is hidden offscreen: at most once every 3000ms (after initial sample!)
    // - Visible Dock / live video wallpaper: at most once every 1500ms
    // - App switch (post-380ms settle), Dock rise, mode change, or wallpaper change: sample immediately!
    let app_changed_now = mode_autohide && cur_app_hwnd != prev_app_hwnd;
    let since_sample_ms = prev_sample_at
        .map(|t| now.duration_since(t).as_millis() as u64)
        .unwrap_or(u64::MAX);
    let min_sample_gap_ms: u64 = if mode_autohide && !dock_risen {
        3000
    } else {
        1500
    };
    let allow_live_sample = force_imm
        || mode_changed_pre
        || app_changed_now
        || (dock_just_rose && since_sample_ms >= 500)
        || since_sample_ms >= min_sample_gap_ms;

    if !allow_live_sample && prev_decision.is_some() {
        if let Ok(mut st) = tracker().lock() {
            st.last_dock_risen = dock_risen;
        }
        return prev_decision.map(|b| AdaptiveTickOutcome {
            is_light_bg: b,
            apply_system_light: None,
        });
    }

    let mut did_live_sample = false;
    let sampled_lum: Option<f32> = if mode_autohide {
        if let Some((app_hwnd, app_vis_rc)) = covering_app {
            // Auto-Hide + Inside an App: sample strictly inside the app's unobstructed band!
            let band = compute_sample_band_for_edge(
                env.mon_rc,
                env.edge,
                env.dpi_scale,
                dock_risen,
                Some(app_vis_rc),
            );
            let live = band.and_then(|r| {
                did_live_sample = true;
                unsafe { sample_screen_rect_luminance(r) }
            });
            if let Some(l) = live {
                if !dock_risen {
                    new_hidden_sample = Some((app_hwnd.0 as isize, l));
                }
                Some(l)
            } else if let Some((h, l)) = prev_hidden_sample {
                if h == app_hwnd.0 as isize {
                    Some(l)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            // Auto-Hide + On Desktop: follows non-hide rule (Wallpaper)!
            if src_is_video {
                did_live_sample = true;
            }
            sample_wallpaper_luminance(
                &env,
                src_preview.as_deref(),
                src_is_video,
                dock_style,
                true,
                dock_risen,
                false,
                &mut new_wp_cache,
            )
        }
    } else {
        // Non-Auto-Hide mode: ALWAYS adapts to the Wallpaper!
        if src_is_video && covering_app.is_none() {
            did_live_sample = true;
        }
        sample_wallpaper_luminance(
            &env,
            src_preview.as_deref(),
            src_is_video,
            dock_style,
            false,
            dock_risen,
            covering_app.is_some(),
            &mut new_wp_cache,
        )
    };

    if did_live_sample {
        if let Ok(mut st) = tracker().lock() {
            st.last_screen_sample_at = Some(now);
            st.last_dock_risen = dock_risen;
        }
    } else if let Ok(mut st) = tracker().lock() {
        st.last_dock_risen = dock_risen;
    }

    let Some(lum) = sampled_lum else {
        return prev_decision.map(|b| AdaptiveTickOutcome {
            is_light_bg: b,
            apply_system_light: None,
        });
    };

    let reference_prev = prev_decision.or(Some(current_sys_light != 0));
    let desired_light = decide_light_bg(lum, if force_imm { None } else { reference_prev });

    let mode_changed = prev_mode != Some((dock_style, dock_autohide));
    let app_switched = mode_autohide && cur_app_hwnd != prev_app_hwnd;

    let Ok(mut st) = tracker().lock() else {
        return None;
    };
    st.wp_cache = new_wp_cache;
    st.last_hidden_app_sample = new_hidden_sample;
    st.last_seen_mode = Some((dock_style, dock_autohide));
    st.last_seen_app_hwnd = cur_app_hwnd;
    let wp_changed = st.last_seen_gen != src_gen;
    st.last_seen_gen = src_gen;

    let immediate = force_imm || mode_changed || wp_changed;
    if immediate {
        st.force_immediate = false;
        st.pending_decision = None;
        st.pending_streak = 0;
        st.last_decision = Some(desired_light);
        let desired_reg = if desired_light { 1u32 } else { 0u32 };
        let apply = if desired_reg != current_sys_light {
            st.last_broadcast_at = Some(Instant::now());
            Some(desired_reg)
        } else {
            None
        };
        return Some(AdaptiveTickOutcome {
            is_light_bg: desired_light,
            apply_system_light: apply,
        });
    }

    let cur_committed = st.last_decision.unwrap_or(current_sys_light != 0);
    let min_cooldown_ms = if app_switched { 280 } else { 520 };
    let cooldown_ready = elapsed_since_flip_ms >= min_cooldown_ms;

    if desired_light == cur_committed {
        st.pending_decision = None;
        st.pending_streak = 0;
        let desired_reg = if cur_committed { 1u32 } else { 0u32 };
        let apply = if desired_reg != current_sys_light && cooldown_ready {
            st.last_broadcast_at = Some(Instant::now());
            Some(desired_reg)
        } else {
            None
        };
        return Some(AdaptiveTickOutcome {
            is_light_bg: cur_committed,
            apply_system_light: apply,
        });
    }

    // App switch responds in 1 tick (~120ms); continuous video/same-app drift requires 2 ticks (~240ms)
    // so sudden transitions feel snappy while transient flashes never flicker.
    if st.pending_decision == Some(desired_light) {
        st.pending_streak = st.pending_streak.saturating_add(1);
    } else {
        st.pending_decision = Some(desired_light);
        st.pending_streak = 1;
    }

    let needed_streak = if app_switched { 1 } else { 2 };
    if st.pending_streak >= needed_streak && cooldown_ready {
        st.last_decision = Some(desired_light);
        st.pending_decision = None;
        st.pending_streak = 0;
        let desired_reg = if desired_light { 1u32 } else { 0u32 };
        let apply = if desired_reg != current_sys_light {
            st.last_broadcast_at = Some(Instant::now());
            Some(desired_reg)
        } else {
            None
        };
        Some(AdaptiveTickOutcome {
            is_light_bg: desired_light,
            apply_system_light: apply,
        })
    } else {
        Some(AdaptiveTickOutcome {
            is_light_bg: cur_committed,
            apply_system_light: None,
        })
    }
}

struct TaskbarEnv {
    mon_rc: RECT,
    work_rc: RECT,
    tb_rc: RECT,
    edge: u32,
    dpi_scale: f32,
}

unsafe fn query_taskbar_env() -> Option<TaskbarEnv> {
    let cls = to_wide("Shell_TrayWnd");
    let tb_hwnd = FindWindowW(PCWSTR(cls.as_ptr()), PCWSTR::null()).ok()?;
    if tb_hwnd.0.is_null() || !IsWindowVisible(tb_hwnd).as_bool() {
        return None;
    }
    let mut tb_rc = RECT::default();
    if GetWindowRect(tb_hwnd, &mut tb_rc).is_err() {
        return None;
    }
    let tb_w = tb_rc.right - tb_rc.left;
    let tb_h = tb_rc.bottom - tb_rc.top;
    if tb_w <= 16 || tb_h <= 16 {
        return None;
    }
    let hmon = MonitorFromWindow(tb_hwnd, MONITOR_DEFAULTTOPRIMARY);
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
        return None;
    }
    let mon_rc = mi.rcMonitor;
    let work_rc = mi.rcWork;
    let dpi = GetDpiForWindow(tb_hwnd);
    let dpi_scale = if dpi >= 96 {
        (dpi as f32 / 96.0).clamp(1.0, 3.0)
    } else {
        1.0
    };
    // Derive taskbar edge directly from Shell_TrayWnd geometry vs monitor center (0.001ms, ZERO
    // synchronous SHAppBarMessage SendMessage into explorer.exe's UI thread!)
    let edge = if tb_h > tb_w {
        if (tb_rc.left + tb_rc.right) < (mon_rc.left + mon_rc.right) { 0 } else { 2 }
    } else if (tb_rc.top + tb_rc.bottom) < (mon_rc.top + mon_rc.bottom) {
        1
    } else {
        3
    };
    Some(TaskbarEnv {
        mon_rc,
        work_rc,
        tb_rc,
        edge,
        dpi_scale,
    })
}

fn is_slid_offscreen(edge: u32, tb_rc: RECT, mon_rc: RECT, expand_v: i32) -> bool {
    match edge {
        0 => tb_rc.right <= mon_rc.left + expand_v + 4,
        1 => tb_rc.bottom <= mon_rc.top + expand_v + 4,
        2 => tb_rc.left >= mon_rc.right - expand_v - 4,
        _ => tb_rc.top >= mon_rc.bottom - expand_v - 4,
    }
}

/// Computes an unobstructed screen sampling band strictly inside `mon` (and inside `app_rc` if
/// provided) that NEVER overlaps the lifted Floating Dock card when `dock_risen` is true.
pub fn compute_sample_band_for_edge(
    mon: RECT,
    edge: u32,
    dpi_scale: f32,
    dock_risen: bool,
    app_rc: Option<RECT>,
) -> Option<RECT> {
    let s = dpi_scale.clamp(1.0, 3.0);
    let inset_long = (if app_rc.is_some() { 24.0 } else { 140.0 } * s).round() as i32;
    let base = app_rc.unwrap_or(mon);

    // Dock card occupies roughly [0 .. 68*s] from the monitor edge (12 lift + 48 bar + 4 expand + 4 margin).
    // When risen, sample strictly outside it at [76*s .. 108*s] from the edge (0 px overlap!).
    // When hidden, sample directly over the Dock zone at [14*s .. 54*s] from the edge.
    let (near_d, far_d) = if dock_risen {
        ((76.0 * s).round() as i32, (108.0 * s).round() as i32)
    } else {
        ((14.0 * s).round() as i32, (54.0 * s).round() as i32)
    };

    let raw = match edge {
        0 => RECT {
            left: mon.left + near_d,
            top: (base.top + inset_long).max(mon.top + 24),
            right: mon.left + far_d,
            bottom: (base.bottom - inset_long).min(mon.bottom - 24),
        },
        1 => RECT {
            left: (base.left + inset_long).max(mon.left + 24),
            top: mon.top + near_d,
            right: (base.right - inset_long).min(mon.right - 24),
            bottom: mon.top + far_d,
        },
        2 => RECT {
            left: mon.right - far_d,
            top: (base.top + inset_long).max(mon.top + 24),
            right: mon.right - near_d,
            bottom: (base.bottom - inset_long).min(mon.bottom - 24),
        },
        _ => RECT {
            left: (base.left + inset_long).max(mon.left + 24),
            top: mon.bottom - far_d,
            right: (base.right - inset_long).min(mon.right - 24),
            bottom: mon.bottom - near_d,
        },
    };

    let clamped = if let Some(a) = app_rc {
        let pad = (6.0 * s).round() as i32;
        RECT {
            left: raw.left.max(a.left + pad).max(mon.left),
            top: raw.top.max(a.top + pad).max(mon.top),
            right: raw.right.min(a.right - pad).min(mon.right),
            bottom: raw.bottom.min(a.bottom - pad).min(mon.bottom),
        }
    } else {
        RECT {
            left: raw.left.max(mon.left),
            top: raw.top.max(mon.top),
            right: raw.right.min(mon.right),
            bottom: raw.bottom.min(mon.bottom),
        }
    };

    if clamped.right - clamped.left >= 8 && clamped.bottom - clamped.top >= 4 {
        Some(clamped)
    } else {
        None
    }
}

/// Computes the two narrow pure-wallpaper gap bands right outside the Floating Dock card
/// (above & below on bottom edge) for live dynamic video sampling in Non-Auto-Hide Dock Mode.
fn compute_nonhide_dock_gap_bands(env: &TaskbarEnv) -> (Option<RECT>, Option<RECT>) {
    let s = env.dpi_scale.clamp(1.0, 3.0);
    let lift = (DOCK_LIFT_DIP * s).round() as i32;
    let exp = (DOCK_EXPAND_V_DIP * s).round() as i32;
    let tb_w = (env.tb_rc.right - env.tb_rc.left).max(32);
    let tb_h = (env.tb_rc.bottom - env.tb_rc.top).max(32);
    let margin = (180.0 * s).round() as i32;
    let strip = (4.0 * s).round().max(2.0) as i32;

    match env.edge {
        0 => {
            let outer = RECT {
                left: env.mon_rc.left + 1,
                top: env.mon_rc.top + margin,
                right: (env.mon_rc.left + lift - exp - 1).max(env.mon_rc.left + 2),
                bottom: env.mon_rc.bottom - margin,
            };
            let inner_l = env.mon_rc.left + lift + tb_w + exp + 1;
            let inner = RECT {
                left: inner_l,
                top: env.mon_rc.top + margin,
                right: inner_l + strip,
                bottom: env.mon_rc.bottom - margin,
            };
            (valid_rect(outer), valid_rect(inner))
        }
        1 => {
            let outer = RECT {
                left: env.mon_rc.left + margin,
                top: env.mon_rc.top + 1,
                right: env.mon_rc.right - margin,
                bottom: (env.mon_rc.top + lift - exp - 1).max(env.mon_rc.top + 2),
            };
            let inner_t = env.mon_rc.top + lift + tb_h + exp + 1;
            let inner = RECT {
                left: env.mon_rc.left + margin,
                top: inner_t,
                right: env.mon_rc.right - margin,
                bottom: inner_t + strip,
            };
            (valid_rect(outer), valid_rect(inner))
        }
        2 => {
            let outer = RECT {
                left: (env.mon_rc.right - lift + exp + 1).min(env.mon_rc.right - 2),
                top: env.mon_rc.top + margin,
                right: env.mon_rc.right - 1,
                bottom: env.mon_rc.bottom - margin,
            };
            let inner_r = env.mon_rc.right - lift - tb_w - exp - 1;
            let inner = RECT {
                left: inner_r - strip,
                top: env.mon_rc.top + margin,
                right: inner_r,
                bottom: env.mon_rc.bottom - margin,
            };
            (valid_rect(outer), valid_rect(inner))
        }
        _ => {
            let outer = RECT {
                left: env.mon_rc.left + margin,
                top: (env.mon_rc.bottom - lift + exp + 2).min(env.mon_rc.bottom - 2),
                right: env.mon_rc.right - margin,
                bottom: env.mon_rc.bottom - 1,
            };
            let inner_b = env.mon_rc.bottom - lift - tb_h - exp - 1;
            let inner = RECT {
                left: env.mon_rc.left + margin,
                top: inner_b - strip,
                right: env.mon_rc.right - margin,
                bottom: inner_b,
            };
            (valid_rect(outer), valid_rect(inner))
        }
    }
}

fn valid_rect(r: RECT) -> Option<RECT> {
    if r.right - r.left >= 2 && r.bottom - r.top >= 2 {
        Some(r)
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn sample_wallpaper_luminance(
    env: &TaskbarEnv,
    src_preview: Option<&Path>,
    src_is_video: bool,
    dock_style: bool,
    is_autohide_desktop: bool,
    dock_risen: bool,
    floating_app_over_dock: bool,
    cache: &mut Option<WallpaperLumCache>,
) -> Option<f32> {
    // 1. Live dynamic video sampling when unobstructed wallpaper pixels are visible!
    if src_is_video && !floating_app_over_dock {
        if is_autohide_desktop {
            if let Some(band) =
                compute_sample_band_for_edge(env.mon_rc, env.edge, env.dpi_scale, dock_risen, None)
            {
                if let Some(l) = unsafe { sample_screen_rect_luminance(band) } {
                    return Some(l);
                }
            }
        } else if dock_style {
            let (outer, inner) = compute_nonhide_dock_gap_bands(env);
            let l1 = outer.and_then(|r| unsafe { sample_screen_rect_luminance(r) });
            let l2 = inner.and_then(|r| unsafe { sample_screen_rect_luminance(r) });
            match (l1, l2) {
                (Some(a), Some(b)) => return Some((a + b) * 0.5),
                (Some(a), None) | (None, Some(a)) => return Some(a),
                (None, None) => {}
            }
        }
    }

    // 2. Exact WIC edge-band analysis of the active wallpaper image / cropped video frame
    //    (0% feedback loop, cached per (path, mtime, edge) -> 0% ongoing CPU!).
    if let Some(p) = src_preview {
        if p.exists() {
            if let Some(l) = sample_image_edge_cached(p, env.edge, cache) {
                return Some(l);
            }
        }
    }

    // 3. Fallback when ALTWALL live wallpaper is stopped: Windows' own native desktop wallpaper
    //    or solid desktop background color (`COLOR_DESKTOP`).
    if let Some(win_wp) = get_windows_desktop_wallpaper_path() {
        if win_wp.exists() {
            if let Some(l) = sample_image_edge_cached(&win_wp, env.edge, cache) {
                return Some(l);
            }
        }
    }
    let col = unsafe { GetSysColor(COLOR_DESKTOP) };
    let r = (col & 0xFF) as u8;
    let g = ((col >> 8) & 0xFF) as u8;
    let b = ((col >> 16) & 0xFF) as u8;
    Some(rgb_luminance(r, g, b))
}

fn sample_image_edge_cached(
    path: &Path,
    edge: u32,
    cache: &mut Option<WallpaperLumCache>,
) -> Option<f32> {
    let mtime = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
    if let Some(c) = cache.as_ref() {
        if c.path == path && c.mtime == mtime && c.edge == edge {
            return Some(c.lum);
        }
    }
    let lum = unsafe { sample_image_edge_wic(path, edge) }?;
    *cache = Some(WallpaperLumCache {
        path: path.to_path_buf(),
        mtime,
        edge,
        lum,
    });
    Some(lum)
}

/// Decodes an image file to a tiny 64x36 BGRA thumbnail via WIC and averages the BT.709 luminance
/// of the 14% strip along `edge` (0=left, 1=top, 2=right, 3=bottom).
unsafe fn sample_image_edge_wic(path: &Path, edge: u32) -> Option<f32> {
    const W: u32 = 64;
    const H: u32 = 36;
    let com_hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    let res = (|| -> Option<f32> {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let wide = to_wide(&path.to_string_lossy());
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let scaler = factory.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(&frame, W, H, WICBitmapInterpolationModeFant)
            .ok()?;
        let conv = factory.CreateFormatConverter().ok()?;
        conv.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .ok()?;

        let mut buf = [0u8; (W * H * 4) as usize];
        conv.CopyPixels(std::ptr::null(), W * 4, &mut buf).ok()?;

        let (x0, x1, y0, y1) = match edge {
            0 => (0u32, 9u32, 3u32, H - 3),
            1 => (5u32, W - 5, 0u32, 5u32),
            2 => (W - 9, W, 3u32, H - 3),
            _ => (5u32, W - 5, H - 5, H),
        };
        let mut sum = 0.0f64;
        let mut count = 0u64;
        for y in y0..y1 {
            for x in x0..x1 {
                let idx = ((y * W + x) * 4) as usize;
                let b = buf[idx];
                let g = buf[idx + 1];
                let r = buf[idx + 2];
                sum += rgb_luminance(r, g, b) as f64;
                count += 1;
            }
        }
        if count > 0 {
            Some((sum / count as f64) as f32)
        } else {
            None
        }
    })();
    if com_hr.is_ok() {
        CoUninitialize();
    }
    res
}

fn get_windows_desktop_wallpaper_path() -> Option<PathBuf> {
    unsafe {
        let mut buf = [0u16; 520];
        if SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
        {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            if len > 0 {
                let p = PathBuf::from(String::from_utf16_lossy(&buf[..len]));
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        let transcoded = PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Themes")
            .join("TranscodedWallpaper");
        if transcoded.exists() {
            return Some(transcoded);
        }
    }
    None
}

/// Captures a screen rectangle downsampled directly into a tiny 32x4 BGRA DIB (<0.3ms, zero heap)
/// and returns its average BT.709 luminance in `[0.0, 255.0]`.
unsafe fn sample_screen_rect_luminance(rc: RECT) -> Option<f32> {
    let sw = rc.right - rc.left;
    let sh = rc.bottom - rc.top;
    if sw < 2 || sh < 2 {
        return None;
    }
    const DW: i32 = 32;
    const DH: i32 = 4;

    let screen_dc = GetDC(HWND::default());
    if screen_dc.is_invalid() {
        return None;
    }
    let mem_dc = CreateCompatibleDC(screen_dc);
    if mem_dc.is_invalid() {
        let _ = ReleaseDC(HWND::default(), screen_dc);
        return None;
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: DW,
            biHeight: -DH,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits_ptr: *mut c_void = std::ptr::null_mut();
    let Ok(hbmp) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) else {
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(HWND::default(), screen_dc);
        return None;
    };
    if hbmp.is_invalid() || bits_ptr.is_null() {
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(HWND::default(), screen_dc);
        return None;
    }

    let old = SelectObject(mem_dc, HGDIOBJ(hbmp.0));
    let _ = SetStretchBltMode(mem_dc, COLORONCOLOR);
    let ok = StretchBlt(
        mem_dc,
        0,
        0,
        DW,
        DH,
        screen_dc,
        rc.left,
        rc.top,
        sw,
        sh,
        SRCCOPY,
    )
    .as_bool();

    let lum = if ok {
        let pixels = std::slice::from_raw_parts(bits_ptr as *const u8, (DW * DH * 4) as usize);
        let mut sum = 0.0f64;
        let count = (DW * DH) as usize;
        for i in 0..count {
            let b = pixels[i * 4];
            let g = pixels[i * 4 + 1];
            let r = pixels[i * 4 + 2];
            sum += rgb_luminance(r, g, b) as f64;
        }
        Some((sum / count as f64) as f32)
    } else {
        None
    };

    SelectObject(mem_dc, old);
    let _ = DeleteObject(HGDIOBJ(hbmp.0));
    let _ = DeleteDC(mem_dc);
    let _ = ReleaseDC(HWND::default(), screen_dc);
    lum
}

struct CoverSearchCtx {
    mon: RECT,
    zone: RECT,
    edge: u32,
    min_span: i32,
    found: Option<(HWND, RECT)>,
}

unsafe extern "system" fn cover_enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut CoverSearchCtx);
    if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
        return BOOL(1);
    }
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if (ex & WS_EX_TOOLWINDOW.0) != 0 {
        return BOOL(1);
    }
    let mut cloaked: u32 = 0;
    let _ = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut _,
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
        "Progman"
            | "WorkerW"
            | "SHELLDLL_DefView"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "altwallDesktopHost"
            | "altwallDockCard"
            | "altwallUtilDock"
            | "altwallDockCtrl"
            | "Windows.UI.Core.CoreWindow"
            | "ControlCenterWindow"
            | "WindowsDashboard"
            | "XamlExplorerHostIslandWindow"
            | "Xaml_WindowedPopupClass"
            | "PopupHost"
            | "TopLevelWindowForOverflowXamlIsland"
            | "NotifyIconOverflowWindow"
            | "#32768"
            | "MultitaskingViewFrame"
            | "ForegroundStaging"
            | "ApplicationManager_DesktopShellWindow"
            | "CEF-OSC-WIDGET"
    ) {
        return BOOL(1);
    }

    let mut rc = RECT::default();
    let got_ext = DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS,
        &mut rc as *mut RECT as *mut _,
        size_of::<RECT>() as u32,
    )
    .is_ok();
    if !got_ext && GetWindowRect(hwnd, &mut rc).is_err() {
        return BOOL(1);
    }

    let vis = RECT {
        left: rc.left.max(ctx.mon.left),
        top: rc.top.max(ctx.mon.top),
        right: rc.right.min(ctx.mon.right),
        bottom: rc.bottom.min(ctx.mon.bottom),
    };
    if vis.right - vis.left < 120 || vis.bottom - vis.top < 120 {
        return BOOL(1);
    }

    let ix0 = vis.left.max(ctx.zone.left);
    let iy0 = vis.top.max(ctx.zone.top);
    let ix1 = vis.right.min(ctx.zone.right);
    let iy1 = vis.bottom.min(ctx.zone.bottom);
    if ix1 <= ix0 || iy1 <= iy0 {
        return BOOL(1);
    }

    let span = if ctx.edge == 0 || ctx.edge == 2 {
        iy1 - iy0
    } else {
        ix1 - ix0
    };
    let depth = if ctx.edge == 0 || ctx.edge == 2 {
        ix1 - ix0
    } else {
        iy1 - iy0
    };
    if span >= ctx.min_span && depth >= 10 {
        ctx.found = Some((hwnd, vis));
        return BOOL(0); // Highest Z-order covering app found!
    }
    BOOL(1)
}

/// Finds the topmost visible normal application window covering the Dock edge zone on `mon_rc`.
/// Returns `None` when the Desktop / Wallpaper is behind the Dock.
unsafe fn find_covering_app_on_dock_edge(
    mon_rc: RECT,
    edge: u32,
    dpi_scale: f32,
) -> Option<(HWND, RECT)> {
    let s = dpi_scale.clamp(1.0, 3.0);
    // Cover band matches the Floating Dock card footprint (68 DIP from screen edge).
    // In Non-Auto-Hide Dock Mode, maximized apps stop 6 DIP before this zone -> returns None!
    // In Auto-Hide Dock Mode, maximized apps extend to mon_rc edge -> returns Some(app)!
    let depth = (68.0 * s).round() as i32;
    let zone = match edge {
        0 => RECT {
            left: mon_rc.left,
            top: mon_rc.top,
            right: mon_rc.left + depth,
            bottom: mon_rc.bottom,
        },
        1 => RECT {
            left: mon_rc.left,
            top: mon_rc.top,
            right: mon_rc.right,
            bottom: mon_rc.top + depth,
        },
        2 => RECT {
            left: mon_rc.right - depth,
            top: mon_rc.top,
            right: mon_rc.right,
            bottom: mon_rc.bottom,
        },
        _ => RECT {
            left: mon_rc.left,
            top: mon_rc.bottom - depth,
            right: mon_rc.right,
            bottom: mon_rc.bottom,
        },
    };
    let mut ctx = CoverSearchCtx {
        mon: mon_rc,
        zone,
        edge,
        min_span: (220.0 * s).round() as i32,
        found: None,
    };
    let _ = EnumWindows(Some(cover_enum_cb), LPARAM(&mut ctx as *mut CoverSearchCtx as isize));
    ctx.found
}

unsafe fn is_shell_popup_open() -> bool {
    let fg = GetForegroundWindow();
    if !fg.0.is_null() && IsWindowVisible(fg).as_bool() {
        let mut cls = [0u16; 96];
        let len = GetClassNameW(fg, &mut cls) as usize;
        let name = String::from_utf16_lossy(&cls[..len]);
        if matches!(
            name.as_str(),
            "Windows.UI.Core.CoreWindow"
                | "ControlCenterWindow"
                | "WindowsDashboard"
                | "XamlExplorerHostIslandWindow"
                | "Xaml_WindowedPopupClass"
                | "PopupHost"
                | "TopLevelWindowForOverflowXamlIsland"
                | "NotifyIconOverflowWindow"
                | "#32768"
        ) {
            return true;
        }
    }
    false
}

unsafe fn is_monitor_fullscreen(mon: RECT, work: RECT) -> bool {
    let fg = GetForegroundWindow();
    if fg.0.is_null() || !IsWindowVisible(fg).as_bool() || IsIconic(fg).as_bool() {
        return false;
    }
    let ex = GetWindowLongW(fg, GWL_EXSTYLE) as u32;
    if (ex & WS_EX_TOOLWINDOW.0) != 0 {
        return false;
    }
    let mut cloaked: u32 = 0;
    let _ = DwmGetWindowAttribute(
        fg,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut _,
        size_of::<u32>() as u32,
    );
    if cloaked != 0 {
        return false;
    }
    let mut cls = [0u16; 96];
    let len = GetClassNameW(fg, &mut cls) as usize;
    let name = String::from_utf16_lossy(&cls[..len]);
    if matches!(
        name.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "altwallDesktopHost"
            | "altwallDockCard"
            | "altwallUtilDock"
            | "CEF-OSC-WIDGET"
            | "Windows.UI.Core.CoreWindow"
            | "ControlCenterWindow"
            | "WindowsDashboard"
    ) {
        return false;
    }
    let mut rc = RECT::default();
    let got_ext = DwmGetWindowAttribute(
        fg,
        DWMWA_EXTENDED_FRAME_BOUNDS,
        &mut rc as *mut RECT as *mut _,
        size_of::<RECT>() as u32,
    )
    .is_ok();
    if !got_ext && GetWindowRect(fg, &mut rc).is_err() {
        return false;
    }
    let covers = rc.left <= mon.left
        && rc.top <= mon.top
        && rc.right >= mon.right
        && rc.bottom >= mon.bottom;
    if !covers {
        return false;
    }
    let style = GetWindowLongW(fg, GWL_STYLE) as u32;
    let has_frame = (style & WS_CAPTION.0) == WS_CAPTION.0
        || (style & WS_THICKFRAME.0) != 0
        || (style & WS_MAXIMIZEBOX.0) != 0;
    if IsZoomed(fg).as_bool() && (has_frame || work == mon) {
        return false;
    }
    if work == mon && has_frame {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luminance_and_hysteresis_thresholds() {
        assert!(rgb_luminance(12, 12, 12) < 20.0);
        assert!(rgb_luminance(245, 245, 245) > 240.0);

        // Initial decision without history
        assert!(!decide_light_bg(95.0, None));  // dark wallpaper -> white text (false)
        assert!(decide_light_bg(180.0, None));  // light wallpaper -> black text (true)

        // Schmitt-trigger hysteresis prevents oscillation on mid-gray [119..145]
        assert!(!decide_light_bg(135.0, Some(false))); // stays dark
        assert!(!decide_light_bg(145.0, Some(false))); // stays dark
        assert!(decide_light_bg(146.0, Some(false)));  // flips to light

        assert!(decide_light_bg(135.0, Some(true)));   // stays light
        assert!(decide_light_bg(119.0, Some(true)));   // stays light
        assert!(!decide_light_bg(118.0, Some(true)));  // flips to dark
    }

    #[test]
    fn sample_band_never_overlaps_risen_dock_on_all_edges() {
        let mon = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        for dpi in [1.0f32, 1.25, 1.5, 2.0] {
            let dock_depth = ((12.0 + 48.0 + 4.0) * dpi).round() as i32;
            for edge in 0..4u32 {
                let risen = compute_sample_band_for_edge(mon, edge, dpi, true, Some(mon))
                    .expect("risen band should exist");
                let hidden = compute_sample_band_for_edge(mon, edge, dpi, false, Some(mon))
                    .expect("hidden band should exist");

                match edge {
                    0 => {
                        assert!(risen.left >= mon.left + dock_depth, "left edge overlap");
                        assert!(hidden.left < mon.left + dock_depth);
                    }
                    1 => {
                        assert!(risen.top >= mon.top + dock_depth, "top edge overlap");
                        assert!(hidden.top < mon.top + dock_depth);
                    }
                    2 => {
                        assert!(risen.right <= mon.right - dock_depth, "right edge overlap");
                        assert!(hidden.right > mon.right - dock_depth);
                    }
                    _ => {
                        assert!(risen.bottom <= mon.bottom - dock_depth, "bottom edge overlap");
                        assert!(hidden.bottom > mon.bottom - dock_depth);
                    }
                }
            }
        }
    }
}
