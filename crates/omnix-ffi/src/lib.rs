//! Interfaccia C di `omnix-core` per l'app Swift (macOS, in futuro iPadOS).
//!
//! Scelta voluta: poche funzioni che scambiano JSON. Il modello resta tutto in Rust (lo stesso
//! dell'app Windows, stesso `connections.json`); Swift decodifica solo ciò che mostra.
//!
//! Ogni chiamata rilegge il file dati: è la fonte di verità, e così le modifiche arrivate da un
//! altro computer (cartella sincronizzata) si vedono subito. Se il file non si legge non si
//! salva nulla, per non sovrascriverlo con dati vuoti.

use std::ffi::{c_char, CStr, CString};

use serde::Serialize;
use serde_json::{json, Value};

use omnix_core::creds::{CredSource, Credential};
use omnix_core::look;
use omnix_core::store::{Connection, Protocol, Store};
use omnix_core::{i18n, onepass, rules, ssh, t, tf};

mod actions;
pub use actions::omnix_action;
mod keys;
mod remote;
#[cfg(not(windows))]
pub mod sshterm;
pub use remote::*;
mod vnc;
#[cfg(not(windows))]
mod rdp;

// ------------------------------------------------------------------ stringhe C

pub(crate) fn out(v: Value) -> *mut c_char {
    CString::new(v.to_string()).map(CString::into_raw).unwrap_or(std::ptr::null_mut())
}

pub(crate) fn arg(s: *const c_char) -> String {
    if s.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
}

#[no_mangle]
pub extern "C" fn omnix_free(s: *mut c_char) {
    if !s.is_null() {
        drop(unsafe { CString::from_raw(s) });
    }
}

// ------------------------------------------------------------------ lingua e dati

/// Lingua scelta dall'app (quella del sistema). Vince l'impostazione salvata, se c'è.
static SYSTEM_LANG: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub(crate) fn apply_language(store: &Store) {
    let saved = store.ui.lang.trim();
    let lang = if saved.is_empty() { SYSTEM_LANG.lock().unwrap().clone() } else { saved.to_string() };
    i18n::apply(&lang);
}

pub(crate) fn load() -> Result<Store, String> {
    let s = Store::load_checked()?;
    apply_language(&s);
    onepass::configure(&s.onepassword);
    Ok(s)
}

#[no_mangle]
pub extern "C" fn omnix_set_language(lang: *const c_char) {
    *SYSTEM_LANG.lock().unwrap() = arg(lang);
    let s = Store::load();
    apply_language(&s);
}

#[derive(Serialize)]
struct ConnView {
    id: u64,
    name: String,
    group: String,
    protocol: Protocol,
    host: String,
    port: u16,
    address: String,
    username: String,
    description: String,
    notes: String,
    favorite: bool,
    synced: bool,
    /// Colore effettivo "#RRGGBB" (connessione, regole, cartella), se c'è.
    color: Option<String>,
    /// Icona effettiva (chiave di look::ICONS), se c'è.
    icon: Option<String>,
    /// Da dove arriva la credenziale (vuoto = utente e password della connessione).
    credential: String,
    has_password: bool,
    last_used: u64,
    // Campi modificabili dall'editor.
    domain: String,
    identity_file: String,
    extra_args: String,
    persist: omnix_core::store::Persist,
    start_dir: String,
    /// VM spenta da nascondere nel pannello (impostazione della sorgente vCenter) e anche
    /// nella ricerca.
    hidden: bool,
    hidden_search: bool,
    /// Dati della VM se arriva da vCenter.
    vm: Option<Value>,
    mac: String,
    ssh_gateway: u64,
}

fn hex(rgb: u32) -> String {
    format!("#{rgb:06X}")
}

/// Colore della cartella o della più vicina sopra di lei che ne ha uno.
fn folder_color(store: &Store, group: &str) -> Option<String> {
    let mut g = group.trim_matches('/').to_string();
    while !g.is_empty() {
        if let Some(c) = store.folders.get(&g).and_then(|f| look::color(&f.color)) {
            return Some(hex(c));
        }
        g = g.rsplit_once('/').map(|(a, _)| a.to_string()).unwrap_or_default();
    }
    None
}

