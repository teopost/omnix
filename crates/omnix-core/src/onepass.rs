//! Integrazione con 1Password.
//!
//! - **Accesso**: la modalità attiva in Impostazioni › 1Password (app desktop con CLI `op` e
//!   Windows Hello, **Service Account** con token in sola lettura passato a `op` solo
//!   nell'ambiente del processo figlio, oppure **1Password Connect**, API REST di un server
//!   Connect). Un profilo può chiedere sempre l'app; gli elementi collegati direttamente a una
//!   connessione si leggono sempre con l'app. I token stanno nel Windows Credential Manager.
//! - **Scelta dell'elemento**: elenco (solo metadati: titolo, URL, utente) con i candidati della
//!   connessione in cima (titolo e URL confrontati con nome VM, host, DNS e IP). Vault ed elementi
//!   stanno in una **cache** per modalità d'accesso (`op-cache-*.json`, solo sul PC), aggiornata
//!   in background: all'apertura del selettore e, per Service Account e Connect, periodicamente.
//! - **Lettura**: utente e password si leggono al momento della connessione con `op item get`.

use crate::platform::CommandExt as _;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::store::{cred_delete, cred_read, cred_write, Connection};

/// Voce del Credential Manager con il token del Service Account.
const TOKEN_TARGET: &str = "omnix:1password-service-account";
/// Voce del Credential Manager con il token di 1Password Connect.
const CONNECT_TOKEN_TARGET: &str = "omnix:1password-connect";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OpMode {
    /// CLI `op` collegata all'app desktop di 1Password (Windows Hello).
    #[default]
    Desktop,
    /// Service Account: token in sola lettura sui vault scelti.
    ServiceAccount,
    /// Server 1Password Connect (API REST) con il suo token.
    Connect,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct Vault {
    pub id: String,
    pub name: String,
}

impl OpMode {
    pub const ALL: [OpMode; 3] = [OpMode::Desktop, OpMode::ServiceAccount, OpMode::Connect];

    pub fn label(self) -> &'static str {
        match self {
            OpMode::Desktop => t!("App 1Password (Windows Hello)", "1Password app (Windows Hello)"),
            OpMode::ServiceAccount => t!("Service Account (token)", "Service Account (token)"),
            OpMode::Connect => t!("Server 1Password Connect", "1Password Connect server"),
        }
    }

    fn code(self) -> u8 {
        match self {
            OpMode::Desktop => 0,
            OpMode::ServiceAccount => 1,
            OpMode::Connect => 2,
        }
    }

    fn from_code(c: u8) -> OpMode {
        match c {
            1 => OpMode::ServiceAccount,
            2 => OpMode::Connect,
            _ => OpMode::Desktop,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct OpSettings {
    /// Modalità attiva. Si possono configurare sia Service Account sia Connect, ma si usa solo
    /// questa.
    pub mode: OpMode,
    /// 1Password Connect: indirizzo del server (es. https://op-connect.example.com:8080).
    pub connect_url: String,
    /// 1Password Connect: accetta certificati non validi (server interni self-signed).
    pub connect_insecure: bool,
}

/// Collegamento di una connessione a un elemento 1Password.
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct OpLink {
    pub vault: String,
    pub item: String,
    pub title: String,
    pub vault_name: String,
    /// Elemento «Chiave SSH»: la chiave pubblica (la privata resta in 1Password, vedi
    /// `sshagent`). Vuoto = elemento con utente e password.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub public_key: String,
}

impl OpLink {
    pub fn is_ssh_key(&self) -> bool {
        !self.public_key.is_empty()
    }
    pub fn reference(&self) -> String {
        format!("op://{}/{}", self.vault, self.item)
    }
    /// Credenziale con cui si legge l'elemento: utente e password dall'elemento, con l'app 1Password.
    pub fn credential(&self) -> crate::creds::Credential {
        crate::creds::Credential {
            name: format!("1Password · {}", self.title),
            source: crate::creds::CredSource::OnePassword,
            op_ref: self.reference(),
            op_label: self.label(),
            op_access: Some(OpMode::Desktop),
            op_public_key: self.public_key.clone(),
            ..Default::default()
        }
    }
    pub fn label(&self) -> String {
        if self.vault_name.is_empty() {
            self.title.clone()
        } else {
            format!("{} › {}", self.vault_name, self.title)
        }
    }
}

/// Elemento indicizzato (solo metadati, nessun segreto).
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct IndexItem {
    pub id: String,
    pub title: String,
    pub vault: String,
    pub vault_name: String,
    pub username: String,
    pub urls: Vec<String>,
    /// Categoria di 1Password, es. "LOGIN" o "SSH_KEY".
    pub category: String,
}

impl IndexItem {
    /// Elemento «Chiave SSH». Le cache delle versioni precedenti non hanno la categoria: lì si
    /// riconosce dall'impronta al posto dell'utente.
    pub fn is_ssh_key(&self) -> bool {
        self.category.to_uppercase().starts_with("SSH") || (self.category.is_empty() && self.username.starts_with("SHA256:"))
    }
    pub fn link(&self) -> OpLink {
        OpLink { vault: self.vault.clone(), item: self.id.clone(), title: self.title.clone(), vault_name: self.vault_name.clone(), public_key: String::new() }
    }
}

/// Le versioni precedenti tenevano un indice degli elementi accanto ai dati: non serve più.
pub fn remove_old_index() {
    let _ = std::fs::remove_file(crate::store::Store::local_dir().join("op-index.json"));
}

// ------------------------------------------------------------------ cache dei metadati

/// Vault ed elementi visti con una modalità d'accesso (mai segreti).
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct OpCache {
    /// Secondi Unix dell'ultimo aggiornamento completo.
    pub updated: u64,
    pub vaults: Vec<Vault>,
    /// id vault -> elementi.
    pub items: std::collections::HashMap<String, Vec<IndexItem>>,
}

impl OpCache {
    /// Elementi di un vault (None = tutti), se sono in cache.
    pub fn items_of(&self, vault: Option<&str>) -> Option<Vec<IndexItem>> {
        match vault {
            Some(v) => self.items.get(v).cloned(),
            None => {
                if self.vaults.is_empty() || self.vaults.iter().any(|v| !self.items.contains_key(&v.id)) {
                    return None;
                }
                let mut all: Vec<IndexItem> = self.vaults.iter().flat_map(|v| self.items[&v.id].iter().cloned()).collect();
                all.sort_by_key(|i| i.title.to_lowercase());
                Some(all)
            }
        }
    }
}

static CACHE: std::sync::Mutex<Option<std::collections::HashMap<u8, OpCache>>> = std::sync::Mutex::new(None);
/// Aggiornamenti in background in corso (uno per modalità).
static REFRESHING: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());
/// Finestre da avvisare (WM_COMMAND con `CACHE_NOTIFY`) quando un aggiornamento finisce.
static LISTENERS: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());
/// Id del WM_COMMAND inviato alle finestre in ascolto.
pub const CACHE_NOTIFY: u16 = 0x7E01;

/// Come avvisare un ascoltatore (su Windows: `WM_COMMAND` con `CACHE_NOTIFY` alla finestra).
static NOTIFY: std::sync::OnceLock<fn(isize)> = std::sync::OnceLock::new();

/// Imposta, una volta all'avvio, come avvisare gli ascoltatori registrati con `listen`.
pub fn set_notifier(f: fn(isize)) {
    let _ = NOTIFY.set(f);
}

fn cache_path(mode: OpMode) -> std::path::PathBuf {
    let tag = match mode {
        OpMode::Desktop => "app",
        OpMode::ServiceAccount => "sa",
        OpMode::Connect => "connect",
    };
    crate::store::Store::local_dir().join(format!("op-cache-{tag}.json"))
}

fn with_cache<T>(mode: OpMode, f: impl FnOnce(&mut OpCache) -> T) -> T {
    let mut g = CACHE.lock().unwrap();
    let map = g.get_or_insert_with(Default::default);
    let c = map.entry(mode.code()).or_insert_with(|| std::fs::read(cache_path(mode)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default());
    f(c)
}

fn save_cache(mode: OpMode) {
    let bytes = with_cache(mode, |c| serde_json::to_vec(c).ok());
    if let Some(b) = bytes {
        let _ = std::fs::create_dir_all(crate::store::Store::local_dir());
        let _ = std::fs::write(cache_path(mode), b);
    }
}

/// Copia della cache di una modalità (letta dal disco la prima volta).
pub fn cache(mode: OpMode) -> OpCache {
    with_cache(mode, |c| c.clone())
}

/// Nome utente di un elemento dalla cache dei metadati (nessuna chiamata a 1Password).
pub fn cached_username(mode: OpMode, vault: &str, item: &str) -> Option<String> {
    with_cache(mode, |c| {
        c.items.get(vault).and_then(|v| v.iter().find(|i| i.id == item)).map(|i| i.username.trim().to_string()).filter(|u| !u.is_empty())
    })
}

/// Svuota la cache (cambiati token o server).
pub fn clear_cache(mode: OpMode) {
    with_cache(mode, |c| *c = OpCache::default());
    let _ = std::fs::remove_file(cache_path(mode));
}

/// Rilegge l'elenco dei vault (bloccante).
pub fn refresh_vaults(mode: OpMode) -> Result<Vec<Vault>, String> {
    let vaults = with_access(mode, || list_vaults(None))?;
    with_cache(mode, |c| {
        c.items.retain(|id, _| vaults.iter().any(|v| &v.id == id));
        c.vaults = vaults.clone();
    });
    save_cache(mode);
    Ok(vaults)
}

/// Rilegge gli elementi di un vault, o di tutti con `None` (bloccante).
pub fn refresh_items(mode: OpMode, vault: Option<&Vault>) -> Result<Vec<IndexItem>, String> {
    if vault.is_none() && cache(mode).vaults.is_empty() {
        refresh_vaults(mode)?;
    }
    let items = with_access(mode, || list_items(vault))?;
    with_cache(mode, |c| match vault {
        Some(v) => {
            c.items.insert(v.id.clone(), items.clone());
        }
        None => {
            let mut by: std::collections::HashMap<String, Vec<IndexItem>> = c.vaults.iter().map(|v| (v.id.clone(), Vec::new())).collect();
            for it in &items {
                by.entry(it.vault.clone()).or_default().push(it.clone());
            }
            c.items = by;
            c.updated = now();
        }
    });
    save_cache(mode);
    Ok(items)
}

/// Rilegge vault ed elementi (bloccante).
pub fn refresh_all(mode: OpMode) -> Result<(), String> {
    refresh_vaults(mode)?;
    refresh_items(mode, None).map(|_| ())
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Aggiorna la cache in un thread separato, se non è già in corso e se è più vecchia di
/// `min_age` secondi. Alla fine avvisa le finestre in ascolto.
pub fn refresh_in_background(mode: OpMode, min_age: u64) {
    if now().saturating_sub(cache(mode).updated) < min_age {
        return;
    }
    {
        let mut r = REFRESHING.lock().unwrap();
        if r.contains(&mode.code()) {
            return;
        }
        r.push(mode.code());
    }
    std::thread::spawn(move || {
        let _ = refresh_all(mode);
        REFRESHING.lock().unwrap().retain(|m| *m != mode.code());
        let hwnds = LISTENERS.lock().unwrap().clone();
        if let Some(notify) = NOTIFY.get() {
            for h in hwnds {
                notify(h);
            }
        }
    });
}

/// La finestra `hwnd` riceve `CACHE_NOTIFY` a ogni aggiornamento finito (fino a `unlisten`).
pub fn listen(hwnd: isize) {
    LISTENERS.lock().unwrap().push(hwnd);
}

pub fn unlisten(hwnd: isize) {
    LISTENERS.lock().unwrap().retain(|h| *h != hwnd);
}

// ------------------------------------------------------------------ token e CLI

fn token_target(mode: OpMode) -> &'static str {
    if mode == OpMode::Connect {
        CONNECT_TOKEN_TARGET
    } else {
        TOKEN_TARGET
    }
}

/// Token salvato per il Service Account o per Connect.
pub fn token(mode: OpMode) -> Option<String> {
    cred_read(token_target(mode)).filter(|t| !t.trim().is_empty())
}

pub fn set_token(mode: OpMode, token: Option<&str>) {
    let label = if mode == OpMode::Connect { "1Password Connect" } else { "1Password Service Account" };
    match token {
        Some(t) if !t.trim().is_empty() => cred_write(token_target(mode), label, t.trim()),
        _ => cred_delete(token_target(mode)),
    }
}

/// Le versioni precedenti usavano lo stesso token per Service Account e Connect: con Connect
/// lo si copia nella sua voce.
pub fn migrate_token(old_mode: OpMode) {
    if old_mode == OpMode::Connect && token(OpMode::Connect).is_none() {
        if let Some(t) = cred_read(TOKEN_TARGET).filter(|t| !t.trim().is_empty()) {
            set_token(OpMode::Connect, Some(&t));
        }
    }
}

static MODE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static CONNECT: std::sync::Mutex<(String, bool)> = std::sync::Mutex::new((String::new(), false));

/// Modalità attiva e server Connect (impostati all'avvio e quando cambiano le impostazioni).
pub fn configure(s: &OpSettings) {
    MODE.store(s.mode.code(), std::sync::atomic::Ordering::Relaxed);
    *CONNECT.lock().unwrap() = (s.connect_url.trim().trim_end_matches('/').to_string(), s.connect_insecure);
}

/// Modalità attiva in Impostazioni › 1Password.
pub fn active_mode() -> OpMode {
    OpMode::from_code(MODE.load(std::sync::atomic::Ordering::Relaxed))
}

const NO_OVERRIDE: u8 = u8::MAX;

thread_local! {
    static ACCESS: std::cell::Cell<u8> = const { std::cell::Cell::new(NO_OVERRIDE) };
}

/// Esegue `f` con l'accesso indicato invece della modalità attiva (es. l'app per un profilo
/// personale o per gli elementi collegati alle connessioni).
pub fn with_access<T>(mode: OpMode, f: impl FnOnce() -> T) -> T {
    let prev = ACCESS.with(|c| c.replace(mode.code()));
    let r = f();
    ACCESS.with(|c| c.set(prev));
    r
}

fn access() -> OpMode {
    match ACCESS.with(|c| c.get()) {
        NO_OVERRIDE => active_mode(),
        c => OpMode::from_code(c),
    }
}

/// Accesso in uso adesso (dentro `with_access` quello indicato, altrimenti la modalità attiva).
pub fn current_access() -> OpMode {
    access()
}

fn service_account() -> bool {
    access() == OpMode::ServiceAccount
}

/// true se si usa un server 1Password Connect.
pub fn connect_mode() -> bool {
    access() == OpMode::Connect
}

/// Riferimento passato ad askpass (SSH, altro processo): porta con sé l'accesso da usare.
pub fn tag_ref(mode: OpMode, reference: &str) -> String {
    let tag = match mode {
        OpMode::Desktop => "app",
        OpMode::ServiceAccount => "sa",
        OpMode::Connect => "connect",
    };
    format!("{tag}|{reference}")
}

/// Inverso di `tag_ref`; senza prefisso si usa la modalità attiva.
pub fn untag_ref(s: &str) -> (OpMode, &str) {
    for m in OpMode::ALL {
        if let Some(r) = tag_ref(m, "").strip_suffix('|').and_then(|t| s.strip_prefix(t)).and_then(|r| r.strip_prefix('|')) {
            return (m, r);
        }
    }
    (active_mode(), s)
}

// ------------------------------------------------------------------ 1Password Connect (REST)

/// Server Connect: indirizzo, token e certificato.
pub struct ConnectServer {
    pub url: String,
    pub token: String,
    pub insecure: bool,
}

impl ConnectServer {
    /// Quello configurato (token dal Credential Manager).
    pub fn configured() -> Result<ConnectServer, String> {
        let (url, insecure) = CONNECT.lock().unwrap().clone();
        if url.is_empty() {
            return Err(t!("Manca l'indirizzo del server 1Password Connect (Impostazioni › 1Password).", "The 1Password Connect server address is missing (Settings › 1Password).").into());
        }
        let token = token(OpMode::Connect).ok_or_else(|| t!("Manca il token di 1Password Connect (Impostazioni › 1Password).", "The 1Password Connect token is missing (Settings › 1Password).").to_string())?;
        Ok(ConnectServer { url, token, insecure })
    }

    fn get(&self, path: &str) -> Result<serde_json::Value, String> {
        let mut base = self.url.trim().trim_end_matches('/').to_string();
        if !base.contains("://") {
            base = format!("https://{base}");
        }
        let http = crate::http::Http::new(self.insecure)?;
        let auth = format!("Bearer {}", self.token.trim());
        let r = http.request("GET", &format!("{base}{path}"), &[("Authorization", &auth), ("Accept", "application/json")], &[])?;
        let text = r.text();
        if r.status == 401 || r.status == 403 {
            return Err(t!("1Password Connect: token non valido o senza accesso a questo vault.", "1Password Connect: the token is invalid or has no access to this vault.").into());
        }
        if r.status != 200 {
            let msg = serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|v| v.get("message").and_then(|m| m.as_str()).map(|m| m.to_string())).unwrap_or_default();
            return Err(tf!("1Password Connect: HTTP {} {msg}", "1Password Connect: HTTP {} {msg}", r.status));
        }
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }

    pub fn vaults(&self) -> Result<Vec<Vault>, String> {
        self.get("/v1/vaults").map(|v| parse_vaults(&v))
    }

    pub fn items(&self, vault: &Vault) -> Result<Vec<IndexItem>, String> {
        let v = self.get(&format!("/v1/vaults/{}/items", vault.id))?;
        let mut items = parse_items(&v);
        for it in items.iter_mut() {
            it.vault = vault.id.clone();
            it.vault_name = vault.name.clone();
        }
        Ok(items)
    }

    pub fn item(&self, vault: &str, item: &str) -> Result<serde_json::Value, String> {
        self.get(&format!("/v1/vaults/{vault}/items/{item}"))
    }
}

/// Valore di un campo ("op://vault/elemento/campo") via Connect: per id o etichetta.
pub fn connect_read_field(reference: &str) -> Result<String, String> {
    let r = reference.trim().trim_start_matches("op://");
    let parts: Vec<&str> = r.split('/').collect();
    if parts.len() < 3 {
        return Err(tf!("Riferimento 1Password non valido: {reference}", "Invalid 1Password reference: {reference}"));
    }
    let v = ConnectServer::configured()?.item(parts[0], parts[1])?;
    let want = parts[2].to_lowercase();
    let fields = v.get("fields").and_then(|f| f.as_array()).cloned().unwrap_or_default();
    let s = |f: &serde_json::Value, k: &str| f.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    if let Some(f) = fields.iter().find(|f| s(f, "id").to_lowercase() == want || s(f, "label").to_lowercase() == want) {
        return Ok(s(f, "value"));
    }
    // "username"/"password": anche per scopo o etichetta localizzata ("Nome utente").
    let (user, pw) = credentials_from_item(&v);
    match want.as_str() {
        "username" if !user.is_empty() => Ok(user),
        "password" => pw.ok_or_else(|| t!("L'elemento 1Password non ha una password.", "The 1Password item has no password.").into()),
        _ => Err(tf!("Campo «{}» non trovato nell'elemento 1Password.", "Field \"{}\" not found in the 1Password item.", parts[2])),
    }
}

/// Comando `op`, con il token del Service Account nell'ambiente se in uso.
pub fn op_command() -> Command {
    let mut c = Command::new(crate::platform::op_path());
    c.no_window();
    if service_account() {
        if let Some(t) = token(OpMode::ServiceAccount) {
            c.env("OP_SERVICE_ACCOUNT_TOKEN", t);
        }
    }
    c
}

/// Come `op_command`, ma con un token esplicito (verifica prima di salvarlo).
fn op_with_token(token: &str) -> Command {
    let mut c = Command::new(crate::platform::op_path());
    c.no_window();
    c.env("OP_SERVICE_ACCOUNT_TOKEN", token);
    c
}

fn run(mut cmd: Command) -> Result<serde_json::Value, String> {
    let out = cmd.output().map_err(|e| tf!("CLI 1Password (op) non trovata: {e}", "1Password CLI (op) not found: {e}"))?;
    if !out.status.success() {
        let s = String::from_utf8_lossy(&out.stderr);
        let s = s.trim().trim_start_matches("[ERROR]").trim();
        // Toglie il timestamp iniziale "2026/11/30 10:00:00 ".
        let s = s.splitn(3, ' ').nth(2).filter(|_| s.starts_with("20")).unwrap_or(s);
        return Err(format!("1Password: {s}"));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
}

fn parse_vaults(v: &serde_json::Value) -> Vec<Vault> {
    let mut out: Vec<Vault> = v
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| Some(Vault { id: x.get("id")?.as_str()?.to_string(), name: x.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string() }))
                .collect()
        })
        .unwrap_or_default();
    out.sort_by_key(|v| v.name.to_lowercase());
    out
}

