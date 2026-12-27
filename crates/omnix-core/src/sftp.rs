//! Client SFTP (versione 3, quella di OpenSSH) sui flussi di un processo `ssh -s host sftp`.
//!
//! L'autenticazione è tutta di ssh: password salvate, 1Password, chiavi e gateway funzionano come
//! nelle sessioni. Qui ci sono il protocollo ([`Client`]) e la copia di file e cartelle
//! ([`plan_upload`], [`plan_download`], [`run`]). Le richieste hanno un numero e un thread smista
//! le risposte: più thread usano insieme lo stesso collegamento (si sfoglia mentre si copia).

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::store::Connection;

const INIT: u8 = 1;
const VERSION: u8 = 2;
const OPEN: u8 = 3;
const CLOSE: u8 = 4;
const READ: u8 = 5;
const WRITE: u8 = 6;
const LSTAT: u8 = 7;
const SETSTAT: u8 = 9;
const FSETSTAT: u8 = 10;
const OPENDIR: u8 = 11;
const READDIR: u8 = 12;
const REMOVE: u8 = 13;
const MKDIR: u8 = 14;
const RMDIR: u8 = 15;
const REALPATH: u8 = 16;
const STAT: u8 = 17;
const RENAME: u8 = 18;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const NAME: u8 = 104;
const ATTRS: u8 = 105;

const FX_EOF: u32 = 1;
const FX_NO_FILE: u32 = 2;
const FX_DENIED: u32 = 3;

const F_READ: u32 = 1;
const F_WRITE: u32 = 2;
const F_CREAT: u32 = 8;
const F_TRUNC: u32 = 16;

const A_SIZE: u32 = 1;
const A_UIDGID: u32 = 2;
const A_PERM: u32 = 4;
const A_TIME: u32 = 8;
const A_EXT: u32 = 0x8000_0000;

/// Dati per richiesta (il massimo garantito dal protocollo) e richieste in volo per file.
const CHUNK: usize = 32 * 1024;
const WINDOW: usize = 64;
/// Risposta più lunga accettata: oltre, dall'altra parte non c'è un server SFTP.
const MAX_PACKET: usize = 1 << 20;

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// Risposta di errore del server (codice, messaggio).
    Status(u32, String),
    /// Collegamento chiuso.
    Lost,
    Cancelled,
    /// Errore su un file di questo PC, o altro problema già descritto.
    Local(String),
    Protocol(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let s = match self {
            Error::Status(FX_NO_FILE, _) => t!("il file o la cartella non esiste", "the file or folder does not exist").to_string(),
            Error::Status(FX_DENIED, _) => t!("permesso negato", "permission denied").to_string(),
            Error::Status(_, m) if m.is_empty() || m == "Failure" => t!("operazione rifiutata dal server", "operation refused by the server").to_string(),
            Error::Status(_, m) | Error::Local(m) | Error::Protocol(m) => m.clone(),
            Error::Lost => t!("collegamento chiuso", "connection closed").to_string(),
            Error::Cancelled => t!("annullato", "cancelled").to_string(),
        };
        f.write_str(&s)
    }
}

fn local_err(p: &Path, e: std::io::Error) -> Error {
    Error::Local(format!("{}: {e}", p.display()))
}