fn view(store: &Store, c: &Connection) -> ConnView {
    let color = look::color(&c.color)
        .map(hex)
        .or_else(|| rules::color(&store.rules, c).and_then(look::color).map(hex))
        .or_else(|| folder_color(store, &c.group));
    let icon = Some(c.icon.clone()).filter(|i| !i.is_empty()).or_else(|| rules::icon(&store.rules, c).map(str::to_string));
    let (cred, why) = store.credential_for(c);
    let credential = match cred {
        Some(cr) if why.is_empty() => cr.name,
        Some(cr) => format!("{} ({why})", cr.name),
        None => String::new(),
    };
    ConnView {
        id: c.id,
        name: c.display_name(),
        group: c.group.clone(),
        protocol: c.protocol,
        host: c.host.clone(),
        port: c.port,
        // Il terminale locale su macOS è la shell dell'utente (non PowerShell/cmd/WSL).
        address: if c.protocol == Protocol::Local && !cfg!(windows) { t!("Terminale locale", "Local terminal").to_string() } else { c.address() },
        username: c.username.clone(),
        description: c.description.clone(),
        notes: c.notes.clone(),
        favorite: c.favorite,
        synced: c.is_synced(),
        color,
        icon,
        credential,
        has_password: c.protocol.is_remote() && c.has_password(),
        last_used: c.last_used,
        domain: c.domain.clone(),
        identity_file: c.identity_file.clone(),
        extra_args: c.extra_args.clone(),
        persist: c.persist,
        start_dir: c.start_dir.clone(),
        hidden: omnix_core::vcenter::VmInfo::hidden_off(c, &store.vcenters, false),
        hidden_search: omnix_core::vcenter::VmInfo::hidden_off(c, &store.vcenters, true),
        vm: c.vm.as_ref().map(|v| json!({
            "vcenter": v.vcenter, "name": v.vm_name, "power": v.power_state, "on": v.powered_on(), "os": v.guest_os,
            "datacenter": v.datacenter, "folder": v.folder, "dns": v.dns_name,
        })),
        mac: c.mac.clone(),
        ssh_gateway: c.ssh_gateway,
    }
}

/// Tutte le cartelle: quelle create a mano e quelle che contengono connessioni, con i genitori.
fn folders(store: &Store) -> Vec<Value> {
    let mut all = std::collections::BTreeSet::new();
    for g in store.folder_list.iter().map(String::as_str).chain(store.connections.iter().map(|c| c.group.as_str())) {
        let g = g.trim_matches('/');
        let mut acc = String::new();
        for part in g.split('/').filter(|p| !p.is_empty()) {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(part);
            all.insert(acc.clone());
        }
    }
    all.into_iter()
        .map(|path| {
            let style = store.folders.get(&path);
            json!({
                "path": path,
                "color": style.and_then(|f| look::color(&f.color)).map(hex),
                "icon": style.map(|f| f.icon.clone()).filter(|i| !i.is_empty()),
            })
        })
        .collect()
}

#[no_mangle]
pub extern "C" fn omnix_load() -> *mut c_char {
    match load() {
        Ok(s) => out(json!({
            "data_path": Store::path().display().to_string(),
            "lang": if i18n::en() { "en" } else { "it" },
            "connections": s.connections.iter().map(|c| view(&s, c)).collect::<Vec<_>>(),
            "folders": folders(&s),
            "order": s.order,
            "collapsed": s.ui.collapsed,
        })),
        Err(e) => out(json!({ "error": e, "data_path": Store::path().display().to_string() })),
    }
}

// ------------------------------------------------------------------ sessioni

/// Come ssh trova la password salvata: valore di OMNIX_ASKPASS ("T\t<voce>" Portachiavi,
/// "O\t<riferimento>" 1Password), None = la chiede ssh nel terminale.
fn askpass_for(c: &Connection, cred: Option<&Credential>) -> Option<String> {
    match cred {
        Some(cr) if cr.is_ssh_key() => None,
        Some(cr) if cr.source == CredSource::OnePassword => Some(format!("O\t{}", cr.askpass_op_ref())),
        Some(cr) if cr.has_local_password() => Some(format!("T\t{}", cr.target())),
        Some(_) => None,
        None if c.id != 0 && c.has_password() => Some(format!("T\t{}", c.cred_target_name())),
        None => None,
    }
}

