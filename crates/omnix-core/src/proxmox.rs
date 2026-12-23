//! Lettura delle VM e dei container da Proxmox VE (API REST `/api2/json`), nodo singolo o cluster.
//! Produce le stesse `Vm` del lettore vCenter: sincronizzazione, raggruppamento, regole e
//! interfaccia sono in comune (`vcenter.rs`).
//!
//! L'elenco (nome, stato, nodo, pool, tag) è una sola chiamata; il resto si chiede VM per VM, in
//! parallelo. IP, nome host e versione esatta del sistema li sa solo il guest agent, che risponde
//! a VM accesa: quando mancano la `Vm` è `Partial` e la sincronizzazione tiene i dati già noti.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use serde_json::Value;

use crate::creds::Resolved;
use crate::http::{Http, Response};
use crate::vcenter::{Inventory, Partial, VcenterSource, Vm};

/// Richieste contemporanee per i dettagli delle VM.
const WORKERS: usize = 8;

/// Dati di Proxmox disponibili come attributi (raggruppamento, regole, tabella).
pub const ATTRIBUTES: [&str; 4] = ["node", "pool", "tags", "type"];

/// "pve.contoso.local" -> "https://pve.contoso.local:8006/api2/json". Si accetta anche
/// l'indirizzo copiato dal browser; una porta indicata (es. :443 dietro un proxy) resta.
pub fn normalize_url(url: &str) -> String {
    let u = url.trim();
    let (scheme, rest) = match u.split_once("://") {
        Some((s, r)) if s.eq_ignore_ascii_case("http") => ("http", r),
        Some((_, r)) => ("https", r),
        None => ("https", u),
    };
    let host = rest.split(['/', '#', '?']).next().unwrap_or("");
    // IPv6 tra parentesi: i due punti dell'indirizzo non sono la porta.
    let after = host.rfind(']').map(|i| &host[i..]).unwrap_or(host);
    let port = if after.contains(':') { "" } else { ":8006" };
    format!("{scheme}://{host}{port}/api2/json")
}

/// Utente per Proxmox: "nome@realm", o "nome@realm!token" per un token API. Il realm è il
/// dominio del profilo; se manca si usa "pam".
fn login_name(username: &str, domain: &str) -> String {
    let (user, token) = match username.trim().split_once('!') {
        Some((u, t)) => (u, Some(t)),
        None => (username.trim(), None),
    };
    let user = if user.contains('@') {
        user.to_string()
    } else {
        format!("{user}@{}", if domain.trim().is_empty() { "pam" } else { domain.trim() })
    };
    match token {
        Some(t) => format!("{user}!{t}"),
        None => user,
    }
}

fn form_enc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// Valore come testo: l'API usa a volte numeri e a volte stringhe per lo stesso campo.
fn txt(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => (*b as u8).to_string(),
        _ => String::new(),
    }
}

fn list<'a>(v: &'a Value) -> impl Iterator<Item = &'a Value> {
    v.as_array().into_iter().flatten()
}

enum ApiError {
    /// 401/403: manca un permesso.
    Denied(String),
    Other(String),
}

impl ApiError {
    fn text(self) -> String {
        match self {
            ApiError::Denied(s) | ApiError::Other(s) => s,
        }
    }
}

