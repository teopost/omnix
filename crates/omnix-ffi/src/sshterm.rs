//! Terminale SSH integrato (russh): per l'iPad, che non può avviare `ssh`. Sul Mac l'app usa
//! OpenSSH in un terminale; qui la stessa connessione (utente, chiave, password dal
//! Portachiavi, gateway, sessioni persistenti) in-process.
//!
//! - Gateway: ogni salto è una connessione SSH aperta dentro un canale direct-tcpip del
//!   precedente (come ProxyJump).
//! - Chiavi dell'host: `~/.ssh/known_hosts` (se c'è) e il file di Omnix `known_hosts` nella
//!   cartella locale; una chiave nuova o cambiata va confermata dall'utente.
//! - Chiavi private: quella della connessione (o del gateway), altrimenti quelle predefinite
//!   in `~/.ssh` e quelle importate nella cartella `ssh-keys` di Omnix.

use std::ffi::{c_char, c_void};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use omnix_core::store::Store;
use russh::client::{self, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::{PrivateKey, PrivateKeyWithHashAlg};
use russh::{ChannelMsg, Disconnect};
use serde::Deserialize;
use serde_json::json;
use omnix_core::{t, tf};
use tokio::sync::{mpsc, oneshot};

/// Callback: evento, byte (testo UTF-8 o dati del terminale), lunghezza.
pub type TermCallback = extern "C" fn(ctx: *mut c_void, event: i32, data: *const u8, len: usize);

pub const EV_CONNECTED: i32 = crate::remote::EV_CONNECTED;
pub const EV_CLOSED: i32 = crate::remote::EV_CLOSED;
/// Password della destinazione (o di un salto: testo JSON {hop, name}).
pub const EV_NEED_PASSWORD: i32 = crate::remote::EV_NEED_PASSWORD;
pub const EV_WRONG_PASSWORD: i32 = crate::remote::EV_WRONG_PASSWORD;
/// Manca il nome utente.
pub const EV_NEED_LOGIN: i32 = crate::remote::EV_NEED_LOGIN;
pub const EV_STATUS: i32 = crate::remote::EV_STATUS;
/// Chiave dell'host da confermare: JSON {host, fingerprint, type, changed}.
pub const EV_HOSTKEY: i32 = crate::remote::EV_CERT;
/// Dati del terminale.
pub const EV_DATA: i32 = 11;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct TermSpec {
    pub id: u64,
    pub user: Option<String>,
    pub password: Option<String>,
    pub save: bool,
    /// Password scritte per i salti: id del gateway → password.
    pub hop_passwords: std::collections::HashMap<String, String>,
    pub cols: u32,
    pub rows: u32,
    /// Numero della scheda (sessioni persistenti: omnix-<id>-<n>).
    pub tab: usize,
}

enum Cmd {
    Data(Vec<u8>),
    Resize(u32, u32),
}

struct Emitter {
    cb: TermCallback,
    ctx: usize,
    stop: std::sync::atomic::AtomicBool,
}

impl Emitter {
    fn emit(&self, ev: i32, data: &[u8]) {
        if !self.stop.load(std::sync::atomic::Ordering::SeqCst) {
            (self.cb)(self.ctx as *mut c_void, ev, data.as_ptr(), data.len());
        }
    }
    fn text(&self, ev: i32, s: &str) {
        self.emit(ev, s.as_bytes());
    }
}

pub struct Term {
    em: Arc<Emitter>,
    tx: mpsc::UnboundedSender<Cmd>,
    hostkey: Arc<Mutex<Option<oneshot::Sender<(bool, bool)>>>>,
}

// ------------------------------------------------------------------ chiavi dell'host

fn omnix_known_hosts() -> PathBuf {
    Store::local_dir().join("known_hosts")
}

struct Client {
    em: Arc<Emitter>,
    host: String,
    port: u16,
    answer: Arc<Mutex<Option<oneshot::Sender<(bool, bool)>>>>,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &russh::keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let russh::keys::PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            // Certificati dell'host: non gestiti, si chiede come per una chiave nuova.
            return Ok(self.ask(None, false).await_pair().await.0);
        };
        let mut changed = false;
        let user_kh = omnix_core::platform::home().join(".ssh").join("known_hosts");
        for path in [user_kh, omnix_known_hosts()] {
            if !path.exists() {
                continue;
            }
            match russh::keys::check_known_hosts_path(&self.host, self.port, key, &path) {
                Ok(true) => return Ok(true),
                Err(russh::keys::Error::KeyChanged { .. }) => changed = true,
                _ => {}
            }
        }
        let fp = key.fingerprint(russh::keys::HashAlg::Sha256).to_string();
        let q = json!({ "host": self.host, "port": self.port, "fingerprint": fp, "type": key.algorithm().as_str(), "changed": changed });
        let (ok, remember) = self.ask(Some(q.to_string()), changed).await_pair().await;
        if ok && remember {
            if changed {
                forget_host(&self.host, self.port);
            }
            let _ = russh::keys::known_hosts::learn_known_hosts_path(&self.host, self.port, key, omnix_known_hosts());
        }
        Ok(ok)
    }
}

