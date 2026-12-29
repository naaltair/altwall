use super::glass::{self, DockCornerShape, GlassTexture, OpticalLensLut, OpticalSurfaceMode};
use crate::core::startup::{is_windows_11_backdrop_supported, to_wide};
use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{BSTR, PCSTR, PCWSTR, PWSTR, VARIANT};
use windows::Win32::Foundation::{CloseHandle, BOOL, COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateCompatibleDC, CreateDIBSection, CreateRectRgn, DeleteDC, DeleteObject, GetDC,
    GetMonitorInfoW, MonitorFromWindow, ReleaseDC, SelectObject, SetWindowRgn, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HRGN,
    MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, RGN_OR,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{
    GetCurrentThread, OpenProcess, QueryFullProcessImageNameW, SetThreadPriority,
    PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, THREAD_PRIORITY_BELOW_NORMAL,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, TreeScope_Children, TreeScope_Descendants,
    UIA_AutomationIdPropertyId,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{
    IShellDispatch4, SHAppBarMessage, Shell, ShellExecuteW, ABM_GETSTATE, ABM_GETTASKBARPOS,
    ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BeginDeferWindowPos, CreateWindowExW, DefWindowProcW, DeferWindowPos, DestroyWindow,
    DispatchMessageW, EndDeferWindowPos, EnumWindows, FindWindowExW, FindWindowW, GetClassNameW,
    GetCursorPos, GetForegroundWindow, GetMessageW, GetWindow, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed, KillTimer,
    LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassExW, SendMessageTimeoutW, SetCursor,
    SetTimer, SetWindowPos, ShowWindow, SystemParametersInfoW, TranslateMessage,
    UpdateLayeredWindow, GWL_EXSTYLE, GWL_STYLE, GW_HWNDPREV, HTTRANSPARENT, IDC_HAND, MSG,
    SET_WINDOW_POS_FLAGS, SMTO_ABORTIFHUNG, SPI_SETWORKAREA, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNORMAL,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, ULW_ALPHA, WM_APP, WM_DISPLAYCHANGE, WM_ENDSESSION,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCALCSIZE, WM_NCHITTEST,
    WM_NULL, WM_POWERBROADCAST, WM_QUERYENDSESSION, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW,
    WS_CAPTION, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_MAXIMIZEBOX, WS_POPUP, WS_THICKFRAME,
};

const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const NOTIFY_FOR_THIS_SESSION: u32 = 0;
const PBT_APMSUSPEND: usize = 0x0004;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
const WTS_CONSOLE_CONNECT: usize = 0x1;
const WTS_CONSOLE_DISCONNECT: usize = 0x2;
const WTS_REMOTE_CONNECT: usize = 0x3;
const WTS_REMOTE_DISCONNECT: usize = 0x4;
const WTS_SESSION_LOCK: usize = 0x7;
const WTS_SESSION_UNLOCK: usize = 0x8;

type FnWtsRegisterSessionNotification = unsafe extern "system" fn(HWND, u32) -> BOOL;
type FnWtsUnRegisterSessionNotification = unsafe extern "system" fn(HWND) -> BOOL;

unsafe fn wts_register_session(hwnd: HWND, register: bool) {
    let wts = to_wide("wtsapi32.dll");
    let Ok(hmod) = LoadLibraryExW(PCWSTR(wts.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else {
        return;
    };
    if register {
        if let Some(p) = GetProcAddress(hmod, PCSTR(b"WTSRegisterSessionNotification\0".as_ptr())) {
            let f: FnWtsRegisterSessionNotification = std::mem::transmute(p);
            let _ = f(hwnd, NOTIFY_FOR_THIS_SESSION);
        }
    } else if let Some(p) = GetProcAddress(hmod, PCSTR(b"WTSUnRegisterSessionNotification\0".as_ptr())) {
        let f: FnWtsUnRegisterSessionNotification = std::mem::transmute(p);
        let _ = f(hwnd);
    }
}

const WM_DOCK_SYNC: u32 = WM_APP + 150;
const WM_DOCK_QUIT: u32 = WM_APP + 151;
const WM_DOCK_SLIDE_SYNC: u32 = WM_APP + 152;
const WM_DOCK_GLASS_FRAME: u32 = WM_APP + 153;
const TIMER_POLL: usize = 1;
const TIMER_ANIM: usize = 2;
const TIMER_SLIDE: usize = 3;
const TIMER_UTIL_ANIM: usize = 4;
/// Win32 SWP_NOSENDCHANGING: moves Shell_TrayWnd cleanly without triggering Explorer's snap-back
/// and WITHOUT mutating SPI_SETWORKAREA (so maximized apps never shrink & desktop icons never scramble!).
const SWP_NOSENDCHANGING: SET_WINDOW_POS_FLAGS = SET_WINDOW_POS_FLAGS(0x0400);
const DOCK_LIFT_DIP: f32 = 12.0;
const DOCK_EXPAND_V_DIP: f32 = 4.0;
const DOCK_WORK_GAP_DIP: f32 = 6.0;
const DOCK_PAD_X_APPS_DIP: f32 = 16.0;
const DOCK_PAD_X_TRAY_DIP: f32 = 13.0;
const DOCK_EDGE_MARGIN_DIP: f32 = 10.0;

const DWMWA_TRANSITIONS_FORCEDISABLED: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(3);
const DWMWA_EXTENDED_FRAME_BOUNDS: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(9);
const DWMWA_CLOAKED: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(14);
const DWMWA_WINDOW_CORNER_PREFERENCE: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(33);

const DWMWCP_DONOTROUND: u32 = 1;
const DWMWCP_ROUND: u32 = 2;

const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_DISABLED: u32 = 0;
const ACCENT_ENABLE_BLURBEHIND: u32 = 3;

#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DockVisual {
    pub active: bool,
    /// When `true`, renders a single edge-to-edge full taskbar bar behind `Shell_TrayWnd`.
    /// When `false`, renders up to 3 floating Dock Cards (Widgets + Apps + System Tray).
    pub full_bar: bool,
    pub style: String,         // "normal" | "blur" | "acrylic" | "glass" | "solid"
    pub glass_texture: String, // Visual glass texture: "realistic" | "natural" | "soft"
    pub opacity: u8,           // 0..100
    pub is_light_surface: bool,
    pub hide_border: bool,
    /// Smooth slide-down Auto-Hide (owned by TAP subclass on Win11; locked high-FPS by dock.rs!)
    pub dock_autohide: bool,
    /// Floating Dock corner shape: "round" (capsule) | "rounded" (square tumpul) | "square" (kotak)
    pub dock_shape: String,
    /// Target Dock animation FPS (0 = Auto/VSync ~120-144Hz, or 30/60/90/120/144)
    pub dock_fps: u16,
    /// True when Windows 11 XAML TAP is attached and owns Shell_TrayWnd's zero-blink lift/slide position
    pub tap_owns_lift: bool,
}

#[inline]
fn dock_corner_shape(vis: &DockVisual) -> DockCornerShape {
    DockCornerShape::from_str(&vis.dock_shape)
}

#[inline]
fn optical_mode_for(vis: &DockVisual) -> Option<OpticalSurfaceMode> {
    if vis.style == "glass" {
        return Some(OpticalSurfaceMode::Glass(GlassTexture::from_str(&vis.glass_texture)));
    }
    // For capsule (`Round`) Dock cards, Blur / Acrylic / Normal also use our real-time
    // multi-scale optical blur so full-capsule corners never show DWM's 8px rectangular blur edge!
    if !vis.full_bar && dock_corner_shape(vis) == DockCornerShape::Round {
        return match vis.style.as_str() {
            "blur" => Some(OpticalSurfaceMode::Blur { opacity: vis.opacity }),
            "acrylic" => Some(OpticalSurfaceMode::Acrylic { opacity: vis.opacity }),
            "normal" => Some(OpticalSurfaceMode::Normal),
            _ => None,
        };
    }
    None
}

impl Default for DockVisual {
    fn default() -> Self {
        Self {
            active: false,
            full_bar: false,
            style: "glass".to_string(),
            glass_texture: "realistic".to_string(),
            opacity: 36,
            is_light_surface: false,
            hide_border: false,
            dock_autohide: false,
            dock_shape: "round".to_string(),
            dock_fps: 0,
            tap_owns_lift: false,
        }
    }
}

fn dock_anim_timer_ms(dock_fps: u16) -> u32 {
    if dock_fps == 0 {
        8
    } else {
        (1000u32 / (dock_fps.clamp(15, 240) as u32)).clamp(7, 66)
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
struct PillRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl PillRect {
    fn width(self) -> i32 {
        (self.right - self.left).max(0)
    }
    fn height(self) -> i32 {
        (self.bottom - self.top).max(0)
    }
    fn valid(self) -> bool {
        self.width() >= 18 && self.height() >= 18
    }
}

struct DockManagerHandle {
    ctrl_hwnd: Mutex<isize>,
    desired: Arc<Mutex<DockVisual>>,
    started: Mutex<bool>,
}

static DOCK_MGR: OnceLock<DockManagerHandle> = OnceLock::new();
static DOCK_HI_RES: AtomicBool = AtomicBool::new(false);

type FnTimePeriod = unsafe extern "system" fn(u32) -> u32;

unsafe fn set_dock_hi_res(enable: bool) {
    if DOCK_HI_RES.swap(enable, Ordering::SeqCst) == enable {
        return;
    }
    let mm_mod = to_wide("winmm.dll");
    let Ok(hmod) = LoadLibraryExW(PCWSTR(mm_mod.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
    else {
        return;
    };
    let sym: &[u8] = if enable {
        b"timeBeginPeriod\0"
    } else {
        b"timeEndPeriod\0"
    };
    if let Some(proc_addr) = GetProcAddress(hmod, PCSTR(sym.as_ptr())) {
        let f: FnTimePeriod = std::mem::transmute(proc_addr);
        let _ = f(1);
    }
}

fn mgr() -> &'static DockManagerHandle {
    DOCK_MGR.get_or_init(|| DockManagerHandle {
        ctrl_hwnd: Mutex::new(0),
        desired: Arc::new(Mutex::new(DockVisual::default())),
        started: Mutex::new(false),
    })
}

pub fn update_dock(vis: DockVisual) {
    let m = mgr();
    let changed = if let Ok(mut d) = m.desired.lock() {
        if *d == vis {
            false
        } else {
            *d = vis.clone();
            true
        }
    } else {
        true
    };
    if !changed {
        return;
    }
    if vis.active {
        ensure_dock_thread();
    }
    if let Ok(h) = m.ctrl_hwnd.lock() {
        if *h != 0 {
            unsafe {
                let _ = PostMessageW(HWND(*h as *mut _), WM_DOCK_SYNC, WPARAM(0), LPARAM(0));
            }
        }
    }
}

pub fn hide_dock() {
    update_dock(DockVisual::default());
}

pub fn shutdown_dock() {
    let m = mgr();
    if let Ok(mut d) = m.desired.lock() {
        d.active = false;
    }
    if let Ok(mut h) = m.ctrl_hwnd.lock() {
        if *h != 0 {
            let hwnd = HWND(*h as *mut _);
            *h = 0;
            unsafe {
                let _ = PostMessageW(hwnd, WM_DOCK_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }
    if let Ok(mut s) = m.started.lock() {
        *s = false;
    }
    glass::shutdown_optical_capture();
    // Synchronously ensure Shell_TrayWnd is restored cleanly before process exit
    unsafe {
        restore_taskbar_to_edge_now();
    }
}

fn ensure_dock_thread() {
    let m = mgr();
    if let Ok(mut started) = m.started.lock() {
        if *started {
            return;
        }
        *started = true;
    }
    let desired_arc = m.desired.clone();
    thread::Builder::new()
        .name("altwall-dock".to_string())
        .spawn(move || {
            run_dock_thread(desired_arc);
        })
        .ok();
}

#[derive(Copy, Clone)]
struct CardSlot {
    hwnd: HWND,
    visible: bool,
    cur: PillRect,
    cur_f: [f32; 4], // smooth float coordinates [l, t, r, b] for silky sub-pixel resizing
    target: PillRect,
    has_target: bool,
}

#[derive(Copy, Clone)]
struct UtilDockSlot {
    hwnd: HWND,
    visible: bool,
    rect: PillRect,
    tray_idx: usize,
    native_tray_rect: PillRect,
    expanded: bool,
    expand_t: f32,
    hover_idx: i8,   // -1=none, 0=Task Manager, 1=Taskbar Settings, 2=Toggle Arrow (< / >), 3=Home (Show Desktop)
    pressed_idx: i8, // -1=none, 0, 1, 2, or 3
    scales: [f32; 4],
    animating: bool,
    last_anim: Option<Instant>,
}

struct DockThreadState {
    ctrl_hwnd: HWND,
    desired_arc: Arc<Mutex<DockVisual>>,
    vis: DockVisual,
    cards: [CardSlot; 3], // Up to 3 floating native cards: Widgets (if active) + Apps + System Tray (or 1 Full Bar)
    util: UtilDockSlot,   // Transparent clickable utility drawer embedded on the left of the Right Dock card!
    last_tb_hwnd: HWND,
    last_tb_rc: RECT,
    last_mon_rc: RECT,
    last_edge: u32, // 0=left, 1=top, 2=right, 3=bottom
    last_dpi_scale: f32,
    taskbar_lifted: bool,
    rgn_applied: bool,
    last_rgn_pills: Vec<PillRect>,
    pending_jump: Option<Vec<PillRect>>, // 2-frame debounce preventing transient click widen glitches!
    tray_stable_since: Option<(PillRect, Instant)>, // Debounces transient System Tray chevron rotation / clock jitter!
    uia: Option<IUIAutomation>,
    win11: bool,
    animating: bool,
    last_anim_at: Option<Instant>,
    slide_tracking: bool,
    slide_idle_ticks: u8,
    poll_interval_ms: u32,
    poll_tick: u32,
    empty_uia_streak: u8,
    work_area_applied: bool,
    pending_repaint: bool,
    work_area_last_target: RECT,
    work_area_mon_rc: RECT,
    work_area_native_rc: RECT,
    work_area_paused: bool, // True during Sleep / Lock / Shutdown so Explorer ALWAYS sees native rcWork!
    display_change_until: Option<Instant>,
    last_tap_slide_at: Option<Instant>,
    cached_appbar_at: Option<Instant>,
    cached_win_auto_hide: bool,
    cached_edge: u32,
    natural_luts: [Option<OpticalLensLut>; 4],
    last_glass_seq: u64,
}

thread_local! {
    static DOCK_ST: RefCell<Option<DockThreadState>> = const { RefCell::new(None) };
}

fn run_dock_thread(desired_arc: Arc<Mutex<DockVisual>>) {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let win11 = is_windows_11_backdrop_supported();

        let ctrl_cls = to_wide("altwallDockCtrl");
        let wc_ctrl = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(ctrl_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(ctrl_cls.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc_ctrl);

        let card_cls = to_wide("altwallDockCard");
        let wc_card = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(card_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(card_cls.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc_card);

        let util_cls = to_wide("altwallUtilDock");
        let wc_util = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(util_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(util_cls.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc_util);

        let Ok(ctrl_hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            PCWSTR(ctrl_cls.as_ptr()),
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            HWND::default(),
            None,
            hinst,
            None,
        ) else {
            return;
        };

        let mut cards = [CardSlot {
            hwnd: HWND::default(),
            visible: false,
            cur: PillRect::default(),
            cur_f: [0.0; 4],
            target: PillRect::default(),
            has_target: false,
        }; 3];

        // WS_EX_LAYERED + UpdateLayeredWindow + ACCENT_ENABLE_BLURBEHIND + DWMWCP_ROUND:
        // Proven on Windows 11 26H2 to produce crystal-clear real-time GPU Gaussian blur +
        // 32-bit premultiplied Optical Glass vertical sheen + specular crystal rim +
        // hardware-clipped rounded corners + soft native drop shadow (ZERO milky opaque white wash!).
        let card_ex = WS_EX_TOPMOST
            | WS_EX_TOOLWINDOW
            | WS_EX_NOACTIVATE
            | WS_EX_TRANSPARENT
            | WS_EX_LAYERED;

        for slot in &mut cards {
            if let Ok(ch) = CreateWindowExW(
                card_ex,
                PCWSTR(card_cls.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                -2000,
                -2000,
                100,
                40,
                HWND::default(),
                None,
                hinst,
                None,
            ) {
                if win11 {
                    let no_anim: u32 = 1;
                    let _ = DwmSetWindowAttribute(
                        ch,
                        DWMWA_TRANSITIONS_FORCEDISABLED,
                        &no_anim as *const u32 as *const _,
                        size_of::<u32>() as u32,
                    );
                }
                slot.hwnd = ch;
            }
        }

        // Clickable Utility Dock Card ([Task Manager | Taskbar Settings]) — NO WS_EX_TRANSPARENT!
        let util_ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED;
        let util_hwnd = CreateWindowExW(
            util_ex,
            PCWSTR(util_cls.as_ptr()),
            PCWSTR::null(),
            WS_POPUP,
            -2000,
            -2000,
            98,
            56,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .unwrap_or_default();
        if win11 && !util_hwnd.0.is_null() {
            let no_anim: u32 = 1;
            let _ = DwmSetWindowAttribute(
                util_hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                &no_anim as *const u32 as *const _,
                size_of::<u32>() as u32,
            );
        }

        let uia: Option<IUIAutomation> =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok();
        let initial_vis = desired_arc
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();

        if let Ok(mut h) = mgr().ctrl_hwnd.lock() {
            *h = ctrl_hwnd.0 as isize;
        }

        DOCK_ST.with(|cell| {
            *cell.borrow_mut() = Some(DockThreadState {
                ctrl_hwnd,
                desired_arc,
                vis: initial_vis,
                cards,
                util: UtilDockSlot {
                    hwnd: util_hwnd,
                    visible: false,
                    rect: PillRect::default(),
                    tray_idx: 1,
                    native_tray_rect: PillRect::default(),
                    expanded: false,
                    expand_t: 0.0,
                    hover_idx: -1,
                    pressed_idx: -1,
                    scales: [1.0, 1.0, 1.0, 1.0],
                    animating: false,
                    last_anim: None,
                },
                last_tb_hwnd: HWND::default(),
                last_tb_rc: RECT::default(),
                last_mon_rc: RECT::default(),
                last_edge: 3,
                last_dpi_scale: 1.0,
                taskbar_lifted: false,
                rgn_applied: false,
                last_rgn_pills: Vec::new(),
                pending_jump: None,
                tray_stable_since: None,
                uia,
                win11,
                animating: false,
                last_anim_at: None,
                slide_tracking: false,
                slide_idle_ticks: 0,
                poll_interval_ms: 150,
                poll_tick: 0,
                empty_uia_streak: 0,
                work_area_applied: false,
                pending_repaint: false,
                work_area_last_target: RECT::default(),
                work_area_mon_rc: RECT::default(),
                work_area_native_rc: RECT::default(),
                work_area_paused: false,
                // Let startup shell layout settle cleanly before setting Dock work area!
                display_change_until: Some(Instant::now() + Duration::from_millis(450)),
                last_tap_slide_at: None,
                cached_appbar_at: None,
                cached_win_auto_hide: false,
                cached_edge: 3,
                natural_luts: [None, None, None, None],
                last_glass_seq: 0,
            });
        });

        // Subscribe to Lock/Unlock session notifications so native rcWork is ALWAYS restored
        // in 0ms before Sleep, Lock, Display Change, or Shutdown (zero Desktop icon scrambling!).
        wts_register_session(ctrl_hwnd, true);

        let _ = SetTimer(ctrl_hwnd, TIMER_POLL, 150, None);
        let _ = PostMessageW(ctrl_hwnd, WM_DOCK_SYNC, WPARAM(0), LPARAM(0));

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        wts_register_session(ctrl_hwnd, false);
        set_dock_hi_res(false);
        DOCK_ST.with(|cell| {
            if let Some(st) = cell.borrow_mut().take() {
                for c in st.cards {
                    if !c.hwnd.0.is_null() {
                        let _ = DestroyWindow(c.hwnd);
                    }
                }
                if !st.util.hwnd.0.is_null() {
                    let _ = DestroyWindow(st.util.hwnd);
                }
                let _ = DestroyWindow(st.ctrl_hwnd);
            }
        });
    }
}

unsafe extern "system" fn ctrl_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_DOCK_SYNC => {
            DOCK_ST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        let next_vis = st
                            .desired_arc
                            .lock()
                            .map(|g| g.clone())
                            .unwrap_or_default();
                        let mode_changed = next_vis.full_bar != st.vis.full_bar;
                        let backdrop_changed = next_vis.style != st.vis.style
                            || next_vis.glass_texture != st.vis.glass_texture
                            || next_vis.dock_shape != st.vis.dock_shape
                            || mode_changed;
                        let style_changed = backdrop_changed
                            || next_vis.opacity != st.vis.opacity
                            || next_vis.is_light_surface != st.vis.is_light_surface
                            || next_vis.hide_border != st.vis.hide_border;
                        st.vis = next_vis;
                        if mode_changed {
                            // Snap cleanly when switching between Full-Bar and 3-Card Dock mode
                            for slot in &mut st.cards {
                                slot.cur = PillRect::default();
                            }
                            st.tray_stable_since = None;
                        }
                        // When Win11 TAP owns slide/lift, TAP pushes every slide frame via WM_DOCK_SLIDE_SYNC
                        // (<0.05ms), so dock.rs only needs a gentle 300ms watchdog poll (0% Explorer spam!).
                        let desired_poll = if st.vis.active && !st.vis.full_bar && st.vis.dock_autohide && !st.vis.tap_owns_lift {
                            45
                        } else if st.vis.tap_owns_lift {
                            300
                        } else {
                            200
                        };
                        if st.poll_interval_ms != desired_poll {
                            st.poll_interval_ms = desired_poll;
                            let _ = SetTimer(st.ctrl_hwnd, TIMER_POLL, desired_poll, None);
                        }
                        st.cached_appbar_at = None;
                        // Only re-apply DWM blur/corner attributes when style/texture/mode actually
                        // changes — never tear down DWM blur on an Auto White<->Black text flip!
                        if backdrop_changed {
                            apply_card_backdrop_attrs(st);
                        }
                        if style_changed {
                            st.pending_repaint = true;
                        }
                        // If Auto-Hide Dock is currently hidden offscreen, defer UpdateLayeredWindow
                        // until TAP starts rising (shift_cards_to_tb_rect paints on frame 0!).
                        let any_vis = st.cards.iter().any(|c| c.visible);
                        let defer_hidden_repaint =
                            style_changed && !backdrop_changed && !mode_changed && st.vis.dock_autohide && !any_vis;
                        if !defer_hidden_repaint {
                            poll_and_update_layout(st, style_changed || !any_vis);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_DOCK_QUIT => {
            DOCK_ST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        let _ = KillTimer(st.ctrl_hwnd, TIMER_POLL);
                        let _ = KillTimer(st.ctrl_hwnd, TIMER_ANIM);
                        let _ = KillTimer(st.ctrl_hwnd, TIMER_SLIDE);
                        let _ = KillTimer(st.ctrl_hwnd, TIMER_UTIL_ANIM);
                        st.slide_tracking = false;
                        st.util.animating = false;
                        set_dock_hi_res(false);
                        glass::shutdown_optical_capture();
                        hide_all_cards(st, true);
                    }
                }
            });
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_DOCK_GLASS_FRAME => {
            let seq = wparam.0 as u64;
            DOCK_ST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        if st.vis.active && optical_mode_for(&st.vis).is_some() && seq > st.last_glass_seq {
                            st.last_glass_seq = seq;
                            repaint_visible_optical_cards(st);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_DOCK_SLIDE_SYNC => {
            // Instant <0.05ms lockstep push from altwall_tap.dll on every 120fps slide frame!
            DOCK_ST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        if !st.vis.active || st.vis.full_bar || st.last_tb_hwnd.0.is_null() {
                            return;
                        }
                        let tb_w = st.last_tb_rc.right - st.last_tb_rc.left;
                        let tb_h = st.last_tb_rc.bottom - st.last_tb_rc.top;
                        if tb_w <= 16 || tb_h <= 16 {
                            return;
                        }
                        let tx = wparam.0 as isize as i32;
                        let ty = lparam.0 as i32;
                        let new_tb_rc = RECT {
                            left: tx,
                            top: ty,
                            right: tx + tb_w,
                            bottom: ty + tb_h,
                        };
                        st.last_tb_rc = new_tb_rc;
                        st.last_tap_slide_at = Some(Instant::now());
                        if st.slide_tracking {
                            let _ = KillTimer(st.ctrl_hwnd, TIMER_SLIDE);
                            st.slide_tracking = false;
                        }
                        let tb_hwnd = st.last_tb_hwnd;
                        let edge = st.last_edge;
                        let mon_rc = st.last_mon_rc;
                        let dpi_scale = st.last_dpi_scale;
                        shift_cards_to_tb_rect(st, tb_hwnd, edge, new_tb_rc, mon_rc, dpi_scale);
                    }
                }
            });
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            DOCK_ST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        // Restore native rcWork immediately in 0ms before Explorer reflows Desktop icons!
                        restore_native_work_area_fast(st);
                        st.work_area_mon_rc = RECT::default();
                        st.cached_appbar_at = None;
                        st.display_change_until = Some(Instant::now() + Duration::from_millis(1200));
                    }
                }
            });
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            let ev = wparam.0;
            DOCK_ST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        if ev == PBT_APMSUSPEND {
                            st.work_area_paused = true;
                            glass::pause_optical_capture();
                            restore_native_work_area_fast(st);
                        } else if ev == PBT_APMRESUMEAUTOMATIC || ev == PBT_APMRESUMESUSPEND {
                            st.work_area_paused = false;
                            st.display_change_until = Some(Instant::now() + Duration::from_millis(2000));
                        }
                    }
                }
            });
            LRESULT(1)
        }
        WM_WTSSESSION_CHANGE => {
            let ev = wparam.0;
            DOCK_ST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        if ev == WTS_SESSION_LOCK
                            || ev == WTS_CONSOLE_DISCONNECT
                            || ev == WTS_REMOTE_DISCONNECT
                        {
                            st.work_area_paused = true;
                            glass::pause_optical_capture();
                            restore_native_work_area_fast(st);
                        } else if ev == WTS_SESSION_UNLOCK
                            || ev == WTS_CONSOLE_CONNECT
                            || ev == WTS_REMOTE_CONNECT
                        {
                            st.work_area_paused = false;
                            st.display_change_until = Some(Instant::now() + Duration::from_millis(2000));
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_QUERYENDSESSION | WM_ENDSESSION => {
            DOCK_ST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        st.work_area_paused = true;
                        restore_native_work_area_fast(st);
                    }
                }
            });
            LRESULT(1)
        }
        WM_TIMER => {
            DOCK_ST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        match wparam.0 {
                            TIMER_POLL => poll_and_update_layout(st, false),
                            TIMER_ANIM => step_animation(st),
                            TIMER_SLIDE => tick_slide_follow(st),
                            TIMER_UTIL_ANIM => step_util_animation(st),
                            _ => {}
                        }
                    }
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn card_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCCALCSIZE => LRESULT(0),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_ERASEBKGND => LRESULT(1),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

