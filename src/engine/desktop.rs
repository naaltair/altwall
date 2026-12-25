use crate::core::startup::{is_windows_11_24h2_or_newer, to_wide};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GetParent, GetSystemMetrics, GetWindow,
    GetWindowLongPtrW, IsWindow, IsWindowVisible, SendMessageTimeoutW, SetLayeredWindowAttributes,
    SetParent, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE, GWL_STYLE, GW_CHILD,
    GW_HWNDNEXT, HWND_BOTTOM, LWA_ALPHA, SMTO_NORMAL, SM_CXSCREEN, SM_CYSCREEN, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE, WS_CHILD,
    WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};

#[derive(Clone, Copy, Debug)]
pub struct DesktopTarget {
    pub parent: HWND,
    pub insert_after: Option<HWND>,
    pub worker_below: Option<HWND>,
    pub raised_desktop: bool,
    pub width: i32,
    pub height: i32,
}

/// Automatically detects Windows 11 24H2/25H2/26H2 Raised Desktop vs Classic Windows 10 / Win 11 <=23H2 WorkerW
/// and attaches `host_hwnd` strictly BEHIND `SHELLDLL_DefView` (desktop icons) and ABOVE static `WorkerW`.
pub fn attach_to_desktop(host_hwnd: HWND) -> Option<DesktopTarget> {
    unsafe {
        let progman_cls = to_wide("Progman");
        let progman = FindWindowW(PCWSTR(progman_cls.as_ptr()), PCWSTR::null()).ok()?;
        if progman.0.is_null() {
            return None;
        }

        // Trigger WorkerW / Raised Desktop split (safe on Win 10 & Win 11 21H2–26H2+)
        let mut _res = 0usize;
        let _ = SendMessageTimeoutW(
            progman,
            0x052C,
            WPARAM(0xD),
            LPARAM(1),
            SMTO_NORMAL,
            1000,
            Some(&mut _res),
        );

        let w = GetSystemMetrics(SM_CXSCREEN).max(640);
        let h = GetSystemMetrics(SM_CYSCREEN).max(480);

        let def_cls = to_wide("SHELLDLL_DefView");
        let worker_cls = to_wide("WorkerW");

        let def_view_child =
            FindWindowExW(progman, HWND::default(), PCWSTR(def_cls.as_ptr()), PCWSTR::null())
                .ok()
                .filter(|x| !x.0.is_null());
        let mut worker_child = FindWindowExW(
            progman,
            HWND::default(),
            PCWSTR(worker_cls.as_ptr()),
            PCWSTR::null(),
        )
        .ok()
        .filter(|x| !x.0.is_null());

        if def_view_child.is_some() && worker_child.is_none() {
            let _ = SendMessageTimeoutW(
                progman,
                0x052C,
                WPARAM(0),
                LPARAM(0),
                SMTO_NORMAL,
                500,
                Some(&mut _res),
            );
            worker_child = FindWindowExW(
                progman,
                HWND::default(),
                PCWSTR(worker_cls.as_ptr()),
                PCWSTR::null(),
            )
            .ok()
            .filter(|x| !x.0.is_null());
        }

        // Check classic top-level WorkerW sibling (Windows 10 & Windows 11 <=23H2)
        let classic_worker = if is_windows_11_24h2_or_newer() {
            None
        } else {
            find_classic_worker_w()
        };

        // Windows 11 24H2 / 25H2 / 26H2 Raised Desktop path (OR whenever Progman directly owns SHELLDLL_DefView
        // and there is no classic top-level WorkerW — NEVER fall through to Progman+HWND_TOP which covers icons!):
        if let Some(def_view) = def_view_child {
            if worker_child.is_some() || classic_worker.is_none() {
                let _ = SetParent(host_hwnd, progman);

                let style = (GetWindowLongPtrW(host_hwnd, GWL_STYLE) as u32 & !WS_POPUP.0)
                    | WS_CHILD.0
                    | WS_VISIBLE.0
                    | WS_CLIPSIBLINGS.0
                    | WS_CLIPCHILDREN.0;
                SetWindowLongPtrW(host_hwnd, GWL_STYLE, style as isize);

                let ex = (GetWindowLongPtrW(host_hwnd, GWL_EXSTYLE) as u32)
                    | WS_EX_LAYERED.0
                    | WS_EX_TOOLWINDOW.0
                    | WS_EX_NOACTIVATE.0
                    | WS_EX_TRANSPARENT.0;
                SetWindowLongPtrW(host_hwnd, GWL_EXSTYLE, ex as isize);
                let _ = SetLayeredWindowAttributes(host_hwnd, COLORREF(0), 255, LWA_ALPHA);

                // Strictly sandwich: Z[0] SHELLDLL_DefView (icons) -> Z[1] host_hwnd (video) -> Z[2] WorkerW (static)
                let _ = SetWindowPos(
                    host_hwnd,
                    def_view,
                    0,
                    0,
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
                );
                if let Some(ww) = worker_child {
                    let _ = SetWindowPos(
                        ww,
                        host_hwnd,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
                let _ = ShowWindow(host_hwnd, SW_SHOWNOACTIVATE);

                return Some(DesktopTarget {
                    parent: progman,
                    insert_after: Some(def_view),
                    worker_below: worker_child,
                    raised_desktop: true,
                    width: w,
                    height: h,
                });
            }
        }

        // Classic Windows 10 & Windows 11 <=23H2 WorkerW path:
        if let Some(worker_w) = classic_worker {
            let _ = SetParent(host_hwnd, worker_w);

            let style = (GetWindowLongPtrW(host_hwnd, GWL_STYLE) as u32 & !WS_POPUP.0)
                | WS_CHILD.0
                | WS_VISIBLE.0
                | WS_CLIPSIBLINGS.0
                | WS_CLIPCHILDREN.0;
            SetWindowLongPtrW(host_hwnd, GWL_STYLE, style as isize);

            let ex = (GetWindowLongPtrW(host_hwnd, GWL_EXSTYLE) as u32)
                | WS_EX_TOOLWINDOW.0
                | WS_EX_NOACTIVATE.0
                | WS_EX_TRANSPARENT.0;
            SetWindowLongPtrW(host_hwnd, GWL_EXSTYLE, ex as isize);

            let _ = SetWindowPos(
                host_hwnd,
                HWND::default(),
                0,
                0,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
            );
            let _ = ShowWindow(host_hwnd, SW_SHOWNOACTIVATE);

            return Some(DesktopTarget {
                parent: worker_w,
                insert_after: None,
                worker_below: None,
                raised_desktop: false,
                width: w,
                height: h,
            });
        }

        // Ultra-safe last-resort fallback: attach to Progman at HWND_BOTTOM so icons can NEVER be covered!
        let _ = SetParent(host_hwnd, progman);
        let style = (GetWindowLongPtrW(host_hwnd, GWL_STYLE) as u32 & !WS_POPUP.0)
            | WS_CHILD.0
            | WS_VISIBLE.0
            | WS_CLIPSIBLINGS.0
            | WS_CLIPCHILDREN.0;
        SetWindowLongPtrW(host_hwnd, GWL_STYLE, style as isize);
        let ex = (GetWindowLongPtrW(host_hwnd, GWL_EXSTYLE) as u32)
            | WS_EX_LAYERED.0
            | WS_EX_TOOLWINDOW.0
            | WS_EX_NOACTIVATE.0
            | WS_EX_TRANSPARENT.0;
        SetWindowLongPtrW(host_hwnd, GWL_EXSTYLE, ex as isize);
        let _ = SetLayeredWindowAttributes(host_hwnd, COLORREF(0), 255, LWA_ALPHA);
        let _ = SetWindowPos(
            host_hwnd,
            HWND_BOTTOM,
            0,
            0,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
        );
        let _ = ShowWindow(host_hwnd, SW_SHOWNOACTIVATE);

        Some(DesktopTarget {
            parent: progman,
            insert_after: def_view_child,
            worker_below: worker_child,
            raised_desktop: true,
            width: w,
            height: h,
        })
    }
}

/// Verifies the host window is still attached strictly behind desktop icons (survives Win+L, Explorer restarts,
/// theme/taskbar repaints, and resolution changes). Returns `(target, changed)`.
pub fn ensure_desktop_attached(
    host_hwnd: HWND,
    current: Option<DesktopTarget>,
) -> (Option<DesktopTarget>, bool) {
    unsafe {
        let w = GetSystemMetrics(SM_CXSCREEN).max(640);
        let h = GetSystemMetrics(SM_CYSCREEN).max(480);

        if let Some(cur) = current {
            let parent_alive = !cur.parent.0.is_null() && IsWindow(cur.parent).as_bool();
            let same_parent = GetParent(host_hwnd).ok() == Some(cur.parent);
            let same_size = cur.width == w && cur.height == h;

            if parent_alive && same_parent && same_size {
                if cur.raised_desktop {
                    if let Some(def_view) = cur.insert_after {
                        if IsWindow(def_view).as_bool() {
                            let icons_on_top =
                                GetWindow(cur.parent, GW_CHILD).ok() == Some(def_view);
                            let right_below =
                                GetWindow(def_view, GW_HWNDNEXT).ok() == Some(host_hwnd);
                            let visible = IsWindowVisible(host_hwnd).as_bool();
                            if icons_on_top && right_below && visible {
                                return (Some(cur), false);
                            }
                            let _ = SetWindowPos(
                                host_hwnd,
                                def_view,
                                0,
                                0,
                                w,
                                h,
                                SWP_NOACTIVATE | SWP_SHOWWINDOW,
                            );
                            let worker_cls = to_wide("WorkerW");
                            let live_ww = cur
                                .worker_below
                                .filter(|&ww| IsWindow(ww).as_bool())
                                .or_else(|| {
                                    FindWindowExW(
                                        cur.parent,
                                        HWND::default(),
                                        PCWSTR(worker_cls.as_ptr()),
                                        PCWSTR::null(),
                                    )
                                    .ok()
                                    .filter(|x| !x.0.is_null())
                                });
                            if let Some(ww) = live_ww {
                                let _ = SetWindowPos(
                                    ww,
                                    host_hwnd,
                                    0,
                                    0,
                                    0,
                                    0,
                                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                                );
                            }
                            let _ = ShowWindow(host_hwnd, SW_SHOWNOACTIVATE);
                            let mut updated = cur;
                            updated.worker_below = live_ww;
                            return (Some(updated), true);
                        }
                    }
                } else if IsWindowVisible(host_hwnd).as_bool() {
                    return (Some(cur), false);
                } else {
                    let _ = ShowWindow(host_hwnd, SW_SHOWNOACTIVATE);
                    return (Some(cur), true);
                }
            }
        }

        let attached = attach_to_desktop(host_hwnd);
        (attached, true)
    }
}

unsafe extern "system" fn enum_worker_proc(top: HWND, lparam: LPARAM) -> BOOL {
    let def_cls = to_wide("SHELLDLL_DefView");
    let has_def = FindWindowExW(top, HWND::default(), PCWSTR(def_cls.as_ptr()), PCWSTR::null())
        .map(|h| !h.0.is_null())
        .unwrap_or(false);
    if has_def {
        let worker_cls = to_wide("WorkerW");
        if let Ok(next_w) =
            FindWindowExW(HWND::default(), top, PCWSTR(worker_cls.as_ptr()), PCWSTR::null())
        {
            if !next_w.0.is_null() {
                let out = lparam.0 as *mut HWND;
                *out = next_w;
                return BOOL(0);
            }
        }
    }
    BOOL(1)
}

fn find_classic_worker_w() -> Option<HWND> {
    unsafe {
        let mut found = HWND::default();
        let _ = EnumWindows(Some(enum_worker_proc), LPARAM(&mut found as *mut HWND as isize));
        if !found.0.is_null() {
            Some(found)
        } else {
            None
        }
    }
}
