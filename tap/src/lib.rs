#![allow(non_snake_case, non_camel_case_types)]

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Instant;
use windows::core::{implement, BSTR, GUID, HRESULT, IUnknown, Interface, PCSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, BOOL, CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_NOINTERFACE, E_POINTER,
    HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, POINT, RECT, S_FALSE, S_OK, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, SetWindowRgn, HRGN, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::Storage::FileSystem::{FlushFileBuffers, ReadFile, WriteFile, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, IClassFactory, IClassFactory_Impl,
    COINIT_MULTITHREADED,
};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleExW, GetProcAddress, LoadLibraryExW,
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::Ole::{IObjectWithSite, IObjectWithSite_Impl};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_MESSAGE,
    PIPE_TYPE_MESSAGE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_DWORD,
    REG_OPTION_NON_VOLATILE,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject, INFINITE,
    PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SHAppBarMessage, SetWindowSubclass, ABM_GETSTATE,
    ABM_GETTASKBARPOS, ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW, FindWindowW, GetClassNameW,
    GetCursorPos, GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
    IsIconic, IsWindow, IsWindowVisible, IsZoomed, KillTimer, RegisterClassW, SendMessageTimeoutW,
    SetTimer, SetWindowPos, UnregisterClassW, GWL_EXSTYLE, GWL_STYLE, HWND_BROADCAST, HWND_MESSAGE,
    SET_WINDOW_POS_FLAGS, SMTO_ABORTIFHUNG, SMTO_BLOCK, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, WINDOWPOS, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_SETTINGCHANGE, WM_TIMER,
    WNDCLASSW, WS_CAPTION, WS_EX_TOOLWINDOW, WS_THICKFRAME,
};

/// Unique COM CLSID for altwall Taskbar TAP: {7B8E4C1A-9F2D-4E6B-8A13-5C2E1F9B40A7}
pub const CLSID_ALTWALL_TAP: GUID = GUID::from_u128(0x7b8e4c1a_9f2d_4e6b_8a13_5c2e1f9b40a7);

const IID_IVISUAL_TREE_SERVICE: GUID = GUID::from_u128(0xa593b11a_d17f_48bb_8f66_83910731c8a5);
const IID_IXAML_DIAGNOSTICS: GUID = GUID::from_u128(0x18c9e2b6_3f43_4116_9f2b_ff935d7770d2);
const IID_IVISUAL_TREE_SERVICE_CALLBACK: GUID =
    GUID::from_u128(0xaa7a8931_80e4_4fec_8f3b_553f87b4966e);
const IID_IVISUAL_TREE_SERVICE_CALLBACK2: GUID =
    GUID::from_u128(0xbad9eb88_ae77_4397_b948_5fa2db0a19ea);
const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
const IID_IUI_ELEMENT: GUID = GUID::from_u128(0x676d0be9_b65c_41c6_ba40_58cf87f201c1);
const IID_IUI_ELEMENT9: GUID = GUID::from_u128(0xb4a04776_4e88_50ca_8f2b_08940d6c5f94);
const IID_IUI_ELEMENT10: GUID = GUID::from_u128(0xd531c629_ad2c_5f6b_adcf_fb87287d18d7);

const PIPE_NAME: &str = r"\\.\pipe\altwall_tb_tap_v5";
const WM_TAP_APPLY: u32 = WM_APP + 101;
const WM_TAP_DETACH: u32 = WM_APP + 102;
const TIMER_MAG_IDLE: usize = 10;
const TIMER_MAG_ANIM: usize = 11;
const SWP_NOSENDCHANGING: SET_WINDOW_POS_FLAGS = SET_WINDOW_POS_FLAGS(0x0400);
const TB_SUBCLASS_ID: usize = 0xA17B_0001;
const DOCK_LIFT_DIP: f32 = 12.0;
const DWMWA_EXTENDED_FRAME_BOUNDS: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(9);
const DWMWA_CLOAKED: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(14);

type InstanceHandle = u64;

