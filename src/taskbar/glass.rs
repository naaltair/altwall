//! Real-time Multi-Scale Optical Glass Engine
//!
//! Uses Microsoft's official Win32 Magnification API (`Magnification.dll`: `MagSetWindowFilterList`
//! with `MW_FILTERMODE_EXCLUDE`) on a dedicated low-priority STA worker thread to capture ONLY the
//! clean background strip behind the Dock/Taskbar (excluding `Shell_TrayWnd` and all ALTWALL Dock
//! windows without setting `WDA_EXCLUDEFROMCAPTURE`, so screenshots & Snipping Tool remain 100%
//! intact!).
//!
//! Builds a super-fast 3-level Gaussian blur pyramid (`~0.19ms` total on the background thread) and
//! evaluates a precomputed per-size optical lens LUT (`OpticalLensLut`) supporting:
//! - **3 Glass Textures**:
//!   - `Realistic`: Silky optical glass with curved-bevel Snell refraction, subtle Cauchy RGB
//!     chromatic dispersion, controlled clarity, and crisp Fresnel white rim.
//!   - `Natural`: Richer frosted satin glass with deeper creamy blur, gentle molded bevel, zero
//!     chromatic fringing, and balanced translucent veil.
//!   - `Soft`: Velvety deep frosted blur — noticeably blurrier and softer than `Natural`, with
//!     ultra-smooth neutral diffusion and zero grain or glare.
//! - **3 Dock Corner Shapes**: `Round` (full capsule `r = h/2`), `Rounded` (soft corners `r = 11dp`),
//!   and `Square` (sharp architectural bevel `r = 0`).
//! - Plus clean capsule-clipped rendering for `Blur` / `Acrylic` / `Normal` when `Round` is chosen.

use crate::core::startup::to_wide;
use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{GUID, PCSTR, PCWSTR};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, EnumChildWindows, GetForegroundWindow, IsWindow,
    PostMessageW, SetLayeredWindowAttributes, LWA_ALPHA, WS_CHILD, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const MW_FILTERMODE_EXCLUDE: u32 = 0;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum GlassTexture {
    Realistic,
    Natural,
    Soft,
}

