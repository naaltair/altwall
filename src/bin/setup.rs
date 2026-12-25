#![windows_subsystem = "windows"]

use altwall::core::config::Settings;
use altwall::core::startup::to_wide;
use altwall::taskbar::controller::detach_tap_if_loaded;
use flate2::read::DeflateDecoder;
use std::cell::Cell;
use std::fs;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint,
    FillRect, FrameRect, GetDC, GetDeviceCaps, ReleaseDC, RoundRect, SelectObject, SetBkColor,
    SetBkMode, SetTextColor, CLEARTYPE_QUALITY, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_LEFT,
    DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FF_SWISS, FW_BOLD, FW_NORMAL, FW_SEMIBOLD, HBRUSH,
    HDC, HFONT, HGDIOBJ, LOGPIXELSX, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, TRANSPARENT,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_DWORD,
    REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::Controls::DRAWITEMSTRUCT;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, SHChangeNotify, SHGetKnownFolderPath,
    ShellLink, KF_FLAG_DEFAULT, SHCNE_CREATE, SHCNF_PATHW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetMessageW, GetSystemMetrics, GetWindowTextLengthW, GetWindowTextW, LoadCursorW, LoadIconW,
    MessageBoxW, PostQuitMessage, RegisterClassExW, SendMessageW, SetWindowTextW, ShowWindow,
    TranslateMessage, BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_OWNERDRAW, CS_HREDRAW,
    CS_VREDRAW, ES_AUTOHSCROLL, HMENU, IDC_ARROW, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MSG,
    SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_COMMAND, WM_CREATE,
    WM_CTLCOLORBTN, WM_CTLCOLOREDIT, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DRAWITEM, WM_PAINT,
    WM_SETFONT, WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX, WS_SYSMENU,
    WS_TABSTOP, WS_VISIBLE,
};

const PAYLOAD_ALTWALL: &[u8] = include_bytes!("../../target/payload/altwall.deflate");
const PAYLOAD_UNINSTALL: &[u8] = include_bytes!("../../target/payload/uninstall.deflate");
const PAYLOAD_TAP: &[u8] = include_bytes!("../../target/payload/altwall_tap.deflate");

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DWMWA_USE_IMMERSIVE_DARK_MODE: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(20);
const BST_CHECKED: usize = 1;
const ODS_SELECTED_BIT: u32 = 0x0001;

const CLIENT_W: i32 = 516;
const CLIENT_H: i32 = 384;

const ID_EDIT_INSTALL: usize = 201;
const ID_BTN_BROWSE_INSTALL: usize = 202;
const ID_EDIT_WALL: usize = 203;
const ID_BTN_BROWSE_WALL: usize = 204;
const ID_CHK_DESKTOP: usize = 205;
const ID_CHK_STARTMENU: usize = 206;
const ID_CHK_LAUNCH: usize = 207;
const ID_BTN_CANCEL: usize = 208;
const ID_BTN_INSTALL: usize = 209;

thread_local! {
    static DPI: Cell<i32> = const { Cell::new(96) };
    static BG_BRUSH: Cell<isize> = const { Cell::new(0) };
    static EDIT_BRUSH: Cell<isize> = const { Cell::new(0) };
    static GREEN_BRUSH: Cell<isize> = const { Cell::new(0) };
    static BORDER_BRUSH: Cell<isize> = const { Cell::new(0) };
    static FONT_TITLE: Cell<isize> = const { Cell::new(0) };
    static FONT_BOLD: Cell<isize> = const { Cell::new(0) };
    static FONT_BODY: Cell<isize> = const { Cell::new(0) };
    static FONT_SMALL: Cell<isize> = const { Cell::new(0) };
    static FONT_LOGO: Cell<isize> = const { Cell::new(0) };
    static H_EDIT_INSTALL: Cell<isize> = const { Cell::new(0) };
    static H_EDIT_WALL: Cell<isize> = const { Cell::new(0) };
    static H_CHK_DESKTOP: Cell<isize> = const { Cell::new(0) };
    static H_CHK_STARTMENU: Cell<isize> = const { Cell::new(0) };
    static H_CHK_LAUNCH: Cell<isize> = const { Cell::new(0) };
}

