#![windows_subsystem = "windows"]

use altwall::core::config::Settings;
use altwall::core::paths::AppPaths;
use altwall::core::startup::{remove_fast_boot_task, restore_wallpaper_if_ours, to_wide};
use altwall::taskbar::controller::shutdown_taskbar;
use std::cell::{Cell, RefCell};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint,
    FillRect, GetDC, GetDeviceCaps, ReleaseDC, RoundRect, SelectObject, SetBkMode, SetTextColor,
    CLEARTYPE_QUALITY, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_LEFT, DT_SINGLELINE,
    DT_VCENTER, DT_WORDBREAK, FF_SWISS, FW_BOLD, FW_NORMAL, FW_SEMIBOLD, HBRUSH, HDC, HFONT,
    HGDIOBJ, LOGPIXELSX, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::DRAWITEMSTRUCT;
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetMessageW, GetSystemMetrics, LoadCursorW, LoadIconW, MessageBoxW, PostQuitMessage,
    RegisterClassExW, SendMessageW, ShowWindow, TranslateMessage, BM_GETCHECK, BM_SETCHECK,
    BS_AUTOCHECKBOX, BS_OWNERDRAW, CS_HREDRAW, CS_VREDRAW, HMENU, IDC_ARROW, MB_ICONINFORMATION,
    MB_OK, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_COMMAND,
    WM_CREATE, WM_CTLCOLORBTN, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DRAWITEM, WM_PAINT, WM_SETFONT,
    WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DWMWA_USE_IMMERSIVE_DARK_MODE: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(20);
const ID_CHK_DATA: usize = 101;
const ID_BTN_CANCEL: usize = 102;
const ID_BTN_UNINSTALL: usize = 103;
const BST_CHECKED: usize = 1;
const ODS_SELECTED_BIT: u32 = 0x0001;

const CLIENT_W: i32 = 456;
const CLIENT_H: i32 = 236;

thread_local! {
    static DPI: Cell<i32> = const { Cell::new(96) };
    static CHK_HWND: Cell<isize> = const { Cell::new(0) };
    static BG_BRUSH: Cell<isize> = const { Cell::new(0) };
    static FONT_TITLE: Cell<isize> = const { Cell::new(0) };
    static FONT_BOLD: Cell<isize> = const { Cell::new(0) };
    static FONT_BODY: Cell<isize> = const { Cell::new(0) };
    static PENDING_CLEANUP: RefCell<Option<(PathBuf, PathBuf, bool)>> = const { RefCell::new(None) };
}

fn s(px: i32) -> i32 {
    let dpi = DPI.with(|c| c.get());
    (px * dpi + 48) / 96
}

fn main() {
    unsafe {
        let hdc = GetDC(HWND::default());
        let sys_dpi = if !hdc.is_invalid() {
            let d = GetDeviceCaps(hdc, LOGPIXELSX);
            let _ = ReleaseDC(HWND::default(), hdc);
            d.max(96)
        } else {
            96
        };
        DPI.with(|c| c.set(sys_dpi));

        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let app_icon = LoadIconW(hinst, PCWSTR(1 as *const u16)).unwrap_or_default();
        let cls = to_wide("altwallUninstallerWnd");
        let bg = CreateSolidBrush(COLORREF(0x00141414));
        BG_BRUSH.with(|c| c.set(bg.0 as isize));

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            hIcon: app_icon,
            hIconSm: app_icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: bg,
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut wr = RECT {
            left: 0,
            top: 0,
            right: s(CLIENT_W),
            bottom: s(CLIENT_H),
        };
        let _ = AdjustWindowRectEx(&mut wr, style, false, WINDOW_EX_STYLE(0));
        let win_w = wr.right - wr.left;
        let win_h = wr.bottom - wr.top;
        let sx = GetSystemMetrics(SM_CXSCREEN);
        let sy = GetSystemMetrics(SM_CYSCREEN);
        let x = ((sx - win_w) / 2).max(20);
        let y = ((sy - win_h) / 2).max(20);

        let title = to_wide("Uninstall altwall");
        let hwnd = CreateWindowExW(
            Default::default(),
            PCWSTR(cls.as_ptr()),
            PCWSTR(title.as_ptr()),
            style,
            x,
            y,
            win_w,
            win_h,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .expect("Failed to create uninstaller window");

        let dark: u32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );

        let _ = ShowWindow(hwnd, SW_SHOW);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = DeleteObject(HGDIOBJ(bg.0));
    }

    // Spawn delayed self-deletion script RIGHT BEFORE process exit (with CWD in %TEMP%!)
    // so uninstall.exe & the empty install folder are guaranteed to be deleted cleanly!
    if let Some((self_exe, root_dir, delete_all_data)) =
        PENDING_CLEANUP.with(|c| c.borrow_mut().take())
    {
        spawn_self_delete_script(&self_exe, &root_dir, delete_all_data);
    }
}