struct Api {
    http: Http,
    base: String,
    /// Intestazione di autenticazione: token API o cookie del ticket.
    auth: (&'static str, String),
}

impl Api {
    fn get(&self, path: &str) -> Result<Value, ApiError> {
        let headers = [(self.auth.0, self.auth.1.as_str()), ("Accept", "application/json")];
        let r = self.http.request("GET", &format!("{}{path}", self.base), &headers, &[]).map_err(ApiError::Other)?;
        match r.status {
            200 => data(&r).map_err(ApiError::Other),
            401 | 403 => Err(ApiError::Denied(tf!(
                "Proxmox ha rifiutato la richiesta {path} (HTTP {}): credenziali errate o permessi mancanti.",
                "Proxmox refused the request {path} (HTTP {}): wrong credentials or missing permissions.",
                r.status
            ))),
            s => Err(ApiError::Other(tf!("Proxmox: errore HTTP {s} per {path}", "Proxmox: HTTP error {s} for {path}"))),
        }
    }
}

/// Contenuto di "data" della risposta.
fn data(r: &Response) -> Result<Value, String> {
    let mut v: Value = serde_json::from_slice(&r.body)
        .map_err(|_| t!("La risposta non è quella di un server Proxmox VE: controlla indirizzo e porta (di solito 8006).", "The response is not from a Proxmox VE server: check address and port (usually 8006).").to_string())?;
    Ok(v.get_mut("data").map(Value::take).unwrap_or(Value::Null))
}

/// Ticket di sessione da utente e password.
fn ticket(http: &Http, base: &str, user: &str, password: &str) -> Result<String, String> {
    let body = format!("username={}&password={}", form_enc(user), form_enc(password));
    let r = http.request("POST", &format!("{base}/access/ticket"), &[("Content-Type", "application/x-www-form-urlencoded")], body.as_bytes())?;
    if r.status == 401 {
        return Err(tf!(
            "Accesso a Proxmox rifiutato per {user}: credenziali errate. Il realm (pam, pve o quello del dominio) va nel campo Dominio del profilo o dopo la @.",
            "Proxmox sign-in refused for {user}: wrong credentials. The realm (pam, pve or the domain one) goes in the Domain field of the profile or after the @."
        ));
    }
    if r.status != 200 {
        return Err(tf!("Accesso a Proxmox non riuscito: errore HTTP {}", "Proxmox sign-in failed: HTTP error {}", r.status));
    }
    let d = data(&r)?;
    let t = txt(&d, "ticket");
    // Con il secondo fattore il ticket è provvisorio ("PVE:!tfa!…") e non apre l'API.
    if !matches!(txt(&d, "NeedTFA").as_str(), "" | "0") || t.contains("!tfa!") {
        return Err(tf!(
            "L'utente {user} ha la verifica in due passaggi: per la sincronizzazione crea un token API (Datacenter › Permissions › API Tokens) e usa come utente «{user}!nome-token», con il segreto come password.",
            "User {user} has two-factor authentication: for the sync create an API token (Datacenter › Permissions › API Tokens) and use \"{user}!token-name\" as username, with the secret as password."
        ));
    }
    if t.is_empty() {
        return Err(t!("Proxmox non ha restituito il ticket di accesso.", "Proxmox did not return the access ticket.").into());
    }
    Ok(t)
}

/// Scarica VM e container (bloccante: da chiamare in un thread).
pub fn fetch(src: &VcenterSource, login: &Resolved) -> Result<Inventory, String> {
    if src.url.trim().is_empty() {
        return Err(t!("Indirizzo di Proxmox non impostato.", "Proxmox address not set.").into());
    }
    let base = normalize_url(&src.url);
    let user = login_name(&login.username, &login.domain);
    let secret = login.password.as_deref().unwrap_or("");
    let http = Http::new(src.ignore_cert)?;
    let auth = if user.contains('!') {
        ("Authorization", format!("PVEAPIToken={user}={secret}"))
    } else {
        ("Cookie", format!("PVEAuthCookie={}", ticket(&http, &base, &user, secret)?))
    };
    let api = Api { http, base: base.clone(), auth: auth.clone() };

    let resources = api.get("/cluster/resources?type=vm").map_err(ApiError::text)?;
    let rows: Vec<&Value> = list(&resources).filter(|r| matches!(txt(r, "type").as_str(), "qemu" | "lxc")).collect();
    // Senza permessi Proxmox non dà errore ma un elenco vuoto: applicarlo cancellerebbe tutte le
    // connessioni già importate.
    if rows.is_empty() {
        return Err(tf!(
            "Proxmox non mostra nessuna VM a {user}. Servono i permessi di lettura (ruolo PVEAuditor sul percorso /); per un token con «Privilege Separation» vanno dati al token stesso. Le connessioni già importate non sono state toccate.",
            "Proxmox shows no VMs to {user}. Read permissions are needed (PVEAuditor role on path /); for a token with \"Privilege Separation\" grant them to the token itself. The connections already imported were not touched."
        ));
    }
    let cluster = match api.get("/cluster/status") {
        Ok(v) => cluster_name(&v),
        // Serve Sys.Audit: senza, si ripiega sul nome della sorgente.
        Err(ApiError::Denied(_)) => None,
        Err(e) => return Err(e.text()),
    }
    .unwrap_or_else(|| src.name.clone());

    // Dettagli in parallelo; l'ordine è quello dell'elenco.
    let next = AtomicUsize::new(0);
    let denied = AtomicBool::new(false);
    let out: Mutex<Vec<(usize, Vm)>> = Mutex::new(Vec::with_capacity(rows.len()));
    std::thread::scope(|s| {
        for _ in 0..WORKERS.min(rows.len()) {
            s.spawn(|| {
                let Ok(http) = Http::new(src.ignore_cert) else { return };
                let api = Api { http, base: base.clone(), auth: auth.clone() };
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(row) = rows.get(i) else { break };
                    let mut vm = base_vm(row, &cluster);
                    if !vm.template {
                        details(&api, row, &mut vm, &denied);
                    }
                    out.lock().unwrap().push((i, vm));
                }
            });
        }
    });
    let mut vms = out.into_inner().unwrap();
    if vms.len() != rows.len() {
        return Err(t!("Lettura delle VM da Proxmox incompleta.", "Reading the VMs from Proxmox was incomplete.").into());
    }
    vms.sort_by_key(|(i, _)| *i);
    let warning = denied.load(Ordering::Relaxed).then(|| {
        t!(
            "alcuni dati non leggibili per permessi mancanti (VM.Audit, guest agent)",
            "some data not readable due to missing permissions (VM.Audit, guest agent)"
        )
        .to_string()
    });
    Ok(Inventory { vms: vms.into_iter().map(|(_, v)| v).collect(), esxi: false, warning })
}

