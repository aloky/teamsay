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