/// Risposta alla domanda sulla chiave dell'host.
struct Pending(oneshot::Receiver<(bool, bool)>);

impl Pending {
    async fn await_pair(self) -> (bool, bool) {
        self.0.await.unwrap_or((false, false))
    }
}

impl Client {
    fn ask(&self, json: Option<String>, changed: bool) -> Pending {
        let (tx, rx) = oneshot::channel();
        *self.answer.lock().unwrap() = Some(tx);
        let q = json.unwrap_or_else(|| json!({ "host": self.host, "port": self.port, "fingerprint": "", "type": "certificate", "changed": changed }).to_string());
        self.em.text(EV_HOSTKEY, &q);
        Pending(rx)
    }
}

/// Toglie dal file di Omnix le righe di un host (prima di salvare la chiave nuova).
fn forget_host(host: &str, port: u16) {
    let p = omnix_known_hosts();
    let Ok(text) = std::fs::read_to_string(&p) else { return };
    let name = if port == 22 { host.to_string() } else { format!("[{host}]:{port}") };
    let kept: Vec<&str> = text.lines().filter(|l| l.split_whitespace().next().map(|h| !h.split(',').any(|x| x == name)).unwrap_or(true)).collect();
    let _ = std::fs::write(&p, kept.join("\n") + "\n");
}

// ------------------------------------------------------------------ chiavi private

/// "~/..." → percorso assoluto.
fn expand(p: &str) -> PathBuf {
    let p = p.trim();
    match p.strip_prefix("~/") {
        Some(rest) => omnix_core::platform::home().join(rest),
        None => PathBuf::from(p),
    }
}

/// Cartella delle chiavi importate nell'app (iPad: File › importa chiave).
pub fn keys_dir() -> PathBuf {
    Store::local_dir().join("ssh-keys")
}

/// Chiavi da provare: quella indicata, oppure le predefinite e quelle importate.
fn key_files(identity: &str) -> Vec<PathBuf> {
    if !identity.trim().is_empty() {
        let p = expand(identity);
        // Un nome semplice: si cerca anche tra le chiavi importate.
        if !p.exists() && !identity.contains('/') {
            return vec![keys_dir().join(identity.trim())];
        }
        return vec![p];
    }
    let ssh = omnix_core::platform::home().join(".ssh");
    let mut v: Vec<PathBuf> = ["id_ed25519", "id_ecdsa", "id_rsa"].iter().map(|n| ssh.join(n)).filter(|p| p.exists()).collect();
    if let Ok(rd) = std::fs::read_dir(keys_dir()) {
        let mut imported: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().map(|e| e != "pub").unwrap_or(true)).collect();
        imported.sort();
        v.extend(imported);
    }
    v
}