type Res<T> = Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileKind {
    Dir,
    #[default]
    File,
    Link,
    /// Dispositivi, socket, pipe: non si copiano.
    Other,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Attrs {
    pub size: u64,
    /// Bit di st_mode, tipo compreso (None = il server non li manda).
    pub mode: Option<u32>,
    pub mtime: Option<u32>,
    pub uid: Option<u32>,
}

impl Attrs {
    pub fn kind(&self) -> FileKind {
        match self.mode.map(|m| m & 0o170000) {
            Some(0o040000) => FileKind::Dir,
            Some(0o120000) => FileKind::Link,
            Some(0o100000) | Some(0) | None => FileKind::File,
            Some(_) => FileKind::Other,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    pub name: String,
    pub attrs: Attrs,
    /// Tipo della voce così com'è (un collegamento resta `Link`).
    pub kind: FileKind,
    /// Per un collegamento: porta a una cartella.
    pub to_dir: bool,
    pub owner: String,
}

impl Entry {
    /// Si apre come cartella (anche tramite collegamento).
    pub fn is_dir(&self) -> bool {
        self.kind == FileKind::Dir || self.to_dir
    }
}

/// "rwxr-xr-x".
pub fn mode_text(mode: u32) -> String {
    let mut s: Vec<char> = (0..9).map(|i| if mode & (0o400 >> i) != 0 { ['r', 'w', 'x'][i % 3] } else { '-' }).collect();
    for (bit, pos, on, off) in [(0o4000, 2, 's', 'S'), (0o2000, 5, 's', 'S'), (0o1000, 8, 't', 'T')] {
        if mode & bit != 0 {
            s[pos] = if s[pos] == 'x' { on } else { off };
        }
    }
    s.into_iter().collect()
}

// ------------------------------------------------------------------ percorsi remoti

pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

/// Cartella superiore (None per "/").
pub fn parent(path: &str) -> Option<String> {
    let p = path.trim_end_matches('/');
    let i = p.rfind('/')?;
    Some(if i == 0 { "/".into() } else { p[..i].to_string() })
}

pub fn base_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

/// Nome accettabile come singolo componente: un server non deve poter far uscire dalla cartella.
fn plain_name(n: &str) -> bool {
    !n.is_empty() && n != "." && n != ".." && !n.contains(['/', '\0'])
}

/// Nome valido su questo PC: oltre ai caratteri vietati, i nomi riservati di Windows (CON, NUL…)
/// e i punti o spazi finali.
pub fn safe_local_name(remote: &str) -> String {
    let n = crate::transfer::local_name(remote);
    if !cfg!(windows) {
        return n;
    }
    let mut n = match n.trim_end_matches(['.', ' ']) {
        t if t.len() < n.len() => format!("{t}_"),
        _ => n,
    };
    let stem = n.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let numbered = (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.ends_with(|c: char| c.is_ascii_digit());
    if numbered || ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) {
        n.insert(0, '_');
    }
    n
}

/// Argomenti di ssh per aprire il sottosistema SFTP della connessione.
pub fn ssh_args(conn: &Connection) -> Vec<String> {
    let mut a = vec!["-s".to_string()];
    a.extend(crate::transfer::ssh_exec_args(conn, "sftp"));
    a
}

// ------------------------------------------------------------------ pacchetti

fn put_str(b: &mut Vec<u8>, s: &[u8]) {
    b.extend((s.len() as u32).to_be_bytes());
    b.extend(s);
}

struct Rd<'a>(&'a [u8]);

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        if self.0.len() < n {
            return Err(Error::Protocol(t!("risposta SFTP non valida", "invalid SFTP reply").into()));
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u32(&mut self) -> Res<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Res<u64> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn bytes(&mut self) -> Res<&'a [u8]> {
        let n = self.u32()? as usize;
        self.take(n)
    }
    fn string(&mut self) -> Res<String> {
        Ok(String::from_utf8_lossy(self.bytes()?).into_owned())
    }
    fn attrs(&mut self) -> Res<Attrs> {
        let f = self.u32()?;
        let mut a = Attrs::default();
        if f & A_SIZE != 0 {
            a.size = self.u64()?;
        }
        if f & A_UIDGID != 0 {
            a.uid = Some(self.u32()?);
            self.u32()?;
        }
        if f & A_PERM != 0 {
            a.mode = Some(self.u32()?);
        }
        if f & A_TIME != 0 {
            self.u32()?;
            a.mtime = Some(self.u32()?);
        }
        if f & A_EXT != 0 {
            for _ in 0..self.u32()? {
                self.bytes()?;
                self.bytes()?;
            }
        }
        Ok(a)
    }
}

fn read_packet(r: &mut dyn Read) -> Res<Vec<u8>> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).map_err(|_| Error::Lost)?;
    let n = u32::from_be_bytes(len) as usize;
    if n == 0 || n > MAX_PACKET {
        return Err(Error::Protocol(
            t!(
                "il server non parla SFTP: forse uno script di accesso (.bashrc) scrive del testo a ogni collegamento",
                "the server is not speaking SFTP: a login script (.bashrc) may be printing text on every connection"
            )
            .into(),
        ));
    }
    let mut b = vec![0u8; n];
    r.read_exact(&mut b).map_err(|_| Error::Lost)?;
    Ok(b)
}

// ------------------------------------------------------------------ client

/// Risposte attese per numero di richiesta; None = collegamento chiuso.
type Pending = Arc<Mutex<Option<HashMap<u32, Sender<Vec<u8>>>>>>;

pub struct Client {
    w: Mutex<Box<dyn Write + Send>>,
    pending: Pending,
    next: AtomicU32,
}

/// Risposta in arrivo.
struct Reply(Receiver<Vec<u8>>);

impl Reply {
    fn wait(self) -> Res<(u8, Vec<u8>)> {
        let b = self.0.recv().map_err(|_| Error::Lost)?;
        // Tipo, numero della richiesta (già usato per lo smistamento), contenuto.
        Ok((b[0], b[5..].to_vec()))
    }

    fn expect(self, kind: u8) -> Res<Vec<u8>> {
        let (k, b) = self.wait()?;
        if k == kind {
            return Ok(b);
        }
        if k == STATUS {
            let mut r = Rd(&b);
            let code = r.u32()?;
            return Err(Error::Status(code, r.string().unwrap_or_default()));
        }
        Err(Error::Protocol(t!("risposta SFTP inattesa", "unexpected SFTP reply").into()))
    }

    fn ok(self) -> Res<()> {
        let b = self.expect(STATUS)?;
        let mut r = Rd(&b);
        match r.u32()? {
            0 => Ok(()),
            c => Err(Error::Status(c, r.string().unwrap_or_default())),
        }
    }
}

