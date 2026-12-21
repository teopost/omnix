//! Piccole utility condivise: stringhe wide, helper Win32.


use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

pub use omnix_core::platform::win::w;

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

/// Tabella della Dashboard da copiare negli appunti: HTML (incollata come tabella in Outlook,
/// Teams, Word, Excel) e testo con tabulazioni per tutto il resto.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CopyTable {
    pub title: String,
    /// Intestazioni di colonna (vuoto = tabella "etichetta - valore").
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

fn html_esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

impl CopyTable {
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        if !self.title.is_empty() {
            out.push_str(&self.title);
            out.push_str("\r\n");
        }
        for row in std::iter::once(&self.header).filter(|h| !h.is_empty()).chain(self.rows.iter()) {
            let cells: Vec<String> = row.iter().map(|c| c.replace(['\t', '\r', '\n'], " ")).collect();
            out.push_str(&cells.join("\t"));
            out.push_str("\r\n");
        }
        out
    }

    /// CSV per Excel: UTF-8 con BOM, separatore di elenco di Windows (";" in italiano).
    pub fn to_csv(&self, sep: char) -> String {
        let cell = |c: &str| {
            let c = c.replace(['\r', '\n'], " ");
            if c.contains(sep) || c.contains('"') || c.starts_with(' ') || c.ends_with(' ') {
                format!("\"{}\"", c.replace('"', "\"\""))
            } else {
                c
            }
        };
        let mut out = String::from("\u{FEFF}");
        for row in std::iter::once(&self.header).filter(|h| !h.is_empty()).chain(self.rows.iter()) {
            out.push_str(&row.iter().map(|c| cell(c)).collect::<Vec<_>>().join(&sep.to_string()));
            out.push_str("\r\n");
        }
        out
    }

    pub fn to_html(&self) -> String {
        const FONT: &str = "font-family:'Segoe UI',Arial,sans-serif;font-size:10pt";
        const CELL: &str = "border:1px solid #c8c8c8;padding:4px 8px;text-align:left;vertical-align:top";
        let mut h = String::new();
        if !self.title.is_empty() {
            h.push_str(&format!("<p style=\"{FONT};font-weight:bold;margin:0 0 6px 0\">{}</p>", html_esc(&self.title)));
        }
        h.push_str(&format!("<table style=\"border-collapse:collapse;{FONT}\">"));
        if !self.header.is_empty() {
            h.push_str("<tr>");
            for c in &self.header {
                h.push_str(&format!("<th style=\"{CELL};background:#f0f0f0;font-weight:bold\">{}</th>", html_esc(c)));
            }
            h.push_str("</tr>");
        }
        for row in &self.rows {
            h.push_str("<tr>");
            for (i, c) in row.iter().enumerate() {
                // Tabella etichetta - valore: la prima colonna fa da intestazione.
                let extra = if self.header.is_empty() && i == 0 { ";background:#f5f5f5;white-space:nowrap" } else { "" };
                h.push_str(&format!("<td style=\"{CELL}{extra}\">{}</td>", html_esc(c)));
            }
            h.push_str("</tr>");
        }
        h.push_str("</table>");
        h
    }
}

/// Busta "HTML Format" degli appunti: intestazione con gli offset in byte del documento e
/// del frammento (numeri a 10 cifre, così la lunghezza dell'intestazione è fissa).
fn cf_html(fragment: &str) -> String {
    let head = |a: usize, b: usize, c: usize, d: usize| format!("Version:0.9\r\nStartHTML:{a:010}\r\nEndHTML:{b:010}\r\nStartFragment:{c:010}\r\nEndFragment:{d:010}\r\n");
    let pre = "<html><body>\r\n<!--StartFragment-->";
    let post = "<!--EndFragment-->\r\n</body></html>";
    let start_html = head(0, 0, 0, 0).len();
    let start_frag = start_html + pre.len();
    let end_frag = start_frag + fragment.len();
    let end_html = end_frag + post.len();
    format!("{}{pre}{fragment}{post}", head(start_html, end_html, start_frag, end_frag))
}

/// Copia una tabella negli appunti (HTML + testo).
pub fn clipboard_set_table(hwnd: HWND, t: &CopyTable) {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    const CF_UNICODETEXT: u32 = 13;
    unsafe fn put(fmt: u32, bytes: &[u8]) {
        if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) {
            let p = GlobalLock(h) as *mut u8;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
                let _ = GlobalUnlock(h);
                let _ = SetClipboardData(fmt, Some(HANDLE(h.0)));
            }
        }
    }
    let text: Vec<u8> = t.to_text().encode_utf16().chain(std::iter::once(0)).flat_map(|u| u.to_le_bytes()).collect();
    let mut html = cf_html(&t.to_html()).into_bytes();
    html.push(0);
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        put(RegisterClipboardFormatW(windows::core::w!("HTML Format")), &html);
        put(CF_UNICODETEXT, &text);
        let _ = CloseClipboard();
    }
}

#[cfg(test)]
mod copy_table_tests {
    use super::*;

    #[test]
    fn table_formats() {
        let t = CopyTable {
            title: "DC01 - vCenter".into(),
            header: Vec::new(),
            rows: vec![vec!["Sistema".into(), "Windows <2019>".into()], vec!["Rete".into(), "a\tb".into()]],
        };
        assert_eq!(t.to_text(), "DC01 - vCenter\r\nSistema\tWindows <2019>\r\nRete\ta b\r\n");
        let h = t.to_html();
        assert!(h.contains("Windows &lt;2019&gt;"));
        assert!(!h.contains("<th"));
        let env = cf_html(&h);
        let num = |k: &str| -> usize {
            let i = env.find(k).unwrap() + k.len();
            env[i..i + 10].parse().unwrap()
        };
        assert_eq!(&env[num("StartFragment:")..num("EndFragment:")], h);
        assert!(env[num("StartHTML:")..].starts_with("<html>"));
        assert_eq!(num("EndHTML:"), env.len());
        // Tabella con intestazione: riga <th> e testo con la riga dei titoli.
        let t = CopyTable { title: String::new(), header: vec!["Nome".into(), "Host".into()], rows: vec![vec!["DC01".into(), "10.0.0.1".into()]] };
        assert_eq!(t.to_text(), "Nome\tHost\r\nDC01\t10.0.0.1\r\n");
        assert!(t.to_html().contains("<th"));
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

/// Separatore di elenco delle impostazioni internazionali di Windows (quello che Excel usa
/// per aprire i CSV): ";" in italiano, "," in inglese.
pub fn list_separator() -> char {
    use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SLIST};
    let mut buf = [0u16; 8];
    let n = unsafe { GetLocaleInfoEx(windows::core::PCWSTR::null(), LOCALE_SLIST, Some(&mut buf)) };
    String::from_utf16_lossy(&buf[..(n.max(1) as usize - 1).min(buf.len())]).chars().next().unwrap_or(';')
}
