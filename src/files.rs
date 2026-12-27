//! Finestra «Trasferisci file» di una connessione SSH: a sinistra questo PC, a destra il server
//! (SFTP), sotto l'avanzamento delle copie. Il collegamento è un `ssh -s host sftp` separato con
//! le stesse credenziali e lo stesso gateway della sessione; il protocollo sta in
//! `omnix_core::sftp`. Elenchi, copie ed eliminazioni girano in thread che mandano un [`Ev`].

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use omnix_core::sftp::{self, Client, Error, FileKind, Policy, Progress, Summary};
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DefSubclassProc, DragAcceptFiles, DragQueryPoint, SetWindowSubclass, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::creds::Credential;
use crate::gfx::{glyph, measure, Align, Canvas, Font, Painter, R};
use crate::menu::{self, Item};
use crate::store::Connection;
use crate::theme::{self, cref, pal};
use crate::transfer::{human_size, Kind};
use crate::util::*;

/// C'è almeno un [`Ev`] da leggere dal canale della finestra.
const WM_FILES_EV: u32 = WM_APP + 340;
const TIMER_PROG: usize = 1;
const CLASS: PCWSTR = windows::core::w!("OmnixFiles");

const PAD: f32 = 14.0;
const ROW_H: f32 = 28.0;
const HEAD_H: f32 = 30.0;
const BAR_H: f32 = 62.0;
const ID_PATH: i32 = 100; // + 0 locale, + 1 remoto

const LOCAL: usize = 0;
const REMOTE: usize = 1;

#[derive(Clone, Default)]
struct Row {
    name: String,
    dir: bool,
    link: bool,
    size: u64,
    mtime: Option<u32>,
    mode: Option<u32>,
    owner: String,
    dim: bool,
}

#[derive(Default)]
struct Pane {
    /// Cartella mostrata ("" = nessuna; per questo PC: l'elenco dei dischi).
    dir: String,
    rows: Vec<Row>,
    sel: HashSet<usize>,
    cur: usize,
    anchor: usize,
    scroll: f32,
    /// Colonna e verso (true = crescente).
    sort: (u8, bool),
    /// Numero dell'ultima lettura chiesta: le risposte più vecchie si ignorano.
    gen: u64,
    loading: bool,
}

impl Pane {
    fn sort_rows(&mut self) {
        let (col, up) = self.sort;
        self.rows.sort_by(|a, b| {
            // Le cartelle sempre prima.
            b.dir.cmp(&a.dir).then_with(|| {
                let name = || a.name.to_lowercase().cmp(&b.name.to_lowercase());
                let o = match col {
                    1 => a.size.cmp(&b.size).then_with(name),
                    2 => a.mtime.cmp(&b.mtime).then_with(name),
                    3 => a.mode.cmp(&b.mode).then_with(name),
                    4 => a.owner.cmp(&b.owner).then_with(name),
                    _ => name(),
                };
                if up { o } else { o.reverse() }
            })
        });
    }

    fn names(&self) -> Vec<String> {
        self.sel.iter().filter_map(|&i| self.rows.get(i)).map(|r| r.name.clone()).collect()
    }

    fn select_names(&mut self, names: &[String], cur: Option<&str>) {
        let names: HashSet<&str> = names.iter().map(|s| s.as_str()).collect();
        self.sel = self.rows.iter().enumerate().filter(|(_, r)| names.contains(r.name.as_str())).map(|(i, _)| i).collect();
        self.cur = cur.and_then(|c| self.rows.iter().position(|r| r.name == c)).unwrap_or(0);
        self.anchor = self.cur;
    }

    fn resort(&mut self) {
        let (names, cur) = (self.names(), self.rows.get(self.cur).map(|r| r.name.clone()));
        self.sort_rows();
        self.select_names(&names, cur.as_deref());
    }

    /// Sposta il cursore; con `extend` la selezione va dall'ancora al cursore.
    fn go(&mut self, i: usize, extend: bool) {
        self.cur = i.min(self.rows.len().saturating_sub(1));
        if !extend {
            self.anchor = self.cur;
        }
        let (a, b) = (self.anchor.min(self.cur), self.anchor.max(self.cur));
        self.sel = if self.rows.is_empty() { HashSet::new() } else { (a..=b).collect() };
    }
}

struct Job {
    up: bool,
    locals: Vec<PathBuf>,
    remotes: Vec<String>,
    local_dir: PathBuf,
    remote_dir: String,
    label: String,
}

struct Active {
    prog: Arc<Progress>,
    up: bool,
    dest: String,
    label: String,
    /// Ultimi campioni (momento, byte) per la velocità.
    samples: VecDeque<(Instant, u64)>,
}

/// ssh.exe del collegamento, con gli eventuali processi che avvia (gateway, finestra della
/// password): stanno in un job e finiscono tutti insieme.
struct Proc {
    job: isize,
    child: Mutex<(bool, Option<Child>)>,
}

impl Proc {
    fn new() -> Proc {
        let job = unsafe { CreateJobObjectW(None, PCWSTR::null()).map(|h| h.0 as isize).unwrap_or(0) };
        if job != 0 {
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            unsafe {
                let _ = SetInformationJobObject(HANDLE(job as *mut c_void), JobObjectExtendedLimitInformation, &info as *const _ as *const c_void, std::mem::size_of_val(&info) as u32);
            }
        }
        Proc { job, child: Mutex::new((false, None)) }
    }

    /// Prende in carico il processo; false se intanto il collegamento è stato annullato.
    fn adopt(&self, c: Child) -> bool {
        let mut g = self.child.lock().unwrap();
        if self.job != 0 {
            unsafe {
                let _ = AssignProcessToJobObject(HANDLE(self.job as *mut c_void), HANDLE(c.as_raw_handle()));
            }
        }
        g.1 = Some(c);
        let killed = g.0;
        drop(g);
        if killed {
            self.kill();
        }
        !killed
    }

    fn exited(&self) -> bool {
        self.child.lock().unwrap().1.as_mut().is_none_or(|c| !matches!(c.try_wait(), Ok(None)))
    }

    fn kill(&self) {
        let mut g = self.child.lock().unwrap();
        g.0 = true;
        if let Some(c) = g.1.as_mut() {
            let _ = c.kill();
        }
        if self.job != 0 {
            unsafe {
                let _ = TerminateJobObject(HANDLE(self.job as *mut c_void), 1);
            }
        }
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        self.kill();
        if self.job != 0 {
            unsafe {
                let _ = CloseHandle(HANDLE(self.job as *mut c_void));
            }
        }
    }
}

/// Collegamento attivo: ssh termina quando nessuno lo usa più (finestra o copia in corso).
struct Link {
    client: Arc<Client>,
    _proc: Arc<Proc>,
}

enum State {
    Connecting,
    Ready(Arc<Link>),
    Failed(String),
}

enum Ev {
    /// Collegamento pronto: utente@host e cartella iniziale.
    Connected(u64, Result<(Arc<Link>, String, String), String>),
    Lost(u64),
    Listed { side: usize, gen: u64, res: Result<(String, Vec<Row>), String>, keep: Option<String> },
    /// Operazione finita: messaggio e pannello da rileggere, con la voce da selezionare.
    Done { res: Result<String, String>, side: usize, keep: Option<String> },
    /// File già presenti: quanti, su quanti.
    Ask(usize, usize, Sender<Policy>),
    Copied(Result<Summary, Error>),
}

#[derive(Clone)]
struct Post(Sender<Ev>, isize);

impl Post {
    fn send(&self, ev: Ev) {
        if self.0.send(ev).is_ok() {
            unsafe {
                let _ = PostMessageW(Some(HWND(self.1 as *mut c_void)), WM_FILES_EV, WPARAM(0), LPARAM(0));
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    Up(usize),
    Home(usize),
    Refresh(usize),
    NewFolder(usize),
    Copy(usize),
    Sort(usize, u8),
    Cancel,
    Reconnect,
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    None,
    /// Tasto premuto su una riga: diventa un trascinamento se il mouse si sposta.
    /// `collapse`: al rilascio resta selezionata solo quella riga.
    Press { side: usize, row: usize, x: f32, y: f32, collapse: bool },
    Files(usize),
    Scroll { side: usize, grab: f32 },
}

/// Cosa serve per collegarsi (di nuovo).
#[derive(Clone)]
struct Target {
    conn: Connection,
    cred: Option<Credential>,
    gw: Option<crate::gateway::Spec>,
}

struct Win {
    hwnd: Cell<HWND>,
    dpi: Cell<u32>,
    font: Cell<HFONT>,
    edits: Cell<[HWND; 2]>,
    canvas: RefCell<Canvas>,
    target: Target,
    who: RefCell<String>,
    home: RefCell<String>,
    state: RefCell<State>,
    proc: RefCell<Arc<Proc>>,
    conn_gen: Cell<u64>,
    panes: [RefCell<Pane>; 2],
    focus: Cell<usize>,
    hits: RefCell<Vec<(R, Act)>>,
    hover: Cell<Option<Act>>,
    mouse: Cell<(f32, f32)>,
    drag: Cell<Drag>,
    queue: RefCell<VecDeque<Job>>,
    active: RefCell<Option<Active>>,
    status: RefCell<(String, Option<Kind>)>,
    post: Post,
    events: Receiver<Ev>,
    /// Un menu o una finestra modale è aperta: gli eventi aspettano.
    modal: Cell<bool>,
    typed: RefCell<(String, Option<Instant>)>,
    closing: Arc<AtomicBool>,
}

thread_local! {
    static WINDOWS: RefCell<Vec<(u64, HWND)>> = const { RefCell::new(Vec::new()) };
    /// Ultime cartelle usate, finché Omnix resta aperto: di questo PC e, per connessione, del server.
    static LAST_LOCAL: RefCell<Option<String>> = const { RefCell::new(None) };
    static LAST_REMOTE: RefCell<HashMap<u64, String>> = RefCell::new(HashMap::new());
}

pub fn register_class() {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            hIcon: LoadIconW(Some(hinst.into()), PCWSTR(1 as *const u16)).unwrap_or_default(),
            lpszClassName: CLASS,
            style: CS_DBLCLKS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

/// Apre la finestra per la connessione, o porta in primo piano quella già aperta.
pub fn open(main: HWND, conn: Connection, cred: Option<Credential>, gw: Option<crate::gateway::Spec>) {
    let id = conn.id;
    if let Some(h) = WINDOWS.with(|w| w.borrow().iter().find(|(i, _)| id != 0 && *i == id).map(|(_, h)| *h)) {
        unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            let _ = SetForegroundWindow(h);
        }
        return;
    }
    let (tx, rx) = channel();
    let who = if conn.username.trim().is_empty() { conn.host.clone() } else { format!("{}@{}", conn.username.trim(), conn.host) };
    let title = w(&tf!("Trasferisci file - {}", "Transfer files - {}", conn.display_name()));
    unsafe {
        let dpi = dpi_of(main);
        let px = |v: i32| v * dpi as i32 / 96;
        // Al centro di Omnix, senza uscire dallo schermo.
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(main, MONITOR_DEFAULTTONEAREST), &mut mi);
        let wa = mi.rcWork;
        let mut o = RECT::default();
        let _ = GetWindowRect(main, &mut o);
        if IsIconic(main).as_bool() || !IsWindowVisible(main).as_bool() {
            o = wa;
        }
        let (ww, wh) = (px(1180).min(wa.right - wa.left), px(740).min(wa.bottom - wa.top));
        let x = ((o.left + o.right - ww) / 2).clamp(wa.left, wa.right - ww);
        let y = ((o.top + o.bottom - wh) / 2).clamp(wa.top, wa.bottom - wh);
        let sorted = || RefCell::new(Pane { sort: (0, true), ..Default::default() });
        let win = Rc::new(Win {
            hwnd: Cell::new(HWND::default()),
            dpi: Cell::new(dpi),
            font: Cell::new(HFONT::default()),
            edits: Cell::new([HWND::default(); 2]),
            canvas: RefCell::new(Canvas::new(HWND::default())),
            target: Target { conn, cred, gw },
            who: RefCell::new(who),
            home: RefCell::new(String::new()),
            state: RefCell::new(State::Connecting),
            proc: RefCell::new(Arc::new(Proc::new())),
            conn_gen: Cell::new(0),
            panes: [sorted(), sorted()],
            focus: Cell::new(REMOTE),
            hits: RefCell::new(Vec::new()),
            hover: Cell::new(None),
            mouse: Cell::new((-1.0, -1.0)),
            drag: Cell::new(Drag::None),
            queue: RefCell::new(VecDeque::new()),
            active: RefCell::new(None),
            status: RefCell::new((String::new(), None)),
            post: Post(tx.clone(), 0),
            events: rx,
            modal: Cell::new(false),
            typed: RefCell::new((String::new(), None)),
            closing: Arc::new(AtomicBool::new(false)),
        });
        let ptr = Rc::into_raw(win);
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            title.pcwstr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x,
            y,
            ww,
            wh,
            None,
            None,
            Some(GetModuleHandleW(None).unwrap().into()),
            Some(ptr as *const c_void),
        ) else {
            drop(Rc::from_raw(ptr));
            return;
        };
        WINDOWS.with(|w| w.borrow_mut().push((id, hwnd)));
        let win = &*ptr;
        win.setup();
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let start = LAST_LOCAL.with(|l| l.borrow().clone()).unwrap_or_else(|| crate::transfer::downloads_dir().display().to_string());
        win.load(LOCAL, start, None);
        win.connect();
    }
}

fn each(f: impl Fn(&Win)) {
    let all: Vec<HWND> = WINDOWS.with(|w| w.borrow().iter().map(|x| x.1).collect());
    for h in all {
        let p = unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) } as *const Win;
        if !p.is_null() {
            f(unsafe { &*p });
        }
    }
}

