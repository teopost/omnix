//! Finestra "Opzioni": le preferenze sì/no e le scelte che prima erano voci del menu
//! Impostazioni, raccolte in tre schede (Generale, Sessioni, Dati e backup).

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::form::*;
use crate::store::Store;
use crate::termstyle::TermStyle;
use crate::util::*;

const ID_TABS: i32 = 600;
const ID_THEME: i32 = 601;
const ID_LANG: i32 = 602;
const ID_AUTOSTART: i32 = 603;
const ID_AUTOHIDE: i32 = 604;
const ID_NOTIFY: i32 = 605;
const ID_UPDATE: i32 = 606;
const ID_MINTRAY: i32 = 607;
const ID_RETRY: i32 = 610;
const ID_REOPEN: i32 = 611;
const ID_DROP: i32 = 612;
const ID_CHECK: i32 = 613;
const ID_TERM: i32 = 614;
const ID_DATA: i32 = 620;
const ID_DATA_CHANGE: i32 = 621;
const ID_DATA_DEFAULT: i32 = 622;
const ID_DATA_OPEN: i32 = 623;
const ID_BKDIR: i32 = 624;
const ID_BKBTN: i32 = 625;
const ID_BKKEEP: i32 = 626;
const ID_BKOPEN: i32 = 627;

/// Valori del tema e della lingua, nell'ordine delle combo.
const THEMES: [&str; 3] = ["system", "dark", "light"];
const LANGS: [&str; 3] = ["", "it", "en"];

/// Preferenze mostrate nella finestra.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub theme: String,
    pub lang: String,
    pub autostart: bool,
    pub nav_autohide: bool,
    pub notify: bool,
    pub min_to_tray: bool,
    pub update_auto: bool,
    pub auto_reconnect: bool,
    pub reopen_last: bool,
    pub rdp_drop_paste: bool,
    pub rdp_server_check: bool,
    pub backup_dir: Option<PathBuf>,
    pub backup_keep: usize,
}

/// Azioni che non si applicano al "Salva" ma subito, chiudendo la finestra: spostare la
/// cartella dati vuol dire spostare i file e riavviare Omnix.
#[derive(Clone, Debug, PartialEq)]
pub enum DataAction {
    Move(PathBuf),
    Default,
}

pub struct Outcome {
    /// Preferenze confermate (None = finestra annullata).
    pub opts: Option<Options>,
    pub data: Option<DataAction>,
    /// Aspetto dei terminali cambiato con il pulsante della scheda Sessioni (già confermato
    /// nella sua finestra: vale anche se poi si annulla questa).
    pub term: Option<TermStyle>,
}

fn index_of(list: &[&str], v: &str) -> usize {
    list.iter().position(|x| *x == v).unwrap_or(0)
}

/// Legge dalla finestra le preferenze (`base` per i valori che la finestra non mostra).
fn read(f: &Form, base: &Options) -> Options {
    let dir = f.text(ID_BKDIR).trim().to_string();
    Options {
        theme: THEMES[f.combo_sel(ID_THEME).min(THEMES.len() - 1)].to_string(),
        lang: LANGS[f.combo_sel(ID_LANG).min(LANGS.len() - 1)].to_string(),
        autostart: f.checked(ID_AUTOSTART),
        nav_autohide: f.checked(ID_AUTOHIDE),
        notify: f.checked(ID_NOTIFY),
        min_to_tray: f.checked(ID_MINTRAY),
        update_auto: f.checked(ID_UPDATE),
        auto_reconnect: f.checked(ID_RETRY),
        reopen_last: f.checked(ID_REOPEN),
        rdp_drop_paste: f.checked(ID_DROP),
        rdp_server_check: f.checked(ID_CHECK),
        backup_dir: (!dir.is_empty()).then(|| PathBuf::from(dir)),
        backup_keep: f.text(ID_BKKEEP).trim().parse::<usize>().unwrap_or(base.backup_keep).clamp(1, 3650),
    }
}

/// Controlla i campi prima di chiudere con "Salva" (o con un'azione sulla cartella dati).
fn valid(f: &Form) -> bool {
    let t = f.text(ID_BKDIR);
    if !t.trim().is_empty() && std::fs::create_dir_all(t.trim()).is_err() {
        f.select_tab(ID_TABS, 2);
        message_box(f.hwnd, &tf!("Impossibile usare la cartella dei backup:\n{}", "Unable to use the backup folder:\n{}", t.trim()), "Omnix", MB_ICONWARNING);
        return false;
    }
    true
}

