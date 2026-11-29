//! Piccole utility condivise: stringhe wide, helper Win32.

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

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

pub fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Legge il testo di una finestra/controllo.
pub fn get_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..n as usize])
    }
}

pub fn set_text(hwnd: HWND, s: &str) {
    let ws = w(s);
    unsafe {
        let _ = SetWindowTextW(hwnd, ws.pcwstr());
    }
}

pub fn send(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    unsafe { SendMessageW(hwnd, msg, Some(WPARAM(wp)), Some(LPARAM(lp))).0 }
}

pub fn loword(v: usize) -> u16 {
    (v & 0xffff) as u16
}
pub fn hiword(v: usize) -> u16 {
    ((v >> 16) & 0xffff) as u16
}
pub fn get_x_lparam(lp: LPARAM) -> i32 {
    (lp.0 & 0xffff) as i16 as i32
}
pub fn get_y_lparam(lp: LPARAM) -> i32 {
    ((lp.0 >> 16) & 0xffff) as i16 as i32
}

pub fn message_box(owner: HWND, text: &str, title: &str, flags: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    crate::form::message(owner, text, title, flags)
}

/// MessageBox nativa di Windows (per i processi senza interfaccia, es. askpass).
pub fn native_message_box(owner: HWND, text: &str, title: &str, flags: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let t = w(text);
    let c = w(title);
    unsafe { MessageBoxW(if owner.is_invalid() { None } else { Some(owner) }, t.pcwstr(), c.pcwstr(), flags) }
}

/// DPI della finestra (96 = 100%).
pub fn dpi_of(hwnd: HWND) -> u32 {
    let d = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) };
    if d == 0 {
        96
    } else {
        d
    }
}

/// Copia testo negli appunti.
pub fn clipboard_set(hwnd: HWND, text: &str) {
    clipboard_set_ex(hwnd, text, false);
}

/// Copia un segreto negli appunti: escluso dalla cronologia degli appunti (Win+V), dalla
/// sincronizzazione cloud e dai programmi che monitorano gli appunti. Restituisce il numero di
/// sequenza degli appunti dopo la copia, per poterli svuotare più tardi solo se non sono cambiati.
pub fn clipboard_set_secret(hwnd: HWND, text: &str) -> u32 {
    clipboard_set_ex(hwnd, text, true);
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

/// Svuota gli appunti se contengono ancora ciò che abbiamo copiato (`seq`).
pub fn clipboard_clear_if(hwnd: HWND, seq: u32) {
    use windows::Win32::System::DataExchange::*;
    unsafe {
        if GetClipboardSequenceNumber() == seq && OpenClipboard(Some(hwnd)).is_ok() {
            let _ = EmptyClipboard();
            let _ = CloseClipboard();
        }
    }
}

fn clipboard_set_ex(hwnd: HWND, text: &str, secret: bool) {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    const CF_UNICODETEXT: u32 = 13;
    let data: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2) {
            let p = GlobalLock(h) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
                let _ = GlobalUnlock(h);
                let _ = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(h.0)));
            }
        }
        if secret {
            // Formati riconosciuti da Windows e dai gestori di appunti (DWORD 0 = non includere).
            let dword0 = |name: windows::core::PCWSTR| {
                let fmt = RegisterClipboardFormatW(name);
                if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, 4) {
                    let p = GlobalLock(h) as *mut u32;
                    if !p.is_null() {
                        *p = 0;
                        let _ = GlobalUnlock(h);
                        let _ = SetClipboardData(fmt, Some(HANDLE(h.0)));
                    }
                }
            };
            dword0(windows::core::w!("CanIncludeInClipboardHistory"));
            dword0(windows::core::w!("CanUploadToCloudClipboard"));
            dword0(windows::core::w!("ExcludeClipboardContentFromMonitorProcessing"));
        }
        let _ = CloseClipboard();
    }
}

/// Legge testo dagli appunti.
pub fn clipboard_get(hwnd: HWND) -> Option<String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        OpenClipboard(Some(hwnd)).ok()?;
        let mut out = None;
        if let Ok(h) = GetClipboardData(CF_UNICODETEXT) {
            let hg = HGLOBAL(h.0);
            let p = GlobalLock(hg) as *const u16;
            if !p.is_null() {
                let mut len = 0;
                while *p.add(len) != 0 {
                    len += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, len)));
                let _ = GlobalUnlock(hg);
            }
        }
        let _ = CloseClipboard();
        out
    }
}

/// Log diagnostico in %TEMP%\omnix.log (attivo solo con la variabile OMNIX_LOG=1).
pub fn log(msg: &str) {
    use std::io::Write;
    if std::env::var_os("OMNIX_LOG").is_none() {
        return;
    }
    let p = std::env::temp_dir().join("omnix.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{msg}");
    }
}

// ------------------------------------------------------------------ avvio con Windows

const RUN_KEY: windows::core::PCWSTR = windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: windows::core::PCWSTR = windows::core::w!("Omnix");

/// Comando registrato per l'avvio con Windows (None = non attivo).
pub fn autostart_get() -> Option<String> {
    use windows::Win32::System::Registry::*;
    unsafe {
        let mut size = 0u32;
        if RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, RRF_RT_REG_SZ, None, None, Some(&mut size)).is_err() || size == 0 {
            return None;
        }
        let mut buf = vec![0u16; size as usize / 2 + 1];
        if RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)).is_err() {
            return None;
        }
        Some(from_wide(&buf))
    }
}

/// Comando con cui Windows avvia Omnix all'accesso: solo nell'area di notifica.
pub fn autostart_command() -> String {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    format!("\"{exe}\" --tray")
}

/// Attiva/disattiva l'avvio con Windows (registro dell'utente, senza diritti di amministratore).
pub fn autostart_set(on: bool) -> bool {
    use windows::Win32::System::Registry::*;
    unsafe {
        let mut key = HKEY::default();
        if RegCreateKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, None, REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut key, None).is_err() {
            return false;
        }
        let ok = if on {
            let cmd: Vec<u16> = autostart_command().encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = std::slice::from_raw_parts(cmd.as_ptr() as *const u8, cmd.len() * 2);
            RegSetValueExW(key, RUN_VALUE, None, REG_SZ, Some(bytes)).is_ok()
        } else {
            let r = RegDeleteValueW(key, RUN_VALUE);
            r.is_ok() || r == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND
        };
        let _ = RegCloseKey(key);
        ok
    }
}