impl Client {
    /// Scambio iniziale (bloccante: finché ssh non è autenticato non arriva nulla) e avvio del
    /// thread che legge le risposte. `on_close` è chiamata quando il collegamento finisce.
    pub fn start(mut r: Box<dyn Read + Send>, mut w: Box<dyn Write + Send>, on_close: Box<dyn FnOnce() + Send>) -> Res<Arc<Client>> {
        let mut p = 5u32.to_be_bytes().to_vec();
        p.push(INIT);
        p.extend(3u32.to_be_bytes());
        w.write_all(&p).and_then(|_| w.flush()).map_err(|_| Error::Lost)?;
        let v = read_packet(&mut *r)?;
        if v[0] != VERSION || Rd(&v[1..]).u32()? < 3 {
            return Err(Error::Protocol(t!("versione di SFTP non supportata dal server", "SFTP version not supported by the server").into()));
        }
        let pending: Pending = Arc::new(Mutex::new(Some(HashMap::new())));
        let p2 = pending.clone();
        std::thread::spawn(move || {
            while let Ok(b) = read_packet(&mut *r) {
                if b.len() < 5 {
                    break;
                }
                let id = u32::from_be_bytes(b[1..5].try_into().unwrap());
                let tx = p2.lock().unwrap().as_mut().and_then(|m| m.remove(&id));
                if let Some(tx) = tx {
                    let _ = tx.send(b);
                }
            }
            // Chi aspetta una risposta si sblocca con `Lost`.
            *p2.lock().unwrap() = None;
            on_close();
        });
        Ok(Arc::new(Client { w: Mutex::new(w), pending, next: AtomicU32::new(1) }))
    }

