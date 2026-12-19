//! "Start with Windows": a value under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. No admin rights
//! needed, and it shows up (and can be disabled) in Task Manager → Startup.

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::*;

    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE: &str = "noizu";

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn command() -> Option<String> {
        let exe = std::env::current_exe().ok()?;
        Some(format!("\"{}\" --background", exe.display()))
    }

    pub fn is_enabled() -> bool {
        let mut size: u32 = 0;
        let r = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w(KEY).as_ptr(),
                w(VALUE).as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            )
        };
        r == ERROR_SUCCESS
    }

    pub fn set(enabled: bool) -> bool {
        unsafe {
            if enabled {
                let Some(cmd) = command() else { return false };
                let data = w(&cmd);
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    w(KEY).as_ptr(),
                    w(VALUE).as_ptr(),
                    REG_SZ,
                    data.as_ptr().cast(),
                    (data.len() * 2) as u32,
                ) == ERROR_SUCCESS
            } else {
                let r = RegDeleteKeyValueW(HKEY_CURRENT_USER, w(KEY).as_ptr(), w(VALUE).as_ptr());
                r == ERROR_SUCCESS || !is_enabled()
            }
        }
    }

    /// If autostart is on but points at an old location (the exe was moved),
    /// fix it up.
    pub fn refresh() {
        if is_enabled() {
            set(true);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn is_enabled() -> bool {
        false
    }
    pub fn set(_enabled: bool) -> bool {
        false
    }
    pub fn refresh() {}
}

pub use imp::*;