static NONCE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

// ------------------------------------------------------------------ connessioni al volo

/// Connessioni al volo (connessione rapida): non salvate, valide finché l'app è aperta. Hanno
/// id alti per non confondersi con quelle del file dati.
static ADHOC: std::sync::Mutex<Vec<Connection>> = std::sync::Mutex::new(Vec::new());
const ADHOC_BASE: u64 = 1 << 60;

pub(crate) fn add_adhoc(mut c: Connection) -> Connection {
    let mut l = ADHOC.lock().unwrap();
    c.id = ADHOC_BASE + l.len() as u64 + 1;
    l.push(c.clone());
    c
}

pub(crate) fn is_adhoc(id: u64) -> bool {
    id > ADHOC_BASE
}

/// Connessione del file dati o al volo.
pub(crate) fn find_conn(store: &Store, id: u64) -> Option<Connection> {
    if is_adhoc(id) {
        return ADHOC.lock().unwrap().iter().find(|c| c.id == id).cloned();
    }
    store.get(id).cloned()
}

/// Vista di una connessione al volo per l'app (come quelle dell'elenco).
pub(crate) fn adhoc_view(store: &Store, c: &Connection) -> Value {
    serde_json::to_value(view(store, c)).unwrap_or(Value::Null)
}

// ------------------------------------------------------------------ gateway SSH

/// ssh di sistema (l'app non ha il PATH della shell).
#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn ssh_path() -> &'static str {
    if std::path::Path::new("/usr/bin/ssh").exists() { "/usr/bin/ssh" } else { "ssh" }
}

/// Gateway SSH della connessione (None se è diretta).
pub(crate) fn gateway_for(store: &Store, c: &Connection) -> Result<Option<omnix_core::gateway::Spec>, String> {
    omnix_core::gateway::spec_for(store, if c.protocol.is_remote() { c.ssh_gateway } else { 0 })
}

/// Variabili per l'askpass dei salti (il percorso dell'askpass lo mette Swift: SSH_ASKPASS).
fn hops_env(env: &mut serde_json::Map<String, Value>, spec: &omnix_core::gateway::Spec) {
    let exe = std::env::current_exe().unwrap_or_default();
    for (k, v) in omnix_core::gateway::askpass_env(spec, &exe) {
        if k != "SSH_ASKPASS" && !(k == "OMNIX_ASKPASS_NONCE" && env.contains_key(k)) {
            env.insert(k.into(), v.into());
        }
    }
}

pub(crate) fn hops_env_pub(env: &mut serde_json::Map<String, Value>, spec: &omnix_core::gateway::Spec) {
    hops_env(env, spec)
}

pub(crate) fn askpass_for_pub(c: &Connection, cred: Option<&Credential>) -> Option<String> {
    askpass_for(c, cred)
}

/// Tunnel per RDP e VNC attraverso il gateway (bloccante: da un thread).
#[cfg(not(windows))]
pub(crate) fn open_tunnel(spec: &omnix_core::gateway::Spec, host: &str, port: u16) -> Result<omnix_core::gateway::Tunnel, String> {
    let mut cmd = std::process::Command::new(ssh_path());
    if let Ok(exe) = std::env::current_exe() {
        for (k, v) in omnix_core::gateway::askpass_env(spec, &exe) {
            cmd.env(k, v);
        }
    }
    omnix_core::gateway::open_tunnel_with(spec, host, port, cmd, |_| {})
}

#[cfg(windows)]
pub(crate) fn open_tunnel(_: &omnix_core::gateway::Spec, _: &str, _: u16) -> Result<omnix_core::gateway::Tunnel, String> {
    Err("solo macOS".into())
}

