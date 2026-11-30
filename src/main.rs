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
mod traypeek;
mod util;
mod vcenter;

use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::UI::Controls::{InitCommonControlsEx, ICC_STANDARD_CLASSES, ICC_TAB_CLASSES, ICC_TREEVIEW_CLASSES, INITCOMMONCONTROLSEX};
use windows::Win32::UI::WindowsAndMessaging::*;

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
