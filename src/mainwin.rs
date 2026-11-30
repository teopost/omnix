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
use crate::vcenter::{self, Vm};
use crate::gfx::{glyph, Align, Canvas, Font, Painter, R};
use crate::rdp::RdpSession;
use crate::session::*;
use crate::store::{Connection, Protocol, Store};
use crate::term::{ssh_command_line, AskPass, TermSession};
use crate::theme::{self, pal};
use crate::util::*;

const CLASS: PCWSTR = windows::core::w!("OmnixMain");
const ID_SEARCH: i32 = 10;

// Layout (DIP)
const HEADER_H: f32 = 54.0;
const SEARCH_H: f32 = 34.0;
const LIST_Y: f32 = HEADER_H + SEARCH_H + 12.0;
const ROW_H: f32 = 30.0;
const TABBAR_H: f32 = 42.0;
const STATUS_H: f32 = 28.0;

// Comandi (menu e scorciatoie)
const M_NEW_RDP: u16 = 1001;
const M_NEW_SSH: u16 = 1002;
const M_NEW_VNC: u16 = 1004;
const M_NEW_MENU: u16 = 1003;
const M_IMPORT: u16 = 1010;
const M_OPEN_DATA: u16 = 1011;
const M_IMPORT_RDM: u16 = 1012;
const M_DATA_DIR: u16 = 1013;
const M_DATA_DEFAULT: u16 = 1014;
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
const M_NEXT_TAB: u16 = 1204;
const M_PREV_TAB: u16 = 1205;
const M_SEARCH: u16 = 1206;
const M_DASHBOARD: u16 = 1207;
const M_THEME_SYSTEM: u16 = 1401;
const M_THEME_DARK: u16 = 1402;
const M_THEME_LIGHT: u16 = 1403;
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
const M_LANG_SYSTEM: u16 = 1514;
/// Dashboard: alterna Dettagli / Overview (Ctrl+Maiusc+O).
const M_OVERVIEW: u16 = 1517;
/// Impostazioni 1Password e collegamento di una connessione a un elemento.
const M_ONEPASS: u16 = 1518;
const M_OP_LINK: u16 = 1519;
const M_RDP_RETRY: u16 = 1520;
const M_UPDATE_CHECK: u16 = 1521;
const M_UPDATE_AUTO: u16 = 1522;
const M_LANG_IT: u16 = 1515;
const M_LANG_EN: u16 = 1516;
/// Clic sul fumetto della notifica (lParam di WM_TRAY).
const NIN_BALLOONUSERCLICK_: u32 = 0x0405;
/// Invio o barra spaziatrice sull'icona selezionata da tastiera.
const NIN_KEYSELECT_: u32 = 0x0401;
const FRAME_CLASS: PCWSTR = windows::core::w!("OmnixSessionWindow");
/// Voce del menu di sistema delle finestre separate (multiplo di 16, < 0xF000).
const SC_REATTACH: usize = 0x0110;
const M_ICON: u16 = 1508;
const NAV_AUTO_HIDE_W: f32 = 820.0;
const M_TERM_STYLE: u16 = 1505;
const M_VCENTER: u16 = 1502;
const M_SYNC: u16 = 1503;
const M_ADD_VC: u16 = 1504;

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
/// Indice 1Password pronto (thread): lParam = Box<(bool interattivo, Result<OpIndex, String>)>.
const WM_OP_INDEX: u32 = WM_APP + 206;
/// Esito del controllo aggiornamenti (lParam = Box<(manuale, risultato)>).
const WM_UPDATE_CHECKED: u32 = WM_APP + 207;
/// Setup della nuova versione scaricato (lParam = Box<Result<percorso, errore>>).
const WM_UPDATE_READY: u32 = WM_APP + 208;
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
const CLIP_SECRET_MS: u32 = 30_000;
const TIMER_STATUS: usize = 1;
const TIMER_THUMBS: usize = 2;
/// Anteprima sopra l'icona di notifica: chiusura quando il mouse se ne va e aggiornamento.
const TIMER_PEEK: usize = 6;
/// Controllo periodico degli aggiornamenti.
const TIMER_UPDATE: usize = 7;
/// Controllo del file dati cambiato da fuori (sincronizzazione da un altro PC).
const TIMER_DISK: usize = 8;
const UPDATE_EVERY_MS: u32 = 12 * 60 * 60 * 1000;
const ZOOM_MIN: f32 = 180.0;
const ZOOM_MAX: f32 = 620.0;
const TABLE_ROW_H: f32 = 34.0;
/// Icona nell'area di notifica.
const WM_TRAY: u32 = WM_APP + 320;
const HOTKEY_SPOTLIGHT: i32 = 1;
const M_SPOTLIGHT: u16 = 1601;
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
    result: Result<Vec<Vm>, String>,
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
}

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
}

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
    op_index: crate::onepass::OpIndex,
    op_indexing: bool,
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
    crate::rdp::set_auto_reconnect(!ui.rdp_no_retry);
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
        active: 0,
        last_focus: HWND::default(),
        status: None,
        syncing: HashSet::new(),
        sync_interactive: HashSet::new(),
        clip_secret: None,
        op_index: crate::onepass::OpIndex::load(),
        op_indexing: false,
        dash_scroll: 0.0,
        dash_h: Cell::new(0.0),
        icon_big: HICON::default(),
        icon_small: HICON::default(),
        hotkey_ok: false,
        taskbar_created: 0,
        peek_icon: RECT::default(),
        peek_ticks: 0,
        peek_away: 0,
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
        M_VNC_CAD => glyph::KEY,
        M_ADD_VC => glyph::CLOUD,
        M_IMPORT | M_IMPORT_RDM => glyph::IMPORT,
        M_RECONNECT => glyph::REFRESH,
        M_FULLSCREEN => glyph::FULLSCREEN,
        M_DETACH => glyph::NEW_WINDOW,
        M_CLOSE_TAB => glyph::CLOSE,
        M_SPOTLIGHT => glyph::SEARCH,
        M_TOGGLE_NAV => glyph::OPEN_PANE,
        M_TERM_STYLE => glyph::TERMINAL,
        M_CREDS => glyph::KEY,
        M_RULES => glyph::FILTER,
        M_VCENTER => glyph::CLOUD,
        M_SYNC => glyph::SYNC,
        M_OPEN_DATA => glyph::FOLDER_OPEN,
        M_DATA_DIR => glyph::CLOUD,
        M_ABOUT => glyph::INFO,
        M_ONEPASS | M_OP_LINK => glyph::KEY,
        M_RDP_RETRY => glyph::REFRESH,
        M_UPDATE_CHECK => glyph::SYNC,
        M_AUTOSTART => glyph::PLAY,
        M_NOTIFY => glyph::INFO,
        _ => return None,
    })
}

fn proto_color(p: Protocol) -> u32 {
    match p {
        Protocol::Rdp => pal().rdp,
        Protocol::Ssh => pal().ssh,
        Protocol::Vnc => pal().vnc,
    }
}