/// Contenuto di un file .rdp: base della configurazione del client integrato (IronRDP) e file
/// da aprire con l'app Windows App di Microsoft (lì la password la chiede l'app).
pub(crate) fn rdp_file(c: &Connection) -> String {
    let mut lines = vec![format!("full address:s:{}:{}", c.host.trim(), c.effective_port())];
    if !c.username.trim().is_empty() {
        let user = if c.domain.trim().is_empty() { c.username.trim().to_string() } else { format!("{}\\{}", c.domain.trim(), c.username.trim()) };
        lines.push(format!("username:s:{user}"));
    }
    if !c.gateway.trim().is_empty() {
        lines.push(format!("gatewayhostname:s:{}", c.gateway.trim()));
        lines.push("gatewayusagemethod:i:1".into());
        lines.push("gatewaycredentialssource:i:0".into());
        lines.push("promptcredentialonce:i:1".into());
    }
    lines.push(format!("administrative session:i:{}", c.admin as u8));
    lines.push(format!("redirectclipboard:i:{}", c.redirect_clipboard as u8));
    if c.redirect_drives {
        lines.push("drivestoredirect:s:*".into());
    }
    if !c.start_program.trim().is_empty() {
        lines.push(format!("alternate shell:s:{}", c.start_program.trim()));
        lines.push(format!("shell working directory:s:{}", c.start_dir.trim()));
    }
    if c.rdp_view.fixed().is_none() {
        lines.push("screen mode id:i:1".into());
        lines.push("dynamic resolution:i:1".into());
    }
    lines.extend(c.rdp_view.rdp_file_lines());
    lines.join("\r\n") + "\r\n"
}

/// Connessione e password per una sessione grafica (VNC, RDP), con utente e dominio della
/// credenziale effettiva. Può leggere 1Password: fuori dal thread principale.
pub(crate) struct Target {
    pub conn: Connection,
    pub password: Option<String>,
    /// Gateway SSH da cui passare (tunnel), se c'è.
    pub gateway: Option<omnix_core::gateway::Spec>,
}

pub(crate) fn remote_protocol(id: u64) -> Option<Protocol> {
    find_conn(&Store::load_checked().ok()?, id).map(|c| c.protocol)
}

pub(crate) fn remote_target(spec: &remote::OpenSpec) -> Result<Target, String> {
    let store = load()?;
    let mut c = find_conn(&store, spec.id).ok_or_else(|| tf!("Connessione {} non trovata.", "Connection {} not found.", spec.id))?;
    let gateway = gateway_for(&store, &c)?;
    let (cred, _) = store.credential_for(&c);
    let mut password = match &cred {
        Some(cr) => {
            let r = cr.resolve(true)?;
            if !r.username.is_empty() {
                c.username = r.username;
            }
            if !r.domain.is_empty() {
                c.domain = r.domain;
            }
            r.password.filter(|p| !p.is_empty())
        }
        None => c.password().filter(|p| !p.is_empty()),
    };
    if let Some(u) = spec.user.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
        // "DOMINIO\utente" scritto dall'utente.
        match u.split_once('\\') {
            Some((d, n)) => {
                c.domain = d.to_string();
                c.username = n.to_string();
            }
            None => c.username = u.to_string(),
        }
    }
    if let Some(p) = spec.password.as_ref() {
        password = Some(p.clone());
        if spec.save && cred.is_none() && !is_adhoc(c.id) {
            c.set_password(Some(p));
        }
    }
    Ok(Target { conn: c, password, gateway })
}

