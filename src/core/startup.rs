use crate::core::paths::AppPaths;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE,
    REG_SZ,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_GETDESKWALLPAPER,
    SPI_SETDESKWALLPAPER,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE_NAME: &str = "altwall";
pub const TASK_NAME: &str = "altwall_FastBoot";

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn get_current_windows_wallpaper() -> Option<PathBuf> {
    let mut buf = [0u16; 520];
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr() as *mut _),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if ok.is_ok() {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        if len > 0 {
            let s = String::from_utf16_lossy(&buf[..len]);
            let p = PathBuf::from(s);
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

pub fn set_windows_wallpaper(path: &Path) -> bool {
    let wide = to_wide(&path.to_string_lossy());
    unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(wide.as_ptr() as *mut _),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
        .is_ok()
    }
}

/// Backs up the user's original Windows wallpaper (both its original path and a copy)
/// so Stop or Uninstall can cleanly restore it without ever leaving a dead path or black screen.
/// Updates the recorded path whenever Windows is showing a genuine non-altwall wallpaper.
pub fn backup_original_wallpaper(paths: &AppPaths) {
    paths.ensure_dirs();
    let path_record = paths.backups_dir.join("original_wallpaper_path.txt");
    if let Some(cur) = get_current_windows_wallpaper() {
        let cur_low = cur.to_string_lossy().to_lowercase();
        let is_ours = cur_low.contains("instant_frame")
            || cur_low.contains("altwall")
            || cur_low.contains("\\backups\\")
            || cur_low.contains("transcodedwallpaper");
        if !is_ours {
            let cur_s = cur.to_string_lossy();
            let prev = fs::read_to_string(&path_record).unwrap_or_default();
            if prev.trim() != cur_s.as_ref() {
                let _ = fs::write(&path_record, cur_s.as_bytes());
                let _ = fs::copy(&cur, &paths.original_wallpaper_backup);
            } else if !paths.original_wallpaper_backup.exists() {
                let _ = fs::copy(&cur, &paths.original_wallpaper_backup);
            }
        }
    }
}

/// Restores the backed-up static Windows wallpaper ONLY when Windows is currently pointing to
/// altwall's own `instant_frame.jpg` / `altwall` file or a missing path — NEVER clobbering
/// a newer static wallpaper that the user chose in Windows Settings!
pub fn restore_wallpaper_if_ours(paths: &AppPaths) -> bool {
    if let Some(cur) = get_current_windows_wallpaper() {
        let cur_low = cur.to_string_lossy().to_lowercase();
        let is_ours = cur_low.contains("instant_frame")
            || cur_low.contains("altwall")
            || cur_low.contains("\\backups\\");
        if !is_ours {
            return true;
        }
    }
    restore_original_wallpaper(paths)
}

pub fn restore_original_wallpaper(paths: &AppPaths) -> bool {
    // 1. Prefer the exact original file path on disk (survives deleting backups/ on uninstall!)
    let path_record = paths.backups_dir.join("original_wallpaper_path.txt");
    if let Ok(saved) = fs::read_to_string(&path_record) {
        let orig = PathBuf::from(saved.trim());
        if orig.exists() {
            return set_windows_wallpaper(&orig);
        }
    }

    // 2. If only the backup copy exists, copy it outside backups/ before applying so uninstall deletion never breaks it
    if paths.original_wallpaper_backup.exists() {
        if let Ok(appdata) = std::env::var("APPDATA") {
            let safe_dst = Path::new(&appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Themes")
                .join("altwall_restored_wallpaper.jpg");
            if fs::copy(&paths.original_wallpaper_backup, &safe_dst).is_ok() {
                return set_windows_wallpaper(&safe_dst);
            }
        }
        return set_windows_wallpaper(&paths.original_wallpaper_backup);
    }

    // 3. Final safety net: Windows default wallpaper (never leave a broken path -> black screen)
    let win_default = Path::new(r"C:\Windows\Web\Wallpaper\Windows\img0.jpg");
    if win_default.exists() {
        return set_windows_wallpaper(win_default);
    }
    false
}

/// Applies the cropped first frame as Windows static wallpaper (Instant Frame — zero black flash on boot).
pub fn apply_instant_frame(paths: &AppPaths, frame_jpg: &Path) {
    backup_original_wallpaper(paths);
    if frame_jpg.exists() {
        if frame_jpg != paths.instant_frame_jpg {
            let _ = fs::copy(frame_jpg, &paths.instant_frame_jpg);
        }
        let _ = set_windows_wallpaper(&paths.instant_frame_jpg);
    }
}

/// Registers or removes zero-delay Fast Boot at Windows logon via HKCU\...\Run
/// (works reliably on Windows 10 & Windows 11 without requiring Administrator privileges).
pub fn set_fast_boot(enabled: bool, exe_path: &Path) {
    // Clean up any legacy Run values or scheduled tasks
    delete_run_value("LiveWallpaper");
    delete_run_value("LiveWallpaperRust");

    if !enabled {
        delete_run_value(RUN_VALUE_NAME);
        remove_legacy_scheduled_tasks();
        return;
    }

    let cmd = format!("\"{}\" --autostart", exe_path.to_string_lossy());
    write_run_value(RUN_VALUE_NAME, &cmd);
}

pub fn remove_fast_boot_task() {
    delete_run_value(RUN_VALUE_NAME);
    delete_run_value("LiveWallpaper");
    delete_run_value("LiveWallpaperRust");
    remove_legacy_scheduled_tasks();
}

fn remove_legacy_scheduled_tasks() {
    for name in [
        TASK_NAME,
        "LiveWallpaper_FastBoot",
        "LiveWallpaperAutoStart",
        "LiveWallpaperRust",
    ] {
        let _ = Command::new("schtasks.exe")
            .args(["/Delete", "/TN", name, "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }
}

fn write_run_value(name: &str, value: &str) {
    unsafe {
        let mut hkey = HKEY::default();
        let sub = to_wide(RUN_SUBKEY);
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
            let vname = to_wide(name);
            let wval = to_wide(value);
            let bytes =
                std::slice::from_raw_parts(wval.as_ptr() as *const u8, wval.len() * 2);
            let _ = RegSetValueExW(hkey, PCWSTR(vname.as_ptr()), 0, REG_SZ, Some(bytes));
            let _ = RegCloseKey(hkey);
        }
    }
}

fn delete_run_value(name: &str) {
    unsafe {
        let mut hkey = HKEY::default();
        let sub = to_wide(RUN_SUBKEY);
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            0,
            KEY_WRITE,
            &mut hkey,
        )
        .is_ok()
        {
            let vname = to_wide(name);
            let _ = RegDeleteValueW(hkey, PCWSTR(vname.as_ptr()));
            let _ = RegCloseKey(hkey);
        }
    }
}

/// Checks if the current Windows OS is Windows 11 22H2+ (Build >= 22621),
/// which supports DWMWA_SYSTEMBACKDROP_TYPE (Acrylic / Glass backdrop).
pub fn is_windows_11_backdrop_supported() -> bool {
    get_windows_build_number() >= 22621
}

/// Checks if the current Windows OS is Windows 11 24H2+ (Build >= 26100),
/// which uses the Raised Desktop Progman composition hierarchy.
pub fn is_windows_11_24h2_or_newer() -> bool {
    get_windows_build_number() >= 26100
}

pub fn get_windows_build_number() -> u32 {
    unsafe {
        let mut hkey = HKEY::default();
        let sub = to_wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(sub.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return 0;
        }
        let val_name = to_wide("CurrentBuildNumber");
        let mut buf = [0u16; 32];
        let mut size = (buf.len() * 2) as u32;
        let res = RegQueryValueExW(
            hkey,
            PCWSTR(val_name.as_ptr()),
            None,
            None,
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut size),
        );
        let _ = RegCloseKey(hkey);
        if res.is_ok() {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let s = String::from_utf16_lossy(&buf[..len]);
            return s.trim().parse::<u32>().unwrap_or(0);
        }
        0
    }
}
