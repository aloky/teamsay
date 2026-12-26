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

/// The user has asked the system for less movement on the screen.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn calm() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut moves: windows_sys::core::BOOL = 1;
    // SAFETY: this question writes one BOOL to the address it is given.
    let known =
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut moves).cast(), 0) };
    known != 0 && moves == 0
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub fn calm() -> bool {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    // SAFETY: a shared object that is never freed and a method without arguments that
    // returns a BOOL; AppKit is loaded, the window comes from it.
    unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        msg_send![workspace, accessibilityDisplayShouldReduceMotion]
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn calm() -> bool {
    false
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

/// The program the user is working in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Front {
    pub ours: bool,
    /// Of its screen without the taskbar: left, top, right, bottom in pixels.
    pub area: (i32, i32, i32, i32),
    pub scale: f32,
}

#[cfg(windows)]
impl Front {
    #[allow(unsafe_code)]
    pub fn now() -> Option<Self> {
        use windows_sys::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow,
        };
        use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId,
        };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..MONITORINFO::default()
        };
        let (mut process, mut dpi, mut same) = (0, 96, 96);
        // SAFETY: the window may be null or gone by now, which these calls allow; the others
        // write to the variables they are given, and the size of the structure is set.
        let known = unsafe {
            let window = GetForegroundWindow();
            GetWindowThreadProcessId(window, &raw mut process);
            let screen = MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY);
            GetDpiForMonitor(screen, MDT_EFFECTIVE_DPI, &raw mut dpi, &raw mut same);
            GetMonitorInfoW(screen, &raw mut info) != 0
        };
        let a = info.rcWork;
        known.then(|| Self {
            ours: process == std::process::id(),
            area: (a.left, a.top, a.right, a.bottom),
            scale: dpi as f32 / 96.0,
        })
    }
}

/// A window above all others that lets clicks through and never gets the focus.
#[cfg(windows)]
pub struct Floating(windows_sys::Win32::Foundation::HWND);