/// Nome del cluster, o del nodo se non è in cluster.
fn cluster_name(status: &Value) -> Option<String> {
    let named = |kind: &str| list(status).find(|x| txt(x, "type") == kind).map(|x| txt(x, "name")).filter(|n| !n.is_empty());
    named("cluster").or_else(|| named("node"))
}

/// Dati della VM presenti nell'elenco del cluster.
fn base_vm(row: &Value, cluster: &str) -> Vm {
    let lxc = txt(row, "type") == "lxc";
    let mut fields = BTreeMap::new();
    let mut tags: Vec<String> = txt(row, "tags").split([';', ',', ' ']).filter(|t| !t.is_empty()).map(str::to_string).collect();
    tags.sort();
    for (k, v) in [
        ("node", txt(row, "node")),
        ("pool", txt(row, "pool")),
        ("tags", tags.join(", ")),
        ("type", if lxc { "LXC" } else { "QEMU" }.to_string()),
        ("vmid", txt(row, "vmid")),
    ] {
        if !v.is_empty() {
            fields.insert(k.to_string(), v);
        }
    }
    let vmid = txt(row, "vmid");
    let name = txt(row, "name");
    Vm {
        // Il VMID è unico nel cluster e resta lo stesso quando la VM migra su un altro nodo.
        name: if name.is_empty() { format!("VM {vmid}") } else { name },
        uuid: vmid,
        template: txt(row, "template") == "1",
        power_state: match txt(row, "status").as_str() {
            "running" => "poweredOn",
            "paused" | "suspended" => "suspended",
            // Nodo spento o irraggiungibile: lo stato non si sa.
            "unknown" | "" => "unknown",
            _ => "poweredOff",
        }
        .into(),
        guest_family: if lxc { "linuxGuest".into() } else { String::new() },
        datacenter: cluster.to_string(),
        folder: txt(row, "pool"),
        fields,
        ..Default::default()
    }
}

