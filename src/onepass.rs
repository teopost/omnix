//! Integrazione con 1Password per le credenziali delle singole VM.
//!
//! - Accesso: app desktop (CLI `op` + Windows Hello), **Service Account** (token in sola
//!   lettura passato a `op` solo nell'ambiente del processo figlio) oppure **1Password Connect**
//!   (API REST di un server Connect, con il suo token). I token stanno nel Windows Credential
//!   Manager.
//! - **Indice**: dai vault scelti si leggono solo i metadati degli elementi (titolo, URL, utente),
//!   mai le password; l'indice è salvato accanto ai dati (`op-index.json`).
//! - **Abbinamento**: ogni connessione può essere collegata a un elemento (`OpLink`). L'elemento
//!   giusto si propone confrontando titolo e URL con nome VM, host, nome DNS e IP.
//! - **Lettura**: utente e password si leggono al momento della connessione con `op item get`.

use std::os::windows::process::CommandExt;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::store::{cred_delete, cred_read, cred_write, Connection};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Voce del Credential Manager con il token del Service Account.
const TOKEN_TARGET: &str = "omnix:1password-service-account";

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

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct OpSettings {
    pub mode: OpMode,
    /// Vault da indicizzare (vuoto = nessuno, salvo `all_vaults`).
    pub vaults: Vec<Vault>,
    /// Si indicizzano tutti i vault accessibili (letti a ogni aggiornamento dell'indice).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub all_vaults: bool,
    /// Connessioni senza collegamento: usa l'elemento se la corrispondenza è esatta e unica.
    pub auto_match: bool,
    /// 1Password Connect: indirizzo del server (es. https://op-connect.example.com:8080).
    pub connect_url: String,
    /// 1Password Connect: accetta certificati non validi (server interni self-signed).
    pub connect_insecure: bool,
}

impl OpSettings {
    pub fn is_configured(&self) -> bool {
        self.all_vaults || !self.vaults.is_empty()
    }

    /// Vault da indicizzare: quelli scelti, oppure tutti quelli accessibili adesso.
    pub fn vaults_to_index(&self) -> Result<Vec<Vault>, String> {
        if self.all_vaults {
            list_vaults(None)
        } else {
            Ok(self.vaults.clone())
        }
    }
}

/// Collegamento di una connessione a un elemento 1Password.
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct OpLink {
    pub vault: String,
    pub item: String,
    pub title: String,
    pub vault_name: String,
}

