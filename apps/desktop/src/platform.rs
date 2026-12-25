//! Platform calls without a safe wrapper (ADR-0006).

/// Gives the process's physical pages back to the system after the window closed.
/// Memory that start-up and the window touched moves out of RAM (to the standby list /
/// page file) so a running game can use it. Pages still in use (audio, network) fault back in as needed.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn release_memory() {
    use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle that is always valid for
    // the calling process and needs no closing; `K32EmptyWorkingSet` only reads it.
    unsafe {
        K32EmptyWorkingSet(GetCurrentProcess());
    }
}

#[cfg(not(windows))]
pub fn release_memory() {}

/// Time since the keyboard or the mouse was last used, in any program. Not which key.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn input_idle() -> Option<std::time::Duration> {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut last = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: writes to the structure it is given, whose size is set.
    let known = unsafe { GetLastInputInfo(&raw mut last) } != 0;
    // SAFETY: takes nothing and cannot fail.
    let now = unsafe { GetTickCount() };
    // Both count milliseconds and wrap around together.
    known.then(|| std::time::Duration::from_millis(now.wrapping_sub(last.dwTime).into()))
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub fn input_idle() -> Option<std::time::Duration> {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event: u32) -> f64;
    }
    const COMBINED_SESSION_STATE: i32 = 0;
    const ANY_INPUT_EVENT: u32 = u32::MAX;
    // SAFETY: takes plain numbers and needs no permission, as it does not say which key.
    let s =
        unsafe { CGEventSourceSecondsSinceLastEventType(COMBINED_SESSION_STATE, ANY_INPUT_EVENT) };
    std::time::Duration::try_from_secs_f64(s).ok()
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn input_idle() -> Option<std::time::Duration> {
    None
}

/// Hours and minutes on this computer's clock.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn local_time() -> (u8, u8) {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let mut now = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    // SAFETY: writes to the structure it is given and cannot fail.
    unsafe { GetLocalTime(&raw mut now) };
    (now.wHour as u8, now.wMinute as u8)
}

#[cfg(unix)]
#[allow(unsafe_code)]
pub fn local_time() -> (u8, u8) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs()) as libc::time_t;
    // SAFETY: all zeroes is a valid `tm` (numbers and a pointer that may be null);
    // `localtime_r` only reads `now` and writes `tm`, both alive for the call.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&raw const now, &raw mut tm);
        tm
    };
    (tm.tm_hour as u8, tm.tm_min as u8)
}