fn load_key(path: &PathBuf, passphrase: Option<&str>) -> Option<PrivateKey> {
    russh::keys::load_secret_key(path, None).ok().or_else(|| passphrase.and_then(|p| russh::keys::load_secret_key(path, Some(p)).ok()))
}

enum Auth {
    Ok,
    /// Nessun metodo ha funzionato; `tried_password` = la password c'era ed è stata rifiutata.
    Failed { tried_password: bool },
}

async fn authenticate<H: client::Handler>(s: &mut Handle<H>, user: &str, identity: &str, password: Option<&str>) -> Result<Auth, String> {
    let e = |e: russh::Error| e.to_string();
    for path in key_files(identity) {
        let Some(key) = load_key(&path, password) else { continue };
        let hash = s.best_supported_rsa_hash().await.map_err(e)?.flatten();
        if s.authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash)).await.map_err(e)?.success() {
            return Ok(Auth::Ok);
        }
    }
    let Some(pw) = password else { return Ok(Auth::Failed { tried_password: false }) };
    if s.authenticate_password(user, pw).await.map_err(e)?.success() {
        return Ok(Auth::Ok);
    }
    // Molti server (PAM) accettano la password solo come keyboard-interactive.
    let mut r = s.authenticate_keyboard_interactive_start(user, None).await.map_err(e)?;
    for _ in 0..4 {
        match r {
            KeyboardInteractiveAuthResponse::Success => return Ok(Auth::Ok),
            KeyboardInteractiveAuthResponse::Failure { .. } => break,
            KeyboardInteractiveAuthResponse::InfoRequest { ref prompts, .. } => {
                let answers = prompts.iter().map(|p| if p.echo { String::new() } else { pw.to_string() }).collect();
                r = s.authenticate_keyboard_interactive_respond(answers).await.map_err(e)?;
            }
        }
    }
    Ok(Auth::Failed { tried_password: true })
}

// ------------------------------------------------------------------ sessione

fn config() -> Arc<client::Config> {
    Arc::new(client::Config {
        keepalive_interval: Some(std::time::Duration::from_secs(30)),
        inactivity_timeout: None,
        ..Default::default()
    })
}

fn client(em: &Arc<Emitter>, answer: &Arc<Mutex<Option<oneshot::Sender<(bool, bool)>>>>, host: &str, port: u16) -> Client {
    Client { em: em.clone(), host: host.to_lowercase(), port, answer: answer.clone() }
}

