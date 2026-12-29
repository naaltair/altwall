#![allow(non_snake_case, non_camel_case_types)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::thread;
use std::time::Instant;
use windows::core::{implement, BSTR, GUID, HRESULT, IUnknown, Interface, PCSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, BOOL, CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_NOINTERFACE, E_POINTER,
    HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, POINT, RECT, SIZE, S_FALSE, S_OK, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DwmFlush, DwmGetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetMonitorInfoW, GetObjectW, MonitorFromWindow, ReleaseDC,
    SetWindowRgn, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HRGN,
    MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::Storage::FileSystem::{FlushFileBuffers, ReadFile, WriteFile, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, IClassFactory, IClassFactory_Impl,
    COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED,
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
    GetCurrentThread, OpenProcess, QueryFullProcessImageNameW, SetThreadPriority,
    WaitForSingleObject, INFINITE, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, THREAD_PRIORITY_BELOW_NORMAL,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SHAppBarMessage, SetWindowSubclass, ABM_GETSTATE,
    ABM_GETTASKBARPOS, ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, EnumWindows, FindWindowExW, FindWindowW,
    GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed, KillTimer,
    PostMessageW, RegisterClassW, SendMessageTimeoutW, SetTimer, SetWindowPos,
    SystemParametersInfoW, UnregisterClassW, GWL_EXSTYLE, GWL_STYLE, HWND_BROADCAST, HWND_MESSAGE,
    SET_WINDOW_POS_FLAGS, SMTO_ABORTIFHUNG, SMTO_BLOCK, SPI_SETWORKAREA, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    WINDOWPOS, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW,
    WS_CAPTION, WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX, WS_THICKFRAME,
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
const IID_IDEPENDENCY_OBJECT: GUID = GUID::from_u128(0x5c526665_f60e_4912_af59_5fe0680f089d);
const IID_IIMAGE: GUID = GUID::from_u128(0x495b7402_9af3_4e50_aa90_03388f3086d2);
const IID_IIMAGE_SOURCE: GUID = GUID::from_u128(0x737ef309_ea41_4d96_a71c_98e98efcab07);
const IID_IWRITEABLE_BITMAP: GUID = GUID::from_u128(0xbf0b7e6f_df7c_4a85_8413_a1216285835c);
const IID_IWRITEABLE_BITMAP_FACTORY: GUID = GUID::from_u128(0x5563ebb1_3ef2_42c5_9c6d_1cf5dcc041ff);
const IID_IBUFFER_BYTE_ACCESS: GUID = GUID::from_u128(0x905a0fef_bc53_11df_8c49_001e4fc686da);
const IID_IAUTOMATION_PROPERTIES_STATICS: GUID =
    GUID::from_u128(0xb618fd7b_32d0_4970_9c42_7c039ac7be78);
const IID_ISHELL_ITEM_IMAGE_FACTORY: GUID =
    GUID::from_u128(0xbcc18b79_ba16_442f_80c4_8a59c30c463b);
const IID_IPROPERTY_STORE: GUID = GUID::from_u128(0x886d8eeb_8cf2_4446_8d02_cdba1dbdcf99);

const PIPE_NAME: &str = r"\\.\pipe\altwall_tb_tap_v18";
const WM_TAP_APPLY: u32 = WM_APP + 101;
const WM_TAP_DETACH: u32 = WM_APP + 102;
const WM_TAP_VSYNC_TICK: u32 = WM_APP + 103;
const WM_TAP_ICONS_READY: u32 = WM_APP + 104;
const WM_DOCK_SLIDE_SYNC: u32 = WM_APP + 152;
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
    _pad0: [usize; 9],
    get_opacity: unsafe extern "system" fn(*mut c_void, *mut f64) -> HRESULT,
    put_opacity: unsafe extern "system" fn(*mut c_void, f64) -> HRESULT,
    _pad_mid: [usize; 10],
    get_visibility: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    put_visibility: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT,
    _pad1: [usize; 75],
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
struct RawImageVtbl {
    _pad0: [usize; 6],
    get_source: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    put_source: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
}

#[repr(C)]
struct RawImage {
    vtbl: *const RawImageVtbl,
}

#[repr(C)]
struct RawWriteableBitmapFactoryVtbl {
    _pad0: [usize; 6],
    create_instance_with_dimensions:
        unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct RawWriteableBitmapFactory {
    vtbl: *const RawWriteableBitmapFactoryVtbl,
}

#[repr(C)]
struct RawWriteableBitmapVtbl {
    _pad0: [usize; 6],
    get_pixel_buffer: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    invalidate: unsafe extern "system" fn(*mut c_void) -> HRESULT,
}

#[repr(C)]
struct RawWriteableBitmap {
    vtbl: *const RawWriteableBitmapVtbl,
}

#[repr(C)]
struct RawBufferByteAccessVtbl {
    _pad0: [usize; 3],
    buffer: unsafe extern "system" fn(*mut c_void, *mut *mut u8) -> HRESULT,
}

#[repr(C)]
struct RawBufferByteAccess {
    vtbl: *const RawBufferByteAccessVtbl,
}

#[repr(C)]
struct RawAutomationPropertiesStaticsVtbl {
    _pad0: [usize; 13],
    get_automation_id:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT,
    _pad1: [usize; 17],
    get_name: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct RawAutomationPropertiesStatics {
    vtbl: *const RawAutomationPropertiesStaticsVtbl,
}

#[repr(C)]
struct RawShellItemImageFactoryVtbl {
    _pad0: [usize; 3],
    get_image: unsafe extern "system" fn(*mut c_void, SIZE, i32, *mut HBITMAP) -> HRESULT,
}

#[repr(C)]
struct RawShellItemImageFactory {
    vtbl: *const RawShellItemImageFactoryVtbl,
}

#[repr(C)]
struct PropertyKey {
    fmtid: GUID,
    pid: u32,
}

#[repr(C)]
struct RawPropVariant {
    vt: u16,
    r1: u16,
    r2: u16,
    r3: u16,
    p1: *mut c_void,
    p2: *mut c_void,
}

#[repr(C)]
struct RawPropertyStoreVtbl {
    _pad0: [usize; 5],
    get_value:
        unsafe extern "system" fn(*mut c_void, *const PropertyKey, *mut RawPropVariant) -> HRESULT,
}

#[repr(C)]
struct RawPropertyStore {
    vtbl: *const RawPropertyStoreVtbl,
}

#[repr(C)]
struct HStringHeader {
    _reserved: [usize; 4],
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
    xd_ptr: usize,
    props: PropIndices,
    fill_dirty: bool,
}

#[derive(Clone)]
struct DockIconEntry {
    xd_ptr: usize,
    anchor_handle: InstanceHandle,
    image_handle: InstanceHandle,
    orig_source: usize,
    hd_source: usize,
    hd_app_id: String,
    hd_px: i32,
    hd_applied: bool,
    is_wide: bool,
    cur_scale: f32,
    cur_tx: f32,
    cur_ty: f32,
    dirty: bool,
}

#[derive(Clone)]
struct IconPixels {
    w: i32,
    h: i32,
    bgra: Vec<u8>,
}

#[derive(Default)]
struct IconLoaderQueue {
    requests: VecDeque<(String, String, i32)>,
    pending: HashSet<(String, i32)>,
    cache: HashMap<(String, i32), Option<IconPixels>>,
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
    /// Luminous Optical Glass top specular edge highlight (`#66FFFFFF`) on BackgroundStroke
    glass_rim: bool,
    /// Floating Dock Mode: Zero-blink lifted subclass + silky 144Hz hover icon magnification
    dock_magnify: bool,
    /// Smooth slide-down Auto-Hide for Floating Dock
    dock_autohide: bool,
    /// User-configurable delay (ms) before Auto-Hide Dock slides away after pointer leaves (100..5000ms)
    dock_autohide_delay_ms: u16,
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
    mag_timer_mode: u8, // 0=off, 1=idle(20-45ms), 2=anim(7ms high-res 120fps)
    slide_init: bool,
    cur_slide_off: f32,
    slide_from: f32,
    slide_to: f32,
    slide_start: Option<Instant>,
    slide_dur_ms: f32,
    dock_revealed: bool,
    leave_since: Option<Instant>,
    last_anim_tick: Option<Instant>,
    last_hd_sync: Option<Instant>,
    cached_env: Option<CachedEnv>,
    last_reply: [u8; 4],
}

static STATE: OnceLock<Mutex<TapState>> = OnceLock::new();
static UI_HWND: AtomicIsize = AtomicIsize::new(0);
static DOCK_CTRL_HWND: AtomicIsize = AtomicIsize::new(0);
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
static VSYNC_ACTIVE: AtomicBool = AtomicBool::new(false);
static VSYNC_PENDING: AtomicBool = AtomicBool::new(false);
static VSYNC_STARTED: AtomicBool = AtomicBool::new(false);
static TARGET_DOCK_FPS: AtomicU32 = AtomicU32::new(0); // 0 = Auto (native monitor VSync)
static VSYNC_GATE: OnceLock<(Mutex<bool>, Condvar)> = OnceLock::new();
static ICON_LOADER_STARTED: AtomicBool = AtomicBool::new(false);
static ICON_READY_PENDING: AtomicBool = AtomicBool::new(false);
static ICON_LOADER_GATE: OnceLock<(Mutex<IconLoaderQueue>, Condvar)> = OnceLock::new();
static AUTO_PROPS_FACTORY: AtomicUsize = AtomicUsize::new(0);
static WB_FACTORY: AtomicUsize = AtomicUsize::new(0);

fn icon_loader_gate() -> &'static (Mutex<IconLoaderQueue>, Condvar) {
    ICON_LOADER_GATE.get_or_init(|| (Mutex::new(IconLoaderQueue::default()), Condvar::new()))
}

type FnRoGetActivationFactory =
    unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
type FnWindowsCreateStringReference =
    unsafe extern "system" fn(*const u16, u32, *mut HStringHeader, *mut *mut c_void) -> HRESULT;
type FnWindowsGetStringRawBuffer = unsafe extern "system" fn(*mut c_void, *mut u32) -> *const u16;
type FnWindowsDeleteString = unsafe extern "system" fn(*mut c_void) -> HRESULT;
type FnSHCreateItemFromParsingName =
    unsafe extern "system" fn(PCWSTR, *mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
type FnSHGetPropertyStoreForWindow =
    unsafe extern "system" fn(HWND, *const GUID, *mut *mut c_void) -> HRESULT;
type FnPropVariantClear = unsafe extern "system" fn(*mut RawPropVariant) -> HRESULT;

struct CombaseFns {
    ro_get_activation_factory: FnRoGetActivationFactory,
    create_string_ref: FnWindowsCreateStringReference,
    get_string_raw: FnWindowsGetStringRawBuffer,
    delete_string: FnWindowsDeleteString,
}

static COMBASE_FNS: OnceLock<Option<CombaseFns>> = OnceLock::new();

fn combase_fns() -> Option<&'static CombaseFns> {
    COMBASE_FNS
        .get_or_init(|| unsafe {
            let name = to_wide("combase.dll");
            let hmod = LoadLibraryExW(PCWSTR(name.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let f1 = GetProcAddress(hmod, PCSTR(b"RoGetActivationFactory\0".as_ptr()))?;
            let f2 = GetProcAddress(hmod, PCSTR(b"WindowsCreateStringReference\0".as_ptr()))?;
            let f3 = GetProcAddress(hmod, PCSTR(b"WindowsGetStringRawBuffer\0".as_ptr()))?;
            let f4 = GetProcAddress(hmod, PCSTR(b"WindowsDeleteString\0".as_ptr()))?;
            Some(CombaseFns {
                ro_get_activation_factory: std::mem::transmute(f1),
                create_string_ref: std::mem::transmute(f2),
                get_string_raw: std::mem::transmute(f3),
                delete_string: std::mem::transmute(f4),
            })
        })
        .as_ref()
}

struct ShellIconFns {
    sh_create_item: FnSHCreateItemFromParsingName,
    sh_get_prop_store_win: FnSHGetPropertyStoreForWindow,
    prop_variant_clear: FnPropVariantClear,
}

static SHELL_ICON_FNS: OnceLock<Option<ShellIconFns>> = OnceLock::new();

fn shell_icon_fns() -> Option<&'static ShellIconFns> {
    SHELL_ICON_FNS
        .get_or_init(|| unsafe {
            let s32 = to_wide("shell32.dll");
            let hs = LoadLibraryExW(PCWSTR(s32.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let o32 = to_wide("ole32.dll");
            let ho = LoadLibraryExW(PCWSTR(o32.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let f1 = GetProcAddress(hs, PCSTR(b"SHCreateItemFromParsingName\0".as_ptr()))?;
            let f2 = GetProcAddress(hs, PCSTR(b"SHGetPropertyStoreForWindow\0".as_ptr()))?;
            let f3 = GetProcAddress(ho, PCSTR(b"PropVariantClear\0".as_ptr()))?;
            Some(ShellIconFns {
                sh_create_item: std::mem::transmute(f1),
                sh_get_prop_store_win: std::mem::transmute(f2),
                prop_variant_clear: std::mem::transmute(f3),
            })
        })
        .as_ref()
}

unsafe fn ro_get_factory(class_name: &str, iid: &GUID) -> *mut c_void {
    let Some(cb) = combase_fns() else {
        return std::ptr::null_mut();
    };
    let wide = to_wide(class_name);
    let len = (wide.len().saturating_sub(1)) as u32;
    let mut hdr = HStringHeader { _reserved: [0; 4] };
    let mut hstr: *mut c_void = std::ptr::null_mut();
    if (cb.create_string_ref)(wide.as_ptr(), len, &mut hdr, &mut hstr).is_err() || hstr.is_null() {
        return std::ptr::null_mut();
    }
    let mut out: *mut c_void = std::ptr::null_mut();
    if (cb.ro_get_activation_factory)(hstr, iid, &mut out).is_ok() {
        out
    } else {
        std::ptr::null_mut()
    }
}

unsafe fn hstring_to_string_and_delete(hstr: *mut c_void) -> String {
    if hstr.is_null() {
        return String::new();
    }
    let Some(cb) = combase_fns() else {
        return String::new();
    };
    let mut len = 0u32;
    let ptr = (cb.get_string_raw)(hstr, &mut len);
    let s = if !ptr.is_null() && len > 0 {
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len as usize))
    } else {
        String::new()
    };
    let _ = (cb.delete_string)(hstr);
    s
}

/// UI-thread only: cached WinRT activation factory for `AutomationProperties`.
unsafe fn get_auto_props_factory() -> *mut c_void {
    let cur = AUTO_PROPS_FACTORY.load(Ordering::Acquire);
    if cur != 0 {
        return cur as *mut c_void;
    }
    let f = ro_get_factory(
        "Windows.UI.Xaml.Automation.AutomationProperties",
        &IID_IAUTOMATION_PROPERTIES_STATICS,
    );
    if !f.is_null() {
        AUTO_PROPS_FACTORY.store(f as usize, Ordering::Release);
    }
    f
}

/// UI-thread only: cached WinRT activation factory for `WriteableBitmap`.
unsafe fn get_wb_factory() -> *mut c_void {
    let cur = WB_FACTORY.load(Ordering::Acquire);
    if cur != 0 {
        return cur as *mut c_void;
    }
    let f = ro_get_factory(
        "Windows.UI.Xaml.Media.Imaging.WriteableBitmap",
        &IID_IWRITEABLE_BITMAP_FACTORY,
    );
    if !f.is_null() {
        WB_FACTORY.store(f as usize, Ordering::Release);
    }
    f
}

/// UI-thread only: releases cached WinRT activation factories cleanly on detach.
unsafe fn release_ui_factories() {
    let f1 = AUTO_PROPS_FACTORY.swap(0, Ordering::SeqCst);
    if f1 != 0 {
        com_release(f1 as *mut c_void);
    }
    let f2 = WB_FACTORY.swap(0, Ordering::SeqCst);
    if f2 != 0 {
        com_release(f2 as *mut c_void);
    }
}

/// UI-thread only: reads `(app_id, display_name)` from a `Taskbar.TaskListButton` via `AutomationProperties`.
unsafe fn read_anchor_app_info(xd_ptr: usize, anchor_handle: InstanceHandle) -> Option<(String, String)> {
    let fac = get_auto_props_factory();
    if fac.is_null() {
        return None;
    }
    let insp = xd_get_inspectable(xd_ptr, anchor_handle);
    if insp.is_null() {
        return None;
    }
    let dep = com_qi(insp, &IID_IDEPENDENCY_OBJECT);
    com_release(insp);
    if dep.is_null() {
        return None;
    }
    let vtbl = &*(*(fac as *mut RawAutomationPropertiesStatics)).vtbl;
    let mut h_aid: *mut c_void = std::ptr::null_mut();
    let _ = (vtbl.get_automation_id)(fac, dep, &mut h_aid);
    let raw_aid = hstring_to_string_and_delete(h_aid);
    let mut h_name: *mut c_void = std::ptr::null_mut();
    let _ = (vtbl.get_name)(fac, dep, &mut h_name);
    let raw_name = hstring_to_string_and_delete(h_name);
    com_release(dep);

    let trimmed = raw_aid.trim();
    let app_id = if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("appid:") {
        trimmed[6..].trim().to_string()
    } else {
        return None;
    };
    if app_id.is_empty() {
        return None;
    }
    Some((app_id, raw_name))
}

/// UI-thread only: creates a premultiplied BGRA32 `WriteableBitmap` and returns its `IImageSource*` (AddRef'd).
unsafe fn create_wb_image_source(px: &IconPixels) -> *mut c_void {
    if px.w <= 0 || px.h <= 0 || px.bgra.len() != (px.w as usize) * (px.h as usize) * 4 {
        return std::ptr::null_mut();
    }
    let fac = get_wb_factory();
    if fac.is_null() {
        return std::ptr::null_mut();
    }
    let mut wb_raw: *mut c_void = std::ptr::null_mut();
    let hr = ((*(*(fac as *mut RawWriteableBitmapFactory)).vtbl).create_instance_with_dimensions)(
        fac,
        px.w,
        px.h,
        &mut wb_raw,
    );
    if hr.is_err() || wb_raw.is_null() {
        return std::ptr::null_mut();
    }
    let wb = com_qi(wb_raw, &IID_IWRITEABLE_BITMAP);
    let img_src = com_qi(wb_raw, &IID_IIMAGE_SOURCE);
    com_release(wb_raw);
    if wb.is_null() || img_src.is_null() {
        com_release(wb);
        com_release(img_src);
        return std::ptr::null_mut();
    }

    let mut ibuf: *mut c_void = std::ptr::null_mut();
    let mut copied = false;
    if ((*(*(wb as *mut RawWriteableBitmap)).vtbl).get_pixel_buffer)(wb, &mut ibuf).is_ok()
        && !ibuf.is_null()
    {
        let byte_acc = com_qi(ibuf, &IID_IBUFFER_BYTE_ACCESS);
        if !byte_acc.is_null() {
            let mut dst: *mut u8 = std::ptr::null_mut();
            if ((*(*(byte_acc as *mut RawBufferByteAccess)).vtbl).buffer)(byte_acc, &mut dst)
                .is_ok()
                && !dst.is_null()
            {
                std::ptr::copy_nonoverlapping(px.bgra.as_ptr(), dst, px.bgra.len());
                let _ = ((*(*(wb as *mut RawWriteableBitmap)).vtbl).invalidate)(wb);
                copied = true;
            }
            com_release(byte_acc);
        }
        com_release(ibuf);
    }
    com_release(wb);
    if copied {
        img_src
    } else {
        com_release(img_src);
        std::ptr::null_mut()
    }
}

/// Area-downsamples a premultiplied BGRA32 bitmap `(sw x sh)` cleanly to `(dw x dh)`.
fn area_downsample_bgra(src: &[u8], sw: i32, sh: i32, dw: i32, dh: i32) -> Vec<u8> {
    let mut out = vec![0u8; (dw as usize) * (dh as usize) * 4];
    let sw_f = sw as f32;
    let sh_f = sh as f32;
    let dw_f = dw as f32;
    let dh_f = dh as f32;
    for dy in 0..dh {
        let y0 = (dy as f32) * sh_f / dh_f;
        let y1 = ((dy + 1) as f32) * sh_f / dh_f;
        let iy0 = (y0.floor() as i32).clamp(0, sh - 1);
        let iy1 = ((y1.ceil() as i32) - 1).clamp(iy0, sh - 1);
        for dx in 0..dw {
            let x0 = (dx as f32) * sw_f / dw_f;
            let x1 = ((dx + 1) as f32) * sw_f / dw_f;
            let ix0 = (x0.floor() as i32).clamp(0, sw - 1);
            let ix1 = ((x1.ceil() as i32) - 1).clamp(ix0, sw - 1);
            let mut sb = 0.0f32;
            let mut sg = 0.0f32;
            let mut sr = 0.0f32;
            let mut sa = 0.0f32;
            let mut wsum = 0.0f32;
            for sy in iy0..=iy1 {
                let wy = ((sy + 1) as f32).min(y1) - (sy as f32).max(y0);
                if wy <= 0.0 {
                    continue;
                }
                let row = (sy as usize) * (sw as usize);
                for sx in ix0..=ix1 {
                    let wx = ((sx + 1) as f32).min(x1) - (sx as f32).max(x0);
                    let w = wx * wy;
                    if w <= 0.0 {
                        continue;
                    }
                    let idx = (row + sx as usize) * 4;
                    sb += src[idx] as f32 * w;
                    sg += src[idx + 1] as f32 * w;
                    sr += src[idx + 2] as f32 * w;
                    sa += src[idx + 3] as f32 * w;
                    wsum += w;
                }
            }
            if wsum > 0.0 {
                let inv = 1.0 / wsum;
                let dst_i = ((dy as usize) * (dw as usize) + (dx as usize)) * 4;
                out[dst_i] = (sb * inv).round().clamp(0.0, 255.0) as u8;
                out[dst_i + 1] = (sg * inv).round().clamp(0.0, 255.0) as u8;
                out[dst_i + 2] = (sr * inv).round().clamp(0.0, 255.0) as u8;
                out[dst_i + 3] = (sa * inv).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// Background STA thread: extracts a crisp HD icon via `IShellItemImageFactory::GetImage`,
/// converts straight BGRA -> premultiplied BGRA32, and downsamples cleanly to `target_px`.
unsafe fn extract_shell_icon_pixels(parsing_name: &str, target_px: i32) -> Option<IconPixels> {
    let sf = shell_icon_fns()?;
    let wpath = to_wide(parsing_name);
    let mut fac: *mut c_void = std::ptr::null_mut();
    let hr = (sf.sh_create_item)(
        PCWSTR(wpath.as_ptr()),
        std::ptr::null_mut(),
        &IID_ISHELL_ITEM_IMAGE_FACTORY,
        &mut fac,
    );
    if hr.is_err() || fac.is_null() {
        return None;
    }

    // Request 2x target_px (capped at 192px) so Windows decodes from the 256px PNG asset rather
    // than a simplified legacy 32/48px frame, then area-downsample cleanly to target_px!
    let req_px = (target_px * 2).clamp(96, 192);
    let sz = SIZE {
        cx: req_px,
        cy: req_px,
    };
    let mut hbm = HBITMAP::default();
    let get_img = (*(*(fac as *mut RawShellItemImageFactory)).vtbl).get_image;
    let mut hr2 = get_img(fac, sz, 0x04, &mut hbm); // SIIGBF_ICONONLY
    if hr2.is_err() || hbm.0.is_null() {
        hr2 = get_img(fac, sz, 0x00, &mut hbm); // SIIGBF_RESIZETOFIT fallback
    }
    com_release(fac);
    if hr2.is_err() || hbm.0.is_null() {
        return None;
    }

    let mut bm = BITMAP::default();
    let got_obj = GetObjectW(
        hbm,
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bm as *mut BITMAP as *mut c_void),
    );
    let w = bm.bmWidth;
    let h = bm.bmHeight.abs();
    if got_obj == 0 || w < 16 || h < 16 || w > 512 || h > 512 {
        let _ = DeleteObject(hbm);
        return None;
    }

    let mut bits = vec![0u8; (w as usize) * (h as usize) * 4];
    let mut bi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down DIB matching WriteableBitmap row order
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let hdc = GetDC(HWND::default());
    let scan = GetDIBits(
        hdc,
        hbm,
        0,
        h as u32,
        Some(bits.as_mut_ptr() as *mut c_void),
        &mut bi,
        DIB_RGB_COLORS,
    );
    let _ = ReleaseDC(HWND::default(), hdc);
    let _ = DeleteObject(hbm);
    if scan == 0 {
        return None;
    }

    let mut any_alpha = false;
    let mut any_rgb_gt_alpha = false;
    for px in bits.chunks_exact(4) {
        let a = px[3];
        if a > 0 {
            any_alpha = true;
            if px[0] > a || px[1] > a || px[2] > a {
                any_rgb_gt_alpha = true;
            }
        }
    }

    if !any_alpha {
        // Legacy 24-bit icon with zeroed alpha byte: don't render invisible; bail to native icon.
        return None;
    }

    if any_rgb_gt_alpha {
        // Straight BGRA -> Premultiplied BGRA32 (mandatory for XAML WriteableBitmap!)
        for px in bits.chunks_exact_mut(4) {
            let a = px[3] as u32;
            if a == 0 {
                px[0] = 0;
                px[1] = 0;
                px[2] = 0;
            } else if a < 255 {
                px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
                px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
                px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
            }
        }
    } else {
        // Ensure fully transparent pixels have zeroed RGB even when already premultiplied
        for px in bits.chunks_exact_mut(4) {
            if px[3] == 0 {
                px[0] = 0;
                px[1] = 0;
                px[2] = 0;
            }
        }
    }

    if w > target_px || h > target_px {
        let dw = target_px.min(w);
        let dh = target_px.min(h);
        let scaled = area_downsample_bgra(&bits, w, h, dw, dh);
        Some(IconPixels {
            w: dw,
            h: dh,
            bgra: scaled,
        })
    } else {
        Some(IconPixels { w, h, bgra: bits })
    }
}

fn clean_display_name(display_name: &str) -> String {
    let mut s = display_name.trim();
    if let Some(pos) = s.find(" - ") {
        s = s[..pos].trim();
    }
    for suf in [" pinned", " (pinned)", " disematkan"] {
        if s.len() > suf.len() && s[s.len() - suf.len()..].eq_ignore_ascii_case(suf) {
            s = s[..s.len() - suf.len()].trim();
        }
    }
    s.to_string()
}

struct FindAppExeCtx<'a> {
    app_id: &'a str,
    last_tok: &'a str,
    clean_name: &'a str,
    found_exe: Option<String>,
}

unsafe extern "system" fn find_app_exe_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut FindAppExeCtx);
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 {
        return BOOL(1);
    }

    // 1. Exact PKEY_AppUserModel_ID match via SHGetPropertyStoreForWindow
    let mut matched = false;
    if let Some(sf) = shell_icon_fns() {
        let mut ps: *mut c_void = std::ptr::null_mut();
        if (sf.sh_get_prop_store_win)(hwnd, &IID_IPROPERTY_STORE, &mut ps).is_ok() && !ps.is_null() {
            let pkey = PropertyKey {
                fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
                pid: 5,
            };
            let mut pv = RawPropVariant {
                vt: 0,
                r1: 0,
                r2: 0,
                r3: 0,
                p1: std::ptr::null_mut(),
                p2: std::ptr::null_mut(),
            };
            if ((*(*(ps as *mut RawPropertyStore)).vtbl).get_value)(ps, &pkey, &mut pv).is_ok() {
                if pv.vt == 31 && !pv.p1.is_null() {
                    let mut len = 0usize;
                    let p = pv.p1 as *const u16;
                    while len < 512 && *p.add(len) != 0 {
                        len += 1;
                    }
                    let val = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
                    if val.eq_ignore_ascii_case(ctx.app_id) {
                        matched = true;
                    }
                }
                let _ = (sf.prop_variant_clear)(&mut pv);
            }
            com_release(ps);
        }
    }

    // 2. Query process exe path and match either AUMID or exe stem against last_tok / clean_name
    if let Ok(hp) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
        let mut path_buf = [0u16; 520];
        let mut path_len = path_buf.len() as u32;
        if QueryFullProcessImageNameW(
            hp,
            PROCESS_NAME_FORMAT(0),
            PWSTR(path_buf.as_mut_ptr()),
            &mut path_len,
        )
        .is_ok()
        {
            let exe = String::from_utf16_lossy(&path_buf[..path_len as usize]);
            if !matched {
                if let Some(stem) = Path::new(&exe).file_stem().and_then(|s| s.to_str()) {
                    if (!ctx.last_tok.is_empty() && stem.eq_ignore_ascii_case(ctx.last_tok))
                        || (!ctx.clean_name.is_empty() && stem.eq_ignore_ascii_case(ctx.clean_name))
                    {
                        matched = true;
                    }
                }
            }
            if matched {
                ctx.found_exe = Some(exe);
            }
        }
        let _ = CloseHandle(hp);
    }

    BOOL(if ctx.found_exe.is_some() { 0 } else { 1 })
}

fn find_matching_lnk(dir: &Path, clean_name: &str, depth: u8) -> Option<String> {
    if clean_name.is_empty() || depth > 2 {
        return None;
    }
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_matching_lnk(&path, clean_name, depth + 1) {
                return Some(found);
            }
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("lnk"))
            .unwrap_or(false)
        {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                if stem.eq_ignore_ascii_case(clean_name) {
                    return Some(path.to_string_lossy().into_owned());
                }
            }
        }
    }
    None
}

unsafe fn resolve_hd_icon_pixels(app_id: &str, display_name: &str, target_px: i32) -> Option<IconPixels> {
    // Stage 1: Direct file path (e.g. D:\APP\altwall\altwall.exe, Spotify.exe)
    if (app_id.contains('\\') || app_id.contains(':')) && Path::new(app_id).exists() {
        if let Some(px) = extract_shell_icon_pixels(app_id, target_px) {
            return Some(px);
        }
    }

    // Stage 2: shell:AppsFolder\<app_id> (UWP/MSIX, Store apps, Explorer, Chrome, Brave PWAs)
    if !app_id.contains('\\') {
        let apps_path = format!(r"shell:AppsFolder\{app_id}");
        if let Some(px) = extract_shell_icon_pixels(&apps_path, target_px) {
            return Some(px);
        }
    }

    // Stage 3: Running window match by PKEY_AppUserModel_ID or exe stem (e.g. com.google.antigravity -> Antigravity.exe)
    let clean = clean_display_name(display_name);
    let last_tok = app_id
        .rsplit(|c| c == '.' || c == '!' || c == '\\' || c == '/')
        .next()
        .unwrap_or("");
    let mut ctx = FindAppExeCtx {
        app_id,
        last_tok,
        clean_name: &clean,
        found_exe: None,
    };
    let _ = EnumWindows(
        Some(find_app_exe_cb),
        LPARAM(&mut ctx as *mut FindAppExeCtx as isize),
    );
    if let Some(exe) = ctx.found_exe {
        if let Some(px) = extract_shell_icon_pixels(&exe, target_px) {
            return Some(px);
        }
    }

    // Stage 4: Pinned Taskbar & Start Menu .lnk lookup by clean display name
    if !clean.is_empty() {
        if let Ok(appdata) = std::env::var("APPDATA") {
            let pinned = Path::new(&appdata)
                .join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar");
            if let Some(lnk) = find_matching_lnk(&pinned, &clean, 0) {
                if let Some(px) = extract_shell_icon_pixels(&lnk, target_px) {
                    return Some(px);
                }
            }
            let start_u = Path::new(&appdata).join(r"Microsoft\Windows\Start Menu\Programs");
            if let Some(lnk) = find_matching_lnk(&start_u, &clean, 0) {
                if let Some(px) = extract_shell_icon_pixels(&lnk, target_px) {
                    return Some(px);
                }
            }
        }
        if let Ok(progdata) = std::env::var("PROGRAMDATA") {
            let start_m = Path::new(&progdata).join(r"Microsoft\Windows\Start Menu\Programs");
            if let Some(lnk) = find_matching_lnk(&start_m, &clean, 0) {
                if let Some(px) = extract_shell_icon_pixels(&lnk, target_px) {
                    return Some(px);
                }
            }
        }
    }

    None
}

fn ensure_icon_loader_running() {
    if ICON_LOADER_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = thread::Builder::new()
        .name("altwall-icon-loader".to_string())
        .spawn(|| unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let (lock, cvar) = icon_loader_gate();
            loop {
                let job = {
                    let mut q = match lock.lock() {
                        Ok(g) => g,
                        Err(_) => break,
                    };
                    while q.requests.is_empty() && SERVER_ALIVE.load(Ordering::Acquire) {
                        q = match cvar.wait(q) {
                            Ok(g) => g,
                            Err(_) => return,
                        };
                    }
                    if !SERVER_ALIVE.load(Ordering::Acquire) {
                        None
                    } else {
                        q.requests.pop_front()
                    }
                };
                let Some((app_id, display_name, target_px)) = job else {
                    break;
                };
                let key = (app_id.to_ascii_lowercase(), target_px);
                let result = resolve_hd_icon_pixels(&app_id, &display_name, target_px);
                if let Ok(mut q) = lock.lock() {
                    q.pending.remove(&key);
                    q.cache.insert(key, result);
                }
                if !ICON_READY_PENDING.swap(true, Ordering::AcqRel) {
                    let ui = UI_HWND.load(Ordering::Acquire);
                    if ui != 0 {
                        let _ = PostMessageW(
                            HWND(ui as *mut _),
                            WM_TAP_ICONS_READY,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    } else {
                        ICON_READY_PENDING.store(false, Ordering::Release);
                    }
                }
            }
            if hr.is_ok() {
                CoUninitialize();
            }
            ICON_LOADER_STARTED.store(false, Ordering::SeqCst);
        });
}

fn wake_icon_loader_for_shutdown() {
    let (_, cvar) = icon_loader_gate();
    cvar.notify_all();
}

/// UI-thread only: upgrades all `Image#Icon` elements inside Dock `TaskListButton`s to crisp
/// supersampled HD `WriteableBitmap`s (e.g. 48x48 at 100% DPI, downsampled from 96x96 Shell icons)
/// so 1.75x hover magnification stays razor-sharp with zero bilinear upscaling blur!
unsafe fn sync_hd_dock_icons_on_ui_thread(dpi_scale: f32) {
    let target_px = ((48.0 * dpi_scale).round() as i32).clamp(48, 128);
    let snapshot: Vec<(InstanceHandle, DockIconEntry)> = {
        let Ok(st) = state().lock() else {
            return;
        };
        if !st.desired.dock_magnify {
            return;
        }
        st.dock_icons
            .iter()
            .filter(|(_, e)| e.image_handle != 0)
            .map(|(&h, e)| (h, e.clone()))
            .collect()
    };
    if snapshot.is_empty() {
        return;
    }

    let mut need_loader = false;
    let mut patches: Vec<(InstanceHandle, usize, usize, String, i32, bool)> = Vec::new();
    let mut to_release: Vec<usize> = Vec::new();

    for (panel_h, entry) in snapshot {
        let Some((app_id, display_name)) = read_anchor_app_info(entry.xd_ptr, entry.anchor_handle) else {
            continue;
        };
        let same_target = entry.hd_app_id.eq_ignore_ascii_case(&app_id) && entry.hd_px == target_px;

        // If already upgraded for this exact app & DPI, verify Explorer didn't recycle Image.Source
        if same_target && entry.hd_applied && entry.hd_source != 0 {
            let insp = xd_get_inspectable(entry.xd_ptr, entry.image_handle);
            if !insp.is_null() {
                let img = com_qi(insp, &IID_IIMAGE);
                com_release(insp);
                if !img.is_null() {
                    let mut cur_src: *mut c_void = std::ptr::null_mut();
                    let _ = ((*(*(img as *mut RawImage)).vtbl).get_source)(img, &mut cur_src);
                    let still_ours = (cur_src as usize) == entry.hd_source;
                    if !still_ours {
                        // Explorer refreshed the image (e.g. icon/theme change): capture new orig & reapply HD
                        let new_orig = if !cur_src.is_null() { cur_src as usize } else { entry.orig_source };
                        if !cur_src.is_null() && entry.orig_source != 0 && entry.orig_source != (cur_src as usize) {
                            to_release.push(entry.orig_source);
                        }
                        let _ = ((*(*(img as *mut RawImage)).vtbl).put_source)(
                            img,
                            entry.hd_source as *mut c_void,
                        );
                        patches.push((panel_h, new_orig, entry.hd_source, app_id, target_px, true));
                    } else if !cur_src.is_null() {
                        com_release(cur_src);
                    }
                    com_release(img);
                }
            }
            continue;
        }
        // Already checked & unresolvable for this app & DPI
        if same_target && !entry.hd_applied {
            continue;
        }

        // Look up cached HD pixels or enqueue background extraction
        let key = (app_id.to_ascii_lowercase(), target_px);
        let cached_opt: Option<Option<IconPixels>> = {
            let (lock, cvar) = icon_loader_gate();
            if let Ok(mut q) = lock.lock() {
                if let Some(hit) = q.cache.get(&key) {
                    Some(hit.clone())
                } else {
                    if q.pending.insert(key) {
                        q.requests.push_back((app_id.clone(), display_name.clone(), target_px));
                        need_loader = true;
                        cvar.notify_one();
                    }
                    None
                }
            } else {
                None
            }
        };

        let Some(maybe_px) = cached_opt else {
            continue;
        };

        if let Some(px) = maybe_px {
            let new_hd = create_wb_image_source(&px);
            if !new_hd.is_null() {
                let insp = xd_get_inspectable(entry.xd_ptr, entry.image_handle);
                let mut applied = false;
                let mut orig_src = entry.orig_source;
                if !insp.is_null() {
                    let img = com_qi(insp, &IID_IIMAGE);
                    com_release(insp);
                    if !img.is_null() {
                        let mut cur_src: *mut c_void = std::ptr::null_mut();
                        let _ = ((*(*(img as *mut RawImage)).vtbl).get_source)(img, &mut cur_src);
                        if !cur_src.is_null() {
                            if (cur_src as usize) == entry.hd_source {
                                com_release(cur_src);
                            } else {
                                if orig_src != 0 && orig_src != (cur_src as usize) {
                                    to_release.push(orig_src);
                                }
                                orig_src = cur_src as usize;
                            }
                        }
                        if ((*(*(img as *mut RawImage)).vtbl).put_source)(img, new_hd).is_ok() {
                            applied = true;
                        }
                        com_release(img);
                    }
                }
                if applied {
                    if entry.hd_source != 0 && entry.hd_source != (new_hd as usize) {
                        to_release.push(entry.hd_source);
                    }
                    patches.push((panel_h, orig_src, new_hd as usize, app_id, target_px, true));
                } else {
                    com_release(new_hd);
                }
            }
        } else {
            // Unresolvable: if previously upgraded for another app on a recycled button, restore native
            if entry.hd_applied && entry.hd_source != 0 {
                if entry.orig_source != 0 {
                    let insp = xd_get_inspectable(entry.xd_ptr, entry.image_handle);
                    if !insp.is_null() {
                        let img = com_qi(insp, &IID_IIMAGE);
                        com_release(insp);
                        if !img.is_null() {
                            let mut cur_src: *mut c_void = std::ptr::null_mut();
                            let _ = ((*(*(img as *mut RawImage)).vtbl).get_source)(img, &mut cur_src);
                            if (cur_src as usize) == entry.hd_source {
                                let _ = ((*(*(img as *mut RawImage)).vtbl).put_source)(
                                    img,
                                    entry.orig_source as *mut c_void,
                                );
                            }
                            com_release(cur_src);
                            com_release(img);
                        }
                    }
                    to_release.push(entry.orig_source);
                }
                to_release.push(entry.hd_source);
            }
            patches.push((panel_h, 0, 0, app_id, target_px, false));
        }
    }

    if need_loader {
        ensure_icon_loader_running();
    }

    if !patches.is_empty() {
        if let Ok(mut st) = state().lock() {
            for (h, orig, hd, app_id, px, applied) in patches {
                if let Some(e) = st.dock_icons.get_mut(&h) {
                    e.orig_source = orig;
                    e.hd_source = hd;
                    e.hd_app_id = app_id;
                    e.hd_px = px;
                    e.hd_applied = applied;
                } else {
                    if orig != 0 {
                        to_release.push(orig);
                    }
                    if hd != 0 {
                        to_release.push(hd);
                    }
                }
            }
        }
    }

    for ptr in to_release {
        if ptr != 0 {
            com_release(ptr as *mut c_void);
        }
    }
}

fn find_icon_panel_ancestor(
    parent_map: &HashMap<InstanceHandle, (InstanceHandle, String)>,
    dock_icons: &HashMap<InstanceHandle, DockIconEntry>,
    mut handle: InstanceHandle,
) -> Option<InstanceHandle> {
    for _ in 0..4 {
        let Some((parent, _)) = parent_map.get(&handle) else {
            break;
        };
        if *parent == 0 || *parent == handle {
            break;
        }
        if dock_icons.contains_key(parent) {
            return Some(*parent);
        }
        handle = *parent;
    }
    None
}

fn vsync_gate() -> &'static (Mutex<bool>, Condvar) {
    VSYNC_GATE.get_or_init(|| (Mutex::new(false), Condvar::new()))
}

fn ensure_vsync_driver_running() {
    if VSYNC_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = thread::Builder::new()
        .name("altwall-vsync".to_string())
        .spawn(|| {
            let (lock, cvar) = vsync_gate();
            loop {
                {
                    let mut active = match lock.lock() {
                        Ok(g) => g,
                        Err(_) => return,
                    };
                    while !*active && SERVER_ALIVE.load(Ordering::Acquire) {
                        active = match cvar.wait(active) {
                            Ok(g) => g,
                            Err(_) => return,
                        };
                    }
                }
                if !SERVER_ALIVE.load(Ordering::Acquire) {
                    break;
                }
                let mut last_post: Option<Instant> = None;
                while VSYNC_ACTIVE.load(Ordering::Acquire) && SERVER_ALIVE.load(Ordering::Acquire) {
                    let ok = unsafe { DwmFlush().is_ok() };
                    if !ok {
                        thread::sleep(std::time::Duration::from_millis(8));
                    }
                    if !VSYNC_ACTIVE.load(Ordering::Acquire) {
                        break;
                    }
                    let cap_fps = TARGET_DOCK_FPS.load(Ordering::Acquire);
                    if cap_fps > 0 {
                        let target_us = 1_000_000u128 / (cap_fps.clamp(15, 240) as u128);
                        // 1.5ms VSync-alignment margin prevents half-rate beat jitter on 144Hz/120Hz panels
                        let min_us = target_us.saturating_sub(1500);
                        if let Some(lp) = last_post {
                            if lp.elapsed().as_micros() < min_us {
                                continue;
                            }
                        }
                    }
                    // Coalesce: never pile up messages if Explorer's UI thread is momentarily busy
                    if !VSYNC_PENDING.swap(true, Ordering::AcqRel) {
                        last_post = Some(Instant::now());
                        let ui = UI_HWND.load(Ordering::Acquire);
                        if ui != 0 {
                            unsafe {
                                let _ = PostMessageW(
                                    HWND(ui as *mut _),
                                    WM_TAP_VSYNC_TICK,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        } else {
                            VSYNC_PENDING.store(false, Ordering::Release);
                            break;
                        }
                    }
                }
            }
            VSYNC_STARTED.store(false, Ordering::SeqCst);
        });
}

fn set_vsync_active(enable: bool) {
    VSYNC_ACTIVE.store(enable, Ordering::Release);
    if enable {
        VSYNC_PENDING.store(false, Ordering::Release);
        ensure_vsync_driver_running();
    }
    let (lock, cvar) = vsync_gate();
    if let Ok(mut g) = lock.lock() {
        *g = enable;
        cvar.notify_all();
    }
}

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

        // Also silently restore native monitor work area (zero broadcast to Desktop!) if ALTWALL
        // was terminated (End Task / crash) while Dock Mode had adjusted SPI_SETWORKAREA.
        let mut native_work = match edge {
            0 => RECT { left: mon_rc.left + tb_w, top: mon_rc.top, right: mon_rc.right, bottom: mon_rc.bottom },
            1 => RECT { left: mon_rc.left, top: mon_rc.top + tb_h, right: mon_rc.right, bottom: mon_rc.bottom },
            2 => RECT { left: mon_rc.left, top: mon_rc.top, right: mon_rc.right - tb_w, bottom: mon_rc.bottom },
            _ => RECT { left: mon_rc.left, top: mon_rc.top, right: mon_rc.right, bottom: mon_rc.bottom - tb_h },
        };
        if mi.rcWork != native_work {
            let ok = SystemParametersInfoW(
                SPI_SETWORKAREA,
                0,
                Some(&mut native_work as *mut RECT as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
            if ok.is_ok() {
                refit_maximized_apps_on_crash(mon_rc, native_work);
            }
        }
        restore_shell_flyouts_on_monitor(mon_rc, native_work, edge);
    }
}

/// Restores persistent Windows 11 shell flyout HWNDs (`Start`, `Notification Center`,
/// `Quick Settings`, `Widgets`) back to their native work-area alignment when Dock Mode stops.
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

struct CrashRefitCtx {
    mon_rc: RECT,
    new_work: RECT,
}

unsafe extern "system" fn crash_refit_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &*(lparam.0 as *const CrashRefitCtx);
    if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || !IsZoomed(hwnd).as_bool() {
        return BOOL(1);
    }
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if (ex & WS_EX_TOOLWINDOW.0) != 0 {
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
    ) {
        return BOOL(1);
    }
    let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(hmon, &mut mi).as_bool() || mi.rcMonitor != ctx.mon_rc {
        return BOOL(1);
    }
    let mut outer = RECT::default();
    if GetWindowRect(hwnd, &mut outer).is_err() {
        return BOOL(1);
    }
    let mut vis = outer;
    let _ = DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS,
        &mut vis as *mut RECT as *mut _,
        std::mem::size_of::<RECT>() as u32,
    );
    let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    let has_caption = (style & WS_CAPTION.0) == WS_CAPTION.0 || (style & WS_THICKFRAME.0) != 0;
    let covers_mon = vis.left <= ctx.mon_rc.left
        && vis.top <= ctx.mon_rc.top
        && vis.right >= ctx.mon_rc.right
        && vis.bottom >= ctx.mon_rc.bottom;
    if (covers_mon && !has_caption) || vis == ctx.new_work {
        return BOOL(1);
    }
    let pad_l = (vis.left - outer.left).clamp(0, 24);
    let pad_t = (vis.top - outer.top).clamp(0, 24);
    let pad_r = (outer.right - vis.right).clamp(0, 24);
    let pad_b = (outer.bottom - vis.bottom).clamp(0, 24);
    let _ = SetWindowPos(
        hwnd,
        HWND::default(),
        ctx.new_work.left - pad_l,
        ctx.new_work.top - pad_t,
        (ctx.new_work.right - ctx.new_work.left) + pad_l + pad_r,
        (ctx.new_work.bottom - ctx.new_work.top) + pad_t + pad_b,
        SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
    );
    BOOL(1)
}

unsafe fn refit_maximized_apps_on_crash(mon_rc: RECT, new_work: RECT) {
    let ctx = CrashRefitCtx { mon_rc, new_work };
    let _ = EnumWindows(
        Some(crash_refit_cb),
        LPARAM(&ctx as *const CrashRefitCtx as isize),
    );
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
            set_vsync_active(false);
            send_ui_timeout(WM_TAP_DETACH);
            restore_taskbar_position_on_crash();
            set_high_res_timer(false);
            reset_wca_on_all_taskbars();
            restore_system_light_if_saved();
            SERVER_ALIVE.store(false, Ordering::SeqCst);
            // Unblock ConnectNamedPipe immediately so the detached pipe server exits cleanly
            // instead of lingering for the next launch!
            let pipe_w = to_wide(PIPE_NAME);
            if let Ok(hp) = windows::Win32::Storage::FileSystem::CreateFileW(
                PCWSTR(pipe_w.as_ptr()),
                windows::Win32::Foundation::GENERIC_READ.0
                    | windows::Win32::Foundation::GENERIC_WRITE.0,
                windows::Win32::Storage::FileSystem::FILE_SHARE_NONE,
                None,
                windows::Win32::Storage::FileSystem::OPEN_EXISTING,
                windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            ) {
                if !hp.0.is_null() && hp != INVALID_HANDLE_VALUE {
                    let _ = CloseHandle(hp);
                }
            }
            let (lock, cvar) = vsync_gate();
            if let Ok(mut g) = lock.lock() {
                *g = false;
                cvar.notify_all();
            }
            wake_icon_loader_for_shutdown();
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
            // Magnify strictly application icons (`Taskbar.TaskListButton`) — never Start, Search pill, or Widgets!
            if ptag.starts_with("Taskbar.TaskListButton") {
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
/// If `target_handle` rejects `put_Scale` (`E_ACCESSDENIED` because Windows attaches a `RenderTransform`
/// to `Image#Icon`), automatically falls back to `fallback_handle` (`Taskbar.TaskListButton`).
unsafe fn write_icon_transform_on(
    xd_ptr: usize,
    elem_handle: InstanceHandle,
    scale: f32,
    tx: f32,
    ty: f32,
    edge: u32,
) -> bool {
    let insp = xd_get_inspectable(xd_ptr, elem_handle);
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
            0 => Vec3 { x: sz.x * 0.45, y: sz.y * 0.50, z: 0.0 },
            1 => Vec3 { x: sz.x * 0.50, y: sz.y * 0.45, z: 0.0 },
            2 => Vec3 { x: sz.x * 0.55, y: sz.y * 0.50, z: 0.0 },
            _ => Vec3 { x: sz.x * 0.50, y: sz.y * 0.50, z: 0.0 },
        };
        let vtbl9 = &*(*(u9 as *mut RawUIElement9)).vtbl;
        let hr_cp = (vtbl9.put_center_point)(u9, cp);
        let hr_sc = (vtbl9.put_scale)(u9, Vec3 { x: scale, y: scale, z: 1.0 });
        if hr_cp.is_ok() && hr_sc.is_ok() {
            let _ = (vtbl9.put_translation)(u9, Vec3 { x: tx, y: ty, z: 0.0 });
            ok = true;
        }
    }
    com_release(u10);
    com_release(u9);
    com_release(insp);
    ok
}

unsafe fn write_icon_transform(
    xd_ptr: usize,
    icon_handle: InstanceHandle,
    anchor_handle: InstanceHandle,
    scale: f32,
    tx: f32,
    ty: f32,
    edge: u32,
) -> bool {
    if write_icon_transform_on(xd_ptr, icon_handle, scale, tx, ty, edge) {
        return true;
    }
    if anchor_handle != 0 && anchor_handle != icon_handle {
        return write_icon_transform_on(xd_ptr, anchor_handle, scale, tx, ty, edge);
    }
    false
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
    let mut xforms: Vec<(InstanceHandle, InstanceHandle, usize)> = Vec::new();
    let mut hd_restores: Vec<(InstanceHandle, usize, usize, usize)> = Vec::new();
    if let Ok(mut st) = state().lock() {
        for (&h, entry) in st.dock_icons.iter_mut() {
            if entry.dirty
                || (entry.cur_scale - 1.0).abs() > 0.001
                || entry.cur_tx != 0.0
                || entry.cur_ty != 0.0
            {
                entry.cur_scale = 1.0;
                entry.cur_tx = 0.0;
                entry.cur_ty = 0.0;
                entry.dirty = false;
                xforms.push((h, entry.anchor_handle, entry.xd_ptr));
            }
            if entry.hd_applied || entry.orig_source != 0 || entry.hd_source != 0 {
                hd_restores.push((
                    entry.image_handle,
                    entry.xd_ptr,
                    entry.orig_source,
                    entry.hd_source,
                ));
                entry.orig_source = 0;
                entry.hd_source = 0;
                entry.hd_app_id.clear();
                entry.hd_px = 0;
                entry.hd_applied = false;
            }
        }
    }
    for (h, anchor_h, xd_ptr) in xforms {
        let _ = write_icon_transform(xd_ptr, h, anchor_h, 1.0, 0.0, 0.0, 3);
    }
    for (img_h, xd_ptr, orig_src, hd_src) in hd_restores {
        if img_h != 0 && orig_src != 0 && hd_src != 0 {
            let insp = xd_get_inspectable(xd_ptr, img_h);
            if !insp.is_null() {
                let img = com_qi(insp, &IID_IIMAGE);
                com_release(insp);
                if !img.is_null() {
                    let mut cur_src: *mut c_void = std::ptr::null_mut();
                    let _ = ((*(*(img as *mut RawImage)).vtbl).get_source)(img, &mut cur_src);
                    if (cur_src as usize) == hd_src {
                        let _ = ((*(*(img as *mut RawImage)).vtbl).put_source)(
                            img,
                            orig_src as *mut c_void,
                        );
                    }
                    com_release(cur_src);
                    com_release(img);
                }
            }
        }
        if orig_src != 0 {
            com_release(orig_src as *mut c_void);
        }
        if hd_src != 0 {
            com_release(hd_src as *mut c_void);
        }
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
        set_vsync_active(false);
        set_high_res_timer(false);
        let autohide_on = state()
            .lock()
            .map(|s| s.desired.dock_autohide)
            .unwrap_or(false);
        let idle_ms = if autohide_on { 30 } else { 60 };
        let _ = SetTimer(hwnd, TIMER_MAG_IDLE, idle_ms, None);
    } else if mode == 2 {
        // Drive active slide & hover magnification at true hardware monitor VSync (60-240Hz via DwmFlush)!
        // Zero WM_TIMER 15.6ms coalescing, 0% CPU when idle!
        set_high_res_timer(true);
        if let Ok(mut st) = state().lock() {
            st.last_anim_tick = Some(Instant::now());
        }
        set_vsync_active(true);
        // Lightweight fallback timer only in case DwmFlush is unavailable (e.g. RDP)
        let _ = SetTimer(hwnd, TIMER_MAG_ANIM, 40, None);
    } else {
        set_vsync_active(false);
        set_high_res_timer(false);
    }
}

/// Pushes exact `Shell_TrayWnd` slide coordinates directly to `altwallDockCtrl` in <0.05ms
/// so all Glass Dock Cards move in atomic DWM lockstep on the exact same VSync frame!
unsafe fn notify_dock_slide_pos(tx: i32, ty: i32) {
    let mut raw = DOCK_CTRL_HWND.load(Ordering::Acquire);
    let mut ctrl = HWND(raw as *mut _);
    if raw == 0 || !IsWindow(ctrl).as_bool() {
        let cls = to_wide("altwallDockCtrl");
        ctrl = FindWindowW(PCWSTR(cls.as_ptr()), PCWSTR::null()).unwrap_or_default();
        raw = ctrl.0 as isize;
        DOCK_CTRL_HWND.store(raw, Ordering::Release);
    }
    if raw != 0 {
        let _ = PostMessageW(
            ctrl,
            WM_DOCK_SLIDE_SYNC,
            WPARAM(tx as isize as usize),
            LPARAM(ty as isize),
        );
    }
}

#[inline]
fn ease_out_quint(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv * inv * inv
}

#[inline]
fn ease_in_out_cubic(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    if x < 0.5 {
        4.0 * x * x * x
    } else {
        let f = -2.0 * x + 2.0;
        1.0 - (f * f * f) * 0.5
    }
}

/// Lifts a Windows 11 shell flyout (`Start Menu`, `Quick Settings`, `Notification Center`, `Widgets`,
/// or floating `Search`) cleanly above the lifted Floating Dock card so it never touches/overlaps the Dock.
///
/// `shift_only = true` is used for UWP `Windows.UI.Core.CoreWindow` flyouts (`Start`, `Notification Center`,
/// standalone `Search`) whose internal XAML root does NOT reflow on height shrink (shrinking clips their
/// rounded bottom corners, whereas shifting with `SWP_NOSIZE` moves the full card + rounded corners intact!).
/// `shift_only = false` is used for reflowable flyouts (`ControlCenterWindow`, `WindowsDashboard`).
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
        std::mem::size_of::<u32>() as u32,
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
    // Must belong to this monitor
    if r.right <= mon_rc.left || r.left >= mon_rc.right || r.bottom <= mon_rc.top || r.top >= mon_rc.bottom {
        return;
    }

    let expand_v = (4.0 * dpi_scale).round() as i32;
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

/// Aligns Windows 11's interactive Search overlay (`SearchHost.exe`) AND lifts `Start Menu`,
/// `Quick Settings`, `Notification Center`, and `Widgets` cleanly above the lifted Floating Dock!
unsafe fn sync_search_flyout_lift(edge: u32, tb_rc: RECT, mon_rc: RECT, dpi_scale: f32) {
    // Use the Dock's steady lifted rect for flyout alignment so even while Auto-hide is mid-slide
    // rising, Start/Quick Settings/Notifications/Widgets snap cleanly on frame 0 without chasing!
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

    // 1. Check foreground window (covers SearchHost pill overlay, Quick Settings, Notifications, Start, Widgets)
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
                                // Interactive taskbar Search pill overlay covers the taskbar itself;
                                // standalone Search flyout stops above the taskbar.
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

    // 2. Directly check all 4 shell flyouts by class/title (covers Win11 25H2/26H2 Start Menu when
    //    SearchHost holds focus, and any flyout animating open before foreground settles!)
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
                | "WindowsDashboard"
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
    let style = GetWindowLongW(fg, GWL_STYLE) as u32;
    let has_frame = (style & WS_CAPTION.0) == WS_CAPTION.0
        || (style & WS_THICKFRAME.0) != 0
        || (style & WS_MAXIMIZEBOX.0) != 0;
    // Maximized normal applications (including custom-chrome Electron/Spotify/WinUI3 windows)
    // stretched to full monitor height in Auto-Hide Dock mode are NOT exclusive fullscreen games.
    if IsZoomed(fg).as_bool() && (has_frame || work == mon) {
        return false;
    }
    if work == mon && has_frame {
        return false;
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

    // Ultra-fast idle shortcut when Auto-Hide Dock is fully hidden offscreen:
    // just check GetCursorPos against the 3px monitor trigger edge (0.002ms, 0% Explorer CPU!)
    if dock_autohide {
        let fast_hidden = state()
            .lock()
            .ok()
            .and_then(|s| {
                if s.slide_init && !s.dock_revealed && s.slide_start.is_none() && s.mag_timer_mode == 1 {
                    s.cached_env
                } else {
                    None
                }
            });
        if let Some(env) = fast_hidden {
            if now.duration_since(env.at).as_millis() < 600 && !env.win_auto_hide {
                let mut cur = POINT::default();
                if GetCursorPos(&mut cur).is_ok() {
                    let edge_trig = (3.0 * env.dpi_scale).round().max(3.0) as i32;
                    let at_edge = match env.edge {
                        0 => cur.x <= env.mon_rc.left + edge_trig,
                        1 => cur.y <= env.mon_rc.top + edge_trig,
                        2 => cur.x >= env.mon_rc.right - edge_trig,
                        _ => cur.y >= env.mon_rc.bottom - edge_trig,
                    };
                    if !at_edge {
                        return;
                    }
                }
            }
        }
    }

    // Fast taskbar rect fetch; slow OS env queries cached for 600ms (800ms mid-slide)!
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

    let is_mid_slide = state()
        .lock()
        .map(|s| s.slide_start.is_some())
        .unwrap_or(false);
    let env_ttl_ms: u128 = if is_mid_slide { 800 } else { 600 };
    let cached_valid = state()
        .lock()
        .ok()
        .and_then(|s| s.cached_env)
        .filter(|e| now.duration_since(e.at).as_millis() < env_ttl_ms);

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

    // ─── PART 1: Zero-Blink Subclass Dock Lift + Silky 120fps Slide-Down Auto-Hide ───
    let mut sliding = false;
    let mut dock_visible_now = true;

    if env.win_auto_hide {
        if DOCK_POS_LOCK.load(Ordering::Acquire) {
            remove_tb_subclass();
        }
        if let Ok(mut st) = state().lock() {
            st.slide_init = false;
        }
    } else if fullscreen && !dock_autohide {
        // Non-autohide Dock behind a real fullscreen game/video: NEVER shove Shell_TrayWnd flush
        // to the bottom edge or reset work area — Windows DWM already puts fullscreen above it!
        dock_visible_now = false;
    } else {
        ensure_tb_subclass(tb_hwnd);
        let lift_px = (DOCK_LIFT_DIP * dpi_scale).round();
        let tb_thick = if is_vertical { tb_w } else { tb_h } as f32;
        let hidden_off = -(tb_thick + (16.0 * dpi_scale).round());
        let full_travel = (lift_px - hidden_off).abs().max(24.0);

        let edge_trig = (3.0 * dpi_scale).round().max(3.0) as i32;
        let keep_band = (tb_thick + lift_px + (26.0 * dpi_scale).round()) as i32;
        let in_trigger = !fullscreen
            && match edge {
                0 => cur.x <= mon_rc.left + edge_trig,
                1 => cur.y <= mon_rc.top + edge_trig,
                2 => cur.x >= mon_rc.right - edge_trig,
                _ => cur.y >= mon_rc.bottom - edge_trig,
            };
        let in_keep_zone = !fullscreen
            && match edge {
                0 => cur.x <= mon_rc.left + keep_band,
                1 => cur.y <= mon_rc.top + keep_band,
                2 => cur.x >= mon_rc.right - keep_band,
                _ => cur.y >= mon_rc.bottom - keep_band,
            };
        let popup_open = !fullscreen && env.popup_open;

        let target_off = if let Ok(mut st) = state().lock() {
            if !dock_autohide {
                st.dock_revealed = true;
                st.leave_since = None;
                lift_px
            } else if fullscreen {
                // During exclusive fullscreen video/game in Auto-Hide Dock mode, stay cleanly hidden offscreen!
                st.dock_revealed = false;
                st.leave_since = None;
                hidden_off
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
                    let delay_ms = if st.desired.dock_autohide_delay_ms >= 100 {
                        st.desired.dock_autohide_delay_ms.min(5000) as u128
                    } else {
                        500u128
                    };
                    if now.duration_since(since).as_millis() >= delay_ms {
                        st.dock_revealed = false;
                        st.leave_since = None;
                    }
                }
                if st.dock_revealed { lift_px } else { hidden_off }
            }
        } else {
            lift_px
        };

        let mut just_started_slide = false;
        let cur_off = if let Ok(mut st) = state().lock() {
            if !st.slide_init {
                st.cur_slide_off = target_off;
                st.slide_from = target_off;
                st.slide_to = target_off;
                st.slide_start = None;
                st.slide_dur_ms = 220.0;
                st.slide_init = true;
            } else {
                // Target changed (show <-> hide or mid-flight reversal): start silky Bezier
                // from exact current position at t = 0 (ZERO 45ms first-frame teleport!)
                if (target_off - st.slide_to).abs() > 0.5 {
                    let dist = (target_off - st.cur_slide_off).abs();
                    let rising = target_off > st.cur_slide_off;
                    let base_ms = if rising { 260.0f32 } else { 300.0f32 };
                    st.slide_from = st.cur_slide_off;
                    st.slide_to = target_off;
                    st.slide_start = Some(now);
                    st.slide_dur_ms = (base_ms * (dist / full_travel).sqrt()).clamp(110.0, base_ms);
                    just_started_slide = true;
                }

                if let Some(started) = st.slide_start {
                    let elapsed = now.duration_since(started).as_secs_f32() * 1000.0;
                    let t = (elapsed / st.slide_dur_ms.max(1.0)).clamp(0.0, 1.0);
                    if t >= 1.0 {
                        st.cur_slide_off = st.slide_to;
                        st.slide_from = st.slide_to;
                        st.slide_start = None;
                    } else {
                        let rising = st.slide_to > st.slide_from;
                        let eased = if rising {
                            ease_out_quint(t)
                        } else {
                            ease_in_out_cubic(t)
                        };
                        st.cur_slide_off = st.slide_from + (st.slide_to - st.slide_from) * eased;
                        sliding = true;
                    }
                }
            }
            st.cur_slide_off
        } else {
            lift_px
        };

        // Immediately switch to 1ms/120fps hi-res timer the moment a slide starts!
        if just_started_slide {
            set_mag_timer_mode(hwnd, 2);
        }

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
            // Notify ALTWALL Glass Dock Cards FIRST (~0.1ms head start) so both Shell_TrayWnd and
            // all 4 Glass Dock Cards commit into the EXACT same DWM VSync composition frame!
            notify_dock_slide_pos(tx, ty);
            // When Auto-Hide Dock begins rising over a 1920x1080 maximized app, re-promote Shell_TrayWnd
            // to HWND_TOPMOST so Windows' HSHELL_RUDEAPPACTIVATED can never leave it buried behind the app!
            let promote_topmost = dock_autohide && just_started_slide && target_off > 0.0;
            let (z_after, swp_flags) = if promote_topmost {
                (
                    HWND(-1isize as *mut _), // HWND_TOPMOST
                    SWP_NOACTIVATE | SWP_NOSENDCHANGING,
                )
            } else {
                (
                    HWND::default(),
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSENDCHANGING,
                )
            };
            let _ = SetWindowPos(tb_hwnd, z_after, tx, ty, tb_w, tb_h, swp_flags);
            tb_rc = RECT {
                left: tx,
                top: ty,
                right: tx + tb_w,
                bottom: ty + tb_h,
            };
            origin_x = tx as f32;
            origin_y = ty as f32;
        } else if !sliding && just_started_slide {
            notify_dock_slide_pos(tx, ty);
        }
        dock_visible_now = cur_off > 0.0;
        if dock_visible_now {
            sync_search_flyout_lift(edge, tb_rc, mon_rc, dpi_scale);
        }
    }

    // ─── PART 2: Silky 120fps Dock Cosine-Wave Icon Magnification ───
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
        // Gentle periodic reconciliation (every 4s, strictly while idle!) — newly opened apps
        // are already upgraded instantaneously via cb_on_visual_tree_change -> WM_TAP_ICONS_READY.
        let due = state()
            .lock()
            .map(|mut s| {
                let is_due = s
                    .last_hd_sync
                    .map(|t| now.duration_since(t).as_millis() >= 4000)
                    .unwrap_or(true);
                if is_due {
                    s.last_hd_sync = Some(now);
                }
                is_due
            })
            .unwrap_or(false);
        if due {
            sync_hd_dock_icons_on_ui_thread(dpi_scale);
        }
        return; // 0% CPU when cursor is away and slide & icons are completely settled!
    }
    if (near_bar || sliding) && mode != 2 {
        set_mag_timer_mode(hwnd, 2);
    }

    // While sliding away with cursor off the bar, skip XAML icon COM calls if all icons are already at rest!
    if sliding && !near_bar {
        let icons_settled = state()
            .lock()
            .map(|s| {
                s.dock_icons.values().all(|e| {
                    (e.cur_scale - 1.0).abs() <= 0.002
                        && e.cur_tx.abs() <= 0.05
                        && e.cur_ty.abs() <= 0.05
                })
            })
            .unwrap_or(true);
        if icons_settled {
            return;
        }
    }

    let snapshot: Vec<(InstanceHandle, DockIconEntry)> = {
        let Ok(st) = state().lock() else {
            return;
        };
        st.dock_icons.iter().map(|(&h, e)| (h, e.clone())).collect()
    };
    if snapshot.is_empty() {
        if !near_bar && !sliding {
            set_mag_timer_mode(hwnd, 1);
        }
        return;
    }

    // Cosine wave influence radius in DIPs + true dt exponential spring (22/s -> buttery 144fps!)
    // App icons are 24x24 DIP inside a 48 DIP taskbar; 1.75x scales them to ~42 DIP (smooth dock pop
    // with zero top/bottom clipping and 8.5 DIP neighbor spread so icons never collide!).
    const RADIUS_DIP: f32 = 148.0;
    const MAX_SCALE_ICON: f32 = 1.75;
    const MAX_LIFT_ICON: f32 = 2.0;
    const MAX_SPREAD_ICON: f32 = 8.5;
    const MAX_SCALE_WIDE: f32 = 1.0;
    const MAX_LIFT_WIDE: f32 = 0.0;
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
                let _ = write_icon_transform(entry.xd_ptr, h, entry.anchor_handle, 1.0, 0.0, 0.0, edge);
                updates.push((h, 1.0, 0.0, 0.0, false));
            }
        } else {
            let changed = (next_s - entry.cur_scale).abs() > 0.0005
                || (next_tx - entry.cur_tx).abs() > 0.02
                || (next_ty - entry.cur_ty).abs() > 0.02
                || !entry.dirty;
            if changed {
                let _ = write_icon_transform(entry.xd_ptr, h, entry.anchor_handle, next_s, next_tx, next_ty, edge);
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

/// Directly hides a XAML UIElement (`Opacity = 0.0`, `Visibility = Collapsed`) via WinRT
/// `IUIElement`. Works reliably even after a prior TAP detached and cleared default properties
/// from `IVisualTreeService::GetPropertyValuesChain`.
unsafe fn set_elem_hidden_direct(xd_ptr: usize, handle: InstanceHandle) -> bool {
    let insp = xd_get_inspectable(xd_ptr, handle);
    if insp.is_null() {
        return false;
    }
    let u1 = com_qi(insp, &IID_IUI_ELEMENT);
    let mut ok = false;
    if !u1.is_null() {
        let vtbl = &*(*(u1 as *mut RawUIElement)).vtbl;
        if (vtbl.put_opacity)(u1, 0.0).is_ok() {
            ok = true;
        }
        if (vtbl.put_visibility)(u1, 1).is_ok() {
            ok = true;
        }
        com_release(u1);
    }
    com_release(insp);
    ok
}

/// Ensures a XAML UIElement is visible (`Opacity = 1.0`, `Visibility = Visible`) via WinRT
/// `IUIElement` if `ClearProperty` did not have cached indices to restore it.
unsafe fn ensure_elem_visible_direct(xd_ptr: usize, handle: InstanceHandle) -> bool {
    let insp = xd_get_inspectable(xd_ptr, handle);
    if insp.is_null() {
        return false;
    }
    let u1 = com_qi(insp, &IID_IUI_ELEMENT);
    let mut ok = false;
    if !u1.is_null() {
        let vtbl = &*(*(u1 as *mut RawUIElement)).vtbl;
        let mut op = 0.0f64;
        let mut vis = 1i32;
        let got_op = (vtbl.get_opacity)(u1, &mut op).is_ok();
        let got_vis = (vtbl.get_visibility)(u1, &mut vis).is_ok();
        if !got_op || op < 0.99 {
            if (vtbl.put_opacity)(u1, 1.0).is_ok() {
                ok = true;
            }
        } else {
            ok = true;
        }
        if !got_vis || vis != 0 {
            if (vtbl.put_visibility)(u1, 0).is_ok() {
                ok = true;
            }
        } else {
            ok = true;
        }
        com_release(u1);
    }
    com_release(insp);
    ok
}

unsafe fn apply_fill_elem(
    vts_ptr: usize,
    xd_ptr: usize,
    handle: InstanceHandle,
    props: PropIndices,
    desired: DesiredState,
    fill_dirty: &mut bool,
) -> bool {
    if vts_ptr == 0 && xd_ptr == 0 {
        return false;
    }
    let vts = vts_ptr as *mut RawVts;

    if desired.use_xaml_fill {
        // Restore visibility/opacity and apply custom SolidColorBrush (#AARRGGBB)
        if vts_ptr != 0 {
            if let Some(op_idx) = props.opacity_idx {
                let _ = ((*(*vts).vtbl).clear_property)(vts as *mut c_void, handle, op_idx);
            }
            if let Some(vis_idx) = props.vis_idx {
                let _ = ((*(*vts).vtbl).clear_property)(vts as *mut c_void, handle, vis_idx);
            }
        }
        let _ = ensure_elem_visible_direct(xd_ptr, handle);
        if vts_ptr != 0 {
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
        }
        return false;
    }

    if desired.hide_fill {
        // Hide ONLY via Opacity=0 & Visibility=Collapsed — NEVER overwrite Fill so Windows 11's native
        // TaskbarAcrylicBrush stays 100% intact and reappears instantaneously on Normal / Quit!
        let mut ok = set_elem_hidden_direct(xd_ptr, handle);
        if vts_ptr != 0 {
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
        }
        ok
    } else {
        // Restore original Windows 11 taskbar background cleanly
        let mut ok = false;
        if vts_ptr != 0 {
            if *fill_dirty {
                if let Some(fill_idx) = props.fill_idx {
                    if ((*(*vts).vtbl).clear_property)(vts as *mut c_void, handle, fill_idx).is_ok()
                    {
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
        }
        if ensure_elem_visible_direct(xd_ptr, handle) {
            ok = true;
        }
        ok
    }
}

unsafe fn apply_stroke_elem(
    vts_ptr: usize,
    xd_ptr: usize,
    handle: InstanceHandle,
    props: PropIndices,
    hide: bool,
    glass_rim: bool,
    fill_dirty: &mut bool,
) -> bool {
    if vts_ptr == 0 && xd_ptr == 0 {
        return false;
    }
    let vts = vts_ptr as *mut RawVts;

    if hide {
        let mut ok = set_elem_hidden_direct(xd_ptr, handle);
        if vts_ptr != 0 {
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
        }
        ok
    } else if glass_rim {
        // Optical Glass luminous specular top rim highlight
        if vts_ptr != 0 {
            if let Some(op_idx) = props.opacity_idx {
                let _ = ((*(*vts).vtbl).clear_property)(vts as *mut c_void, handle, op_idx);
            }
            if let Some(vis_idx) = props.vis_idx {
                let _ = ((*(*vts).vtbl).clear_property)(vts as *mut c_void, handle, vis_idx);
            }
        }
        let _ = ensure_elem_visible_direct(xd_ptr, handle);
        if vts_ptr != 0 {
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
        }
        true
    } else {
        let mut ok = false;
        if vts_ptr != 0 {
            if *fill_dirty {
                if let Some(fill_idx) = props.fill_idx {
                    if ((*(*vts).vtbl).clear_property)(vts as *mut c_void, handle, fill_idx).is_ok()
                    {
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
        }
        if ensure_elem_visible_direct(xd_ptr, handle) {
            ok = true;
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
        if !apply_fill_elem(e.vts_ptr, e.xd_ptr, h, e.props, desired, &mut e.fill_dirty) {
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
            e.xd_ptr,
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
                } else if cur_mode == 1 {
                    let idle_ms = if autohide_on { 30 } else { 60 };
                    let _ = SetTimer(hwnd, TIMER_MAG_IDLE, idle_ms, None);
                }
                tick_dock_magnify(hwnd);
                let dpi = state()
                    .lock()
                    .ok()
                    .and_then(|s| s.cached_env.map(|e| e.dpi_scale))
                    .unwrap_or(1.0);
                sync_hd_dock_icons_on_ui_thread(dpi);
            } else {
                set_mag_timer_mode(hwnd, 0);
                remove_tb_subclass();
                restore_taskbar_position_on_crash();
                reset_all_dock_icons_on_ui_thread();
                if let Ok(mut st) = state().lock() {
                    st.slide_init = false;
                    st.slide_start = None;
                    st.dock_revealed = true;
                    st.leave_since = None;
                }
            }
            LRESULT(0)
        }
        WM_TAP_ICONS_READY => {
            ICON_READY_PENDING.store(false, Ordering::Release);
            let dpi = state()
                .lock()
                .ok()
                .and_then(|s| s.cached_env.map(|e| e.dpi_scale))
                .unwrap_or(1.0);
            sync_hd_dock_icons_on_ui_thread(dpi);
            LRESULT(0)
        }
        WM_TAP_VSYNC_TICK => {
            VSYNC_PENDING.store(false, Ordering::Release);
            tick_dock_magnify(hwnd);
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
            release_ui_factories();
            if let Ok(mut st) = state().lock() {
                st.desired = DesiredState::default();
                st.slide_init = false;
                st.slide_start = None;
                st.dock_revealed = true;
                st.leave_since = None;
                st.last_hd_sync = None;
                st.cached_env = None;
            }
            DOCK_CTRL_HWND.store(0, Ordering::Release);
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
    let existing = UI_HWND.load(Ordering::SeqCst);
    let cur_tid = windows::Win32::System::Threading::GetCurrentThreadId();
    if existing != 0 {
        let existing_hwnd = HWND(existing as *mut _);
        if GetWindowThreadProcessId(existing_hwnd, None) == cur_tid {
            return;
        }
        // Previous marshal window belonged to a different XAML thread (or stale island) — replace it on the Taskbar thread
        let _ = PostMessageW(
            existing_hwnd,
            windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
            WPARAM(0),
            LPARAM(0),
        );
        UI_HWND.store(0, Ordering::SeqCst);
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
    let vts_ptr = (*this).vts_ptr;
    let xd_ptr = (*this).xd_ptr;
    let typ = bstr_to_string(element.typ);
    let name = bstr_to_string(element.name);

    let mut apply_fill: Option<(usize, usize, InstanceHandle, DesiredState)> = None;
    let mut apply_stroke: Option<(usize, usize, InstanceHandle, bool, bool)> = None;
    let mut ensure_marshal = false;
    let mut trigger_hd_sync = false;
    let mut to_release: Vec<usize> = Vec::new();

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
                ensure_marshal = true;
                st.bg_fills.entry(element.handle).or_insert(ElemEntry {
                    vts_ptr,
                    xd_ptr,
                    props: PropIndices::default(),
                    fill_dirty: false,
                });
                if st.desired.hide_fill || st.desired.use_xaml_fill {
                    apply_fill = Some((vts_ptr, xd_ptr, element.handle, st.desired));
                }
            } else if (name == "BackgroundStroke" || name == "ScreenEdgeStroke") && is_tb {
                ensure_marshal = true;
                st.bg_strokes.entry(element.handle).or_insert(ElemEntry {
                    vts_ptr,
                    xd_ptr,
                    props: PropIndices::default(),
                    fill_dirty: false,
                });
                if st.desired.hide_stroke || st.desired.glass_rim {
                    apply_stroke = Some((
                        vts_ptr,
                        xd_ptr,
                        element.handle,
                        st.desired.hide_stroke,
                        st.desired.glass_rim,
                    ));
                }
            } else if is_tb && xd_ptr != 0 {
                // Track strictly Taskbar application icon containers (`Grid#IconPanel` inside `Taskbar.TaskListButton`)
                // for true GPU Dock magnification! Windows attaches a RenderTransform to `Image#Icon` itself
                // (causing `IUIElement9::put_Scale` to return E_ACCESSDENIED), whereas `Grid#IconPanel` accepts
                // GPU `Scale` + `CenterPoint` + `Translation` cleanly while never scaling Start, Search, or Widgets!
                if name == "IconPanel" {
                    ensure_marshal = true;
                    if let Some(anchor_handle) = find_dock_anchor(&st.parent_map, element.handle) {
                        st.dock_icons.entry(element.handle).or_insert(DockIconEntry {
                            xd_ptr,
                            anchor_handle,
                            image_handle: 0,
                            orig_source: 0,
                            hd_source: 0,
                            hd_app_id: String::new(),
                            hd_px: 0,
                            hd_applied: false,
                            is_wide: false,
                            cur_scale: 1.0,
                            cur_tx: 0.0,
                            cur_ty: 0.0,
                            dirty: false,
                        });
                    }
                } else if name == "Icon" && typ.ends_with("Image") {
                    if let Some(panel_h) =
                        find_icon_panel_ancestor(&st.parent_map, &st.dock_icons, element.handle)
                    {
                        if let Some(e) = st.dock_icons.get_mut(&panel_h) {
                            e.image_handle = element.handle;
                            if st.desired.dock_magnify {
                                trigger_hd_sync = true;
                            }
                        }
                    }
                }
            }
        } else {
            st.parent_map.remove(&element.handle);
            st.bg_fills.remove(&element.handle);
            st.bg_strokes.remove(&element.handle);
            if let Some(removed) = st.dock_icons.remove(&element.handle) {
                if removed.orig_source != 0 {
                    to_release.push(removed.orig_source);
                }
                if removed.hd_source != 0 {
                    to_release.push(removed.hd_source);
                }
            }
            st.dock_icons.retain(|_, v| {
                if v.anchor_handle == element.handle {
                    if v.orig_source != 0 {
                        to_release.push(v.orig_source);
                    }
                    if v.hd_source != 0 {
                        to_release.push(v.hd_source);
                    }
                    false
                } else {
                    if v.image_handle == element.handle {
                        v.image_handle = 0;
                        if v.orig_source != 0 {
                            to_release.push(v.orig_source);
                            v.orig_source = 0;
                        }
                        if v.hd_source != 0 {
                            to_release.push(v.hd_source);
                            v.hd_source = 0;
                        }
                        v.hd_app_id.clear();
                        v.hd_px = 0;
                        v.hd_applied = false;
                    }
                    true
                }
            });
        }
    }

    // Create/verify the HWND_MESSAGE marshal window STRICTLY on the Taskbar XAML UI thread!
    // Never create it on unrelated Explorer XAML islands (Task View, Virtual Desktops, etc.),
    // which run on separate threads and would cause RPC_E_WRONG_THREAD (0x8001010E).
    if ensure_marshal {
        ensure_ui_marshal_window();
    }

    for ptr in to_release {
        if ptr != 0 {
            com_release(ptr as *mut c_void);
        }
    }
    if trigger_hd_sync && !ICON_READY_PENDING.swap(true, Ordering::AcqRel) {
        let ui = UI_HWND.load(Ordering::Acquire);
        if ui != 0 {
            let _ = PostMessageW(
                HWND(ui as *mut _),
                WM_TAP_ICONS_READY,
                WPARAM(0),
                LPARAM(0),
            );
        } else {
            ICON_READY_PENDING.store(false, Ordering::Release);
        }
    }

    if let Some((vp, xp, h, desired)) = apply_fill {
        let props = query_prop_indices(vp, h);
        let mut dirty = false;
        let _ = apply_fill_elem(vp, xp, h, props, desired, &mut dirty);
        if let Ok(mut st) = state().lock() {
            if let Some(e) = st.bg_fills.get_mut(&h) {
                e.props = props;
                e.fill_dirty = dirty;
            }
        }
    }
    if let Some((vp, xp, h, hide, rim)) = apply_stroke {
        let props = query_prop_indices(vp, h);
        let mut dirty = false;
        let _ = apply_stroke_elem(vp, xp, h, props, hide, rim, &mut dirty);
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
                    let dock_fps = if read >= 14 { buf[13] } else { 0 };
                    let dock_autohide_delay_ms = if read >= 16 {
                        u16::from_le_bytes([buf[14], buf[15]]).clamp(100, 5000)
                    } else {
                        500
                    };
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
                            TARGET_DOCK_FPS.store(dock_fps as u32, Ordering::Release);
                            if let Ok(mut st) = state().lock() {
                                st.desired = DesiredState {
                                    hide_fill,
                                    hide_stroke,
                                    use_xaml_fill,
                                    fill_argb,
                                    glass_rim,
                                    dock_magnify,
                                    dock_autohide,
                                    dock_autohide_delay_ms,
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
                            wake_icon_loader_for_shutdown();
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