/// Copie in corso o in coda in tutte le finestre (da confermare prima di uscire).
pub fn pending() -> usize {
    let n = Cell::new(0);
    each(|w| n.set(n.get() + w.jobs()));
    n.get()
}

/// Il tema è cambiato.
pub fn theme_changed() {
    each(|w| {
        theme::style_window(w.hwnd.get());
        for e in w.edits.get() {
            theme::style_control(e, theme::ControlKind::Edit);
        }
        w.invalidate();
    });
}

/// Data e ora locali di un istante Unix.
fn date_text(t: u32) -> String {
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ft = (t as u64 + 11_644_473_600) * 10_000_000;
    let ft = FILETIME { dwLowDateTime: ft as u32, dwHighDateTime: (ft >> 32) as u32 };
    let (mut utc, mut l) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc).is_err() || SystemTimeToTzSpecificLocalTime(None, &utc, &mut l).is_err() {
            return String::new();
        }
    }
    if crate::i18n::en() {
        format!("{:04}-{:02}-{:02} {:02}:{:02}", l.wYear, l.wMonth, l.wDay, l.wHour, l.wMinute)
    } else {
        format!("{:02}/{:02}/{:04} {:02}:{:02}", l.wDay, l.wMonth, l.wYear, l.wHour, l.wMinute)
    }
}

/// Cartella di questo PC ("" = dischi).
fn list_local(dir: &str) -> Result<(String, Vec<Row>), String> {
    if dir.is_empty() {
        let mask = unsafe { windows::Win32::Storage::FileSystem::GetLogicalDrives() };
        let rows = (0..26u8).filter(|i| mask & (1 << i) != 0).map(|i| Row { name: format!("{}:\\", (b'A' + i) as char), dir: true, ..Default::default() }).collect();
        return Ok((String::new(), rows));
    }
    // "C:" da solo sarebbe la cartella corrente di quel disco.
    let dir = if dir.len() == 2 && dir.ends_with(':') { format!("{dir}\\") } else { dir.replace('/', "\\") };
    if !Path::new(&dir).is_absolute() {
        return Err(tf!("«{dir}» non è un percorso completo", "\"{dir}\" is not a full path"));
    }
    let mut rows = Vec::new();
    for e in std::fs::read_dir(&dir).map_err(|e| format!("{dir}: {e}"))?.flatten() {
        let Ok(m) = e.metadata() else { continue };
        let at = m.file_attributes();
        // File protetti del sistema (nascosti e di sistema insieme): come in Esplora file.
        if at & 6 == 6 {
            continue;
        }
        let link = m.file_type().is_symlink();
        let t = if link { std::fs::metadata(e.path()).ok() } else { None };
        let m2 = t.as_ref().unwrap_or(&m);
        rows.push(Row {
            name: e.file_name().to_string_lossy().into_owned(),
            dir: m2.is_dir(),
            link,
            size: m2.len(),
            mtime: m2.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as u32),
            dim: at & 2 != 0,
            ..Default::default()
        });
    }
    Ok((dir, rows))
}

fn list_remote(c: &Client, dir: &str, home: &str) -> Result<(String, Vec<Row>), String> {
    let d = dir.trim();
    let d = match d.strip_prefix('~') {
        Some("") => home.to_string(),
        Some(r) if r.starts_with('/') => sftp::join(home, r.trim_start_matches('/')),
        _ => d.to_string(),
    };
    let path = c.realpath(&d).map_err(|e| format!("{d}: {e}"))?;
    let rows = c.list(&path).map_err(|e| format!("{path}: {e}"))?;
    let rows = rows
        .into_iter()
        .map(|e| Row {
            dir: e.is_dir(),
            link: e.kind == FileKind::Link,
            size: e.attrs.size,
            mtime: e.attrs.mtime,
            mode: e.attrs.mode,
            owner: e.owner,
            dim: e.name.starts_with('.'),
            name: e.name,
        })
        .collect();
    Ok((path, rows))
}