/// Vault visibili. Con `token` si prova un token non ancora salvato.
pub fn list_vaults(token: Option<&str>) -> Result<Vec<Vault>, String> {
    if connect_mode() {
        let mut srv = ConnectServer::configured().or_else(|e| match token {
            Some(_) => {
                let (url, insecure) = CONNECT.lock().unwrap().clone();
                Ok::<ConnectServer, String>(ConnectServer { url, token: String::new(), insecure })
            }
            None => Err(e),
        })?;
        if let Some(t) = token {
            srv.token = t.to_string();
        }
        if srv.url.is_empty() {
            return Err(t!("Inserisci l'indirizzo del server 1Password Connect.", "Enter the 1Password Connect server address.").into());
        }
        return srv.vaults();
    }
    let mut cmd = match token {
        Some(t) => op_with_token(t),
        None => op_command(),
    };
    cmd.args(["vault", "list", "--format", "json"]);
    run(cmd).map(|v| parse_vaults(&v))
}

fn parse_items(v: &serde_json::Value) -> Vec<IndexItem> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    let vault = x.get("vault")?;
                    let category = x.get("category").and_then(|c| c.as_str()).unwrap_or("").to_string();
                    let ssh = category.to_uppercase().starts_with("SSH");
                    Some(IndexItem {
                        id: x.get("id")?.as_str()?.to_string(),
                        title: x.get("title").and_then(|t| t.as_str()).unwrap_or("").to_string(),
                        vault: vault.get("id")?.as_str()?.to_string(),
                        vault_name: vault.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(),
                        // Per le chiavi SSH l'informazione aggiuntiva non è un utente (è l'impronta).
                        username: x.get("additional_information").and_then(|u| u.as_str()).filter(|_| !ssh).unwrap_or("").to_string(),
                        category,
                        urls: x
                            .get("urls")
                            .and_then(|u| u.as_array())
                            .map(|u| u.iter().filter_map(|h| h.get("href").and_then(|s| s.as_str()).map(|s| s.to_string())).collect())
                            .unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Elementi (solo metadati) di un vault, o di tutti con `None`, con l'accesso in uso.
pub fn list_items(vault: Option<&Vault>) -> Result<Vec<IndexItem>, String> {
    let mut items = Vec::new();
    if connect_mode() {
        let srv = ConnectServer::configured()?;
        let vaults = match vault {
            Some(v) => vec![v.clone()],
            None => srv.vaults()?,
        };
        for v in &vaults {
            items.extend(srv.items(v)?);
        }
    } else {
        let mut cmd = op_command();
        cmd.args(["item", "list", "--format", "json"]);
        if let Some(v) = vault {
            cmd.args(["--vault", &v.id]);
        }
        items = parse_items(&run(cmd)?);
        if let Some(v) = vault {
            for it in items.iter_mut().filter(|i| i.vault_name.is_empty()) {
                it.vault_name = v.name.clone();
            }
        }
    }
    items.sort_by_key(|i| i.title.to_lowercase());
    Ok(items)
}

/// Utente e password dai campi dell'elemento (JSON di `op item get`): prima per scopo
/// (USERNAME/PASSWORD), poi per etichetta ("Nome utente", "username", "password"…).
pub fn credentials_from_item(v: &serde_json::Value) -> (String, Option<String>) {
    let fields: Vec<&serde_json::Value> = v.get("fields").and_then(|f| f.as_array()).map(|a| a.iter().collect()).unwrap_or_default();
    let s = |f: &serde_json::Value, k: &str| f.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let value = |f: &serde_json::Value| s(f, "value");
    let pick = |purpose: &str, ids: &[&str], labels: &[&str]| -> Option<String> {
        fields
            .iter()
            .find(|f| s(f, "purpose") == purpose && !value(f).is_empty())
            .or_else(|| fields.iter().find(|f| ids.contains(&s(f, "id").as_str()) && !value(f).is_empty()))
            .or_else(|| fields.iter().find(|f| labels.contains(&s(f, "label").trim().to_lowercase().as_str()) && !value(f).is_empty()))
            .map(|f| value(f))
    };
    let user = pick("USERNAME", &["username"], &["nome utente", "username", "utente", "user", "login", "user name"]).unwrap_or_default();
    let pass = pick("PASSWORD", &["password"], &["password", "pass", "passwd", "parola d'ordine"])
        .or_else(|| fields.iter().find(|f| s(f, "type") == "CONCEALED" && !value(f).is_empty()).map(|f| value(f)));
    (user, pass)
}

/// Legge utente e password di un elemento ("op://vault/elemento").
pub fn read_item(reference: &str) -> Result<(String, Option<String>), String> {
    let r = reference.trim().trim_start_matches("op://");
    let mut parts = r.split('/');
    let (Some(vault), Some(item)) = (parts.next(), parts.next()) else {
        return Err(tf!("Riferimento 1Password non valido: {reference}", "Invalid 1Password reference: {reference}"));
    };
    if connect_mode() {
        return ConnectServer::configured()?.item(vault, item).map(|v| credentials_from_item(&v));
    }
    let mut cmd = op_command();
    cmd.args(["item", "get", item, "--vault", vault, "--format", "json", "--reveal"]);
    run(cmd).map(|v| credentials_from_item(&v))
}

/// Chiave pubblica di un elemento «Chiave SSH», con l'accesso in uso. La chiave privata non
/// viene richiesta (niente `--reveal`).
pub fn read_public_key(vault: &str, item: &str) -> Result<String, String> {
    let v = if connect_mode() {
        ConnectServer::configured()?.item(vault, item)?
    } else {
        let mut cmd = op_command();
        cmd.args(["item", "get", item, "--vault", vault, "--format", "json"]);
        run(cmd)?
    };
    crate::sshagent::public_key_from_item(&v).ok_or_else(|| {
        t!(
            "L'elemento 1Password non contiene una chiave pubblica SSH utilizzabile (servono Ed25519 o RSA).",
            "The 1Password item has no usable SSH public key (Ed25519 or RSA is required)."
        )
        .into()
    })
}

// ------------------------------------------------------------------ abbinamento

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Score {
    /// Il titolo contiene il nome (es. "HO-DC12 administrator").
    Contains = 1,
    /// Il titolo inizia con il nome.
    Prefix = 2,
    /// URL uguale all'host, oppure titolo uguale al nome.
    Exact = 3,
}

/// Nomi con cui una connessione può comparire in 1Password (minuscolo, senza duplicati).
fn keys(c: &Connection) -> Vec<String> {
    let mut k: Vec<String> = Vec::new();
    let mut add = |s: &str| {
        let s = s.trim().to_lowercase();
        if s.len() >= 3 && !k.contains(&s) {
            k.push(s);
        }
    };
    add(&c.name);
    add(&c.host);
    if let Some((short, _)) = c.host.split_once('.') {
        if short.parse::<u8>().is_err() {
            add(short);
        }
    }
    if let Some(vm) = &c.vm {
        add(&vm.vm_name);
        add(&vm.dns_name);
        if let Some((short, _)) = vm.dns_name.split_once('.') {
            add(short);
        }
        add(&vm.ip);
    }
    k
}

/// Host di un URL ("rdp://host:3389/x" -> "host").
fn url_host(u: &str) -> String {
    let u = u.trim().to_lowercase();
    let u = u.split_once("://").map(|(_, r)| r).unwrap_or(&u);
    let u = u.split(['/', '?', '#']).next().unwrap_or("");
    let u = u.rsplit_once('@').map(|(_, h)| h).unwrap_or(u);
    u.split(':').next().unwrap_or("").to_string()
}

/// `key` compare in `title` come parola intera (i separatori non sono lettere, cifre, "-" o "_").
fn contains_word(title: &str, key: &str) -> Option<usize> {
    let bytes = title.as_bytes();
    let mut from = 0;
    while let Some(i) = title[from..].find(key) {
        let start = from + i;
        let end = start + key.len();
        let sep = |b: u8| !(b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        let before = start == 0 || sep(bytes[start - 1]);
        let after = end == bytes.len() || sep(bytes[end]);
        if before && after {
            return Some(start);
        }
        from = start + 1;
        if from >= title.len() {
            break;
        }
    }
    None
}

/// Nome abbastanza specifico da cercarlo dentro un titolo: "sql" o "web" darebbero falsi
/// positivi, "app-srv01" o "backup01" no.
fn specific(key: &str) -> bool {
    key.len() >= 6 || (key.len() >= 4 && key.chars().any(|c| c.is_ascii_digit() || c == '-' || c == '_'))
}

/// Elementi candidati per la connessione, dal più probabile.
pub fn candidates<'a>(c: &Connection, items: &'a [IndexItem]) -> Vec<(Score, &'a IndexItem)> {
    let keys = keys(c);
    if keys.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(Score, &IndexItem)> = Vec::new();
    for it in items {
        let title = it.title.trim().to_lowercase();
        let mut best: Option<Score> = None;
        let mut bump = |s: Score| {
            if best.map(|b| s > b).unwrap_or(true) {
                best = Some(s);
            }
        };
        for k in &keys {
            if it.urls.iter().any(|u| url_host(u) == *k) || title == *k {
                bump(Score::Exact);
            } else if specific(k) {
                if let Some(pos) = contains_word(&title, k) {
                    // L'IP della VM nel titolo (es. "ITC VM | HO-SRV01 - 10.0.99.20") la identifica.
                    let is_ip = k.parse::<std::net::IpAddr>().is_ok();
                    bump(if is_ip { Score::Exact } else if pos == 0 { Score::Prefix } else { Score::Contains });
                }
            }
        }
        if let Some(s) = best {
            out.push((s, it));
        }
    }
    out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.to_lowercase().cmp(&b.1.title.to_lowercase())));
    out
}