const UTIL_HOME_W_DIP: f32 = 34.0;
const UTIL_TOGGLE_W_DIP: f32 = 24.0;
const UTIL_DRAWER_EXTRA_DIP: f32 = 76.0;
const UTIL_RIGHT_OVERLAP_DIP: f32 = 3.0;

fn util_hit_button(
    local_x: i32,
    local_y: i32,
    w: i32,
    h: i32,
    is_vertical: bool,
    dpi: f32,
    expand_t: f32,
) -> i8 {
    if local_x < 0 || local_y < 0 || local_x >= w || local_y >= h {
        return -1;
    }
    let main_pos = if is_vertical { local_y } else { local_x };
    let main_len = if is_vertical { h } else { w };
    let home_zone = ((UTIL_HOME_W_DIP + UTIL_RIGHT_OVERLAP_DIP) * dpi).round() as i32;
    let home_start = (main_len - home_zone).max(0);
    if main_pos >= home_start {
        return 3; // Home (Show Desktop) — always visible right before tray!
    }
    let toggle_zone = (UTIL_TOGGLE_W_DIP * dpi).round() as i32;
    let toggle_start = (home_start - toggle_zone).max(0);
    if expand_t < 0.55 || main_pos >= toggle_start {
        return 2; // Toggle arrow (< / >) immediately left of Home
    }
    let icons_mid = toggle_start / 2;
    if main_pos < icons_mid {
        0 // Task Manager
    } else {
        1 // Taskbar Settings
    }
}

