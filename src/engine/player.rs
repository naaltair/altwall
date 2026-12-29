use crate::core::config::CropSpec;
use crate::core::memory::trim_working_set;
use crate::core::startup::{get_current_windows_wallpaper, set_windows_wallpaper, to_wide};
use crate::engine::desktop::{attach_to_desktop, ensure_desktop_attached, DesktopTarget};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{implement, PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::{GENERIC_READ, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, FillRect, GetMonitorInfoW, GetStockObject, InvalidateRect,
    MonitorFromWindow, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLACK_BRUSH,
    DIB_RGB_COLORS, HBRUSH, MONITORINFO, MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::Media::MediaFoundation::{
    IMFPMediaPlayer, IMFPMediaPlayerCallback, IMFPMediaPlayerCallback_Impl, MFPCreateMediaPlayer,
    MFVideoARMode_None, MFVideoNormalizedRect, MFP_CREATION_OPTIONS, MFP_EVENT_HEADER,
    MFP_EVENT_TYPE_ERROR, MFP_EVENT_TYPE_MEDIAITEM_SET, MFP_EVENT_TYPE_PLAY,
    MFP_EVENT_TYPE_PLAYBACK_ENDED, MFP_EVENT_TYPE_POSITION_SET, MFP_MEDIAPLAYER_STATE_EMPTY,
    MFP_MEDIAPLAYER_STATE_PAUSED, MFP_MEDIAPLAYER_STATE_PLAYING, MFP_MEDIAPLAYER_STATE_SHUTDOWN,
    MFP_MEDIAPLAYER_STATE_STOPPED, MFP_POSITIONTYPE_100NS,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClassNameW,
    GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, KillTimer, PostMessageW,
    PostQuitMessage, RegisterClassExW, SetTimer, ShowWindow, TranslateMessage, CS_HREDRAW,
    CS_VREDRAW, GWL_EXSTYLE, GWL_STYLE, HTTRANSPARENT, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE,
    SW_SHOWNOACTIVATE, WM_APP, WM_ENDSESSION, WM_ERASEBKGND, WM_NCHITTEST, WM_PAINT,
    WM_QUERYENDSESSION, WM_SIZE, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP, WS_THICKFRAME,
};

const WM_PLAYER_CMD: u32 = WM_APP + 42;
const WM_MFP_EVENT: u32 = WM_APP + 43;
const TIMER_WATCHDOG: usize = 1;
const TIMER_GIF: usize = 2;
const TIMER_RAM_TRIM: usize = 3;
const TIMER_LOOP: usize = 4;

#[derive(Clone, Debug)]
pub struct PlayRequest {
    pub path: PathBuf,
    pub kind: String, // "video" | "gif" | "image"
    pub crop: CropSpec,
    pub src_ar: f32,
    pub speed: f32,
    pub volume: u8,
    pub backdrop_jpg: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct PowerRules {
    pub pause_fullscreen: bool,
    pub pause_battery: bool,
    pub auto_stop_on_win_change: bool,
    pub instant_frame_on_shutdown: Option<PathBuf>,
}

#[derive(Debug)]
enum PlayerCmd {
    Play(PlayRequest),
    SetPaused(bool),
    Stop,
    SetVolume(u8),
    SetSpeed(f32),
    UpdateRules(PowerRules),
    Shutdown(Sender<()>),
}

#[derive(Clone)]
pub struct PlayerHandle {
    tx: Sender<PlayerCmd>,
    hwnd: Arc<Mutex<isize>>,
    on_auto_stop: Arc<Mutex<Option<Box<dyn Fn() + Send + Sync>>>>,
}

impl PlayerHandle {
    pub fn spawn(rules: PowerRules, on_auto_stop: Box<dyn Fn() + Send + Sync>) -> Self {
        let (tx, rx) = mpsc::channel::<PlayerCmd>();
        let hwnd_slot = Arc::new(Mutex::new(0isize));
        let hwnd_clone = hwnd_slot.clone();
        let cb_slot: Arc<Mutex<Option<Box<dyn Fn() + Send + Sync>>>> =
            Arc::new(Mutex::new(Some(on_auto_stop)));
        let cb_clone = cb_slot.clone();

        let (ready_tx, ready_rx) = mpsc::channel::<()>();

        thread::Builder::new()
            .name("altwall-engine".to_string())
            .spawn(move || {
                run_engine_thread(rx, hwnd_clone, rules, cb_clone, ready_tx);
            })
            .expect("Failed to spawn altwall engine thread");

        let _ = ready_rx.recv();
        Self {
            tx,
            hwnd: hwnd_slot,
            on_auto_stop: cb_slot,
        }
    }

    fn send(&self, cmd: PlayerCmd) {
        let _ = self.tx.send(cmd);
        if let Ok(h) = self.hwnd.lock() {
            if *h != 0 {
                unsafe {
                    let _ = PostMessageW(HWND(*h as *mut _), WM_PLAYER_CMD, WPARAM(0), LPARAM(0));
                }
            }
        }
    }

    pub fn play(&self, req: PlayRequest) {
        self.send(PlayerCmd::Play(req));
    }
    pub fn set_paused(&self, paused: bool) {
        self.send(PlayerCmd::SetPaused(paused));
    }
    pub fn stop(&self) {
        self.send(PlayerCmd::Stop);
    }
    pub fn set_volume(&self, vol: u8) {
        self.send(PlayerCmd::SetVolume(vol));
    }
    pub fn set_speed(&self, speed: f32) {
        self.send(PlayerCmd::SetSpeed(speed));
    }
    pub fn update_rules(&self, rules: PowerRules) {
        self.send(PlayerCmd::UpdateRules(rules));
    }
    pub fn shutdown(&self) {
        if let Ok(mut g) = self.on_auto_stop.lock() {
            *g = None;
        }
        let (done_tx, done_rx) = mpsc::channel();
        self.send(PlayerCmd::Shutdown(done_tx));
        let _ = done_rx.recv_timeout(Duration::from_millis(800));
    }
}

struct GifFrame {
    width: u32,
    height: u32,
    delay_ms: u32,
    bgra: Vec<u8>,
}

enum ActiveBackend {
    None,
    Video {
        path: PathBuf,
        player: IMFPMediaPlayer,
        duration_100ns: i64,
        src_rect: MFVideoNormalizedRect,
        backdrop: Option<GifFrame>,
        last_seek_at: Option<Instant>,
        last_pos_100ns: i64,
        stall_ticks: u32,
    },
    ImageOrGif {
        frames: Vec<GifFrame>,
        cur_idx: usize,
        crop: CropSpec,
    },
}

struct EngineState {
    hwnd: HWND,
    rx: Receiver<PlayerCmd>,
    desktop: Option<DesktopTarget>,
    backend: ActiveBackend,
    last_req: Option<PlayRequest>,
    last_recover_at: Option<Instant>,
    watchdog_count: u32,
    user_paused: bool,
    auto_paused: bool,
    volume: u8,
    speed: f32,
    rules: PowerRules,
    last_win_wall: Option<PathBuf>,
    on_auto_stop: Arc<Mutex<Option<Box<dyn Fn() + Send + Sync>>>>,
}

thread_local! {
    static ENGINE: RefCell<Option<EngineState>> = const { RefCell::new(None) };
}

#[implement(IMFPMediaPlayerCallback)]
struct MfpCallback {
    hwnd_raw: isize,
}

impl IMFPMediaPlayerCallback_Impl for MfpCallback_Impl {
    fn OnMediaPlayerEvent(&self, peventheader: *const MFP_EVENT_HEADER) {
        if peventheader.is_null() {
            return;
        }
        unsafe {
            let etype = (*peventheader).eEventType.0 as usize;
            let _ = PostMessageW(
                HWND(self.hwnd_raw as *mut _),
                WM_MFP_EVENT,
                WPARAM(etype),
                LPARAM(0),
            );
        }
    }
}

fn run_engine_thread(
    rx: Receiver<PlayerCmd>,
    hwnd_slot: Arc<Mutex<isize>>,
    rules: PowerRules,
    on_auto_stop: Arc<Mutex<Option<Box<dyn Fn() + Send + Sync>>>>,
    ready_tx: Sender<()>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let cls_name = to_wide("altwallDesktopHost");

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(host_wnd_proc),
            hInstance: hinst.into(),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            lpszClassName: PCWSTR(cls_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let w = GetSystemMetrics(SM_CXSCREEN).max(640);
        let h = GetSystemMetrics(SM_CYSCREEN).max(480);

        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            PCWSTR(cls_name.as_ptr()),
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            w,
            h,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .expect("Failed to create desktop host window");

        if let Ok(mut g) = hwnd_slot.lock() {
            *g = hwnd.0 as isize;
        }

        let state = EngineState {
            hwnd,
            rx,
            desktop: None,
            backend: ActiveBackend::None,
            last_req: None,
            last_recover_at: None,
            watchdog_count: 0,
            user_paused: false,
            auto_paused: false,
            volume: 0,
            speed: 1.0,
            rules,
            last_win_wall: get_current_windows_wallpaper(),
            on_auto_stop,
        };
        ENGINE.with(|cell| *cell.borrow_mut() = Some(state));

        let _ = SetTimer(hwnd, TIMER_WATCHDOG, 500, None);
        let _ = ready_tx.send(());

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let mut final_players = Vec::new();
        ENGINE.with(|cell| {
            if let Some(mut st) = cell.borrow_mut().take() {
                stop_backend(&mut st, &mut final_players);
            }
        });
        for p in final_players {
            let _ = p.Stop();
            let _ = p.Shutdown();
        }
        let _ = DestroyWindow(hwnd);
    }
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_PLAYER_CMD => {
            let mut to_shutdown: Vec<IMFPMediaPlayer> = Vec::new();
            let reentered = ENGINE.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        process_commands(st, &mut to_shutdown);
                    }
                    false
                } else {
                    true
                }
            });
            // Shutdown old IMFPMediaPlayer instances strictly OUTSIDE the ENGINE RefCell borrow
            // so synchronous COM messages to host_wnd_proc can NEVER panic or deadlock!
            for p in to_shutdown {
                let _ = p.Stop();
                let _ = p.Shutdown();
            }
            if reentered {
                let _ = PostMessageW(hwnd, WM_PLAYER_CMD, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_MFP_EVENT => {
            let mut to_shutdown: Vec<IMFPMediaPlayer> = Vec::new();
            let reentered = ENGINE.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        handle_mfp_event(st, wparam.0 as i32, &mut to_shutdown);
                    }
                    false
                } else {
                    true
                }
            });
            for p in to_shutdown {
                let _ = p.Stop();
                let _ = p.Shutdown();
            }
            if reentered {
                let _ = PostMessageW(hwnd, WM_MFP_EVENT, wparam, lparam);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            let mut to_shutdown: Vec<IMFPMediaPlayer> = Vec::new();
            ENGINE.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        match wparam.0 {
                            TIMER_WATCHDOG => watchdog_tick(st, &mut to_shutdown),
                            TIMER_GIF => advance_gif_frame(st),
                            TIMER_LOOP => seamless_loop_tick(st),
                            TIMER_RAM_TRIM => {
                                let _ = KillTimer(st.hwnd, TIMER_RAM_TRIM);
                                // Drop decoded static backdrop bitmap once video is actively playing to save 8-33 MB RAM!
                                if let ActiveBackend::Video { ref mut backdrop, .. } = st.backend {
                                    *backdrop = None;
                                }
                                trim_working_set();
                            }
                            _ => {}
                        }
                    }
                }
            });
            for p in to_shutdown {
                let _ = p.Stop();
                let _ = p.Shutdown();
            }
            LRESULT(0)
        }
        WM_SIZE => {
            ENGINE.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        if let ActiveBackend::Video {
                            ref player,
                            src_rect,
                            ..
                        } = st.backend
                        {
                            let _ = player.SetAspectRatioMode(MFVideoARMode_None.0 as u32);
                            let _ = player.SetVideoSourceRect(&src_rect);
                            let _ = player.UpdateVideo();
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => {
            // Only apply Instant Frame as Windows' static wallpaper right when Windows shuts down/reboots
            // (so boot has zero black flash, while normal Quit OR Task Manager End-Task NEVER leaves a frozen frame!).
            if wparam.0 != 0 {
                ENGINE.with(|cell| {
                    if let Ok(guard) = cell.try_borrow() {
                        if let Some(st) = guard.as_ref() {
                            if !matches!(st.backend, ActiveBackend::None) {
                                if let Some(ref f) = st.rules.instant_frame_on_shutdown {
                                    if f.exists() {
                                        let _ = set_windows_wallpaper(f);
                                    }
                                }
                            }
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            ENGINE.with(|cell| {
                if let Ok(guard) = cell.try_borrow() {
                    if let Some(st) = guard.as_ref() {
                        match &st.backend {
                            ActiveBackend::Video {
                                player, backdrop, ..
                            } => {
                                if let Some(frame) = backdrop {
                                    paint_bgra_frame(hdc, hwnd, frame, &CropSpec::default());
                                }
                                let _ = player.UpdateVideo();
                            }
                            ActiveBackend::ImageOrGif {
                                frames,
                                cur_idx,
                                crop,
                            } => {
                                if let Some(frame) = frames.get(*cur_idx) {
                                    paint_bgra_frame(hdc, hwnd, frame, crop);
                                }
                            }
                            ActiveBackend::None => {
                                let mut rc = RECT::default();
                                let _ = GetWindowRect(hwnd, &mut rc);
                                let local = RECT {
                                    left: 0,
                                    top: 0,
                                    right: rc.right - rc.left,
                                    bottom: rc.bottom - rc.top,
                                };
                                let _ = FillRect(hdc, &local, HBRUSH(GetStockObject(BLACK_BRUSH).0));
                            }
                        }
                    }
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn process_commands(st: &mut EngineState, to_shutdown: &mut Vec<IMFPMediaPlayer>) {
    while let Ok(cmd) = st.rx.try_recv() {
        match cmd {
            PlayerCmd::Play(req) => {
                start_playback(st, req, to_shutdown);
            }
            PlayerCmd::SetPaused(p) => {
                st.user_paused = p;
                sync_pause_state(st);
            }
            PlayerCmd::Stop => {
                st.last_req = None;
                stop_backend(st, to_shutdown);
                unsafe {
                    let _ = ShowWindow(st.hwnd, SW_HIDE);
                }
                trim_working_set();
            }
            PlayerCmd::SetVolume(v) => {
                st.volume = v.min(100);
                if let ActiveBackend::Video { ref player, .. } = st.backend {
                    unsafe {
                        let _ = player.SetMute(st.volume == 0);
                        let _ = player.SetVolume((st.volume as f32) / 100.0);
                    }
                }
            }
            PlayerCmd::SetSpeed(s) => {
                st.speed = s.clamp(0.25, 2.0);
                if let ActiveBackend::Video { ref player, .. } = st.backend {
                    unsafe {
                        let _ = player.SetRate(st.speed);
                        // Prevent SetRate from accidentally resuming a paused video!
                        if st.user_paused || st.auto_paused {
                            let _ = KillTimer(st.hwnd, TIMER_LOOP);
                            let _ = player.Pause();
                        }
                    }
                }
            }
            PlayerCmd::UpdateRules(r) => {
                st.rules = r;
                watchdog_tick(st, to_shutdown);
            }
            PlayerCmd::Shutdown(done_tx) => {
                st.last_req = None;
                stop_backend(st, to_shutdown);
                unsafe {
                    let _ = ShowWindow(st.hwnd, SW_HIDE);
                    PostQuitMessage(0);
                }
                let _ = done_tx.send(());
            }
        }
    }
}

fn stop_backend(st: &mut EngineState, to_shutdown: &mut Vec<IMFPMediaPlayer>) {
    unsafe {
        let _ = KillTimer(st.hwnd, TIMER_GIF);
        let _ = KillTimer(st.hwnd, TIMER_LOOP);
    }
    if let ActiveBackend::Video { player, .. } =
        std::mem::replace(&mut st.backend, ActiveBackend::None)
    {
        to_shutdown.push(player);
    }
}

fn compute_video_source_rect(hwnd: HWND, crop: &CropSpec, src_ar: f32) -> MFVideoNormalizedRect {
    let mut rc = RECT::default();
    let (dst_w, dst_h) = unsafe {
        if GetWindowRect(hwnd, &mut rc).is_ok() {
            ((rc.right - rc.left).max(1), (rc.bottom - rc.top).max(1))
        } else {
            (
                GetSystemMetrics(SM_CXSCREEN).max(640),
                GetSystemMetrics(SM_CYSCREEN).max(480),
            )
        }
    };
    let screen_ar = (dst_w as f32) / (dst_h as f32).max(1.0);
    let (nx, ny, nrw, nrh) = crop.screen_fill_rect(src_ar.max(0.1), screen_ar);
    let left = nx.clamp(0.0, 0.98);
    let top = ny.clamp(0.0, 0.98);
    let right = (nx + nrw).clamp(left + 0.02, 1.0);
    let bottom = (ny + nrh).clamp(top + 0.02, 1.0);
    MFVideoNormalizedRect {
        left,
        top,
        right,
        bottom,
    }
}

fn start_playback(
    st: &mut EngineState,
    req: PlayRequest,
    to_shutdown: &mut Vec<IMFPMediaPlayer>,
) {
    st.last_req = Some(req.clone());

    // Fast-path: if the exact same video file is already playing, update GPU crop/speed/volume live (0ms)!
    if req.kind == "video" {
        let same_video = matches!(&st.backend, ActiveBackend::Video { path, .. } if *path == req.path);
        if same_video {
            let new_rect = compute_video_source_rect(st.hwnd, &req.crop, req.src_ar);
            let new_backdrop = req
                .backdrop_jpg
                .as_deref()
                .and_then(|p| decode_wic_frames(p).ok())
                .and_then(|mut v| if v.is_empty() { None } else { Some(v.remove(0)) });
            st.user_paused = false;
            st.auto_paused = should_auto_pause_now(&st.rules);
            st.volume = req.volume.min(100);
            st.speed = req.speed.clamp(0.25, 2.0);
            if let Some(w) = get_current_windows_wallpaper() {
                st.last_win_wall = Some(w);
            }
            if let ActiveBackend::Video {
                ref player,
                ref mut src_rect,
                ref mut backdrop,
                ref mut stall_ticks,
                ..
            } = st.backend
            {
                *src_rect = new_rect;
                *stall_ticks = 0;
                if new_backdrop.is_some() {
                    *backdrop = new_backdrop;
                }
                let (target, _) = ensure_desktop_attached(st.hwnd, st.desktop);
                st.desktop = target;
                unsafe {
                    let _ = player.SetAspectRatioMode(MFVideoARMode_None.0 as u32);
                    let _ = player.SetVideoSourceRect(src_rect);
                    let _ = player.SetMute(st.volume == 0);
                    let _ = player.SetVolume((st.volume as f32) / 100.0);
                    let _ = player.SetRate(st.speed);
                    if st.auto_paused {
                        let _ = KillTimer(st.hwnd, TIMER_LOOP);
                        let _ = player.Pause();
                    } else {
                        let _ = player.Play();
                        let _ = SetTimer(st.hwnd, TIMER_LOOP, 75, None);
                    }
                    let _ = player.UpdateVideo();
                    let _ = SetTimer(st.hwnd, TIMER_RAM_TRIM, 1800, None);
                    let _ = InvalidateRect(st.hwnd, None, false);
                }
                return;
            }
        }
    }

    stop_backend(st, to_shutdown);
    st.user_paused = false;
    st.auto_paused = should_auto_pause_now(&st.rules);
    st.volume = req.volume.min(100);
    st.speed = req.speed.clamp(0.25, 2.0);
    if let Some(w) = get_current_windows_wallpaper() {
        st.last_win_wall = Some(w);
    }

    // Ensure embedded behind desktop icons (Win 10 & Win 11 24H2/26H2+)
    st.desktop = attach_to_desktop(st.hwnd);
    unsafe {
        let _ = ShowWindow(st.hwnd, SW_SHOWNOACTIVATE);
    }

    if req.kind == "video" {
        let src_rect = compute_video_source_rect(st.hwnd, &req.crop, req.src_ar);
        let backdrop = req
            .backdrop_jpg
            .as_deref()
            .and_then(|p| decode_wic_frames(p).ok())
            .and_then(|mut v| if v.is_empty() { None } else { Some(v.remove(0)) });

        let cb: IMFPMediaPlayerCallback = MfpCallback {
            hwnd_raw: st.hwnd.0 as isize,
        }
        .into();
        let wide = to_wide(&req.path.to_string_lossy());
        let mut player_opt: Option<IMFPMediaPlayer> = None;
        let hr = unsafe {
            MFPCreateMediaPlayer(
                PCWSTR(wide.as_ptr()),
                false,
                MFP_CREATION_OPTIONS(0),
                &cb,
                st.hwnd,
                Some(&mut player_opt),
            )
        };
        if hr.is_ok() {
            if let Some(player) = player_opt {
                unsafe {
                    let _ = player.SetAspectRatioMode(MFVideoARMode_None.0 as u32);
                    let _ = player.SetVideoSourceRect(&src_rect);
                    let _ = player.SetMute(st.volume == 0);
                    let _ = player.SetVolume((st.volume as f32) / 100.0);
                    let _ = player.SetRate(st.speed);
                    if !st.auto_paused {
                        let _ = player.Play();
                        let _ = SetTimer(st.hwnd, TIMER_LOOP, 75, None);
                    }
                    let _ = SetTimer(st.hwnd, TIMER_RAM_TRIM, 1800, None);
                }
                st.backend = ActiveBackend::Video {
                    path: req.path,
                    player,
                    duration_100ns: 0,
                    src_rect,
                    backdrop,
                    last_seek_at: None,
                    last_pos_100ns: -1,
                    stall_ticks: 0,
                };
                unsafe {
                    let _ = InvalidateRect(st.hwnd, None, false);
                }
            }
        }
    } else {
        // Pure native WIC + GDI image / animated GIF renderer (0 browser processes, ~10-25 MB RAM!)
        if let Ok(frames) = decode_wic_frames(&req.path) {
            if !frames.is_empty() {
                let first_delay = frames[0].delay_ms.max(20);
                let is_anim = frames.len() > 1;
                st.backend = ActiveBackend::ImageOrGif {
                    frames,
                    cur_idx: 0,
                    crop: req.crop,
                };
                unsafe {
                    let _ = InvalidateRect(st.hwnd, None, false);
                    if is_anim {
                        let _ = SetTimer(st.hwnd, TIMER_GIF, first_delay, None);
                    }
                    let _ = SetTimer(st.hwnd, TIMER_RAM_TRIM, 600, None);
                }
            }
        }
    }
}

fn pv_to_i64(pv: &PROPVARIANT) -> Option<i64> {
    i64::try_from(pv)
        .ok()
        .or_else(|| u64::try_from(pv).ok().map(|v| v as i64))
}

/// Pre-EOF seamless loop monitor (~30Hz): seeks back to 0 ~110ms BEFORE the final frame drains,
/// keeping EVR continuously in Playing state so the desktop NEVER blinks black on loop!
/// Debounced by 450ms so overlapping async SetPosition(0) calls can NEVER stall MFPlay.
fn seamless_loop_tick(st: &mut EngineState) {
    if st.user_paused || st.auto_paused {
        return;
    }
    if let ActiveBackend::Video {
        ref player,
        ref mut duration_100ns,
        ref mut last_seek_at,
        ref mut last_pos_100ns,
        ref mut stall_ticks,
        ..
    } = st.backend
    {
        if let Some(t) = *last_seek_at {
            if t.elapsed() < Duration::from_millis(900) {
                return;
            }
        }
        unsafe {
            if *duration_100ns <= 0 {
                if let Ok(pv) = player.GetDuration(&MFP_POSITIONTYPE_100NS) {
                    if let Some(d) = pv_to_i64(&pv) {
                        if d > 0 {
                            *duration_100ns = d;
                        }
                    }
                }
            }
            let dur = *duration_100ns;
            let lead = (1_800_000.0 * st.speed.max(1.0)) as i64;
            if dur > lead * 3 {
                if let Ok(pv) = player.GetPosition(&MFP_POSITIONTYPE_100NS) {
                    if let Some(pos) = pv_to_i64(&pv) {
                        if pos >= dur - lead {
                            let zero = PROPVARIANT::from(0i64);
                            let _ = player.SetPosition(&MFP_POSITIONTYPE_100NS, &zero);
                            *last_seek_at = Some(Instant::now());
                            *last_pos_100ns = 0;
                            *stall_ticks = 0;
                        }
                    }
                }
            }
        }
    }
}

fn recover_video_playback(st: &mut EngineState, to_shutdown: &mut Vec<IMFPMediaPlayer>) {
    if st.user_paused || st.auto_paused {
        return;
    }
    if let Some(t) = st.last_recover_at {
        if t.elapsed() < Duration::from_secs(5) {
            return;
        }
    }
    let Some(mut req) = st.last_req.clone() else {
        return;
    };
    if !req.path.exists() {
        return;
    }
    st.last_recover_at = Some(Instant::now());
    req.volume = st.volume;
    req.speed = st.speed;
    // Destroy the stalled/errored IMFPMediaPlayer cleanly outside RefCell borrow and recreate pipeline
    stop_backend(st, to_shutdown);
    start_playback(st, req, to_shutdown);
}

fn handle_mfp_event(
    st: &mut EngineState,
    event_type: i32,
    to_shutdown: &mut Vec<IMFPMediaPlayer>,
) {
    if event_type == MFP_EVENT_TYPE_ERROR.0 {
        recover_video_playback(st, to_shutdown);
        return;
    }

    if let ActiveBackend::Video {
        ref player,
        ref mut duration_100ns,
        src_rect,
        ref mut last_seek_at,
        ref mut stall_ticks,
        ..
    } = st.backend
    {
        unsafe {
            if event_type == MFP_EVENT_TYPE_MEDIAITEM_SET.0 {
                if let Ok(pv) = player.GetDuration(&MFP_POSITIONTYPE_100NS) {
                    if let Some(d) = pv_to_i64(&pv) {
                        *duration_100ns = d;
                    }
                }
                *last_seek_at = None;
                *stall_ticks = 0;
                let _ = player.SetAspectRatioMode(MFVideoARMode_None.0 as u32);
                let _ = player.SetVideoSourceRect(&src_rect);
                let _ = player.SetMute(st.volume == 0);
                let _ = player.SetVolume((st.volume as f32) / 100.0);
                let _ = player.SetRate(st.speed);
                if st.user_paused || st.auto_paused {
                    let _ = KillTimer(st.hwnd, TIMER_LOOP);
                    let _ = player.Pause();
                } else {
                    let _ = player.Play();
                    let _ = SetTimer(st.hwnd, TIMER_LOOP, 75, None);
                }
                let _ = player.UpdateVideo();
            } else if event_type == MFP_EVENT_TYPE_PLAY.0 {
                *stall_ticks = 0;
                let _ = player.SetAspectRatioMode(MFVideoARMode_None.0 as u32);
                let _ = player.SetVideoSourceRect(&src_rect);
                // If Pause arrived while an async Play() was already in flight, enforce Pause immediately!
                if st.user_paused || st.auto_paused {
                    let _ = KillTimer(st.hwnd, TIMER_LOOP);
                    let _ = player.Pause();
                }
                let _ = player.UpdateVideo();
            } else if event_type == MFP_EVENT_TYPE_POSITION_SET.0 {
                *stall_ticks = 0;
                let _ = player.SetAspectRatioMode(MFVideoARMode_None.0 as u32);
                let _ = player.SetVideoSourceRect(&src_rect);
                if st.user_paused || st.auto_paused {
                    let _ = KillTimer(st.hwnd, TIMER_LOOP);
                    let _ = player.Pause();
                } else if let Ok(state) = player.GetState() {
                    if state != MFP_MEDIAPLAYER_STATE_PLAYING {
                        let _ = player.SetRate(st.speed);
                        let _ = player.Play();
                    }
                }
                let _ = player.UpdateVideo();
            } else if event_type == MFP_EVENT_TYPE_PLAYBACK_ENDED.0 {
                // Safety-net loop if a clip reaches EOF between timer ticks
                let zero = PROPVARIANT::from(0i64);
                let _ = player.SetPosition(&MFP_POSITIONTYPE_100NS, &zero);
                *last_seek_at = Some(Instant::now());
                *stall_ticks = 0;
                let _ = player.SetAspectRatioMode(MFVideoARMode_None.0 as u32);
                let _ = player.SetVideoSourceRect(&src_rect);
                let _ = player.SetRate(st.speed);
                if !st.user_paused && !st.auto_paused {
                    let _ = player.Play();
                    let _ = SetTimer(st.hwnd, TIMER_LOOP, 75, None);
                }
                let _ = player.UpdateVideo();
            }
        }
    }
}

fn sync_pause_state(st: &mut EngineState) {
    let should_pause = st.user_paused || st.auto_paused;
    match &mut st.backend {
        ActiveBackend::Video {
            player,
            src_rect,
            last_seek_at,
            last_pos_100ns,
            stall_ticks,
            ..
        } => unsafe {
            *stall_ticks = 0;
            *last_pos_100ns = -1;
            if should_pause {
                let _ = KillTimer(st.hwnd, TIMER_LOOP);
                let _ = player.Pause();
                let _ = player.UpdateVideo();
            } else {
                *last_seek_at = None;
                // Ensure clean resume even if MFPlay transitioned to Stopped while paused
                if let Ok(state) = player.GetState() {
                    if state == MFP_MEDIAPLAYER_STATE_STOPPED {
                        let zero = PROPVARIANT::from(0i64);
                        let _ = player.SetPosition(&MFP_POSITIONTYPE_100NS, &zero);
                        *last_seek_at = Some(Instant::now());
                    }
                }
                let _ = player.SetAspectRatioMode(MFVideoARMode_None.0 as u32);
                let _ = player.SetVideoSourceRect(src_rect);
                let _ = player.SetRate(st.speed);
                let _ = player.Play();
                let _ = player.UpdateVideo();
                let _ = SetTimer(st.hwnd, TIMER_LOOP, 75, None);
            }
        },
        ActiveBackend::ImageOrGif { frames, cur_idx, .. } => unsafe {
            if should_pause || frames.len() <= 1 {
                let _ = KillTimer(st.hwnd, TIMER_GIF);
            } else {
                let delay = frames.get(*cur_idx).map(|f| f.delay_ms).unwrap_or(60);
                let _ = SetTimer(st.hwnd, TIMER_GIF, delay.max(20), None);
            }
        },
        ActiveBackend::None => {}
    }
}

fn advance_gif_frame(st: &mut EngineState) {
    if st.user_paused || st.auto_paused {
        return;
    }
    if let ActiveBackend::ImageOrGif {
        ref frames,
        ref mut cur_idx,
        ..
    } = st.backend
    {
        if frames.len() <= 1 {
            return;
        }
        *cur_idx = (*cur_idx + 1) % frames.len();
        let next_delay = ((frames[*cur_idx].delay_ms as f32) / st.speed.max(0.25))
            .round()
            .clamp(16.0, 2000.0) as u32;
        unsafe {
            let _ = InvalidateRect(st.hwnd, None, false);
            let _ = SetTimer(st.hwnd, TIMER_GIF, next_delay, None);
        }
    }
}

fn watchdog_tick(st: &mut EngineState, to_shutdown: &mut Vec<IMFPMediaPlayer>) {
    if matches!(st.backend, ActiveBackend::None) {
        return;
    }
    st.watchdog_count = st.watchdog_count.wrapping_add(1);

    // 1. Auto-stop if user manually changed Windows wallpaper outside altwall (checked every 2s to save CPU)
    if st.rules.auto_stop_on_win_change && st.watchdog_count % 4 == 0 {
        if let Some(cur_wall) = get_current_windows_wallpaper() {
            if st.last_win_wall.is_none() {
                st.last_win_wall = Some(cur_wall);
            } else if st.last_win_wall.as_ref() != Some(&cur_wall) {
                let s = cur_wall.to_string_lossy().to_lowercase();
                let is_ours_or_cache = s.contains("instant_frame")
                    || s.contains("altwall")
                    || s.contains("transcodedwallpaper");
                st.last_win_wall = Some(cur_wall);
                if !is_ours_or_cache {
                    st.last_req = None;
                    stop_backend(st, to_shutdown);
                    unsafe {
                        let _ = ShowWindow(st.hwnd, SW_HIDE);
                    }
                    if let Ok(g) = st.on_auto_stop.lock() {
                        if let Some(cb) = g.as_ref() {
                            cb();
                        }
                    }
                    return;
                }
            }
        }
    }

    // 2. Keep host window cleanly attached behind desktop icons (checked every 2s)
    if st.watchdog_count % 4 == 2 {
        let (target, reattached) = ensure_desktop_attached(st.hwnd, st.desktop);
        st.desktop = target;
        if reattached {
            if let ActiveBackend::Video {
                ref player,
                ref mut src_rect,
                ..
            } = st.backend
            {
                if let Some(ref req) = st.last_req {
                    *src_rect = compute_video_source_rect(st.hwnd, &req.crop, req.src_ar);
                }
                unsafe {
                    let _ = player.SetAspectRatioMode(MFVideoARMode_None.0 as u32);
                    let _ = player.SetVideoSourceRect(src_rect);
                    let _ = player.UpdateVideo();
                    let _ = InvalidateRect(st.hwnd, None, false);
                }
            } else {
                unsafe {
                    let _ = InvalidateRect(st.hwnd, None, false);
                }
            }
        }
    }

    // 3. Auto-pause on battery & fullscreen app
    let need_pause = should_auto_pause_now(&st.rules);
    if need_pause != st.auto_paused {
        st.auto_paused = need_pause;
        sync_pause_state(st);
        return;
    }

    // 4. Enforce Pause if user_paused or auto_paused is true (catches any async Play/Seek race!)
    if st.user_paused || st.auto_paused {
        if let ActiveBackend::Video { ref player, .. } = st.backend {
            if let Ok(state) = unsafe { player.GetState() } {
                if state == MFP_MEDIAPLAYER_STATE_PLAYING {
                    unsafe {
                        let _ = KillTimer(st.hwnd, TIMER_LOOP);
                        let _ = player.Pause();
                        let _ = player.UpdateVideo();
                    }
                }
            }
        }
        return;
    }

    // 5. Self-healing video playback monitor: recovers from stuck Pause/Stop, D3D surface loss, or silent decoder stalls
    {
        let mut need_sync = false;
        let mut need_nudge = false;
        let mut need_recover = false;

        if let ActiveBackend::Video {
            ref player,
            duration_100ns,
            ref mut last_pos_100ns,
            ref mut stall_ticks,
            ..
        } = st.backend
        {
            match unsafe { player.GetState() } {
                Ok(state)
                    if state == MFP_MEDIAPLAYER_STATE_PAUSED
                        || state == MFP_MEDIAPLAYER_STATE_STOPPED =>
                {
                    need_sync = true;
                }
                Ok(state)
                    if state == MFP_MEDIAPLAYER_STATE_EMPTY
                        || state == MFP_MEDIAPLAYER_STATE_SHUTDOWN =>
                {
                    need_recover = true;
                }
                Ok(_) => {
                    if let Ok(pv) = unsafe { player.GetPosition(&MFP_POSITIONTYPE_100NS) } {
                        if let Some(pos) = pv_to_i64(&pv) {
                            if pos != *last_pos_100ns {
                                *last_pos_100ns = pos;
                                *stall_ticks = 0;
                            } else if duration_100ns > 0 {
                                *stall_ticks += 1;
                                if *stall_ticks == 8 {
                                    need_nudge = true;
                                } else if *stall_ticks >= 14 {
                                    *stall_ticks = 0;
                                    need_recover = true;
                                }
                            }
                        }
                    }
                }
                Err(_) => {
                    need_recover = true;
                }
            }
        }

        if need_recover {
            recover_video_playback(st, to_shutdown);
        } else if need_sync {
            sync_pause_state(st);
        } else if need_nudge {
            if let ActiveBackend::Video {
                ref player,
                src_rect,
                ref mut last_seek_at,
                ..
            } = st.backend
            {
                unsafe {
                    let zero = PROPVARIANT::from(0i64);
                    let _ = player.SetPosition(&MFP_POSITIONTYPE_100NS, &zero);
                    *last_seek_at = Some(Instant::now());
                    let _ = player.SetAspectRatioMode(MFVideoARMode_None.0 as u32);
                    let _ = player.SetVideoSourceRect(&src_rect);
                    let _ = player.SetRate(st.speed);
                    let _ = player.Play();
                    let _ = player.UpdateVideo();
                    let _ = SetTimer(st.hwnd, TIMER_LOOP, 75, None);
                }
            }
        }
    }
}

fn should_auto_pause_now(rules: &PowerRules) -> bool {
    if rules.pause_battery && is_on_battery() {
        return true;
    }
    if rules.pause_fullscreen && is_foreground_fullscreen() {
        return true;
    }
    false
}

fn is_on_battery() -> bool {
    unsafe {
        let mut sps = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut sps).is_ok() {
            return sps.ACLineStatus == 0;
        }
        false
    }
}

fn is_foreground_fullscreen() -> bool {
    const DWMWA_EXTENDED_FRAME_BOUNDS: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(9);
    const DWMWA_CLOAKED: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(14);

    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || !IsWindowVisible(fg).as_bool() || IsIconic(fg).as_bool() {
            return false;
        }
        // Ignore our own app window & tool/overlay windows
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == GetCurrentProcessId() {
            return false;
        }
        let ex = GetWindowLongW(fg, GWL_EXSTYLE) as u32;
        if (ex & WS_EX_TOOLWINDOW.0) != 0 {
            return false;
        }
        // Ignore cloaked UWP background windows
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
        // Ignore Windows Desktop, Taskbar, Start Menu, XAML Islands & Shell overlays
        let mut cls = [0u16; 128];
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

        // Fast OS-level check for DirectX / Vulkan exclusive fullscreen games
        if let Ok(quns) = SHQueryUserNotificationState() {
            if quns == QUNS_RUNNING_D3D_FULL_SCREEN {
                return true;
            }
            if quns == QUNS_BUSY && !IsZoomed(fg).as_bool() {
                return true;
            }
        }

        // Measure TRUE visible bounds (excluding invisible Win11 -8px shadow borders!)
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

        let hmon = MonitorFromWindow(fg, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return false;
        }
        let mon = mi.rcMonitor;
        let work = mi.rcWork;

        // Must cover the ENTIRE monitor (2px tolerance for borderless fullscreen / DWM rounding),
        // NOT merely a normal maximized window stopping at rcWork.bottom!
        let covers_full_monitor = rc.left <= mon.left + 2
            && rc.top <= mon.top + 2
            && rc.right >= mon.right - 2
            && rc.bottom >= mon.bottom - 2;
        if !covers_full_monitor {
            return false;
        }
        // A normal maximized app stretched to full monitor height by Auto-Hide Dock still has
        // IsZoomed + caption/frame — never misclassify it as an exclusive fullscreen game!
        let style = GetWindowLongW(fg, GWL_STYLE) as u32;
        let has_frame = (style & WS_CAPTION.0) == WS_CAPTION.0 || (style & WS_THICKFRAME.0) != 0;
        if IsZoomed(fg).as_bool() && has_frame {
            return false;
        }
        if work == mon && (IsZoomed(fg).as_bool() || has_frame) {
            return false;
        }
        true
    }
}

fn decode_wic_frames(path: &Path) -> Result<Vec<GifFrame>, String> {
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WIC: {e}"))?;
        let wide = to_wide(&path.to_string_lossy());
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .map_err(|e| format!("Decoder: {e}"))?;

        let count = decoder.GetFrameCount().unwrap_or(1).min(300);
        let mut frames = Vec::with_capacity(count as usize);

        for i in 0..count {
            let frame = decoder.GetFrame(i).map_err(|e| format!("Frame {i}: {e}"))?;
            let conv = factory
                .CreateFormatConverter()
                .map_err(|e| format!("Conv: {e}"))?;
            conv.Initialize(
                &frame,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(|e| format!("Conv init: {e}"))?;

            let mut w = 0u32;
            let mut h = 0u32;
            conv.GetSize(&mut w, &mut h).map_err(|e| format!("Size: {e}"))?;
            let stride = w * 4;
            let mut bgra = vec![0u8; (stride * h) as usize];
            conv.CopyPixels(std::ptr::null(), stride, &mut bgra)
                .map_err(|e| format!("CopyPixels: {e}"))?;

            // Read GIF frame delay if present (10ms units -> ms), default 60ms
            let mut delay_ms = 60u32;
            if count > 1 {
                if let Ok(meta) = frame.GetMetadataQueryReader() {
                    let q = to_wide("/grctlext/Delay");
                    let mut val = PROPVARIANT::default();
                    if meta.GetMetadataByName(PCWSTR(q.as_ptr()), &mut val).is_ok() {
                        if let Ok(cs) = u16::try_from(&val) {
                            let ms = (cs as u32) * 10;
                            if ms >= 16 {
                                delay_ms = ms;
                            }
                        }
                    }
                }
            }

            frames.push(GifFrame {
                width: w,
                height: h,
                delay_ms,
                bgra,
            });
        }
        Ok(frames)
    }
}

unsafe fn paint_bgra_frame(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    hwnd: HWND,
    frame: &GifFrame,
    crop: &CropSpec,
) {
    let mut rc = RECT::default();
    let _ = GetWindowRect(hwnd, &mut rc);
    let dst_w = (rc.right - rc.left).max(1);
    let dst_h = (rc.bottom - rc.top).max(1);

    let src_ar = (frame.width as f32) / (frame.height as f32).max(1.0);
    let screen_ar = (dst_w as f32) / (dst_h as f32);
    let (nx, ny, nrw, nrh) = crop.screen_fill_rect(src_ar, screen_ar);

    let sx = ((nx * frame.width as f32).round() as i32).clamp(0, frame.width as i32 - 1);
    let sy = ((ny * frame.height as f32).round() as i32).clamp(0, frame.height as i32 - 1);
    let sw = ((nrw * frame.width as f32).round() as i32).clamp(1, frame.width as i32 - sx);
    let sh = ((nrh * frame.height as f32).round() as i32).clamp(1, frame.height as i32 - sy);

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: frame.width as i32,
            biHeight: -(frame.height as i32), // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let _ = StretchDIBits(
        hdc,
        0,
        0,
        dst_w,
        dst_h,
        sx,
        sy,
        sw,
        sh,
        Some(frame.bgra.as_ptr() as *const _),
        &bmi,
        DIB_RGB_COLORS,
        SRCCOPY,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    unsafe extern "system" fn test_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    #[test]
    fn mfplay_accepts_source_rect_crop_live() {
        let sample = Path::new(r"D:\Penyimpanan\WallpaperLive\serious-girl.3840x2160.mp4");
        if !sample.exists() {
            return;
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let cls = to_wide("altwallTestMfpCropWnd");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(test_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(cls.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(cls.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                -4000,
                -4000,
                640,
                360,
                HWND::default(),
                None,
                hinst,
                None,
            )
            .expect("create test hwnd");

            let wide = to_wide(&sample.to_string_lossy());
            let mut player_opt: Option<IMFPMediaPlayer> = None;
            MFPCreateMediaPlayer(
                PCWSTR(wide.as_ptr()),
                false,
                MFP_CREATION_OPTIONS(0),
                None,
                hwnd,
                Some(&mut player_opt),
            )
            .expect("MFPCreateMediaPlayer");
            let player = player_opt.expect("player Some");

            // Wait briefly pumping messages for MFPlay item load
            let start = Instant::now();
            let mut msg = MSG::default();
            let mut got_dur = false;
            while start.elapsed() < Duration::from_secs(3) {
                while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                    &mut msg,
                    HWND::default(),
                    0,
                    0,
                    windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
                )
                .as_bool()
                {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if player.GetDuration(&MFP_POSITIONTYPE_100NS).is_ok() {
                    got_dur = true;
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
            assert!(got_dur, "MFPlay did not load media item within 3s");

            let ar_res = player.SetAspectRatioMode(MFVideoARMode_None.0 as u32);
            let want = MFVideoNormalizedRect {
                left: 0.408,
                top: 0.204,
                right: 1.0,
                bottom: 0.796,
            };
            let rect_res = player.SetVideoSourceRect(&want);
            let got = player.GetVideoSourceRect();
            let got_ar = player.GetAspectRatioMode();
            println!(
                "MFPlay live test -> SetAspectRatioMode={ar_res:?} got_ar={got_ar:?} SetVideoSourceRect={rect_res:?} got={got:?}"
            );
            let _ = player.Shutdown();
            let _ = DestroyWindow(hwnd);

            assert!(ar_res.is_ok(), "SetAspectRatioMode failed: {ar_res:?}");
            assert!(rect_res.is_ok(), "SetVideoSourceRect failed: {rect_res:?}");
            let r = got.expect("GetVideoSourceRect");
            assert!((r.left - want.left).abs() < 0.01);
            assert!((r.top - want.top).abs() < 0.01);
            assert!((r.right - want.right).abs() < 0.01);
            assert!((r.bottom - want.bottom).abs() < 0.01);
        }
    }

    #[test]
    fn mfplay_pause_and_resume_live_at_1_5x() {
        let sample = Path::new(r"D:\Penyimpanan\WallpaperLive\samurai-girl-rainfall.3840x2160.mp4");
        if !sample.exists() {
            return;
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let cls = to_wide("altwallTestMfpPauseWnd");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(test_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(cls.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(cls.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                -4000,
                -4000,
                640,
                360,
                HWND::default(),
                None,
                hinst,
                None,
            )
            .expect("create test hwnd");

            let wide = to_wide(&sample.to_string_lossy());
            let mut player_opt: Option<IMFPMediaPlayer> = None;
            MFPCreateMediaPlayer(
                PCWSTR(wide.as_ptr()),
                false,
                MFP_CREATION_OPTIONS(0),
                None,
                hwnd,
                Some(&mut player_opt),
            )
            .expect("MFPCreateMediaPlayer");
            let player = player_opt.expect("player Some");

            let pump = |ms: u64| {
                let t0 = Instant::now();
                let mut msg = MSG::default();
                while t0.elapsed() < Duration::from_millis(ms) {
                    while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                        &mut msg,
                        HWND::default(),
                        0,
                        0,
                        windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
                    )
                    .as_bool()
                    {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    thread::sleep(Duration::from_millis(15));
                }
            };

            pump(800);
            let r_rate = player.SetRate(1.5);
            let r_play = player.Play();
            pump(700);
            let st_play = player.GetState();
            let pos_play1 = player.GetPosition(&MFP_POSITIONTYPE_100NS).ok().and_then(|v| pv_to_i64(&v));
            pump(400);
            let pos_play2 = player.GetPosition(&MFP_POSITIONTYPE_100NS).ok().and_then(|v| pv_to_i64(&v));

            let r_pause = player.Pause();
            pump(300);
            let st_pause = player.GetState();
            let pos_pause1 = player.GetPosition(&MFP_POSITIONTYPE_100NS).ok().and_then(|v| pv_to_i64(&v));
            pump(600);
            let pos_pause2 = player.GetPosition(&MFP_POSITIONTYPE_100NS).ok().and_then(|v| pv_to_i64(&v));

            let r_res_rate = player.SetRate(1.5);
            let r_resume = player.Play();
            pump(400);
            let st_res = player.GetState();
            let pos_res1 = player.GetPosition(&MFP_POSITIONTYPE_100NS).ok().and_then(|v| pv_to_i64(&v));
            pump(500);
            let pos_res2 = player.GetPosition(&MFP_POSITIONTYPE_100NS).ok().and_then(|v| pv_to_i64(&v));

            println!(
                "PAUSE_TEST: rate={r_rate:?} play={r_play:?} st_play={st_play:?} p1={pos_play1:?} p2={pos_play2:?} | pause={r_pause:?} st_pause={st_pause:?} pp1={pos_pause1:?} pp2={pos_pause2:?} | res_rate={r_res_rate:?} res={r_resume:?} st_res={st_res:?} pr1={pos_res1:?} pr2={pos_res2:?}"
            );

            let _ = player.Stop();
            let _ = player.Shutdown();
            let _ = DestroyWindow(hwnd);

            assert!(r_pause.is_ok(), "Pause failed: {r_pause:?}");
            assert_eq!(st_pause.ok(), Some(MFP_MEDIAPLAYER_STATE_PAUSED));
            assert_eq!(pos_pause1, pos_pause2, "Video kept advancing while paused!");
            assert!(pos_res2.unwrap_or(0) > pos_res1.unwrap_or(0), "Video did not resume after Pause!");
        }
    }
}