async fn run(em: Arc<Emitter>, answer: Arc<Mutex<Option<oneshot::Sender<(bool, bool)>>>>, spec: TermSpec, mut rx: mpsc::UnboundedReceiver<Cmd>) -> Result<(), String> {
    let rspec = crate::remote::OpenSpec { id: spec.id, user: spec.user.clone(), password: spec.password.clone(), save: spec.save, ..Default::default() };
    let target = crate::remote_target(&rspec)?;
    let c = target.conn.clone();
    let host = c.host.trim().to_string();
    let port = c.effective_port();
    let user = c.username.trim().to_string();
    if user.is_empty() {
        em.text(EV_NEED_LOGIN, "");
        return Ok(());
    }
    let hops = {
        let store = crate::load()?;
        omnix_core::gateway::chain_creds(&store, c.ssh_gateway)?
    };

    // Salti: ciascuno dentro il precedente.
    let mut prev: Option<Handle<Client>> = None;
    let mut keep: Vec<Handle<Client>> = Vec::new();
    for h in &hops {
        em.text(EV_STATUS, &tf!("Collegamento al gateway {}…", "Connecting to gateway {}…", h.name));
        let handler = client(&em, &answer, &h.host, h.port);
        let mut s = match prev.take() {
            None => client::connect(config(), (h.host.as_str(), h.port), handler).await.map_err(|e| format!("{}: {e}", h.name))?,
            Some(p) => {
                let ch = p.channel_open_direct_tcpip(h.host.clone(), h.port as u32, "127.0.0.1", 0).await.map_err(|e| format!("{}: {e}", h.name))?;
                keep.push(p);
                client::connect_stream(config(), ch.into_stream(), handler).await.map_err(|e| format!("{}: {e}", h.name))?
            }
        };
        let pw = spec.hop_passwords.get(&h.id.to_string()).cloned().or(h.password.clone());
        match authenticate(&mut s, &h.user, &h.identity_file, pw.as_deref()).await? {
            Auth::Ok => {}
            Auth::Failed { tried_password } => {
                let q = json!({ "hop": h.id.to_string(), "name": h.name, "user": h.user }).to_string();
                em.text(if tried_password { EV_WRONG_PASSWORD } else { EV_NEED_PASSWORD }, &q);
                return Ok(());
            }
        }
        prev = Some(s);
    }

    em.text(EV_STATUS, &tf!("Collegamento a {host}…", "Connecting to {host}…"));
    let handler = client(&em, &answer, &host, port);
    let mut s = match prev.take() {
        None => client::connect(config(), (host.as_str(), port), handler).await.map_err(|e| e.to_string())?,
        Some(p) => {
            let ch = p.channel_open_direct_tcpip(host.clone(), port as u32, "127.0.0.1", 0).await.map_err(|e| e.to_string())?;
            keep.push(p);
            client::connect_stream(config(), ch.into_stream(), handler).await.map_err(|e| e.to_string())?
        }
    };
    match authenticate(&mut s, &user, &c.identity_file, target.password.as_deref()).await? {
        Auth::Ok => {}
        Auth::Failed { tried_password } => {
            em.text(if tried_password { EV_WRONG_PASSWORD } else { EV_NEED_PASSWORD }, "");
            return Ok(());
        }
    }

    let mut ch = s.channel_open_session().await.map_err(|e| e.to_string())?;
    ch.request_pty(false, "xterm-256color", spec.cols.max(20), spec.rows.max(5), 0, 0, &[]).await.map_err(|e| e.to_string())?;
    if c.persist.is_none() {
        ch.request_shell(false).await.map_err(|e| e.to_string())?;
    } else {
        let name = omnix_core::ssh::persist_session_name(&c, spec.tab.max(1));
        let cmd = omnix_core::ssh::persist_remote_command(c.persist, &name, omnix_core::ssh::PersistCmd::Attach);
        ch.exec(false, cmd).await.map_err(|e| e.to_string())?;
    }
    em.text(EV_CONNECTED, "");

    // Comandi iniziali, come scritti a mano.
    for line in c.post_commands.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let _ = ch.data(format!("{line}\r").as_bytes()).await;
    }

    let mut exit: Option<u32> = None;
    loop {
        tokio::select! {
            msg = ch.wait() => match msg {
                Some(ChannelMsg::Data { data }) => em.emit(EV_DATA, &data),
                Some(ChannelMsg::ExtendedData { data, .. }) => em.emit(EV_DATA, &data),
                Some(ChannelMsg::ExitStatus { exit_status }) => exit = Some(exit_status),
                Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break,
                _ => {}
            },
            cmd = rx.recv() => match cmd {
                Some(Cmd::Data(d)) => { let _ = ch.data(&d[..]).await; }
                Some(Cmd::Resize(c, r)) => { let _ = ch.window_change(c, r, 0, 0).await; }
                None => {
                    let _ = s.disconnect(Disconnect::ByApplication, "", "en").await;
                    return Ok(());
                }
            },
        }
    }
    let _ = s.disconnect(Disconnect::ByApplication, "", "en").await;
    drop(keep);
    let msg = match exit {
        Some(0) | None => t!("Sessione terminata.", "Session ended.").to_string(),
        Some(n) => tf!("Sessione terminata (codice {n}).", "Session ended (exit code {n})."),
    };
    em.text(EV_CLOSED, &msg);
    Ok(())
}