impl OpLink {
    pub fn reference(&self) -> String {
        format!("op://{}/{}", self.vault, self.item)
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
}

impl IndexItem {
    pub fn link(&self) -> OpLink {
        OpLink { vault: self.vault.clone(), item: self.id.clone(), title: self.title.clone(), vault_name: self.vault_name.clone() }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct OpIndex {
    /// Secondi Unix dell'ultimo aggiornamento.
    pub updated: u64,
    pub items: Vec<IndexItem>,
}

impl OpIndex {
    fn path() -> std::path::PathBuf {
        crate::store::Store::local_dir().join("op-index.json")
    }
    pub fn load() -> OpIndex {
        std::fs::read(Self::path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self) {
        if let Ok(b) = serde_json::to_vec(self) {
            let _ = std::fs::write(Self::path(), b);
        }
    }
    pub fn find(&self, link: &OpLink) -> Option<&IndexItem> {
        self.items.iter().find(|i| i.id == link.item && i.vault == link.vault)
    }
}

// ------------------------------------------------------------------ token e CLI

pub fn token() -> Option<String> {
    cred_read(TOKEN_TARGET).filter(|t| !t.trim().is_empty())
}

pub fn set_token(token: Option<&str>) {
    match token {
        Some(t) if !t.trim().is_empty() => cred_write(TOKEN_TARGET, "1Password Service Account", t.trim()),
        _ => cred_delete(TOKEN_TARGET),
    }
}

static MODE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static CONNECT: std::sync::Mutex<(String, bool)> = std::sync::Mutex::new((String::new(), false));

/// Modalità d'accesso in uso (impostata all'avvio e quando cambiano le impostazioni).
pub fn configure(s: &OpSettings) {
    let m = match s.mode {
        OpMode::Desktop => 0,
        OpMode::ServiceAccount => 1,
        OpMode::Connect => 2,
    };
    MODE.store(m, std::sync::atomic::Ordering::Relaxed);
    *CONNECT.lock().unwrap() = (s.connect_url.trim().trim_end_matches('/').to_string(), s.connect_insecure);
}

fn service_account() -> bool {
    MODE.load(std::sync::atomic::Ordering::Relaxed) == 1
}

/// true se si usa un server 1Password Connect.
pub fn connect_mode() -> bool {
    MODE.load(std::sync::atomic::Ordering::Relaxed) == 2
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
        let token = token().ok_or_else(|| t!("Manca il token di 1Password Connect (Impostazioni › 1Password).", "The 1Password Connect token is missing (Settings › 1Password).").to_string())?;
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
    let mut c = Command::new("op");
    c.creation_flags(CREATE_NO_WINDOW);
    if service_account() {
        if let Some(t) = token() {
            c.env("OP_SERVICE_ACCOUNT_TOKEN", t);
        }
    }
    c
}

/// Come `op_command`, ma con un token esplicito (verifica prima di salvarlo).
fn op_with_token(token: &str) -> Command {
    let mut c = Command::new("op");
    c.creation_flags(CREATE_NO_WINDOW);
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
                    Some(IndexItem {
                        id: x.get("id")?.as_str()?.to_string(),
                        title: x.get("title").and_then(|t| t.as_str()).unwrap_or("").to_string(),
                        vault: vault.get("id")?.as_str()?.to_string(),
                        vault_name: vault.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(),
                        username: x.get("additional_information").and_then(|u| u.as_str()).unwrap_or("").to_string(),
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

/// Indice degli elementi dei vault scelti (solo metadati).
pub fn build_index(vaults: &[Vault]) -> Result<OpIndex, String> {
    let mut items = Vec::new();
    if connect_mode() {
        let srv = ConnectServer::configured()?;
        for v in vaults {
            items.extend(srv.items(v)?);
        }
        items.sort_by_key(|i| i.title.to_lowercase());
        return Ok(OpIndex { updated: now(), items });
    }
    for v in vaults {
        let mut cmd = op_command();
        cmd.args(["item", "list", "--vault", &v.id, "--format", "json"]);
        let mut got = parse_items(&run(cmd)?);
        for it in got.iter_mut().filter(|i| i.vault_name.is_empty()) {
            it.vault_name = v.name.clone();
        }
        items.extend(got);
    }
    items.sort_by_key(|i| i.title.to_lowercase());
    Ok(OpIndex { updated: now(), items })
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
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
pub fn candidates<'a>(c: &Connection, index: &'a OpIndex) -> Vec<(Score, &'a IndexItem)> {
    let keys = keys(c);
    if keys.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(Score, &IndexItem)> = Vec::new();
    for it in &index.items {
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

/// L'unico elemento con corrispondenza esatta (per l'abbinamento automatico).
pub fn unique_exact<'a>(c: &Connection, index: &'a OpIndex) -> Option<&'a IndexItem> {
    let cands = candidates(c, index);
    let exact: Vec<&IndexItem> = cands.iter().filter(|(s, _)| *s == Score::Exact).map(|(_, i)| *i).collect();
    (exact.len() == 1).then(|| exact[0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Protocol;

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
        let index = OpIndex {
            updated: 0,
            items: vec![
                item("1", "APP-SRV01", &[]),
                item("2", "APP-SRV01 administrator", &[]),
                item("3", "APP-SRV01 - sqlsvc", &[]),
                item("4", "APP-SRV01-NEW", &[]),
                item("5", "Database cluster", &["rdp://sql-cluster.contoso.local"]),
                item("6", "admin@k8s-node1", &[]),
            ],
        };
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
        let itc = OpIndex {
            updated: 0,
            items: vec![item("p", "ITC VM | HO-PAMSRV-PRD - 10.0.99.20", &[]), item("q", "ITC VM | HO-OTHER - 10.0.99.200", &[])],
        };
        let pam = vm("HO-PAMSRV-PRD", "10.0.99.20");
        assert_eq!(unique_exact(&pam, &itc).map(|i| i.id.as_str()), Some("p"));
        assert_eq!(candidates(&pam, &itc).len(), 1);
        // Nomi brevi e generici ("sql") non vanno cercati dentro i titoli.
        let generic = OpIndex { updated: 0, items: vec![item("9", "Cluster SQL produzione", &[])] };
        assert!(candidates(&vm("Northwind SQL", "sql.northwind.local"), &generic).is_empty());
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
