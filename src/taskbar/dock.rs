use crate::core::startup::{is_windows_11_backdrop_supported, to_wide};
use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Instant;
use windows::core::{BSTR, PCSTR, PCWSTR, PWSTR, VARIANT};
use windows::Win32::Foundation::{CloseHandle, BOOL, COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateCompatibleDC, CreateDIBSection, CreateRectRgn, DeleteDC, DeleteObject, GetDC,
    GetMonitorInfoW, MonitorFromWindow, ReleaseDC, SelectObject, SetWindowRgn, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HRGN,
    MONITORINFO, MONITOR_DEFAULTTOPRIMARY, RGN_OR,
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
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, TreeScope_Children, TreeScope_Descendants,
    UIA_AutomationIdPropertyId,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ShellExecuteW, ABM_GETSTATE, ABM_GETTASKBARPOS, ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowExW,
    FindWindowW, GetClassNameW, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindow,
    GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
    IsZoomed, KillTimer, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassExW, SetCursor,
    SetTimer, SetWindowPos, ShowWindow, TranslateMessage, UpdateLayeredWindow,
    GWL_EXSTYLE, GWL_STYLE, GW_HWNDPREV, HTTRANSPARENT, IDC_HAND, MSG, SET_WINDOW_POS_FLAGS,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNORMAL, ULW_ALPHA, WM_APP,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCALCSIZE, WM_NCHITTEST,
    WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WS_THICKFRAME,
};

const WM_DOCK_SYNC: u32 = WM_APP + 150;
const WM_DOCK_QUIT: u32 = WM_APP + 151;
const TIMER_POLL: usize = 1;
const TIMER_ANIM: usize = 2;
const TIMER_SLIDE: usize = 3;
const TIMER_UTIL_ANIM: usize = 4;
/// Win32 SWP_NOSENDCHANGING: moves Shell_TrayWnd cleanly without triggering Explorer's snap-back
/// and WITHOUT mutating SPI_SETWORKAREA (so maximized apps never shrink & desktop icons never scramble!).
const SWP_NOSENDCHANGING: SET_WINDOW_POS_FLAGS = SET_WINDOW_POS_FLAGS(0x0400);
const DOCK_LIFT_DIP: f32 = 12.0;
const DOCK_EXPAND_V_DIP: f32 = 4.0;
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
    /// When `true`, renders a single edge-to-edge full taskbar bar behind `Shell_TrayWnd`
    /// (gives true translucent Apple iOS Liquid Glass / Blur / Acrylic / Opaque with zero milky wash!).
    /// When `false`, renders up to 3 MacBook-style floating Dock Cards (Widgets + Apps + System Tray).
    pub full_bar: bool,
    pub style: String,         // "normal" | "blur" | "acrylic" | "glass" | "solid"
    pub glass_texture: String, // OriginOS 7 visual texture: "realistic" | "natural" | "soft"
    pub opacity: u8,           // 0..100
    pub is_light_surface: bool,
    pub hide_border: bool,
    /// Smooth macOS slide-down Auto-Hide (owned by TAP subclass on Win11; locked 120fps by dock.rs!)
    pub dock_autohide: bool,
    /// True when Windows 11 XAML TAP is attached and owns Shell_TrayWnd's zero-blink lift/slide position
    pub tap_owns_lift: bool,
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
            tap_owns_lift: false,
        }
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
    hover_idx: i8,   // -1=none, 0=Task Manager, 1=Taskbar Settings
    pressed_idx: i8, // -1=none, 0 or 1
    scales: [f32; 2],
    animating: bool,
    last_anim: Option<Instant>,
}

struct DockThreadState {
    ctrl_hwnd: HWND,
    desired_arc: Arc<Mutex<DockVisual>>,
    vis: DockVisual,
    cards: [CardSlot; 3], // Up to 3 floating native cards: Widgets (if active) + Apps + System Tray (or 1 Full Bar)
    util: UtilDockSlot,   // Clickable floating Utility Dock Card: [Task Manager | Taskbar Settings]
    last_tb_hwnd: HWND,
    last_tb_rc: RECT,
    last_mon_rc: RECT,
    last_edge: u32, // 0=left, 1=top, 2=right, 3=bottom
    last_dpi_scale: f32,
    taskbar_lifted: bool,
    rgn_applied: bool,
    last_rgn_pills: Vec<PillRect>,
    pending_jump: Option<Vec<PillRect>>, // 2-frame debounce preventing transient click widen glitches!
    uia: Option<IUIAutomation>,
    win11: bool,
    animating: bool,
    last_anim_at: Option<Instant>,
    slide_tracking: bool,
    slide_idle_ticks: u8,
    poll_interval_ms: u32,
    poll_tick: u32,
    empty_uia_streak: u8,
}