#[repr(C)]
#[derive(Copy, Clone)]
struct SourceInfo {
    file_name: *mut u16,
    line_number: u32,
    column_number: u32,
    char_position: u32,
    hash: *mut u16,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct ParentChildRelation {
    parent: InstanceHandle,
    child: InstanceHandle,
    child_index: u32,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct VisualElement {
    handle: InstanceHandle,
    src_info: SourceInfo,
    typ: *const u16,
    name: *const u16,
    num_children: u32,
}

#[repr(C)]
struct PropertyChainSource {
    handle: InstanceHandle,
    target_type: *mut u16,
    name: *mut u16,
    source: i32,
    src_info: SourceInfo,
}

#[repr(C)]
struct PropertyChainValue {
    index: u32,
    typ: *mut u16,
    declaring_type: *mut u16,
    value_type: *mut u16,
    item_type: *mut u16,
    value: *mut u16,
    overridden: i32,
    metadata_bits: i64,
    property_name: *mut u16,
    property_chain_index: u32,
}

#[repr(C)]
struct IVisualTreeServiceVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    advise_visual_tree_change: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
    unadvise_visual_tree_change: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
    get_enums: unsafe extern "system" fn(*mut c_void, *mut u32, *mut *mut c_void) -> HRESULT,
    create_instance: unsafe extern "system" fn(
        *mut c_void,
        *const u16,
        *const u16,
        *mut InstanceHandle,
    ) -> HRESULT,
    get_property_values_chain: unsafe extern "system" fn(
        *mut c_void,
        InstanceHandle,
        *mut u32,
        *mut *mut PropertyChainSource,
        *mut u32,
        *mut *mut PropertyChainValue,
    ) -> HRESULT,
    set_property:
        unsafe extern "system" fn(*mut c_void, InstanceHandle, InstanceHandle, u32) -> HRESULT,
    clear_property: unsafe extern "system" fn(*mut c_void, InstanceHandle, u32) -> HRESULT,
}

#[repr(C)]
struct RawVts {
    vtbl: *const IVisualTreeServiceVtbl,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct PtF32 {
    x: f32,
    y: f32,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Vec2 {
    x: f32,
    y: f32,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Vec3 {
    x: f32,
    y: f32,
    z: f32,
}

#[repr(C)]
struct RawUnkVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct RawUnk {
    vtbl: *const RawUnkVtbl,
}

#[repr(C)]
struct RawXamlDiagVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    _get_dispatcher: usize,
    _get_ui_layer: usize,
    _get_application: usize,
    get_iinspectable_from_handle:
        unsafe extern "system" fn(*mut c_void, InstanceHandle, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct RawXamlDiag {
    vtbl: *const RawXamlDiagVtbl,
}

#[repr(C)]
struct RawUIElementVtbl {
    _pad0: [usize; 21],
    get_visibility: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    _pad1: [usize; 76],
    transform_to_visual:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct RawUIElement {
    vtbl: *const RawUIElementVtbl,
}

#[repr(C)]
struct RawUIElement9Vtbl {
    _pad0: [usize; 10],
    get_translation: unsafe extern "system" fn(*mut c_void, *mut Vec3) -> HRESULT,
    put_translation: unsafe extern "system" fn(*mut c_void, Vec3) -> HRESULT,
    _pad1: [usize; 6],
    get_scale: unsafe extern "system" fn(*mut c_void, *mut Vec3) -> HRESULT,
    put_scale: unsafe extern "system" fn(*mut c_void, Vec3) -> HRESULT,
    _pad2: [usize; 4],
    get_center_point: unsafe extern "system" fn(*mut c_void, *mut Vec3) -> HRESULT,
    put_center_point: unsafe extern "system" fn(*mut c_void, Vec3) -> HRESULT,
}

#[repr(C)]
struct RawUIElement9 {
    vtbl: *const RawUIElement9Vtbl,
}

#[repr(C)]
struct RawUIElement10Vtbl {
    _pad0: [usize; 6],
    get_actual_offset: unsafe extern "system" fn(*mut c_void, *mut Vec3) -> HRESULT,
    get_actual_size: unsafe extern "system" fn(*mut c_void, *mut Vec2) -> HRESULT,
    get_xaml_root: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct RawUIElement10 {
    vtbl: *const RawUIElement10Vtbl,
}

#[repr(C)]
struct RawXamlRootVtbl {
    _pad0: [usize; 8],
    get_rasterization_scale: unsafe extern "system" fn(*mut c_void, *mut f64) -> HRESULT,
}

#[repr(C)]
struct RawXamlRoot {
    vtbl: *const RawXamlRootVtbl,
}

#[repr(C)]
struct RawGeneralTransformVtbl {
    _pad0: [usize; 7],
    transform_point: unsafe extern "system" fn(*mut c_void, PtF32, *mut PtF32) -> HRESULT,
}

#[repr(C)]
struct RawGeneralTransform {
    vtbl: *const RawGeneralTransformVtbl,
}

#[repr(C)]
struct VtsCallbackVtbl {
    query_interface:
        unsafe extern "system" fn(*mut VtsCallbackObj, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut VtsCallbackObj) -> u32,
    release: unsafe extern "system" fn(*mut VtsCallbackObj) -> u32,
    on_visual_tree_change: unsafe extern "system" fn(
        *mut VtsCallbackObj,
        ParentChildRelation,
        VisualElement,
        i32,
    ) -> HRESULT,
    on_element_state_changed:
        unsafe extern "system" fn(*mut VtsCallbackObj, InstanceHandle, i32, *const u16) -> HRESULT,
}

#[repr(C)]
struct VtsCallbackObj {
    vtbl: *const VtsCallbackVtbl,
    refs: AtomicU32,
    vts_ptr: usize,
    xd_ptr: usize,
}

static CALLBACK_VTBL: VtsCallbackVtbl = VtsCallbackVtbl {
    query_interface: cb_query_interface,
    add_ref: cb_add_ref,
    release: cb_release,
    on_visual_tree_change: cb_on_visual_tree_change,
    on_element_state_changed: cb_on_element_state_changed,
};

unsafe extern "system" fn cb_on_element_state_changed(
    _this: *mut VtsCallbackObj,
    _element: InstanceHandle,
    _state: i32,
    _ctx: *const u16,
) -> HRESULT {
    S_OK
}

unsafe extern "system" fn cb_query_interface(
    this: *mut VtsCallbackObj,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    let iid = *riid;
    if iid == IID_IUNKNOWN
        || iid == IID_IVISUAL_TREE_SERVICE_CALLBACK
        || iid == IID_IVISUAL_TREE_SERVICE_CALLBACK2
    {
        *ppv = this as *mut c_void;
        cb_add_ref(this);
        S_OK
    } else {
        *ppv = std::ptr::null_mut();
        E_NOINTERFACE
    }
}

unsafe extern "system" fn cb_add_ref(this: *mut VtsCallbackObj) -> u32 {
    (*this).refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn cb_release(this: *mut VtsCallbackObj) -> u32 {
    let prev = (*this).refs.fetch_sub(1, Ordering::AcqRel);
    if prev == 1 {
        drop(Box::from_raw(this));
    }
    prev - 1
}

fn create_callback_obj(vts_ptr: usize, xd_ptr: usize) -> *mut VtsCallbackObj {
    Box::into_raw(Box::new(VtsCallbackObj {
        vtbl: &CALLBACK_VTBL,
        refs: AtomicU32::new(1),
        vts_ptr,
        xd_ptr,
    }))
}

#[derive(Copy, Clone, Default)]
struct PropIndices {
    vis_idx: Option<u32>,
    opacity_idx: Option<u32>,
    fill_idx: Option<u32>,
}

#[derive(Copy, Clone)]
struct ElemEntry {
    vts_ptr: usize,
    props: PropIndices,
    fill_dirty: bool,
}

#[derive(Copy, Clone)]
struct DockIconEntry {
    xd_ptr: usize,
    anchor_handle: InstanceHandle,
    is_wide: bool,
    cur_scale: f32,
    cur_tx: f32,
    cur_ty: f32,
    dirty: bool,
}

#[derive(Copy, Clone)]
struct SiteEntry {
    vts_ptr: usize,
    xd_ptr: usize,
    cb_ptr: usize,
}

#[derive(Copy, Clone, Default)]
struct DesiredState {
    hide_fill: bool,
    hide_stroke: bool,
    /// Optional solid/translucent XAML Fill color `#AARRGGBB` (used when `use_xaml_fill == true`)
    use_xaml_fill: bool,
    fill_argb: u32,
    /// Luminous iOS Liquid Glass top specular edge highlight (`#66FFFFFF`) on BackgroundStroke
    glass_rim: bool,
    /// Floating Dock Mode: Zero-blink lifted subclass + silky 120fps macOS hover icon magnification
    dock_magnify: bool,
    /// macOS-style smooth slide-down Auto-Hide for Floating Dock
    dock_autohide: bool,
}

#[derive(Copy, Clone)]
struct CachedEnv {
    at: Instant,
    mon_rc: RECT,
    edge: u32,
    dpi_scale: f32,
    win_auto_hide: bool,
    fullscreen: bool,
    popup_open: bool,
}

#[derive(Default)]
struct TapState {
    sites: Vec<SiteEntry>,
    parent_map: HashMap<InstanceHandle, (InstanceHandle, String)>,
    bg_fills: HashMap<InstanceHandle, ElemEntry>,
    bg_strokes: HashMap<InstanceHandle, ElemEntry>,
    dock_icons: HashMap<InstanceHandle, DockIconEntry>,
    desired: DesiredState,
    mag_timer_mode: u8, // 0=off, 1=idle(45ms), 2=anim(8ms high-res 120fps)
    slide_init: bool,
    cur_slide_off: f32,
    dock_revealed: bool,
    leave_since: Option<Instant>,
    last_anim_tick: Option<Instant>,
    cached_env: Option<CachedEnv>,
    last_reply: [u8; 4],
}

static STATE: OnceLock<Mutex<TapState>> = OnceLock::new();
static UI_HWND: AtomicIsize = AtomicIsize::new(0);
static PIPE_RUNNING: AtomicBool = AtomicBool::new(false);
static SERVER_ALIVE: AtomicBool = AtomicBool::new(true);
static OWNER_PID: AtomicU32 = AtomicU32::new(0);
static WATCHED_PID: AtomicU32 = AtomicU32::new(0);
static ORIG_SYS_LIGHT: AtomicU32 = AtomicU32::new(0); // 0=unknown, 1=dark(0), 2=light(1)
static SUBCLASS_HWND: AtomicIsize = AtomicIsize::new(0);
static DOCK_POS_LOCK: AtomicBool = AtomicBool::new(false);
static TARGET_TB_X: AtomicI32 = AtomicI32::new(0);
static TARGET_TB_Y: AtomicI32 = AtomicI32::new(0);
static HI_RES_TIMER_ON: AtomicBool = AtomicBool::new(false);

type FnTimePeriod = unsafe extern "system" fn(u32) -> u32;

unsafe fn set_high_res_timer(enable: bool) {
    if HI_RES_TIMER_ON.swap(enable, Ordering::SeqCst) == enable {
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

unsafe fn send_ui_timeout(msg: u32) {
    let raw_hwnd = UI_HWND.load(Ordering::SeqCst);
    if raw_hwnd != 0 {
        let mut _res = 0usize;
        let _ = SendMessageTimeoutW(
            HWND(raw_hwnd as *mut _),
            msg,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            500,
            Some(&mut _res),
        );
    }
}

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

unsafe fn reset_wca_on_all_taskbars() {
    let u32_mod = to_wide("user32.dll");
    let Ok(hmod) = LoadLibraryExW(PCWSTR(u32_mod.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
    else {
        return;
    };
    let Some(proc_addr) = GetProcAddress(hmod, PCSTR(b"SetWindowCompositionAttribute\0".as_ptr()))
    else {
        return;
    };
    let set_wca: FnSetWindowCompositionAttribute = std::mem::transmute(proc_addr);

    let mut policy = AccentPolicy {
        accent_state: 0, // ACCENT_DISABLED
        accent_flags: 0,
        gradient_color: 0,
        animation_id: 0,
    };
    let mut data = WindowCompositionAttribData {
        attrib: 19, // WCA_ACCENT_POLICY
        pv_data: &mut policy as *mut AccentPolicy as *mut c_void,
        cb_data: std::mem::size_of::<AccentPolicy>(),
    };

    let primary_cls = to_wide("Shell_TrayWnd");
    if let Ok(hwnd) = FindWindowW(PCWSTR(primary_cls.as_ptr()), PCWSTR::null()) {
        let _ = set_wca(hwnd, &mut data);
    }

    let sec_cls = to_wide("Shell_SecondaryTrayWnd");
    let mut cur = HWND::default();
    while let Ok(next) =
        FindWindowExW(HWND::default(), cur, PCWSTR(sec_cls.as_ptr()), PCWSTR::null())
    {
        if next.0.is_null() {
            break;
        }
        let _ = set_wca(next, &mut data);
        cur = next;
    }
}

unsafe fn restore_system_light_if_saved() {
    let enc = ORIG_SYS_LIGHT.swap(0, Ordering::SeqCst);
    if enc == 0 {
        return;
    }
    let val: u32 = if enc == 2 { 1 } else { 0 };
    let mut hkey = HKEY::default();
    let sub = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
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
        let vname = to_wide("SystemUsesLightTheme");
        let bytes = val.to_le_bytes();
        let _ = RegSetValueExW(hkey, PCWSTR(vname.as_ptr()), 0, REG_DWORD, Some(&bytes));
        let _ = RegCloseKey(hkey);
    }
    let param = to_wide("ImmersiveColorSet");
    let _ = SendMessageTimeoutW(
        HWND_BROADCAST,
        WM_SETTINGCHANGE,
        WPARAM(0),
        LPARAM(param.as_ptr() as isize),
        SMTO_ABORTIFHUNG,
        600,
        None,
    );
}

/// Lock-free ComCtl32 subclass on `Shell_TrayWnd`: intercepts `WM_WINDOWPOSCHANGING`
/// synchronously inside `explorer.exe` BEFORE Windows renders a single frame, so Explorer can
/// NEVER blink the lifted/sliding Floating Dock back down to the screen edge!
unsafe extern "system" fn tb_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid: usize,
    _ref_data: usize,
) -> LRESULT {
    const WM_WINDOWPOSCHANGING: u32 = 0x0046;
    const WM_NCDESTROY: u32 = 0x0082;
    if msg == WM_WINDOWPOSCHANGING && DOCK_POS_LOCK.load(Ordering::Acquire) {
        // Let Explorer's original WndProc run FIRST, then enforce our lifted/sliding position LAST
        // so Explorer can NEVER clamp or blink Shell_TrayWnd back to the screen edge!
        let ret = DefSubclassProc(hwnd, msg, wparam, lparam);
        let wp = &mut *(lparam.0 as *mut WINDOWPOS);
        if (wp.flags.0 & SWP_NOMOVE.0) == 0 {
            wp.x = TARGET_TB_X.load(Ordering::Acquire);
            wp.y = TARGET_TB_Y.load(Ordering::Acquire);
        }
        return ret;
    } else if msg == WM_NCDESTROY {
        let _ = RemoveWindowSubclass(hwnd, Some(tb_subclass_proc), uid);
        SUBCLASS_HWND.store(0, Ordering::SeqCst);
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

unsafe fn ensure_tb_subclass(tb_hwnd: HWND) {
    if tb_hwnd.0.is_null() {
        return;
    }
    let cur = SUBCLASS_HWND.load(Ordering::SeqCst);
    if cur == tb_hwnd.0 as isize {
        return;
    }
    if cur != 0 {
        let old = HWND(cur as *mut _);
        if IsWindow(old).as_bool() {
            let _ = RemoveWindowSubclass(old, Some(tb_subclass_proc), TB_SUBCLASS_ID);
        }
        SUBCLASS_HWND.store(0, Ordering::SeqCst);
    }
    if SetWindowSubclass(tb_hwnd, Some(tb_subclass_proc), TB_SUBCLASS_ID, 0).as_bool() {
        SUBCLASS_HWND.store(tb_hwnd.0 as isize, Ordering::SeqCst);
    }
}

unsafe fn remove_tb_subclass() {
    DOCK_POS_LOCK.store(false, Ordering::SeqCst);
    let cur = SUBCLASS_HWND.swap(0, Ordering::SeqCst);
    if cur != 0 {
        let hwnd = HWND(cur as *mut _);
        if IsWindow(hwnd).as_bool() {
            let _ = RemoveWindowSubclass(hwnd, Some(tb_subclass_proc), TB_SUBCLASS_ID);
        }
    }
}

/// Snaps `Shell_TrayWnd` cleanly back to its native monitor edge and clears its window region.
unsafe fn restore_taskbar_position_on_crash() {
    DOCK_POS_LOCK.store(false, Ordering::SeqCst);
    let primary_cls = to_wide("Shell_TrayWnd");
    let Ok(tb_hwnd) = FindWindowW(PCWSTR(primary_cls.as_ptr()), PCWSTR::null()) else {
        return;
    };
    if tb_hwnd.0.is_null() || !IsWindowVisible(tb_hwnd).as_bool() {
        return;
    }
    // Always restore full hit-test window region on Shell_TrayWnd (undoes Dock empty-space click-through)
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
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
        return;
    }
    let mon_rc = mi.rcMonitor;
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: tb_hwnd,
        ..Default::default()
    };
    let auto_hide_on = (SHAppBarMessage(ABM_GETSTATE, &mut abd) & (ABS_AUTOHIDE as usize)) != 0;
    let edge = if SHAppBarMessage(ABM_GETTASKBARPOS, &mut abd) != 0 {
        abd.uEdge
    } else if tb_h > tb_w {
        if tb_rc.left <= mon_rc.left + 80 { 0 } else { 2 }
    } else if tb_rc.top <= mon_rc.top + 80 {
        1
    } else {
        3
    };

    if !auto_hide_on {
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
}

/// Watches the altwall.exe owner PID at 0% CPU via kernel WaitForSingleObject.
/// If altwall.exe is killed via Task Manager (End Task / TerminateProcess) or crashes,
/// this immediately restores Windows 11's native taskbar (subclass, position, region, XAML icons, fill, WCA, theme) within milliseconds!
fn ensure_owner_watcher(pid: u32) {
    if pid == 0 {
        return;
    }
    if WATCHED_PID.swap(pid, Ordering::SeqCst) == pid {
        return;
    }
    thread::spawn(move || unsafe {
        let Ok(hproc) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
            return;
        };
        if hproc.0.is_null() || hproc == INVALID_HANDLE_VALUE {
            return;
        }
        let _ = WaitForSingleObject(hproc, INFINITE);
        let _ = CloseHandle(hproc);

        // Only auto-restore if this exact PID was still the active owner (wasn't cleanly detached or replaced)
        if OWNER_PID.compare_exchange(pid, 0, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            send_ui_timeout(WM_TAP_DETACH);
            restore_taskbar_position_on_crash();
            set_high_res_timer(false);
            reset_wca_on_all_taskbars();
            restore_system_light_if_saved();
            SERVER_ALIVE.store(false, Ordering::SeqCst);
            WATCHED_PID.compare_exchange(pid, 0, Ordering::SeqCst, Ordering::SeqCst).ok();
        }
    });
}

fn state() -> &'static Mutex<TapState> {
    STATE.get_or_init(|| Mutex::new(TapState::default()))
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn bstr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let borrowed = ManuallyDrop::new(BSTR::from_raw(ptr));
    borrowed.to_string()
}

unsafe fn free_raw_bstr(ptr: *mut u16) {
    if !ptr.is_null() {
        drop(BSTR::from_raw(ptr as *const u16));
    }
}

fn find_dock_anchor(
    parent_map: &HashMap<InstanceHandle, (InstanceHandle, String)>,
    mut handle: InstanceHandle,
) -> Option<InstanceHandle> {
    for _ in 0..10 {
        let Some((parent, _)) = parent_map.get(&handle) else {
            break;
        };
        if *parent == 0 || *parent == handle {
            break;
        }
        if let Some((_, ptag)) = parent_map.get(parent) {
            if ptag.starts_with("Taskbar.TaskListButton")
                || ptag.starts_with("Taskbar.ExperienceToggleButton")
                || ptag.starts_with("Taskbar.AugmentedEntryPointButton")
                || ptag.starts_with("SearchUx.SearchUI.SearchPillButton")
                || ptag.starts_with("SearchUx.SearchUI.SearchButtonControl")
            {
                return Some(*parent);
            }
        }
        handle = *parent;
    }
    None
}

#[inline]
unsafe fn com_release(ptr: *mut c_void) {
    if !ptr.is_null() {
        ((*(*(ptr as *mut RawUnk)).vtbl).release)(ptr);
    }
}

#[inline]
unsafe fn com_qi(ptr: *mut c_void, iid: &GUID) -> *mut c_void {
    if ptr.is_null() {
        return std::ptr::null_mut();
    }
    let mut out: *mut c_void = std::ptr::null_mut();
    if ((*(*(ptr as *mut RawUnk)).vtbl).query_interface)(ptr, iid, &mut out).is_ok() {
        out
    } else {
        std::ptr::null_mut()
    }
}

#[inline]
unsafe fn xd_get_inspectable(xd_ptr: usize, handle: InstanceHandle) -> *mut c_void {
    if xd_ptr == 0 || handle == 0 {
        return std::ptr::null_mut();
    }
    let xd = xd_ptr as *mut RawXamlDiag;
    let mut insp: *mut c_void = std::ptr::null_mut();
    if ((*(*xd).vtbl).get_iinspectable_from_handle)(xd as *mut c_void, handle, &mut insp).is_ok() {
        insp
    } else {
        std::ptr::null_mut()
    }
}

/// Applies GPU-composited Scale, CenterPoint, and Translation via `IUIElement9` (zero layout reflow!).
unsafe fn write_icon_transform(
    xd_ptr: usize,
    icon_handle: InstanceHandle,
    scale: f32,
    tx: f32,
    ty: f32,
    edge: u32,
) -> bool {
    let insp = xd_get_inspectable(xd_ptr, icon_handle);
    if insp.is_null() {
        return false;
    }
    let u9 = com_qi(insp, &IID_IUI_ELEMENT9);
    let u10 = com_qi(insp, &IID_IUI_ELEMENT10);
    let mut ok = false;
    if !u9.is_null() {
        let mut sz = Vec2 { x: 24.0, y: 24.0 };
        if !u10.is_null() {
            let _ = ((*(*(u10 as *mut RawUIElement10)).vtbl).get_actual_size)(u10, &mut sz);
        }
        let cp = match edge {
            0 => Vec3 { x: sz.x * 0.35, y: sz.y * 0.50, z: 0.0 }, // Left taskbar: grow rightward
            1 => Vec3 { x: sz.x * 0.50, y: sz.y * 0.35, z: 0.0 }, // Top taskbar: grow downward
            2 => Vec3 { x: sz.x * 0.65, y: sz.y * 0.50, z: 0.0 }, // Right taskbar: grow leftward
            _ => Vec3 { x: sz.x * 0.50, y: sz.y * 0.65, z: 0.0 }, // Bottom taskbar: grow upward above running dot!
        };
        let vtbl9 = &*(*(u9 as *mut RawUIElement9)).vtbl;
        let _ = (vtbl9.put_center_point)(u9, cp);
        let _ = (vtbl9.put_scale)(u9, Vec3 { x: scale, y: scale, z: 1.0 });
        let _ = (vtbl9.put_translation)(u9, Vec3 { x: tx, y: ty, z: 0.0 });
        ok = true;
    }
    com_release(u10);
    com_release(u9);
    com_release(insp);
    ok
}

/// Measures an icon's unmoved parent button center in screen pixels + icon DIP size + visibility.
unsafe fn query_icon_geometry(
    xd_ptr: usize,
    icon_handle: InstanceHandle,
    anchor_handle: InstanceHandle,
    origin_x: f32,
    origin_y: f32,
    fallback_dpi: f32,
) -> Option<(f32, f32, f32, f32, f32)> {
    let icon_insp = xd_get_inspectable(xd_ptr, icon_handle);
    if icon_insp.is_null() {
        return None;
    }
    let icon_u1 = com_qi(icon_insp, &IID_IUI_ELEMENT);
    let icon_u10 = com_qi(icon_insp, &IID_IUI_ELEMENT10);
    let mut vis = 1i32;
    let mut isz = Vec2::default();
    if !icon_u1.is_null() {
        let _ = ((*(*(icon_u1 as *mut RawUIElement)).vtbl).get_visibility)(icon_u1, &mut vis);
    }
    if !icon_u10.is_null() {
        let _ = ((*(*(icon_u10 as *mut RawUIElement10)).vtbl).get_actual_size)(icon_u10, &mut isz);
    }
    com_release(icon_u10);
    com_release(icon_u1);
    com_release(icon_insp);

    if vis != 0 || isz.x < 8.0 || isz.y < 8.0 {
        return None;
    }

    let anc_insp = xd_get_inspectable(xd_ptr, anchor_handle);
    if anc_insp.is_null() {
        return None;
    }
    let anc_u1 = com_qi(anc_insp, &IID_IUI_ELEMENT);
    let anc_u10 = com_qi(anc_insp, &IID_IUI_ELEMENT10);
    let mut out = None;

    if !anc_u1.is_null() && !anc_u10.is_null() {
        let mut avis = 1i32;
        let _ = ((*(*(anc_u1 as *mut RawUIElement)).vtbl).get_visibility)(anc_u1, &mut avis);
        let mut asz = Vec2::default();
        let _ = ((*(*(anc_u10 as *mut RawUIElement10)).vtbl).get_actual_size)(anc_u10, &mut asz);
        if avis == 0 && asz.x >= 16.0 && asz.y >= 16.0 {
            let mut dpi_scale = fallback_dpi;
            let mut xroot: *mut c_void = std::ptr::null_mut();
            if ((*(*(anc_u10 as *mut RawUIElement10)).vtbl).get_xaml_root)(anc_u10, &mut xroot)
                .is_ok()
                && !xroot.is_null()
            {
                let mut rs = 0.0f64;
                if ((*(*(xroot as *mut RawXamlRoot)).vtbl).get_rasterization_scale)(xroot, &mut rs)
                    .is_ok()
                    && rs >= 0.5
                {
                    dpi_scale = rs as f32;
                }
                com_release(xroot);
            }

            let mut gt: *mut c_void = std::ptr::null_mut();
            if ((*(*(anc_u1 as *mut RawUIElement)).vtbl).transform_to_visual)(
                anc_u1,
                std::ptr::null_mut(),
                &mut gt,
            )
            .is_ok()
                && !gt.is_null()
            {
                let mut pt = PtF32::default();
                let local_ctr = PtF32 {
                    x: asz.x * 0.5,
                    y: asz.y * 0.5,
                };
                if ((*(*(gt as *mut RawGeneralTransform)).vtbl).transform_point)(
                    gt,
                    local_ctr,
                    &mut pt,
                )
                .is_ok()
                {
                    let scx = origin_x + pt.x * dpi_scale;
                    let scy = origin_y + pt.y * dpi_scale;
                    out = Some((scx, scy, isz.x, isz.y, dpi_scale));
                }
                com_release(gt);
            }
        }
    }
    com_release(anc_u10);
    com_release(anc_u1);
    com_release(anc_insp);
    out
}

unsafe fn reset_all_dock_icons_on_ui_thread() {
    let items: Vec<(InstanceHandle, usize)> = if let Ok(mut st) = state().lock() {
        let mut v = Vec::new();
        for (&h, entry) in st.dock_icons.iter_mut() {
            if entry.dirty || (entry.cur_scale - 1.0).abs() > 0.001 || entry.cur_tx != 0.0 || entry.cur_ty != 0.0 {
                entry.cur_scale = 1.0;
                entry.cur_tx = 0.0;
                entry.cur_ty = 0.0;
                entry.dirty = false;
                v.push((h, entry.xd_ptr));
            }
        }
        v
    } else {
        Vec::new()
    };
    for (h, xd_ptr) in items {
        let _ = write_icon_transform(xd_ptr, h, 1.0, 0.0, 0.0, 3);
    }
}

unsafe fn set_mag_timer_mode(hwnd: HWND, mode: u8) {
    let prev = if let Ok(mut st) = state().lock() {
        let p = st.mag_timer_mode;
        st.mag_timer_mode = mode;
        p
    } else {
        return;
    };
    if prev == mode {
        return;
    }
    if prev == 1 {
        let _ = KillTimer(hwnd, TIMER_MAG_IDLE);
    } else if prev == 2 {
        let _ = KillTimer(hwnd, TIMER_MAG_ANIM);
    }
    if mode == 1 {
        set_high_res_timer(false);
        let _ = SetTimer(hwnd, TIMER_MAG_IDLE, 45, None);
    } else if mode == 2 {
        // Engage 1ms multimedia timer resolution ONLY while actively sliding or magnifying (true 120fps!),
        // released immediately when idle for 0% battery/CPU impact!
        set_high_res_timer(true);
        if let Ok(mut st) = state().lock() {
            st.last_anim_tick = Some(Instant::now());
        }
        let _ = SetTimer(hwnd, TIMER_MAG_ANIM, 8, None);
    } else {
        set_high_res_timer(false);
    }
}

/// Aligns Windows 11's interactive Search overlay (`SearchHost.exe` `Windows.UI.Core.CoreWindow`)
/// with our lifted Floating Dock so clicking the Search pill keeps the search box centered inside
/// the Dock instead of dropping 12px down to the un-lifted screen edge!
unsafe fn sync_search_flyout_lift(edge: u32, tb_rc: RECT, mon_rc: RECT) {
    let fg = GetForegroundWindow();
    if fg.0.is_null() || !IsWindowVisible(fg).as_bool() {
        return;
    }
    let mut cls = [0u16; 64];
    let len = GetClassNameW(fg, &mut cls) as usize;
    if &cls[..len] != "Windows.UI.Core.CoreWindow".encode_utf16().collect::<Vec<u16>>().as_slice() {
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
        std::mem::size_of::<u32>() as u32,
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
            | "Xaml_WindowedPopupClass"
            | "PopupHost"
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
        std::mem::size_of::<RECT>() as u32,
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

struct TaskbarIslandInfo {
    mon_rc: RECT,
    work_rc: RECT,
    edge: u32,
    dpi_scale: f32,
    win_auto_hide: bool,
}

unsafe fn get_taskbar_island_info() -> Option<TaskbarIslandInfo> {
    let tb_cls = to_wide("Shell_TrayWnd");
    let tb_hwnd = FindWindowW(PCWSTR(tb_cls.as_ptr()), PCWSTR::null()).ok()?;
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
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mon_rc, work_rc) = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
        (mi.rcMonitor, mi.rcWork)
    } else {
        (tb_rc, tb_rc)
    };
    let dpi = GetDpiForWindow(tb_hwnd);
    let dpi_scale = if dpi >= 96 {
        (dpi as f32 / 96.0).clamp(1.0, 3.0)
    } else {
        1.0
    };
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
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
    Some(TaskbarIslandInfo {
        mon_rc,
        work_rc,
        edge,
        dpi_scale,
        win_auto_hide,
    })
}

/// Runs on the XAML UI thread (8ms true 120fps while sliding or magnifying; 45ms ultra-lightweight check when idle).
/// Caches slow OS queries (SHAppBarMessage / GetMonitorInfoW / Fullscreen / Popup) every 200ms so every
/// 8ms animation frame runs in <0.05ms with silky frame-rate-independent exponential spring physics!
unsafe fn tick_dock_magnify(hwnd: HWND) {
    let (enabled, dock_autohide) = state()
        .lock()
        .map(|s| (s.desired.dock_magnify, s.desired.dock_autohide))
        .unwrap_or((false, false));
    if !enabled {
        set_mag_timer_mode(hwnd, 0);
        remove_tb_subclass();
        restore_taskbar_position_on_crash();
        reset_all_dock_icons_on_ui_thread();
        return;
    }

    let now = Instant::now();
    let dt = if let Ok(mut st) = state().lock() {
        let prev = st.last_anim_tick.replace(now);
        prev.map(|t| now.duration_since(t).as_secs_f32().clamp(0.004, 0.050))
            .unwrap_or(0.016)
    } else {
        0.016
    };

    // Fast taskbar rect fetch every frame; slow OS env queries cached for 200ms!
    let tb_cls = to_wide("Shell_TrayWnd");
    let Ok(tb_hwnd) = FindWindowW(PCWSTR(tb_cls.as_ptr()), PCWSTR::null()) else {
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

    let cached_valid = state()
        .lock()
        .ok()
        .and_then(|s| s.cached_env)
        .filter(|e| now.duration_since(e.at).as_millis() < 200);

    let env = if let Some(c) = cached_valid {
        c
    } else {
        let Some(fresh) = get_taskbar_island_info() else {
            return;
        };
        let c = CachedEnv {
            at: now,
            mon_rc: fresh.mon_rc,
            edge: fresh.edge,
            dpi_scale: fresh.dpi_scale,
            win_auto_hide: fresh.win_auto_hide,
            fullscreen: is_monitor_fullscreen(fresh.mon_rc, fresh.work_rc),
            popup_open: if dock_autohide { is_taskbar_popup_open() } else { false },
        };
        if let Ok(mut st) = state().lock() {
            st.cached_env = Some(c);
        }
        c
    };

    let mut cur = POINT::default();
    if GetCursorPos(&mut cur).is_err() {
        return;
    }

    let edge = env.edge;
    let is_vertical = edge == 0 || edge == 2;
    let mon_rc = env.mon_rc;
    let dpi_scale = env.dpi_scale;
    let fullscreen = env.fullscreen;
    let mut origin_x = tb_rc.left as f32;
    let mut origin_y = tb_rc.top as f32;

    // ─── PART 1: Zero-Blink Subclass Dock Lift + Silky 120fps macOS Slide-Down Auto-Hide ───
    let mut sliding = false;
    let mut dock_visible_now = true;

    if env.win_auto_hide || fullscreen {
        if DOCK_POS_LOCK.load(Ordering::Acquire) {
            remove_tb_subclass();
            if !env.win_auto_hide {
                restore_taskbar_position_on_crash();
            }
        }
        if let Ok(mut st) = state().lock() {
            st.slide_init = false;
        }
        if fullscreen {
            dock_visible_now = false;
        }
    } else {
        ensure_tb_subclass(tb_hwnd);
        let lift_px = (DOCK_LIFT_DIP * dpi_scale).round();
        let tb_thick = if is_vertical { tb_w } else { tb_h } as f32;
        let hidden_off = -(tb_thick + (14.0 * dpi_scale).round());

        let edge_trig = (3.0 * dpi_scale).round().max(3.0) as i32;
        let keep_band = (tb_thick + lift_px + (26.0 * dpi_scale).round()) as i32;
        let in_trigger = match edge {
            0 => cur.x <= mon_rc.left + edge_trig,
            1 => cur.y <= mon_rc.top + edge_trig,
            2 => cur.x >= mon_rc.right - edge_trig,
            _ => cur.y >= mon_rc.bottom - edge_trig,
        };
        let in_keep_zone = match edge {
            0 => cur.x <= mon_rc.left + keep_band,
            1 => cur.y <= mon_rc.top + keep_band,
            2 => cur.x >= mon_rc.right - keep_band,
            _ => cur.y >= mon_rc.bottom - keep_band,
        };
        let popup_open = env.popup_open;

        let target_off = if let Ok(mut st) = state().lock() {
            if !dock_autohide {
                st.dock_revealed = true;
                st.leave_since = None;
                lift_px
            } else {
                if popup_open {
                    st.dock_revealed = true;
                    st.leave_since = None;
                } else if !st.dock_revealed {
                    if in_trigger {
                        st.dock_revealed = true;
                        st.leave_since = None;
                    }
                } else if in_keep_zone {
                    st.leave_since = None;
                } else {
                    let since = *st.leave_since.get_or_insert(now);
                    if now.duration_since(since).as_millis() >= 340 {
                        st.dock_revealed = false;
                        st.leave_since = None;
                    }
                }
                if st.dock_revealed { lift_px } else { hidden_off }
            }
        } else {
            lift_px
        };

        let cur_off = if let Ok(mut st) = state().lock() {
            if !st.slide_init {
                st.cur_slide_off = target_off;
                st.slide_init = true;
            } else {
                let diff = target_off - st.cur_slide_off;
                if diff.abs() <= 0.45 {
                    st.cur_slide_off = target_off;
                } else {
                    // Frame-rate-independent velvety macOS slide: snappy rise (18/s), graceful descent (13/s)
                    let speed = if diff > 0.0 { 18.0f32 } else { 13.0f32 };
                    let alpha = 1.0 - (-speed * dt).exp();
                    st.cur_slide_off += diff * alpha;
                    sliding = true;
                }
            }
            st.cur_slide_off
        } else {
            lift_px
        };

        let off_i = cur_off.round() as i32;
        let (tx, ty) = match edge {
            0 => (mon_rc.left + off_i, mon_rc.top),
            1 => (mon_rc.left, mon_rc.top + off_i),
            2 => (mon_rc.right - tb_w - off_i, mon_rc.top),
            _ => (mon_rc.left, mon_rc.bottom - tb_h - off_i),
        };
        TARGET_TB_X.store(tx, Ordering::Release);
        TARGET_TB_Y.store(ty, Ordering::Release);
        DOCK_POS_LOCK.store(true, Ordering::Release);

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
            tb_rc = RECT {
                left: tx,
                top: ty,
                right: tx + tb_w,
                bottom: ty + tb_h,
            };
            origin_x = tx as f32;
            origin_y = ty as f32;
        }
        dock_visible_now = cur_off > 0.0;
        if dock_visible_now {
            sync_search_flyout_lift(edge, tb_rc, mon_rc);
        }
    }

    // ─── PART 2: Silky 120fps macOS Dock Cosine-Wave Icon Magnification ───
    let fallback_dpi = dpi_scale;

    let pad_perp = (22.0 * fallback_dpi).round() as i32;
    let pad_main = (120.0 * fallback_dpi).round() as i32;
    let near_bar = dock_visible_now
        && if is_vertical {
            cur.x >= tb_rc.left - pad_perp
                && cur.x <= tb_rc.right + pad_perp
                && cur.y >= tb_rc.top - pad_main
                && cur.y <= tb_rc.bottom + pad_main
        } else {
            cur.y >= tb_rc.top - pad_perp
                && cur.y <= tb_rc.bottom + pad_perp
                && cur.x >= tb_rc.left - pad_main
                && cur.x <= tb_rc.right + pad_main
        };

    let mode = state().lock().map(|s| s.mag_timer_mode).unwrap_or(0);
    if !near_bar && !sliding && mode == 1 {
        return; // 0% CPU when cursor is away and slide & icons are completely settled!
    }
    if (near_bar || sliding) && mode != 2 {
        set_mag_timer_mode(hwnd, 2);
    }

    let snapshot: Vec<(InstanceHandle, DockIconEntry)> = {
        let Ok(st) = state().lock() else {
            return;
        };
        st.dock_icons.iter().map(|(&h, &e)| (h, e)).collect()
    };
    if snapshot.is_empty() {
        if !near_bar && !sliding {
            set_mag_timer_mode(hwnd, 1);
        }
        return;
    }

    // Cosine wave influence radius in DIPs + true dt exponential spring (22/s -> buttery 120fps!)
    const RADIUS_DIP: f32 = 124.0;
    const MAX_SCALE_ICON: f32 = 1.48;
    const MAX_LIFT_ICON: f32 = 3.8;
    const MAX_SPREAD_ICON: f32 = 5.2;
    const MAX_SCALE_WIDE: f32 = 1.05;
    const MAX_LIFT_WIDE: f32 = 1.8;
    let smooth_alpha = 1.0 - (-22.0 * dt).exp();

    let mut updates: Vec<(InstanceHandle, f32, f32, f32, bool)> = Vec::with_capacity(snapshot.len());
    let mut any_active = false;

    for (h, entry) in snapshot {
        let mut tgt_scale = 1.0f32;
        let mut tgt_tx = 0.0f32;
        let mut tgt_ty = 0.0f32;

        if near_bar {
            if let Some((scx, scy, iw, _ih, dpi_scale)) = query_icon_geometry(
                entry.xd_ptr,
                h,
                entry.anchor_handle,
                origin_x,
                origin_y,
                fallback_dpi,
            ) {
                // Ensure this icon belongs to the visible primary taskbar island
                let inside = scx >= (tb_rc.left - 16) as f32
                    && scx <= (tb_rc.right + 16) as f32
                    && scy >= (tb_rc.top - 16) as f32
                    && scy <= (tb_rc.bottom + 16) as f32;
                if inside {
                    let signed_d = if is_vertical {
                        (cur.y as f32 - scy) / dpi_scale
                    } else {
                        (cur.x as f32 - scx) / dpi_scale
                    };
                    let dist = signed_d.abs();
                    if dist < RADIUS_DIP {
                        let u = dist / RADIUS_DIP;
                        let w = (0.5 * (1.0 + (std::f32::consts::PI * u).cos())).powf(1.35);
                        let wide = entry.is_wide || iw > 64.0;
                        let (max_s, max_l, max_sp) = if wide {
                            (MAX_SCALE_WIDE, MAX_LIFT_WIDE, 0.0)
                        } else {
                            (MAX_SCALE_ICON, MAX_LIFT_ICON, MAX_SPREAD_ICON)
                        };
                        tgt_scale = 1.0 + (max_s - 1.0) * w;
                        let lift = max_l * w;
                        let spread_wave = (std::f32::consts::PI * u).sin() * (1.0 - u);
                        let spread = if dist > 2.0 {
                            -signed_d.signum() * max_sp * spread_wave
                        } else {
                            0.0
                        };
                        match edge {
                            0 => {
                                tgt_tx = lift;
                                tgt_ty = spread;
                            }
                            1 => {
                                tgt_tx = spread;
                                tgt_ty = lift;
                            }
                            2 => {
                                tgt_tx = -lift;
                                tgt_ty = spread;
                            }
                            _ => {
                                tgt_tx = spread;
                                tgt_ty = -lift;
                            }
                        }
                    }
                }
            }
        }

        // Frame-rate-independent silky exponential spring
        let next_s = entry.cur_scale + (tgt_scale - entry.cur_scale) * smooth_alpha;
        let next_tx = entry.cur_tx + (tgt_tx - entry.cur_tx) * smooth_alpha;
        let next_ty = entry.cur_ty + (tgt_ty - entry.cur_ty) * smooth_alpha;

        let settled_rest = (tgt_scale - 1.0).abs() < 0.0005
            && (next_s - 1.0).abs() < 0.002
            && next_tx.abs() < 0.05
            && next_ty.abs() < 0.05;

        if settled_rest {
            if entry.dirty {
                let _ = write_icon_transform(entry.xd_ptr, h, 1.0, 0.0, 0.0, edge);
                updates.push((h, 1.0, 0.0, 0.0, false));
            }
        } else {
            let changed = (next_s - entry.cur_scale).abs() > 0.0005
                || (next_tx - entry.cur_tx).abs() > 0.02
                || (next_ty - entry.cur_ty).abs() > 0.02
                || !entry.dirty;
            if changed {
                let _ = write_icon_transform(entry.xd_ptr, h, next_s, next_tx, next_ty, edge);
            }
            any_active = true;
            updates.push((h, next_s, next_tx, next_ty, true));
        }
    }

    if let Ok(mut st) = state().lock() {
        for (h, s, tx, ty, d) in updates {
            if let Some(e) = st.dock_icons.get_mut(&h) {
                e.cur_scale = s;
                e.cur_tx = tx;
                e.cur_ty = ty;
                e.dirty = d;
            }
        }
    }

    if !near_bar && !any_active && !sliding {
        set_mag_timer_mode(hwnd, 1);
    }
}

fn is_taskbar_descendant(
    parent_map: &HashMap<InstanceHandle, (InstanceHandle, String)>,
    mut handle: InstanceHandle,
) -> bool {
    for _ in 0..24 {
        let Some((parent, tag)) = parent_map.get(&handle) else {
            break;
        };
        if tag.contains("Taskbar") {
            return true;
        }
        if *parent == 0 || *parent == handle {
            break;
        }
        handle = *parent;
    }
    false
}

unsafe fn query_prop_indices(vts_ptr: usize, handle: InstanceHandle) -> PropIndices {
    let mut out = PropIndices::default();
    if vts_ptr == 0 {
        return out;
    }
    let vts = vts_ptr as *mut RawVts;
    let mut src_cnt = 0u32;
    let mut src_ptr: *mut PropertyChainSource = std::ptr::null_mut();
    let mut prop_cnt = 0u32;
    let mut prop_ptr: *mut PropertyChainValue = std::ptr::null_mut();

    let hr = ((*(*vts).vtbl).get_property_values_chain)(
        vts as *mut c_void,
        handle,
        &mut src_cnt,
        &mut src_ptr,
        &mut prop_cnt,
        &mut prop_ptr,
    );

    if hr.is_ok() {
        if !prop_ptr.is_null() && prop_cnt > 0 {
            let props = std::slice::from_raw_parts(prop_ptr, prop_cnt as usize);
            for p in props {
                let pname = bstr_to_string(p.property_name);
                if pname == "Visibility" && out.vis_idx.is_none() {
                    out.vis_idx = Some(p.index);
                } else if pname == "Opacity" && out.opacity_idx.is_none() {
                    out.opacity_idx = Some(p.index);
                } else if pname == "Fill" && out.fill_idx.is_none() {
                    out.fill_idx = Some(p.index);
                }
                free_raw_bstr(p.typ);
                free_raw_bstr(p.declaring_type);
                free_raw_bstr(p.value_type);
                free_raw_bstr(p.item_type);
                free_raw_bstr(p.value);
                free_raw_bstr(p.property_name);
            }
        }
        if !src_ptr.is_null() && src_cnt > 0 {
            let srcs = std::slice::from_raw_parts(src_ptr, src_cnt as usize);
            for s in srcs {
                free_raw_bstr(s.target_type);
                free_raw_bstr(s.name);
                free_raw_bstr(s.src_info.file_name);
                free_raw_bstr(s.src_info.hash);
            }
        }
    }
    if !prop_ptr.is_null() {
        CoTaskMemFree(Some(prop_ptr as *const c_void));
    }
    if !src_ptr.is_null() {
        CoTaskMemFree(Some(src_ptr as *const c_void));
    }
    out
}

unsafe fn set_prop_value(
    vts: *mut RawVts,
    handle: InstanceHandle,
    prop_idx: u32,
    type_name: &str,
    value_str: &str,
) -> bool {
    let t = BSTR::from(type_name);
    let v = BSTR::from(value_str);
    let mut val_h: InstanceHandle = 0;
    if ((*(*vts).vtbl).create_instance)(vts as *mut c_void, t.as_ptr(), v.as_ptr(), &mut val_h)
        .is_ok()
        && val_h != 0
    {
        return ((*(*vts).vtbl).set_property)(vts as *mut c_void, handle, val_h, prop_idx).is_ok();
    }
    false
}

unsafe fn apply_fill_elem(
    vts_ptr: usize,
    handle: InstanceHandle,
    props: PropIndices,
    desired: DesiredState,
    fill_dirty: &mut bool,
) -> bool {
    if vts_ptr == 0 {
        return false;
    }
    let vts = vts_ptr as *mut RawVts;

    if desired.use_xaml_fill {
        // Restore visibility/opacity and apply custom SolidColorBrush (#AARRGGBB)
        if let Some(op_idx) = props.opacity_idx {
            let _ = ((*(*vts).vtbl).clear_property)(vts as *mut c_void, handle, op_idx);
        }
        if let Some(vis_idx) = props.vis_idx {
            let _ = ((*(*vts).vtbl).clear_property)(vts as *mut c_void, handle, vis_idx);
        }
        if let Some(fill_idx) = props.fill_idx {
            let hex = format!("#{:08X}", desired.fill_argb);
            if set_prop_value(
                vts,
                handle,
                fill_idx,
                "Windows.UI.Xaml.Media.SolidColorBrush",
                &hex,
            ) {
                *fill_dirty = true;
                return true;
            }
        }
        return false;
    }

    if desired.hide_fill {
        // Hide ONLY via Opacity=0 & Visibility=Collapsed — NEVER overwrite Fill so Windows 11's native
        // TaskbarAcrylicBrush stays 100% intact and reappears instantaneously on Normal / Quit!
        let mut ok = false;
        if let Some(op_idx) = props.opacity_idx {
            if set_prop_value(vts, handle, op_idx, "Double", "0")
                || set_prop_value(vts, handle, op_idx, "Windows.Foundation.Double", "0")
            {
                ok = true;
            }
        }
        if let Some(vis_idx) = props.vis_idx {
            if set_prop_value(vts, handle, vis_idx, "Windows.UI.Xaml.Visibility", "Collapsed") {
                ok = true;
            }
        }
        ok
    } else {
        // Restore original Windows 11 taskbar background cleanly
        let mut ok = false;
        if *fill_dirty {
            if let Some(fill_idx) = props.fill_idx {
                if ((*(*vts).vtbl).clear_property)(vts as *mut c_void, handle, fill_idx).is_ok() {
                    ok = true;
                }
            }
            *fill_dirty = false;
        }
        if let Some(op_idx) = props.opacity_idx {
            if ((*(*vts).vtbl).clear_property)(vts as *mut c_void, handle, op_idx).is_ok()
                || set_prop_value(vts, handle, op_idx, "Double", "1")
            {
                ok = true;
            }
        }
        if let Some(vis_idx) = props.vis_idx {
            if ((*(*vts).vtbl).clear_property)(vts as *mut c_void, handle, vis_idx).is_ok()
                || set_prop_value(vts, handle, vis_idx, "Windows.UI.Xaml.Visibility", "Visible")
            {
                ok = true;
            }
        }
        ok
    }
}

unsafe fn apply_stroke_elem(
    vts_ptr: usize,
    handle: InstanceHandle,
    props: PropIndices,
    hide: bool,
    glass_rim: bool,
    fill_dirty: &mut bool,
) -> bool {
    if vts_ptr == 0 {
        return false;
    }
    let vts = vts_ptr as *mut RawVts;

    if hide {
        let mut ok = false;
        if let Some(vis_idx) = props.vis_idx {
            if set_prop_value(vts, handle, vis_idx, "Windows.UI.Xaml.Visibility", "Collapsed") {
                ok = true;
            }
        }
        if let Some(op_idx) = props.opacity_idx {
            if set_prop_value(vts, handle, op_idx, "Double", "0")
                || set_prop_value(vts, handle, op_idx, "Windows.Foundation.Double", "0")
            {
                ok = true;
            }
        }
        ok
    } else if glass_rim {
        // Signature iOS Liquid Glass luminous specular top rim highlight
        if let Some(op_idx) = props.opacity_idx {
            let _ = ((*(*vts).vtbl).clear_property)(vts as *mut c_void, handle, op_idx);
        }
        if let Some(vis_idx) = props.vis_idx {
            let _ = ((*(*vts).vtbl).clear_property)(vts as *mut c_void, handle, vis_idx);
        }
        if let Some(fill_idx) = props.fill_idx {
            if set_prop_value(
                vts,
                handle,
                fill_idx,
                "Windows.UI.Xaml.Media.SolidColorBrush",
                "#66FFFFFF",
            ) {
                *fill_dirty = true;
                return true;
            }
            return false;
        }
        true
    } else {
        let mut ok = false;
        if *fill_dirty {
            if let Some(fill_idx) = props.fill_idx {
                if ((*(*vts).vtbl).clear_property)(vts as *mut c_void, handle, fill_idx).is_ok() {
                    ok = true;
                }
            }
            *fill_dirty = false;
        }
        if let Some(vis_idx) = props.vis_idx {
            if ((*(*vts).vtbl).clear_property)(vts as *mut c_void, handle, vis_idx).is_ok()
                || set_prop_value(vts, handle, vis_idx, "Windows.UI.Xaml.Visibility", "Visible")
            {
                ok = true;
            }
        }
        if let Some(op_idx) = props.opacity_idx {
            if ((*(*vts).vtbl).clear_property)(vts as *mut c_void, handle, op_idx).is_ok()
                || set_prop_value(vts, handle, op_idx, "Double", "1")
            {
                ok = true;
            }
        }
        ok
    }
}

/// Runs strictly ON THE XAML UI THREAD!
unsafe fn apply_all_on_ui_thread() -> [u8; 4] {
    let (desired, fills, strokes) = {
        let Ok(st) = state().lock() else {
            return [0, 0, 0, 0];
        };
        let f: Vec<(InstanceHandle, ElemEntry)> =
            st.bg_fills.iter().map(|(&k, &v)| (k, v)).collect();
        let s: Vec<(InstanceHandle, ElemEntry)> =
            st.bg_strokes.iter().map(|(&k, &v)| (k, v)).collect();
        (st.desired, f, s)
    };

    let mut updated_fills = Vec::new();
    let mut updated_strokes = Vec::new();
    let mut ok_flag = 1u8;

    for (h, mut e) in fills {
        if e.props.fill_idx.is_none() && e.props.vis_idx.is_none() && e.props.opacity_idx.is_none()
        {
            e.props = query_prop_indices(e.vts_ptr, h);
        }
        if !apply_fill_elem(e.vts_ptr, h, e.props, desired, &mut e.fill_dirty) {
            ok_flag = 0;
        }
        updated_fills.push((h, e.props, e.fill_dirty));
    }

    for (h, mut e) in strokes {
        if e.props.fill_idx.is_none() && e.props.vis_idx.is_none() && e.props.opacity_idx.is_none()
        {
            e.props = query_prop_indices(e.vts_ptr, h);
        }
        if !apply_stroke_elem(
            e.vts_ptr,
            h,
            e.props,
            desired.hide_stroke,
            desired.glass_rim,
            &mut e.fill_dirty,
        ) {
            ok_flag = 0;
        }
        updated_strokes.push((h, e.props, e.fill_dirty));
    }

    let (fc, sc) = if let Ok(mut st) = state().lock() {
        for (h, p, dirty) in updated_fills {
            if let Some(e) = st.bg_fills.get_mut(&h) {
                e.props = p;
                e.fill_dirty = dirty;
            }
        }
        for (h, p, dirty) in updated_strokes {
            if let Some(e) = st.bg_strokes.get_mut(&h) {
                e.props = p;
                e.fill_dirty = dirty;
            }
        }
        let rep = [
            1,
            st.bg_fills.len().min(255) as u8,
            st.bg_strokes.len().min(255) as u8,
            ok_flag,
        ];
        st.last_reply = rep;
        (rep[1], rep[2])
    } else {
        (0, 0)
    };

    [1, fc, sc, ok_flag]
}

unsafe extern "system" fn ui_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TAP_APPLY => {
            let _ = apply_all_on_ui_thread();
            let (mag_on, autohide_on) = state()
                .lock()
                .map(|s| (s.desired.dock_magnify, s.desired.dock_autohide))
                .unwrap_or((false, false));
            if let Ok(mut st) = state().lock() {
                st.cached_env = None;
            }
            if mag_on {
                if !autohide_on {
                    if let Ok(mut st) = state().lock() {
                        st.dock_revealed = true;
                        st.leave_since = None;
                    }
                }
                let cur_mode = state().lock().map(|s| s.mag_timer_mode).unwrap_or(0);
                if cur_mode == 0 {
                    set_mag_timer_mode(hwnd, 1);
                }
                tick_dock_magnify(hwnd);
            } else {
                set_mag_timer_mode(hwnd, 0);
                remove_tb_subclass();
                restore_taskbar_position_on_crash();
                reset_all_dock_icons_on_ui_thread();
                if let Ok(mut st) = state().lock() {
                    st.slide_init = false;
                    st.dock_revealed = true;
                    st.leave_since = None;
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_MAG_IDLE || wparam.0 == TIMER_MAG_ANIM {
                tick_dock_magnify(hwnd);
            }
            LRESULT(0)
        }
        WM_TAP_DETACH => {
            set_mag_timer_mode(hwnd, 0);
            remove_tb_subclass();
            restore_taskbar_position_on_crash();
            reset_all_dock_icons_on_ui_thread();
            if let Ok(mut st) = state().lock() {
                st.desired = DesiredState::default();
                st.slide_init = false;
                st.dock_revealed = true;
                st.leave_since = None;
                st.cached_env = None;
            }
            let rep = apply_all_on_ui_thread();
            let old_sites = if let Ok(mut st) = state().lock() {
                st.last_reply = [9, rep[1], rep[2], rep[3]];
                st.parent_map.clear();
                st.bg_fills.clear();
                st.bg_strokes.clear();
                st.dock_icons.clear();
                std::mem::take(&mut st.sites)
            } else {
                Vec::new()
            };
            for s in old_sites {
                let old_vts = s.vts_ptr as *mut RawVts;
                let _ = ((*(*old_vts).vtbl).unadvise_visual_tree_change)(
                    old_vts as *mut c_void,
                    s.cb_ptr as *mut c_void,
                );
                cb_release(s.cb_ptr as *mut VtsCallbackObj);
                ((*(*old_vts).vtbl).release)(old_vts as *mut c_void);
                if s.xd_ptr != 0 {
                    com_release(s.xd_ptr as *mut c_void);
                }
            }
            UI_HWND.store(0, Ordering::SeqCst);
            let _ = DestroyWindow(hwnd);
            let fn_addr = ui_wnd_proc as *const () as usize;
            let mut hmod = windows::Win32::Foundation::HMODULE::default();
            let _ = GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                PCWSTR(fn_addr as *const u16),
                &mut hmod,
            );
            let cls = to_wide(&format!("altwallTapUi_{fn_addr:x}"));
            let _ = UnregisterClassW(PCWSTR(cls.as_ptr()), hmod);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn ensure_ui_marshal_window() {
    if UI_HWND.load(Ordering::SeqCst) != 0 {
        return;
    }
    let fn_addr = ui_wnd_proc as *const () as usize;
    let mut hmod = windows::Win32::Foundation::HMODULE::default();
    let _ = GetModuleHandleExW(
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        PCWSTR(fn_addr as *const u16),
        &mut hmod,
    );
    let cls = to_wide(&format!("altwallTapUi_{fn_addr:x}"));
    let wc = WNDCLASSW {
        lpfnWndProc: Some(ui_wnd_proc),
        hInstance: hmod.into(),
        lpszClassName: PCWSTR(cls.as_ptr()),
        ..Default::default()
    };
    let _ = RegisterClassW(&wc);
    if let Ok(hwnd) = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        PCWSTR(cls.as_ptr()),
        PCWSTR::null(),
        WINDOW_STYLE(0),
        0,
        0,
        0,
        0,
        HWND_MESSAGE,
        None,
        hmod,
        None,
    ) {
        UI_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
    }
}

unsafe extern "system" fn cb_on_visual_tree_change(
    this: *mut VtsCallbackObj,
    relation: ParentChildRelation,
    element: VisualElement,
    mutation_type: i32,
) -> HRESULT {
    // Runs on the XAML UI thread! Ensure our HWND_MESSAGE marshal window exists on this exact thread.
    ensure_ui_marshal_window();

    let vts_ptr = (*this).vts_ptr;
    let xd_ptr = (*this).xd_ptr;
    let typ = bstr_to_string(element.typ);
    let name = bstr_to_string(element.name);

    let mut apply_fill: Option<(usize, InstanceHandle, DesiredState)> = None;
    let mut apply_stroke: Option<(usize, InstanceHandle, bool, bool)> = None;

    if let Ok(mut st) = state().lock() {
        if mutation_type == 0 {
            let tag = if name.is_empty() {
                typ.clone()
            } else {
                format!("{typ}#{name}")
            };
            st.parent_map.insert(element.handle, (relation.parent, tag));

            let is_tb = is_taskbar_descendant(&st.parent_map, element.handle);
            if name == "BackgroundFill" && is_tb {
                st.bg_fills.entry(element.handle).or_insert(ElemEntry {
                    vts_ptr,
                    props: PropIndices::default(),
                    fill_dirty: false,
                });
                if st.desired.hide_fill || st.desired.use_xaml_fill {
                    apply_fill = Some((vts_ptr, element.handle, st.desired));
                }
            } else if (name == "BackgroundStroke" || name == "ScreenEdgeStroke") && is_tb {
                st.bg_strokes.entry(element.handle).or_insert(ElemEntry {
                    vts_ptr,
                    props: PropIndices::default(),
                    fill_dirty: false,
                });
                if st.desired.hide_stroke || st.desired.glass_rim {
                    apply_stroke = Some((
                        vts_ptr,
                        element.handle,
                        st.desired.hide_stroke,
                        st.desired.glass_rim,
                    ));
                }
            } else if is_tb && xd_ptr != 0 {
                // Track Taskbar app icons, Start, Task View, Widgets, and Search button for macOS Dock magnification!
                let is_icon_node = name == "Icon"
                    && (typ.contains("Image")
                        || typ.contains("AnimatedVisualPlayer")
                        || typ.contains("FontIcon")
                        || typ.contains("PathIcon")
                        || typ.contains("BitmapIcon")
                        || typ.contains("Viewbox"));
                let is_search_pill = name == "SearchBoxButtonRootPanel";
                if is_icon_node || is_search_pill {
                    if let Some(anchor_handle) = find_dock_anchor(&st.parent_map, element.handle) {
                        st.dock_icons.entry(element.handle).or_insert(DockIconEntry {
                            xd_ptr,
                            anchor_handle,
                            is_wide: is_search_pill,
                            cur_scale: 1.0,
                            cur_tx: 0.0,
                            cur_ty: 0.0,
                            dirty: false,
                        });
                    }
                }
            }
        } else {
            st.parent_map.remove(&element.handle);
            st.bg_fills.remove(&element.handle);
            st.bg_strokes.remove(&element.handle);
            st.dock_icons.remove(&element.handle);
            st.dock_icons.retain(|_, v| v.anchor_handle != element.handle);
        }
    }

    if let Some((vp, h, desired)) = apply_fill {
        let props = query_prop_indices(vp, h);
        let mut dirty = false;
        let _ = apply_fill_elem(vp, h, props, desired, &mut dirty);
        if let Ok(mut st) = state().lock() {
            if let Some(e) = st.bg_fills.get_mut(&h) {
                e.props = props;
                e.fill_dirty = dirty;
            }
        }
    }
    if let Some((vp, h, hide, rim)) = apply_stroke {
        let props = query_prop_indices(vp, h);
        let mut dirty = false;
        let _ = apply_stroke_elem(vp, h, props, hide, rim, &mut dirty);
        if let Ok(mut st) = state().lock() {
            if let Some(e) = st.bg_strokes.get_mut(&h) {
                e.props = props;
                e.fill_dirty = dirty;
            }
        }
    }

    S_OK
}

fn ensure_pipe_server() {
    SERVER_ALIVE.store(true, Ordering::SeqCst);
    if PIPE_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    thread::spawn(|| unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let pipe_w = to_wide(PIPE_NAME);

        while SERVER_ALIVE.load(Ordering::Relaxed) {
            let hpipe = CreateNamedPipeW(
                PCWSTR(pipe_w.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                64,
                64,
                0,
                None,
            );
            if hpipe == INVALID_HANDLE_VALUE || hpipe == HANDLE::default() {
                thread::sleep(std::time::Duration::from_millis(300));
                continue;
            }

            let connected = ConnectNamedPipe(hpipe, None).is_ok()
                || windows::Win32::Foundation::GetLastError().0 == 535;
            if connected {
                let mut buf = [0u8; 16];
                let mut read = 0u32;
                if ReadFile(hpipe, Some(&mut buf), Some(&mut read), None).is_ok() && read >= 3 {
                    let cmd = buf[0];
                    let hide_fill = buf[1] != 0;
                    let hide_stroke = buf[2] != 0;
                    let r = buf[3];
                    let g = buf[4];
                    let b = buf[5];
                    let a = buf[6];
                    let flags = buf[7];
                    let owner_pid = if read >= 12 {
                        u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]])
                    } else {
                        0
                    };
                    let orig_light_enc = if read >= 13 { buf[12] as u32 } else { 0 };
                    let use_xaml_fill = (flags & 1) != 0;
                    let glass_rim = (flags & 2) != 0;
                    let dock_magnify = (flags & 4) != 0;
                    let dock_autohide = (flags & 8) != 0;
                    let fill_argb = ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);

                    let reply: [u8; 4] = match cmd {
                        1 => {
                            if owner_pid != 0 {
                                OWNER_PID.store(owner_pid, Ordering::SeqCst);
                                if orig_light_enc != 0 {
                                    ORIG_SYS_LIGHT.store(orig_light_enc, Ordering::SeqCst);
                                }
                                ensure_owner_watcher(owner_pid);
                            }
                            if let Ok(mut st) = state().lock() {
                                st.desired = DesiredState {
                                    hide_fill,
                                    hide_stroke,
                                    use_xaml_fill,
                                    fill_argb,
                                    glass_rim,
                                    dock_magnify,
                                    dock_autohide,
                                };
                            }
                            send_ui_timeout(WM_TAP_APPLY);
                            state().lock().map(|s| s.last_reply).unwrap_or([0, 0, 0, 0])
                        }
                        2 => {
                            OWNER_PID.store(0, Ordering::SeqCst);
                            ORIG_SYS_LIGHT.store(0, Ordering::SeqCst);
                            if let Ok(mut st) = state().lock() {
                                st.desired = DesiredState::default();
                            }
                            send_ui_timeout(WM_TAP_APPLY);
                            state().lock().map(|s| s.last_reply).unwrap_or([0, 0, 0, 0])
                        }
                        9 => {
                            OWNER_PID.store(0, Ordering::SeqCst);
                            ORIG_SYS_LIGHT.store(0, Ordering::SeqCst);
                            send_ui_timeout(WM_TAP_DETACH);
                            SERVER_ALIVE.store(false, Ordering::SeqCst);
                            state().lock().map(|s| s.last_reply).unwrap_or([9, 0, 0, 0])
                        }
                        _ => {
                            if let Ok(st) = state().lock() {
                                [
                                    1,
                                    st.bg_fills.len().min(255) as u8,
                                    st.bg_strokes.len().min(255) as u8,
                                    st.sites.len().min(255) as u8,
                                ]
                            } else {
                                [0, 0, 0, 0]
                            }
                        }
                    };

                    let mut written = 0u32;
                    let _ = WriteFile(hpipe, Some(&reply), Some(&mut written), None);
                    let _ = FlushFileBuffers(hpipe);
                }
                let _ = DisconnectNamedPipe(hpipe);
            }
            let _ = CloseHandle(hpipe);
        }

        PIPE_RUNNING.store(false, Ordering::SeqCst);
        if hr.is_ok() {
            CoUninitialize();
        }
    });
}

#[implement(IObjectWithSite)]
struct AltWallTap {
    site: Mutex<Option<IUnknown>>,
}

impl IObjectWithSite_Impl for AltWallTap_Impl {
    fn SetSite(&self, punksite: Option<&IUnknown>) -> windows::core::Result<()> {
        if let Ok(mut guard) = self.site.lock() {
            *guard = punksite.cloned();
        }

        unsafe {
            if let Some(site) = punksite {
                let mut vts_raw: *mut c_void = std::ptr::null_mut();
                let mut xd_raw: *mut c_void = std::ptr::null_mut();
                let _ = site.query(&IID_IXAML_DIAGNOSTICS, &mut xd_raw);
                let qi = site.query(&IID_IVISUAL_TREE_SERVICE, &mut vts_raw);
                if qi.is_ok() && !vts_raw.is_null() {
                    let vts_ptr = vts_raw as usize;
                    let xd_ptr = xd_raw as usize;
                    let cb = create_callback_obj(vts_ptr, xd_ptr);
                    if let Ok(mut st) = state().lock() {
                        st.sites.push(SiteEntry {
                            vts_ptr,
                            xd_ptr,
                            cb_ptr: cb as usize,
                        });
                    }
                    let vts = vts_raw as *mut RawVts;
                    let _ = ((*(*vts).vtbl).advise_visual_tree_change)(
                        vts as *mut c_void,
                        cb as *mut c_void,
                    );
                    ensure_pipe_server();
                } else if !xd_raw.is_null() {
                    com_release(xd_raw);
                }
            }
        }
        Ok(())
    }

    fn GetSite(&self, riid: *const GUID, ppvsite: *mut *mut c_void) -> windows::core::Result<()> {
        if ppvsite.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            *ppvsite = std::ptr::null_mut();
            if let Ok(guard) = self.site.lock() {
                if let Some(ref site) = *guard {
                    return site.query(riid, ppvsite).ok();
                }
            }
        }
        Err(E_NOINTERFACE.into())
    }
}

#[implement(IClassFactory)]
struct TapFactory;

impl IClassFactory_Impl for TapFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Option<&IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> windows::core::Result<()> {
        if ppvobject.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            *ppvobject = std::ptr::null_mut();
        }
        if punkouter.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let tap: IObjectWithSite = AltWallTap {
            site: Mutex::new(None),
        }
        .into();
        unsafe { tap.query(riid, ppvobject).ok() }
    }

    fn LockServer(&self, _flock: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() || rclsid.is_null() || riid.is_null() {
        return E_POINTER;
    }
    *ppv = std::ptr::null_mut();
    if *rclsid != CLSID_ALTWALL_TAP {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = TapFactory.into();
    factory.query(riid, ppv)
}

#[no_mangle]
pub unsafe extern "system" fn DllCanUnloadNow() -> HRESULT {
    let detached = !SERVER_ALIVE.load(Ordering::SeqCst)
        && !PIPE_RUNNING.load(Ordering::SeqCst)
        && UI_HWND.load(Ordering::SeqCst) == 0
        && state().lock().map(|s| s.sites.is_empty()).unwrap_or(false);
    if detached {
        S_OK
    } else {
        S_FALSE
    }
}