    fn send(&self, kind: u8, body: &[u8]) -> Res<Reply> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = channel();
        self.pending.lock().unwrap().as_mut().ok_or(Error::Lost)?.insert(id, tx);
        let mut p = Vec::with_capacity(body.len() + 9);
        p.extend((body.len() as u32 + 5).to_be_bytes());
        p.push(kind);
        p.extend(id.to_be_bytes());
        p.extend(body);
        let mut w = self.w.lock().unwrap();
        w.write_all(&p).and_then(|_| w.flush()).map_err(|_| Error::Lost)?;
        Ok(Reply(rx))
    }

    fn send_path(&self, kind: u8, path: &str) -> Res<Reply> {
        let mut b = Vec::new();
        put_str(&mut b, path.as_bytes());
        self.send(kind, &b)
    }

    /// Percorso assoluto ("." = cartella iniziale dell'utente).
    pub fn realpath(&self, path: &str) -> Res<String> {
        let b = self.send_path(REALPATH, path)?.expect(NAME)?;
        let mut r = Rd(&b);
        r.u32()?;
        r.string()
    }

    /// Attributi, seguendo i collegamenti.
    pub fn stat(&self, path: &str) -> Res<Attrs> {
        Rd(&self.send_path(STAT, path)?.expect(ATTRS)?).attrs()
    }

    /// Attributi della voce stessa, collegamento compreso.
    pub fn lstat(&self, path: &str) -> Res<Attrs> {
        Rd(&self.send_path(LSTAT, path)?.expect(ATTRS)?).attrs()
    }

    /// Contenuto di una cartella, senza "." e "..".
    pub fn list(&self, dir: &str) -> Res<Vec<Entry>> {
        let h = self.handle(self.send_path(OPENDIR, dir)?)?;
        let r = self.list_handle(&h);
        let _ = self.close(&h);
        let mut out = r?;
        // Dove portano i collegamenti: tutte le richieste insieme, poi le risposte.
        let links: Vec<(usize, Reply)> = out
            .iter()
            .enumerate()
            .filter(|(_, e)| e.kind == FileKind::Link)
            .map(|(i, e)| Ok((i, self.send_path(STAT, &join(dir, &e.name))?)))
            .collect::<Res<_>>()?;
        for (i, rep) in links {
            match rep.expect(ATTRS) {
                Ok(b) => {
                    let a = Rd(&b).attrs()?;
                    out[i].to_dir = a.kind() == FileKind::Dir;
                    out[i].attrs.size = a.size;
                }
                Err(Error::Lost) => return Err(Error::Lost),
                Err(_) => {}
            }
        }
        Ok(out)
    }

    fn list_handle(&self, h: &[u8]) -> Res<Vec<Entry>> {
        let mut out = Vec::new();
        let mut body = Vec::new();
        put_str(&mut body, h);
        loop {
            let b = match self.send(READDIR, &body)?.expect(NAME) {
                Ok(b) => b,
                Err(Error::Status(FX_EOF, _)) => return Ok(out),
                Err(e) => return Err(e),
            };
            let mut r = Rd(&b);
            for _ in 0..r.u32()? {
                let name = r.string()?;
                let long = r.string()?;
                let attrs = r.attrs()?;
                if !plain_name(&name) {
                    continue;
                }
                // Riga come quella di `ls -l`: permessi, collegamenti, proprietario…
                let owner = long.split_whitespace().nth(2).map(|s| s.to_string()).or(attrs.uid.map(|u| u.to_string())).unwrap_or_default();
                out.push(Entry { name, kind: attrs.kind(), to_dir: false, attrs, owner });
            }
        }
    }

    fn handle(&self, r: Reply) -> Res<Vec<u8>> {
        let b = r.expect(HANDLE)?;
        Ok(Rd(&b).bytes()?.to_vec())
    }

    fn open(&self, path: &str, flags: u32) -> Res<Vec<u8>> {
        let mut b = Vec::new();
        put_str(&mut b, path.as_bytes());
        b.extend(flags.to_be_bytes());
        b.extend(0u32.to_be_bytes());
        self.handle(self.send(OPEN, &b)?)
    }

    fn close(&self, h: &[u8]) -> Res<()> {
        let mut b = Vec::new();
        put_str(&mut b, h);
        self.send(CLOSE, &b)?.ok()
    }

    pub fn mkdir(&self, path: &str) -> Res<()> {
        let mut b = Vec::new();
        put_str(&mut b, path.as_bytes());
        b.extend(0u32.to_be_bytes());
        self.send(MKDIR, &b)?.ok()
    }

    /// Rinomina; se la destinazione esiste già il server rifiuta.
    pub fn rename(&self, from: &str, to: &str) -> Res<()> {
        let mut b = Vec::new();
        put_str(&mut b, from.as_bytes());
        put_str(&mut b, to.as_bytes());
        self.send(RENAME, &b)?.ok()
    }

    pub fn chmod(&self, path: &str, mode: u32) -> Res<()> {
        let mut b = Vec::new();
        put_str(&mut b, path.as_bytes());
        b.extend(A_PERM.to_be_bytes());
        b.extend((mode & 0o7777).to_be_bytes());
        self.send(SETSTAT, &b)?.ok()
    }

    /// Elimina un file o una cartella con tutto il contenuto. Di un collegamento si elimina solo
    /// il collegamento, mai ciò a cui porta.
    pub fn remove(&self, path: &str, cancel: &AtomicBool) -> Res<()> {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        if self.lstat(path)?.kind() != FileKind::Dir {
            return self.send_path(REMOVE, path)?.ok();
        }
        for e in self.list(path)? {
            self.remove(&join(path, &e.name), cancel)?;
        }
        self.send_path(RMDIR, path)?.ok()
    }

    fn read_req(&self, h: &[u8], off: u64, len: usize) -> Res<Reply> {
        let mut b = Vec::with_capacity(h.len() + 16);
        put_str(&mut b, h);
        b.extend(off.to_be_bytes());
        b.extend((len as u32).to_be_bytes());
        self.send(READ, &b)
    }

    /// Scarica `src` in `out`. `size` = dimensione nota (0 = si legge fino alla fine, es. /proc).
    fn read_file(&self, src: &str, size: u64, out: &mut dyn Write, name: &Path, prog: &Progress) -> Res<()> {
        let h = self.open(src, F_READ)?;
        let r = self.read_handle(&h, size, out, name, prog);
        let _ = self.close(&h);
        r
    }

    fn read_handle(&self, h: &[u8], size: u64, out: &mut dyn Write, name: &Path, prog: &Progress) -> Res<()> {
        let data = |r: Reply| -> Res<Option<Vec<u8>>> {
            match r.expect(DATA) {
                Ok(b) => Ok(Some(Rd(&b).bytes()?.to_vec()).filter(|d| !d.is_empty())),
                Err(Error::Status(FX_EOF, _)) => Ok(None),
                Err(e) => Err(e),
            }
        };
        let mut next = 0u64;
        let mut q: VecDeque<(u64, usize, Reply)> = VecDeque::new();
        loop {
            prog.check()?;
            while q.len() < WINDOW && (next < size || (size == 0 && q.is_empty())) {
                let n = if size == 0 { CHUNK } else { CHUNK.min((size - next) as usize) };
                q.push_back((next, n, self.read_req(h, next, n)?));
                next += n as u64;
            }
            let Some((off, want, rep)) = q.pop_front() else { return Ok(()) };
            // Fine del file prima del previsto (accorciato intanto): va bene così.
            let Some(mut d) = data(rep)? else { return Ok(()) };
            let mut got = d.len();
            out.write_all(&d).map_err(|e| local_err(name, e))?;
            prog.add(d.len() as u64);
            // Il server può mandare meno di quanto chiesto: si chiede il resto.
            while got < want {
                prog.check()?;
                match data(self.read_req(h, off + got as u64, want - got)?)? {
                    Some(m) => d = m,
                    None => return Ok(()),
                }
                got += d.len();
                out.write_all(&d).map_err(|e| local_err(name, e))?;
                prog.add(d.len() as u64);
            }
        }
    }

    fn write_file(&self, src: &mut dyn Read, name: &Path, dst: &str, mtime: Option<u32>, prog: &Progress) -> Res<()> {
        let h = self.open(dst, F_WRITE | F_CREAT | F_TRUNC)?;
        let r = self.write_handle(&h, src, name, prog);
        if let (Ok(()), Some(t)) = (&r, mtime) {
            // Data del file originale; se il server non lo permette pazienza.
            let mut b = Vec::new();
            put_str(&mut b, &h);
            b.extend(A_TIME.to_be_bytes());
            b.extend(t.to_be_bytes());
            b.extend(t.to_be_bytes());
            let _ = self.send(FSETSTAT, &b)?.ok();
        }
        // Errori alla chiusura (es. disco pieno su NFS) contano.
        let c = self.close(&h);
        r.and(c)
    }

    fn write_handle(&self, h: &[u8], src: &mut dyn Read, name: &Path, prog: &Progress) -> Res<()> {
        let mut off = 0u64;
        let mut q: VecDeque<(usize, Reply)> = VecDeque::new();
        let mut buf = vec![0u8; CHUNK];
        let mut end = false;
        loop {
            prog.check()?;
            while !end && q.len() < WINDOW {
                let n = src.read(&mut buf).map_err(|e| local_err(name, e))?;
                if n == 0 {
                    end = true;
                    break;
                }
                let mut b = Vec::with_capacity(h.len() + n + 16);
                put_str(&mut b, h);
                b.extend(off.to_be_bytes());
                put_str(&mut b, &buf[..n]);
                q.push_back((n, self.send(WRITE, &b)?));
                off += n as u64;
            }
            let Some((n, rep)) = q.pop_front() else { return Ok(()) };
            rep.ok()?;
            prog.add(n as u64);
        }
    }
}