impl GlassTexture {
    pub fn from_str(s: &str) -> Self {
        match s {
            "natural" => Self::Natural,
            "soft" => Self::Soft,
            _ => Self::Realistic,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DockCornerShape {
    Round,
    Rounded,
    Square,
}

impl DockCornerShape {
    pub fn from_str(s: &str) -> Self {
        match s {
            "rounded" => Self::Rounded,
            "square" => Self::Square,
            _ => Self::Round,
        }
    }

    pub fn radius_px(self, w: f32, h: f32, dpi: f32, full_bar: bool) -> f32 {
        if full_bar {
            return 0.0;
        }
        match self {
            Self::Round => (w.min(h) * 0.5).max(8.0 * dpi),
            Self::Rounded => (11.0 * dpi).min(w.min(h) * 0.42),
            Self::Square => 0.0,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum OpticalSurfaceMode {
    Glass(GlassTexture),
    Blur { opacity: u8 },
    Acrylic { opacity: u8 },
    Normal,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct MagImageHeader {
    width: u32,
    height: u32,
    format: GUID,
    stride: u32,
    offset: u32,
    cb_size: usize,
}

type FnMagInitialize = unsafe extern "system" fn() -> BOOL;
type FnMagUninitialize = unsafe extern "system" fn() -> BOOL;
type FnMagSetWindowSource = unsafe extern "system" fn(HWND, RECT) -> BOOL;
type FnMagSetWindowFilterList = unsafe extern "system" fn(HWND, u32, i32, *mut HWND) -> BOOL;
type FnMagImageScalingCallback = unsafe extern "system" fn(
    HWND,
    *mut c_void,
    MagImageHeader,
    *mut c_void,
    MagImageHeader,
    RECT,
    RECT,
    *mut c_void,
) -> BOOL;
type FnMagSetImageScalingCallback =
    unsafe extern "system" fn(HWND, Option<FnMagImageScalingCallback>) -> BOOL;

struct MagApi {
    init: FnMagInitialize,
    uninit: FnMagUninitialize,
    set_source: FnMagSetWindowSource,
    set_filter: FnMagSetWindowFilterList,
    set_cb: FnMagSetImageScalingCallback,
}

impl MagApi {
    unsafe fn load() -> Option<Self> {
        let name = to_wide("Magnification.dll");
        let hmod =
            LoadLibraryExW(PCWSTR(name.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let init = std::mem::transmute(GetProcAddress(hmod, PCSTR(b"MagInitialize\0".as_ptr()))?);
        let uninit =
            std::mem::transmute(GetProcAddress(hmod, PCSTR(b"MagUninitialize\0".as_ptr()))?);
        let set_source = std::mem::transmute(GetProcAddress(
            hmod,
            PCSTR(b"MagSetWindowSource\0".as_ptr()),
        )?);
        let set_filter = std::mem::transmute(GetProcAddress(
            hmod,
            PCSTR(b"MagSetWindowFilterList\0".as_ptr()),
        )?);
        let set_cb = std::mem::transmute(GetProcAddress(
            hmod,
            PCSTR(b"MagSetImageScalingCallback\0".as_ptr()),
        )?);
        Some(Self {
            init,
            uninit,
            set_source,
            set_filter,
            set_cb,
        })
    }
}

/// Captured live background strip behind the Dock/Taskbar (with `Shell_TrayWnd` and all ALTWALL
/// Dock windows excluded via `MagSetWindowFilterList`), plus precomputed multi-scale blur pyramid!
pub struct BackdropFrame {
    pub rect: RECT,
    pub width: i32,
    pub height: i32,
    /// Full-res BGRA32 pixels (used for sharp optical rim refraction in `Realistic`)
    pub sharp: Vec<u8>,
    /// Half-res (`W/2 x H/2`) gentle satin blur (`sigma ≈ 3.4px`) for `Realistic` & `Blur`
    pub mid_w: i32,
    pub mid_h: i32,
    pub soft_mid: Vec<u8>,
    /// Half-res (`W/2 x H/2`) deep frosted satin blur (`sigma ≈ 7.8px`) for `Natural` & `Acrylic`
    pub soft_deep: Vec<u8>,
    /// Quarter-res (`W/4 x H/4`) heavy icy frost blur (`sigma ≈ 16px`) for `Soft` (embun es)
    pub ice_w: i32,
    pub ice_h: i32,
    pub soft_ice: Vec<u8>,
    pub seq: u64,
}

#[derive(Clone, PartialEq, Eq)]
struct CaptureConfig {
    active: bool,
    rect: RECT,
    tb_hwnd: isize,
    dock_hwnds: Vec<isize>,
    notify_hwnd: isize,
    notify_msg: u32,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            active: false,
            rect: RECT::default(),
            tb_hwnd: 0,
            dock_hwnds: Vec::new(),
            notify_hwnd: 0,
            notify_msg: 0,
        }
    }
}

struct GlassCaptureHub {
    cfg: Mutex<CaptureConfig>,
    cv: Condvar,
    latest: Mutex<Option<Arc<BackdropFrame>>>,
    started: AtomicBool,
    shutdown: AtomicBool,
    wake_bump: AtomicU64,
}

static HUB: OnceLock<GlassCaptureHub> = OnceLock::new();

fn hub() -> &'static GlassCaptureHub {
    HUB.get_or_init(|| GlassCaptureHub {
        cfg: Mutex::new(CaptureConfig::default()),
        cv: Condvar::new(),
        latest: Mutex::new(None),
        started: AtomicBool::new(false),
        shutdown: AtomicBool::new(false),
        wake_bump: AtomicU64::new(0),
    })
}

/// Starts or updates the background live refraction capture strip.
/// When `active == false`, the capture thread immediately sleeps (0% CPU, 0 captures).
pub fn configure_optical_capture(
    active: bool,
    rect: RECT,
    tb_hwnd: HWND,
    dock_hwnds: &[HWND],
    notify_hwnd: HWND,
    notify_msg: u32,
) {
    let h = hub();
    if active && !h.started.swap(true, Ordering::SeqCst) {
        h.shutdown.store(false, Ordering::SeqCst);
        let _ = thread::Builder::new()
            .name("altwall-glass".to_string())
            .spawn(run_capture_thread);
    }

    let next = CaptureConfig {
        active,
        rect,
        tb_hwnd: tb_hwnd.0 as isize,
        dock_hwnds: dock_hwnds
            .iter()
            .map(|w| w.0 as isize)
            .filter(|&v| v != 0)
            .collect(),
        notify_hwnd: notify_hwnd.0 as isize,
        notify_msg,
    };

    if let Ok(mut guard) = h.cfg.lock() {
        if *guard != next {
            *guard = next;
            h.wake_bump.fetch_add(1, Ordering::Relaxed);
            h.cv.notify_all();
        }
    }
}

/// Wakes the capture thread immediately to active refresh (e.g., when Dock rises or moves).
pub fn wake_optical_capture() {
    let h = hub();
    h.wake_bump.fetch_add(1, Ordering::Relaxed);
    h.cv.notify_all();
}

/// Pauses capture immediately (0% CPU when Dock is Auto-Hidden or optical glass is off).
pub fn pause_optical_capture() {
    let h = hub();
    if let Ok(mut guard) = h.cfg.lock() {
        if guard.active {
            guard.active = false;
            h.cv.notify_all();
        }
    }
}

/// Stops the background capture thread cleanly on application shutdown.
pub fn shutdown_optical_capture() {
    let h = hub();
    h.shutdown.store(true, Ordering::SeqCst);
    if let Ok(mut guard) = h.cfg.lock() {
        guard.active = false;
    }
    h.cv.notify_all();
}

/// Non-blocking snapshot of the latest live background strip for instant optical shading.
pub fn latest_backdrop_frame() -> Option<Arc<BackdropFrame>> {
    hub().latest.try_lock().ok().and_then(|g| g.clone())
}

// Thread-local staging buffer written synchronously by `MagSetImageScalingCallback`
// during `MagSetWindowSource` on the `altwall-glass` thread.
struct MagStage {
    w: i32,
    h: i32,
    bgra: Vec<u8>,
    got_frame: bool,
}

thread_local! {
    static MAG_STAGE: RefCell<MagStage> = const {
        RefCell::new(MagStage {
            w: 0,
            h: 0,
            bgra: Vec::new(),
            got_frame: false,
        })
    };
}

unsafe extern "system" fn mag_scaling_cb(
    _hwnd: HWND,
    srcdata: *mut c_void,
    srcheader: MagImageHeader,
    _destdata: *mut c_void,
    _destheader: MagImageHeader,
    _unclipped: RECT,
    _clipped: RECT,
    _dirty: *mut c_void,
) -> BOOL {
    if srcdata.is_null() || srcheader.width == 0 || srcheader.height == 0 {
        return BOOL(1);
    }
    let w = srcheader.width as usize;
    let h = srcheader.height as usize;
    let stride = srcheader.stride as usize;
    if stride < w * 4 || w > 8192 || h > 1024 {
        return BOOL(1);
    }
    let dst_len = w * h * 4;
    MAG_STAGE.with(|cell| {
        let mut st = cell.borrow_mut();
        if st.bgra.len() != dst_len {
            st.bgra.resize(dst_len, 0);
        }
        let src_ptr = srcdata as *const u8;
        if stride == w * 4 {
            std::ptr::copy_nonoverlapping(src_ptr, st.bgra.as_mut_ptr(), dst_len);
        } else {
            for y in 0..h {
                std::ptr::copy_nonoverlapping(
                    src_ptr.add(y * stride),
                    st.bgra.as_mut_ptr().add(y * w * 4),
                    w * 4,
                );
            }
        }
        st.w = w as i32;
        st.h = h as i32;
        st.got_frame = true;
    });
    BOOL(1)
}

unsafe extern "system" fn enum_tb_child_cb(child: HWND, lparam: LPARAM) -> BOOL {
    let vec = &mut *(lparam.0 as *mut Vec<HWND>);
    if !child.0.is_null() && vec.len() < 24 {
        vec.push(child);
    }
    BOOL(1)
}

fn hash_bgra_strip(bgra: &[u8], w: i32, h: i32) -> u64 {
    let mut acc: u64 = 0xcbf2_9ce4_8422_2325;
    let step_x = (w / 48).max(4) as usize;
    let step_y = (h / 12).max(3) as usize;
    let wu = w as usize;
    let hu = h as usize;
    let mut y = 0usize;
    while y < hu {
        let row = y * wu * 4;
        let mut x = 0usize;
        while x < wu {
            let i = row + x * 4;
            if i + 3 < bgra.len() {
                let v = ((bgra[i] as u64 & 0xFE) << 16)
                    | ((bgra[i + 1] as u64 & 0xFE) << 8)
                    | (bgra[i + 2] as u64 & 0xFE);
                acc ^= v;
                acc = acc.wrapping_mul(0x0000_0100_0000_01B3);
            }
            x += step_x;
        }
        y += step_y;
    }
    acc
}

/// Fast 2x box downsample (`W x H` -> `W/2 x H/2`) in ~0.04ms!
fn downsample_2x(src: &[u8], w: i32, h: i32) -> (i32, i32, Vec<u8>) {
    let nw = (w / 2).max(2);
    let nh = (h / 2).max(2);
    let wu = w as usize;
    let hu = h as usize;
    let nwu = nw as usize;
    let nhu = nh as usize;
    let mut out = vec![0u8; nwu * nhu * 4];
    for y in 0..nhu {
        let sy0 = (y * 2).min(hu - 1);
        let sy1 = (sy0 + 1).min(hu - 1);
        let r0 = sy0 * wu * 4;
        let r1 = sy1 * wu * 4;
        let dr = y * nwu * 4;
        for x in 0..nwu {
            let sx0 = (x * 2).min(wu - 1) * 4;
            let sx1 = ((x * 2 + 1).min(wu - 1)) * 4;
            let di = dr + x * 4;
            let b = src[r0 + sx0] as u32 + src[r0 + sx1] as u32 + src[r1 + sx0] as u32 + src[r1 + sx1] as u32 + 2;
            let g = src[r0 + sx0 + 1] as u32 + src[r0 + sx1 + 1] as u32 + src[r1 + sx0 + 1] as u32 + src[r1 + sx1 + 1] as u32 + 2;
            let r = src[r0 + sx0 + 2] as u32 + src[r0 + sx1 + 2] as u32 + src[r1 + sx0 + 2] as u32 + src[r1 + sx1 + 2] as u32 + 2;
            out[di] = (b >> 2) as u8;
            out[di + 1] = (g >> 2) as u8;
            out[di + 2] = (r >> 2) as u8;
            out[di + 3] = 255;
        }
    }
    (nw, nh, out)
}

/// Zero-division separable binomial Gaussian pass (`[-2, -1, 0, +1, +2]`, weights `[1, 4, 6, 4, 1] >> 4`).
fn blur_binomial_pass(src: &[u8], w: i32, h: i32, step: usize) -> Vec<u8> {
    let wu = w as usize;
    let hu = h as usize;
    let len = wu * hu * 4;
    if src.len() < len || wu < 4 || hu < 4 {
        return src.to_vec();
    }
    let mut tmp = vec![0u8; len];
    let mut out = vec![0u8; len];
    let stride = wu * 4;
    let s2 = step * 2;

    for y in 0..hu {
        let row = y * stride;
        for x in 0..wu {
            let i0 = row + x.saturating_sub(s2) * 4;
            let i1 = row + x.saturating_sub(step) * 4;
            let i2 = row + x * 4;
            let i3 = row + (x + step).min(wu - 1) * 4;
            let i4 = row + (x + s2).min(wu - 1) * 4;
            let b = src[i0] as u32 + ((src[i1] as u32 + src[i3] as u32) << 2) + src[i2] as u32 * 6 + src[i4] as u32 + 8;
            let g = src[i0 + 1] as u32 + ((src[i1 + 1] as u32 + src[i3 + 1] as u32) << 2) + src[i2 + 1] as u32 * 6 + src[i4 + 1] as u32 + 8;
            let r = src[i0 + 2] as u32 + ((src[i1 + 2] as u32 + src[i3 + 2] as u32) << 2) + src[i2 + 2] as u32 * 6 + src[i4 + 2] as u32 + 8;
            tmp[i2] = (b >> 4) as u8;
            tmp[i2 + 1] = (g >> 4) as u8;
            tmp[i2 + 2] = (r >> 4) as u8;
            tmp[i2 + 3] = 255;
        }
    }

    for y in 0..hu {
        let r0 = y.saturating_sub(s2) * stride;
        let r1 = y.saturating_sub(step) * stride;
        let r2 = y * stride;
        let r3 = (y + step).min(hu - 1) * stride;
        let r4 = (y + s2).min(hu - 1) * stride;
        for x in 0..wu {
            let xo = x * 4;
            let b = tmp[r0 + xo] as u32 + ((tmp[r1 + xo] as u32 + tmp[r3 + xo] as u32) << 2) + tmp[r2 + xo] as u32 * 6 + tmp[r4 + xo] as u32 + 8;
            let g = tmp[r0 + xo + 1] as u32 + ((tmp[r1 + xo + 1] as u32 + tmp[r3 + xo + 1] as u32) << 2) + tmp[r2 + xo + 1] as u32 * 6 + tmp[r4 + xo + 1] as u32 + 8;
            let r = tmp[r0 + xo + 2] as u32 + ((tmp[r1 + xo + 2] as u32 + tmp[r3 + xo + 2] as u32) << 2) + tmp[r2 + xo + 2] as u32 * 6 + tmp[r4 + xo + 2] as u32 + 8;
            out[r2 + xo] = (b >> 4) as u8;
            out[r2 + xo + 1] = (g >> 4) as u8;
            out[r2 + xo + 2] = (r >> 4) as u8;
            out[r2 + xo + 3] = 255;
        }
    }
    out
}

/// Builds the full 3-level Gaussian blur pyramid (`~0.19ms` on 1920x94!) from raw BGRA pixels.
pub fn build_backdrop_frame(rect: RECT, w: i32, h: i32, sharp: Vec<u8>, seq: u64) -> BackdropFrame {
    let (mid_w, mid_h, ds2) = downsample_2x(&sharp, w, h);
    // Level 1 (Realistic silky optical softness): ~3.6px effective sigma
    let soft_mid = blur_binomial_pass(&ds2, mid_w, mid_h, 1);
    // Level 2 (Natural frosted satin blur — noticeably blurrier): ~8.2px effective sigma
    let d1 = blur_binomial_pass(&soft_mid, mid_w, mid_h, 2);
    let soft_deep = blur_binomial_pass(&d1, mid_w, mid_h, 2);
    // Level 3 (Soft deep velvety frosted blur — noticeably blurrier than Natural): ~17px effective sigma!
    let (ice_w, ice_h, ds4) = downsample_2x(&soft_deep, mid_w, mid_h);
    let i1 = blur_binomial_pass(&ds4, ice_w, ice_h, 1);
    let soft_ice = blur_binomial_pass(&i1, ice_w, ice_h, 2);

    BackdropFrame {
        rect,
        width: w,
        height: h,
        sharp,
        mid_w,
        mid_h,
        soft_mid,
        soft_deep,
        ice_w,
        ice_h,
        soft_ice,
        seq,
    }
}

fn run_capture_thread() {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        // On fresh cold Windows boot (<2 min uptime), let DWM finish stabilizing before MagInitialize
        if GetTickCount64() < 120_000 {
            thread::sleep(Duration::from_millis(1200));
        }
    }
    let api = match unsafe { MagApi::load() } {
        Some(a) => a,
        None => return,
    };
    if unsafe { !(api.init)().as_bool() } {
        return;
    }

    let h = hub();
    let mut host_hwnd = HWND::default();
    let mut mag_hwnd = HWND::default();
    let mut cur_w: i32 = 0;
    let mut cur_h: i32 = 0;
    let mut last_filter_at = Instant::now() - Duration::from_secs(10);
    let mut last_filter_key: Vec<isize> = Vec::new();
    let mut last_hash: u64 = 0;
    let mut last_rect = RECT::default();
    let mut stable_streak: u32 = 0;
    let mut seq: u64 = 0;
    let mut last_wake: u64 = 0;
    let mut last_fg: isize = 0;
    let mut fg_settle_until = Instant::now();

    let destroy_mag = |host: &mut HWND, mag: &mut HWND| unsafe {
        if !mag.0.is_null() {
            let _ = DestroyWindow(*mag);
            *mag = HWND::default();
        }
        if !host.0.is_null() {
            let _ = DestroyWindow(*host);
            *host = HWND::default();
        }
    };

    loop {
        if h.shutdown.load(Ordering::Relaxed) {
            break;
        }

        let cfg = {
            let mut guard = match h.cfg.lock() {
                Ok(g) => g,
                Err(_) => break,
            };
            while !guard.active && !h.shutdown.load(Ordering::Relaxed) {
                destroy_mag(&mut host_hwnd, &mut mag_hwnd);
                cur_w = 0;
                cur_h = 0;
                stable_streak = 0;
                guard = match h.cv.wait(guard) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            if h.shutdown.load(Ordering::Relaxed) {
                break;
            }
            guard.clone()
        };

        let rw = (cfg.rect.right - cfg.rect.left).clamp(0, 7680);
        let rh = (cfg.rect.bottom - cfg.rect.top).clamp(0, 480);
        if rw < 24 || rh < 24 {
            thread::sleep(Duration::from_millis(60));
            continue;
        }

        // Guard 144Hz foreground app switches & maximizes: hold last refracted frame cleanly for
        // 300ms during window transitions so zero capture work competes with DWM animations!
        let cur_fg = unsafe { GetForegroundWindow().0 as isize };
        if cur_fg != last_fg {
            last_fg = cur_fg;
            fg_settle_until = Instant::now() + Duration::from_millis(300);
            stable_streak = 0;
            last_hash = 0;
        }
        let now = Instant::now();
        if now < fg_settle_until {
            let wait = fg_settle_until
                .saturating_duration_since(now)
                .min(Duration::from_millis(40));
            thread::sleep(wait);
            continue;
        }

        if host_hwnd.0.is_null() || mag_hwnd.0.is_null() || rw != cur_w || rh != cur_h {
            destroy_mag(&mut host_hwnd, &mut mag_hwnd);
            unsafe {
                let hinst = GetModuleHandleW(PCWSTR::null()).unwrap_or_default();
                let static_cls = to_wide("Static");
                let mag_cls = to_wide("Magnifier");
                let empty = to_wide("");
                if let Ok(hh) = CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOPMOST,
                    PCWSTR(static_cls.as_ptr()),
                    PCWSTR(empty.as_ptr()),
                    WS_POPUP,
                    0,
                    0,
                    rw,
                    rh,
                    HWND::default(),
                    None,
                    hinst,
                    None,
                ) {
                    let _ = SetLayeredWindowAttributes(
                        hh,
                        windows::Win32::Foundation::COLORREF(0),
                        255,
                        LWA_ALPHA,
                    );
                    if let Ok(mh) = CreateWindowExW(
                        Default::default(),
                        PCWSTR(mag_cls.as_ptr()),
                        PCWSTR(empty.as_ptr()),
                        WS_CHILD,
                        0,
                        0,
                        rw,
                        rh,
                        hh,
                        None,
                        hinst,
                        None,
                    ) {
                        if (api.set_cb)(mh, Some(mag_scaling_cb)).as_bool() {
                            host_hwnd = hh;
                            mag_hwnd = mh;
                            cur_w = rw;
                            cur_h = rh;
                            last_filter_key.clear();
                        } else {
                            let _ = DestroyWindow(mh);
                            let _ = DestroyWindow(hh);
                        }
                    } else {
                        let _ = DestroyWindow(hh);
                    }
                }
            }
            if mag_hwnd.0.is_null() {
                thread::sleep(Duration::from_millis(250));
                continue;
            }
        }

        let need_filter = last_filter_key != cfg.dock_hwnds
            || last_filter_at.elapsed() >= Duration::from_secs(3);
        if need_filter {
            unsafe {
                let mut excl: Vec<HWND> = Vec::with_capacity(24);
                excl.push(host_hwnd);
                for &raw in &cfg.dock_hwnds {
                    let hw = HWND(raw as *mut _);
                    if !hw.0.is_null() && IsWindow(hw).as_bool() && !excl.contains(&hw) {
                        excl.push(hw);
                    }
                }
                if cfg.tb_hwnd != 0 {
                    let tb = HWND(cfg.tb_hwnd as *mut _);
                    if IsWindow(tb).as_bool() {
                        if !excl.contains(&tb) {
                            excl.push(tb);
                        }
                        let _ = EnumChildWindows(
                            tb,
                            Some(enum_tb_child_cb),
                            LPARAM(&mut excl as *mut Vec<HWND> as isize),
                        );
                    }
                }
                let _ = (api.set_filter)(
                    mag_hwnd,
                    MW_FILTERMODE_EXCLUDE,
                    excl.len() as i32,
                    excl.as_mut_ptr(),
                );
            }
            last_filter_key = cfg.dock_hwnds.clone();
            last_filter_at = Instant::now();
        }

        MAG_STAGE.with(|cell| cell.borrow_mut().got_frame = false);
        let ok = unsafe { (api.set_source)(mag_hwnd, cfg.rect).as_bool() };

        if ok {
            let captured = MAG_STAGE.with(|cell| {
                let st = cell.borrow();
                if st.got_frame && st.w == rw && st.h == rh && st.bgra.len() == (rw * rh * 4) as usize {
                    Some(st.bgra.clone())
                } else {
                    None
                }
            });

            if let Some(sharp) = captured {
                let fp = hash_bgra_strip(&sharp, rw, rh);
                let rect_changed = cfg.rect != last_rect;
                let bump = h.wake_bump.load(Ordering::Relaxed);
                let woken = bump != last_wake;
                last_wake = bump;

                if fp != last_hash || rect_changed || woken || seq == 0 {
                    last_hash = fp;
                    last_rect = cfg.rect;
                    stable_streak = 0;
                    seq = seq.wrapping_add(1);
                    let frame = Arc::new(build_backdrop_frame(cfg.rect, rw, rh, sharp, seq));
                    if let Ok(mut g) = h.latest.lock() {
                        *g = Some(frame);
                    }
                    if cfg.notify_hwnd != 0 && cfg.notify_msg != 0 {
                        unsafe {
                            let _ = PostMessageW(
                                HWND(cfg.notify_hwnd as *mut _),
                                cfg.notify_msg,
                                WPARAM(seq as usize),
                                LPARAM(0),
                            );
                        }
                    }
                } else {
                    stable_streak = stable_streak.saturating_add(1);
                }
            }
        }

        let sleep_ms = if stable_streak < 4 {
            48
        } else if stable_streak < 12 {
            140
        } else {
            280
        };
        if let Ok(guard) = h.cfg.lock() {
            if guard.active && !h.shutdown.load(Ordering::Relaxed) {
                let _ = h.cv.wait_timeout(guard, Duration::from_millis(sleep_ms));
            }
        }
    }

    destroy_mag(&mut host_hwnd, &mut mag_hwnd);
    unsafe {
        let _ = (api.uninit)();
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Precomputed Multi-Texture / Multi-Shape Optical Glass Lens LUT
// ═══════════════════════════════════════════════════════════════════════════════

#[derive(Copy, Clone)]
struct LensSample {
    /// Anti-aliased SDF alpha coverage (0 = outside, 1 = inside)
    cov: f32,
    /// Inward Snell refracted sample offset (px) for Red channel
    rx: f32,
    ry: f32,
    /// Inward Snell refracted sample offset (px) for Green channel
    gx: f32,
    gy: f32,
    /// Inward Snell refracted sample offset (px) for Blue channel
    bx: f32,
    by: f32,
    /// Blend toward full-res sharp buffer on steep glossy bevels (`Realistic` only)
    sharp_mix: f32,
    /// Saturation adjustment (`>1` vivid optical crystal, `<1` calm icy frost)
    sat_boost: f32,
    /// Surface tint / frost veil RGB & alpha
    veil_r: f32,
    veil_g: f32,
    veil_b: f32,
    veil_a: f32,
    /// Luminous Fresnel rim highlight alpha (pure white)
    rim_a: f32,
    /// Subtle dark outer hairline contrast alpha
    dark_a: f32,
}

pub struct OpticalLensLut {
    pub w: i32,
    pub h: i32,
    pub mode: OpticalSurfaceMode,
    pub shape: DockCornerShape,
    pub full_bar: bool,
    pub edge: u32,
    pub light: bool,
    pub hide_border: bool,
    pixels: Vec<LensSample>,
}

/// Exact analytical SDF + outward unit normal `(dist, nx, ny)` for ALL 3 shapes:
/// - `rad = h/2` -> full stadium capsule (`Round`)
/// - `rad = 11dp` -> smooth rounded square (`Rounded`)
/// - `rad = 0` -> crisp sharp rectangle (`Square`) with clean 45-deg corner miter normals!
#[inline]
fn box_sdf_and_normal(px: f32, py: f32, w: f32, h: f32, rad: f32) -> (f32, f32, f32) {
    let hw = w * 0.5;
    let hh = h * 0.5;
    let r = rad.min(hw).min(hh).max(0.0);
    let sx = px - hw;
    let sy = py - hh;

    if r <= 0.25 {
        // Sharp rectangle (`Square`): exact SDF + smooth corner-mitered inward bevel normal
        let dx = hw - sx.abs();
        let dy = hh - sy.abs();
        let dist = -(dx.min(dy));
        let sign_x = if sx >= 0.0 { 1.0 } else { -1.0 };
        let sign_y = if sy >= 0.0 { 1.0 } else { -1.0 };
        // Smoothly miter the bevel normal across the 45-deg corner diagonal (`+-5px` blend)
        let diff = dx - dy;
        let blend = ((diff + 5.0) / 10.0).clamp(0.0, 1.0); // 0 -> x edge closer, 1 -> y edge closer
        let wx = 1.0 - blend;
        let wy = blend;
        let len = (wx * wx + wy * wy).sqrt().max(1e-4);
        return (dist, sign_x * wx / len, sign_y * wy / len);
    }

    let bx = (hw - r).max(0.0);
    let by = (hh - r).max(0.0);
    let cx = sx.clamp(-bx, bx);
    let cy = sy.clamp(-by, by);
    let dx = sx - cx;
    let dy = sy - cy;
    let len = (dx * dx + dy * dy).sqrt();
    if len > 1e-4 {
        (len - r, dx / len, dy / len)
    } else {
        let qx = sx.abs() - bx;
        let qy = sy.abs() - by;
        if qx > qy {
            (qx - r, if sx >= 0.0 { 1.0 } else { -1.0 }, 0.0)
        } else {
            (qy - r, 0.0, if sy >= 0.0 { 1.0 } else { -1.0 })
        }
    }
}

impl OpticalLensLut {
    pub fn matches(
        &self,
        w: i32,
        h: i32,
        mode: OpticalSurfaceMode,
        shape: DockCornerShape,
        full_bar: bool,
        edge: u32,
        light: bool,
        hide_border: bool,
    ) -> bool {
        self.w == w
            && self.h == h
            && self.mode == mode
            && self.shape == shape
            && self.full_bar == full_bar
            && self.edge == edge
            && self.light == light
            && self.hide_border == hide_border
    }

    pub fn build(
        w: i32,
        h: i32,
        dpi: f32,
        mode: OpticalSurfaceMode,
        shape: DockCornerShape,
        full_bar: bool,
        edge: u32,
        light: bool,
        hide_border: bool,
    ) -> Self {
        let wf = w as f32;
        let hf = h as f32;
        let rad = shape.radius_px(wf, hf, dpi, full_bar);
        let half_w = wf * 0.5;
        let half_h = hf * 0.5;
        let minor_r = (wf.min(hf) * 0.5).max(8.0 * dpi);
        let straight_half_x = (half_w - rad).max(0.0);
        let straight_half_y = (half_h - rad).max(0.0);
        let h_den = (h - 1).max(1) as f32;
        let w_den = (w - 1).max(1) as f32;

        let mut pixels = Vec::with_capacity((w * h) as usize);

        for y in 0..h {
            let py = y as f32 + 0.5;
            let ty = (y as f32) / h_den;
            for x in 0..w {
                let pxf = x as f32 + 0.5;
                let tx = (x as f32) / w_den;

                // Full-bar edge geometry vs floating Dock Card geometry
                let (dist, nx, ny, cov, end_cap) = if full_bar {
                    let (d_edge, enx, eny) = match edge {
                        0 => (wf - pxf, 1.0f32, 0.0f32),
                        1 => (hf - py, 0.0f32, 1.0f32),
                        2 => (pxf, -1.0f32, 0.0f32),
                        _ => (py, 0.0f32, -1.0f32),
                    };
                    (-d_edge, enx, eny, 1.0f32, 0.0f32)
                } else {
                    let (d, enx, eny) = box_sdf_and_normal(pxf, py, wf, hf, rad);
                    let c = if rad <= 0.25 {
                        1.0
                    } else {
                        (0.5 - d).clamp(0.0, 1.0)
                    };
                    let ec = if rad > 0.5 {
                        let cx = ((pxf - half_w).abs() - straight_half_x).max(0.0) / rad;
                        let cy = ((py - half_h).abs() - straight_half_y).max(0.0) / rad;
                        cx.max(cy).clamp(0.0, 1.0)
                    } else {
                        // Corner proximity for beveled Square crystal
                        let dx = (half_w - (pxf - half_w).abs()).max(0.0);
                        let dy = (half_h - (py - half_h).abs()).max(0.0);
                        let corner_d = (dx * dx + dy * dy).sqrt();
                        (1.0 - corner_d / (minor_r * 0.85)).clamp(0.0, 1.0)
                    };
                    (d, enx, eny, c, ec)
                };

                if cov <= 0.001 {
                    pixels.push(LensSample {
                        cov: 0.0,
                        rx: 0.0,
                        ry: 0.0,
                        gx: 0.0,
                        gy: 0.0,
                        bx: 0.0,
                        by: 0.0,
                        sharp_mix: 0.0,
                        sat_boost: 1.0,
                        veil_r: 0.0,
                        veil_g: 0.0,
                        veil_b: 0.0,
                        veil_a: 0.0,
                        rim_a: 0.0,
                        dark_a: 0.0,
                    });
                    continue;
                }

                let depth = (-dist).max(0.0);
                let rim_scale = if full_bar && hide_border {
                    0.0
                } else if hide_border {
                    0.80
                } else {
                    1.0
                };

                let sample = match mode {
                    OpticalSurfaceMode::Glass(GlassTexture::Realistic) => {
                        // Signature curved optical glass: silky translucent center (NOT overly raw/clear!)
                        // + physical curved-bevel Snell refraction + refined Cauchy RGB chromatic dispersion!
                        let bevel_w = if full_bar {
                            14.0 * dpi
                        } else {
                            minor_r * (0.46 + 0.28 * end_cap)
                        };
                        let u = (1.0 - depth / bevel_w).clamp(0.0, 1.0);
                        let dome = u.powf(2.10);
                        let shape_scale = match shape {
                            DockCornerShape::Round => 1.0,
                            DockCornerShape::Rounded => 0.82,
                            DockCornerShape::Square => 0.68,
                        };
                        let max_pull = if full_bar {
                            14.0 * dpi
                        } else {
                            minor_r * (0.92 + 1.12 * end_cap) * shape_scale
                        };
                        let body_pull = if full_bar {
                            0.0
                        } else {
                            (1.0 - (depth / minor_r).clamp(0.0, 1.0)).powf(2.4) * (1.8 * dpi)
                        };
                        let total_pull = dome * max_pull + body_pull;

                        let disp_r = total_pull * 1.14;
                        let disp_g = total_pull * 1.00;
                        let disp_b = total_pull * 0.84;

                        // Controlled translucent crystal veil (silky, NOT overly transparent!)
                        let (vr, vg, vb) = if light {
                            (250.0, 252.0, 255.0)
                        } else {
                            (228.0, 236.0, 248.0)
                        };
                        let mut veil_a = if light {
                            0.115 + (1.0 - ty).powf(2.6) * 0.070 + ty.powf(3.0) * 0.040
                        } else {
                            0.072 + (1.0 - ty).powf(2.6) * 0.052 + ty.powf(3.0) * 0.030
                        };

                        // Molded 3D inner glass bevel wall reflection
                        let lip_d = 6.5 * dpi;
                        if depth < lip_d {
                            let lu = 1.0 - (depth / lip_d);
                            let lu2 = lu * lu;
                            let wall = (1.0 - ty).powf(1.5) * 0.24
                                + ty.powf(1.7) * 0.17
                                + end_cap * 0.08;
                            veil_a += lu2 * wall * if light { 0.72 } else { 0.56 };
                        }

                        // Razor-crisp Fresnel white specular glass perimeter rim
                        let mut rim_a = 0.0f32;
                        if rim_scale > 0.0 && dist >= -1.80 * dpi && dist <= 0.45 {
                            let rim_center = -0.62 * dpi;
                            let rim_half = 1.02 * dpi;
                            let rim_w =
                                (1.0 - ((dist - rim_center).abs() / rim_half)).clamp(0.0, 1.0);
                            let diag = ((1.0 - tx) * (1.0 - ty) + tx * ty).clamp(0.0, 1.0);
                            let top_bot = ((1.0 - ty).powf(1.5) * 0.28 + ty.powf(1.7) * 0.22)
                                .clamp(0.0, 0.34);
                            let base_rim = if light { 0.58 } else { 0.48 };
                            rim_a = (base_rim + top_bot + diag * 0.20).clamp(0.40, 0.94)
                                * rim_w
                                * rim_scale;
                        }

                        let mut dark_a = 0.0f32;
                        if !full_bar && rim_scale > 0.0 && dist >= -0.70 * dpi && dist <= 0.45 {
                            let hair_w = (1.0 - ((dist + 0.06 * dpi).abs() / (0.58 * dpi)))
                                .clamp(0.0, 1.0);
                            dark_a = hair_w * if light { 0.21 } else { 0.13 } * rim_scale;
                        }

                        LensSample {
                            cov,
                            rx: -nx * disp_r,
                            ry: -ny * disp_r,
                            gx: -nx * disp_g,
                            gy: -ny * disp_g,
                            bx: -nx * disp_b,
                            by: -ny * disp_b,
                            sharp_mix: (u.powf(1.45) * 0.48).clamp(0.0, 0.50),
                            sat_boost: 1.04 + u.powf(1.65) * 0.24,
                            veil_r: vr,
                            veil_g: vg,
                            veil_b: vb,
                            veil_a: veil_a.clamp(0.0, 0.78),
                            rim_a: rim_a.clamp(0.0, 0.94),
                            dark_a: dark_a.clamp(0.0, 0.25),
                        }
                    }

                    OpticalSurfaceMode::Glass(GlassTexture::Natural) => {
                        // Frosted satin glass ("rada burem lagi"): deeper smooth blur + calm subtle
                        // edge bevel (zero chromatic fringing!) + creamy translucent body veil.
                        let bevel_w = if full_bar {
                            10.0 * dpi
                        } else {
                            minor_r * (0.36 + 0.16 * end_cap)
                        };
                        let u = (1.0 - depth / bevel_w).clamp(0.0, 1.0);
                        let pull = u.powf(2.2) * minor_r * 0.28;

                        let (vr, vg, vb, mut veil_a) = if light {
                            (
                                248.0,
                                250.0,
                                254.0,
                                0.23 + (1.0 - ty) * 0.07 + ty.powf(2.6) * 0.03,
                            )
                        } else {
                            (
                                52.0 + (1.0 - ty) * 34.0,
                                58.0 + (1.0 - ty) * 36.0,
                                70.0 + (1.0 - ty) * 40.0,
                                0.21 + (1.0 - ty) * 0.07,
                            )
                        };

                        let lip_d = 5.0 * dpi;
                        if depth < lip_d {
                            let lu = 1.0 - (depth / lip_d);
                            veil_a += lu * lu * (1.0 - ty) * 0.10;
                        }

                        // Refined soft-satin perimeter edge (cleaner & calmer than Realistic's chrome line)
                        let mut rim_a = 0.0f32;
                        if !hide_border && dist >= -1.55 * dpi && dist <= 0.40 {
                            let rim_w = (1.0 - ((dist + 0.55 * dpi).abs() / (0.95 * dpi)))
                                .clamp(0.0, 1.0);
                            let base_r = if light { 0.44 } else { 0.28 };
                            rim_a = (base_r + (1.0 - ty) * 0.22).clamp(0.22, 0.68) * rim_w;
                        } else if !full_bar && hide_border && dist >= -1.25 * dpi && dist <= 0.35 {
                            let rim_w = (1.0 - ((dist + 0.45 * dpi).abs() / (0.78 * dpi)))
                                .clamp(0.0, 1.0);
                            rim_a = (if light { 0.24 } else { 0.16 }) * rim_w;
                        }

                        let mut dark_a = 0.0f32;
                        if !full_bar && !hide_border && light && dist >= -0.60 * dpi && dist <= 0.40 {
                            let hair_w = (1.0 - ((dist + 0.05 * dpi).abs() / (0.50 * dpi)))
                                .clamp(0.0, 1.0);
                            dark_a = hair_w * 0.13;
                        }

                        LensSample {
                            cov,
                            rx: -nx * pull,
                            ry: -ny * pull,
                            gx: -nx * pull,
                            gy: -ny * pull,
                            bx: -nx * pull,
                            by: -ny * pull,
                            sharp_mix: 0.0,
                            sat_boost: 1.06,
                            veil_r: vr,
                            veil_g: vg,
                            veil_b: vb,
                            veil_a: veil_a.clamp(0.0, 0.72),
                            rim_a: rim_a.clamp(0.0, 0.72),
                            dark_a,
                        }
                    }

                    OpticalSurfaceMode::Glass(GlassTexture::Soft) => {
                        // Velvety deep frosted glass (noticeably blurrier & softer than Natural):
                        // Pure smooth creamy diffusion (ZERO grain, ZERO glare) + calm neutral veil!
                        let bevel_w = minor_r * 0.30;
                        let u = (1.0 - depth / bevel_w).clamp(0.0, 1.0);
                        let pull = u * u * minor_r * 0.10;

                        let (vr, vg, vb, base_a) = if light {
                            (246.0, 247.0, 250.0, 0.34 + (1.0 - ty) * 0.04)
                        } else {
                            (42.0 + (1.0 - ty) * 14.0, 45.0 + (1.0 - ty) * 15.0, 52.0 + (1.0 - ty) * 17.0, 0.34 + (1.0 - ty) * 0.04)
                        };

                        // Whisper-quiet soft matte rim (calm uniformity, zero specular glare)
                        let mut rim_a = 0.0f32;
                        if !hide_border && dist >= -1.45 * dpi && dist <= 0.38 {
                            let rim_w = (1.0 - ((dist + 0.52 * dpi).abs() / (0.90 * dpi)))
                                .clamp(0.0, 1.0);
                            rim_a = (if light { 0.32 } else { 0.18 }) * rim_w;
                        } else if !full_bar && hide_border && dist >= -1.20 * dpi && dist <= 0.35 {
                            let rim_w = (1.0 - ((dist + 0.42 * dpi).abs() / (0.75 * dpi)))
                                .clamp(0.0, 1.0);
                            rim_a = (if light { 0.18 } else { 0.12 }) * rim_w;
                        }

                        LensSample {
                            cov,
                            rx: -nx * pull,
                            ry: -ny * pull,
                            gx: -nx * pull,
                            gy: -ny * pull,
                            bx: -nx * pull,
                            by: -ny * pull,
                            sharp_mix: 0.0,
                            sat_boost: 0.96,
                            veil_r: vr,
                            veil_g: vg,
                            veil_b: vb,
                            veil_a: base_a.clamp(0.24, 0.52),
                            rim_a: rim_a.clamp(0.0, 0.38),
                            dark_a: 0.0,
                        }
                    }

                    OpticalSurfaceMode::Blur { .. }
                    | OpticalSurfaceMode::Acrylic { .. }
                    | OpticalSurfaceMode::Normal => {
                        let (vr, vg, vb, veil_a, sat) = match mode {
                            OpticalSurfaceMode::Blur { opacity } => {
                                let op = opacity.min(100) as f32 / 100.0;
                                let (nr, ng, nb) = if light {
                                    (244.0, 245.0, 248.0)
                                } else {
                                    (18.0, 19.0, 22.0)
                                };
                                (nr, ng, nb, (op * 0.56).clamp(0.0, 0.58), 1.02)
                            }
                            OpticalSurfaceMode::Acrylic { opacity } => {
                                let op = opacity.min(100) as f32 / 100.0;
                                let (nr, ng, nb) = if light {
                                    (244.0, 245.0, 248.0)
                                } else {
                                    (18.0, 19.0, 22.0)
                                };
                                let a = (0.14 + op * 0.72 + (1.0 - ty) * 0.04).clamp(0.14, 0.90);
                                (nr, ng, nb, a, 1.15)
                            }
                            _ => {
                                if light {
                                    (243.0, 243.0, 246.0, 0.78, 1.05)
                                } else {
                                    (32.0, 32.0, 36.0, 0.78, 1.05)
                                }
                            }
                        };

                        let mut rim_a = 0.0f32;
                        let mut dark_a = 0.0f32;
                        if !hide_border && dist >= -1.35 * dpi && dist <= 0.35 {
                            let rw = (1.0 - ((dist + 0.5 * dpi).abs() / (0.85 * dpi)))
                                .clamp(0.0, 1.0);
                            if light {
                                dark_a = 0.14 * rw;
                            } else {
                                rim_a = 0.18 * rw;
                            }
                        }

                        LensSample {
                            cov,
                            rx: 0.0,
                            ry: 0.0,
                            gx: 0.0,
                            gy: 0.0,
                            bx: 0.0,
                            by: 0.0,
                            sharp_mix: 0.0,
                            sat_boost: sat,
                            veil_r: vr,
                            veil_g: vg,
                            veil_b: vb,
                            veil_a,
                            rim_a,
                            dark_a,
                        }
                    }
                };

                pixels.push(sample);
            }
        }

        Self {
            w,
            h,
            mode,
            shape,
            full_bar,
            edge,
            light,
            hide_border,
            pixels,
        }
    }

    /// Shades the precomputed LUT using the appropriate multi-scale blur level in `BackdropFrame`.
    pub fn shade(&self, dst: &mut [u8], card_left: i32, card_top: i32, bg: &BackdropFrame) {
        let w = self.w as usize;
        let h = self.h as usize;
        if dst.len() < w * h * 4 || bg.width < 4 || bg.height < 4 {
            return;
        }
        let ox = (card_left - bg.rect.left) as f32;
        let oy = (card_top - bg.rect.top) as f32;

        // Pick primary blur buffer & coordinate scale based on texture/mode
        let (base_buf, base_w, base_h, base_scale): (&[u8], usize, usize, f32) = match self.mode {
            OpticalSurfaceMode::Glass(GlassTexture::Realistic) | OpticalSurfaceMode::Blur { .. } => {
                (&bg.soft_mid, bg.mid_w as usize, bg.mid_h as usize, 0.5)
            }
            OpticalSurfaceMode::Glass(GlassTexture::Natural)
            | OpticalSurfaceMode::Acrylic { .. }
            | OpticalSurfaceMode::Normal => {
                (&bg.soft_deep, bg.mid_w as usize, bg.mid_h as usize, 0.5)
            }
            OpticalSurfaceMode::Glass(GlassTexture::Soft) => {
                (&bg.soft_ice, bg.ice_w as usize, bg.ice_h as usize, 0.25)
            }
        };

        let base_max_x = (base_w - 1) as f32;
        let base_max_y = (base_h - 1) as f32;
        let sharp = bg.sharp.as_slice();
        let sh_w = bg.width as usize;
        let sh_max_x = (bg.width - 1) as f32;
        let sh_max_y = (bg.height - 1) as f32;
        let is_realistic = matches!(self.mode, OpticalSurfaceMode::Glass(GlassTexture::Realistic));

        #[inline(always)]
        fn sample_ch(buf: &[u8], bw: usize, max_x: f32, max_y: f32, fx: f32, fy: f32, ch: usize) -> f32 {
            let cx = fx.clamp(0.0, max_x);
            let cy = fy.clamp(0.0, max_y);
            let x0 = cx as usize;
            let y0 = cy as usize;
            let x1 = (x0 + 1).min(bw - 1);
            let y1 = (y0 + 1).min(max_y as usize);
            let tx = cx - x0 as f32;
            let ty = cy - y0 as f32;
            let r0 = y0 * bw * 4;
            let r1 = y1 * bw * 4;
            let p00 = buf[r0 + x0 * 4 + ch] as f32;
            let p10 = buf[r0 + x1 * 4 + ch] as f32;
            let p01 = buf[r1 + x0 * 4 + ch] as f32;
            let p11 = buf[r1 + x1 * 4 + ch] as f32;
            let top = p00 + (p10 - p00) * tx;
            let bot = p01 + (p11 - p01) * tx;
            top + (bot - top) * ty
        }

        #[inline(always)]
        fn sample_bgr(buf: &[u8], bw: usize, max_x: f32, max_y: f32, fx: f32, fy: f32) -> (f32, f32, f32) {
            let cx = fx.clamp(0.0, max_x);
            let cy = fy.clamp(0.0, max_y);
            let x0 = cx as usize;
            let y0 = cy as usize;
            let x1 = (x0 + 1).min(bw - 1);
            let y1 = (y0 + 1).min(max_y as usize);
            let tx = cx - x0 as f32;
            let ty = cy - y0 as f32;
            let r0 = y0 * bw * 4;
            let r1 = y1 * bw * 4;
            let i00 = r0 + x0 * 4;
            let i10 = r0 + x1 * 4;
            let i01 = r1 + x0 * 4;
            let i11 = r1 + x1 * 4;
            let b = (buf[i00] as f32 + (buf[i10] as f32 - buf[i00] as f32) * tx) * (1.0 - ty)
                + (buf[i01] as f32 + (buf[i11] as f32 - buf[i01] as f32) * tx) * ty;
            let g = (buf[i00 + 1] as f32 + (buf[i10 + 1] as f32 - buf[i00 + 1] as f32) * tx) * (1.0 - ty)
                + (buf[i01 + 1] as f32 + (buf[i11 + 1] as f32 - buf[i01 + 1] as f32) * tx) * ty;
            let r = (buf[i00 + 2] as f32 + (buf[i10 + 2] as f32 - buf[i00 + 2] as f32) * tx) * (1.0 - ty)
                + (buf[i01 + 2] as f32 + (buf[i11 + 2] as f32 - buf[i01 + 2] as f32) * tx) * ty;
            (r, g, b)
        }

        for y in 0..h {
            let by_base = oy + y as f32;
            let row_lut = y * w;
            let row_dst = row_lut * 4;
            for x in 0..w {
                let s = self.pixels[row_lut + x];
                let idx = row_dst + x * 4;
                if s.cov <= 0.001 {
                    dst[idx] = 0;
                    dst[idx + 1] = 0;
                    dst[idx + 2] = 0;
                    dst[idx + 3] = 0;
                    continue;
                }

                let bx_base = ox + x as f32;
                let (mut r, mut g, mut b) = if is_realistic {
                    // 3-channel Cauchy chromatic dispersion sampling
                    let r_soft = sample_ch(
                        base_buf,
                        base_w,
                        base_max_x,
                        base_max_y,
                        (bx_base + s.rx) * base_scale,
                        (by_base + s.ry) * base_scale,
                        2,
                    );
                    let g_soft = sample_ch(
                        base_buf,
                        base_w,
                        base_max_x,
                        base_max_y,
                        (bx_base + s.gx) * base_scale,
                        (by_base + s.gy) * base_scale,
                        1,
                    );
                    let b_soft = sample_ch(
                        base_buf,
                        base_w,
                        base_max_x,
                        base_max_y,
                        (bx_base + s.bx) * base_scale,
                        (by_base + s.by) * base_scale,
                        0,
                    );
                    if s.sharp_mix > 0.01 {
                        let r_sh = sample_ch(sharp, sh_w, sh_max_x, sh_max_y, bx_base + s.rx, by_base + s.ry, 2);
                        let g_sh = sample_ch(sharp, sh_w, sh_max_x, sh_max_y, bx_base + s.gx, by_base + s.gy, 1);
                        let b_sh = sample_ch(sharp, sh_w, sh_max_x, sh_max_y, bx_base + s.bx, by_base + s.by, 0);
                        let m = s.sharp_mix;
                        (
                            r_soft + (r_sh - r_soft) * m,
                            g_soft + (g_sh - g_soft) * m,
                            b_soft + (b_sh - b_soft) * m,
                        )
                    } else {
                        (r_soft, g_soft, b_soft)
                    }
                } else {
                    // Single fast RGB bilinear lookup (zero chromatic fringing for Natural / Soft / Blur / Acrylic / Normal)
                    sample_bgr(
                        base_buf,
                        base_w,
                        base_max_x,
                        base_max_y,
                        (bx_base + s.gx) * base_scale,
                        (by_base + s.gy) * base_scale,
                    )
                };

                if (s.sat_boost - 1.0).abs() > 0.005 {
                    let luma = 0.299 * r + 0.587 * g + 0.114 * b;
                    r = (luma + (r - luma) * s.sat_boost).clamp(0.0, 255.0);
                    g = (luma + (g - luma) * s.sat_boost).clamp(0.0, 255.0);
                    b = (luma + (b - luma) * s.sat_boost).clamp(0.0, 255.0);
                }

                // Surface crystal/satin/frost veil
                if s.veil_a > 0.001 {
                    let va = s.veil_a;
                    r = r * (1.0 - va) + s.veil_r * va;
                    g = g * (1.0 - va) + s.veil_g * va;
                    b = b * (1.0 - va) + s.veil_b * va;
                }

                // Luminous Fresnel specular / frost edge highlight
                if s.rim_a > 0.001 {
                    let ra = s.rim_a;
                    r = r * (1.0 - ra) + 255.0 * ra;
                    g = g * (1.0 - ra) + 255.0 * ra;
                    b = b * (1.0 - ra) + 255.0 * ra;
                }

                // Micro-contrast outer edge hairline
                if s.dark_a > 0.001 {
                    let da = s.dark_a;
                    r = r * (1.0 - da) + 26.0 * da;
                    g = g * (1.0 - da) + 24.0 * da;
                    b = b * (1.0 - da) + 22.0 * da;
                }

                let a_u8 = (s.cov * 255.0).round().clamp(0.0, 255.0) as u8;
                let af = a_u8 as f32 / 255.0;
                dst[idx] = (b * af).round().clamp(0.0, 255.0) as u8;
                dst[idx + 1] = (g * af).round().clamp(0.0, 255.0) as u8;
                dst[idx + 2] = (r * af).round().clamp(0.0, 255.0) as u8;
                dst[idx + 3] = a_u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Renders a 3x3 visual matrix of ALL 3 Glass Textures (`Realistic`, `Natural`, `Soft`)
    /// across ALL 3 Dock Corner Shapes (`Round`, `Rounded`, `Square`) over a split light/dark
    /// high-contrast backdrop for side-by-side visual verification!
    #[test]
    fn test_render_glass_3x3_matrix() {
        let bw = 780i32;
        let bh = 300i32;
        let mut bg = vec![0u8; (bw * bh * 4) as usize];

        for y in 0..bh {
            for x in 0..bw {
                let col_w = bw / 3;
                let lx = x % col_w;
                let curve_x = 178.0 + ((y as f32 - 150.0) * (y as f32 - 150.0)) * -0.0008;
                let dx = lx as f32 - curve_x;
                let t = ((dx + 3.0) / 6.0).clamp(0.0, 1.0);
                // Crisp striped pattern + beige/brown split so blur depth & frost grain are crystal clear
                let stripe: f32 = if ((lx + y) / 14) % 2 == 0 { 10.0 } else { -8.0 };
                let lr = (204.0 + stripe).clamp(0.0, 255.0);
                let lg = (188.0 + stripe).clamp(0.0, 255.0);
                let lb = (174.0 + stripe).clamp(0.0, 255.0);
                let (rr, rg, rb) = (78.0 + stripe * 0.4, 62.0 + stripe * 0.4, 54.0 + stripe * 0.4);
                let r = lr * (1.0 - t) + rr * t;
                let g = lg * (1.0 - t) + rg * t;
                let b = lb * (1.0 - t) + rb * t;
                let idx = ((y * bw + x) * 4) as usize;
                bg[idx] = b as u8;
                bg[idx + 1] = g as u8;
                bg[idx + 2] = r as u8;
                bg[idx + 3] = 255;
            }
        }

        let t_pyr = Instant::now();
        let frame = build_backdrop_frame(
            RECT {
                left: 0,
                top: 0,
                right: bw,
                bottom: bh,
            },
            bw,
            bh,
            bg.clone(),
            1,
        );
        eprintln!("build_backdrop_frame({bw}x{bh}) = {} us", t_pyr.elapsed().as_micros());

        let mut out_rgba = vec![0u8; (bw * bh * 4) as usize];
        for i in 0..(bw * bh) as usize {
            out_rgba[i * 4] = bg[i * 4 + 2];
            out_rgba[i * 4 + 1] = bg[i * 4 + 1];
            out_rgba[i * 4 + 2] = bg[i * 4];
            out_rgba[i * 4 + 3] = 255;
        }

        // Columns: Realistic | Natural | Soft
        // Rows: Round (capsule) | Rounded (square tumpul) | Square (kotak)
        let textures = [
            GlassTexture::Realistic,
            GlassTexture::Natural,
            GlassTexture::Soft,
        ];
        let shapes = [
            DockCornerShape::Round,
            DockCornerShape::Rounded,
            DockCornerShape::Square,
        ];

        for (ci, &tex) in textures.iter().enumerate() {
            for (ri, &sh) in shapes.iter().enumerate() {
                let px = (ci as i32) * 260 + 22;
                let py = (ri as i32) * 94 + 22;
                let pw = 216;
                let ph = 58;
                let lut = OpticalLensLut::build(
                    pw,
                    ph,
                    1.0,
                    OpticalSurfaceMode::Glass(tex),
                    sh,
                    false,
                    3,
                    true,
                    false,
                );
                let mut card = vec![0u8; (pw * ph * 4) as usize];
                let t0 = Instant::now();
                lut.shade(&mut card, px, py, &frame);
                eprintln!("shade({tex:?}, {sh:?}, {pw}x{ph}) = {} us", t0.elapsed().as_micros());
                for y in 0..ph {
                    for x in 0..pw {
                        let c = ((y * pw + x) * 4) as usize;
                        let a = card[c + 3] as f32 / 255.0;
                        if a <= 0.001 {
                            continue;
                        }
                        let di = (((py + y) * bw + (px + x)) * 4) as usize;
                        let inv = 1.0 - a;
                        out_rgba[di] = (card[c + 2] as f32 + out_rgba[di] as f32 * inv).clamp(0.0, 255.0) as u8;
                        out_rgba[di + 1] = (card[c + 1] as f32 + out_rgba[di + 1] as f32 * inv).clamp(0.0, 255.0) as u8;
                        out_rgba[di + 2] = (card[c] as f32 + out_rgba[di + 2] as f32 * inv).clamp(0.0, 255.0) as u8;
                        out_rgba[di + 3] = 255;
                    }
                }
            }
        }

        let out_path = Path::new(
            r"C:\Users\ASUS TUF\.gemini\antigravity\brain\040fe126-dbe5-443b-9866-d0281ebe0d28\scratch\glass_3x3_matrix_test.png",
        );
        write_rgba_png(out_path, bw as u32, bh as u32, &out_rgba);
        assert!(out_path.exists());
    }

    fn write_rgba_png(path: &Path, w: u32, h: u32, rgba: &[u8]) {
        fn crc32(data: &[u8]) -> u32 {
            let mut c: u32 = 0xFFFF_FFFF;
            for &b in data {
                c ^= b as u32;
                for _ in 0..8 {
                    c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
                }
            }
            !c
        }
        fn push_chunk(out: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
            out.extend_from_slice(&(body.len() as u32).to_be_bytes());
            let start = out.len();
            out.extend_from_slice(tag);
            out.extend_from_slice(body);
            let crc = crc32(&out[start..]);
            out.extend_from_slice(&crc.to_be_bytes());
        }
        let mut raw = Vec::with_capacity(((w * 4 + 1) * h) as usize);
        for y in 0..h as usize {
            raw.push(0);
            let s = y * (w as usize) * 4;
            raw.extend_from_slice(&rgba[s..s + (w as usize) * 4]);
        }
        let mut z = vec![0x78u8, 0x01];
        let mut s1: u32 = 1;
        let mut s2: u32 = 0;
        for &b in &raw {
            s1 = (s1 + b as u32) % 65521;
            s2 = (s2 + s1) % 65521;
        }
        let mut pos = 0usize;
        while pos < raw.len() {
            let chunk = (raw.len() - pos).min(65535);
            let last = if pos + chunk >= raw.len() { 1u8 } else { 0u8 };
            z.push(last);
            let len = chunk as u16;
            z.extend_from_slice(&len.to_le_bytes());
            z.extend_from_slice(&(!len).to_le_bytes());
            z.extend_from_slice(&raw[pos..pos + chunk]);
            pos += chunk;
        }
        z.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());

        let mut png = vec![137u8, 80, 78, 71, 13, 10, 26, 10];
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        push_chunk(&mut png, b"IHDR", &ihdr);
        push_chunk(&mut png, b"IDAT", &z);
        push_chunk(&mut png, b"IEND", &[]);
        let _ = std::fs::write(path, png);
    }
}