/// Pipe con un capo sincrono (nostro) e uno asincrono (per ssh). `out` = il nostro capo scrive.
fn async_pipe(out: bool) -> std::io::Result<(std::fs::File, OwnedHandle)> {
    use windows::Win32::Storage::FileSystem::*;
    use windows::Win32::System::Pipes::*;
    static N: AtomicU32 = AtomicU32::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let name = w(&format!("\\\\.\\pipe\\omnix-sftp-{}-{}-{now:x}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let (mine, theirs) = if out { (PIPE_ACCESS_OUTBOUND, GENERIC_READ) } else { (PIPE_ACCESS_INBOUND, GENERIC_WRITE) };
    unsafe {
        let h = CreateNamedPipeW(name.pcwstr(), mine | FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 1 << 18, 1 << 18, 0, None);
        if h.is_invalid() {
            return Err(std::io::Error::last_os_error());
        }
        let ours = std::fs::File::from_raw_handle(h.0);
        let c = CreateFileW(name.pcwstr(), theirs.0, FILE_SHARE_NONE, None, OPEN_EXISTING, FILE_FLAG_OVERLAPPED, None).map_err(|_| std::io::Error::last_os_error())?;
        Ok((ours, OwnedHandle::from_raw_handle(c.0)))
    }
}

/// Base64 di: nessun altro handle (u32), stdin e stdout asincroni (2), stderr sincrono (3).
const FD_STATE: &str = "AAAAAAICAwA=";

/// Collega stdin e stdout di ssh.exe a pipe asincroni: capo da cui leggere e capo su cui scrivere.
/// Con quelli normali ssh.exe crea un thread per ogni lettura e il caricamento scende a 1-2 MB/s.
/// Il tipo dei pipe glielo dice la stessa variabile che usano sftp.exe e scp.exe (Win32-OpenSSH,
/// `fd_decode_state` in w32fd.c), che ssh toglie dall'ambiente all'avvio.
fn fast_stdio(cmd: &mut std::process::Command) -> std::io::Result<(std::fs::File, std::fs::File)> {
    let (w, stdin) = async_pipe(true)?;
    let (r, stdout) = async_pipe(false)?;
    cmd.stdin(Stdio::from(stdin)).stdout(Stdio::from(stdout));
    cmd.env("c28fc6f98a2c44abbbd89d6a3037d0d9_POSIX_FD_STATE", FD_STATE);
    Ok((r, w))
}

/// Avvia ssh e il client SFTP (bloccante: può aspettare password, Windows Hello, chiave host).
fn start_link(t: Target, proc: &Arc<Proc>, on_close: Box<dyn FnOnce() + Send>) -> Result<(Arc<Link>, String, String), String> {
    let Target { mut conn, cred, gw } = t;
    if let Some(cr) = &cred {
        match cr.quick_username().filter(|u| !u.is_empty()) {
            Some(u) => conn.username = u,
            None => {
                let r = cr.resolve(false)?;
                if !r.username.is_empty() {
                    conn.username = r.username;
                }
            }
        }
        cr.prepare_ssh(&mut conn)?;
    }
    let askpass = crate::commands::askpass_for(&conn, cred.as_ref());
    let mut cmd = std::process::Command::new(crate::term::find_ssh());
    cmd.creation_flags(0x0800_0000).stderr(Stdio::piped());
    let (out, inp) = fast_stdio(&mut cmd).map_err(|e| e.to_string())?;
    crate::transfer::ssh_auth(&mut cmd, &conn, &askpass, gw.as_ref(), "sftp")?;
    cmd.args(sftp::ssh_args(&conn));
    let mut child = cmd.spawn().map_err(|e| tf!("Impossibile avviare ssh: {e}", "Could not start ssh: {e}"))?;
    // I capi di ssh restano aperti finché esiste `cmd`: senza chiuderli non si vedrebbe la fine.
    drop(cmd);
    let Some(mut err) = child.stderr.take() else { return Err("ssh".into()) };
    if !proc.adopt(child) {
        return Err(Error::Cancelled.to_string());
    }
    // stderr va letto sempre, altrimenti ssh si blocca; se ne tiene solo l'inizio.
    let errs = std::thread::spawn(move || {
        let (mut all, mut buf) = (Vec::new(), [0u8; 1024]);
        while let Ok(n @ 1..) = err.read(&mut buf) {
            if all.len() < 16_384 {
                all.extend_from_slice(&buf[..n]);
            }
        }
        String::from_utf8_lossy(&all).into_owned()
    });
    let r = Client::start(Box::new(out), Box::new(inp), on_close).and_then(|c| {
        let home = c.realpath(".")?;
        Ok((c, home))
    });
    match r {
        Ok((client, home)) => {
            let who = if conn.username.trim().is_empty() { conn.host.clone() } else { format!("{}@{}", conn.username.trim(), conn.host) };
            Ok((Arc::new(Link { client, _proc: proc.clone() }), who, home))
        }
        Err(e) => {
            // ssh scrive il motivo e termina: un attimo perché finisca da solo.
            for _ in 0..20 {
                if proc.exited() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            proc.kill();
            let text = errs.join().unwrap_or_default();
            if text.contains("subsystem request failed") {
                return Err(t!("Il server non ha SFTP attivo (Subsystem sftp in sshd_config).", "SFTP is not enabled on the server (Subsystem sftp in sshd_config).").into());
            }
            // Chiave di 1Password che l'agent non offre: è quasi sempre questo il motivo.
            if let Some(p) = cred.iter().filter(|c| c.is_ssh_key()).find_map(|c| crate::sshagent::key_state(&c.op_public_key).problem()) {
                return Err(p.to_string());
            }
            Err(match (&e, text.lines().rev().find(|l| !l.trim().is_empty())) {
                (Error::Lost, Some(l)) => l.trim().to_string(),
                _ => e.to_string(),
            })
        }
    }
}

struct Lay {
    /// Per pannello: titolo, casella del percorso, elenco (intestazione compresa), piede.
    title: [R; 2],
    path: [R; 2],
    list: [R; 2],
    foot: [R; 2],
    bar: R,
}

impl Win {
    fn px(&self, v: f32) -> i32 {
        (v * self.dpi.get() as f32 / 96.0).round() as i32
    }

    fn dip(&self, v: i32) -> f32 {
        v as f32 * 96.0 / self.dpi.get() as f32
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd.get()), None, false);
        }
    }

    fn jobs(&self) -> usize {
        self.queue.borrow().len() + self.active.borrow().is_some() as usize
    }

    fn link(&self) -> Option<Arc<Link>> {
        match &*self.state.borrow() {
            State::Ready(l) => Some(l.clone()),
            _ => None,
        }
    }

    fn set_status(&self, text: impl Into<String>, kind: Option<Kind>) {
        *self.status.borrow_mut() = (text.into(), kind);
        self.invalidate();
    }

    /// Esegue un menu o una finestra modale; gli eventi arrivati intanto si leggono dopo.
    fn modal<T>(&self, f: impl FnOnce() -> T) -> T {
        self.modal.set(true);
        let r = f();
        self.modal.set(false);
        unsafe {
            let _ = PostMessageW(Some(self.hwnd.get()), WM_FILES_EV, WPARAM(0), LPARAM(0));
        }
        r
    }

    fn setup(&self) {
        let h = self.hwnd.get();
        *self.canvas.borrow_mut() = Canvas::new(h);
        theme::style_window(h);
        let mut edits = [HWND::default(); 2];
        for (i, e) in edits.iter_mut().enumerate() {
            unsafe {
                *e = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    windows::core::w!("EDIT"),
                    PCWSTR::null(),
                    WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                    0,
                    0,
                    10,
                    10,
                    Some(h),
                    Some(HMENU((ID_PATH + i as i32) as isize as *mut c_void)),
                    Some(GetModuleHandleW(None).unwrap().into()),
                    None,
                )
                .unwrap_or_default();
                theme::style_control(*e, theme::ControlKind::Edit);
                let _ = SetWindowSubclass(*e, Some(edit_proc), 1, i);
            }
        }
        self.edits.set(edits);
        self.set_font();
        self.place_edits();
        unsafe { DragAcceptFiles(h, true) };
    }

    fn set_font(&self) {
        let face = w("Segoe UI Variable Text");
        unsafe {
            let f = CreateFontW(-self.px(13.0), 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_TT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, face.pcwstr());
            for e in self.edits.get() {
                send(e, WM_SETFONT, f.0 as usize, 1);
            }
            let _ = DeleteObject(self.font.replace(f).into());
        }
    }

    fn lay(&self) -> Lay {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd.get(), &mut rc);
        }
        let (w, h) = (self.dip(rc.right), self.dip(rc.bottom));
        let pw = (w - 3.0 * PAD) / 2.0;
        let x = [PAD, PAD * 2.0 + pw];
        let top = h - BAR_H;
        let each = |f: &dyn Fn(f32) -> R| [f(x[0]), f(x[1])];
        Lay {
            title: each(&|x| R::new(x, 8.0, pw, 34.0)),
            path: each(&|x| R::new(x, 46.0, pw, 32.0)),
            list: each(&|x| R::new(x, 86.0, pw, (top - 86.0 - 50.0).max(0.0))),
            foot: each(&|x| R::new(x, top - 42.0, pw, 34.0)),
            bar: R::new(0.0, top, w, BAR_H),
        }
    }

    fn place_edits(&self) {
        let l = self.lay();
        for (i, e) in self.edits.get().into_iter().enumerate() {
            let r = l.path[i];
            unsafe {
                let _ = MoveWindow(e, self.px(r.x + 10.0), self.px(r.y + 6.5), self.px(r.w - 20.0), self.px(19.0), true);
            }
        }
    }

    /// Zona delle righe (sotto l'intestazione) di un elenco.
    fn body(&self, side: usize) -> R {
        let l = self.lay().list[side];
        R::new(l.x, l.y + HEAD_H, l.w, (l.h - HEAD_H - 4.0).max(0.0))
    }

    fn max_scroll(&self, side: usize) -> f32 {
        (self.panes[side].borrow().rows.len() as f32 * ROW_H - self.body(side).h).max(0.0)
    }

    fn scroll_to(&self, side: usize, v: f32) {
        let m = self.max_scroll(side);
        self.panes[side].borrow_mut().scroll = v.clamp(0.0, m);
        self.invalidate();
    }

    fn show_cur(&self, side: usize) {
        let h = self.body(side).h;
        let (y, s) = {
            let p = self.panes[side].borrow();
            (p.cur as f32 * ROW_H, p.scroll)
        };
        self.scroll_to(side, if y < s { y } else if y + ROW_H > s + h { y + ROW_H - h } else { s });
    }

    fn side_at(&self, x: f32) -> usize {
        if x < self.lay().list[REMOTE].x - PAD / 2.0 { LOCAL } else { REMOTE }
    }

    fn row_at(&self, side: usize, x: f32, y: f32) -> Option<usize> {
        let b = self.body(side);
        if !b.contains(x, y) {
            return None;
        }
        let p = self.panes[side].borrow();
        let i = ((y - b.y + p.scroll) / ROW_H) as usize;
        (i < p.rows.len()).then_some(i)
    }

    /// Cursore della barra di scorrimento (None = tutto visibile).
    fn thumb(&self, side: usize) -> Option<R> {
        let (b, m) = (self.body(side), self.max_scroll(side));
        if m <= 0.0 || b.h < 40.0 {
            return None;
        }
        let h = (b.h * b.h / (b.h + m)).max(28.0);
        let y = b.y + (b.h - h) * self.panes[side].borrow().scroll / m;
        Some(R::new(b.right() - 9.0, y, 6.0, h))
    }

    /// Colonne visibili: (numero, titolo, x, larghezza).
    fn cols(&self, side: usize) -> Vec<(u8, &'static str, f32, f32)> {
        let l = self.lay().list[side];
        let mut c = vec![(1, t!("Dimensione", "Size"), 86.0), (2, t!("Modificato", "Modified"), 126.0)];
        if side == REMOTE && l.w > 520.0 {
            c.push((3, t!("Permessi", "Permissions"), 88.0));
        }
        if side == REMOTE && l.w > 600.0 {
            c.push((4, t!("Proprietario", "Owner"), 92.0));
        }
        let mut x = l.right() - 14.0 - c.iter().map(|c| c.2).sum::<f32>();
        let mut out = vec![(0, t!("Nome", "Name"), l.x + 10.0, x - l.x - 16.0)];
        for (n, t, w) in c {
            out.push((n, t, x, w));
            x += w;
        }
        out
    }

    // ---------------------------------------------------------------- collegamento e cartelle

    fn connect(&self) {
        let gen = self.conn_gen.get() + 1;
        self.conn_gen.set(gen);
        let proc = Arc::new(Proc::new());
        *self.proc.borrow_mut() = proc.clone();
        *self.state.borrow_mut() = State::Connecting;
        self.set_status("", None);
        let (t, post, post2) = (self.target.clone(), self.post.clone(), self.post.clone());
        std::thread::spawn(move || {
            let r = start_link(t, &proc, Box::new(move || post2.send(Ev::Lost(gen))));
            post.send(Ev::Connected(gen, r));
        });
    }

    fn load(&self, side: usize, dir: String, keep: Option<String>) {
        let link = self.link();
        if side == REMOTE && link.is_none() {
            return;
        }
        let gen = {
            let mut p = self.panes[side].borrow_mut();
            p.gen += 1;
            p.loading = true;
            p.gen
        };
        let (post, home) = (self.post.clone(), self.home.borrow().clone());
        std::thread::spawn(move || {
            let res = match &link {
                Some(l) if side == REMOTE => list_remote(&l.client, &dir, &home),
                _ => list_local(&dir),
            };
            post.send(Ev::Listed { side, gen, res, keep });
        });
        self.invalidate();
    }

    fn reload(&self, side: usize, keep: Option<String>) {
        let dir = self.panes[side].borrow().dir.clone();
        if side == LOCAL || !dir.is_empty() {
            self.load(side, dir, keep);
        }
    }

    fn up(&self, side: usize) {
        let dir = self.panes[side].borrow().dir.clone();
        if side == REMOTE {
            if let Some(p) = sftp::parent(&dir) {
                self.load(side, p, Some(sftp::base_name(&dir).to_string()));
            }
        } else if !dir.is_empty() {
            let p = Path::new(&dir);
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dir.clone());
            self.load(side, p.parent().map(|p| p.display().to_string()).unwrap_or_default(), Some(name));
        }
    }

    fn child(&self, side: usize, name: &str) -> String {
        let p = self.panes[side].borrow();
        if side == REMOTE { sftp::join(&p.dir, name) } else { Path::new(&p.dir).join(name).display().to_string() }
    }

    /// Invio o doppio clic: apre la cartella, o copia il file dall'altra parte.
    fn open_row(&self, side: usize, i: usize) {
        let Some(r) = self.panes[side].borrow().rows.get(i).cloned() else { return };
        if r.dir {
            self.load(side, self.child(side, &r.name), None);
        } else {
            self.copy(side, None);
        }
    }

    // ---------------------------------------------------------------- eventi dei thread

    fn pump(&self) {
        while !self.modal.get() {
            let Ok(ev) = self.events.try_recv() else { return };
            self.on_event(ev);
        }
    }

    fn on_event(&self, ev: Ev) {
        match ev {
            Ev::Connected(gen, r) if gen == self.conn_gen.get() => match r {
                Ok((link, who, home)) => {
                    *self.state.borrow_mut() = State::Ready(link);
                    *self.who.borrow_mut() = who;
                    *self.home.borrow_mut() = home.clone();
                    // Dopo una riconnessione si torna dove si era.
                    let cur = self.panes[REMOTE].borrow().dir.clone();
                    let last = LAST_REMOTE.with(|m| m.borrow().get(&self.target.conn.id).cloned()).filter(|_| self.target.conn.id != 0);
                    self.load(REMOTE, if cur.is_empty() { last.unwrap_or(home) } else { cur }, None);
                }
                Err(e) => {
                    *self.state.borrow_mut() = State::Failed(e);
                    self.invalidate();
                }
            },
            Ev::Lost(gen) if gen == self.conn_gen.get() => {
                // Se non era ancora pronto, il motivo arriva con `Connected`.
                if self.link().is_some() {
                    if self.active.borrow().is_none() {
                        self.set_status("", None);
                    }
                    *self.state.borrow_mut() = State::Failed(t!("Il collegamento con il server si è chiuso.", "The connection to the server was closed.").into());
                    self.invalidate();
                }
            }
            Ev::Connected(..) | Ev::Lost(_) => {}
            Ev::Listed { side, gen, res, keep } => self.on_listed(side, gen, res, keep),
            Ev::Done { res, side, keep } => {
                match res {
                    Ok(m) => self.set_status(m, Some(Kind::Ok)),
                    Err(m) => self.set_status(m, Some(Kind::Error)),
                }
                self.reload(side, keep);
            }
            Ev::Ask(n, all, reply) => self.ask_policy(n, all, reply),
            Ev::Copied(r) => self.on_copied(r),
        }
    }

    fn on_listed(&self, side: usize, gen: u64, res: Result<(String, Vec<Row>), String>, keep: Option<String>) {
        if self.panes[side].borrow().gen != gen {
            return;
        }
        self.panes[side].borrow_mut().loading = false;
        match res {
            Ok((dir, rows)) => {
                if side == LOCAL {
                    LAST_LOCAL.with(|l| *l.borrow_mut() = Some(dir.clone()));
                } else {
                    LAST_REMOTE.with(|m| m.borrow_mut().insert(self.target.conn.id, dir.clone()));
                }
                {
                    let mut p = self.panes[side].borrow_mut();
                    let same = p.dir == dir;
                    let old = (p.names(), p.rows.get(p.cur).map(|r| r.name.clone()));
                    p.dir = dir.clone();
                    p.rows = rows;
                    p.sort_rows();
                    match &keep {
                        Some(k) => p.select_names(std::slice::from_ref(k), Some(k)),
                        None if same => p.select_names(&old.0, old.1.as_deref()),
                        None => {
                            p.select_names(&[], None);
                            p.scroll = 0.0;
                        }
                    }
                }
                if keep.is_some() {
                    self.show_cur(side);
                } else {
                    // Con meno righe di prima lo scorrimento può essere oltre la fine.
                    let v = self.panes[side].borrow().scroll;
                    self.scroll_to(side, v);
                }
            }
            Err(e) => {
                self.set_status(e, Some(Kind::Error));
                if side == REMOTE && self.panes[side].borrow().dir.is_empty() {
                    // Prima cartella non leggibile (es. home mancante): si parte dalla radice.
                    self.panes[side].borrow_mut().dir = "/".into();
                    self.load(REMOTE, "/".into(), None);
                }
            }
        }
        let dir = self.panes[side].borrow().dir.clone();
        set_text(self.edits.get()[side], &dir);
        self.invalidate();
    }

    // ---------------------------------------------------------------- copie

    fn selected(&self, side: usize) -> Vec<Row> {
        let p = self.panes[side].borrow();
        let mut v: Vec<usize> = p.sel.iter().copied().collect();
        v.sort_unstable();
        v.into_iter().filter_map(|i| p.rows.get(i).cloned()).collect()
    }

    /// Copia la selezione di `from` dall'altra parte, in `dest` o nella cartella mostrata.
    fn copy(&self, from: usize, dest: Option<String>) {
        let names: Vec<String> = self.selected(from).into_iter().map(|r| self.child(from, &r.name)).collect();
        if from == LOCAL {
            if self.panes[LOCAL].borrow().dir.is_empty() {
                self.set_status(t!("Un disco intero non si può copiare: aprilo e scegli cosa copiare.", "A whole drive cannot be copied: open it and choose what to copy."), Some(Kind::Error));
                return;
            }
            self.upload(names.into_iter().map(PathBuf::from).collect(), dest);
        } else {
            self.download(names, dest);
        }
    }

    fn upload(&self, files: Vec<PathBuf>, dest: Option<String>) {
        let dir = dest.unwrap_or_else(|| self.panes[REMOTE].borrow().dir.clone());
        if files.is_empty() || dir.is_empty() || self.link().is_none() {
            return;
        }
        let first = files[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let label = if files.len() == 1 { tf!("Carico «{first}» in {dir}", "Uploading \"{first}\" to {dir}") } else { tf!("Carico {} elementi in {dir}", "Uploading {} items to {dir}", files.len()) };
        self.enqueue(Job { up: true, locals: files, remotes: Vec::new(), local_dir: PathBuf::new(), remote_dir: dir, label });
    }

    fn download(&self, files: Vec<String>, dest: Option<String>) {
        let dir = dest.unwrap_or_else(|| self.panes[LOCAL].borrow().dir.clone());
        if files.is_empty() || self.link().is_none() {
            return;
        }
        if dir.is_empty() {
            self.set_status(t!("Apri a sinistra la cartella in cui scaricare.", "Open the folder to download to on the left."), Some(Kind::Error));
            return;
        }
        let first = sftp::base_name(&files[0]).to_string();
        let label = if files.len() == 1 { tf!("Scarico «{first}» in {dir}", "Downloading \"{first}\" to {dir}") } else { tf!("Scarico {} elementi in {dir}", "Downloading {} items to {dir}", files.len()) };
        self.enqueue(Job { up: false, locals: Vec::new(), remotes: files, local_dir: PathBuf::from(dir), remote_dir: String::new(), label });
    }

    fn enqueue(&self, j: Job) {
        self.queue.borrow_mut().push_back(j);
        self.next_job();
    }

    /// Avvia la prossima copia in coda, se nessuna è in corso.
    fn next_job(&self) {
        let Some(link) = self.link() else {
            self.queue.borrow_mut().clear();
            return;
        };
        if self.active.borrow().is_some() {
            self.invalidate();
            return;
        }
        let Some(j) = self.queue.borrow_mut().pop_front() else { return };
        let prog = Arc::new(Progress::default());
        let dest = if j.up { j.remote_dir.clone() } else { j.local_dir.display().to_string() };
        *self.active.borrow_mut() = Some(Active { prog: prog.clone(), up: j.up, dest, label: j.label.clone(), samples: VecDeque::new() });
        let post = self.post.clone();
        std::thread::spawn(move || {
            let c = &link.client;
            let r = (|| {
                let plan = if j.up { sftp::plan_upload(c, &j.locals, &j.remote_dir, &prog)? } else { sftp::plan_download(c, &j.remotes, &j.local_dir, &prog)? };
                let mut policy = Policy::Overwrite;
                if plan.conflicts() > 0 {
                    let (tx, rx) = channel();
                    post.send(Ev::Ask(plan.conflicts(), plan.files.len(), tx));
                    // Canale chiuso senza risposta: annullata, o finestra chiusa.
                    policy = rx.recv().map_err(|_| Error::Cancelled)?;
                }
                sftp::run(c, plan, policy, &prog)
            })();
            post.send(Ev::Copied(r));
        });
        self.set_status("", None);
        unsafe {
            let _ = SetTimer(Some(self.hwnd.get()), TIMER_PROG, 200, None);
        }
    }

    fn ask_policy(&self, n: usize, all: usize, reply: Sender<Policy>) {
        let text = match (n, all) {
            (1, 1) => t!("A destinazione c'è già un file con lo stesso nome. Cosa vuoi fare?", "The destination already has a file with the same name. What do you want to do?").to_string(),
            _ => tf!("{n} file su {all} ci sono già a destinazione. Cosa vuoi fare di quelli già presenti?", "{n} of {all} files already exist at the destination. What do you want to do with the existing ones?"),
        };
        let r = self.modal(|| {
            crate::form::choice(
                self.hwnd.get(),
                &text,
                t!("File già presenti", "Files already exist"),
                MB_ICONWARNING,
                &[(100, t!("Sovrascrivi", "Overwrite")), (101, t!("Solo più recenti", "Newer only")), (102, t!("Salta", "Skip")), (IDCANCEL.0, t!("Annulla", "Cancel"))],
            )
        });
        let _ = match r {
            100 => reply.send(Policy::Overwrite),
            101 => reply.send(Policy::Newer),
            102 => reply.send(Policy::Skip),
            _ => return, // `reply` si chiude: la copia si annulla.
        };
    }

    fn on_copied(&self, r: Result<Summary, Error>) {
        let Some(a) = self.active.borrow_mut().take() else { return };
        let mut report = None;
        match r {
            Ok(s) => {
                let mut m = if s.copied == 1 { tf!("1 file copiato in {}", "1 file copied to {}", a.dest) } else { tf!("{} file copiati in {}", "{} files copied to {}", s.copied, a.dest) };
                m.push_str(&format!("  ({})", human_size(s.bytes)));
                if s.kept > 0 {
                    m.push_str(&tf!("  ·  {} già presenti lasciati", "  ·  {} existing left as is", s.kept));
                }
                if !s.skipped.is_empty() {
                    m.push_str(&tf!("  ·  {} collegamenti o file speciali saltati", "  ·  {} links or special files skipped", s.skipped.len()));
                }
                if !s.errors.is_empty() {
                    m.push_str(&tf!("  ·  {} non riusciti", "  ·  {} failed", s.errors.len()));
                    let mut t = tf!("{} file non copiati:\n", "{} files not copied:\n", s.errors.len());
                    for e in s.errors.iter().take(8) {
                        t.push_str(&format!("\n{e}"));
                    }
                    if s.errors.len() > 8 {
                        t.push_str(&tf!("\n… e altri {}", "\n… and {} more", s.errors.len() - 8));
                    }
                    report = Some(t);
                }
                self.set_status(m, Some(if s.errors.is_empty() { Kind::Ok } else { Kind::Error }));
            }
            Err(Error::Cancelled) => self.set_status(t!("Copia annullata.", "Copy cancelled."), Some(Kind::Error)),
            Err(e) => self.set_status(tf!("Copia non riuscita: {e}", "Copy failed: {e}"), Some(Kind::Error)),
        }
        self.reload(if a.up { REMOTE } else { LOCAL }, None);
        self.next_job();
        if self.active.borrow().is_none() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd.get()), TIMER_PROG);
            }
        }
        if let Some(t) = report {
            self.modal(|| message_box(self.hwnd.get(), &t, "Omnix", MB_ICONWARNING));
        }
    }

    /// Byte al secondo negli ultimi secondi.
    fn sample(&self) {
        if let Some(a) = self.active.borrow_mut().as_mut() {
            a.samples.push_back((Instant::now(), a.prog.done.load(Ordering::Relaxed)));
            while a.samples.len() > 20 {
                a.samples.pop_front();
            }
        }
        self.invalidate();
    }

    // ---------------------------------------------------------------- operazioni

    /// Operazione sul server in un thread; poi si rilegge la cartella.
    fn remote_op(&self, keep: Option<String>, ok: String, f: impl FnOnce(&Client) -> Result<(), String> + Send + 'static) {
        let Some(link) = self.link() else { return };
        let post = self.post.clone();
        std::thread::spawn(move || {
            let res = f(&link.client).map(|_| ok);
            post.send(Ev::Done { res, side: REMOTE, keep });
        });
    }

    fn ask(&self, title: &str, label: &str, initial: &str) -> Option<String> {
        self.modal(|| crate::dialogs::ask_name(self.hwnd.get(), title, label, initial))
    }

    /// Nome di una sola voce, senza percorso.
    fn ask_entry(&self, title: &str, initial: &str) -> Option<String> {
        let n = self.ask(title, t!("Nome", "Name"), initial)?;
        if n == "." || n == ".." || n.contains(['/', '\\']) {
            self.set_status(tf!("«{n}» non è un nome valido.", "\"{n}\" is not a valid name."), Some(Kind::Error));
            return None;
        }
        Some(n)
    }

    fn new_folder(&self, side: usize) {
        if self.panes[side].borrow().dir.is_empty() {
            return;
        }
        let Some(n) = self.ask_entry(t!("Nuova cartella", "New folder"), "") else { return };
        let path = self.child(side, &n);
        let ok = tf!("Cartella «{n}» creata.", "Folder \"{n}\" created.");
        if side == REMOTE {
            self.remote_op(Some(n), ok, move |c| c.mkdir(&path).map_err(|e| format!("{path}: {e}")));
        } else {
            let res = std::fs::create_dir(&path).map(|_| ok).map_err(|e| format!("{path}: {e}"));
            self.on_event(Ev::Done { res, side, keep: Some(n) });
        }
    }

    fn rename(&self) {
        let sel = self.selected(REMOTE);
        let [r] = sel.as_slice() else { return };
        let Some(n) = self.ask_entry(t!("Rinomina", "Rename"), &r.name).filter(|n| *n != r.name) else { return };
        let (a, b) = (self.child(REMOTE, &r.name), self.child(REMOTE, &n));
        self.remote_op(Some(n.clone()), tf!("«{}» rinominato in «{n}».", "\"{}\" renamed to \"{n}\".", r.name), move |c| {
            // Il server risponde solo "Failure": meglio dire perché.
            if c.lstat(&b).is_ok() {
                return Err(tf!("{b} esiste già.", "{b} already exists."));
            }
            c.rename(&a, &b).map_err(|e| format!("{a}: {e}"))
        });
    }

    fn chmod(&self) {
        let sel = self.selected(REMOTE);
        let Some(first) = sel.first() else { return };
        let cur = first.mode.map(|m| format!("{:03o}", m & 0o7777)).unwrap_or_default();
        let Some(t) = self.ask(t!("Permessi", "Permissions"), t!("In ottale, es. 644", "Octal, e.g. 644"), &cur) else { return };
        let Some(mode) = u32::from_str_radix(&t, 8).ok().filter(|m| *m <= 0o7777 && t.len() >= 3) else {
            self.set_status(tf!("«{t}» non è un valore valido: servono 3 o 4 cifre da 0 a 7.", "\"{t}\" is not valid: use 3 or 4 digits from 0 to 7."), Some(Kind::Error));
            return;
        };
        let paths: Vec<String> = sel.iter().map(|r| self.child(REMOTE, &r.name)).collect();
        self.remote_op(None, t!("Permessi modificati.", "Permissions changed.").into(), move |c| paths.iter().try_for_each(|p| c.chmod(p, mode).map_err(|e| format!("{p}: {e}"))));
    }

    fn delete(&self) {
        let sel = self.selected(REMOTE);
        if sel.is_empty() || self.link().is_none() {
            return;
        }
        let dirs = sel.iter().any(|r| r.dir && !r.link);
        let mut text = if sel.len() == 1 { tf!("Eliminare «{}» dal server?", "Delete \"{}\" from the server?", sel[0].name) } else { tf!("Eliminare {} elementi dal server?", "Delete {} items from the server?", sel.len()) };
        text.push_str(if dirs {
            t!("\nLe cartelle si eliminano con tutto il contenuto. L'operazione non si può annullare.", "\nFolders are deleted with everything in them. This cannot be undone.")
        } else {
            t!("\nL'operazione non si può annullare.", "\nThis cannot be undone.")
        });
        if self.modal(|| message_box(self.hwnd.get(), &text, t!("Elimina", "Delete"), MB_YESNO | MB_ICONWARNING)) != IDYES {
            return;
        }
        let paths: Vec<String> = sel.iter().map(|r| self.child(REMOTE, &r.name)).collect();
        self.set_status(t!("Eliminazione in corso…", "Deleting…"), Some(Kind::Busy));
        let closing = self.closing.clone();
        let ok = if paths.len() == 1 { tf!("«{}» eliminato.", "\"{}\" deleted.", sel[0].name) } else { tf!("{} elementi eliminati.", "{} items deleted.", paths.len()) };
        self.remote_op(None, ok, move |c| paths.iter().try_for_each(|p| c.remove(p, &closing).map_err(|e| format!("{p}: {e}"))));
    }

    fn act(&self, a: Act) {
        match a {
            Act::Up(s) => self.up(s),
            Act::Home(LOCAL) => self.load(LOCAL, std::env::var("USERPROFILE").unwrap_or_default(), None),
            Act::Home(s) => self.load(s, self.home.borrow().clone(), None),
            Act::Refresh(s) => self.reload(s, None),
            Act::NewFolder(s) => self.new_folder(s),
            Act::Copy(s) => self.copy(s, None),
            Act::Sort(s, c) => {
                let mut p = self.panes[s].borrow_mut();
                p.sort = if p.sort.0 == c { (c, !p.sort.1) } else { (c, true) };
                p.resort();
            }
            Act::Cancel => {
                self.queue.borrow_mut().clear();
                if let Some(a) = self.active.borrow().as_ref() {
                    a.prog.cancel.store(true, Ordering::Relaxed);
                }
            }
            Act::Reconnect => self.connect(),
        }
        self.invalidate();
    }

    fn enabled(&self, a: Act) -> bool {
        let ready = self.link().is_some();
        let dir = |s: usize| !self.panes[s].borrow().dir.is_empty();
        match a {
            Act::Up(LOCAL) | Act::NewFolder(LOCAL) => dir(LOCAL),
            Act::Up(s) => ready && self.panes[s].borrow().dir != "/",
            Act::Home(s) | Act::Refresh(s) => s == LOCAL || ready,
            Act::NewFolder(s) => ready && dir(s),
            Act::Copy(s) => ready && dir(LOCAL) && dir(REMOTE) && !self.panes[s].borrow().sel.is_empty(),
            Act::Cancel => self.active.borrow().as_ref().is_some_and(|a| !a.prog.cancel.load(Ordering::Relaxed)),
            _ => true,
        }
    }

    fn context_menu(&self, side: usize) {
        const OPEN: u16 = 1;
        const COPY: u16 = 2;
        const COPY_TO: u16 = 3;
        const RENAME: u16 = 4;
        const CHMOD: u16 = 5;
        const PATH: u16 = 6;
        const DELETE: u16 = 7;
        const FOLDER: u16 = 8;
        const REFRESH: u16 = 9;
        const EXPLORER: u16 = 10;
        let sel = self.selected(side);
        let one = sel.len() == 1;
        let mut m = Vec::new();
        if one && sel[0].dir {
            m.push(Item::new(OPEN, t!("Apri\tInvio", "Open\tEnter"), true, false).with_glyph(glyph::FOLDER_OPEN));
        }
        if !sel.is_empty() {
            let can = self.enabled(Act::Copy(side));
            if side == LOCAL {
                m.push(Item::new(COPY, t!("Carica sul server", "Upload to the server"), can, false).with_glyph(glyph::UPLOAD));
            } else {
                m.push(Item::new(COPY, t!("Scarica", "Download"), can, false).with_glyph(glyph::DOWNLOAD));
                m.push(Item::new(COPY_TO, t!("Scarica in…", "Download to…"), self.link().is_some(), false).with_glyph(glyph::FOLDER));
                m.push(Item::separator());
                m.push(Item::new(RENAME, t!("Rinomina…\tF2", "Rename…\tF2"), one, false).with_glyph(glyph::EDIT));
                m.push(Item::new(CHMOD, t!("Permessi…", "Permissions…"), true, false).with_glyph(glyph::LOCK));
                m.push(Item::new(DELETE, t!("Elimina…\tCanc", "Delete…\tDel"), true, false).with_glyph(glyph::DELETE));
            }
            m.push(Item::separator());
            m.push(Item::new(PATH, t!("Copia percorso", "Copy path"), true, false).with_glyph(glyph::COPY));
        }
        if side == LOCAL {
            m.push(Item::new(EXPLORER, t!("Apri in Esplora file", "Open in File Explorer"), self.enabled(Act::Up(LOCAL)), false).with_glyph(glyph::OPEN_EXTERNAL));
        }
        if !m.is_empty() {
            m.push(Item::separator());
        }
        m.push(Item::new(FOLDER, t!("Nuova cartella…", "New folder…"), self.enabled(Act::NewFolder(side)), false).with_glyph(glyph::NEW_FOLDER));
        m.push(Item::new(REFRESH, t!("Aggiorna\tF5", "Refresh\tF5"), self.enabled(Act::Refresh(side)), false).with_glyph(glyph::REFRESH));
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        match self.modal(|| menu::popup(self.hwnd.get(), m, pt.x + 2, pt.y + 2, 0.0)) {
            Some(OPEN) => {
                let i = self.panes[side].borrow().sel.iter().next().copied();
                if let Some(i) = i {
                    self.open_row(side, i);
                }
            }
            Some(COPY) => self.copy(side, None),
            Some(COPY_TO) => {
                if let Some(d) = self.modal(|| crate::mainwin::pick_folder(self.hwnd.get(), t!("Scarica in", "Download to"))) {
                    self.copy(side, Some(d.display().to_string()));
                }
            }
            Some(RENAME) => self.rename(),
            Some(CHMOD) => self.chmod(),
            Some(DELETE) => self.delete(),
            Some(PATH) => clipboard_set(self.hwnd.get(), &sel.iter().map(|r| self.child(side, &r.name)).collect::<Vec<_>>().join("\r\n")),
            Some(FOLDER) => self.new_folder(side),
            Some(REFRESH) => self.reload(side, None),
            Some(EXPLORER) => {
                let _ = std::process::Command::new("explorer.exe").arg(&self.panes[LOCAL].borrow().dir).spawn();
            }
            _ => {}
        }
    }

    // ---------------------------------------------------------------- mouse e tastiera

    fn on_down(&self, x: f32, y: f32, double: bool) {
        unsafe {
            let _ = SetFocus(Some(self.hwnd.get()));
        }
        let hit = self.hits.borrow().iter().rev().find(|(r, _)| r.contains(x, y)).map(|h| h.1);
        if let Some(a) = hit {
            if self.enabled(a) {
                self.act(a);
            }
            return;
        }
        let side = self.side_at(x);
        if !self.lay().list[side].contains(x, y) {
            return;
        }
        self.focus.set(side);
        if let Some(t) = self.thumb(side).filter(|t| x >= t.x - 4.0) {
            // Fuori dal cursore la barra porta subito a quel punto.
            let grab = if y >= t.y && y < t.bottom() { y - t.y } else { t.h / 2.0 };
            self.drag.set(Drag::Scroll { side, grab });
            self.on_move(x, y);
        } else if let Some(i) = self.row_at(side, x, y) {
            if double {
                self.panes[side].borrow_mut().go(i, false);
                self.open_row(side, i);
                return;
            }
            let (ctrl, shift) = unsafe { (GetKeyState(VK_CONTROL.0 as i32) < 0, GetKeyState(VK_SHIFT.0 as i32) < 0) };
            let mut p = self.panes[side].borrow_mut();
            let mut collapse = false;
            if ctrl {
                if !p.sel.remove(&i) {
                    p.sel.insert(i);
                }
                (p.cur, p.anchor) = (i, i);
            } else if shift {
                p.go(i, true);
            } else if p.sel.contains(&i) {
                // Forse si trascina tutta la selezione: si decide al rilascio.
                collapse = true;
            } else {
                p.go(i, false);
            }
            self.drag.set(Drag::Press { side, row: i, x, y, collapse });
        } else {
            self.panes[side].borrow_mut().sel.clear();
        }
        if self.drag.get() != Drag::None {
            unsafe { SetCapture(self.hwnd.get()) };
        }
        self.invalidate();
    }

    fn on_move(&self, x: f32, y: f32) {
        self.mouse.set((x, y));
        match self.drag.get() {
            Drag::Press { side, x: x0, y: y0, .. } if (x - x0).abs().max((y - y0).abs()) > 5.0 => {
                if !self.panes[side].borrow().sel.is_empty() {
                    self.drag.set(Drag::Files(side));
                }
            }
            Drag::Scroll { side, grab } => {
                if let Some(t) = self.thumb(side) {
                    let b = self.body(side);
                    self.scroll_to(side, (y - grab - b.y) / (b.h - t.h).max(1.0) * self.max_scroll(side));
                }
            }
            _ => {}
        }
        let h = self.hits.borrow().iter().rev().find(|(r, _)| r.contains(x, y)).map(|h| h.1);
        if self.hover.replace(h) != h || self.drag.get() != Drag::None {
            self.invalidate();
        }
    }

    /// Destinazione di un rilascio in (x, y) nel pannello `side`: la cartella sotto il mouse o
    /// quella mostrata.
    fn drop_dir(&self, side: usize, x: f32, y: f32) -> Option<String> {
        if !self.lay().list[side].contains(x, y) {
            return None;
        }
        let name = self.row_at(side, x, y).and_then(|i| self.panes[side].borrow().rows.get(i).filter(|r| r.dir).map(|r| r.name.clone()));
        Some(match name {
            Some(n) => self.child(side, &n),
            None => self.panes[side].borrow().dir.clone(),
        })
    }

    fn on_up(&self, x: f32, y: f32) {
        let d = self.drag.replace(Drag::None);
        unsafe {
            let _ = ReleaseCapture();
        }
        match d {
            Drag::Press { side, row, collapse: true, .. } => self.panes[side].borrow_mut().go(row, false),
            Drag::Files(from) => {
                if let Some(dir) = self.drop_dir(1 - from, x, y) {
                    self.copy(from, Some(dir));
                }
            }
            _ => {}
        }
        self.invalidate();
    }

    fn on_drop(&self, wp: WPARAM) {
        let mut pt = POINT::default();
        unsafe {
            let _ = DragQueryPoint(HDROP(wp.0 as *mut c_void), &mut pt);
        }
        let files = crate::transfer::dropped_files(wp);
        match self.drop_dir(REMOTE, self.dip(pt.x), self.dip(pt.y)) {
            Some(dir) if self.link().is_some() => self.upload(files, Some(dir)),
            _ => self.set_status(t!("Per caricare i file rilasciali sull'elenco del server, a destra.", "To upload files, drop them on the server list on the right."), Some(Kind::Error)),
        }
    }

    fn on_key(&self, vk: VIRTUAL_KEY) {
        let side = self.focus.get();
        let (ctrl, shift) = unsafe { (GetKeyState(VK_CONTROL.0 as i32) < 0, GetKeyState(VK_SHIFT.0 as i32) < 0) };
        let page = (self.body(side).h / ROW_H).max(1.0) as usize;
        let (cur, n) = {
            let p = self.panes[side].borrow();
            // Senza selezione la prima freccia sceglie la riga corrente.
            (p.cur, p.rows.len())
        };
        let to = match vk {
            VK_UP => cur.saturating_sub(1),
            VK_DOWN if self.panes[side].borrow().sel.is_empty() => cur,
            VK_DOWN => cur + 1,
            VK_PRIOR => cur.saturating_sub(page),
            VK_NEXT => cur + page,
            VK_HOME => 0,
            VK_END => n.saturating_sub(1),
            _ => {
                match vk {
                    VK_TAB => self.focus.set(1 - side),
                    VK_RETURN if !self.panes[side].borrow().sel.is_empty() => self.open_row(side, cur),
                    VK_BACK if self.enabled(Act::Up(side)) => self.up(side),
                    VK_F5 => self.reload(side, None),
                    VK_F2 if side == REMOTE => self.rename(),
                    VK_DELETE if side == REMOTE => self.delete(),
                    VK_A if ctrl => {
                        let mut p = self.panes[side].borrow_mut();
                        p.sel = (0..n).collect();
                    }
                    VK_ESCAPE => {
                        self.drag.set(Drag::None);
                        self.panes[side].borrow_mut().sel.clear();
                    }
                    _ => return,
                }
                self.invalidate();
                return;
            }
        };
        self.panes[side].borrow_mut().go(to, shift);
        self.show_cur(side);
    }

    /// Scrivendo si va alla prima voce che inizia così.
    fn on_char(&self, c: char) {
        if c.is_control() {
            return;
        }
        let q = {
            let mut t = self.typed.borrow_mut();
            if t.1.is_none_or(|i| i.elapsed() > Duration::from_millis(1000)) {
                t.0.clear();
            }
            t.0.extend(c.to_lowercase());
            t.1 = Some(Instant::now());
            t.0.clone()
        };
        let side = self.focus.get();
        let i = self.panes[side].borrow().rows.iter().position(|r| r.name.to_lowercase().starts_with(&q));
        if let Some(i) = i {
            self.panes[side].borrow_mut().go(i, false);
            self.show_cur(side);
        }
    }

    // ---------------------------------------------------------------- disegno

    fn paint(&self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd.get(), &mut rc);
        }
        self.hits.borrow_mut().clear();
        self.canvas.borrow_mut().draw(rc.right as u32, rc.bottom as u32, self.dpi.get(), |p| {
            p.clear(pal().content);
            let l = self.lay();
            for side in [LOCAL, REMOTE] {
                self.paint_pane(p, &l, side);
            }
            self.paint_bar(p, l.bar);
            if let Drag::Files(from) = self.drag.get() {
                let sel = self.selected(from);
                let t = if sel.len() == 1 { sel[0].name.clone() } else { tf!("{} elementi", "{} items", sel.len()) };
                let (x, y) = self.mouse.get();
                let r = R::new(x + 12.0, y + 8.0, (measure(&t, Font::Body) + 24.0).min(320.0), 28.0);
                p.round(r, 6.0, pal().accent);
                p.text(&t, r.inset(12.0, 0.0), Font::Body, pal().on_accent, Align::Left);
            }
        });
    }

    fn icon_button(&self, p: &Painter, r: R, g: char, a: Act) {
        let on = self.enabled(a);
        if on && self.hover.get() == Some(a) {
            p.round(r, 6.0, pal().hover);
        }
        p.icon(g, r, Font::Icon, if on { pal().text_dim } else { pal().border });
        self.hits.borrow_mut().push((r, a));
    }

    fn button(&self, p: &Painter, r: R, g: char, text: &str, a: Act, primary: bool) {
        let c = pal();
        let (on, hot) = (self.enabled(a), self.hover.get() == Some(a));
        let (bg, fg) = match (on, primary) {
            (true, true) => (if hot { c.accent_hover } else { c.accent }, c.on_accent),
            (true, false) => (if hot { c.hover } else { c.card }, c.text),
            _ => (c.card, c.text_faint),
        };
        p.round(r, 6.0, bg);
        if !(on && primary) {
            p.round_stroke(r, 6.0, c.border, 1.0);
        }
        let w = measure(text, Font::BodyBold) + 24.0;
        let x = r.x + (r.w - w) / 2.0;
        p.icon(g, R::new(x, r.y, 16.0, r.h), Font::Icon, fg);
        p.text(text, R::new(x + 24.0, r.y, w, r.h), Font::BodyBold, fg, Align::Left);
        self.hits.borrow_mut().push((r, a));
    }

    fn paint_pane(&self, p: &Painter, l: &Lay, side: usize) {
        let c = pal();
        let t = l.title[side];
        let (g, col, name) = if side == LOCAL { (glyph::MONITOR, c.accent, t!("Questo PC", "This PC").to_string()) } else { (glyph::TERMINAL, c.ssh, self.who.borrow().clone()) };
        p.icon(g, R::new(t.x, t.y, 24.0, t.h), Font::Icon, col);
        p.text(&name, R::new(t.x + 32.0, t.y, t.w - 32.0 - 4.0 * 34.0 - 8.0, t.h), Font::H2, c.text, Align::Left);
        let mut x = t.right() - 4.0 * 34.0;
        for (g, a) in [(glyph::UP, Act::Up(side)), (glyph::HOME, Act::Home(side)), (glyph::REFRESH, Act::Refresh(side)), (glyph::NEW_FOLDER, Act::NewFolder(side))] {
            self.icon_button(p, R::new(x + 2.0, t.y + 2.0, 30.0, 30.0), g, a);
            x += 34.0;
        }
        p.round(l.path[side], 6.0, c.input);
        p.round_stroke(l.path[side], 6.0, c.border, 1.0);

        let list = l.list[side];
        p.round(list, 8.0, c.card);
        let target = matches!(self.drag.get(), Drag::Files(f) if f != side) && list.contains(self.mouse.get().0, self.mouse.get().1);
        p.round_stroke(list, 8.0, if target { c.accent } else { c.border }, if target { 2.0 } else { 1.0 });
        let cols = self.cols(side);
        let sort = self.panes[side].borrow().sort;
        for &(n, title, x, w) in &cols {
            let r = R::new(x, list.y, w - 6.0, HEAD_H);
            let a = Act::Sort(side, n);
            let fg = if self.hover.get() == Some(a) { c.text } else { c.text_dim };
            if n == 1 {
                p.text(title, R::new(x, list.y, w - 16.0, HEAD_H), Font::SmallBold, fg, Align::Right);
            } else {
                p.text(title, r, Font::SmallBold, fg, Align::Left);
            }
            if sort.0 == n {
                let sx = if n == 1 { x + w - 14.0 } else { x + measure(title, Font::SmallBold) + 3.0 };
                p.icon(if sort.1 { glyph::SORT_UP } else { glyph::SORT_DOWN }, R::new(sx, list.y, 12.0, HEAD_H), Font::IconSmall, fg);
            }
            self.hits.borrow_mut().push((r, a));
        }
        p.hline(list.x + 1.0, list.right() - 1.0, list.y + HEAD_H - 1.0, c.border);

        let body = self.body(side);
        let failed = match &*self.state.borrow() {
            _ if side == LOCAL => None,
            State::Ready(_) => None,
            State::Connecting => Some(None),
            State::Failed(e) => Some(Some(e.clone())),
        };
        if let Some(err) = failed {
            let w = (body.w - 48.0).min(440.0);
            let x = body.x + (body.w - w) / 2.0;
            let y = body.y + body.h * 0.25;
            let (g, col) = if err.is_some() { (glyph::ERROR, c.err) } else { (glyph::SYNC, c.warn) };
            p.icon(g, R::new(body.x, y, body.w, 36.0), Font::IconLarge, col);
            match err {
                None => p.text(t!("Collegamento in corso…", "Connecting…"), R::new(x, y + 44.0, w, 24.0), Font::Body, c.text_dim, Align::Center),
                Some(e) => {
                    let h = crate::gfx::measure_paragraph(&e, w) + 4.0;
                    // Su una riga sola: centrato come l'icona e il pulsante.
                    let dx = if h < 30.0 { ((w - measure(&e, Font::Body)) / 2.0).max(0.0) } else { 0.0 };
                    p.paragraph(&e, R::new(x + dx, y + 46.0, w - dx, h), c.text);
                    self.button(p, R::new(body.x + (body.w - 150.0) / 2.0, y + 62.0 + h, 150.0, 34.0), glyph::REFRESH, t!("Ricollega", "Reconnect"), Act::Reconnect, true);
                }
            }
        } else {
            self.paint_rows(p, body, side, &cols, target);
        }

        let f = l.foot[side];
        let pane = self.panes[side].borrow();
        let sel: Vec<&Row> = pane.sel.iter().filter_map(|&i| pane.rows.get(i)).collect();
        let size: u64 = sel.iter().filter(|r| !r.dir).map(|r| r.size).sum();
        let text = match sel.len() {
            _ if side == REMOTE && !matches!(&*self.state.borrow(), State::Ready(_)) => String::new(),
            _ if pane.loading => t!("Lettura della cartella…", "Reading folder…").to_string(),
            0 if pane.rows.len() == 1 => t!("1 elemento", "1 item").to_string(),
            0 => tf!("{} elementi", "{} items", pane.rows.len()),
            n => {
                let mut s = if n == 1 { t!("1 selezionato", "1 selected").to_string() } else { tf!("{n} selezionati", "{n} selected") };
                if size > 0 {
                    s.push_str(&format!("  ·  {}", human_size(size)));
                }
                s
            }
        };
        drop(pane);
        let (g, label) = if side == LOCAL { (glyph::UPLOAD, t!("Carica", "Upload")) } else { (glyph::DOWNLOAD, t!("Scarica", "Download")) };
        p.text(&text, R::new(f.x + 4.0, f.y, f.w - 140.0, f.h), Font::Small, c.text_dim, Align::Left);
        self.button(p, R::new(f.right() - 124.0, f.y, 124.0, f.h), g, label, Act::Copy(side), true);
    }

    fn paint_rows(&self, p: &Painter, body: R, side: usize, cols: &[(u8, &str, f32, f32)], target: bool) {
        let c = pal();
        let pane = self.panes[side].borrow();
        let active = self.focus.get() == side;
        if pane.rows.is_empty() && !pane.loading {
            p.text(t!("Cartella vuota", "Empty folder"), R::new(body.x, body.y + 12.0, body.w, 30.0), Font::Body, c.text_faint, Align::Center);
        }
        let over = if target { self.row_at(side, self.mouse.get().0, self.mouse.get().1) } else { None };
        p.clip(body, || {
            let first = (pane.scroll / ROW_H) as usize;
            let count = (body.h / ROW_H) as usize + 2;
            for (i, row) in pane.rows.iter().enumerate().skip(first).take(count) {
                let r = R::new(body.x + 4.0, body.y + i as f32 * ROW_H - pane.scroll, body.w - 16.0, ROW_H);
                if pane.sel.contains(&i) {
                    p.round(r.inset(0.0, 1.0), 5.0, if active { c.selected } else { c.hover });
                }
                if active && i == pane.cur && pane.sel.len() > 1 || over == Some(i) && row.dir {
                    p.round_stroke(r.inset(0.0, 1.0), 5.0, c.accent, 1.0);
                }
                let fg = if row.dim { c.text_faint } else { c.text };
                for &(n, _, x, w) in cols {
                    let cell = R::new(x, r.y, w - 8.0, r.h);
                    match n {
                        0 => {
                            let (g, col) = if row.dir { (glyph::FOLDER, c.folder) } else { (glyph::DOCUMENT, c.text_dim) };
                            p.icon(g, R::new(x, r.y, 18.0, r.h), Font::Icon, col);
                            if row.link {
                                p.icon(glyph::LINK, R::new(x + 9.0, r.y + 7.0, 12.0, 16.0), Font::IconSmall, c.accent);
                            }
                            p.text(&row.name, R::new(x + 26.0, r.y, w - 34.0, r.h), Font::Body, fg, Align::Left);
                        }
                        1 if !row.dir => p.text(&human_size(row.size), R::new(x, r.y, w - 16.0, r.h), Font::Small, c.text_dim, Align::Right),
                        2 => p.text(&row.mtime.map(date_text).unwrap_or_default(), cell, Font::Small, c.text_dim, Align::Left),
                        3 => p.text(&row.mode.map(sftp::mode_text).unwrap_or_default(), cell, Font::Small, c.text_dim, Align::Left),
                        4 => p.text(&row.owner, cell, Font::Small, c.text_dim, Align::Left),
                        _ => {}
                    }
                }
            }
        });
        drop(pane);
        if let Some(t) = self.thumb(side) {
            let on = matches!(self.drag.get(), Drag::Scroll { side: s, .. } if s == side);
            p.round(t, 3.0, if on { c.text_dim } else { c.text_faint });
        }
    }

    fn paint_bar(&self, p: &Painter, b: R) {
        let c = pal();
        p.fill(b, c.sidebar);
        p.hline(0.0, b.w, b.y, c.border);
        let x = PAD + 28.0;
        let active = self.active.borrow();
        let Some(a) = active.as_ref() else {
            let s = self.status.borrow();
            let (text, g, col) = match s.1 {
                Some(Kind::Ok) => (s.0.as_str(), glyph::CHECK, c.ok),
                Some(Kind::Error) => (s.0.as_str(), glyph::WARNING, c.err),
                Some(Kind::Busy) => (s.0.as_str(), glyph::SYNC, c.warn),
                None => (
                    t!(
                        "Trascina i file da un elenco all'altro, o da Esplora file sull'elenco del server.",
                        "Drag files from one list to the other, or from File Explorer onto the server list."
                    ),
                    glyph::INFO,
                    c.text_faint,
                ),
            };
            p.icon(g, R::new(PAD, b.y, 20.0, b.h), Font::Icon, col);
            p.text(text, R::new(x, b.y, b.w - x - PAD, b.h), Font::Body, if s.1.is_some() { c.text } else { c.text_dim }, Align::Left);
            return;
        };
        let get = |v: &std::sync::atomic::AtomicU64| v.load(Ordering::Relaxed);
        let (done, total, n, files) = (get(&a.prog.done), get(&a.prog.total), get(&a.prog.files_done), get(&a.prog.files_total));
        let btn = R::new(b.w - PAD - 110.0, b.y + 14.0, 110.0, 34.0);
        let w = btn.x - x - 18.0;
        p.icon(if a.up { glyph::UPLOAD } else { glyph::DOWNLOAD }, R::new(PAD, b.y, 20.0, b.h), Font::Icon, c.accent);
        let mut info = if a.prog.cancel.load(Ordering::Relaxed) {
            t!("Annullamento…", "Cancelling…").to_string()
        } else if files == 0 {
            t!("Preparazione…", "Preparing…").to_string()
        } else {
            let mut s = tf!("{} di {}", "{} of {}", human_size(done.min(total)), human_size(total));
            if files > 1 {
                s.push_str(&tf!("  ·  file {} di {files}", "  ·  file {} of {files}", (n + 1).min(files)));
            }
            if let (Some(f), Some(l)) = (a.samples.front(), a.samples.back()) {
                let secs = l.0.duration_since(f.0).as_secs_f64();
                let speed = l.1.saturating_sub(f.1) as f64 / secs.max(0.001);
                if secs > 0.5 && speed > 1.0 {
                    let left = (total.saturating_sub(done) as f64 / speed) as u64;
                    s.push_str(&format!("  ·  {}/s  ·  {}:{:02}", human_size(speed as u64), left / 60, left % 60));
                }
            }
            s
        };
        let waiting = self.queue.borrow().len();
        if waiting > 0 {
            info.push_str(&tf!("  ·  {waiting} in coda", "  ·  {waiting} queued"));
        }
        let iw = (measure(&info, Font::Small) + 4.0).min(w * 0.6);
        let cur = a.prog.current.lock().unwrap().clone();
        let label = if files > 1 && !cur.is_empty() { format!("{}: {cur}", a.label) } else { a.label.clone() };
        p.text(&label, R::new(x, b.y + 10.0, w - iw - 12.0, 22.0), Font::Body, c.text, Align::Left);
        p.text(&info, R::new(x + w - iw, b.y + 10.0, iw, 22.0), Font::Small, c.text_dim, Align::Right);
        let track = R::new(x, b.y + 40.0, w, 6.0);
        p.round(track, 3.0, c.border);
        if total > 0 {
            p.round(R::new(x, track.y, (w * (done as f32 / total as f32).min(1.0)).max(6.0), 6.0), 3.0, c.accent);
        }
        self.button(p, btn, glyph::CLOSE, t!("Annulla", "Cancel"), Act::Cancel, false);
    }
}

