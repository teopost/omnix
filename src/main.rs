//! Omnix: gestore di connessioni remote RDP/SSH nativo per Windows.
#![windows_subsystem = "windows"]

#[macro_use]
mod i18n;
mod aboutdlg;
mod creds;
mod dialogs;
mod form;
mod gfx;
mod icon;
mod http;
mod import;
mod look;
mod mainwin;
mod menu;
mod onepass;
mod opdlg;
mod rdp;
mod rules;
mod rulesdlg;
mod session;
mod setdlg;
mod single;
mod spotlight;
mod store;
mod term;
mod termdlg;
mod termstyle;
mod theme;
mod thumb;
mod transfer;
mod update;
mod rfb;
mod vnc;
mod traypeek;
mod util;
mod vcenter;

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
                        "Impossibile leggere le connessioni:\n{e}\n\nSe il file è in una cartella sincronizzata potrebbe essere in aggiornamento: riprova tra poco. I backup giornalieri sono nella sottocartella \"backup\".",
                        "Unable to read the connections:\n{e}\n\nIf the file is in a synced folder it may be updating: try again shortly. Daily backups are in the \"backup\" subfolder."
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

fn main() {
    // Modalità SSH_ASKPASS: ssh.exe rilancia questo stesso eseguibile per chiedere la password.
    if std::env::var_os("OMNIX_ASKPASS_NONCE").is_some() {
        std::process::exit(term::askpass_main());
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

    form::register_class();
    menu::register_class();
    spotlight::register_class();
    traypeek::register_class();
    rdp::register_class();
    vnc::register_class();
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