fn session(id: u64, tab: u32) -> Result<Value, String> {
    let mut store = load()?;
    let mut c = find_conn(&store, id).ok_or_else(|| tf!("Connessione {} non trovata.", "Connection {} not found.", id))?;
    let title = c.display_name();
    let gateway = gateway_for(&store, &c)?;

    // Credenziale effettiva (scelta a mano, 1Password collegato, regole, propria).
    let mut cred = None;
    if c.protocol.is_remote() {
        let (cr, _) = store.credential_for(&c);
        if let Some(cr) = &cr {
            let user = match cr.quick_username() {
                Some(u) if !u.is_empty() => Some(u),
                _ => cr.resolve(false).map(|r| Some(r.username).filter(|u| !u.is_empty()))?,
            };
            if let Some(u) = user {
                c.username = u;
            }
            if !cr.domain.trim().is_empty() {
                c.domain = cr.domain.clone();
            }
            cr.prepare_ssh(&mut c)?;
        }
        cred = cr;
    }

    // Ultimo utilizzo, per i "recenti".
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Some(sc) = store.connections.iter_mut().find(|x| x.id == id) {
        sc.last_used = now;
        let _ = store.save();
    }

    Ok(match c.protocol {
        Protocol::Ssh | Protocol::Local => {
            let mut env = serde_json::Map::new();
            let mut via = None;
            if c.protocol == Protocol::Ssh {
                if let Some(g) = &gateway {
                    via = Some((g.write_conf()?, g.alias.clone()));
                    hops_env(&mut env, g);
                }
                if let Some(a) = askpass_for(&c, cred.as_ref()) {
                    env.insert("OMNIX_ASKPASS".into(), a.into());
                    env.insert("OMNIX_ASKPASS_NONCE".into(), format!("{}-{}", std::process::id(), NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)).into());
                    // SSH_ASKPASS (il percorso dell'app) lo aggiunge Swift.
                    env.insert("SSH_ASKPASS_REQUIRE".into(), "force".into());
                }
            }
            // Sessione persistente sul server (tmux, screen, herdr): nome e righe che Omnix
            // riconosce nell'output (nuova, ripresa, programma assente).
            let persist = (c.protocol == Protocol::Ssh && !c.persist.is_none() && c.launcher == omnix_core::store::Launcher::Ssh).then(|| {
                let name = ssh::persist_session_name(&c, tab.max(1) as usize);
                json!({ "tool": c.persist.tool(), "name": name, "markers": ssh::persist_markers(c.persist, &name) })
            });
            json!({
                "kind": "terminal",
                "persist": persist,
                "title": title,
                "command": ssh::unix_command_line_via(&c, tab.max(1) as usize, via.as_ref().map(|(f, a)| (f.as_str(), a.as_str()))),
                "via": gateway.as_ref().map(|g| g.label.clone()),
                "cwd": if c.protocol == Protocol::Local { ssh::unix_start_dir(&c) } else { omnix_core::platform::home().display().to_string() },
                "env": env,
                "post_commands": c.post_commands,
                "style": term_style(&store, &c),
            })
        }
        Protocol::Rdp => json!({ "kind": "rdp", "title": title, "rdp_file": rdp_file(&c), "via": gateway.as_ref().map(|g| g.label.clone()) }),
        Protocol::Vnc => {
            let user = if c.username.trim().is_empty() { String::new() } else { format!("{}@", c.username.trim()) };
            json!({ "kind": "vnc", "title": title, "url": format!("vnc://{user}{}:{}", c.host.trim(), c.effective_port()), "via": gateway.as_ref().map(|g| g.label.clone()) })
        }
    })
}