/// Casella del percorso: Invio apre la cartella scritta, Esc ripristina quella mostrata.
unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, side: usize) -> LRESULT {
    unsafe {
        let parent = GetParent(hwnd).unwrap_or_default();
        match (msg, VIRTUAL_KEY(wp.0 as u16)) {
            (WM_KEYDOWN, VK_RETURN | VK_ESCAPE | VK_TAB) => {
                let p = GetWindowLongPtrW(parent, GWLP_USERDATA) as *const Win;
                if !p.is_null() {
                    let win = &*p;
                    if wp.0 as u16 == VK_RETURN.0 {
                        win.load(side, get_text(hwnd).trim().trim_matches('"').to_string(), None);
                    } else {
                        let dir = win.panes[side].borrow().dir.clone();
                        set_text(hwnd, &dir);
                    }
                    win.focus.set(side);
                }
                let _ = SetFocus(Some(parent));
                LRESULT(0)
            }
            // Già gestiti: niente segnale acustico.
            (WM_CHAR, VK_RETURN | VK_ESCAPE | VK_TAB) => LRESULT(0),
            _ => DefSubclassProc(hwnd, msg, wp, lp),
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            let p = cs.lpCreateParams as *mut Win;
            (*p).hwnd.set(hwnd);
            (*p).post.1 = hwnd.0 as isize;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, p as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Win;
        if p.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        // Lo stato resta vivo per tutta la chiamata, anche se la finestra viene distrutta intanto.
        Rc::increment_strong_count(p);
        let win = Rc::from_raw(p);
        let xy = || (win.dip(get_x_lparam(lp)), win.dip(get_y_lparam(lp)));
        match msg {
            WM_FILES_EV => win.pump(),
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                win.paint();
                let _ = EndPaint(hwnd, &ps);
            }
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wp.0 as *mut c_void);
                SetTextColor(hdc, cref(pal().text));
                SetBkColor(hdc, cref(pal().input));
                SetDCBrushColor(hdc, cref(pal().input));
                return LRESULT(GetStockObject(DC_BRUSH).0 as isize);
            }
            WM_SIZE => {
                win.place_edits();
                for s in [LOCAL, REMOTE] {
                    let v = win.panes[s].borrow().scroll;
                    win.scroll_to(s, v);
                }
            }
            WM_GETMINMAXINFO => {
                let m = &mut *(lp.0 as *mut MINMAXINFO);
                m.ptMinTrackSize = POINT { x: win.px(860.0), y: win.px(460.0) };
            }
            WM_DPICHANGED => {
                win.dpi.set(loword(wp.0) as u32);
                win.set_font();
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                win.place_edits();
                win.invalidate();
            }
            WM_TIMER => win.sample(),
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let (x, y) = xy();
                win.on_down(x, y, msg == WM_LBUTTONDBLCLK);
            }
            WM_MOUSEMOVE => {
                let (x, y) = xy();
                win.on_move(x, y);
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
            }
            WM_MOUSELEAVE => {
                win.hover.set(None);
                win.invalidate();
            }
            WM_LBUTTONUP => {
                let (x, y) = xy();
                win.on_up(x, y);
            }
            WM_CAPTURECHANGED => {
                win.drag.set(Drag::None);
                win.invalidate();
            }
            WM_RBUTTONUP => {
                let (x, y) = xy();
                let side = win.side_at(x);
                if win.lay().list[side].contains(x, y) {
                    win.focus.set(side);
                    let row = win.row_at(side, x, y);
                    {
                        let mut p = win.panes[side].borrow_mut();
                        match row {
                            Some(i) if p.sel.contains(&i) => {}
                            Some(i) => p.go(i, false),
                            None => p.sel.clear(),
                        }
                    }
                    win.invalidate();
                    win.context_menu(side);
                }
            }
            WM_MOUSEWHEEL => {
                let mut pt = POINT { x: get_x_lparam(lp), y: get_y_lparam(lp) };
                let _ = ScreenToClient(hwnd, &mut pt);
                let side = win.side_at(win.dip(pt.x));
                let v = win.panes[side].borrow().scroll - (hiword(wp.0) as i16) as f32 / 120.0 * ROW_H * 3.0;
                win.scroll_to(side, v);
            }
            WM_KEYDOWN => win.on_key(VIRTUAL_KEY(wp.0 as u16)),
            WM_CHAR => {
                if let Some(c) = char::from_u32(wp.0 as u32) {
                    win.on_char(c);
                }
            }
            WM_DROPFILES => win.on_drop(wp),
            // Tornando qui da un'altra finestra, i file di questo PC possono essere cambiati.
            WM_ACTIVATE if loword(wp.0) as u32 != WA_INACTIVE && !win.modal.get() && win.edits.get()[0] != HWND::default() => {
                win.reload(LOCAL, None);
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_CLOSE => {
                let n = win.jobs();
                if n > 0 && win.modal(|| message_box(hwnd, t!("C'è una copia in corso. Interromperla e chiudere?", "A copy is in progress. Stop it and close?"), "Omnix", MB_YESNO | MB_ICONQUESTION)) != IDYES {
                    return LRESULT(0);
                }
                let _ = DestroyWindow(hwnd);
            }
            WM_NCDESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                WINDOWS.with(|w| w.borrow_mut().retain(|(_, h)| *h != hwnd));
                win.closing.store(true, Ordering::Relaxed);
                win.act(Act::Cancel);
                // Una copia in corso ripulisce e poi lascia il collegamento, che allora si chiude.
                if win.link().is_none() {
                    win.proc.borrow().kill();
                }
                let _ = DeleteObject(win.font.get().into());
                drop(Rc::from_raw(p));
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane() -> Pane {
        let row = |name: &str, dir, size| Row { name: name.into(), dir, size, ..Default::default() };
        Pane { rows: vec![row("b.txt", false, 5), row("Zeta", true, 0), row("A.txt", false, 9), row("alfa", true, 0)], sort: (0, true), ..Default::default() }
    }

    fn order(p: &Pane) -> Vec<&str> {
        p.rows.iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn sorting_keeps_folders_first_and_selection() {
        let mut p = pane();
        p.sort_rows();
        assert_eq!(order(&p), ["alfa", "Zeta", "A.txt", "b.txt"]);
        p.go(3, false);
        p.sort = (1, false);
        p.resort();
        assert_eq!(order(&p), ["Zeta", "alfa", "A.txt", "b.txt"]);
        assert_eq!(p.names(), ["b.txt"]);
        p.sort = (0, false);
        p.resort();
        assert_eq!(order(&p), ["Zeta", "alfa", "b.txt", "A.txt"]);
        assert_eq!((p.names(), p.cur), (vec!["b.txt".to_string()], 2));
    }

    /// Velocità con un server vero: OMNIX_SFTP_ARGS = argomenti di ssh.exe separati da "|",
    /// OMNIX_SFTP_FILE = file da caricare e riscaricare nella cartella iniziale.
    #[test]
    #[ignore]
    fn speed() {
        let args = std::env::var("OMNIX_SFTP_ARGS").unwrap();
        let file = PathBuf::from(std::env::var("OMNIX_SFTP_FILE").unwrap());
        let mut cmd = std::process::Command::new(crate::term::find_ssh());
        let (r, w) = fast_stdio(&mut cmd).unwrap();
        let mut ch = cmd.args(args.split('|')).spawn().unwrap();
        drop(cmd);
        let c = Client::start(Box::new(r), Box::new(w), Box::new(|| {})).unwrap();
        let home = c.realpath(".").unwrap();
        let size = std::fs::metadata(&file).unwrap().len() as f64 / 1e6;
        let p = Progress::default();
        let t = std::time::Instant::now();
        let plan = sftp::plan_upload(&c, &[file.clone()], &home, &p).unwrap();
        sftp::run(&c, plan, Policy::Overwrite, &p).unwrap();
        println!("upload {:.1} MB/s", size / t.elapsed().as_secs_f64());
        let dir = std::env::temp_dir().join(format!("omnix-speed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let t = std::time::Instant::now();
        let plan = sftp::plan_download(&c, &[sftp::join(&home, sftp::base_name(&file.file_name().unwrap().to_string_lossy()))], &dir, &p).unwrap();
        sftp::run(&c, plan, Policy::Overwrite, &p).unwrap();
        println!("download {:.1} MB/s", size / t.elapsed().as_secs_f64());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = ch.kill();
        let _ = ch.wait();
    }

    #[test]
    fn range_selection() {
        let mut p = pane();
        p.go(1, false);
        p.go(99, true);
        assert_eq!((p.cur, p.sel.len()), (3, 3));
        p.go(0, true);
        assert_eq!(p.sel, HashSet::from([0, 1]));
        let mut e = Pane::default();
        e.go(5, false);
        assert!(e.sel.is_empty());
    }

    #[test]
    fn local_folders() {
        assert!(list_local("").unwrap().1.iter().any(|r| r.name == "C:\\" && r.dir));
        assert_eq!(list_local("C:").unwrap().0, "C:\\");
        assert_eq!(list_local("C:/Windows").unwrap().0, "C:\\Windows");
        assert!(list_local("relativa").is_err());
        assert!(!date_text(1_700_000_000).is_empty());
    }
}