// ------------------------------------------------------------------ C

/// Apre un terminale SSH. `spec`: JSON di [`TermSpec`]. Gli eventi arrivano su un altro thread.
#[no_mangle]
pub extern "C" fn omnix_term_open(spec: *const c_char, cb: TermCallback, ctx: *mut c_void) -> *mut Term {
    let spec: TermSpec = serde_json::from_str(&crate::arg(spec)).unwrap_or_default();
    let em = Arc::new(Emitter { cb, ctx: ctx as usize, stop: Default::default() });
    let (tx, rx) = mpsc::unbounded_channel();
    let answer = Arc::new(Mutex::new(None));
    let (em2, a2) = (em.clone(), answer.clone());
    std::thread::spawn(move || {
        let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt,
            Err(e) => return em2.text(EV_CLOSED, &e.to_string()),
        };
        if let Err(e) = rt.block_on(run(em2.clone(), a2, spec, rx)) {
            em2.text(EV_CLOSED, &crate::sshterm::friendly(&e));
        }
    });
    Box::into_raw(Box::new(Term { em, tx, hostkey: answer }))
}

/// Errori di rete più leggibili.
fn friendly(e: &str) -> String {
    let l = e.to_lowercase();
    if l.contains("connection refused") {
        t!("Connessione rifiutata: il server SSH non risponde su quella porta.", "Connection refused: the SSH server does not answer on that port.").into()
    } else if l.contains("unknownkey") || l.contains("unknown key") || l.contains("server key") {
        t!("Chiave del server non accettata.", "Server key not accepted.").into()
    } else {
        e.to_string()
    }
}

fn with_term<T>(h: *mut Term, f: impl FnOnce(&Term) -> T) -> Option<T> {
    if h.is_null() {
        None
    } else {
        Some(f(unsafe { &*h }))
    }
}

#[no_mangle]
pub extern "C" fn omnix_term_write(h: *mut Term, data: *const u8, len: usize) {
    if data.is_null() {
        return;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data, len) }.to_vec();
    with_term(h, |t| t.tx.send(Cmd::Data(bytes)));
}

#[no_mangle]
pub extern "C" fn omnix_term_resize(h: *mut Term, cols: u32, rows: u32) {
    with_term(h, |t| t.tx.send(Cmd::Resize(cols, rows)));
}

/// Risposta alla domanda sulla chiave dell'host (EV_HOSTKEY).
#[no_mangle]
pub extern "C" fn omnix_term_hostkey(h: *mut Term, accept: bool, remember: bool) {
    with_term(h, |t| {
        if let Some(tx) = t.hostkey.lock().unwrap().take() {
            let _ = tx.send((accept, remember));
        }
    });
}

/// Chiude la sessione: dopo questa chiamata non arrivano più eventi.
#[no_mangle]
pub extern "C" fn omnix_term_close(h: *mut Term) {
    if h.is_null() {
        return;
    }
    let t = unsafe { Box::from_raw(h) };
    t.em.stop.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Some(tx) = t.hostkey.lock().unwrap().take() {
        let _ = tx.send((false, false));
    }
    // Chiudendo il canale dei comandi il ciclo della sessione termina.
    drop(t);
}

// ------------------------------------------------------------------ chiavi importate (iPad)

/// "chiave" → "chiave.pub" (anche se il nome ha già un punto).
fn pub_of(p: &std::path::Path) -> PathBuf {
    PathBuf::from(format!("{}.pub", p.display()))
}