/// Configurazione e, a VM accesa, dati del guest agent (o delle interfacce del container).
fn details(api: &Api, row: &Value, vm: &mut Vm, denied: &AtomicBool) {
    if vm.power_state == "unknown" {
        vm.partial = Partial::All;
        return;
    }
    let kind = txt(row, "type");
    let path = format!("/nodes/{}/{kind}/{}", form_enc(&txt(row, "node")), vm.uuid);
    let get = |p: &str| match api.get(&format!("{path}{p}")) {
        Ok(v) => Some(v),
        Err(ApiError::Denied(_)) => {
            denied.store(true, Ordering::Relaxed);
            None
        }
        Err(ApiError::Other(_)) => None,
    };
    let Some(cfg) = get("/config") else {
        vm.partial = Partial::All;
        return;
    };
    apply_config(vm, &cfg, kind == "lxc");
    let running = vm.power_state == "poweredOn";
    if kind == "lxc" {
        let ips = if running { get("/interfaces").map(|v| lxc_ips(&v)).unwrap_or_default() } else { Vec::new() };
        if !ips.is_empty() {
            vm.set_ips(ips);
        } else if vm.ip.is_empty() {
            vm.partial = Partial::Guest;
        }
        return;
    }
    vm.partial = Partial::Guest;
    if !running || !agent_enabled(&txt(&cfg, "agent")) {
        return;
    }
    // Se la prima richiesta non risponde l'agent non è in funzione: inutile aspettare le altre.
    let Some(net) = get("/agent/network-get-interfaces") else { return };
    let ips = agent_ips(&net["result"], &cfg);
    if !ips.is_empty() {
        vm.set_ips(ips);
    }
    let os = get("/agent/get-osinfo").and_then(|v| agent_os(&v["result"]));
    let host = get("/agent/get-host-name").map(|v| txt(&v["result"], "host-name")).filter(|h| !h.is_empty());
    if let (Some(os), Some(host)) = (&os, &host) {
        vm.guest_os = os.clone();
        vm.host_name = host.clone();
        vm.partial = Partial::No;
    }
}

/// "1", "enabled=1,fstrim_cloned_disks=1"
fn agent_enabled(s: &str) -> bool {
    s.split(',').any(|p| matches!(p.trim(), "1" | "enabled=1"))
}

fn apply_config(vm: &mut Vm, cfg: &Value, lxc: bool) {
    vm.annotation = txt(cfg, "description");
    let ostype = txt(cfg, "ostype");
    let mut ips = Vec::new();
    let static_ip = |v: &str| v.split(',').find_map(|p| p.trim().strip_prefix("ip=")).and_then(usable_ip);
    let prefix = if lxc { "net" } else { "ipconfig" };
    for i in 0..32 {
        ips.extend(static_ip(&txt(cfg, &format!("{prefix}{i}"))));
    }
    vm.set_ips(ips);
    if lxc {
        vm.guest_os = lxc_os(&ostype);
        let (host, domain) = (txt(cfg, "hostname"), txt(cfg, "searchdomain"));
        let domain = domain.split([' ', ',']).next().unwrap_or("").to_string();
        vm.host_name = if host.is_empty() || host.contains('.') || domain.is_empty() { host } else { format!("{host}.{domain}") };
    } else {
        let (family, os) = qemu_os(&ostype);
        vm.guest_family = family.into();
        vm.guest_os = os.into();
    }
}