fn s(px: i32) -> i32 {
    let dpi = DPI.with(|c| c.get());
    (px * dpi + 48) / 96
}

fn default_install_dir() -> String {
    if Path::new(r"D:\APP").exists() {
        return r"D:\APP\altwall".to_string();
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return Path::new(&local)
            .join("altwall")
            .to_string_lossy()
            .to_string();
    }
    r"C:\altwall".to_string()
}

fn main() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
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
        let cls = to_wide("altwallInstallerWnd");
        let bg = CreateSolidBrush(COLORREF(0x00141414));
        let edit_bg = CreateSolidBrush(COLORREF(0x00222020));
        let green_bg = CreateSolidBrush(COLORREF(0x0060D71E)); // #1ED760 in BGR
        let border_br = CreateSolidBrush(COLORREF(0x00343436));
        BG_BRUSH.with(|c| c.set(bg.0 as isize));
        EDIT_BRUSH.with(|c| c.set(edit_bg.0 as isize));
        GREEN_BRUSH.with(|c| c.set(green_bg.0 as isize));
        BORDER_BRUSH.with(|c| c.set(border_br.0 as isize));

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

        let title = to_wide("Install altwall v1.0");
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
        .expect("Failed to create installer window");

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
        let _ = DeleteObject(HGDIOBJ(edit_bg.0));
        let _ = DeleteObject(HGDIOBJ(green_bg.0));
        let _ = DeleteObject(HGDIOBJ(border_br.0));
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