unsafe fn make_font(height: i32, weight: i32) -> HFONT {
    let face = to_wide("Segoe UI");
    CreateFontW(
        -s(height),
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_DEFAULT_PRECIS.0 as u32,
        0,
        CLEARTYPE_QUALITY.0 as u32,
        (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
        PCWSTR(face.as_ptr()),
    )
}

unsafe fn draw_rounded_button(dis: &DRAWITEMSTRUCT, label: &str, danger: bool, font_raw: isize) {
    let hdc = dis.hDC;
    let pressed = (dis.itemState.0 & ODS_SELECTED_BIT) != 0;
    let bg_br = HBRUSH(BG_BRUSH.with(|c| c.get()) as *mut _);
    let _ = FillRect(hdc, &dis.rcItem, bg_br);

    let (fill_col, border_col, text_col) = if danger {
        if pressed {
            (COLORREF(0x00262452), COLORREF(0x00403C8A), COLORREF(0x005259FF))
        } else {
            (COLORREF(0x001D1B3D), COLORREF(0x00332F6E), COLORREF(0x005259FF))
        }
    } else if pressed {
        (COLORREF(0x002E2E30), COLORREF(0x004A4A4E), COLORREF(0x00F5F5F7))
    } else {
        (COLORREF(0x00242426), COLORREF(0x003A3A3D), COLORREF(0x00F5F5F7))
    };

    let pen = CreatePen(PS_SOLID, 1, border_col);
    let fill = CreateSolidBrush(fill_col);
    let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
    let old_br = SelectObject(hdc, HGDIOBJ(fill.0));
    let r = s(8);
    let _ = RoundRect(
        hdc,
        dis.rcItem.left,
        dis.rcItem.top,
        dis.rcItem.right,
        dis.rcItem.bottom,
        r,
        r,
    );
    SelectObject(hdc, old_br);
    SelectObject(hdc, old_pen);
    let _ = DeleteObject(HGDIOBJ(fill.0));
    let _ = DeleteObject(HGDIOBJ(pen.0));

    SetBkMode(hdc, TRANSPARENT);
    SetTextColor(hdc, text_col);
    let old_f = SelectObject(hdc, HGDIOBJ(font_raw as *mut _));
    let mut txt = to_wide(label);
    txt.pop();
    let mut rc = dis.rcItem;
    let _ = DrawTextW(hdc, &mut txt, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    SelectObject(hdc, old_f);
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let f_title = make_font(20, FW_BOLD.0 as i32);
            let f_bold = make_font(14, FW_SEMIBOLD.0 as i32);
            let f_body = make_font(14, FW_NORMAL.0 as i32);
            FONT_TITLE.with(|c| c.set(f_title.0 as isize));
            FONT_BOLD.with(|c| c.set(f_bold.0 as isize));
            FONT_BODY.with(|c| c.set(f_body.0 as isize));

            let btn_cls = to_wide("BUTTON");
            let chk_txt =
                to_wide("Hapus semua data & pengaturan aplikasi (config, cache, backup)");
            let chk = CreateWindowExW(
                Default::default(),
                PCWSTR(btn_cls.as_ptr()),
                PCWSTR(chk_txt.as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
                s(24),
                s(114),
                s(408),
                s(26),
                hwnd,
                HMENU(ID_CHK_DATA as *mut _),
                hinst,
                None,
            )
            .unwrap_or_default();
            let _ = SendMessageW(chk, WM_SETFONT, WPARAM(f_body.0 as usize), LPARAM(1));
            let _ = SendMessageW(chk, BM_SETCHECK, WPARAM(BST_CHECKED), LPARAM(0));
            CHK_HWND.with(|c| c.set(chk.0 as isize));

            let cancel_txt = to_wide("Batal");
            let btn_cancel = CreateWindowExW(
                Default::default(),
                PCWSTR(btn_cls.as_ptr()),
                PCWSTR(cancel_txt.as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                s(236),
                s(182),
                s(92),
                s(34),
                hwnd,
                HMENU(ID_BTN_CANCEL as *mut _),
                hinst,
                None,
            )
            .unwrap_or_default();
            let _ = SendMessageW(btn_cancel, WM_SETFONT, WPARAM(f_body.0 as usize), LPARAM(1));

            let un_txt = to_wide("Uninstall");
            let btn_un = CreateWindowExW(
                Default::default(),
                PCWSTR(btn_cls.as_ptr()),
                PCWSTR(un_txt.as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                s(336),
                s(182),
                s(96),
                s(34),
                hwnd,
                HMENU(ID_BTN_UNINSTALL as *mut _),
                hinst,
                None,
            )
            .unwrap_or_default();
            let _ = SendMessageW(btn_un, WM_SETFONT, WPARAM(f_bold.0 as usize), LPARAM(1));

            LRESULT(0)
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            let hdc = HDC(wparam.0 as *mut _);
            SetTextColor(hdc, COLORREF(0x00F5F5F7));
            SetBkMode(hdc, TRANSPARENT);
            LRESULT(BG_BRUSH.with(|c| c.get()))
        }
        WM_DRAWITEM => {
            let dis = &*(lparam.0 as *const DRAWITEMSTRUCT);
            match dis.CtlID as usize {
                ID_BTN_UNINSTALL => {
                    draw_rounded_button(dis, "Uninstall", true, FONT_BOLD.with(|c| c.get()));
                    return LRESULT(1);
                }
                ID_BTN_CANCEL => {
                    draw_rounded_button(dis, "Batal", false, FONT_BODY.with(|c| c.get()));
                    return LRESULT(1);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let br = HBRUSH(BG_BRUSH.with(|c| c.get()) as *mut _);
            let _ = FillRect(hdc, &ps.rcPaint, br);
            SetBkMode(hdc, TRANSPARENT);

            // Title
            let f_t = HFONT(FONT_TITLE.with(|c| c.get()) as *mut _);
            let old = SelectObject(hdc, HGDIOBJ(f_t.0));
            SetTextColor(hdc, COLORREF(0x00F5F5F7));
            let mut title = to_wide("Uninstall altwall");
            title.pop();
            let mut rc_t = RECT {
                left: s(24),
                top: s(22),
                right: s(432),
                bottom: s(52),
            };
            let _ = DrawTextW(hdc, &mut title, &mut rc_t, DT_LEFT);

            // Description
            let f_b = HFONT(FONT_BODY.with(|c| c.get()) as *mut _);
            SelectObject(hdc, HGDIOBJ(f_b.0));
            SetTextColor(hdc, COLORREF(0x00A1A1A6));
            let mut desc = to_wide(
                "Hapus altwall dari komputer ini, hentikan background service, dan kembalikan wallpaper serta taskbar bawaan Windows.",
            );
            desc.pop();
            let mut rc_d = RECT {
                left: s(24),
                top: s(56),
                right: s(432),
                bottom: s(106),
            };
            let _ = DrawTextW(hdc, &mut desc, &mut rc_d, DT_LEFT | DT_WORDBREAK);

            // Reassurance note
            SetTextColor(hdc, COLORREF(0x0060D71E)); // #1ED760 in BGR
            let mut note = to_wide("Koleksi video/gambar wallpapermu tidak akan dihapus.");
            note.pop();
            let mut rc_n = RECT {
                left: s(24),
                top: s(146),
                right: s(432),
                bottom: s(170),
            };
            let _ = DrawTextW(hdc, &mut note, &mut rc_n, DT_LEFT);

            SelectObject(hdc, old);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            if id == ID_BTN_CANCEL {
                let _ = DestroyWindow(hwnd);
            } else if id == ID_BTN_UNINSTALL {
                let chk = HWND(CHK_HWND.with(|c| c.get()) as *mut _);
                let delete_data =
                    SendMessageW(chk, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 == BST_CHECKED as isize;
                perform_uninstall(hwnd, delete_data);
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            for f in [
                FONT_TITLE.with(|c| c.get()),
                FONT_BOLD.with(|c| c.get()),
                FONT_BODY.with(|c| c.get()),
            ] {
                if f != 0 {
                    let _ = DeleteObject(HGDIOBJ(f as *mut _));
                }
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn perform_uninstall(hwnd: HWND, delete_all_data: bool) {
    let paths = AppPaths::resolve();
    let settings = Settings::load(&paths);

    // 0. Move our own Current Working Directory out of the install folder immediately
    //    so neither uninstall.exe nor any child process locks `<install_dir>`!
    let temp_dir = std::env::temp_dir();
    let _ = std::env::set_current_dir(&temp_dir);

    // 1. Stop any running altwall.exe cleanly
    let _ = Command::new("taskkill.exe")
        .args(["/IM", "altwall.exe", "/T", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    thread::sleep(Duration::from_millis(350));

    // 2. Restore Windows static wallpaper (only if Windows was showing our Instant Frame) & taskbar defaults
    let _ = restore_wallpaper_if_ours(&paths);
    shutdown_taskbar(&settings.taskbar);

    // 3. Remove Fast Boot registry entry, Add/Remove Programs registration & shortcuts
    remove_fast_boot_task();
    remove_uninstall_registry();
    remove_shortcuts();

    // 4. Delete altwall.exe, altwall_tap.dll (and any legacy .old) + staged temp DLL copies
    let main_exe = paths.root.join("altwall.exe");
    for _ in 0..5 {
        if !main_exe.exists() || fs::remove_file(&main_exe).is_ok() {
            break;
        }
        thread::sleep(Duration::from_millis(120));
    }

    for dll_name in ["altwall_tap.dll", "altwall_tap.dll.old"] {
        let p = paths.root.join(dll_name);
        if p.exists() && fs::remove_file(&p).is_err() {
            // If an older install had Explorer holding a lock on <install_dir>\altwall_tap.dll,
            // wait briefly after detach and schedule reboot removal as last resort.
            thread::sleep(Duration::from_millis(250));
            if fs::remove_file(&p).is_err() {
                unsafe {
                    let w = to_wide(&p.to_string_lossy());
                    let _ = windows::Win32::Storage::FileSystem::MoveFileExW(
                        PCWSTR(w.as_ptr()),
                        PCWSTR::null(),
                        windows::Win32::Storage::FileSystem::MOVEFILE_DELAY_UNTIL_REBOOT,
                    );
                }
            }
        }
    }
    cleanup_staged_temp_tap_dlls(&temp_dir);

    // 5. Optionally delete all app data (config, cache, backups) — NEVER deletes user wallpaper media!
    if delete_all_data {
        for dir in [&paths.config_dir, &paths.cache_dir, &paths.backups_dir] {
            for _ in 0..4 {
                if !dir.exists() || fs::remove_dir_all(dir).is_ok() {
                    break;
                }
                thread::sleep(Duration::from_millis(120));
            }
        }
        // Remove default wallpapers folder ONLY if completely empty (never deletes user media!)
        let _ = fs::remove_dir(&paths.default_wallpapers_dir);
    }

    // 6. Inform user BEFORE spawning self-delete so uninstall.exe exits immediately afterwards
    unsafe {
        let msg = if delete_all_data {
            to_wide("altwall beserta semua data & pengaturannya berhasil dihapus.\nFolder koleksi wallpapermu tetap aman.")
        } else {
            to_wide("altwall berhasil dihapus (data pengaturan di folder aplikasi tetap disimpan).")
        };
        let cap = to_wide("altwall Uninstall");
        let _ = MessageBoxW(
            hwnd,
            PCWSTR(msg.as_ptr()),
            PCWSTR(cap.as_ptr()),
            MB_OK | MB_ICONINFORMATION,
        );
    }

    // 7. Queue self-deletion of uninstall.exe (and install dir if empty) right as main() exits
    if let Ok(self_exe) = std::env::current_exe() {
        PENDING_CLEANUP.with(|c| {
            *c.borrow_mut() = Some((self_exe, paths.root.clone(), delete_all_data));
        });
    }
}

fn cleanup_staged_temp_tap_dlls(temp_dir: &std::path::Path) {
    if let Ok(entries) = fs::read_dir(temp_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                let low = name.to_lowercase();
                if low.starts_with("altwall_tap") && low.ends_with(".dll") {
                    if fs::remove_file(&p).is_err() {
                        unsafe {
                            let w = to_wide(&p.to_string_lossy());
                            let _ = windows::Win32::Storage::FileSystem::MoveFileExW(
                                PCWSTR(w.as_ptr()),
                                PCWSTR::null(),
                                windows::Win32::Storage::FileSystem::MOVEFILE_DELAY_UNTIL_REBOOT,
                            );
                        }
                    }
                }
            }
        }
    }
}

fn spawn_self_delete_script(self_exe: &std::path::Path, root_dir: &std::path::Path, delete_all_data: bool) {
    let temp_dir = std::env::temp_dir();
    let pid = std::process::id();
    let bat_path = temp_dir.join(format!("altwall_uninstall_{pid}.cmd"));
    let exe_s = self_exe.to_string_lossy();
    let root_s = root_dir.to_string_lossy();
    let wall_s = root_dir.join("wallpapers").to_string_lossy().to_string();
    let cfg_s = root_dir.join("config").to_string_lossy().to_string();
    let cache_s = root_dir.join("cache").to_string_lossy().to_string();
    let bak_s = root_dir.join("backups").to_string_lossy().to_string();
    let main_s = root_dir.join("altwall.exe").to_string_lossy().to_string();
    let tap_s = root_dir.join("altwall_tap.dll").to_string_lossy().to_string();

    // Retry deleting uninstall.exe up to 15 times (1s interval) in case Defender/Explorer briefly locks it,
    // finish removing app-only data folders (config/cache/backups), remove empty `wallpapers` & `<install_dir>`
    // (WITHOUT /S so user media is NEVER harmed!), and finally self-delete this temporary .cmd script from %TEMP%!
    let mut script = String::new();
    script.push_str("@echo off\r\n");
    script.push_str("cd /d \"%TEMP%\"\r\n");
    script.push_str("for /L %%i in (1,1,15) do (\r\n");
    script.push_str(&format!("  del /F /Q \"{exe_s}\" >nul 2>&1\r\n"));
    script.push_str(&format!("  del /F /Q \"{main_s}\" >nul 2>&1\r\n"));
    script.push_str(&format!("  del /F /Q \"{tap_s}\" >nul 2>&1\r\n"));
    script.push_str(&format!("  if not exist \"{exe_s}\" goto :rmroot\r\n"));
    script.push_str("  ping 127.0.0.1 -n 2 >nul\r\n");
    script.push_str(")\r\n");
    script.push_str(":rmroot\r\n");
    if delete_all_data {
        script.push_str("for /L %%i in (1,1,8) do (\r\n");
        script.push_str(&format!("  rd /S /Q \"{cfg_s}\" >nul 2>&1\r\n"));
        script.push_str(&format!("  rd /S /Q \"{cache_s}\" >nul 2>&1\r\n"));
        script.push_str(&format!("  rd /S /Q \"{bak_s}\" >nul 2>&1\r\n"));
        script.push_str(&format!("  rd \"{wall_s}\" >nul 2>&1\r\n"));
        script.push_str(&format!("  rd \"{root_s}\" >nul 2>&1\r\n"));
        script.push_str(&format!("  if not exist \"{root_s}\" goto :done\r\n"));
        script.push_str("  ping 127.0.0.1 -n 2 >nul\r\n");
        script.push_str(")\r\n");
    }
    script.push_str(":done\r\n");
    script.push_str("del /F /Q \"%~f0\" >nul 2>&1\r\n");

    if fs::write(&bat_path, script.as_bytes()).is_ok() {
        let _ = Command::new("cmd.exe")
            .current_dir(&temp_dir)
            .args(["/C", &bat_path.to_string_lossy()])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

fn remove_uninstall_registry() {
    use windows::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};
    unsafe {
        let key = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\altwall");
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()));
    }
}

fn remove_shortcuts() {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Programs, SHChangeNotify, SHGetKnownFolderPath,
        KF_FLAG_DEFAULT, SHCNE_DELETE, SHCNF_PATHW,
    };

    let known = |id: &windows::core::GUID| -> Option<PathBuf> {
        unsafe {
            let pw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
            if pw.is_null() {
                return None;
            }
            let s = pw.to_string().ok();
            CoTaskMemFree(Some(pw.0 as *const std::ffi::c_void));
            s.filter(|p| !p.is_empty()).map(PathBuf::from)
        }
    };

    // Remove Desktop shortcut from real Known Folder (incl. OneDrive\Desktop) AND legacy %USERPROFILE%\Desktop
    let mut desk_candidates: Vec<PathBuf> = Vec::new();
    if let Some(d) = known(&FOLDERID_Desktop) {
        desk_candidates.push(d.join("altwall.lnk"));
    }
    if let Ok(up) = std::env::var("USERPROFILE") {
        desk_candidates.push(std::path::Path::new(&up).join("Desktop").join("altwall.lnk"));
    }
    for lnk in desk_candidates {
        if lnk.exists() && fs::remove_file(&lnk).is_ok() {
            unsafe {
                let w = to_wide(&lnk.to_string_lossy());
                SHChangeNotify(
                    SHCNE_DELETE,
                    SHCNF_PATHW,
                    Some(w.as_ptr() as *const std::ffi::c_void),
                    None,
                );
            }
        }
    }

    // Remove Start Menu shortcuts folder from Known Folder AND legacy %APPDATA%
    let mut sm_candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = known(&FOLDERID_Programs) {
        sm_candidates.push(p.join("altwall"));
    }
    if let Ok(ad) = std::env::var("APPDATA") {
        sm_candidates.push(
            std::path::Path::new(&ad)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("altwall"),
        );
    }
    for sm in sm_candidates {
        let _ = fs::remove_dir_all(sm);
    }
}
