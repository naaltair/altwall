#![windows_subsystem = "windows"]

use altwall::core::config::{CropSpec, ItemPrefs, Settings, TaskbarConfig};
use altwall::core::library::{
    cached_media_aspect_ratio, classify_ext, generate_cropped_jpeg, scan_library, stable_id,
    MediaItem,
};
use altwall::core::memory::trim_working_set;
use altwall::core::paths::{format_bytes, AppPaths};
use altwall::core::startup::{
    backup_original_wallpaper, is_windows_11_backdrop_supported, restore_wallpaper_if_ours,
    set_fast_boot, to_wide,
};
use altwall::engine::player::{PlayRequest, PlayerHandle, PowerRules};
use altwall::engine::transcoder::{prepare_image_for_playback, prepare_video_for_playback};
use altwall::taskbar::controller::{
    apply_taskbar, detect_live_taskbar, restore_taskbar, set_active_wallpaper_source,
    shutdown_taskbar,
};
use altwall::ui::tray::create_tray;
use altwall::ui::window::ActiveUi;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tray_icon::menu::MenuEvent;
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, LPARAM, WPARAM,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, GetCurrentThread, OpenEventW, SetEvent, SetThreadPriority,
    WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE, THREAD_PRIORITY_BELOW_NORMAL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetSystemMetrics, IsWindowVisible, SendMessageTimeoutW, SMTO_ABORTIFHUNG,
    SM_CXSCREEN, SM_CYSCREEN, WM_NULL,
};

const MUTEX_NAME: &str = "Local\\altwall_SingleInstance_naaltair";
const SHOW_EVENT_NAME: &str = "Local\\altwall_ShowUI_naaltair";

#[derive(Debug)]
enum AppEvent {
    ShowUi,
    TogglePause,
    StopWallpaper,
    Quit,
    AutoStoppedByWindows,
    ApplyBootTaskbar,
    IpcMessage(String),
    LibraryScanned {
        items: Vec<MediaItem>,
        cache_size: String,
        live_taskbar: altwall::taskbar::controller::LiveTaskbarState,
    },
    LiveTaskbarReady(altwall::taskbar::controller::LiveTaskbarState),
    ApplyDone {
        id: String,
        ok: bool,
        err: Option<String>,
        cropped_thumb: Option<String>,
    },
}

#[derive(Serialize)]
struct UiStatePayload {
    settings: Settings,
    items: Vec<MediaItem>,
    active_id: Option<String>,
    last_active_id: Option<String>,
    paused: bool,
    live_taskbar: altwall::taskbar::controller::LiveTaskbarState,
    wallpaper_dir: String,
    wallpaper_dir_is_default: bool,
    app_dir: String,
    cache_size: String,
    screen_w: i32,
    screen_h: i32,
    native_glass: bool,
}

#[derive(Deserialize)]
struct IpcEnvelope {
    cmd: String,
    #[serde(default)]
    payload: serde_json::Value,
}