thread_local! {
    static DOCK_ST: RefCell<Option<DockThreadState>> = const { RefCell::new(None) };
}

fn run_dock_thread(desired_arc: Arc<Mutex<DockVisual>>) {
    unsafe {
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
        // 32-bit premultiplied Apple iOS Liquid Glass vertical sheen + specular crystal rim +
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
                    hover_idx: -1,
                    pressed_idx: -1,
                    scales: [1.0, 1.0],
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
                uia,
                win11,
                animating: false,
                last_anim_at: None,
                slide_tracking: false,
                slide_idle_ticks: 0,
                poll_interval_ms: 150,
                poll_tick: 0,
                empty_uia_streak: 0,
            });
        });

        let _ = SetTimer(ctrl_hwnd, TIMER_POLL, 150, None);
        let _ = PostMessageW(ctrl_hwnd, WM_DOCK_SYNC, WPARAM(0), LPARAM(0));

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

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
                        let style_changed = next_vis.style != st.vis.style
                            || next_vis.glass_texture != st.vis.glass_texture
                            || next_vis.opacity != st.vis.opacity
                            || next_vis.is_light_surface != st.vis.is_light_surface
                            || next_vis.hide_border != st.vis.hide_border
                            || mode_changed;
                        st.vis = next_vis;
                        if mode_changed {
                            // Snap cleanly when switching between Full-Bar and 3-Card Dock mode
                            for slot in &mut st.cards {
                                slot.cur = PillRect::default();
                            }
                        }
                        let desired_poll = if st.vis.active && !st.vis.full_bar && st.vis.dock_autohide {
                            35
                        } else {
                            150
                        };
                        if st.poll_interval_ms != desired_poll {
                            st.poll_interval_ms = desired_poll;
                            let _ = SetTimer(st.ctrl_hwnd, TIMER_POLL, desired_poll, None);
                        }
                        if style_changed {
                            apply_card_backdrop_attrs(st);
                        }
                        poll_and_update_layout(st, style_changed || !st.cards.iter().any(|c| c.visible));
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
                        hide_all_cards(st);
                    }
                }
            });
            PostQuitMessage(0);
            LRESULT(0)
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

fn util_hit_button(local_x: i32, local_y: i32, w: i32, h: i32, is_vertical: bool) -> i8 {
    if local_x < 0 || local_y < 0 || local_x >= w || local_y >= h {
        return -1;
    }
    if is_vertical {
        if local_y < h / 2 { 0 } else { 1 }
    } else if local_x < w / 2 {
        0
    } else {
        1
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
                        let hit = util_hit_button(lx, ly, st.util.rect.width(), st.util.rect.height(), is_v);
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
                        st.util.pressed_idx = util_hit_button(lx, ly, st.util.rect.width(), st.util.rect.height(), is_v);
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
                        let hit = util_hit_button(lx, ly, st.util.rect.width(), st.util.rect.height(), is_v);
                        if hit >= 0 && hit == st.util.pressed_idx {
                            fire = hit;
                        }
                        st.util.pressed_idx = -1;
                        render_util_dock(st, false);
                    }
                }
            });
            if fire >= 0 {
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
        let _ = SetTimer(st.ctrl_hwnd, TIMER_UTIL_ANIM, 10, None);
    }
}