/// L'unico elemento con corrispondenza esatta.
#[cfg(test)]
fn unique_exact<'a>(c: &Connection, index: &'a [IndexItem]) -> Option<&'a IndexItem> {
    let cands = candidates(c, index);
    let exact: Vec<&IndexItem> = cands.iter().filter(|(s, _)| *s == Score::Exact).map(|(_, i)| *i).collect();
    (exact.len() == 1).then(|| exact[0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Protocol;

    #[test]
    fn ssh_key_items() {
        let v = serde_json::json!([
            { "id": "k", "title": "Chiave", "vault": { "id": "v", "name": "Infra" }, "category": "SSH_KEY", "additional_information": "SHA256:abc" },
            { "id": "l", "title": "Accesso", "vault": { "id": "v", "name": "Infra" }, "category": "LOGIN", "additional_information": "admin" },
        ]);
        let items = parse_items(&v);
        assert!(items[0].is_ssh_key() && items[0].username.is_empty());
        assert!(!items[1].is_ssh_key() && items[1].username == "admin");
        // Cache di una versione precedente, senza categoria.
        let old: IndexItem = serde_json::from_value(serde_json::json!({ "id": "k", "username": "SHA256:abc" })).unwrap();
        assert!(old.is_ssh_key());

        let link = OpLink { public_key: crate::sshagent::TEST_KEY.into(), ..items[0].link() };
        let cr = link.credential();
        assert!(cr.is_ssh_key());
        // Niente lettura da 1Password: né password né utente.
        let r = cr.resolve(true).unwrap();
        assert!(r.username.is_empty() && r.password.is_none());
        assert!(!items[1].link().credential().is_ssh_key());
        assert!(!serde_json::to_string(&items[1].link()).unwrap().contains("public_key"));
    }

    fn item(id: &str, title: &str, urls: &[&str]) -> IndexItem {
        IndexItem { id: id.into(), title: title.into(), vault: "v".into(), vault_name: "CORP ITC | Virtual Machines".into(), urls: urls.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    fn vm(name: &str, host: &str) -> Connection {
        let mut c = Connection::new(Protocol::Rdp);
        c.name = name.into();
        c.host = host.into();
        c
    }

    #[test]
    fn matching() {
        let index = vec![
            item("1", "APP-SRV01", &[]),
            item("2", "APP-SRV01 administrator", &[]),
            item("3", "APP-SRV01 - sqlsvc", &[]),
            item("4", "APP-SRV01-NEW", &[]),
            item("5", "Database cluster", &["rdp://sql-cluster.contoso.local"]),
            item("6", "admin@k8s-node1", &[]),
        ];
        let c = vm("APP-SRV01", "app-srv01.contoso.local");
        let cands = candidates(&c, &index);
        let mut ids: Vec<&str> = cands.iter().map(|(_, i)| i.id.as_str()).collect();
        assert_eq!(ids[0], "1", "prima il titolo identico");
        ids.sort();
        assert_eq!(ids, ["1", "2", "3"], "APP-SRV01-NEW non è la stessa VM");
        assert_eq!(cands[0].0, Score::Exact);
        assert_eq!(cands[1].0, Score::Prefix);
        assert_eq!(unique_exact(&c, &index).map(|i| i.id.as_str()), Some("1"));
        // URL uguale all'host.
        let sql = vm("SQL-CLUSTER", "sql-cluster.contoso.local");
        assert_eq!(unique_exact(&sql, &index).map(|i| i.id.as_str()), Some("5"));
        // Nome nel mezzo del titolo.
        let k8s = vm("K8S-NODE1", "10.10.2.11");
        assert_eq!(candidates(&k8s, &index)[0].0, Score::Contains);
        assert!(unique_exact(&k8s, &index).is_none());
        assert_eq!(url_host("https://user@Host.Example.com:8443/path"), "host.example.com");
        // Schema "ITC VM | NOME - IP": l'IP nel titolo rende l'abbinamento esatto; un IP che ne
        // contiene un altro (10.0.99.20 / 10.0.99.200) non conta.
        let itc = vec![item("p", "ITC VM | HO-PAMSRV-PRD - 10.0.99.20", &[]), item("q", "ITC VM | HO-OTHER - 10.0.99.200", &[])];
        let pam = vm("HO-PAMSRV-PRD", "10.0.99.20");
        assert_eq!(unique_exact(&pam, &itc).map(|i| i.id.as_str()), Some("p"));
        assert_eq!(candidates(&pam, &itc).len(), 1);
        // Nomi brevi e generici ("sql") non vanno cercati dentro i titoli.
        let generic = vec![item("9", "Cluster SQL produzione", &[])];
        assert!(candidates(&vm("Northwind SQL", "sql.northwind.local"), &generic).is_empty());
    }

    #[test]
    fn cache_items() {
        let mut c = OpCache { vaults: vec![Vault { id: "a".into(), name: "A".into() }, Vault { id: "b".into(), name: "B".into() }], ..Default::default() };
        c.items.insert("a".into(), vec![item("2", "Zeta", &[])]);
        assert_eq!(c.items_of(Some("a")).map(|v| v.len()), Some(1));
        assert!(c.items_of(Some("b")).is_none(), "vault non ancora letto");
        assert!(c.items_of(None).is_none(), "tutti: manca un vault");
        c.items.insert("b".into(), vec![item("1", "Alfa", &[])]);
        let all: Vec<String> = c.items_of(None).unwrap().into_iter().map(|i| i.title).collect();
        assert_eq!(all, ["Alfa", "Zeta"]);
    }

    #[test]
    fn tagged_refs() {
        for m in OpMode::ALL {
            let t = tag_ref(m, "op://v/i/password");
            assert_eq!(untag_ref(&t), (m, "op://v/i/password"));
        }
        assert!(with_access(OpMode::Connect, connect_mode));
        assert_eq!(current_access(), active_mode(), "fuori da with_access: la modalità attiva");
    }

    #[test]
    fn fields() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"fields":[
                {"id":"notesPlain","type":"STRING","purpose":"NOTES","label":"notesPlain","value":""},
                {"id":"x1","type":"STRING","label":"Nome utente","value":"CONTOSO\\admin"},
                {"id":"x2","type":"CONCEALED","label":"password","value":"s3cret"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(credentials_from_item(&v), ("CONTOSO\\admin".to_string(), Some("s3cret".to_string())));
        let v: serde_json::Value = serde_json::from_str(
            r#"{"fields":[{"id":"username","purpose":"USERNAME","label":"username","value":"root"},{"id":"password","purpose":"PASSWORD","type":"CONCEALED","label":"password","value":"pw"}]}"#,
        )
        .unwrap();
        assert_eq!(credentials_from_item(&v), ("root".to_string(), Some("pw".to_string())));
    }
}