unsafe fn launch_util_action(idx: i8) {
    let op = to_wide("open");
    match idx {
        0 => {
            let file = to_wide("taskmgr.exe");
            let _ = ShellExecuteW(
                HWND::default(),
                PCWSTR(op.as_ptr()),
                PCWSTR(file.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
        1 => {
            let uri = to_wide("ms-settings:taskbar");
            let _ = ShellExecuteW(
                HWND::default(),
                PCWSTR(op.as_ptr()),
                PCWSTR(uri.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
        3 => {
            // Native Windows Show Desktop / Toggle Desktop (identical to taskbar Show Desktop button!)
            if let Ok(sh) = CoCreateInstance::<_, IShellDispatch4>(&Shell, None, CLSCTX_INPROC_SERVER) {
                let _ = sh.ToggleDesktop();
            }
        }
        _ => {}
    }
}

unsafe extern "system" fn util_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCCALCSIZE => LRESULT(0),
        WM_ERASEBKGND => LRESULT(1),
        WM_SETCURSOR => {
            if let Ok(hc) = LoadCursorW(None, IDC_HAND) {
                SetCursor(hc);
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let lx = (lparam.0 & 0xFFFF) as i16 as i32;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            DOCK_ST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        let is_v = st.last_edge == 0 || st.last_edge == 2;
                        let hit = util_hit_button(
                            lx,
                            ly,
                            st.util.rect.width(),
                            st.util.rect.height(),
                            is_v,
                            st.last_dpi_scale,
                            st.util.expand_t,
                        );
                        if hit != st.util.hover_idx {
                            st.util.hover_idx = hit;
                            ensure_util_anim_timer(st);
                        } else if hit >= 0 && !st.util.animating {
                            ensure_util_anim_timer(st);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let lx = (lparam.0 & 0xFFFF) as i16 as i32;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            DOCK_ST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        let is_v = st.last_edge == 0 || st.last_edge == 2;
                        st.util.pressed_idx = util_hit_button(
                            lx,
                            ly,
                            st.util.rect.width(),
                            st.util.rect.height(),
                            is_v,
                            st.last_dpi_scale,
                            st.util.expand_t,
                        );
                        render_util_dock(st, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let lx = (lparam.0 & 0xFFFF) as i16 as i32;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut fire = -1i8;
            DOCK_ST.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        let is_v = st.last_edge == 0 || st.last_edge == 2;
                        let hit = util_hit_button(
                            lx,
                            ly,
                            st.util.rect.width(),
                            st.util.rect.height(),
                            is_v,
                            st.last_dpi_scale,
                            st.util.expand_t,
                        );
                        if hit >= 0 && hit == st.util.pressed_idx {
                            fire = hit;
                        }
                        st.util.pressed_idx = -1;
                        if fire == 2 {
                            st.util.expanded = !st.util.expanded;
                            ensure_util_anim_timer(st);
                        } else if fire == 0 || fire == 1 || (fire == 3 && st.util.expanded) {
                            st.util.expanded = false;
                            ensure_util_anim_timer(st);
                        }
                        render_util_dock(st, false);
                    }
                }
            });
            if fire == 0 || fire == 1 || fire == 3 {
                launch_util_action(fire);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn ensure_util_anim_timer(st: &mut DockThreadState) {
    if !st.util.animating {
        st.util.animating = true;
        st.util.last_anim = Some(Instant::now());
        set_dock_hi_res(true);
        let _ = SetTimer(st.ctrl_hwnd, TIMER_UTIL_ANIM, dock_anim_timer_ms(st.vis.dock_fps), None);
    }
}

unsafe fn step_util_animation(st: &mut DockThreadState) {
    if !st.util.visible {
        let _ = KillTimer(st.ctrl_hwnd, TIMER_UTIL_ANIM);
        st.util.animating = false;
        st.util.hover_idx = -1;
        st.util.pressed_idx = -1;
        st.util.scales = [1.0, 1.0, 1.0, 1.0];
        if !st.animating && !st.slide_tracking {
            set_dock_hi_res(false);
        }
        return;
    }
    let mut cur = POINT::default();
    if GetCursorPos(&mut cur).is_ok() {
        let r = st.util.rect;
        if cur.x < r.left || cur.x >= r.right || cur.y < r.top || cur.y >= r.bottom {
            st.util.hover_idx = -1;
            st.util.pressed_idx = -1;
        } else {
            let is_v = st.last_edge == 0 || st.last_edge == 2;
            st.util.hover_idx = util_hit_button(
                cur.x - r.left,
                cur.y - r.top,
                r.width(),
                r.height(),
                is_v,
                st.last_dpi_scale,
                st.util.expand_t,
            );
        }
    }
    let now = Instant::now();
    let dt = st
        .util
        .last_anim
        .replace(now)
        .map(|t| now.duration_since(t).as_secs_f32().clamp(0.004, 0.05))
        .unwrap_or(0.012);
    let alpha = 1.0 - (-22.0 * dt).exp();
    let exp_alpha = 1.0 - (-20.0 * dt).exp();
    let mut still = st.util.hover_idx >= 0;
    let mut dirty = false;

    // 1. Animate drawer expand_t (0.0 collapsed <-> 1.0 expanded)
    let exp_tgt = if st.util.expanded { 1.0f32 } else { 0.0f32 };
    let prev_exp = st.util.expand_t;
    let next_exp = prev_exp + (exp_tgt - prev_exp) * exp_alpha;
    let final_exp = if (exp_tgt - next_exp).abs() < 0.004 {
        exp_tgt
    } else {
        still = true;
        next_exp
    };
    let exp_changed = (final_exp - prev_exp).abs() > 0.0005;
    st.util.expand_t = final_exp;
    if exp_changed {
        dirty = true;
    }

    // 2. Animate button hover magnification
    for i in 0..4 {
        let tgt = if st.util.hover_idx == i as i8 {
            if i == 2 { 1.12 } else { 1.22 }
        } else {
            1.0
        };
        let next = st.util.scales[i] + (tgt - st.util.scales[i]) * alpha;
        let final_v = if (tgt - next).abs() < 0.003 { tgt } else { still = true; next };
        if (final_v - st.util.scales[i]).abs() > 0.001 {
            dirty = true;
        }
        st.util.scales[i] = final_v;
    }

    // 3. Resize the unified Right Dock Card + overlay in 100% lockstep!
    if exp_changed && !st.vis.full_bar && st.util.native_tray_rect.valid() && st.util.tray_idx < st.cards.len() {
        let tray_idx = st.util.tray_idx;
        let is_v = st.last_edge == 0 || st.last_edge == 2;
        let prev_end = if tray_idx > 0 && st.cards[tray_idx - 1].visible && st.cards[tray_idx - 1].cur.valid() {
            Some(if is_v {
                st.cards[tray_idx - 1].cur.bottom
            } else {
                st.cards[tray_idx - 1].cur.right
            })
        } else {
            None
        };
        let (merged_tray, util_rc) = compute_right_tray_with_drawer(
            st.util.native_tray_rect,
            prev_end,
            st.last_mon_rc,
            st.last_edge,
            st.last_dpi_scale,
            dock_corner_shape(&st.vis),
            st.util.expand_t,
        );
        st.util.rect = util_rc;
        if st.cards[tray_idx].visible && merged_tray != st.cards[tray_idx].cur {
            st.cards[tray_idx].cur = merged_tray;
            st.cards[tray_idx].target = merged_tray;
            st.cards[tray_idx].cur_f = [
                merged_tray.left as f32,
                merged_tray.top as f32,
                merged_tray.right as f32,
                merged_tray.bottom as f32,
            ];
            let hwnd = st.cards[tray_idx].hwnd;
            render_layered_card(
                hwnd,
                st.last_tb_hwnd,
                merged_tray,
                &st.vis,
                st.last_edge,
                st.last_dpi_scale,
                st.win11,
                false,
                &mut st.natural_luts[tray_idx],
            );
        }
    }

    if dirty {
        render_util_dock(st, false);
    }
    if !still {
        let _ = KillTimer(st.ctrl_hwnd, TIMER_UTIL_ANIM);
        st.util.animating = false;
        if !st.animating && !st.slide_tracking {
            set_dock_hi_res(false);
        }
    }
}

unsafe fn hide_cards_visual_only(st: &mut DockThreadState) {
    if st.animating {
        let _ = KillTimer(st.ctrl_hwnd, TIMER_ANIM);
        st.animating = false;
    }
    for slot in &mut st.cards {
        if slot.visible && !slot.hwnd.0.is_null() {
            let _ = ShowWindow(slot.hwnd, SW_HIDE);
            slot.visible = false;
        }
    }
    if st.util.visible && !st.util.hwnd.0.is_null() {
        let _ = ShowWindow(st.util.hwnd, SW_HIDE);
        st.util.visible = false;
        st.util.hover_idx = -1;
        st.util.pressed_idx = -1;
        if st.util.expanded || st.util.expand_t > 0.001 {
            st.util.expanded = false;
            st.util.expand_t = 0.0;
            if st.util.native_tray_rect.valid() && st.util.tray_idx < st.cards.len() {
                let is_v = st.last_edge == 0 || st.last_edge == 2;
                let ti = st.util.tray_idx;
                let prev_end = if ti > 0 && st.cards[ti - 1].cur.valid() {
                    Some(if is_v { st.cards[ti - 1].cur.bottom } else { st.cards[ti - 1].cur.right })
                } else {
                    None
                };
                let (collapsed_tray, collapsed_util) = compute_right_tray_with_drawer(
                    st.util.native_tray_rect,
                    prev_end,
                    st.last_mon_rc,
                    st.last_edge,
                    st.last_dpi_scale,
                    dock_corner_shape(&st.vis),
                    0.0,
                );
                st.util.rect = collapsed_util;
                st.cards[ti].cur = collapsed_tray;
                st.cards[ti].target = collapsed_tray;
                st.cards[ti].cur_f = [
                    collapsed_tray.left as f32,
                    collapsed_tray.top as f32,
                    collapsed_tray.right as f32,
                    collapsed_tray.bottom as f32,
                ];
                st.pending_repaint = true;
            }
        }
    }
    glass::pause_optical_capture();
}

unsafe fn clear_taskbar_clickthrough_rgn(st: &mut DockThreadState) {
    if !st.rgn_applied {
        return;
    }
    let tb_hwnd = if !st.last_tb_hwnd.0.is_null() && IsWindow(st.last_tb_hwnd).as_bool() {
        st.last_tb_hwnd
    } else {
        let cls = to_wide("Shell_TrayWnd");
        FindWindowW(PCWSTR(cls.as_ptr()), PCWSTR::null()).unwrap_or_default()
    };
    if !tb_hwnd.0.is_null() {
        let _ = SetWindowRgn(tb_hwnd, HRGN::default(), true);
    }
    st.rgn_applied = false;
    st.last_rgn_pills.clear();
}

/// Applies a multi-rect Win32 `SetWindowRgn` to `Shell_TrayWnd` covering ONLY our floating Dock Cards
/// so empty space between Dock Cards is 100% click-through (left-click & right-click pass straight
/// to Desktop or Maximized App instead of popping up `Taskbar settings` / `Task Manager`!).
unsafe fn apply_taskbar_clickthrough_rgn(
    st: &mut DockThreadState,
    tb_hwnd: HWND,
    tb_rc: RECT,
    edge: u32,
    pills: &[PillRect],
) {
    if st.vis.full_bar || !st.vis.active || pills.is_empty() {
        clear_taskbar_clickthrough_rgn(st);
        return;
    }
    let is_v = edge == 0 || edge == 2;
    let tb_w = tb_rc.right - tb_rc.left;
    let tb_h = tb_rc.bottom - tb_rc.top;
    // Normalize into Shell_TrayWnd-local strip rects
    let local_pills: Vec<PillRect> = pills
        .iter()
        .map(|p| {
            if is_v {
                PillRect {
                    left: 0,
                    top: (p.top - tb_rc.top).clamp(0, tb_h),
                    right: tb_w,
                    bottom: (p.bottom - tb_rc.top).clamp(0, tb_h),
                }
            } else {
                PillRect {
                    left: (p.left - tb_rc.left).clamp(0, tb_w),
                    top: 0,
                    right: (p.right - tb_rc.left).clamp(0, tb_w),
                    bottom: tb_h,
                }
            }
        })
        .collect();
    if st.rgn_applied && st.last_rgn_pills == local_pills {
        return;
    }
    let comb = CreateRectRgn(0, 0, 0, 0);
    if comb.is_invalid() {
        return;
    }
    for lp in &local_pills {
        let part = CreateRectRgn(lp.left, lp.top, lp.right, lp.bottom);
        if !part.is_invalid() {
            let _ = CombineRgn(comb, comb, part, RGN_OR);
            let _ = DeleteObject(part);
        }
    }
    if SetWindowRgn(tb_hwnd, comb, true) != 0 {
        // On success Windows owns `comb`; do NOT DeleteObject(comb)!
        st.rgn_applied = true;
        st.last_rgn_pills = local_pills;
    } else {
        let _ = DeleteObject(comb);
    }
}

unsafe fn hide_all_cards(st: &mut DockThreadState, restore_work_area: bool) {
    if st.slide_tracking {
        let _ = KillTimer(st.ctrl_hwnd, TIMER_SLIDE);
        st.slide_tracking = false;
    }
    if st.util.animating {
        let _ = KillTimer(st.ctrl_hwnd, TIMER_UTIL_ANIM);
        st.util.animating = false;
    }
    set_dock_hi_res(false);
    hide_cards_visual_only(st);
    for slot in &mut st.cards {
        slot.has_target = false;
    }
    st.pending_jump = None;
    st.tray_stable_since = None;
    clear_taskbar_clickthrough_rgn(st);
    if restore_work_area {
        restore_dock_work_area_in_state(st);
    }
    if st.taskbar_lifted {
        restore_taskbar_position_only();
        st.taskbar_lifted = false;
    }
}

unsafe fn restore_shell_flyouts_on_monitor(mon_rc: RECT, native_work: RECT, edge: u32) {
    let nw_w = (native_work.right - native_work.left).max(200);
    let nw_h = (native_work.bottom - native_work.top).max(200);
    let restore_panel = |hwnd: HWND, is_widgets: bool| {
        if hwnd.0.is_null() {
            return;
        }
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_err() {
            return;
        }
        let w = r.right - r.left;
        let h = r.bottom - r.top;
        if w < 120 || h < 120 {
            return;
        }
        if r.right <= mon_rc.left || r.left >= mon_rc.right || r.bottom <= mon_rc.top || r.top >= mon_rc.bottom {
            return;
        }
        let pad_w = if is_widgets { 4 } else { 0 };
        let (mut nx, mut ny, mut nw, mut nh) = (r.left, r.top, w, h);
        match edge {
            0 => {
                let target_l = native_work.left - pad_w;
                if r.left > target_l {
                    nx = target_l;
                    if r.right >= mon_rc.right - 8 {
                        nw = nw_w + pad_w * 2;
                    }
                }
            }
            1 => {
                let target_t = native_work.top - pad_w;
                if r.top > target_t {
                    ny = target_t;
                    if r.bottom >= mon_rc.bottom - 8 {
                        nh = nw_h + pad_w * 2;
                    }
                }
            }
            2 => {
                let target_r = native_work.right + pad_w;
                if r.right < target_r {
                    if r.left <= mon_rc.left + 8 {
                        nx = mon_rc.left - pad_w;
                        nw = nw_w + pad_w * 2;
                    } else {
                        nx = target_r - w;
                    }
                }
            }
            _ => {
                let target_t = mon_rc.top - pad_w;
                let target_b = native_work.bottom + pad_w;
                if r.top < target_t || r.bottom < target_b - 2 {
                    ny = target_t;
                    nh = nw_h + pad_w * 2;
                }
            }
        }
        if nx != r.left || ny != r.top || nw != w || nh != h {
            let _ = SetWindowPos(
                hwnd,
                HWND::default(),
                nx,
                ny,
                nw,
                nh,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    };

    let core_cls = to_wide("Windows.UI.Core.CoreWindow");
    let start_t = to_wide("Start");
    if let Ok(h) = FindWindowW(PCWSTR(core_cls.as_ptr()), PCWSTR(start_t.as_ptr())) {
        restore_panel(h, false);
    }
    let nc_t = to_wide("Notification Center");
    if let Ok(h) = FindWindowW(PCWSTR(core_cls.as_ptr()), PCWSTR(nc_t.as_ptr())) {
        restore_panel(h, false);
    }
    let cc_cls = to_wide("ControlCenterWindow");
    if let Ok(h) = FindWindowW(PCWSTR(cc_cls.as_ptr()), PCWSTR::null()) {
        restore_panel(h, false);
    }
    let wb_cls = to_wide("WindowsDashboard");
    if let Ok(h) = FindWindowW(PCWSTR(wb_cls.as_ptr()), PCWSTR::null()) {
        restore_panel(h, true);
    }
}

unsafe fn lift_flyout_above_dock(
    hwnd: HWND,
    edge: u32,
    target_tb_rc: RECT,
    mon_rc: RECT,
    dpi_scale: f32,
    shift_only: bool,
) {
    if hwnd.0.is_null() || !IsWindowVisible(hwnd).as_bool() {
        return;
    }
    let mut cloaked: u32 = 0;
    let _ = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut _,
        size_of::<u32>() as u32,
    );
    if cloaked != 0 {
        return;
    }
    let mut r = RECT::default();
    if GetWindowRect(hwnd, &mut r).is_err() {
        return;
    }
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    let mon_w = mon_rc.right - mon_rc.left;
    let mon_h = mon_rc.bottom - mon_rc.top;
    if w < 120 || h < 120 || (w >= mon_w && h >= mon_h) {
        return;
    }
    if r.right <= mon_rc.left || r.left >= mon_rc.right || r.bottom <= mon_rc.top || r.top >= mon_rc.bottom {
        return;
    }

    let expand_v = (DOCK_EXPAND_V_DIP * dpi_scale).round() as i32;
    let pad = (2.0 * dpi_scale).round() as i32;

    if shift_only {
        let (mut nx, mut ny) = (r.left, r.top);
        match edge {
            0 => {
                let limit_l = target_tb_rc.right + expand_v + pad;
                if r.left < limit_l {
                    nx = limit_l;
                }
            }
            1 => {
                let limit_t = target_tb_rc.bottom + expand_v + pad;
                if r.top < limit_t {
                    ny = limit_t;
                }
            }
            2 => {
                let limit_r = target_tb_rc.left - expand_v - pad;
                if r.right > limit_r {
                    nx = limit_r - w;
                }
            }
            _ => {
                let limit_b = target_tb_rc.top - expand_v - pad;
                if r.bottom > limit_b {
                    ny = limit_b - h;
                }
            }
        }
        if nx != r.left || ny != r.top {
            let _ = SetWindowPos(
                hwnd,
                HWND::default(),
                nx,
                ny,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        return;
    }

    let (mut nx, mut ny, mut nw, mut nh) = (r.left, r.top, w, h);
    match edge {
        0 => {
            let limit_l = target_tb_rc.right + expand_v + pad;
            if r.left < limit_l {
                let delta = limit_l - r.left;
                if r.right + delta <= mon_rc.right {
                    nx = r.left + delta;
                } else {
                    nx = limit_l;
                    nw = (r.right - limit_l).max(200);
                }
            }
        }
        1 => {
            let limit_t = target_tb_rc.bottom + expand_v + pad;
            if r.top < limit_t {
                let delta = limit_t - r.top;
                if r.bottom + delta <= mon_rc.bottom {
                    ny = r.top + delta;
                } else {
                    ny = limit_t;
                    nh = (r.bottom - limit_t).max(200);
                }
            }
        }
        2 => {
            let limit_r = target_tb_rc.left - expand_v - pad;
            if r.right > limit_r {
                let delta = r.right - limit_r;
                if r.left - delta >= mon_rc.left {
                    nx = r.left - delta;
                } else {
                    nw = (limit_r - r.left).max(200);
                }
            }
        }
        _ => {
            let limit_b = target_tb_rc.top - expand_v - pad;
            if r.bottom > limit_b {
                let delta = r.bottom - limit_b;
                if r.top - delta >= mon_rc.top {
                    ny = r.top - delta;
                } else {
                    nh = (limit_b - r.top).max(200);
                }
            }
        }
    }

    if nx != r.left || ny != r.top || nw != w || nh != h {
        let _ = SetWindowPos(
            hwnd,
            HWND::default(),
            nx,
            ny,
            nw,
            nh,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

unsafe fn sync_search_flyout_lift(edge: u32, tb_rc: RECT, mon_rc: RECT, dpi_scale: f32) {
    let tb_w = (tb_rc.right - tb_rc.left).max(1);
    let tb_h = (tb_rc.bottom - tb_rc.top).max(1);
    let lift_px = (DOCK_LIFT_DIP * dpi_scale).round() as i32;
    let lifted_tb_rc = match edge {
        0 => RECT {
            left: mon_rc.left + lift_px,
            top: mon_rc.top,
            right: mon_rc.left + lift_px + tb_w,
            bottom: mon_rc.bottom,
        },
        1 => RECT {
            left: mon_rc.left,
            top: mon_rc.top + lift_px,
            right: mon_rc.right,
            bottom: mon_rc.top + lift_px + tb_h,
        },
        2 => RECT {
            left: mon_rc.right - tb_w - lift_px,
            top: mon_rc.top,
            right: mon_rc.right - lift_px,
            bottom: mon_rc.bottom,
        },
        _ => RECT {
            left: mon_rc.left,
            top: mon_rc.bottom - tb_h - lift_px,
            right: mon_rc.right,
            bottom: mon_rc.bottom - lift_px,
        },
    };

    let fg = GetForegroundWindow();
    if !fg.0.is_null() && IsWindowVisible(fg).as_bool() {
        let mut cls = [0u16; 64];
        let len = GetClassNameW(fg, &mut cls) as usize;
        let cls_name = String::from_utf16_lossy(&cls[..len]);

        if cls_name == "ControlCenterWindow" {
            lift_flyout_above_dock(fg, edge, lifted_tb_rc, mon_rc, dpi_scale, false);
        } else if cls_name == "WindowsDashboard" {
            lift_flyout_above_dock(fg, edge, lifted_tb_rc, mon_rc, dpi_scale, false);
        } else if cls_name == "Windows.UI.Core.CoreWindow" {
            let mut pid = 0u32;
            GetWindowThreadProcessId(fg, Some(&mut pid));
            if pid != 0 {
                if let Ok(hp) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                    let mut path_buf = [0u16; 260];
                    let mut path_len = path_buf.len() as u32;
                    let exe_low = if QueryFullProcessImageNameW(
                        hp,
                        PROCESS_NAME_FORMAT(0),
                        PWSTR(path_buf.as_mut_ptr()),
                        &mut path_len,
                    )
                    .is_ok()
                    {
                        String::from_utf16_lossy(&path_buf[..path_len as usize]).to_ascii_lowercase()
                    } else {
                        String::new()
                    };
                    let _ = CloseHandle(hp);

                    if exe_low.ends_with(r"\searchhost.exe") {
                        let mut r = RECT::default();
                        if GetWindowRect(fg, &mut r).is_ok() {
                            let w = r.right - r.left;
                            let h = r.bottom - r.top;
                            let mon_w = mon_rc.right - mon_rc.left;
                            let mon_h = mon_rc.bottom - mon_rc.top;
                            if w >= 100 && h >= 100 && !(w >= mon_w && h >= mon_h) {
                                let overlaps_tb = match edge {
                                    0 => r.left <= mon_rc.left + 8,
                                    1 => r.top <= mon_rc.top + 8,
                                    2 => r.right >= mon_rc.right - 8,
                                    _ => r.bottom >= mon_rc.bottom - 8,
                                };
                                if overlaps_tb {
                                    let (nx, ny) = match edge {
                                        0 => (tb_rc.left, r.top),
                                        1 => (r.left, tb_rc.top),
                                        2 => (tb_rc.right - w, r.top),
                                        _ => (r.left, tb_rc.bottom - h),
                                    };
                                    if nx != r.left || ny != r.top {
                                        let _ = SetWindowPos(
                                            fg,
                                            HWND::default(),
                                            nx,
                                            ny,
                                            0,
                                            0,
                                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                                        );
                                    }
                                } else {
                                    lift_flyout_above_dock(fg, edge, lifted_tb_rc, mon_rc, dpi_scale, true);
                                }
                            }
                        }
                    } else if exe_low.ends_with(r"\startmenuexperiencehost.exe")
                        || exe_low.ends_with(r"\shellexperiencehost.exe")
                        || exe_low.ends_with(r"\shellhost.exe")
                    {
                        lift_flyout_above_dock(fg, edge, lifted_tb_rc, mon_rc, dpi_scale, true);
                    }
                }
            }
        }
    }

    let core_cls = to_wide("Windows.UI.Core.CoreWindow");
    let start_t = to_wide("Start");
    if let Ok(h) = FindWindowW(PCWSTR(core_cls.as_ptr()), PCWSTR(start_t.as_ptr())) {
        lift_flyout_above_dock(h, edge, lifted_tb_rc, mon_rc, dpi_scale, true);
    }
    let nc_t = to_wide("Notification Center");
    if let Ok(h) = FindWindowW(PCWSTR(core_cls.as_ptr()), PCWSTR(nc_t.as_ptr())) {
        lift_flyout_above_dock(h, edge, lifted_tb_rc, mon_rc, dpi_scale, true);
    }
    let cc_cls = to_wide("ControlCenterWindow");
    if let Ok(h) = FindWindowW(PCWSTR(cc_cls.as_ptr()), PCWSTR::null()) {
        lift_flyout_above_dock(h, edge, lifted_tb_rc, mon_rc, dpi_scale, false);
    }
    let wb_cls = to_wide("WindowsDashboard");
    if let Ok(h) = FindWindowW(PCWSTR(wb_cls.as_ptr()), PCWSTR::null()) {
        lift_flyout_above_dock(h, edge, lifted_tb_rc, mon_rc, dpi_scale, false);
    }
}

unsafe fn is_taskbar_popup_open() -> bool {
    let fg = GetForegroundWindow();
    if !fg.0.is_null() && IsWindowVisible(fg).as_bool() {
        let mut cls = [0u16; 96];
        let len = GetClassNameW(fg, &mut cls) as usize;
        let name = String::from_utf16_lossy(&cls[..len]);
        if matches!(
            name.as_str(),
            "Windows.UI.Core.CoreWindow"
                | "XamlExplorerHostIslandWindow"
                | "Xaml_WindowedPopupClass"
                | "PopupHost"
                | "TopLevelWindowForOverflowXamlIsland"
                | "NotifyIconOverflowWindow"
                | "ControlCenterWindow"
                | "#32768"
        ) {
            return true;
        }
    }
    for cls_name in ["Xaml_WindowedPopupClass", "#32768", "TopLevelWindowForOverflowXamlIsland"] {
        let w = to_wide(cls_name);
        if let Ok(h) = FindWindowW(PCWSTR(w.as_ptr()), PCWSTR::null()) {
            if !h.0.is_null() && IsWindowVisible(h).as_bool() {
                return true;
            }
        }
    }
    false
}

unsafe fn get_dpi_scale(hwnd: HWND) -> f32 {
    let dpi = GetDpiForWindow(hwnd);
    if dpi >= 96 {
        (dpi as f32 / 96.0).clamp(1.0, 3.0)
    } else {
        1.0
    }
}

/// Computes Windows' native work area for a monitor given its taskbar edge and dimensions.
pub fn native_work_area_for(mon_rc: RECT, edge: u32, tb_w: i32, tb_h: i32) -> RECT {
    match edge {
        0 => RECT { left: mon_rc.left + tb_w, top: mon_rc.top, right: mon_rc.right, bottom: mon_rc.bottom },
        1 => RECT { left: mon_rc.left, top: mon_rc.top + tb_h, right: mon_rc.right, bottom: mon_rc.bottom },
        2 => RECT { left: mon_rc.left, top: mon_rc.top, right: mon_rc.right - tb_w, bottom: mon_rc.bottom },
        _ => RECT { left: mon_rc.left, top: mon_rc.top, right: mon_rc.right, bottom: mon_rc.bottom - tb_h },
    }
}

/// Computes the Floating Dock work area when Floating Dock Mode is active:
/// - `dock_active == false`: native Windows work area (monitor minus taskbar thickness).
/// - `dock_active && dock_autohide`: full 100% monitor bounds (matches Auto-hide Dock).
/// - `dock_active && !dock_autohide`: leaves a clean DPI-scaled breathing gap (`DOCK_WORK_GAP_DIP`)
///   outside the lifted Floating Dock cards so maximized apps never overlap the Dock.
pub fn compute_dock_work_area(
    mon_rc: RECT,
    edge: u32,
    tb_w: i32,
    tb_h: i32,
    dpi_scale: f32,
    dock_active: bool,
    dock_autohide: bool,
) -> RECT {
    let native = native_work_area_for(mon_rc, edge, tb_w, tb_h);
    if !dock_active {
        return native;
    }
    if dock_autohide {
        return mon_rc;
    }
    let lift = (DOCK_LIFT_DIP * dpi_scale).round() as i32;
    let expand_v = (DOCK_EXPAND_V_DIP * dpi_scale).round() as i32;
    let gap = (DOCK_WORK_GAP_DIP * dpi_scale).round() as i32;
    let cand = match edge {
        0 => {
            let card_right = (mon_rc.left + lift + tb_w + expand_v).min(mon_rc.right - 4);
            RECT { left: card_right + gap, top: mon_rc.top, right: mon_rc.right, bottom: mon_rc.bottom }
        }
        1 => {
            let card_bottom = (mon_rc.top + lift + tb_h + expand_v).min(mon_rc.bottom - 4);
            RECT { left: mon_rc.left, top: card_bottom + gap, right: mon_rc.right, bottom: mon_rc.bottom }
        }
        2 => {
            let card_left = (mon_rc.right - tb_w - lift - expand_v).max(mon_rc.left + 4);
            RECT { left: mon_rc.left, top: mon_rc.top, right: card_left - gap, bottom: mon_rc.bottom }
        }
        _ => {
            let card_top = (mon_rc.bottom - tb_h - lift - expand_v).max(mon_rc.top + 4);
            RECT { left: mon_rc.left, top: mon_rc.top, right: mon_rc.right, bottom: card_top - gap }
        }
    };
    if (cand.right - cand.left) < 640 || (cand.bottom - cand.top) < 360 {
        return native;
    }
    cand
}

#[derive(Copy, Clone)]
struct RefitCandidate {
    hwnd: HWND,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

#[inline]
fn rect_close(a: RECT, b: RECT, tol: i32) -> bool {
    (a.left - b.left).abs() <= tol
        && (a.top - b.top).abs() <= tol
        && (a.right - b.right).abs() <= tol
        && (a.bottom - b.bottom).abs() <= tol
}

unsafe fn evaluate_refit_candidate(
    hwnd: HWND,
    mon_rc: RECT,
    new_work: RECT,
) -> Option<RefitCandidate> {
    if hwnd.0.is_null() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || !IsZoomed(hwnd).as_bool() {
        return None;
    }
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if (ex & WS_EX_TOOLWINDOW.0) != 0 {
        return None;
    }
    let mut cloaked: u32 = 0;
    let _ = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut _,
        size_of::<u32>() as u32,
    );
    if cloaked != 0 {
        return None;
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
            | "XamlExplorerHostIslandWindow"
            | "ApplicationManager_DesktopShellWindow"
    ) {
        return None;
    }

    let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(hmon, &mut mi).as_bool() || mi.rcMonitor != mon_rc {
        return None;
    }

    let mut outer = RECT::default();
    if GetWindowRect(hwnd, &mut outer).is_err() {
        return None;
    }
    let mut vis = outer;
    let _ = DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS,
        &mut vis as *mut RECT as *mut _,
        size_of::<RECT>() as u32,
    );

    // Skip borderless exclusive fullscreen windows (e.g., games / fullscreen video)
    let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    let has_caption = (style & WS_CAPTION.0) == WS_CAPTION.0
        || (style & WS_THICKFRAME.0) != 0
        || (style & WS_MAXIMIZEBOX.0) != 0;
    let covers_mon = vis.left <= mon_rc.left
        && vis.top <= mon_rc.top
        && vis.right >= mon_rc.right
        && vis.bottom >= mon_rc.bottom;
    if covers_mon && !has_caption {
        return None;
    }

    if rect_close(vis, new_work, 1) {
        return None;
    }

    let pad_l = (vis.left - outer.left).clamp(0, 24);
    let pad_t = (vis.top - outer.top).clamp(0, 24);
    let pad_r = (outer.right - vis.right).clamp(0, 24);
    let pad_b = (outer.bottom - vis.bottom).clamp(0, 24);
    Some(RefitCandidate {
        hwnd,
        x: new_work.left - pad_l,
        y: new_work.top - pad_t,
        w: (new_work.right - new_work.left) + pad_l + pad_r,
        h: (new_work.bottom - new_work.top) + pad_t + pad_b,
    })
}

struct CollectRefitCtx {
    mon_rc: RECT,
    new_work: RECT,
    out: Vec<RefitCandidate>,
}

unsafe extern "system" fn collect_refit_enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut CollectRefitCtx);
    if let Some(cand) = evaluate_refit_candidate(hwnd, ctx.mon_rc, ctx.new_work) {
        ctx.out.push(cand);
    }
    BOOL(1)
}

unsafe fn refit_all_maximized_on_monitor(mon_rc: RECT, target: RECT) {
    let mut ctx = CollectRefitCtx {
        mon_rc,
        new_work: target,
        out: Vec::new(),
    };
    let _ = EnumWindows(
        Some(collect_refit_enum_cb),
        LPARAM(&mut ctx as *mut CollectRefitCtx as isize),
    );
    for c in ctx.out {
        let _ = SetWindowPos(
            c.hwnd,
            HWND::default(),
            c.x,
            c.y,
            c.w,
            c.h,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// Immediately restores Windows' native monitor work area silently (`fWinIni = 0`, 0ms!) without
/// touching maximized apps — called right before Sleep, Lock, Display Change, or Shutdown so
/// Explorer Desktop (`SysListView32`) ALWAYS wakes/unlocks/reflows with native `rcWork`!
unsafe fn restore_native_work_area_fast(st: &mut DockThreadState) {
    if !st.work_area_applied {
        return;
    }
    let mut native = st.work_area_native_rc;
    st.work_area_applied = false;
    st.work_area_last_target = RECT::default();
    if (native.right - native.left) >= 640 && (native.bottom - native.top) >= 360 {
        let _ = SystemParametersInfoW(
            SPI_SETWORKAREA,
            0,
            Some(&mut native as *mut RECT as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
}

unsafe fn restore_dock_work_area_in_state(st: &mut DockThreadState) {
    if !st.work_area_applied {
        return;
    }
    let mut native = st.work_area_native_rc;
    let mon = st.work_area_mon_rc;
    let edge = st.last_edge;
    st.work_area_applied = false;
    st.work_area_last_target = RECT::default();
    if (native.right - native.left) >= 640 && (native.bottom - native.top) >= 360 {
        let _ = SystemParametersInfoW(
            SPI_SETWORKAREA,
            0,
            Some(&mut native as *mut RECT as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        refit_all_maximized_on_monitor(mon, native);
        restore_shell_flyouts_on_monitor(mon, native, edge);
    }
}

unsafe fn sync_dock_work_area(
    st: &mut DockThreadState,
    edge: u32,
    raw_tb_rc: RECT,
    mon_rc: RECT,
    cur_work_rc: RECT,
    win_auto_hide: bool,
    dpi_scale: f32,
) {
    if st.work_area_paused {
        return;
    }
    if let Some(until) = st.display_change_until {
        if Instant::now() < until {
            return;
        }
        st.display_change_until = None;
    }

    // If monitor bounds changed without WM_DISPLAYCHANGE arriving first, restore & let Explorer settle
    if st.work_area_applied && st.work_area_mon_rc != mon_rc {
        restore_native_work_area_fast(st);
        st.work_area_mon_rc = RECT::default();
        st.display_change_until = Some(Instant::now() + Duration::from_millis(1000));
        return;
    }

    // Never fight Windows' own built-in Auto-Hide taskbar setting
    if win_auto_hide {
        st.work_area_applied = false;
        st.work_area_last_target = RECT::default();
        return;
    }

    if !st.vis.active || st.vis.full_bar {
        restore_dock_work_area_in_state(st);
        return;
    }

    let tb_w = (raw_tb_rc.right - raw_tb_rc.left).max(1);
    let tb_h = (raw_tb_rc.bottom - raw_tb_rc.top).max(1);
    let native = native_work_area_for(mon_rc, edge, tb_w, tb_h);
    let target = compute_dock_work_area(
        mon_rc,
        edge,
        tb_w,
        tb_h,
        dpi_scale,
        true,
        st.vis.dock_autohide,
    );

    // Apply SPI_SETWORKAREA silently (fWinIni = 0, ZERO broadcast to Desktop!) ONCE on mode change
    // so every single app maximizes natively at 144fps (0ms stall, zero 2-step jump!).
    // Sleep / Lock / DisplayChange / Shutdown / Crash guards immediately restore native rcWork in 0ms!
    let needs_apply = !st.work_area_applied
        || st.work_area_last_target != target
        || st.work_area_mon_rc != mon_rc
        || cur_work_rc != target;
    if needs_apply {
        let mut rc = target;
        if SystemParametersInfoW(
            SPI_SETWORKAREA,
            0,
            Some(&mut rc as *mut RECT as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
        {
            st.work_area_applied = true;
            st.work_area_last_target = target;
            st.work_area_mon_rc = mon_rc;
            st.work_area_native_rc = native;
            refit_all_maximized_on_monitor(mon_rc, target);
        }
    }
}

/// Restores `Shell_TrayWnd` cleanly back to its native monitor edge without touching `SPI_SETWORKAREA`.
unsafe fn restore_taskbar_position_only() {
    let tray_cls = to_wide("Shell_TrayWnd");
    let Ok(tb_hwnd) = FindWindowW(PCWSTR(tray_cls.as_ptr()), PCWSTR::null()) else {
        return;
    };
    if tb_hwnd.0.is_null() || !IsWindowVisible(tb_hwnd).as_bool() {
        return;
    }
    let _ = SetWindowRgn(tb_hwnd, HRGN::default(), true);
    let mut tb_rc = RECT::default();
    if GetWindowRect(tb_hwnd, &mut tb_rc).is_err() {
        return;
    }
    let tb_w = tb_rc.right - tb_rc.left;
    let tb_h = tb_rc.bottom - tb_rc.top;
    if tb_w <= 16 || tb_h <= 16 {
        return;
    }
    let hmon = MonitorFromWindow(tb_hwnd, MONITOR_DEFAULTTOPRIMARY);
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
        return;
    }
    let mon_rc = mi.rcMonitor;
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: tb_hwnd,
        ..Default::default()
    };
    let auto_hide_on = (SHAppBarMessage(ABM_GETSTATE, &mut abd) & (ABS_AUTOHIDE as usize)) != 0;
    if auto_hide_on {
        return;
    }
    let edge = if SHAppBarMessage(ABM_GETTASKBARPOS, &mut abd) != 0 {
        abd.uEdge
    } else if tb_h > tb_w {
        if tb_rc.left <= mon_rc.left + 40 { 0 } else { 2 }
    } else if tb_rc.top <= mon_rc.top + 40 {
        1
    } else {
        3
    };
    let (rx, ry) = match edge {
        0 => (mon_rc.left, mon_rc.top),
        1 => (mon_rc.left, mon_rc.top),
        2 => (mon_rc.right - tb_w, mon_rc.top),
        _ => (mon_rc.left, mon_rc.bottom - tb_h),
    };
    if tb_rc.left != rx || tb_rc.top != ry {
        let _ = SetWindowPos(
            tb_hwnd,
            HWND::default(),
            rx,
            ry,
            tb_w,
            tb_h,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSENDCHANGING,
        );
    }
}

/// Restores `Shell_TrayWnd` cleanly back to its native monitor edge AND silently restores
/// native `SPI_SETWORKAREA` if ALTWALL's Dock Mode had adjusted it (used on Quit / Shutdown / Uninstall).
pub unsafe fn restore_taskbar_to_edge_now() {
    restore_taskbar_position_only();
    let tray_cls = to_wide("Shell_TrayWnd");
    let Ok(tb_hwnd) = FindWindowW(PCWSTR(tray_cls.as_ptr()), PCWSTR::null()) else {
        return;
    };
    if tb_hwnd.0.is_null() || !IsWindowVisible(tb_hwnd).as_bool() {
        return;
    }
    let mut tb_rc = RECT::default();
    if GetWindowRect(tb_hwnd, &mut tb_rc).is_err() {
        return;
    }
    let tb_w = tb_rc.right - tb_rc.left;
    let tb_h = tb_rc.bottom - tb_rc.top;
    if tb_w <= 16 || tb_h <= 16 {
        return;
    }
    let hmon = MonitorFromWindow(tb_hwnd, MONITOR_DEFAULTTOPRIMARY);
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
        return;
    }
    let mon_rc = mi.rcMonitor;
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: tb_hwnd,
        ..Default::default()
    };
    let auto_hide_on = (SHAppBarMessage(ABM_GETSTATE, &mut abd) & (ABS_AUTOHIDE as usize)) != 0;
    if auto_hide_on {
        return;
    }
    let edge = if SHAppBarMessage(ABM_GETTASKBARPOS, &mut abd) != 0 {
        abd.uEdge
    } else if tb_h > tb_w {
        if tb_rc.left <= mon_rc.left + 40 { 0 } else { 2 }
    } else if tb_rc.top <= mon_rc.top + 40 {
        1
    } else {
        3
    };
    let native_work = native_work_area_for(mon_rc, edge, tb_w, tb_h);
    if mi.rcWork != native_work {
        let mut rc = native_work;
        let _ = SystemParametersInfoW(
            SPI_SETWORKAREA,
            0,
            Some(&mut rc as *mut RECT as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    refit_all_maximized_on_monitor(mon_rc, native_work);
    restore_shell_flyouts_on_monitor(mon_rc, native_work, edge);
}

/// Lifts `Shell_TrayWnd` smoothly inward by `DOCK_LIFT_DIP` in floating Dock Mode when Windows 10
/// (no TAP subclass) is active. On Windows 11 with TAP attached, `altwall_tap.dll`'s zero-blink
/// `SetWindowSubclass` owns `Shell_TrayWnd` positioning directly on Explorer's UI thread!
unsafe fn sync_taskbar_lift(
    st: &mut DockThreadState,
    tb_hwnd: HWND,
    edge: u32,
    tb_rc: RECT,
    mon_rc: RECT,
    win_auto_hide: bool,
    dpi_scale: f32,
) -> RECT {
    if st.vis.full_bar || win_auto_hide {
        if st.taskbar_lifted {
            restore_taskbar_position_only();
            st.taskbar_lifted = false;
            let mut fresh = tb_rc;
            if GetWindowRect(tb_hwnd, &mut fresh).is_ok() {
                return fresh;
            }
        }
        return tb_rc;
    }

    if st.vis.tap_owns_lift {
        // TAP's zero-blink subclass owns Shell_TrayWnd's lifted/sliding position!
        st.taskbar_lifted = true;
        return tb_rc;
    }

    let lift = (DOCK_LIFT_DIP * dpi_scale).round() as i32;
    let tb_w = tb_rc.right - tb_rc.left;
    let tb_h = tb_rc.bottom - tb_rc.top;
    let (tx, ty) = match edge {
        0 => (mon_rc.left + lift, mon_rc.top),
        1 => (mon_rc.left, mon_rc.top + lift),
        2 => (mon_rc.right - tb_w - lift, mon_rc.top),
        _ => (mon_rc.left, mon_rc.bottom - tb_h - lift),
    };
    if tb_rc.left != tx || tb_rc.top != ty {
        let _ = SetWindowPos(
            tb_hwnd,
            HWND::default(),
            tx,
            ty,
            tb_w,
            tb_h,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSENDCHANGING,
        );
    }
    st.taskbar_lifted = true;
    RECT {
        left: tx,
        top: ty,
        right: tx + tb_w,
        bottom: ty + tb_h,
    }
}

/// Applies the hardware corner rounding preference & GPU blur behind each layered card.
/// Note: We use `ACCENT_ENABLE_BLURBEHIND` (pure GPU Gaussian blur with ZERO milky white wash!)
/// for `glass`, `blur`, `acrylic`, and `normal`, and `ACCENT_DISABLED` for `solid` (`Opaque`),
/// while our 32-bit premultiplied BGRA layered surface paints the optical glass
/// crystal gradient, specular top rim, frost, and exact 0-100% opacity!
unsafe fn apply_card_backdrop_attrs(st: &mut DockThreadState) {
    let eff_style = match st.vis.style.as_str() {
        "normal" | "blur" | "acrylic" | "glass" | "solid" => st.vis.style.as_str(),
        _ => "glass",
    };

    let uses_optical = optical_mode_for(&st.vis).is_some();
    let shape = dock_corner_shape(&st.vis);
    if !uses_optical {
        glass::pause_optical_capture();
    }
    // Optical Glass (Realistic / Natural / Soft) & Capsule Blur/Acrylic/Normal + Opaque manage
    // their own anti-aliased SDF shape & live multi-scale refraction/blur (zero milky WCA wash!).
    let wca_state = if eff_style == "solid" || uses_optical {
        ACCENT_DISABLED
    } else {
        ACCENT_ENABLE_BLURBEHIND
    };

    let corner_pref = if st.vis.full_bar || uses_optical || eff_style == "solid" || shape == DockCornerShape::Square {
        DWMWCP_DONOTROUND
    } else {
        DWMWCP_ROUND
    };

    let u32_mod = to_wide("user32.dll");
    let set_wca: Option<FnSetWindowCompositionAttribute> =
        LoadLibraryExW(PCWSTR(u32_mod.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
            .ok()
            .and_then(|hmod| {
                GetProcAddress(hmod, PCSTR(b"SetWindowCompositionAttribute\0".as_ptr()))
                    .map(|p| std::mem::transmute(p))
            });

    for hwnd in st.cards.iter().map(|s| s.hwnd) {
        if hwnd.0.is_null() {
            continue;
        }
        if st.win11 {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner_pref as *const u32 as *const _,
                size_of::<u32>() as u32,
            );
        }
        if let Some(f) = set_wca {
            let mut pol = AccentPolicy {
                accent_state: wca_state,
                accent_flags: 0,
                gradient_color: 0,
                animation_id: 0,
            };
            let mut data = WindowCompositionAttribData {
                attrib: WCA_ACCENT_POLICY,
                pv_data: &mut pol as *mut AccentPolicy as *mut c_void,
                cb_data: size_of::<AccentPolicy>(),
            };
            let _ = f(hwnd, &mut data);
        }
    }

    // Utility overlay is 100% transparent icons sitting directly ON TOP of the unified Right Dock card:
    // NEVER apply WCA blur or DWM corner chrome to st.util.hwnd!
    if !st.util.hwnd.0.is_null() {
        if st.win11 {
            let no_round = DWMWCP_DONOTROUND;
            let _ = DwmSetWindowAttribute(
                st.util.hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &no_round as *const u32 as *const _,
                size_of::<u32>() as u32,
            );
        }
        if let Some(f) = set_wca {
            let mut pol = AccentPolicy {
                accent_state: ACCENT_DISABLED,
                accent_flags: 0,
                gradient_color: 0,
                animation_id: 0,
            };
            let mut data = WindowCompositionAttribData {
                attrib: WCA_ACCENT_POLICY,
                pv_data: &mut pol as *mut AccentPolicy as *mut c_void,
                cb_data: size_of::<AccentPolicy>(),
            };
            let _ = f(st.util.hwnd, &mut data);
        }
    }
}

/// Configures or pauses the background live optical capture strip for Glass & Capsule styles.
unsafe fn sync_optical_glass_capture(st: &DockThreadState) {
    let any_vis = st.cards.iter().any(|c| c.visible) || st.util.visible;
    if !st.vis.active || optical_mode_for(&st.vis).is_none() || !any_vis || st.last_tb_hwnd.0.is_null() {
        glass::pause_optical_capture();
        return;
    }
    let mon = st.last_mon_rc;
    if mon.right - mon.left < 200 || mon.bottom - mon.top < 200 {
        return;
    }
    let tb_w = (st.last_tb_rc.right - st.last_tb_rc.left).max(40);
    let tb_h = (st.last_tb_rc.bottom - st.last_tb_rc.top).max(40);
    let pad = (46.0 * st.last_dpi_scale).round() as i32;
    let strip = match st.last_edge {
        0 => RECT {
            left: mon.left,
            top: mon.top,
            right: (mon.left + tb_w + pad).min(mon.right),
            bottom: mon.bottom,
        },
        1 => RECT {
            left: mon.left,
            top: mon.top,
            right: mon.right,
            bottom: (mon.top + tb_h + pad).min(mon.bottom),
        },
        2 => RECT {
            left: (mon.right - tb_w - pad).max(mon.left),
            top: mon.top,
            right: mon.right,
            bottom: mon.bottom,
        },
        _ => RECT {
            left: mon.left,
            top: (mon.bottom - tb_h - pad).max(mon.top),
            right: mon.right,
            bottom: mon.bottom,
        },
    };
    let dock_hwnds = [
        st.cards[0].hwnd,
        st.cards[1].hwnd,
        st.cards[2].hwnd,
        st.util.hwnd,
    ];
    glass::configure_optical_capture(
        true,
        strip,
        st.last_tb_hwnd,
        &dock_hwnds,
        st.ctrl_hwnd,
        WM_DOCK_GLASS_FRAME,
    );
}

/// Immediately re-shades all currently visible optical Dock/Utility cards with the latest
/// live background strip (<1.5ms total, zero UIA overhead).
unsafe fn repaint_visible_optical_cards(st: &mut DockThreadState) {
    if st.last_tb_hwnd.0.is_null() || !IsWindow(st.last_tb_hwnd).as_bool() {
        return;
    }
    let tb_hwnd = st.last_tb_hwnd;
    let edge = st.last_edge;
    let dpi = st.last_dpi_scale;
    let win11 = st.win11;
    for i in 0..3 {
        if st.cards[i].visible && st.cards[i].cur.valid() {
            let hwnd = st.cards[i].hwnd;
            let r = st.cards[i].cur;
            render_layered_card(
                hwnd,
                tb_hwnd,
                r,
                &st.vis,
                edge,
                dpi,
                win11,
                false,
                &mut st.natural_luts[i],
            );
        }
    }
    // Keep utility overlay above Shell_TrayWnd without redundant full re-render on backdrop ticks!
    if !st.vis.full_bar && st.util.visible && !st.util.hwnd.0.is_null() {
        let _ = SetWindowPos(
            st.util.hwnd,
            HWND(-1isize as *mut _),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// Renders a 32-bit premultiplied BGRA layered surface via `UpdateLayeredWindow`:
/// - `glass`: Multi-scale optical glass (`Realistic` Snell lens refraction + RGB dispersion,
///   `Natural` deep frosted satin glass, `Soft` icy condensation / embun es frost)
/// - `blur`: Pure GPU/multi-scale Gaussian blur + clean neutral veil controlled by `opacity` (0–100%)
/// - `acrylic`: Rich frosted Fluent neutral surface + subtle top sheen controlled by `opacity`
/// - `normal`: Native Windows 11 frosted light/dark dock surface
/// - `solid`: Clean flat neutral fill controlled by `opacity` (no blur)
/// Supports all 3 Dock Corner Shapes (`Round`, `Rounded`, `Square`) with sub-pixel anti-aliasing!
unsafe fn render_layered_card(
    hwnd: HWND,
    tb_hwnd: HWND,
    r: PillRect,
    vis: &DockVisual,
    edge: u32,
    dpi_scale: f32,
    win11: bool,
    show: bool,
    lut_slot: &mut Option<OpticalLensLut>,
) {
    let w = r.width();
    let h = r.height();
    if hwnd.0.is_null() || tb_hwnd.0.is_null() || w < 18 || h < 18 {
        return;
    }

    let sdc = GetDC(HWND::default());
    if sdc.is_invalid() {
        return;
    }
    let mdc = CreateCompatibleDC(sdc);
    if mdc.is_invalid() {
        let _ = ReleaseDC(HWND::default(), sdc);
        return;
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down 32-bit BGRA
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits_ptr: *mut c_void = std::ptr::null_mut();
    let Ok(hbmp) = CreateDIBSection(mdc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) else {
        let _ = DeleteDC(mdc);
        let _ = ReleaseDC(HWND::default(), sdc);
        return;
    };

    if !bits_ptr.is_null() {
        let pixels = std::slice::from_raw_parts_mut(bits_ptr as *mut u8, (w * h * 4) as usize);
        let shaded_optical = if let Some(mode) = optical_mode_for(vis) {
            if let Some(bg) = glass::latest_backdrop_frame() {
                let shape = dock_corner_shape(vis);
                let need_rebuild = !lut_slot
                    .as_ref()
                    .map(|l| {
                        l.matches(
                            w,
                            h,
                            mode,
                            shape,
                            vis.full_bar,
                            edge,
                            vis.is_light_surface,
                            vis.hide_border,
                        )
                    })
                    .unwrap_or(false);
                if need_rebuild {
                    *lut_slot = Some(OpticalLensLut::build(
                        w,
                        h,
                        dpi_scale,
                        mode,
                        shape,
                        vis.full_bar,
                        edge,
                        vis.is_light_surface,
                        vis.hide_border,
                    ));
                }
                if let Some(lut) = lut_slot.as_ref() {
                    lut.shade(pixels, r.left, r.top, &bg);
                    true
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };
        if !shaded_optical {
            fill_card_pixels(pixels, w, h, vis, edge, dpi_scale, win11);
        }

        let old = SelectObject(mdc, hbmp);
        let pt_dst = POINT { x: r.left, y: r.top };
        let sz = SIZE { cx: w, cy: h };
        let pt_src = POINT { x: 0, y: 0 };
        let bf = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            hwnd,
            sdc,
            Some(&pt_dst),
            Some(&sz),
            mdc,
            Some(&pt_src),
            COLORREF(0),
            Some(&bf),
            ULW_ALPHA,
        );
        SelectObject(mdc, old);
    }

    let _ = DeleteObject(hbmp);
    let _ = DeleteDC(mdc);
    let _ = ReleaseDC(HWND::default(), sdc);

    // Strictly lock Z-order BEHIND Shell_TrayWnd (NEVER HWND_TOPMOST!)
    let flags = if show {
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW
    } else {
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE
    };
    let _ = SetWindowPos(hwnd, tb_hwnd, 0, 0, 0, 0, flags);
}

#[inline]
fn rounded_rect_sdf(px: f32, py: f32, w: f32, h: f32, rad: f32) -> f32 {
    let hw = w * 0.5;
    let hh = h * 0.5;
    let qx = (px - hw).abs() - (hw - rad);
    let qy = (py - hh).abs() - (hh - rad);
    let out = (qx.max(0.0) * qx.max(0.0) + qy.max(0.0) * qy.max(0.0)).sqrt();
    let inside = qx.max(qy).min(0.0);
    out + inside - rad
}

fn fill_card_pixels(
    pixels: &mut [u8],
    w: i32,
    h: i32,
    vis: &DockVisual,
    edge: u32,
    dpi_scale: f32,
    _win11: bool,
) {
    let wf = w as f32;
    let hf = h as f32;
    let w_denom = (w - 1).max(1) as f32;
    let h_denom = (h - 1).max(1) as f32;
    let op = vis.opacity.min(100) as f32 / 100.0;
    let light = vis.is_light_surface;
    let style = match vis.style.as_str() {
        "normal" | "blur" | "acrylic" | "glass" | "solid" => vis.style.as_str(),
        _ => "glass",
    };
    let glass_tex = match vis.glass_texture.as_str() {
        "natural" | "soft" => vis.glass_texture.as_str(),
        _ => "realistic",
    };

    // Match user-selected Dock Corner Shape (`Round` capsule / `Rounded` soft / `Square` sharp)!
    let shape = dock_corner_shape(vis);
    let rad = shape.radius_px(wf, hf, dpi_scale, vis.full_bar);
    let use_sdf_clip = !vis.full_bar && rad > 0.25;
    let lens_depth = 6.5 * dpi_scale;
    let bevel_depth = 2.6 * dpi_scale;

    // Neutral base color (adapts to light/dark taskbar text color)
    let (nr, ng, nb): (f32, f32, f32) = if light {
        (244.0, 245.0, 248.0)
    } else {
        (18.0, 19.0, 22.0)
    };

    for y in 0..h {
        let t = (y as f32) / h_denom;

        // Compute base RGB + alpha for this scanline
        let (mut r, mut g, mut b, mut a): (f32, f32, f32, f32) = match style {
            "glass" => match glass_tex {
                "realistic" => {
                    // Realistic: crisp optical glass with tight curved specular rim reflection.
                    if light {
                        let a_core = 0.020;
                        let top_glow = (1.0 - t).powf(4.2) * 0.14;
                        let bot_bounce = t.powf(4.8) * 0.06;
                        (250.0, 253.0, 255.0, (a_core + top_glow + bot_bounce).clamp(0.015, 0.24))
                    } else {
                        let a_core = 0.016;
                        let top_glow = (1.0 - t).powf(4.2) * 0.11;
                        let bot_bounce = t.powf(4.8) * 0.05;
                        (228.0, 238.0, 252.0, (a_core + top_glow + bot_bounce).clamp(0.012, 0.20))
                    }
                }
                "natural" => {
                    // Instant fallback capsule crystal tint (only visible for ~10ms until first live
                    // refracted frame arrives from altwall-glass!)
                    if light {
                        (255.0, 255.0, 255.0, 0.09 + (1.0 - t) * 0.06)
                    } else {
                        (236.0, 242.0, 255.0, 0.05 + (1.0 - t) * 0.05)
                    }
                }
                _ => {
                    // Soft: velvety cloud-diffused matte frost (calm, minimal glare, uniform softness)
                    if light {
                        let a_bot = 0.44;
                        let a_top = 0.47;
                        let aa = a_top * (1.0 - t) + a_bot * t;
                        (245.0, 246.0, 249.0, aa)
                    } else {
                        let a_bot = 0.42;
                        let a_top = 0.45;
                        let aa = a_top * (1.0 - t) + a_bot * t;
                        (34.0, 36.0, 42.0, aa)
                    }
                }
            },
            "blur" => {
                // Pure crystal GPU Gaussian blur (at 0%, 1/255 invisible veil keeps blur crystal-clear!)
                let aa = if op <= 0.005 {
                    1.0 / 255.0
                } else {
                    (op * 0.56).clamp(0.02, 0.58)
                };
                (nr, ng, nb, aa)
            }
            "acrylic" => {
                // Fluent frosted acrylic with subtle top micro-sheen
                let a_base = (0.14 + op * 0.72).clamp(0.14, 0.86);
                let sheen = (1.0 - t) * 0.04;
                (nr, ng, nb, (a_base + sheen).clamp(0.14, 0.90))
            }
            "normal" => {
                // Crisp native Windows 11 Light/Dark frosted surface (for Normal Dock Style!)
                if light {
                    (243.0, 243.0, 246.0, 0.78)
                } else {
                    (32.0, 32.0, 36.0, 0.78)
                }
            }
            "solid" => {
                let aa = op.clamp(0.15, 1.0);
                (nr, ng, nb, aa)
            }
            _ => (nr, ng, nb, 0.25),
        };

        // Texture-tuned top/bottom specular highlight for Floating Glass cards
        let glass_top_sheen = style == "glass" && y == 0 && !vis.full_bar && glass_tex != "soft";
        let glass_bot_sheen = style == "glass" && y == h - 1 && !vis.full_bar && glass_tex != "soft";
        if glass_top_sheen {
            let rim_a = match (glass_tex, light) {
                ("realistic", true) => 0.74,
                ("realistic", false) => 0.54,
                (_, true) => 0.44,
                (_, false) => 0.28,
            };
            r = 255.0;
            g = 255.0;
            b = 255.0;
            a = a.max(rim_a);
        } else if glass_bot_sheen && !vis.hide_border {
            let rim_a = match (glass_tex, light) {
                ("realistic", true) => 0.34,
                ("realistic", false) => 0.22,
                (_, true) => 0.18,
                (_, false) => 0.12,
            };
            r = 255.0;
            g = 255.0;
            b = 255.0;
            a = a.max(rim_a);
        }

        // Full-bar edge border line (only on the inner desktop-facing edge when !hide_border)
        let is_full_bar_edge_y = vis.full_bar
            && !vis.hide_border
            && ((edge == 3 && y == 0) || (edge == 1 && y == h - 1));
        // Realistic full-bar optical refraction band along desktop-facing edge
        let full_bar_caustic = if vis.full_bar && style == "glass" && glass_tex == "realistic" {
            let d_edge = match edge {
                1 => (h - 1 - y) as f32,
                3 => y as f32,
                _ => 999.0,
            };
            if d_edge < lens_depth {
                let u = 1.0 - (d_edge / lens_depth);
                u * u * if light { 0.22 } else { 0.16 }
            } else {
                0.0
            }
        } else {
            0.0
        };

        let row_start = (y * w * 4) as usize;
        let py = y as f32 + 0.5;

        for x in 0..w {
            let mut pr = r;
            let mut pg = g;
            let mut pb = b;
            let mut pa = a;

            if vis.full_bar {
                if full_bar_caustic > 0.002 {
                    let out_a = full_bar_caustic + pa * (1.0 - full_bar_caustic);
                    if out_a > 0.001 {
                        pr = (255.0 * full_bar_caustic + pr * pa * (1.0 - full_bar_caustic)) / out_a;
                        pg = (255.0 * full_bar_caustic + pg * pa * (1.0 - full_bar_caustic)) / out_a;
                        pb = (255.0 * full_bar_caustic + pb * pa * (1.0 - full_bar_caustic)) / out_a;
                        pa = out_a;
                    }
                }
                let on_edge = is_full_bar_edge_y
                    || (!vis.hide_border && ((edge == 0 && x == w - 1) || (edge == 2 && x == 0)));
                if on_edge {
                    if style == "glass" {
                        pr = 255.0;
                        pg = 255.0;
                        pb = 255.0;
                        pa = match (glass_tex, light) {
                            ("realistic", true) => 0.78,
                            ("realistic", false) => 0.56,
                            ("natural", true) => 0.46,
                            ("natural", false) => 0.30,
                            (_, true) => 0.16,
                            (_, false) => 0.12,
                        };
                    } else if light {
                        pr = 0.0;
                        pg = 0.0;
                        pb = 0.0;
                        pa = 0.12;
                    } else {
                        pr = 255.0;
                        pg = 255.0;
                        pb = 255.0;
                        pa = 0.16;
                    }
                }
            } else {
                // Floating Dock Card SDF for crisp perimeter rim, optical lens refraction & anti-aliased rounded corners
                let px = x as f32 + 0.5;
                let dist = rounded_rect_sdf(px, py, wf, hf, rad);

                if use_sdf_clip {
                    let cov = (0.5 - dist).clamp(0.0, 1.0);
                    if cov <= 0.001 {
                        let idx = row_start + (x as usize) * 4;
                        pixels[idx] = 0;
                        pixels[idx + 1] = 0;
                        pixels[idx + 2] = 0;
                        pixels[idx + 3] = 0;
                        continue;
                    }

                    // Realistic: curved-lens inner refraction caustic + refined prismatic bevel!
                    if style == "glass" && glass_tex == "realistic" && dist > -lens_depth && dist < 0.0 {
                        let lens = ((dist + lens_depth) / lens_depth).clamp(0.0, 1.0);
                        let lens2 = lens * lens;
                        let ux = (x as f32) / w_denom;
                        let top_arc = (1.0 - t).powf(1.8);
                        let bot_arc = t.powf(2.4);
                        let side_arc = ((ux - 0.5).abs() * 2.0).powf(2.2);
                        let caustic = lens2
                            * ((top_arc * if light { 0.26 } else { 0.20 })
                                + (bot_arc * if light { 0.13 } else { 0.09 })
                                + (side_arc * if light { 0.09 } else { 0.07 }));
                        if caustic > 0.002 {
                            // Subtle optical chromatic dispersion inside the curved outer 2.6px lens bevel
                            let bevel = ((dist + bevel_depth) / bevel_depth).clamp(0.0, 1.0);
                            let (cr, cg, cb) = if ux < 0.5 && t < 0.55 {
                                (236.0 + 19.0 * (1.0 - bevel), 250.0, 255.0)
                            } else if ux > 0.5 && t > 0.45 {
                                (255.0, 240.0 + 15.0 * (1.0 - bevel), 255.0)
                            } else {
                                (255.0, 255.0, 255.0)
                            };
                            let out_a = caustic + pa * (1.0 - caustic);
                            if out_a > 0.001 {
                                pr = (cr * caustic + pr * pa * (1.0 - caustic)) / out_a;
                                pg = (cg * caustic + pg * pa * (1.0 - caustic)) / out_a;
                                pb = (cb * caustic + pb * pa * (1.0 - caustic)) / out_a;
                                pa = out_a;
                            }
                        }
                    }

                    pa *= cov;
                }

                // Crisp anti-aliased inner glass/card perimeter border when !hide_border
                if !vis.hide_border && dist >= -1.40 && dist <= 0.25 {
                    let edge_w = (1.0 - ((dist + 0.55).abs() / 0.85)).clamp(0.0, 1.0);
                    let cov = (0.5 - dist).clamp(0.0, 1.0);
                    if edge_w > 0.0 && cov > 0.001 {
                        let (br, bg, bb, ba) = if style == "glass" {
                            match glass_tex {
                                "realistic" => {
                                    // High-clarity specular curved glass rim with top-lit brilliance
                                    let top_boost = (1.0 - t) * 0.42;
                                    let base_b = if light { 0.42 } else { 0.28 };
                                    (255.0, 255.0, 255.0, (base_b + top_boost).clamp(0.24, 0.86))
                                }
                                "natural" => {
                                    // Clean balanced satin glass hairline rim
                                    let top_boost = (1.0 - t) * 0.20;
                                    let base_b = if light { 0.26 } else { 0.18 };
                                    (255.0, 255.0, 255.0, (base_b + top_boost).clamp(0.14, 0.48))
                                }
                                _ => {
                                    // Soft whisper-quiet matte border (zero specular glare)
                                    if light {
                                        (255.0, 255.0, 255.0, 0.18)
                                    } else {
                                        (255.0, 255.0, 255.0, 0.11)
                                    }
                                }
                            }
                        } else if light {
                            (0.0, 0.0, 0.0, 0.12)
                        } else {
                            (255.0, 255.0, 255.0, 0.16)
                        };
                        let blend = ba * edge_w * cov;
                        // Porter-Duff "over" blend of crisp border onto glass surface
                        let out_a = blend + pa * (1.0 - blend);
                        if out_a > 0.001 {
                            pr = (br * blend + pr * pa * (1.0 - blend)) / out_a;
                            pg = (bg * blend + pg * pa * (1.0 - blend)) / out_a;
                            pb = (bb * blend + pb * pa * (1.0 - blend)) / out_a;
                            pa = out_a;
                        }
                    }
                }
            }

            let a_u8 = (pa * 255.0).round().clamp(0.0, 255.0) as u8;
            let af = (a_u8 as f32) / 255.0;
            let r_pm = (pr * af).round().clamp(0.0, 255.0) as u8;
            let g_pm = (pg * af).round().clamp(0.0, 255.0) as u8;
            let b_pm = (pb * af).round().clamp(0.0, 255.0) as u8;
            let idx = row_start + (x as usize) * 4;
            pixels[idx] = b_pm;
            pixels[idx + 1] = g_pm;
            pixels[idx + 2] = r_pm;
            pixels[idx + 3] = a_u8;
        }
    }
}

#[inline]
fn blend_over_pm(pixels: &mut [u8], w: i32, h: i32, x: i32, y: i32, r: f32, g: f32, b: f32, a: f32) {
    if x < 0 || y < 0 || x >= w || y >= h || a <= 0.002 {
        return;
    }
    let idx = ((y * w + x) * 4) as usize;
    let db = pixels[idx] as f32 / 255.0;
    let dg = pixels[idx + 1] as f32 / 255.0;
    let dr = pixels[idx + 2] as f32 / 255.0;
    let da = pixels[idx + 3] as f32 / 255.0;
    let sa = a.clamp(0.0, 1.0);
    let inv = 1.0 - sa;
    let out_a = sa + da * inv;
    let out_r = (r / 255.0) * sa + dr * inv;
    let out_g = (g / 255.0) * sa + dg * inv;
    let out_b = (b / 255.0) * sa + db * inv;
    pixels[idx] = (out_b * 255.0).round().clamp(0.0, 255.0) as u8;
    pixels[idx + 1] = (out_g * 255.0).round().clamp(0.0, 255.0) as u8;
    pixels[idx + 2] = (out_r * 255.0).round().clamp(0.0, 255.0) as u8;
    pixels[idx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

#[inline]
fn sd_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let denom = (bax * bax + bay * bay).max(1e-6);
    let h = ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0);
    let dx = pax - bax * h;
    let dy = pay - bay * h;
    (dx * dx + dy * dy).sqrt()
}

/// Paints the transparent clickable utility drawer overlay on the left side of the Right Dock card:
/// - Collapsed (`expand_t = 0`): crisp left-pointing chevron (`<`) + whisper-subtle hairline divider.
/// - Expanded (`expand_t = 1`): `[Task Manager] [Taskbar Settings] [>]` inside the same unified Right Dock card.
/// Uses `alpha = 1` inside the clipped rounded endcap so every pixel of the drawer area catches mouse
/// clicks & hover while staying 100% visually transparent (the glass surface comes seamlessly from `cards[tray_idx]`).
fn draw_util_dock_icons(
    pixels: &mut [u8],
    w: i32,
    h: i32,
    vis: &DockVisual,
    dpi: f32,
    is_vertical: bool,
    hover_idx: i8,
    pressed_idx: i8,
    scales: [f32; 4],
    expand_t: f32,
) {
    let wf = w as f32;
    let hf = h as f32;
    let shape = dock_corner_shape(vis);
    let rad = shape.radius_px(wf.max(hf * 2.0), hf.min(wf * 2.0), dpi, false);
    // Clip the outer (left for horizontal, top for vertical) rounded endcap to match the unified Right Dock card!
    let clip_sdf = |px: f32, py: f32| -> f32 {
        if rad <= 0.25 {
            return -10.0;
        }
        if is_vertical {
            let ext_h = (hf + rad * 2.0).max(rad * 2.0 + 4.0);
            rounded_rect_sdf(px, py, wf, ext_h, rad)
        } else {
            let ext_w = (wf + rad * 2.0).max(rad * 2.0 + 4.0);
            rounded_rect_sdf(px, py, ext_w, hf, rad)
        }
    };

    // 1. Mark clickable hit area with invisible alpha=1 inside the outer rounded clip
    for py in 0..h {
        let fy = py as f32 + 0.5;
        let row = (py * w * 4) as usize;
        for px in 0..w {
            let fx = px as f32 + 0.5;
            if clip_sdf(fx, fy) <= 0.0 {
                pixels[row + (px as usize) * 4 + 3] = 1;
            }
        }
    }

    let (ir, ig, ib): (f32, f32, f32) = if vis.is_light_surface {
        (24.0, 24.0, 28.0)
    } else {
        (246.0, 248.0, 252.0)
    };
    let (hr, hg, hb, ha_base): (f32, f32, f32, f32) = if vis.is_light_surface {
        (0.0, 0.0, 0.0, 0.09)
    } else {
        (255.0, 255.0, 255.0, 0.14)
    };

    // 2. Whisper-subtle 1px hairline separator next to Windows' native System Tray icons
    let sep_a = if vis.is_light_surface { 0.14 } else { 0.16 };
    if is_vertical {
        let sy = (h - (2.0 * dpi).round() as i32).clamp(1, h - 1);
        let pad = (14.0 * dpi).round() as i32;
        for px in pad..(w - pad).max(pad) {
            blend_over_pm(pixels, w, h, px, sy, ir, ig, ib, sep_a);
        }
    } else {
        let sx = (w - (2.0 * dpi).round() as i32).clamp(1, w - 1);
        let pad = (16.0 * dpi).round() as i32;
        for py in pad..(h - pad).max(pad) {
            blend_over_pm(pixels, w, h, sx, py, ir, ig, ib, sep_a);
        }
    }

    let home_w = UTIL_HOME_W_DIP * dpi;
    let toggle_w = UTIL_TOGGLE_W_DIP * dpi;
    let right_overlap = UTIL_RIGHT_OVERLAP_DIP * dpi;
    let (hcx, hcy) = if is_vertical {
        (wf * 0.5, hf - right_overlap - home_w * 0.5)
    } else {
        (wf - right_overlap - home_w * 0.5, hf * 0.5)
    };
    let (tcx, tcy) = if is_vertical {
        (wf * 0.5, hf - right_overlap - home_w - toggle_w * 0.5)
    } else {
        (wf - right_overlap - home_w - toggle_w * 0.5, hf * 0.5)
    };

    // 2b. Draw ALWAYS-VISIBLE Home (Show Desktop) button (idx = 3) immediately left of the tray divider!
    {
        let is_hov = hover_idx == 3;
        let is_prs = pressed_idx == 3;
        if is_hov || is_prs {
            let ha = if is_prs { ha_base * 1.45 } else { ha_base };
            let (bw, bh) = if is_vertical {
                (34.0 * dpi, 32.0 * dpi)
            } else {
                (32.0 * dpi, 34.0 * dpi)
            };
            let br = 6.0 * dpi;
            let x0 = (hcx - bw * 0.5 - 2.0).floor().max(0.0) as i32;
            let x1 = (hcx + bw * 0.5 + 2.0).ceil().min(wf) as i32;
            let y0 = (hcy - bh * 0.5 - 2.0).floor().max(0.0) as i32;
            let y1 = (hcy + bh * 0.5 + 2.0).ceil().min(hf) as i32;
            for py in y0..y1 {
                for px in x0..x1 {
                    let fx = px as f32 + 0.5;
                    let fy = py as f32 + 0.5;
                    let clip = (0.5 - clip_sdf(fx, fy)).clamp(0.0, 1.0);
                    if clip <= 0.002 {
                        continue;
                    }
                    let d = rounded_rect_sdf(fx - (hcx - bw * 0.5), fy - (hcy - bh * 0.5), bw, bh, br);
                    let cov = (0.5 - d).clamp(0.0, 1.0) * clip;
                    if cov > 0.002 {
                        blend_over_pm(pixels, w, h, px, py, hr, hg, hb, ha * cov);
                    }
                }
            }
        }

        // Crisp Fluent Home house outline (pitched roof + walls + centered door)
        let sc = scales[3] * if is_prs { 0.94 } else { 1.0 };
        let lift = (scales[3] - 1.0) * 7.0 * dpi;
        let icx = hcx;
        let icy = hcy - lift;
        let u = dpi * sc;
        let stroke = 0.86 * u;
        let segs: [(f32, f32, f32, f32); 9] = [
            // Pitched roof
            (-7.4 * u, -0.6 * u, 0.0, -7.0 * u),
            (0.0, -7.0 * u, 7.4 * u, -0.6 * u),
            // Side walls
            (-5.4 * u, -2.0 * u, -5.4 * u, 6.2 * u),
            (5.4 * u, -2.0 * u, 5.4 * u, 6.2 * u),
            // Base floor left & right of doorway
            (-5.4 * u, 6.2 * u, -2.0 * u, 6.2 * u),
            (2.0 * u, 6.2 * u, 5.4 * u, 6.2 * u),
            // Centered doorway frame
            (-2.0 * u, 6.2 * u, -2.0 * u, 1.4 * u),
            (-2.0 * u, 1.4 * u, 2.0 * u, 1.4 * u),
            (2.0 * u, 1.4 * u, 2.0 * u, 6.2 * u),
        ];
        let span = (13.0 * u).ceil() as i32;
        let x0 = (icx as i32 - span).max(0);
        let x1 = (icx as i32 + span + 1).min(w);
        let y0 = (icy as i32 - span).max(0);
        let y1 = (icy as i32 + span + 1).min(h);
        for py in y0..y1 {
            for px in x0..x1 {
                let fx = px as f32 + 0.5;
                let fy = py as f32 + 0.5;
                let clip = (0.5 - clip_sdf(fx, fy)).clamp(0.0, 1.0);
                if clip <= 0.002 {
                    continue;
                }
                let lx = fx - icx;
                let ly = fy - icy;
                let mut d_min = 999.0f32;
                for &(ax, ay, bx, by) in &segs {
                    let d = sd_segment(lx, ly, ax, ay, bx, by) - stroke;
                    if d < d_min {
                        d_min = d;
                    }
                }
                let cov = (0.5 - d_min).clamp(0.0, 1.0) * clip;
                if cov > 0.002 {
                    blend_over_pm(pixels, w, h, px, py, ir, ig, ib, 0.94 * cov);
                }
            }
        }
    }

    // 3. Draw Toggle Arrow button (< when collapsed, rotates smoothly 180 deg to > when expanded!)
    {
        let is_hov = hover_idx == 2;
        let is_prs = pressed_idx == 2;
        if is_hov || is_prs {
            let ha = if is_prs { ha_base * 1.45 } else { ha_base };
            let (bw, bh) = if is_vertical {
                (34.0 * dpi, 22.0 * dpi)
            } else {
                (22.0 * dpi, 34.0 * dpi)
            };
            let br = 6.0 * dpi;
            let x0 = (tcx - bw * 0.5 - 2.0).floor().max(0.0) as i32;
            let x1 = (tcx + bw * 0.5 + 2.0).ceil().min(wf) as i32;
            let y0 = (tcy - bh * 0.5 - 2.0).floor().max(0.0) as i32;
            let y1 = (tcy + bh * 0.5 + 2.0).ceil().min(hf) as i32;
            for py in y0..y1 {
                for px in x0..x1 {
                    let fx = px as f32 + 0.5;
                    let fy = py as f32 + 0.5;
                    let clip = (0.5 - clip_sdf(fx, fy)).clamp(0.0, 1.0);
                    if clip <= 0.002 {
                        continue;
                    }
                    let d = rounded_rect_sdf(fx - (tcx - bw * 0.5), fy - (tcy - bh * 0.5), bw, bh, br);
                    let cov = (0.5 - d).clamp(0.0, 1.0) * clip;
                    if cov > 0.002 {
                        blend_over_pm(pixels, w, h, px, py, hr, hg, hb, ha * cov);
                    }
                }
            }
        }

        // Smooth 180-deg rotating chevron: left (<) -> right (>) on horizontal, up (^) -> down (v) on vertical
        let sc = scales[2] * if is_prs { 0.92 } else { 1.0 };
        let u = dpi * sc;
        let base_ang = if is_vertical { std::f32::consts::FRAC_PI_2 } else { 0.0 };
        let ang = base_ang + std::f32::consts::PI * expand_t.clamp(0.0, 1.0);
        let (ca, sa) = (ang.cos(), ang.sin());
        let rot = |x: f32, y: f32| -> (f32, f32) { (x * ca - y * sa, x * sa + y * ca) };
        // Pointing left (-x) at ang=0
        let p_top = rot(2.6 * u, -4.8 * u);
        let p_tip = rot(-2.4 * u, 0.0);
        let p_bot = rot(2.6 * u, 4.8 * u);
        let stroke = 0.95 * u;
        let span = (10.0 * u).ceil() as i32;
        let x0 = (tcx as i32 - span).max(0);
        let x1 = (tcx as i32 + span + 1).min(w);
        let y0 = (tcy as i32 - span).max(0);
        let y1 = (tcy as i32 + span + 1).min(h);
        let arrow_a = if is_hov || is_prs { 0.96 } else { 0.84 };
        for py in y0..y1 {
            for px in x0..x1 {
                let lx = (px as f32 + 0.5) - tcx;
                let ly = (py as f32 + 0.5) - tcy;
                let d1 = sd_segment(lx, ly, p_top.0, p_top.1, p_tip.0, p_tip.1) - stroke;
                let d2 = sd_segment(lx, ly, p_tip.0, p_tip.1, p_bot.0, p_bot.1) - stroke;
                let cov = (0.5 - d1.min(d2)).clamp(0.0, 1.0);
                if cov > 0.002 {
                    blend_over_pm(pixels, w, h, px, py, ir, ig, ib, arrow_a * cov);
                }
            }
        }
    }

    // 4. Draw sliding Task Manager (0) & Taskbar Settings (1) icons when drawer opens (expand_t > 0.08)
    let icon_alpha = ((expand_t - 0.12) / 0.88).clamp(0.0, 1.0);
    if icon_alpha <= 0.005 {
        return;
    }

    let slide_off = (1.0 - expand_t.clamp(0.0, 1.0)) * 22.0 * dpi;
    let slot_step = 38.0 * dpi;
    let gear_axis = (if is_vertical { tcy } else { tcx }) - toggle_w * 0.5 - 2.0 * dpi - slot_step * 0.5 + slide_off;
    let tm_axis = gear_axis - slot_step;

    let centers = if is_vertical {
        [(wf * 0.5, tm_axis), (wf * 0.5, gear_axis)]
    } else {
        [(tm_axis, hf * 0.5), (gear_axis, hf * 0.5)]
    };

    let box_sz = 34.0 * dpi;
    let box_r = 6.0 * dpi;

    for idx in 0..2usize {
        let (cx, cy) = centers[idx];
        let is_hov = hover_idx == idx as i8;
        let is_prs = pressed_idx == idx as i8;

        // Subtle Fluent hover / press rounded square (strictly clipped inside pill endcap)
        if is_hov || is_prs {
            let ha = (if is_prs { ha_base * 1.45 } else { ha_base }) * icon_alpha;
            let x0 = (cx - box_sz * 0.5 - 2.0).floor().max(0.0) as i32;
            let x1 = (cx + box_sz * 0.5 + 2.0).ceil().min(wf) as i32;
            let y0 = (cy - box_sz * 0.5 - 2.0).floor().max(0.0) as i32;
            let y1 = (cy + box_sz * 0.5 + 2.0).ceil().min(hf) as i32;
            for py in y0..y1 {
                for px in x0..x1 {
                    let fx = px as f32 + 0.5;
                    let fy = py as f32 + 0.5;
                    let clip = (0.5 - clip_sdf(fx, fy)).clamp(0.0, 1.0);
                    if clip <= 0.002 {
                        continue;
                    }
                    let d = rounded_rect_sdf(
                        fx - (cx - box_sz * 0.5),
                        fy - (cy - box_sz * 0.5),
                        box_sz,
                        box_sz,
                        box_r,
                    );
                    let cov = (0.5 - d).clamp(0.0, 1.0) * clip;
                    if cov > 0.002 {
                        blend_over_pm(pixels, w, h, px, py, hr, hg, hb, ha * cov);
                    }
                }
            }
        }

        // Anti-aliased vector icon with smooth hover scale & subtle upward lift
        let sc = scales[idx] * if is_prs { 0.94 } else { 1.0 };
        let lift = (scales[idx] - 1.0) * 7.5 * dpi;
        let icx = cx;
        let icy = cy - lift;
        let unit = dpi * sc;

        let span = (15.0 * unit).ceil() as i32;
        let x0 = (icx as i32 - span).max(0);
        let x1 = (icx as i32 + span + 1).min(w);
        let y0 = (icy as i32 - span).max(0);
        let y1 = (icy as i32 + span + 1).min(h);

        if idx == 0 {
            let fw = 17.5 * unit;
            let fh = 13.5 * unit;
            let fr = 2.5 * unit;
            let stroke = 0.85 * unit;
            let pts: [(f32, f32); 6] = [
                (-6.0 * unit, 1.0 * unit),
                (-2.9 * unit, 1.0 * unit),
                (-1.1 * unit, -3.3 * unit),
                (1.1 * unit, 3.6 * unit),
                (3.1 * unit, -0.8 * unit),
                (6.0 * unit, -0.8 * unit),
            ];
            for py in y0..y1 {
                for px in x0..x1 {
                    let fx = px as f32 + 0.5;
                    let fy = py as f32 + 0.5;
                    let clip = (0.5 - clip_sdf(fx, fy)).clamp(0.0, 1.0);
                    if clip <= 0.002 {
                        continue;
                    }
                    let lx = fx - icx;
                    let ly = fy - icy;
                    let d_box = rounded_rect_sdf(lx + fw * 0.5, ly + fh * 0.5, fw, fh, fr).abs() - stroke;
                    let mut d_wave = 999.0f32;
                    for s in 0..5 {
                        let d = sd_segment(lx, ly, pts[s].0, pts[s].1, pts[s + 1].0, pts[s + 1].1)
                            - (0.80 * unit);
                        if d < d_wave {
                            d_wave = d;
                        }
                    }
                    let d = d_box.min(d_wave);
                    let cov = (0.5 - d).clamp(0.0, 1.0) * clip;
                    if cov > 0.002 {
                        blend_over_pm(pixels, w, h, px, py, ir, ig, ib, 0.94 * icon_alpha * cov);
                    }
                }
            }
        } else {
            let r_base = 6.0 * unit;
            let r_tooth = 1.95 * unit;
            let r_hole = 3.0 * unit;
            for py in y0..y1 {
                for px in x0..x1 {
                    let fx = px as f32 + 0.5;
                    let fy = py as f32 + 0.5;
                    let clip = (0.5 - clip_sdf(fx, fy)).clamp(0.0, 1.0);
                    if clip <= 0.002 {
                        continue;
                    }
                    let lx = fx - icx;
                    let ly = fy - icy;
                    let r = (lx * lx + ly * ly).sqrt();
                    let ang = ly.atan2(lx);
                    let tooth = ((ang * 8.0).cos() * 2.2).clamp(-1.0, 1.0) * 0.5 + 0.5;
                    let outer_r = r_base + r_tooth * tooth;
                    let d_outer = r - outer_r;
                    let d_inner = r_hole - r;
                    let d = d_outer.max(d_inner);
                    let cov = (0.5 - d).clamp(0.0, 1.0) * clip;
                    if cov > 0.002 {
                        blend_over_pm(pixels, w, h, px, py, ir, ig, ib, 0.94 * icon_alpha * cov);
                    }
                }
            }
        }
    }
}

unsafe fn render_util_dock(st: &mut DockThreadState, show: bool) {
    let hwnd = st.util.hwnd;
    let r = st.util.rect;
    let w = r.width();
    let h = r.height();
    if hwnd.0.is_null() || w < 18 || h < 18 {
        return;
    }
    let sdc = GetDC(HWND::default());
    if sdc.is_invalid() {
        return;
    }
    let mdc = CreateCompatibleDC(sdc);
    if mdc.is_invalid() {
        let _ = ReleaseDC(HWND::default(), sdc);
        return;
    }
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
    let mut bits_ptr: *mut c_void = std::ptr::null_mut();
    if let Ok(hbmp) = CreateDIBSection(mdc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) {
        if !bits_ptr.is_null() {
            let pixels = std::slice::from_raw_parts_mut(bits_ptr as *mut u8, (w * h * 4) as usize);
            // Pure transparent overlay — background glass is rendered seamlessly by cards[tray_idx]!
            pixels.fill(0);
            let is_v = st.last_edge == 0 || st.last_edge == 2;
            draw_util_dock_icons(
                pixels,
                w,
                h,
                &st.vis,
                st.last_dpi_scale,
                is_v,
                st.util.hover_idx,
                st.util.pressed_idx,
                st.util.scales,
                st.util.expand_t,
            );
            let old = SelectObject(mdc, hbmp);
            let pt_dst = POINT { x: r.left, y: r.top };
            let sz = SIZE { cx: w, cy: h };
            let pt_src = POINT { x: 0, y: 0 };
            let bf = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                sdc,
                Some(&pt_dst),
                Some(&sz),
                mdc,
                Some(&pt_src),
                COLORREF(0),
                Some(&bf),
                ULW_ALPHA,
            );
            SelectObject(mdc, old);
        }
        let _ = DeleteObject(hbmp);
    }
    let _ = DeleteDC(mdc);
    let _ = ReleaseDC(HWND::default(), sdc);

    let flags = if show || !st.util.visible {
        st.util.visible = true;
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW
    } else {
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE
    };
    let _ = SetWindowPos(hwnd, HWND(-1isize as *mut _), 0, 0, 0, 0, flags);
}

/// Extends the Right System Tray Dock Card leftward (or upward on vertical taskbars) to embed
/// the collapsible Utility Drawer (`<` when collapsed, `[Task Manager] [Taskbar Settings] [>]`
/// when expanded) inside ONE seamless unified glass pill!
/// Returns `(merged_right_dock_card, clickable_transparent_util_overlay_rect)`.
fn compute_right_tray_with_drawer(
    native_tray: PillRect,
    prev_card_end: Option<i32>,
    mon_rc: RECT,
    edge: u32,
    dpi: f32,
    shape: DockCornerShape,
    expand_t: f32,
) -> (PillRect, PillRect) {
    let is_v = edge == 0 || edge == 2;
    let cap_pad = match shape {
        DockCornerShape::Round => 10.0,
        DockCornerShape::Rounded => 7.0,
        DockCornerShape::Square => 6.0,
    } * dpi;
    let home_w = UTIL_HOME_W_DIP * dpi;
    let toggle_w = UTIL_TOGGLE_W_DIP * dpi;
    let drawer_extra = UTIL_DRAWER_EXTRA_DIP * dpi;
    let inset = (4.0 * dpi).round() as i32;
    let overlap = (UTIL_RIGHT_OVERLAP_DIP * dpi).round() as i32;
    let gap = (8.0 * dpi).round() as i32;
    let margin = (DOCK_EDGE_MARGIN_DIP * dpi).round() as i32;

    if is_v {
        let anchor_y = native_tray.top + inset;
        let collapsed_top = anchor_y - (home_w + toggle_w + cap_pad).round() as i32;
        let min_top = prev_card_end.map(|b| b + gap).unwrap_or(mon_rc.top + margin);
        let max_extra = (collapsed_top - min_top).max(0).min(drawer_extra.round() as i32);
        let cur_extra = (max_extra as f32 * expand_t.clamp(0.0, 1.0)).round() as i32;
        let card_top = (collapsed_top - cur_extra).max(min_top).min(native_tray.top);
        let merged = PillRect {
            left: native_tray.left,
            top: card_top,
            right: native_tray.right,
            bottom: native_tray.bottom,
        };
        let util_rc = PillRect {
            left: native_tray.left,
            top: card_top,
            right: native_tray.right,
            bottom: (anchor_y + overlap).min(native_tray.bottom),
        };
        (merged, util_rc)
    } else {
        let anchor_x = native_tray.left + inset;
        let collapsed_left = anchor_x - (home_w + toggle_w + cap_pad).round() as i32;
        let min_left = prev_card_end.map(|r| r + gap).unwrap_or(mon_rc.left + margin);
        let max_extra = (collapsed_left - min_left).max(0).min(drawer_extra.round() as i32);
        let cur_extra = (max_extra as f32 * expand_t.clamp(0.0, 1.0)).round() as i32;
        let card_left = (collapsed_left - cur_extra).max(min_left).min(native_tray.left);
        let merged = PillRect {
            left: card_left,
            top: native_tray.top,
            right: native_tray.right,
            bottom: native_tray.bottom,
        };
        let util_rc = PillRect {
            left: card_left,
            top: native_tray.top,
            right: (anchor_x + overlap).min(native_tray.right),
            bottom: native_tray.bottom,
        };
        (merged, util_rc)
    }
}

enum DockMeasure {
    HideNow,
    SlidOffscreen(HWND, u32, RECT),
    HoldLast(HWND, u32, RECT, RECT, f32),
    TransientEmpty(HWND, u32),
    Ready(HWND, u32, RECT, f32, Vec<PillRect>, Option<PillRect>),
}

/// Checks if a Dock Card aligned to `tb_rc` has slid completely offscreen (Auto-Hide).
fn is_slid_offscreen(edge: u32, tb_rc: RECT, mon_rc: RECT, expand_v: i32) -> bool {
    match edge {
        0 => tb_rc.right + expand_v <= mon_rc.left,
        1 => tb_rc.bottom + expand_v <= mon_rc.top,
        2 => tb_rc.left - expand_v >= mon_rc.right,
        _ => tb_rc.top - expand_v >= mon_rc.bottom,
    }
}

/// Moves ALL already-rendered Glass Dock Cards + Utility Dock Card in ONE atomic DWM batch
/// (`BeginDeferWindowPos` / `EndDeferWindowPos`) at 120fps lockstep with `Shell_TrayWnd`!
unsafe fn shift_cards_to_tb_rect(
    st: &mut DockThreadState,
    tb_hwnd: HWND,
    edge: u32,
    tb_rc: RECT,
    mon_rc: RECT,
    dpi_scale: f32,
) {
    let expand_v = (DOCK_EXPAND_V_DIP * dpi_scale).round() as i32;
    if is_slid_offscreen(edge, tb_rc, mon_rc, expand_v) {
        hide_cards_visual_only(st);
        return;
    }
    let is_vertical = edge == 0 || edge == 2;
    let optical_live = optical_mode_for(&st.vis).is_some();
    let was_any_vis = st.cards.iter().any(|c| c.visible);
    let repaint_now = st.pending_repaint || optical_live;
    if st.pending_repaint {
        st.pending_repaint = false;
    }
    let mut hdwp = if optical_live { None } else { BeginDeferWindowPos(4).ok() };

    for i in 0..3 {
        if !st.cards[i].has_target || !st.cards[i].cur.valid() || st.cards[i].hwnd.0.is_null() {
            continue;
        }
        let (nx, ny) = if is_vertical {
            let left = tb_rc.left - expand_v;
            let w = st.cards[i].cur.width();
            st.cards[i].cur.left = left;
            st.cards[i].cur.right = left + w;
            st.cards[i].target.left = left;
            st.cards[i].target.right = left + w;
            st.cards[i].cur_f[0] = st.cards[i].cur.left as f32;
            st.cards[i].cur_f[2] = st.cards[i].cur.right as f32;
            (left, st.cards[i].cur.top)
        } else {
            let top = tb_rc.top - expand_v;
            let h = st.cards[i].cur.height();
            st.cards[i].cur.top = top;
            st.cards[i].cur.bottom = top + h;
            st.cards[i].target.top = top;
            st.cards[i].target.bottom = top + h;
            st.cards[i].cur_f[1] = st.cards[i].cur.top as f32;
            st.cards[i].cur_f[3] = st.cards[i].cur.bottom as f32;
            (st.cards[i].cur.left, top)
        };
        let became_vis = !st.cards[i].visible;
        if repaint_now {
            let hwnd = st.cards[i].hwnd;
            let r = st.cards[i].cur;
            render_layered_card(
                hwnd,
                tb_hwnd,
                r,
                &st.vis,
                edge,
                dpi_scale,
                st.win11,
                became_vis,
                &mut st.natural_luts[i],
            );
            if became_vis {
                st.cards[i].visible = true;
            }
        }
        if !optical_live {
            let flags = if became_vis {
                st.cards[i].visible = true;
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW
            } else {
                SWP_NOSIZE | SWP_NOACTIVATE
            };
            if let Some(dwp) = hdwp {
                hdwp = DeferWindowPos(dwp, st.cards[i].hwnd, tb_hwnd, nx, ny, 0, 0, flags).ok();
            } else {
                let _ = SetWindowPos(st.cards[i].hwnd, tb_hwnd, nx, ny, 0, 0, flags);
            }
        }
    }

    // Move transparent Utility Drawer Overlay in the EXACT same atomic DWM frame!
    if !st.vis.full_bar && st.util.rect.valid() && !st.util.hwnd.0.is_null() {
        let (ux, uy) = if is_vertical {
            let left = tb_rc.left - expand_v;
            let w = st.util.rect.width();
            st.util.rect.left = left;
            st.util.rect.right = left + w;
            if st.util.native_tray_rect.valid() {
                let nw = st.util.native_tray_rect.width();
                st.util.native_tray_rect.left = left;
                st.util.native_tray_rect.right = left + nw;
            }
            (left, st.util.rect.top)
        } else {
            let top = tb_rc.top - expand_v;
            let h = st.util.rect.height();
            st.util.rect.top = top;
            st.util.rect.bottom = top + h;
            if st.util.native_tray_rect.valid() {
                let nh = st.util.native_tray_rect.height();
                st.util.native_tray_rect.top = top;
                st.util.native_tray_rect.bottom = top + nh;
            }
            (st.util.rect.left, top)
        };
        let became_vis = !st.util.visible;
        if became_vis || st.pending_repaint {
            render_util_dock(st, became_vis);
        } else {
            let uflags = SWP_NOSIZE | SWP_NOACTIVATE;
            if let Some(dwp) = hdwp {
                hdwp = DeferWindowPos(dwp, st.util.hwnd, HWND(-1isize as *mut _), ux, uy, 0, 0, uflags).ok();
            } else {
                let _ = SetWindowPos(st.util.hwnd, HWND(-1isize as *mut _), ux, uy, 0, 0, uflags);
            }
        }
    }

    if let Some(dwp) = hdwp {
        let _ = EndDeferWindowPos(dwp);
    }

    if optical_live {
        sync_optical_glass_capture(st);
        if !was_any_vis {
            glass::wake_optical_capture();
        }
    }
}

/// Ultra-fast 8ms (120fps) follower active ONLY while `Shell_TrayWnd` is sliding down/up!
unsafe fn tick_slide_follow(st: &mut DockThreadState) {
    if !st.vis.active || st.vis.full_bar {
        let _ = KillTimer(st.ctrl_hwnd, TIMER_SLIDE);
        st.slide_tracking = false;
        if !st.animating && !st.util.animating {
            set_dock_hi_res(false);
        }
        return;
    }
    let Some((tb_hwnd, edge, tb_rc, mon_rc, _work_rc, _win_ah)) = check_taskbar_ready(st) else {
        let _ = KillTimer(st.ctrl_hwnd, TIMER_SLIDE);
        st.slide_tracking = false;
        if st.vis.tap_owns_lift {
            hide_cards_visual_only(st);
        } else {
            hide_all_cards(st, false);
        }
        return;
    };
    let dpi_scale = get_dpi_scale(tb_hwnd);
    if tb_rc != st.last_tb_rc {
        st.last_tb_rc = tb_rc;
        st.last_mon_rc = mon_rc;
        st.last_tb_hwnd = tb_hwnd;
        st.last_edge = edge;
        st.last_dpi_scale = dpi_scale;
        st.slide_idle_ticks = 0;
        shift_cards_to_tb_rect(st, tb_hwnd, edge, tb_rc, mon_rc, dpi_scale);
    } else {
        st.slide_idle_ticks = st.slide_idle_ticks.saturating_add(1);
        if st.slide_idle_ticks >= 8 {
            let _ = KillTimer(st.ctrl_hwnd, TIMER_SLIDE);
            st.slide_tracking = false;
            if !st.animating && !st.util.animating {
                set_dock_hi_res(false);
            }
        }
    }
}

unsafe fn poll_and_update_layout(st: &mut DockThreadState, force_repaint: bool) {
    if !st.vis.active {
        st.empty_uia_streak = 0;
        hide_all_cards(st, true);
        return;
    }

    st.poll_tick = st.poll_tick.wrapping_add(1);

    // Always inspect live Shell_TrayWnd rect first so slide transitions engage cleanly!
    let Some((tb_hwnd, edge, raw_tb_rc, mon_rc, work_rc, win_auto_hide)) =
        check_taskbar_ready(st)
    else {
        st.empty_uia_streak = 0;
        // When Win11 TAP owns Shell_TrayWnd (floating/auto-hide), NEVER call restore_taskbar_position_only
        // on transient fullscreen/hide checks — that would bypass TAP's subclass and shove the taskbar flush to bottom!
        if st.vis.tap_owns_lift {
            hide_cards_visual_only(st);
        } else {
            hide_all_cards(st, false);
        }
        return;
    };

    let dpi_scale = get_dpi_scale(tb_hwnd);
    sync_dock_work_area(st, edge, raw_tb_rc, mon_rc, work_rc, win_auto_hide, dpi_scale);
    let tb_rc = sync_taskbar_lift(st, tb_hwnd, edge, raw_tb_rc, mon_rc, win_auto_hide, dpi_scale);
    if !st.vis.full_bar && st.taskbar_lifted {
        sync_search_flyout_lift(edge, tb_rc, mon_rc, dpi_scale);
    }
    let tb_moved = tb_rc != st.last_tb_rc && st.last_tb_rc.right > st.last_tb_rc.left;
    let expand_v = (DOCK_EXPAND_V_DIP * dpi_scale).round() as i32;

    if !st.vis.full_bar && st.vis.dock_autohide && is_slid_offscreen(edge, tb_rc, mon_rc, expand_v) {
        st.last_tb_hwnd = tb_hwnd;
        st.last_tb_rc = tb_rc;
        st.last_edge = edge;
        st.last_dpi_scale = dpi_scale;
        hide_cards_visual_only(st);
        return;
    }

    // If Shell_TrayWnd is actively sliding (Auto-Hide), lock onto it at 120fps without UIA stalls!
    if !st.vis.full_bar && tb_moved && st.cards.iter().any(|c| c.has_target && c.cur.valid()) {
        st.last_tb_hwnd = tb_hwnd;
        st.last_tb_rc = tb_rc;
        st.last_mon_rc = mon_rc;
        st.last_edge = edge;
        st.last_dpi_scale = dpi_scale;
        shift_cards_to_tb_rect(st, tb_hwnd, edge, tb_rc, mon_rc, dpi_scale);
        if !st.slide_tracking {
            st.slide_tracking = true;
            st.slide_idle_ticks = 0;
            set_dock_hi_res(true);
            let _ = SetTimer(st.ctrl_hwnd, TIMER_SLIDE, 8, None);
        }
        if !force_repaint {
            return;
        }
    }

    // While TAP is pushing 120fps slide frames directly via WM_DOCK_SLIDE_SYNC, skip polling/UIA
    // completely so zero UIA stall can ever interrupt the silky slide animation!
    if !force_repaint
        && st
            .last_tap_slide_at
            .map(|t| t.elapsed() < Duration::from_millis(160))
            .unwrap_or(false)
    {
        return;
    }

    let uia_period = if st.poll_interval_ms <= 60 { 12 } else { 3 };
    let run_uia = force_repaint
        || st.vis.full_bar
        || (st.poll_tick % uia_period == 1)
        || !st.cards.iter().any(|c| c.visible);

    if !run_uia {
        st.last_tb_hwnd = tb_hwnd;
        st.last_tb_rc = tb_rc;
        st.last_mon_rc = mon_rc;
        st.last_edge = edge;
        st.last_dpi_scale = dpi_scale;
        for slot in &st.cards {
            if slot.visible {
                ensure_below_taskbar(slot.hwnd, tb_hwnd);
            }
        }
        return;
    }

    // During fresh cold Windows boot (<2 min uptime), skip cross-process UIA if Explorer's
    // Shell_TrayWnd UI thread is momentarily saturated so we never add lag to logon!
    if GetTickCount64() < 120_000 {
        let mut res = 0usize;
        let responsive = SendMessageTimeoutW(
            tb_hwnd,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            60,
            Some(&mut res),
        )
        .0 != 0;
        if !responsive {
            return;
        }
    }

    let (tb_hwnd, edge, tb_rc, dpi_scale, mut pills, _widget_pill) =
        match measure_dock_pills(st, tb_hwnd, edge, tb_rc, mon_rc, dpi_scale) {
            DockMeasure::HideNow => {
                st.empty_uia_streak = 0;
                if st.vis.tap_owns_lift {
                    hide_cards_visual_only(st);
                } else {
                    hide_all_cards(st, false);
                }
                return;
            }
            DockMeasure::SlidOffscreen(tb, e, rc) => {
                st.last_tb_hwnd = tb;
                st.last_tb_rc = rc;
                st.last_mon_rc = mon_rc;
                st.last_edge = e;
                hide_cards_visual_only(st);
                return;
            }
            DockMeasure::HoldLast(tb, e, rc, mon, d) => {
                // Keep exact horizontal Dock cards rock-steady during right-click context menu / Start Menu / flyouts!
                st.empty_uia_streak = 0;
                st.last_tb_hwnd = tb;
                st.last_tb_rc = rc;
                st.last_mon_rc = mon;
                st.last_edge = e;
                st.last_dpi_scale = d;
                shift_cards_to_tb_rect(st, tb, e, rc, mon, d);
                return;
            }
            DockMeasure::TransientEmpty(tb, e) => {
                st.last_tb_hwnd = tb;
                st.last_edge = e;
                st.empty_uia_streak = st.empty_uia_streak.saturating_add(1);
                if st.empty_uia_streak >= 4 && !st.win11 {
                    hide_all_cards(st, false);
                } else {
                    for slot in &st.cards {
                        if slot.visible {
                            ensure_below_taskbar(slot.hwnd, tb);
                        }
                    }
                }
                return;
            }
            DockMeasure::Ready(tb, e, rc, d, p, wp) => {
                st.empty_uia_streak = 0;
                (tb, e, rc, d, p, wp)
            }
        };

    let prev_vis_count = st.cards.iter().filter(|c| c.visible).count();
    let count_changed = !st.vis.full_bar && prev_vis_count > 0 && pills.len() != prev_vis_count;

    // Stabilize the raw native System Tray card's main-axis span against Windows 11's 180-deg
    // chevron rotation AABB bulge (~200ms) and clock-second micro-jitter (<=5px)!
    if count_changed {
        st.tray_stable_since = None;
        st.pending_jump = None;
    } else if !st.vis.full_bar && pills.len() >= 2 {
        let tray_idx = pills.len() - 1;
        if tray_idx < st.cards.len() {
            let slot = &st.cards[tray_idx];
            let prev_native = if st.util.native_tray_rect.valid() {
                st.util.native_tray_rect
            } else {
                slot.target
            };
            if slot.visible && prev_native.valid() {
                let is_v = edge == 0 || edge == 2;
                let cur = prev_native;
                let cand = pills[tray_idx];
                let d_main = if is_v {
                    (cand.top - cur.top).abs().max((cand.bottom - cur.bottom).abs())
                } else {
                    (cand.left - cur.left).abs().max((cand.right - cur.right).abs())
                };
                if d_main == 0 || d_main > (40.0 * dpi_scale).round() as i32 {
                    st.tray_stable_since = None;
                } else if d_main <= (5.0 * dpi_scale).round() as i32 {
                    if is_v {
                        pills[tray_idx].top = cur.top;
                        pills[tray_idx].bottom = cur.bottom;
                    } else {
                        pills[tray_idx].left = cur.left;
                        pills[tray_idx].right = cur.right;
                    }
                    st.tray_stable_since = None;
                } else {
                    let now = Instant::now();
                    let still_same = st.tray_stable_since.map(|(prev, _)| {
                        if is_v {
                            (prev.top - cand.top).abs() <= 4 && (prev.bottom - cand.bottom).abs() <= 4
                        } else {
                            (prev.left - cand.left).abs() <= 4 && (prev.right - cand.right).abs() <= 4
                        }
                    }).unwrap_or(false);
                    let ready = if still_same {
                        st.tray_stable_since
                            .map(|(_, since)| now.duration_since(since) >= Duration::from_millis(320))
                            .unwrap_or(false)
                    } else {
                        st.tray_stable_since = Some((cand, now));
                        false
                    };
                    if !ready {
                        if is_v {
                            pills[tray_idx].top = cur.top;
                            pills[tray_idx].bottom = cur.bottom;
                        } else {
                            pills[tray_idx].left = cur.left;
                            pills[tray_idx].right = cur.right;
                        }
                    } else {
                        st.tray_stable_since = None;
                    }
                }
            }
        }
    }

    // 2-poll debounce guard on sudden large width expansion (>60px) so a 1-frame Explorer button click
    // animation NEVER causes the Apps Dock to jump wide and snap back!
    if !st.vis.full_bar && !force_repaint && !count_changed {
        let is_v = edge == 0 || edge == 2;
        let tray_idx = pills.len().saturating_sub(1);
        let sudden_widen = pills.iter().enumerate().any(|(i, p)| {
            let slot = &st.cards[i];
            if !slot.visible || !slot.target.valid() {
                return false;
            }
            let ref_r = if i == tray_idx && pills.len() >= 2 && st.util.native_tray_rect.valid() {
                st.util.native_tray_rect
            } else {
                slot.target
            };
            let cur_span = if is_v { ref_r.height() } else { ref_r.width() };
            let new_span = if is_v { p.height() } else { p.width() };
            new_span - cur_span > 60
        });
        if sudden_widen {
            if st.pending_jump.as_ref() != Some(&pills) {
                st.pending_jump = Some(pills);
                return;
            }
        }
        st.pending_jump = None;
    }

    st.last_tb_hwnd = tb_hwnd;
    st.last_tb_rc = tb_rc;
    st.last_mon_rc = mon_rc;
    st.last_edge = edge;
    st.last_dpi_scale = dpi_scale;

    // Make empty taskbar space 100% click-through in Dock Mode (covers ONLY native Shell_TrayWnd items,
    // excluding our embedded utility drawer so right-clicks on the drawer never trigger Windows menu!)
    apply_taskbar_clickthrough_rgn(st, tb_hwnd, tb_rc, edge, &pills);

    // Embed the collapsible Utility Drawer (< / [Task Manager][Settings][>]) seamlessly into the left
    // side of the Right System Tray Dock Card!
    let mut util_overlay_rect: Option<PillRect> = None;
    if !st.vis.full_bar && pills.len() >= 2 {
        let tray_idx = pills.len() - 1;
        let is_v = edge == 0 || edge == 2;
        let native_tray = pills[tray_idx];
        st.util.tray_idx = tray_idx;
        st.util.native_tray_rect = native_tray;
        let prev_end = Some(if is_v {
            pills[tray_idx - 1].bottom
        } else {
            pills[tray_idx - 1].right
        });
        let (merged_tray, util_rc) = compute_right_tray_with_drawer(
            native_tray,
            prev_end,
            mon_rc,
            edge,
            dpi_scale,
            dock_corner_shape(&st.vis),
            st.util.expand_t,
        );
        pills[tray_idx] = merged_tray;
        util_overlay_rect = Some(util_rc);
    }

    let do_repaint = force_repaint || st.pending_repaint;
    st.pending_repaint = false;
    let mut need_anim = false;
    for i in 0..3 {
        if let Some(target) = pills.get(i).copied() {
            let hwnd = st.cards[i].hwnd;
            st.cards[i].target = target;
            st.cards[i].has_target = true;

            if !st.cards[i].visible || !st.cards[i].cur.valid() {
                st.cards[i].cur = target;
                st.cards[i].cur_f = [target.left as f32, target.top as f32, target.right as f32, target.bottom as f32];
                render_layered_card(
                    hwnd, tb_hwnd, target, &st.vis, edge, dpi_scale, st.win11, true, &mut st.natural_luts[i],
                );
                st.cards[i].visible = true;
            } else if st.cards[i].cur != target {
                let jump = (st.cards[i].cur.left - target.left).abs()
                    + (st.cards[i].cur.top - target.top).abs()
                    + (st.cards[i].cur.right - target.right).abs()
                    + (st.cards[i].cur.bottom - target.bottom).abs();
                if st.vis.full_bar || count_changed || jump > 360 {
                    st.cards[i].cur = target;
                    st.cards[i].cur_f = [target.left as f32, target.top as f32, target.right as f32, target.bottom as f32];
                    render_layered_card(
                        hwnd, tb_hwnd, target, &st.vis, edge, dpi_scale, st.win11, false, &mut st.natural_luts[i],
                    );
                } else {
                    if do_repaint {
                        let cur = st.cards[i].cur;
                        render_layered_card(
                            hwnd, tb_hwnd, cur, &st.vis, edge, dpi_scale, st.win11, false, &mut st.natural_luts[i],
                        );
                    }
                    need_anim = true;
                }
            } else if do_repaint {
                render_layered_card(
                    hwnd, tb_hwnd, target, &st.vis, edge, dpi_scale, st.win11, false, &mut st.natural_luts[i],
                );
            } else {
                ensure_below_taskbar(hwnd, tb_hwnd);
            }
        } else {
            st.cards[i].has_target = false;
            if st.cards[i].visible && !st.cards[i].hwnd.0.is_null() {
                let _ = ShowWindow(st.cards[i].hwnd, SW_HIDE);
                st.cards[i].visible = false;
            }
        }
    }

    // Render / position the transparent Clickable Utility Drawer Overlay on the Right Dock Card!
    if let Some(ur) = util_overlay_rect {
        let moved_or_new = !st.util.visible || st.util.rect != ur;
        st.util.rect = ur;
        if moved_or_new || do_repaint {
            render_util_dock(st, !st.util.visible);
        }
    } else if st.util.visible {
        let _ = ShowWindow(st.util.hwnd, SW_HIDE);
        st.util.visible = false;
    }

    sync_optical_glass_capture(st);

    if need_anim && !st.animating {
        st.animating = true;
        st.last_anim_at = Some(Instant::now());
        set_dock_hi_res(true);
        let _ = SetTimer(st.ctrl_hwnd, TIMER_ANIM, dock_anim_timer_ms(st.vis.dock_fps), None);
    }
}

unsafe fn step_animation(st: &mut DockThreadState) {
    if st.last_tb_hwnd.0.is_null() || !IsWindow(st.last_tb_hwnd).as_bool() {
        return;
    }
    let now = Instant::now();
    let dt = st
        .last_anim_at
        .replace(now)
        .map(|t| now.duration_since(t).as_secs_f32().clamp(0.004, 0.050))
        .unwrap_or(0.012);
    let alpha = 1.0 - (-18.0 * dt).exp();

    let mut still_moving = false;
    for i in 0..3 {
        if !st.cards[i].has_target || !st.cards[i].visible {
            continue;
        }
        if st.cards[i].cur == st.cards[i].target {
            continue;
        }
        let tgt_f = [
            st.cards[i].target.left as f32,
            st.cards[i].target.top as f32,
            st.cards[i].target.right as f32,
            st.cards[i].target.bottom as f32,
        ];
        for k in 0..4 {
            let diff = tgt_f[k] - st.cards[i].cur_f[k];
            if diff.abs() <= 0.6 {
                st.cards[i].cur_f[k] = tgt_f[k];
            } else {
                st.cards[i].cur_f[k] += diff * alpha;
            }
        }
        let next = PillRect {
            left: st.cards[i].cur_f[0].round() as i32,
            top: st.cards[i].cur_f[1].round() as i32,
            right: st.cards[i].cur_f[2].round() as i32,
            bottom: st.cards[i].cur_f[3].round() as i32,
        };
        if next != st.cards[i].cur {
            st.cards[i].cur = next;
            let hwnd = st.cards[i].hwnd;
            render_layered_card(
                hwnd,
                st.last_tb_hwnd,
                next,
                &st.vis,
                st.last_edge,
                st.last_dpi_scale,
                st.win11,
                false,
                &mut st.natural_luts[i],
            );
        }
        if st.cards[i].cur != st.cards[i].target {
            still_moving = true;
        }
    }
    if !still_moving && st.animating {
        let _ = KillTimer(st.ctrl_hwnd, TIMER_ANIM);
        st.animating = false;
        if !st.slide_tracking && !st.util.animating {
            set_dock_hi_res(false);
        }
    }
}

unsafe fn ensure_below_taskbar(card_hwnd: HWND, tb_hwnd: HWND) {
    if card_hwnd.0.is_null() || tb_hwnd.0.is_null() {
        return;
    }
    let mut cur = card_hwnd;
    for _ in 0..10 {
        let Ok(prev) = GetWindow(cur, GW_HWNDPREV) else {
            break;
        };
        if prev.0.is_null() {
            break;
        }
        if prev == tb_hwnd {
            return;
        }
        cur = prev;
    }
    let _ = SetWindowPos(
        card_hwnd,
        tb_hwnd,
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
    );
}

/// Fast Win32-only visibility / Auto-Hide / Fullscreen check (zero UIA traffic).
/// Caches `SHAppBarMessage` for 2s so `dock.rs` never spams synchronous `SendMessage` into `explorer.exe`!
/// Returns `(tb_hwnd, edge, tb_rc, mon_rc, work_rc, win_auto_hide_enabled)`.
unsafe fn check_taskbar_ready(st: &mut DockThreadState) -> Option<(HWND, u32, RECT, RECT, RECT, bool)> {
    let allow_custom_autohide = st.vis.dock_autohide;
    let tb_hwnd = if !st.last_tb_hwnd.0.is_null() && IsWindow(st.last_tb_hwnd).as_bool() {
        st.last_tb_hwnd
    } else {
        let tray_cls = to_wide("Shell_TrayWnd");
        FindWindowW(PCWSTR(tray_cls.as_ptr()), PCWSTR::null()).ok()?
    };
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
    let (mon_rc, work_rc) = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
        (mi.rcMonitor, mi.rcWork)
    } else {
        (tb_rc, tb_rc)
    };
    let appbar_stale = st
        .cached_appbar_at
        .map(|t| t.elapsed() >= Duration::from_secs(2))
        .unwrap_or(true);
    let (win_auto_hide, edge) = if appbar_stale {
        let mut abd = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: tb_hwnd,
            ..Default::default()
        };
        let ah = (SHAppBarMessage(ABM_GETSTATE, &mut abd) & (ABS_AUTOHIDE as usize)) != 0;
        let e = if SHAppBarMessage(ABM_GETTASKBARPOS, &mut abd) != 0 {
            abd.uEdge
        } else if tb_h > tb_w {
            if tb_rc.left <= mon_rc.left + 80 { 0 } else { 2 }
        } else if tb_rc.top <= mon_rc.top + 80 {
            1
        } else {
            3
        };
        st.cached_appbar_at = Some(Instant::now());
        st.cached_win_auto_hide = ah;
        st.cached_edge = e;
        (ah, e)
    } else {
        (st.cached_win_auto_hide, st.cached_edge)
    };
    let native_auto_hidden = win_auto_hide
        && match edge {
            0 => tb_rc.right <= mon_rc.left + 8,
            1 => tb_rc.bottom <= mon_rc.top + 8,
            2 => tb_rc.left >= mon_rc.right - 8,
            _ => tb_rc.top >= mon_rc.bottom - 8,
        };
    let unexpected_offscreen = !allow_custom_autohide
        && !win_auto_hide
        && match edge {
            0 => tb_rc.right <= mon_rc.left + 4,
            1 => tb_rc.bottom <= mon_rc.top + 4,
            2 => tb_rc.left >= mon_rc.right - 4,
            _ => tb_rc.top >= mon_rc.bottom - 4,
        };
    if native_auto_hidden || unexpected_offscreen || is_monitor_fullscreen(mon_rc, work_rc) {
        return None;
    }
    Some((tb_hwnd, edge, tb_rc, mon_rc, work_rc, win_auto_hide))
}

fn is_widgets_setting_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        let sub = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced");
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return false;
        }
        let val = to_wide("TaskbarDa");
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
        res.is_ok() && data != 0
    }
}

unsafe fn measure_dock_pills(
    st: &mut DockThreadState,
    tb_hwnd: HWND,
    edge: u32,
    tb_rc: RECT,
    mon_rc: RECT,
    dpi_scale: f32,
) -> DockMeasure {
    if st.vis.full_bar {
        let p = PillRect {
            left: tb_rc.left,
            top: tb_rc.top,
            right: tb_rc.right,
            bottom: tb_rc.bottom,
        };
        return if p.valid() {
            DockMeasure::Ready(tb_hwnd, edge, tb_rc, dpi_scale, vec![p], None)
        } else {
            DockMeasure::HideNow
        };
    }

    let expand_v = (DOCK_EXPAND_V_DIP * dpi_scale).round() as i32;
    if st.vis.dock_autohide && is_slid_offscreen(edge, tb_rc, mon_rc, expand_v) {
        return DockMeasure::SlidOffscreen(tb_hwnd, edge, tb_rc);
    }

    let has_existing_cards = st.cards.iter().any(|c| c.has_target && c.cur.valid());
    // When user right-clicks the taskbar (Taskbar settings) or opens Start / Jump List / Overflow flyout,
    // Win11's modal XAML popup temporarily interrupts UIA on TaskbarFrame — freeze our exact cards in place!
    if st.win11 && has_existing_cards && is_taskbar_popup_open() {
        return DockMeasure::HoldLast(tb_hwnd, edge, tb_rc, mon_rc, dpi_scale);
    }

    let uia_opt = st.uia.as_ref();
    let tb_w = tb_rc.right - tb_rc.left;
    let tb_h = tb_rc.bottom - tb_rc.top;
    let is_vertical = edge == 0 || edge == 2;
    let widgets_enabled = is_widgets_setting_enabled();
    let mut saw_start_or_repeater = false;
    // (bounding_rect, kind: 0=widget, 1=apps, 2=tray)
    let mut raw_cards: Vec<(RECT, u8)> = Vec::with_capacity(3);

    if let Some(uia) = uia_opt {
        if let Ok(root) = uia.ElementFromHandle(tb_hwnd) {
            if let Ok(cond_tf) = uia.CreatePropertyCondition(
                UIA_AutomationIdPropertyId,
                &VARIANT::from(BSTR::from("TaskbarFrame")),
            ) {
                if let Ok(tf) = root.FindFirst(TreeScope_Descendants, &cond_tf) {
                    if let Ok(true_cond) = uia.CreateTrueCondition() {
                        if let Ok(children) = tf.FindAll(TreeScope_Children, &true_cond) {
                            let len = children.Length().unwrap_or(0);
                            let mut widget_union: Option<RECT> = None;
                            let mut apps_union: Option<RECT> = None;

                            for idx in 0..len {
                                let Ok(el) = children.GetElement(idx) else {
                                    continue;
                                };
                                if el.CurrentIsOffscreen().map(|b| b.as_bool()).unwrap_or(false) {
                                    continue;
                                }
                                let aid = el
                                    .CurrentAutomationId()
                                    .map(|b| b.to_string())
                                    .unwrap_or_default();
                                let cls = el
                                    .CurrentClassName()
                                    .map(|b| b.to_string())
                                    .unwrap_or_default();
                                let Ok(r) = el.CurrentBoundingRectangle() else {
                                    continue;
                                };
                                if !rect_inside_taskbar(&r, &tb_rc) {
                                    continue;
                                }

                                if aid == "TaskbarFrameRepeater" {
                                    saw_start_or_repeater = true;
                                    let spans_full = if is_vertical {
                                        (r.bottom - r.top) > (tb_h * 90 / 100)
                                    } else {
                                        (r.right - r.left) > (tb_w * 90 / 100)
                                    };
                                    let tight = if spans_full {
                                        tight_children_union(uia, &el, &tb_rc).unwrap_or(r)
                                    } else {
                                        r
                                    };
                                    apps_union = Some(union_rect(apps_union, tight));
                                } else if aid == "WidgetsButton" || aid.contains("Widget") {
                                    if widgets_enabled {
                                        widget_union = Some(union_rect(widget_union, r));
                                    }
                                } else if aid == "StartButton"
                                    || aid == "SearchButton"
                                    || aid == "TaskViewButton"
                                    || aid == "OverflowButton"
                                    || aid.starts_with("Appid:")
                                    || cls.contains("TaskListButton")
                                {
                                    // Filter out recycled/ghost TaskListButtons (e.g. 44x32 off-stage pool slots)
                                    // and absurdly wide transient containers so clicking a button NEVER widens the Dock!
                                    let rw = r.right - r.left;
                                    let rh = r.bottom - r.top;
                                    let valid_btn = if is_vertical {
                                        rw >= (tb_w - 8).max(20) && rh <= (260.0 * dpi_scale) as i32
                                    } else {
                                        rh >= (tb_h - 8).max(20) && rw <= (260.0 * dpi_scale) as i32
                                    };
                                    if !valid_btn {
                                        continue;
                                    }
                                    if aid == "StartButton" {
                                        saw_start_or_repeater = true;
                                    }
                                    // Direct Win11 24H2-26H2+ TaskbarFrame app buttons!
                                    apps_union = Some(union_rect(apps_union, r));
                                }
                            }

                            if let Some(wr) = widget_union {
                                raw_cards.push((wr, 0));
                            }
                            if let Some(ar) = apps_union {
                                raw_cards.push((ar, 1));
                            }
                        }
                    }
                }
            }

            // Fallback deep search for WidgetsButton (ONLY when Windows Widgets is enabled)
            if widgets_enabled && !raw_cards.iter().any(|(_, k)| *k == 0) {
                if let Ok(cond_w) = uia.CreatePropertyCondition(
                    UIA_AutomationIdPropertyId,
                    &VARIANT::from(BSTR::from("WidgetsButton")),
                ) {
                    if let Ok(wel) = root.FindFirst(TreeScope_Descendants, &cond_w) {
                        if !wel.CurrentIsOffscreen().map(|b| b.as_bool()).unwrap_or(false) {
                            if let Ok(wr) = wel.CurrentBoundingRectangle() {
                                if rect_inside_taskbar(&wr, &tb_rc) {
                                    raw_cards.push((wr, 0));
                                }
                            }
                        }
                    }
                }
            }

            // System Tray card (all visible SystemTrayIcon items except ShowDesktopButton sliver)
            if let Ok(cond_tray) = uia.CreatePropertyCondition(
                UIA_AutomationIdPropertyId,
                &VARIANT::from(BSTR::from("SystemTrayIcon")),
            ) {
                if let Ok(arr) = root.FindAll(TreeScope_Descendants, &cond_tray) {
                    let len = arr.Length().unwrap_or(0);
                    let mut tray_rects: Vec<RECT> = Vec::with_capacity(len as usize);
                    for idx in 0..len {
                        let Ok(el) = arr.GetElement(idx) else {
                            continue;
                        };
                        if el.CurrentIsOffscreen().map(|b| b.as_bool()).unwrap_or(false) {
                            continue;
                        }
                        let cls = el
                            .CurrentClassName()
                            .map(|b| b.to_string())
                            .unwrap_or_default();
                        if cls.contains("ShowDesktop") {
                            continue;
                        }
                        if let Ok(r) = el.CurrentBoundingRectangle() {
                            if rect_inside_taskbar(&r, &tb_rc) {
                                tray_rects.push(r);
                            }
                        }
                    }
                    if let Some(tr) = union_tray_rects_uninflated(&mut tray_rects, is_vertical, dpi_scale) {
                        raw_cards.push((tr, 2));
                    }
                }
            }
        }
    }

    // CRITICAL FIX FOR WIN11 RIGHT-CLICK BUG:
    // On Windows 11, legacy `ReBarWindow32` is a hidden dummy 370x48 compatibility rect that DOES NOT
    // match the actual XAML taskbar icons! NEVER fall back to `ReBarWindow32` on Windows 11!
    if st.win11 && has_existing_cards && (raw_cards.is_empty() || !saw_start_or_repeater) {
        return DockMeasure::HoldLast(tb_hwnd, edge, tb_rc, mon_rc, dpi_scale);
    }

    // Legacy Win32 fallback ONLY for Windows 10 (where XAML TaskbarFrame does not exist)
    if !st.win11 && raw_cards.is_empty() {
        let rebar_cls = to_wide("ReBarWindow32");
        if let Ok(rebar) = FindWindowExW(
            tb_hwnd,
            HWND::default(),
            PCWSTR(rebar_cls.as_ptr()),
            PCWSTR::null(),
        ) {
            let mut r = RECT::default();
            if GetWindowRect(rebar, &mut r).is_ok() && rect_inside_taskbar(&r, &tb_rc) {
                raw_cards.push((r, 1));
            }
        }
        let notify_cls = to_wide("TrayNotifyWnd");
        if let Ok(notify) = FindWindowExW(
            tb_hwnd,
            HWND::default(),
            PCWSTR(notify_cls.as_ptr()),
            PCWSTR::null(),
        ) {
            let mut r = RECT::default();
            if GetWindowRect(notify, &mut r).is_ok() && rect_inside_taskbar(&r, &tb_rc) {
                if !is_vertical && (r.right - r.left) > 36 {
                    r.right -= 10;
                }
                raw_cards.push((r, 2));
            }
        }
    }

    if raw_cards.is_empty() {
        return DockMeasure::TransientEmpty(tb_hwnd, edge);
    }

    let expand_v = if st.taskbar_lifted {
        (DOCK_EXPAND_V_DIP * dpi_scale).round() as i32
    } else {
        (2.0 * dpi_scale).round() as i32
    };
    let edge_margin = (DOCK_EDGE_MARGIN_DIP * dpi_scale).round() as i32;
    let (pad_apps_dip, pad_tray_dip) = match dock_corner_shape(&st.vis) {
        DockCornerShape::Round => (22.0, 18.0),
        DockCornerShape::Rounded => (DOCK_PAD_X_APPS_DIP, DOCK_PAD_X_TRAY_DIP),
        DockCornerShape::Square => (14.0, 12.0),
    };
    let pad_apps = (pad_apps_dip * dpi_scale).round() as i32;
    let pad_tray = (pad_tray_dip * dpi_scale).round() as i32;

    let mut widget_pill: Option<PillRect> = None;
    let mut pills: Vec<PillRect> = raw_cards
        .into_iter()
        .filter_map(|(r, kind)| {
            let pad_main = if kind == 2 { pad_tray } else { pad_apps };
            let p = if is_vertical {
                let (left, right) = if st.taskbar_lifted {
                    (tb_rc.left - expand_v, tb_rc.right + expand_v)
                } else {
                    (tb_rc.left + 2, tb_rc.right - 2)
                };
                PillRect {
                    left,
                    right,
                    top: (r.top - pad_main).max(mon_rc.top + edge_margin),
                    bottom: (r.bottom + pad_main).min(mon_rc.bottom - edge_margin),
                }
            } else {
                let (top, bottom) = if st.taskbar_lifted {
                    (tb_rc.top - expand_v, tb_rc.bottom + expand_v)
                } else {
                    (
                        (tb_rc.top - expand_v).max(mon_rc.top + 2),
                        (tb_rc.bottom - 2).min(mon_rc.bottom - 2),
                    )
                };
                PillRect {
                    left: (r.left - pad_main).max(mon_rc.left + edge_margin),
                    right: (r.right + pad_main).min(mon_rc.right - edge_margin),
                    top,
                    bottom,
                }
            };
            if p.valid() {
                if kind == 0 {
                    widget_pill = Some(p);
                }
                Some(p)
            } else {
                None
            }
        })
        .collect();

    if is_vertical {
        pills.sort_by_key(|p| p.top);
    } else {
        pills.sort_by_key(|p| p.left);
    }

    let mut merged: Vec<PillRect> = Vec::with_capacity(3);
    for p in pills {
        if let Some(last) = merged.last_mut() {
            let touches = if is_vertical {
                p.top <= last.bottom + 2
            } else {
                p.left <= last.right + 2
            };
            if touches {
                last.left = last.left.min(p.left);
                last.top = last.top.min(p.top);
                last.right = last.right.max(p.right);
                last.bottom = last.bottom.max(p.bottom);
                continue;
            }
        }
        if merged.len() < 3 {
            merged.push(p);
        }
    }

    if merged.is_empty() {
        DockMeasure::TransientEmpty(tb_hwnd, edge)
    } else {
        DockMeasure::Ready(tb_hwnd, edge, tb_rc, dpi_scale, merged, widget_pill)
    }
}

unsafe fn tight_children_union(
    uia: &IUIAutomation,
    parent: &IUIAutomationElement,
    tb_rc: &RECT,
) -> Option<RECT> {
    let cond = uia.CreateTrueCondition().ok()?;
    let arr = parent.FindAll(TreeScope_Children, &cond).ok()?;
    let len = arr.Length().unwrap_or(0);
    let mut acc: Option<RECT> = None;
    for i in 0..len {
        let Ok(ch) = arr.GetElement(i) else {
            continue;
        };
        if let Ok(r) = ch.CurrentBoundingRectangle() {
            if rect_inside_taskbar(&r, tb_rc) {
                acc = Some(union_rect(acc, r));
            }
        }
    }
    acc
}

fn rect_inside_taskbar(r: &RECT, tb: &RECT) -> bool {
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    if w < 10 || h < 10 {
        return false;
    }
    // Allow generous 20px slack in case UIA momentarily reports pre-lift bounds during lift transition
    r.right > tb.left - 20
        && r.left < tb.right + 20
        && r.bottom > tb.top - 20
        && r.top < tb.bottom + 20
}

fn union_rect(acc: Option<RECT>, r: RECT) -> RECT {
    match acc {
        Some(a) => RECT {
            left: a.left.min(r.left),
            top: a.top.min(r.top),
            right: a.right.max(r.right),
            bottom: a.bottom.max(r.bottom),
        },
        None => r,
    }
}

/// Unions visible `SystemTrayIcon` rects while un-inflating Windows 11's 180-deg rotating
/// "Show Hidden Icons" chevron button (whose AABB expands left/right by up to ~16px at 45°
/// and overlaps its adjacent tray icon).
fn union_tray_rects_uninflated(
    rects: &mut [RECT],
    is_vertical: bool,
    dpi_scale: f32,
) -> Option<RECT> {
    if rects.is_empty() {
        return None;
    }
    if is_vertical {
        rects.sort_by_key(|r| r.top);
        let min_half = (12.0 * dpi_scale).round() as i32;
        let max_half = (20.0 * dpi_scale).round() as i32;
        for i in 0..rects.len().saturating_sub(1) {
            let next_t = rects[i + 1].top;
            if rects[i].bottom > next_t + 1 {
                let cy = (rects[i].top + rects[i].bottom) / 2;
                let half = (next_t - cy).clamp(min_half, max_half);
                rects[i].top = next_t - half * 2;
                rects[i].bottom = next_t;
            }
        }
    } else {
        rects.sort_by_key(|r| r.left);
        let min_half = (12.0 * dpi_scale).round() as i32;
        let max_half = (20.0 * dpi_scale).round() as i32;
        for i in 0..rects.len().saturating_sub(1) {
            let next_l = rects[i + 1].left;
            if rects[i].right > next_l + 1 {
                let cx = (rects[i].left + rects[i].right) / 2;
                let half = (next_l - cx).clamp(min_half, max_half);
                rects[i].left = next_l - half * 2;
                rects[i].right = next_l;
            }
        }
    }
    let mut acc: Option<RECT> = None;
    for r in rects.iter().copied() {
        acc = Some(union_rect(acc, r));
    }
    acc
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
            | "XamlExplorerHostIslandWindow"
            | "MultitaskingViewFrame"
            | "ForegroundStaging"
            | "ApplicationManager_DesktopShellWindow"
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
    fn dock_work_area_matrix_zero_overlap_and_full_autohide() {
        let screens: [(i32, i32, i32, i32, f32, i32); 12] = [
            (0, 0, 1280, 720, 1.0, 48),
            (0, 0, 1366, 768, 1.0, 48),
            (0, 0, 1920, 1080, 1.0, 48),
            (0, 0, 1920, 1080, 1.25, 48),
            (0, 0, 1920, 1080, 1.5, 48),
            (0, 0, 1920, 1080, 1.0, 40),
            (0, 0, 1920, 1200, 1.25, 48),
            (0, 0, 2560, 1440, 1.0, 48),
            (0, 0, 2880, 1800, 1.75, 48),
            (0, 0, 3440, 1440, 1.0, 48),
            (0, 0, 3840, 2160, 1.5, 48),
            (-1920, 0, 0, 1080, 1.0, 48),
        ];

        for (l, t, r, b, dpi, tb_dip) in screens {
            let mon = RECT { left: l, top: t, right: r, bottom: b };
            let tb_px = (tb_dip as f32 * dpi).round() as i32;
            let lift = (DOCK_LIFT_DIP * dpi).round() as i32;
            let exp_v = (DOCK_EXPAND_V_DIP * dpi).round() as i32;
            let gap = (DOCK_WORK_GAP_DIP * dpi).round() as i32;

            for edge in 0..4u32 {
                let (tb_w, tb_h) = if edge == 0 || edge == 2 {
                    (tb_px, b - t)
                } else {
                    (r - l, tb_px)
                };

                // Normal (Dock OFF) -> exact native work area
                let nat = compute_dock_work_area(mon, edge, tb_w, tb_h, dpi, false, false);
                assert_eq!(nat, native_work_area_for(mon, edge, tb_w, tb_h));

                // Rule 1: Dock ON + Auto-hide OFF -> exact breathing gap outside Floating Dock
                let dock = compute_dock_work_area(mon, edge, tb_w, tb_h, dpi, true, false);
                match edge {
                    0 => assert_eq!(dock.left, mon.left + lift + tb_w + exp_v + gap),
                    1 => assert_eq!(dock.top, mon.top + lift + tb_h + exp_v + gap),
                    2 => assert_eq!(dock.right, mon.right - tb_w - lift - exp_v - gap),
                    _ => assert_eq!(dock.bottom, mon.bottom - tb_h - lift - exp_v - gap),
                }

                // Rule 2: Dock ON + Auto-hide ON -> 100% full monitor
                let full = compute_dock_work_area(mon, edge, tb_w, tb_h, dpi, true, true);
                assert_eq!(full, mon);
            }
        }
    }

    #[test]
    fn tray_chevron_rotation_uninflates_cleanly() {
        let rest_next = RECT { left: 1641, top: 1020, right: 1685, bottom: 1068 };
        let clock = RECT { left: 1808, top: 1020, right: 1904, bottom: 1068 };

        // Resting 0° chevron: 1609..1641
        let mut r0 = vec![RECT { left: 1609, top: 1020, right: 1641, bottom: 1068 }, rest_next, clock];
        let u0 = union_tray_rects_uninflated(&mut r0, false, 1.0).unwrap();
        assert_eq!(u0.left, 1609);

        // Mid-rotation 45° chevron AABB bulge: 1600..1648 (invades 1641 by 7px!)
        let mut r45 = vec![RECT { left: 1600, top: 1020, right: 1648, bottom: 1068 }, rest_next, clock];
        let u45 = union_tray_rects_uninflated(&mut r45, false, 1.0).unwrap();
        assert!((u45.left - 1609).abs() <= 2, "expected ~1609, got {}", u45.left);
        assert_eq!(u45.right, 1904);
    }

    #[test]
    fn right_dock_utility_drawer_collapse_expand_and_hit_test() {
        let mon = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let native_tray = PillRect { left: 1592, top: 1016, right: 1910, bottom: 1072 };
        let apps_right = Some(1293);

        // Collapsed: extends left for '[<] [Home]', right edge stays pinned
        let (c_tray, c_util) = compute_right_tray_with_drawer(
            native_tray,
            apps_right,
            mon,
            3,
            1.0,
            DockCornerShape::Round,
            0.0,
        );
        assert_eq!(c_tray.right, native_tray.right);
        assert!(c_tray.left < native_tray.left - 50);
        assert_eq!(c_util.left, c_tray.left);
        assert!(c_util.right <= native_tray.left + 8);
        // Collapsed hit-test: left side hits toggle '<' (2), right side hits Home (3)!
        assert_eq!(util_hit_button(18, 28, c_util.width(), c_util.height(), false, 1.0, 0.0), 2);
        assert_eq!(util_hit_button(c_util.width() - 16, 28, c_util.width(), c_util.height(), false, 1.0, 0.0), 3);

        // Expanded: expands further left for '[TaskMan] [Settings] [>] [Home]', right edge stays pinned
        let (e_tray, e_util) = compute_right_tray_with_drawer(
            native_tray,
            apps_right,
            mon,
            3,
            1.0,
            DockCornerShape::Round,
            1.0,
        );
        assert_eq!(e_tray.right, native_tray.right);
        assert!(e_tray.left < c_tray.left - 60);
        assert!(e_tray.left >= 1293 + 8);
        assert_eq!(e_util.right, c_util.right); // Home & Toggle anchor NEVER shift horizontally!
        // Hit test: Task Manager (0), Taskbar Settings (1), Toggle '>' (2), Home (3)
        assert_eq!(util_hit_button(18, 28, e_util.width(), e_util.height(), false, 1.0, 1.0), 0);
        assert_eq!(util_hit_button(60, 28, e_util.width(), e_util.height(), false, 1.0, 1.0), 1);
        assert_eq!(util_hit_button(e_util.width() - 48, 28, e_util.width(), e_util.height(), false, 1.0, 1.0), 2);
        assert_eq!(util_hit_button(e_util.width() - 16, 28, e_util.width(), e_util.height(), false, 1.0, 1.0), 3);
    }
}
