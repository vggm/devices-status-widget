//! Small HKCU registry helpers: Windows implementation and non-Windows stubs.

#[cfg(windows)]
pub use imp::*;
#[cfg(not(windows))]
pub use imp::*;

#[cfg(windows)]
mod imp {
    use std::io;

    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY,
        RRF_RT_REG_SZ,
    };

    fn read_raw(key: &str, name: &str, flags: windows::Win32::System::Registry::REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
        let (k, n) = (HSTRING::from(key), HSTRING::from(name));
        let mut size: u32 = 0;
        // SAFETY: first call only to learn the size.
        let err = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr()), flags, None, None, Some(&mut size))
        };
        if err.is_err() || size == 0 || size > 64 * 1024 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        // SAFETY: buf has exactly `size` bytes.
        let err = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                PCWSTR(k.as_ptr()),
                PCWSTR(n.as_ptr()),
                flags,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if err.is_err() {
            return None;
        }
        buf.truncate(size as usize);
        Some(buf)
    }

    pub fn read_string(key: &str, name: &str) -> Option<String> {
        let bytes = read_raw(key, name, RRF_RT_REG_SZ)?;
        let (pairs, _) = bytes.as_chunks::<2>();
        let wide: Vec<u16> = pairs.iter().map(|c| u16::from_le_bytes(*c)).collect();
        let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
        Some(String::from_utf16_lossy(&wide[..end]))
    }

    pub fn read_binary(key: &str, name: &str) -> Option<Vec<u8>> {
        read_raw(key, name, RRF_RT_REG_BINARY)
    }

    pub fn write_string(key: &str, name: &str, value: &str) -> io::Result<()> {
        let (k, n) = (HSTRING::from(key), HSTRING::from(name));
        let data: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: data lives for the duration of the call; the size is data's size in bytes (with the trailing 0).
        let err = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(k.as_ptr()),
                PCWSTR(n.as_ptr()),
                REG_SZ.0,
                Some(data.as_ptr().cast()),
                (data.len() * 2) as u32,
            )
        };
        err.ok().map_err(|e| io::Error::other(format!("write {key}\\{name}: {e}")))
    }

    /// Deletes the value if it exists (does not fail if it is missing).
    pub fn delete_value(key: &str, name: &str) {
        // SAFETY: strings valid for the duration of the call.
        let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name)) };
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;
    pub fn read_string(_key: &str, _name: &str) -> Option<String> {
        None
    }
    pub fn read_binary(_key: &str, _name: &str) -> Option<Vec<u8>> {
        None
    }
    pub fn write_string(_key: &str, _name: &str, _value: &str) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }
    pub fn delete_value(_key: &str, _name: &str) {}
}