#[cfg(windows)]
#[allow(unsafe_code)]
impl Floating {
    /// Belongs to this thread, whose event loop serves it.
    pub fn new() -> Option<Self> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
            WS_EX_TRANSPARENT, WS_POPUP,
        };
        let class: Vec<u16> = "Static\0".encode_utf16().collect();
        let title: Vec<u16> = "TeamSay overlay\0".encode_utf16().collect();
        // SAFETY: both texts end with a zero and outlive the call; "Static" is a class of the
        // system itself; the rest may be null.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        (!window.is_null()).then_some(Self(window))
    }

    /// `pixels` are `0xAARRGGBB` with premultiplied alpha, line by line from the top.
    pub fn show(&self, at: (i32, i32), (width, height): (i32, i32), pixels: &[u32]) {
        use windows_sys::Win32::Foundation::{POINT, SIZE};
        use windows_sys::Win32::Graphics::Gdi::{
            AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
            CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
            SelectObject,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos,
            ULW_ALPHA, UpdateLayeredWindow,
        };
        if width <= 0 || height <= 0 || pixels.len() != width as usize * height as usize {
            return;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative: the first line is the top one.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let (at, from) = (POINT { x: at.0, y: at.1 }, POINT { x: 0, y: 0 });
        let size = SIZE {
            cx: width,
            cy: height,
        };
        // SAFETY: the bitmap has 4 bytes for each of width × height pixels, as many as
        // `pixels` holds (checked above), and is not yet used by anything else; every object
        // made here is freed here, the bitmap after it was taken out of the context. The
        // window is alive until `drop`.
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(
                dc,
                &raw const info,
                DIB_RGB_COLORS,
                &raw mut bits,
                std::ptr::null_mut(),
                0,
            );
            if !bitmap.is_null() && !bits.is_null() {
                std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), pixels.len());
                let old = SelectObject(dc, bitmap);
                UpdateLayeredWindow(
                    self.0,
                    std::ptr::null_mut(),
                    &raw const at,
                    &raw const size,
                    dc,
                    &raw const from,
                    0,
                    &raw const blend,
                    ULW_ALPHA,
                );
                SelectObject(dc, old);
                // Above a game that has come to the front since.
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
                SetWindowPos(self.0, HWND_TOPMOST, 0, 0, 0, 0, flags);
            }
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
            DeleteDC(dc);
        }
    }

    pub fn hide(&self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
        // SAFETY: the window is alive until `drop`.
        unsafe { ShowWindow(self.0, SW_HIDE) };
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
impl Drop for Floating {
    fn drop(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow;
        // SAFETY: created by this thread (the handle makes the type neither Send nor Sync)
        // and destroyed only here.
        unsafe { DestroyWindow(self.0) };
    }
}

#[cfg(not(windows))]
impl Front {
    pub fn now() -> Option<Self> {
        None
    }
}

/// There is no overlay on this system yet, the setting is not shown.
#[cfg(not(windows))]
pub struct Floating;

#[cfg(not(windows))]
impl Floating {
    pub fn new() -> Option<Self> {
        None
    }

    pub fn show(&self, _at: (i32, i32), _size: (i32, i32), _pixels: &[u32]) {}

    pub fn hide(&self) {}
}

/// Makes Windows open `teamsay:` links with this program. For the current user only, and
/// again at every start: the file may have been moved.
#[cfg(windows)]
#[allow(unsafe_code)]
#[cfg_attr(debug_assertions, allow(dead_code))]
pub fn register_links() {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let set = |key: &str, name: &str, value: &str| {
        let (key, name, value) = (wide(key), wide(name), wide(value));
        let bytes = u32::try_from(value.len() * 2).unwrap_or(0);
        // SAFETY: all three are zero-terminated and outlive the call; `bytes` is the size
        // of `value`. A failure only means that links do not open.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                value.as_ptr().cast(),
                bytes,
            );
        }
    };
    let root = r"Software\Classes\teamsay";
    set(root, "", "URL:TeamSay");
    set(root, "URL Protocol", "");
    let command = format!("\"{}\" \"%1\"", exe.display());
    set(&format!(r"{root}\shell\open\command"), "", &command);
}

/// Runs `open` with every `teamsay:` link that macOS passes to this app, also the one that
/// started it. To be called before the event loop runs, which delivers them.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub fn on_link(open: impl Fn(String) + 'static) {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject};
    use objc2::{AnyThread as _, DefinedClass as _, define_class, msg_send, sel};
    use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager};

    const fn code(name: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*name)
    }

    define_class!(
        // SAFETY: NSObject asks nothing of its subclasses, and this one has no `Drop`.
        #[unsafe(super(NSObject))]
        #[name = "TeamSayLinks"]
        #[ivars = Box<dyn Fn(String)>]
        struct Links;

        impl Links {
            // SAFETY: the signature that `setEventHandler` documents for its selector.
            #[unsafe(method(open:reply:))]
            fn open(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
                // SAFETY: a method of the event with this signature.
                let link: Option<Retained<NSAppleEventDescriptor>> =
                    unsafe { msg_send![event, paramDescriptorForKeyword: code(b"----")] };
                let link = link.and_then(|d| d.stringValue());
                if let Some(l) = link {
                    (self.ivars())(l.to_string());
                }
            }
        }
    );

    let links = Links::alloc().set_ivars(Box::new(open) as Box<dyn Fn(String)>);
    // SAFETY: `init` of NSObject on an object whose variables are set.
    let links: Retained<Links> = unsafe { msg_send![super(links), init] };
    let target: &AnyObject = &links;
    // SAFETY: the object has this method, and is never freed: the manager does not keep it.
    unsafe {
        let () = msg_send![
            &*NSAppleEventManager::sharedAppleEventManager(),
            setEventHandler: target,
            andSelector: sel!(open:reply:),
            forEventClass: code(b"GURL"),
            andEventID: code(b"GURL"),
        ];
    }
    std::mem::forget(links);
}
/// Opens a page of ours in the browser.
pub fn open_page(url: &str) {
    let opener = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(opener).arg(url).spawn();
}