/// Tipo di sistema configurato nella VM: un gruppo di versioni, non quella esatta. I nomi sono
/// scritti in modo che `eos::classify` non ne ricavi una data di fine supporto sbagliata.
fn qemu_os(ostype: &str) -> (&'static str, &'static str) {
    match ostype {
        "win11" => ("windowsGuest", "Microsoft Windows (11, 2022, 2025)"),
        "win10" => ("windowsGuest", "Microsoft Windows (10, 2016, 2019)"),
        "win8" => ("windowsGuest", "Microsoft Windows (8, 2012, 2012 R2)"),
        "win7" => ("windowsGuest", "Microsoft Windows (7, 2008 R2)"),
        "w2k8" | "wvista" => ("windowsGuest", "Microsoft Windows (2008)"),
        "wxp" | "w2k3" => ("windowsGuest", "Microsoft Windows (XP, 2003)"),
        "w2k" => ("windowsGuest", "Microsoft Windows (2000)"),
        "l24" | "l26" => ("linuxGuest", "Linux"),
        "solaris" => ("", "Solaris"),
        _ => ("", ""),
    }
}

fn lxc_os(ostype: &str) -> String {
    match ostype {
        "debian" => "Debian Linux",
        "ubuntu" => "Ubuntu Linux",
        "devuan" => "Devuan Linux",
        "centos" => "CentOS Linux",
        "fedora" => "Fedora Linux",
        "opensuse" => "openSUSE Linux",
        "archlinux" => "Arch Linux",
        "alpine" => "Alpine Linux",
        "gentoo" => "Gentoo Linux",
        "nixos" => "NixOS Linux",
        _ => "Linux",
    }
    .into()
}

/// IPv4 utilizzabile per collegarsi, senza la maschera ("10.0.0.5/24" -> "10.0.0.5").
fn usable_ip(s: &str) -> Option<String> {
    let ip: std::net::Ipv4Addr = s.trim().split('/').next()?.parse().ok()?;
    (!ip.is_loopback() && !ip.is_link_local() && !ip.is_unspecified()).then(|| ip.to_string())
}

/// Reti interne del guest (container, bridge): non servono per collegarsi.
fn virtual_iface(name: &str) -> bool {
    let n = name.to_lowercase();
    n == "lo" || ["docker", "br-", "veth", "virbr", "cni", "flannel", "cali", "podman", "lxc", "vethernet"].iter().any(|p| n.starts_with(p))
}

/// Indirizzi dal guest agent: prima quelli delle schede di rete della VM (MAC in configurazione).
fn agent_ips(result: &Value, cfg: &Value) -> Vec<String> {
    let nets: String = (0..32).map(|i| txt(cfg, &format!("net{i}")).to_lowercase() + " ").collect();
    let (mut own, mut other) = (Vec::new(), Vec::new());
    for i in list(result).filter(|i| !virtual_iface(&txt(i, "name"))) {
        let mac = txt(i, "hardware-address").to_lowercase();
        let dest = if !mac.is_empty() && nets.contains(&mac) { &mut own } else { &mut other };
        dest.extend(list(&i["ip-addresses"]).filter_map(|a| usable_ip(&txt(a, "ip-address"))));
    }
    own.extend(other);
    own
}

fn lxc_ips(v: &Value) -> Vec<String> {
    list(v).filter(|i| !virtual_iface(&txt(i, "name"))).filter_map(|i| usable_ip(&txt(i, "inet"))).collect()
}