/// Comando per trasferire file su una connessione SSH (scp per l'upload, ssh per il download)
/// con le stesse credenziali e lo stesso gateway della sessione. `program` + `args` + `env`
/// (SSH_ASKPASS, il percorso dell'app, lo aggiunge Swift). Per il download senza cartella
/// nota (né percorso assoluto né titolo "utente@host: /cartella") restituisce `need_dir`.
pub(crate) fn transfer(v: &Value) -> Result<Value, String> {
    use omnix_core::transfer::*;
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let store = load()?;
    let id = v.get("id").and_then(Value::as_u64).unwrap_or(0);
    let mut c = find_conn(&store, id).ok_or_else(|| tf!("Connessione {} non trovata.", "Connection {} not found.", id))?;
    if c.protocol != Protocol::Ssh || c.host.trim().is_empty() {
        return Err(t!("Il trasferimento di file funziona solo con le connessioni SSH.", "File transfer only works with SSH connections.").into());
    }
    let gateway = gateway_for(&store, &c)?;
    let (cred, _) = store.credential_for(&c);
    if let Some(cr) = &cred {
        let user = match cr.quick_username() {
            Some(u) if !u.is_empty() => Some(u),
            _ => cr.resolve(false).map(|r| Some(r.username).filter(|u| !u.is_empty()))?,
        };
        if let Some(u) = user {
            c.username = u;
        }
        cr.prepare_ssh(&mut c)?;
    }
    let mut env = serde_json::Map::new();
    let mut args: Vec<String> = Vec::new();
    if let Some(a) = askpass_for(&c, cred.as_ref()) {
        env.insert("OMNIX_ASKPASS".into(), a.into());
        env.insert("OMNIX_ASKPASS_NONCE".into(), format!("xfer-{}-{}", std::process::id(), NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)).into());
        env.insert("SSH_ASKPASS_REQUIRE".into(), "force".into());
    }
    if let Some(g) = &gateway {
        args.extend(["-F".to_string(), g.write_conf()?, "-J".to_string(), g.alias.clone()]);
        hops_env(&mut env, g);
    }
    let host = c.host.trim().to_string();
    match s("op").as_str() {
        "ssh.upload" => {
            let files: Vec<std::path::PathBuf> = v.get("files").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(std::path::PathBuf::from).collect()).unwrap_or_default();
            if files.is_empty() {
                return Err("nessun file".into());
            }
            let size: u64 = files.iter().map(|f| total_size(f)).sum();
            args.extend(scp_args(&c, &files, &s("dir")));
            Ok(json!({ "program": "/usr/bin/scp", "args": args, "env": env, "host": host, "size": size, "size_label": human_size(size) }))
        }
        "ssh.persist.kill" => {
            let tab = v.get("tab").and_then(Value::as_u64).unwrap_or(1).max(1) as usize;
            let name = ssh::persist_session_name(&c, tab);
            let cmd = ssh::persist_remote_command(c.persist, &name, ssh::PersistCmd::Kill);
            args.extend(ssh_exec_args(&c, &cmd));
            Ok(json!({ "program": "/usr/bin/ssh", "args": args, "env": env, "host": host, "name": name, "tool": c.persist.tool() }))
        }
        _ => {
            let name = s("name");
            let dir = if name.starts_with('/') || name.starts_with("~/") {
                RemoteDir::None
            } else if !s("dir").trim().is_empty() {
                RemoteDir::Dir(s("dir").trim().to_string())
            } else if let Some(d) = title_dir(&s("title")) {
                RemoteDir::Dir(d)
            } else {
                return Ok(json!({ "need_dir": true, "host": host }));
            };
            let tried = match &dir {
                RemoteDir::Dir(d) => d.clone(),
                _ => String::new(),
            };
            args.extend(ssh_exec_args(&c, &download_script(&name, &dir)));
            Ok(json!({ "program": "/usr/bin/ssh", "args": args, "env": env, "host": host, "local_name": local_name(&name), "dir": tried }))
        }
    }
}

/// Aspetto effettivo del terminale (impostazioni globali + quelle della connessione), con i
/// colori dello schema.
fn term_style(store: &Store, c: &Connection) -> Value {
    let st = store.terminal.with(&c.term);
    let sc = st.scheme();
    json!({
        "font": if st.font.is_empty() { omnix_core::termstyle::default_font() } else { st.font.clone() },
        "size": st.size,
        "cursor": st.cursor,
        "bold_bright": st.bold_bright,
        "scrollback": st.scrollback,
        "fg": sc.fg, "bg": sc.bg, "cursor_color": sc.cursor, "ansi": sc.ansi,
    })
}

#[no_mangle]
pub extern "C" fn omnix_session(id: u64, tab: u32) -> *mut c_char {
    out(session(id, tab).unwrap_or_else(|e| json!({ "error": e })))
}

// ------------------------------------------------------------------ askpass

/// Risposta a una richiesta di ssh (rilanciato da ssh come SSH_ASKPASS). La prima richiesta
/// di password riceve quella salvata; se ssh la richiede vuol dire che è stata rifiutata, e
/// allora la chiede l'app (answer assente).
fn askpass(prompt: &str) -> Value {
    let lower = prompt.to_lowercase();
    if lower.contains("yes/no") || lower.contains("fingerprint") {
        return json!({ "kind": "confirm" });
    }
    let store = Store::load();
    apply_language(&store);
    onepass::configure(&store.onepassword);
    // Password di un gateway SSH (salto della catena).
    if let Some(saved) = omnix_core::gateway::hop_password(prompt) {
        return json!({ "kind": "password", "answer": saved });
    }
    let spec = std::env::var("OMNIX_ASKPASS").unwrap_or_default();
    let nonce = std::env::var("OMNIX_ASKPASS_NONCE").unwrap_or_default();
    let marker = std::env::temp_dir().join(format!("omnix-askpass-{nonce}"));
    if !lower.contains("password") || spec.is_empty() || marker.exists() {
        let _ = std::fs::remove_file(&marker);
        return json!({ "kind": "password" });
    }
    let _ = std::fs::write(&marker, b"");
    let answer = match spec.split_once('\t') {
        Some(("T", target)) => omnix_core::store::cred_read(target),
        Some(("O", reference)) => {
            let (mode, r) = onepass::untag_ref(reference);
            onepass::with_access(mode, || omnix_core::creds::op_read(r).ok())
        }
        _ => None,
    };
    json!({ "kind": "password", "answer": answer })
}