// ------------------------------------------------------------------ copia

/// Avanzamento di una copia, letto dall'interfaccia mentre un altro thread lavora.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub files_done: AtomicU64,
    pub files_total: AtomicU64,
    pub cancel: AtomicBool,
    pub current: Mutex<String>,
}

impl Progress {
    fn check(&self) -> Res<()> {
        if self.cancel.load(Ordering::Relaxed) { Err(Error::Cancelled) } else { Ok(()) }
    }
    fn add(&self, n: u64) {
        self.done.fetch_add(n, Ordering::Relaxed);
    }
}

/// Cosa fare dei file che a destinazione ci sono già.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    Overwrite,
    /// Solo quelli più recenti a origine.
    Newer,
    Skip,
}

#[derive(Debug, Clone)]
pub struct FileOp {
    pub local: PathBuf,
    pub remote: String,
    pub size: u64,
    pub mtime: Option<u32>,
    /// Il file c'è già a destinazione, con questa data (0 = sconosciuta).
    pub exists: Option<u32>,
}

/// Tutto ciò che una copia farà, calcolato prima di toccare qualcosa.
#[derive(Debug, Default)]
pub struct Plan {
    pub upload: bool,
    pub local_dirs: Vec<PathBuf>,
    pub remote_dirs: Vec<String>,
    pub files: Vec<FileOp>,
    /// Collegamenti a cartelle, collegamenti interrotti, dispositivi: non copiati.
    pub skipped: Vec<String>,
}

impl Plan {
    pub fn conflicts(&self) -> usize {
        self.files.iter().filter(|f| f.exists.is_some()).count()
    }
}

#[derive(Debug, Default)]
pub struct Summary {
    pub copied: usize,
    pub bytes: u64,
    /// File lasciati com'erano per la scelta sui già presenti.
    pub kept: usize,
    pub skipped: Vec<String>,
    pub errors: Vec<String>,
}

fn unix(t: std::io::Result<SystemTime>) -> Option<u32> {
    t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).and_then(|d| u32::try_from(d.as_secs()).ok())
}

fn clash(name: &str) -> Error {
    Error::Local(tf!("«{name}»: a destinazione c'è una cartella con il nome di un file, o viceversa", "\"{name}\": the destination has a folder with the name of a file, or vice versa"))
}

pub fn plan_upload(c: &Client, items: &[PathBuf], dir: &str, prog: &Progress) -> Res<Plan> {
    let mut plan = Plan { upload: true, ..Default::default() };
    let there: HashMap<String, Entry> = c.list(dir)?.into_iter().map(|e| (e.name.clone(), e)).collect();
    for p in items {
        up(c, p, dir, &there, true, &mut plan, prog)?;
    }
    Ok(plan)
}

fn up(c: &Client, p: &Path, dir: &str, there: &HashMap<String, Entry>, top: bool, plan: &mut Plan, prog: &Progress) -> Res<()> {
    prog.check()?;
    let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return Err(Error::Local(tf!("{}: un disco intero non si può copiare", "{}: a whole drive cannot be copied", p.display())));
    };
    // I collegamenti a cartelle si seguono solo se scelti a mano: dentro una cartella possono
    // portare fuori, o in tondo.
    let link = std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
    let m = match std::fs::metadata(p) {
        Ok(m) if !(link && m.is_dir() && !top) => m,
        Err(e) if !link => return Err(local_err(p, e)),
        _ => {
            plan.skipped.push(p.display().to_string());
            return Ok(());
        }
    };
    let dest = join(dir, &name);
    let old = there.get(&name);
    if old.is_some_and(|o| o.is_dir() != m.is_dir()) {
        return Err(clash(&name));
    }
    if m.is_dir() {
        let inner = if old.is_some() {
            c.list(&dest)?.into_iter().map(|e| (e.name.clone(), e)).collect()
        } else {
            plan.remote_dirs.push(dest.clone());
            HashMap::new()
        };
        for e in std::fs::read_dir(p).map_err(|e| local_err(p, e))? {
            up(c, &e.map_err(|e| local_err(p, e))?.path(), &dest, &inner, false, plan, prog)?;
        }
    } else {
        plan.files.push(FileOp { local: p.to_path_buf(), remote: dest, size: m.len(), mtime: unix(m.modified()), exists: old.map(|o| o.attrs.mtime.unwrap_or(0)) });
    }
    Ok(())
}

