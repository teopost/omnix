//! Una sola copia di Omnix per cartella dati.
//!
//! Due copie aperte sugli stessi dati salverebbero le connessioni una sopra l'altra. Al secondo
//! avvio si porta in primo piano la finestra già aperta (passandole l'eventuale connessione da
//! aprire, es. `omnix.exe --connect "web-01"`) e la nuova copia termina. Il blocco è legato alla
//! cartella dati: una copia "portable" con il suo connections.json resta indipendente.

use windows::core::BOOL;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::util::w;

/// Identificativo di WM_COPYDATA: richiesta di un'altra copia di Omnix.
pub const COPYDATA_ARGS: usize = 0x4F4D4E58; // "OMNX"
/// Proprietà della finestra principale con l'impronta della cartella dati.
const PROP: windows::core::PCWSTR = windows::core::w!("OmnixDataKey");

/// Impronta (FNV-1a) del percorso dei dati, senza distinzione di maiuscole.
fn data_key() -> u32 {
    let path = crate::store::Store::path().display().to_string().to_lowercase();
    let mut h: u32 = 0x811C_9DC5;
    for b in path.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    // 0 è "proprietà assente": si evita.
    h.max(1)
}

/// true se questa è la prima copia. Il mutex resta aperto finché il processo vive.
pub fn acquire() -> bool {
    let name = w(&format!("Local\\Omnix-{:08x}", data_key()));
    unsafe {
        match CreateMutexW(None, true, name.pcwstr()) {
            Ok(_handle) => GetLastError() != ERROR_ALREADY_EXISTS,
            // Senza mutex (caso anomalo) non si blocca l'avvio.
            Err(_) => true,
        }
    }
}

/// Segna la finestra principale con l'impronta dei dati, così le copie successive la trovano.
pub fn mark(main: HWND) {
    unsafe {
        let _ = SetPropW(main, PROP, Some(HANDLE(data_key() as usize as *mut core::ffi::c_void)));
    }
}

/// Finestra principale della copia già in esecuzione sugli stessi dati.
fn find_existing() -> Option<HWND> {
    struct Ctx {
        key: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
        unsafe {
            let ctx = &mut *(lp.0 as *mut Ctx);
            let v = GetPropW(h, PROP);
            if v.0 as usize as u32 == ctx.key && !v.is_invalid() {
                ctx.found = Some(h);
                return BOOL(0);
            }
            BOOL(1)
        }
    }
    let mut ctx = Ctx { key: data_key(), found: None };
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.found
}

/// Passa gli argomenti alla copia già aperta e la porta in primo piano. `tray`: avvio con
/// Windows, non si mostra nulla.
pub fn forward(args: &[String], tray: bool) {
    // La copia aperta potrebbe essere ancora in avvio: qualche tentativo.
    let mut main = None;
    for _ in 0..20 {
        main = find_existing();
        if main.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    let Some(main) = main else { return };
    if tray && args.iter().all(|a| a == "--tray") {
        return;
    }
    unsafe {
        // La copia aperta può portarsi in primo piano (lo permette chi è in primo piano ora).
        let mut pid = 0u32;
        GetWindowThreadProcessId(main, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
        let text: Vec<u16> = args.join("\u{1f}").encode_utf16().collect();
        let cds = COPYDATASTRUCT { dwData: COPYDATA_ARGS, cbData: (text.len() * 2) as u32, lpData: text.as_ptr() as *mut _ };
        let _ = SendMessageW(main, WM_COPYDATA, Some(WPARAM(0)), Some(LPARAM(&cds as *const _ as isize)));
    }
}

/// Argomenti ricevuti con WM_COPYDATA (separati da U+001F).
pub fn decode(cds: &COPYDATASTRUCT) -> Option<Vec<String>> {
    if cds.dwData != COPYDATA_ARGS || cds.lpData.is_null() {
        return None;
    }
    let s = unsafe { std::slice::from_raw_parts(cds.lpData as *const u16, cds.cbData as usize / 2) };
    let text = String::from_utf16_lossy(s);
    Some(if text.is_empty() { Vec::new() } else { text.split('\u{1f}').map(|a| a.to_string()).collect() })
}

/// Connessione richiesta dagli argomenti: `--connect "Nome"`, `utente@host` o `host`.
pub fn target(args: &[String]) -> Option<String> {
    match args.first().map(|s| s.as_str()) {
        Some("--connect") | Some("-c") => args.get(1).cloned(),
        Some(a) if !a.starts_with('-') => Some(a.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(target(&a(&["--connect", "web-01"])), Some("web-01".into()));
        assert_eq!(target(&a(&["admin@10.0.0.1"])), Some("admin@10.0.0.1".into()));
        assert_eq!(target(&a(&["--tray"])), None);
        assert_eq!(target(&a(&[])), None);
    }
}