/// Sistema operativo dal guest agent, con gli stessi nomi che dà VMware (stesse cartelle e
/// stessa ricerca della fine supporto).
fn agent_os(o: &Value) -> Option<String> {
    let (pretty, version) = (txt(o, "pretty-name"), txt(o, "version"));
    if txt(o, "id") == "mswindows" {
        // Server: "Microsoft Windows Server 2019"; client: serve la build per la fine supporto.
        if version.contains("Windows Server") {
            return Some(version);
        }
        let name = if pretty.is_empty() { version } else { pretty };
        let build = txt(o, "kernel-release");
        return match (name.is_empty(), build.is_empty()) {
            (true, _) => None,
            (_, true) => Some(name),
            _ => Some(format!("{name} (Build {build})")),
        };
    }
    [pretty, format!("{} {}", txt(o, "name"), txt(o, "version-id")).trim().to_string()].into_iter().find(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Protocol, Store};
    use crate::vcenter::{apply, SourceKind};
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;

    #[test]
    fn urls_and_users() {
        assert_eq!(normalize_url("pve.contoso.local"), "https://pve.contoso.local:8006/api2/json");
        assert_eq!(normalize_url(" https://pve:8006/#v1:0:18 "), "https://pve:8006/api2/json");
        assert_eq!(normalize_url("https://pve.contoso.local:443/"), "https://pve.contoso.local:443/api2/json");
        assert_eq!(normalize_url("[fd00::1]"), "https://[fd00::1]:8006/api2/json");
        assert_eq!(login_name("root", ""), "root@pam");
        assert_eq!(login_name("omnix", "pve"), "omnix@pve");
        assert_eq!(login_name("omnix@pve", "altro"), "omnix@pve");
        assert_eq!(login_name("omnix!sync", "pve"), "omnix@pve!sync");
        assert_eq!(form_enc("a b&c=è"), "a%20b%26c%3D%C3%A8");
    }

    #[test]
    fn configured_os_has_no_end_of_support() {
        for t in ["win11", "win10", "win8", "win7", "w2k8", "wvista", "wxp", "w2k3", "w2k", "l26", "other"] {
            assert_eq!(crate::eos::classify(qemu_os(t).1), None, "{t}");
        }
        let os = |v: Value| agent_os(&v).unwrap();
        let srv = os(json!({"id":"mswindows","pretty-name":"Windows Server 2019 Standard","version":"Microsoft Windows Server 2019","kernel-release":"17763"}));
        assert_eq!(crate::eos::classify(&srv), Some(("windows-server", "2019".into())));
        let cl = os(json!({"id":"mswindows","pretty-name":"Windows 11 Pro","version":"Microsoft Windows 11","kernel-release":"22631"}));
        assert!(crate::eos::classify(&cl).is_some(), "{cl}");
        let deb = os(json!({"id":"debian","pretty-name":"Debian GNU/Linux 12 (bookworm)"}));
        assert_eq!(crate::eos::classify(&deb), Some(("debian", "12".into())));
    }

    type Routes = Arc<Mutex<BTreeMap<String, (u32, Value)>>>;

    /// Finto server Proxmox: risponde ai percorsi indicati solo con l'autenticazione giusta.
    fn server(routes: Routes) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { continue };
                let routes = routes.clone();
                std::thread::spawn(move || {
                    let mut buf = Vec::new();
                    let mut b = [0u8; 4096];
                    let (head, body) = loop {
                        let n = c.read(&mut b).unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&b[..n]);
                        let s = String::from_utf8_lossy(&buf).into_owned();
                        if let Some((h, rest)) = s.split_once("\r\n\r\n") {
                            let len: usize = h.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
                            if rest.len() >= len {
                                break (h.to_string(), rest.to_string());
                            }
                        }
                    };
                    let path = head.split(' ').nth(1).unwrap().trim_start_matches("/api2/json").to_string();
                    let has = |k: &str, v: &str| head.lines().any(|l| l.split_once(':').is_some_and(|(a, b)| a.eq_ignore_ascii_case(k) && b.trim().contains(v)));
                    let (st, v) = if path == "/access/ticket" {
                        match body.as_str() {
                            "username=omnix%40pve&password=p%26w" => (200, json!({"ticket":"PVE:omnix@pve:AB+/=="})),
                            "username=due%40pve&password=p%26w" => (200, json!({"ticket":"PVE:!tfa!x","NeedTFA":1})),
                            _ => (401, Value::Null),
                        }
                    } else if has("Authorization", "PVEAPIToken=omnix@pve!sync=segreto") || has("Cookie", "PVEAuthCookie=PVE:omnix@pve:AB+/==") {
                        routes.lock().unwrap().get(&path).cloned().unwrap_or((500, Value::Null))
                    } else {
                        (401, Value::Null)
                    };
                    let out = json!({ "data": v }).to_string();
                    let _ = write!(c, "HTTP/1.1 {st} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
                });
            }
        });
        format!("http://{addr}")
    }

    fn login(user: &str, pw: &str) -> Resolved {
        Resolved { username: user.into(), domain: "pve".into(), password: Some(pw.into()) }
    }

    #[test]
    fn sync_from_fake_server() {
        let routes: Routes = Default::default();
        let set = |p: &str, st: u32, v: Value| {
            routes.lock().unwrap().insert(p.to_string(), (st, v));
        };
        let list = |win: &str, web: &str| {
            json!([
                {"type":"qemu","vmid":100,"name":"dc01","node":"pve1","status":win,"pool":"Contoso","tags":"prod;ad"},
                {"type":"lxc","vmid":101,"name":"web","node":"pve2","status":web},
                {"type":"qemu","vmid":102,"name":"nas","node":"pve1","status":"running"},
                {"type":"qemu","vmid":900,"name":"modello","node":"pve1","status":"stopped","template":1},
            ])
        };
        set("/cluster/resources?type=vm", 200, list("running", "running"));
        set("/cluster/status", 200, json!([{"type":"node","name":"pve1"},{"type":"cluster","name":"LAB"}]));
        set("/nodes/pve1/qemu/100/config", 200, json!({"ostype":"win10","agent":"1,fstrim_cloned_disks=1","net0":"virtio=BC:24:11:00:00:01,bridge=vmbr0","description":"nota\n"}));
        set("/nodes/pve1/qemu/100/agent/network-get-interfaces", 200, json!({"result":[
            {"name":"Loopback","ip-addresses":[{"ip-address":"127.0.0.1","ip-address-type":"ipv4"}]},
            {"name":"VPN","hardware-address":"00:ff:00:00:00:09","ip-addresses":[{"ip-address":"192.168.9.9","ip-address-type":"ipv4"}]},
            {"name":"Ethernet","hardware-address":"bc:24:11:00:00:01","ip-addresses":[{"ip-address":"fe80::1","ip-address-type":"ipv6"},{"ip-address":"10.0.0.10","ip-address-type":"ipv4"}]},
        ]}));
        set("/nodes/pve1/qemu/100/agent/get-osinfo", 200, json!({"result":{"id":"mswindows","version":"Microsoft Windows Server 2019"}}));
        set("/nodes/pve1/qemu/100/agent/get-host-name", 200, json!({"result":{"host-name":"dc01.contoso.local"}}));
        set("/nodes/pve2/lxc/101/config", 200, json!({"ostype":"debian","hostname":"web","searchdomain":"contoso.local","net0":"name=eth0,ip=dhcp"}));
        set("/nodes/pve2/lxc/101/interfaces", 200, json!([{"name":"lo","inet":"127.0.0.1/8"},{"name":"eth0","inet":"10.0.0.11/24"}]));
        set("/nodes/pve1/qemu/102/config", 200, json!({"ostype":"l26","ipconfig0":"ip=10.0.0.12/24,gw=10.0.0.1"}));

        let mut src = VcenterSource { id: 3, url: server(routes.clone()), ..VcenterSource::new_of(SourceKind::Proxmox) };
        src.include_powered_off = true;
        let mut store = Store::default();
        store.vcenters.push(src.clone());
        // Password e token danno lo stesso risultato.
        let pw = fetch(&src, &login("omnix", "p&w")).unwrap();
        let inv = fetch(&src, &login("omnix!sync", "segreto")).unwrap();
        assert_eq!(format!("{:?}", pw.vms), format!("{:?}", inv.vms));
        assert_eq!(inv.warning, None);
        assert_eq!(apply(&mut store, &src, &inv.vms).added, 3);
        let get = |s: &Store, id: &str| s.connections.iter().find(|c| c.source == format!("vc:3:{id}")).cloned().unwrap();
        let dc = get(&store, "100");
        assert_eq!((dc.protocol, dc.host.as_str(), dc.group.as_str()), (Protocol::Rdp, "10.0.0.10", "Proxmox/LAB/Contoso"));
        let info = dc.vm.unwrap();
        assert_eq!(info.ips, ["10.0.0.10", "192.168.9.9"]);
        assert_eq!((info.dns_name.as_str(), info.fields["tags"].as_str(), info.fields["node"].as_str()), ("dc01.contoso.local", "ad, prod", "pve1"));
        let web = get(&store, "101");
        assert_eq!((web.protocol, web.host.as_str(), web.group.as_str()), (Protocol::Ssh, "10.0.0.11", "Proxmox/LAB"));
        assert_eq!(web.vm.unwrap().dns_name, "web.contoso.local");
        assert_eq!(get(&store, "102").host, "10.0.0.12");
        assert_eq!(store.folders["Proxmox"].icon, "proxmox");

        // VM spenta: l'agent non risponde, i dati noti restano. Nodo irraggiungibile: resta tutto,
        // anche se le VM spente non si importano.
        set("/cluster/resources?type=vm", 200, list("stopped", "unknown"));
        let inv = fetch(&src, &login("omnix!sync", "segreto")).unwrap();
        apply(&mut store, &src, &inv.vms);
        let dc = get(&store, "100").vm.unwrap();
        assert_eq!((dc.power_state.as_str(), dc.ip.as_str(), dc.dns_name.as_str(), dc.guest_os.as_str()), ("poweredOff", "10.0.0.10", "dc01.contoso.local", "Microsoft Windows Server 2019"));
        src.include_powered_off = false;
        apply(&mut store, &src, &inv.vms);
        assert!(!store.connections.iter().any(|c| c.source == "vc:3:100"));
        let web = get(&store, "101");
        assert_eq!((web.host.as_str(), web.vm.unwrap().power_state.as_str()), ("10.0.0.11", "poweredOn"));

        // Configurazione illeggibile su una VM Windows già nota: resta RDP; si avvisa dei permessi.
        src.include_powered_off = true;
        set("/cluster/resources?type=vm", 200, list("running", "running"));
        apply(&mut store, &src, &fetch(&src, &login("omnix!sync", "segreto")).unwrap().vms);
        set("/nodes/pve1/qemu/100/config", 403, Value::Null);
        let inv = fetch(&src, &login("omnix!sync", "segreto")).unwrap();
        assert!(inv.warning.is_some());
        apply(&mut store, &src, &inv.vms);
        let dc = get(&store, "100");
        assert_eq!((dc.protocol, dc.host.as_str()), (Protocol::Rdp, "10.0.0.10"));

        // Errori: elenco vuoto (permessi), credenziali errate, secondo fattore.
        set("/cluster/resources?type=vm", 200, json!([]));
        assert!(fetch(&src, &login("omnix!sync", "segreto")).err().unwrap().contains("PVEAuditor"));
        assert!(fetch(&src, &login("omnix", "sbagliata")).is_err());
        assert!(fetch(&src, &login("due", "p&w")).err().unwrap().contains("due@pve!"));
    }

    /// Prova reale: OMNIX_PVE_URL, OMNIX_PVE_USER (anche "utente@realm!token"), OMNIX_PVE_PASSWORD.
    /// cargo test -p omnix-core live_proxmox -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_proxmox() {
        let env = |k: &str| std::env::var(k).expect(k);
        let src = VcenterSource { url: env("OMNIX_PVE_URL"), ignore_cert: true, ..VcenterSource::new_of(SourceKind::Proxmox) };
        let t = std::time::Instant::now();
        let r = Resolved { username: env("OMNIX_PVE_USER"), domain: String::new(), password: Some(env("OMNIX_PVE_PASSWORD")) };
        let inv = fetch(&src, &r).unwrap();
        println!("{} VM in {:?}, avviso: {:?}", inv.vms.len(), t.elapsed(), inv.warning);
        for v in &inv.vms {
            println!("{} {} {} {:?} {} | {} | {:?}", v.uuid, v.name, v.power_state, v.partial, v.host_name, v.guest_os, v.ips);
        }
    }
}