/// `items`: percorsi remoti completi.
pub fn plan_download(c: &Client, items: &[String], dir: &Path, prog: &Progress) -> Res<Plan> {
    let mut plan = Plan::default();
    let mut used = HashSet::new();
    for r in items {
        // La voce scelta a mano si segue anche se è un collegamento.
        let a = c.stat(r)?;
        down(c, r, a, dir, &mut used, &mut plan, prog)?;
    }
    Ok(plan)
}

fn down(c: &Client, remote: &str, a: Attrs, dir: &Path, used: &mut HashSet<String>, plan: &mut Plan, prog: &Progress) -> Res<()> {
    prog.check()?;
    // Nomi diversi sul server possono coincidere su Windows ("Makefile" e "makefile").
    let name = safe_local_name(remote);
    let mut local = name.clone();
    let mut n = 2;
    while !used.insert(local.to_lowercase()) {
        local = match name.rfind('.').filter(|&i| i > 0) {
            Some(i) => format!("{} ({n}){}", &name[..i], &name[i..]),
            None => format!("{name} ({n})"),
        };
        n += 1;
    }
    let dest = dir.join(&local);
    let old = std::fs::metadata(&dest).ok();
    let is_dir = a.kind() == FileKind::Dir;
    if a.kind() == FileKind::Other {
        plan.skipped.push(remote.to_string());
        return Ok(());
    }
    if old.as_ref().is_some_and(|o| o.is_dir() != is_dir) {
        return Err(clash(&local));
    }
    if !is_dir {
        plan.files.push(FileOp { local: dest, remote: remote.to_string(), size: a.size, mtime: a.mtime, exists: old.map(|o| unix(o.modified()).unwrap_or(0)) });
        return Ok(());
    }
    if old.is_none() {
        plan.local_dirs.push(dest.clone());
    }
    let mut inner = HashSet::new();
    for e in c.list(remote)? {
        let path = join(remote, &e.name);
        let a = match e.kind {
            FileKind::Link if e.to_dir => None,
            FileKind::Link => c.stat(&path).ok(),
            _ => Some(e.attrs),
        };
        match a {
            Some(a) => down(c, &path, a, &dest, &mut inner, plan, prog)?,
            None => plan.skipped.push(path),
        }
    }
    Ok(())
}

/// Esegue la copia. Un file che non riesce finisce in `errors` e si passa al successivo; si ferma
/// solo se annullata o se cade il collegamento.
pub fn run(c: &Client, plan: Plan, policy: Policy, prog: &Progress) -> Res<Summary> {
    let mut sum = Summary { skipped: plan.skipped, ..Default::default() };
    let all = plan.files.len();
    let files: Vec<FileOp> = plan
        .files
        .into_iter()
        .filter(|f| match (f.exists, policy) {
            (None, _) | (_, Policy::Overwrite) => true,
            (_, Policy::Skip) => false,
            // Due secondi di tolleranza: la precisione di FAT.
            (Some(old), Policy::Newer) => f.mtime.unwrap_or(0) > old.saturating_add(2),
        })
        .collect();
    sum.kept = all - files.len();
    prog.files_total.store(files.len() as u64, Ordering::Relaxed);
    prog.total.store(files.iter().map(|f| f.size).sum(), Ordering::Relaxed);
    for d in &plan.local_dirs {
        std::fs::create_dir_all(d).map_err(|e| local_err(d, e))?;
    }
    for d in &plan.remote_dirs {
        prog.check()?;
        c.mkdir(d).map_err(|e| match e {
            Error::Lost => e,
            e => Error::Local(format!("{d}: {e}")),
        })?;
    }
    let mut expected = 0;
    for f in files {
        prog.check()?;
        *prog.current.lock().unwrap() = base_name(&f.remote).to_string();
        let r = if plan.upload { upload_one(c, &f, prog) } else { download_one(c, &f, prog) };
        match r {
            Ok(()) => {
                sum.copied += 1;
                sum.bytes += f.size;
            }
            Err(e @ (Error::Lost | Error::Cancelled)) => return Err(e),
            Err(Error::Local(m)) => sum.errors.push(m),
            Err(e) => sum.errors.push(format!("{}: {e}", f.remote)),
        }
        // I totali restano giusti anche se un file è fallito o ha cambiato dimensione.
        expected += f.size;
        prog.done.store(expected, Ordering::Relaxed);
        prog.files_done.fetch_add(1, Ordering::Relaxed);
    }
    Ok(sum)
}

