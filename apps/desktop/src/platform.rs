//! Platform calls without a safe wrapper (ADR-0006).

/// Gives the process's physical pages back to the system after the window closed.
/// The OpenGL driver stays loaded for the life of the process; this moves its
/// untouched memory out of RAM (to the standby list / page file) so a running game
/// can use it. Pages still in use (audio, network) fault back in as needed.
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
