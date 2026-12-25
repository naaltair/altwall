use std::path::Path;
use windows::core::HSTRING;
use windows::Storage::StorageFile;
use windows::System::UserProfile::LockScreen;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

/// Applies a high-resolution JPEG/PNG image as the Windows Lock Screen background via WinRT.
/// Always runs on a clean MTA thread so blocking WinRT `.get()` NEVER deadlocks or fails with
/// `E_ILLEGAL_METHOD_CALL` when invoked from an STA worker thread.
pub fn apply_lock_screen(image_path: &Path) -> Result<(), String> {
    if !image_path.exists() {
        return Err("Lock screen image file not found".to_string());
    }
    let path_str = image_path.to_string_lossy().to_string();
    std::thread::spawn(move || unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let res = (|| -> Result<(), String> {
            let sf = StorageFile::GetFileFromPathAsync(&HSTRING::from(path_str.as_str()))
                .map_err(|e| format!("Open lock screen file: {e}"))?
                .get()
                .map_err(|e| format!("Get lock screen file: {e}"))?;

            LockScreen::SetImageFileAsync(&sf)
                .map_err(|e| format!("SetImageFileAsync: {e}"))?
                .get()
                .map_err(|e| format!("Apply lock screen failed: {e}"))?;
            Ok(())
        })();
        if hr.is_ok() {
            CoUninitialize();
        }
        res
    })
    .join()
    .map_err(|_| "Lock screen thread panicked".to_string())?
}