#[no_mangle]
pub extern "C" fn omnix_askpass(prompt: *const c_char) -> *mut c_char {
    out(askpass(&arg(prompt)))
}

// ------------------------------------------------------------------ modifiche

/// Unisce i campi JSON ricevuti a quelli della connessione (gli altri restano com'erano: anche
/// quelli che l'app Mac non conosce).
fn merge(c: &Connection, patch: &Value) -> Result<Connection, String> {
    let mut v = serde_json::to_value(c).map_err(|e| e.to_string())?;
    if let (Some(dst), Some(src)) = (v.as_object_mut(), patch.as_object()) {
        for (k, val) in src {
            if k != "id" {
                dst.insert(k.clone(), val.clone());
            }
        }
    }
    serde_json::from_value(v).map_err(|e| e.to_string())
}

fn save_connection(json: &str) -> Result<u64, String> {
    let patch: Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let mut store = load()?;
    let id = patch.get("id").and_then(Value::as_u64).unwrap_or(0);
    let mut c = if id == 0 {
        let proto: Protocol = patch.get("protocol").cloned().map(serde_json::from_value).transpose().map_err(|e| e.to_string())?.unwrap_or(Protocol::Ssh);
        let mut c = Connection::new(proto);
        c.id = store.alloc_id();
        c
    } else {
        store.get(id).cloned().ok_or_else(|| tf!("Connessione {} non trovata.", "Connection {} not found.", id))?
    };
    let old_link = c.op_link.clone();
    c = merge(&c, &patch)?;
    // L'editor non conosce la chiave pubblica: se l'elemento è lo stesso, resta quella di prima.
    if let (Some(new), Some(old)) = (&mut c.op_link, &old_link) {
        if new.public_key.is_empty() && new.vault == old.vault && new.item == old.item {
            new.public_key = old.public_key.clone();
        }
    }
    let id = c.id;
    store.upsert(c);
    store.save().map_err(|e| e.to_string())?;
    Ok(id)
}

#[no_mangle]
pub extern "C" fn omnix_save_connection(json: *const c_char) -> *mut c_char {
    out(match save_connection(&arg(json)) {
        Ok(id) => json!({ "id": id }),
        Err(e) => json!({ "error": e }),
    })
}

#[no_mangle]
pub extern "C" fn omnix_delete_connection(id: u64) -> *mut c_char {
    let r = load().and_then(|mut s| {
        if let Some(c) = s.get(id) {
            c.set_password(None);
        }
        s.remove(id);
        s.save().map_err(|e| e.to_string())
    });
    out(match r {
        Ok(()) => json!({ "ok": true }),
        Err(e) => json!({ "error": e }),
    })
}

#[no_mangle]
pub extern "C" fn omnix_set_password(id: u64, password: *const c_char) {
    if let Ok(s) = load() {
        if let Some(c) = s.get(id) {
            let pw = arg(password);
            c.set_password(Some(pw.as_str()).filter(|p| !p.is_empty()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_keeps_unknown_fields() {
        let mut c = Connection::new(Protocol::Ssh);
        c.id = 3;
        c.notes = "keep".into();
        c.mac = "00:11:22:33:44:55".into();
        let m = merge(&c, &json!({ "id": 99, "host": "h", "port": 2222 })).unwrap();
        assert_eq!((m.id, m.host.as_str(), m.port, m.notes.as_str(), m.mac.as_str()), (3, "h", 2222, "keep", "00:11:22:33:44:55"));
    }

    #[test]
    fn rdp_file_fields() {
        let mut c = Connection::new(Protocol::Rdp);
        c.host = "dc01".into();
        c.username = "admin".into();
        c.domain = "CONTOSO".into();
        c.admin = true;
        let f = rdp_file(&c);
        assert!(f.contains("full address:s:dc01:3389\r\n"));
        assert!(f.contains("username:s:CONTOSO\\admin\r\n"));
        assert!(f.contains("administrative session:i:1\r\n"));
    }
}