unsafe fn draw_rounded_button(
    dis: &DRAWITEMSTRUCT,
    label: &str,
    primary: bool,
    font_raw: isize,
) {
    let hdc = dis.hDC;
    let pressed = (dis.itemState.0 & ODS_SELECTED_BIT) != 0;
    let bg_br = HBRUSH(BG_BRUSH.with(|c| c.get()) as *mut _);
    let _ = FillRect(hdc, &dis.rcItem, bg_br);

    let (fill_col, border_col, text_col) = if primary {
        if pressed {
            (COLORREF(0x0052B819), COLORREF(0x0052B819), COLORREF(0x000A0A0A))
        } else {
            (COLORREF(0x0060D71E), COLORREF(0x0060D71E), COLORREF(0x000A0A0A))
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
            let f_small = make_font(12, FW_NORMAL.0 as i32);
            let f_logo = make_font(9, FW_BOLD.0 as i32);
            FONT_TITLE.with(|c| c.set(f_title.0 as isize));
            FONT_BOLD.with(|c| c.set(f_bold.0 as isize));
            FONT_BODY.with(|c| c.set(f_body.0 as isize));
            FONT_SMALL.with(|c| c.set(f_small.0 as isize));
            FONT_LOGO.with(|c| c.set(f_logo.0 as isize));

            let edit_cls = to_wide("EDIT");
            let btn_cls = to_wide("BUTTON");

            // Install path input
            let def_install = to_wide(&default_install_dir());
            let ed_inst = CreateWindowExW(
                Default::default(),
                PCWSTR(edit_cls.as_ptr()),
                PCWSTR(def_install.as_ptr()),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_TABSTOP
                    | WS_BORDER
                    | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                s(24),
                s(114),
                s(374),
                s(28),
                hwnd,
                HMENU(ID_EDIT_INSTALL as *mut _),
                hinst,
                None,
            )
            .unwrap_or_default();
            let _ = SendMessageW(ed_inst, WM_SETFONT, WPARAM(f_body.0 as usize), LPARAM(1));
            H_EDIT_INSTALL.with(|c| c.set(ed_inst.0 as isize));

            let pick_txt = to_wide("Pilih...");
            let b_inst = CreateWindowExW(
                Default::default(),
                PCWSTR(btn_cls.as_ptr()),
                PCWSTR(pick_txt.as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                s(406),
                s(113),
                s(86),
                s(30),
                hwnd,
                HMENU(ID_BTN_BROWSE_INSTALL as *mut _),
                hinst,
                None,
            )
            .unwrap_or_default();
            let _ = SendMessageW(b_inst, WM_SETFONT, WPARAM(f_body.0 as usize), LPARAM(1));

            // Optional Wallpaper Folder input
            let empty_w = to_wide("");
            let ed_wall = CreateWindowExW(
                Default::default(),
                PCWSTR(edit_cls.as_ptr()),
                PCWSTR(empty_w.as_ptr()),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_TABSTOP
                    | WS_BORDER
                    | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                s(24),
                s(182),
                s(374),
                s(28),
                hwnd,
                HMENU(ID_EDIT_WALL as *mut _),
                hinst,
                None,
            )
            .unwrap_or_default();
            let _ = SendMessageW(ed_wall, WM_SETFONT, WPARAM(f_body.0 as usize), LPARAM(1));
            H_EDIT_WALL.with(|c| c.set(ed_wall.0 as isize));

            let b_wall = CreateWindowExW(
                Default::default(),
                PCWSTR(btn_cls.as_ptr()),
                PCWSTR(pick_txt.as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                s(406),
                s(181),
                s(86),
                s(30),
                hwnd,
                HMENU(ID_BTN_BROWSE_WALL as *mut _),
                hinst,
                None,
            )
            .unwrap_or_default();
            let _ = SendMessageW(b_wall, WM_SETFONT, WPARAM(f_body.0 as usize), LPARAM(1));

            // Checkboxes
            let c1_txt = to_wide("Buat shortcut di Desktop");
            let chk_desk = CreateWindowExW(
                Default::default(),
                PCWSTR(btn_cls.as_ptr()),
                PCWSTR(c1_txt.as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
                s(24),
                s(244),
                s(380),
                s(24),
                hwnd,
                HMENU(ID_CHK_DESKTOP as *mut _),
                hinst,
                None,
            )
            .unwrap_or_default();
            let _ = SendMessageW(chk_desk, WM_SETFONT, WPARAM(f_body.0 as usize), LPARAM(1));
            let _ = SendMessageW(chk_desk, BM_SETCHECK, WPARAM(BST_CHECKED), LPARAM(0));
            H_CHK_DESKTOP.with(|c| c.set(chk_desk.0 as isize));

            let c2_txt = to_wide("Buat shortcut di Start Menu");
            let chk_sm = CreateWindowExW(
                Default::default(),
                PCWSTR(btn_cls.as_ptr()),
                PCWSTR(c2_txt.as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
                s(24),
                s(270),
                s(380),
                s(24),
                hwnd,
                HMENU(ID_CHK_STARTMENU as *mut _),
                hinst,
                None,
            )
            .unwrap_or_default();
            let _ = SendMessageW(chk_sm, WM_SETFONT, WPARAM(f_body.0 as usize), LPARAM(1));
            let _ = SendMessageW(chk_sm, BM_SETCHECK, WPARAM(BST_CHECKED), LPARAM(0));
            H_CHK_STARTMENU.with(|c| c.set(chk_sm.0 as isize));

            let c3_txt = to_wide("Jalankan altwall setelah selesai");
            let chk_run = CreateWindowExW(
                Default::default(),
                PCWSTR(btn_cls.as_ptr()),
                PCWSTR(c3_txt.as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
                s(24),
                s(296),
                s(380),
                s(24),
                hwnd,
                HMENU(ID_CHK_LAUNCH as *mut _),
                hinst,
                None,
            )
            .unwrap_or_default();
            let _ = SendMessageW(chk_run, WM_SETFONT, WPARAM(f_body.0 as usize), LPARAM(1));
            let _ = SendMessageW(chk_run, BM_SETCHECK, WPARAM(BST_CHECKED), LPARAM(0));
            H_CHK_LAUNCH.with(|c| c.set(chk_run.0 as isize));

            // Footer buttons
            let cancel_txt = to_wide("Batal");
            let btn_cancel = CreateWindowExW(
                Default::default(),
                PCWSTR(btn_cls.as_ptr()),
                PCWSTR(cancel_txt.as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                s(288),
                s(332),
                s(92),
                s(34),
                hwnd,
                HMENU(ID_BTN_CANCEL as *mut _),
                hinst,
                None,
            )
            .unwrap_or_default();
            let _ = SendMessageW(btn_cancel, WM_SETFONT, WPARAM(f_body.0 as usize), LPARAM(1));

            let inst_txt = to_wide("Install");
            let btn_inst = CreateWindowExW(
                Default::default(),
                PCWSTR(btn_cls.as_ptr()),
                PCWSTR(inst_txt.as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                s(388),
                s(332),
                s(104),
                s(34),
                hwnd,
                HMENU(ID_BTN_INSTALL as *mut _),
                hinst,
                None,
            )
            .unwrap_or_default();
            let _ = SendMessageW(btn_inst, WM_SETFONT, WPARAM(f_bold.0 as usize), LPARAM(1));

            LRESULT(0)
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            let hdc = HDC(wparam.0 as *mut _);
            SetTextColor(hdc, COLORREF(0x00F5F5F7));
            SetBkMode(hdc, TRANSPARENT);
            LRESULT(BG_BRUSH.with(|c| c.get()))
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut _);
            SetTextColor(hdc, COLORREF(0x00F5F5F7));
            SetBkColor(hdc, COLORREF(0x00222020));
            LRESULT(EDIT_BRUSH.with(|c| c.get()))
        }
        WM_DRAWITEM => {
            let dis = &*(lparam.0 as *const DRAWITEMSTRUCT);
            match dis.CtlID as usize {
                ID_BTN_INSTALL => {
                    draw_rounded_button(dis, "Install", true, FONT_BOLD.with(|c| c.get()));
                    return LRESULT(1);
                }
                ID_BTN_CANCEL => {
                    draw_rounded_button(dis, "Batal", false, FONT_BODY.with(|c| c.get()));
                    return LRESULT(1);
                }
                ID_BTN_BROWSE_INSTALL | ID_BTN_BROWSE_WALL => {
                    draw_rounded_button(dis, "Pilih...", false, FONT_BODY.with(|c| c.get()));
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

            // Top brand green bar
            let gbr = HBRUSH(GREEN_BRUSH.with(|c| c.get()) as *mut _);
            let accent_bar = RECT {
                left: 0,
                top: 0,
                right: s(CLIENT_W),
                bottom: s(4),
            };
            let _ = FillRect(hdc, &accent_bar, gbr);

            // Brand logo tile (rounded 40x40 green tile + black top-left dot + bottom-left "altwall")
            let gpen = CreatePen(PS_SOLID, 1, COLORREF(0x0060D71E));
            let old_p = SelectObject(hdc, HGDIOBJ(gpen.0));
            let old_b = SelectObject(hdc, HGDIOBJ(gbr.0));
            let _ = RoundRect(hdc, s(24), s(20), s(64), s(60), s(10), s(10));
            SelectObject(hdc, old_b);
            SelectObject(hdc, old_p);
            let _ = DeleteObject(HGDIOBJ(gpen.0));

            let dot_br = CreateSolidBrush(COLORREF(0x000A0A0A));
            let dot_rc = RECT {
                left: s(28),
                top: s(24),
                right: s(33),
                bottom: s(29),
            };
            let _ = FillRect(hdc, &dot_rc, dot_br);
            let _ = DeleteObject(HGDIOBJ(dot_br.0));

            let f_t = HFONT(FONT_TITLE.with(|c| c.get()) as *mut _);
            let f_b = HFONT(FONT_BODY.with(|c| c.get()) as *mut _);
            let f_s = HFONT(FONT_SMALL.with(|c| c.get()) as *mut _);
            let f_l = HFONT(FONT_LOGO.with(|c| c.get()) as *mut _);
            let old = SelectObject(hdc, HGDIOBJ(f_l.0));

            SetTextColor(hdc, COLORREF(0x000A0A0A));
            let mut ltxt = to_wide("altwall");
            ltxt.pop();
            let mut lrc = RECT {
                left: s(28),
                top: s(46),
                right: s(62),
                bottom: s(58),
            };
            let _ = DrawTextW(hdc, &mut ltxt, &mut lrc, DT_LEFT | DT_SINGLELINE);

            // Title & subtitle
            SelectObject(hdc, HGDIOBJ(f_t.0));
            SetTextColor(hdc, COLORREF(0x00F5F5F7));
            let mut t1 = to_wide("Install altwall v1.0");
            t1.pop();
            let mut r1 = RECT {
                left: s(76),
                top: s(18),
                right: s(492),
                bottom: s(44),
            };
            let _ = DrawTextW(hdc, &mut t1, &mut r1, DT_LEFT);

            SelectObject(hdc, HGDIOBJ(f_s.0));
            SetTextColor(hdc, COLORREF(0x008E8E93));
            let mut t2 = to_wide("Native Windows Live Wallpaper & Taskbar Engine · naaltair");
            t2.pop();
            let mut r2 = RECT {
                left: s(76),
                top: s(44),
                right: s(492),
                bottom: s(64),
            };
            let _ = DrawTextW(hdc, &mut t2, &mut r2, DT_LEFT);

            // Divider line
            let lbr = HBRUSH(BORDER_BRUSH.with(|c| c.get()) as *mut _);
            let div_rc = RECT {
                left: s(24),
                top: s(76),
                right: s(492),
                bottom: s(77),
            };
            let _ = FrameRect(hdc, &div_rc, lbr);

            // Label 1: Lokasi Install
            SelectObject(hdc, HGDIOBJ(f_b.0));
            SetTextColor(hdc, COLORREF(0x00F5F5F7));
            let mut l1 = to_wide("Lokasi Install");
            l1.pop();
            let mut rl1 = RECT {
                left: s(24),
                top: s(90),
                right: s(492),
                bottom: s(110),
            };
            let _ = DrawTextW(hdc, &mut l1, &mut rl1, DT_LEFT);

            // Label 2: Folder Wallpaper (Opsional)
            let mut l2 = to_wide("Folder Wallpaper (opsional)");
            l2.pop();
            let mut rl2 = RECT {
                left: s(24),
                top: s(158),
                right: s(492),
                bottom: s(178),
            };
            let _ = DrawTextW(hdc, &mut l2, &mut rl2, DT_LEFT);

            SelectObject(hdc, HGDIOBJ(f_s.0));
            SetTextColor(hdc, COLORREF(0x008E8E93));
            let mut hint = to_wide(
                "Kosongkan untuk pakai folder bawaan aplikasi (<Lokasi Install>\\wallpapers)",
            );
            hint.pop();
            let mut rh = RECT {
                left: s(24),
                top: s(214),
                right: s(492),
                bottom: s(234),
            };
            let _ = DrawTextW(hdc, &mut hint, &mut rh, DT_LEFT | DT_WORDBREAK);

            SelectObject(hdc, old);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                ID_BTN_BROWSE_INSTALL => {
                    let cur = read_edit_text(H_EDIT_INSTALL.with(|c| c.get()));
                    let mut dlg = rfd::FileDialog::new().set_title("Pilih Lokasi Install altwall");
                    if !cur.is_empty() && Path::new(&cur).exists() {
                        dlg = dlg.set_directory(&cur);
                    }
                    if let Some(dir) = dlg.pick_folder() {
                        let chosen = if dir
                            .file_name()
                            .map(|n| n.to_string_lossy().eq_ignore_ascii_case("altwall"))
                            .unwrap_or(false)
                        {
                            dir
                        } else {
                            dir.join("altwall")
                        };
                        let w = to_wide(&chosen.to_string_lossy());
                        let _ = SetWindowTextW(
                            HWND(H_EDIT_INSTALL.with(|c| c.get()) as *mut _),
                            PCWSTR(w.as_ptr()),
                        );
                    }
                }
                ID_BTN_BROWSE_WALL => {
                    let cur = read_edit_text(H_EDIT_WALL.with(|c| c.get()));
                    let mut dlg =
                        rfd::FileDialog::new().set_title("Pilih Folder Koleksi Wallpaper");
                    if !cur.is_empty() && Path::new(&cur).exists() {
                        dlg = dlg.set_directory(&cur);
                    }
                    if let Some(dir) = dlg.pick_folder() {
                        let w = to_wide(&dir.to_string_lossy());
                        let _ = SetWindowTextW(
                            HWND(H_EDIT_WALL.with(|c| c.get()) as *mut _),
                            PCWSTR(w.as_ptr()),
                        );
                    }
                }
                ID_BTN_CANCEL => {
                    let _ = DestroyWindow(hwnd);
                }
                ID_BTN_INSTALL => {
                    let install_dir = read_edit_text(H_EDIT_INSTALL.with(|c| c.get()));
                    let wall_dir = read_edit_text(H_EDIT_WALL.with(|c| c.get()));
                    let mk_desk = is_checked(H_CHK_DESKTOP.with(|c| c.get()));
                    let mk_sm = is_checked(H_CHK_STARTMENU.with(|c| c.get()));
                    let run_after = is_checked(H_CHK_LAUNCH.with(|c| c.get()));

                    match perform_install(&install_dir, &wall_dir, mk_desk, mk_sm) {
                        Ok(exe_path) => {
                            let msg = to_wide(&format!(
                                "altwall v1.0 berhasil dipasang di:\n{}",
                                install_dir
                            ));
                            let cap = to_wide("Install altwall");
                            let _ = MessageBoxW(
                                hwnd,
                                PCWSTR(msg.as_ptr()),
                                PCWSTR(cap.as_ptr()),
                                MB_OK | MB_ICONINFORMATION,
                            );
                            if run_after {
                                let _ = Command::new(&exe_path).spawn();
                            }
                            let _ = DestroyWindow(hwnd);
                        }
                        Err(err) => {
                            let msg = to_wide(&format!("Gagal memasang altwall:\n{err}"));
                            let cap = to_wide("Install altwall");
                            let _ = MessageBoxW(
                                hwnd,
                                PCWSTR(msg.as_ptr()),
                                PCWSTR(cap.as_ptr()),
                                MB_OK | MB_ICONERROR,
                            );
                        }
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            for f in [
                FONT_TITLE.with(|c| c.get()),
                FONT_BOLD.with(|c| c.get()),
                FONT_BODY.with(|c| c.get()),
                FONT_SMALL.with(|c| c.get()),
                FONT_LOGO.with(|c| c.get()),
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

unsafe fn read_edit_text(hwnd_raw: isize) -> String {
    let hwnd = HWND(hwnd_raw as *mut _);
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len as usize) + 1];
    let n = GetWindowTextW(hwnd, &mut buf) as usize;
    String::from_utf16_lossy(&buf[..n]).trim().to_string()
}

unsafe fn is_checked(hwnd_raw: isize) -> bool {
    let hwnd = HWND(hwnd_raw as *mut _);
    SendMessageW(hwnd, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 == BST_CHECKED as isize
}

fn inflate_payload(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut dec = DeflateDecoder::new(data);
    let mut out = Vec::new();
    dec.read_to_end(&mut out)
        .map_err(|e| format!("Gagal mengekstrak payload: {e}"))?;
    Ok(out)
}

fn perform_install(
    install_dir_str: &str,
    wall_dir_str: &str,
    make_desktop: bool,
    make_start_menu: bool,
) -> Result<PathBuf, String> {
    let clean_dir = install_dir_str.trim();
    if clean_dir.is_empty() {
        return Err("Lokasi install tidak boleh kosong.".to_string());
    }
    let root = PathBuf::from(clean_dir);

    // 1. Detach any active taskbar TAP & stop running altwall.exe cleanly before overwriting binaries
    detach_tap_if_loaded();
    let _ = Command::new("taskkill.exe")
        .args(["/IM", "altwall.exe", "/T", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    thread::sleep(Duration::from_millis(300));

    // 2. Create professional folder layout
    for sub in [
        root.as_path(),
        &root.join("wallpapers"),
        &root.join("config"),
        &root.join("cache").join("media"),
        &root.join("cache").join("thumbnails"),
        &root.join("cache").join("webview2"),
        &root.join("backups"),
    ] {
        fs::create_dir_all(sub)
            .map_err(|e| format!("Tidak dapat membuat folder {}: {e}", sub.display()))?;
    }

    // 3. Extract compressed native Rust binaries & Win11 Taskbar TAP DLL
    let altwall_bytes = inflate_payload(PAYLOAD_ALTWALL)?;
    let uninstall_bytes = inflate_payload(PAYLOAD_UNINSTALL)?;
    let tap_bytes = inflate_payload(PAYLOAD_TAP)?;
    let exe_path = root.join("altwall.exe");
    let un_path = root.join("uninstall.exe");
    let tap_path = root.join("altwall_tap.dll");
    fs::write(&exe_path, &altwall_bytes)
        .map_err(|e| format!("Gagal menulis altwall.exe: {e}"))?;
    fs::write(&un_path, &uninstall_bytes)
        .map_err(|e| format!("Gagal menulis uninstall.exe: {e}"))?;
    let _ = fs::remove_file(root.join("altwall_tap.dll.old"));
    // If explorer.exe still holds an old handle to altwall_tap.dll during upgrade, NTFS allows renaming it first!
    if tap_path.exists() && fs::write(&tap_path, &tap_bytes).is_err() {
        let old_tap = root.join("altwall_tap.dll.old");
        let _ = fs::remove_file(&old_tap);
        let _ = fs::rename(&tap_path, &old_tap);
        fs::write(&tap_path, &tap_bytes)
            .map_err(|e| format!("Gagal menulis altwall_tap.dll: {e}"))?;
    } else if !tap_path.exists() {
        fs::write(&tap_path, &tap_bytes)
            .map_err(|e| format!("Gagal menulis altwall_tap.dll: {e}"))?;
    }

    // 4. Write initial settings.json (or update wallpaper_dir if explicitly chosen during upgrade)
    let settings_file = root.join("config").join("settings.json");
    let custom_wall = wall_dir_str.trim();
    if !settings_file.exists() {
        let mut cfg = Settings::default();
        if !custom_wall.is_empty() {
            cfg.wallpaper_dir = custom_wall.to_string();
        }
        if let Ok(json) = serde_json::to_string_pretty(&cfg) {
            let _ = fs::write(&settings_file, json);
        }
    } else if !custom_wall.is_empty() {
        if let Ok(raw) = fs::read_to_string(&settings_file) {
            if let Ok(mut cfg) = serde_json::from_str::<Settings>(&raw) {
                cfg.wallpaper_dir = custom_wall.to_string();
                if let Ok(json) = serde_json::to_string_pretty(&cfg) {
                    let _ = fs::write(&settings_file, json);
                }
            }
        }
    }

    // 5. Register cleanly in HKCU Installed Apps (Add/Remove Programs, zero UAC!)
    let est_kb = ((altwall_bytes.len() + uninstall_bytes.len() + tap_bytes.len()) / 1024).max(1) as u32;
    register_uninstall_entry(&root, &exe_path, &un_path, est_kb);

    // 6. Create native .lnk shortcuts via COM IShellLinkW using Windows Known Folders
    //    (supports OneDrive-redirected Desktop like C:\Users\<user>\OneDrive\Desktop!)
    if make_desktop {
        if let Some(desk_dir) = resolve_desktop_dir() {
            let _ = fs::create_dir_all(&desk_dir);
            let lnk = desk_dir.join("altwall.lnk");
            if create_shortcut(&exe_path, &root, &lnk, "altwall Live Wallpaper Engine").is_ok() {
                notify_shell_created(&lnk);
            }
        }
    }
    if make_start_menu {
        if let Some(progs_dir) = resolve_start_menu_programs_dir() {
            let sm_dir = progs_dir.join("altwall");
            let _ = fs::create_dir_all(&sm_dir);
            let lnk_app = sm_dir.join("altwall.lnk");
            if create_shortcut(&exe_path, &root, &lnk_app, "altwall Live Wallpaper Engine").is_ok() {
                notify_shell_created(&lnk_app);
            }
            let lnk_un = sm_dir.join("Uninstall altwall.lnk");
            if create_shortcut(&un_path, &root, &lnk_un, "Uninstall altwall").is_ok() {
                notify_shell_created(&lnk_un);
            }
        }
    }

    Ok(exe_path)
}

fn known_folder_path(folder_id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let Ok(pw) = SHGetKnownFolderPath(folder_id, KF_FLAG_DEFAULT, None) else {
            return None;
        };
        if pw.is_null() {
            return None;
        }
        let s = pw.to_string().ok();
        CoTaskMemFree(Some(pw.0 as *const std::ffi::c_void));
        s.filter(|p| !p.is_empty()).map(PathBuf::from)
    }
}

fn resolve_desktop_dir() -> Option<PathBuf> {
    if let Some(p) = known_folder_path(&FOLDERID_Desktop) {
        return Some(p);
    }
    if let Ok(od) = std::env::var("OneDrive") {
        let p = Path::new(&od).join("Desktop");
        if p.exists() {
            return Some(p);
        }
    }
    std::env::var("USERPROFILE")
        .ok()
        .map(|up| Path::new(&up).join("Desktop"))
}

fn resolve_start_menu_programs_dir() -> Option<PathBuf> {
    if let Some(p) = known_folder_path(&FOLDERID_Programs) {
        return Some(p);
    }
    std::env::var("APPDATA").ok().map(|ad| {
        Path::new(&ad)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
    })
}

fn notify_shell_created(path: &Path) {
    unsafe {
        let w = to_wide(&path.to_string_lossy());
        SHChangeNotify(
            SHCNE_CREATE,
            SHCNF_PATHW,
            Some(w.as_ptr() as *const std::ffi::c_void),
            None,
        );
    }
}

fn create_shortcut(
    target: &Path,
    work_dir: &Path,
    lnk_path: &Path,
    desc: &str,
) -> Result<(), String> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("IShellLinkW: {e}"))?;
        let t_w = to_wide(&target.to_string_lossy());
        let d_w = to_wide(&work_dir.to_string_lossy());
        let desc_w = to_wide(desc);
        let lnk_w = to_wide(&lnk_path.to_string_lossy());

        link.SetPath(PCWSTR(t_w.as_ptr())).map_err(|e| e.to_string())?;
        link.SetWorkingDirectory(PCWSTR(d_w.as_ptr()))
            .map_err(|e| e.to_string())?;
        link.SetDescription(PCWSTR(desc_w.as_ptr()))
            .map_err(|e| e.to_string())?;
        link.SetIconLocation(PCWSTR(t_w.as_ptr()), 0)
            .map_err(|e| e.to_string())?;

        let pf: IPersistFile = link.cast().map_err(|e| e.to_string())?;
        pf.Save(PCWSTR(lnk_w.as_ptr()), true)
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn register_uninstall_entry(root: &Path, exe: &Path, un: &Path, est_kb: u32) {
    unsafe {
        let mut hkey = HKEY::default();
        let sub = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\altwall");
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
            let un_cmd = format!("\"{}\"", un.to_string_lossy());
            let pairs = [
                ("DisplayName", "altwall"),
                ("DisplayVersion", "1.0"),
                ("Publisher", "naaltair"),
                ("DisplayIcon", &exe.to_string_lossy()),
                ("InstallLocation", &root.to_string_lossy()),
                ("UninstallString", &un_cmd),
                ("URLInfoAbout", "https://github.com/naaltair/altwall"),
            ];
            for (k, v) in pairs {
                let kw = to_wide(k);
                let vw = to_wide(v);
                let bytes = std::slice::from_raw_parts(vw.as_ptr() as *const u8, vw.len() * 2);
                let _ = RegSetValueExW(hkey, PCWSTR(kw.as_ptr()), 0, REG_SZ, Some(bytes));
            }
            for (k, v) in [
                ("NoModify", 1u32),
                ("NoRepair", 1u32),
                ("EstimatedSize", est_kb),
            ] {
                let kw = to_wide(k);
                let bytes = v.to_le_bytes();
                let _ = RegSetValueExW(hkey, PCWSTR(kw.as_ptr()), 0, REG_DWORD, Some(&bytes));
            }
            let _ = RegCloseKey(hkey);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_real_desktop_and_creates_valid_lnk() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let desk = resolve_desktop_dir().expect("Desktop known folder");
        let progs = resolve_start_menu_programs_dir().expect("Programs known folder");
        println!("RESOLVED_DESKTOP={}", desk.display());
        println!("RESOLVED_PROGRAMS={}", progs.display());
        assert!(desk.exists(), "Resolved desktop dir does not exist: {}", desk.display());
        assert!(progs.exists(), "Resolved programs dir does not exist: {}", progs.display());

        let tmp_lnk = std::env::temp_dir().join("altwall_test_shortcut.lnk");
        let _ = fs::remove_file(&tmp_lnk);
        let exe = Path::new(r"C:\Windows\System32\notepad.exe");
        let work = Path::new(r"C:\Windows\System32");
        create_shortcut(exe, work, &tmp_lnk, "altwall test shortcut")
            .expect("create_shortcut must succeed");
        assert!(tmp_lnk.exists() && fs::metadata(&tmp_lnk).unwrap().len() > 200);
        let _ = fs::remove_file(&tmp_lnk);
    }
}