fn main() {
    let autostart = std::env::args().any(|a| a == "--autostart");

    // Enforce single instance: if altwall is already running, wake its UI and exit cleanly.
    let _mutex_guard = match acquire_single_instance() {
        Some(h) => h,
        None => {
            if !autostart {
                signal_existing_instance();
            }
            return;
        }
    };

    let paths = AppPaths::resolve();
    paths.ensure_dirs();
    let mut settings = Settings::load(&paths);
    let mut paused = false;

    // Detect genuine Windows cold boot (system booted < 2 minutes ago during --autostart)
    // so we NEVER fight Explorer/DWM/startup apps for CPU, SSD, GPU, and Explorer's UI thread!
    let is_cold_boot = autostart && unsafe { GetTickCount64() } < 120_000;

    // Sync Fast Boot registry entry if enabled
    if let Ok(exe) = std::env::current_exe() {
        if settings.fast_boot {
            set_fast_boot(true, &exe);
        }
    }

    let event_loop = EventLoopBuilder::<AppEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    // Listen for second-instance wake events on a tiny background thread
    spawn_wake_listener(proxy.clone());

    // Spawn 100% native Rust background playback engine (MFPlay + WIC/GDI)
    let rules = PowerRules {
        pause_fullscreen: settings.pause_fullscreen,
        pause_battery: settings.pause_battery,
        auto_stop_on_win_change: settings.auto_stop_on_win_change,
        instant_frame_on_shutdown: if settings.instant_frame && settings.fast_boot {
            Some(paths.instant_frame_jpg.clone())
        } else {
            None
        },
    };
    let proxy_stop = proxy.clone();
    let player = PlayerHandle::spawn(
        rules,
        Box::new(move || {
            let _ = proxy_stop.send_event(AppEvent::AutoStoppedByWindows);
        }),
    );

    // Build media lookup map (library scans run strictly asynchronously so the main UI thread NEVER freezes!)
    let media_map: Arc<Mutex<HashMap<String, PathBuf>>> = Arc::new(Mutex::new(HashMap::new()));
    let apply_gen: Arc<AtomicU64> = Arc::new(AtomicU64::new(0));
    let mut items: Vec<MediaItem> = Vec::new();
    let mut cached_size_str = format_bytes(0);
    let mut cached_live_tb = altwall::taskbar::controller::LiveTaskbarState {
        edge: "bottom".to_string(),
        align: "center".to_string(),
        auto_hide: false,
        system_light: false,
        widgets_active: false,
        tap_ready: true,
    };

    // Seed adaptive Auto Text Color with active wallpaper preview before applying taskbar!
    if settings.active_playing {
        if let Some(ref active_path) = settings.active_path {
            let p = PathBuf::from(active_path);
            if p.exists() {
                let id = stable_id(active_path);
                let prefs = settings.items.get(&id);
                let is_video = classify_ext(&p)
                    .map(|(k, _)| k == "video")
                    .unwrap_or(true);
                let preview = prefs
                    .and_then(|pr| pr.cropped_thumb.as_ref())
                    .map(|f| paths.thumb_cache_dir.join(f))
                    .filter(|cand| cand.exists())
                    .or_else(|| {
                        let base = paths.thumb_cache_dir.join(format!("t_{id}.jpg"));
                        if base.exists() { Some(base) } else { None }
                    })
                    .or_else(|| if !is_video { Some(p) } else { None });
                set_active_wallpaper_source(preview, is_video);
            }
        }
    }

    // Apply saved taskbar immediately on normal/warm launch; on cold Windows boot (--autostart
    // right after login), stagger until Explorer's XAML shell is responsive so boot NEVER lags!
    if settings.taskbar.enabled && !is_cold_boot {
        let prev_style = settings.taskbar.style.clone();
        let prev_max = settings.taskbar.maximized_style.clone();
        let prev_orig = settings.taskbar.orig_system_light;
        apply_taskbar(&mut settings.taskbar);
        if settings.taskbar.style != prev_style
            || settings.taskbar.maximized_style != prev_max
            || settings.taskbar.orig_system_light != prev_orig
        {
            settings.save(&paths);
        }
    }

    // Async startup orchestrator off the UI thread (0ms UI freeze & zero cold-boot choke!):
    // - On cold boot: waits until Shell_TrayWnd responds cleanly to WM_NULL + calm 3s grace window,
    //   gently attaches Taskbar/Dock first, then starts live wallpaper without scanning Collection,
    //   and defers SPI_SETDESKWALLPAPER restore by 12s so WM_SETTINGCHANGE never stalls logon!
    // - On silent warm --autostart: skips unneeded library scan until the user opens the UI window.
    // - On manual launch (!autostart): runs immediately with 0ms artificial delay.
    {
        let paths_bg = paths.clone();
        let settings_bg = settings.clone();
        let player_bg = player.clone();
        let proxy_bg = proxy.clone();
        thread::spawn(move || {
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }

            if is_cold_boot {
                wait_for_explorer_shell_ready(Duration::from_secs(12));
                // Calm grace window so Explorer XAML hydration, Defender, and other startup apps settle
                // (meanwhile Windows already displays Instant Frame seamlessly with 0% CPU/GPU!).
                thread::sleep(Duration::from_millis(3000));
                if settings_bg.taskbar.enabled {
                    let _ = proxy_bg.send_event(AppEvent::ApplyBootTaskbar);
                    thread::sleep(Duration::from_millis(1200));
                }
            }

            backup_original_wallpaper(&paths_bg);

            // Only scan full media library upfront when UI is actually opening (!autostart);
            // during silent --autostart, `get_state` scans lazily the instant the user opens ALTWALL!
            let scanned_opt = if !autostart {
                Some((
                    scan_library(&paths_bg, &settings_bg),
                    format_bytes(paths_bg.cache_size_bytes()),
                    detect_live_taskbar(),
                ))
            } else {
                None
            };

            if settings_bg.active_playing {
                if let Some(ref active_path) = settings_bg.active_path {
                    let p = PathBuf::from(active_path);
                    if p.exists() {
                        let id = stable_id(active_path);
                        let prefs = settings_bg.items.get(&id).cloned().unwrap_or_default();
                        let kind = classify_ext(&p)
                            .map(|(k, _)| k.to_string())
                            .unwrap_or_else(|| "video".to_string());
                        let screen_ar = current_screen_ar();
                        let src_ar = scanned_opt
                            .as_ref()
                            .and_then(|(items, _, _)| {
                                items
                                    .iter()
                                    .find(|x| x.id == id)
                                    .map(|x| (x.w as f32) / (x.h as f32).max(1.0))
                            })
                            .or_else(|| cached_media_aspect_ratio(&paths_bg, &p))
                            .unwrap_or(screen_ar);
                        let playable = if kind == "video" {
                            prepare_video_for_playback(
                                &paths_bg,
                                &p,
                                &prefs.crop,
                                prefs.chosen_h,
                                prefs.chosen_fps,
                                screen_ar,
                            )
                            .unwrap_or_else(|_| p.clone())
                        } else if kind == "image" {
                            prepare_image_for_playback(&paths_bg, &p, &prefs.crop, screen_ar)
                                .unwrap_or_else(|_| p.clone())
                        } else {
                            p.clone()
                        };
                        let backdrop_jpg = prefs
                            .cropped_thumb
                            .as_ref()
                            .map(|f| paths_bg.thumb_cache_dir.join(f))
                            .filter(|p| p.exists())
                            .or_else(|| {
                                let base = paths_bg.thumb_cache_dir.join(format!("t_{id}.jpg"));
                                if base.exists() { Some(base) } else { None }
                            });
                        let preview_for_tb = backdrop_jpg
                            .clone()
                            .or_else(|| if kind == "image" { Some(playable.clone()) } else { None });
                        set_active_wallpaper_source(preview_for_tb, kind == "video");
                        player_bg.play(PlayRequest {
                            path: playable,
                            kind: kind.clone(),
                            crop: if kind == "image" {
                                CropSpec::default()
                            } else {
                                prefs.crop
                            },
                            src_ar,
                            speed: settings_bg.active_speed,
                            volume: settings_bg.active_volume,
                            backdrop_jpg,
                        });

                        // Defer restoring native static wallpaper behind the live video so
                        // SPI_SETDESKWALLPAPER (SPIF_SENDCHANGE) NEVER broadcasts during Windows boot!
                        let paths_restore = paths_bg.clone();
                        let restore_delay = if is_cold_boot {
                            Duration::from_secs(12)
                        } else {
                            Duration::from_secs(2)
                        };
                        thread::spawn(move || {
                            unsafe {
                                let _ = SetThreadPriority(
                                    GetCurrentThread(),
                                    THREAD_PRIORITY_BELOW_NORMAL,
                                );
                            }
                            thread::sleep(restore_delay);
                            let _ = restore_wallpaper_if_ours(&paths_restore);
                        });
                    }
                }
            }

            if let Some((scanned, csz, ltb)) = scanned_opt {
                let _ = proxy_bg.send_event(AppEvent::LibraryScanned {
                    items: scanned,
                    cache_size: csz,
                    live_taskbar: ltb,
                });
            }
        });
    }

    // Create native system tray icon & menu
    let tray = create_tray().ok();
    let tray_open_id = tray.as_ref().map(|t| t.id_open.clone());
    let tray_pause_id = tray.as_ref().map(|t| t.id_pause.clone());
    let tray_stop_id = tray.as_ref().map(|t| t.id_stop.clone());
    let tray_quit_id = tray.as_ref().map(|t| t.id_quit.clone());

    let proxy_menu = proxy.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if Some(&event.id) == tray_open_id.as_ref() {
            let _ = proxy_menu.send_event(AppEvent::ShowUi);
        } else if Some(&event.id) == tray_pause_id.as_ref() {
            let _ = proxy_menu.send_event(AppEvent::TogglePause);
        } else if Some(&event.id) == tray_stop_id.as_ref() {
            let _ = proxy_menu.send_event(AppEvent::StopWallpaper);
        } else if Some(&event.id) == tray_quit_id.as_ref() {
            let _ = proxy_menu.send_event(AppEvent::Quit);
        }
    }));

    let proxy_tray = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            let _ = proxy_tray.send_event(AppEvent::ShowUi);
        }
    }));

    let mut active_ui: Option<ActiveUi> = None;

    // Open UI immediately unless launched silently at Windows boot (--autostart).
    // Note: Do NOT call trim_working_set() here — evicting working-set pages right as background
    // threads initialize causes thousands of startup page faults! Player trims gently once settled.
    if !autostart {
        let _ = proxy.send_event(AppEvent::ShowUi);
    }

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::UserEvent(app_ev) => match app_ev {
                AppEvent::ShowUi => {
                    if let Some(ref ui) = active_ui {
                        ui.window.set_minimized(false);
                        ui.window.set_visible(true);
                        ui.window.set_focus();
                    } else {
                        if items.is_empty() {
                            spawn_library_scan_async(&paths, &settings, &proxy);
                        }
                        let proxy_ipc = proxy.clone();
                        match ActiveUi::create(
                            target,
                            &paths,
                            &settings.theme,
                            settings.ui_scale,
                            media_map.clone(),
                            move |msg| {
                                let _ = proxy_ipc.send_event(AppEvent::IpcMessage(msg));
                            },
                        ) {
                            Ok(ui) => {
                                active_ui = Some(ui);
                            }
                            Err(_) => {}
                        }
                    }
                }
                AppEvent::TogglePause => {
                    if settings.active_playing {
                        paused = !paused;
                        player.set_paused(paused);
                        push_state(&active_ui, &paths, &settings, &items, paused, &cached_size_str, &cached_live_tb);
                    }
                }
                AppEvent::StopWallpaper => {
                    apply_gen.fetch_add(1, Ordering::SeqCst);
                    player.stop();
                    set_active_wallpaper_source(None, false);
                    settings.active_playing = false;
                    paused = false;
                    let paths_bg = paths.clone();
                    thread::spawn(move || {
                        let _ = restore_wallpaper_if_ours(&paths_bg);
                    });
                    settings.save(&paths);
                    push_state(&active_ui, &paths, &settings, &items, paused, &cached_size_str, &cached_live_tb);
                }
                AppEvent::AutoStoppedByWindows => {
                    set_active_wallpaper_source(None, false);
                    settings.active_playing = false;
                    paused = false;
                    settings.save(&paths);
                    push_state(&active_ui, &paths, &settings, &items, paused, &cached_size_str, &cached_live_tb);
                }
                AppEvent::ApplyBootTaskbar => {
                    if settings.taskbar.enabled {
                        let prev_style = settings.taskbar.style.clone();
                        let prev_max = settings.taskbar.maximized_style.clone();
                        let prev_orig = settings.taskbar.orig_system_light;
                        apply_taskbar(&mut settings.taskbar);
                        if settings.taskbar.style != prev_style
                            || settings.taskbar.maximized_style != prev_max
                            || settings.taskbar.orig_system_light != prev_orig
                        {
                            settings.save(&paths);
                        }
                    }
                }
                AppEvent::LibraryScanned {
                    items: scanned,
                    cache_size,
                    live_taskbar,
                } => {
                    items = scanned;
                    cached_size_str = cache_size;
                    cached_live_tb = live_taskbar;
                    sync_media_map(&media_map, &items);
                    push_state(&active_ui, &paths, &settings, &items, paused, &cached_size_str, &cached_live_tb);
                }
                AppEvent::LiveTaskbarReady(lt) => {
                    cached_live_tb = lt;
                    push_live_taskbar_val(&active_ui, &cached_live_tb);
                }
                AppEvent::Quit => {
                    apply_gen.fetch_add(1, Ordering::SeqCst);
                    active_ui = None;
                    player.shutdown();
                    let _ = restore_wallpaper_if_ours(&paths);
                    shutdown_taskbar(&settings.taskbar);
                    if settings.taskbar.orig_system_light.take().is_some() {
                        settings.save(&paths);
                    }
                    *control_flow = ControlFlow::Exit;
                }
                AppEvent::ApplyDone {
                    id,
                    ok,
                    err,
                    cropped_thumb,
                } => {
                    if ok {
                        if let Some(ct) = cropped_thumb {
                            let entry = settings.items.entry(id.clone()).or_default();
                            entry.cropped_thumb = Some(ct);
                            entry.applied = true;
                        }
                        settings.save(&paths);
                        spawn_library_scan_async(&paths, &settings, &proxy);
                    } else {
                        push_state(&active_ui, &paths, &settings, &items, paused, &cached_size_str, &cached_live_tb);
                    }
                    if let Some(ref ui) = active_ui {
                        let err_json = serde_json::to_string(&err).unwrap_or_else(|_| "null".into());
                        ui.eval_js(&format!(
                            "window.__onApplyDone && window.__onApplyDone({ok}, {err_json});"
                        ));
                    }
                }
                AppEvent::IpcMessage(raw) => {
                    if let Ok(env) = serde_json::from_str::<IpcEnvelope>(&raw) {
                        handle_ipc(
                            env,
                            &paths,
                            &mut settings,
                            &mut items,
                            &mut paused,
                            &cached_size_str,
                            &cached_live_tb,
                            &player,
                            &media_map,
                            &apply_gen,
                            &active_ui,
                            &proxy,
                        );
                    }
                }
            },
            Event::WindowEvent {
                event: WindowEvent::Focused(true),
                ..
            } => {
                spawn_live_taskbar_async(&proxy);
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if settings.close_to_tray {
                    // Destroy BOTH WebView2 and Window completely to drop background RAM to ~30-60 MB!
                    active_ui = None;
                    trim_working_set();
                    thread::spawn(|| {
                        thread::sleep(Duration::from_millis(650));
                        trim_working_set();
                    });
                } else {
                    apply_gen.fetch_add(1, Ordering::SeqCst);
                    active_ui = None;
                    player.shutdown();
                    let _ = restore_wallpaper_if_ours(&paths);
                    shutdown_taskbar(&settings.taskbar);
                    if settings.taskbar.orig_system_light.take().is_some() {
                        settings.save(&paths);
                    }
                    *control_flow = ControlFlow::Exit;
                }
            }
            _ => {}
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn handle_ipc(
    env: IpcEnvelope,
    paths: &AppPaths,
    settings: &mut Settings,
    items: &mut Vec<MediaItem>,
    paused: &mut bool,
    cached_size_str: &str,
    cached_live_tb: &altwall::taskbar::controller::LiveTaskbarState,
    player: &PlayerHandle,
    _media_map: &Arc<Mutex<HashMap<String, PathBuf>>>,
    apply_gen: &Arc<AtomicU64>,
    active_ui: &Option<ActiveUi>,
    proxy: &EventLoopProxy<AppEvent>,
) {
    let p = &env.payload;
    match env.cmd.as_str() {
        "get_state" => {
            // Immediately push cached state (0ms!) and refresh library + live taskbar asynchronously!
            push_state(active_ui, paths, settings, items, *paused, cached_size_str, cached_live_tb);
            spawn_library_scan_async(paths, settings, proxy);
        }
        "refresh_taskbar_env" => {
            spawn_live_taskbar_async(proxy);
        }
        "quick_play" => {
            if let Some(id) = p.get("id").and_then(|v| v.as_str()) {
                if let Some(it) = items.iter().find(|x| x.id == id).cloned() {
                    let prefs = settings.items.get(id).cloned().unwrap_or_default();
                    let speed = settings.active_speed;
                    let volume = settings.active_volume;
                    let active_path = it.path.clone();
                    let gen = apply_gen.fetch_add(1, Ordering::SeqCst) + 1;
                    launch_apply_async(
                        paths.clone(),
                        it,
                        prefs.crop,
                        prefs.chosen_h,
                        prefs.chosen_fps,
                        speed,
                        volume,
                        settings.instant_frame,
                        gen,
                        apply_gen.clone(),
                        player.clone(),
                        proxy.clone(),
                    );
                    settings.active_path = Some(active_path);
                    settings.active_playing = true;
                    *paused = false;
                    settings.save(paths);
                    push_state(active_ui, paths, settings, items, *paused, cached_size_str, cached_live_tb);
                }
            }
        }
        "apply_wallpaper" => {
            let id = p.get("id").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(it) = items.iter().find(|x| x.id == id).cloned() {
                let crop: CropSpec = p
                    .get("crop")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let chosen_h = p.get("chosen_h").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                let chosen_fps = p.get("chosen_fps").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                let speed = p.get("speed").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
                let volume = p.get("volume").and_then(|v| v.as_u64()).unwrap_or(0) as u8;

                let entry = settings.items.entry(id.to_string()).or_insert_with(ItemPrefs::default);
                entry.crop = crop.clone();
                entry.chosen_h = chosen_h;
                entry.chosen_fps = chosen_fps;
                entry.applied = true;

                settings.active_path = Some(it.path.clone());
                settings.active_playing = true;
                settings.active_speed = speed;
                settings.active_volume = volume;
                *paused = false;
                settings.save(paths);

                let gen = apply_gen.fetch_add(1, Ordering::SeqCst) + 1;
                launch_apply_async(
                    paths.clone(),
                    it,
                    crop,
                    chosen_h,
                    chosen_fps,
                    speed,
                    volume,
                    settings.instant_frame,
                    gen,
                    apply_gen.clone(),
                    player.clone(),
                    proxy.clone(),
                );
            } else {
                let _ = proxy.send_event(AppEvent::ApplyDone {
                    id: id.to_string(),
                    ok: false,
                    err: Some("File wallpaper tidak ditemukan di koleksi.".to_string()),
                    cropped_thumb: None,
                });
            }
        }
        "toggle_pause" => {
            if settings.active_playing {
                *paused = !*paused;
                player.set_paused(*paused);
                push_state(active_ui, paths, settings, items, *paused, cached_size_str, cached_live_tb);
            }
        }
        "stop_wallpaper" => {
            apply_gen.fetch_add(1, Ordering::SeqCst);
            player.stop();
            set_active_wallpaper_source(None, false);
            settings.active_playing = false;
            *paused = false;
            let paths_bg = paths.clone();
            thread::spawn(move || {
                let _ = restore_wallpaper_if_ours(&paths_bg);
            });
            settings.save(paths);
            push_state(active_ui, paths, settings, items, *paused, cached_size_str, cached_live_tb);
        }
        "set_wallpaper_enabled" => {
            let enabled = p.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
            if !enabled {
                apply_gen.fetch_add(1, Ordering::SeqCst);
                player.stop();
                set_active_wallpaper_source(None, false);
                settings.active_playing = false;
                *paused = false;
                let paths_bg = paths.clone();
                thread::spawn(move || {
                    let _ = restore_wallpaper_if_ours(&paths_bg);
                });
                settings.save(paths);
                push_state(active_ui, paths, settings, items, *paused, cached_size_str, cached_live_tb);
            } else {
                let target_it = settings
                    .active_path
                    .as_deref()
                    .map(stable_id)
                    .and_then(|id| items.iter().find(|x| x.id == id).cloned())
                    .or_else(|| items.first().cloned());
                if let Some(it) = target_it {
                    let prefs = settings.items.get(&it.id).cloned().unwrap_or_default();
                    let speed = settings.active_speed;
                    let volume = settings.active_volume;
                    let active_path = it.path.clone();
                    let gen = apply_gen.fetch_add(1, Ordering::SeqCst) + 1;
                    launch_apply_async(
                        paths.clone(),
                        it,
                        prefs.crop,
                        prefs.chosen_h,
                        prefs.chosen_fps,
                        speed,
                        volume,
                        settings.instant_frame,
                        gen,
                        apply_gen.clone(),
                        player.clone(),
                        proxy.clone(),
                    );
                    settings.active_path = Some(active_path);
                    settings.active_playing = true;
                    *paused = false;
                    settings.save(paths);
                }
                push_state(active_ui, paths, settings, items, *paused, cached_size_str, cached_live_tb);
            }
        }
        "set_speed" => {
            if let Some(s) = p.get("speed").and_then(|v| v.as_f64()) {
                settings.active_speed = (s as f32).clamp(0.25, 2.0);
                player.set_speed(settings.active_speed);
                settings.save(paths);
            }
        }
        "set_volume" => {
            if let Some(v) = p.get("volume").and_then(|v| v.as_u64()) {
                settings.active_volume = (v as u8).min(100);
                player.set_volume(settings.active_volume);
                settings.save(paths);
            }
        }
        "add_files" => {
            let picked = rfd::FileDialog::new()
                .set_title("Pilih Wallpaper (Video / GIF / Gambar)")
                .add_filter(
                    "Wallpaper Media",
                    &["mp4", "mkv", "mov", "wmv", "webm", "avi", "m4v", "gif", "png", "jpg", "jpeg", "webp", "bmp"],
                )
                .pick_files();
            if let Some(files) = picked {
                for f in files {
                    let s = f.to_string_lossy().to_string();
                    let id = stable_id(&s);
                    if let Some(pref) = settings.items.get_mut(&id) {
                        pref.hidden = false;
                    }
                    if !settings.extra_files.iter().any(|x| x.eq_ignore_ascii_case(&s)) {
                        settings.extra_files.push(s);
                    }
                }
                settings.save(paths);
                spawn_library_scan_async(paths, settings, proxy);
            }
        }
        "change_file" => {
            let picked = rfd::FileDialog::new()
                .set_title("Pilih Wallpaper (Video / GIF / Gambar)")
                .add_filter(
                    "Wallpaper Media",
                    &["mp4", "mkv", "mov", "wmv", "webm", "avi", "m4v", "gif", "png", "jpg", "jpeg", "webp", "bmp"],
                )
                .pick_file();
            if let Some(f) = picked {
                let s = f.to_string_lossy().to_string();
                let new_id = stable_id(&s);
                if let Some(pref) = settings.items.get_mut(&new_id) {
                    pref.hidden = false;
                }
                if !settings.extra_files.iter().any(|x| x.eq_ignore_ascii_case(&s)) {
                    settings.extra_files.push(s);
                }
                settings.save(paths);
                spawn_library_scan_async(paths, settings, proxy);
                if let Some(ref ui) = active_ui {
                    let id_json = serde_json::to_string(&new_id).unwrap_or_else(|_| "\"\"".into());
                    ui.eval_js(&format!(
                        "window.__onChangeFile && window.__onChangeFile({id_json});"
                    ));
                }
            }
        }
        "delete_item" => {
            if let Some(id) = p.get("id").and_then(|v| v.as_str()) {
                let entry = settings.items.entry(id.to_string()).or_default();
                entry.hidden = true;
                if let Some(it) = items.iter().find(|x| x.id == id) {
                    let path_low = it.path.to_lowercase();
                    settings
                        .extra_files
                        .retain(|x| x.to_lowercase() != path_low);
                    if settings
                        .active_path
                        .as_ref()
                        .map(|a| a.to_lowercase() == path_low)
                        .unwrap_or(false)
                    {
                        player.stop();
                        set_active_wallpaper_source(None, false);
                        settings.active_path = None;
                        settings.active_playing = false;
                        *paused = false;
                        let paths_bg = paths.clone();
                        thread::spawn(move || {
                            let _ = restore_wallpaper_if_ours(&paths_bg);
                        });
                    }
                }
                settings.save(paths);
                items.retain(|x| x.id != id);
                push_state(active_ui, paths, settings, items, *paused, cached_size_str, cached_live_tb);
                spawn_library_scan_async(paths, settings, proxy);
            }
        }
        "set_settings" => {
            if let Some(v) = p.get("language").and_then(|v| v.as_str()) {
                settings.language = v.to_string();
            }
            if let Some(v) = p.get("theme").and_then(|v| v.as_str()) {
                settings.theme = v.to_string();
                if let Some(ref ui) = active_ui {
                    ui.apply_theme(&settings.theme);
                }
            }
            if let Some(v) = p.get("glass_opacity").and_then(|v| v.as_u64()) {
                settings.glass_opacity = (v as u8).clamp(20, 90);
            }
            if let Some(v) = p.get("glass_texture").and_then(|v| v.as_str()) {
                if matches!(v, "realistic" | "natural" | "soft") {
                    settings.glass_texture = v.to_string();
                }
            }
            if let Some(v) = p.get("ui_scale").and_then(|v| v.as_u64()) {
                settings.ui_scale = (v as u16).clamp(75, 150);
                if let Some(ref ui) = active_ui {
                    ui.apply_scale(settings.ui_scale);
                }
            }
            let mut rules_changed = false;
            if let Some(v) = p.get("fast_boot").and_then(|v| v.as_bool()) {
                settings.fast_boot = v;
                if let Ok(exe) = std::env::current_exe() {
                    set_fast_boot(v, &exe);
                }
                rules_changed = true;
            }
            if let Some(v) = p.get("instant_frame").and_then(|v| v.as_bool()) {
                settings.instant_frame = v;
                rules_changed = true;
            }
            if let Some(v) = p.get("pause_fullscreen").and_then(|v| v.as_bool()) {
                settings.pause_fullscreen = v;
                rules_changed = true;
            }
            if let Some(v) = p.get("pause_battery").and_then(|v| v.as_bool()) {
                settings.pause_battery = v;
                rules_changed = true;
            }
            if let Some(v) = p.get("auto_stop_on_win_change").and_then(|v| v.as_bool()) {
                settings.auto_stop_on_win_change = v;
                rules_changed = true;
            }
            if let Some(v) = p.get("close_to_tray").and_then(|v| v.as_bool()) {
                settings.close_to_tray = v;
            }
            if rules_changed {
                player.update_rules(PowerRules {
                    pause_fullscreen: settings.pause_fullscreen,
                    pause_battery: settings.pause_battery,
                    auto_stop_on_win_change: settings.auto_stop_on_win_change,
                    instant_frame_on_shutdown: if settings.instant_frame && settings.fast_boot {
                        Some(paths.instant_frame_jpg.clone())
                    } else {
                        None
                    },
                });
            }
            settings.save(paths);
        }
        "set_taskbar" => {
            if let Ok(mut incoming) = serde_json::from_value::<TaskbarConfig>(p.clone()) {
                incoming.orig_auto_hide = settings.taskbar.orig_auto_hide;
                incoming.orig_system_light = settings.taskbar.orig_system_light;
                apply_taskbar(&mut incoming);
                let refresh_auto = incoming.enabled && incoming.text_color == "auto";
                settings.taskbar = incoming;
                settings.save(paths);
                if refresh_auto {
                    let pr = proxy.clone();
                    thread::spawn(move || {
                        thread::sleep(Duration::from_millis(450));
                        let ltb = detect_live_taskbar();
                        let _ = pr.send_event(AppEvent::LiveTaskbarReady(ltb));
                    });
                }
            }
        }
        "reset_taskbar" => {
            let old_tb = settings.taskbar.clone();
            thread::spawn(move || {
                restore_taskbar(&old_tb);
            });
            settings.taskbar = TaskbarConfig::default();
            settings.save(paths);
            push_state(active_ui, paths, settings, items, *paused, cached_size_str, cached_live_tb);
        }
        "change_folder" => {
            let cur_dir = settings.effective_wallpaper_dir(paths);
            let mut dlg = rfd::FileDialog::new().set_title("Pilih Folder Wallpaper");
            if cur_dir.exists() {
                dlg = dlg.set_directory(&cur_dir);
            }
            if let Some(dir) = dlg.pick_folder() {
                settings.wallpaper_dir = dir.to_string_lossy().to_string();
                settings.save(paths);
                spawn_library_scan_async(paths, settings, proxy);
            }
        }
        "open_folder" => {
            let dir = settings.effective_wallpaper_dir(paths);
            let _ = std::fs::create_dir_all(&dir);
            let _ = Command::new("explorer.exe").arg(&dir).spawn();
        }
        "open_app_dir" => {
            let _ = Command::new("explorer.exe").arg(&paths.root).spawn();
        }
        "clear_cache" => {
            paths.clear_media_and_thumb_cache();
            for pref in settings.items.values_mut() {
                if let Some(ref ct) = pref.cropped_thumb {
                    if !paths.thumb_cache_dir.join(ct).exists() {
                        pref.cropped_thumb = None;
                    }
                }
            }
            settings.save(paths);
            spawn_library_scan_async(paths, settings, proxy);
        }
        "reset_settings" => {
            let old_tb = settings.taskbar.clone();
            thread::spawn(move || {
                restore_taskbar(&old_tb);
            });
            let keep_dir = settings.wallpaper_dir.clone();
            let keep_active = settings.active_path.clone();
            let keep_playing = settings.active_playing;
            *settings = Settings::default();
            settings.wallpaper_dir = keep_dir;
            settings.active_path = keep_active;
            settings.active_playing = keep_playing;
            if let Ok(exe) = std::env::current_exe() {
                set_fast_boot(settings.fast_boot, &exe);
            }
            if let Some(ref ui) = active_ui {
                ui.apply_theme(&settings.theme);
                ui.apply_scale(settings.ui_scale);
            }
            player.update_rules(PowerRules {
                pause_fullscreen: settings.pause_fullscreen,
                pause_battery: settings.pause_battery,
                auto_stop_on_win_change: settings.auto_stop_on_win_change,
                instant_frame_on_shutdown: if settings.instant_frame && settings.fast_boot {
                    Some(paths.instant_frame_jpg.clone())
                } else {
                    None
                },
            });
            settings.save(paths);
            push_state(active_ui, paths, settings, items, *paused, cached_size_str, cached_live_tb);
            spawn_library_scan_async(paths, settings, proxy);
        }
        "open_url" => {
            if let Some(url) = p.get("url").and_then(|v| v.as_str()) {
                if url.starts_with("https://") || url.starts_with("http://") {
                    let _ = Command::new("cmd.exe").args(["/C", "start", "", url]).spawn();
                }
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn launch_apply_async(
    paths: AppPaths,
    item: MediaItem,
    crop: CropSpec,
    chosen_h: u32,
    chosen_fps: u32,
    speed: f32,
    volume: u8,
    instant_frame: bool,
    gen: u64,
    apply_gen: Arc<AtomicU64>,
    player: PlayerHandle,
    proxy: EventLoopProxy<AppEvent>,
) {
    let screen_ar = current_screen_ar();
    let src_ar = (item.w as f32) / (item.h as f32).max(1.0);
    thread::spawn(move || {
        let src_path = PathBuf::from(&item.path);

        // 1. Generate cropped thumbnail matching exact screen_fill_rect (Active, Collection, Taskbar, Instant Frame)
        let base_thumb = paths.thumb_cache_dir.join(format!("t_{}.jpg", item.id));
        let crop_hash = stable_id(&format!(
            "{}|{}|{}|{:.3}|{:.3}|{:.3}|{:.3}|{:.3}|{:.3}|{:.3}",
            item.id, crop.mode, crop.ratio, crop.zoom, crop.cx, crop.cy, crop.x, crop.y, crop.w, crop.h
        ));
        let cropped_thumb_name = format!("c_{}_{}.jpg", item.id, crop_hash);
        let cropped_thumb_disk = paths.thumb_cache_dir.join(&cropped_thumb_name);

        let frame_src = if item.kind == "image" {
            src_path.as_path()
        } else {
            base_thumb.as_path()
        };
        let cropped_thumb_ok = if frame_src.exists() {
            generate_cropped_jpeg(frame_src, &crop, screen_ar, &cropped_thumb_disk).is_ok()
        } else {
            false
        };

        if apply_gen.load(Ordering::SeqCst) != gen {
            return;
        }

        // 2. Desktop target (only target — clean & fast)
        let mut res: Result<(), String> = Ok(());
        // Prepare Instant Frame JPEG on disk ONLY (applied automatically on Windows shutdown/reboot via WM_ENDSESSION,
        // NEVER overwriting the user's real static wallpaper while running so Quit / End-Task leaves zero frozen frame!).
        if instant_frame {
            let f = if cropped_thumb_ok {
                &cropped_thumb_disk
            } else {
                &base_thumb
            };
            if f.exists() && f != &paths.instant_frame_jpg {
                let _ = std::fs::copy(f, &paths.instant_frame_jpg);
            }
        }

        let playable = if item.kind == "video" {
            prepare_video_for_playback(&paths, &src_path, &crop, chosen_h, chosen_fps, screen_ar)
        } else if item.kind == "image" {
            prepare_image_for_playback(&paths, &src_path, &crop, screen_ar)
        } else {
            Ok(src_path.clone())
        };

        if apply_gen.load(Ordering::SeqCst) != gen {
            return;
        }

        match playable {
            Ok(final_path) => {
                let backdrop_jpg = if cropped_thumb_ok {
                    Some(cropped_thumb_disk.clone())
                } else if base_thumb.exists() {
                    Some(base_thumb.clone())
                } else {
                    None
                };
                let preview_for_tb = backdrop_jpg
                    .clone()
                    .or_else(|| if item.kind == "image" { Some(final_path.clone()) } else { None });
                set_active_wallpaper_source(preview_for_tb, item.kind == "video");
                player.play(PlayRequest {
                    path: final_path,
                    kind: item.kind.clone(),
                    crop: if item.kind == "image" {
                        CropSpec::default()
                    } else {
                        crop
                    },
                    src_ar,
                    speed,
                    volume,
                    backdrop_jpg,
                });
            }
            Err(e) => {
                res = Err(e);
            }
        }

        if apply_gen.load(Ordering::SeqCst) == gen {
            let _ = proxy.send_event(AppEvent::ApplyDone {
                id: item.id,
                ok: res.is_ok(),
                err: res.err(),
                cropped_thumb: if cropped_thumb_ok {
                    Some(cropped_thumb_name)
                } else {
                    None
                },
            });
        }
    });
}

fn spawn_library_scan_async(
    paths: &AppPaths,
    settings: &Settings,
    proxy: &EventLoopProxy<AppEvent>,
) {
    let p = paths.clone();
    let s = settings.clone();
    let pr = proxy.clone();
    thread::spawn(move || {
        let scanned = scan_library(&p, &s);
        let csz = format_bytes(p.cache_size_bytes());
        let ltb = detect_live_taskbar();
        let _ = pr.send_event(AppEvent::LibraryScanned {
            items: scanned,
            cache_size: csz,
            live_taskbar: ltb,
        });
    });
}

fn spawn_live_taskbar_async(proxy: &EventLoopProxy<AppEvent>) {
    let pr = proxy.clone();
    thread::spawn(move || {
        let ltb = detect_live_taskbar();
        let _ = pr.send_event(AppEvent::LiveTaskbarReady(ltb));
    });
}

fn push_live_taskbar_val(
    active_ui: &Option<ActiveUi>,
    lt: &altwall::taskbar::controller::LiveTaskbarState,
) {
    let Some(ref ui) = active_ui else {
        return;
    };
    if let Ok(json) = serde_json::to_string(lt) {
        ui.eval_js(&format!(
            "window.__onLiveTaskbar && window.__onLiveTaskbar({json});"
        ));
    }
}

fn push_state(
    active_ui: &Option<ActiveUi>,
    paths: &AppPaths,
    settings: &Settings,
    items: &[MediaItem],
    paused: bool,
    cache_size: &str,
    live_taskbar: &altwall::taskbar::controller::LiveTaskbarState,
) {
    let Some(ref ui) = active_ui else {
        return;
    };
    let last_active_id = settings
        .active_path
        .as_deref()
        .map(stable_id)
        .filter(|id| items.iter().any(|x| x.id == *id));
    let active_id = if settings.active_playing {
        last_active_id.clone()
    } else {
        None
    };
    let (sw, sh) = current_screen_dims();
    let payload = UiStatePayload {
        settings: settings.clone(),
        items: items.to_vec(),
        active_id,
        last_active_id,
        paused,
        live_taskbar: live_taskbar.clone(),
        wallpaper_dir: settings
            .effective_wallpaper_dir(paths)
            .to_string_lossy()
            .to_string(),
        wallpaper_dir_is_default: settings.is_default_wallpaper_dir(paths),
        app_dir: paths.root.to_string_lossy().to_string(),
        cache_size: cache_size.to_string(),
        screen_w: sw,
        screen_h: sh,
        native_glass: is_windows_11_backdrop_supported(),
    };
    if let Ok(json) = serde_json::to_string(&payload) {
        ui.eval_js(&format!(
            "window.__onRustState && window.__onRustState({json});"
        ));
    }
}

fn sync_media_map(map: &Arc<Mutex<HashMap<String, PathBuf>>>, items: &[MediaItem]) {
    if let Ok(mut g) = map.lock() {
        g.clear();
        for it in items {
            g.insert(it.id.clone(), PathBuf::from(&it.path));
        }
    }
}

fn current_screen_dims() -> (i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_CXSCREEN).max(640),
            GetSystemMetrics(SM_CYSCREEN).max(480),
        )
    }
}

fn current_screen_ar() -> f32 {
    let (w, h) = current_screen_dims();
    (w as f32) / (h as f32)
}

/// Waits gently until Windows Explorer's `Shell_TrayWnd` exists, is visible, and responds to
/// `WM_NULL` within 150ms — ensuring we never inject XAML TAP or run UIA into a cold-booting shell.
fn wait_for_explorer_shell_ready(max_wait: Duration) {
    let start = std::time::Instant::now();
    let cls = to_wide("Shell_TrayWnd");
    while start.elapsed() < max_wait {
        let ready = unsafe {
            if let Ok(hwnd) = FindWindowW(PCWSTR(cls.as_ptr()), PCWSTR::null()) {
                if !hwnd.0.is_null() && IsWindowVisible(hwnd).as_bool() {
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
                } else {
                    false
                }
            } else {
                false
            }
        };
        if ready {
            return;
        }
        thread::sleep(Duration::from_millis(300));
    }
}

fn acquire_single_instance() -> Option<HANDLE> {
    unsafe {
        let name = to_wide(MUTEX_NAME);
        let h = CreateMutexW(None, true, PCWSTR(name.as_ptr())).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(h);
            return None;
        }
        Some(h)
    }
}

fn signal_existing_instance() {
    unsafe {
        let name = to_wide(SHOW_EVENT_NAME);
        if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) {
            let _ = SetEvent(ev);
            let _ = CloseHandle(ev);
        }
    }
}

fn spawn_wake_listener(proxy: EventLoopProxy<AppEvent>) {
    thread::spawn(move || unsafe {
        let name = to_wide(SHOW_EVENT_NAME);
        if let Ok(ev) = CreateEventW(None, false, false, PCWSTR(name.as_ptr())) {
            loop {
                let res = WaitForSingleObject(ev, INFINITE);
                if res.0 == 0 {
                    let _ = proxy.send_event(AppEvent::ShowUi);
                } else {
                    break;
                }
            }
        }
    });
}
