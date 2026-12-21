//! Stringhe UTF-16 per le API Win32.

use windows::core::{PCWSTR, PWSTR};

/// Stringa UTF-16 terminata da zero, che vive quanto serve per passare un PCWSTR.
pub struct WStr(pub Vec<u16>);

impl WStr {
    pub fn new(s: &str) -> Self {
        WStr(s.encode_utf16().chain(std::iter::once(0)).collect())
    }
    pub fn pcwstr(&self) -> PCWSTR {
        PCWSTR(self.0.as_ptr())
    }
    pub fn pwstr(&mut self) -> PWSTR {
        PWSTR(self.0.as_mut_ptr())
    }
}

pub fn w(s: &str) -> WStr {
    WStr::new(s)
}