pub fn show(owner: HWND, cur: &Options, term: &TermStyle) -> Outcome {
    const W: i32 = 620;
    let mut f = Form::new(owner, t!("Opzioni", "Options"), W, 520);
    f.tabs(ID_TABS, &[t!("Generale", "General"), t!("Sessioni", "Sessions"), t!("Dati e backup", "Data and backup")]);
    let top = f.y();
    let mut bottom = top;

    // --- Generale
    let p_gen = f.begin_group();
    f.section(t!("Aspetto", "Appearance"));
    f.row_combo(t!("Tema", "Theme"), ID_THEME, &[t!("Come il sistema", "Same as the system"), t!("Scuro", "Dark"), t!("Chiaro", "Light")], index_of(&THEMES, &cur.theme), false);
    f.row_combo(t!("Lingua · Language", "Language · Lingua"), ID_LANG, &[t!("Come Windows", "Same as Windows"), "Italiano", "English"], index_of(&LANGS, &cur.lang), false);
    f.row_check(t!("Nascondi automaticamente il pannello delle connessioni", "Auto-hide the connections panel"), ID_AUTOHIDE, cur.nav_autohide);
    f.section(t!("Avvio e notifiche", "Startup and notifications"));
    f.row_check(t!("Avvia con Windows (nell'area di notifica)", "Start with Windows (in the notification area)"), ID_AUTOSTART, cur.autostart);
    f.row_check(t!("Riduci a icona solo nell'area di notifica (non sulla barra delle applicazioni)", "Minimize to the notification area only (not the taskbar)"), ID_MINTRAY, cur.min_to_tray);
    f.row_check(t!("Notifica la fine dei comandi lunghi", "Notify when long commands finish"), ID_NOTIFY, cur.notify);
    f.row_check(t!("Controlla gli aggiornamenti da solo (all'avvio e ogni 12 ore)", "Check for updates automatically (at startup and every 12 hours)"), ID_UPDATE, cur.update_auto);
    f.end_group();
    bottom = bottom.max(f.y());

    // --- Sessioni
    f.set_y(top);
    let p_ses = f.begin_group();
    f.section(t!("Tutte le sessioni", "All sessions"));
    f.row_check(t!("Riconnetti da solo le sessioni cadute (RDP, SSH persistenti)", "Automatically reconnect dropped sessions (RDP, persistent SSH)"), ID_RETRY, cur.auto_reconnect);
    f.row_check(t!("Riapri all'avvio le sessioni aperte alla chiusura", "At startup, reopen the sessions open at exit"), ID_REOPEN, cur.reopen_last);
    f.section("RDP");
    f.row_check(t!("Incolla subito i file trascinati nella sessione", "Paste files dragged onto the session right away"), ID_DROP, cur.rdp_drop_paste);
    f.row_check(t!("Avvisa se l'identità del server non è verificabile", "Warn if the server identity cannot be verified"), ID_CHECK, cur.rdp_server_check);
    f.section(t!("Terminale", "Terminal"));
    f.row_button_note(
        ID_TERM,
        t!("Aspetto terminale…", "Terminal appearance…"),
        170.0,
        t!("Colori, carattere, cursore e cronologia dei terminali SSH, con anteprima.", "Colors, font, cursor and scrollback of the SSH terminals, with preview."),
    );
    f.end_group();
    bottom = bottom.max(f.y());

    // --- Dati e backup
    f.set_y(top);
    let p_data = f.begin_group();
    let portable = Store::portable_path().is_some();
    let data_dir = Store::path().parent().map(|d| d.display().to_string()).unwrap_or_default();
    f.section(t!("Cartella dati", "Data folder"));
    f.row_edit(t!("Connessioni in", "Connections in"), ID_DATA, &data_dir, ES_READONLY as u32);
    f.note_line(if portable {
        t!("Modalità portable: i dati sono accanto all'eseguibile e non si spostano da qui.", "Portable mode: the data is next to the executable and cannot be moved from here.")
    } else {
        t!(
            "Una cartella sincronizzata (Dropbox, Google Drive, OneDrive) porta le connessioni su tutti i tuoi PC. Spostarla riavvia Omnix.",
            "A synced folder (Dropbox, Google Drive, OneDrive) brings the connections to all your PCs. Moving it restarts Omnix."
        )
    });
    f.button_bar(&[
        (ID_DATA_CHANGE, t!("Cambia cartella…", "Change folder…"), 150),
        (ID_DATA_DEFAULT, t!("Riporta nella predefinita", "Back to the default"), 190),
        (ID_DATA_OPEN, t!("Apri cartella", "Open folder"), 120),
    ]);
    f.section(t!("Backup giornalieri", "Daily backups"));
    let bk = cur.backup_dir.as_ref().map(|d| d.display().to_string()).unwrap_or_default();
    let h = f.row_edit_button(t!("Cartella backup", "Backup folder"), ID_BKDIR, &bk, ID_BKBTN);
    set_cue(h, t!("vuoto = sottocartella «backup» dei dati", "empty = the \"backup\" subfolder of the data"));
    f.row_edit(t!("Copie da tenere", "Copies to keep"), ID_BKKEEP, &cur.backup_keep.to_string(), ES_NUMBER as u32);
    f.note_line(t!(
        "Ogni giorno, prima del primo salvataggio, Omnix copia le connessioni in un file con la data. In una cartella scelta da te (es. OneDrive) il nome contiene anche il PC, così più PC possono usarla. Le password non sono mai nei backup.",
        "Every day, before the first save, Omnix copies the connections to a dated file. In a folder you choose (e.g. OneDrive) the name also contains the PC, so several PCs can share it. Passwords are never in the backups."
    ));
    f.button_bar(&[(ID_BKOPEN, t!("Apri cartella backup", "Open backup folder"), 180)]);
    f.end_group();
    bottom = bottom.max(f.y());

    f.set_y(bottom);
    f.buttons(t!("Salva", "Save"), W);
    f.fit_height(W);
    f.set_tab_pages(ID_TABS, vec![p_gen, p_ses, p_data]);
    f.enable(ID_DATA_CHANGE, !portable);
    f.enable(ID_DATA_DEFAULT, !portable && Store::custom_dir().is_some());

    let data: Rc<RefCell<Option<DataAction>>> = Rc::new(RefCell::new(None));
    let new_term: Rc<RefCell<Option<TermStyle>>> = Rc::new(RefCell::new(None));
    let (data2, term2) = (data.clone(), new_term.clone());
    let term_cur = term.clone();
    let default_backup = Store::path().parent().map(|d| d.join("backup")).unwrap_or_default();
    f.set_command(Box::new(move |f: &Form, id, _code| match id {
        ID_TERM => {
            let base = term2.borrow().clone().unwrap_or_else(|| term_cur.clone());
            if let Some(st) = crate::termdlg::edit_global(f.hwnd, &base) {
                *term2.borrow_mut() = Some(st);
            }
        }
        ID_DATA_CHANGE => {
            if let Some(d) = crate::mainwin::pick_folder(f.hwnd, t!("Cartella dove salvare le connessioni", "Folder where connections are saved")) {
                if valid(f) {
                    *data2.borrow_mut() = Some(DataAction::Move(d));
                    f.close(IDOK_);
                }
            }
        }
        ID_DATA_DEFAULT => {
            if valid(f) {
                *data2.borrow_mut() = Some(DataAction::Default);
                f.close(IDOK_);
            }
        }
        ID_DATA_OPEN => {
            if let Some(dir) = Store::path().parent() {
                let _ = std::fs::create_dir_all(dir);
                crate::mainwin::shell_open(&dir.display().to_string(), "");
            }
        }
        ID_BKBTN => {
            if let Some(d) = crate::mainwin::pick_folder(f.hwnd, t!("Cartella dei backup delle connessioni", "Folder for the connections backups")) {
                set_text(f.item(ID_BKDIR), &d.display().to_string());
            }
        }
        ID_BKOPEN => {
            let t = f.text(ID_BKDIR);
            let d = if t.trim().is_empty() { default_backup.clone() } else { PathBuf::from(t.trim()) };
            let _ = std::fs::create_dir_all(&d);
            crate::mainwin::shell_open(&d.display().to_string(), "");
        }
        IDOK_ => {
            if valid(f) {
                f.close(IDOK_);
            }
        }
        IDCANCEL_ => f.close(IDCANCEL_),
        _ => {}
    }));
    let ok = f.run_modal(owner, HWND::default()) == IDOK_;
    let opts = ok.then(|| read(&f, cur));
    let data = data.borrow_mut().take();
    let term = new_term.borrow_mut().take();
    Outcome { opts, data, term }
}

fn set_cue(h: HWND, text: &str) {
    let t = w(text);
    send(h, EM_SETCUEBANNER, 1, t.0.as_ptr() as isize);
}