unsafe fn step_util_animation(st: &mut DockThreadState) {
    if !st.util.visible {
        let _ = KillTimer(st.ctrl_hwnd, TIMER_UTIL_ANIM);
        st.util.animating = false;
        st.util.hover_idx = -1;
        st.util.pressed_idx = -1;
        st.util.scales = [1.0, 1.0];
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
            st.util.hover_idx = util_hit_button(cur.x - r.left, cur.y - r.top, r.width(), r.height(), is_v);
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
    let mut still = st.util.hover_idx >= 0;
    let mut dirty = false;
    for i in 0..2 {
        let tgt = if st.util.hover_idx == i as i8 { 1.24 } else { 1.0 };
        let next = st.util.scales[i] + (tgt - st.util.scales[i]) * alpha;
        let final_v = if (tgt - next).abs() < 0.003 { tgt } else { still = true; next };
        if (final_v - st.util.scales[i]).abs() > 0.001 {
            dirty = true;
        }
        st.util.scales[i] = final_v;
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
    }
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

unsafe fn hide_all_cards(st: &mut DockThreadState) {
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
    clear_taskbar_clickthrough_rgn(st);
    if st.taskbar_lifted {
        restore_taskbar_to_edge_now();
        st.taskbar_lifted = false;
    }
}

unsafe fn sync_search_flyout_lift(edge: u32, tb_rc: RECT, mon_rc: RECT) {
    let fg = GetForegroundWindow();
    if fg.0.is_null() || !IsWindowVisible(fg).as_bool() {
        return;
    }
    let mut cls = [0u16; 64];
    let len = GetClassNameW(fg, &mut cls) as usize;
    if String::from_utf16_lossy(&cls[..len]) != "Windows.UI.Core.CoreWindow" {
        return;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(fg, Some(&mut pid));
    if pid == 0 {
        return;
    }
    let Ok(hp) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
        return;
    };
    let mut path_buf = [0u16; 260];
    let mut path_len = path_buf.len() as u32;
    let is_search = QueryFullProcessImageNameW(
        hp,
        PROCESS_NAME_FORMAT(0),
        PWSTR(path_buf.as_mut_ptr()),
        &mut path_len,
    )
    .is_ok()
        && String::from_utf16_lossy(&path_buf[..path_len as usize])
            .to_ascii_lowercase()
            .ends_with(r"\searchhost.exe");
    let _ = CloseHandle(hp);
    if !is_search {
        return;
    }
    let mut r = RECT::default();
    if GetWindowRect(fg, &mut r).is_err() {
        return;
    }
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    let mon_w = mon_rc.right - mon_rc.left;
    let mon_h = mon_rc.bottom - mon_rc.top;
    if w < 100 || h < 100 || (w >= mon_w && h >= mon_h) {
        return;
    }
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

/// Restores `Shell_TrayWnd` cleanly back to its native monitor edge without touching `SPI_SETWORKAREA`.
pub unsafe fn restore_taskbar_to_edge_now() {
    let tray_cls = to_wide("Shell_TrayWnd");
    let Ok(tb_hwnd) = FindWindowW(PCWSTR(tray_cls.as_ptr()), PCWSTR::null()) else {
        return;
    };
    if tb_hwnd.0.is_null() || !IsWindowVisible(tb_hwnd).as_bool() {
        return;
    }
    // Always restore full hit-test window region on Shell_TrayWnd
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
            restore_taskbar_to_edge_now();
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
/// while our 32-bit premultiplied BGRA layered surface paints the exact Apple Liquid Glass
/// crystal gradient, specular top rim, frost, and exact 0-100% opacity!
unsafe fn apply_card_backdrop_attrs(st: &mut DockThreadState) {
    let eff_style = match st.vis.style.as_str() {
        "normal" | "blur" | "acrylic" | "glass" | "solid" => st.vis.style.as_str(),
        _ => "glass",
    };

    let is_realistic_glass = eff_style == "glass"
        && st.vis.glass_texture != "natural"
        && st.vis.glass_texture != "soft";
    // OriginOS 7 Realistic uses pure per-pixel crystal glass (zero frosted fog!) so the live wallpaper
    // shines through razor-clear inside the glossy curved optical rim; Natural & Soft use GPU blur!
    let wca_state = if eff_style == "solid" || is_realistic_glass {
        ACCENT_DISABLED
    } else {
        ACCENT_ENABLE_BLURBEHIND
    };

    let corner_pref = if st.vis.full_bar {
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

    for hwnd in st.cards.iter().map(|s| s.hwnd).chain(std::iter::once(st.util.hwnd)) {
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
}

/// Renders a 32-bit premultiplied BGRA layered surface via `UpdateLayeredWindow`:
/// - `glass`: Authentic Apple iOS Liquid Glass (crystal vertical refraction sheen + luminous top
///   specular glass highlight + crisp subtle glass rim when `!hide_border`, never milky white!)
/// - `blur`: Pure crystal GPU Gaussian blur + clean neutral veil controlled by `opacity` (0–100%)
/// - `acrylic`: Rich frosted Fluent neutral surface + subtle top sheen controlled by `opacity`
/// - `normal`: Native Windows 11 frosted light/dark dock surface
/// - `solid`: Clean flat neutral fill controlled by `opacity` (no blur)
/// Supports both Win11 hardware `DWMWCP_ROUND` clipping and Win10 smooth SDF anti-aliased corners!
unsafe fn render_layered_card(
    hwnd: HWND,
    tb_hwnd: HWND,
    r: PillRect,
    vis: &DockVisual,
    edge: u32,
    dpi_scale: f32,
    win11: bool,
    show: bool,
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
        fill_card_pixels(pixels, w, h, vis, edge, dpi_scale, win11);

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

    // Always apply sub-pixel SDF rounded-corner alpha clipping for floating Dock Cards on both
    // Win10 and Win11 so `WS_EX_LAYERED` + `ACCENT_ENABLE_BLURBEHIND` NEVER leaves bright 3x3 square
    // corner tips outside `DWMWCP_ROUND` on dark backgrounds!
    let rad = if vis.full_bar { 0.0 } else { 8.0 * dpi_scale };
    let use_sdf_clip = !vis.full_bar;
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
                    // OriginOS 7 Realistic: ultra-bening crystal-clear optical liquid glass!
                    // Fixed ultra-transparent crystal core (zero milky fog) + tight curved optical rim reflection.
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
                    // OriginOS 7 Natural: balanced satin frosted glass (clean legibility + smooth depth)
                    if light {
                        let a_bot = 0.20;
                        let a_top = 0.30;
                        let rr = 252.0 * (1.0 - t) + 236.0 * t;
                        let gg = 253.0 * (1.0 - t) + 240.0 * t;
                        let bb = 255.0 * (1.0 - t) + 247.0 * t;
                        let aa = a_top * (1.0 - t) + a_bot * t;
                        (rr, gg, bb, aa)
                    } else {
                        let a_bot = 0.18;
                        let a_top = 0.26;
                        let rr = 112.0 * (1.0 - t) + 56.0 * t;
                        let gg = 120.0 * (1.0 - t) + 62.0 * t;
                        let bb = 136.0 * (1.0 - t) + 74.0 * t;
                        let aa = a_top * (1.0 - t) + a_bot * t;
                        (rr, gg, bb, aa)
                    }
                }
                _ => {
                    // OriginOS 7 Soft: velvety cloud-diffused matte frost (calm, minimal glare, uniform softness)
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
        // OriginOS 7 Realistic full-bar optical refraction band along desktop-facing edge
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

                    // OriginOS 7 Realistic: curved-lens inner refraction caustic + refined prismatic bevel!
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

/// Paints crisp anti-aliased vector Task Manager (monitor + live activity wave) and
/// Taskbar Settings (8-tooth Fluent gear) icons directly onto the floating Utility Dock surface!
fn draw_util_dock_icons(
    pixels: &mut [u8],
    w: i32,
    h: i32,
    vis: &DockVisual,
    dpi: f32,
    is_vertical: bool,
    hover_idx: i8,
    pressed_idx: i8,
    scales: [f32; 2],
) {
    let (ir, ig, ib): (f32, f32, f32) = if vis.is_light_surface {
        (24.0, 24.0, 28.0)
    } else {
        (246.0, 248.0, 252.0)
    };
    let (hr, hg, hb, ha_base): (f32, f32, f32, f32) = if vis.is_light_surface {
        (0.0, 0.0, 0.0, 0.085)
    } else {
        (255.0, 255.0, 255.0, 0.145)
    };

    let centers = if is_vertical {
        [(w as f32 * 0.5, h as f32 * 0.285), (w as f32 * 0.5, h as f32 * 0.715)]
    } else {
        [(w as f32 * 0.285, h as f32 * 0.5), (w as f32 * 0.715, h as f32 * 0.5)]
    };

    let box_sz = 36.0 * dpi;
    let box_r = 6.0 * dpi;

    for idx in 0..2usize {
        let (cx, cy) = centers[idx];
        let is_hov = hover_idx == idx as i8;
        let is_prs = pressed_idx == idx as i8;

        // 1. Subtle Fluent hover / press rounded square
        if is_hov || is_prs {
            let ha = if is_prs { ha_base * 1.45 } else { ha_base };
            let x0 = (cx - box_sz * 0.5 - 2.0).floor().max(0.0) as i32;
            let x1 = (cx + box_sz * 0.5 + 2.0).ceil().min(w as f32) as i32;
            let y0 = (cy - box_sz * 0.5 - 2.0).floor().max(0.0) as i32;
            let y1 = (cy + box_sz * 0.5 + 2.0).ceil().min(h as f32) as i32;
            for py in y0..y1 {
                for px in x0..x1 {
                    let d = rounded_rect_sdf(
                        (px as f32 + 0.5) - (cx - box_sz * 0.5),
                        (py as f32 + 0.5) - (cy - box_sz * 0.5),
                        box_sz,
                        box_sz,
                        box_r,
                    );
                    let cov = (0.5 - d).clamp(0.0, 1.0);
                    if cov > 0.002 {
                        blend_over_pm(pixels, w, h, px, py, hr, hg, hb, ha * cov);
                    }
                }
            }
        }

        // 2. Anti-aliased vector icon with smooth macOS hover scale & slight upward bounce
        let sc = scales[idx] * if is_prs { 0.94 } else { 1.0 };
        let lift = (scales[idx] - 1.0) * 8.5 * dpi;
        let icx = cx;
        let icy = cy - lift;
        let unit = dpi * sc;

        let span = (15.0 * unit).ceil() as i32;
        let x0 = (icx as i32 - span).max(0);
        let x1 = (icx as i32 + span + 1).min(w);
        let y0 = (icy as i32 - span).max(0);
        let y1 = (icy as i32 + span + 1).min(h);

        if idx == 0 {
            // Task Manager: crisp monitor frame + ECG performance pulse wave
            let fw = 18.0 * unit;
            let fh = 14.0 * unit;
            let fr = 2.6 * unit;
            let stroke = 0.85 * unit;
            let pts: [(f32, f32); 6] = [
                (-6.2 * unit, 1.0 * unit),
                (-3.0 * unit, 1.0 * unit),
                (-1.2 * unit, -3.4 * unit),
                (1.2 * unit, 3.8 * unit),
                (3.2 * unit, -0.8 * unit),
                (6.2 * unit, -0.8 * unit),
            ];
            for py in y0..y1 {
                for px in x0..x1 {
                    let lx = (px as f32 + 0.5) - icx;
                    let ly = (py as f32 + 0.5) - icy;
                    let d_box = rounded_rect_sdf(lx + fw * 0.5, ly + fh * 0.5, fw, fh, fr).abs() - stroke;
                    let mut d_wave = 999.0f32;
                    for s in 0..5 {
                        let d = sd_segment(lx, ly, pts[s].0, pts[s].1, pts[s + 1].0, pts[s + 1].1)
                            - (0.82 * unit);
                        if d < d_wave {
                            d_wave = d;
                        }
                    }
                    let d = d_box.min(d_wave);
                    let cov = (0.5 - d).clamp(0.0, 1.0);
                    if cov > 0.002 {
                        blend_over_pm(pixels, w, h, px, py, ir, ig, ib, 0.94 * cov);
                    }
                }
            }
        } else {
            // Taskbar Settings: crisp 8-tooth Fluent precision gear
            let r_base = 6.2 * unit;
            let r_tooth = 2.0 * unit;
            let r_hole = 3.1 * unit;
            for py in y0..y1 {
                for px in x0..x1 {
                    let lx = (px as f32 + 0.5) - icx;
                    let ly = (py as f32 + 0.5) - icy;
                    let r = (lx * lx + ly * ly).sqrt();
                    let ang = ly.atan2(lx);
                    // Flat-topped smooth gear teeth (8 symmetric teeth)
                    let tooth = ((ang * 8.0).cos() * 2.2).clamp(-1.0, 1.0) * 0.5 + 0.5;
                    let outer_r = r_base + r_tooth * tooth;
                    let d_outer = r - outer_r;
                    let d_inner = r_hole - r;
                    let d = d_outer.max(d_inner);
                    let cov = (0.5 - d).clamp(0.0, 1.0);
                    if cov > 0.002 {
                        blend_over_pm(pixels, w, h, px, py, ir, ig, ib, 0.94 * cov);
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
    if hwnd.0.is_null() || w < 24 || h < 24 {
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
            fill_card_pixels(pixels, w, h, &st.vis, st.last_edge, st.last_dpi_scale, st.win11);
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

/// Computes the Floating Utility Dock Card rect on the LEFT (Widget slot!):
/// - Widgets ON: sits 8px right of Widgets card -> `[Widget] [Task Manager | Taskbar Settings]`
/// - Widgets OFF: sits cleanly at far left (`mon.left + 10px`) -> `[Task Manager | Taskbar Settings]`
/// - Left-aligned taskbar fallback: if Apps start on the far left and would overlap, sits cleanly
///   `8px` to the left of System Tray!
fn compute_util_dock_rect(
    edge: u32,
    tb_rc: RECT,
    mon_rc: RECT,
    dpi: f32,
    taskbar_lifted: bool,
    pills: &[PillRect],
    widget_pill: Option<PillRect>,
) -> Option<PillRect> {
    let is_v = edge == 0 || edge == 2;
    let expand_v = if taskbar_lifted {
        (DOCK_EXPAND_V_DIP * dpi).round() as i32
    } else {
        (2.0 * dpi).round() as i32
    };
    let margin = (DOCK_EDGE_MARGIN_DIP * dpi).round() as i32;
    let gap = (8.0 * dpi).round() as i32;
    let span = (96.0 * dpi).round() as i32;

    if is_v {
        let (left, right) = if taskbar_lifted {
            (
                (tb_rc.left - expand_v).max(mon_rc.left + 4),
                (tb_rc.right + expand_v).min(mon_rc.right - 4),
            )
        } else {
            (tb_rc.left + 2, tb_rc.right - 2)
        };
        let top = match widget_pill {
            Some(wp) => wp.bottom + gap,
            None => mon_rc.top + margin,
        };
        let cand = PillRect {
            left,
            top,
            right,
            bottom: top + span,
        };
        let collides = pills.iter().any(|p| cand.bottom + 4 > p.top && cand.top < p.bottom + 4);
        if !collides && cand.bottom <= mon_rc.bottom - margin {
            return Some(cand);
        }
        return None;
    }

    let (top, bottom) = if taskbar_lifted {
        (
            (tb_rc.top - expand_v).max(mon_rc.top + 4),
            (tb_rc.bottom + expand_v).min(mon_rc.bottom - 4),
        )
    } else {
        (
            (tb_rc.top - expand_v).max(mon_rc.top + 2),
            (tb_rc.bottom - 2).min(mon_rc.bottom - 2),
        )
    };

    // Primary position: LEFT side (immediately right of Widgets if active, else far-left margin!)
    let left_pref = match widget_pill {
        Some(wp) => wp.right + gap,
        None => mon_rc.left + margin,
    };
    let cand = PillRect {
        left: left_pref,
        top,
        right: left_pref + span,
        bottom,
    };
    let collides_left = pills
        .iter()
        .any(|p| cand.right + 6 > p.left && cand.left < p.right + 6);
    if !collides_left && cand.right <= mon_rc.right - margin {
        return Some(cand);
    }

    // Smart fallback for Left-aligned taskbar (where Apps start at far left): place cleanly left of System Tray
    if let Some(tray) = pills.last() {
        let alt_r = tray.left - gap;
        let alt_l = alt_r - span;
        let alt = PillRect {
            left: alt_l,
            top,
            right: alt_r,
            bottom,
        };
        let collides_alt = pills
            .iter()
            .any(|p| alt.right + 6 > p.left && alt.left < p.right + 6);
        if !collides_alt && alt.left >= mon_rc.left + margin {
            return Some(alt);
        }
    }
    None
}

enum DockMeasure {
    HideNow,
    SlidOffscreen(HWND, u32, RECT),
    HoldLast(HWND, u32, RECT, RECT, f32),
    TransientEmpty(HWND, u32),
    Ready(HWND, u32, RECT, f32, Vec<PillRect>, Option<PillRect>),
}

/// Checks if a Dock Card aligned to `tb_rc` has slid completely offscreen (macOS Auto-Hide).
fn is_slid_offscreen(edge: u32, tb_rc: RECT, mon_rc: RECT, expand_v: i32) -> bool {
    match edge {
        0 => tb_rc.right + expand_v <= mon_rc.left,
        1 => tb_rc.bottom + expand_v <= mon_rc.top,
        2 => tb_rc.left - expand_v >= mon_rc.right,
        _ => tb_rc.top - expand_v >= mon_rc.bottom,
    }
}

/// Moves already-rendered Dock Cards in 0.01ms lockstep at 60fps when `Shell_TrayWnd` slides!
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
    for slot in &mut st.cards {
        if !slot.has_target || !slot.cur.valid() || slot.hwnd.0.is_null() {
            continue;
        }
        let (nx, ny) = if is_vertical {
            let left = tb_rc.left - expand_v;
            let w = slot.cur.width();
            slot.cur.left = left;
            slot.cur.right = left + w;
            slot.target.left = left;
            slot.target.right = left + w;
            slot.cur_f[0] = slot.cur.left as f32;
            slot.cur_f[2] = slot.cur.right as f32;
            (left, slot.cur.top)
        } else {
            let top = tb_rc.top - expand_v;
            let h = slot.cur.height();
            slot.cur.top = top;
            slot.cur.bottom = top + h;
            slot.target.top = top;
            slot.target.bottom = top + h;
            slot.cur_f[1] = slot.cur.top as f32;
            slot.cur_f[3] = slot.cur.bottom as f32;
            (slot.cur.left, top)
        };
        let flags = if !slot.visible {
            slot.visible = true;
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW
        } else {
            SWP_NOSIZE | SWP_NOACTIVATE
        };
        let _ = SetWindowPos(slot.hwnd, tb_hwnd, nx, ny, 0, 0, flags);
    }

    // Move clickable Utility Dock Card in exact 120fps lockstep during slide!
    if !st.vis.full_bar && st.util.rect.valid() && !st.util.hwnd.0.is_null() {
        let (ux, uy) = if is_vertical {
            let left = tb_rc.left - expand_v;
            let w = st.util.rect.width();
            st.util.rect.left = left;
            st.util.rect.right = left + w;
            (left, st.util.rect.top)
        } else {
            let top = tb_rc.top - expand_v;
            let h = st.util.rect.height();
            st.util.rect.top = top;
            st.util.rect.bottom = top + h;
            (st.util.rect.left, top)
        };
        let uflags = if !st.util.visible {
            st.util.visible = true;
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW
        } else {
            SWP_NOSIZE | SWP_NOACTIVATE
        };
        let _ = SetWindowPos(st.util.hwnd, HWND(-1isize as *mut _), ux, uy, 0, 0, uflags);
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
    let Some((tb_hwnd, edge, tb_rc, mon_rc, _work_rc, _win_ah)) = check_taskbar_ready(st.vis.dock_autohide) else {
        let _ = KillTimer(st.ctrl_hwnd, TIMER_SLIDE);
        st.slide_tracking = false;
        hide_all_cards(st);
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
        hide_all_cards(st);
        return;
    }

    st.poll_tick = st.poll_tick.wrapping_add(1);

    // Always inspect live Shell_TrayWnd rect first so slide transitions engage at 120fps immediately!
    let Some((tb_hwnd, edge, raw_tb_rc, mon_rc, _work_rc, win_auto_hide)) =
        check_taskbar_ready(st.vis.dock_autohide)
    else {
        st.empty_uia_streak = 0;
        hide_all_cards(st);
        return;
    };

    let dpi_scale = get_dpi_scale(tb_hwnd);
    let tb_rc = sync_taskbar_lift(st, tb_hwnd, edge, raw_tb_rc, mon_rc, win_auto_hide, dpi_scale);
    if !st.vis.full_bar && st.taskbar_lifted {
        sync_search_flyout_lift(edge, tb_rc, mon_rc);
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

    // If Shell_TrayWnd is actively sliding (macOS Auto-Hide), lock onto it at 120fps without UIA stalls!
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

    let uia_period = if st.poll_interval_ms <= 50 { 10 } else { 3 };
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

    let (tb_hwnd, edge, tb_rc, dpi_scale, pills, widget_pill) =
        match measure_dock_pills(st, tb_hwnd, edge, tb_rc, mon_rc, dpi_scale) {
            DockMeasure::HideNow => {
                st.empty_uia_streak = 0;
                hide_all_cards(st);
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
                    hide_all_cards(st);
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

    // 2-poll debounce guard on sudden large width expansion (>60px) so a 1-frame Explorer button click
    // animation NEVER causes the Apps Dock to jump wide and snap back!
    if !st.vis.full_bar && !force_repaint {
        let is_v = edge == 0 || edge == 2;
        let sudden_widen = pills.iter().enumerate().any(|(i, p)| {
            let slot = &st.cards[i];
            if !slot.visible || !slot.target.valid() {
                return false;
            }
            let cur_span = if is_v { slot.target.height() } else { slot.target.width() };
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

    // Make empty taskbar space 100% click-through in Dock Mode!
    apply_taskbar_clickthrough_rgn(st, tb_hwnd, tb_rc, edge, &pills);

    let mut need_anim = false;
    for i in 0..3 {
        if let Some(target) = pills.get(i).copied() {
            let slot = &mut st.cards[i];
            slot.target = target;
            slot.has_target = true;

            if !slot.visible || !slot.cur.valid() {
                slot.cur = target;
                slot.cur_f = [target.left as f32, target.top as f32, target.right as f32, target.bottom as f32];
                render_layered_card(
                    slot.hwnd, tb_hwnd, target, &st.vis, edge, dpi_scale, st.win11, true,
                );
                slot.visible = true;
            } else if slot.cur != target {
                let jump = (slot.cur.left - target.left).abs()
                    + (slot.cur.top - target.top).abs()
                    + (slot.cur.right - target.right).abs()
                    + (slot.cur.bottom - target.bottom).abs();
                if st.vis.full_bar || jump > 360 {
                    slot.cur = target;
                    slot.cur_f = [target.left as f32, target.top as f32, target.right as f32, target.bottom as f32];
                    render_layered_card(
                        slot.hwnd, tb_hwnd, target, &st.vis, edge, dpi_scale, st.win11, false,
                    );
                } else {
                    if force_repaint {
                        render_layered_card(
                            slot.hwnd, tb_hwnd, slot.cur, &st.vis, edge, dpi_scale, st.win11, false,
                        );
                    }
                    need_anim = true;
                }
            } else if force_repaint {
                render_layered_card(
                    slot.hwnd, tb_hwnd, target, &st.vis, edge, dpi_scale, st.win11, false,
                );
            } else {
                ensure_below_taskbar(slot.hwnd, tb_hwnd);
            }
        } else {
            let slot = &mut st.cards[i];
            slot.has_target = false;
            if slot.visible && !slot.hwnd.0.is_null() {
                let _ = ShowWindow(slot.hwnd, SW_HIDE);
                slot.visible = false;
            }
        }
    }

    // Render / position the Floating Clickable Utility Dock Card ([Task Manager | Taskbar Settings])
    if !st.vis.full_bar {
        if let Some(ur) = compute_util_dock_rect(edge, tb_rc, mon_rc, dpi_scale, st.taskbar_lifted, &pills, widget_pill) {
            let moved_or_new = !st.util.visible || st.util.rect != ur;
            st.util.rect = ur;
            if moved_or_new || force_repaint {
                render_util_dock(st, !st.util.visible);
            }
        } else if st.util.visible {
            let _ = ShowWindow(st.util.hwnd, SW_HIDE);
            st.util.visible = false;
        }
    } else if st.util.visible {
        let _ = ShowWindow(st.util.hwnd, SW_HIDE);
        st.util.visible = false;
    }

    if need_anim && !st.animating {
        st.animating = true;
        st.last_anim_at = Some(Instant::now());
        set_dock_hi_res(true);
        let _ = SetTimer(st.ctrl_hwnd, TIMER_ANIM, 10, None);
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
    for slot in &mut st.cards {
        if !slot.has_target || !slot.visible {
            continue;
        }
        if slot.cur == slot.target {
            continue;
        }
        let tgt_f = [
            slot.target.left as f32,
            slot.target.top as f32,
            slot.target.right as f32,
            slot.target.bottom as f32,
        ];
        for k in 0..4 {
            let diff = tgt_f[k] - slot.cur_f[k];
            if diff.abs() <= 0.6 {
                slot.cur_f[k] = tgt_f[k];
            } else {
                slot.cur_f[k] += diff * alpha;
            }
        }
        let next = PillRect {
            left: slot.cur_f[0].round() as i32,
            top: slot.cur_f[1].round() as i32,
            right: slot.cur_f[2].round() as i32,
            bottom: slot.cur_f[3].round() as i32,
        };
        if next != slot.cur {
            slot.cur = next;
            render_layered_card(
                slot.hwnd,
                st.last_tb_hwnd,
                slot.cur,
                &st.vis,
                st.last_edge,
                st.last_dpi_scale,
                st.win11,
                false,
            );
        }
        if slot.cur != slot.target {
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
/// Returns `(tb_hwnd, edge, tb_rc, mon_rc, work_rc, win_auto_hide_enabled)`.
unsafe fn check_taskbar_ready(allow_custom_autohide: bool) -> Option<(HWND, u32, RECT, RECT, RECT, bool)> {
    let tray_cls = to_wide("Shell_TrayWnd");
    let tb_hwnd = FindWindowW(PCWSTR(tray_cls.as_ptr()), PCWSTR::null()).ok()?;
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
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: tb_hwnd,
        ..Default::default()
    };
    let win_auto_hide = (SHAppBarMessage(ABM_GETSTATE, &mut abd) & (ABS_AUTOHIDE as usize)) != 0;
    let edge = if SHAppBarMessage(ABM_GETTASKBARPOS, &mut abd) != 0 {
        abd.uEdge
    } else if tb_h > tb_w {
        if tb_rc.left <= mon_rc.left + 80 { 0 } else { 2 }
    } else if tb_rc.top <= mon_rc.top + 80 {
        1
    } else {
        3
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
                    let mut tray_union: Option<RECT> = None;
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
                                tray_union = Some(union_rect(tray_union, r));
                            }
                        }
                    }
                    if let Some(tr) = tray_union {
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
    let pad_apps = (DOCK_PAD_X_APPS_DIP * dpi_scale).round() as i32;
    let pad_tray = (DOCK_PAD_X_TRAY_DIP * dpi_scale).round() as i32;

    let mut widget_pill: Option<PillRect> = None;
    let mut pills: Vec<PillRect> = raw_cards
        .into_iter()
        .filter_map(|(r, kind)| {
            let pad_main = if kind == 2 { pad_tray } else { pad_apps };
            let p = if is_vertical {
                let (left, right) = if st.taskbar_lifted {
                    (
                        (tb_rc.left - expand_v).max(mon_rc.left + 4),
                        (tb_rc.right + expand_v).min(mon_rc.right - 4),
                    )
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
                    (
                        (tb_rc.top - expand_v).max(mon_rc.top + 4),
                        (tb_rc.bottom + expand_v).min(mon_rc.bottom - 4),
                    )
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
    if work == mon {
        let style = GetWindowLongW(fg, GWL_STYLE) as u32;
        if IsZoomed(fg).as_bool()
            || (style & WS_CAPTION.0) == WS_CAPTION.0
            || (style & WS_THICKFRAME.0) != 0
        {
            return false;
        }
    }
    true
}