fn upload_one(c: &Client, f: &FileOp, prog: &Progress) -> Res<()> {
    let mut src = std::fs::File::open(&f.local).map_err(|e| local_err(&f.local, e))?;
    // Si scrive direttamente sul file: se c'era già restano proprietario e permessi.
    let r = c.write_file(&mut src, &f.local, &f.remote, f.mtime, prog);
    if r.is_err() && f.exists.is_none() {
        // Un file nuovo rimasto a metà non serve a nessuno.
        if let Ok(rep) = c.send_path(REMOVE, &f.remote) {
            let _ = rep.ok();
        }
    }
    r
}

fn download_one(c: &Client, f: &FileOp, prog: &Progress) -> Res<()> {
    // Su un file provvisorio: quello già presente si sostituisce solo a copia riuscita.
    let dir = f.local.parent().unwrap_or(Path::new("."));
    let name = f.local.file_name().unwrap_or_default().to_string_lossy();
    let part = crate::transfer::free_path(dir, &format!("{name}.omnix-part"));
    let r = (|| {
        let file = std::fs::File::create(&part).map_err(|e| local_err(&part, e))?;
        let mut out = std::io::BufWriter::with_capacity(1 << 18, file);
        c.read_file(&f.remote, f.size, &mut out, &part, prog)?;
        let file = out.into_inner().map_err(|e| local_err(&part, e.into_error()))?;
        if let Some(t) = f.mtime {
            let _ = file.set_modified(UNIX_EPOCH + Duration::from_secs(t as u64));
        }
        drop(file);
        std::fs::rename(&part, &f.local).map_err(|e| local_err(&f.local, e))
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};

    #[test]
    fn paths_and_names() {
        assert_eq!(join("/", "a"), "/a");
        assert_eq!(join("/var", "a"), "/var/a");
        assert_eq!(parent("/var/log/"), Some("/var".into()));
        assert_eq!(parent("/var"), Some("/".into()));
        assert_eq!(parent("/"), None);
        assert!(!plain_name("..") && !plain_name("a/b") && plain_name("..a"));
        assert_eq!(mode_text(0o100644), "rw-r--r--");
        assert_eq!(mode_text(0o104755), "rwsr-xr-x");
        assert_eq!(mode_text(0o041777), "rwxrwxrwt");
        if cfg!(windows) {
            assert_eq!(safe_local_name("/x/nul.txt"), "_nul.txt");
            assert_eq!(safe_local_name("COM1"), "_COM1");
            assert_eq!(safe_local_name("command"), "command");
            assert_eq!(safe_local_name("fine."), "fine_");
            assert_eq!(safe_local_name("..\\..\\evil"), ".._.._evil");
        }
    }

    #[test]
    fn subsystem_args() {
        let mut c = Connection::new(crate::store::Protocol::Ssh);
        c.host = "srv".into();
        c.username = "root".into();
        let a = ssh_args(&c);
        assert_eq!(a[0], "-s");
        assert_eq!(a[a.len() - 2..], ["root@srv".to_string(), "sftp".to_string()]);
    }

    #[test]
    fn not_a_server() {
        // Testo di benvenuto al posto del protocollo.
        let r = Client::start(Box::new(&b"Welcome to srv01\n"[..]), Box::new(std::io::sink()), Box::new(|| {}));
        assert!(matches!(r, Err(Error::Protocol(_))));
        let r = Client::start(Box::new(&b""[..]), Box::new(std::io::sink()), Box::new(|| {}));
        assert!(matches!(r, Err(Error::Lost)));
    }

    struct Server(Child, PathBuf);

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }

    /// Un vero sftp-server (quello di Git per Windows, o di sistema) sui pipe, senza ssh.
    /// None = non c'è su questo computer.
    fn server(tag: &str) -> Option<(Arc<Client>, String, Server)> {
        let exe = ["C:\\Program Files\\Git\\usr\\lib\\ssh\\sftp-server.exe", "/usr/lib/openssh/sftp-server", "/usr/libexec/openssh/sftp-server", "/usr/libexec/sftp-server"]
            .into_iter()
            .find(|p| Path::new(p).exists());
        let Some(exe) = exe else {
            eprintln!("sftp-server non trovato: test saltato");
            return None;
        };
        let dir = std::env::temp_dir().join(format!("omnix-sftp-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("remote")).unwrap();
        std::fs::create_dir_all(dir.join("local")).unwrap();
        let mut ch = Command::new(exe).current_dir(dir.join("remote")).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let (r, w) = (ch.stdout.take().unwrap(), ch.stdin.take().unwrap());
        let c = Client::start(Box::new(r), Box::new(w), Box::new(|| {})).unwrap();
        let home = c.realpath(".").unwrap();
        Some((c, home, Server(ch, dir)))
    }

    #[test]
    fn round_trip() {
        let Some((c, home, s)) = server("rt") else { return };
        let (local, p) = (s.1.join("local"), Progress::default());
        let big: Vec<u8> = (0..5_000_003u32).map(|i| (i * 7 + i / 251) as u8).collect();
        std::fs::create_dir_all(local.join("dir/sub dir")).unwrap();
        std::fs::write(local.join("dir/big.bin"), &big).unwrap();
        std::fs::write(local.join("dir/sub dir/perché.txt"), "ciao").unwrap();
        std::fs::write(local.join("dir/empty"), "").unwrap();

        let plan = plan_upload(&c, &[local.join("dir")], &home, &p).unwrap();
        assert_eq!((plan.files.len(), plan.remote_dirs.len(), plan.conflicts()), (3, 2, 0));
        let sum = run(&c, plan, Policy::Overwrite, &p).unwrap();
        assert_eq!((sum.copied, sum.errors.len()), (3, 0), "{:?}", sum.errors);
        assert_eq!(p.done.load(Ordering::Relaxed), p.total.load(Ordering::Relaxed));
        assert_eq!(std::fs::read(s.1.join("remote/dir/big.bin")).unwrap(), big);

        let l = c.list(&home).unwrap();
        assert_eq!(l.len(), 1);
        assert!(l[0].is_dir() && l[0].name == "dir");

        // Di nuovo: tutti già presenti; "salta" e "più recenti" non copiano nulla.
        for pol in [Policy::Skip, Policy::Newer] {
            let plan = plan_upload(&c, &[local.join("dir")], &home, &p).unwrap();
            assert_eq!(plan.conflicts(), 3);
            let sum = run(&c, plan, pol, &p).unwrap();
            assert_eq!((sum.copied, sum.kept), (0, 3), "{pol:?}");
        }

        let back = s.1.join("back");
        std::fs::create_dir_all(&back).unwrap();
        let plan = plan_download(&c, &[join(&home, "dir")], &back, &p).unwrap();
        let sum = run(&c, plan, Policy::Overwrite, &p).unwrap();
        assert_eq!((sum.copied, sum.errors.len()), (3, 0), "{:?}", sum.errors);
        assert_eq!(std::fs::read(back.join("dir/big.bin")).unwrap(), big);
        assert_eq!(std::fs::read_to_string(back.join("dir/sub dir/perché.txt")).unwrap(), "ciao");
        assert_eq!(std::fs::metadata(back.join("dir/empty")).unwrap().len(), 0);
        let m = |p: PathBuf| unix(std::fs::metadata(p).unwrap().modified()).unwrap();
        assert_eq!(m(back.join("dir/big.bin")), m(local.join("dir/big.bin")), "la data si conserva");
        assert!(!std::fs::read_dir(back.join("dir")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains("omnix-part")));

        // Un file al posto di una cartella: non si parte nemmeno.
        std::fs::write(local.join("x"), "").unwrap();
        c.mkdir(&join(&home, "x")).unwrap();
        assert!(matches!(plan_upload(&c, &[local.join("x")], &home, &p), Err(Error::Local(_))));

        c.rename(&join(&home, "x"), &join(&home, "y")).unwrap();
        assert!(c.rename(&join(&home, "y"), &join(&home, "dir")).is_err());
        assert!(matches!(c.stat(&join(&home, "x")), Err(Error::Status(FX_NO_FILE, _))));
        c.remove(&join(&home, "dir"), &AtomicBool::new(false)).unwrap();
        assert_eq!(c.list(&home).unwrap().len(), 1);
    }

    #[test]
    fn cancel_and_lost() {
        let Some((c, home, mut s)) = server("cl") else { return };
        std::fs::write(s.1.join("local/a"), vec![1u8; 100_000]).unwrap();
        let p = Progress::default();
        let plan = plan_upload(&c, &[s.1.join("local/a")], &home, &p).unwrap();
        p.cancel.store(true, Ordering::Relaxed);
        assert_eq!(run(&c, plan, Policy::Overwrite, &p).unwrap_err(), Error::Cancelled);
        assert!(c.list(&home).unwrap().is_empty());
        s.0.kill().unwrap();
        s.0.wait().unwrap();
        assert_eq!(c.list(&home).unwrap_err(), Error::Lost);
    }

    /// Eliminare una cartella non tocca ciò a cui portano i collegamenti che contiene.
    #[test]
    #[cfg(windows)]
    fn remove_keeps_link_targets() {
        let Some((c, home, s)) = server("ln") else { return };
        let r = s.1.join("remote");
        std::fs::create_dir_all(r.join("keep")).unwrap();
        std::fs::write(r.join("keep/data"), "x").unwrap();
        std::fs::create_dir_all(r.join("del")).unwrap();
        // Una giunzione non richiede privilegi; il server la presenta come collegamento.
        let ok = Command::new("cmd").args(["/c", "mklink", "/J"]).arg(r.join("del\\link")).arg(r.join("keep")).output().unwrap().status.success();
        assert!(ok);
        let l = c.list(&join(&home, "del")).unwrap();
        assert_eq!((l[0].kind, l[0].is_dir()), (FileKind::Link, true));
        let plan = plan_download(&c, &[join(&home, "del")], &s.1.join("local"), &Progress::default()).unwrap();
        assert_eq!((plan.files.len(), plan.skipped.len()), (0, 1));
        c.remove(&join(&home, "del"), &AtomicBool::new(false)).unwrap();
        assert!(!r.join("del").exists());
        assert_eq!(std::fs::read_to_string(r.join("keep/data")).unwrap(), "x");
    }
}
