//! Omnix: gestore di connessioni remote RDP/SSH nativo per Windows.
#![windows_subsystem = "windows"]

#[macro_use]
extern crate omnix_core;

// Moduli condivisi (crate omnix-core): restano raggiungibili come `crate::store` ecc.
use omnix_core::{creds, eos, http, i18n, import, look, onepass, rdpview, rfb, rules, sshagent, store, termstyle, tree, vcenter};

mod aboutdlg;
mod commands;
mod cmddlg;
mod dialogs;
mod files;
mod form;
mod gfx;
mod icon;
mod mainwin;
mod menu;
mod opdlg;
mod optdlg;
mod rdp;
mod rulesdlg;
mod session;
mod setdlg;
mod single;
mod spotlight;
mod term;
mod termdlg;
mod theme;
mod thumb;
mod transfer;
mod update;
mod vnc;
mod traypeek;
mod tabtip;
mod util;
mod gateway;

use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::UI::Controls::{InitCommonControlsEx, ICC_STANDARD_CLASSES, ICC_TAB_CLASSES, ICC_TREEVIEW_CLASSES, INITCOMMONCONTROLSEX};
use windows::Win32::UI::WindowsAndMessaging::*;

/// All'avvio: la cartella dati scelta (es. Dropbox) deve essere raggiungibile e il file
/// leggibile; altrimenti si chiede cosa fare invece di partire con un elenco vuoto.
fn check_data() -> bool {
    use windows::Win32::Foundation::HWND;
    loop {
        if store::Store::portable_path().is_none() {
            if let Some(dir) = store::Store::custom_dir() {
                if !dir.exists() {
                    let r = util::native_message_box(
                        HWND::default(),
                        &tf!(
                            "La cartella dati non è raggiungibile:\n{}\n\n(es. Google Drive o Dropbox non ancora avviati, oppure disco non collegato)\n\nSì = riprova\nNo = per questa volta usa i dati locali (%APPDATA%\\Omnix)\nAnnulla = esci",
                            "The data folder cannot be reached:\n{}\n\n(e.g. Google Drive or Dropbox not started yet, or drive not connected)\n\nYes = try again\nNo = use the local data this time (%APPDATA%\\Omnix)\nCancel = exit",
                            dir.display()
                        ),
                        "Omnix",
                        MB_YESNOCANCEL | MB_ICONWARNING,
                    );
                    match r {
                        IDYES => continue,
                        IDNO => store::Store::use_local_for_session(),
                        _ => return false,
                    }
                }
            }
        }
        match store::Store::load_checked() {
            Ok(_) => return true,
            Err(e) => {
                let r = util::native_message_box(
                    HWND::default(),
                    &tf!(
                        "Impossibile leggere le connessioni:\n{e}\n\nSe il file è in una cartella sincronizzata potrebbe essere in aggiornamento: riprova tra poco. I backup giornalieri sono in:\n{}",
                        "Unable to read the connections:\n{e}\n\nIf the file is in a synced folder it may be updating: try again shortly. Daily backups are in:\n{}",
                        store::Store::backup_dir().display()
                    ),
                    "Omnix",
                    MB_RETRYCANCEL | MB_ICONERROR,
                );
                if r != IDRETRY {
                    return false;
                }
            }
        }
    }
}

/// Errori interni: messaggio, punto del codice e stack in `crash.log` (cartella locale dei dati),
/// poi un avviso. Senza questo Windows registra solo "0xc0000409" e la causa si perde.
fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let bt = std::backtrace::Backtrace::force_capture();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let text = format!(
            "---- {now} Omnix {} (thread {:?})
{msg}
  in {place}
{bt}
",
            env!("CARGO_PKG_VERSION"),
            std::thread::current().name().unwrap_or("?")
        );
        let path = store::Store::local_dir().join("crash.log");
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            use std::io::Write;
            let _ = f.write_all(text.as_bytes());
        }
        util::native_message_box(
            windows::Win32::Foundation::HWND::default(),
            &tf!(
                "Omnix si è chiuso per un errore interno:

{msg}
({place})

I dettagli sono in {}.",
                "Omnix closed because of an internal error:

{msg}
({place})

Details are in {}.",
                path.display()
            ),
            "Omnix",
            windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR | windows::Win32::UI::WindowsAndMessaging::MB_TOPMOST,
        );
    }));
}

fn main() {
    install_panic_hook();
    // Modalità SSH_ASKPASS: ssh.exe rilancia questo stesso eseguibile per chiedere la password.
    if std::env::var_os("OMNIX_ASKPASS_NONCE").is_some() {
        let code = term::askpass_main();
        use std::io::Write;
        let _ = std::io::stdout().flush();
        // Subito, senza la chiusura delle DLL: dopo la finestra della password quelle grafiche
        // possono cambiare il codice di uscita, e ssh scarta la risposta se non è 0.
        unsafe {
            use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
            let _ = TerminateProcess(GetCurrentProcess(), code as u32);
        }
        std::process::exit(code);
    }

    // Omnix.exe --tray (avvio con Windows: solo nell'area di notifica)
    // Omnix.exe --connect "Nome connessione"  |  Omnix.exe utente@host  |  Omnix.exe host
    let args: Vec<String> = std::env::args().skip(1).collect();
    let tray = args.iter().any(|a| a == "--tray");
    // Una sola copia per cartella dati: le richieste passano a quella già aperta.
    if !single::acquire() {
        single::forward(&args, tray);
        return;
    }
    if !check_data() {
        return;
    }

    unsafe {
        // STA + OLE: necessari per ospitare il controllo ActiveX RDP.
        let _ = OleInitialize(None);
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES | ICC_TAB_CLASSES | ICC_TREEVIEW_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
    }

    // Cache di 1Password aggiornata in background: avvisa le finestre in ascolto.
    onepass::set_notifier(|hwnd| unsafe {
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        let _ = PostMessageW(Some(HWND(hwnd as *mut std::ffi::c_void)), WM_COMMAND, WPARAM(onepass::CACHE_NOTIFY as usize), LPARAM(0));
    });

    form::register_class();
    menu::register_class();
    spotlight::register_class();
    traypeek::register_class();
    tabtip::register_class();
    rdp::register_class();
    vnc::register_class();
    files::register_class();
    term::register_class();
    mainwin::register_class();
    let main = mainwin::create(tray);
    single::mark(main);
    if let Some(t) = single::target(&args) {
        mainwin::connect_by_name(main, &t);
    }

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if mainwin::handle_accelerator(main, &msg) {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