fn proto_glyph(p: Protocol) -> char {
    match p {
        Protocol::Rdp => glyph::MONITOR,
        Protocol::Ssh => glyph::TERMINAL,
        Protocol::Vnc => glyph::VNC,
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
        let mut p = norm_group(path);
        loop {
            if let Some(c) = self.store.folders.get(&p).and_then(|s| crate::look::color(&s.color)) {
                return Some(c);
            }
            match p.rsplit_once('/') {
                Some((a, _)) => p = a.to_string(),
                None if !p.is_empty() => p = String::new(),
                None => return None,
            }
        }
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

    /// Profilo temporaneo per un elemento 1Password collegato o abbinato.
    fn op_cred(&self, l: &crate::onepass::OpLink) -> Credential {
        let user = self.op_index.find(l).map(|i| i.username.clone()).unwrap_or_default();
        Credential {
            name: format!("1Password · {}", l.title),
            username: user,
            source: CredSource::OnePassword,
            op_ref: l.reference(),
            op_label: l.label(),
            ..Default::default()
        }
    }

    /// Credenziale effettiva della connessione e da dove viene. Ordine: scelta a mano, elemento
    /// 1Password collegato, elemento abbinato automaticamente (corrispondenza esatta), regole,
    /// utente e password della connessione.
    fn cred_for(&self, c: &Connection) -> (Option<Credential>, String) {
        if c.credential_manual {
            return (self.store.credential(c.credential).cloned(), String::new());
        }
        if let Some(l) = &c.op_link {
            return (Some(self.op_cred(l)), t!("elemento 1Password collegato", "linked 1Password item").into());
        }
        if self.store.onepassword.auto_match {
            if let Some(it) = crate::onepass::unique_exact(c, &self.op_index) {
                return (Some(self.op_cred(&it.link())), t!("abbinato in 1Password", "matched in 1Password").into());
            }
        }
        match self.store.effective_credential(c) {
            (id, Some(r)) => (self.store.credential(id).cloned(), tf!("regola «{}»", "rule \"{}\"", r.title())),
            (id, None) => (self.store.credential(id).cloned(), String::new()),
        }
    }

    /// Cosa sceglierebbe "Automatica" per questa connessione (testo per l'editor).
    fn auto_hint(&self, c: &Connection) -> String {
        let mut probe = c.clone();
        probe.credential_manual = false;
        probe.credential = 0;
        probe.op_link = None;
        match self.cred_for(&probe) {
            (Some(cr), origin) if !origin.is_empty() => tf!("{}, da {origin}.", "{}, from {origin}.", cr.name),
            _ => t!(
                "nessuna regola corrisponde, quindi utente e password qui sotto (Impostazioni › Regole…).",
                "no rule matches, so the username and password below are used (Settings › Rules…)."
            )
            .into(),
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
        self.nav_peek = false;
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
                }
            })
            .collect();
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
        }
        theme::style_control(self.search, theme::ControlKind::Edit);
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
                filter.is_empty()
                    || [&c.name, &c.host, &c.group, &c.username, &c.notes].iter().any(|f| f.to_lowercase().contains(&filter))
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

        // Visita ricorsiva: cartelle (ordinate) poi connessioni a ogni livello.
        fn visit(
            path: &str,
            depth: usize,
            folders: &BTreeSet<String>,
            conns: &[&Connection],
            collapsed: &HashSet<String>,
            out: &mut Vec<Row>,
        ) {
            let children: Vec<&String> = folders
                .iter()
                .filter(|f| {
                    if path.is_empty() {
                        !f.contains('/')
                    } else {
                        f.starts_with(&format!("{path}/")) && !f[path.len() + 1..].contains('/')
                    }
                })
                .collect();
            for f in children {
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
                    visit(f, depth + 1, folders, conns, collapsed, out);
                }
            }
            for c in conns.iter().filter(|c| norm_group(&c.group) == path) {
                out.push(Row {
                    key: Key::Conn(c.id),
                    depth,
                    label: c.display_name(),
                    sub: if c.name.trim().is_empty() || c.name.eq_ignore_ascii_case(&c.host) { String::new() } else { c.host.clone() },
                    proto: Some(c.protocol),
                    expanded: false,
                    count: 0,
                    dim: c.vm.as_ref().map(|v| !v.powered_on()).unwrap_or(false),
                });
            }
        }
        let collapsed = if filter.is_empty() { &self.collapsed } else { &self.search_collapsed };
        let mut rows = Vec::new();
        let mut favs: Vec<&&Connection> = conns.iter().filter(|c| c.favorite).collect();
        if !favs.is_empty() {
            favs.sort_by_key(|c| c.display_name().to_lowercase());
            let expanded = !collapsed.contains(FAV_SECTION);
            rows.push(Row { key: Key::Favs, depth: 0, label: t!("Preferiti", "Favorites").into(), sub: String::new(), proto: None, expanded, count: favs.len(), dim: false });
            if expanded {
                for c in favs {
                    rows.push(Row {
                        key: Key::Fav(c.id),
                        depth: 1,
                        label: c.display_name(),
                        sub: if c.name.trim().is_empty() || c.name.eq_ignore_ascii_case(&c.host) { String::new() } else { c.host.clone() },
                        proto: Some(c.protocol),
                        expanded: false,
                        count: 0,
                        dim: c.vm.as_ref().map(|v| !v.powered_on()).unwrap_or(false),
                    });
                }
            }
        }
        visit("", 0, &folders, &conns, collapsed, &mut rows);
        self.rows = rows;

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
            Some(Key::Favs) | None => String::new(),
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
                    || matches!((&self.hover, &row.key), (Some(Act::Disconnect(a)), Key::Conn(b) | Key::Fav(b)) if a == b);
                if Some(i) == sel {
                    p.round(rr, 6.0, c.selected);
                    p.round(R::new(rr.x, rr.y + 7.0, 3.0, rr.h - 14.0), 1.5, c.accent);
                } else if hovered {
                    p.round(rr, 6.0, c.hover);
                }
                let indent = rr.x + 6.0 + row.depth as f32 * 16.0;
                match &row.key {
                    Key::Favs => {
                        let ch = R::new(indent, y, 16.0, rr.h);
                        p.icon(if row.expanded { glyph::CHEVRON_DOWN } else { glyph::CHEVRON_RIGHT }, ch, Font::IconSmall, c.text_dim);
                        self.hit_in(ch, list, Act::Chevron(i));
                        p.icon(GLYPH_STAR, R::new(indent + 16.0, y, 22.0, rr.h), Font::Icon, STAR_COLOR);
                        let cnt = row.count.to_string();
                        let cw = crate::gfx::measure(&cnt, Font::Small) + 12.0;
                        p.text(&row.label, R::new(indent + 42.0, y, rr.right() - indent - 48.0 - cw, rr.h), Font::BodyBold, c.text, Align::Left);
                        p.round(R::new(rr.right() - cw - 6.0, y + 7.0, cw, rr.h - 14.0), 7.0, c.hover);
                        p.text(&cnt, R::new(rr.right() - cw - 6.0, y, cw, rr.h), Font::Small, c.text_dim, Align::Center);
                    }
                    Key::Folder(_) => {
                        let ch = R::new(indent, y, 16.0, rr.h);
                        p.icon(if row.expanded { glyph::CHEVRON_DOWN } else { glyph::CHEVRON_RIGHT }, ch, Font::IconSmall, c.text_dim);
                        self.hit_in(ch, list, Act::Chevron(i));
                        let path = match &row.key {
                            Key::Folder(p) => p.as_str(),
                            _ => "",
                        };
                        let fcol = self.folder_color(path);
                        let fglyph = self.store.folders.get(path).and_then(|s| crate::look::icon(&s.icon));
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
                        let sw = if row.sub.is_empty() { 0.0 } else { crate::gfx::measure(&row.sub, Font::Small) };
                        if sw > 0.0 && x0 + lw + 12.0 + sw < right {
                            p.text(&row.sub, R::new(right - sw, y, sw, rr.h), Font::Small, c.text_faint, Align::Right);
                        }
                        p.text(&row.label, R::new(x0, y, right - x0, rr.h), Font::Body, if row.dim { c.text_faint } else { ccol.unwrap_or(c.text) }, Align::Left);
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
        let dash_w = 132.0;
        let n = self.sessions.len() as f32;
        let avail = (w - x0 - dash_w - 16.0).max(0.0);
        let tw = if n > 0.0 { (avail / n).clamp(90.0, 230.0) } else { 0.0 };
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
            let fg = if active { c.text } else { c.text_dim };
            let ty = R::new(r.x, r.y, r.w, r.h - 2.0);
            if idx == 0 {
                p.icon(glyph::HOME, R::new(r.x + 10.0, ty.y, 20.0, ty.h), Font::Icon, if active { c.accent } else { fg });
                let label = if self.overview && !self.sessions.is_empty() { "Overview" } else { "Dashboard" };
                p.text(label, R::new(r.x + 36.0, ty.y, r.w - 44.0, ty.h), Font::Body, fg, Align::Left);
                self.hit(r, Act::Tab(0));
                continue;
            }
            let s = &self.sessions[idx - 1];
            let proto = s.conn().protocol;
            let stored = self.store.get(s.conn().id);
            let tcol = self.tab_color(s);
            if let Some(col) = tcol {
                // Scheda colorata: tinta leggera sullo sfondo.
                let tr = if active { r } else { R::new(r.x, r.y + 2.0, r.w, r.h - 6.0) };
                p.round_a(tr, if active { 8.0 } else { 7.0 }, col, if active { 0.22 } else { 0.14 });
                if active {
                    p.fill_a(R::new(r.x, r.bottom() - 8.0, r.w, 8.0), col, 0.22);
                }
            }
            let ir = R::new(r.x + 10.0, ty.y, 20.0, ty.h);
            p.icon(stored.map(|cn| self.conn_glyph(cn)).unwrap_or(proto_glyph(proto)), ir, Font::Icon, tcol.unwrap_or(proto_color(proto)));
            if let Some(col) = tcol {
                // Striscia colorata sotto la scheda, come nelle schede colorate di macOS.
                p.round(R::new(r.x + 8.0, r.bottom() - 3.0, r.w - 16.0, 3.0), 1.5, col);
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
            p.text(&s.title(), R::new(r.x + 36.0, ty.y, title_w, ty.h), Font::Body, fg, Align::Left);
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
        } else if self.active > 0 {
            let s = &self.sessions[self.active - 1];
            let cn = s.conn();
            let st = s.status();
            p.circle(r.x + 16.0, r.y + r.h / 2.0, 4.0, status_color(st));
            let user = if cn.username.is_empty() { String::new() } else { format!("{}@", cn.username) };
            let txt = format!("{}  ·  {}  ·  {}{}:{}", status_label(st), cn.protocol.label(), user, cn.host, cn.effective_port());
            p.text(&txt, R::new(r.x + 28.0, r.y, r.w - rw - 36.0, r.h), Font::Small, c.text_dim, Align::Left);
        } else if let Some((msg, color)) = &self.status {
            p.circle(r.x + 16.0, r.y + r.h / 2.0, 4.0, *color);
            p.text(msg, R::new(r.x + 28.0, r.y, r.w - rw - 36.0, r.h), Font::Small, c.text_dim, Align::Left);
        } else if !self.syncing.is_empty() {
            p.circle(r.x + 16.0, r.y + r.h / 2.0, 4.0, c.warn);
            p.text(t!("Sincronizzazione vCenter in corso…", "Syncing vCenter…"), R::new(r.x + 28.0, r.y, r.w - rw - 36.0, r.h), Font::Small, c.text_dim, Align::Left);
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
        p.clip(area, || {
            let cw = (area.w - 72.0).min(1100.0);
            let x = area.x + 36.0;
            let y = area.y + 32.0 - self.dash_scroll;
            let bottom = match &self.sel {
                Some(Key::Conn(id) | Key::Fav(id)) => match self.store.get(*id) {
                    Some(conn) => self.draw_conn_page(p, conn, x, y, cw),
                    None => y,
                },
                Some(Key::Folder(path)) => self.draw_folder_page(p, path, x, y, cw, area),
                Some(Key::Favs) | None => self.draw_welcome(p, x, y, cw),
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

    fn card(&self, p: &Painter, x: f32, y: f32, w: f32, title: &str, rows: &[(char, String, String)]) -> f32 {
        let c = pal();
        let card = R::new(x, y, w, 44.0 + rows.len() as f32 * 38.0);
        p.round(card, 10.0, c.card);
        p.round_stroke(card, 10.0, c.border, 1.0);
        p.text(title, R::new(x + 20.0, y + 12.0, w - 40.0, 20.0), Font::SmallBold, c.text_faint, Align::Left);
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
        let badge = R::new(x, y, 60.0, 60.0);
        p.round_a(badge, 16.0, pc, 0.16);
        p.icon(proto_glyph(conn.protocol), badge, Font::IconLarge, pc);
        p.text(&conn.display_name(), R::new(x + 78.0, y + 2.0, cw - 78.0 - 160.0, 34.0), Font::Title, c.text, Align::Left);
        let mut sub = format!("{}  ·  {}:{}", conn.protocol.label(), conn.host, conn.effective_port());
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

        let mut rows: Vec<(char, String, String)> = vec![(glyph::GLOBE, "Host".into(), format!("{}:{}", conn.host, conn.effective_port()))];
        let (cred, origin) = self.cred_for(conn);
        match cred.as_ref() {
            Some(cr) => {
                let how = if origin.is_empty() { String::new() } else { format!("  ({origin})") };
                rows.push((glyph::KEY, t!("Credenziale", "Credential").into(), format!("{}{how}", cr.name)));
                rows.push((glyph::PERSON, t!("Utente", "User").into(), cr.user_label()));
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
            }
            Protocol::Ssh => {
                rows.push((glyph::KEY, t!("Chiave privata", "Private key").into(), if conn.identity_file.is_empty() { t!("Predefinita / ssh-agent", "Default / ssh-agent").into() } else { conn.identity_file.clone() }));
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
                    (glyph::GLOBE, t!("Rete", "Network").into(), [vm.dns_name.as_str(), vm.ip.as_str()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join("  ·  ")),
                    (glyph::FOLDER, "Datacenter".into(), if vm.folder.is_empty() { vm.datacenter.clone() } else { format!("{}  ›  {}", vm.datacenter, vm.folder.replace('/', " › ")) }),
                ];
                let label = |k: &str| match k {
                    "company" => t!("Azienda", "Company").to_string(),
                    "bu" | "business unit" => "BU".to_string(),
                    "referente" => t!("Referente", "Contact").to_string(),
                    "servizi" => t!("Servizi", "Services").to_string(),
                    other => {
                        let mut s = other.to_string();
                        if let Some(f) = s.get_mut(0..1) {
                            f.make_ascii_uppercase();
                        }
                        s
                    }
                };
                const MAIN: [&str; 7] = ["company", "bu", "business unit", "referente", "servizi", "accesso remoto", "dominio"];
                for k in MAIN {
                    if let Some(v) = vm.fields.get(k) {
                        r.push((if k == "accesso remoto" || k == "dominio" { glyph::KEY } else { glyph::PERSON }, label(k), v.replace('\n', " ")));
                    }
                }
                for (k, v) in &vm.fields {
                    if !MAIN.contains(&k.as_str()) && !["note", "xdconfig", "veeam"].contains(&k.as_str()) && v.len() < 160 {
                        r.push((glyph::NOTE, label(k), v.replace('\n', " ")));
                    }
                }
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

    /// Colonne visibili della tabella cartella: (id, titolo, x relativa, larghezza).
    fn table_columns(w: f32) -> Vec<(u8, &'static str, f32, f32)> {
        // (id, titolo, larghezza minima, peso per lo spazio in più)
        let all: [(u8, &str, f32, f32); 8] = [
            (0, t!("Nome", "Name"), 200.0, 3.0),
            (1, "Host", 150.0, 2.0),
            (2, t!("Tipo", "Type"), 64.0, 0.0),
            (3, t!("Stato", "Status"), 120.0, 0.0),
            (4, t!("Utente", "User"), 140.0, 1.5),
            (5, t!("Credenziale", "Credential"), 120.0, 1.0),
            (6, t!("Sottocartella", "Subfolder"), 140.0, 1.5),
            (7, t!("Ultimo uso", "Last used"), 110.0, 0.0),
        ];
        // Con poco spazio si tolgono prima le colonne meno importanti.
        let drop_order = [6u8, 7, 2, 5, 4, 3];
        let mut cols: Vec<(u8, &str, f32, f32)> = all.to_vec();
        let avail = w - 16.0;
        for d in drop_order {
            if cols.iter().map(|c| c.2).sum::<f32>() <= avail {
                break;
            }
            cols.retain(|c| c.0 != d);
        }
        let extra = (avail - cols.iter().map(|c| c.2).sum::<f32>()).max(0.0);
        let weights: f32 = cols.iter().map(|c| c.3).sum::<f32>().max(1.0);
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

    fn user_of(&self, c: &Connection) -> String {
        if let Some(cr) = self.cred_for(c).0 {
            return cr.user_label();
        }
        match (c.domain.is_empty(), c.username.is_empty()) {
            (_, true) => String::new(),
            (true, false) => c.username.clone(),
            (false, false) => format!("{}\\{}", c.domain, c.username),
        }
    }

    fn credential_of(&self, c: &Connection) -> String {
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
                g == path || g.starts_with(&format!("{path}/"))
            })
            .filter(|cn| filter.is_empty() || cn.display_name().to_lowercase().contains(&filter) || cn.host.to_lowercase().contains(&filter))
            .collect();
        let rel = |cn: &Connection| norm_group(&cn.group).get(path.len()..).unwrap_or("").trim_start_matches('/').replace('/', " › ");
        let (col, asc) = self.table_sort;
        conns.sort_by(|a, b| {
            let o = match col {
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
        p.text(path.rsplit('/').next().unwrap_or(path), R::new(x + 78.0, y + 2.0, cw - 78.0 - 250.0, 34.0), Font::Title, c.text, Align::Left);
        let n_rdp = conns.iter().filter(|c| c.protocol == Protocol::Rdp).count();
        let n_on = conns.iter().filter(|c| self.conn_status(c.id).is_some()).count();
        let mut sub = tf!("{}  ·  {} connessioni ({} RDP, {} SSH)  ·  {} aperte", "{}  ·  {} connections ({} RDP, {} SSH)  ·  {} open", path.replace('/', " › "), conns.len(), n_rdp, conns.len() - n_rdp, n_on);
        if !filter.is_empty() {
            sub.push_str(&tf!("  ·  filtro «{filter}»", "  ·  filter \"{filter}\""));
        }
        p.text(&sub, R::new(x + 78.0, y + 36.0, cw - 78.0, 20.0), Font::Body, c.text_dim, Align::Left);
        y += 84.0;
        if conns.is_empty() {
            p.text(if filter.is_empty() { t!("Cartella vuota.", "Empty folder.") } else { t!("Nessuna connessione corrisponde al filtro.", "No connections match the filter.") }, R::new(x, y, cw, 24.0), Font::Body, c.text_faint, Align::Left);
            return y + 24.0;
        }

        let cols = Self::table_columns(cw);
        let head_h = 36.0;
        let table = R::new(x, y, cw, head_h + conns.len() as f32 * TABLE_ROW_H + 6.0);
        p.round(table, 10.0, c.card);
        p.round_stroke(table, 10.0, c.border, 1.0);
        for &(id, title, cx, w) in &cols {
            let hr = R::new(x + cx, y, w, head_h);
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
            if self.table_sel == Some(cn.id) {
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
                        p.text(&cn.display_name(), R::new(cr.x + 24.0, ry, cr.w - 24.0, TABLE_ROW_H), Font::Body, if off { fg } else { ccol.unwrap_or(fg) }, Align::Left);
                    }
                    1 => p.text(&cn.host, cr, Font::Body, c.text_dim, Align::Left),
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
                    _ => {}
                }
            }
            self.hit(rr, act);
        }
        let _ = Act::Folder(String::new());
        p.text(
            t!(
                "Doppio clic per connettere  ·  clic sui titoli per ordinare  ·  la ricerca in alto filtra la tabella",
                "Double-click to connect  ·  click a column header to sort  ·  the search box above filters the table"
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
    }

    /// Cartella di una riga del navigatore ("" = radice).
    fn row_folder(&self, i: usize) -> Option<String> {
        match &self.rows.get(i)?.key {
            Key::Folder(p) => Some(p.clone()),
            Key::Conn(id) => self.store.get(*id).map(|c| c.group.clone()),
            Key::Favs | Key::Fav(_) => None,
        }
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
        let target = if x < 0.0 || x > self.sb() || y < list.y || y > list.bottom() {
            None
        } else {
            let i = ((y - list.y - 4.0 + self.nav_scroll) / ROW_H).floor();
            if i >= 0.0 && (i as usize) < self.rows.len() { self.row_folder(i as usize) } else { Some(String::new()) }
        };
        let key = self.nav_drag.as_ref().map(|d| d.key.clone());
        let target = target.filter(|t| match &key {
            // Una cartella non può finire dentro se stessa, né restare dov'è.
            Some(Key::Folder(p)) => t != p && !t.starts_with(&format!("{p}/")) && parent_folder(p) != t.as_str(),
            Some(Key::Conn(id)) => self.store.get(*id).map(|c| c.group != *t).unwrap_or(false),
            _ => false,
        });
        if let Some(d) = self.nav_drag.as_mut() {
            d.target = target;
        }
        unsafe {
            let ok = self.nav_drag.as_ref().map(|d| d.target.is_some()).unwrap_or(false);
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
        if drop && d.active {
            if let Some(t) = d.target {
                self.move_to_folder(&d.key, &t);
            }
        }
        self.invalidate();
    }

    /// Sposta una connessione o una cartella (con tutto il contenuto) in `target`.
    fn move_to_folder(&mut self, key: &Key, target: &str) {
        let shown = if target.is_empty() { t!("radice", "root").to_string() } else { target.replace('/', " › ") };
        let vc_msg = t!(
            "Le VM importate da vCenter restano nelle cartelle decise dalla sincronizzazione (Sorgenti vCenter › Raggruppa per).",
            "VMs imported from vCenter stay in the folders set by the sync (vCenter sources › Group by)."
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
                if self.store.connections.iter().any(|c| inside(&c.group) && c.is_synced()) {
                    self.set_status(&tf!("La cartella contiene VM di vCenter: non si può spostare. {vc_msg}", "The folder contains vCenter VMs and can't be moved. {vc_msg}"), pal().warn);
                    return;
                }
                let name = path.rsplit('/').next().unwrap_or(path);
                let new_path = if target.is_empty() { name.to_string() } else { format!("{target}/{name}") };
                if self.store.connections.iter().any(|c| c.group == new_path || c.group.starts_with(&format!("{new_path}/"))) {
                    self.set_status(&tf!("Esiste già una cartella «{name}» in {shown}.", "A folder named \"{name}\" already exists in {shown}."), pal().warn);
                    return;
                }
                for c in self.store.connections.iter_mut().filter(|c| inside(&c.group)) {
                    c.group = format!("{new_path}{}", &c.group[path.len()..]);
                }
                // Colore e icona delle cartelle spostate.
                let styled: Vec<String> = self.store.folders.keys().filter(|g| inside(g)).cloned().collect();
                for g in styled {
                    if let Some(st) = self.store.folders.remove(&g) {
                        self.store.folders.insert(format!("{new_path}{}", &g[path.len()..]), st);
                    }
                }
                // Mantiene lo stato chiuso/aperto delle sottocartelle.
                let moved: Vec<String> = self.collapsed.iter().filter(|g| inside(g)).cloned().collect();
                for g in moved {
                    self.collapsed.remove(&g);
                    self.collapsed.insert(format!("{new_path}{}", &g[path.len()..]));
                }
                self.sel = Some(Key::Folder(new_path));
                self.set_status(&tf!("Cartella «{name}» spostata in {shown}.", "Folder \"{name}\" moved to {shown}."), pal().ok);
            }
            Key::Favs | Key::Fav(_) => return,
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
        let g = match d.key {
            Key::Folder(_) => glyph::FOLDER,
            Key::Conn(id) => self.store.get(id).map(|c| proto_glyph(c.protocol)).unwrap_or(glyph::FOLDER),
            Key::Favs | Key::Fav(_) => GLYPH_STAR,
        };
        let tw = crate::gfx::measure(&d.label, Font::Body).min(260.0);
        let r = R::new(d.pos.0 + 14.0, d.pos.1 + 8.0, tw + 44.0, 30.0);
        p.round_a(r, 8.0, c.card, 0.96);
        p.round_stroke(r, 8.0, if d.target.is_some() { c.accent } else { c.border }, 1.0);
        p.icon(g, R::new(r.x + 6.0, r.y, 24.0, r.h), Font::IconSmall, c.text_dim);
        p.text(&d.label, R::new(r.x + 32.0, r.y, tw + 4.0, r.h), Font::Body, c.text, Align::Left);
    }

    fn on_click(&mut self, x: f32, y: f32, double: bool) {
        let Some(act) = self.hit_test(x, y) else { return };
        match act {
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
                    self.table_sel = Some(id);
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
                self.sel = Some(key.clone());
                if double {
                    match key {
                        Key::Conn(id) | Key::Fav(id) => self.connect_id(id),
                        Key::Folder(p) => self.toggle_folder(&p),
                        Key::Favs => self.toggle_folder(FAV_SECTION),
                    }
                } else if matches!(key, Key::Conn(_) | Key::Folder(_)) {
                    // Possibile inizio di un trascinamento.
                    self.nav_drag = Some(NavDrag { key, label: self.rows[i].label.clone(), start: (x, y), pos: (x, y), active: false, target: None });
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                }
                self.invalidate();
            }
            Act::Chevron(i) => match self.rows[i].key.clone() {
                Key::Folder(p) => self.toggle_folder(&p),
                Key::Favs => self.toggle_folder(FAV_SECTION),
                _ => {}
            },
            Act::Tab(i) => {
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
        }
    }

    fn on_right_click(&mut self, x: f32, y: f32) {
        match self.hit_test(x, y) {
            Some(Act::Row(i)) | Some(Act::Chevron(i)) => {
                self.sel = Some(self.rows[i].key.clone());
                self.invalidate();
                self.nav_menu();
            }
            Some(Act::TableRow(id)) => {
                self.table_sel = Some(id);
                self.invalidate();
                self.table_menu(id);
            }
            Some(Act::Tab(i)) | Some(Act::CloseTab(i)) if i > 0 => {
                self.select_tab(i);
                self.tab_menu();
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
                self.sel = Some(self.rows[i].key.clone());
                self.dash_scroll = 0.0;
                self.ensure_visible(i);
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
                                }
                            }
                        }
                        Key::Conn(id) if vk == VK_LEFT => {
                            let g = self.store.get(id).map(|c| norm_group(&c.group)).unwrap_or_default();
                            if !g.is_empty() {
                                self.sel = Some(Key::Folder(g));
                            }
                        }
                        Key::Favs => {
                            if (vk == VK_RIGHT) != self.rows[i].expanded {
                                self.toggle_folder(FAV_SECTION);
                            }
                        }
                        Key::Fav(_) if vk == VK_LEFT => self.sel = Some(Key::Favs),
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
            (0, "", true, false),
            (M_ADD_VC, t!("Aggiungi vCenter…", "Add vCenter…"), true, false),
            (M_IMPORT_RDM, t!("Importa da Remote Desktop Manager…", "Import from Remote Desktop Manager…"), true, false),
            (M_IMPORT, t!("Importa da CSV…", "Import from CSV…"), true, false),
        ]);
    }

    fn settings_menu(&self) {
        self.settings_popup();
    }

    /// Voci del menu impostazioni prima di lingua e informazioni.
    fn settings_items(&self) -> Vec<crate::menu::Item> {
        let mode = self.store.ui.theme.as_str();
        Self::menu_items(&[
            (M_THEME_SYSTEM, t!("Tema: come il sistema", "Theme: system"), true, mode != "dark" && mode != "light"),
            (M_THEME_DARK, t!("Tema: scuro", "Theme: dark"), true, mode == "dark"),
            (M_THEME_LIGHT, t!("Tema: chiaro", "Theme: light"), true, mode == "light"),
            (0, "", true, false),
            (M_SPOTLIGHT, if self.hotkey_ok { t!("Ricerca rapida\tAlt+Spazio", "Quick search\tAlt+Space") } else { t!("Ricerca rapida", "Quick search") }, true, false),
            (M_TOGGLE_NAV, if self.sb() > 0.0 {
                    t!("Nascondi pannello connessioni\tCtrl+Maiusc+B", "Hide connections panel\tCtrl+Shift+B")
                } else {
                    t!("Mostra pannello connessioni\tCtrl+Maiusc+B", "Show connections panel\tCtrl+Shift+B")
                }, true, false),
            (M_NAV_AUTOHIDE, t!("Nascondi automaticamente il pannello", "Auto-hide panel"), true, self.store.ui.nav_autohide),
            (M_AUTOSTART, t!("Avvia con Windows", "Start with Windows"), true, autostart_get().is_some()),
            (M_RDP_RETRY, t!("Riconnetti da solo le sessioni RDP cadute", "Automatically reconnect dropped RDP sessions"), true, !self.store.ui.rdp_no_retry),
            (M_NOTIFY, t!("Notifica la fine dei comandi lunghi", "Notify when long commands finish"), true, !self.store.ui.notify_off),
            (0, "", true, false),
            (M_TERM_STYLE, t!("Aspetto terminale…", "Terminal appearance…"), true, false),
            (0, "", true, false),
            (M_CREDS, t!("Credenziali…", "Credentials…"), true, false),
            (M_ONEPASS, "1Password…", true, false),
            (M_RULES, t!("Regole…", "Rules…"), true, false),
            (M_VCENTER, t!("Sorgenti vCenter…", "vCenter sources…"), true, false),
            (M_SYNC, t!("Sincronizza vCenter ora", "Sync vCenter now"), !self.store.vcenters.is_empty() && self.syncing.is_empty(), false),
            (0, "", true, false),
            (M_IMPORT_RDM, t!("Importa da Remote Desktop Manager…", "Import from Remote Desktop Manager…"), true, false),
            (M_IMPORT, t!("Importa da CSV…", "Import from CSV…"), true, false),
            (M_DATA_DIR, t!("Cartella dati (es. Dropbox, Google Drive)…", "Data folder (e.g. Dropbox, Google Drive)…"), Store::portable_path().is_none(), false),
            (M_DATA_DEFAULT, t!("Riporta i dati nella cartella predefinita", "Move data back to the default folder"), Store::custom_dir().is_some() && Store::portable_path().is_none(), false),
            (M_OPEN_DATA, t!("Apri cartella dati", "Open data folder"), true, false),
        ])
    }

    /// Menu impostazioni: voci fisse più il sottomenu della lingua.
    fn settings_popup(&self) {
        let cur = self.store.ui.lang.as_str();
        let langs = vec![
            crate::menu::Item::new(M_LANG_SYSTEM, t!("Come Windows", "Same as Windows"), true, cur != "it" && cur != "en"),
            crate::menu::Item::new(M_LANG_IT, "Italiano", true, cur == "it"),
            crate::menu::Item::new(M_LANG_EN, "English", true, cur == "en"),
        ];
        let mut items = self.settings_items();
        items.push(crate::menu::Item::submenu(t!("Lingua · Language", "Language · Lingua"), true, langs).with_glyph(glyph::GLOBE));
        items.push(crate::menu::Item::separator());
        items.extend(Self::menu_items(&[
            (M_UPDATE_CHECK, t!("Controlla aggiornamenti…", "Check for updates…"), !self.update_busy, false),
            (M_UPDATE_AUTO, t!("Controlla gli aggiornamenti da solo", "Check for updates automatically"), true, !self.store.ui.update_off),
            (0, "", true, false),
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
        let (cur_color, cur_icon, inherited, default_glyph) = match &sel {
            Key::Favs => return,
            Key::Conn(id) | Key::Fav(id) => {
                let Some(c) = self.store.get(*id) else { return };
                (c.color.clone(), c.icon.clone(), self.folder_color(&c.group), proto_glyph(c.protocol))
            }
            Key::Folder(p) => {
                let st = self.store.folders.get(p).cloned().unwrap_or_default();
                (st.color, st.icon, self.folder_color(parent_folder(p)), glyph::FOLDER)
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
            Key::Favs => {}
            Key::Conn(id) | Key::Fav(id) => {
                if let Some(c) = self.store.connections.iter_mut().find(|c| c.id == *id) {
                    if color {
                        c.color = value;
                    } else {
                        c.icon = value;
                    }
                }
            }
            Key::Folder(p) => {
                let st = self.store.folders.entry(p.clone()).or_default();
                if color {
                    st.color = value;
                } else {
                    st.icon = value;
                }
                if st.is_empty() {
                    self.store.folders.remove(p);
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
        let items = vec![
            crate::menu::Item::new(T_CONNECT, t!("Connetti", "Connect"), true, false).with_glyph(glyph::PLAY),
            crate::menu::Item::new(T_EDIT, t!("Modifica…", "Edit…"), true, false).with_glyph(glyph::EDIT),
            crate::menu::Item::separator(),
            crate::menu::Item::new(T_SHOW, t!("Mostra nel pannello", "Show in panel"), true, false).with_glyph(glyph::OPEN_PANE),
        ];
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        match crate::menu::popup(self.hwnd, items, pt.x + 2, pt.y + 2, 0.0) {
            Some(T_CONNECT) => self.connect_id(id),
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
        let is_conn = self.selected_conn().is_some();
        let is_fav = self.selected_conn().and_then(|id| self.store.get(id)).map(|c| c.favorite).unwrap_or(false);
        let mut items: Vec<crate::menu::Item> = Self::menu_items(&[
            (M_CONNECT, t!("Connetti\tInvio", "Connect\tEnter"), is_conn, false),
            (M_EXTERNAL, t!("Connetti con client esterno", "Connect with external client"), is_conn, false),
            (0, "", true, false),
            (M_EDIT, t!("Modifica…\tF2", "Edit…\tF2"), is_conn, false),
            (M_DUPLICATE, t!("Duplica", "Duplicate"), is_conn, false),
            (M_DELETE, t!("Elimina\tCanc", "Delete\tDel"), is_conn, false),
            (0, "", true, false),
            (M_FAVORITE, if is_fav { t!("Rimuovi dai preferiti", "Remove from favorites") } else { t!("Aggiungi ai preferiti", "Add to favorites") }, is_conn, false),
            (M_OP_LINK, t!("Elemento 1Password…", "1Password item…"), is_conn, false),
        ]);
        if is_fav {
            if let Some(it) = items.iter_mut().find(|i| i.id == M_FAVORITE) {
                it.glyph = Some(glyph::UNSTAR);
            }
        }
        items.push(crate::menu::Item::submenu(t!("Copia negli appunti", "Copy to clipboard"), is_conn, Self::copy_items(M_COPY_USER)).with_glyph(glyph::COPY));
        items.extend(Self::menu_items(&[
            (0, "", true, false),
            (M_COLOR, t!("Colore…", "Color…"), self.sel.is_some(), false),
            (M_ICON, t!("Icona…", "Icon…"), self.sel.is_some(), false),
            (0, "", true, false),
            (M_NEW_RDP, t!("Nuova connessione RDP…", "New RDP connection…"), true, false),
            (M_NEW_SSH, t!("Nuova connessione SSH…", "New SSH connection…"), true, false),
            (M_NEW_VNC, t!("Nuova connessione VNC…", "New VNC connection…"), true, false),
        ]));
        self.popup_items(items);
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
        let sid = if self.active > 0 { self.sessions[self.active - 1].id() } else { 0 };
        let cur = self.tab_colors.get(&sid).cloned().unwrap_or_default();
        // Colore della connessione (o della cartella), mostrato accanto a "Come la connessione".
        let inherited = (self.active > 0).then(|| self.store.get(self.sessions[self.active - 1].conn().id)).flatten().and_then(|c| self.conn_color(c));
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
        let mut items = Self::menu_items(&[
            (M_RECONNECT, t!("Riconnetti", "Reconnect"), true, false),
            (M_FULLSCREEN, t!("Schermo intero\tCtrl+Shift+Invio", "Full screen\tCtrl+Shift+Enter"), is_rdp, false),
            (M_DETACH, t!("Apri in una finestra separata", "Open in a separate window"), true, false),
            (M_VNC_CAD, t!("Invia Ctrl+Alt+Canc", "Send Ctrl+Alt+Del"), is_vnc, false),
            (0, "", true, false),
        ]);
        items.push(Item::submenu(t!("Copia negli appunti", "Copy to clipboard"), self.active > 0, Self::copy_items(M_TAB_COPY)).with_glyph(glyph::COPY));
        items.push(Item::submenu(t!("Colore scheda", "Tab color"), self.active > 0, colors).with_glyph(glyph::PALETTE));
        items.extend(Self::menu_items(&[(0, "", true, false), (M_CLOSE_TAB, t!("Chiudi scheda\tCtrl+F4", "Close tab\tCtrl+F4"), true, false)]));
        self.popup_items(items);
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
        let title = tf!("Nuova connessione {}", "New {} connection", proto.label());
        let creds = setdlg::cred_choices(&self.store, t!("Utente e password propri", "Own username and password"));
        let hint = self.auto_hint(&c);
        if let Some((mut c, pw)) = dialogs::edit_connection(self.hwnd, &title, &c, &self.groups(), &creds, &hint, &self.store.terminal, &self.op_index) {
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
        let Some(id) = self.selected_conn() else { return };
        let Some(c) = self.store.get(id).cloned() else { return };
        let creds = setdlg::cred_choices(&self.store, t!("Utente e password propri", "Own username and password"));
        let hint = self.auto_hint(&c);
        if let Some((c, pw)) = dialogs::edit_connection(self.hwnd, &tf!("Modifica - {}", "Edit - {}", c.display_name()), &c, &self.groups(), &creds, &hint, &self.store.terminal, &self.op_index) {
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
        let Some(mut c) = self.store.get(id).cloned() else { return };
        let pw = c.password();
        c.id = self.store.alloc_id();
        c.name = tf!("{} (copia)", "{} (copy)", c.display_name());
        // La copia di una VM del vCenter è una connessione manuale: libera da spostare e
        // modificare, e la sincronizzazione non la tocca.
        c.source.clear();
        c.vm = None;
        c.favorite = false;
        if let Some(p) = pw {
            c.set_password(Some(&p));
        }
        self.sel = Some(Key::Conn(c.id));
        self.store.upsert(c);
        self.save();
        self.rebuild_rows();
    }

    fn delete_selected(&mut self) {
        let Some(id) = self.selected_conn() else { return };
        let Some(c) = self.store.get(id) else { return };
        let again = if c.is_synced() {
            t!(
                "\n\nÈ una VM del vCenter: verrà importata di nuovo alla prossima sincronizzazione.",
                "\n\nThis is a vCenter VM: it will be imported again at the next sync."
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
        match self.sel.clone() {
            Some(Key::Conn(id) | Key::Fav(id)) => self.connect_id(id),
            Some(Key::Folder(p)) => self.toggle_folder(&p),
            Some(Key::Favs) => self.toggle_folder(FAV_SECTION),
            None => {}
        }
    }

    /// Connessione rapida dal campo di ricerca quando nessuna voce corrisponde.
    fn quick_connect(&mut self, text: &str) {
        let t = text.trim();
        let (proto, rest) = if let Some(r) = t.strip_prefix("ssh ") {
            (Protocol::Ssh, r.trim())
        } else if let Some(r) = t.strip_prefix("rdp ") {
            (Protocol::Rdp, r.trim())
        } else if let Some(r) = t.strip_prefix("vnc ").or_else(|| t.strip_prefix("vnc://")) {
            (Protocol::Vnc, r.trim())
        } else if t.contains('@') {
            (Protocol::Ssh, t)
        } else {
            (Protocol::Rdp, t)
        };
        let mut c = Connection::new(proto);
        let (user, hostport) = match rest.rsplit_once('@') {
            Some((u, h)) => (u.to_string(), h.to_string()),
            None => (String::new(), rest.to_string()),
        };
        let (host, port) = match hostport.rsplit_once(':') {
            Some((h, p)) if p.parse::<u16>().is_ok() => (h.to_string(), p.parse().unwrap()),
            _ => (hostport.clone(), proto.default_port()),
        };
        if host.is_empty() {
            return;
        }
        c.host = host;
        c.port = port;
        // "utente@host": vale l'utente scritto; altrimenti le regole possono dare un profilo.
        c.credential_manual = !user.is_empty();
        c.username = user;
        self.open_session(c);
    }

    /// Apre una sessione. Se la connessione usa un profilo 1Password, le credenziali vengono
    /// lette in un thread (l'app 1Password può chiedere Windows Hello) e la sessione parte
    /// quando arrivano.
    fn open_session(&mut self, mut c: Connection) {
        if self.nav_peek {
            self.set_peek(false, false);
        }
        let cred = self.cred_for(&c).0;
        c.credential = cred.as_ref().map(|cr| cr.id).unwrap_or(0);
        c.credential_manual = true;
        match cred {
            Some(cred) if cred.source == CredSource::OnePassword => {
                self.set_status(&tf!("Recupero credenziali \"{}\" da 1Password…", "Retrieving credentials \"{}\" from 1Password…", cred.name), pal().warn);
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
        let sid = self.next_session;
        self.next_session += 1;
        let session = match c.protocol {
            Protocol::Rdp => {
                let mut pw = match &cred {
                    Some(_) => r.password.clone().filter(|p| !p.is_empty()),
                    None if c.id != 0 => c.password(),
                    None => None,
                };
                if pw.is_none() {
                    let allow_save = cred.is_none() && c.id != 0;
                    let creds = setdlg::cred_choices(&self.store, t!("Inserisci utente e password", "Enter username and password"));
                    match dialogs::ask_login(self.hwnd, &c, allow_save, &creds) {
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
                        Some(dialogs::Login::Manual { user, password, save }) => {
                            match user.split_once('\\') {
                                Some((d, u)) => {
                                    c.domain = d.to_string();
                                    c.username = u.to_string();
                                }
                                None => c.username = user,
                            }
                            if save {
                                c.set_password(Some(&password));
                                if let Some(sc) = self.store.connections.iter_mut().find(|x| x.id == c.id) {
                                    sc.username = c.username.clone();
                                    sc.domain = c.domain.clone();
                                }
                                self.save();
                            }
                            pw = Some(password);
                        }
                    }
                }
                Session::Rdp(RdpSession::new(self.hwnd, sid, c, pw))
            }
            Protocol::Ssh => {
                let askpass = match &cred {
                    Some(cr) if cr.source == CredSource::OnePassword => AskPass::Op(cr.op_password_ref()),
                    Some(cr) if cr.local_password().is_some() => AskPass::Target(cr.target()),
                    Some(_) => AskPass::None,
                    None if c.id != 0 && c.password().is_some() => AskPass::Target(c.cred_target_name()),
                    None => AskPass::None,
                };
                let style = self.store.terminal.with(&c.term);
                Session::Ssh(TermSession::new(self.hwnd, sid, c, askpass, style))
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
        self.sessions.push(session);
        let idx = self.sessions.len() - 1;
        self.active = idx + 1;
        self.position_sessions();
        // Avvio dopo il posizionamento: la sessione parte con la dimensione giusta.
        self.sessions[idx].reconnect();
        self.sessions[idx].focus();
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

    /// Aggiorna l'indice degli elementi 1Password in background.
    fn start_op_index(&mut self, interactive: bool) {
        if self.op_indexing {
            return;
        }
        self.op_indexing = true;
        self.set_status(t!("Lettura dell'elenco degli elementi 1Password…", "Reading the list of 1Password items…"), pal().warn);
        let vaults = self.store.onepassword.vaults.clone();
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let r = crate::onepass::build_index(&vaults);
            let job = Box::new((interactive, r));
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut c_void)), WM_OP_INDEX, WPARAM(0), LPARAM(Box::into_raw(job) as isize));
            }
        });
    }

    fn op_index_done(&mut self, interactive: bool, r: Result<crate::onepass::OpIndex, String>) {
        self.op_indexing = false;
        match r {
            Ok(idx) => {
                idx.save();
                self.op_index = idx;
                self.set_status(&crate::opdlg::index_status(&self.op_index), pal().ok);
                if interactive {
                    self.op_match();
                }
            }
            Err(e) => {
                self.set_status(&e, pal().err);
                if interactive {
                    message_box(self.hwnd, &e, "1Password", MB_ICONWARNING);
                }
            }
        }
        self.invalidate();
    }

    fn op_settings(&mut self) {
        let action = crate::opdlg::settings(self.hwnd, &mut self.store, &self.op_index);
        self.save();
        match action {
            crate::opdlg::OpAction::Reindex => self.start_op_index(false),
            // Abbinamento: con l'indice vuoto prima lo si costruisce, poi si apre la tabella.
            crate::opdlg::OpAction::Match if self.op_index.items.is_empty() => self.start_op_index(true),
            crate::opdlg::OpAction::Match => self.op_match(),
            crate::opdlg::OpAction::None => {}
        }
        self.invalidate();
    }

    fn op_match(&mut self) {
        if crate::opdlg::match_wizard(self.hwnd, &mut self.store, &self.op_index) {
            self.save();
            self.rebuild_rows();
        }
        self.invalidate();
    }

    /// Collega la connessione selezionata a un elemento 1Password (o la scollega).
    fn op_link_selected(&mut self) {
        let Some(id) = self.selected_conn() else { return };
        let Some(c) = self.store.get(id).cloned() else { return };
        if let Some(choice) = crate::opdlg::pick_item(self.hwnd, &self.op_index, Some(&c), c.op_link.as_ref()) {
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
            let msg = tf!("vCenter \"{}\": nessun profilo di credenziali impostato.", "vCenter \"{}\": no credential profile set.", src.name);
            self.set_status(&msg, pal().err);
            if interactive {
                message_box(self.hwnd, &msg, "vCenter", MB_ICONWARNING);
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
        let Some(src) = self.store.vcenters.iter().find(|v| v.id == job.source).cloned() else { return };
        match job.result {
            Ok(vms) => {
                let st = vcenter::apply(&mut self.store, &src, &vms);
                let summary = st.summary();
                if let Some(v) = self.store.vcenters.iter_mut().find(|v| v.id == job.source) {
                    v.last_sync = now_label();
                    v.last_result = summary.clone();
                }
                self.save();
                self.rebuild_rows();
                self.set_status(&tf!("vCenter \"{}\" sincronizzato: {} VM, {}", "vCenter \"{}\" synced: {} VMs, {}", src.name, vms.len() - st.skipped, summary), pal().ok);
            }
            Err(e) => {
                if let Some(v) = self.store.vcenters.iter_mut().find(|v| v.id == job.source) {
                    v.last_sync = now_label();
                    v.last_result = tf!("errore: {e}", "error: {e}");
                }
                let _ = self.store.save();
                self.set_status(&format!("vCenter \"{}\": {e}", src.name), pal().err);
                if interactive {
                    message_box(self.hwnd, &tf!("Sincronizzazione di \"{}\" non riuscita:\n\n{e}", "Sync of \"{}\" failed:\n\n{e}", src.name), "vCenter", MB_ICONWARNING);
                }
            }
        }
    }

    fn manage_vcenters(&mut self, add: bool) {
        if self.store.credentials.is_empty() {
            let r = message_box(
                self.hwnd,
                t!(
                    "Per accedere al vCenter serve un profilo di credenziali (locale o 1Password).\n\nCrearlo adesso?",
                    "Accessing vCenter requires a credential profile (local or 1Password).\n\nCreate one now?"
                ),
                "vCenter",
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
        let action = if add {
            match setdlg::edit_vcenter(self.hwnd, &self.store, &vcenter::VcenterSource::default(), true) {
                Some(mut v) => {
                    v.id = self.store.alloc_id();
                    let id = v.id;
                    self.store.vcenters.push(v);
                    self.save();
                    VcAction::Sync(id)
                }
                None => VcAction::None,
            }
        } else {
            let (changed, action) = setdlg::manage_vcenters(self.hwnd, &mut self.store);
            if changed {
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
                let path = std::env::temp_dir().join(format!("Omnix-{}.rdp", c.id));
                if std::fs::write(&path, rdp).is_ok() {
                    shell_open("mstsc.exe", &format!("\"{}\"", path.display()));
                }
            }
            Protocol::Ssh => {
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
        }
    }

    // ---------------------------------------------------------------- cartella dati

    /// Sposta i dati in `dir` (None = cartella predefinita) e riavvia Omnix. Se lì c'è già un
    /// connections.json (es. sincronizzato da un altro PC) si chiede se usarlo o sostituirlo.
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
        let notes = crate::update::short_notes(&rel.notes, 8, crate::i18n::en());
        let open = self.sessions.len() + self.external.len();
        let mut q = tf!(
            "È disponibile un aggiornamento: Omnix {} (in uso: {cur}).",
            "An update is available: Omnix {} (installed: {cur}).",
            rel.version
        );
        if !notes.is_empty() {
            q += &tf!("\n\nNovità:\n{notes}", "\n\nWhat's new:\n{notes}");
        }
        q += t!("\n\nAggiornare adesso? Omnix verrà chiuso, aggiornato e riaperto.", "\n\nUpdate now? Omnix will be closed, updated and reopened.");
        if open > 0 {
            q += &tf!(" Le {open} sessioni aperte verranno chiuse.", " The {open} open sessions will be closed.");
        }
        if message_box(self.hwnd, &q, "Omnix", MB_YESNO | MB_ICONQUESTION) != IDYES {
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
        let started = r.and_then(|p| crate::update::run_installer(&p));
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

        // Voci credenziali di RDM -> profili (riusati se esiste già uno uguale).
        let mut profile_of: HashMap<String, u64> = HashMap::new();
        let (mut new_profiles, mut profile_pw) = (0usize, 0usize);
        for rc in &r.credentials {
            let existing = self.store.credentials.iter().find(|c| {
                c.name.eq_ignore_ascii_case(&rc.name) && c.username.eq_ignore_ascii_case(&rc.username) && c.domain.eq_ignore_ascii_case(&rc.domain)
            });
            let cred = match existing {
                Some(c) => c.clone(),
                None => {
                    let c = crate::creds::Credential {
                        id: self.store.alloc_id(),
                        name: rc.name.clone(),
                        username: rc.username.clone(),
                        domain: rc.domain.clone(),
                        ..Default::default()
                    };
                    self.store.credentials.push(c.clone());
                    new_profiles += 1;
                    c
                }
            };
            if let Some(pw) = &rc.password {
                if cred.source == crate::creds::CredSource::Local && cred.local_password().as_deref() != Some(pw.as_str()) {
                    cred.set_local_password(Some(pw));
                    profile_pw += 1;
                }
            }
            profile_of.insert(rc.id.clone(), cred.id);
        }

        let key = |c: &Connection| (c.protocol == Protocol::Rdp, c.name.to_lowercase(), c.host.to_lowercase(), c.effective_port());
        let mut have: HashMap<_, u64> = self.store.connections.iter().map(|c| (key(c), c.id)).collect();
        let (mut added, mut dup, mut rdp, mut conn_pw, mut linked, mut updated) = (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
        for rc in r.connections {
            let profile = rc.cred_ref.as_ref().and_then(|id| profile_of.get(id)).copied();
            if let Some(&id) = have.get(&key(&rc.conn)) {
                // Già presente: si completano password e profilo, senza toccare scelte fatte a mano.
                dup += 1;
                let Some(c) = self.store.connections.iter_mut().find(|c| c.id == id) else { continue };
                let mut changed = false;
                if let Some(pw) = &rc.password {
                    if c.password().is_none() {
                        c.set_password(Some(pw));
                        conn_pw += 1;
                        changed = true;
                    }
                }
                if let Some(pid) = profile {
                    if !c.credential_manual && c.op_link.is_none() {
                        c.credential = pid;
                        c.credential_manual = true;
                        linked += 1;
                        changed = true;
                    }
                }
                updated += changed as usize;
                continue;
            }
            let mut c = rc.conn;
            c.id = self.store.alloc_id();
            if let Some(pid) = profile {
                c.credential = pid;
                c.credential_manual = true;
                linked += 1;
            }
            if let Some(pw) = &rc.password {
                c.set_password(Some(pw));
                conn_pw += 1;
            }
            rdp += (c.protocol == Protocol::Rdp) as usize;
            have.insert(key(&c), c.id);
            self.store.upsert(c);
            added += 1;
        }
        if added + updated + new_profiles + profile_pw > 0 {
            self.save();
            self.rebuild_rows();
        }

        let mut msg = if added == 0 {
            t!("Nessuna connessione nuova da importare.", "No new connections to import.").to_string()
        } else {
            tf!(
                "Importate {added} connessioni ({rdp} RDP, {} SSH) nella cartella «RDM».",
                "Imported {added} connections ({rdp} RDP, {} SSH) into the \"RDM\" folder.",
                added - rdp
            )
        };
        if dup > 0 {
            msg += &tf!("\nGià presenti, non duplicate: {dup} (completate: {updated}).", "\nAlready present, not duplicated: {dup} (completed: {updated}).");
        }
        if !r.credentials.is_empty() {
            msg += &tf!(
                "\nProfili credenziali dalle voci di RDM: {} ({new_profiles} nuovi), usati da {linked} connessioni.",
                "\nCredential profiles from RDM entries: {} ({new_profiles} new), used by {linked} connections.",
                r.credentials.len()
            );
        }
        if csv_path.is_some() {
            msg += &tf!(
                "\nPassword salvate nel Gestione credenziali di Windows: {conn_pw} delle connessioni, {profile_pw} dei profili (dal CSV: {} connessioni e {} credenziali abbinate).",
                "\nPasswords saved in Windows Credential Manager: {conn_pw} for connections, {profile_pw} for profiles (from the CSV: {} connections and {} credentials matched).",
                matched.connections,
                matched.credentials
            );
        } else if r.with_password > 0 {
            msg += t!(
                "\n\nPassword non importate: serve l'export CSV di RDM. Puoi rifare l'importazione con il CSV: le connessioni già importate vengono solo completate.",
                "\n\nPasswords not imported: the RDM CSV export is needed. You can import again with the CSV: connections already imported are just completed."
            );
        }
        if !r.skipped.is_empty() {
            let list: Vec<String> = r.skipped.iter().map(|(k, n)| format!("{k} {n}")).collect();
            msg += &tf!("\nVoci non importate (tipi non gestiti): {}.", "\nEntries not imported (unsupported types): {}.", list.join(", "));
        }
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
                let n = list.len();
                for mut c in list {
                    c.id = self.store.alloc_id();
                    self.store.upsert(c);
                }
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
        self.tab_colors.remove(&s.id());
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
            M_VCENTER => self.manage_vcenters(false),
            M_RULES => {
                if crate::rulesdlg::manage_rules(self.hwnd, &mut self.store) {
                    self.save();
                    self.rebuild_rows();
                    self.invalidate();
                }
            }
            M_TOGGLE_NAV => self.toggle_nav(),
            M_COLOR => self.pick_look(true),
            M_VNC_CAD => {
                if self.active > 0 {
                    if let Session::Vnc(v) = &mut self.sessions[self.active - 1] {
                        v.send_ctrl_alt_del();
                    }
                }
            }
            M_DETACH => {
                if self.active > 0 {
                    self.detach(self.active - 1, None);
                }
            }
            M_ICON => self.pick_look(false),
            M_TERM_STYLE => {
                if let Some(st) = crate::termdlg::edit_global(self.hwnd, &self.store.terminal) {
                    self.store.terminal = st;
                    self.save();
                    self.apply_term_styles();
                }
            }
            M_ADD_VC => self.manage_vcenters(true),
            M_SYNC => {
                let ids: Vec<u64> = self.store.vcenters.iter().map(|v| v.id).collect();
                for id in ids {
                    self.start_sync(id, true);
                }
            }
            M_IMPORT => self.import_csv(),
            M_IMPORT_RDM => self.import_rdm(),
            M_OPEN_DATA => {
                if let Some(dir) = Store::path().parent() {
                    let _ = std::fs::create_dir_all(dir);
                    shell_open(&dir.display().to_string(), "");
                }
            }
            M_CONNECT => self.connect_selected(),
            M_EDIT => self.edit_selected(),
            M_DUPLICATE => self.duplicate_selected(),
            n if (M_TAB_COLOR..=M_TAB_COLOR + crate::look::COLORS.len() as u16).contains(&n) => {
                if self.active > 0 {
                    let sid = self.sessions[self.active - 1].id();
                    match crate::look::COLORS.get((n - M_TAB_COLOR) as usize).filter(|_| n > M_TAB_COLOR) {
                        Some(c) => {
                            self.tab_colors.insert(sid, c.key.to_string());
                        }
                        None => {
                            self.tab_colors.remove(&sid);
                        }
                    }
                    self.invalidate();
                }
            }
            M_FAVORITE => {
                if let Some(cid) = self.selected_conn() {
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
            M_DATA_DIR => {
                if let Some(dir) = pick_folder(self.hwnd, t!("Cartella dove salvare le connessioni", "Folder where connections are saved")) {
                    self.move_data(Some(dir));
                }
            }
            M_DATA_DEFAULT => self.move_data(None),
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
            M_RDP_RETRY => {
                self.store.ui.rdp_no_retry = !self.store.ui.rdp_no_retry;
                crate::rdp::set_auto_reconnect(!self.store.ui.rdp_no_retry);
                self.save();
                self.set_status(
                    if self.store.ui.rdp_no_retry {
                        t!("Riconnessione automatica RDP disattivata.", "Automatic RDP reconnection turned off.")
                    } else {
                        t!("Le sessioni RDP cadute (es. riavvio della VM) si riconnettono da sole ogni 15 secondi, per 15 minuti.", "Dropped RDP sessions (e.g. a VM reboot) reconnect on their own every 15 seconds, for 15 minutes.")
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
            M_THEME_SYSTEM => self.set_theme("system"),
            M_THEME_DARK => self.set_theme("dark"),
            M_THEME_LIGHT => self.set_theme("light"),
            M_LANG_SYSTEM => self.set_language(""),
            M_LANG_IT => self.set_language("it"),
            M_LANG_EN => self.set_language("en"),
            M_ABOUT => crate::aboutdlg::show(self.hwnd, &Store::path().display().to_string()),
            _ => {}
        }
        self.invalidate();
    }

    fn on_close(&mut self) -> bool {
        let active = self.sessions.len() + self.external.len();
        if active > 0 && !self.quitting_update {
            let r = message_box(
                self.hwnd,
                &tf!("Ci sono {active} sessioni aperte. Chiuderle e uscire?", "There are {active} open sessions. Close them and exit?"),
                "Omnix",
                MB_YESNO | MB_ICONQUESTION,
            );
            if r != IDYES {
                return false;
            }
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

fn shell_open(file: &str, params: &str) {
    let f = w(file);
    let p = w(params);
    unsafe {
        ShellExecuteW(None, windows::core::w!("open"), f.pcwstr(), if params.is_empty() { PCWSTR::null() } else { p.pcwstr() }, PCWSTR::null(), SW_SHOWNORMAL);
    }
}

// ---------------------------------------------------------------- subclass ricerca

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
            WM_TIMER if wp.0 == TIMER_UPDATE => {
                app.start_update_check(false);
                LRESULT(0)
            }
            WM_OP_INDEX => {
                let job = Box::from_raw(lp.0 as *mut (bool, Result<crate::onepass::OpIndex, String>));
                app.op_index_done(job.0, job.1);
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
                    // Minimizzata: va nell'area di notifica.
                    let _ = ShowWindow(hwnd, SW_HIDE);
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
            crate::spotlight::WM_SPOTLIGHT_PICK => {
                let id = wp.0 as u64;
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
                if id as i32 == ID_SEARCH {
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
            WM_CRED_DONE => {
                let job = Box::from_raw(lp.0 as *mut CredJob);
                let CredJob { conn, cred, result } = *job;
                app.open_with(conn, Some(cred), result);
                LRESULT(0)
            }
            WM_SYNC_DONE => {
                let job = Box::from_raw(lp.0 as *mut SyncJob);
                app.on_sync_done(*job);
                LRESULT(0)
            }
            WM_STARTUP => {
                SetTimer(Some(hwnd), TIMER_DISK, 4000, None);
                if !app.store.ui.update_off {
                    app.start_update_check(false);
                    SetTimer(Some(hwnd), TIMER_UPDATE, UPDATE_EVERY_MS, None);
                }
                if app.store.onepassword.mode != crate::onepass::OpMode::Desktop && app.store.onepassword.is_configured() {
                    app.start_op_index(false);
                }
                let ids: Vec<u64> = app.store.vcenters.iter().filter(|v| v.sync_on_start).map(|v| v.id).collect();
                for id in ids {
                    app.start_sync(id, false);
                }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_THUMBS => {
                app.refresh_thumbs();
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
                        _ if app.dragging => IDC_SIZEWE,
                        Some(Act::Splitter) => IDC_SIZEWE,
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
                if app.hover.is_some() {
                    app.hover = None;
                    app.invalidate();
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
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
fn pick_folder(owner: HWND, title: &str) -> Option<std::path::PathBuf> {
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
