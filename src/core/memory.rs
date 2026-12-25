use windows::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows::Win32::System::Threading::GetCurrentProcess;

/// Releases unused initialization/DLL working-set pages back to Windows
/// without affecting media decoding quality or playback framerate.
pub fn trim_working_set() {
    unsafe {
        let proc = GetCurrentProcess();
        let _ = K32EmptyWorkingSet(proc);
    }
}
