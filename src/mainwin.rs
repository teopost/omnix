//! Finestra principale in stile Royal TSX: navigatore a sinistra, schede a destra con una
//! Dashboard fissa che mostra la scheda della connessione o della cartella selezionata.
//! Tutto (tranne il campo di ricerca e le sessioni) è disegnato con Direct2D.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::c_void;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::creds::{CredSource, Credential, Resolved};
use crate::dialogs::{self, PasswordChange};
use crate::setdlg::{self, VcAction};
use crate::vcenter;
use crate::gfx::{glyph, Align, Canvas, Font, Painter, R};
use crate::rdp::RdpSession;
use crate::session::*;
use crate::store::{Connection, Protocol, Store};
use crate::term::{ssh_command_line, AskPass, TermSession};
use crate::theme::{self, pal};
use crate::util::*;

const CLASS: PCWSTR = windows::core::w!("OmnixMain");
const ID_SEARCH: i32 = 10;
/// Filtro della tabella nella pagina di una cartella.
const ID_FFILTER: i32 = 11;

// Layout (DIP)
const HEADER_H: f32 = 54.0;
const SEARCH_H: f32 = 34.0;
const LIST_Y: f32 = HEADER_H + SEARCH_H + 12.0;
const ROW_H: f32 = 30.0;
const TABBAR_H: f32 = 42.0;
/// Scheda più stretta: solo icona e pulsante di chiusura.
const TAB_MIN_W: f32 = 64.0;
const STATUS_H: f32 = 28.0;

// Comandi (menu e scorciatoie)
const M_NEW_RDP: u16 = 1001;
const M_NEW_SSH: u16 = 1002;
const M_NEW_VNC: u16 = 1004;
const M_NEW_MENU: u16 = 1003;
const M_IMPORT: u16 = 1010;
const M_IMPORT_RDM: u16 = 1012;
const M_OPTIONS: u16 = 1016;
const M_CONNECT: u16 = 1101;
const M_EDIT: u16 = 1102;
const M_DUPLICATE: u16 = 1103;
const M_DELETE: u16 = 1104;
const M_EXTERNAL: u16 = 1105;
const M_COPY_USER: u16 = 1106;
const M_COPY_PASS: u16 = 1107;
const M_COPY_IP: u16 = 1108;
const M_COPY_HOST: u16 = 1109;
const M_FAVORITE: u16 = 1110;
/// "Copia negli appunti" dal menu della scheda (stesso ordine di M_COPY_USER..M_COPY_HOST).
const M_TAB_COPY: u16 = 1121;
const M_RECONNECT: u16 = 1201;
const M_FULLSCREEN: u16 = 1202;
const M_CLOSE_TAB: u16 = 1203;
/// Ctrl+Alt+Canc alla sessione VNC (la combinazione vera la tiene Windows).
const M_VNC_CAD: u16 = 1250;
/// Menu delle schede con più schede selezionate (Ctrl+clic): agiscono su tutte.
const M_TABS_RECONNECT: u16 = 1251;
const M_TABS_CAD: u16 = 1252;
const M_TABS_CLOSE: u16 = 1253;
/// Riapre l'ultima scheda chiusa (Ctrl+Maiusc+T, come nel browser).
const M_REOPEN_CLOSED: u16 = 1254;
/// Quante schede chiuse si ricordano (solo in memoria, fino alla chiusura di Omnix).
const CLOSED_MAX: usize = 25;
const M_NEXT_TAB: u16 = 1204;
const M_PREV_TAB: u16 = 1205;
const M_SEARCH: u16 = 1206;
const M_DASHBOARD: u16 = 1207;
const M_ABOUT: u16 = 1301;
const M_CREDS: u16 = 1501;
const M_TOGGLE_NAV: u16 = 1506;
const M_COLOR: u16 = 1507;
const M_DETACH: u16 = 1509;
const M_RULES: u16 = 1510;
const M_NAV_AUTOHIDE: u16 = 1511;
const M_AUTOSTART: u16 = 1512;
const M_NOTIFY: u16 = 1513;
/// Lingua: come Windows / italiano / inglese.
/// Dashboard: alterna Dettagli / Overview (Ctrl+Maiusc+O).
const M_OVERVIEW: u16 = 1517;
/// Impostazioni 1Password e collegamento di una connessione a un elemento.
const M_ONEPASS: u16 = 1518;
const M_OP_LINK: u16 = 1519;
const M_RDP_RETRY: u16 = 1520;
const M_UPDATE_CHECK: u16 = 1521;
const M_UPDATE_AUTO: u16 = 1522;
const M_RDP_DROP: u16 = 1523;
const M_RDP_CHECK: u16 = 1524;
const M_WS_OPEN: u16 = 1901;
const M_WS_OPEN_ONLY: u16 = 1902;
const M_WS_UPDATE: u16 = 1903;
const M_WS_RENAME: u16 = 1904;
const M_WS_DELETE: u16 = 1905;
const M_WS_SAVE: u16 = 1906;
const M_WS_REOPEN: u16 = 1907;
const M_WS_SAVE_LAST: u16 = 1908;
const M_WS_ADD_NEW: u16 = 1909;
/// "Aggiungi a spazio di lavoro": M_WS_ADD + indice dello spazio.
const M_WS_ADD: u16 = 1800;
const M_WS_ADD_MAX: u16 = 99;
const M_SET_CRED_AUTO: u16 = 1950;
const M_CRED_EDIT: u16 = 1951;
const M_CRED_NEW: u16 = 1952;
const M_CRED_DEL: u16 = 1953;
const M_CRED_DUP: u16 = 1960;
const M_CRED_COPY_NAME: u16 = 1961;
const M_CRED_COPY_USER: u16 = 1962;
/// "Credenziale" nel menu delle connessioni: M_SET_CRED + indice in `store.credentials`.
const M_SET_CRED: u16 = 2000;
const M_SET_CRED_MAX: u16 = 300;
const M_GW_EDIT: u16 = 1954;
const M_GW_NEW: u16 = 1955;
const M_GW_DEL: u16 = 1956;
const M_SET_GW_NONE: u16 = 1957;
/// "Gateway SSH" nel menu delle connessioni: M_SET_GW + indice in `store.gateways`.
const M_SET_GW: u16 = 2400;
const M_SET_GW_MAX: u16 = 100;
const M_SORT_ALPHA: u16 = 1958;
const M_TABLE_ALL: u16 = 1959;
const M_DESC: u16 = 1963;
const M_NEW_FOLDER: u16 = 1964;
const M_RENAME_FOLDER: u16 = 1965;
const M_DEL_FOLDER: u16 = 1966;
const M_TMUX_KILL: u16 = 1967;
const M_CRED_FOLDER_NEW: u16 = 1968;
const M_CRED_FOLDER_RENAME: u16 = 1969;
const M_CRED_FOLDER_DEL: u16 = 1970;
/// Clic sul fumetto della notifica (lParam di WM_TRAY).
const NIN_BALLOONUSERCLICK_: u32 = 0x0405;
/// Invio o barra spaziatrice sull'icona selezionata da tastiera.
const NIN_KEYSELECT_: u32 = 0x0401;
const FRAME_CLASS: PCWSTR = windows::core::w!("OmnixSessionWindow");
/// Voce del menu di sistema delle finestre separate (multiplo di 16, < 0xF000).
const SC_REATTACH: usize = 0x0110;
const M_ICON: u16 = 1508;
const NAV_AUTO_HIDE_W: f32 = 820.0;
const M_VCENTER: u16 = 1502;
const M_SYNC: u16 = 1503;
const M_ADD_VC: u16 = 1504;
const M_ADD_PVE: u16 = 1505;

/// Credenziali risolte in background (1Password): lParam = Box<CredJob>.
const WM_CRED_DONE: u32 = WM_APP + 201;
/// Sincronizzazione vCenter terminata: lParam = Box<SyncJob>.
const WM_SYNC_DONE: u32 = WM_APP + 202;
/// Avvio: sincronizzazioni automatiche.
const WM_STARTUP: u32 = WM_APP + 203;
/// Copia di utente/password da 1Password terminata: lParam = Box<CopyJob>.
const WM_COPY_DONE: u32 = WM_APP + 204;
/// Connessione chiesta da un'altra copia di Omnix: lParam = Box<String>.
const WM_CONNECT_ARG: u32 = WM_APP + 205;
/// Esito del controllo aggiornamenti (lParam = Box<(manuale, risultato)>).
const WM_UPDATE_CHECKED: u32 = WM_APP + 207;
/// Setup della nuova versione scaricato (lParam = Box<Result<percorso, errore>>).
const WM_UPDATE_READY: u32 = WM_APP + 208;
/// Date di fine supporto dei sistemi operativi scaricate (endoflife.date).
const WM_EOS_DONE: u32 = WM_APP + 209;
/// Svuota gli appunti dopo aver copiato una password.
const TIMER_CLIP: usize = 3;
/// Pannello nascosto automaticamente: controlla il mouse sul bordo sinistro.
const TIMER_NAV: usize = 4;
/// Larghezza (DIP) della striscia sul bordo sinistro che fa comparire il pannello.
const NAV_EDGE: f32 = 6.0;
/// Animazione del pannello che entra/esce dal bordo.
const TIMER_ANIM: usize = 5;
const ANIM_MS: f32 = 160.0;
const ANIM_STEP_MS: u32 = 15;
/// Voci del sottomenu "Colore scheda": la prima = come la connessione, poi `look::COLORS`.
const M_TAB_COLOR: u16 = 1700;
/// Menu delle schede, "Aggiungi a spazio di lavoro": M_TAB_WS_ADD + indice dello spazio.
const M_TAB_WS_ADD: u16 = 1400;
const M_TAB_WS_NEW: u16 = 1499;
const CLIP_SECRET_MS: u32 = 30_000;
const TIMER_STATUS: usize = 1;
const TIMER_THUMBS: usize = 2;
/// Anteprima sopra l'icona di notifica: chiusura quando il mouse se ne va e aggiornamento.
const TIMER_PEEK: usize = 6;
/// Controllo periodico degli aggiornamenti.
const TIMER_UPDATE: usize = 7;
/// Controllo del file dati cambiato da fuori (sincronizzazione da un altro PC).
const TIMER_DISK: usize = 8;
/// Apertura di uno spazio di lavoro: pausa tra una connessione e la successiva.
const TIMER_WS: usize = 9;
/// Aggiornamento periodico della cache 1Password (Service Account e Connect).
const TIMER_OPCACHE: usize = 10;
/// Ritardo prima del tooltip di una scheda.
const TIMER_TIP: usize = 12;
/// Controllo orario: date di fine supporto da riscaricare (una volta al giorno).
const TIMER_EOS: usize = 13;
const EOS_EVERY_MS: u32 = 60 * 60 * 1000;
const TIP_DELAY_MS: u32 = 600;
const OPCACHE_EVERY_MS: u32 = 45 * 60 * 1000;
const UPDATE_EVERY_MS: u32 = 12 * 60 * 60 * 1000;
const ZOOM_MIN: f32 = 180.0;
const ZOOM_MAX: f32 = 620.0;
const TABLE_ROW_H: f32 = 34.0;
/// Icona nell'area di notifica.
const WM_TRAY: u32 = WM_APP + 320;
const HOTKEY_SPOTLIGHT: i32 = 1;
const M_SPOTLIGHT: u16 = 1601;
/// Menu delle connessioni › Comandi: M_CMD + indice in `store.commands`.
const M_CMD: u16 = 2600;
const M_CMD_MAX: u16 = 200;
/// Tasto destro sui titoli della tabella cartella: mostra/nascondi la colonna M_TCOL + id.
const M_TCOL: u16 = 2900;
/// Titoli della tabella › Larghezza automatica per tutte le colonne.
const M_TCOL_AUTO: u16 = 2915;
/// Pulsante Filtri della tabella: menu dei filtri rapidi (M_QF + indice), rimuovi, guida.
const M_QF_MENU: u16 = 2949;
const M_QF: u16 = 2950;
const M_QF_CLEAR: u16 = 2980;
const M_QF_HELP: u16 = 2981;
/// Cartella radice di un vCenter › Raggruppa per: M_VC_GROUP + indice in `GroupBy::ALL`.
const M_VC_GROUP: u16 = 2990;
/// Connessione › Vai a: credenziale, gateway SSH, posizione nella sua cartella (dai Preferiti).
const M_GO_CRED: u16 = 2985;
const M_GO_GW: u16 = 2986;
const M_GO_CONN: u16 = 2987;
/// Scheda RDP › Risoluzione: automatica, M_RES + 1 + indice in `rdpview::RESOLUTIONS`.
const M_RES: u16 = 3000;
const M_RES_CUSTOM: u16 = 3019;
/// Scheda RDP › Scala: automatica, M_SCALE + 1 + indice in `rdpview::SCALES`.
const M_SCALE: u16 = 3020;
const M_CMD_WOL: u16 = 1971;
const M_CMDS: u16 = 1972;
const M_NEW_LOCAL: u16 = 1973;
/// Trasferisci file (SFTP): dalla connessione selezionata e dalla scheda attiva.
const M_FILES: u16 = 1974;
const M_TAB_FILES: u16 = 1975;
const M_TRAY_OPEN: u16 = 1602;
const M_EXIT: u16 = 1603;

struct CredJob {
    conn: Connection,
    cred: Credential,
    result: Result<Resolved, String>,
}

/// Utente o password da copiare negli appunti (letti da 1Password in background).
struct CopyJob {
    name: String,
    password: bool,
    result: Result<Resolved, String>,
}

struct SyncJob {
    source: u64,
    result: Result<vcenter::Inventory, String>,
}

fn now_label() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:02}/{:02}/{} {:02}:{:02}", t.wDay, t.wMonth, t.wYear, t.wHour, t.wMinute)
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Key {
    Folder(String),
    Conn(u64),
    /// Intestazione della sezione Preferiti.
    Favs,
    /// Connessione mostrata nei Preferiti (la stessa compare anche nella sua cartella).
    Fav(u64),
    /// Intestazione della sezione Spazi di lavoro.
    Works,
    /// Spazio di lavoro (`LAST_WS` = ultima sessione).
    Work(u64),
    /// Intestazione della sezione Connessioni (sopra cartelle e connessioni).
    Conns,
    /// Intestazione della sezione Credenziali.
    Creds,
    /// Profilo di credenziali.
    Cred(u64),
    /// Cartella del pannello Credenziali ("A/B").
    CredFolder(String),
    /// Cartella della sezione Spazi di lavoro ("A/B").
    WorkFolder(String),
    /// Intestazione della sezione Gateway SSH.
    Gws,
    /// Gateway SSH.
    Gw(u64),
    /// Spazio di lavoro mostrato nei Preferiti.
    FavWork(u64),
}

/// Sezioni del pannello con cartelle proprie (oltre alle Connessioni).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Sec {
    Cred,
    Ws,
}

impl Sec {
    /// Voce di `collapsed` della sezione chiusa.
    fn root(self) -> &'static str {
        match self {
            Sec::Cred => CRED_SECTION,
            Sec::Ws => WS_SECTION,
        }
    }
    /// Voce di `collapsed` per una sua cartella chiusa (distinta dalle cartelle delle
    /// connessioni, che usano il percorso nudo).
    fn folder_key(self, path: &str) -> String {
        format!("{}/{path}", self.root())
    }
    fn folder(self, path: String) -> Key {
        match self {
            Sec::Cred => Key::CredFolder(path),
            Sec::Ws => Key::WorkFolder(path),
        }
    }
    fn header(self) -> Key {
        match self {
            Sec::Cred => Key::Creds,
            Sec::Ws => Key::Works,
        }
    }
    /// Sezione di una chiave (None per le voci senza cartelle proprie).
    fn of(key: &Key) -> Option<Sec> {
        match key {
            Key::Creds | Key::Cred(_) | Key::CredFolder(_) => Some(Sec::Cred),
            Key::Works | Key::Work(_) | Key::WorkFolder(_) => Some(Sec::Ws),
            _ => None,
        }
    }
}

/// Dove cade un elemento trascinato nell'albero: prima o dopo la riga, oppure dentro (cartella).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Place {
    Before(usize),
    After(usize),
    Into(usize),
}

const GW_SECTION: &str = "\u{1}gateway";

const CONN_SECTION: &str = "\u{1}connessioni";
const CRED_SECTION: &str = "\u{1}credenziali";

/// Voce di `collapsed` per la sezione Spazi di lavoro chiusa.
const WS_SECTION: &str = "\u{1}spazi";
/// Id dello spazio di lavoro "Ultima sessione" (sessioni aperte all'ultima chiusura).
const LAST_WS: u64 = u64::MAX;

/// Voce di `collapsed` per la sezione Preferiti chiusa (non può essere un percorso valido).
const FAV_SECTION: &str = "\u{1}preferiti";
const GLYPH_STAR: char = '\u{E735}';
const STAR_COLOR: u32 = 0xD69E00;

/// Trascinamento di una scheda: riordino nella barra o distacco in una finestra.
struct TabDrag {
    /// Indice della sessione in `sessions`.
    idx: usize,
    start: (f32, f32),
    pos: (f32, f32),
    active: bool,
    /// Il puntatore è lontano dalla barra: al rilascio la scheda diventa una finestra.
    detach: bool,
}

/// Sessione aperta in una finestra separata.
struct External {
    session: Session,
    frame: HWND,
}

/// Trascinamento di una connessione o di una cartella nel navigatore.
struct NavDrag {
    key: Key,
    label: String,
    start: (f32, f32),
    pos: (f32, f32),
    /// Diventa vero dopo qualche pixel di movimento (sotto è un semplice clic).
    active: bool,
    /// Cartella di destinazione ("" = radice); None = rilascio non valido.
    target: Option<String>,
    /// Credenziale trascinata su una connessione.
    target_conn: Option<u64>,
    /// Profilo o spazio di lavoro trascinato su una cartella della sua sezione ("" = fuori
    /// dalle cartelle).
    target_sec: Option<String>,
    /// Clic semplice su una connessione della selezione multipla: se non diventa un
    /// trascinamento, al rilascio resta selezionata solo quella.
    clear_multi: bool,
    /// Riordino: posizione di rilascio.
    place: Option<Place>,
}

#[derive(Clone)]
struct Row {
    key: Key,
    depth: usize,
    label: String,
    sub: String,
    proto: Option<Protocol>,
    expanded: bool,
    count: usize,
    /// VM spenta: mostrata attenuata.
    dim: bool,
}

#[derive(Clone, PartialEq, Debug)]
enum Act {
    Row(usize),
    Chevron(usize),
    Tab(usize),
    CloseTab(usize),
    NewMenu,
    SettingsMenu,
    Connect(u64),
    Edit(u64),
    External(u64),
    Folder(String),
    Cmd(u16),
    Splitter,
    Search,
    ClearSearch,
    ToggleNav,
    /// Chiude le sessioni aperte di una connessione (dal navigatore).
    Disconnect(u64),
    /// Dashboard: dettagli (false) od Overview delle sessioni (true).
    ViewMode(bool),
    /// Cursore dello zoom delle miniature.
    Zoom,
    /// Intestazione di colonna della tabella cartella (ordinamento).
    SortCol(u8),
    /// Riga della tabella cartella.
    TableRow(u64),
    /// Apre uno spazio di lavoro.
    OpenWs(u64),
    /// Toglie una connessione dallo spazio di lavoro selezionato.
    WsRemove(u64),
    /// Seleziona una connessione nell'albero (dalle pagine della Dashboard).
    GoConn(u64),
    /// Svuota il filtro della pagina cartella.
    ClearFFilter,
    /// Copia negli appunti una tabella della Dashboard (indice in `copy_tables`).
    CopyTable(usize),
    /// Bordo destro del titolo di una colonna della tabella: trascinare per allargarla,
    /// doppio clic per adattarla al contenuto.
    ColResize(u8),
    /// Esporta in CSV la tabella `copy_tables[i]`.
    ExportTable(usize),
}

pub struct App {
    hwnd: HWND,
    store: Store,
    sessions: Vec<Session>,
    next_session: u64,
    search: HWND,
    search_font: HFONT,
    search_brush: HBRUSH,
    canvas: RefCell<Canvas>,
    hits: RefCell<Vec<(R, Act)>>,
    dpi: u32,
    /// Larghezza del navigatore in DIP.
    sidebar: f32,
    dragging: bool,
    nav_drag: Option<NavDrag>,
    tab_drag: Option<TabDrag>,
    /// Sessioni staccate in finestre separate.
    external: Vec<External>,
    /// Miniature delle sessioni (per id sessione).
    thumbs: HashMap<u64, crate::thumb::Thumb>,
    /// Dashboard in modalità Overview.
    overview: bool,
    /// Larghezza delle miniature (DIP).
    ov_zoom: f32,
    /// Ordinamento della tabella cartella: colonna, crescente.
    table_sort: (u8, bool),
    /// Colonna della tabella che si sta allargando: (id, x iniziale del mouse, larghezza iniziale).
    col_drag: Option<(u8, f32, f32)>,
    /// Larghezze delle colonne nell'ultimo disegno della tabella (id, larghezza).
    table_col_w: RefCell<Vec<(u8, f32)>>,
    /// Cartella mostrata nell'ultimo disegno della tabella (per adattare le colonne).
    table_path: RefCell<String>,
    table_sel: Option<u64>,
    /// Connessioni con password salvata (lettura dal Credential Manager, in cache).
    pw_cache: RefCell<HashMap<u64, bool>>,
    /// Pannello connessioni nascosto dall'utente.
    nav_hidden: bool,
    /// Pannello mostrato sopra il contenuto (modalità "nascondi automaticamente").
    nav_peek: bool,
    /// Aperto da tastiera: resta finché non si sceglie, si preme Esc o il mouse ci passa ed esce.
    peek_kbd: bool,
    peek_hover: u8,
    peek_out: u8,
    /// Avanzamento dell'animazione del pannello (0 = fuori, 1 = dentro).
    peek_t: f32,
    /// A fine animazione, dare il focus alla casella di ricerca (aperto da tastiera).
    peek_focus: bool,
    /// Pannello agganciato che entra/esce (pulsante pannello, Ctrl+Maiusc+B): avanzamento
    /// (0 = fuori, 1 = dentro) e animazione in corso.
    dock_t: f32,
    dock_anim: bool,
    /// Colore scelto per una scheda (id sessione -> chiave di `look::COLORS`).
    tab_colors: HashMap<u64, String>,
    /// Schede chiuse, la più recente in fondo: connessione e colore scelto per la scheda.
    closed: Vec<(Connection, Option<String>)>,
    /// Sessioni con una notifica non ancora vista (pallino sulla scheda).
    attention: HashSet<u64>,
    /// Sessione dell'ultima notifica (clic sul fumetto = si va lì).
    last_notice: Option<u64>,
    /// Ultimo stato di `autohide_on`, per riallineare la casella di ricerca quando cambia.
    ah_last: Cell<bool>,
    /// Indice in `hits` da cui iniziano le aree del pannello (per dargli la precedenza).
    side_hits: Cell<usize>,
    /// Mostrato dall'utente anche se la finestra è stretta (altrimenti si nasconde da solo).
    nav_force: bool,
    collapsed: HashSet<String>,
    /// Cartelle chiuse a mano mentre c'è una ricerca (i risultati partono tutti aperti; si
    /// azzera quando cambia il testo cercato).
    search_collapsed: HashSet<String>,
    /// Testo cercato all'ultima ricostruzione dell'elenco.
    last_filter: String,
    /// Controllo o download di un aggiornamento in corso.
    update_busy: bool,
    /// Versione già proposta in questa sessione (il controllo periodico non la ripropone).
    update_asked: String,
    /// Uscita per installare l'aggiornamento: niente domanda sulle sessioni aperte.
    quitting_update: bool,
    /// Uscita per riavviarsi con un'altra cartella dati: i dati in memoria non vanno salvati.
    skip_save: bool,
    rows: Vec<Row>,
    sel: Option<Key>,
    nav_scroll: f32,
    hover: Option<Act>,
    tracking: bool,
    /// Sessione della scheda sotto il mouse, per il tooltip (mostrato o in attesa).
    tip_for: Option<u64>,
    /// 0 = Dashboard, i+1 = sessione i.
    active: usize,
    last_focus: HWND,
    /// Messaggio temporaneo nella barra di stato (testo, colore).
    status: Option<(String, u32)>,
    syncing: HashSet<u64>,
    sync_interactive: HashSet<u64>,
    /// Numero di sequenza degli appunti dopo aver copiato una password (da svuotare).
    clip_secret: Option<u32>,
    /// Indice degli elementi 1Password (solo metadati) e aggiornamento in corso.
    dash_scroll: f32,
    dash_h: Cell<f32>,
    icon_big: HICON,
    icon_small: HICON,
    hotkey_ok: bool,
    taskbar_created: u32,
    /// Icona di notifica (coordinate schermo) quando si è aperta l'anteprima.
    peek_icon: RECT,
    peek_ticks: u32,
    peek_away: u32,
    /// Apertura di uno spazio di lavoro: connessioni ancora da aprire (una alla volta, così
    /// le richieste di password arrivano in ordine), quella in corso e la scheda da mostrare.
    ws_queue: std::collections::VecDeque<crate::store::WorkspaceItem>,
    ws_wait: Option<crate::store::WorkspaceItem>,
    ws_n0: usize,
    ws_cred_pending: bool,
    ws_focus: u64,
    ws_name: String,
    /// La coda in apertura è uno spazio di lavoro (non una selezione multipla).
    ws_is_ws: bool,
    /// Selezione multipla di connessioni (Ctrl+clic, Maiusc+clic): vale con almeno 2 voci.
    multi: HashSet<u64>,
    /// Schede selezionate con Ctrl+clic (id delle sessioni).
    tab_sel: HashSet<u64>,
    /// Selezione multipla di credenziali (Ctrl+clic, Maiusc+clic): vale con almeno 2 voci.
    multi_cred: HashSet<u64>,
    /// Punto di partenza per Maiusc+clic / Maiusc+frecce.
    anchor: Option<Key>,
    /// Ctrl e Maiusc premuti nell'ultimo clic (dal messaggio del mouse).
    click_mods: (bool, bool),
    /// Filtro della pagina cartella (EDIT nativo), posizione voluta nell'ultimo disegno, nodo
    /// a cui si riferisce (cambiando nodo si svuota) e connessioni mostrate nella tabella.
    ffilter: HWND,
    ffilter_rect: Cell<Option<R>>,
    ffilter_key: RefCell<Option<Key>>,
    table_ids: RefCell<Vec<u64>>,
    /// Tabelle della Dashboard copiabili (riempite a ogni disegno) e soggetto della pagina,
    /// usato nel titolo della tabella copiata.
    copy_tables: RefCell<Vec<CopyTable>>,
    copy_ctx: RefCell<String>,
}

pub fn register_class() {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            hIcon: LoadIconW(Some(hinst.into()), PCWSTR(1 as *const u16)).unwrap_or(LoadIconW(None, IDI_APPLICATION).unwrap()),
            hbrBackground: HBRUSH::default(),
            lpszClassName: CLASS,
            style: CS_DBLCLKS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let fc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(frame_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            hIcon: LoadIconW(Some(hinst.into()), PCWSTR(1 as *const u16)).unwrap_or(LoadIconW(None, IDI_APPLICATION).unwrap()),
            hbrBackground: HBRUSH::default(),
            lpszClassName: FRAME_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&fc);
    }
}

/// Finestra che ospita una sessione staccata: inoltra alla finestra principale i messaggi
/// delle sessioni (eventi, stato) e gestisce ridimensionamento, focus e chiusura.
unsafe extern "system" fn frame_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let main = HWND(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut c_void);
        let app = if main.is_invalid() { std::ptr::null_mut() } else { GetWindowLongPtrW(main, GWLP_USERDATA) as *mut App };
        if app.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let app = &mut *app;
        if msg >= WM_APP && msg < 0xC000 {
            // Messaggi delle sessioni indirizzati alla finestra "radice".
            let _ = PostMessageW(Some(main), msg, wp, lp);
            return LRESULT(0);
        }
        match msg {
            WM_SIZE => {
                app.external_layout(hwnd);
                LRESULT(0)
            }
            WM_ACTIVATE if (wp.0 & 0xFFFF) != 0 => {
                app.external_focus(hwnd);
                LRESULT(0)
            }
            WM_SETFOCUS => {
                app.external_focus(hwnd);
                LRESULT(0)
            }
            WM_SYSCOMMAND if (wp.0 & 0xFFF0) == SC_REATTACH => {
                app.reattach(hwnd);
                LRESULT(0)
            }
            WM_CLOSE => {
                app.close_external(hwnd);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let br = CreateSolidBrush(theme::cref(pal().content));
                FillRect(hdc, &ps.rcPaint, br);
                let _ = DeleteObject(br.into());
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// `tray`: avvio con Windows, la finestra resta nascosta (solo icona nell'area di notifica).
pub fn create(tray: bool) -> HWND {
    let store = Store::load();
    let ui = store.ui.clone();
    crate::onepass::configure(&store.onepassword);
    crate::onepass::remove_old_index();
    crate::rdp::set_auto_reconnect(!ui.rdp_no_retry);
    crate::rdp::set_drop_paste(!ui.rdp_drop_manual);
    crate::rdp::set_server_check(!ui.rdp_no_server_check);
    crate::i18n::apply(&ui.lang);
    theme::apply_mode(&ui.theme);
    let app = Box::new(App {
        hwnd: HWND::default(),
        collapsed: ui.collapsed.iter().cloned().collect(),
        search_collapsed: HashSet::new(),
        last_filter: String::new(),
        update_busy: false,
        update_asked: String::new(),
        quitting_update: false,
        skip_save: false,
        store,
        sessions: Vec::new(),
        next_session: 1,
        search: HWND::default(),
        search_font: HFONT::default(),
        search_brush: HBRUSH::default(),
        canvas: RefCell::new(Canvas::new(HWND::default())),
        hits: RefCell::new(Vec::new()),
        dpi: 96,
        sidebar: if ui.sidebar >= 200 { ui.sidebar as f32 } else { 290.0 },
        dragging: false,
        nav_drag: None,
        tab_drag: None,
        external: Vec::new(),
        thumbs: HashMap::new(),
        overview: false,
        ov_zoom: 300.0,
        table_sort: (0, true),
        col_drag: None,
        table_col_w: RefCell::new(Vec::new()),
        table_path: RefCell::new(String::new()),
        table_sel: None,
        pw_cache: RefCell::new(HashMap::new()),
        nav_hidden: ui.sidebar_hidden,
        nav_peek: false,
        peek_kbd: false,
        peek_hover: 0,
        peek_out: 0,
        peek_t: 0.0,
        peek_focus: false,
        dock_t: 1.0,
        dock_anim: false,
        tab_colors: HashMap::new(),
        closed: Vec::new(),
        attention: HashSet::new(),
        last_notice: None,
        ah_last: Cell::new(false),
        side_hits: Cell::new(usize::MAX),
        nav_force: false,
        rows: Vec::new(),
        sel: None,
        nav_scroll: 0.0,
        hover: None,
        tracking: false,
        tip_for: None,
        active: 0,
        last_focus: HWND::default(),
        status: None,
        syncing: HashSet::new(),
        sync_interactive: HashSet::new(),
        clip_secret: None,
        dash_scroll: 0.0,
        dash_h: Cell::new(0.0),
        icon_big: HICON::default(),
        icon_small: HICON::default(),
        hotkey_ok: false,
        taskbar_created: 0,
        peek_icon: RECT::default(),
        peek_ticks: 0,
        peek_away: 0,
        ws_queue: Default::default(),
        ws_wait: None,
        ws_n0: 0,
        ws_cred_pending: false,
        ws_focus: 0,
        ws_name: String::new(),
        ws_is_ws: false,
        multi: HashSet::new(),
        tab_sel: HashSet::new(),
        multi_cred: HashSet::new(),
        anchor: None,
        click_mods: (false, false),
        ffilter: HWND::default(),
        ffilter_rect: Cell::new(None),
        ffilter_key: RefCell::new(None),
        table_ids: RefCell::new(Vec::new()),
        copy_tables: RefCell::new(Vec::new()),
        copy_ctx: RefCell::new(String::new()),
    });
    let app = Box::into_raw(app);
    unsafe {
        let (x, y, w_, h_) = if ui.w > 300 && ui.h > 200 { (ui.x, ui.y, ui.w, ui.h) } else { (CW_USEDEFAULT, CW_USEDEFAULT, 1440, 920) };
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            windows::core::w!("Omnix"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x,
            y,
            w_,
            h_,
            None,
            None,
            Some(GetModuleHandleW(None).unwrap().into()),
            Some(app as *const c_void),
        )
        .expect("CreateWindow");
        if !tray {
            let _ = ShowWindow(hwnd, if ui.maximized { SW_SHOWMAXIMIZED } else { SW_SHOW });
        }
        let _ = PostMessageW(Some(hwnd), WM_STARTUP, WPARAM(0), LPARAM(0));
        hwnd
    }
}

/// Apre una connessione per nome (o host) oppure una connessione rapida.
pub fn connect_by_name(main: HWND, name: &str) {
    unsafe {
        let p = GetWindowLongPtrW(main, GWLP_USERDATA) as *mut App;
        if p.is_null() {
            return;
        }
        let app = &mut *p;
        let lower = name.to_lowercase();
        let found = app
            .store
            .connections
            .iter()
            .find(|c| c.name.to_lowercase() == lower)
            .or_else(|| app.store.connections.iter().find(|c| c.host.to_lowercase() == lower))
            .cloned();
        match found {
            Some(c) => {
                app.sel = Some(Key::Conn(c.id));
                app.open_session(c)
            }
            None => app.quick_connect(name),
        }
    }
}

fn is_edit(h: HWND) -> bool {
    let mut buf = [0u16; 32];
    let n = unsafe { GetClassNameW(h, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n]).eq_ignore_ascii_case("Edit")
}

/// Scorciatoie globali, intercettate nel ciclo dei messaggi prima del dispatch.
pub fn handle_accelerator(main: HWND, msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN && msg.message != WM_SYSKEYDOWN {
        return false;
    }
    if unsafe { GetAncestor(msg.hwnd, GA_ROOT) } != main {
        return false;
    }
    let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
    let vk = VIRTUAL_KEY(msg.wParam.0 as u16);
    let cmd = match (ctrl, shift, vk) {
        (true, false, VK_TAB) => M_NEXT_TAB,
        (true, true, VK_TAB) => M_PREV_TAB,
        (true, _, VK_F4) => M_CLOSE_TAB,
        (true, true, VK_F) => M_SEARCH,
        (true, true, VK_RETURN) => M_FULLSCREEN,
        (true, true, VK_D) => M_DASHBOARD,
        (true, true, VK_B) => M_TOGGLE_NAV,
        (true, true, VK_O) => M_OVERVIEW,
        (true, true, VK_T) => M_REOPEN_CLOSED,
        // Ctrl+, solo fuori dalle sessioni (finestra principale o caselle di ricerca): in RDP e
        // nei terminali il tasto va al programma remoto.
        (true, false, VK_OEM_COMMA) if msg.hwnd == main || is_edit(msg.hwnd) => M_OPTIONS,
        _ => return false,
    };
    unsafe {
        let _ = PostMessageW(Some(main), WM_COMMAND, WPARAM(cmd as usize), LPARAM(0));
    }
    true
}

/// Icona delle voci dei menu (pannello, schede, nuovo, impostazioni).
fn menu_glyph(id: u16) -> Option<char> {
    Some(match id {
        M_CONNECT => glyph::PLAY,
        M_EXTERNAL => glyph::OPEN_EXTERNAL,
        M_FILES | M_TAB_FILES => glyph::TRANSFER,
        M_EDIT => glyph::EDIT,
        M_DUPLICATE => glyph::COPY,
        M_DELETE => glyph::DELETE,
        M_FAVORITE => glyph::STAR,
        M_COPY_USER | M_TAB_COPY => glyph::PERSON,
        M_COPY_PASS => glyph::KEY,
        n if n == M_TAB_COPY + 1 => glyph::KEY,
        n if n == M_TAB_COPY + 2 => glyph::NETWORK,
        n if n == M_TAB_COPY + 3 => glyph::GLOBE,
        M_COPY_IP => glyph::NETWORK,
        M_COPY_HOST => glyph::GLOBE,
        M_COLOR => glyph::PALETTE,
        M_ICON => glyph::PICTURE,
        M_NEW_RDP => glyph::MONITOR,
        M_NEW_SSH => glyph::TERMINAL,
        M_NEW_VNC => glyph::VNC,
        M_NEW_LOCAL => glyph::LOCAL_TERM,
        M_VNC_CAD | M_TABS_CAD => glyph::KEY,
        M_ADD_VC => glyph::VMWARE,
        M_ADD_PVE => glyph::PROXMOX,
        M_IMPORT | M_IMPORT_RDM => glyph::IMPORT,
        M_RECONNECT | M_TABS_RECONNECT => glyph::REFRESH,
        M_TMUX_KILL => glyph::DELETE,
        M_FULLSCREEN => glyph::FULLSCREEN,
        M_DETACH => glyph::NEW_WINDOW,
        M_CLOSE_TAB | M_TABS_CLOSE => glyph::CLOSE,
        M_REOPEN_CLOSED => glyph::HISTORY,
        M_SPOTLIGHT => glyph::SEARCH,
        M_TOGGLE_NAV => glyph::OPEN_PANE,
        M_CREDS => glyph::KEY,
        M_RULES => glyph::FILTER,
        M_CMDS => glyph::TERMINAL,
        M_VCENTER => glyph::CLOUD,
        M_SYNC => glyph::SYNC,
        M_OPTIONS => glyph::SETTINGS,
        M_ABOUT => glyph::INFO,
        M_ONEPASS | M_OP_LINK => glyph::KEY,
        M_RDP_RETRY => glyph::REFRESH,
        M_UPDATE_CHECK => glyph::SYNC,
        M_AUTOSTART => glyph::PLAY,
        M_NOTIFY => glyph::INFO,
        M_WS_OPEN => glyph::PLAY,
        M_WS_OPEN_ONLY => glyph::GRID,
        M_WS_UPDATE => glyph::SYNC,
        M_WS_RENAME => glyph::EDIT,
        M_WS_DELETE => glyph::DELETE,
        M_WS_SAVE | M_WS_SAVE_LAST | M_WS_ADD_NEW => glyph::ADD,
        M_WS_REOPEN => glyph::HISTORY,
        M_CRED_EDIT => glyph::EDIT,
        M_CRED_DUP => glyph::COPY,
        M_CRED_COPY_USER => glyph::PERSON,
        M_CRED_NEW => glyph::ADD,
        M_CRED_DEL | M_GW_DEL => glyph::DELETE,
        M_GW_EDIT | M_DESC | M_RENAME_FOLDER | M_CRED_FOLDER_RENAME => glyph::EDIT,
        M_NEW_FOLDER | M_CRED_FOLDER_NEW => glyph::FOLDER,
        M_DEL_FOLDER | M_CRED_FOLDER_DEL => glyph::DELETE,
        M_GW_NEW => glyph::NETWORK,
        _ => return None,
    })
}

/// Custom attribute della VM da mostrare (tooltip delle schede, Dashboard), come li ha
/// configurati la sorgente vCenter: icona, etichetta, ordine; esclusi quelli nascosti o
/// sensibili. Gli attributi non ancora configurati usano la presentazione iniziale.
fn vm_attr_rows(sources: &[crate::vcenter::VcenterSource], conn: &Connection, vm: &crate::vcenter::VmInfo) -> Vec<(char, String, String)> {
    let src = crate::vcenter::source_of(sources, conn);
    let mut rows: Vec<(usize, String, char, String, String)> = vm
        .fields
        .iter()
        .filter(|(_, v)| !v.trim().is_empty())
        .filter_map(|(k, v)| {
            let len = v.chars().count();
            let view = match src {
                Some(s) => s.attr_view(k, len),
                None => crate::vcenter::AttrView::default_for(k, len),
            };
            if !view.show || view.sensitive {
                return None;
            }
            let pos = src.and_then(|s| s.attrs.iter().position(|a| a.name == view.name)).unwrap_or(usize::MAX);
            Some((pos, k.clone(), crate::look::attr_icon(&view.icon), view.display_label(), v.replace('\n', " ")))
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    rows.into_iter().map(|(_, _, g, l, v)| (g, l, v)).collect()
}

/// La connessione può aprire «Trasferisci file» (SFTP).
fn has_files(c: &Connection) -> bool {
    c.protocol == Protocol::Ssh && !c.host.trim().is_empty()
}

fn proto_color(p: Protocol) -> u32 {
    match p {
        Protocol::Rdp => pal().rdp,
        Protocol::Ssh => pal().ssh,
        Protocol::Vnc => pal().vnc,
        Protocol::Local => pal().local,
    }
}

fn proto_glyph(p: Protocol) -> char {
    match p {
        Protocol::Rdp => glyph::MONITOR,
        Protocol::Ssh => glyph::TERMINAL,
        Protocol::Vnc => glyph::VNC,
        Protocol::Local => glyph::LOCAL_TERM,
    }
}

fn status_color(s: Status) -> u32 {
    match s {
        Status::Connected => pal().ok,
        Status::Connecting => pal().warn,
        Status::Disconnected => pal().text_faint,
    }
}

fn status_label(s: Status) -> &'static str {
    match s {
        Status::Connected => t!("Connesso", "Connected"),
        Status::Connecting => t!("Connessione in corso…", "Connecting…"),
        Status::Disconnected => t!("Disconnesso", "Disconnected"),
    }
}

/// Un termine del campo Filtra: parola libera o `campo:valore`, eventualmente negato con "-".
#[derive(Clone, Debug, PartialEq)]
struct FilterTerm {
    field: Option<String>,
    value: String,
    neg: bool,
}

impl FilterTerm {
    fn to_text(&self) -> String {
        let q = |v: &str| if v.contains(' ') { format!("\"{v}\"") } else { v.to_string() };
        let neg = if self.neg { "-" } else { "" };
        match &self.field {
            Some(f) => format!("{neg}{}:{}", q(f), q(&self.value)),
            None => format!("{neg}{}", q(&self.value)),
        }
    }
}

/// Divide il testo del filtro in termini: spazi come separatori, virgolette per tenere
/// insieme più parole (`supporto:"in scadenza"`, `"business unit":vendite`).
fn parse_filter(s: &str) -> Vec<FilterTerm> {
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for ch in s.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                cur.push(ch);
            }
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    let unq = |v: &str| v.replace('"', "").trim().to_lowercase();
    tokens
        .into_iter()
        .filter_map(|t| {
            let (neg, t) = match t.strip_prefix('-') {
                Some(rest) if !rest.is_empty() => (true, rest.to_string()),
                _ => (false, t),
            };
            // "campo:valore": i due punti fuori dalle virgolette, con un campo non vuoto.
            let mut q = false;
            let colon = t.char_indices().find(|&(_, c)| {
                if c == '"' {
                    q = !q;
                }
                c == ':' && !q
            });
            match colon {
                Some((i, _)) if i > 0 && !unq(&t[..i]).is_empty() && !t[i + 1..].starts_with("//") => {
                    Some(FilterTerm { field: Some(unq(&t[..i]).replace('_', " ")), value: unq(&t[i + 1..]), neg })
                }
                _ => {
                    let v = unq(&t);
                    if v.is_empty() { None } else { Some(FilterTerm { field: None, value: v, neg }) }
                }
            }
        })
        .collect()
}

/// Nuovo percorso della cartella `path` spostata dentro `target` ("" = primo livello). None se
/// è già lì o se finirebbe dentro se stessa.
fn moved_folder(path: &str, target: &str) -> Option<String> {
    if target == parent_folder(path) || target == path || target.starts_with(&format!("{path}/")) {
        return None;
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    Some(if target.is_empty() { name.to_string() } else { format!("{target}/{name}") })
}

fn norm_group(g: &str) -> String {
    g.split('/').map(|p| p.trim()).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/")
}

impl App {
    // ---------------------------------------------------------------- geometria

    fn px(&self, v: f32) -> i32 {
        (v * self.dpi as f32 / 96.0).round() as i32
    }

    fn dip(&self, v: i32) -> f32 {
        v as f32 * 96.0 / self.dpi as f32
    }

    fn client_dip(&self) -> (f32, f32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        (self.dip(rc.right), self.dip(rc.bottom))
    }

    /// Colore della cartella o della più vicina cartella superiore che ne ha uno.
    fn folder_color(&self, path: &str) -> Option<u32> {
        crate::look::folder_color(&self.store.folders, &norm_group(path))
    }

    /// Per una cartella (di connessioni, credenziali o spazi di lavoro): gli stili della sua
    /// sezione e il percorso. None per le altre voci.
    fn folder_styles<'a>(&'a self, key: &'a Key) -> Option<(&'a crate::look::FolderStyles, &'a str)> {
        match key {
            Key::Folder(p) => Some((&self.store.folders, p)),
            Key::CredFolder(p) => Some((&self.store.cred_styles, p)),
            Key::WorkFolder(p) => Some((&self.store.ws_styles, p)),
            _ => None,
        }
    }

    /// Stili delle cartelle di una sezione, da modificare.
    fn styles_mut(&mut self, sec: Option<Sec>) -> &mut crate::look::FolderStyles {
        match sec {
            None => &mut self.store.folders,
            Some(Sec::Cred) => &mut self.store.cred_styles,
            Some(Sec::Ws) => &mut self.store.ws_styles,
        }
    }

    /// Colore che un profilo o uno spazio di lavoro eredita dalla sua cartella.
    fn item_color(&self, key: &Key) -> Option<u32> {
        let (styles, key) = match key {
            Key::Cred(_) => (&self.store.cred_styles, key.clone()),
            Key::Work(id) | Key::FavWork(id) => (&self.store.ws_styles, Key::Work(*id)),
            _ => return None,
        };
        let folder = self.item_folder(&key).filter(|f| !f.is_empty())?;
        crate::look::folder_color(styles, &folder)
    }

    /// Colore: quello della connessione, poi quello di una regola, poi quello della cartella.
    fn conn_color(&self, c: &Connection) -> Option<u32> {
        crate::look::color(&c.color)
            .or_else(|| crate::rules::color(&self.store.rules, c).and_then(crate::look::color))
            .or_else(|| self.folder_color(&c.group))
    }

    fn conn_glyph(&self, c: &Connection) -> char {
        crate::look::icon(&c.icon)
            .or_else(|| crate::rules::icon(&self.store.rules, c).and_then(crate::look::icon))
            .unwrap_or(proto_glyph(c.protocol))
    }

    /// Profilo temporaneo per un elemento 1Password collegato alla connessione (letto con l'app).
    /// Credenziale effettiva della connessione e da dove viene (vedi `Store::credential_for`).
    fn cred_for(&self, c: &Connection) -> (Option<Credential>, String) {
        self.store.credential_for(c)
    }

    /// Profilo che "Automatica" userebbe per questa connessione (la prima regola che assegna una
    /// credenziale), da mostrare nell'editor.
    fn auto_profile(&self, c: &Connection) -> Option<u64> {
        let mut probe = c.clone();
        probe.credential_manual = false;
        probe.credential = 0;
        probe.op_link = None;
        match self.store.effective_credential(&probe) {
            (id, Some(_)) if id != 0 && self.store.credential(id).is_some() => Some(id),
            _ => None,
        }
    }

    /// Larghezza del pannello connessioni disegnato (0 se nascosto). Con "nascondi
    /// automaticamente" è quella del pannello sopra il contenuto, se mostrato.
    fn sb(&self) -> f32 {
        if self.autohide_on() {
            return if self.nav_peek || self.peek_t > 0.0 { self.panel_w() } else { 0.0 };
        }
        self.docked_w()
    }

    /// Spostamento orizzontale del pannello che scorre (0 = tutto dentro, -larghezza = fuori).
    fn peek_dx(&self) -> f32 {
        let t = if self.autohide_on() {
            self.peek_t
        } else if self.dock_anim {
            self.dock_t
        } else {
            return 0.0;
        };
        // Rallenta alla fine (ease-out cubica).
        let e = 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3);
        -(self.panel_w() + 1.0) * (1.0 - e)
    }

    /// Larghezza effettivamente visibile del pannello (per il ritaglio della sessione).
    fn peek_visible(&self) -> f32 {
        (self.sb() + self.peek_dx()).max(0.0)
    }

    fn peek_animating(&self) -> bool {
        self.autohide_on() && ((self.nav_peek && self.peek_t < 1.0) || (!self.nav_peek && self.peek_t > 0.0))
    }

    /// Un passo dell'animazione del pannello.
    fn anim_tick(&mut self) {
        let step = ANIM_STEP_MS as f32 / ANIM_MS;
        if self.dock_anim {
            // Pannello agganciato: il contenuto si allarga/restringe insieme al pannello.
            let target = if self.nav_visible() { 1.0 } else { 0.0 };
            self.dock_t = if target > self.dock_t { (self.dock_t + step).min(1.0) } else { (self.dock_t - step).max(0.0) };
            if self.dock_t == target || self.autohide_on() {
                self.dock_anim = false;
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_ANIM);
                }
                self.layout();
                if self.peek_focus && self.nav_visible() {
                    unsafe {
                        let _ = SetFocus(Some(self.search));
                        send(self.search, EM_SETSEL, 0, -1);
                    }
                }
                self.peek_focus = false;
                self.invalidate();
                return;
            }
            self.layout();
            self.invalidate();
            return;
        }
        self.peek_t = if self.nav_peek { (self.peek_t + step).min(1.0) } else { (self.peek_t - step).max(0.0) };
        if !self.autohide_on() {
            self.peek_t = 0.0;
        }
        if !self.peek_animating() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_ANIM);
            }
            // Fine: casella di ricerca al suo posto (o nascosta) e focus se richiesto.
            self.layout();
            if self.nav_peek && self.peek_focus {
                unsafe {
                    let _ = SetFocus(Some(self.search));
                    send(self.search, EM_SETSEL, 0, -1);
                }
            }
            self.peek_focus = false;
            return;
        }
        self.position_sessions();
        self.invalidate();
    }

    fn panel_w(&self) -> f32 {
        let (w, _) = self.client_dip();
        self.sidebar.clamp(200.0, (w - 300.0).max(200.0))
    }

    /// Larghezza del pannello quando occupa spazio accanto al contenuto.
    fn docked_w(&self) -> f32 {
        if self.dock_anim || self.nav_visible() {
            self.panel_w()
        } else {
            0.0
        }
    }

    /// Spazio riservato al pannello a sinistra di schede, contenuto e barra di stato.
    fn reserve(&self) -> f32 {
        if self.autohide_on() {
            0.0
        } else {
            (self.docked_w() + self.peek_dx()).max(0.0)
        }
    }

    /// "Nascondi automaticamente" attivo: solo con sessioni aperte (altrimenti pannello fisso).
    fn autohide_on(&self) -> bool {
        self.store.ui.nav_autohide && !self.sessions.is_empty()
    }

    /// Mostra o nasconde il pannello sopra il contenuto.
    fn set_peek(&mut self, on: bool, kbd: bool) {
        if self.nav_peek == on {
            if on && kbd {
                self.peek_kbd = true;
            }
            return;
        }
        self.nav_peek = on;
        self.peek_kbd = on && kbd;
        self.peek_out = 0;
        self.peek_hover = 0;
        if !on && unsafe { GetFocus() } == self.search && self.active > 0 {
            self.sessions[self.active - 1].focus();
        }
        self.layout();
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_ANIM, ANIM_STEP_MS, None);
        }
    }

    /// Controllo periodico del mouse (solo con "nascondi automaticamente").
    fn nav_tick(&mut self) {
        if !self.autohide_on() {
            if self.nav_peek {
                self.nav_peek = false;
                self.layout();
            }
            return;
        }
        unsafe {
            // Trascinamenti nel pannello (connessioni, larghezza): non si tocca niente. Conta solo
            // la cattura della finestra principale: RDP e terminale catturano il mouse per conto loro.
            if GetCapture() == self.hwnd || self.nav_drag.is_some() || self.dragging {
                self.peek_hover = 0;
                return;
            }
            let fg = GetForegroundWindow();
            if fg != self.hwnd {
                self.peek_hover = 0;
                // Un menu o una finestra di dialogo di Omnix (di proprietà della finestra
                // principale): il pannello resta com'è.
                if !fg.is_invalid() && GetAncestor(fg, GA_ROOTOWNER) == self.hwnd {
                    return;
                }
                // Un'altra applicazione (o una finestra separata di Omnix): il pannello si richiude.
                if self.nav_peek {
                    self.set_peek(false, false);
                }
                return;
            }
        }
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
            let _ = ScreenToClient(self.hwnd, &mut pt);
        }
        let (x, y) = (self.dip(pt.x), self.dip(pt.y));
        let (w, h) = self.client_dip();
        let inside = x >= 0.0 && y >= 0.0 && x < w && y < h;
        if self.peek_animating() {
            return;
        }
        if !self.nav_peek {
            // Una breve sosta sul bordo, per non aprirlo passando di lì per caso.
            if inside && x < NAV_EDGE {
                self.peek_hover += 1;
                if self.peek_hover >= 2 {
                    self.set_peek(true, false);
                }
            } else {
                self.peek_hover = 0;
            }
            return;
        }
        if inside && x <= self.sb() + 8.0 {
            self.peek_out = 0;
            self.peek_kbd = false;
        } else if self.peek_kbd {
            // Aperto da tastiera: si chiude quando il focus passa alla sessione.
            let f = unsafe { GetFocus() };
            if f != self.search && f != self.hwnd {
                self.set_peek(false, false);
            }
        } else {
            self.peek_out += 1;
            if self.peek_out >= 4 {
                self.set_peek(false, false);
            }
        }
    }

    fn toggle_autohide(&mut self) {
        self.store.ui.nav_autohide = !self.store.ui.nav_autohide;
        // Appena reso "non fisso" (il mouse è ancora sulla puntina): il pannello resta aperto
        // sopra la sessione, vero e cliccabile, e si richiude quando il mouse esce. Se sparisse
        // subito, la sessione allargata mostrerebbe per un po' la sua immagine non cliccabile.
        let peek = self.autohide_on();
        self.nav_peek = peek;
        self.peek_t = if peek { 1.0 } else { 0.0 };
        self.peek_kbd = false;
        self.peek_out = 0;
        self.peek_hover = 0;
        unsafe {
            if self.store.ui.nav_autohide {
                SetTimer(Some(self.hwnd), TIMER_NAV, 120, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), TIMER_NAV);
            }
        }
        self.save();
        self.layout();
        self.set_status(
            if self.store.ui.nav_autohide {
                t!(
                    "Pannello nascosto automaticamente con sessioni aperte: porta il mouse sul bordo sinistro per mostrarlo.",
                    "Panel auto-hidden while sessions are open: move the mouse to the left edge to show it."
                )
            } else {
                t!("Pannello fisso.", "Panel pinned.")
            },
            pal().ok,
        );
    }

    /// Il pannello si nasconde da solo sotto questa larghezza della finestra (DIP).
    fn nav_auto_hidden(&self) -> bool {
        let (w, _) = self.client_dip();
        w > 0.0 && w < NAV_AUTO_HIDE_W
    }

    fn nav_visible(&self) -> bool {
        !self.nav_hidden && (self.nav_force || !self.nav_auto_hidden())
    }

    fn toggle_nav(&mut self) {
        if self.autohide_on() {
            let on = !self.nav_peek;
            self.set_peek(on, true);
            self.peek_focus = on;
            return;
        }
        if self.nav_visible() {
            self.nav_hidden = true;
            self.nav_force = false;
        } else {
            self.nav_hidden = false;
            self.nav_force = self.nav_auto_hidden();
        }
        // Entra/esce con un'animazione; il focus alla ricerca arriva quando è al suo posto.
        self.dock_t = if self.nav_visible() { 0.0 } else { 1.0 };
        self.dock_anim = true;
        self.peek_focus = self.nav_visible();
        self.layout();
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_ANIM, ANIM_STEP_MS, None);
            if self.nav_visible() {
                let _ = SetFocus(Some(self.hwnd));
            } else if self.active > 0 {
                self.sessions[self.active - 1].focus();
            } else {
                let _ = SetFocus(Some(self.hwnd));
            }
        }
    }

    fn list_rect(&self) -> R {
        let (_, h) = self.client_dip();
        R::new(0.0, LIST_Y, self.sb(), (h - LIST_Y).max(0.0))
    }

    fn content_rect(&self) -> R {
        let (w, h) = self.client_dip();
        let x = self.reserve() + 1.0;
        R::new(x, TABBAR_H, (w - x).max(0.0), (h - TABBAR_H - STATUS_H).max(0.0))
    }

    fn search_box(&self) -> R {
        R::new(12.0, HEADER_H, self.sb() - 24.0, SEARCH_H)
    }

    // ---------------------------------------------------------------- creazione / tema

    fn on_create(&mut self, hwnd: HWND) {
        self.hwnd = hwnd;
        unsafe {
            SetTimer(Some(hwnd), TIMER_THUMBS, 2500, None);
            if self.store.ui.nav_autohide {
                SetTimer(Some(hwnd), TIMER_NAV, 120, None);
            }
        }
        self.dpi = dpi_of(hwnd);
        *self.canvas.borrow_mut() = Canvas::new(hwnd);
        unsafe {
            self.search = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                windows::core::w!("EDIT"),
                PCWSTR::null(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                0,
                0,
                10,
                10,
                Some(hwnd),
                Some(HMENU(ID_SEARCH as isize as *mut c_void)),
                Some(GetModuleHandleW(None).unwrap().into()),
                None,
            )
            .unwrap();
            let cue = w(t!("Cerca o connetti (host, user@host)", "Search or connect (host, user@host)"));
            send(self.search, EM_SETCUEBANNER, 1, cue.0.as_ptr() as isize);
            let _ = SetWindowSubclass(self.search, Some(search_subclass), 1, hwnd.0 as usize);
            self.ffilter = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                windows::core::w!("EDIT"),
                PCWSTR::null(),
                WS_CHILD | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                0,
                0,
                10,
                10,
                Some(hwnd),
                Some(HMENU(ID_FFILTER as isize as *mut c_void)),
                Some(GetModuleHandleW(None).unwrap().into()),
                None,
            )
            .unwrap_or_default();
            let cue = w(t!("Filtra: nome, IP, sistema operativo, accesa/spenta, campi vCenter…", "Filter: name, IP, operating system, on/off, vCenter fields…"));
            send(self.ffilter, EM_SETCUEBANNER, 1, cue.0.as_ptr() as isize);
            let _ = SetWindowSubclass(self.ffilter, Some(ffilter_subclass), 2, hwnd.0 as usize);
        }
        self.apply_theme();
        self.rebuild_rows();
        unsafe {
            let _ = SetFocus(Some(self.search));
        }
        // Icona della finestra e dell'area di notifica.
        self.icon_big = crate::icon::app_icon(self.px(32.0));
        self.icon_small = crate::icon::app_icon(self.px(16.0));
        send(hwnd, WM_SETICON, ICON_BIG as usize, self.icon_big.0 as isize);
        send(hwnd, WM_SETICON, ICON_SMALL as usize, self.icon_small.0 as isize);
        self.taskbar_created = unsafe { RegisterWindowMessageW(windows::core::w!("TaskbarCreated")) };
        // Avvio con Windows attivo ma l'eseguibile registrato non c'è più (Omnix spostato):
        // si riallinea al percorso attuale.
        if let Some(cmd) = autostart_get() {
            let exe = cmd.trim().trim_start_matches('"').split('"').next().unwrap_or("").to_string();
            if !exe.is_empty() && !std::path::Path::new(&exe).exists() {
                autostart_set(true);
            }
        }
        self.tray_add();
        // Ricerca rapida globale: Alt+Spazio.
        self.hotkey_ok = unsafe { RegisterHotKey(Some(hwnd), HOTKEY_SPOTLIGHT, MOD_ALT | MOD_NOREPEAT, VK_SPACE.0 as u32) }.is_ok();
        if !self.hotkey_ok {
            self.set_status(
                t!(
                    "Alt+Spazio è già usato da un'altra applicazione (es. PowerToys Run): la ricerca rapida è disponibile dall'icona nell'area di notifica.",
                    "Alt+Space is already used by another application (e.g. PowerToys Run): quick search is available from the notification area icon."
                ),
                pal().warn,
            );
        }
    }

    // ---------------------------------------------------------------- tray / ricerca rapida

    fn tray_data(&self) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: self.icon_small,
            ..Default::default()
        };
        let tip: Vec<u16> = t!("Omnix - Alt+Spazio per la ricerca rapida", "Omnix - Alt+Space for quick search").encode_utf16().collect();
        let n = tip.len().min(nid.szTip.len() - 1);
        nid.szTip[..n].copy_from_slice(&tip[..n]);
        nid
    }

    fn tray_add(&self) {
        let mut nid = self.tray_data();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
            // Versione 4: niente tooltip standard, ma NIN_POPUPOPEN per l'anteprima delle sessioni.
            nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
        }
    }

    /// Rettangolo dell'icona di notifica; se non si trova, quello attorno al cursore.
    fn tray_icon_rect(&self) -> RECT {
        let id = NOTIFYICONIDENTIFIER { cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32, hWnd: self.hwnd, uID: 1, ..Default::default() };
        unsafe { Shell_NotifyIconGetRect(&id) }.unwrap_or_else(|_| {
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
            }
            RECT { left: pt.x - 8, top: pt.y - 8, right: pt.x + 8, bottom: pt.y + 8 }
        })
    }

    /// Miniature per l'anteprima: i terminali si ridisegnano anche con Omnix nascosta, per
    /// RDP resta l'ultima immagine catturata.
    fn peek_items(&mut self) -> (Vec<crate::traypeek::Item>, usize) {
        let n = self.sessions.len();
        let mut items = Vec::new();
        for i in 0..n.min(crate::traypeek::MAX) {
            if let Some(t) = self.sessions[i].snapshot() {
                self.thumbs.insert(self.sessions[i].id(), t);
            }
            let s = &self.sessions[i];
            let stored = self.store.get(s.conn().id);
            items.push(crate::traypeek::Item {
                title: s.title(),
                thumb: self.thumbs.get(&s.id()).cloned(),
                color: stored.and_then(|cn| self.conn_color(cn)).unwrap_or(proto_color(s.conn().protocol)),
                glyph: stored.map(|cn| self.conn_glyph(cn)).unwrap_or(proto_glyph(s.conn().protocol)),
                status: status_color(s.status()),
                attention: self.attention.contains(&s.id()),
            });
        }
        (items, n.saturating_sub(crate::traypeek::MAX))
    }

    fn peek_open(&mut self) {
        if crate::traypeek::is_open() {
            return;
        }
        let (items, more) = self.peek_items();
        self.peek_icon = self.tray_icon_rect();
        crate::traypeek::show(self.hwnd, self.peek_icon, items, more);
        self.peek_ticks = 0;
        self.peek_away = 0;
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_PEEK, 200, None);
        }
    }

    /// Ogni 200 ms: chiude l'anteprima quando il mouse lascia icona e anteprima, e una volta
    /// al secondo aggiorna le miniature.
    fn peek_tick(&mut self) {
        let Some(pr) = crate::traypeek::rect() else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_PEEK);
            }
            return;
        };
        let ir = self.peek_icon;
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        // Rettangolo che copre icona e anteprima (e lo spazio tra le due).
        let (l, t, r, b) = (ir.left.min(pr.left) - 4, ir.top.min(pr.top) - 4, ir.right.max(pr.right) + 4, ir.bottom.max(pr.bottom) + 4);
        let inside = pt.x >= l && pt.x < r && pt.y >= t && pt.y < b;
        self.peek_away = if inside { 0 } else { self.peek_away + 1 };
        if self.peek_away >= 2 {
            crate::traypeek::close();
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_PEEK);
            }
            return;
        }
        self.peek_ticks += 1;
        if self.peek_ticks % 5 == 0 {
            let (items, more) = self.peek_items();
            crate::traypeek::update(self.peek_icon, items, more);
        }
    }

    fn tray_remove(&self) {
        let nid = self.tray_data();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
    }

    /// Riporta in primo piano la finestra (dalla tray o da minimizzata).
    fn restore(&self) {
        crate::traypeek::close();
        unsafe {
            if !IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_SHOW);
            }
            if IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    fn tray_menu(&self) {
        crate::traypeek::close();
        let items = vec![
            crate::menu::Item::new(M_TRAY_OPEN, t!("Apri Omnix", "Open Omnix"), true, false).with_glyph(glyph::HOME),
            crate::menu::Item::new(M_SPOTLIGHT, if self.hotkey_ok { t!("Ricerca rapida\tAlt+Spazio", "Quick search\tAlt+Space") } else { t!("Ricerca rapida", "Quick search") }, true, false).with_glyph(glyph::SEARCH),
            crate::menu::Item::separator(),
            crate::menu::Item::new(M_EXIT, t!("Esci", "Exit"), true, false).with_glyph(glyph::EXIT),
        ];
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
        }
        if let Some(id) = crate::menu::popup(self.hwnd, items, pt.x, pt.y, 0.0) {
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_COMMAND, WPARAM(id as usize), LPARAM(0));
            }
        }
    }

    fn open_spotlight(&self) {
        let entries: Vec<crate::spotlight::Entry> = self
            .store
            .connections
            .iter()
            .filter(|c| !crate::vcenter::VmInfo::hidden_off(c, &self.store.vcenters, true))
            .map(|c| {
                let open: Vec<Status> = self.sessions.iter().chain(self.external.iter().map(|e| &e.session)).filter(|s| s.conn().id == c.id).map(|s| s.status()).collect();
                let mut extra = String::new();
                if let Some(vm) = &c.vm {
                    extra = format!("{} {} {} {}", vm.ip, vm.dns_name, vm.vm_name, vm.fields.values().cloned().collect::<Vec<_>>().join(" "));
                }
                crate::spotlight::Entry {
                    id: c.id,
                    name: c.display_name(),
                    host: c.host.clone(),
                    group: norm_group(&c.group),
                    protocol: c.protocol,
                    extra: format!("{extra} {}", c.username),
                    last_used: c.last_used,
                    dim: c.vm.as_ref().map(|v| !v.powered_on()).unwrap_or(false),
                    open: open.len(),
                    connected: open.contains(&Status::Connected),
                    workspace: false,
                    desc: c.description.trim().to_string(),
                }
            })
            .collect();
        let mut entries = entries;
        for w in &self.store.workspaces {
            let n = w.items.len();
            entries.push(crate::spotlight::Entry {
                id: w.id,
                name: w.name.clone(),
                host: if n == 1 { t!("1 connessione", "1 connection").to_string() } else { tf!("{n} connessioni", "{n} connections") },
                group: t!("Spazio di lavoro", "Workspace").into(),
                protocol: Protocol::Rdp,
                extra: w.items.iter().filter_map(|i| self.store.get(i.conn)).map(|c| c.display_name()).collect::<Vec<_>>().join(" "),
                last_used: w.last_used,
                dim: false,
                open: 0,
                connected: false,
                workspace: true,
                desc: String::new(),
            });
        }
        crate::spotlight::toggle(self.hwnd, entries);
    }

    /// Porta in primo piano una sessione già aperta della connessione (preferendo una connessa):
    /// la sua scheda nella finestra principale o la sua finestra separata. false se non ce n'è.
    fn focus_existing(&mut self, id: u64) -> bool {
        let rank = |s: &Session| match s.status() {
            Status::Connected => 0,
            Status::Connecting => 1,
            Status::Disconnected => 2,
        };
        let tab = self.sessions.iter().enumerate().filter(|(_, s)| s.conn().id == id).min_by_key(|(_, s)| rank(s)).map(|(i, s)| (i, rank(s)));
        let ext = self.external.iter().filter(|e| e.session.conn().id == id).min_by_key(|e| rank(&e.session)).map(|e| (e.frame, rank(&e.session)));
        match (tab, ext) {
            (Some((i, r)), e) if e.map(|(_, re)| r <= re).unwrap_or(true) => {
                self.restore();
                self.select_tab(i + 1);
                true
            }
            (_, Some((frame, _))) => {
                unsafe {
                    if IsIconic(frame).as_bool() {
                        let _ = ShowWindow(frame, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(frame);
                }
                self.external_focus(frame);
                true
            }
            _ => false,
        }
    }

    fn apply_theme(&mut self) {
        theme::style_window(self.hwnd);
        unsafe {
            if !self.search_font.is_invalid() {
                let _ = DeleteObject(self.search_font.into());
            }
            if !self.search_brush.is_invalid() {
                let _ = DeleteObject(self.search_brush.into());
            }
            let face = w("Segoe UI Variable Text");
            self.search_font = CreateFontW(
                -self.px(13.0),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_TT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                face.pcwstr(),
            );
            self.search_brush = CreateSolidBrush(theme::cref(pal().input));
            send(self.search, WM_SETFONT, self.search_font.0 as usize, 1);
            let m = self.px(2.0) as usize;
            send(self.search, EM_SETMARGINS, (EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize, ((m << 16) | m) as isize);
            send(self.ffilter, WM_SETFONT, self.search_font.0 as usize, 1);
            send(self.ffilter, EM_SETMARGINS, (EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize, ((m << 16) | m) as isize);
        }
        theme::style_control(self.search, theme::ControlKind::Edit);
        theme::style_control(self.ffilter, theme::ControlKind::Edit);
        self.layout();
        for s in &self.sessions {
            s.repaint();
        }
        self.invalidate();
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    // ---------------------------------------------------------------- layout

    fn layout(&mut self) {
        if !self.nav_auto_hidden() {
            self.nav_force = false;
        }
        self.sync_search();
        self.position_sessions();
        self.clamp_scroll();
        self.invalidate();
    }

    /// Casella di ricerca (EDIT nativo) visibile e posizionata come il pannello.
    fn sync_search(&self) {
        let sbx = self.search_box();
        let edit_h = 20.0;
        unsafe {
            let show = self.sb() > 0.0 && !self.peek_animating() && !self.dock_anim && (!self.autohide_on() || self.nav_peek);
            let _ = ShowWindow(self.search, if show { SW_SHOWNA } else { SW_HIDE });
            let _ = MoveWindow(
                self.search,
                self.px(sbx.x + 34.0),
                self.px(sbx.y + (sbx.h - edit_h) / 2.0),
                self.px(sbx.w - 34.0 - 30.0),
                self.px(edit_h),
                true,
            );
            if self.sb() > 0.0 {
                // Sopra le sessioni (il pannello mostrato sopra il contenuto le copre).
                let _ = SetWindowPos(self.search, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    fn position_sessions(&self) {
        // Aperta la prima sessione o chiusa l'ultima: il pannello passa da fisso a nascosto.
        if self.ah_last.get() != self.autohide_on() {
            self.ah_last.set(self.autohide_on());
            self.sync_search();
            self.invalidate();
        }
        let c = self.content_rect();
        let rc = RECT { left: self.px(c.x), top: self.px(c.y), right: self.px(c.right()), bottom: self.px(c.bottom()) };
        if self.dock_anim {
            // Animazione del pannello agganciato: la sessione attiva scorre senza cambiare
            // dimensione, larga quanto il contenuto senza pannello (la finestra ritaglia la parte
            // che esce a destra). Ridimensionarla a ogni passo costringerebbe ogni controllo RDP
            // a ridisegnarsi e a chiedere una nuova risoluzione; le sessioni nascoste non si
            // toccano. A fine animazione layout() le rimette tutte alla misura giusta.
            if self.active > 0 {
                let (w, _) = self.client_dip();
                let full = RECT { left: rc.left, top: rc.top, right: rc.left + self.px((w - 1.0).max(0.0)), bottom: rc.bottom };
                self.sessions[self.active - 1].show(&full, true);
            }
            return;
        }
        // Pannello sopra il contenuto: la sessione non si ridimensiona (una sessione RDP
        // cambierebbe risoluzione), viene solo ritagliata dove c'è il pannello.
        let cut = if self.autohide_on() && self.peek_visible() > 0.0 { self.px(self.peek_visible() + 1.0) - rc.left } else { 0 };
        for (i, s) in self.sessions.iter().enumerate() {
            s.show(&rc, self.active == i + 1);
            unsafe {
                if cut > 0 {
                    let rgn = windows::Win32::Graphics::Gdi::CreateRectRgn(cut, 0, rc.right - rc.left, rc.bottom - rc.top);
                    windows::Win32::Graphics::Gdi::SetWindowRgn(s.hwnd(), Some(rgn), true);
                } else {
                    windows::Win32::Graphics::Gdi::SetWindowRgn(s.hwnd(), None, true);
                }
            }
        }
    }

    // ---------------------------------------------------------------- navigatore

    fn rebuild_rows(&mut self) {
        let filter = get_text(self.search).trim().to_lowercase();
        let mut conns: Vec<&Connection> = self
            .store
            .connections
            .iter()
            .filter(|c| {
                !crate::vcenter::VmInfo::hidden_off(c, &self.store.vcenters, !filter.is_empty())
            })
            .filter(|c| {
                filter.is_empty()
                    || [&c.name, &c.host, &c.group, &c.username, &c.notes, &c.description].iter().any(|f| f.to_lowercase().contains(&filter))
                    || c.vm.as_ref().map(|v| {
                        v.ip.contains(&filter)
                            || v.dns_name.to_lowercase().contains(&filter)
                            || v.fields.values().any(|f| f.to_lowercase().contains(&filter))
                    }).unwrap_or(false)
            })
            .collect();
        conns.sort_by_key(|c| (norm_group(&c.group).to_lowercase(), c.display_name().to_lowercase()));

        let mut folders = BTreeSet::new();
        for c in &conns {
            let g = norm_group(&c.group);
            let mut acc = String::new();
            for part in g.split('/').filter(|p| !p.is_empty()) {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(part);
                folders.insert(acc.clone());
            }
        }

        // Visita ricorsiva: a ogni livello prima le voci in ordine scelto a mano
        // (`store.order`), poi le altre (sottocartelle, poi connessioni, in ordine alfabetico).
        enum Item<'a> {
            Folder(&'a String),
            Conn(&'a Connection),
        }
        fn visit(
            path: &str,
            depth: usize,
            folders: &BTreeSet<String>,
            conns: &[&Connection],
            collapsed: &HashSet<String>,
            order: &std::collections::BTreeMap<String, Vec<String>>,
            out: &mut Vec<Row>,
        ) {
            let mut items: Vec<(String, Item)> = Vec::new();
            for f in folders.iter().filter(|f| parent_folder(f) == path) {
                items.push((format!("f:{}", f.rsplit('/').next().unwrap_or(f)), Item::Folder(f)));
            }
            for c in conns.iter().filter(|c| norm_group(&c.group) == path) {
                items.push((format!("c:{}", c.id), Item::Conn(c)));
            }
            if let Some(o) = order.get(path) {
                items.sort_by_key(|(k, _)| o.iter().position(|x| x == k).unwrap_or(usize::MAX));
            }
            for (_, it) in items {
                match it {
                    Item::Folder(f) => {
                        let expanded = !collapsed.contains(f);
                        let count = conns.iter().filter(|c| {
                            let g = norm_group(&c.group);
                            g == *f || g.starts_with(&format!("{f}/"))
                        }).count();
                        out.push(Row {
                            key: Key::Folder(f.clone()),
                            depth,
                            label: f.rsplit('/').next().unwrap_or(f).to_string(),
                            sub: String::new(),
                            proto: None,
                            expanded,
                            count,
                            dim: false,
                        });
                        if expanded {
                            visit(f, depth + 1, folders, conns, collapsed, order, out);
                        }
                    }
                    Item::Conn(c) => out.push(Row {
                        key: Key::Conn(c.id),
                        depth,
                        label: c.display_name(),
                        sub: if !c.protocol.is_remote() || c.name.trim().is_empty() || c.name.eq_ignore_ascii_case(&c.host) { String::new() } else { c.host.clone() },
                        proto: Some(c.protocol),
                        expanded: false,
                        count: 0,
                        dim: c.vm.as_ref().map(|v| !v.powered_on()).unwrap_or(false),
                    }),
                }
            }
        }
        for f in &self.store.folder_list {
            let f = norm_group(f);
            if !filter.is_empty() && !f.to_lowercase().contains(&filter) {
                continue;
            }
            let mut acc = String::new();
            for part in f.split('/').filter(|p| !p.is_empty()) {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(part);
                folders.insert(acc.clone());
            }
        }
        let collapsed = if filter.is_empty() { &self.collapsed } else { &self.search_collapsed };
        let mut rows = Vec::new();

        // Preferiti (connessioni e spazi di lavoro), in cima.
        let mut favs: Vec<(String, Row)> = Vec::new();
        for c in conns.iter().filter(|c| c.favorite) {
            favs.push((
                format!("c:{}", c.id),
                Row {
                    key: Key::Fav(c.id),
                    depth: 1,
                    label: c.display_name(),
                    sub: if !c.protocol.is_remote() || c.name.trim().is_empty() || c.name.eq_ignore_ascii_case(&c.host) { String::new() } else { c.host.clone() },
                    proto: Some(c.protocol),
                    expanded: false,
                    count: 0,
                    dim: c.vm.as_ref().map(|v| !v.powered_on()).unwrap_or(false),
                },
            ));
        }
        for w in self.store.workspaces.iter().filter(|w| w.favorite && (filter.is_empty() || w.name.to_lowercase().contains(&filter))) {
            favs.push((format!("w:{}", w.id), Row { key: Key::FavWork(w.id), depth: 1, label: w.name.clone(), sub: String::new(), proto: None, expanded: false, count: w.items.len(), dim: false }));
        }
        if !favs.is_empty() {
            favs.sort_by_key(|(_, r)| r.label.to_lowercase());
            let fo = &self.store.fav_order;
            favs.sort_by_key(|(k, _)| fo.iter().position(|x| x == k).unwrap_or(usize::MAX));
            let expanded = !collapsed.contains(FAV_SECTION);
            rows.push(Row { key: Key::Favs, depth: 0, label: t!("Preferiti", "Favorites").into(), sub: String::new(), proto: None, expanded, count: favs.len(), dim: false });
            if expanded {
                rows.extend(favs.into_iter().map(|(_, r)| r));
            }
        }

        // Spazi di lavoro (nell'ordine salvato), poi l'ultima sessione.
        let mut wss: Vec<(u64, String, usize)> = self
            .store
            .workspaces
            .iter()
            .filter(|w| filter.is_empty() || w.name.to_lowercase().contains(&filter))
            .map(|w| (w.id, w.name.clone(), w.items.len()))
            .collect();
        if filter.is_empty() && !self.store.ui.last_session.is_empty() {
            wss.push((LAST_WS, t!("Ultima sessione", "Last session").into(), self.store.ui.last_session.len()));
        }
        let ws_items: Vec<(String, Row)> = wss
            .into_iter()
            .map(|(id, name, n)| {
                let f = if id == LAST_WS { String::new() } else { self.item_folder(&Key::Work(id)).unwrap_or_default() };
                (f, Row { key: Key::Work(id), depth: 1, label: name, sub: String::new(), proto: None, expanded: false, count: n, dim: false })
            })
            .collect();
        let ws_folders = self.sec_folder_set(Sec::Ws, &ws_items, &filter);
        if !ws_items.is_empty() || !ws_folders.is_empty() {
            let expanded = !collapsed.contains(WS_SECTION);
            rows.push(Row { key: Key::Works, depth: 0, label: t!("Spazi di lavoro", "Workspaces").into(), sub: String::new(), proto: None, expanded, count: ws_items.len(), dim: false });
            if expanded {
                self.sec_rows(Sec::Ws, "", 1, &ws_folders, &ws_items, collapsed, &mut rows);
            }
        }

        if !conns.is_empty() || !folders.is_empty() {
            let expanded = !collapsed.contains(CONN_SECTION);
            rows.push(Row { key: Key::Conns, depth: 0, label: t!("Connessioni", "Connections").into(), sub: String::new(), proto: None, expanded, count: conns.len(), dim: false });
            if expanded {
                visit("", 1, &folders, &conns, collapsed, &self.store.order, &mut rows);
            }
        }
        let creds: Vec<&Credential> = self
            .store
            .credentials
            .iter()
            .filter(|c| filter.is_empty() || [&c.name, &c.username, &c.domain, &c.op_label].iter().any(|f| f.to_lowercase().contains(&filter)))
            .collect();
        let cred_items: Vec<(String, Row)> = creds
            .iter()
            .map(|c| {
                // `dim` = usata anche fuori dalle connessioni (vCenter, gateway): non "inutilizzata".
                let other = self.store.vcenters.iter().any(|v| v.credential == c.id) || self.store.gateways.iter().any(|g| g.credential == c.id);
                (c.folder.trim_matches('/').to_string(), Row { key: Key::Cred(c.id), depth: 1, label: c.name.clone(), sub: c.user_label(), proto: None, expanded: false, count: self.cred_usage(c.id), dim: other })
            })
            .collect();
        let cfolders = self.sec_folder_set(Sec::Cred, &cred_items, &filter);
        if !cred_items.is_empty() || !cfolders.is_empty() {
            let expanded = !collapsed.contains(CRED_SECTION);
            rows.push(Row { key: Key::Creds, depth: 0, label: t!("Credenziali", "Credentials").into(), sub: String::new(), proto: None, expanded, count: cred_items.len(), dim: false });
            if expanded {
                self.sec_rows(Sec::Cred, "", 1, &cfolders, &cred_items, collapsed, &mut rows);
            }
        }
        let gws: Vec<&crate::store::Gateway> = self
            .store
            .gateways
            .iter()
            .filter(|g| filter.is_empty() || [&g.name, &g.host, &g.username].iter().any(|f| f.to_lowercase().contains(&filter)))
            .collect();
        if !gws.is_empty() {
            let expanded = !collapsed.contains(GW_SECTION);
            rows.push(Row { key: Key::Gws, depth: 0, label: t!("Gateway SSH", "SSH gateways").into(), sub: String::new(), proto: None, expanded, count: gws.len(), dim: false });
            if expanded {
                for g in gws {
                    rows.push(Row { key: Key::Gw(g.id), depth: 1, label: g.name.clone(), sub: g.address(), proto: None, expanded: false, count: self.store.connections.iter().filter(|cn| cn.ssh_gateway == g.id).count(), dim: false });
                }
            }
        }
        self.rows = rows;
        self.multi.retain(|id| self.store.get(*id).is_some());
        self.multi_cred.retain(|id| self.store.credential(*id).is_some());
        if self.multi_cred.len() < 2 {
            self.multi_cred.clear();
        }
        if self.multi.len() < 2 {
            self.multi.clear();
        }

        let changed = filter != self.last_filter;
        self.last_filter = filter.clone();
        if !filter.is_empty() && changed {
            // Nuova ricerca: si parte dal primo risultato (non quando si apre/chiude una cartella).
            self.sel = self.rows.iter().find(|r| matches!(r.key, Key::Conn(_))).map(|r| r.key.clone());
            self.nav_scroll = 0.0;
        } else if !filter.is_empty() {
            if let Some(k) = &self.sel {
                if !self.rows.iter().any(|r| &r.key == k) {
                    // La connessione selezionata è in una cartella appena chiusa.
                    self.sel = None;
                }
            }
        } else if let Some(Key::Conn(id) | Key::Fav(id)) = &self.sel {
            if self.store.get(*id).is_none() {
                self.sel = None;
            }
        }
        if let Some(k @ (Key::Works | Key::Work(_) | Key::FavWork(_) | Key::Conns | Key::Creds | Key::Cred(_) | Key::CredFolder(_) | Key::WorkFolder(_) | Key::Gws | Key::Gw(_))) = &self.sel {
            if !self.rows.iter().any(|r| &r.key == k) {
                self.sel = None;
            }
        }
        if let Some(k @ (Key::Fav(_) | Key::Favs)) = &self.sel {
            // Tolta dai preferiti (o sezione vuota): si seleziona la connessione nella sua cartella.
            if !self.rows.iter().any(|r| &r.key == k) {
                self.sel = match k {
                    Key::Fav(id) => Some(Key::Conn(*id)),
                    _ => None,
                };
            }
        }
        self.clamp_scroll();
        self.invalidate();
    }

    /// Righe di una sezione con cartelle sotto la cartella `parent`: prima le sottocartelle
    /// (alfabetiche), poi le voci (cartella, riga) nell'ordine dato.
    fn sec_rows(&self, sec: Sec, parent: &str, depth: usize, folders: &BTreeSet<String>, items: &[(String, Row)], collapsed: &HashSet<String>, out: &mut Vec<Row>) {
        for f in folders.iter().filter(|f| parent_folder(f) == parent) {
            let inside = |g: &str| g == f || g.starts_with(&format!("{f}/"));
            let count = items.iter().filter(|(g, _)| inside(g)).count();
            let expanded = !collapsed.contains(&sec.folder_key(f));
            out.push(Row { key: sec.folder(f.clone()), depth, label: f.rsplit('/').next().unwrap_or(f).to_string(), sub: String::new(), proto: None, expanded, count, dim: false });
            if expanded {
                self.sec_rows(sec, f, depth + 1, folders, items, collapsed, out);
            }
        }
        for (_, row) in items.iter().filter(|(g, _)| g == parent) {
            out.push(Row { depth, ..row.clone() });
        }
    }

    /// Cartelle da mostrare in una sezione: quelle delle voci elencate e quelle create a mano
    /// (con una ricerca solo se il nome corrisponde).
    fn sec_folder_set(&self, sec: Sec, items: &[(String, Row)], filter: &str) -> BTreeSet<String> {
        let mut set = BTreeSet::new();
        let mut add = |f: &str| {
            let mut acc = String::new();
            for part in f.split('/').filter(|p| !p.is_empty()) {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(part);
                set.insert(acc.clone());
            }
        };
        for (g, _) in items {
            add(g);
        }
        for f in self.sec_manual(sec) {
            if filter.is_empty() || f.to_lowercase().contains(filter) {
                add(f);
            }
        }
        set
    }

    /// Cartelle create a mano di una sezione.
    fn sec_manual(&self, sec: Sec) -> &Vec<String> {
        match sec {
            Sec::Cred => &self.store.cred_folders,
            Sec::Ws => &self.store.ws_folders,
        }
    }

    /// Cartelle delle voci di una sezione (normalizzate).
    fn sec_item_folders(&self, sec: Sec) -> Vec<String> {
        match sec {
            Sec::Cred => self.store.credentials.iter().map(|c| c.folder.trim_matches('/').to_string()).collect(),
            Sec::Ws => self.store.workspaces.iter().map(|w| w.folder.trim_matches('/').to_string()).collect(),
        }
    }

    /// Campo cartella delle voci e cartelle create a mano, da modificare insieme.
    fn sec_folders_mut(&mut self, sec: Sec) -> (Vec<&mut String>, &mut Vec<String>) {
        match sec {
            Sec::Cred => (self.store.credentials.iter_mut().map(|c| &mut c.folder).collect(), &mut self.store.cred_folders),
            Sec::Ws => (self.store.workspaces.iter_mut().map(|w| &mut w.folder).collect(), &mut self.store.ws_folders),
        }
    }

    /// Cartella di una voce (profilo o spazio di lavoro).
    fn item_folder(&self, key: &Key) -> Option<String> {
        match key {
            Key::Cred(id) => self.store.credential(*id).map(|c| c.folder.trim_matches('/').to_string()),
            Key::Work(id) => self.store.workspaces.iter().find(|w| w.id == *id).map(|w| w.folder.trim_matches('/').to_string()),
            _ => None,
        }
    }

    /// Cartella "corrente" di una sezione: quella selezionata o quella della voce selezionata.
    fn selected_sec_folder(&self, sec: Sec) -> String {
        match &self.sel {
            Some(Key::CredFolder(p)) if sec == Sec::Cred => p.clone(),
            Some(Key::WorkFolder(p)) if sec == Sec::Ws => p.clone(),
            Some(k @ Key::Cred(_)) if sec == Sec::Cred => self.item_folder(k).unwrap_or_default(),
            Some(k @ Key::Work(_)) if sec == Sec::Ws => self.item_folder(k).unwrap_or_default(),
            _ => String::new(),
        }
    }

    fn sec_folder_exists(&self, sec: Sec, path: &str) -> bool {
        let lp = path.to_lowercase();
        let inside = |g: &str| {
            let g = g.trim_matches('/').to_lowercase();
            g == lp || g.starts_with(&format!("{lp}/"))
        };
        self.sec_item_folders(sec).iter().any(|g| inside(g)) || self.sec_manual(sec).iter().any(|f| inside(f))
    }

    /// Mostra (aprendo le cartelle sopra) e seleziona una voce di una sezione con cartelle.
    fn reveal_in(&mut self, sec: Sec, key: Key, folder: &str) {
        self.collapsed.remove(sec.root());
        let mut acc = String::new();
        for part in folder.split('/').filter(|p| !p.is_empty()) {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(part);
            self.collapsed.remove(&sec.folder_key(&acc));
        }
        self.multi.clear();
        self.sel = Some(key);
        self.dash_scroll = 0.0;
        self.rebuild_rows();
        if let Some(i) = self.sel_index() {
            self.ensure_visible(i);
        }
    }

    /// Sposta la selezione dell'albero su una connessione, una credenziale o un gateway, aprendo
    /// sezione e cartelle che lo contengono. Una ricerca attiva si azzera: potrebbe nasconderlo.
    fn go_to(&mut self, key: Key) {
        self.multi_cred.clear();
        if !get_text(self.search).trim().is_empty() {
            set_text(self.search, "");
        }
        match key {
            Key::Cred(id) => {
                let folder = self.store.credential(id).map(|c| c.folder.clone()).unwrap_or_default();
                self.reveal_in(Sec::Cred, key, &folder);
                return;
            }
            Key::Gw(_) => {
                self.collapsed.remove(GW_SECTION);
            }
            Key::Conn(id) => {
                self.collapsed.remove(CONN_SECTION);
                let g = self.store.get(id).map(|c| norm_group(&c.group)).unwrap_or_default();
                let mut acc = String::new();
                for part in g.split('/').filter(|p| !p.is_empty()) {
                    if !acc.is_empty() {
                        acc.push('/');
                    }
                    acc.push_str(part);
                    self.collapsed.remove(&acc);
                }
            }
            _ => {}
        }
        self.multi.clear();
        self.sel = Some(key);
        self.dash_scroll = 0.0;
        self.rebuild_rows();
        if let Some(i) = self.sel_index() {
            self.ensure_visible(i);
        }
    }

    /// Profilo di credenziali usato dalla connessione selezionata (scelto a mano o dato da una
    /// regola); None se non ne ha uno o se usa un elemento 1Password collegato.
    fn linked_cred(&self) -> Option<&Credential> {
        let c = self.store.get(self.selected_conn()?)?;
        if !c.protocol.is_remote() || c.op_link.is_some() {
            return None;
        }
        let id = if c.credential_manual { c.credential } else { self.store.effective_credential(c).0 };
        self.store.credential(id)
    }

    /// Gateway SSH della connessione selezionata.
    fn linked_gw(&self) -> Option<&crate::store::Gateway> {
        let c = self.store.get(self.selected_conn()?)?;
        if !c.protocol.is_remote() {
            return None;
        }
        self.store.gateway(c.ssh_gateway)
    }

    /// Nuova cartella dentro quella corrente della sezione (resta anche vuota).
    fn sec_new_folder(&mut self, sec: Sec) {
        let parent = self.selected_sec_folder(sec);
        let title = if parent.is_empty() { t!("Nuova cartella", "New folder").to_string() } else { tf!("Nuova cartella in {}", "New folder in {}", parent.replace('/', " › ")) };
        let Some(name) = self.ask_folder_name(&title, "") else { return };
        let path = if parent.is_empty() { name.clone() } else { format!("{parent}/{name}") };
        if self.sec_folder_exists(sec, &path) {
            self.set_status(&tf!("La cartella «{name}» esiste già.", "The folder \"{name}\" already exists."), pal().warn);
        } else {
            self.sec_folders_mut(sec).1.push(path.clone());
            self.save();
            let what = match sec {
                Sec::Cred => t!("le credenziali", "credentials"),
                Sec::Ws => t!("gli spazi di lavoro", "workspaces"),
            };
            self.set_status(&tf!("Cartella «{name}» creata: trascinaci dentro {what}.", "Folder \"{name}\" created: drag {what} into it."), pal().ok);
        }
        self.reveal_in(sec, sec.folder(path), &parent);
    }

    fn sec_rename_folder(&mut self) {
        let (sec, path) = match self.sel.clone() {
            Some(Key::CredFolder(p)) => (Sec::Cred, p),
            Some(Key::WorkFolder(p)) => (Sec::Ws, p),
            _ => return,
        };
        let old = path.rsplit('/').next().unwrap_or(&path).to_string();
        let Some(name) = self.ask_folder_name(t!("Rinomina cartella", "Rename folder"), &old) else { return };
        if name == old {
            return;
        }
        let parent = parent_folder(&path).to_string();
        let new_path = if parent.is_empty() { name.clone() } else { format!("{parent}/{name}") };
        if !name.eq_ignore_ascii_case(&old) && self.sec_folder_exists(sec, &new_path) {
            self.set_status(&tf!("Esiste già una cartella «{name}».", "A folder named \"{name}\" already exists."), pal().warn);
            return;
        }
        self.sec_repath(sec, &path, &new_path);
        self.save();
        self.reveal_in(sec, sec.folder(new_path), &parent);
    }

    /// Cambia il percorso di una cartella della sezione in tutto ciò che contiene: voci,
    /// sottocartelle e stato aperto/chiuso.
    fn sec_repath(&mut self, sec: Sec, path: &str, new_path: &str) {
        let inside = |g: &str| g == path || g.starts_with(&format!("{path}/"));
        let re = |g: &str| format!("{new_path}{}", &g[path.len()..]);
        {
            let (items, manual) = self.sec_folders_mut(sec);
            for f in items {
                let g = f.trim_matches('/').to_string();
                if inside(&g) {
                    *f = re(&g);
                }
            }
            for f in manual.iter_mut() {
                let g = f.trim_matches('/').to_string();
                if inside(&g) {
                    *f = re(&g);
                }
            }
        }
        crate::look::repath_styles(self.styles_mut(Some(sec)), path, new_path);
        let pre = sec.folder_key("");
        for k in self.collapsed.iter().filter(|k| k.strip_prefix(&pre).is_some_and(|g| inside(g))).cloned().collect::<Vec<_>>() {
            self.collapsed.remove(&k);
            self.collapsed.insert(sec.folder_key(&re(&k[pre.len()..])));
        }
    }

    /// Sposta una cartella della sezione, con tutto il contenuto, dentro `target` ("" = primo
    /// livello della sezione).
    fn sec_move_folder(&mut self, sec: Sec, path: &str, target: &str) {
        let Some(new_path) = moved_folder(path, target) else { return };
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        if self.sec_folder_exists(sec, &new_path) {
            self.set_status(&tf!("Nella destinazione esiste già una cartella «{name}».", "The destination already has a folder named \"{name}\"."), pal().warn);
            return;
        }
        // La cartella di partenza resta anche se era lì solo per quella che si sposta.
        let old_parent = parent_folder(path).to_string();
        if !old_parent.is_empty() && !self.sec_manual(sec).iter().any(|f| f.trim_matches('/') == old_parent) {
            self.sec_folders_mut(sec).1.push(old_parent);
        }
        self.sec_repath(sec, path, &new_path);
        self.save();
        self.set_status(
            &if target.is_empty() {
                tf!("Cartella «{name}» spostata al primo livello.", "Folder \"{name}\" moved to the top level.")
            } else {
                tf!("Cartella «{name}» spostata in «{}».", "Folder \"{name}\" moved to \"{}\".", target.replace('/', " › "))
            },
            pal().ok,
        );
        self.reveal_in(sec, sec.folder(new_path), target);
    }

    /// Elimina la cartella: le voci e le sottocartelle che contiene salgono di un livello.
    fn sec_delete_folder(&mut self) {
        let (sec, path) = match self.sel.clone() {
            Some(Key::CredFolder(p)) => (Sec::Cred, p),
            Some(Key::WorkFolder(p)) => (Sec::Ws, p),
            _ => return,
        };
        let name = path.rsplit('/').next().unwrap_or(&path).to_string();
        let parent = parent_folder(&path).to_string();
        let inside = |g: &str| g == path || g.starts_with(&format!("{path}/"));
        let n = self.sec_item_folders(sec).iter().filter(|g| inside(g)).count();
        if n > 0 {
            let where_ = if parent.is_empty() { t!("fuori dalle cartelle", "out of folders").to_string() } else { tf!("nella cartella «{}»", "into the folder \"{}\"", parent.replace('/', " › ")) };
            let msg = match sec {
                Sec::Cred => tf!(
                    "Eliminare la cartella «{name}»?\n\nI {n} profili che contiene non vengono eliminati: passano {where_}.",
                    "Delete the folder \"{name}\"?\n\nThe {n} profiles it contains are not deleted: they move {where_}.",
                ),
                Sec::Ws => tf!(
                    "Eliminare la cartella «{name}»?\n\nI {n} spazi di lavoro che contiene non vengono eliminati: passano {where_}.",
                    "Delete the folder \"{name}\"?\n\nThe {n} workspaces it contains are not deleted: they move {where_}.",
                ),
            };
            if message_box(self.hwnd, &msg, "Omnix", MB_YESNO | MB_ICONQUESTION) != IDYES {
                return;
            }
        }
        // "A/B/C" eliminando "A/B" diventa "A/C".
        let up = |g: &str| {
            let rest = g[path.len()..].trim_start_matches('/');
            match (parent.is_empty(), rest.is_empty()) {
                (_, true) => parent.clone(),
                (true, false) => rest.to_string(),
                (false, false) => format!("{parent}/{rest}"),
            }
        };
        {
            let (items, manual) = self.sec_folders_mut(sec);
            for f in items {
                let g = f.trim_matches('/').to_string();
                if inside(&g) {
                    *f = up(&g);
                }
            }
            let mut list: Vec<String> = Vec::new();
            for f in manual.iter() {
                let g = f.trim_matches('/').to_string();
                let g = if inside(&g) { up(&g) } else { g };
                if !g.is_empty() && !list.contains(&g) {
                    list.push(g);
                }
            }
            *manual = list;
        }
        crate::look::lift_styles(self.styles_mut(Some(sec)), &path);
        self.save();
        self.set_status(&tf!("Cartella «{name}» eliminata.", "Folder \"{name}\" deleted."), pal().ok);
        if parent.is_empty() {
            self.sel = Some(sec.header());
            self.rebuild_rows();
        } else {
            self.reveal_in(sec, sec.folder(parent.clone()), parent_folder(&parent));
        }
    }

    /// Sposta un profilo o uno spazio di lavoro nella cartella `folder` ("" = fuori dalle cartelle).
    fn sec_move(&mut self, key: &Key, folder: &str) {
        let (sec, name) = match key {
            Key::Cred(id) => {
                let Some(c) = self.store.credentials.iter_mut().find(|c| c.id == *id) else { return };
                if c.folder.trim_matches('/') == folder {
                    return;
                }
                c.folder = folder.to_string();
                (Sec::Cred, c.name.clone())
            }
            Key::Work(id) => {
                let Some(w) = self.store.workspaces.iter_mut().find(|w| w.id == *id) else { return };
                if w.folder.trim_matches('/') == folder {
                    return;
                }
                w.folder = folder.to_string();
                (Sec::Ws, w.name.clone())
            }
            _ => return,
        };
        self.save();
        self.set_status(
            &if folder.is_empty() {
                tf!("«{name}» spostato fuori dalle cartelle.", "\"{name}\" moved out of folders.")
            } else {
                tf!("«{name}» spostato in «{}».", "\"{name}\" moved to \"{}\".", folder.replace('/', " › "))
            },
            pal().ok,
        );
        self.reveal_in(sec, key.clone(), folder);
    }

    fn clamp_scroll(&mut self) {
        let view = self.list_rect().h;
        let max = (self.rows.len() as f32 * ROW_H + 8.0 - view).max(0.0);
        self.nav_scroll = self.nav_scroll.clamp(0.0, max);
    }

    fn sel_index(&self) -> Option<usize> {
        self.sel.as_ref().and_then(|k| self.rows.iter().position(|r| &r.key == k))
    }

    fn ensure_visible(&mut self, i: usize) {
        let view = self.list_rect().h;
        let top = i as f32 * ROW_H;
        if top < self.nav_scroll {
            self.nav_scroll = top;
        } else if top + ROW_H + 8.0 > self.nav_scroll + view {
            self.nav_scroll = top + ROW_H + 8.0 - view;
        }
        self.clamp_scroll();
    }

    fn toggle_folder(&mut self, path: &str) {
        // Con una ricerca attiva si chiude/apre solo nei risultati, senza toccare l'albero.
        let set = if get_text(self.search).trim().is_empty() { &mut self.collapsed } else { &mut self.search_collapsed };
        if !set.remove(path) {
            set.insert(path.to_string());
        }
        self.rebuild_rows();
    }

    fn selected_conn(&self) -> Option<u64> {
        match &self.sel {
            Some(Key::Conn(id) | Key::Fav(id)) => Some(*id),
            _ => None,
        }
    }

    fn selected_folder(&self) -> String {
        match &self.sel {
            Some(Key::Folder(p)) => p.clone(),
            Some(Key::Conn(id) | Key::Fav(id)) => self.store.get(*id).map(|c| norm_group(&c.group)).unwrap_or_default(),
            Some(Key::Favs | Key::Works | Key::Work(_) | Key::FavWork(_) | Key::Conns | Key::Creds | Key::Cred(_) | Key::CredFolder(_) | Key::WorkFolder(_) | Key::Gws | Key::Gw(_)) | None => String::new(),
        }
    }

    fn toggle_favorite(&mut self, id: u64) {
        let Some(c) = self.store.connections.iter_mut().find(|c| c.id == id) else { return };
        c.favorite = !c.favorite;
        let (on, name) = (c.favorite, c.display_name());
        if on {
            self.collapsed.remove(FAV_SECTION);
        }
        self.save();
        self.rebuild_rows();
        self.set_status(&if on { tf!("«{name}» aggiunta ai preferiti.", "\"{name}\" added to favorites.") } else { tf!("«{name}» tolta dai preferiti.", "\"{name}\" removed from favorites.") }, pal().ok);
    }

    fn groups(&self) -> Vec<String> {
        let set: BTreeSet<String> = self.store.connections.iter().map(|c| norm_group(&c.group)).filter(|g| !g.is_empty()).collect();
        set.into_iter().collect()
    }

    fn conn_status(&self, id: u64) -> Option<Status> {
        let mut best: Option<Status> = None;
        for s in self.sessions.iter().chain(self.external.iter().map(|e| &e.session)) {
            if s.conn().id == id && id != 0 {
                let st = s.status();
                best = Some(match (best, st) {
                    (Some(Status::Connected), _) | (_, Status::Connected) => Status::Connected,
                    (Some(Status::Connecting), _) | (_, Status::Connecting) => Status::Connecting,
                    _ => Status::Disconnected,
                });
            }
        }
        best
    }

    /// Riapplica l'aspetto (globale + connessione) a tutti i terminali aperti.
    fn apply_term_styles(&mut self) {
        let global = self.store.terminal.clone();
        for s in self.sessions.iter_mut() {
            if let Session::Ssh(t) = s {
                let o = self.store.get(t.conn().id).map(|c| c.term.clone()).unwrap_or_default();
                t.set_style(global.with(&o));
            }
        }
    }

    /// Aggiorna le miniature: la sessione visibile e, con l'Overview aperta, i terminali.
    fn refresh_thumbs(&mut self) {
        let overview = self.active == 0 && self.overview && !self.sessions.is_empty();
        let active = self.active;
        for (i, s) in self.sessions.iter_mut().enumerate() {
            let want = active == i + 1 || (overview && matches!(s, Session::Ssh(_)));
            if want {
                if let Some(t) = s.snapshot() {
                    self.thumbs.insert(s.id(), t);
                }
            }
        }
        if overview {
            self.invalidate();
        }
    }

    fn has_password(&self, c: &Connection) -> bool {
        if let Some(v) = self.pw_cache.borrow().get(&c.id) {
            return *v;
        }
        let v = c.password().is_some();
        self.pw_cache.borrow_mut().insert(c.id, v);
        v
    }

    fn save(&mut self) {
        self.pw_cache.borrow_mut().clear();
        if let Err(e) = self.store.save() {
            message_box(self.hwnd, &tf!("Impossibile salvare le connessioni:\n{e}", "Unable to save connections:\n{e}"), "Omnix", MB_ICONERROR);
        }
    }

    // ---------------------------------------------------------------- disegno

    fn paint(&self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let (w, h) = (rc.right as u32, rc.bottom as u32);
        self.hits.borrow_mut().clear();
        self.ffilter_rect.set(None);
        self.canvas.borrow_mut().draw(w, h, self.dpi, |p| {
            let p_ = pal();
            p.clear(p_.content);
            self.draw_tabbar(p);
            if self.active == 0 {
                self.draw_dashboard(p);
            }
            self.draw_statusbar(p);
            self.draw_sidebar(p);
            self.draw_nav_drag(p);
            self.draw_tab_drag(p);
        });
        self.sync_ffilter();
    }

    /// Mostra il filtro della pagina cartella dove l'ha disegnato `draw_folder_page` (o lo
    /// nasconde); cambiando nodo selezionato il testo si svuota.
    fn sync_ffilter(&self) {
        if self.ffilter.is_invalid() {
            return;
        }
        let content = self.content_rect();
        let want = self
            .ffilter_rect
            .get()
            .filter(|r| r.y >= content.y && r.bottom() <= content.bottom() && r.x >= content.x && !self.nav_peek);
        unsafe {
            match want {
                Some(r) => {
                    let (x, y, w, h) = (self.px(r.x), self.px(r.y), self.px(r.w), self.px(r.h));
                    let mut cur = RECT::default();
                    let _ = GetWindowRect(self.ffilter, &mut cur);
                    let mut tl = POINT { x: cur.left, y: cur.top };
                    let _ = ScreenToClient(self.hwnd, &mut tl);
                    if (tl.x, tl.y, cur.right - cur.left, cur.bottom - cur.top) != (x, y, w, h) {
                        let _ = MoveWindow(self.ffilter, x, y, w, h, true);
                    }
                    if !IsWindowVisible(self.ffilter).as_bool() {
                        let _ = ShowWindow(self.ffilter, SW_SHOWNA);
                    }
                }
                None => {
                    if IsWindowVisible(self.ffilter).as_bool() {
                        if GetFocus() == self.ffilter {
                            let _ = SetFocus(Some(self.hwnd));
                        }
                        let _ = ShowWindow(self.ffilter, SW_HIDE);
                    }
                }
            }
        }
        let key = self.sel.clone();
        let changed = *self.ffilter_key.borrow() != key;
        if changed {
            *self.ffilter_key.borrow_mut() = key;
            if !get_text(self.ffilter).is_empty() {
                set_text(self.ffilter, "");
            }
        }
    }

    /// La connessione corrisponde a tutte le parole del filtro (nome, host, IP, sistema
    /// operativo, stato della VM, campi vCenter, utente, credenziale, cartella, note).
    /// Valore di un campo per i filtri `campo:valore` (minuscolo). None = campo sconosciuto.
    fn filter_field(&self, cn: &Connection, field: &str, rel: &str) -> Option<String> {
        let vm = cn.vm.as_ref();
        let eday = (now_secs() / 86_400) as i64;
        // Un custom attribute di vCenter con lo stesso nome di un campo predefinito (es.
        // "dominio") ha la precedenza: il campo predefinito resta raggiungibile con l'altro nome.
        let is_attr = |f: &str| self.store.vcenters.iter().any(|s| s.attrs.iter().any(|a| a.name.eq_ignore_ascii_case(f)));
        if matches!(field, "dominio" | "domain") && is_attr(field) {
            return Some(vm.and_then(|v| crate::vcenter::field(&v.fields, field)).map(|v| v.trim().to_lowercase()).unwrap_or_default());
        }
        let v = match field {
            "nome" | "name" => format!("{} {}", cn.display_name(), vm.map(|v| v.vm_name.as_str()).unwrap_or("")),
            "host" => format!("{} {}", cn.host, vm.map(|v| v.dns_name.as_str()).unwrap_or("")),
            "ip" => format!("{} {} {}", cn.host, vm.map(|v| v.ip.as_str()).unwrap_or(""), vm.map(|v| v.ips.join(" ")).unwrap_or_default()),
            "os" | "so" | "sistema" | "system" => vm.map(|v| v.guest_os.clone()).unwrap_or_default(),
            "supporto" | "support" | "eos" => Self::eos_of(cn, eday).map(|e| e.text(eday)).unwrap_or_default(),
            "stato" | "state" | "status" => {
                let mut st = String::new();
                if let Some(v) = vm {
                    st.push_str(if v.powered_on() { t!("accesa on", "on accesa") } else { t!("spenta off", "off spenta") });
                }
                if let Some(s) = self.conn_status(cn.id) {
                    st.push(' ');
                    st.push_str(status_label(s));
                    st.push_str(t!(" aperta", " open"));
                }
                st
            }
            "tipo" | "type" | "protocollo" | "protocol" => cn.protocol.label().to_string(),
            "utente" | "user" => self.user_of(cn),
            "credenziale" | "credential" | "cred" => self.credential_of(cn),
            "cartella" | "folder" => format!("{} {rel}", norm_group(&cn.group)),
            "vcenter" | "sorgente" | "source" => vm.map(|v| v.vcenter.clone()).unwrap_or_default(),
            // Dominio dal nome host che riporta VMware Tools (srv01.contoso.local -> contoso.local):
            // vuoto = nome senza dominio, "sconosciuto" = VM senza nome host (Tools assenti).
            "dns" | "dominio" | "domain" => match vm {
                Some(v) if v.dns_name.trim().is_empty() => t!("sconosciuto", "unknown").to_string(),
                Some(v) => v.dns_name.trim().split_once('.').map(|(_, d)| d.to_string()).unwrap_or_default(),
                None => String::new(),
            },
            "nota" | "note" | "notes" | "descrizione" | "description" => format!("{} {}", cn.description, cn.notes),
            _ => {
                // Custom attribute di vCenter (es. company:, referente:, "business unit":).
                let known = self.store.vcenters.iter().any(|s| s.attrs.iter().any(|a| a.name.eq_ignore_ascii_case(field)))
                    || vm.is_some_and(|v| crate::vcenter::field(&v.fields, field).is_some());
                if !known {
                    return None;
                }
                vm.and_then(|v| crate::vcenter::field(&v.fields, field).cloned()).unwrap_or_default()
            }
        };
        Some(v.trim().to_lowercase())
    }

    fn table_match(&self, cn: &Connection, terms: &[FilterTerm], rel: &str) -> bool {
        if terms.is_empty() {
            return true;
        }
        let free: Vec<&FilterTerm> = terms.iter().filter(|t| t.field.is_none()).collect();
        for t in terms.iter().filter(|t| t.field.is_some()) {
            let f = t.field.as_deref().unwrap_or("");
            let hit = match self.filter_field(cn, f, rel) {
                // "referente:" senza valore = campo vuoto.
                Some(v) if t.value.is_empty() => v.is_empty(),
                Some(v) => v.contains(&t.value),
                // Campo che non esiste: si cerca "campo:valore" come testo.
                None => false,
            };
            if hit == t.neg {
                return false;
            }
        }
        if free.is_empty() {
            return true;
        }
        let mut hay = format!(
            "{} {} {} {} {} {} {} {} {}",
            cn.description,
            cn.display_name(),
            cn.host,
            cn.protocol.label(),
            self.user_of(cn),
            self.credential_of(cn),
            rel,
            cn.notes,
            norm_group(&cn.group)
        );
        if let Some(vm) = &cn.vm {
            let state = if vm.powered_on() { t!("accesa on", "on accesa") } else { t!("spenta off", "off spenta") };
            hay.push_str(&format!(" {} {} {} {} {} {state}", vm.ip, vm.dns_name, vm.vm_name, vm.guest_os, vm.vcenter));
            let eos = crate::eos::lookup(&vm.guest_os, (now_secs() / 86_400) as i64);
            hay.push(' ');
            hay.push_str(eos.status.label());
            for v in vm.fields.values() {
                hay.push(' ');
                hay.push_str(v);
            }
        }
        let hay = hay.to_lowercase();
        free.iter().all(|t| hay.contains(t.value.as_str()) != t.neg)
    }

    /// Filtri rapidi del pulsante Filtri: (voce del menu, testo da aggiungere al filtro).
    fn quick_filters() -> Vec<(String, String)> {
        use crate::eos::Status;
        let q = |v: &str| if v.contains(' ') { format!("\"{}\"", v.to_lowercase()) } else { v.to_lowercase() };
        let mut v: Vec<(String, String)> = [Status::Expired, Status::Expiring, Status::Unknown, Status::Supported]
            .iter()
            .map(|s| (tf!("Fine supporto: {}", "End of support: {}", s.label().to_lowercase()), format!("supporto:{}", q(s.label()))))
            .collect();
        v.push((t!("VM accese", "Powered-on VMs").into(), format!("stato:{}", t!("accesa", "on"))));
        v.push((t!("VM spente", "Powered-off VMs").into(), format!("stato:{}", t!("spenta", "off"))));
        v.push((t!("Sessioni aperte", "Open sessions").into(), format!("stato:{}", t!("aperta", "open"))));
        v.push((t!("Solo RDP", "RDP only").into(), "tipo:rdp".into()));
        v.push((t!("Solo SSH", "SSH only").into(), "tipo:ssh".into()));
        v.push((t!("Sistemi Windows", "Windows systems").into(), "os:windows".into()));
        v.push((t!("Sistemi non Windows", "Non-Windows systems").into(), "-os:windows".into()));
        v.push((t!("Windows fuori dominio", "Windows not in a domain").into(), "os:windows dns:".into()));
        v
    }

    fn quick_filter_menu(&self) {
        let cur = get_text(self.ffilter).to_lowercase();
        let mut items: Vec<crate::menu::Item> = Self::quick_filters()
            .iter()
            .enumerate()
            .map(|(i, (label, tok))| {
                let have = parse_filter(&cur);
                crate::menu::Item::toggle(M_QF + i as u16, label, parse_filter(tok).iter().all(|t| have.contains(t)))
            })
            .collect();
        items.insert(4, crate::menu::Item::separator());
        items.push(crate::menu::Item::separator());
        items.push(crate::menu::Item::new(M_QF_CLEAR, t!("Rimuovi i filtri", "Clear filters"), true, false));
        items.push(crate::menu::Item::new(M_QF_HELP, t!("Come scrivere i filtri…", "How to write filters…"), true, false));
        self.popup_items(items);
    }

    /// Aggiunge (o toglie, se c'è già) un filtro rapido al campo Filtra.
    fn apply_quick_filter(&mut self, i: usize) {
        let Some((_, tok)) = Self::quick_filters().into_iter().nth(i) else { return };
        let cur = get_text(self.ffilter);
        let want = parse_filter(&tok);
        let terms = parse_filter(&cur);
        let next = if want.iter().all(|t| terms.contains(t)) {
            // Si tolgono i termini del filtro, ma non quelli che servono a un altro filtro
            // rapido ancora attivo (es. os:windows di "Sistemi Windows").
            let keep: Vec<FilterTerm> = Self::quick_filters()
                .into_iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, (_, t))| parse_filter(&t))
                .filter(|o| o.iter().all(|t| terms.contains(t)))
                .flatten()
                .collect();
            terms.iter().filter(|t| !want.contains(t) || keep.contains(t)).map(|t| t.to_text()).collect::<Vec<_>>().join(" ")
        } else {
            let missing: Vec<String> = want.iter().filter(|t| !terms.contains(t)).map(|t| t.to_text()).collect();
            let base = cur.trim();
            if base.is_empty() { missing.join(" ") } else { format!("{base} {}", missing.join(" ")) }
        };
        set_text(self.ffilter, &next);
    }

    fn filter_help(&self) {
        let attrs: Vec<String> = self.store.vcenters.iter().flat_map(|s| s.attrs.iter().map(|a| a.name.clone())).take(6).collect();
        let attrs = if attrs.is_empty() { String::new() } else { tf!("\n\nCustom attribute di vCenter: {}", "\n\nvCenter custom attributes: {}", attrs.join(", ")) };
        let text = tf!(
            "Parole semplici: devono comparire tutte (nome, host, IP, sistema, attributi…).\n\ncampo:valore  filtra un campo, es.  os:ubuntu  tipo:rdp  company:contoso\n-parola  o  -campo:valore  esclude\n\"più parole\"  tra virgolette, es.  supporto:\"in scadenza\"\ncampo:  senza valore = campo vuoto, es.  referente:\n\nCampi: nome, host, ip, os, supporto, stato (accesa, spenta, aperta), tipo, utente, credenziale, cartella, vcenter, dns (dominio dal nome host della VM; dns: = senza dominio), nota.{attrs}",
            "Plain words: all must appear (name, host, IP, system, attributes…).\n\nfield:value  filters a field, e.g.  os:ubuntu  type:rdp  company:contoso\n-word  or  -field:value  excludes\n\"several words\"  in quotes, e.g.  support:expiring\nfield:  with no value = empty field, e.g.  owner:\n\nFields: name, host, ip, os, support, state (on, off, open), type, user, credential, folder, vcenter, dns (domain from the VM host name; dns: = no domain), note.{attrs}"
        );
        message_box(self.hwnd, &text, t!("Filtri", "Filters"), MB_ICONINFORMATION);
    }

    fn hit(&self, r: R, a: Act) {
        self.hits.borrow_mut().push((r, a));
    }

    /// Come `hit`, ma limitata all'area visibile `clip` (es. l'elenco scorrevole): le righe
    /// parzialmente fuori non devono "coprire" i pulsanti sotto o sopra l'elenco.
    fn hit_in(&self, r: R, clip: R, a: Act) {
        let top = r.y.max(clip.y);
        let bottom = r.bottom().min(clip.bottom());
        if bottom > top {
            self.hit(R::new(r.x, top, r.w, bottom - top), a);
        }
    }

    fn is_hover(&self, a: &Act) -> bool {
        self.hover.as_ref() == Some(a)
    }

    fn draw_sidebar(&self, p: &Painter) {
        self.side_hits.set(self.hits.borrow().len());
        if self.sb() <= 0.0 {
            return;
        }
        let dx = self.peek_dx();
        if dx != 0.0 {
            // Pannello che scorre dentro/fuori: disegnato spostato a sinistra.
            p.translate(dx, 0.0, || self.draw_sidebar_body(p));
            return;
        }
        self.draw_sidebar_body(p);
    }

    fn draw_sidebar_body(&self, p: &Painter) {
        let c = pal();
        let (_, h) = self.client_dip();
        let sb = self.sb();
        p.fill(R::new(0.0, 0.0, sb, h), c.sidebar);
        p.vline(sb, 0.0, h, if self.autohide_on() { c.accent } else { c.border });
        self.hit(R::new(sb - 2.0, 0.0, 6.0, h), Act::Splitter);

        // Intestazione: logo + nome + pulsante "+"
        p.logo(R::new(14.0, 13.0, 28.0, 28.0));
        p.text("Omnix", R::new(52.0, 9.0, sb - 164.0, 20.0), Font::H2, c.text, Align::Left);
        p.text("Remote Connections", R::new(52.0, 27.0, sb - 164.0, 16.0), Font::Small, c.text_dim, Align::Left);
        // Impostazioni (ingranaggio).
        let gear = R::new(sb - 108.0, 13.0, 30.0, 28.0);
        if self.is_hover(&Act::SettingsMenu) {
            p.round(gear, 6.0, c.hover);
        }
        p.icon(glyph::SETTINGS, gear, Font::IconSmall, c.text_dim);
        self.hit(gear, Act::SettingsMenu);
        // Puntina: fissato (puntina) / nascosto automaticamente (puntina staccata).
        let pin = R::new(sb - 76.0, 13.0, 30.0, 28.0);
        if self.is_hover(&Act::Cmd(M_NAV_AUTOHIDE)) {
            p.round(pin, 6.0, c.hover);
        }
        p.icon(if self.store.ui.nav_autohide { glyph::UNPIN } else { glyph::PIN }, pin, Font::IconSmall, c.text_dim);
        self.hit(pin, Act::Cmd(M_NAV_AUTOHIDE));
        let add = R::new(sb - 44.0, 13.0, 30.0, 28.0);
        if self.is_hover(&Act::NewMenu) {
            p.round(add, 6.0, c.hover);
        }
        p.icon(glyph::ADD, add, Font::Icon, c.text);
        self.hit(add, Act::NewMenu);

        // Ricerca
        let sbx = self.search_box();
        let focused = unsafe { GetFocus() } == self.search;
        p.round(sbx, 7.0, c.input);
        p.round_stroke(sbx, 7.0, if focused { c.accent } else { c.border }, if focused { 1.5 } else { 1.0 });
        p.icon(glyph::SEARCH, R::new(sbx.x + 6.0, sbx.y, 26.0, sbx.h), Font::IconSmall, c.text_dim);
        if !get_text(self.search).is_empty() {
            // Pulsante per cancellare la ricerca.
            let cr = R::new(sbx.right() - 28.0, sbx.y + (sbx.h - 22.0) / 2.0, 22.0, 22.0);
            let hov = self.is_hover(&Act::ClearSearch);
            if hov {
                p.round(cr, 5.0, c.hover);
            }
            p.icon(glyph::CLOSE, cr, Font::IconSmall, if hov { c.text } else { c.text_dim });
            self.hit(cr, Act::ClearSearch);
        }
        self.hit(sbx, Act::Search);

        // Elenco connessioni
        let list = self.list_rect();
        let sel = self.sel_index();
        p.clip(list, || {
            if self.rows.is_empty() {
                let msg = if get_text(self.search).trim().is_empty() {
                    t!("Nessuna connessione.\nUsa + per crearne una.", "No connections.\nUse + to create one.")
                } else {
                    t!("Nessun risultato.\nInvio per connessione rapida.", "No results.\nPress Enter to quick connect.")
                };
                p.paragraph(msg, R::new(24.0, list.y + 16.0, sb - 48.0, 60.0), c.text_faint);
            }
            let first = (self.nav_scroll / ROW_H).floor().max(0.0) as usize;
            let last = ((self.nav_scroll + list.h) / ROW_H).ceil() as usize + 1;
            for (i, row) in self.rows.iter().enumerate().take(last.min(self.rows.len())).skip(first) {
                let y = list.y + 4.0 + i as f32 * ROW_H - self.nav_scroll;
                let rr = R::new(8.0, y, sb - 16.0, ROW_H - 2.0);
                let hovered = self.is_hover(&Act::Row(i))
                    || self.is_hover(&Act::Chevron(i))
                    || matches!((&self.hover, &row.key), (Some(Act::OpenWs(a)), Key::Work(b) | Key::FavWork(b)) if a == b)
                    || matches!((&self.hover, &row.key), (Some(Act::Disconnect(a)), Key::Conn(b) | Key::Fav(b)) if a == b);
                let in_multi = (self.multi.len() > 1 && matches!(row.key, Key::Conn(id) | Key::Fav(id) if self.multi.contains(&id)))
                    || (self.multi_cred.len() > 1 && matches!(row.key, Key::Cred(id) if self.multi_cred.contains(&id)));
                if matches!(row.key, Key::Works | Key::Favs | Key::Conns | Key::Creds | Key::Gws) && i > 0 {
                    // Separatore sopra ogni sezione.
                    p.hline(rr.x + 4.0, rr.right() - 4.0, y - 1.0, c.border);
                }
                if Some(i) == sel {
                    p.round(rr, 6.0, c.selected);
                    p.round(R::new(rr.x, rr.y + 7.0, 3.0, rr.h - 14.0), 1.5, c.accent);
                } else if in_multi {
                    p.round(rr, 6.0, c.selected);
                } else if hovered {
                    p.round(rr, 6.0, c.hover);
                }
                let indent = rr.x + 6.0 + row.depth as f32 * 16.0;
                match &row.key {
                    Key::Works | Key::Favs | Key::Conns | Key::Creds | Key::Gws => {
                        // Intestazione di sezione (il contenuto è rientrato di un livello).
                        let (g, gcol) = match &row.key {
                            Key::Works => (glyph::GRID, c.accent),
                            Key::Favs => (GLYPH_STAR, STAR_COLOR),
                            Key::Conns => (glyph::GLOBE, c.text_dim),
                            Key::Gws => (glyph::NETWORK, c.text_dim),
                            _ => (glyph::KEY, c.text_dim),
                        };
                        let ch = R::new(indent, y, 16.0, rr.h);
                        p.icon(if row.expanded { glyph::CHEVRON_DOWN } else { glyph::CHEVRON_RIGHT }, ch, Font::IconSmall, c.text_dim);
                        self.hit_in(ch, list, Act::Chevron(i));
                        p.icon(g, R::new(indent + 16.0, y, 22.0, rr.h), Font::IconSmall, gcol);
                        let cnt = row.count.to_string();
                        let cw = crate::gfx::measure(&cnt, Font::Small) + 12.0;
                        p.text(&row.label.to_uppercase(), R::new(indent + 42.0, y, rr.right() - indent - 48.0 - cw, rr.h), Font::SmallBold, c.text_dim, Align::Left);
                        p.text(&cnt, R::new(rr.right() - cw - 6.0, y, cw, rr.h), Font::Small, c.text_faint, Align::Center);
                    }
                    Key::Cred(_) | Key::Gw(_) => {
                        let (g, gcol) = match row.key {
                            Key::Cred(cid) => (if self.store.credential(cid).is_some_and(|cr| cr.source == CredSource::OnePassword) { glyph::ONEPASSWORD } else { glyph::KEY }, c.text_dim),
                            _ => (glyph::NETWORK, c.ssh),
                        };
                        let icol = self.item_color(&row.key);
                        p.icon(g, R::new(indent + 16.0, y, 22.0, rr.h), Font::Icon, icol.unwrap_or(gcol));
                        let mut right = rr.right() - 8.0;
                        // Connessioni che la usano: in arancio se nessuna (candidata da eliminare).
                        let cnt = row.count.to_string();
                        let cw = crate::gfx::measure(&cnt, Font::Small) + 12.0;
                        let unused = row.count == 0 && !row.dim;
                        p.round_a(R::new(right - cw, y + 7.0, cw, rr.h - 14.0), 7.0, if unused { c.warn } else { c.hover }, if unused { 0.18 } else { 1.0 });
                        p.text(&cnt, R::new(right - cw, y, cw, rr.h), Font::Small, if unused { c.warn } else { c.text_dim }, Align::Center);
                        right -= cw + 8.0;
                        let x0 = indent + 42.0;
                        let lw = crate::gfx::measure(&row.label, Font::Body);
                        let sw = if row.sub.is_empty() { 0.0 } else { crate::gfx::measure(&row.sub, Font::Small) };
                        if sw > 0.0 && x0 + lw + 12.0 + sw < right {
                            p.text(&row.sub, R::new(right - sw, y, sw, rr.h), Font::Small, c.text_faint, Align::Right);
                        }
                        p.text(&row.label, R::new(x0, y, right - x0, rr.h), Font::Body, icol.unwrap_or(c.text), Align::Left);
                    }
                    Key::Work(wid) | Key::FavWork(wid) => {
                        let wid = *wid;
                        let g = if wid == LAST_WS { glyph::HISTORY } else { glyph::GRID };
                        let icol = self.item_color(&row.key);
                        p.icon(g, R::new(indent + 16.0, y, 22.0, rr.h), Font::Icon, icol.unwrap_or(c.accent));
                        let mut right = rr.right() - 8.0;
                        if hovered {
                            // Al passaggio del mouse: pulsante per aprire tutto lo spazio di lavoro.
                            let br = R::new(right - 22.0, y + (rr.h - 24.0) / 2.0, 26.0, 24.0);
                            if self.is_hover(&Act::OpenWs(wid)) {
                                p.round(br, 5.0, c.accent);
                                p.icon(glyph::PLAY, br, Font::IconSmall, c.on_accent);
                            } else {
                                p.icon(glyph::PLAY, br, Font::IconSmall, c.accent);
                            }
                            self.hit_in(br, list, Act::OpenWs(wid));
                            right -= 30.0;
                        } else {
                            let cnt = row.count.to_string();
                            let cw = crate::gfx::measure(&cnt, Font::Small);
                            p.text(&cnt, R::new(right - cw, y, cw, rr.h), Font::Small, c.text_faint, Align::Right);
                            right -= cw + 8.0;
                        }
                        let x0 = indent + 42.0;
                        p.text(&row.label, R::new(x0, y, right - x0, rr.h), Font::Body, icol.unwrap_or(c.text), Align::Left);
                    }
                    Key::Folder(_) | Key::CredFolder(_) | Key::WorkFolder(_) => {
                        let ch = R::new(indent, y, 16.0, rr.h);
                        p.icon(if row.expanded { glyph::CHEVRON_DOWN } else { glyph::CHEVRON_RIGHT }, ch, Font::IconSmall, c.text_dim);
                        self.hit_in(ch, list, Act::Chevron(i));
                        let st = self.folder_styles(&row.key);
                        let fcol = st.and_then(|(styles, path)| crate::look::folder_color(styles, path));
                        let fglyph = st.and_then(|(styles, path)| styles.get(path)).and_then(|s| crate::look::icon(&s.icon));
                        let g = fglyph.unwrap_or(if row.expanded { glyph::FOLDER_OPEN } else { glyph::FOLDER });
                        p.icon(g, R::new(indent + 16.0, y, 22.0, rr.h), Font::Icon, fcol.unwrap_or(c.folder));
                        let cnt = row.count.to_string();
                        let cw = crate::gfx::measure(&cnt, Font::Small) + 12.0;
                        p.text(&row.label, R::new(indent + 42.0, y, rr.right() - indent - 48.0 - cw, rr.h), Font::BodyBold, fcol.unwrap_or(c.text), Align::Left);
                        p.round(R::new(rr.right() - cw - 6.0, y + 7.0, cw, rr.h - 14.0), 7.0, c.hover);
                        p.text(&cnt, R::new(rr.right() - cw - 6.0, y, cw, rr.h), Font::Small, c.text_dim, Align::Center);
                    }
                    Key::Conn(id) | Key::Fav(id) => {
                        let proto = row.proto.unwrap_or_default();
                        let conn = self.store.get(*id);
                        let ccol = conn.and_then(|cn| self.conn_color(cn));
                        let g = conn.map(|cn| self.conn_glyph(cn)).unwrap_or(proto_glyph(proto));
                        p.icon(g, R::new(indent + 16.0, y, 22.0, rr.h), Font::Icon, if row.dim { c.text_faint } else { ccol.unwrap_or(proto_color(proto)) });
                        let mut right = rr.right() - 8.0;
                        if let Some(st) = self.conn_status(*id) {
                            // Sessione aperta: pallino di stato, che al passaggio del mouse diventa
                            // il pulsante per scollegarsi.
                            let dr = R::new(right - 18.0, y + (rr.h - 22.0) / 2.0, 22.0, 22.0);
                            if hovered || self.is_hover(&Act::Disconnect(*id)) {
                                if self.is_hover(&Act::Disconnect(*id)) {
                                    p.round(dr, 5.0, c.border);
                                }
                                p.icon(glyph::CLOSE, dr, Font::IconSmall, c.text_dim);
                                self.hit_in(dr, list, Act::Disconnect(*id));
                            } else {
                                p.circle(right - 4.0, y + rr.h / 2.0, 4.0, status_color(st));
                            }
                            right -= 22.0;
                        }
                        let x0 = indent + 42.0;
                        let lw = crate::gfx::measure(&row.label, Font::Body);
                        let desc = conn.map(|cn| cn.description.trim()).filter(|d| !d.is_empty()).map(|d| format!(" - {d}")).unwrap_or_default();
                        let dw = if desc.is_empty() { 0.0 } else { crate::gfx::measure(&desc, Font::Body) };
                        let sw = if row.sub.is_empty() { 0.0 } else { crate::gfx::measure(&row.sub, Font::Small) };
                        if sw > 0.0 && x0 + lw + dw + 12.0 + sw < right {
                            p.text(&row.sub, R::new(right - sw, y, sw, rr.h), Font::Small, c.text_faint, Align::Right);
                        }
                        p.text(&row.label, R::new(x0, y, right - x0, rr.h), Font::Body, if row.dim { c.text_faint } else { ccol.unwrap_or(c.text) }, Align::Left);
                        if !desc.is_empty() && x0 + lw + 24.0 < right {
                            p.text(&desc, R::new(x0 + lw, y, right - x0 - lw, rr.h), Font::Body, c.text_dim, Align::Left);
                        }
                    }
                }
                self.hit_in(rr, list, Act::Row(i));
            }
        });
        // Barra di scorrimento sottile
        let total = self.rows.len() as f32 * ROW_H + 8.0;
        if total > list.h {
            let th = (list.h * list.h / total).max(24.0);
            let ty = list.y + (list.h - th) * (self.nav_scroll / (total - list.h));
            p.round(R::new(sb - 6.0, ty, 3.0, th), 1.5, c.text_faint);
        }

    }

    fn nav_button_rect(&self) -> R {
        R::new(self.reserve() + 1.0 + 6.0, 8.0, 32.0, TABBAR_H - 14.0)
    }

    fn tab_layout(&self) -> Vec<(usize, R)> {
        let (w, _) = self.client_dip();
        // Pulsante pannello (+ ingranaggio quando il pannello è nascosto).
        let x0 = self.reserve() + 1.0 + 8.0 + if self.reserve() > 0.0 { 36.0 } else { 72.0 };
        let n = self.sessions.len() as f32;
        // Ogni scheda occupa la sua larghezza più 4 DIP di spazio prima; 8 di margine a destra.
        let per_tab = |dash: f32| if n > 0.0 { ((w - x0 - dash - 8.0) / n - 4.0).max(0.0) } else { 0.0 };
        // Senza sessioni la Dashboard ha la scheda intera; con sessioni aperte resta solo
        // l'icona e lo spazio va alle schede delle connessioni, che con molte sessioni si
        // stringono fino a mostrare solo icona e pulsante di chiusura.
        let dash_w = if self.sessions.is_empty() { 132.0 } else { 40.0 };
        let tw = per_tab(dash_w).clamp(TAB_MIN_W, 230.0);
        let mut out = vec![(0usize, R::new(x0, 6.0, dash_w, TABBAR_H - 6.0))];
        for i in 0..self.sessions.len() {
            out.push((i + 1, R::new(x0 + dash_w + 4.0 + i as f32 * (tw + 4.0), 6.0, tw, TABBAR_H - 6.0)));
        }
        out
    }

    fn draw_tabbar(&self, p: &Painter) {
        let c = pal();
        let (w, _) = self.client_dip();
        let x = self.reserve() + 1.0;
        p.fill(R::new(x, 0.0, w - x, TABBAR_H), c.tabbar);
        p.hline(x, w, TABBAR_H - 1.0, c.border);
        let nb = self.nav_button_rect();
        if self.is_hover(&Act::ToggleNav) {
            p.round(nb, 6.0, c.hover);
        }
        p.icon(if self.reserve() > 0.0 { glyph::CLOSE_PANE } else { glyph::OPEN_PANE }, nb, Font::Icon, c.text_dim);
        self.hit(nb, Act::ToggleNav);
        if self.reserve() <= 0.0 {
            let gb = R::new(nb.right() + 4.0, nb.y, nb.w, nb.h);
            if self.is_hover(&Act::SettingsMenu) {
                p.round(gb, 6.0, c.hover);
            }
            p.icon(glyph::SETTINGS, gb, Font::Icon, c.text_dim);
            self.hit(gb, Act::SettingsMenu);
        }
        for (idx, r) in self.tab_layout() {
            let active = idx == self.active;
            if active {
                p.round(r, 8.0, c.tab_active);
                p.fill(R::new(r.x, r.bottom() - 8.0, r.w, 8.0), c.tab_active);
                p.vline(r.x, r.y + 8.0, r.bottom(), c.border);
                p.vline(r.right() - 1.0, r.y + 8.0, r.bottom(), c.border);
            } else if self.is_hover(&Act::Tab(idx)) || self.is_hover(&Act::CloseTab(idx)) {
                p.round(R::new(r.x, r.y + 2.0, r.w, r.h - 6.0), 7.0, c.hover);
            }
            if idx > 0 && self.sessions.get(idx - 1).is_some_and(|s| self.tab_sel.contains(&s.id())) {
                // Selezionata con Ctrl+clic.
                let sr = R::new(r.x + 1.0, r.y + 2.0, r.w - 2.0, r.h - 6.0);
                if !active {
                    p.round_a(sr, 7.0, c.accent, 0.14);
                }
                p.round_stroke(sr, 7.0, c.accent, 1.5);
            }
            let fg = if active { c.text } else { c.text_dim };
            let ty = R::new(r.x, r.y, r.w, r.h - 2.0);
            if idx == 0 {
                if active {
                    p.round(R::new(r.x + 5.0, r.y, r.w - 10.0, 3.0), 1.5, c.accent);
                }
                p.icon(glyph::HOME, R::new(r.x + 10.0, ty.y, 20.0, ty.h), Font::Icon, if active { c.accent } else { fg });
                if r.w > 80.0 {
                    let label = if self.overview && !self.sessions.is_empty() { "Overview" } else { "Dashboard" };
                    p.text(label, R::new(r.x + 36.0, ty.y, r.w - 44.0, ty.h), Font::Body, fg, Align::Left);
                }
                self.hit(r, Act::Tab(0));
                continue;
            }
            let s = &self.sessions[idx - 1];
            let proto = s.conn().protocol;
            let stored = self.store.get(s.conn().id);
            let tcol = self.tab_color(s);
            if let Some(col) = tcol {
                // Scheda colorata: tinta leggera sullo sfondo.
                if active {
                    // Angoli arrotondati solo in alto: il rettangolo scende oltre il ritaglio,
                    // così la tinta non si sovrappone a sé stessa sul fondo.
                    p.clip(r, || p.round_a(R::new(r.x, r.y, r.w, r.h + 8.0), 8.0, col, 0.22));
                } else {
                    p.round_a(R::new(r.x, r.y + 2.0, r.w, r.h - 6.0), 7.0, col, 0.14);
                }
            }
            let ir = R::new(r.x + 10.0, ty.y, 20.0, ty.h);
            p.icon(stored.map(|cn| self.conn_glyph(cn)).unwrap_or(proto_glyph(proto)), ir, Font::Icon, tcol.unwrap_or(proto_color(proto)));
            if active {
                // Linea sul bordo superiore della scheda attiva, come in VS Code: nel colore della
                // scheda o, se non ne ha uno, nel colore d'accento. Le altre schede non hanno
                // linee, così quella attiva si riconosce anche quando sono tutte dello stesso colore.
                p.round(R::new(r.x + 5.0, r.y, r.w - 10.0, 3.0), 1.5, tcol.unwrap_or(c.accent));
            }
            let st = s.status();
            p.circle(ir.right() - 2.0, ty.y + ty.h / 2.0 + 6.0, 4.5, if active { c.tab_active } else { c.tabbar });
            p.circle(ir.right() - 2.0, ty.y + ty.h / 2.0 + 6.0, 3.0, status_color(st));
            if self.attention.contains(&s.id()) {
                // Notifica non vista (comando terminato): pallino d'accento a sinistra del titolo.
                p.circle(r.x + 6.0, ty.y + ty.h / 2.0, 3.5, c.accent);
            }
            let show_close = active || self.is_hover(&Act::Tab(idx)) || self.is_hover(&Act::CloseTab(idx));
            let title_w = r.w - 36.0 - if show_close { 30.0 } else { 10.0 };
            if title_w >= 16.0 {
                p.text(&s.title(), R::new(r.x + 36.0, ty.y, title_w, ty.h), Font::Body, fg, Align::Left);
            }
            let cr = R::new(r.right() - 28.0, ty.y + (ty.h - 22.0) / 2.0, 22.0, 22.0);
            if show_close {
                if self.is_hover(&Act::CloseTab(idx)) {
                    p.round(cr, 5.0, c.hover);
                }
                p.icon(glyph::CLOSE, cr, Font::IconSmall, fg);
            }
            self.hit(cr, Act::CloseTab(idx));
            self.hit(r, Act::Tab(idx));
        }
    }

    fn draw_statusbar(&self, p: &Painter) {
        let c = pal();
        let (w, h) = self.client_dip();
        let x = self.reserve() + 1.0;
        let r = R::new(x, h - STATUS_H, w - x, STATUS_H);
        p.fill(r, c.tabbar);
        p.hline(x, w, r.y, c.border);
        let right = tf!(
            "{} connessioni  ·  {} sessioni aperte",
            "{} connections  ·  {} open sessions",
            self.store.connections.len(),
            self.sessions.len() + self.external.len()
        );
        let rw = crate::gfx::measure(&right, Font::Small) + 16.0;
        p.text(&right, R::new(r.right() - rw, r.y, rw - 8.0, r.h), Font::Small, c.text_faint, Align::Right);
        if let (true, Some((msg, color))) = (self.active > 0, &self.status) {
            p.circle(r.x + 16.0, r.y + r.h / 2.0, 4.0, *color);
            p.text(msg, R::new(r.x + 28.0, r.y, r.w - rw - 36.0, r.h), Font::Small, c.text_dim, Align::Left);
        } else if let Some(s) = self.active.checked_sub(1).and_then(|i| self.sessions.get(i)) {
            // `get`: chiudendo una sessione RDP il controllo fa ridisegnare la finestra quando la
            // sessione è già fuori dall'elenco.
            let cn = s.conn();
            let st = s.status();
            p.circle(r.x + 16.0, r.y + r.h / 2.0, 4.0, status_color(st));
            let user = if cn.username.is_empty() { String::new() } else { format!("{}@", cn.username) };
            let desc = self.store.get(cn.id).map(|c| c.description.trim().to_string()).filter(|d| !d.is_empty()).map(|d| format!("{d}  ·  ")).unwrap_or_default();
            let persist = s.persist_status().map(|p| format!("  ·  {p}")).unwrap_or_default();
            let txt = format!("{}  ·  {desc}{}  ·  {}{}{persist}", status_label(st), cn.protocol.label(), user, cn.address());
            p.text(&txt, R::new(r.x + 28.0, r.y, r.w - rw - 36.0, r.h), Font::Small, c.text_dim, Align::Left);
        } else if let Some((msg, color)) = &self.status {
            p.circle(r.x + 16.0, r.y + r.h / 2.0, 4.0, *color);
            p.text(msg, R::new(r.x + 28.0, r.y, r.w - rw - 36.0, r.h), Font::Small, c.text_dim, Align::Left);
        } else if !self.syncing.is_empty() {
            p.circle(r.x + 16.0, r.y + r.h / 2.0, 4.0, c.warn);
            p.text(t!("Sincronizzazione delle VM in corso…", "Syncing VMs…"), R::new(r.x + 28.0, r.y, r.w - rw - 36.0, r.h), Font::Small, c.text_dim, Align::Left);
        } else {
            p.text(t!("Pronto", "Ready"), R::new(r.x + 14.0, r.y, 200.0, r.h), Font::Small, c.text_dim, Align::Left);
        }
    }

    fn button(&self, p: &Painter, r: R, g: char, label: &str, primary: bool, act: Act) {
        let c = pal();
        let hov = self.is_hover(&act);
        if primary {
            p.round(r, 7.0, if hov { c.accent_hover } else { c.accent });
        } else {
            p.round(r, 7.0, if hov { c.hover } else { c.card });
            p.round_stroke(r, 7.0, c.border, 1.0);
        }
        let fg = if primary { c.on_accent } else { c.text };
        let tw = crate::gfx::measure(label, Font::BodyBold);
        let total = 22.0 + tw;
        let x = r.x + (r.w - total) / 2.0;
        p.icon(g, R::new(x, r.y, 16.0, r.h), Font::IconSmall, fg);
        p.text(label, R::new(x + 22.0, r.y, tw + 2.0, r.h), Font::BodyBold, fg, Align::Left);
        self.hit(r, act);
    }

    fn draw_dashboard(&self, p: &Painter) {
        let area = self.content_rect();
        let c = pal();
        p.fill(area, c.content);
        if self.overview && !self.sessions.is_empty() {
            p.clip(area, || self.draw_overview(p, area));
            self.draw_view_switch(p, area);
            return;
        }
        self.draw_view_switch(p, area);
        self.copy_tables.borrow_mut().clear();
        self.copy_ctx.borrow_mut().clear();
        p.clip(area, || {
            let cw = (area.w - 72.0).min(1100.0);
            let x = area.x + 36.0;
            let y = area.y + 32.0 - self.dash_scroll;
            let bottom = match &self.sel {
                Some(Key::Cred(id)) => self.draw_cred_page(p, *id, x, y, cw),
                Some(Key::Gw(id)) => self.draw_gw_page(p, *id, x, y, cw),
                // La pagina cartella resta anche con più righe selezionate nella tabella.
                Some(Key::Folder(path)) => self.draw_folder_page(p, path, x, y, cw, area),
                Some(Key::Conns) => self.draw_folder_page(p, "", x, y, cw, area),
                _ if self.is_multi() => self.draw_multi_page(p, x, y, cw),
                Some(Key::Conn(id) | Key::Fav(id)) => match self.store.get(*id) {
                    Some(conn) => self.draw_conn_page(p, conn, x, y, cw),
                    None => y,
                },
                Some(Key::Work(id) | Key::FavWork(id)) => self.draw_ws_page(p, *id, x, y, cw),
                Some(Key::Favs | Key::Works | Key::Creds | Key::CredFolder(_) | Key::WorkFolder(_) | Key::Gws) | None => self.draw_welcome(p, x, y, cw),
            };
            self.dash_h.set(bottom + self.dash_scroll - area.y + 24.0);
        });
    }

    /// Selettore "Dettagli | Overview" in alto a destra (solo con sessioni aperte).
    fn draw_view_switch(&self, p: &Painter, area: R) {
        if self.sessions.is_empty() {
            return;
        }
        let c = pal();
        let r = R::new(area.right() - 24.0 - 232.0, area.y + 14.0, 232.0, 32.0);
        p.round(r, 8.0, c.card);
        p.round_stroke(r, 8.0, c.border, 1.0);
        for (k, (label, g, ov)) in [(t!("Dettagli", "Details"), glyph::LIST, false), ("Overview", glyph::GRID, true)].into_iter().enumerate() {
            let br = R::new(r.x + 3.0 + k as f32 * 113.0, r.y + 3.0, 113.0, r.h - 6.0);
            let on = self.overview == ov;
            if on {
                p.round(br, 6.0, c.accent);
            } else if self.is_hover(&Act::ViewMode(ov)) {
                p.round(br, 6.0, c.hover);
            }
            let fg = if on { c.on_accent } else { c.text };
            let tw = crate::gfx::measure(label, Font::BodyBold);
            let x = br.x + (br.w - tw - 22.0) / 2.0;
            p.icon(g, R::new(x, br.y, 16.0, br.h), Font::IconSmall, fg);
            p.text(label, R::new(x + 22.0, br.y, tw + 2.0, br.h), if on { Font::BodyBold } else { Font::Body }, fg, Align::Left);
            self.hit(br, Act::ViewMode(ov));
        }
    }

    fn zoom_track(&self) -> R {
        let area = self.content_rect();
        R::new(area.right() - 24.0 - 180.0, area.bottom() - 30.0, 180.0, 20.0)
    }

    /// Overview: miniature di tutte le sessioni aperte.
    fn draw_overview(&self, p: &Painter, area: R) {
        let c = pal();
        let tw = self.ov_zoom;
        let th = (tw * 0.6).round();
        let label_h = 40.0;
        let gap = 22.0;
        let x0 = area.x + 28.0;
        let avail = area.w - 56.0;
        let cols = ((avail + gap) / (tw + gap)).floor().max(1.0) as usize;
        let y0 = area.y + 64.0 - self.dash_scroll;
        p.text(t!("Sessioni aperte", "Open sessions"), R::new(x0, area.y + 16.0 - self.dash_scroll, 300.0, 28.0), Font::H2, c.text, Align::Left);
        for (i, s) in self.sessions.iter().enumerate() {
            let cx = x0 + (i % cols) as f32 * (tw + gap);
            let cy = y0 + (i / cols) as f32 * (th + label_h + gap);
            if cy > area.bottom() || cy + th + label_h < area.y {
                continue;
            }
            let card = R::new(cx, cy, tw, th);
            let act = Act::Tab(i + 1);
            let hov = self.is_hover(&act);
            let stored = self.store.get(s.conn().id);
            let col = stored.and_then(|cn| self.conn_color(cn)).unwrap_or(proto_color(s.conn().protocol));
            p.round(card, 8.0, c.sidebar);
            match self.thumbs.get(&s.id()) {
                Some(t) => {
                    // Adatta mantenendo le proporzioni.
                    let scale = (card.w / t.w as f32).min(card.h / t.h as f32);
                    let (w, h) = (t.w as f32 * scale, t.h as f32 * scale);
                    p.clip(card, || p.bitmap(t, R::new(card.x + (card.w - w) / 2.0, card.y + (card.h - h) / 2.0, w, h)));
                }
                None => {
                    let g = stored.map(|cn| self.conn_glyph(cn)).unwrap_or(proto_glyph(s.conn().protocol));
                    p.icon(g, card, Font::IconLarge, c.text_faint);
                }
            }
            p.round_stroke(card, 8.0, if hov { c.accent } else { c.border }, if hov { 2.0 } else { 1.0 });
            // Etichetta "a pillola" con icona e colore della connessione.
            let title = s.title();
            let lw = (crate::gfx::measure(&title, Font::Body) + 54.0).min(tw);
            let lr = R::new(cx + (tw - lw) / 2.0, cy + th + 8.0, lw, 28.0);
            p.round_a(lr, 14.0, col, if hov { 0.30 } else { 0.18 });
            p.round_stroke(lr, 14.0, col, 1.0);
            let g = stored.map(|cn| self.conn_glyph(cn)).unwrap_or(proto_glyph(s.conn().protocol));
            p.icon(g, R::new(lr.x + 8.0, lr.y, 20.0, lr.h), Font::IconSmall, col);
            p.circle(lr.x + 26.0, lr.y + lr.h - 8.0, 3.0, status_color(s.status()));
            p.text(&title, R::new(lr.x + 34.0, lr.y, lr.w - 44.0, lr.h), Font::Body, c.text, Align::Left);
            self.hit(R::new(cx, cy, tw, th + label_h), act);
        }
        let rows = self.sessions.len().div_ceil(cols);
        self.dash_h.set(64.0 + rows as f32 * (th + label_h + gap) + 40.0);
        // Cursore dello zoom (fisso in basso a destra).
        let tr = self.zoom_track();
        p.round_a(R::new(tr.x - 34.0, tr.y - 6.0, tr.w + 46.0, tr.h + 12.0), 10.0, c.content, 0.92);
        p.icon(glyph::SEARCH, R::new(tr.x - 30.0, tr.y, 20.0, tr.h), Font::IconSmall, c.text_dim);
        let line = R::new(tr.x, tr.y + tr.h / 2.0 - 2.0, tr.w, 4.0);
        p.round(line, 2.0, c.border);
        let f = (self.ov_zoom - ZOOM_MIN) / (ZOOM_MAX - ZOOM_MIN);
        p.round(R::new(line.x, line.y, line.w * f, line.h), 2.0, c.accent);
        p.circle(tr.x + tr.w * f, tr.y + tr.h / 2.0, 8.0, c.card);
        p.circle(tr.x + tr.w * f, tr.y + tr.h / 2.0, 6.0, c.accent);
        self.hit(tr, Act::Zoom);
    }

    /// Icona "copia tabella" nell'angolo in alto a destra di una scheda larga `w`.
    fn copy_button(&self, p: &Painter, x: f32, y: f32, w: f32, title: &str, header: Vec<String>, rows: Vec<Vec<String>>) {
        let c = pal();
        let ctx = self.copy_ctx.borrow().clone();
        let title = match (ctx.is_empty(), title.is_empty()) {
            (true, _) => title.to_string(),
            (false, true) => ctx,
            (false, false) => format!("{ctx} - {title}"),
        };
        let mut tables = self.copy_tables.borrow_mut();
        let act = Act::CopyTable(tables.len());
        tables.push(CopyTable { title, header, rows });
        drop(tables);
        let r = R::new(x + w - 40.0, y + 8.0, 28.0, 26.0);
        let hov = self.is_hover(&act);
        if hov {
            p.round(r, 6.0, c.hover);
        }
        p.icon(glyph::COPY, r, Font::IconSmall, if hov { c.text } else { c.text_faint });
        self.hit(r, act);
    }

    /// Pulsante "Esporta CSV" per l'ultima tabella registrata da `copy_button`, a sinistra di esso.
    fn export_button(&self, p: &Painter, x: f32, y: f32, w: f32) {
        let c = pal();
        let n = self.copy_tables.borrow().len();
        if n == 0 {
            return;
        }
        let act = Act::ExportTable(n - 1);
        let r = R::new(x + w - 40.0, y + 8.0, 28.0, 26.0);
        let hov = self.is_hover(&act);
        if hov {
            p.round(r, 6.0, c.hover);
        }
        p.icon(glyph::DOWNLOAD, r, Font::IconSmall, if hov { c.text } else { c.text_faint });
        self.hit(r, act);
    }

    fn card(&self, p: &Painter, x: f32, y: f32, w: f32, title: &str, rows: &[(char, String, String)]) -> f32 {
        let c = pal();
        let card = R::new(x, y, w, 44.0 + rows.len() as f32 * 38.0);
        p.round(card, 10.0, c.card);
        p.round_stroke(card, 10.0, c.border, 1.0);
        p.text(title, R::new(x + 20.0, y + 12.0, w - 70.0, 20.0), Font::SmallBold, c.text_faint, Align::Left);
        self.copy_button(p, x, y, w, &nice_title(title), Vec::new(), rows.iter().map(|(_, l, v)| vec![l.clone(), v.clone()]).collect());
        let lw = (w * 0.32).clamp(100.0, 150.0);
        let mut ry = y + 40.0;
        for (i, (g, label, value)) in rows.iter().enumerate() {
            if i > 0 {
                p.hline(x + 20.0, x + w - 20.0, ry, c.border);
            }
            p.icon(*g, R::new(x + 18.0, ry, 20.0, 38.0), Font::IconSmall, c.text_dim);
            p.text(label, R::new(x + 46.0, ry, lw - 10.0, 38.0), Font::Body, c.text_dim, Align::Left);
            p.text(value, R::new(x + 46.0 + lw, ry, w - 66.0 - lw, 38.0), Font::Body, c.text, Align::Left);
            ry += 38.0;
        }
        card.bottom()
    }

    fn draw_conn_page(&self, p: &Painter, conn: &Connection, x: f32, mut y: f32, cw: f32) -> f32 {
        let c = pal();
        let pc = proto_color(conn.protocol);
        *self.copy_ctx.borrow_mut() = conn.display_name();
        let badge = R::new(x, y, 60.0, 60.0);
        p.round_a(badge, 16.0, pc, 0.16);
        p.icon(proto_glyph(conn.protocol), badge, Font::IconLarge, pc);
        p.text(&conn.display_name(), R::new(x + 78.0, y + 2.0, cw - 78.0 - 160.0, 34.0), Font::Title, c.text, Align::Left);
        let mut sub = format!("{}  ·  {}", conn.protocol.label(), conn.address());
        if !conn.description.trim().is_empty() {
            sub = format!("{}  ·  {sub}", conn.description.trim());
        }
        if !conn.group.is_empty() {
            sub.push_str(&format!("  ·  {}", norm_group(&conn.group).replace('/', " › ")));
        }
        p.text(&sub, R::new(x + 78.0, y + 36.0, cw - 78.0, 20.0), Font::Body, c.text_dim, Align::Left);
        let chip = |label: &str, color: u32, right: f32| -> f32 {
            let lw = crate::gfx::measure(label, Font::SmallBold) + 26.0;
            let r = R::new(right - lw, y + 8.0, lw, 24.0);
            p.round_a(r, 12.0, color, 0.15);
            p.circle(r.x + 12.0, r.y + 12.0, 3.5, color);
            p.text(label, R::new(r.x + 20.0, r.y, lw - 22.0, 24.0), Font::SmallBold, color, Align::Left);
            r.x - 8.0
        };
        let mut right = x + cw;
        if !self.sessions.is_empty() {
            // A destra c'è il selettore Dettagli/Overview: le etichette vanno alla sua sinistra.
            right = right.min(self.content_rect().right() - 24.0 - 232.0 - 12.0);
        }
        if let Some(st) = self.conn_status(conn.id) {
            right = chip(status_label(st), status_color(st), right);
        }
        if let Some(vm) = &conn.vm {
            if !vm.powered_on() {
                chip(t!("VM spenta", "VM powered off"), c.text_faint, right);
            }
        }
        y += 84.0;

        self.button(p, R::new(x, y, 128.0, 36.0), glyph::PLAY, t!("Connetti", "Connect"), true, Act::Connect(conn.id));
        self.button(p, R::new(x + 138.0, y, 118.0, 36.0), glyph::EDIT, t!("Modifica", "Edit"), false, Act::Edit(conn.id));
        self.button(p, R::new(x + 266.0, y, 150.0, 36.0), glyph::OPEN_EXTERNAL, t!("Client esterno", "External client"), false, Act::External(conn.id));
        y += 60.0;

        let mut rows: Vec<(char, String, String)> = Vec::new();
        if conn.protocol.is_remote() {
            rows.push((glyph::GLOBE, "Host".into(), format!("{}:{}", conn.host, conn.effective_port())));
            if conn.ssh_gateway != 0 {
                let route = match crate::gateway::spec_for(&self.store, conn.ssh_gateway) {
                    Ok(Some(s)) => s.label,
                    Ok(None) => String::new(),
                    Err(e) => e,
                };
                rows.push((glyph::NETWORK, t!("Gateway SSH", "SSH gateway").into(), route));
            }
            let (cred, origin) = self.cred_for(conn);
            match cred.as_ref() {
                Some(cr) => {
                    let how = if origin.is_empty() { String::new() } else { format!("  ({origin})") };
                    rows.push((glyph::KEY, t!("Credenziale", "Credential").into(), format!("{}{how}", cr.name)));
                    rows.push((glyph::PERSON, t!("Utente", "User").into(), cr.user_label_for(conn)));
                    rows.push((glyph::KEY, t!("Origine", "Source").into(), cr.source_label()));
                }
                None => {
                    let user = if conn.username.is_empty() {
                        "-".to_string()
                    } else if conn.domain.is_empty() {
                        conn.username.clone()
                    } else {
                        format!("{}\\{}", conn.domain, conn.username)
                    };
                    rows.push((glyph::PERSON, t!("Utente", "User").into(), user));
                    let has_pw = conn.password().is_some();
                    rows.push((glyph::KEY, "Password".into(), if has_pw { t!("Salvata nel Credential Manager", "Saved in Credential Manager").into() } else { t!("Richiesta alla connessione", "Asked when connecting").into() }));
                }
            }
        }
        match conn.protocol {
            Protocol::Rdp => {
                rows.push((glyph::GLOBE, "RD Gateway".into(), if conn.gateway.is_empty() { t!("Nessuno", "None").into() } else { conn.gateway.clone() }));
                let mut opts = Vec::new();
                if conn.admin {
                    opts.push(t!("sessione admin", "admin session"));
                }
                if conn.redirect_clipboard {
                    opts.push(t!("appunti", "clipboard"));
                }
                if conn.redirect_drives {
                    opts.push(t!("dischi locali", "local drives"));
                }
                rows.push((glyph::MONITOR, t!("Opzioni", "Options").into(), if opts.is_empty() { "-".into() } else { opts.join(", ") }));
                if !conn.rdp_view.is_default() {
                    let mut v = conn.rdp_view.resolution_text();
                    if conn.rdp_view.scale != 0 {
                        v.push_str(&tf!("  ·  scala {}%", "  ·  scale {}%", conn.rdp_view.scale));
                    }
                    rows.push((glyph::FULLSCREEN, t!("Risoluzione", "Resolution").into(), v));
                }
                if !conn.start_program.is_empty() {
                    rows.push((glyph::PLAY, t!("Programma all'avvio", "Start program").into(), conn.start_program.clone()));
                }
            }
            Protocol::Ssh => {
                rows.push((glyph::KEY, t!("Chiave privata", "Private key").into(), if let Some(cr) = self.cred_for(conn).0.filter(|cr| cr.is_ssh_key()) { tf!("1Password  ·  {}", "1Password  ·  {}", cr.op_label) } else if conn.identity_file.is_empty() { t!("Predefinita / ssh-agent", "Default / ssh-agent").into() } else { conn.identity_file.clone() }));
                let cmd = match crate::gateway::spec_for(&self.store, conn.ssh_gateway) {
                    Ok(Some(g)) if conn.launcher == crate::store::Launcher::Ssh => crate::term::ssh_command_line_via(conn, t!("<config Omnix>", "<Omnix config>"), &g.alias),
                    _ => ssh_command_line(conn),
                };
                rows.push((glyph::TERMINAL, t!("Comando", "Command").into(), cmd));
            }
            Protocol::Local => {
                rows.push((glyph::LOCAL_TERM, "Shell".into(), conn.shell.label().to_string()));
                let dir = if conn.shell == crate::store::LocalShell::Wsl && conn.start_dir.trim().is_empty() { "~".to_string() } else { crate::term::local_dir(conn) };
                rows.push((glyph::FOLDER, t!("Cartella", "Folder").into(), dir));
                if !conn.post_commands.trim().is_empty() {
                    rows.push((glyph::PLAY, t!("Comandi iniziali", "Startup commands").into(), conn.post_commands.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("  ·  ")));
                }
                rows.push((glyph::TERMINAL, t!("Comando", "Command").into(), ssh_command_line(conn)));
            }
            Protocol::Vnc => {
                rows.push((glyph::VNC, t!("Schermo", "Screen").into(), t!("adattato alla finestra · tastiera, mouse e appunti", "fitted to the window · keyboard, mouse and clipboard").into()));
            }
        }

        let vm_rows: Vec<(char, String, String)> = conn
            .vm
            .as_ref()
            .map(|vm| {
                let mut r = vec![
                    (glyph::MONITOR, "VM".into(), format!("{}  ({})", vm.vm_name, vm.vcenter)),
                    (glyph::PLAY, t!("Stato", "State").into(), if vm.powered_on() { t!("Accesa", "Powered on").into() } else if vm.power_state == "suspended" { t!("Sospesa", "Suspended").into() } else { t!("Spenta", "Powered off").into() }),
                    (glyph::TERMINAL, t!("Sistema", "System").into(), if vm.guest_os.is_empty() { "-".into() } else { vm.guest_os.clone() }),
                    (glyph::CALENDAR, t!("Fine supporto", "End of support").into(), {
                        let today = (now_secs() / 86_400) as i64;
                        crate::eos::lookup(&vm.guest_os, today).text(today)
                    }),
                    (glyph::GLOBE, t!("Rete", "Network").into(), [vm.dns_name.as_str(), vm.ip.as_str()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join("  ·  ")),
                    (glyph::FOLDER, "Datacenter".into(), if vm.folder.is_empty() { vm.datacenter.clone() } else { format!("{}  ›  {}", vm.datacenter, vm.folder.replace('/', " › ")) }),
                ];
                r.extend(vm_attr_rows(&self.store.vcenters, conn, vm));
                r
            })
            .unwrap_or_default();

        let bottom;
        if !vm_rows.is_empty() && cw >= 760.0 {
            let colw = (cw - 16.0) / 2.0;
            let b1 = self.card(p, x, y, colw, t!("DETTAGLI", "DETAILS"), &rows);
            let b2 = self.card(p, x + colw + 16.0, y, colw, "VCENTER", &vm_rows);
            bottom = b1.max(b2);
        } else {
            let mut b = self.card(p, x, y, cw, t!("DETTAGLI", "DETAILS"), &rows);
            if !vm_rows.is_empty() {
                b = self.card(p, x, b + 16.0, cw, "VCENTER", &vm_rows);
            }
            bottom = b;
        }
        y = bottom + 16.0;

        if !conn.notes.trim().is_empty() {
            let lines = conn.notes.lines().count().clamp(1, 20) as f32;
            let nc = R::new(x, y, cw, 52.0 + lines * 19.0);
            p.round(nc, 10.0, c.card);
            p.round_stroke(nc, 10.0, c.border, 1.0);
            p.text(t!("NOTE", "NOTES"), R::new(x + 20.0, y + 12.0, 200.0, 20.0), Font::SmallBold, c.text_faint, Align::Left);
            p.paragraph(&conn.notes, R::new(x + 20.0, y + 38.0, cw - 40.0, nc.h - 46.0), c.text);
            y = nc.bottom();
        }
        y
    }

    /// Riga di connessione nelle pagine della Dashboard (clic = la seleziona nell'albero).
    /// `note`: testo a destra (es. come è assegnata la credenziale).
    fn page_conn_row(&self, p: &Painter, conn: &Connection, x: f32, y: f32, w: f32, h: f32, note: &str) {
        let c = pal();
        let r = R::new(x + 8.0, y + 2.0, w - 16.0, h - 4.0);
        if self.is_hover(&Act::GoConn(conn.id)) {
            p.round(r, 6.0, c.hover);
        }
        let col = self.conn_color(conn).unwrap_or(proto_color(conn.protocol));
        p.icon(self.conn_glyph(conn), R::new(x + 18.0, y, 24.0, h), Font::Icon, col);
        let mut right = x + w - 20.0;
        if !note.is_empty() {
            let nw = crate::gfx::measure(note, Font::Small) + 4.0;
            p.text(note, R::new(right - nw, y, nw, h), Font::Small, c.text_faint, Align::Right);
            right -= nw + 16.0;
        }
        let name = conn.display_name();
        let nw = crate::gfx::measure(&name, Font::Body).min(right - x - 52.0);
        p.text(&name, R::new(x + 52.0, y, nw + 2.0, h), Font::Body, c.text, Align::Left);
        let hx = x + 52.0 + nw + 14.0;
        if hx + 40.0 < right {
            let g = norm_group(&conn.group).replace('/', " › ");
            let sub = if g.is_empty() { conn.host.clone() } else { format!("{}  ·  {g}", conn.host) };
            p.text(&sub, R::new(hx, y, right - hx, h), Font::Small, c.text_faint, Align::Left);
        }
        self.hit(r, Act::GoConn(conn.id));
    }

    /// Pagina di un profilo di credenziali: dati e connessioni che lo usano.
    fn draw_cred_page(&self, p: &Painter, id: u64, x: f32, mut y: f32, cw: f32) -> f32 {
        let Some(cr) = self.store.credential(id) else { return y };
        let c = pal();
        *self.copy_ctx.borrow_mut() = cr.name.clone();
        let badge = R::new(x, y, 60.0, 60.0);
        p.round_a(badge, 16.0, c.accent, 0.16);
        p.icon(glyph::KEY, badge, Font::IconLarge, c.accent);
        p.text(&cr.name, R::new(x + 78.0, y + 2.0, cw - 78.0, 34.0), Font::Title, c.text, Align::Left);
        p.text(&format!("{}  ·  {}", cr.source_label(), cr.user_label()), R::new(x + 78.0, y + 36.0, cw - 78.0, 20.0), Font::Body, c.text_dim, Align::Left);
        y += 84.0;
        self.button(p, R::new(x, y, 128.0, 36.0), glyph::EDIT, t!("Modifica", "Edit"), true, Act::Cmd(M_CRED_EDIT));
        self.button(p, R::new(x + 138.0, y, 118.0, 36.0), glyph::DELETE, t!("Elimina", "Delete"), false, Act::Cmd(M_CRED_DEL));
        p.text(
            t!("Trascinala su una connessione, sulla selezione o su una cartella per assegnarla.", "Drag it onto a connection, the selection or a folder to assign it."),
            R::new(x + 272.0, y, cw - 272.0, 36.0),
            Font::Small,
            c.text_faint,
            Align::Left,
        );
        y += 60.0;
        // Altri usi: accesso API di vCenter, gateway SSH.
        let mut other: Vec<(char, String, String)> = Vec::new();
        for v in self.store.vcenters.iter().filter(|v| v.credential == id) {
            other.push((glyph::CLOUD, v.kind.label().into(), tf!("{}  (accesso API per la sincronizzazione)", "{}  (API access for the sync)", v.name)));
        }
        for g in self.store.gateways.iter().filter(|g| g.credential == id) {
            other.push((glyph::NETWORK, t!("Gateway SSH", "SSH gateway").into(), format!("{}  ({})", g.name, g.address())));
        }
        if !other.is_empty() {
            y = self.card(p, x, y, cw, t!("USATA ANCHE DA", "ALSO USED BY"), &other) + 16.0;
        }
        // Connessioni che la usano: scelta a mano o assegnata da una regola.
        let mut used: Vec<(&Connection, String)> = Vec::new();
        for conn in &self.store.connections {
            if conn.credential_manual {
                if conn.credential == id {
                    used.push((conn, t!("scelta a mano", "set by hand").into()));
                }
            } else if conn.op_link.is_none() {
                let (cid, rule) = self.store.effective_credential(conn);
                if cid == id {
                    used.push((conn, rule.map(|r| tf!("regola «{}»", "rule \"{}\"", r.title())).unwrap_or_else(|| t!("automatica", "automatic").into())));
                }
            }
        }
        used.sort_by_key(|(c, _)| c.display_name().to_lowercase());
        const LH: f32 = 38.0;
        let card = R::new(x, y, cw, 48.0 + (used.len().max(1) as f32) * LH);
        p.round(card, 10.0, c.card);
        p.round_stroke(card, 10.0, c.border, 1.0);
        p.text(&tf!("USATA DA {} CONNESSIONI", "USED BY {} CONNECTIONS", used.len()), R::new(x + 20.0, y + 12.0, cw - 70.0, 20.0), Font::SmallBold, c.text_faint, Align::Left);
        if !used.is_empty() {
            let rows = used.iter().map(|(cn, how)| vec![cn.display_name(), cn.host.clone(), cn.protocol.label().to_string(), how.clone()]).collect();
            self.copy_button(p, x, y, cw, t!("Connessioni", "Connections"), vec![t!("Nome", "Name").into(), "Host".into(), t!("Tipo", "Type").into(), t!("Assegnata", "Assigned").into()], rows);
        }
        if used.is_empty() {
            p.text(t!("Nessuna connessione usa questa credenziale.", "No connection uses this credential."), R::new(x + 20.0, y + 40.0, cw - 40.0, LH), Font::Body, c.text_faint, Align::Left);
        }
        for (k, (conn, how)) in used.iter().enumerate() {
            self.page_conn_row(p, conn, x, y + 40.0 + k as f32 * LH, cw, LH, how);
        }
        card.bottom()
    }

    /// Pagina di un gateway SSH: indirizzo, catena e connessioni che lo usano.
    fn draw_gw_page(&self, p: &Painter, id: u64, x: f32, mut y: f32, cw: f32) -> f32 {
        let Some(g) = self.store.gateway(id) else { return y };
        let c = pal();
        *self.copy_ctx.borrow_mut() = g.name.clone();
        let badge = R::new(x, y, 60.0, 60.0);
        p.round_a(badge, 16.0, c.ssh, 0.16);
        p.icon(glyph::NETWORK, badge, Font::IconLarge, c.ssh);
        p.text(&g.name, R::new(x + 78.0, y + 2.0, cw - 78.0, 34.0), Font::Title, c.text, Align::Left);
        let route = crate::gateway::spec_for(&self.store, id).ok().flatten().map(|s| s.label).unwrap_or_default();
        let mut sub = format!("ssh {}", g.address());
        if g.via != 0 {
            sub.push_str(&tf!("  ·  percorso: {route}", "  ·  route: {route}"));
        }
        p.text(&sub, R::new(x + 78.0, y + 36.0, cw - 78.0, 20.0), Font::Body, c.text_dim, Align::Left);
        y += 84.0;
        self.button(p, R::new(x, y, 128.0, 36.0), glyph::EDIT, t!("Modifica", "Edit"), true, Act::Cmd(M_GW_EDIT));
        self.button(p, R::new(x + 138.0, y, 118.0, 36.0), glyph::DELETE, t!("Elimina", "Delete"), false, Act::Cmd(M_GW_DEL));
        p.text(
            t!("Trascinalo su una connessione, sulla selezione o su una cartella per farle passare da qui.", "Drag it onto a connection, the selection or a folder to route them through it."),
            R::new(x + 272.0, y, cw - 272.0, 36.0),
            Font::Small,
            c.text_faint,
            Align::Left,
        );
        y += 60.0;
        let mut rows: Vec<(char, String, String)> = vec![(glyph::GLOBE, "Host".into(), format!("{}:{}", g.host, g.effective_port()))];
        let user = if g.username.is_empty() { t!("dalla credenziale", "from the credential").to_string() } else { g.username.clone() };
        rows.push((glyph::PERSON, t!("Utente", "User").into(), user));
        let auth = if let Some(cr) = self.store.credential(g.credential) {
            tf!("credenziale «{}»", "credential \"{}\"", cr.name)
        } else if g.password().is_some() {
            t!("password salvata nel Credential Manager", "password saved in Credential Manager").to_string()
        } else if !g.identity_file.is_empty() {
            tf!("chiave {}", "key {}", g.identity_file)
        } else {
            t!("chiavi predefinite / ssh-agent, altrimenti password chiesta", "default keys / ssh-agent, otherwise password asked").to_string()
        };
        rows.push((glyph::KEY, t!("Accesso", "Sign-in").into(), auth));
        if g.via != 0 {
            rows.push((glyph::NETWORK, t!("Passa da", "Goes through").into(), self.store.gateway(g.via).map(|v| v.name.clone()).unwrap_or_default()));
        }
        y = self.card(p, x, y, cw, "GATEWAY", &rows) + 16.0;
        let mut used: Vec<&Connection> = self.store.connections.iter().filter(|cn| cn.ssh_gateway == id).collect();
        used.sort_by_key(|cn| cn.display_name().to_lowercase());
        const LH: f32 = 38.0;
        let card = R::new(x, y, cw, 48.0 + (used.len().max(1) as f32) * LH);
        p.round(card, 10.0, c.card);
        p.round_stroke(card, 10.0, c.border, 1.0);
        p.text(&tf!("USATO DA {} CONNESSIONI", "USED BY {} CONNECTIONS", used.len()), R::new(x + 20.0, y + 12.0, cw - 70.0, 20.0), Font::SmallBold, c.text_faint, Align::Left);
        if !used.is_empty() {
            let rows = used.iter().map(|cn| vec![cn.display_name(), cn.host.clone(), cn.protocol.label().to_string()]).collect();
            self.copy_button(p, x, y, cw, t!("Connessioni", "Connections"), vec![t!("Nome", "Name").into(), "Host".into(), t!("Tipo", "Type").into()], rows);
        }
        if used.is_empty() {
            p.text(t!("Nessuna connessione passa da questo gateway.", "No connection goes through this gateway."), R::new(x + 20.0, y + 40.0, cw - 40.0, LH), Font::Body, c.text_faint, Align::Left);
        }
        for (k, conn) in used.iter().enumerate() {
            self.page_conn_row(p, conn, x, y + 40.0 + k as f32 * LH, cw, LH, conn.protocol.label());
        }
        card.bottom()
    }

    /// Pagina della selezione multipla.
    fn draw_multi_page(&self, p: &Painter, x: f32, mut y: f32, cw: f32) -> f32 {
        let c = pal();
        let ids = self.selected_ids();
        let badge = R::new(x, y, 60.0, 60.0);
        p.round_a(badge, 16.0, c.accent, 0.16);
        p.icon(glyph::CHECK, badge, Font::IconLarge, c.accent);
        p.text(&tf!("{} connessioni selezionate", "{} connections selected", ids.len()), R::new(x + 78.0, y + 2.0, cw - 78.0, 34.0), Font::Title, c.text, Align::Left);
        p.text(
            t!("Ctrl+clic aggiunge o toglie · Maiusc+clic seleziona un intervallo · Esc annulla", "Ctrl+click adds or removes · Shift+click selects a range · Esc clears"),
            R::new(x + 78.0, y + 36.0, cw - 78.0, 20.0),
            Font::Body,
            c.text_dim,
            Align::Left,
        );
        y += 84.0;
        self.button(p, R::new(x, y, 170.0, 36.0), glyph::PLAY, t!("Connetti tutte", "Connect all"), true, Act::Cmd(M_CONNECT));
        self.button(p, R::new(x + 180.0, y, 118.0, 36.0), glyph::DELETE, t!("Elimina", "Delete"), false, Act::Cmd(M_DELETE));
        p.text(
            t!("Tasto destro per credenziale, preferiti, spazio di lavoro, colore e icona. Trascinale in una cartella per spostarle.", "Right-click for credential, favorites, workspace, color and icon. Drag them to a folder to move them."),
            R::new(x + 314.0, y, cw - 314.0, 36.0),
            Font::Small,
            c.text_faint,
            Align::Left,
        );
        y += 60.0;
        const LH: f32 = 38.0;
        let card = R::new(x, y, cw, 16.0 + ids.len() as f32 * LH);
        p.round(card, 10.0, c.card);
        p.round_stroke(card, 10.0, c.border, 1.0);
        for (k, id) in ids.iter().enumerate() {
            if let Some(conn) = self.store.get(*id) {
                let how = match self.cred_for(conn).0 {
                    Some(cr) => cr.name,
                    None => String::new(),
                };
                self.page_conn_row(p, conn, x, y + 8.0 + k as f32 * LH, cw, LH, &how);
            }
        }
        card.bottom()
    }

    /// Pagina di uno spazio di lavoro: pulsanti e connessioni.
    fn draw_ws_page(&self, p: &Painter, wid: u64, x: f32, mut y: f32, cw: f32) -> f32 {
        let Some(ws) = self.ws_get(wid) else { return y };
        let c = pal();
        *self.copy_ctx.borrow_mut() = ws.name.clone();
        let last = wid == LAST_WS;
        let badge = R::new(x, y, 60.0, 60.0);
        p.round_a(badge, 16.0, c.accent, 0.16);
        p.icon(if last { glyph::HISTORY } else { glyph::GRID }, badge, Font::IconLarge, c.accent);
        p.text(&ws.name, R::new(x + 78.0, y + 2.0, cw - 78.0, 34.0), Font::Title, c.text, Align::Left);
        let open = ws.items.iter().filter(|it| self.conn_status(it.conn).is_some()).count();
        let n = ws.items.len();
        let mut sub = if n == 1 { t!("1 connessione", "1 connection").to_string() } else { tf!("{n} connessioni", "{n} connections") };
        if open > 0 {
            sub.push_str(&tf!("  ·  {open} già aperte", "  ·  {open} already open"));
        }
        if last {
            sub.push_str(t!("  ·  sessioni aperte alla chiusura di Omnix", "  ·  sessions open when Omnix was closed"));
        }
        p.text(&sub, R::new(x + 78.0, y + 36.0, cw - 78.0, 20.0), Font::Body, c.text_dim, Align::Left);
        y += 84.0;

        let mut buttons: Vec<(char, &str, bool, Act)> = vec![
            (glyph::PLAY, t!("Apri", "Open"), true, Act::OpenWs(wid)),
            (glyph::GRID, t!("Chiudi le altre e apri", "Close others and open"), false, Act::Cmd(M_WS_OPEN_ONLY)),
        ];
        if last {
            buttons.push((glyph::ADD, t!("Salva come spazio di lavoro…", "Save as workspace…"), false, Act::Cmd(M_WS_SAVE_LAST)));
        } else {
            buttons.push((glyph::SYNC, t!("Aggiorna con le sessioni aperte", "Update with open sessions"), false, Act::Cmd(M_WS_UPDATE)));
            buttons.push((glyph::EDIT, t!("Rinomina", "Rename"), false, Act::Cmd(M_WS_RENAME)));
            buttons.push((glyph::DELETE, t!("Elimina", "Delete"), false, Act::Cmd(M_WS_DELETE)));
        }
        let mut bx = x;
        for (g, label, primary, act) in buttons {
            let bw = crate::gfx::measure(label, Font::BodyBold) + 54.0;
            if bx > x && bx + bw > x + cw {
                bx = x;
                y += 46.0;
            }
            self.button(p, R::new(bx, y, bw, 36.0), g, label, primary, act);
            bx += bw + 10.0;
        }
        y += 60.0;

        const LH: f32 = 40.0;
        let card = R::new(x, y, cw, 48.0 + (n.max(1) as f32) * LH);
        p.round(card, 10.0, c.card);
        p.round_stroke(card, 10.0, c.border, 1.0);
        p.text(t!("CONNESSIONI", "CONNECTIONS"), R::new(x + 20.0, y + 12.0, 300.0, 20.0), Font::SmallBold, c.text_faint, Align::Left);
        if n > 0 {
            let rows = ws
                .items
                .iter()
                .filter_map(|it| self.store.get(it.conn))
                .map(|cn| {
                    let st = self.conn_status(cn.id).map(|s| status_label(s).to_string()).unwrap_or_else(|| "-".into());
                    vec![cn.display_name(), cn.host.clone(), cn.protocol.label().to_string(), st]
                })
                .collect();
            self.copy_button(p, x, y, cw, t!("Connessioni", "Connections"), vec![t!("Nome", "Name").into(), "Host".into(), t!("Tipo", "Type").into(), t!("Stato", "Status").into()], rows);
        }
        if n == 0 {
            p.text(
                t!("Nessuna connessione: aggiungile dal menu di una connessione (Aggiungi a spazio di lavoro).", "No connections: add them from a connection's menu (Add to workspace)."),
                R::new(x + 20.0, y + 40.0, cw - 40.0, LH),
                Font::Body,
                c.text_faint,
                Align::Left,
            );
        }
        for (k, it) in ws.items.iter().enumerate() {
            let ry = y + 40.0 + k as f32 * LH;
            if k > 0 {
                p.hline(x + 16.0, x + cw - 16.0, ry, c.border);
            }
            let mut right = x + cw - 16.0;
            if !last {
                let xr = R::new(right - 26.0, ry + (LH - 26.0) / 2.0, 26.0, 26.0);
                let hov = self.is_hover(&Act::WsRemove(it.conn));
                if hov {
                    p.round(xr, 5.0, c.hover);
                }
                p.icon(glyph::CLOSE, xr, Font::IconSmall, if hov { c.text } else { c.text_faint });
                self.hit(xr, Act::WsRemove(it.conn));
                right -= 36.0;
            }
            let Some(conn) = self.store.get(it.conn) else {
                p.text(t!("(connessione eliminata)", "(deleted connection)"), R::new(x + 52.0, ry, right - x - 52.0, LH), Font::Body, c.text_faint, Align::Left);
                continue;
            };
            let col = self.conn_color(conn).unwrap_or(proto_color(conn.protocol));
            p.icon(self.conn_glyph(conn), R::new(x + 18.0, ry, 24.0, LH), Font::Icon, col);
            if let Some(st) = self.conn_status(conn.id) {
                let label = status_label(st);
                let lw = crate::gfx::measure(label, Font::Small) + 4.0;
                p.text(label, R::new(right - lw, ry, lw, LH), Font::Small, status_color(st), Align::Right);
                p.circle(right - lw - 10.0, ry + LH / 2.0, 4.0, status_color(st));
                right -= lw + 24.0;
            }
            if it.window.is_some() {
                let label = t!("finestra separata", "separate window");
                let lw = crate::gfx::measure(label, Font::Small) + 4.0;
                p.text(label, R::new(right - lw, ry, lw, LH), Font::Small, c.text_faint, Align::Right);
                right -= lw + 16.0;
            }
            let name = conn.display_name();
            let nw = crate::gfx::measure(&name, Font::Body).min(right - x - 52.0);
            p.text(&name, R::new(x + 52.0, ry, nw + 2.0, LH), Font::Body, c.text, Align::Left);
            let host = format!("{}  ·  {}", conn.protocol.label(), conn.host);
            let hx = x + 52.0 + nw + 14.0;
            if hx + 40.0 < right {
                p.text(&host, R::new(hx, ry, right - hx, LH), Font::Small, c.text_faint, Align::Left);
            }
        }
        card.bottom()
    }

    /// Colonne della tabella cartella nell'ordine in cui compaiono: (id, chiave salvata).
    /// Sistema operativo e fine supporto compaiono solo nelle cartelle con VM.
    const TABLE_COLS: [(u8, &'static str); 10] = [
        (0, "name"),
        (1, "host"),
        (8, "os"),
        (9, "eos"),
        (2, "type"),
        (3, "status"),
        (4, "user"),
        (5, "credential"),
        (6, "subfolder"),
        (7, "last_used"),
    ];

    fn col_title(id: u8) -> &'static str {
        match id {
            0 => t!("Nome", "Name"),
            1 => "Host",
            2 => t!("Tipo", "Type"),
            3 => t!("Stato", "Status"),
            4 => t!("Utente", "User"),
            5 => t!("Credenziale", "Credential"),
            6 => t!("Sottocartella", "Subfolder"),
            7 => t!("Ultimo uso", "Last used"),
            8 => t!("Sistema operativo", "Operating system"),
            9 => t!("Fine supporto", "End of support"),
            _ => "",
        }
    }

    fn col_hidden(&self, id: u8) -> bool {
        Self::TABLE_COLS.iter().find(|c| c.0 == id).is_some_and(|(_, key)| self.store.ui.table_hidden.iter().any(|h| h == key))
    }

    /// Colonne scelte dall'utente, nell'ordine (il nome c'è sempre).
    fn table_visible(&self, with_vm: bool) -> Vec<u8> {
        Self::TABLE_COLS.iter().map(|c| c.0).filter(|&id| id == 0 || !self.col_hidden(id)).filter(|&id| with_vm || id < 8).collect()
    }

    fn col_key(id: u8) -> &'static str {
        Self::TABLE_COLS.iter().find(|c| c.0 == id).map(|c| c.1).unwrap_or("")
    }

    /// Colonne della tabella cartella che stanno nella larghezza: (id, titolo, x relativa, larghezza).
    /// Una colonna allargata a mano ha la sua larghezza fissa; le altre si dividono lo spazio.
    fn table_columns(w: f32, visible: &[u8], fixed: &std::collections::BTreeMap<String, f32>) -> Vec<(u8, &'static str, f32, f32)> {
        // (larghezza minima, peso per lo spazio in più)
        let size = |id: u8| match id {
            0 => (200.0, 3.0),
            1 => (150.0, 2.0),
            2 => (64.0, 0.0),
            3 => (120.0, 0.0),
            4 => (140.0, 1.5),
            5 => (120.0, 1.0),
            6 => (140.0, 1.5),
            7 => (110.0, 0.0),
            8 => (190.0, 1.5),
            9 => (200.0, 1.0),
            _ => (100.0, 0.0),
        };
        let size = |id: u8| match fixed.get(Self::col_key(id)) {
            Some(&w) => (w, 0.0),
            None => size(id),
        };
        let mut cols: Vec<(u8, &str, f32, f32)> = visible.iter().map(|&id| (id, Self::col_title(id), size(id).0, size(id).1)).collect();
        // Con poco spazio si tolgono prima le colonne meno importanti.
        let drop_order = [6u8, 7, 2, 5, 4, 8, 3, 9];
        let avail = w - 16.0;
        for d in drop_order {
            if cols.iter().map(|c| c.2).sum::<f32>() <= avail {
                break;
            }
            cols.retain(|c| c.0 != d);
        }
        let extra = (avail - cols.iter().map(|c| c.2).sum::<f32>()).max(0.0);
        let weights: f32 = cols.iter().map(|c| c.3).sum::<f32>();
        // Tutte fisse: lo spazio in più va all'ultima colonna.
        let n = cols.len();
        if weights == 0.0 && n > 0 {
            cols[n - 1].3 = 1.0;
        }
        let weights = weights.max(1.0);
        let mut x = 8.0;
        cols.iter()
            .map(|&(id, t, min, wt)| {
                let cw = min + extra * wt / weights;
                let r = (id, t, x, cw);
                x += cw;
                r
            })
            .collect()
    }

    /// Menu dei titoli della tabella: colonne da mostrare.
    fn table_cols_menu(&self) {
        let mut items: Vec<crate::menu::Item> = Self::TABLE_COLS
            .iter()
            .filter(|c| c.0 != 0)
            .map(|&(id, _)| crate::menu::Item::new(M_TCOL + id as u16, Self::col_title(id), true, !self.col_hidden(id)))
            .collect();
        items.push(crate::menu::Item::separator());
        items.push(crate::menu::Item::new(M_TCOL_AUTO, t!("Larghezza automatica per tutte le colonne", "Automatic width for all columns"), !self.store.ui.table_widths.is_empty(), false));
        self.popup_items(items);
    }

    /// Testo di una cella della tabella cartella. `display`: come nella tabella (la fine
    /// supporto mostra solo la data), altrimenti completo (per copia ed esportazione).
    fn table_cell(&self, id: u8, cn: &Connection, rel: &str, eday: i64, display: bool) -> String {
        let off = cn.vm.as_ref().map(|v| !v.powered_on()).unwrap_or(false);
        match id {
            0 => cn.display_name(),
            1 => {
                if display && !cn.protocol.is_remote() {
                    cn.shell.label().to_string()
                } else {
                    cn.host.clone()
                }
            }
            2 => cn.protocol.label().to_string(),
            3 => match self.conn_status(cn.id) {
                Some(st) => status_label(st).to_string(),
                None if off => t!("VM spenta", "VM powered off").to_string(),
                None => "-".to_string(),
            },
            4 => or_dash(self.user_of(cn)),
            5 => or_dash(self.credential_of(cn)),
            6 => or_dash(rel.to_string()),
            7 => days_ago(cn.last_used, eday.max(0) as u64),
            8 => or_dash(cn.vm.as_ref().map(|v| v.guest_os.clone()).unwrap_or_default()),
            9 => match Self::eos_of(cn, eday) {
                Some(e) if display => {
                    let d = e.detail(eday);
                    if e.status == crate::eos::Status::Unknown || d.is_empty() { e.status.label().to_string() } else { d }
                }
                Some(e) => e.text(eday),
                None => "-".into(),
            },
            _ => String::new(),
        }
    }

    /// Doppio clic sul bordo di una colonna: larghezza adatta al testo più lungo.
    fn autofit_col(&mut self, id: u8) {
        let path = self.table_path.borrow().clone();
        let eday = (now_secs() / 86_400) as i64;
        let ids = self.table_ids.borrow().clone();
        let extra = match id {
            0 => 24.0,
            3 | 9 => 16.0,
            _ => 0.0,
        };
        let mut w = crate::gfx::measure(Self::col_title(id), Font::SmallBold) + 20.0;
        for cid in ids {
            if let Some(cn) = self.store.get(cid) {
                let rel = norm_group(&cn.group).get(path.len()..).unwrap_or("").trim_start_matches('/').replace('/', " › ");
                let mut t = self.table_cell(id, cn, &rel, eday, true);
                if id == 0 && !cn.description.trim().is_empty() {
                    t.push_str(&format!(" - {}", cn.description.trim()));
                }
                w = w.max(crate::gfx::measure(&t, Font::Body) + extra);
            }
        }
        let w = (w + 26.0).clamp(60.0, 900.0);
        self.store.ui.table_widths.insert(Self::col_key(id).to_string(), w.round());
        self.save();
        self.invalidate();
    }

    fn toggle_table_col(&mut self, id: u8) {
        let Some(&(_, key)) = Self::TABLE_COLS.iter().find(|c| c.0 == id && c.0 != 0) else { return };
        let hidden = &mut self.store.ui.table_hidden;
        if let Some(i) = hidden.iter().position(|h| h == key) {
            hidden.remove(i);
        } else {
            hidden.push(key.to_string());
        }
        self.save();
        self.invalidate();
    }

    /// Fine supporto del sistema operativo di una VM (None per le connessioni non VM).
    fn eos_of(cn: &Connection, today: i64) -> Option<crate::eos::Eos> {
        cn.vm.as_ref().map(|v| crate::eos::lookup(&v.guest_os, today))
    }

    /// Scarica in background le date di fine supporto, se sono vecchie di un giorno.
    fn eos_tick(&self) {
        if !crate::eos::begin_refresh() {
            return;
        }
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let ok = crate::eos::refresh().is_ok();
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut c_void)), WM_EOS_DONE, WPARAM(ok as usize), LPARAM(0));
            }
        });
    }

    fn user_of(&self, c: &Connection) -> String {
        if !c.protocol.is_remote() {
            return String::new();
        }
        if let Some(cr) = self.cred_for(c).0 {
            return cr.user_label_for(c);
        }
        match (c.domain.is_empty(), c.username.is_empty()) {
            (_, true) => String::new(),
            (true, false) => c.username.clone(),
            (false, false) => format!("{}\\{}", c.domain, c.username),
        }
    }

    fn credential_of(&self, c: &Connection) -> String {
        if !c.protocol.is_remote() {
            return String::new();
        }
        if let Some(cr) = self.cred_for(c).0 {
            return cr.name;
        }
        if !c.credential_manual && c.credential != 0 {
            return t!("profilo mancante", "missing profile").into();
        }
        if self.has_password(c) { t!("Salvata", "Saved").into() } else { String::new() }
    }

    fn draw_folder_page(&self, p: &Painter, path: &str, x: f32, mut y: f32, cw: f32, area: R) -> f32 {
        let c = pal();
        let filter = get_text(self.search).trim().to_lowercase();
        let mut conns: Vec<&Connection> = self
            .store
            .connections
            .iter()
            .filter(|cn| {
                let g = norm_group(&cn.group);
                path.is_empty() || g == path || g.starts_with(&format!("{path}/"))
            })
            .filter(|cn| filter.is_empty() || cn.display_name().to_lowercase().contains(&filter) || cn.host.to_lowercase().contains(&filter))
            .collect();
        let rel = |cn: &Connection| norm_group(&cn.group).get(path.len()..).unwrap_or("").trim_start_matches('/').replace('/', " › ");
        let total = conns.len();
        // Filtro della pagina: tutte le parole devono comparire.
        let ff = get_text(self.ffilter).to_lowercase();
        let words = parse_filter(&ff);
        conns.retain(|cn| self.table_match(cn, &words, &rel(cn)));
        *self.table_path.borrow_mut() = path.to_string();
        let (col, asc) = self.table_sort;
        let eday = (now_secs() / 86_400) as i64;
        let os_of = |cn: &Connection| cn.vm.as_ref().map(|v| v.guest_os.clone()).unwrap_or_default();
        conns.sort_by(|a, b| {
            let o = match col {
                8 => (os_of(a).is_empty(), os_of(a).to_lowercase()).cmp(&(os_of(b).is_empty(), os_of(b).to_lowercase())),
                9 => {
                    let k = |cn: &Connection| Self::eos_of(cn, eday).map(|e| e.sort_key());
                    (k(a).is_none(), k(a)).cmp(&(k(b).is_none(), k(b)))
                }
                1 => a.host.to_lowercase().cmp(&b.host.to_lowercase()),
                2 => a.protocol.label().cmp(b.protocol.label()),
                3 => self.conn_status(b.id).is_some().cmp(&self.conn_status(a.id).is_some()),
                4 => self.user_of(a).to_lowercase().cmp(&self.user_of(b).to_lowercase()),
                5 => self.credential_of(a).cmp(&self.credential_of(b)),
                6 => rel(a).cmp(&rel(b)),
                7 => b.last_used.cmp(&a.last_used),
                _ => std::cmp::Ordering::Equal,
            }
            .then_with(|| a.display_name().to_lowercase().cmp(&b.display_name().to_lowercase()));
            if asc { o } else { o.reverse() }
        });

        // Intestazione con colore e icona della cartella.
        let fcol = self.folder_color(path).unwrap_or(c.folder);
        let fglyph = self.store.folders.get(path).and_then(|s| crate::look::icon(&s.icon)).unwrap_or(glyph::FOLDER_OPEN);
        let badge = R::new(x, y, 60.0, 60.0);
        p.round_a(badge, 16.0, fcol, 0.16);
        p.icon(fglyph, badge, Font::IconLarge, fcol);
        let title = if path.is_empty() { t!("Connessioni", "Connections") } else { path.rsplit('/').next().unwrap_or(path) };
        p.text(title, R::new(x + 78.0, y + 2.0, cw - 78.0 - 250.0, 34.0), Font::Title, c.text, Align::Left);
        let n_rdp = conns.iter().filter(|c| c.protocol == Protocol::Rdp).count();
        let n_on = conns.iter().filter(|c| self.conn_status(c.id).is_some()).count();
        let where_ = if path.is_empty() { t!("tutte le cartelle", "all folders").to_string() } else { path.replace('/', " › ") };
        let mut sub = if words.is_empty() {
            tf!("{where_}  ·  {} connessioni ({} RDP)  ·  {} aperte", "{where_}  ·  {} connections ({} RDP)  ·  {} open", conns.len(), n_rdp, n_on)
        } else {
            tf!("{where_}  ·  {} di {total} connessioni  ·  {} aperte", "{where_}  ·  {} of {total} connections  ·  {} open", conns.len(), n_on)
        };
        if !filter.is_empty() {
            sub.push_str(&tf!("  ·  ricerca «{filter}»", "  ·  search \"{filter}\""));
        }
        if self.is_multi() {
            sub.push_str(&tf!("  ·  {} selezionate (tasto destro per le azioni)", "  ·  {} selected (right-click for actions)", self.multi.len()));
        }
        p.text(&sub, R::new(x + 78.0, y + 36.0, cw - 78.0, 20.0), Font::Body, c.text_dim, Align::Left);
        y += 84.0;

        // Filtro e selezione.
        let qf_label = t!("Filtri", "Filters");
        let qf_w = crate::gfx::measure(qf_label, Font::BodyBold) + 54.0;
        let fr = R::new(x, y, (cw - 270.0 - qf_w).clamp(240.0, 520.0), 34.0);
        let focused = unsafe { GetFocus() } == self.ffilter;
        p.round(fr, 7.0, c.input);
        p.round_stroke(fr, 7.0, if focused { c.accent } else { c.border }, if focused { 1.5 } else { 1.0 });
        p.icon(glyph::FILTER, R::new(fr.x + 6.0, fr.y, 26.0, fr.h), Font::IconSmall, c.text_dim);
        self.ffilter_rect.set(Some(R::new(fr.x + 34.0, fr.y + (fr.h - 20.0) / 2.0, fr.w - 34.0 - 32.0, 20.0)));
        if !ff.is_empty() {
            let cr = R::new(fr.right() - 30.0, fr.y + (fr.h - 24.0) / 2.0, 24.0, 24.0);
            if self.is_hover(&Act::ClearFFilter) {
                p.round(cr, 5.0, c.hover);
            }
            p.icon(glyph::CLOSE, cr, Font::IconSmall, c.text_dim);
            self.hit(cr, Act::ClearFFilter);
        }
        let with_vm = conns.iter().any(|cn| cn.vm.is_some());
        let all_label = tf!("Seleziona tutte ({})", "Select all ({})", conns.len());
        let bw = crate::gfx::measure(&all_label, Font::BodyBold) + 54.0;
        self.button(p, R::new(fr.right() + 10.0, y, qf_w, 34.0), glyph::FILTER, qf_label, false, Act::Cmd(M_QF_MENU));
        if conns.len() > 1 {
            self.button(p, R::new(fr.right() + 20.0 + qf_w, y, bw, 34.0), glyph::CHECK, &all_label, false, Act::Cmd(M_TABLE_ALL));
        }
        if !conns.is_empty() {
            *self.copy_ctx.borrow_mut() = title.to_string();
            let visible = self.table_visible(with_vm);
            let header: Vec<String> = visible.iter().map(|&id| Self::col_title(id).to_string()).collect();
            let rows = conns.iter().map(|cn| visible.iter().map(|&id| self.table_cell(id, cn, &rel(cn), eday, false)).collect()).collect();
            self.copy_button(p, x, y - 5.0, cw + 12.0, "", header, rows);
            self.export_button(p, x, y - 5.0, cw + 12.0 - 34.0);
        }
        y += 44.0;
        *self.table_ids.borrow_mut() = conns.iter().map(|c| c.id).collect();
        if conns.is_empty() {
            p.text(
                if words.is_empty() && filter.is_empty() { t!("Cartella vuota.", "Empty folder.") } else { t!("Nessuna connessione corrisponde al filtro.", "No connections match the filter.") },
                R::new(x, y, cw, 24.0),
                Font::Body,
                c.text_faint,
                Align::Left,
            );
            return y + 24.0;
        }

        let cols = Self::table_columns(cw, &self.table_visible(with_vm), &self.store.ui.table_widths);
        *self.table_col_w.borrow_mut() = cols.iter().map(|c| (c.0, c.3)).collect();
        let head_h = 36.0;
        let table = R::new(x, y, cw, head_h + conns.len() as f32 * TABLE_ROW_H + 6.0);
        p.round(table, 10.0, c.card);
        p.round_stroke(table, 10.0, c.border, 1.0);
        for &(id, title, cx, w) in &cols {
            let hr = R::new(x + cx, y, w, head_h);
            // Maniglia per allargare la colonna (registrata prima del titolo: vince lei).
            let grip = R::new(hr.right() - 4.0, y + 4.0, 8.0, head_h - 8.0);
            let grip_on = self.is_hover(&Act::ColResize(id)) || self.col_drag.is_some_and(|d| d.0 == id);
            if grip_on || id != cols.last().map(|c| c.0).unwrap_or(0) {
                p.vline(hr.right(), y + 10.0, y + head_h - 10.0, if grip_on { c.accent } else { c.border });
            }
            self.hit(grip, Act::ColResize(id));
            if self.is_hover(&Act::SortCol(id)) {
                p.round(R::new(hr.x + 2.0, hr.y + 5.0, hr.w - 4.0, hr.h - 10.0), 5.0, c.hover);
            }
            let tw = crate::gfx::measure(title, Font::SmallBold);
            p.text(title, R::new(hr.x + 12.0, hr.y, hr.w - 30.0, hr.h), Font::SmallBold, c.text_faint, Align::Left);
            if self.table_sort.0 == id {
                let g = if self.table_sort.1 { glyph::SORT_UP } else { glyph::SORT_DOWN };
                p.icon(g, R::new(hr.x + 14.0 + tw, hr.y, 16.0, hr.h), Font::IconSmall, c.accent);
            }
            self.hit(hr, Act::SortCol(id));
        }
        p.hline(x + 1.0, x + cw - 1.0, y + head_h, c.border);
        let today = now_secs() / 86_400;
        for (i, cn) in conns.iter().enumerate() {
            let ry = y + head_h + 3.0 + i as f32 * TABLE_ROW_H;
            if ry + TABLE_ROW_H < area.y || ry > area.bottom() {
                continue;
            }
            let rr = R::new(x + 4.0, ry, cw - 8.0, TABLE_ROW_H);
            let act = Act::TableRow(cn.id);
            if self.table_sel == Some(cn.id) || (self.is_multi() && self.multi.contains(&cn.id)) {
                p.round(rr, 6.0, c.selected);
            } else if self.is_hover(&act) {
                p.round(rr, 6.0, c.hover);
            } else if i % 2 == 1 {
                p.round_a(rr, 6.0, c.hover, 0.45);
            }
            let off = cn.vm.as_ref().map(|v| !v.powered_on()).unwrap_or(false);
            let fg = if off { c.text_faint } else { c.text };
            let ccol = self.conn_color(cn);
            for &(id, _, cx, w) in &cols {
                let cr = R::new(x + cx + 12.0, ry, w - 18.0, TABLE_ROW_H);
                match id {
                    0 => {
                        let ic = if off { c.text_faint } else { ccol.unwrap_or(proto_color(cn.protocol)) };
                        p.icon(self.conn_glyph(cn), R::new(cr.x - 2.0, ry, 20.0, TABLE_ROW_H), Font::IconSmall, ic);
                        let nm = cn.display_name();
                        p.text(&nm, R::new(cr.x + 24.0, ry, cr.w - 24.0, TABLE_ROW_H), Font::Body, if off { fg } else { ccol.unwrap_or(fg) }, Align::Left);
                        let nw = crate::gfx::measure(&nm, Font::Body);
                        if !cn.description.trim().is_empty() && 24.0 + nw + 24.0 < cr.w {
                            let d = format!(" - {}", cn.description.trim());
                            p.text(&d, R::new(cr.x + 24.0 + nw, ry, cr.w - 24.0 - nw, TABLE_ROW_H), Font::Body, c.text_dim, Align::Left);
                        }
                    }
                    1 => p.text(if cn.protocol.is_remote() { &cn.host } else { cn.shell.label() }, cr, Font::Body, c.text_dim, Align::Left),
                    2 => p.text(cn.protocol.label(), cr, Font::Body, c.text_dim, Align::Left),
                    3 => {
                        let (label, dot) = match self.conn_status(cn.id) {
                            Some(st) => (status_label(st).to_string(), status_color(st)),
                            None if off => (t!("VM spenta", "VM powered off").to_string(), c.text_faint),
                            None => ("-".to_string(), c.border),
                        };
                        p.circle(cr.x + 4.0, ry + TABLE_ROW_H / 2.0, 4.0, dot);
                        p.text(&label, R::new(cr.x + 16.0, ry, cr.w - 16.0, TABLE_ROW_H), Font::Body, c.text_dim, Align::Left);
                    }
                    4 => p.text(&or_dash(self.user_of(cn)), cr, Font::Body, c.text_dim, Align::Left),
                    5 => p.text(&or_dash(self.credential_of(cn)), cr, Font::Body, c.text_dim, Align::Left),
                    6 => p.text(&or_dash(rel(cn)), cr, Font::Body, c.text_dim, Align::Left),
                    7 => p.text(&days_ago(cn.last_used, today), cr, Font::Body, c.text_dim, Align::Left),
                    8 => p.text(&or_dash(os_of(cn)), cr, Font::Body, c.text_dim, Align::Left),
                    9 => match Self::eos_of(cn, eday) {
                        Some(e) => {
                            let dot = match e.status {
                                crate::eos::Status::Expired => c.err,
                                crate::eos::Status::Expiring => c.warn,
                                crate::eos::Status::Supported => c.ok,
                                crate::eos::Status::Unknown => c.border,
                            };
                            p.circle(cr.x + 4.0, ry + TABLE_ROW_H / 2.0, 4.0, dot);
                            let d = e.detail(eday);
                            let label = if e.status == crate::eos::Status::Unknown || d.is_empty() { e.status.label().to_string() } else { d };
                            p.text(&label, R::new(cr.x + 16.0, ry, cr.w - 16.0, TABLE_ROW_H), Font::Body, c.text_dim, Align::Left);
                        }
                        None => p.text("-", cr, Font::Body, c.text_dim, Align::Left),
                    },
                    _ => {}
                }
            }
            self.hit(rr, act);
        }
        let _ = Act::Folder(String::new());
        p.text(
            t!(
                "Doppio clic per connettere  ·  Ctrl+clic e Maiusc+clic per selezionarne più di una  ·  clic sui titoli per ordinare, tasto destro per le colonne, trascina il bordo per allargarle (doppio clic: adatta)",
                "Double-click to connect  ·  Ctrl+click and Shift+click to select several  ·  click a header to sort, right-click for columns, drag its edge to resize (double-click: fit)"
            ),
            R::new(x, table.bottom() + 8.0, cw, 20.0), Font::Small, c.text_faint, Align::Left);
        table.bottom() + 28.0
    }

    fn draw_welcome(&self, p: &Painter, x: f32, mut y: f32, cw: f32) -> f32 {
        let c = pal();
        p.logo(R::new(x, y, 60.0, 60.0));
        p.text(t!("Benvenuto in Omnix", "Welcome to Omnix"), R::new(x + 78.0, y + 2.0, cw - 78.0, 34.0), Font::Title, c.text, Align::Left);
        p.text(t!("Connessioni RDP e SSH in un'unica finestra.", "RDP and SSH connections in a single window."), R::new(x + 78.0, y + 36.0, cw - 78.0, 20.0), Font::Body, c.text_dim, Align::Left);
        y += 92.0;

        let n_folders = self.groups().len();
        let stats = [
            (glyph::GLOBE, self.store.connections.len().to_string(), t!("connessioni", "connections")),
            (glyph::FOLDER, n_folders.to_string(), t!("cartelle", "folders")),
            (glyph::PLAY, self.sessions.len().to_string(), t!("sessioni aperte", "open sessions")),
        ];
        let sw = ((cw - 24.0) / 3.0).min(220.0);
        for (i, (g, n, label)) in stats.iter().enumerate() {
            let r = R::new(x + i as f32 * (sw + 12.0), y, sw, 84.0);
            p.round(r, 10.0, c.card);
            p.round_stroke(r, 10.0, c.border, 1.0);
            p.icon(*g, R::new(r.x + 16.0, r.y + 14.0, 20.0, 20.0), Font::Icon, c.accent);
            p.text(n, R::new(r.x + 16.0, r.y + 36.0, sw - 32.0, 32.0), Font::Title, c.text, Align::Left);
            p.text(label, R::new(r.x + 46.0, r.y + 14.0, sw - 60.0, 20.0), Font::Small, c.text_dim, Align::Left);
        }
        y += 108.0;
        self.button(p, R::new(x, y, 200.0, 36.0), glyph::MONITOR, t!("Nuova connessione RDP", "New RDP connection"), true, Act::Cmd(M_NEW_RDP));
        self.button(p, R::new(x + 210.0, y, 200.0, 36.0), glyph::TERMINAL, t!("Nuova connessione SSH", "New SSH connection"), false, Act::Cmd(M_NEW_SSH));
        self.button(p, R::new(x + 420.0, y, 170.0, 36.0), glyph::GLOBE, t!("Aggiungi vCenter", "Add vCenter"), false, Act::Cmd(M_ADD_VC));
        self.button(p, R::new(x + 600.0, y, 150.0, 36.0), glyph::IMPORT, t!("Importa CSV", "Import CSV"), false, Act::Cmd(M_IMPORT));
        y += 64.0;

        let tips = [
            (t!("Doppio clic / Invio", "Double-click / Enter"), t!("apre la connessione in una nuova scheda", "opens the connection in a new tab")),
            (t!("utente@host  oppure  host", "user@host  or  host"), t!("nel campo di ricerca + Invio: connessione rapida SSH / RDP", "in the search box + Enter: quick SSH / RDP connection")),
            ("Ctrl+Tab · Ctrl+F4", t!("cambia scheda · chiude la scheda", "switch tab · close tab")),
            ("Ctrl+Shift+T", t!("riapre l'ultima scheda chiusa", "reopens the last closed tab")),
            ("Ctrl+Shift+F · Ctrl+Shift+D", t!("cerca · torna alla Dashboard", "search · back to the Dashboard")),
            ("Ctrl+Shift+O", t!("Overview delle sessioni aperte", "overview of the open sessions")),
            (t!("Alt+Spazio", "Alt+Space"), t!("ricerca rapida da qualunque applicazione", "quick search from any application")),
            (t!("Ctrl+Shift+Invio", "Ctrl+Shift+Enter"), t!("schermo intero (RDP)", "full screen (RDP)")),
            (
                t!("Terminale", "Terminal"),
                t!("selezione = copia, clic destro = incolla, Shift+PgSu/PgGiù = scrollback", "select = copy, right-click = paste, Shift+PgUp/PgDn = scrollback"),
            ),
        ];
        let card = R::new(x, y, cw, 44.0 + tips.len() as f32 * 32.0);
        p.round(card, 10.0, c.card);
        p.round_stroke(card, 10.0, c.border, 1.0);
        p.text(t!("SCORCIATOIE", "SHORTCUTS"), R::new(x + 20.0, y + 12.0, 200.0, 20.0), Font::SmallBold, c.text_faint, Align::Left);
        let mut ty = y + 40.0;
        for (k, d) in tips {
            p.text(k, R::new(x + 20.0, ty, 240.0, 32.0), Font::BodyBold, c.text, Align::Left);
            p.text(d, R::new(x + 270.0, ty, cw - 290.0, 32.0), Font::Body, c.text_dim, Align::Left);
            ty += 32.0;
        }
        card.bottom()
    }

    // ---------------------------------------------------------------- input

    fn hit_test(&self, x: f32, y: f32) -> Option<Act> {
        let hits = self.hits.borrow();
        if self.peek_animating() {
            return None;
        }
        if self.autohide_on() && self.nav_peek && x <= self.sb() + 2.0 {
            let from = self.side_hits.get().min(hits.len());
            return hits[from..].iter().find(|(r, _)| r.contains(x, y)).map(|(_, a)| a.clone());
        }
        hits.iter().find(|(r, _)| r.contains(x, y)).map(|(_, a)| a.clone())
    }

    fn on_mouse_move(&mut self, x: f32, y: f32) {
        if self.tab_drag.is_some() {
            self.tab_drag_move(x, y);
            return;
        }
        if self.nav_drag.is_some() {
            self.nav_drag_move(x, y);
            return;
        }
        if self.dragging {
            self.sidebar = x.clamp(200.0, 700.0);
            self.layout();
            return;
        }
        if let Some((id, x0, w0)) = self.col_drag {
            let w = (w0 + x - x0).clamp(60.0, 900.0).round();
            self.store.ui.table_widths.insert(Self::col_key(id).to_string(), w);
            self.invalidate();
            return;
        }
        if !self.tracking {
            let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
            unsafe {
                let _ = TrackMouseEvent(&mut tme);
            }
            self.tracking = true;
        }
        let h = self.hit_test(x, y);
        if h != self.hover {
            self.hover = h;
            self.invalidate();
        }
        self.update_tip();
    }

    /// Sessione della scheda sotto il mouse.
    fn hovered_session(&self) -> Option<u64> {
        match self.hover {
            Some(Act::Tab(i)) | Some(Act::CloseTab(i)) if i > 0 => self.sessions.get(i - 1).map(|s| s.id()),
            _ => None,
        }
    }

    /// Il mouse è passato su un'altra scheda (o fuori): il tooltip si chiude e, sopra una
    /// scheda di sessione, ricompare dopo una breve sosta.
    fn update_tip(&mut self) {
        let id = if self.tab_drag.is_some() { None } else { self.hovered_session() };
        if id == self.tip_for {
            return;
        }
        self.tip_for = id;
        crate::tabtip::close();
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_TIP);
            if id.is_some() {
                SetTimer(Some(self.hwnd), TIMER_TIP, TIP_DELAY_MS, None);
            }
        }
    }

    fn hide_tip(&mut self) {
        self.tip_for = None;
        crate::tabtip::close();
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_TIP);
        }
    }

    fn show_tip(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_TIP);
        }
        let Some(id) = self.tip_for.filter(|&id| self.tab_drag.is_none() && self.hovered_session() == Some(id)) else { return };
        let Some(idx) = self.sessions.iter().position(|s| s.id() == id) else { return };
        let Some((_, r)) = self.tab_layout().into_iter().find(|(i, _)| *i == idx + 1) else { return };
        let s = &self.sessions[idx];
        let live = s.conn();
        let cn = self.store.get(live.id).unwrap_or(live);
        let user = if cn.username.is_empty() { String::new() } else { format!("{}@", cn.username) };
        let sub = format!("{}  ·  {user}{}", cn.protocol.label(), cn.address());
        let mut rows: Vec<(char, String, String)> = Vec::new();
        if !cn.description.trim().is_empty() {
            rows.push((glyph::NOTE, t!("Descrizione", "Description").into(), cn.description.trim().replace('\n', " ")));
        }
        let folder = norm_group(&cn.group);
        if !folder.is_empty() {
            rows.push((glyph::FOLDER, t!("Cartella", "Folder").into(), folder.replace('/', " › ")));
        }
        if let Some(vm) = &cn.vm {
            if !vm.guest_os.is_empty() {
                rows.push((glyph::TERMINAL, t!("Sistema", "System").into(), vm.guest_os.clone()));
            }
            let today = (now_secs() / 86_400) as i64;
            rows.push((glyph::CALENDAR, t!("Fine supporto", "End of support").into(), crate::eos::lookup(&vm.guest_os, today).text(today)));
            rows.extend(vm_attr_rows(&self.store.vcenters, cn, vm));
        }
        let tip = crate::tabtip::Tip {
            title: s.title(),
            glyph: self.store.get(live.id).map(|c| self.conn_glyph(c)).unwrap_or(proto_glyph(live.protocol)),
            color: self.tab_color(s).unwrap_or(proto_color(live.protocol)),
            sub,
            rows,
        };
        let mut a = RECT { left: self.px(r.x), top: self.px(r.y), right: self.px(r.right()), bottom: self.px(r.bottom()) };
        unsafe {
            let mut tl = POINT { x: a.left, y: a.top };
            let mut br = POINT { x: a.right, y: a.bottom };
            let _ = ClientToScreen(self.hwnd, &mut tl);
            let _ = ClientToScreen(self.hwnd, &mut br);
            a = RECT { left: tl.x, top: tl.y, right: br.x, bottom: br.y };
        }
        crate::tabtip::show(self.hwnd, a, tip);
    }


    fn nav_drag_move(&mut self, x: f32, y: f32) {
        let list = self.list_rect();
        let Some(d) = self.nav_drag.as_mut() else { return };
        d.pos = (x, y);
        if !d.active {
            if (x - d.start.0).abs() + (y - d.start.1).abs() < 6.0 {
                return;
            }
            d.active = true;
        }
        // Scorrimento automatico vicino ai bordi dell'elenco.
        if y < list.y + 16.0 {
            self.nav_scroll -= ROW_H / 3.0;
        } else if y > list.bottom() - 16.0 {
            self.nav_scroll += ROW_H / 3.0;
        }
        self.clamp_scroll();
        let outside = x < 0.0 || x > self.sb() || y < list.y || y > list.bottom();
        let fy = (y - list.y - 4.0 + self.nav_scroll) / ROW_H;
        let row_i = (!outside && fy >= 0.0 && (fy as usize) < self.rows.len()).then_some(fy as usize);
        let frac = fy - fy.floor();
        let half = |i: usize| if frac < 0.5 { Place::Before(i) } else { Place::After(i) };
        let Some(key) = self.nav_drag.as_ref().map(|d| d.key.clone()) else { return };
        let (mut target, mut target_conn, mut place) = (None, None, None);
        let mut target_sec: Option<String> = None;
        if let Some(i) = row_i {
            let rk = self.rows[i].key.clone();
            match &key {
                // Credenziale o gateway: su una connessione o una cartella si assegna, tra le
                // voci della sua sezione si riordina.
                Key::Cred(_) | Key::Gw(_) => match &rk {
                    Key::Conn(id) | Key::Fav(id) => target_conn = Some(*id),
                    Key::Folder(p) => target = Some(p.clone()),
                    // Credenziale su una sua cartella (o sull'intestazione = fuori dalle cartelle).
                    Key::CredFolder(p) if matches!(key, Key::Cred(_)) => target_sec = Some(p.clone()),
                    Key::Creds if matches!(key, Key::Cred(_)) => target_sec = Some(String::new()),
                    Key::Cred(_) if matches!(key, Key::Cred(_)) => place = Some(half(i)),
                    Key::Gw(_) if matches!(key, Key::Gw(_)) => place = Some(half(i)),
                    _ => {}
                },
                Key::Fav(_) | Key::FavWork(_) => {
                    if matches!(rk, Key::Fav(_) | Key::FavWork(_)) {
                        place = Some(half(i));
                    }
                }
                Key::Work(_) => match &rk {
                    Key::Work(w) if *w != LAST_WS => place = Some(half(i)),
                    // Su una cartella della sezione (o sull'intestazione = fuori dalle cartelle).
                    Key::WorkFolder(p) => target_sec = Some(p.clone()),
                    Key::Works => target_sec = Some(String::new()),
                    _ => {}
                },
                // Cartella di Credenziali o Spazi di lavoro: dentro un'altra cartella della sezione
                // (anche passando da una voce che contiene) o sull'intestazione (primo livello).
                Key::CredFolder(path) | Key::WorkFolder(path) if Sec::of(&rk) == Sec::of(&key) => {
                    target_sec = match &rk {
                        Key::CredFolder(p) | Key::WorkFolder(p) => Some(p.clone()),
                        Key::Creds | Key::Works => Some(String::new()),
                        _ => self.item_folder(&rk),
                    }
                    .filter(|t| moved_folder(path, t).is_some());
                }
                Key::Conn(_) | Key::Folder(_) => {
                    place = match &rk {
                        Key::Conn(_) => Some(half(i)),
                        // Sopra o sotto il bordo: prima/dopo la cartella; al centro: dentro.
                        Key::Folder(_) if frac < 0.25 => Some(Place::Before(i)),
                        Key::Folder(_) if frac > 0.75 && !self.rows[i].expanded => Some(Place::After(i)),
                        Key::Folder(_) | Key::Conns => Some(Place::Into(i)),
                        _ => None,
                    };
                    place = place.filter(|pl| self.place_valid(&key, *pl));
                }
                _ => {}
            }
            if place.is_some_and(|pl| matches!(pl, Place::Before(j) | Place::After(j) if self.rows[j].key == key)) {
                place = None;
            }
        }
        if let Some(d) = self.nav_drag.as_mut() {
            d.target = target;
            d.target_conn = target_conn;
            d.target_sec = target_sec;
            d.place = place;
        }
        unsafe {
            let ok = self.nav_drag.as_ref().map(|d| d.target.is_some() || d.target_conn.is_some() || d.target_sec.is_some() || d.place.is_some()).unwrap_or(false);
            SetCursor(Some(LoadCursorW(None, if ok { IDC_ARROW } else { IDC_NO }).unwrap()));
        }
        self.invalidate();
    }

    /// Fine del trascinamento (rilascio del tasto o cattura persa).
    fn nav_drag_end(&mut self, drop: bool) {
        let Some(d) = self.nav_drag.take() else { return };
        unsafe {
            if GetCapture() == self.hwnd {
                let _ = ReleaseCapture();
            }
        }
        if !d.active && d.clear_multi {
            // Clic semplice su una voce della selezione: resta solo quella.
            self.multi.clear();
            self.multi_cred.clear();
        }
        if drop && d.active {
            if let (Key::Cred(id), Some(f)) = (&d.key, &d.target_sec) {
                if self.multi_cred.len() > 1 && self.multi_cred.contains(id) {
                    self.cred_move_many(f.clone());
                    self.invalidate();
                    return;
                }
            }
            if let (Key::Cred(_) | Key::Work(_), Some(f)) = (&d.key, &d.target_sec) {
                self.sec_move(&d.key, f);
                self.invalidate();
                return;
            }
            if let (Key::CredFolder(p) | Key::WorkFolder(p), Some(f), Some(sec)) = (&d.key, &d.target_sec, Sec::of(&d.key)) {
                self.sec_move_folder(sec, p, f);
                self.invalidate();
                return;
            }
            match (&d.key, d.place) {
                (Key::Cred(_) | Key::Gw(_) | Key::Fav(_) | Key::FavWork(_) | Key::Work(_), Some(pl)) => self.reorder_section(&d.key, pl),
                (Key::Conn(_) | Key::Folder(_), Some(pl)) => self.drop_in_tree(&d.key, pl),
                (Key::Cred(_) | Key::Gw(_), None) => {
                    let ids = match (d.target_conn, &d.target) {
                        (Some(t), _) => self.drag_ids(t),
                        (None, Some(f)) => self.conns_in_folder(f),
                        _ => Vec::new(),
                    };
                    match d.key {
                        Key::Cred(cid) => self.assign_credential(cid, ids),
                        Key::Gw(gid) => self.assign_gateway(gid, ids),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        self.invalidate();
    }

    // ---------------------------------------------------------------- ordine manuale

    /// Cartella in cui finisce un rilascio nell'albero Connessioni.
    fn place_parent(&self, pl: Place) -> Option<String> {
        match pl {
            Place::Before(i) | Place::After(i) => match &self.rows.get(i)?.key {
                Key::Conn(id) => self.store.get(*id).map(|c| norm_group(&c.group)),
                Key::Folder(p) => Some(parent_folder(p).to_string()),
                _ => None,
            },
            Place::Into(i) => match &self.rows.get(i)?.key {
                Key::Folder(p) => Some(p.clone()),
                Key::Conns => Some(String::new()),
                _ => None,
            },
        }
    }

    /// Voce accanto a cui inserire ("f:nome" o "c:id") e se dopo.
    fn place_anchor(&self, pl: Place) -> Option<(String, bool)> {
        let (i, after) = match pl {
            Place::Before(i) => (i, false),
            Place::After(i) => (i, true),
            Place::Into(_) => return None,
        };
        match &self.rows.get(i)?.key {
            Key::Conn(id) => Some((format!("c:{id}"), after)),
            Key::Folder(p) => Some((format!("f:{}", p.rsplit('/').next().unwrap_or(p)), after)),
            _ => None,
        }
    }

    fn place_valid(&self, key: &Key, pl: Place) -> bool {
        let Some(parent) = self.place_parent(pl) else { return false };
        match key {
            // Una cartella non può finire dentro se stessa.
            Key::Folder(p) => parent != *p && !parent.starts_with(&format!("{p}/")),
            Key::Conn(_) => true,
            _ => false,
        }
    }

    /// Voci figlie di una cartella nell'ordine mostrato (tutte, anche fuori dalla ricerca).
    fn child_keys(&self, parent: &str) -> Vec<String> {
        let mut folders = BTreeSet::new();
        let mut conns: Vec<&Connection> = Vec::new();
        let groups = self.store.connections.iter().map(|c| (Some(c), norm_group(&c.group))).chain(self.store.folder_list.iter().map(|f| (None, norm_group(f))));
        for (c, g) in groups {
            if g == parent {
                if let Some(c) = c {
                    conns.push(c);
                }
            } else if parent.is_empty() || g.starts_with(&format!("{parent}/")) {
                let rest = if parent.is_empty() { g.as_str() } else { &g[parent.len() + 1..] };
                if let Some(first) = rest.split('/').find(|p| !p.is_empty()) {
                    folders.insert(first.to_string());
                }
            }
        }
        conns.sort_by_key(|c| c.display_name().to_lowercase());
        let mut keys: Vec<String> = folders.into_iter().map(|f| format!("f:{f}")).collect();
        keys.extend(conns.iter().map(|c| format!("c:{}", c.id)));
        if let Some(o) = self.store.order.get(parent) {
            keys.sort_by_key(|k| o.iter().position(|x| x == k).unwrap_or(usize::MAX));
        }
        keys
    }

    /// Mette `moving` nella cartella `parent` accanto ad `anchor` (in fondo se None).
    fn place_in_order(&mut self, parent: &str, moving: &[String], anchor: Option<(String, bool)>) {
        if moving.is_empty() || anchor.as_ref().is_some_and(|(a, _)| moving.contains(a)) {
            return;
        }
        let mut keys = self.child_keys(parent);
        keys.retain(|k| !moving.contains(k));
        let idx = match &anchor {
            Some((a, after)) => keys.iter().position(|k| k == a).map(|p| if *after { p + 1 } else { p }).unwrap_or(keys.len()),
            None => keys.len(),
        };
        for (j, k) in moving.iter().enumerate() {
            keys.insert(idx + j, k.clone());
        }
        self.store.order.insert(parent.to_string(), keys);
    }

    /// Rilascio di connessioni o di una cartella nell'albero: posizione ed eventuale
    /// spostamento in un'altra cartella.
    fn drop_in_tree(&mut self, key: &Key, pl: Place) {
        let Some(parent) = self.place_parent(pl) else { return };
        let anchor = self.place_anchor(pl);
        match key {
            Key::Conn(id) => {
                let ids = self.drag_ids(*id);
                let mut synced = 0;
                for c in self.store.connections.iter_mut().filter(|c| ids.contains(&c.id)) {
                    if norm_group(&c.group) != parent {
                        if c.is_synced() {
                            synced += 1;
                        } else {
                            c.group = parent.clone();
                        }
                    }
                }
                let moving: Vec<String> = ids
                    .iter()
                    .filter(|cid| self.store.get(**cid).is_some_and(|c| norm_group(&c.group) == parent))
                    .map(|cid| format!("c:{cid}"))
                    .collect();
                self.place_in_order(&parent, &moving, anchor);
                if synced > 0 {
                    self.set_status(
                        &tf!(
                            "{synced} VM sincronizzate restano nella loro cartella (la decide la sincronizzazione): dentro la cartella puoi solo cambiarne l'ordine.",
                            "{synced} synced VMs stay in their folder (set by the sync): inside the folder you can only change their order."
                        ),
                        pal().warn,
                    );
                }
            }
            Key::Folder(p) => {
                let name = p.rsplit('/').next().unwrap_or(p).to_string();
                if parent_folder(p) != parent {
                    self.move_to_folder(key, &parent);
                    let new_path = if parent.is_empty() { name.clone() } else { format!("{parent}/{name}") };
                    let moved = self.folder_exists(&new_path);
                    if !moved {
                        return;
                    }
                }
                self.place_in_order(&parent, &[format!("f:{name}")], anchor);
            }
            _ => return,
        }
        // La destinazione va mostrata aperta.
        let mut acc = String::new();
        for part in parent.split('/').filter(|p| !p.is_empty()) {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(part);
            self.collapsed.remove(&acc);
        }
        self.save();
        self.rebuild_rows();
    }

    /// Riordino dentro Preferiti, Spazi di lavoro, Credenziali e Gateway SSH.
    fn reorder_section(&mut self, key: &Key, pl: Place) {
        let (i, after) = match pl {
            Place::Before(i) => (i, false),
            Place::After(i) => (i, true),
            Place::Into(_) => return,
        };
        let Some(anchor) = self.rows.get(i).map(|r| r.key.clone()) else { return };
        fn move_in<T>(v: &mut Vec<T>, id_of: impl Fn(&T) -> u64, moving: u64, anchor: u64, after: bool) {
            if moving == anchor {
                return;
            }
            let Some(from) = v.iter().position(|x| id_of(x) == moving) else { return };
            let item = v.remove(from);
            match v.iter().position(|x| id_of(x) == anchor) {
                Some(a) => v.insert(if after { a + 1 } else { a }, item),
                None => v.insert(from, item),
            }
        }
        match (key, &anchor) {
            (Key::Cred(m), Key::Cred(a)) => {
                // Accanto a un profilo di un'altra cartella: passa in quella cartella.
                let f = self.store.credential(*a).map(|c| c.folder.clone()).unwrap_or_default();
                if let Some(c) = self.store.credentials.iter_mut().find(|c| c.id == *m) {
                    c.folder = f;
                }
                move_in(&mut self.store.credentials, |c| c.id, *m, *a, after)
            }
            (Key::Gw(m), Key::Gw(a)) => move_in(&mut self.store.gateways, |g| g.id, *m, *a, after),
            (Key::Work(m), Key::Work(a)) => {
                let f = self.item_folder(&anchor).unwrap_or_default();
                if let Some(w) = self.store.workspaces.iter_mut().find(|w| w.id == *m) {
                    w.folder = f;
                }
                move_in(&mut self.store.workspaces, |w| w.id, *m, *a, after)
            }
            (Key::Fav(_) | Key::FavWork(_), Key::Fav(_) | Key::FavWork(_)) => {
                let k = |key: &Key| match key {
                    Key::Fav(id) => format!("c:{id}"),
                    Key::FavWork(id) => format!("w:{id}"),
                    _ => String::new(),
                };
                let (mk, ak) = (k(key), k(&anchor));
                if mk == ak {
                    return;
                }
                // Ordine attuale (come mostrato), poi lo spostamento.
                let mut keys: Vec<(String, String)> = self
                    .store
                    .connections
                    .iter()
                    .filter(|c| c.favorite)
                    .map(|c| (format!("c:{}", c.id), c.display_name().to_lowercase()))
                    .chain(self.store.workspaces.iter().filter(|w| w.favorite).map(|w| (format!("w:{}", w.id), w.name.to_lowercase())))
                    .collect();
                keys.sort_by(|a, b| a.1.cmp(&b.1));
                let fo = self.store.fav_order.clone();
                keys.sort_by_key(|(k, _)| fo.iter().position(|x| x == k).unwrap_or(usize::MAX));
                let mut keys: Vec<String> = keys.into_iter().map(|(k, _)| k).filter(|k| *k != mk).collect();
                let idx = keys.iter().position(|x| *x == ak).map(|p| if after { p + 1 } else { p }).unwrap_or(keys.len());
                keys.insert(idx, mk);
                self.store.fav_order = keys;
            }
            _ => return,
        }
        self.save();
        self.rebuild_rows();
    }

    /// Sposta una connessione o una cartella (con tutto il contenuto) in `target`.
    fn move_to_folder(&mut self, key: &Key, target: &str) {
        let shown = if target.is_empty() { t!("radice", "root").to_string() } else { target.replace('/', " › ") };
        let vc_msg = t!(
            "Le VM sincronizzate restano nelle cartelle decise dalla sincronizzazione (Sorgenti vCenter e Proxmox › Raggruppa per).",
            "Synced VMs stay in the folders set by the sync (vCenter and Proxmox sources › Group by)."
        );
        match key {
            Key::Conn(id) => {
                let Some(c) = self.store.connections.iter_mut().find(|c| c.id == *id) else { return };
                if c.is_synced() {
                    self.set_status(vc_msg, pal().warn);
                    return;
                }
                c.group = target.to_string();
                let name = c.display_name();
                self.set_status(&tf!("«{name}» spostata in {shown}.", "\"{name}\" moved to {shown}."), pal().ok);
            }
            Key::Folder(path) => {
                let inside = |g: &str| g == path || g.starts_with(&format!("{path}/"));
                let name = crate::tree::folder_name(path).to_string();
                let new_path = match self.store.move_folder(path, target) {
                    Ok(p) => p,
                    Err(e) => return self.set_status(&e, pal().warn),
                };
                // Mantiene lo stato chiuso/aperto delle sottocartelle.
                let moved: Vec<String> = self.collapsed.iter().filter(|g| inside(g)).cloned().collect();
                for g in moved {
                    self.collapsed.remove(&g);
                    self.collapsed.insert(format!("{new_path}{}", &g[path.len()..]));
                }
                self.sel = Some(Key::Folder(new_path));
                self.set_status(&tf!("Cartella «{name}» spostata in {shown}.", "Folder \"{name}\" moved to {shown}."), pal().ok);
            }
            Key::Favs | Key::Fav(_) | Key::Works | Key::Work(_) | Key::FavWork(_) | Key::Conns | Key::Creds | Key::Cred(_) | Key::CredFolder(_) | Key::WorkFolder(_) | Key::Gws | Key::Gw(_) => return,
        }
        // La destinazione va mostrata aperta.
        let mut acc = String::new();
        for part in target.split('/').filter(|p| !p.is_empty()) {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(part);
            self.collapsed.remove(&acc);
        }
        self.save();
        self.rebuild_rows();
    }

    /// Fantasma dell'elemento trascinato e cartella di destinazione evidenziata.
    fn draw_nav_drag(&self, p: &Painter) {
        let Some(d) = self.nav_drag.as_ref().filter(|d| d.active) else { return };
        let c = pal();
        let list = self.list_rect();
        if let Some(pl) = d.place {
            let (i, edge) = match pl {
                Place::Before(i) => (i, Some(0.0)),
                Place::After(i) => (i, Some(ROW_H - 2.0)),
                Place::Into(i) => (i, None),
            };
            let y = list.y + 4.0 + i as f32 * ROW_H - self.nav_scroll;
            match edge {
                Some(off) => {
                    // Linea d'inserimento al livello della riga.
                    let x0 = 8.0 + 6.0 + self.rows.get(i).map(|r| r.depth).unwrap_or(0) as f32 * 16.0 + 14.0;
                    let ly = y + off - 1.0;
                    p.clip(list, || {
                        p.round(R::new(x0, ly - 1.0, self.sb() - 12.0 - x0, 2.5), 1.0, c.accent);
                        p.circle(x0, ly + 0.25, 3.5, c.accent);
                    });
                }
                None => {
                    if y + ROW_H > list.y && y < list.bottom() {
                        p.clip(list, || p.round_stroke(R::new(8.0, y, self.sb() - 16.0, ROW_H - 2.0), 6.0, c.accent, 2.0));
                    }
                }
            }
        }
        if let Some(tc) = d.target_conn {
            // Credenziale sopra una connessione: evidenziata (con tutta la selezione, se ne fa parte).
            let ids = self.drag_ids(tc);
            for (i, r) in self.rows.iter().enumerate() {
                if matches!(r.key, Key::Conn(id) | Key::Fav(id) if ids.contains(&id)) {
                    let y = list.y + 4.0 + i as f32 * ROW_H - self.nav_scroll;
                    if y + ROW_H > list.y && y < list.bottom() {
                        p.clip(list, || p.round_stroke(R::new(8.0, y, self.sb() - 16.0, ROW_H - 2.0), 6.0, c.accent, 2.0));
                    }
                }
            }
        }
        if let Some(t) = &d.target {
            if t.is_empty() {
                p.round_stroke(R::new(4.0, list.y + 2.0, self.sb() - 8.0, list.h - 4.0), 8.0, c.accent, 1.5);
            } else if let Some(i) = self.rows.iter().position(|r| r.key == Key::Folder(t.clone())) {
                let y = list.y + 4.0 + i as f32 * ROW_H - self.nav_scroll;
                if y + ROW_H > list.y && y < list.bottom() {
                    p.clip(list, || p.round_stroke(R::new(8.0, y, self.sb() - 16.0, ROW_H - 2.0), 6.0, c.accent, 2.0));
                }
            }
        }
        if let Some(t) = &d.target_sec {
            // Sopra una cartella della sezione (o sull'intestazione della sezione).
            let sec = Sec::of(&d.key).unwrap_or(Sec::Cred);
            let k = if t.is_empty() { sec.header() } else { sec.folder(t.clone()) };
            if let Some(i) = self.rows.iter().position(|r| r.key == k) {
                let y = list.y + 4.0 + i as f32 * ROW_H - self.nav_scroll;
                if y + ROW_H > list.y && y < list.bottom() {
                    p.clip(list, || p.round_stroke(R::new(8.0, y, self.sb() - 16.0, ROW_H - 2.0), 6.0, c.accent, 2.0));
                }
            }
        }
        let g = match d.key {
            Key::Folder(_) | Key::CredFolder(_) | Key::WorkFolder(_) => glyph::FOLDER,
            Key::Conn(id) => self.store.get(id).map(|c| proto_glyph(c.protocol)).unwrap_or(glyph::FOLDER),
            Key::Favs | Key::Fav(_) => GLYPH_STAR,
            Key::Works | Key::Work(_) | Key::FavWork(_) => glyph::GRID,
            Key::Conns => glyph::GLOBE,
            Key::Creds | Key::Cred(_) => glyph::KEY,
            Key::Gws | Key::Gw(_) => glyph::NETWORK,
        };
        let tw = crate::gfx::measure(&d.label, Font::Body).min(260.0);
        let r = R::new(d.pos.0 + 14.0, d.pos.1 + 8.0, tw + 44.0, 30.0);
        p.round_a(r, 8.0, c.card, 0.96);
        p.round_stroke(r, 8.0, if d.target.is_some() || d.target_conn.is_some() || d.target_sec.is_some() || d.place.is_some() { c.accent } else { c.border }, 1.0);
        p.icon(g, R::new(r.x + 6.0, r.y, 24.0, r.h), Font::IconSmall, c.text_dim);
        p.text(&d.label, R::new(r.x + 32.0, r.y, tw + 4.0, r.h), Font::Body, c.text, Align::Left);
    }

    fn on_click(&mut self, x: f32, y: f32, double: bool) {
        let Some(act) = self.hit_test(x, y) else { return };
        // Le aree cliccabili sono quelle dell'ultimo disegno: dopo una modifica dell'albero
        // (non ancora ridisegnato) un indice può non esistere più.
        if let Act::Row(i) | Act::Chevron(i) = act {
            if i >= self.rows.len() {
                return;
            }
        }
        match act {
            Act::ColResize(id) if double => {
                self.col_drag = None;
                self.autofit_col(id);
            }
            Act::ColResize(id) => {
                let w = self.table_col_w.borrow().iter().find(|c| c.0 == id).map(|c| c.1).unwrap_or(120.0);
                self.col_drag = Some((id, x, w));
                unsafe {
                    SetCapture(self.hwnd);
                }
            }
            Act::Splitter => {
                self.dragging = true;
                unsafe {
                    SetCapture(self.hwnd);
                }
            }
            Act::Search => unsafe {
                let _ = SetFocus(Some(self.search));
            },
            Act::ToggleNav => self.toggle_nav(),
            Act::ViewMode(ov) => {
                self.overview = ov;
                self.dash_scroll = 0.0;
                if ov {
                    self.refresh_thumbs();
                }
                self.invalidate();
            }
            Act::Zoom => {
                let tr = self.zoom_track();
                let f = ((x - tr.x) / tr.w).clamp(0.0, 1.0);
                self.ov_zoom = ZOOM_MIN + f * (ZOOM_MAX - ZOOM_MIN);
                self.invalidate();
            }
            Act::SortCol(col) => {
                self.table_sort = if self.table_sort.0 == col { (col, !self.table_sort.1) } else { (col, true) };
                self.invalidate();
            }
            Act::TableRow(id) => {
                unsafe {
                    let _ = SetFocus(Some(self.hwnd));
                }
                if double {
                    self.connect_id(id);
                } else {
                    let (ctrl, shift) = self.click_mods;
                    if ctrl {
                        if self.multi.is_empty() {
                            if let Some(t) = self.table_sel {
                                self.multi.insert(t);
                            }
                        }
                        if !self.multi.remove(&id) {
                            self.multi.insert(id);
                        }
                        if self.multi.len() < 2 {
                            self.multi.clear();
                        }
                        self.table_sel = Some(id);
                    } else if shift {
                        let ids = self.table_ids.borrow().clone();
                        let b = ids.iter().position(|&x| x == id).unwrap_or(0);
                        let a = self.table_sel.and_then(|t| ids.iter().position(|&x| x == t)).unwrap_or(b);
                        self.multi = ids[a.min(b)..=a.max(b)].iter().copied().collect();
                        if self.multi.len() < 2 {
                            self.multi.clear();
                            self.table_sel = Some(id);
                        }
                    } else {
                        self.multi.clear();
                        self.table_sel = Some(id);
                    }
                    self.invalidate();
                }
            }
            Act::Disconnect(id) => {
                for i in (0..self.sessions.len()).rev() {
                    if self.sessions[i].conn().id == id {
                        self.close_tab(i);
                    }
                }
                let frames: Vec<HWND> = self.external.iter().filter(|e| e.session.conn().id == id).map(|e| e.frame).collect();
                for f in frames {
                    self.close_external(f);
                }
            }
            Act::ClearSearch => unsafe {
                set_text(self.search, "");
                let _ = SetFocus(Some(self.search));
            },
            Act::Row(i) => {
                unsafe {
                    let _ = SetFocus(Some(self.hwnd));
                }
                let key = self.rows[i].key.clone();
                if self.sel.as_ref() != Some(&key) {
                    self.dash_scroll = 0.0;
                }
                let row_conn = match key {
                    Key::Conn(id) | Key::Fav(id) => Some(id),
                    _ => None,
                };
                let (ctrl, shift) = self.click_mods;
                if let (false, true, Key::Cred(id)) = (double, ctrl || shift, &key) {
                    // Selezione multipla di credenziali.
                    let id = *id;
                    if shift {
                        let a = self.anchor.as_ref().and_then(|k| self.rows.iter().position(|r| &r.key == k)).or(self.sel_index()).unwrap_or(i);
                        self.select_cred_range(a, i);
                    } else {
                        if self.multi_cred.is_empty() {
                            if let Some(Key::Cred(cur)) = self.sel {
                                self.multi_cred.insert(cur);
                            }
                        }
                        if !self.multi_cred.remove(&id) {
                            self.multi_cred.insert(id);
                        }
                        self.anchor = Some(key.clone());
                        if self.multi_cred.len() < 2 {
                            self.multi_cred.clear();
                        }
                    }
                    self.multi.clear();
                    self.sel = Some(key);
                    self.dash_scroll = 0.0;
                    self.invalidate();
                    return;
                }
                if let (false, true, Some(id)) = (double, ctrl || shift, row_conn) {
                    // Selezione multipla.
                    if shift {
                        let a = self.anchor.as_ref().and_then(|k| self.rows.iter().position(|r| &r.key == k)).or(self.sel_index()).unwrap_or(i);
                        self.select_range(a, i);
                    } else {
                        if self.multi.is_empty() {
                            if let Some(cur) = self.selected_conn() {
                                self.multi.insert(cur);
                            }
                        }
                        if !self.multi.remove(&id) {
                            self.multi.insert(id);
                        }
                        self.anchor = Some(key.clone());
                        if self.multi.len() < 2 {
                            self.multi.clear();
                        }
                    }
                    self.sel = Some(key);
                    self.dash_scroll = 0.0;
                    self.invalidate();
                    return;
                }
                let keep_multi = self.is_multi() && row_conn.is_some_and(|id| self.multi.contains(&id));
                // Una credenziale si può trascinare sulla selezione: la selezione resta.
                if !keep_multi && !matches!(key, Key::Cred(_) | Key::Gw(_)) {
                    self.multi.clear();
                }
                let keep_cred = self.multi_cred.len() > 1 && matches!(key, Key::Cred(id) if self.multi_cred.contains(&id));
                if !keep_cred {
                    self.multi_cred.clear();
                }
                self.anchor = Some(key.clone());
                self.sel = Some(key.clone());
                if double {
                    match key {
                        Key::Conn(id) | Key::Fav(id) => self.connect_id(id),
                        Key::Folder(p) => self.toggle_folder(&p),
                        Key::Favs => self.toggle_folder(FAV_SECTION),
                        Key::Works => self.toggle_folder(WS_SECTION),
                        Key::Work(id) | Key::FavWork(id) => self.open_workspace(id, false),
                        Key::Conns => self.toggle_folder(CONN_SECTION),
                        Key::Creds => self.toggle_folder(CRED_SECTION),
                        Key::Cred(id) => self.cred_edit(id),
                        Key::CredFolder(p) => self.toggle_folder(&Sec::Cred.folder_key(&p)),
                        Key::WorkFolder(p) => self.toggle_folder(&Sec::Ws.folder_key(&p)),
                        Key::Gws => self.toggle_folder(GW_SECTION),
                        Key::Gw(id) => self.gw_edit(id),
                    }
                } else if matches!(key, Key::Conn(_) | Key::Folder(_) | Key::Cred(_) | Key::CredFolder(_) | Key::WorkFolder(_) | Key::Gw(_) | Key::Fav(_) | Key::FavWork(_)) || matches!(key, Key::Work(w) if w != LAST_WS) {
                    // Possibile inizio di un trascinamento.
                    let label = match key {
                        Key::Conn(id) if keep_multi && self.multi.contains(&id) => tf!("{} connessioni", "{} connections", self.multi.len()),
                        Key::Cred(_) if keep_cred => tf!("{} credenziali", "{} credentials", self.multi_cred.len()),
                        _ => self.rows[i].label.clone(),
                    };
                    self.nav_drag = Some(NavDrag { key, label, start: (x, y), pos: (x, y), active: false, target: None, target_conn: None, target_sec: None, clear_multi: keep_multi || keep_cred, place: None });
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                }
                self.invalidate();
            }
            Act::Chevron(i) => match self.rows[i].key.clone() {
                Key::Folder(p) => self.toggle_folder(&p),
                Key::Favs => self.toggle_folder(FAV_SECTION),
                Key::Works => self.toggle_folder(WS_SECTION),
                Key::Conns => self.toggle_folder(CONN_SECTION),
                Key::Creds => self.toggle_folder(CRED_SECTION),
                Key::CredFolder(p) => self.toggle_folder(&Sec::Cred.folder_key(&p)),
                Key::WorkFolder(p) => self.toggle_folder(&Sec::Ws.folder_key(&p)),
                Key::Gws => self.toggle_folder(GW_SECTION),
                _ => {}
            },
            Act::Tab(i) if i > 0 && self.click_mods.0 && !double => self.toggle_tab_sel(i - 1),
            Act::Tab(i) => {
                if !self.tab_sel.is_empty() {
                    self.tab_sel.clear();
                    self.invalidate();
                }
                self.select_tab(i);
                if i > 0 && !double {
                    self.tab_drag = Some(TabDrag { idx: i - 1, start: (x, y), pos: (x, y), active: false, detach: false });
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                }
            }
            Act::CloseTab(i) => {
                if i > 0 {
                    self.close_tab(i - 1);
                }
            }
            Act::NewMenu => self.new_menu(),
            Act::SettingsMenu => self.settings_menu(),
            Act::Connect(id) => self.connect_id(id),
            Act::Edit(id) => {
                self.sel = Some(Key::Conn(id));
                self.edit_selected();
            }
            Act::External(id) => {
                self.sel = Some(Key::Conn(id));
                self.connect_external();
            }
            Act::Folder(p) => {
                self.sel = Some(Key::Folder(p));
                self.invalidate();
            }
            Act::Cmd(cmd) => self.on_command(cmd),
            Act::OpenWs(id) => {
                self.sel = Some(Key::Work(id));
                self.open_workspace(id, false);
            }
            Act::ClearFFilter => unsafe {
                set_text(self.ffilter, "");
                let _ = SetFocus(Some(self.ffilter));
            },
            Act::GoConn(id) => self.go_to(Key::Conn(id)),
            Act::ExportTable(i) => {
                let t = self.copy_tables.borrow().get(i).cloned();
                if let Some(t) = t {
                    let name: String = t.title.chars().map(|ch| if "\\/:*?\"<>|".contains(ch) { '-' } else { ch }).collect();
                    let name = if name.trim().is_empty() { "Omnix".to_string() } else { name.trim().to_string() };
                    if let Some(path) = self.save_file(&format!("{name}.csv"), t!("CSV (Excel)\0*.csv\0Tutti i file\0*.*\0\0", "CSV (Excel)\0*.csv\0All files\0*.*\0\0")) {
                        match std::fs::write(&path, t.to_csv(crate::util::list_separator())) {
                            Ok(()) => self.set_status(&tf!("Esportate {} righe in {path}", "Exported {} rows to {path}", t.rows.len()), pal().ok),
                            Err(e) => self.set_status(&tf!("Esportazione non riuscita: {e}", "Export failed: {e}"), pal().err),
                        }
                    }
                }
            }
            Act::CopyTable(i) => {
                let t = self.copy_tables.borrow().get(i).cloned();
                if let Some(t) = t {
                    clipboard_set_table(self.hwnd, &t);
                    self.clip_secret = None;
                    let what = if t.title.is_empty() { t!("Tabella", "Table").to_string() } else { tf!("Tabella «{}»", "Table \"{}\"", t.title) };
                    self.set_status(&tf!("{what} copiata negli appunti ({} righe).", "{what} copied to the clipboard ({} rows).", t.rows.len()), pal().ok);
                }
            }
            Act::WsRemove(conn) => {
                if let Some(Key::Work(id) | Key::FavWork(id)) = self.sel {
                    if let Some(w) = self.store.workspaces.iter_mut().find(|w| w.id == id) {
                        w.items.retain(|i| i.conn != conn);
                        self.save();
                        self.rebuild_rows();
                    }
                }
            }
        }
    }

    fn on_right_click(&mut self, x: f32, y: f32) {
        match self.hit_test(x, y) {
            Some(Act::Row(i) | Act::Chevron(i)) if i >= self.rows.len() => {}
            Some(Act::Row(i)) | Some(Act::Chevron(i)) => {
                let key = self.rows[i].key.clone();
                let keep = self.is_multi() && matches!(key, Key::Conn(id) | Key::Fav(id) if self.multi.contains(&id));
                if !keep {
                    self.multi.clear();
                }
                if !(self.multi_cred.len() > 1 && matches!(key, Key::Cred(id) if self.multi_cred.contains(&id))) {
                    self.multi_cred.clear();
                }
                self.sel = Some(key);
                self.invalidate();
                self.nav_menu();
            }
            Some(Act::SortCol(_)) => self.table_cols_menu(),
            Some(Act::TableRow(id)) => {
                if self.is_multi() && self.multi.contains(&id) {
                    // Più righe selezionate: menu completo delle connessioni (vale per tutte).
                    self.invalidate();
                    self.nav_menu();
                } else {
                    self.multi.clear();
                    self.table_sel = Some(id);
                    self.invalidate();
                    self.table_menu(id);
                }
            }
            Some(Act::Tab(i)) | Some(Act::CloseTab(i)) if i > 0 => {
                // Clic destro fuori dalla selezione: vale solo per quella scheda.
                if self.sessions.get(i - 1).is_some_and(|s| !self.tab_sel.contains(&s.id())) {
                    self.tab_sel.clear();
                }
                self.select_tab(i);
                self.tab_menu();
            }
            Some(Act::Tab(0)) => {
                let items = Self::menu_items(&[(M_REOPEN_CLOSED, t!("Riapri scheda chiusa\tCtrl+Maiusc+T", "Reopen closed tab\tCtrl+Shift+T"), !self.closed.is_empty(), false)]);
                self.popup_items(items);
            }
            _ => {
                if self.list_rect().contains(x, y) {
                    self.sel = None;
                    self.invalidate();
                    self.nav_menu();
                }
            }
        }
    }

    fn on_key(&mut self, vk: VIRTUAL_KEY) -> bool {
        let n = self.rows.len();
        if n == 0 {
            return false;
        }
        let cur = self.sel_index();
        match vk {
            VK_DOWN | VK_UP | VK_HOME | VK_END | VK_PRIOR | VK_NEXT => {
                let page = (self.list_rect().h / ROW_H).max(1.0) as usize;
                let i = match (vk, cur) {
                    (VK_HOME, _) | (_, None) => 0,
                    (VK_END, _) => n - 1,
                    (VK_DOWN, Some(i)) => (i + 1).min(n - 1),
                    (VK_UP, Some(i)) => i.saturating_sub(1),
                    (VK_NEXT, Some(i)) => (i + page).min(n - 1),
                    (VK_PRIOR, Some(i)) => i.saturating_sub(page),
                    _ => 0,
                };
                if unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0 {
                    let a = self.anchor.as_ref().and_then(|k| self.rows.iter().position(|r| &r.key == k)).or(cur).unwrap_or(i);
                    if self.anchor.is_none() {
                        self.anchor = Some(self.rows[a].key.clone());
                    }
                    if matches!(self.rows[a].key, Key::Cred(_)) {
                        self.select_cred_range(a, i);
                    } else {
                        self.select_range(a, i);
                    }
                } else {
                    self.multi.clear();
                    self.multi_cred.clear();
                    self.anchor = Some(self.rows[i].key.clone());
                }
                self.sel = Some(self.rows[i].key.clone());
                self.dash_scroll = 0.0;
                self.ensure_visible(i);
            }
            VK_ESCAPE if !self.multi.is_empty() || !self.multi_cred.is_empty() => {
                self.multi.clear();
                self.multi_cred.clear();
            }
            VIRTUAL_KEY(0x41) if unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 && matches!(self.sel, Some(Key::Cred(_) | Key::CredFolder(_) | Key::Creds)) => {
                // Ctrl+A nella sezione Credenziali: tutte le credenziali visibili.
                self.multi.clear();
                self.multi_cred = self.rows.iter().filter_map(|r| match r.key {
                    Key::Cred(id) => Some(id),
                    _ => None,
                }).collect();
                if self.multi_cred.len() < 2 {
                    self.multi_cred.clear();
                }
            }
            VIRTUAL_KEY(0x41) if unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 => {
                // Ctrl+A: tutte le connessioni visibili nell'albero.
                self.multi = self.rows.iter().filter_map(|r| match r.key {
                    Key::Conn(id) | Key::Fav(id) => Some(id),
                    _ => None,
                }).collect();
                if self.multi.len() < 2 {
                    self.multi.clear();
                }
                self.dash_scroll = 0.0;
            }
            VK_LEFT | VK_RIGHT => {
                if let Some(i) = cur {
                    match self.rows[i].key.clone() {
                        Key::Folder(p) => {
                            let exp = self.rows[i].expanded;
                            if (vk == VK_RIGHT) != exp {
                                self.toggle_folder(&p);
                            } else if vk == VK_LEFT {
                                if let Some((parent, _)) = p.rsplit_once('/') {
                                    self.sel = Some(Key::Folder(parent.to_string()));
                                } else {
                                    self.sel = Some(Key::Conns);
                                }
                            }
                        }
                        Key::Conn(id) if vk == VK_LEFT => {
                            let g = self.store.get(id).map(|c| norm_group(&c.group)).unwrap_or_default();
                            self.sel = Some(if g.is_empty() { Key::Conns } else { Key::Folder(g) });
                        }
                        Key::Favs => {
                            if (vk == VK_RIGHT) != self.rows[i].expanded {
                                self.toggle_folder(FAV_SECTION);
                            }
                        }
                        Key::Fav(_) if vk == VK_LEFT => self.sel = Some(Key::Favs),
                        Key::Works => {
                            if (vk == VK_RIGHT) != self.rows[i].expanded {
                                self.toggle_folder(WS_SECTION);
                            }
                        }
                        Key::FavWork(_) if vk == VK_LEFT => self.sel = Some(Key::Favs),
                        Key::Conns | Key::Creds => {
                            if (vk == VK_RIGHT) != self.rows[i].expanded {
                                self.toggle_folder(if self.rows[i].key == Key::Conns { CONN_SECTION } else { CRED_SECTION });
                            }
                        }
                        Key::CredFolder(p) | Key::WorkFolder(p) => {
                            let sec = Sec::of(&self.rows[i].key).unwrap_or(Sec::Cred);
                            if (vk == VK_RIGHT) != self.rows[i].expanded {
                                self.toggle_folder(&sec.folder_key(&p));
                            } else if vk == VK_LEFT {
                                let up = parent_folder(&p).to_string();
                                self.sel = Some(if up.is_empty() { sec.header() } else { sec.folder(up) });
                            }
                        }
                        Key::Cred(_) | Key::Work(_) if vk == VK_LEFT => {
                            let sec = Sec::of(&self.rows[i].key).unwrap_or(Sec::Cred);
                            let f = self.selected_sec_folder(sec);
                            self.sel = Some(if f.is_empty() { sec.header() } else { sec.folder(f) });
                        }
                        Key::Gws => {
                            if (vk == VK_RIGHT) != self.rows[i].expanded {
                                self.toggle_folder(GW_SECTION);
                            }
                        }
                        Key::Gw(_) if vk == VK_LEFT => self.sel = Some(Key::Gws),
                        _ => {}
                    }
                }
            }
            VK_RETURN => self.connect_selected(),
            VK_F2 => self.edit_selected(),
            VK_DELETE => self.delete_selected(),
            _ => return false,
        }
        self.invalidate();
        true
    }

    fn on_wheel(&mut self, delta: i32, x: f32, y: f32) {
        if self.list_rect().contains(x, y) {
            self.nav_scroll -= delta as f32 / 120.0 * ROW_H * 3.0;
            self.clamp_scroll();
            self.invalidate();
        } else if self.active == 0 && self.overview && !self.sessions.is_empty() && unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 {
            self.ov_zoom = (self.ov_zoom + delta as f32 / 120.0 * 30.0).clamp(ZOOM_MIN, ZOOM_MAX);
            self.invalidate();
        } else if self.active == 0 && self.content_rect().contains(x, y) {
            let max = (self.dash_h.get() - self.content_rect().h).max(0.0);
            self.dash_scroll = (self.dash_scroll - delta as f32 / 120.0 * 60.0).clamp(0.0, max);
            self.invalidate();
        }
    }

    // ---------------------------------------------------------------- menu

    fn popup(&self, items: &[(u16, &str, bool, bool)]) {
        self.popup_items(Self::menu_items(items));
    }

    fn menu_items(items: &[(u16, &str, bool, bool)]) -> Vec<crate::menu::Item> {
        items
            .iter()
            .map(|(id, text, enabled, checked)| {
                if *id == 0 {
                    crate::menu::Item::separator()
                } else {
                    let it = crate::menu::Item::new(*id, text, *enabled, *checked);
                    match menu_glyph(*id) {
                        Some(g) => it.with_glyph(g),
                        None => it,
                    }
                }
            })
            .collect()
    }

    fn popup_items(&self, list: Vec<crate::menu::Item>) {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        if let Some(id) = crate::menu::popup(self.hwnd, list, pt.x + 2, pt.y + 2, 0.0) {
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_COMMAND, WPARAM(id as usize), LPARAM(0));
            }
        }
    }

    fn new_menu(&self) {
        self.popup(&[
            (M_NEW_RDP, t!("Nuova connessione RDP…", "New RDP connection…"), true, false),
            (M_NEW_SSH, t!("Nuova connessione SSH…", "New SSH connection…"), true, false),
            (M_NEW_VNC, t!("Nuova connessione VNC…", "New VNC connection…"), true, false),
            (M_NEW_LOCAL, t!("Nuovo terminale locale…", "New local terminal…"), true, false),
            (M_NEW_FOLDER, t!("Nuova cartella…", "New folder…"), true, false),
            (0, "", true, false),
            (M_GW_NEW, t!("Nuovo gateway SSH…", "New SSH gateway…"), true, false),
            (M_ADD_VC, t!("Aggiungi vCenter…", "Add vCenter…"), true, false),
            (M_ADD_PVE, t!("Aggiungi Proxmox…", "Add Proxmox…"), true, false),
            (M_IMPORT_RDM, t!("Importa da Remote Desktop Manager…", "Import from Remote Desktop Manager…"), true, false),
            (M_IMPORT, t!("Importa da CSV…", "Import from CSV…"), true, false),
        ]);
    }

    fn settings_menu(&self) {
        self.settings_popup();
    }

    /// Voci del menu impostazioni prima di lingua e informazioni.
    fn settings_items(&self) -> Vec<crate::menu::Item> {
        Self::menu_items(&[
            (M_SPOTLIGHT, if self.hotkey_ok { t!("Ricerca rapida\tAlt+Spazio", "Quick search\tAlt+Space") } else { t!("Ricerca rapida", "Quick search") }, true, false),
            (M_TOGGLE_NAV, if self.sb() > 0.0 {
                    t!("Nascondi pannello connessioni\tCtrl+Maiusc+B", "Hide connections panel\tCtrl+Shift+B")
                } else {
                    t!("Mostra pannello connessioni\tCtrl+Maiusc+B", "Show connections panel\tCtrl+Shift+B")
                }, true, false),
            (0, "", true, false),
            (M_OPTIONS, t!("Opzioni…\tCtrl+,", "Options…\tCtrl+,"), true, false),
            (0, "", true, false),
            (M_CREDS, t!("Credenziali…", "Credentials…"), true, false),
            (M_ONEPASS, "1Password…", true, false),
            (M_RULES, t!("Regole…", "Rules…"), true, false),
            (M_CMDS, t!("Comandi…", "Commands…"), true, false),
            (M_VCENTER, t!("Sorgenti vCenter e Proxmox…", "vCenter and Proxmox sources…"), true, false),
            (M_SYNC, t!("Sincronizza vCenter e Proxmox ora", "Sync vCenter and Proxmox now"), !self.store.vcenters.is_empty() && self.syncing.is_empty(), false),
        ])
    }

    /// Menu impostazioni: azioni frequenti e gestori; le preferenze sono nella finestra Opzioni.
    fn settings_popup(&self) {
        let mut items = self.settings_items();
        items.push(crate::menu::Item::separator());
        items.extend(Self::menu_items(&[
            (M_UPDATE_CHECK, t!("Controlla aggiornamenti…", "Check for updates…"), !self.update_busy, false),
            (M_ABOUT, t!("Informazioni su Omnix", "About Omnix"), true, false),
        ]));
        self.popup_items(items);
    }

    /// Cambio lingua: si ridisegna tutto con i nuovi testi (nessun riavvio).
    fn set_language(&mut self, code: &str) {
        self.store.ui.lang = code.to_string();
        crate::i18n::apply(code);
        self.save();
        let cue = w(t!("Cerca o connetti (host, user@host)", "Search or connect (host, user@host)"));
        send(self.search, EM_SETCUEBANNER, 1, cue.0.as_ptr() as isize);
        unsafe {
            let nid = self.tray_data();
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
        for f in self.external.iter().map(|e| e.frame).collect::<Vec<_>>() {
            self.update_frame_title(f);
        }
        self.rebuild_rows();
        self.invalidate();
    }

    /// Colore (`color` = true) o icona della connessione o cartella selezionata.
    fn pick_look(&mut self, color: bool) {
        use crate::look::{COLORS, ICONS};
        use crate::menu::Item;
        let Some(sel) = self.sel.clone() else { return };
        let sel = if self.is_multi() { Key::Conn(self.selected_ids()[0]) } else { sel };
        let (cur_color, cur_icon, inherited, default_glyph) = match &sel {
            Key::Favs | Key::Works | Key::Work(_) | Key::FavWork(_) | Key::Conns | Key::Creds | Key::Cred(_) | Key::Gws | Key::Gw(_) => return,
            Key::Conn(id) | Key::Fav(id) => {
                let Some(c) = self.store.get(*id) else { return };
                (c.color.clone(), c.icon.clone(), self.folder_color(&c.group), proto_glyph(c.protocol))
            }
            Key::Folder(_) | Key::CredFolder(_) | Key::WorkFolder(_) => {
                let Some((styles, p)) = self.folder_styles(&sel) else { return };
                let st = styles.get(p).cloned().unwrap_or_default();
                // Una cartella di primo livello non eredita nulla.
                let up = parent_folder(p);
                let above = if up.is_empty() && !matches!(sel, Key::Folder(_)) { None } else { crate::look::folder_color(styles, up) };
                (st.color, st.icon, above, glyph::FOLDER)
            }
        };
        let mut items = Vec::new();
        if color {
            let mut none = Item::new(1, if inherited.is_some() { t!("Come la cartella", "Same as folder") } else { t!("Nessuno", "None") }, true, cur_color.is_empty());
            if let Some(c) = inherited {
                none = none.with_swatch(c);
            }
            items.push(none);
            items.push(Item::separator());
            for (i, c) in COLORS.iter().enumerate() {
                items.push(Item::new(10 + i as u16, c.label(), true, cur_color == c.key).with_swatch(c.rgb));
            }
        } else {
            items.push(Item::new(1, t!("Predefinita", "Default"), true, cur_icon.is_empty()).with_glyph(default_glyph));
            items.push(Item::separator());
            for (i, ic) in ICONS.iter().enumerate() {
                items.push(Item::new(10 + i as u16, ic.label(), true, cur_icon == ic.key).with_glyph(ic.glyph));
            }
        }
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let Some(id) = crate::menu::popup(self.hwnd, items, pt.x + 2, pt.y + 2, 0.0) else { return };
        let value = match id {
            1 => String::new(),
            n if color => COLORS.get(n as usize - 10).map(|c| c.key.to_string()).unwrap_or_default(),
            n => ICONS.get(n as usize - 10).map(|c| c.key.to_string()).unwrap_or_default(),
        };
        match &sel {
            Key::Favs | Key::Works | Key::Work(_) | Key::FavWork(_) | Key::Conns | Key::Creds | Key::Cred(_) | Key::Gws | Key::Gw(_) => {}
            Key::Conn(_) | Key::Fav(_) => {
                for id in self.selected_ids() {
                    if let Some(c) = self.store.connections.iter_mut().find(|c| c.id == id) {
                        if color {
                            c.color = value.clone();
                        } else {
                            c.icon = value.clone();
                        }
                    }
                }
            }
            Key::Folder(p) | Key::CredFolder(p) | Key::WorkFolder(p) => {
                let styles = self.styles_mut(Sec::of(&sel));
                let st = styles.entry(p.clone()).or_default();
                if color {
                    st.color = value;
                } else {
                    st.icon = value;
                }
                if st.is_empty() {
                    styles.remove(p);
                }
            }
        }
        self.save();
        self.invalidate();
    }

    fn table_menu(&mut self, id: u64) {
        const T_CONNECT: u16 = 1;
        const T_EDIT: u16 = 2;
        const T_SHOW: u16 = 3;
        const T_FILES: u16 = 4;
        let mut items = vec![
            crate::menu::Item::new(T_CONNECT, t!("Connetti", "Connect"), true, false).with_glyph(glyph::PLAY),
            crate::menu::Item::new(T_EDIT, t!("Modifica…", "Edit…"), true, false).with_glyph(glyph::EDIT),
            crate::menu::Item::separator(),
            crate::menu::Item::new(T_SHOW, t!("Mostra nel pannello", "Show in panel"), true, false).with_glyph(glyph::OPEN_PANE),
        ];
        if self.store.get(id).is_some_and(has_files) {
            items.insert(1, crate::menu::Item::new(T_FILES, t!("Trasferisci file…", "Transfer files…"), true, false).with_glyph(glyph::TRANSFER));
        }
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        match crate::menu::popup(self.hwnd, items, pt.x + 2, pt.y + 2, 0.0) {
            Some(T_CONNECT) => self.connect_id(id),
            Some(T_FILES) => self.open_files(self.store.get(id).cloned()),
            Some(T_EDIT) => {
                let back = self.sel.clone();
                self.sel = Some(Key::Conn(id));
                self.edit_selected();
                self.sel = back;
                self.invalidate();
            }
            Some(T_SHOW) => {
                self.sel = Some(Key::Conn(id));
                self.dash_scroll = 0.0;
                if let Some(i) = self.sel_index() {
                    self.ensure_visible(i);
                }
                self.invalidate();
            }
            _ => {}
        }
    }

    fn nav_menu(&self) {
        match self.sel {
            Some(Key::Work(id) | Key::FavWork(id)) => {
                let last = id == LAST_WS;
                let mut list = vec![
                    (M_WS_OPEN, t!("Apri tutte le sessioni\tInvio", "Open all sessions\tEnter"), true, false),
                    (M_WS_OPEN_ONLY, t!("Chiudi le altre sessioni e apri", "Close other sessions and open"), true, false),
                    (0, "", true, false),
                ];
                let fav = self.store.workspaces.iter().any(|w| w.id == id && w.favorite);
                if last {
                    list.push((M_WS_SAVE_LAST, t!("Salva come spazio di lavoro…", "Save as workspace…"), true, false));
                } else {
                    list.push((M_FAVORITE, if fav { t!("Rimuovi dai preferiti", "Remove from favorites") } else { t!("Aggiungi ai preferiti", "Add to favorites") }, true, false));
                    list.push((M_WS_UPDATE, t!("Aggiorna con le sessioni aperte", "Update with open sessions"), self.has_open_sessions(), false));
                    list.push((M_WS_RENAME, t!("Rinomina…", "Rename…"), true, false));
                    list.push((M_WS_DELETE, t!("Elimina", "Delete"), true, false));
                    if matches!(self.sel, Some(Key::Work(_))) {
                        list.push((0, "", true, false));
                        list.push((M_CRED_FOLDER_NEW, t!("Nuova cartella…", "New folder…"), true, false));
                    }
                }
                self.popup(&list);
                return;
            }
            Some(Key::Cred(_)) if self.multi_cred.len() > 1 => {
                let n = self.multi_cred.len();
                let del = tf!("Elimina {n} credenziali\tCanc", "Delete {n} credentials\tDel");
                self.popup_items(Self::menu_items(&[
                    (M_CRED_DEL, del.as_str(), true, false),
                    (0, "", true, false),
                    (M_CRED_FOLDER_NEW, t!("Nuova cartella…", "New folder…"), true, false),
                ]));
                return;
            }
            Some(Key::Cred(_)) => {
                let mut items = Self::menu_items(&[
                    (M_CRED_EDIT, t!("Modifica…\tF2", "Edit…\tF2"), true, false),
                    (M_CRED_DUP, t!("Duplica", "Duplicate"), true, false),
                    (M_CRED_DEL, t!("Elimina\tCanc", "Delete\tDel"), true, false),
                    (0, "", true, false),
                ]);
                let copy = Self::menu_items(&[(M_CRED_COPY_NAME, t!("Nome", "Name"), true, false), (M_CRED_COPY_USER, t!("Nome utente", "Username"), true, false)]);
                items.push(crate::menu::Item::submenu(t!("Copia negli appunti", "Copy to clipboard"), true, copy).with_glyph(glyph::COPY));
                items.extend(Self::menu_items(&[
                    (0, "", true, false),
                    (M_CRED_NEW, t!("Nuova credenziale…", "New credential…"), true, false),
                    (M_CRED_FOLDER_NEW, t!("Nuova cartella…", "New folder…"), true, false),
                    (M_CREDS, t!("Gestisci credenziali…", "Manage credentials…"), true, false),
                ]));
                self.popup_items(items);
                return;
            }
            Some(Key::Creds) => {
                self.popup(&[
                    (M_CRED_NEW, t!("Nuova credenziale…", "New credential…"), true, false),
                    (M_CRED_FOLDER_NEW, t!("Nuova cartella…", "New folder…"), true, false),
                    (M_CREDS, t!("Gestisci credenziali…", "Manage credentials…"), true, false),
                    (0, "", true, false),
                    (M_SORT_ALPHA, t!("Ordina alfabeticamente", "Sort alphabetically"), true, false),
                ]);
                return;
            }
            Some(Key::CredFolder(_)) => {
                self.popup(&[
                    (M_CRED_NEW, t!("Nuova credenziale…", "New credential…"), true, false),
                    (M_CRED_FOLDER_NEW, t!("Nuova cartella…", "New folder…"), true, false),
                    (0, "", true, false),
                    (M_CRED_FOLDER_RENAME, t!("Rinomina cartella…\tF2", "Rename folder…\tF2"), true, false),
                    (M_CRED_FOLDER_DEL, t!("Elimina cartella\tCanc", "Delete folder\tDel"), true, false),
                    (0, "", true, false),
                    (M_COLOR, t!("Colore…", "Color…"), true, false),
                    (M_ICON, t!("Icona…", "Icon…"), true, false),
                ]);
                return;
            }
            Some(Key::Gw(_)) => {
                self.popup(&[
                    (M_GW_EDIT, t!("Modifica…\tF2", "Edit…\tF2"), true, false),
                    (M_GW_DEL, t!("Elimina\tCanc", "Delete\tDel"), true, false),
                    (0, "", true, false),
                    (M_GW_NEW, t!("Nuovo gateway SSH…", "New SSH gateway…"), true, false),
                ]);
                return;
            }
            Some(Key::Gws) => {
                self.popup(&[
                    (M_GW_NEW, t!("Nuovo gateway SSH…", "New SSH gateway…"), true, false),
                    (0, "", true, false),
                    (M_SORT_ALPHA, t!("Ordina alfabeticamente", "Sort alphabetically"), true, false),
                ]);
                return;
            }
            Some(Key::Favs) => {
                self.popup(&[(M_SORT_ALPHA, t!("Ordina alfabeticamente", "Sort alphabetically"), !self.store.fav_order.is_empty(), false)]);
                return;
            }
            Some(Key::Works) => {
                self.popup(&[
                    (M_WS_SAVE, t!("Salva le sessioni aperte come spazio di lavoro…", "Save open sessions as a workspace…"), self.has_open_sessions(), false),
                    (M_CRED_FOLDER_NEW, t!("Nuova cartella…", "New folder…"), true, false),
                    (M_WS_REOPEN, t!("Riapri le sessioni all'avvio", "Reopen sessions at startup"), true, self.store.ui.reopen_last),
                    (0, "", true, false),
                    (M_SORT_ALPHA, t!("Ordina alfabeticamente", "Sort alphabetically"), true, false),
                ]);
                return;
            }
            Some(Key::WorkFolder(_)) => {
                self.popup(&[
                    (M_WS_SAVE, t!("Salva le sessioni aperte come spazio di lavoro…", "Save open sessions as a workspace…"), self.has_open_sessions(), false),
                    (M_CRED_FOLDER_NEW, t!("Nuova cartella…", "New folder…"), true, false),
                    (0, "", true, false),
                    (M_CRED_FOLDER_RENAME, t!("Rinomina cartella…\tF2", "Rename folder…\tF2"), true, false),
                    (M_CRED_FOLDER_DEL, t!("Elimina cartella\tCanc", "Delete folder\tDel"), true, false),
                    (0, "", true, false),
                    (M_COLOR, t!("Colore…", "Color…"), true, false),
                    (M_ICON, t!("Icona…", "Icon…"), true, false),
                ]);
                return;
            }
            _ => {}
        }
        let ids = self.selected_ids();
        let multi = self.is_multi();
        let is_conn = !ids.is_empty();
        let one = is_conn && !multi;
        let is_fav = is_conn && ids.iter().all(|id| self.store.get(*id).is_some_and(|c| c.favorite));
        // Almeno una connessione verso un altro computer (non solo terminali locali).
        let remote = is_conn && ids.iter().any(|id| self.store.get(*id).is_some_and(|c| c.protocol.is_remote()));
        let connect_label = if multi { tf!("Connetti tutte ({})\tInvio", "Connect all ({})\tEnter", ids.len()) } else { t!("Connetti\tInvio", "Connect\tEnter").to_string() };
        let delete_label = if multi { tf!("Elimina {} connessioni\tCanc", "Delete {} connections\tDel", ids.len()) } else { t!("Elimina\tCanc", "Delete\tDel").to_string() };
        let mut items: Vec<crate::menu::Item> = Self::menu_items(&[
            (M_CONNECT, &connect_label, is_conn, false),
            (M_EXTERNAL, t!("Connetti con client esterno", "Connect with external client"), one, false),
            (M_FILES, t!("Trasferisci file…", "Transfer files…"), one && ids.first().and_then(|id| self.store.get(*id)).is_some_and(has_files), false),
            (0, "", true, false),
            (M_EDIT, t!("Modifica…\tF2", "Edit…\tF2"), one, false),
            (M_DESC, t!("Descrizione…", "Description…"), is_conn, false),
            (M_DUPLICATE, t!("Duplica", "Duplicate"), one, false),
            (M_DELETE, &delete_label, is_conn, false),
            (0, "", true, false),
            (M_FAVORITE, if is_fav { t!("Rimuovi dai preferiti", "Remove from favorites") } else { t!("Aggiungi ai preferiti", "Add to favorites") }, is_conn, false),
            (M_OP_LINK, t!("Elemento 1Password…", "1Password item…"), one && remote, false),
        ]);
        if is_fav {
            if let Some(it) = items.iter_mut().find(|i| i.id == M_FAVORITE) {
                it.glyph = Some(glyph::UNSTAR);
            }
        }
        // Comandi, subito dopo i modi di connettersi.
        items.insert(3, crate::menu::Item::submenu(t!("Comandi", "Commands"), is_conn, self.command_items(&ids)).with_glyph(glyph::TERMINAL));
        items.push(crate::menu::Item::submenu(t!("Copia negli appunti", "Copy to clipboard"), one && remote, Self::copy_items(M_COPY_USER)).with_glyph(glyph::COPY));
        {
            use crate::menu::Item;
            let all_manual = |cid: u64| is_conn && ids.iter().all(|id| self.store.get(*id).is_some_and(|c| c.credential_manual && c.credential == cid));
            let mut cl = vec![Item::new(
                M_SET_CRED_AUTO,
                t!("Automatica (regole, 1Password)", "Automatic (rules, 1Password)"),
                true,
                is_conn && ids.iter().all(|id| self.store.get(*id).is_some_and(|c| !c.credential_manual)),
            )];
            let mut creds: Vec<(usize, &Credential)> = self.store.credentials.iter().enumerate().take(M_SET_CRED_MAX as usize).collect();
            creds.sort_by_key(|(_, c)| c.name.to_lowercase());
            if !creds.is_empty() {
                cl.push(Item::separator());
            }
            for (i, cr) in creds {
                cl.push(Item::new(M_SET_CRED + i as u16, &cr.name, true, all_manual(cr.id)));
            }
            items.push(Item::submenu(t!("Credenziale", "Credential"), remote, cl).with_glyph(glyph::KEY));
            // Gateway SSH.
            let all_gw = |gid: u64| is_conn && ids.iter().all(|id| self.store.get(*id).is_some_and(|c| c.ssh_gateway == gid));
            let mut gl = vec![Item::new(M_SET_GW_NONE, t!("Nessuno (collegamento diretto)", "None (direct connection)"), true, all_gw(0))];
            let mut gws: Vec<(usize, &crate::store::Gateway)> = self.store.gateways.iter().enumerate().take(M_SET_GW_MAX as usize).collect();
            gws.sort_by_key(|(_, g)| g.name.to_lowercase());
            if !gws.is_empty() {
                gl.push(Item::separator());
            }
            for (i, g) in gws {
                gl.push(Item::new(M_SET_GW + i as u16, &g.name, true, all_gw(g.id)));
            }
            gl.push(Item::separator());
            gl.push(Item::new(M_GW_NEW, t!("Nuovo gateway SSH…", "New SSH gateway…"), true, false).with_glyph(glyph::NETWORK));
            items.push(Item::submenu(t!("Gateway SSH", "SSH gateway"), remote, gl).with_glyph(glyph::NETWORK));
            // Vai a: gli elementi dell'albero collegati a questa connessione.
            if one {
                let mut go = Vec::new();
                if let Some(cr) = self.linked_cred() {
                    go.push(Item::new(M_GO_CRED, &tf!("Credenziale: {}", "Credential: {}", cr.name), true, false).with_glyph(glyph::KEY));
                }
                if let Some(g) = self.linked_gw() {
                    go.push(Item::new(M_GO_GW, &tf!("Gateway SSH: {}", "SSH gateway: {}", g.name), true, false).with_glyph(glyph::NETWORK));
                }
                if matches!(self.sel, Some(Key::Fav(_))) {
                    go.push(Item::new(M_GO_CONN, t!("Connessione nella sua cartella", "Connection in its folder"), true, false).with_glyph(glyph::FOLDER));
                }
                items.push(Item::submenu(t!("Vai a", "Go to"), !go.is_empty(), go).with_glyph(glyph::LINK));
            }
        }
        {
            use crate::menu::Item;
            let mut ws: Vec<Item> = self
                .store
                .workspaces
                .iter()
                .enumerate()
                .take(M_WS_ADD_MAX as usize)
                .map(|(i, w)| Item::new(M_WS_ADD + i as u16, &w.name, true, is_conn && ids.iter().all(|id| w.items.iter().any(|it| it.conn == *id))))
                .collect();
            if !ws.is_empty() {
                ws.push(Item::separator());
            }
            ws.push(Item::new(M_WS_ADD_NEW, t!("Nuovo spazio di lavoro…", "New workspace…"), true, false).with_glyph(glyph::ADD));
            items.push(Item::submenu(t!("Aggiungi a spazio di lavoro", "Add to workspace"), is_conn, ws).with_glyph(glyph::GRID));
        }
        if let (Some(Key::Folder(_) | Key::Conns), false) = (&self.sel, multi) {
            let path = match &self.sel {
                Some(Key::Folder(p)) => p.clone(),
                _ => String::new(),
            };
            items.push(crate::menu::Item::separator());
            items.push(crate::menu::Item::new(M_SORT_ALPHA, t!("Ordina alfabeticamente", "Sort alphabetically"), self.store.order.contains_key(&path), false));
        }
        if let (Some(src), false) = (self.selected_vc_root(), multi) {
            use crate::menu::Item;
            use crate::vcenter::GroupBy;
            let groups = GroupBy::ALL
                .iter()
                .enumerate()
                .map(|(i, g)| {
                    let label = match g {
                        // Attributi ancora da scegliere: la voce apre le impostazioni della sorgente.
                        GroupBy::Attribute if src.group_attrs.is_empty() => format!("{}…", g.label()),
                        GroupBy::Attribute if src.kind == crate::vcenter::SourceKind::Proxmox => tf!("Attributo: {}", "Attribute: {}", src.group_attrs.join(" › ")),
                        GroupBy::Attribute => format!("{}: {}", g.label(), src.group_attrs.join(" › ")),
                        _ => g.label_for(src.kind).to_string(),
                    };
                    Item::new(M_VC_GROUP + i as u16, &label, true, *g == src.group_by)
                })
                .collect();
            items.push(Item::separator());
            items.push(Item::submenu(t!("Raggruppa per", "Group by"), true, groups).with_glyph(glyph::GRID));
        }
        let is_folder = matches!(self.sel, Some(Key::Folder(_)));
        items.extend(Self::menu_items(&[
            (0, "", true, false),
            (M_NEW_FOLDER, t!("Nuova cartella…", "New folder…"), !multi, false),
        ]));
        if is_folder && !multi {
            items.extend(Self::menu_items(&[
                (M_RENAME_FOLDER, t!("Rinomina cartella…	F2", "Rename folder…	F2"), true, false),
                (M_DEL_FOLDER, t!("Elimina cartella", "Delete folder"), true, false),
            ]));
        }
        items.extend(Self::menu_items(&[
            (0, "", true, false),
            (M_COLOR, t!("Colore…", "Color…"), self.sel.is_some(), false),
            (M_ICON, t!("Icona…", "Icon…"), self.sel.is_some(), false),
            (0, "", true, false),
            (M_NEW_RDP, t!("Nuova connessione RDP…", "New RDP connection…"), true, false),
            (M_NEW_SSH, t!("Nuova connessione SSH…", "New SSH connection…"), true, false),
            (M_NEW_VNC, t!("Nuova connessione VNC…", "New VNC connection…"), true, false),
            (M_NEW_LOCAL, t!("Nuovo terminale locale…", "New local terminal…"), true, false),
        ]));
        // Le voci che non valgono per ciò che è selezionato (es. quelle delle connessioni su una
        // cartella) non si mostrano; niente separatori doppi, in testa o in coda.
        let mut out: Vec<crate::menu::Item> = Vec::new();
        for it in items.into_iter().filter(|it| it.separator || it.enabled) {
            if it.separator && out.last().is_none_or(|l| l.separator) {
                continue;
            }
            out.push(it);
        }
        while out.last().is_some_and(|l| l.separator) {
            out.pop();
        }
        self.popup_items(out);
    }

    /// Voci del sottomenu "Comandi" per le connessioni `ids`: i comandi personalizzati (con una
    /// sola connessione), Accendi (Wake-on-LAN), in grigio finché manca il MAC, e la gestione.
    fn command_items(&self, ids: &[u64]) -> Vec<crate::menu::Item> {
        use crate::menu::Item;
        let conns: Vec<&Connection> = ids.iter().filter_map(|id| self.store.get(*id)).collect();
        let mut v = Vec::new();
        if let [c] = conns.as_slice() {
            for (i, cmd) in self.store.commands.iter().enumerate().take(M_CMD_MAX as usize) {
                if cmd.applies(c) {
                    let label = if cmd.confirm { format!("{}…", cmd.name) } else { cmd.name.clone() };
                    v.push(Item::new(M_CMD + i as u16, &label, true, false).with_glyph(if cmd.kind.remote() { glyph::TERMINAL } else { glyph::MONITOR }));
                }
            }
        }
        if !conns.is_empty() && conns.iter().all(|c| crate::commands::wol_applies(c)) {
            if !v.is_empty() {
                v.push(Item::separator());
            }
            let missing = conns.iter().filter(|c| crate::commands::parse_mac(&c.mac).is_none()).count();
            let label = match (missing, conns.len()) {
                (0, _) => t!("Accendi (Wake-on-LAN)", "Power on (Wake-on-LAN)").to_string(),
                (_, 1) => t!("Accendi (Wake-on-LAN)\tMAC mancante", "Power on (Wake-on-LAN)\tNo MAC address").to_string(),
                (n, _) => tf!("Accendi (Wake-on-LAN)\tMAC mancante su {n}", "Power on (Wake-on-LAN)\tNo MAC address on {n}"),
            };
            v.push(Item::new(M_CMD_WOL, &label, missing == 0, false).with_glyph(glyph::PLAY));
        }
        if !v.is_empty() {
            v.push(Item::separator());
        }
        v.push(Item::new(M_CMDS, t!("Gestisci comandi…", "Manage commands…"), true, false).with_glyph(glyph::SETTINGS));
        v
    }

    /// Esegue il comando `idx` di `store.commands` sulla connessione.
    fn run_command(&mut self, idx: usize, conn_id: u64) {
        use crate::commands::Kind;
        let (Some(cmd), Some(c)) = (self.store.commands.get(idx).cloned(), self.store.get(conn_id).cloned()) else { return };
        if cmd.confirm
            && message_box(self.hwnd, &tf!("Eseguire «{}» su {}?", "Run \"{}\" on {}?", cmd.name, c.display_name()), "Omnix", MB_YESNO | MB_ICONQUESTION) != IDYES
        {
            return;
        }
        match cmd.kind {
            Kind::RemoteOutput => {
                let gw = match crate::gateway::spec_for(&self.store, c.ssh_gateway) {
                    Ok(g) => g,
                    Err(e) => {
                        self.set_status(&e, pal().err);
                        return;
                    }
                };
                let cred = self.cred_for(&c).0;
                self.set_status(&tf!("{} su {} in corso…", "{} on {}…", cmd.name, c.display_name()), pal().warn);
                unsafe {
                    let _ = SetTimer(Some(self.hwnd), TIMER_STATUS, 600_000, None);
                }
                crate::commands::run_remote(self.hwnd, crate::commands::RemoteJob { cmd_index: idx, cmd, conn: c, cred, gw });
            }
            Kind::RemoteTerminal => {
                // Nuova scheda SSH: il comando si digita quando la shell è pronta, dopo gli
                // eventuali "comandi dopo la connessione".
                let mut c2 = c.clone();
                if c2.protocol != Protocol::Ssh {
                    c2.protocol = Protocol::Ssh;
                    c2.port = 0;
                }
                c2.persist = crate::store::Persist::None;
                let line = crate::commands::expand(&c, &cmd.template);
                c2.post_commands = [c2.post_commands.trim(), line.as_str()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join("\n");
                self.open_session(c2);
            }
            Kind::LocalOutput => {
                self.set_status(&tf!("{} per {} in corso…", "{} for {}…", cmd.name, c.display_name()), pal().warn);
                unsafe {
                    let _ = SetTimer(Some(self.hwnd), TIMER_STATUS, 600_000, None);
                }
                crate::commands::run_local_output(self.hwnd, idx, &cmd, &c);
            }
            Kind::LocalConsole | Kind::LocalLaunch => {
                if let Err(e) = crate::commands::run_local(&cmd, &c) {
                    self.set_status(&e, pal().err);
                }
            }
        }
    }

    /// Apre la finestra «Trasferisci file» di una connessione SSH.
    fn open_files(&mut self, c: Option<Connection>) {
        let Some(c) = c.filter(has_files) else { return };
        match crate::gateway::spec_for(&self.store, c.ssh_gateway) {
            Ok(gw) => {
                let cred = self.cred_for(&c).0;
                crate::files::open(self.hwnd, c, cred, gw);
            }
            Err(e) => {
                message_box(self.hwnd, &e, t!("Gateway SSH", "SSH gateway"), MB_ICONWARNING);
            }
        }
    }

    /// Accendi (Wake-on-LAN) le connessioni selezionate.
    fn wake_selected(&mut self) {
        let conns: Vec<Connection> = self.selected_ids().iter().filter_map(|id| self.store.get(*id).cloned()).collect();
        let mut ok = Vec::new();
        let mut errs = Vec::new();
        for c in &conns {
            match crate::commands::wake(c) {
                Ok(to) => ok.push((c.display_name(), to)),
                Err(e) => errs.push(format!("{}: {e}", c.display_name())),
            }
        }
        if !errs.is_empty() {
            self.set_status(&tf!("Wake-on-LAN non riuscito - {}", "Wake-on-LAN failed - {}", errs.join("; ")), pal().err);
        } else if let [(name, to)] = ok.as_slice() {
            self.set_status(&tf!("Wake-on-LAN inviato a {name} ({to}): l'avvio può richiedere qualche minuto.", "Wake-on-LAN sent to {name} ({to}): startup may take a few minutes."), pal().ok);
        } else {
            self.set_status(&tf!("Wake-on-LAN inviato a {} connessioni.", "Wake-on-LAN sent to {} connections.", ok.len()), pal().ok);
        }
    }

    /// Voci del sottomenu "Copia negli appunti" (id da `first`: utente, password, IP, host).
    fn copy_items(first: u16) -> Vec<crate::menu::Item> {
        Self::menu_items(&[
            (first, t!("Nome utente", "Username"), true, false),
            (first + 1, "Password", true, false),
            (first + 2, t!("Indirizzo IP", "IP address"), true, false),
            (first + 3, "Host", true, false),
        ])
    }

    fn tab_menu(&self) {
        use crate::look::COLORS;
        use crate::menu::Item;
        let is_rdp = self.active > 0 && matches!(self.sessions[self.active - 1], Session::Rdp(_));
        let is_vnc = self.active > 0 && matches!(self.sessions[self.active - 1], Session::Vnc(_));
        let persist = match self.sessions.get(self.active.wrapping_sub(1)) {
            Some(Session::Ssh(t)) if t.persist_name().is_some() => Some(t.persist_tool()),
            _ => None,
        };
        let sel = self.sel_tabs();
        let multi = sel.len() > 1;
        // Colore spuntato: quello comune a tutte le schede su cui agisce il menu.
        let mut colors_of = sel.iter().map(|&i| self.tab_colors.get(&self.sessions[i].id()).cloned().unwrap_or_default());
        let first = colors_of.next().unwrap_or_default();
        let cur = if colors_of.all(|c| c == first) { first } else { "\u{0}".to_string() };
        // Colore della connessione (o della cartella), mostrato accanto a "Come la connessione".
        let inherited = (!multi && self.active > 0).then(|| self.store.get(self.sessions[self.active - 1].conn().id)).flatten().and_then(|c| self.conn_color(c));
        let mut colors = vec![{
            let it = Item::new(M_TAB_COLOR, t!("Come la connessione", "Same as connection"), true, cur.is_empty());
            match inherited {
                Some(c) => it.with_swatch(c),
                None => it,
            }
        }];
        colors.push(Item::separator());
        for (i, c) in COLORS.iter().enumerate() {
            colors.push(Item::new(M_TAB_COLOR + 1 + i as u16, c.label(), true, cur == c.key).with_swatch(c.rgb));
        }
        let n = sel.len();
        let any_cad = sel.iter().any(|&i| matches!(self.sessions[i], Session::Rdp(_) | Session::Vnc(_)));
        let (reconnect, close) = if multi {
            (tf!("Riconnetti {n} schede", "Reconnect {n} tabs"), tf!("Chiudi {n} schede", "Close {n} tabs"))
        } else {
            (t!("Riconnetti", "Reconnect").to_string(), t!("Chiudi scheda\tCtrl+F4", "Close tab\tCtrl+F4").to_string())
        };
        // Con più schede selezionate restano attive solo le voci che valgono per tutte; quelle
        // legate a una sola connessione (schermo intero, finestra separata, copia) sono grigie.
        let mut items = Self::menu_items(&[
            (if multi { M_TABS_RECONNECT } else { M_RECONNECT }, reconnect.as_str(), true, false),
            (M_FULLSCREEN, t!("Schermo intero\tCtrl+Shift+Invio", "Full screen\tCtrl+Shift+Enter"), is_rdp && !multi, false),
            (M_DETACH, t!("Apri in una finestra separata", "Open in a separate window"), !multi, false),
            (M_TAB_FILES, t!("Trasferisci file…", "Transfer files…"), !multi && self.active.checked_sub(1).and_then(|i| self.sessions.get(i)).is_some_and(|s| has_files(s.conn())), false),
            (if multi { M_TABS_CAD } else { M_VNC_CAD }, t!("Invia Ctrl+Alt+Canc", "Send Ctrl+Alt+Del"), if multi { any_cad } else { is_vnc || is_rdp }, false),
            (0, "", true, false),
        ]);
        let remote_tab = !multi && self.active.checked_sub(1).and_then(|i| self.sessions.get(i)).is_some_and(|s| s.conn().protocol.is_remote());
        items.push(Item::submenu(t!("Copia negli appunti", "Copy to clipboard"), remote_tab, Self::copy_items(M_TAB_COPY)).with_glyph(glyph::COPY));
        let color_label = if multi { tf!("Colore di {n} schede", "Color of {n} tabs") } else { t!("Colore scheda", "Tab color").to_string() };
        items.push(Item::submenu(&color_label, n > 0, colors).with_glyph(glyph::PALETTE));
        // Risoluzione e scala delle schede RDP selezionate (spunta: valore comune a tutte).
        let views: Vec<crate::rdpview::RdpView> = sel.iter().filter(|&&i| matches!(self.sessions[i], Session::Rdp(_))).map(|&i| self.sessions[i].conn().rdp_view).collect();
        if let Some(v0) = views.first() {
            use crate::rdpview::{auto_resolution, auto_scale, resolution_label, RESOLUTIONS, SCALES};
            let same_res = views.iter().all(|v| v.fixed() == v0.fixed());
            let same_scale = views.iter().all(|v| v.scale == v0.scale);
            let mut res = vec![Item::new(M_RES, auto_resolution(), true, same_res && v0.fixed().is_none()), Item::separator()];
            let mut known = v0.fixed().is_none();
            for (i, (w, h)) in RESOLUTIONS.iter().enumerate() {
                let on = v0.fixed() == Some((*w as i32, *h as i32));
                known |= on;
                res.push(Item::new(M_RES + 1 + i as u16, &resolution_label(*w, *h), true, same_res && on));
            }
            res.push(Item::separator());
            let custom = if same_res && !known { tf!("Personalizzata ({})…", "Custom ({})…", v0.resolution_text()) } else { t!("Personalizzata…", "Custom…").to_string() };
            res.push(Item::new(M_RES_CUSTOM, &custom, true, same_res && !known));
            items.push(Item::submenu(t!("Risoluzione", "Resolution"), true, res).with_glyph(glyph::MONITOR));
            let mut sc = vec![Item::new(M_SCALE, auto_scale(), true, same_scale && v0.scale == 0), Item::separator()];
            for (i, s) in SCALES.iter().enumerate() {
                sc.push(Item::new(M_SCALE + 1 + i as u16, &format!("{s}%"), true, same_scale && v0.scale == *s));
            }
            items.push(Item::submenu(t!("Scala", "Scale"), true, sc).with_glyph(glyph::SEARCH));
        }
        {
            let ids = self.tab_targets();
            let mut ws: Vec<Item> = self
                .store
                .workspaces
                .iter()
                .enumerate()
                .take((M_TAB_WS_NEW - M_TAB_WS_ADD) as usize)
                .map(|(i, w)| Item::new(M_TAB_WS_ADD + i as u16, &w.name, true, !ids.is_empty() && ids.iter().all(|id| w.items.iter().any(|it| it.conn == *id))))
                .collect();
            if !ws.is_empty() {
                ws.push(Item::separator());
            }
            ws.push(Item::new(M_TAB_WS_NEW, t!("Nuovo spazio di lavoro…", "New workspace…"), true, false).with_glyph(glyph::ADD));
            let label = if ids.len() > 1 {
                tf!("Aggiungi {} schede a spazio di lavoro", "Add {} tabs to workspace", ids.len())
            } else {
                t!("Aggiungi a spazio di lavoro", "Add to workspace").to_string()
            };
            items.push(Item::submenu(&label, !ids.is_empty(), ws).with_glyph(glyph::GRID));
        }
        items.extend(Self::menu_items(&[
            (0, "", true, false),
            (M_WS_SAVE, t!("Salva le sessioni aperte come spazio di lavoro…", "Save open sessions as a workspace…"), true, false),
            (0, "", true, false),
            (if multi { M_TABS_CLOSE } else { M_CLOSE_TAB }, close.as_str(), true, false),
            (M_REOPEN_CLOSED, t!("Riapri scheda chiusa\tCtrl+Maiusc+T", "Reopen closed tab\tCtrl+Shift+T"), !self.closed.is_empty(), false),
        ]));
        if let (Some(tool), false) = (persist, multi) {
            // Chiudere la scheda lascia la sessione sul server; questa la termina.
            let label = tf!("Termina la sessione {} e chiudi", "End the {} session and close", tool.tool());
            items.push(Item::new(M_TMUX_KILL, &label, true, false).with_glyph(glyph::DELETE));
        }
        self.popup_items(items);
    }

    /// Cambia risoluzione o scala nelle schede RDP selezionate (solo in quelle schede).
    fn set_tabs_view(&mut self, change: impl Fn(&mut crate::rdpview::RdpView)) {
        let mut done = false;
        for i in self.sel_tabs() {
            if let Session::Rdp(r) = &mut self.sessions[i] {
                let mut v = r.conn().rdp_view;
                change(&mut v);
                r.set_view(v);
                done = true;
            }
        }
        if done {
            self.set_status(
                t!(
                    "Vale per questa scheda finché resta aperta: per renderlo definitivo usa Modifica › Opzioni della connessione.",
                    "Applies to this tab while it stays open: to make it permanent use Edit › Options of the connection."
                ),
                pal().ok,
            );
        }
    }

    fn ask_tabs_resolution(&mut self) {
        let cur = self.sel_tabs().into_iter().find_map(|i| match &self.sessions[i] {
            Session::Rdp(r) => Some(r.conn().rdp_view),
            _ => None,
        });
        let Some(cur) = cur else { return };
        let mut text = cur.fixed().map(|(w, h)| format!("{w}x{h}")).unwrap_or_default();
        loop {
            let Some(t) = dialogs::ask_name(self.hwnd, t!("Risoluzione personalizzata", "Custom resolution"), t!("Larghezza x altezza", "Width x height"), &text) else { return };
            match crate::rdpview::parse_resolution(&t) {
                Some((w, h)) => {
                    return self.set_tabs_view(|v| {
                        v.width = w;
                        v.height = h;
                    });
                }
                None => {
                    message_box(self.hwnd, t!("Scrivi larghezza x altezza, es. 1366x768 (da 640x480 a 8192x8192).", "Enter width x height, e.g. 1366x768 (from 640x480 to 8192x8192)."), "Omnix", MB_ICONWARNING);
                    text = t;
                }
            }
        }
    }

    /// Colore della scheda: quello scelto per la scheda, altrimenti quello della connessione.
    fn tab_color(&self, s: &Session) -> Option<u32> {
        if let Some(c) = self.tab_colors.get(&s.id()).and_then(|k| crate::look::color(k)) {
            return Some(c);
        }
        self.store.get(s.conn().id).and_then(|cn| self.conn_color(cn))
    }

    // ---------------------------------------------------------------- comandi

    fn new_connection(&mut self, proto: Protocol) {
        let mut c = Connection::new(proto);
        c.group = self.selected_folder();
        let title = if proto == Protocol::Local { t!("Nuovo terminale locale", "New local terminal").to_string() } else { tf!("Nuova connessione {}", "New {} connection", proto.label()) };
        let creds = setdlg::cred_choices(&self.store, t!("Utente e password propri", "Own username and password"));
        if let Some((mut c, pw)) = dialogs::edit_connection(self.hwnd, &title, &c, &self.groups(), &creds, &self.store.terminal, &setdlg::op_profile_items(&self.store), &self.gw_choices(), &self.store.credentials, self.auto_profile(&c)) {
            c.id = self.store.alloc_id();
            if let PasswordChange::Set(p) = &pw {
                c.set_password(Some(p));
            }
            self.sel = Some(Key::Conn(c.id));
            self.store.upsert(c);
            self.save();
            self.rebuild_rows();
        }
    }

    fn edit_selected(&mut self) {
        if let Some(Key::Cred(id)) = self.sel {
            self.cred_edit(id);
            return;
        }
        if let Some(Key::Gw(id)) = self.sel {
            self.gw_edit(id);
            return;
        }
        if let Some(Key::Folder(_)) = self.sel {
            self.rename_folder();
            return;
        }
        if let Some(Key::CredFolder(_) | Key::WorkFolder(_)) = self.sel {
            self.sec_rename_folder();
            return;
        }
        let Some(id) = self.selected_conn() else { return };
        let Some(c) = self.store.get(id).cloned() else { return };
        let creds = setdlg::cred_choices(&self.store, t!("Utente e password propri", "Own username and password"));
        if let Some((c, pw)) = dialogs::edit_connection(self.hwnd, &tf!("Modifica - {}", "Edit - {}", c.display_name()), &c, &self.groups(), &creds, &self.store.terminal, &setdlg::op_profile_items(&self.store), &self.gw_choices(), &self.store.credentials, self.auto_profile(&c)) {
            match pw {
                PasswordChange::Set(p) => c.set_password(Some(&p)),
                PasswordChange::Clear => c.set_password(None),
                PasswordChange::Keep => {}
            }
            self.store.upsert(c);
            self.save();
            self.rebuild_rows();
            self.apply_term_styles();
        }
    }

    fn duplicate_selected(&mut self) {
        let Some(id) = self.selected_conn() else { return };
        let Some(new_id) = self.store.duplicate_connection(id) else { return };
        self.sel = Some(Key::Conn(new_id));
        self.save();
        self.rebuild_rows();
    }

    fn delete_selected(&mut self) {
        if let Some(Key::Cred(id)) = self.sel {
            self.cred_delete_selected(id);
            return;
        }
        if let Some(Key::CredFolder(_) | Key::WorkFolder(_)) = self.sel {
            self.sec_delete_folder();
            return;
        }
        if let Some(Key::Gw(id)) = self.sel {
            self.gw_delete(id);
            return;
        }
        if self.is_multi() {
            let ids = self.selected_ids();
            let n = ids.len();
            let synced = ids.iter().filter(|id| self.store.get(**id).is_some_and(|c| c.is_synced())).count();
            let mut msg = tf!("Eliminare le {n} connessioni selezionate e le loro password salvate?", "Delete the {n} selected connections and their saved passwords?");
            if synced > 0 {
                msg.push_str(&tf!(
                    "\n\n{synced} sono VM sincronizzate: verranno importate di nuovo alla prossima sincronizzazione.",
                    "\n\n{synced} are synced VMs: they will be imported again at the next sync."
                ));
            }
            if message_box(self.hwnd, &msg, "Omnix", MB_YESNO | MB_ICONQUESTION) == IDYES {
                for id in ids {
                    self.store.remove(id);
                }
                self.multi.clear();
                self.sel = None;
                self.save();
                self.rebuild_rows();
                self.set_status(&tf!("{n} connessioni eliminate.", "{n} connections deleted."), pal().ok);
            }
            return;
        }
        let Some(id) = self.selected_conn() else { return };
        let Some(c) = self.store.get(id) else { return };
        let again = if c.is_synced() {
            t!(
                "\n\nÈ una VM sincronizzata: verrà importata di nuovo alla prossima sincronizzazione.",
                "\n\nThis is a synced VM: it will be imported again at the next sync."
            )
        } else {
            ""
        };
        let r = message_box(
            self.hwnd,
            &tf!("Eliminare la connessione \"{}\" e la sua password salvata?{again}", "Delete the connection \"{}\" and its saved password?{again}", c.display_name()),
            "Omnix",
            MB_YESNO | MB_ICONQUESTION,
        );
        if r == IDYES {
            let idx = self.sel_index().unwrap_or(0);
            self.store.remove(id);
            self.save();
            self.rebuild_rows();
            self.sel = self.rows.get(idx.min(self.rows.len().saturating_sub(1))).map(|r| r.key.clone());
        }
    }

    fn connect_id(&mut self, id: u64) {
        if let Some(c) = self.store.get(id).cloned() {
            self.open_session(c);
        }
    }

    fn connect_selected(&mut self) {
        if self.is_multi() {
            let ids = self.selected_ids();
            let items = ids.iter().map(|&conn| crate::store::WorkspaceItem { conn, window: None }).collect();
            let n = ids.len();
            self.open_queue(items, 0, tf!("{n} connessioni", "{n} connections"), false);
            return;
        }
        match self.sel.clone() {
            Some(Key::Conn(id) | Key::Fav(id)) => self.connect_id(id),
            Some(Key::Folder(p)) => self.toggle_folder(&p),
            Some(Key::Favs) => self.toggle_folder(FAV_SECTION),
            Some(Key::Works) => self.toggle_folder(WS_SECTION),
            Some(Key::Work(id) | Key::FavWork(id)) => self.open_workspace(id, false),
            Some(Key::Conns) => self.toggle_folder(CONN_SECTION),
            Some(Key::Creds) => self.toggle_folder(CRED_SECTION),
            Some(Key::Cred(id)) => self.cred_edit(id),
            Some(Key::CredFolder(p)) => self.toggle_folder(&Sec::Cred.folder_key(&p)),
            Some(Key::WorkFolder(p)) => self.toggle_folder(&Sec::Ws.folder_key(&p)),
            Some(Key::Gws) => self.toggle_folder(GW_SECTION),
            Some(Key::Gw(id)) => self.gw_edit(id),
            None => {}
        }
    }

    /// Connessione rapida dal campo di ricerca quando nessuna voce corrisponde.
    fn quick_connect(&mut self, text: &str) {
        let Some(c) = Connection::quick(text) else { return };
        self.open_session(c);
    }

    /// Apre una sessione. Se la connessione usa un profilo 1Password, le credenziali vengono
    /// lette in un thread (l'app 1Password può chiedere Windows Hello) e la sessione parte
    /// quando arrivano.
    fn open_session(&mut self, mut c: Connection) {
        if self.nav_peek {
            self.set_peek(false, false);
        }
        if c.protocol == Protocol::Local {
            self.open_with(c, None, Ok(Resolved::default()));
            return;
        }
        let cred = self.cred_for(&c).0;
        c.credential = cred.as_ref().map(|cr| cr.id).unwrap_or(0);
        c.credential_manual = true;
        // SSH con l'utente già noto (profilo o cache dei metadati 1Password): parte subito, la
        // password la legge askpass quando ssh la chiede.
        let quick = c.protocol == Protocol::Ssh && cred.as_ref().is_some_and(|cr| cr.is_ssh_key() || cr.quick_username().is_some());
        match cred {
            Some(cred) if cred.source == CredSource::OnePassword && !quick => {
                self.set_status(&tf!("Recupero credenziali \"{}\" da 1Password…", "Retrieving credentials \"{}\" from 1Password…", cred.name), pal().warn);
                self.ws_cred_pending = true;
                let hwnd = self.hwnd.0 as isize;
                let need_pw = c.protocol != Protocol::Ssh;
                std::thread::spawn(move || {
                    let result = cred.resolve(need_pw);
                    let job = Box::new(CredJob { conn: c, cred, result });
                    unsafe {
                        let _ = PostMessageW(Some(HWND(hwnd as *mut c_void)), WM_CRED_DONE, WPARAM(0), LPARAM(Box::into_raw(job) as isize));
                    }
                });
            }
            Some(cred) => {
                let r = cred.resolve(c.protocol != Protocol::Ssh);
                self.open_with(c, Some(cred), r);
            }
            None => self.open_with(c, None, Ok(Resolved::default())),
        }
    }

    fn open_with(&mut self, mut c: Connection, cred: Option<Credential>, resolved: Result<Resolved, String>) {
        let r = match resolved {
            Ok(r) => r,
            Err(e) => {
                self.set_status(&e, pal().err);
                message_box(self.hwnd, &e, t!("Credenziali", "Credentials"), MB_ICONWARNING);
                return;
            }
        };
        if cred.is_some() {
            self.clear_status();
            if !r.username.is_empty() {
                c.username = r.username.clone();
            }
            if !r.domain.is_empty() {
                c.domain = r.domain.clone();
            }
        }
        if c.id != 0 {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            if let Some(sc) = self.store.connections.iter_mut().find(|x| x.id == c.id) {
                sc.last_used = now;
            }
            let _ = self.store.save();
        }
        // Gateway SSH della connessione (catena risolta adesso; non per il terminale locale).
        let gw = match crate::gateway::spec_for(&self.store, if c.protocol.is_remote() { c.ssh_gateway } else { 0 }) {
            Ok(g) => g,
            Err(e) => {
                self.set_status(&e, pal().err);
                message_box(self.hwnd, &e, t!("Gateway SSH", "SSH gateway"), MB_ICONWARNING);
                return;
            }
        };
        if gw.is_some() && c.protocol == Protocol::Ssh && c.launcher != crate::store::Launcher::Ssh {
            self.set_status(t!("Il gateway SSH vale solo con OpenSSH (ssh.exe): con herdr o un comando personalizzato non viene usato.", "The SSH gateway only works with OpenSSH (ssh.exe): it is not used with herdr or a custom command."), pal().warn);
        }
        // Chiavi SSH di 1Password (connessione e gateway): se l'agent non le offre, lo si dice.
        let mut keys: Vec<String> = gw.as_ref().map(|g| g.agent_keys().to_vec()).unwrap_or_default();
        keys.extend(cred.iter().filter(|cr| c.protocol == Protocol::Ssh && cr.is_ssh_key()).map(|cr| cr.op_public_key.clone()));
        if !keys.is_empty() {
            let hwnd = self.hwnd.0 as isize;
            std::thread::spawn(move || {
                if let Some(p) = keys.iter().find_map(|k| crate::sshagent::key_state(k).problem()) {
                    crate::transfer::post_status(hwnd, p.to_string(), crate::transfer::Kind::Error);
                }
            });
        }
        let sid = self.next_session;
        self.next_session += 1;
        let mut session = match c.protocol {
            Protocol::Rdp => {
                let mut pw = match &cred {
                    Some(_) => r.password.clone().filter(|p| !p.is_empty()),
                    None if c.id != 0 => c.password(),
                    None => None,
                };
                if pw.is_none() {
                    let allow_save = cred.is_none() && c.id != 0;
                    let creds = setdlg::cred_choices(&self.store, t!("Inserisci utente e password", "Enter username and password"));
                    match dialogs::ask_login(self.hwnd, &c, allow_save, &creds, &setdlg::cred_icons(&self.store, &creds.1)) {
                        None => return,
                        Some(dialogs::Login::Profile { id, make_default }) => {
                            if make_default {
                                if let Some(sc) = self.store.connections.iter_mut().find(|x| x.id == c.id) {
                                    sc.credential = id;
                                    sc.credential_manual = true;
                                }
                                self.save();
                                self.invalidate();
                            }
                            // Riparte con il profilo scelto (1Password: in background).
                            let mut c2 = c.clone();
                            c2.credential = id;
                            self.open_session(c2);
                            return;
                        }
                        Some(dialogs::Login::OnePassword { link, make_default }) => {
                            if make_default {
                                // Come scegliere "Elemento 1Password" nelle proprietà.
                                if let Some(sc) = self.store.connections.iter_mut().find(|x| x.id == c.id) {
                                    sc.op_link = Some(link.clone());
                                    sc.credential_manual = false;
                                    sc.credential = 0;
                                }
                                self.save();
                                self.invalidate();
                            }
                            // Riparte con l'elemento scelto (letto da 1Password in background).
                            let mut c2 = c.clone();
                            c2.op_link = Some(link);
                            c2.credential_manual = false;
                            c2.credential = 0;
                            self.open_session(c2);
                            return;
                        }
                        Some(dialogs::Login::Manual { user, password, save, own_default }) => {
                            match user.split_once('\\') {
                                Some((d, u)) => {
                                    c.domain = d.to_string();
                                    c.username = u.to_string();
                                }
                                None => c.username = user,
                            }
                            if save {
                                c.set_password(Some(&password));
                            }
                            if save || own_default {
                                if let Some(sc) = self.store.connections.iter_mut().find(|x| x.id == c.id) {
                                    sc.username = c.username.clone();
                                    sc.domain = c.domain.clone();
                                    if own_default {
                                        // Come "credenziali proprie" nelle proprietà: niente più regole.
                                        sc.credential_manual = true;
                                        sc.credential = 0;
                                        sc.op_link = None;
                                    }
                                }
                                self.save();
                                self.invalidate();
                            }
                            pw = Some(password);
                        }
                    }
                }
                Session::Rdp(RdpSession::new(self.hwnd, sid, c, pw))
            }
            Protocol::Ssh => {
                if let Some(Err(e)) = cred.as_ref().map(|cr| cr.prepare_ssh(&mut c)) {
                    self.set_status(&e, pal().err);
                    message_box(self.hwnd, &e, t!("Credenziali", "Credentials"), MB_ICONWARNING);
                    return;
                }
                let askpass = crate::commands::askpass_for(&c, cred.as_ref());
                let style = self.store.terminal.with(&c.term);
                Session::Ssh(TermSession::new(self.hwnd, sid, c, askpass, style))
            }
            Protocol::Local => {
                let style = self.store.terminal.with(&c.term);
                Session::Ssh(TermSession::new(self.hwnd, sid, c, AskPass::None, style))
            }
            Protocol::Vnc => {
                // La password si chiede solo se il server la vuole (molti VNC non ne hanno).
                let pw = match &cred {
                    Some(_) => r.password.clone().filter(|p| !p.is_empty()),
                    None if c.id != 0 => c.password(),
                    None => None,
                };
                Session::Vnc(crate::vnc::VncSession::new(self.hwnd, sid, c, pw))
            }
        };
        let persist = self.persist_for(session.conn());
        match &mut session {
            Session::Rdp(s) => s.set_gateway(gw),
            Session::Ssh(s) => {
                s.set_gateway(gw);
                s.set_persist(persist);
            }
            Session::Vnc(s) => s.set_gateway(gw),
        }
        self.sessions.push(session);
        let idx = self.sessions.len() - 1;
        self.active = idx + 1;
        self.position_sessions();
        // Avvio dopo il posizionamento: la sessione parte con la dimensione giusta.
        self.sessions[idx].reconnect();
        self.sessions[idx].focus();
        self.invalidate();
    }

    /// Sessione persistente: programma e primo nome libero per la connessione (la seconda
    /// scheda sulla stessa connessione ne ha uno suo, invece di vedere la prima a specchio).
    fn persist_for(&self, c: &Connection) -> Option<(crate::store::Persist, String)> {
        if c.persist.is_none() || c.protocol != Protocol::Ssh || c.launcher != crate::store::Launcher::Ssh {
            return None;
        }
        let used: Vec<String> = self
            .sessions
            .iter()
            .chain(self.external.iter().map(|e| &e.session))
            .filter_map(|s| match s {
                Session::Ssh(t) => t.persist_name().map(str::to_string),
                _ => None,
            })
            .collect();
        (1..).map(|i| crate::term::persist_session_name(c, i)).find(|n| !used.contains(n)).map(|n| (c.persist, n))
    }

    // ---------------------------------------------------------------- spazi di lavoro

    // ---------------------------------------------------------------- selezione multipla e credenziali

    fn is_multi(&self) -> bool {
        self.multi.len() > 1
    }

    /// Connessioni su cui agiscono i comandi: la selezione multipla (nell'ordine dell'albero)
    /// oppure quella selezionata.
    fn selected_ids(&self) -> Vec<u64> {
        if !self.is_multi() {
            return self.selected_conn().into_iter().collect();
        }
        // Prima l'ordine dell'albero Connessioni, poi quelle visibili solo nei Preferiti.
        let mut v: Vec<u64> = Vec::new();
        for fav in [false, true] {
            for r in &self.rows {
                let id = match r.key {
                    Key::Conn(id) if !fav => id,
                    Key::Fav(id) if fav => id,
                    _ => continue,
                };
                if self.multi.contains(&id) && !v.contains(&id) {
                    v.push(id);
                }
            }
        }
        // Selezionate ma in cartelle chiuse.
        let mut rest: Vec<u64> = self.multi.iter().filter(|id| !v.contains(id)).copied().collect();
        rest.sort();
        v.extend(rest);
        v
    }

    /// Selezione multipla: le connessioni tra le righe `a` e `b` (comprese).
    fn select_range(&mut self, a: usize, b: usize) {
        let (lo, hi) = (a.min(b), a.max(b).min(self.rows.len().saturating_sub(1)));
        self.multi = self.rows[lo..=hi].iter().filter_map(|r| match r.key {
            Key::Conn(id) | Key::Fav(id) => Some(id),
            _ => None,
        }).collect();
        if self.multi.len() < 2 {
            self.multi.clear();
        }
    }

    /// Selezione multipla: le credenziali tra le righe `a` e `b` (comprese).
    fn select_cred_range(&mut self, a: usize, b: usize) {
        let (lo, hi) = (a.min(b), a.max(b).min(self.rows.len().saturating_sub(1)));
        self.multi.clear();
        self.multi_cred = self.rows[lo..=hi].iter().filter_map(|r| match r.key {
            Key::Cred(id) => Some(id),
            _ => None,
        }).collect();
        if self.multi_cred.len() < 2 {
            self.multi_cred.clear();
        }
    }

    /// Connessioni coinvolte trascinando la connessione `id` (la selezione, se ne fa parte).
    fn drag_ids(&self, id: u64) -> Vec<u64> {
        if self.is_multi() && self.multi.contains(&id) {
            self.selected_ids()
        } else {
            vec![id]
        }
    }

    /// Imposta la credenziale `cid` (0 = automatica) sulle connessioni date.
    fn assign_credential(&mut self, cid: u64, ids: Vec<u64>) {
        if ids.is_empty() {
            return;
        }
        let name = if cid == 0 { t!("Automatica", "Automatic").to_string() } else { self.store.credential(cid).map(|c| c.name.clone()).unwrap_or_default() };
        let n = ids.len();
        if n > 1 {
            let q = tf!("Impostare la credenziale «{name}» su {n} connessioni?", "Set the credential \"{name}\" on {n} connections?");
            if message_box(self.hwnd, &q, t!("Credenziale", "Credential"), MB_YESNO | MB_ICONQUESTION) != IDYES {
                return;
            }
        }
        for c in self.store.connections.iter_mut().filter(|c| ids.contains(&c.id)) {
            c.credential = cid;
            c.credential_manual = cid != 0;
        }
        self.save();
        self.rebuild_rows();
        let msg = if n == 1 {
            let cn = self.store.get(ids[0]).map(|c| c.display_name()).unwrap_or_default();
            tf!("Credenziale «{name}» impostata su {cn}.", "Credential \"{name}\" set on {cn}.")
        } else {
            tf!("Credenziale «{name}» impostata su {n} connessioni.", "Credential \"{name}\" set on {n} connections.")
        };
        self.set_status(&msg, pal().ok);
    }

    /// Connessioni dentro una cartella (sottocartelle comprese).
    fn conns_in_folder(&self, path: &str) -> Vec<u64> {
        self.store
            .connections
            .iter()
            .filter(|c| {
                let g = norm_group(&c.group);
                g == path || g.starts_with(&format!("{path}/"))
            })
            .map(|c| c.id)
            .collect()
    }

    /// Fa passare le connessioni date dal gateway `gid` (0 = collegamento diretto).
    fn assign_gateway(&mut self, gid: u64, ids: Vec<u64>) {
        if ids.is_empty() {
            return;
        }
        let name = if gid == 0 { t!("nessuno", "none").to_string() } else { self.store.gateway(gid).map(|g| g.name.clone()).unwrap_or_default() };
        let n = ids.len();
        if n > 1 {
            let q = if gid == 0 {
                tf!("Far collegare direttamente (senza gateway) {n} connessioni?", "Make {n} connections connect directly (no gateway)?")
            } else {
                tf!("Far passare {n} connessioni dal gateway SSH «{name}»?", "Route {n} connections through the SSH gateway \"{name}\"?")
            };
            if message_box(self.hwnd, &q, t!("Gateway SSH", "SSH gateway"), MB_YESNO | MB_ICONQUESTION) != IDYES {
                return;
            }
        }
        for c in self.store.connections.iter_mut().filter(|c| ids.contains(&c.id)) {
            c.ssh_gateway = gid;
        }
        self.save();
        self.rebuild_rows();
        let msg = match (gid, n) {
            (0, 1) => t!("La connessione si collega direttamente.", "The connection connects directly.").to_string(),
            (0, _) => tf!("{n} connessioni si collegano direttamente.", "{n} connections connect directly."),
            (_, 1) => tf!("La connessione passa dal gateway SSH «{name}» (dalla prossima apertura).", "The connection goes through the SSH gateway \"{name}\" (from the next connection)."),
            _ => tf!("{n} connessioni passano dal gateway SSH «{name}» (dalla prossima apertura).", "{n} connections go through the SSH gateway \"{name}\" (from the next connection)."),
        };
        self.set_status(&msg, pal().ok);
    }

    fn gw_edit(&mut self, id: u64) {
        if setdlg::edit_gateway_id(self.hwnd, &mut self.store, id) {
            self.save();
            self.rebuild_rows();
        }
    }

    fn gw_delete(&mut self, id: u64) {
        if setdlg::delete_gateway(self.hwnd, &mut self.store, id) {
            self.sel = None;
            self.save();
            self.rebuild_rows();
        }
    }

    /// Scelte per il campo "Gateway SSH" dell'editor di connessione.
    fn gw_choices(&self) -> (Vec<String>, Vec<u64>) {
        let mut names = vec![t!("Nessuno (collegamento diretto)", "None (direct connection)").to_string()];
        let mut ids = vec![0];
        let mut list: Vec<&crate::store::Gateway> = self.store.gateways.iter().collect();
        list.sort_by_key(|g| g.name.to_lowercase());
        for g in list {
            names.push(format!("{}  ({})", g.name, g.address()));
            ids.push(g.id);
        }
        (names, ids)
    }

    // ---------------------------------------------------------------- cartelle

    /// La cartella esiste: contiene connessioni (anche in sottocartelle) o è stata creata a mano.
    fn folder_exists(&self, path: &str) -> bool {
        let inside = |g: &str| {
            let g = norm_group(g);
            g == path || g.starts_with(&format!("{path}/"))
        };
        self.store.connections.iter().any(|c| inside(&c.group)) || self.store.folder_list.iter().any(|f| inside(f))
    }

    /// Nome di cartella valido (niente "/", che separa i livelli).
    fn ask_folder_name(&self, title: &str, initial: &str) -> Option<String> {
        loop {
            let name = dialogs::ask_name(self.hwnd, title, t!("Nome", "Name"), initial)?;
            if name.contains('/') {
                message_box(self.hwnd, t!("Il nome non può contenere «/».", "The name cannot contain \"/\"."), "Omnix", MB_ICONWARNING);
                continue;
            }
            return Some(name);
        }
    }

    /// Nuova cartella dentro quella selezionata (o della connessione selezionata), altrimenti
    /// nella radice. Resta anche vuota.
    fn new_folder(&mut self) {
        let parent = match &self.sel {
            Some(Key::Folder(p)) => p.clone(),
            Some(Key::Conn(id)) => self.store.get(*id).map(|c| norm_group(&c.group)).unwrap_or_default(),
            _ => String::new(),
        };
        let title = if parent.is_empty() { t!("Nuova cartella", "New folder").to_string() } else { tf!("Nuova cartella in {}", "New folder in {}", parent.replace('/', " › ")) };
        let Some(name) = self.ask_folder_name(&title, "") else { return };
        let path = if parent.is_empty() { name.clone() } else { format!("{parent}/{name}") };
        match self.store.create_folder(&parent, &name) {
            Err(e) => self.set_status(&e, pal().warn),
            Ok(_) => {
                self.save();
                self.set_status(&tf!("Cartella «{name}» creata: trascinaci dentro le connessioni.", "Folder \"{name}\" created: drag connections into it."), pal().ok);
            }
        }
        // La nuova cartella va mostrata (e selezionata).
        self.collapsed.remove(CONN_SECTION);
        let mut acc = String::new();
        for part in parent.split('/').filter(|p| !p.is_empty()) {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(part);
            self.collapsed.remove(&acc);
        }
        self.multi.clear();
        self.sel = Some(Key::Folder(path));
        self.dash_scroll = 0.0;
        self.rebuild_rows();
        if let Some(i) = self.sel_index() {
            self.ensure_visible(i);
        }
    }

    fn rename_folder(&mut self) {
        let Some(Key::Folder(path)) = self.sel.clone() else { return };
        let old = crate::tree::folder_name(&path).to_string();
        let Some(name) = self.ask_folder_name(t!("Rinomina cartella", "Rename folder"), &old) else { return };
        if name == old {
            return;
        }
        let new_path = match self.store.rename_folder(&path, &name) {
            Ok(p) => p,
            Err(e) => return self.set_status(&e, pal().warn),
        };
        let inside = |g: &str| g == path || g.starts_with(&format!("{path}/"));
        for g in self.collapsed.iter().filter(|g| inside(g)).cloned().collect::<Vec<_>>() {
            self.collapsed.remove(&g);
            self.collapsed.insert(format!("{new_path}{}", &g[path.len()..]));
        }
        self.sel = Some(Key::Folder(new_path));
        self.save();
        self.rebuild_rows();
    }

    /// Elimina una cartella. Se contiene connessioni si sceglie: spostarle nella cartella
    /// superiore (predefinito) oppure eliminare tutto.
    fn delete_folder(&mut self) {
        let Some(Key::Folder(path)) = self.sel.clone() else { return };
        let name = crate::tree::folder_name(&path).to_string();
        let parent = parent_folder(&path).to_string();
        let ids = self.store.connections_in(&path);
        let n = ids.len();
        let synced = ids.iter().filter(|id| self.store.get(**id).is_some_and(|c| c.is_synced())).count();
        let mut mode = crate::tree::DeleteMode::All;
        if n > 0 {
            const MOVE_UP: i32 = 1001;
            const DELETE_ALL: i32 = 1002;
            let up = if parent.is_empty() { t!("radice", "root").to_string() } else { format!("«{}»", parent.rsplit('/').next().unwrap_or(&parent)) };
            let mut text = tf!(
                "La cartella «{name}» contiene {n} connessioni (sottocartelle comprese).\n\nPuoi spostarle nella cartella superiore ({up}) ed eliminare solo la cartella, oppure eliminare tutto.",
                "The folder \"{name}\" contains {n} connections (subfolders included).\n\nYou can move them to the parent folder ({up}) and delete only the folder, or delete everything."
            );
            if synced > 0 {
                text.push_str(&tf!(
                    "\n\n{synced} sono VM sincronizzate: la loro cartella la decide la sincronizzazione, quindi non si spostano.",
                    "\n\n{synced} are synced VMs: their folder is set by the sync, so they are not moved."
                ));
            }
            let move_label = tf!("Sposta in {up}", "Move to {up}");
            let del_label = tf!("Elimina tutto ({n})", "Delete everything ({n})");
            let r = crate::form::choice(
                self.hwnd,
                &text,
                t!("Elimina cartella", "Delete folder"),
                MB_ICONQUESTION,
                &[(MOVE_UP, &move_label), (DELETE_ALL, &del_label), (IDCANCEL.0, t!("Annulla", "Cancel"))],
            );
            match r {
                MOVE_UP => {
                    let d = self.store.delete_folder(&path, crate::tree::DeleteMode::MoveUp);
                    let moved = d.moved;
                    let msg = if synced > 0 {
                        tf!(
                            "{moved} connessioni spostate in {up}; la cartella resta per le {synced} VM sincronizzate.",
                            "{moved} connections moved to {up}; the folder stays for the {synced} synced VMs."
                        )
                    } else {
                        tf!("Cartella «{name}» eliminata: {moved} connessioni spostate in {up}.", "Folder \"{name}\" deleted: {moved} connections moved to {up}.")
                    };
                    self.sel = if parent.is_empty() { Some(Key::Conns) } else { Some(Key::Folder(parent.clone())) };
                    self.save();
                    self.rebuild_rows();
                    self.set_status(&msg, if synced > 0 { pal().warn } else { pal().ok });
                    return;
                }
                DELETE_ALL => {
                    let mut q = tf!(
                        "Eliminare definitivamente la cartella «{name}» con {n} connessioni e le loro password salvate?",
                        "Permanently delete the folder \"{name}\" with {n} connections and their saved passwords?"
                    );
                    if synced > 0 {
                        q.push_str(&tf!(
                            "\n\n{synced} sono VM sincronizzate: torneranno alla prossima sincronizzazione.",
                            "\n\n{synced} are synced VMs: they will come back at the next sync."
                        ));
                    }
                    if message_box(self.hwnd, &q, t!("Elimina tutto", "Delete everything"), MB_YESNO | MB_ICONWARNING) != IDYES {
                        return;
                    }
                    self.multi.clear();
                    mode = crate::tree::DeleteMode::All;
                }
                _ => return,
            }
        }
        self.store.delete_folder(&path, mode);
        self.sel = if parent.is_empty() { Some(Key::Conns) } else { Some(Key::Folder(parent)) };
        self.save();
        self.rebuild_rows();
        let msg = if n > 0 {
            tf!("Cartella «{name}» eliminata con {n} connessioni.", "Folder \"{name}\" deleted with {n} connections.")
        } else {
            tf!("Cartella «{name}» eliminata.", "Folder \"{name}\" deleted.")
        };
        self.set_status(&msg, pal().ok);
    }

    /// Descrizione di una o più connessioni (vuota = nessuna).
    fn edit_description(&mut self) {
        let ids = self.selected_ids();
        if ids.is_empty() {
            return;
        }
        let descs: Vec<String> = ids.iter().filter_map(|id| self.store.get(*id)).map(|c| c.description.clone()).collect();
        // Valore iniziale: quello comune a tutte, altrimenti vuoto.
        let initial = if descs.iter().all(|d| *d == descs[0]) { descs[0].clone() } else { String::new() };
        let title = if ids.len() == 1 {
            tf!("Descrizione - {}", "Description - {}", self.store.get(ids[0]).map(|c| c.display_name()).unwrap_or_default())
        } else {
            tf!("Descrizione di {} connessioni", "Description of {} connections", ids.len())
        };
        let note = t!(
            "Mostrata accanto al nome nel pannello (es. HO-DC11 - Datacenter Milano) e usata dalle ricerche. Vuota = nessuna. La sincronizzazione delle VM non la cambia.",
            "Shown next to the name in the panel (e.g. HO-DC11 - Milan datacenter) and used by searches. Empty = none. The VM sync does not change it."
        );
        let Some(d) = dialogs::ask_text(self.hwnd, &title, t!("Descrizione", "Description"), &initial, true, note) else { return };
        for c in self.store.connections.iter_mut().filter(|c| ids.contains(&c.id)) {
            c.description = d.clone();
        }
        self.save();
        self.rebuild_rows();
    }

    /// Connessioni che usano la credenziale: scelta a mano o assegnata da una regola (come la
    /// pagina della credenziale).
    fn cred_usage(&self, id: u64) -> usize {
        self.store
            .connections
            .iter()
            .filter(|cn| if cn.credential_manual { cn.credential == id } else { cn.op_link.is_none() && self.store.effective_credential(cn).0 == id })
            .count()
    }

    fn cred_edit(&mut self, id: u64) {
        if setdlg::edit_credential_id(self.hwnd, &mut self.store, id) {
            self.save();
            self.rebuild_rows();
        }
    }

    /// Copia del profilo (anche la password salvata nel Credential Manager), selezionata.
    fn cred_duplicate(&mut self, id: u64) {
        let Some(src) = self.store.credential(id).cloned() else { return };
        let mut c = src.clone();
        c.id = self.store.alloc_id();
        c.name = tf!("{} (copia)", "{} (copy)", src.name);
        if let Some(pw) = src.local_password() {
            c.set_local_password(Some(&pw));
        }
        let new_id = c.id;
        // Subito sotto l'originale, nell'ordine del pannello.
        let at = self.store.credentials.iter().position(|x| x.id == id).map(|p| p + 1).unwrap_or(self.store.credentials.len());
        self.store.credentials.insert(at, c);
        self.save();
        self.collapsed.remove(CRED_SECTION);
        self.multi.clear();
        self.sel = Some(Key::Cred(new_id));
        self.rebuild_rows();
        if let Some(i) = self.sel_index() {
            self.ensure_visible(i);
        }
        self.set_status(&tf!("Profilo «{}» duplicato.", "Profile \"{}\" duplicated.", src.name), pal().ok);
        self.invalidate();
    }

    /// Nome del profilo o nome utente negli appunti. Un profilo 1Password senza utente lo legge
    /// dall'elemento.
    fn cred_copy(&mut self, id: u64, user: bool) {
        let Some(c) = self.store.credential(id).cloned() else { return };
        if !user {
            self.copy_text(&c.name, &tf!("Nome «{}» copiato negli appunti.", "Name \"{}\" copied to clipboard.", c.name), false);
            return;
        }
        let name = if c.username.is_empty() && c.source == CredSource::OnePassword {
            match setdlg::with_wait_cursor(|| c.resolve(false)) {
                Ok(r) => r.username,
                Err(e) => {
                    self.set_status(&e, pal().err);
                    return;
                }
            }
        } else {
            c.username.clone()
        };
        let full = if c.domain.is_empty() || name.contains('\\') || name.contains('@') { name } else { format!("{}\\{}", c.domain, name) };
        if full.is_empty() {
            self.set_status(t!("Il profilo non ha un nome utente.", "The profile has no username."), pal().warn);
            return;
        }
        self.copy_text(&full, &tf!("Utente di «{}» copiato negli appunti.", "Username of \"{}\" copied to clipboard.", c.name), false);
    }

    /// Elimina la selezione multipla di credenziali se `id` ne fa parte, altrimenti solo `id`.
    fn cred_delete_selected(&mut self, id: u64) {
        if !(self.multi_cred.len() > 1 && self.multi_cred.contains(&id)) {
            self.cred_delete(id);
            return;
        }
        // Nell'ordine del pannello.
        let ids: Vec<u64> = self.rows.iter().filter_map(|r| match r.key {
            Key::Cred(c) if self.multi_cred.contains(&c) => Some(c),
            _ => None,
        }).collect();
        if setdlg::delete_credentials(self.hwnd, &mut self.store, &ids) {
            self.multi_cred.clear();
            self.sel = None;
            self.save();
            self.rebuild_rows();
            self.set_status(&tf!("{} credenziali eliminate.", "{} credentials deleted.", ids.len()), pal().ok);
        }
    }

    /// Sposta la selezione multipla di credenziali nella cartella `folder` ("" = fuori).
    fn cred_move_many(&mut self, folder: String) {
        let n = self.multi_cred.len();
        for c in self.store.credentials.iter_mut().filter(|c| self.multi_cred.contains(&c.id)) {
            c.folder = folder.clone();
        }
        self.save();
        self.set_status(
            &if folder.is_empty() {
                tf!("{n} credenziali spostate fuori dalle cartelle.", "{n} credentials moved out of folders.")
            } else {
                tf!("{n} credenziali spostate in «{}».", "{n} credentials moved to \"{}\".", folder.replace('/', " › "))
            },
            pal().ok,
        );
        let key = self.sel.clone().unwrap_or(Key::Creds);
        self.reveal_in(Sec::Cred, key, &folder);
    }

    fn cred_delete(&mut self, id: u64) {
        if setdlg::delete_credential(self.hwnd, &mut self.store, id) {
            self.sel = None;
            self.save();
            self.rebuild_rows();
        }
    }


    fn has_open_sessions(&self) -> bool {
        self.sessions.iter().chain(self.external.iter().map(|e| &e.session)).any(|s| s.conn().id != 0)
    }

    /// Connessioni salvate aperte adesso: prima le schede (in ordine), poi le finestre separate
    /// con la loro posizione; scheda attiva. Le connessioni rapide (non salvate) sono escluse.
    fn current_items(&self) -> (Vec<crate::store::WorkspaceItem>, u64) {
        use crate::store::WorkspaceItem;
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        for s in &self.sessions {
            let id = s.conn().id;
            if id != 0 && self.store.get(id).is_some() && seen.insert(id) {
                items.push(WorkspaceItem { conn: id, window: None });
            }
        }
        for e in &self.external {
            let id = e.session.conn().id;
            if id != 0 && self.store.get(id).is_some() && seen.insert(id) {
                let mut r = RECT::default();
                let window = unsafe { GetWindowRect(e.frame, &mut r) }.is_ok().then(|| [r.left, r.top, r.right - r.left, r.bottom - r.top]);
                items.push(WorkspaceItem { conn: id, window });
            }
        }
        let active = if self.active > 0 && self.active <= self.sessions.len() { self.sessions[self.active - 1].conn().id } else { 0 };
        (items, active)
    }

    fn open_conn_ids(&self) -> HashSet<u64> {
        self.sessions.iter().chain(self.external.iter().map(|e| &e.session)).map(|s| s.conn().id).collect()
    }

    /// Spazio di lavoro per id (anche "Ultima sessione").
    fn ws_get(&self, id: u64) -> Option<crate::store::Workspace> {
        if id == LAST_WS {
            return (!self.store.ui.last_session.is_empty()).then(|| crate::store::Workspace {
                id,
                name: t!("Ultima sessione", "Last session").into(),
                items: self.store.ui.last_session.clone(),
                active: self.store.ui.last_active,
                folder: String::new(),
                last_used: 0,
                favorite: false,
            });
        }
        self.store.workspaces.iter().find(|w| w.id == id).cloned()
    }

    fn selected_ws(&self) -> Option<u64> {
        match self.sel {
            Some(Key::Work(id) | Key::FavWork(id)) if id != LAST_WS => Some(id),
            _ => None,
        }
    }

    /// Nuovo spazio di lavoro con le connessioni date (chiede il nome).
    fn ws_save_new(&mut self, items: Vec<crate::store::WorkspaceItem>, active: u64) {
        if items.is_empty() {
            self.set_status(
                t!("Nessuna sessione aperta da salvare (le connessioni rapide, non salvate, non contano).", "No open sessions to save (quick connections, which are not saved, do not count)."),
                pal().warn,
            );
            return;
        }
        let Some(name) = dialogs::ask_name(self.hwnd, t!("Nuovo spazio di lavoro", "New workspace"), t!("Nome", "Name"), "") else { return };
        let id = self.store.workspaces.iter().map(|w| w.id).max().unwrap_or(0) + 1;
        let n = items.len();
        let folder = self.selected_sec_folder(Sec::Ws);
        self.store.workspaces.push(crate::store::Workspace { id, name: name.clone(), items, active, last_used: 0, favorite: false, folder: folder.clone() });
        self.save();
        self.reveal_in(Sec::Ws, Key::Work(id), &folder);
        self.set_status(&tf!("Spazio di lavoro «{name}» salvato ({n} connessioni).", "Workspace \"{name}\" saved ({n} connections)."), pal().ok);
    }

    fn ws_update(&mut self) {
        let Some(id) = self.selected_ws() else { return };
        let (items, active) = self.current_items();
        if items.is_empty() {
            self.set_status(t!("Nessuna sessione aperta.", "No open sessions."), pal().warn);
            return;
        }
        let Some(w) = self.store.workspaces.iter().find(|w| w.id == id) else { return };
        let q = tf!(
            "Sostituire le {} connessioni di «{}» con le {} sessioni aperte adesso?",
            "Replace the {} connections of \"{}\" with the {} sessions open now?",
            w.items.len(),
            w.name,
            items.len()
        );
        if message_box(self.hwnd, &q, t!("Spazio di lavoro", "Workspace"), MB_YESNO | MB_ICONQUESTION) != IDYES {
            return;
        }
        if let Some(w) = self.store.workspaces.iter_mut().find(|w| w.id == id) {
            w.items = items;
            w.active = active;
        }
        self.save();
        self.rebuild_rows();
        self.set_status(t!("Spazio di lavoro aggiornato.", "Workspace updated."), pal().ok);
    }

    fn ws_rename(&mut self) {
        let Some(id) = self.selected_ws() else { return };
        let Some(old) = self.store.workspaces.iter().find(|w| w.id == id).map(|w| w.name.clone()) else { return };
        let Some(name) = dialogs::ask_name(self.hwnd, t!("Rinomina spazio di lavoro", "Rename workspace"), t!("Nome", "Name"), &old) else { return };
        if let Some(w) = self.store.workspaces.iter_mut().find(|w| w.id == id) {
            w.name = name;
        }
        self.save();
        self.rebuild_rows();
    }

    fn ws_delete(&mut self) {
        let Some(id) = self.selected_ws() else { return };
        let Some(name) = self.store.workspaces.iter().find(|w| w.id == id).map(|w| w.name.clone()) else { return };
        let q = tf!(
            "Eliminare lo spazio di lavoro «{name}»? Le connessioni restano.",
            "Delete the workspace \"{name}\"? The connections are kept."
        );
        if message_box(self.hwnd, &q, t!("Spazio di lavoro", "Workspace"), MB_YESNO | MB_ICONQUESTION) != IDYES {
            return;
        }
        self.store.workspaces.retain(|w| w.id != id);
        self.sel = None;
        self.save();
        self.rebuild_rows();
    }

    /// Aggiunge (o toglie, se c'è già) la connessione selezionata allo spazio di lavoro `idx`.
    fn ws_toggle_conn(&mut self, idx: usize) {
        let ids = self.selected_ids();
        self.ws_toggle_ids(idx, ids);
    }

    /// Ctrl+clic su una scheda: la aggiunge o la toglie dalla selezione. La prima volta entra
    /// anche la scheda attiva, come nei browser.
    fn toggle_tab_sel(&mut self, i: usize) {
        let Some(sid) = self.sessions.get(i).map(|s| s.id()) else { return };
        if self.tab_sel.is_empty() {
            if let Some(a) = self.active.checked_sub(1).and_then(|a| self.sessions.get(a)) {
                self.tab_sel.insert(a.id());
            }
        }
        if !self.tab_sel.remove(&sid) {
            self.tab_sel.insert(sid);
        }
        self.tab_sel.retain(|id| self.sessions.iter().any(|s| s.id() == *id));
        let n = self.tab_sel.len();
        if n > 1 {
            self.set_status(
                &tf!(
                    "{n} schede selezionate: clic destro su una di esse › Aggiungi a spazio di lavoro.",
                    "{n} tabs selected: right-click one of them › Add to workspace."
                ),
                pal().accent,
            );
        }
        self.invalidate();
    }

    /// Connessioni delle schede su cui agisce il menu: quelle selezionate con Ctrl+clic,
    /// altrimenti la scheda attiva. Le connessioni rapide (non salvate) non contano.
    fn tab_targets(&self) -> Vec<u64> {
        let mut out = Vec::new();
        for (i, s) in self.sessions.iter().enumerate() {
            let picked = if self.tab_sel.is_empty() { self.active == i + 1 } else { self.tab_sel.contains(&s.id()) };
            let id = s.conn().id;
            if picked && id != 0 && self.store.get(id).is_some() && !out.contains(&id) {
                out.push(id);
            }
        }
        out
    }

    /// Indici (in `sessions`, in ordine) delle schede su cui agisce il menu: quelle
    /// selezionate con Ctrl+clic, altrimenti la scheda attiva.
    fn sel_tabs(&self) -> Vec<usize> {
        (0..self.sessions.len())
            .filter(|&i| if self.tab_sel.is_empty() { self.active == i + 1 } else { self.tab_sel.contains(&self.sessions[i].id()) })
            .collect()
    }

    fn ws_toggle_ids(&mut self, idx: usize, ids: Vec<u64>) {
        if ids.is_empty() {
            return;
        }
        let Some(w) = self.store.workspaces.get_mut(idx) else { return };
        let name = w.name.clone();
        let n = ids.len();
        let msg = if ids.iter().all(|id| w.items.iter().any(|i| i.conn == *id)) {
            w.items.retain(|i| !ids.contains(&i.conn));
            if n == 1 { tf!("Connessione tolta da «{name}».", "Connection removed from \"{name}\".") } else { tf!("{n} connessioni tolte da «{name}».", "{n} connections removed from \"{name}\".") }
        } else {
            for id in &ids {
                if !w.items.iter().any(|i| i.conn == *id) {
                    w.items.push(crate::store::WorkspaceItem { conn: *id, window: None });
                }
            }
            if n == 1 { tf!("Connessione aggiunta a «{name}».", "Connection added to \"{name}\".") } else { tf!("{n} connessioni aggiunte a «{name}».", "{n} connections added to \"{name}\".") }
        };
        self.save();
        self.rebuild_rows();
        self.set_status(&msg, pal().ok);
    }

    /// Apre tutte le connessioni di uno spazio di lavoro, una alla volta (quelle già aperte
    /// non si duplicano). `close_others`: prima chiude le sessioni che non ne fanno parte.
    fn open_workspace(&mut self, id: u64, close_others: bool) {
        let Some(ws) = self.ws_get(id) else { return };
        if !self.ws_queue.is_empty() || self.ws_wait.is_some() {
            self.set_status(t!("Apertura di uno spazio di lavoro già in corso.", "A workspace is already opening."), pal().warn);
            return;
        }
        let want: HashSet<u64> = ws.items.iter().map(|i| i.conn).filter(|c| self.store.get(*c).is_some()).collect();
        if want.is_empty() {
            self.set_status(&tf!("Lo spazio di lavoro «{}» non ha connessioni.", "The workspace \"{}\" has no connections.", ws.name), pal().warn);
            return;
        }
        if close_others {
            let tabs: Vec<usize> = (0..self.sessions.len()).filter(|&i| !want.contains(&self.sessions[i].conn().id)).collect();
            let frames: Vec<HWND> = self.external.iter().filter(|e| !want.contains(&e.session.conn().id)).map(|e| e.frame).collect();
            let n = tabs.len() + frames.len();
            if n > 0 {
                let q = tf!(
                    "Chiudere le {n} sessioni che non fanno parte di «{}»?",
                    "Close the {n} sessions that are not part of \"{}\"?",
                    ws.name
                );
                if message_box(self.hwnd, &q, t!("Spazio di lavoro", "Workspace"), MB_YESNO | MB_ICONQUESTION) != IDYES {
                    return;
                }
                for i in tabs.into_iter().rev() {
                    self.close_tab(i);
                }
                for f in frames {
                    self.close_external(f);
                }
            }
        }
        if id != LAST_WS {
            if let Some(w) = self.store.workspaces.iter_mut().find(|w| w.id == id) {
                w.last_used = now_secs();
            }
            self.save();
        }
        let items = ws.items.into_iter().filter(|it| want.contains(&it.conn)).collect();
        self.open_queue(items, ws.active, ws.name, true);
    }

    /// Apre in sequenza le connessioni date (quelle già aperte si saltano).
    fn open_queue(&mut self, items: Vec<crate::store::WorkspaceItem>, focus: u64, name: String, is_ws: bool) {
        if !self.ws_queue.is_empty() || self.ws_wait.is_some() {
            self.set_status(t!("Apertura di più connessioni già in corso.", "Several connections are already opening."), pal().warn);
            return;
        }
        let open = self.open_conn_ids();
        self.ws_queue = items.into_iter().filter(|it| self.store.get(it.conn).is_some() && !open.contains(&it.conn)).collect();
        self.ws_focus = focus;
        self.ws_name = name;
        self.ws_is_ws = is_ws;
        self.ws_next();
    }

    /// Apre la prossima connessione dello spazio di lavoro in apertura.
    fn ws_next(&mut self) {
        let Some(it) = self.ws_queue.pop_front() else {
            self.ws_done();
            return;
        };
        let Some(c) = self.store.get(it.conn).cloned() else {
            self.ws_next();
            return;
        };
        if self.open_conn_ids().contains(&it.conn) {
            self.ws_next();
            return;
        }
        let left = self.ws_queue.len();
        if self.ws_is_ws {
            self.set_status(&tf!("Spazio di lavoro «{}»: apertura di {} (ne restano {left})…", "Workspace \"{}\": opening {} ({left} left)…", self.ws_name, c.display_name()), pal().warn);
        } else {
            self.set_status(&tf!("Apertura di {} (ne restano {left})…", "Opening {} ({left} left)…", c.display_name()), pal().warn);
        }
        self.ws_wait = Some(it);
        self.ws_n0 = self.sessions.len();
        self.ws_cred_pending = false;
        self.open_session(c);
        if !self.ws_cred_pending {
            self.ws_opened();
        }
    }

    /// La connessione in apertura è partita (o è stata annullata): finestra separata se serve,
    /// poi la prossima.
    fn ws_opened(&mut self) {
        let Some(it) = self.ws_wait.take() else { return };
        self.ws_cred_pending = false;
        if self.sessions.len() > self.ws_n0 {
            if let Some(r) = it.window {
                let i = self.sessions.len() - 1;
                self.detach(i, None);
                let rc = RECT { left: r[0], top: r[1], right: r[0] + r[2], bottom: r[1] + r[3] };
                unsafe {
                    // Solo se quella posizione è ancora su uno schermo collegato.
                    if !MonitorFromRect(&rc, MONITOR_DEFAULTTONULL).is_invalid() {
                        if let Some(e) = self.external.last() {
                            let _ = SetWindowPos(e.frame, None, r[0], r[1], r[2], r[3], SWP_NOZORDER);
                        }
                    }
                }
            }
        }
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_WS, 250, None);
        }
    }

    fn ws_done(&mut self) {
        if self.ws_focus != 0 {
            if let Some(i) = self.sessions.iter().position(|s| s.conn().id == self.ws_focus) {
                self.select_tab(i + 1);
            }
        }
        if self.ws_is_ws {
            self.set_status(&tf!("Spazio di lavoro «{}» aperto.", "Workspace \"{}\" opened.", self.ws_name), pal().ok);
        } else {
            self.set_status(&tf!("Aperte: {}.", "Opened: {}.", self.ws_name), pal().ok);
        }
        self.invalidate();
    }

    // ---------------------------------------------------------------- stato / vCenter

    // ---------------------------------------------------------------- copia negli appunti

    /// Copia utente, password, IP o host della connessione (credenziale effettiva: regole o
    /// profilo). Con un profilo 1Password i dati vengono letti in background.
    fn copy_field(&mut self, id: u64, what: u16) {
        let Some(c) = self.store.get(id).cloned() else { return };
        self.copy_conn_field(c, what);
    }

    /// Copia un campo della connessione `c` (anche di una sessione aperta senza connessione
    /// salvata, come "utente@host" dalla ricerca).
    fn copy_conn_field(&mut self, c: Connection, what: u16) {
        let name = c.display_name();
        match what {
            M_COPY_HOST => self.copy_text(&c.host, &tf!("Host di {name} copiato negli appunti.", "Host of {name} copied to clipboard."), false),
            M_COPY_IP => match self.ip_of(&c) {
                Some(ip) => self.copy_text(&ip, &tf!("Indirizzo IP di {name} copiato negli appunti: {ip}", "IP address of {name} copied to clipboard: {ip}"), false),
                None => {
                    self.set_status(&tf!("Indirizzo IP di {name} non disponibile: \"{}\" non si risolve.", "IP address of {name} not available: \"{}\" does not resolve.", c.host), pal().err);
                }
            },
            _ => {
                let want_pw = what == M_COPY_PASS;
                let cred = self.cred_for(&c).0;
                match cred {
                    // Chiave SSH: l'utente è già noto e una password non c'è.
                    Some(cred) if cred.is_ssh_key() => {
                        let username = if cred.username.is_empty() { c.username.clone() } else { cred.username.clone() };
                        let r = Resolved { username, domain: cred.domain.clone(), password: None };
                        self.finish_copy(CopyJob { name, password: want_pw, result: Ok(r) });
                    }
                    Some(cred) if cred.source == CredSource::OnePassword => {
                        self.set_status(&tf!("Lettura da 1Password (\"{}\")…", "Reading from 1Password (\"{}\")…", cred.name), pal().warn);
                        let hwnd = self.hwnd.0 as isize;
                        std::thread::spawn(move || {
                            let result = cred.resolve(want_pw);
                            let job = Box::new(CopyJob { name, password: want_pw, result });
                            unsafe {
                                let _ = PostMessageW(Some(HWND(hwnd as *mut c_void)), WM_COPY_DONE, WPARAM(0), LPARAM(Box::into_raw(job) as isize));
                            }
                        });
                    }
                    Some(cred) => {
                        let r = Resolved { username: cred.username.clone(), domain: cred.domain.clone(), password: if want_pw { cred.local_password() } else { None } };
                        self.finish_copy(CopyJob { name, password: want_pw, result: Ok(r) });
                    }
                    None => {
                        let r = Resolved { username: c.username.clone(), domain: c.domain.clone(), password: if want_pw { c.password() } else { None } };
                        self.finish_copy(CopyJob { name, password: want_pw, result: Ok(r) });
                    }
                }
            }
        }
    }

    fn finish_copy(&mut self, job: CopyJob) {
        let r = match job.result {
            Ok(r) => r,
            Err(e) => {
                self.set_status(&e, pal().err);
                return;
            }
        };
        if job.password {
            match r.password.filter(|p| !p.is_empty()) {
                Some(pw) => {
                    let secs = CLIP_SECRET_MS / 1000;
                    self.copy_text(&pw, &tf!("Password di {} copiata: gli appunti si svuotano tra {secs} secondi.", "Password of {} copied: the clipboard will be cleared in {secs} seconds.", job.name), true);
                }
                None => self.set_status(&tf!("{}: nessuna password salvata.", "{}: no saved password.", job.name), pal().err),
            }
        } else {
            let user = match (r.domain.is_empty(), r.username.is_empty()) {
                (_, true) => String::new(),
                (true, false) => r.username,
                (false, false) => format!("{}\\{}", r.domain, r.username),
            };
            if user.is_empty() {
                self.set_status(&tf!("{}: nessun nome utente impostato.", "{}: no username set.", job.name), pal().err);
            } else {
                self.copy_text(&user, &tf!("Nome utente di {} copiato: {user}", "Username of {} copied: {user}", job.name), false);
            }
        }
    }

    fn copy_text(&mut self, text: &str, msg: &str, secret: bool) {
        if secret {
            self.clip_secret = Some(clipboard_set_secret(self.hwnd, text));
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_CLIP, CLIP_SECRET_MS, None);
            }
        } else {
            clipboard_set(self.hwnd, text);
            self.clip_secret = None;
        }
        self.set_status(msg, pal().ok);
    }

    /// IP della connessione: quello letto dal vCenter, l'host se è già un IP, altrimenti la
    /// risoluzione DNS del nome (preferendo IPv4).
    fn ip_of(&self, c: &Connection) -> Option<String> {
        if let Some(ip) = c.vm.as_ref().map(|v| v.ip.trim()).filter(|ip| !ip.is_empty()) {
            return Some(ip.to_string());
        }
        let host = c.host.trim();
        if host.parse::<std::net::IpAddr>().is_ok() {
            return Some(host.to_string());
        }
        use std::net::ToSocketAddrs;
        let addrs: Vec<std::net::IpAddr> = (host, 0).to_socket_addrs().ok()?.map(|a| a.ip()).collect();
        addrs.iter().find(|a| a.is_ipv4()).or(addrs.first()).map(|a| a.to_string())
    }

    // ---------------------------------------------------------------- 1Password

    fn op_settings(&mut self) {
        if crate::opdlg::settings(self.hwnd, &mut self.store) {
            self.save();
            Self::op_cache_tick(0);
        }
        self.invalidate();
    }

    /// Cache 1Password della modalità attiva aggiornata in background, se più vecchia di
    /// `min_age` secondi. Solo Service Account e Connect: con l'app un aggiornamento non
    /// richiesto potrebbe far comparire Windows Hello (lì si aggiorna aprendo il selettore).
    fn op_cache_tick(min_age: u64) {
        let mode = crate::onepass::active_mode();
        if mode != crate::onepass::OpMode::Desktop && crate::onepass::token(mode).is_some() {
            crate::onepass::refresh_in_background(mode, min_age);
        }
    }

    /// Collega la connessione selezionata a un elemento 1Password (o la scollega).
    fn op_link_selected(&mut self) {
        let Some(id) = self.selected_conn() else { return };
        let Some(c) = self.store.get(id).cloned() else { return };
        if let Some(choice) = crate::opdlg::pick_app_item(self.hwnd, &c, c.op_link.as_ref(), true) {
            if let Some(sc) = self.store.connections.iter_mut().find(|x| x.id == id) {
                sc.op_link = choice.clone();
                // Collegare un elemento significa usarlo: si torna ad "Automatica".
                if choice.is_some() {
                    sc.credential_manual = false;
                    sc.credential = 0;
                }
            }
            self.save();
            self.set_status(
                &match choice {
                    Some(l) => tf!("«{}» collegata a {}.", "\"{}\" linked to {}.", c.display_name(), l.label()),
                    None => tf!("«{}» scollegata da 1Password.", "\"{}\" unlinked from 1Password.", c.display_name()),
                },
                pal().ok,
            );
            self.invalidate();
        }
    }

    fn set_status(&mut self, msg: &str, color: u32) {
        self.status = Some((msg.to_string(), color));
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_STATUS, 10_000, None);
        }
        self.invalidate();
    }

    fn clear_status(&mut self) {
        self.status = None;
        self.invalidate();
    }

    fn start_sync(&mut self, source: u64, interactive: bool) {
        if self.syncing.contains(&source) {
            return;
        }
        let Some(src) = self.store.vcenters.iter().find(|v| v.id == source).cloned() else { return };
        let Some(cred) = self.store.credential(src.credential).cloned() else {
            let msg = tf!("{} \"{}\": nessun profilo di credenziali impostato.", "{} \"{}\": no credential profile set.", src.kind.label(), src.name);
            self.set_status(&msg, pal().err);
            if interactive {
                message_box(self.hwnd, &msg, src.kind.label(), MB_ICONWARNING);
            }
            return;
        };
        self.syncing.insert(source);
        if interactive {
            self.sync_interactive.insert(source);
        }
        self.status = None;
        self.invalidate();
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let result = vcenter::fetch(&src, &cred);
            let job = Box::new(SyncJob { source: src.id, result });
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut c_void)), WM_SYNC_DONE, WPARAM(0), LPARAM(Box::into_raw(job) as isize));
            }
        });
    }

    fn on_sync_done(&mut self, job: SyncJob) {
        self.syncing.remove(&job.source);
        let interactive = self.sync_interactive.remove(&job.source);
        let Some(mut src) = self.store.vcenters.iter().find(|v| v.id == job.source).cloned() else { return };
        match job.result {
            Ok(inv) => {
                let vms = &inv.vms;
                src.esxi = inv.esxi;
                if let Some(v) = self.store.vcenters.iter_mut().find(|v| v.id == job.source) {
                    v.esxi = inv.esxi;
                }
                let st = vcenter::apply(&mut self.store, &src, vms);
                let summary = inv.summary(&st);
                if let Some(v) = self.store.vcenters.iter_mut().find(|v| v.id == job.source) {
                    v.last_sync = now_label();
                    v.last_result = summary.clone();
                }
                self.save();
                self.rebuild_rows();
                self.set_status(&tf!("{} \"{}\" sincronizzato: {} VM, {}", "{} \"{}\" synced: {} VMs, {}", src.kind.label(), src.name, vms.len() - st.skipped, summary), if inv.warning.is_some() { pal().warn } else { pal().ok });
            }
            Err(e) => {
                if let Some(v) = self.store.vcenters.iter_mut().find(|v| v.id == job.source) {
                    v.last_sync = now_label();
                    v.last_result = tf!("errore: {e}", "error: {e}");
                }
                let _ = self.store.save();
                self.set_status(&format!("{} \"{}\": {e}", src.kind.label(), src.name), pal().err);
                if interactive {
                    message_box(self.hwnd, &tf!("Sincronizzazione di \"{}\" non riuscita:\n\n{e}", "Sync of \"{}\" failed:\n\n{e}", src.name), src.kind.label(), MB_ICONWARNING);
                }
            }
        }
    }

    /// Sorgente vCenter di cui è selezionata la cartella radice nel pannello.
    fn selected_vc_root(&self) -> Option<&vcenter::VcenterSource> {
        let Some(Key::Folder(path)) = &self.sel else { return None };
        self.store.vcenters.iter().find(|v| v.root_folder() == *path)
    }

    /// Cambio veloce del raggruppamento dal menu della cartella radice.
    fn set_vc_group(&mut self, index: usize) {
        let group = vcenter::GroupBy::from_index(index);
        let Some(mut src) = self.selected_vc_root().cloned() else { return };
        if group == vcenter::GroupBy::Attribute && src.group_attrs.is_empty() {
            src.group_by = group;
            match setdlg::edit_vcenter(self.hwnd, &self.store, &src, false) {
                Some(v) => src = v,
                None => return,
            }
        } else if group == src.group_by {
            return;
        } else {
            src.group_by = group;
        }
        let (id, kind, name, label) = (src.id, src.kind.label(), src.name.clone(), src.group_by.label_for(src.kind));
        if let Some(v) = self.store.vcenters.iter_mut().find(|v| v.id == id) {
            *v = src;
        }
        self.store.vcenter_root_icons();
        let done = vcenter::regroup(&mut self.store, id);
        self.save();
        self.rebuild_rows();
        if done {
            self.set_status(&tf!("{kind} \"{name}\" raggruppato per: {label}", "{kind} \"{name}\" grouped by: {label}"), pal().ok);
        } else {
            self.start_sync(id, true);
        }
    }

    /// `add`: aggiunge subito una sorgente di quel tipo; None = elenco delle sorgenti.
    fn manage_vcenters(&mut self, add: Option<vcenter::SourceKind>) {
        if self.store.credentials.is_empty() {
            let r = message_box(
                self.hwnd,
                t!(
                    "Per leggere le VM da vCenter o Proxmox serve un profilo di credenziali (locale o 1Password).\n\nCrearlo adesso?",
                    "Reading VMs from vCenter or Proxmox requires a credential profile (local or 1Password).\n\nCreate one now?"
                ),
                "Omnix",
                MB_YESNO | MB_ICONQUESTION,
            );
            if r != IDYES {
                return;
            }
            if setdlg::manage_credentials(self.hwnd, &mut self.store) {
                self.save();
            }
            if self.store.credentials.is_empty() {
                return;
            }
        }
        let action = if let Some(kind) = add {
            match setdlg::edit_vcenter(self.hwnd, &self.store, &vcenter::VcenterSource::new_of(kind), true) {
                Some(mut v) => {
                    v.id = self.store.alloc_id();
                    let id = v.id;
                    self.store.vcenters.push(v);
                    self.store.vcenter_root_icons();
                    self.save();
                    VcAction::Sync(id)
                }
                None => VcAction::None,
            }
        } else {
            let (changed, action) = setdlg::manage_vcenters(self.hwnd, &mut self.store);
            if changed {
                self.store.vcenter_root_icons();
                self.save();
                self.rebuild_rows();
            }
            action
        };
        if let VcAction::Sync(id) = action {
            self.start_sync(id, true);
        }
    }

    fn connect_external(&mut self) {
        let Some(id) = self.selected_conn() else { return };
        let Some(c) = self.store.get(id).cloned() else { return };
        if c.ssh_gateway != 0 {
            self.set_status(t!("Attenzione: il client esterno si collega direttamente, senza passare dal gateway SSH.", "Note: the external client connects directly, without going through the SSH gateway."), pal().warn);
        }
        match c.protocol {
            Protocol::Rdp => {
                let mut rdp = format!("full address:s:{}:{}\r\n", c.host, c.effective_port());
                if !c.username.is_empty() {
                    let u = if c.domain.is_empty() { c.username.clone() } else { format!("{}\\{}", c.domain, c.username) };
                    rdp.push_str(&format!("username:s:{u}\r\n"));
                }
                if !c.gateway.is_empty() {
                    rdp.push_str(&format!("gatewayhostname:s:{}\r\ngatewayusagemethod:i:1\r\n", c.gateway));
                }
                rdp.push_str(&format!(
                    "redirectclipboard:i:{}\r\nredirectdrives:i:{}\r\nadministrative session:i:{}\r\n",
                    c.redirect_clipboard as i32, c.redirect_drives as i32, c.admin as i32
                ));
                for l in c.rdp_view.rdp_file_lines() {
                    rdp.push_str(&l);
                    rdp.push_str("\r\n");
                }
                if !c.start_program.is_empty() {
                    rdp.push_str(&format!("alternate shell:s:{}
shell working directory:s:{}
", c.start_program, c.start_dir));
                }
                let path = std::env::temp_dir().join(format!("Omnix-{}.rdp", c.id));
                if std::fs::write(&path, rdp).is_ok() {
                    shell_open("mstsc.exe", &format!("\"{}\"", path.display()));
                }
            }
            Protocol::Ssh => {
                let mut c = c;
                if let Some(Err(e)) = self.cred_for(&c).0.map(|cr| cr.prepare_ssh(&mut c)) {
                    self.set_status(&e, pal().err);
                    return;
                }
                let cmd = ssh_command_line(&c);
                let wt = std::env::var("LOCALAPPDATA").map(|p| format!("{p}\\Microsoft\\WindowsApps\\wt.exe")).unwrap_or_default();
                if std::path::Path::new(&wt).exists() {
                    shell_open(&wt, &format!("--title \"{}\" {}", c.display_name(), cmd));
                } else {
                    shell_open("cmd.exe", &format!("/k {cmd}"));
                }
            }
            // Il visualizzatore VNC installato che gestisce gli indirizzi vnc:// (TightVNC,
            // RealVNC, TigerVNC…).
            Protocol::Vnc => shell_open(&format!("vnc://{}:{}", c.host, c.effective_port()), ""),
            Protocol::Local => {
                use std::os::windows::process::CommandExt;
                let line = crate::term::local_command_line(&c);
                let dir = crate::term::local_dir(&c);
                let dir_ok = c.shell != crate::store::LocalShell::Wsl && std::path::Path::new(&dir).is_dir();
                let wt = std::env::var("LOCALAPPDATA").map(|p| format!("{p}\\Microsoft\\WindowsApps\\wt.exe")).unwrap_or_default();
                if std::path::Path::new(&wt).exists() {
                    let d = if dir_ok { format!("-d \"{dir}\" ") } else { String::new() };
                    shell_open(&wt, &format!("--title \"{}\" {d}{line}", c.display_name()));
                } else {
                    let title = c.display_name().replace(['"', '&', '|', '<', '>', '^'], " ");
                    let mut cmd = std::process::Command::new("cmd.exe");
                    cmd.creation_flags(0x0800_0000).raw_arg(format!("/d /s /c \"start \"{title}\" {line}\""));
                    if dir_ok {
                        cmd.current_dir(&dir);
                    }
                    let _ = cmd.spawn();
                }
            }
        }
    }

    // ---------------------------------------------------------------- cartella dati

    /// Sposta i dati in `dir` (None = cartella predefinita) e riavvia Omnix. Se lì c'è già un
    /// connections.json (es. sincronizzato da un altro PC) si chiede se usarlo o sostituirlo.
    /// Preferenze attuali, per la finestra Opzioni.
    fn current_options(&self) -> crate::optdlg::Options {
        let ui = &self.store.ui;
        let (backup_dir, backup_keep) = Store::backup_settings();
        let theme = match ui.theme.as_str() {
            "dark" | "light" => ui.theme.clone(),
            _ => "system".to_string(),
        };
        let lang = match ui.lang.as_str() {
            "it" | "en" => ui.lang.clone(),
            _ => String::new(),
        };
        crate::optdlg::Options {
            theme,
            lang,
            autostart: autostart_get().is_some(),
            nav_autohide: ui.nav_autohide,
            notify: !ui.notify_off,
            min_to_tray: !ui.min_to_taskbar,
            update_auto: !ui.update_off,
            auto_reconnect: !ui.rdp_no_retry,
            reopen_last: ui.reopen_last,
            rdp_drop_paste: !ui.rdp_drop_manual,
            rdp_server_check: !ui.rdp_no_server_check,
            backup_dir,
            backup_keep,
        }
    }

    /// Finestra Opzioni: applica solo ciò che è cambiato. Le opzioni sì/no riusano i comandi
    /// che prima erano nel menu (stesso effetto: timer, registro, sessioni RDP, ...).
    fn options_dialog(&mut self) {
        let cur = self.current_options();
        let out = crate::optdlg::show(self.hwnd, &cur, &self.store.terminal);
        if let Some(st) = out.term {
            self.store.terminal = st;
            self.save();
            self.apply_term_styles();
        }
        let mut msg = String::new();
        if let Some(o) = out.opts.as_ref().filter(|o| **o != cur) {
            if o.theme != cur.theme {
                self.set_theme(&o.theme);
            }
            if o.lang != cur.lang {
                self.set_language(&o.lang);
            }
            let toggles = [
                (o.nav_autohide != cur.nav_autohide, M_NAV_AUTOHIDE),
                (o.autostart != cur.autostart, M_AUTOSTART),
                (o.notify != cur.notify, M_NOTIFY),
                (o.update_auto != cur.update_auto, M_UPDATE_AUTO),
                (o.auto_reconnect != cur.auto_reconnect, M_RDP_RETRY),
                (o.reopen_last != cur.reopen_last, M_WS_REOPEN),
                (o.rdp_drop_paste != cur.rdp_drop_paste, M_RDP_DROP),
                (o.rdp_server_check != cur.rdp_server_check, M_RDP_CHECK),
            ];
            let mut changed = toggles.iter().filter(|t| t.0).count();
            if o.min_to_tray != cur.min_to_tray {
                self.store.ui.min_to_taskbar = !o.min_to_tray;
                self.save();
                changed += 1; // nessun messaggio dedicato: resta "Opzioni salvate."
            }
            for (on, cmd) in toggles {
                if on {
                    self.on_command(cmd);
                }
            }
            msg = t!("Opzioni salvate.", "Options saved.").to_string();
            if changed == 1 {
                // Una sola opzione: resta il messaggio che la spiega.
                msg.clear();
            }
            if (o.backup_dir.clone(), o.backup_keep) != (cur.backup_dir.clone(), cur.backup_keep) {
                match Store::set_backup_settings(o.backup_dir.as_deref(), o.backup_keep) {
                    Ok(()) => {
                        // Primo backup subito nella nuova cartella, così si vede che funziona.
                        let first = if o.backup_dir != cur.backup_dir { Store::daily_backup(&Store::path(), false) } else { None };
                        msg = match first {
                            Some(f) => tf!("Opzioni salvate. Backup di oggi in {}", "Options saved. Today's backup in {}", f.display()),
                            None => tf!("Opzioni salvate. Backup in {}", "Options saved. Backups in {}", Store::backup_dir().display()),
                        };
                    }
                    Err(e) => {
                        message_box(self.hwnd, &tf!("Impossibile salvare la cartella dei backup:\n{e}", "Unable to save the backup folder:\n{e}"), "Omnix", MB_ICONERROR);
                    }
                }
            }
        }
        if !msg.is_empty() {
            self.set_status(&msg, pal().ok);
        }
        match out.data {
            Some(crate::optdlg::DataAction::Move(d)) => self.move_data(Some(d)),
            Some(crate::optdlg::DataAction::Default) => self.move_data(None),
            None => {}
        }
        self.invalidate();
    }

    fn move_data(&mut self, dir: Option<std::path::PathBuf>) {
        let new_path = dir.as_ref().map(|d| d.join("connections.json")).unwrap_or_else(Store::default_path);
        let cur = Store::path();
        let same = |a: &std::path::Path, b: &std::path::Path| a.display().to_string().eq_ignore_ascii_case(&b.display().to_string());
        if same(&new_path, &cur) {
            message_box(self.hwnd, &tf!("Le connessioni sono già in:\n{}", "Connections are already in:\n{}", cur.display()), "Omnix", MB_ICONINFORMATION);
            return;
        }
        let where_ = new_path.parent().map(|p| p.display().to_string()).unwrap_or_default();
        let mut use_existing = false;
        if new_path.exists() {
            let q = tf!(
                "Nella cartella\n{where_}\nc'è già un file di connessioni (es. salvato da un altro PC).\n\nSì = usa quelle connessioni\nNo = sostituiscile con le connessioni attuali (quelle presenti vengono salvate in \"backup\")\nAnnulla = lascia tutto com'è",
                "The folder\n{where_}\nalready contains a connections file (e.g. saved by another PC).\n\nYes = use those connections\nNo = replace them with the current connections (the existing ones are saved in \"backup\")\nCancel = leave everything as it is"
            );
            match message_box(self.hwnd, &q, "Omnix", MB_YESNOCANCEL | MB_ICONQUESTION) {
                IDYES => {
                    let ok = std::fs::read(&new_path).ok().map(|b| serde_json::from_slice::<Store>(&b).is_ok()).unwrap_or(false);
                    if !ok {
                        message_box(self.hwnd, &tf!("Il file in {where_} non è leggibile: non lo uso.", "The file in {where_} cannot be read: not using it."), "Omnix", MB_ICONERROR);
                        return;
                    }
                    use_existing = true;
                }
                IDNO => {
                    let bdir = new_path.with_file_name("backup");
                    let stamp = now_secs();
                    let _ = std::fs::create_dir_all(&bdir);
                    if let Err(e) = std::fs::copy(&new_path, bdir.join(format!("connections-sostituito-{stamp}.json"))) {
                        message_box(self.hwnd, &tf!("Impossibile salvare una copia del file esistente:\n{e}", "Unable to back up the existing file:\n{e}"), "Omnix", MB_ICONERROR);
                        return;
                    }
                }
                _ => return,
            }
        }
        let open = self.sessions.len() + self.external.len();
        let mut q = if use_existing {
            tf!("Omnix userà le connessioni in\n{where_}\ne si riavvia.", "Omnix will use the connections in\n{where_}\nand restart.")
        } else {
            tf!("Le connessioni verranno salvate in\n{where_}\ne Omnix si riavvia.", "Connections will be saved in\n{where_}\nand Omnix restarts.")
        };
        q += t!(
            "\n\nLe password non vengono spostate: restano nel Gestione credenziali di Windows di questo PC.",
            "\n\nPasswords are not moved: they stay in this PC's Windows Credential Manager."
        );
        if open > 0 {
            q += &tf!(" Le {open} sessioni aperte verranno chiuse.", " The {open} open sessions will be closed.");
        }
        q += t!("\n\nContinuare?", "\n\nContinue?");
        if message_box(self.hwnd, &q, "Omnix", MB_YESNO | MB_ICONQUESTION) != IDYES {
            return;
        }
        if let Some(d) = &dir {
            if let Err(e) = std::fs::create_dir_all(d) {
                message_box(self.hwnd, &tf!("Impossibile usare la cartella:\n{e}", "Unable to use the folder:\n{e}"), "Omnix", MB_ICONERROR);
                return;
            }
        }
        let old_dir = cur.parent().map(|p| p.to_path_buf());
        if let Err(e) = Store::set_custom_dir(dir.as_deref()) {
            message_box(self.hwnd, &tf!("Impossibile salvare la scelta:\n{e}", "Unable to save the choice:\n{e}"), "Omnix", MB_ICONERROR);
            return;
        }
        if !use_existing {
            // Si scrivono le connessioni attuali nella nuova cartella, con i backup giornalieri.
            if let Err(e) = self.store.save() {
                let _ = Store::set_custom_dir(old_dir.as_deref().filter(|_| !same(&cur, &Store::default_path())));
                message_box(self.hwnd, &tf!("Impossibile salvare nella nuova cartella:\n{e}", "Unable to save in the new folder:\n{e}"), "Omnix", MB_ICONERROR);
                return;
            }
            if let (Some(from), Some(to)) = (old_dir.as_ref().map(|d| d.join("backup")), new_path.parent().map(|p| p.join("backup"))) {
                if let Ok(rd) = std::fs::read_dir(&from) {
                    let _ = std::fs::create_dir_all(&to);
                    for e in rd.flatten() {
                        let dest = to.join(e.file_name());
                        if !dest.exists() {
                            let _ = std::fs::copy(e.path(), dest);
                        }
                    }
                }
            }
        }
        // Riavvio: la nuova copia legge i dati dalla nuova cartella; questa esce senza salvare.
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).spawn();
        }
        self.skip_save = true;
        self.quitting_update = true;
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    /// Il file dati è stato aggiornato da fuori (es. Dropbox/Drive con le modifiche fatte su un
    /// altro PC): si ricaricano le connessioni, tenendo lo stato della finestra di questo PC.
    fn reload_if_changed(&mut self) {
        if !Store::changed_on_disk() {
            return;
        }
        // File a metà (sincronizzazione in corso): si riprova al prossimo controllo.
        let Ok(mut fresh) = Store::load_checked() else { return };
        fresh.ui = std::mem::take(&mut self.store.ui);
        self.store = fresh;
        crate::onepass::configure(&self.store.onepassword);
        self.pw_cache.borrow_mut().clear();
        self.rebuild_rows();
        self.invalidate();
        self.set_status(
            t!("Connessioni aggiornate: il file è stato modificato da fuori (es. sincronizzazione da un altro PC).", "Connections reloaded: the file was changed outside Omnix (e.g. synced from another PC)."),
            pal().ok,
        );
    }

    // ---------------------------------------------------------------- aggiornamenti

    /// Controlla in background se su GitHub c'è una versione più recente. `manual`: chiesto
    /// dall'utente (si mostra sempre l'esito, anche "nessun aggiornamento" o un errore).
    fn start_update_check(&mut self, manual: bool) {
        if self.update_busy {
            return;
        }
        self.update_busy = true;
        if manual {
            self.set_status(t!("Controllo degli aggiornamenti…", "Checking for updates…"), pal().warn);
        }
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let r = Box::new((manual, crate::update::check()));
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut c_void)), WM_UPDATE_CHECKED, WPARAM(0), LPARAM(Box::into_raw(r) as isize));
            }
        });
    }

    fn update_checked(&mut self, manual: bool, r: Result<Option<crate::update::Release>, String>) {
        self.update_busy = false;
        let cur = crate::update::current();
        let rel = match r {
            Err(e) => {
                if manual {
                    message_box(self.hwnd, &tf!("Controllo degli aggiornamenti non riuscito:\n{e}", "Update check failed:\n{e}"), "Omnix", MB_ICONWARNING);
                }
                return;
            }
            Ok(None) => {
                if manual {
                    self.set_status(&tf!("Omnix è aggiornata (versione {cur}).", "Omnix is up to date (version {cur})."), pal().ok);
                    message_box(self.hwnd, &tf!("Omnix è aggiornata: la versione {cur} è l'ultima pubblicata.", "Omnix is up to date: version {cur} is the latest release."), "Omnix", MB_ICONINFORMATION);
                }
                return;
            }
            Ok(Some(rel)) => rel,
        };
        // In automatico: una versione rifiutata o già proposta in questa sessione non si ripropone.
        if !manual && (self.store.ui.update_skip == rel.version || self.update_asked == rel.version) {
            return;
        }
        self.update_asked = rel.version.clone();
        let open = self.sessions.len() + self.external.len();
        let mut q = tf!(
            "È disponibile Omnix {} (in uso: {cur}).\nAggiornando, Omnix viene chiuso e riaperto.",
            "Omnix {} is available (installed: {cur}).\nUpdating closes and reopens Omnix.",
            rel.version
        );
        if open > 0 {
            q += &tf!(" Le {open} sessioni aperte verranno chiuse.", " The {open} open sessions will be closed.");
        }
        const ID_NOTES: i32 = 3001;
        let page = rel.page.clone();
        let r = crate::form::choice_action(
            self.hwnd,
            &q,
            t!("Aggiornamento disponibile", "Update available"),
            MB_ICONINFORMATION,
            &[(IDYES.0, t!("Aggiorna", "Update")), (ID_NOTES, t!("Novità", "What's new")), (IDNO.0, t!("Più tardi", "Later"))],
            ID_NOTES,
            Box::new(move || shell_open(&page, "")),
        );
        if r != IDYES.0 {
            self.store.ui.update_skip = rel.version.clone();
            self.save();
            self.set_status(
                &tf!("Aggiornamento a {} rimandato: Impostazioni › Controlla aggiornamenti…", "Update to {} postponed: Settings › Check for updates…", rel.version),
                pal().text_dim,
            );
            return;
        }
        self.update_busy = true;
        self.set_status(&tf!("Scaricamento di Omnix {}…", "Downloading Omnix {}…", rel.version), pal().warn);
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let r = Box::new(crate::update::download(&rel));
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut c_void)), WM_UPDATE_READY, WPARAM(0), LPARAM(Box::into_raw(r) as isize));
            }
        });
    }

    /// Setup scaricato: lo si avvia e Omnix si chiude (il setup lo riapre a fine installazione).
    fn update_ready(&mut self, r: Result<std::path::PathBuf, String>) {
        self.update_busy = false;
        if r.is_ok() && crate::update::installed_for_all_users() {
            self.set_status(t!("Conferma la richiesta di Windows per installare l'aggiornamento…", "Confirm the Windows prompt to install the update…"), pal().warn);
            unsafe {
                let _ = SetForegroundWindow(self.hwnd);
            }
        }
        let started = r.and_then(|p| crate::update::run_installer(self.hwnd, &p));
        match started {
            Ok(()) => {
                self.quitting_update = true;
                self.set_status(t!("Installazione dell'aggiornamento…", "Installing the update…"), pal().warn);
                unsafe {
                    let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            Err(e) => {
                self.set_status(&tf!("Aggiornamento non riuscito: {e}", "Update failed: {e}"), pal().err);
                message_box(self.hwnd, &tf!("Aggiornamento non riuscito:\n{e}", "Update failed:\n{e}"), "Omnix", MB_ICONERROR);
            }
        }
    }

    /// Finestra "Apri file"; `filter` nel formato di OPENFILENAME ("Nome\0*.ext\0…\0\0").
    /// Finestra "Salva con nome" (con conferma se il file esiste).
    fn save_file(&self, initial: &str, filter: &str) -> Option<String> {
        use windows::Win32::UI::Controls::Dialogs::*;
        let mut buf = vec![0u16; 1024];
        for (i, u) in initial.encode_utf16().take(buf.len() - 1).enumerate() {
            buf[i] = u;
        }
        let filter: Vec<u16> = filter.encode_utf16().collect();
        let ext: Vec<u16> = "csv\0".encode_utf16().collect();
        let mut ofn = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: self.hwnd,
            lpstrFilter: PCWSTR(filter.as_ptr()),
            lpstrFile: PWSTR(buf.as_mut_ptr()),
            nMaxFile: buf.len() as u32,
            lpstrDefExt: PCWSTR(ext.as_ptr()),
            Flags: OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST,
            ..Default::default()
        };
        if !unsafe { GetSaveFileNameW(&mut ofn) }.as_bool() {
            return None;
        }
        Some(from_wide(&buf))
    }

    fn open_file(&self, filter: &str) -> Option<String> {
        use windows::Win32::UI::Controls::Dialogs::*;
        let mut buf = vec![0u16; 1024];
        let filter: Vec<u16> = filter.encode_utf16().collect();
        let mut ofn = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: self.hwnd,
            lpstrFilter: PCWSTR(filter.as_ptr()),
            lpstrFile: PWSTR(buf.as_mut_ptr()),
            nMaxFile: buf.len() as u32,
            Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR,
            ..Default::default()
        };
        if !unsafe { GetOpenFileNameW(&mut ofn) }.as_bool() {
            return None;
        }
        Some(from_wide(&buf))
    }

    /// Importa un export .rdm di Remote Desktop Manager nella cartella "RDM" e, se c'è, le
    /// password dall'export CSV. Le voci credenziali di RDM usate dalle connessioni diventano
    /// profili credenziali. Le connessioni già presenti (stesso protocollo, nome, host e porta)
    /// non vengono duplicate, ma ricevono password e profilo se non li hanno.
    fn import_rdm(&mut self) {
        let Some(path) = self.open_file(t!(
            "Export di Remote Desktop Manager (.rdm)\0*.rdm;*.xml\0Tutti i file\0*.*\0\0",
            "Remote Desktop Manager export (.rdm)\0*.rdm;*.xml\0All files\0*.*\0\0"
        )) else {
            return;
        };
        let mut r = match crate::import::import_rdm(&path, "RDM") {
            Ok(r) => r,
            Err(e) => {
                message_box(self.hwnd, &tf!("Importazione fallita:\n{e}", "Import failed:\n{e}"), "Omnix", MB_ICONERROR);
                return;
            }
        };
        // Password: solo dall'export CSV (nel .rdm sono cifrate da RDM).
        let mut csv_path = None;
        let mut matched = crate::import::CsvMatch::default();
        if r.with_password > 0 {
            let ask = tf!(
                "Nell'export ci sono {} password, ma nel file .rdm sono cifrate da Remote Desktop Manager.\n\nPer importarle serve anche l'export CSV di RDM (File › Esporta, formato CSV, con \"Credenziali\" spuntato): RDM lo mette in uno zip protetto da password, da cui va estratto il file .csv.\n\nHai il file CSV?",
                "The export contains {} passwords, but in the .rdm file they are encrypted by Remote Desktop Manager.\n\nTo import them you also need the RDM CSV export (File › Export, CSV format, with \"Credentials\" ticked): RDM puts it in a password-protected zip, from which the .csv file must be extracted.\n\nDo you have the CSV file?",
                r.with_password
            );
            if message_box(self.hwnd, &ask, "Omnix", MB_YESNO | MB_ICONQUESTION) == IDYES {
                while let Some(p) = self.open_file(t!("Export CSV di Remote Desktop Manager\0*.csv\0Tutti i file\0*.*\0\0", "Remote Desktop Manager CSV export\0*.csv\0All files\0*.*\0\0")) {
                    match crate::import::apply_rdm_csv(&mut r, &p) {
                        Ok(m) => {
                            matched = m;
                            csv_path = Some(p);
                            break;
                        }
                        Err(e) => {
                            let again = tf!("{e}\n\nScegliere un altro file?", "{e}\n\nPick another file?");
                            if message_box(self.hwnd, &again, "Omnix", MB_YESNO | MB_ICONWARNING) != IDYES {
                                break;
                            }
                        }
                    }
                }
            }
        }

        let (with_pw, skipped) = (r.with_password, r.skipped.clone());
        let m = crate::import::merge_rdm(&mut self.store, r);
        if m.added + m.updated + m.new_profiles + m.profile_passwords > 0 {
            self.save();
            self.rebuild_rows();
        }
        let msg = m.message(with_pw, &skipped, csv_path.as_ref().map(|_| &matched), t!("Gestione credenziali di Windows", "Windows Credential Manager"));
        message_box(self.hwnd, &msg, "Omnix", MB_ICONINFORMATION);

        // Il CSV contiene le password in chiaro: meglio non lasciarlo in giro.
        if let Some(p) = csv_path {
            let q = tf!(
                "Il file CSV contiene le password in chiaro:\n{p}\n\nEliminarlo adesso? (Elimina definitivamente, senza cestino. Ricordati anche dello zip e degli altri export di RDM.)",
                "The CSV file contains the passwords in clear text:\n{p}\n\nDelete it now? (Permanently, without the Recycle Bin. Remember the zip and the other RDM exports too.)"
            );
            if message_box(self.hwnd, &q, "Omnix", MB_YESNO | MB_ICONWARNING) == IDYES {
                if let Err(e) = std::fs::remove_file(&p) {
                    message_box(self.hwnd, &tf!("Impossibile eliminare il file:\n{e}", "Could not delete the file:\n{e}"), "Omnix", MB_ICONERROR);
                }
            }
        }
    }

    fn import_csv(&mut self) {
        let Some(path) = self.open_file(t!("CSV\0*.csv\0Tutti i file\0*.*\0\0", "CSV\0*.csv\0All files\0*.*\0\0")) else {
            return;
        };
        match crate::import::import_csv(&path) {
            Ok(list) => {
                let n = crate::import::merge_csv(&mut self.store, list);
                self.save();
                self.rebuild_rows();
                message_box(self.hwnd, &tf!("Importate {n} connessioni.", "Imported {n} connections."), "Omnix", MB_ICONINFORMATION);
            }
            Err(e) => {
                message_box(self.hwnd, &tf!("Importazione fallita:\n{e}", "Import failed:\n{e}"), "Omnix", MB_ICONERROR);
            }
        }
    }

    fn set_theme(&mut self, mode: &str) {
        self.store.ui.theme = mode.to_string();
        theme::apply_mode(mode);
        self.apply_theme();
        crate::files::theme_changed();
        let _ = self.store.save();
    }

    // ---------------------------------------------------------------- schede

    fn select_tab(&mut self, i: usize) {
        if i > self.sessions.len() {
            return;
        }
        if self.active > 0 && self.active != i && self.active <= self.sessions.len() {
            let s = &mut self.sessions[self.active - 1];
            if let Some(t) = s.snapshot() {
                self.thumbs.insert(s.id(), t);
            }
        }
        self.active = i;
        if i > 0 {
            let sid = self.sessions[i - 1].id();
            self.attention.remove(&sid);
        }
        self.position_sessions();
        if i > 0 {
            self.sessions[i - 1].focus();
        } else {
            unsafe {
                let _ = SetFocus(Some(self.hwnd));
            }
        }
        self.invalidate();
    }

    fn close_tab(&mut self, i: usize) {
        if i >= self.sessions.len() {
            return;
        }
        let mut s = self.sessions.remove(i);
        self.thumbs.remove(&s.id());
        let color = self.tab_colors.remove(&s.id());
        self.remember_closed(s.conn().clone(), color);
        let t = std::time::Instant::now();
        s.close();
        drop(s);
        log(&format!("close_tab: {:?}", t.elapsed()));
        let n = self.sessions.len();
        let next = if n == 0 {
            0
        } else if self.active == i + 1 {
            // Chiusa la scheda attiva: passa a quella che ne prende il posto, o alla precedente.
            if i < n { i + 1 } else { n }
        } else if self.active > i + 1 {
            self.active - 1
        } else {
            self.active
        };
        self.select_tab(next);
    }

    /// Ricorda una scheda chiusa per "Riapri scheda chiusa".
    fn remember_closed(&mut self, conn: Connection, color: Option<String>) {
        self.closed.retain(|(c, _)| !(c.id != 0 && c.id == conn.id));
        self.closed.push((conn, color));
        if self.closed.len() > CLOSED_MAX {
            self.closed.remove(0);
        }
    }

    /// Riapre l'ultima scheda chiusa (una connessione salvata si riapre con i dati attuali,
    /// una connessione rapida con quelli di allora). Il colore della scheda torna se la
    /// sessione si apre subito (le credenziali da 1Password arrivano dopo).
    fn reopen_closed(&mut self) {
        let Some((conn, color)) = self.closed.pop() else {
            self.set_status(t!("Nessuna scheda chiusa da riaprire.", "No closed tab to reopen."), pal().text_dim);
            return;
        };
        // Connessione eliminata nel frattempo: si riapre con i dati che aveva la scheda.
        let c = if conn.id != 0 { self.store.get(conn.id).cloned().unwrap_or(conn) } else { conn };
        let before: HashSet<u64> = self.sessions.iter().map(|s| s.id()).collect();
        self.open_session(c);
        if let Some(col) = color {
            if let Some(s) = self.sessions.iter().find(|s| !before.contains(&s.id())) {
                self.tab_colors.insert(s.id(), col);
            }
        }
        self.invalidate();
    }

    fn on_session_event(&mut self, sid: u64, ev: isize) {
        if ev == SessionEvent::Notice as isize {
            self.on_notice(sid);
            return;
        }
        if let Some(i) = self.sessions.iter().position(|s| s.id() == sid) {
            if ev == SessionEvent::Ended as isize {
                self.close_tab(i);
            }
        } else if let Some(e) = self.external.iter().find(|e| e.session.id() == sid) {
            let frame = e.frame;
            if ev == SessionEvent::Ended as isize {
                self.close_external(frame);
            } else {
                self.update_frame_title(frame);
            }
        }
        self.invalidate();
    }

    /// Notifica da una sessione: se non la stai guardando, fumetto di Windows, pulsante sulla
    /// barra delle applicazioni che lampeggia e pallino sulla scheda.
    fn on_notice(&mut self, sid: u64) {
        let fg = unsafe { GetForegroundWindow() };
        let (text, title, frame) = if let Some(i) = self.sessions.iter().position(|s| s.id() == sid) {
            let watching = fg == self.hwnd && self.active == i + 1 && unsafe { !IsIconic(self.hwnd).as_bool() };
            let s = &mut self.sessions[i];
            let Some(t) = s.take_notice() else { return };
            if watching {
                return;
            }
            (t, s.title(), self.hwnd)
        } else if let Some(e) = self.external.iter_mut().find(|e| e.session.id() == sid) {
            let Some(t) = e.session.take_notice() else { return };
            if fg == e.frame && unsafe { !IsIconic(e.frame).as_bool() } {
                return;
            }
            (t, e.session.title(), e.frame)
        } else {
            return;
        };
        if self.store.ui.notify_off {
            return;
        }
        self.attention.insert(sid);
        self.last_notice = Some(sid);
        self.balloon(&title, &text);
        unsafe {
            let fi = FLASHWINFO { cbSize: std::mem::size_of::<FLASHWINFO>() as u32, hwnd: frame, dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG, uCount: 0, dwTimeout: 0 };
            let _ = FlashWindowEx(&fi);
        }
        self.invalidate();
    }

    /// Fumetto dell'icona nell'area di notifica (in Windows 10/11 diventa una notifica).
    fn balloon(&self, title: &str, text: &str) {
        let mut nid = self.tray_data();
        nid.uFlags = NIF_INFO;
        let put = |dst: &mut [u16], s: &str| {
            let v: Vec<u16> = s.encode_utf16().collect();
            let n = v.len().min(dst.len() - 1);
            dst[..n].copy_from_slice(&v[..n]);
            dst[n] = 0;
        };
        put(&mut nid.szInfoTitle, title);
        put(&mut nid.szInfo, text);
        nid.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON;
        nid.hBalloonIcon = self.icon_big;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    /// Clic sul fumetto: si torna alla sessione che l'ha generato.
    fn open_notice(&mut self) {
        let Some(sid) = self.last_notice.take() else {
            self.restore();
            return;
        };
        if let Some(i) = self.sessions.iter().position(|s| s.id() == sid) {
            self.restore();
            self.select_tab(i + 1);
        } else if let Some(frame) = self.external.iter().find(|e| e.session.id() == sid).map(|e| e.frame) {
            unsafe {
                if IsIconic(frame).as_bool() {
                    let _ = ShowWindow(frame, SW_RESTORE);
                }
                let _ = SetForegroundWindow(frame);
            }
            self.attention.remove(&sid);
            self.external_focus(frame);
        } else {
            self.restore();
        }
    }

    // ---------------------------------------------------------------- finestre separate

    /// Stacca la sessione `i` in una finestra separata (vicino a `at`, coordinate schermo).
    fn detach(&mut self, i: usize, at: Option<POINT>) {
        if i >= self.sessions.len() {
            return;
        }
        let content = self.content_rect();
        let (w, h) = (self.px(content.w.max(640.0)), self.px(content.h.max(400.0)));
        let s = self.sessions.remove(i);
        self.thumbs.remove(&s.id());
        unsafe {
            let ex = WS_EX_APPWINDOW;
            let mut rc = RECT { left: 0, top: 0, right: w, bottom: h };
            let _ = windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi(&mut rc, WS_OVERLAPPEDWINDOW, false, ex, self.dpi);
            let (fw, fh) = (rc.right - rc.left, rc.bottom - rc.top);
            let (x, y) = match at {
                Some(p) => (p.x - fw / 3, p.y - 16),
                None => {
                    let mut r = RECT::default();
                    let _ = GetWindowRect(self.hwnd, &mut r);
                    (r.left + 60, r.top + 60)
                }
            };
            let title = crate::util::w(&format!("{} - Omnix", s.title()));
            let frame = CreateWindowExW(
                ex,
                FRAME_CLASS,
                title.pcwstr(),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                x,
                y,
                fw,
                fh,
                None,
                None,
                Some(GetModuleHandleW(None).unwrap().into()),
                Some(self.hwnd.0 as *const c_void),
            )
            .unwrap_or_default();
            if frame.is_invalid() {
                self.sessions.insert(i, s);
                return;
            }
            theme::style_window(frame);
            let _ = SendMessageW(frame, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(self.icon_big.0 as isize)));
            let _ = SendMessageW(frame, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(self.icon_small.0 as isize)));
            let sys = GetSystemMenu(frame, false);
            let label = crate::util::w(t!("Riporta nelle schede della finestra principale", "Move back to main window tabs"));
            let _ = InsertMenuW(sys, 0, MF_BYPOSITION | MF_STRING, SC_REATTACH, label.pcwstr());
            let _ = InsertMenuW(sys, 1, MF_BYPOSITION | MF_SEPARATOR, 0, PCWSTR::null());
            let _ = SetParent(s.hwnd(), Some(frame));
            self.external.push(External { session: s, frame });
            self.external_layout(frame);
            let _ = ShowWindow(frame, SW_SHOW);
            let _ = SetForegroundWindow(frame);
        }
        // Scheda attiva nella finestra principale: quella vicina.
        let n = self.sessions.len();
        let next = if n == 0 { 0 } else if self.active > n { n } else if self.active == i + 1 { (i + 1).min(n) } else if self.active > i + 1 { self.active - 1 } else { self.active };
        self.active = 0;
        self.select_tab(next);
        self.set_status(
            t!(
                "Scheda aperta in una finestra separata (menu della finestra › Riporta nelle schede).",
                "Tab opened in a separate window (window menu › Move back to main window tabs)."
            ),
            pal().ok,
        );
    }

    fn external_index(&self, frame: HWND) -> Option<usize> {
        self.external.iter().position(|e| e.frame == frame)
    }

    fn external_layout(&self, frame: HWND) {
        if let Some(i) = self.external_index(frame) {
            let mut rc = RECT::default();
            unsafe {
                let _ = GetClientRect(frame, &mut rc);
            }
            if rc.right > 0 && rc.bottom > 0 {
                self.external[i].session.show(&rc, true);
            }
        }
    }

    fn external_focus(&self, frame: HWND) {
        if let Some(i) = self.external_index(frame) {
            self.external[i].session.focus();
        }
    }

    fn update_frame_title(&self, frame: HWND) {
        if let Some(i) = self.external_index(frame) {
            let s = &self.external[i].session;
            let t = crate::util::w(&format!("{} - {} - Omnix", s.title(), status_label(s.status())));
            unsafe {
                let _ = SetWindowTextW(frame, t.pcwstr());
            }
        }
    }

    /// Riporta la sessione nella finestra principale, come ultima scheda.
    fn reattach(&mut self, frame: HWND) {
        let Some(i) = self.external_index(frame) else { return };
        let e = self.external.remove(i);
        unsafe {
            let _ = SetParent(e.session.hwnd(), Some(self.hwnd));
            let _ = DestroyWindow(frame);
        }
        self.sessions.push(e.session);
        let n = self.sessions.len();
        self.active = 0;
        self.select_tab(n);
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    /// Chiusura della finestra separata: chiude anche la sessione.
    fn close_external(&mut self, frame: HWND) {
        let Some(i) = self.external_index(frame) else { return };
        let mut e = self.external.remove(i);
        e.session.close();
        drop(e.session);
        unsafe {
            let _ = DestroyWindow(frame);
        }
        self.invalidate();
    }

    // ---------------------------------------------------------------- trascinamento delle schede

    fn tab_drag_move(&mut self, x: f32, y: f32) {
        let (w, h) = self.client_dip();
        let Some(d) = self.tab_drag.as_mut() else { return };
        d.pos = (x, y);
        if !d.active {
            if (x - d.start.0).abs() + (y - d.start.1).abs() < 8.0 {
                return;
            }
            d.active = true;
        }
        let far = y > TABBAR_H + 60.0 || y < -30.0 || x < -30.0 || x > w + 30.0 || y > h + 30.0;
        let idx = d.idx;
        d.detach = far;
        if !far {
            // Riordino: la scheda prende il posto di quella sotto il puntatore.
            let target = self
                .tab_layout()
                .into_iter()
                .filter(|(i, _)| *i > 0)
                .find(|(_, r)| x >= r.x && x < r.right())
                .map(|(i, _)| i - 1);
            if let Some(t) = target {
                if t != idx && t < self.sessions.len() {
                    let s = self.sessions.remove(idx);
                    self.sessions.insert(t, s);
                    self.active = t + 1;
                    if let Some(d) = self.tab_drag.as_mut() {
                        d.idx = t;
                    }
                }
            }
        }
        unsafe {
            SetCursor(Some(LoadCursorW(None, if far { IDC_SIZEALL } else { IDC_ARROW }).unwrap()));
        }
        self.invalidate();
    }

    fn tab_drag_end(&mut self) {
        let Some(d) = self.tab_drag.take() else { return };
        unsafe {
            if GetCapture() == self.hwnd {
                let _ = ReleaseCapture();
            }
        }
        if d.active && d.detach {
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
            }
            self.detach(d.idx, Some(pt));
        }
        self.invalidate();
    }

    /// Anteprima della scheda trascinata fuori dalla barra.
    fn draw_tab_drag(&self, p: &Painter) {
        let Some(d) = self.tab_drag.as_ref().filter(|d| d.active && d.detach) else { return };
        let Some(s) = self.sessions.get(d.idx) else { return };
        let c = pal();
        let title = s.title();
        let tw = crate::gfx::measure(&title, Font::BodyBold).min(260.0);
        let r = R::new(d.pos.0 - 30.0, d.pos.1 - 18.0, tw + 230.0, 64.0);
        p.round_a(r, 10.0, c.card, 0.97);
        p.round_stroke(r, 10.0, c.accent, 1.5);
        let g = self.store.get(s.conn().id).map(|cn| self.conn_glyph(cn)).unwrap_or(proto_glyph(s.conn().protocol));
        p.icon(g, R::new(r.x + 12.0, r.y + 6.0, 24.0, 28.0), Font::Icon, c.accent);
        p.text(&title, R::new(r.x + 44.0, r.y + 6.0, r.w - 56.0, 28.0), Font::BodyBold, c.text, Align::Left);
        p.text(t!("Rilascia per aprirla in una finestra separata", "Drop to open it in a separate window"), R::new(r.x + 44.0, r.y + 32.0, r.w - 56.0, 22.0), Font::Small, c.text_dim, Align::Left);
    }

    fn on_command(&mut self, id: u16) {
        match id {
            M_NEW_RDP => self.new_connection(Protocol::Rdp),
            M_NEW_SSH => self.new_connection(Protocol::Ssh),
            M_NEW_VNC => self.new_connection(Protocol::Vnc),
            M_NEW_LOCAL => self.new_connection(Protocol::Local),
            M_NEW_MENU => self.new_menu(),
            M_SPOTLIGHT => self.open_spotlight(),
            M_TRAY_OPEN => self.restore(),
            M_EXIT => unsafe {
                self.restore();
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            M_CREDS => {
                if setdlg::manage_credentials(self.hwnd, &mut self.store) {
                    self.save();
                    self.rebuild_rows();
                }
            }
            M_VCENTER => self.manage_vcenters(None),
            M_RULES => {
                if crate::rulesdlg::manage_rules(self.hwnd, &mut self.store) {
                    self.save();
                    self.rebuild_rows();
                    self.invalidate();
                }
            }
            M_CMDS => {
                if crate::cmddlg::manage_commands(self.hwnd, &mut self.store) {
                    self.save();
                }
            }
            M_CMD_WOL => self.wake_selected(),
            M_FILES => self.open_files(self.selected_conn().and_then(|id| self.store.get(id)).cloned()),
            M_TAB_FILES => {
                // Connessione salvata, o quella della scheda per una connessione rapida.
                let c = self.active.checked_sub(1).and_then(|i| self.sessions.get(i)).map(|s| self.store.get(s.conn().id).unwrap_or(s.conn()).clone());
                self.open_files(c);
            }
            n if (M_RES..=M_RES + crate::rdpview::RESOLUTIONS.len() as u16).contains(&n) => {
                let (w, h) = if n == M_RES { (0, 0) } else { crate::rdpview::RESOLUTIONS[(n - M_RES - 1) as usize] };
                self.set_tabs_view(|v| {
                    v.width = w;
                    v.height = h;
                });
            }
            M_RES_CUSTOM => self.ask_tabs_resolution(),
            n if (M_SCALE..=M_SCALE + crate::rdpview::SCALES.len() as u16).contains(&n) => {
                let s = if n == M_SCALE { 0 } else { crate::rdpview::SCALES[(n - M_SCALE - 1) as usize] };
                self.set_tabs_view(|v| v.scale = s);
            }
            M_GO_CRED => {
                if let Some(id) = self.linked_cred().map(|c| c.id) {
                    self.go_to(Key::Cred(id));
                }
            }
            M_GO_GW => {
                if let Some(id) = self.linked_gw().map(|g| g.id) {
                    self.go_to(Key::Gw(id));
                }
            }
            M_GO_CONN => {
                if let Some(id) = self.selected_conn() {
                    self.go_to(Key::Conn(id));
                }
            }
            n if (M_VC_GROUP..M_VC_GROUP + vcenter::GroupBy::ALL.len() as u16).contains(&n) => self.set_vc_group((n - M_VC_GROUP) as usize),
            n if (M_TCOL..M_TCOL + 10).contains(&n) => self.toggle_table_col((n - M_TCOL) as u8),
            M_TCOL_AUTO => {
                self.store.ui.table_widths.clear();
                self.save();
                self.invalidate();
            }
            M_QF_MENU => self.quick_filter_menu(),
            M_QF_CLEAR => set_text(self.ffilter, ""),
            M_QF_HELP => self.filter_help(),
            n if (M_QF..M_QF + 30).contains(&n) => self.apply_quick_filter((n - M_QF) as usize),
            n if (M_CMD..M_CMD + M_CMD_MAX).contains(&n) => {
                if let Some(id) = self.selected_conn() {
                    self.run_command((n - M_CMD) as usize, id);
                }
            }
            M_TOGGLE_NAV => self.toggle_nav(),
            M_COLOR => self.pick_look(true),
            M_VNC_CAD => {
                if self.active > 0 {
                    match &mut self.sessions[self.active - 1] {
                        Session::Vnc(v) => v.send_ctrl_alt_del(),
                        Session::Rdp(r) => {
                            if !r.send_ctrl_alt_del() {
                                self.set_status(
                                    t!(
                                        "Ctrl+Alt+Canc non inviato: la sessione RDP non è connessa. Nella sessione puoi usare anche Ctrl+Alt+Fine.",
                                        "Ctrl+Alt+Del not sent: the RDP session is not connected. In the session you can also press Ctrl+Alt+End."
                                    ),
                                    pal().warn,
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }
            M_DETACH => {
                if self.active > 0 {
                    self.detach(self.active - 1, None);
                }
            }
            M_ICON => self.pick_look(false),
            M_OPTIONS => self.options_dialog(),
            M_ADD_VC => self.manage_vcenters(Some(vcenter::SourceKind::Vmware)),
            M_ADD_PVE => self.manage_vcenters(Some(vcenter::SourceKind::Proxmox)),
            M_SYNC => {
                let ids: Vec<u64> = self.store.vcenters.iter().map(|v| v.id).collect();
                for id in ids {
                    self.start_sync(id, true);
                }
            }
            M_IMPORT => self.import_csv(),
            M_IMPORT_RDM => self.import_rdm(),
            M_CONNECT => self.connect_selected(),
            M_EDIT => self.edit_selected(),
            M_DUPLICATE => self.duplicate_selected(),
            n if (M_TAB_COLOR..=M_TAB_COLOR + crate::look::COLORS.len() as u16).contains(&n) => {
                // Vale per tutte le schede selezionate con Ctrl+clic (o per quella attiva).
                let color = crate::look::COLORS.get((n - M_TAB_COLOR) as usize).filter(|_| n > M_TAB_COLOR);
                for i in self.sel_tabs() {
                    let sid = self.sessions[i].id();
                    match color {
                        Some(c) => {
                            self.tab_colors.insert(sid, c.key.to_string());
                        }
                        None => {
                            self.tab_colors.remove(&sid);
                        }
                    }
                }
                self.invalidate();
            }
            M_TABS_RECONNECT => {
                for i in self.sel_tabs() {
                    self.sessions[i].reconnect();
                }
                if self.active > 0 {
                    self.sessions[self.active - 1].focus();
                }
            }
            M_TABS_CAD => {
                // SendKeys vuole il controllo RDP visibile e col focus: si passa per ogni scheda
                // e alla fine si torna a quella di partenza.
                let back = self.active;
                let mut failed = 0;
                for i in self.sel_tabs() {
                    if matches!(self.sessions[i], Session::Rdp(_)) {
                        self.select_tab(i + 1);
                    }
                    match &mut self.sessions[i] {
                        Session::Vnc(v) => v.send_ctrl_alt_del(),
                        Session::Rdp(r) => {
                            if !r.send_ctrl_alt_del() {
                                failed += 1;
                            }
                        }
                        _ => {}
                    }
                }
                self.select_tab(back);
                if failed > 0 {
                    self.set_status(
                        &tf!("Ctrl+Alt+Canc non inviato a {failed} sessioni RDP non connesse.", "Ctrl+Alt+Del not sent to {failed} RDP sessions that are not connected."),
                        pal().warn,
                    );
                }
            }
            M_TABS_CLOSE => {
                let idx = self.sel_tabs();
                self.tab_sel.clear();
                for i in idx.into_iter().rev() {
                    self.close_tab(i);
                }
            }
            M_FAVORITE if matches!(self.sel, Some(Key::Work(_) | Key::FavWork(_))) => {
                let Some(Key::Work(id) | Key::FavWork(id)) = self.sel else { return };
                let Some(w) = self.store.workspaces.iter_mut().find(|w| w.id == id) else { return };
                w.favorite = !w.favorite;
                let (on, name) = (w.favorite, w.name.clone());
                if on {
                    self.collapsed.remove(FAV_SECTION);
                } else {
                    self.sel = Some(Key::Work(id));
                }
                self.save();
                self.rebuild_rows();
                self.set_status(&if on { tf!("«{name}» aggiunto ai preferiti.", "\"{name}\" added to favorites.") } else { tf!("«{name}» tolto dai preferiti.", "\"{name}\" removed from favorites.") }, pal().ok);
            }
            M_DESC => self.edit_description(),
            M_NEW_FOLDER => self.new_folder(),
            M_RENAME_FOLDER => self.rename_folder(),
            M_DEL_FOLDER => self.delete_folder(),
            M_TABLE_ALL => {
                self.multi = self.table_ids.borrow().iter().copied().collect();
                if self.multi.len() < 2 {
                    self.table_sel = self.multi.iter().next().copied();
                    self.multi.clear();
                }
                self.invalidate();
            }
            M_SORT_ALPHA => {
                match self.sel.clone() {
                    Some(Key::Folder(p)) => {
                        self.store.order.remove(&p);
                    }
                    Some(Key::Conns) => {
                        self.store.order.remove("");
                    }
                    Some(Key::Favs) => self.store.fav_order.clear(),
                    Some(Key::Works) => self.store.workspaces.sort_by_key(|w| w.name.to_lowercase()),
                    Some(Key::Creds) => self.store.credentials.sort_by_key(|c| c.name.to_lowercase()),
                    Some(Key::Gws) => self.store.gateways.sort_by_key(|g| g.name.to_lowercase()),
                    _ => return,
                }
                self.save();
                self.rebuild_rows();
                self.set_status(t!("Ordine alfabetico ripristinato.", "Alphabetical order restored."), pal().ok);
            }
            M_FAVORITE => {
                if self.is_multi() {
                    let ids = self.selected_ids();
                    let on = !ids.iter().all(|id| self.store.get(*id).is_some_and(|c| c.favorite));
                    for c in self.store.connections.iter_mut().filter(|c| ids.contains(&c.id)) {
                        c.favorite = on;
                    }
                    if on {
                        self.collapsed.remove(FAV_SECTION);
                    }
                    self.save();
                    self.rebuild_rows();
                    let n = ids.len();
                    self.set_status(&if on { tf!("{n} connessioni aggiunte ai preferiti.", "{n} connections added to favorites.") } else { tf!("{n} connessioni tolte dai preferiti.", "{n} connections removed from favorites.") }, pal().ok);
                } else if let Some(cid) = self.selected_conn() {
                    self.toggle_favorite(cid);
                }
            }
            M_COPY_USER | M_COPY_PASS | M_COPY_IP | M_COPY_HOST => {
                if let Some(cid) = self.selected_conn() {
                    self.copy_field(cid, id);
                }
            }
            n if (M_TAB_COPY..M_TAB_COPY + 4).contains(&n) => {
                if self.active > 0 {
                    // La connessione salvata (aggiornata), altrimenti quella della sessione.
                    let sc = self.sessions[self.active - 1].conn().clone();
                    let c = self.store.get(sc.id).cloned().unwrap_or(sc);
                    self.copy_conn_field(c, M_COPY_USER + (n - M_TAB_COPY));
                }
            }
            M_DELETE => self.delete_selected(),
            M_EXTERNAL => self.connect_external(),
            M_TMUX_KILL => {
                if self.active > 0 {
                    let i = self.active - 1;
                    let owner = self.hwnd;
                    if let Session::Ssh(t) = &mut self.sessions[i] {
                        let name = t.persist_name().unwrap_or_default().to_string();
                        let tool = t.persist_tool().tool();
                        let msg = tf!(
                            "Terminare la sessione {tool} «{name}» sul server?\n\nI programmi che ci girano dentro vengono chiusi.",
                            "End the {tool} session \"{name}\" on the server?\n\nPrograms running in it will be closed.",
                        );
                        if message_box(owner, &msg, "Omnix", MB_YESNO | MB_ICONQUESTION) == IDYES {
                            t.kill_persist();
                        }
                    }
                }
            }
            M_RECONNECT => {
                if self.active > 0 {
                    let i = self.active - 1;
                    self.sessions[i].reconnect();
                    self.sessions[i].focus();
                }
            }
            M_FULLSCREEN => {
                if self.active > 0 {
                    if let Session::Rdp(s) = &mut self.sessions[self.active - 1] {
                        s.fullscreen();
                    }
                }
            }
            M_REOPEN_CLOSED => self.reopen_closed(),
            M_CLOSE_TAB => {
                if self.active > 0 {
                    self.close_tab(self.active - 1);
                }
            }
            M_NEXT_TAB | M_PREV_TAB => {
                let n = self.sessions.len() + 1;
                let j = if id == M_NEXT_TAB { (self.active + 1) % n } else { (self.active + n - 1) % n };
                self.select_tab(j);
            }
            M_DASHBOARD => self.select_tab(0),
            M_OVERVIEW => {
                // Overview delle sessioni aperte nella Dashboard (o di nuovo Dettagli).
                self.overview = !self.overview || self.active != 0;
                self.dash_scroll = 0.0;
                self.select_tab(0);
                if self.overview {
                    self.refresh_thumbs();
                }
                self.invalidate();
            }
            M_SEARCH => unsafe {
                if self.autohide_on() && (!self.nav_peek || self.peek_t < 1.0) {
                    // Il focus arriva a fine animazione, quando la casella è visibile.
                    self.set_peek(true, true);
                    self.peek_focus = true;
                } else {
                    let _ = SetFocus(Some(self.search));
                    send(self.search, EM_SETSEL, 0, -1);
                }
            },
            M_NAV_AUTOHIDE => self.toggle_autohide(),
            M_ONEPASS => self.op_settings(),
            M_UPDATE_CHECK => self.start_update_check(true),
            M_UPDATE_AUTO => {
                self.store.ui.update_off = !self.store.ui.update_off;
                self.save();
                if self.store.ui.update_off {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_UPDATE);
                    }
                    self.set_status(t!("Controllo automatico degli aggiornamenti disattivato.", "Automatic update check turned off."), pal().ok);
                } else {
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_UPDATE, UPDATE_EVERY_MS, None);
                    }
                    self.start_update_check(false);
                    self.set_status(t!("Omnix controllerà gli aggiornamenti all'avvio e ogni 12 ore.", "Omnix will check for updates at startup and every 12 hours."), pal().ok);
                }
            }
            c @ (M_WS_OPEN | M_WS_OPEN_ONLY) => {
                if let Some(Key::Work(w) | Key::FavWork(w)) = self.sel {
                    self.open_workspace(w, c == M_WS_OPEN_ONLY);
                }
            }
            M_WS_UPDATE => self.ws_update(),
            M_WS_RENAME => self.ws_rename(),
            M_WS_DELETE => self.ws_delete(),
            M_WS_SAVE => {
                let (items, active) = self.current_items();
                self.ws_save_new(items, active);
            }
            M_WS_SAVE_LAST => {
                let items = self.store.ui.last_session.clone();
                let active = self.store.ui.last_active;
                self.ws_save_new(items, active);
            }
            M_WS_ADD_NEW => {
                let ids = self.selected_ids();
                if let Some(&first) = ids.first() {
                    self.ws_save_new(ids.iter().map(|&conn| crate::store::WorkspaceItem { conn, window: None }).collect(), first);
                }
            }
            M_SET_CRED_AUTO => self.assign_credential(0, self.selected_ids()),
            n if (M_SET_CRED..M_SET_CRED + M_SET_CRED_MAX).contains(&n) => {
                if let Some(cid) = self.store.credentials.get((n - M_SET_CRED) as usize).map(|c| c.id) {
                    self.assign_credential(cid, self.selected_ids());
                }
            }
            M_GW_EDIT => {
                if let Some(Key::Gw(id)) = self.sel {
                    self.gw_edit(id);
                }
            }
            M_GW_DEL => {
                if let Some(Key::Gw(id)) = self.sel {
                    self.gw_delete(id);
                }
            }
            M_GW_NEW => {
                // Dal menu di una connessione: il nuovo gateway si assegna anche alla selezione.
                let ids = if matches!(self.sel, Some(Key::Conn(_) | Key::Fav(_))) { self.selected_ids() } else { Vec::new() };
                if let Some(id) = setdlg::new_gateway(self.hwnd, &mut self.store) {
                    self.save();
                    self.collapsed.remove(GW_SECTION);
                    if ids.is_empty() {
                        self.multi.clear();
                        self.sel = Some(Key::Gw(id));
                        self.rebuild_rows();
                        if let Some(i) = self.sel_index() {
                            self.ensure_visible(i);
                        }
                    } else {
                        self.assign_gateway(id, ids);
                    }
                }
            }
            M_SET_GW_NONE => self.assign_gateway(0, self.selected_ids()),
            n if (M_SET_GW..M_SET_GW + M_SET_GW_MAX).contains(&n) => {
                if let Some(gid) = self.store.gateways.get((n - M_SET_GW) as usize).map(|g| g.id) {
                    self.assign_gateway(gid, self.selected_ids());
                }
            }
            M_CRED_EDIT => {
                if let Some(Key::Cred(id)) = self.sel {
                    self.cred_edit(id);
                }
            }
            M_CRED_DEL => {
                if let Some(Key::Cred(id)) = self.sel {
                    self.cred_delete_selected(id);
                }
            }
            M_CRED_DUP => {
                if let Some(Key::Cred(id)) = self.sel {
                    self.cred_duplicate(id);
                }
            }
            M_CRED_COPY_NAME | M_CRED_COPY_USER => {
                let user = id == M_CRED_COPY_USER;
                if let Some(Key::Cred(cid)) = self.sel {
                    self.cred_copy(cid, user);
                }
            }
            M_CRED_NEW => {
                // Nella cartella selezionata (o in quella del profilo selezionato).
                let folder = self.selected_sec_folder(Sec::Cred);
                if let Some(id) = setdlg::new_credential(self.hwnd, &mut self.store) {
                    if let Some(c) = self.store.credentials.iter_mut().find(|c| c.id == id) {
                        c.folder = folder.clone();
                    }
                    self.save();
                    self.reveal_in(Sec::Cred, Key::Cred(id), &folder);
                }
            }
            M_CRED_FOLDER_NEW => {
                if let Some(sec) = self.sel.as_ref().and_then(Sec::of) {
                    self.sec_new_folder(sec);
                }
            }
            M_CRED_FOLDER_RENAME => self.sec_rename_folder(),
            M_CRED_FOLDER_DEL => self.sec_delete_folder(),
            n if (M_WS_ADD..M_WS_ADD + M_WS_ADD_MAX).contains(&n) => self.ws_toggle_conn((n - M_WS_ADD) as usize),
            n if (M_TAB_WS_ADD..M_TAB_WS_NEW).contains(&n) => {
                let ids = self.tab_targets();
                self.ws_toggle_ids((n - M_TAB_WS_ADD) as usize, ids);
                self.tab_sel.clear();
                self.invalidate();
            }
            M_TAB_WS_NEW => {
                let ids = self.tab_targets();
                if let Some(&first) = ids.first() {
                    let active = self.active.checked_sub(1).and_then(|i| self.sessions.get(i)).map(|s| s.conn().id).filter(|id| ids.contains(id)).unwrap_or(first);
                    self.ws_save_new(ids.iter().map(|&conn| crate::store::WorkspaceItem { conn, window: None }).collect(), active);
                }
                self.tab_sel.clear();
                self.invalidate();
            }
            M_WS_REOPEN => {
                self.store.ui.reopen_last = !self.store.ui.reopen_last;
                self.save();
                self.set_status(
                    if self.store.ui.reopen_last {
                        t!("All'avvio Omnix riaprirà le sessioni aperte alla chiusura.", "At startup Omnix will reopen the sessions open when it was closed.")
                    } else {
                        t!("All'avvio non si riaprono le sessioni.", "Sessions are not reopened at startup.")
                    },
                    pal().ok,
                );
            }
            M_RDP_CHECK => {
                self.store.ui.rdp_no_server_check = !self.store.ui.rdp_no_server_check;
                crate::rdp::set_server_check(!self.store.ui.rdp_no_server_check);
                self.save();
                self.set_status(
                    if self.store.ui.rdp_no_server_check {
                        t!("Le nuove sessioni RDP si collegano senza avviso sul certificato del server.", "New RDP sessions connect without the server certificate warning.")
                    } else {
                        t!("Le sessioni RDP avvisano se l'identità del server non è verificabile.", "RDP sessions warn if the server identity cannot be verified.")
                    },
                    pal().ok,
                );
            }
            M_RDP_DROP => {
                self.store.ui.rdp_drop_manual = !self.store.ui.rdp_drop_manual;
                crate::rdp::set_drop_paste(!self.store.ui.rdp_drop_manual);
                self.save();
                self.set_status(
                    if self.store.ui.rdp_drop_manual {
                        t!("I file trascinati su RDP vanno negli appunti: incollali con Ctrl+V nella sessione.", "Files dragged onto RDP go to the clipboard: paste them with Ctrl+V in the session.")
                    } else {
                        t!("I file trascinati su RDP vengono incollati dove li rilasci.", "Files dragged onto RDP are pasted where you drop them.")
                    },
                    pal().ok,
                );
            }
            M_RDP_RETRY => {
                self.store.ui.rdp_no_retry = !self.store.ui.rdp_no_retry;
                crate::rdp::set_auto_reconnect(!self.store.ui.rdp_no_retry);
                self.save();
                self.set_status(
                    if self.store.ui.rdp_no_retry {
                        t!("Riconnessione automatica disattivata (RDP e SSH persistenti).", "Automatic reconnection turned off (RDP and persistent SSH).")
                    } else {
                        t!("Le sessioni RDP e SSH persistenti (tmux, herdr) cadute si riconnettono da sole ogni 15 secondi, per 15 minuti.", "Dropped RDP sessions and persistent SSH sessions (tmux, herdr) reconnect on their own every 15 seconds, for 15 minutes.")
                    },
                    pal().ok,
                );
            }
            M_OP_LINK => self.op_link_selected(),
            M_NOTIFY => {
                self.store.ui.notify_off = !self.store.ui.notify_off;
                self.save();
                self.set_status(
                    if self.store.ui.notify_off {
                        t!("Notifiche disattivate.", "Notifications off.")
                    } else {
                        t!(
                            "Notifiche attive: comandi SSH durati più di 10 secondi e campanella, quando non stai guardando quella sessione.",
                            "Notifications on: SSH commands that run longer than 10 seconds and the terminal bell, when you're not looking at that session."
                        )
                    },
                    pal().ok,
                );
            }
            M_AUTOSTART => {
                let on = autostart_get().is_none();
                if autostart_set(on) {
                    self.set_status(
                        if on {
                            t!(
                                "Omnix partirà all'accesso a Windows, nell'area di notifica (Alt+Spazio per la ricerca rapida).",
                                "Omnix will start when you sign in to Windows, in the notification area (Alt+Space for quick search)."
                            )
                        } else {
                            t!("Avvio con Windows disattivato.", "Start with Windows turned off.")
                        },
                        pal().ok,
                    );
                } else {
                    self.set_status(t!("Impossibile modificare l'avvio con Windows.", "Unable to change the Start with Windows setting."), pal().err);
                }
            }
            M_ABOUT => crate::aboutdlg::show(self.hwnd, &Store::path().display().to_string()),
            _ => {}
        }
        self.invalidate();
    }

    fn on_close(&mut self) -> bool {
        // Non durante un aggiornamento o un riavvio: lì l'uscita è già decisa.
        if !self.quitting_update
            && crate::files::pending() > 0
            && message_box(self.hwnd, t!("Ci sono file in corso di copia. Interrompere la copia e uscire?", "Files are being copied. Stop the copy and exit?"), "Omnix", MB_YESNO | MB_ICONQUESTION) != IDYES
        {
            return false;
        }
        let active = self.sessions.len() + self.external.len();
        if active > 0 && !self.quitting_update {
            // La casella è la stessa preferenza "Riapri all'avvio le sessioni aperte alla
            // chiusura" delle Opzioni: si decide qui, al momento di uscire.
            let (r, reopen) = crate::form::confirm_check(
                self.hwnd,
                &tf!("Ci sono {active} sessioni aperte. Chiuderle e uscire?", "There are {active} open sessions. Close them and exit?"),
                "Omnix",
                t!("Riapri queste sessioni al prossimo avvio", "Reopen these sessions at next startup"),
                self.store.ui.reopen_last,
            );
            if r != IDYES {
                return false;
            }
            self.store.ui.reopen_last = reopen;
        }
        unsafe {
            let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            if GetWindowPlacement(self.hwnd, &mut wp).is_ok() {
                let r = wp.rcNormalPosition;
                self.store.ui.x = r.left;
                self.store.ui.y = r.top;
                self.store.ui.w = r.right - r.left;
                self.store.ui.h = r.bottom - r.top;
                self.store.ui.maximized = wp.showCmd == SW_SHOWMAXIMIZED.0 as u32;
            }
        }
        self.store.ui.sidebar = self.sidebar as i32;
        self.store.ui.sidebar_hidden = self.nav_hidden;
        let (items, active) = self.current_items();
        self.store.ui.last_session = items;
        self.store.ui.last_active = active;
        let mut c: Vec<String> = self.collapsed.iter().cloned().collect();
        c.sort();
        self.store.ui.collapsed = c;
        if !self.skip_save {
            let _ = self.store.save();
        }
        // Una password copiata da poco non resta negli appunti dopo l'uscita.
        if let Some(seq) = self.clip_secret.take() {
            clipboard_clear_if(self.hwnd, seq);
        }
        // Niente scheda attiva: i ridisegni chiesti dalla chiusura dei controlli RDP non cercano
        // sessioni già tolte dall'elenco.
        self.active = 0;
        while let Some(mut s) = self.sessions.pop() {
            s.close();
        }
        while let Some(mut e) = self.external.pop() {
            e.session.close();
            drop(e.session);
            unsafe {
                let _ = DestroyWindow(e.frame);
            }
        }
        self.tray_remove();
        unsafe {
            let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_SPOTLIGHT);
        }
        true
    }
}

impl Drop for App {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyIcon(self.icon_big);
            let _ = DestroyIcon(self.icon_small);
            if !self.search_font.is_invalid() {
                let _ = DeleteObject(self.search_font.into());
            }
            if !self.search_brush.is_invalid() {
                let _ = DeleteObject(self.search_brush.into());
            }
        }
    }
}

pub fn shell_open(file: &str, params: &str) {
    let f = w(file);
    let p = w(params);
    unsafe {
        ShellExecuteW(None, windows::core::w!("open"), f.pcwstr(), if params.is_empty() { PCWSTR::null() } else { p.pcwstr() }, PCWSTR::null(), SW_SHOWNORMAL);
    }
}

// ---------------------------------------------------------------- subclass ricerca

/// Titolo di una scheda per la tabella copiata: "VCENTER" -> "vCenter", "DETTAGLI" -> "Dettagli".
fn nice_title(s: &str) -> String {
    let low = s.to_lowercase();
    if low == "vcenter" {
        return "vCenter".into();
    }
    let mut ch = low.chars();
    match ch.next() {
        Some(f) => f.to_uppercase().chain(ch).collect(),
        None => String::new(),
    }
}

fn or_dash(s: String) -> String {
    if s.is_empty() { "-".into() } else { s }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// "oggi", "ieri", "5 giorni fa" o la data (gg/mm/aaaa).
fn days_ago(ts: u64, today: u64) -> String {
    if ts == 0 {
        return "-".into();
    }
    let d = ts / 86_400;
    match today.saturating_sub(d) {
        0 => t!("oggi", "today").into(),
        1 => t!("ieri", "yesterday").into(),
        n if n < 30 => tf!("{n} giorni fa", "{n} days ago"),
        _ => {
            // Data civile dal numero di giorni (algoritmo di H. Hinnant).
            let z = d as i64 + 719_468;
            let era = z.div_euclid(146_097);
            let doe = z - era * 146_097;
            let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let day = doy - (153 * mp + 2) / 5 + 1;
            let month = if mp < 10 { mp + 3 } else { mp - 9 };
            let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
            format!("{day:02}/{month:02}/{year}")
        }
    }
}

/// "a/b/c" -> "a/b"; "a" -> "".
fn parent_folder(p: &str) -> &str {
    p.rsplit_once('/').map(|(a, _)| a).unwrap_or("")
}


/// Filtro della pagina cartella: Esc lo svuota, Invio/Esc senza il beep di sistema.
unsafe extern "system" fn ffilter_subclass(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, data: usize) -> LRESULT {
    unsafe {
        match msg {
            WM_KEYDOWN if wp.0 == VK_ESCAPE.0 as usize => {
                if get_text(hwnd).is_empty() {
                    let _ = SetFocus(Some(HWND(data as *mut c_void)));
                } else {
                    set_text(hwnd, "");
                }
                return LRESULT(0);
            }
            WM_CHAR if wp.0 == 0x0D || wp.0 == 0x1B => return LRESULT(0),
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

unsafe extern "system" fn search_subclass(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, data: usize) -> LRESULT {
    unsafe {
        let main = HWND(data as *mut c_void);
        let app = GetWindowLongPtrW(main, GWLP_USERDATA) as *mut App;
        if !app.is_null() {
            let app = &mut *app;
            match msg {
                WM_KEYDOWN => match VIRTUAL_KEY(wp.0 as u16) {
                    VK_RETURN => {
                        let text = get_text(hwnd);
                        if app.selected_conn().is_some() && !text.trim().is_empty() {
                            app.connect_selected();
                        } else if !text.trim().is_empty() {
                            app.quick_connect(&text);
                        }
                        return LRESULT(0);
                    }
                    VK_DOWN | VK_TAB => {
                        let _ = SetFocus(Some(main));
                        if app.sel.is_none() && !app.rows.is_empty() {
                            app.sel = Some(app.rows[0].key.clone());
                        }
                        app.invalidate();
                        return LRESULT(0);
                    }
                    VK_ESCAPE => {
                        if app.nav_peek && get_text(hwnd).is_empty() {
                            app.set_peek(false, false);
                        } else {
                            set_text(hwnd, "");
                        }
                        return LRESULT(0);
                    }
                    _ => {}
                },
                WM_CHAR if wp.0 == 0x0D || wp.0 == 0x1B || wp.0 == 0x09 => return LRESULT(0),
                WM_SETFOCUS | WM_KILLFOCUS => app.invalidate(),
                _ => {}
            }
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

// ---------------------------------------------------------------- window proc

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
        if p.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let app = &mut *p;
        let dip_xy = |app: &App| (app.dip(get_x_lparam(lp)), app.dip(get_y_lparam(lp)));
        // Clic, rotellina, tasti o finestra disattivata: il tooltip della scheda sparisce.
        if app.tip_for.is_some()
            && (matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_MOUSEWHEEL | WM_KEYDOWN | WM_SYSKEYDOWN | WM_DESTROY)
                || (msg == WM_ACTIVATE && loword(wp.0) as u32 == WA_INACTIVE))
        {
            app.hide_tip();
        }
        match msg {
            WM_CREATE => {
                app.on_create(hwnd);
                LRESULT(0)
            }
            WM_COPYDATA => {
                // Un'altra copia di Omnix è stata avviata: si mostra questa (ed eventualmente si
                // apre la connessione richiesta).
                let cds = &*(lp.0 as *const windows::Win32::System::DataExchange::COPYDATASTRUCT);
                let Some(args) = crate::single::decode(cds) else { return DefWindowProcW(hwnd, msg, wp, lp) };
                app.restore();
                if let Some(t) = crate::single::target(&args) {
                    let _ = PostMessageW(Some(hwnd), WM_CONNECT_ARG, WPARAM(0), LPARAM(Box::into_raw(Box::new(t)) as isize));
                }
                LRESULT(1)
            }
            crate::vnc::WM_VNC_SAVE_USER => {
                let job = Box::from_raw(lp.0 as *mut (u64, String));
                if let Some(c) = app.store.connections.iter_mut().find(|c| c.id == job.0) {
                    c.username = job.1;
                    app.save();
                }
                LRESULT(0)
            }
            WM_UPDATE_CHECKED => {
                let r = Box::from_raw(lp.0 as *mut (bool, Result<Option<crate::update::Release>, String>));
                app.update_checked(r.0, r.1);
                LRESULT(0)
            }
            WM_UPDATE_READY => {
                let r = Box::from_raw(lp.0 as *mut Result<std::path::PathBuf, String>);
                app.update_ready(*r);
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_DISK => {
                app.reload_if_changed();
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_EOS => {
                app.eos_tick();
                LRESULT(0)
            }
            WM_EOS_DONE => {
                app.invalidate();
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_UPDATE => {
                app.start_update_check(false);
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_OPCACHE => {
                App::op_cache_tick(40 * 60);
                LRESULT(0)
            }
            WM_CONNECT_ARG => {
                // Dopo WM_COPYDATA (che non deve aprire finestre mentre l'altra copia aspetta).
                let t = Box::from_raw(lp.0 as *mut String);
                connect_by_name(hwnd, &t);
                LRESULT(0)
            }
            WM_SIZE => {
                if wp.0 as u32 == SIZE_MINIMIZED {
                    // Minimizzata: va nell'area di notifica, salvo preferenza contraria
                    // (resta sulla barra delle applicazioni; l'icona di notifica c'è comunque).
                    if !app.store.ui.min_to_taskbar {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                    return LRESULT(0);
                }
                app.layout();
                LRESULT(0)
            }
            crate::transfer::WM_STATUS_MSG => {
                let m = Box::from_raw(lp.0 as *mut crate::transfer::StatusMsg);
                let color = match m.kind {
                    crate::transfer::Kind::Busy => pal().warn,
                    crate::transfer::Kind::Ok => pal().ok,
                    crate::transfer::Kind::Error => pal().err,
                };
                app.set_status(&m.text, color);
                if m.kind != crate::transfer::Kind::Busy {
                    // I messaggi finali restano un po' più a lungo.
                    SetTimer(Some(hwnd), TIMER_STATUS, 15_000, None);
                } else {
                    SetTimer(Some(hwnd), TIMER_STATUS, 600_000, None);
                }
                LRESULT(0)
            }
            WM_HOTKEY if wp.0 as i32 == HOTKEY_SPOTLIGHT => {
                app.open_spotlight();
                LRESULT(0)
            }
            WM_TRAY => {
                // Versione 4: evento nella parola bassa di lParam.
                match lp.0 as u32 & 0xFFFF {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK | NIN_KEYSELECT_ => app.restore(),
                    NIN_BALLOONUSERCLICK_ => app.open_notice(),
                    WM_CONTEXTMENU => app.tray_menu(),
                    NIN_POPUPOPEN => app.peek_open(),
                    _ => {}
                }
                LRESULT(0)
            }
            crate::traypeek::WM_PEEK_PICK => {
                app.restore();
                if wp.0 < app.sessions.len() {
                    app.select_tab(wp.0 + 1);
                }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_PEEK => {
                app.peek_tick();
                LRESULT(0)
            }
            crate::spotlight::WM_SPOTLIGHT_MENU => {
                let ids = *Box::from_raw(lp.0 as *mut Vec<u64>);
                let Some(&first) = ids.first() else { return LRESULT(0) };
                app.restore();
                let _ = SetForegroundWindow(hwnd);
                app.multi.clear();
                if wp.0 == 1 {
                    app.sel = Some(Key::Work(first));
                } else {
                    app.sel = Some(Key::Conn(first));
                    if ids.len() > 1 {
                        app.multi = ids.iter().copied().collect();
                    }
                }
                app.rebuild_rows();
                if let Some(i) = app.sel_index() {
                    app.ensure_visible(i);
                }
                app.invalidate();
                app.nav_menu();
                LRESULT(0)
            }
            crate::spotlight::WM_SPOTLIGHT_PICK => {
                let id = wp.0 as u64;
                if lp.0 == 2 {
                    app.restore();
                    app.sel = Some(Key::Work(id));
                    app.rebuild_rows();
                    app.open_workspace(id, false);
                    return LRESULT(0);
                }
                // Invio: se è già aperta si va a quella sessione; Ctrl+Invio ne apre un'altra.
                if lp.0 == 0 && app.focus_existing(id) {
                    return LRESULT(0);
                }
                app.restore();
                app.sel = Some(Key::Conn(id));
                if let Some(i) = app.sel_index() {
                    app.ensure_visible(i);
                }
                app.connect_id(id);
                LRESULT(0)
            }
            m if m == app.taskbar_created && m != 0 => {
                // Explorer riavviato: l'icona va aggiunta di nuovo.
                app.tray_add();
                LRESULT(0)
            }
            WM_DPICHANGED => {
                app.dpi = hiword(wp.0) as u32;
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                app.apply_theme();
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                if lp.0 != 0 {
                    let s = PCWSTR(lp.0 as *const u16).to_string().unwrap_or_default();
                    if s == "ImmersiveColorSet" && app.store.ui.theme != "dark" && app.store.ui.theme != "light" {
                        theme::apply_mode("system");
                        app.apply_theme();
                        crate::files::theme_changed();
                    }
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                app.paint();
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wp.0 as *mut c_void);
                SetTextColor(hdc, theme::cref(pal().text));
                SetBkColor(hdc, theme::cref(pal().input));
                LRESULT(app.search_brush.0 as isize)
            }
            WM_COMMAND => {
                let id = loword(wp.0);
                let code = hiword(wp.0) as u32;
                if id as i32 == ID_FFILTER {
                    if code == EN_CHANGE {
                        app.dash_scroll = 0.0;
                        app.invalidate();
                    } else if code == EN_SETFOCUS || code == EN_KILLFOCUS {
                        app.invalidate();
                    }
                } else if id as i32 == ID_SEARCH {
                    if code == EN_CHANGE {
                        app.search_collapsed.clear();
                        app.rebuild_rows();
                        // Mostra/nasconde la "x" per cancellare.
                        app.invalidate();
                    }
                } else if lp.0 == 0 {
                    app.on_command(id);
                }
                LRESULT(0)
            }
            WM_SESSION_EVENT => {
                app.on_session_event(wp.0 as u64, lp.0);
                LRESULT(0)
            }
            crate::commands::WM_CMD_DONE => {
                let out = Box::from_raw(lp.0 as *mut crate::commands::Output);
                app.clear_status();
                if crate::cmddlg::show_output(hwnd, &out) {
                    app.run_command(out.cmd_index, out.conn_id);
                }
                LRESULT(0)
            }
            WM_CRED_DONE => {
                let job = Box::from_raw(lp.0 as *mut CredJob);
                let CredJob { conn, cred, result } = *job;
                app.open_with(conn, Some(cred), result);
                app.ws_opened();
                LRESULT(0)
            }
            WM_SYNC_DONE => {
                let job = Box::from_raw(lp.0 as *mut SyncJob);
                app.on_sync_done(*job);
                LRESULT(0)
            }
            WM_STARTUP => {
                SetTimer(Some(hwnd), TIMER_DISK, 4000, None);
                App::op_cache_tick(10 * 60);
                SetTimer(Some(hwnd), TIMER_OPCACHE, OPCACHE_EVERY_MS, None);
                app.eos_tick();
                SetTimer(Some(hwnd), TIMER_EOS, EOS_EVERY_MS, None);
                if !app.store.ui.update_off {
                    app.start_update_check(false);
                    SetTimer(Some(hwnd), TIMER_UPDATE, UPDATE_EVERY_MS, None);
                }
                if app.store.ui.reopen_last && !app.store.ui.last_session.is_empty() && IsWindowVisible(hwnd).as_bool() {
                    let n = app.store.ui.last_session.len();
                    let q = if n == 1 {
                        t!("All'ultima chiusura era aperta una sessione. Riaprirla?", "One session was open when Omnix was last closed. Reopen it?").to_string()
                    } else {
                        tf!("All'ultima chiusura erano aperte {n} sessioni. Riaprirle?", "{n} sessions were open when Omnix was last closed. Reopen them?")
                    };
                    // "No" non cancella nulla: restano in «Ultima sessione» fino alla prossima chiusura.
                    if message_box(hwnd, &q, "Omnix", MB_YESNO | MB_ICONQUESTION) == IDYES {
                        app.open_workspace(LAST_WS, false);
                    }
                }
                let ids: Vec<u64> = app.store.vcenters.iter().filter(|v| v.sync_on_start).map(|v| v.id).collect();
                for id in ids {
                    app.start_sync(id, false);
                }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_WS => {
                let _ = KillTimer(Some(hwnd), TIMER_WS);
                app.ws_next();
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_THUMBS => {
                app.refresh_thumbs();
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_TIP => {
                app.show_tip();
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_ANIM => {
                app.anim_tick();
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_NAV => {
                app.nav_tick();
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_CLIP => {
                let _ = KillTimer(Some(hwnd), TIMER_CLIP);
                if let Some(seq) = app.clip_secret.take() {
                    clipboard_clear_if(hwnd, seq);
                }
                LRESULT(0)
            }
            WM_COPY_DONE => {
                let job = Box::from_raw(lp.0 as *mut CopyJob);
                app.finish_copy(*job);
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_STATUS => {
                let _ = KillTimer(Some(hwnd), TIMER_STATUS);
                app.clear_status();
                LRESULT(0)
            }
            WM_SETCURSOR => {
                if HWND(wp.0 as *mut c_void) == hwnd && loword(lp.0 as usize) as u32 == HTCLIENT {
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    let _ = ScreenToClient(hwnd, &mut pt);
                    let (x, y) = (app.dip(pt.x), app.dip(pt.y));
                    let cursor = match app.hit_test(x, y) {
                        _ if app.dragging || app.col_drag.is_some() => IDC_SIZEWE,
                        Some(Act::Splitter) | Some(Act::ColResize(_)) => IDC_SIZEWE,
                        Some(Act::Search) => IDC_IBEAM,
                        Some(Act::Row(_)) | Some(Act::Chevron(_)) | Some(Act::Tab(_)) | None => IDC_ARROW,
                        Some(_) => IDC_HAND,
                    };
                    SetCursor(Some(LoadCursorW(None, cursor).unwrap()));
                    return LRESULT(1);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_MOUSEMOVE => {
                let (x, y) = dip_xy(app);
                app.on_mouse_move(x, y);
                LRESULT(0)
            }
            WM_CAPTURECHANGED if app.tab_drag.is_some() && HWND(lp.0 as *mut c_void) != hwnd => {
                app.tab_drag = None;
                app.invalidate();
                LRESULT(0)
            }
            WM_CAPTURECHANGED if app.nav_drag.is_some() && HWND(lp.0 as *mut c_void) != hwnd => {
                app.nav_drag_end(false);
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                app.tracking = false;
                app.hide_tip();
                if app.hover.is_some() {
                    app.hover = None;
                    app.invalidate();
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                app.click_mods = (wp.0 & 0x0008 != 0, wp.0 & 0x0004 != 0); // MK_CONTROL, MK_SHIFT
                let (x, y) = dip_xy(app);
                app.on_click(x, y, msg == WM_LBUTTONDBLCLK);
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if app.tab_drag.is_some() {
                    app.tab_drag_end();
                    return LRESULT(0);
                }
                if app.nav_drag.is_some() {
                    app.nav_drag_end(true);
                    return LRESULT(0);
                }
                if app.dragging {
                    app.dragging = false;
                    let _ = ReleaseCapture();
                }
                if app.col_drag.take().is_some() {
                    let _ = ReleaseCapture();
                    app.save();
                    app.invalidate();
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let (x, y) = dip_xy(app);
                app.on_right_click(x, y);
                LRESULT(0)
            }
            WM_MBUTTONUP => {
                let (x, y) = dip_xy(app);
                if let Some(Act::Tab(i)) | Some(Act::CloseTab(i)) = app.hit_test(x, y) {
                    if i > 0 {
                        app.close_tab(i - 1);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let mut pt = POINT { x: get_x_lparam(lp), y: get_y_lparam(lp) };
                let _ = ScreenToClient(hwnd, &mut pt);
                app.on_wheel(hiword(wp.0) as i16 as i32, app.dip(pt.x), app.dip(pt.y));
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if app.on_key(VIRTUAL_KEY(wp.0 as u16)) {
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_SETFOCUS | WM_KILLFOCUS => {
                app.invalidate();
                LRESULT(0)
            }
            WM_ACTIVATE => {
                if loword(wp.0) as u32 != WA_INACTIVE && !IsWindowEnabled(hwnd).as_bool() {
                    // È aperta una finestra modale: riporta lì l'attivazione.
                    if let Ok(popup) = GetWindow(hwnd, GW_ENABLEDPOPUP) {
                        let _ = SetForegroundWindow(popup);
                    }
                    return LRESULT(0);
                }
                if loword(wp.0) as u32 == WA_INACTIVE {
                    let f = GetFocus();
                    if !f.is_invalid() && (f == hwnd || IsChild(hwnd, f).as_bool()) {
                        app.last_focus = f;
                    }
                } else if IsWindow(Some(app.last_focus)).as_bool() && IsWindowVisible(app.last_focus).as_bool() {
                    let _ = SetFocus(Some(app.last_focus));
                } else if app.active > 0 {
                    app.sessions[app.active - 1].focus();
                } else {
                    let _ = SetFocus(Some(app.search));
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                app.restore();
                if app.on_close() {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                crate::traypeek::close();
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(p));
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// Scelta di una cartella (finestra di Windows "Seleziona cartella").
pub fn pick_folder(owner: HWND, title: &str) -> Option<std::path::PathBuf> {
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::*;
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dlg.GetOptions().ok()?;
        let _ = dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST);
        let t = w(title);
        let _ = dlg.SetTitle(t.pcwstr());
        dlg.Show(Some(owner)).ok()?;
        let item = dlg.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(std::path::PathBuf::from)
    }
}

#[cfg(test)]
mod filter_tests {
    use super::*;

    #[test]
    fn moved_folder_nests_and_rejects_cycles() {
        use super::moved_folder;
        assert_eq!(moved_folder("A", "B").as_deref(), Some("B/A"));
        assert_eq!(moved_folder("A/B", "C/D").as_deref(), Some("C/D/B"));
        assert_eq!(moved_folder("A/B", "").as_deref(), Some("B"));
        assert_eq!(moved_folder("A/B/C", "A").as_deref(), Some("A/C"));
        // Nome che inizia allo stesso modo: non è una sottocartella.
        assert_eq!(moved_folder("A", "AB").as_deref(), Some("AB/A"));
        // Già lì, su se stessa, dentro una propria sottocartella.
        assert_eq!(moved_folder("A", ""), None);
        assert_eq!(moved_folder("A/B", "A"), None);
        assert_eq!(moved_folder("A", "A"), None);
        assert_eq!(moved_folder("A", "A/B/C"), None);
    }

    #[test]
    fn parses_filters() {
        let t = parse_filter(r#"server -spenta os:ubuntu supporto:"in scadenza" -tipo:rdp referente: "business unit":vendite 10.0.1"#);
        let f = |field: Option<&str>, value: &str, neg: bool| FilterTerm { field: field.map(|s| s.to_string()), value: value.into(), neg };
        assert_eq!(
            t,
            vec![
                f(None, "server", false),
                f(None, "spenta", true),
                f(Some("os"), "ubuntu", false),
                f(Some("supporto"), "in scadenza", false),
                f(Some("tipo"), "rdp", true),
                f(Some("referente"), "", false),
                f(Some("business unit"), "vendite", false),
                f(None, "10.0.1", false),
            ]
        );
        assert_eq!(parse_filter("-"), vec![f(None, "-", false)]);
        assert_eq!(parse_filter(":x"), vec![f(None, ":x", false)]);
        assert_eq!(parse_filter("https://host"), vec![f(None, "https://host", false)]);
        assert_eq!(f(Some("supporto"), "in scadenza", false).to_text(), r#"supporto:"in scadenza""#);
    }
}