fn key_view(path: &std::path::Path) -> serde_json::Value {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let (kind, public, encrypted) = match russh::keys::decode_secret_key(&text, None) {
        Ok(k) => (k.algorithm().as_str().to_string(), k.public_key().to_openssh().unwrap_or_default(), false),
        Err(_) => {
            let pubf = pub_of(path);
            (String::new(), std::fs::read_to_string(pubf).unwrap_or_default().trim().to_string(), true)
        }
    };
    json!({ "name": name, "type": kind, "public": public, "encrypted": encrypted })
}

/// Operazioni sulle chiavi private dell'app (cartella `ssh-keys`): None se `op` non è di qui.
pub(crate) fn key_action(op: &str, v: &serde_json::Value) -> Option<Result<serde_json::Value, String>> {
    let s = |k: &str| v.get(k).and_then(serde_json::Value::as_str).unwrap_or("").trim().to_string();
    let dir = keys_dir();
    let safe = |n: &str| -> Result<String, String> {
        let n = n.trim();
        if n.is_empty() || n.contains('/') || n.starts_with('.') {
            return Err(t!("Nome della chiave non valido.", "Invalid key name.").into());
        }
        Ok(n.to_string())
    };
    let write_private = |path: &std::path::Path, text: &str| -> Result<(), String> {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(path, text).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    };
    Some((|| match op {
        "ssh.keys" => {
            let mut keys: Vec<_> = std::fs::read_dir(&dir)
                .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().map(|e| e != "pub").unwrap_or(true)).collect())
                .unwrap_or_default();
            keys.sort();
            Ok(json!({ "dir": dir.display().to_string(), "keys": keys.iter().map(|p| key_view(p)).collect::<Vec<_>>() }))
        }
        // Copia una chiave privata (file scelto dall'utente) tra quelle dell'app.
        "ssh.key.import" => {
            let src = std::path::PathBuf::from(s("path"));
            let text = std::fs::read_to_string(&src).map_err(|e| e.to_string())?;
            if !text.contains("PRIVATE KEY") {
                return Err(t!("Il file non è una chiave privata SSH (OpenSSH o PEM).", "The file is not an SSH private key (OpenSSH or PEM).").into());
            }
            let name = safe(&if s("name").is_empty() { src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() } else { s("name") })?;
            let dest = dir.join(&name);
            write_private(&dest, &text)?;
            // Chiave pubblica accanto, se c'è (serve a mostrarla per le chiavi cifrate).
            let pubsrc = pub_of(&src);
            if let Ok(p) = std::fs::read_to_string(&pubsrc) {
                let _ = std::fs::write(pub_of(&dest), p);
            }
            Ok(key_view(&dest))
        }
        // Nuova chiave ed25519; la pubblica va copiata in authorized_keys sul server.
        "ssh.key.generate" => {
            let name = safe(&if s("name").is_empty() { "id_ed25519".to_string() } else { s("name") })?;
            let dest = dir.join(&name);
            if dest.exists() {
                return Err(tf!("Esiste già una chiave «{name}».", "A key \"{name}\" already exists."));
            }
            let mut seed = [0u8; 32];
            std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom").map_err(|e| e.to_string())?, &mut seed).map_err(|e| e.to_string())?;
            let kp = russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&seed);
            let mut key = PrivateKey::from(kp);
            key.set_comment(if s("comment").is_empty() { "omnix" } else { v["comment"].as_str().unwrap_or("omnix") });
            let text = key.to_openssh(russh::keys::ssh_key::LineEnding::LF).map_err(|e| e.to_string())?;
            write_private(&dest, &text)?;
            let public = key.public_key().to_openssh().map_err(|e| e.to_string())?;
            let _ = std::fs::write(pub_of(&dest), format!("{public}\n"));
            Ok(key_view(&dest))
        }
        "ssh.key.delete" => {
            let name = safe(&s("name"))?;
            let p = dir.join(&name);
            let _ = std::fs::remove_file(pub_of(&p));
            std::fs::remove_file(&p).map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true }))
        }
        _ => Err(String::new()),
    })())
    .filter(|r| !matches!(r, Err(e) if e.is_empty()))
}
