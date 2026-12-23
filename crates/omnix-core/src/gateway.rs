//! Gateway SSH (jump host / bastion): le connessioni che non si raggiungono direttamente
//! passano da uno o più server SSH.
//!
//! - SSH: `ssh -F <conf> -J omnix-gw-<id> utente@destinazione` (ProxyJump di OpenSSH).
//! - RDP e VNC: tunnel `ssh -N -L 127.0.0.1:<porta locale>:<destinazione>:<porta>` in
//!   background; la sessione si collega alla porta locale.
//!
//! I gateway vengono scritti in un file di configurazione di OpenSSH generato (solo host, porta,
//! utente, chiave, catena: mai password), che include poi `~/.ssh/config` dell'utente. Le password
//! dei salti le fornisce l'askpass di Omnix (`OMNIX_ASKPASS_HOPS`), lette al volo dal Credential
//! Manager / Portachiavi o da 1Password.
//!
//! Condiviso da Windows e macOS: qui il modello, il file di configurazione, l'askpass dei salti e
//! il tunnel; l'avvio di ssh (percorso, finestra nascosta) lo decide l'applicazione.

use std::io::Read;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::creds::CredSource;
use crate::store::{Gateway, Store};

/// Nome con cui il gateway compare nel file di configurazione.
pub fn alias(id: u64) -> String {
    format!("omnix-gw-{id}")
}

/// Un salto della catena, per l'askpass: host, alias e da dove prendere la password
/// ('T' = Credential Manager, 'O' = riferimento 1Password, '-' = da chiedere).
#[derive(Clone, Debug)]
pub struct Hop {
    pub user: String,
    pub host: String,
    pub alias: String,
    pub kind: char,
    pub value: String,
}

/// Tutto quello che serve per passare dal gateway di una connessione.
#[derive(Clone, Debug)]
pub struct Spec {
    /// Percorso leggibile, es. "bastion-01" o "dmz › bastion-01".
    pub label: String,
    /// Alias del gateway a cui è collegata la destinazione.
    pub alias: String,
    conf: String,
    hops: Vec<Hop>,
    /// Chiavi pubbliche di 1Password usate dai salti: i file `.pub` si scrivono con la
    /// configurazione.
    keys: Vec<String>,
}

/// Utente con cui si accede al gateway: il suo, altrimenti quello del profilo credenziali.
fn gateway_user(store: &Store, g: &Gateway) -> String {
    if !g.username.trim().is_empty() {
        return g.username.trim().to_string();
    }
    store.credential(g.credential).map(|c| c.username.trim().to_string()).unwrap_or_default()
}

/// Da dove arriva la password del gateway.
fn password_source(store: &Store, g: &Gateway) -> (char, String) {
    if let Some(c) = store.credential(g.credential) {
        return match c.source {
            CredSource::OnePassword if c.is_ssh_key() => ('-', String::new()),
            CredSource::OnePassword => ('O', c.askpass_op_ref()),
            CredSource::Local if c.has_local_password() => ('T', c.target()),
            CredSource::Local => ('-', String::new()),
        };
    }
    if g.has_password() {
        ('T', g.target())
    } else {
        ('-', String::new())
    }
}

/// Un salto della catena per un client SSH integrato (iPad): dove collegarsi e con cosa.
#[derive(Clone, Debug)]
pub struct HopCred {
    pub id: u64,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Password salvata (profilo o gateway); None = da chiedere o chiave.
    pub password: Option<String>,
    pub identity_file: String,
}

/// Catena dei gateway da attraversare per `id`, dal primo a cui collegarsi all'ultimo.
pub fn chain_creds(store: &Store, id: u64) -> Result<Vec<HopCred>, String> {
    let mut out = Vec::new();
    let mut cur = id;
    while cur != 0 {
        if out.iter().any(|h: &HopCred| h.id == cur) || out.len() >= 8 {
            return Err(t!("La catena di gateway SSH torna su se stessa: controlla «Passa da».", "The SSH gateway chain loops back on itself: check \"Go through\".").into());
        }
        let g = store.gateway(cur).ok_or_else(|| t!("Il gateway SSH della connessione non esiste più: sceglierne un altro.", "The connection's SSH gateway no longer exists: choose another one.").to_string())?;
        let password = match store.credential(g.credential) {
            Some(c) => c.resolve(true).ok().and_then(|r| r.password).filter(|p| !p.is_empty()),
            None => g.password().filter(|p| !p.is_empty()),
        };
        out.push(HopCred {
            id: g.id,
            name: g.name.clone(),
            host: g.host.trim().to_string(),
            port: g.effective_port(),
            user: gateway_user(store, g),
            password,
            identity_file: g.identity_file.trim().to_string(),
        });
        cur = g.via;
    }
    out.reverse();
    Ok(out)
}

/// Configurazione per il gateway `id` (None se 0). Errore se manca o se la catena è un anello.
pub fn spec_for(store: &Store, id: u64) -> Result<Option<Spec>, String> {
    if id == 0 {
        return Ok(None);
    }
    let mut chain: Vec<&Gateway> = Vec::new();
    let mut cur = id;
    while cur != 0 {
        if chain.iter().any(|g| g.id == cur) || chain.len() >= 8 {
            return Err(t!("La catena di gateway SSH torna su se stessa: controlla «Passa da».", "The SSH gateway chain loops back on itself: check \"Go through\".").into());
        }
        let Some(g) = store.gateway(cur) else {
            return Err(t!("Il gateway SSH della connessione non esiste più: sceglierne un altro.", "The connection's SSH gateway no longer exists: choose another one.").into());
        };
        if g.host.trim().is_empty() {
            return Err(tf!("Il gateway SSH «{}» non ha un host.", "The SSH gateway \"{}\" has no host.", g.name));
        }
        chain.push(g);
        cur = g.via;
    }
    let mut conf = String::from("# Generato da Omnix: gateway SSH (nessuna password in questo file).\n");
    let mut hops = Vec::new();
    let mut keys = Vec::new();
    for g in &chain {
        conf.push_str(&format!("Host {}\n  HostName {}\n  Port {}\n", alias(g.id), g.host.trim(), g.effective_port()));
        let user = gateway_user(store, g);
        if !user.is_empty() {
            conf.push_str(&format!("  User {user}\n"));
        }
        if !g.identity_file.trim().is_empty() {
            conf.push_str(&format!("  IdentityFile \"{}\"\n", g.identity_file.trim().replace('\\', "/")));
        } else if let Some(key) = store.credential(g.credential).filter(|c| c.is_ssh_key()).and_then(|c| crate::sshagent::normalize_public_key(&c.op_public_key)) {
            // Chiave SSH di 1Password: firma l'agent dell'app.
            let p = crate::sshagent::public_key_path(&key).display().to_string().replace('\\', "/");
            conf.push_str(&format!("  IdentityFile \"{p}\"\n  IdentitiesOnly yes\n  IdentityAgent \"{}\"\n", crate::sshagent::identity_agent()));
            keys.push(key);
        }
        if g.via != 0 {
            conf.push_str(&format!("  ProxyJump {}\n", alias(g.via)));
        }
        conf.push_str("  ServerAliveInterval 30\n");
        let (kind, value) = password_source(store, g);
        hops.push(Hop { user: user.to_lowercase(), host: g.host.trim().to_lowercase(), alias: alias(g.id), kind, value });
    }
    // Il resto della configurazione dell'utente (chiavi, opzioni per host) resta valido.
    {
        let user_conf = crate::platform::home().join(".ssh").join("config");
        if user_conf.exists() {
            conf.push_str(&format!("Match all\n  Include \"{}\"\n", user_conf.display().to_string().replace('\\', "/")));
        }
    }
    let label = chain.iter().rev().map(|g| g.name.as_str()).collect::<Vec<_>>().join(" › ");
    Ok(Some(Spec { label, alias: alias(id), conf, hops, keys }))
}

impl Spec {
    /// Scrive il file di configurazione e restituisce il percorso da passare a `-F`, senza
    /// spazi (OpenSSH lo ripete senza virgolette nel ProxyCommand dei salti).
    pub fn write_conf(&self) -> Result<String, String> {
        let mut dir = Store::local_dir().join("ssh");
        // Fuori da Windows non c'è il percorso corto: se la cartella ha spazi ("Application
        // Support") si usa la cartella temporanea dell'utente, che non ne ha.
        if !cfg!(windows) && dir.to_string_lossy().contains(' ') {
            dir = std::env::temp_dir().join("omnix-ssh");
        }
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        for k in &self.keys {
            crate::sshagent::write_public_key(k)?;
        }
        let p = dir.join(format!("{}.conf", self.alias));
        std::fs::write(&p, &self.conf).map_err(|e| tf!("Impossibile scrivere {}: {e}", "Could not write {}: {e}", p.display()))?;
        Ok(crate::platform::short_path(&p).replace('\\', "/"))
    }

    /// Valore di `OMNIX_ASKPASS_HOPS`: una riga per salto (utente, host, alias, tipo, riferimento).
    pub fn hops_env(&self) -> String {
        self.hops.iter().map(|h| format!("{}\t{}\t{}\t{}\t{}", h.user, h.host, h.alias, h.kind, h.value)).collect::<Vec<_>>().join("\n")
    }

    /// Chiavi SSH di 1Password usate dai salti.
    pub fn agent_keys(&self) -> &[String] {
        &self.keys
    }

    /// Almeno un salto ha una password salvata.
    pub fn has_saved_passwords(&self) -> bool {
        self.hops.iter().any(|h| h.kind != '-')
    }
}

// ------------------------------------------------------------------ askpass dei salti

/// Risposta dell'askpass a una richiesta di password di un gateway (variabili
/// `OMNIX_ASKPASS_HOPS` e `OMNIX_ASKPASS_NONCE`). None = la richiesta non è di un gateway;
/// Some(None) = password da chiedere all'utente (nessuna salvata, o quella salvata è stata
/// rifiutata); Some(Some(p)) = password salvata.
pub fn hop_password(prompt: &str) -> Option<Option<String>> {
    let lower = prompt.to_lowercase();
    let hops = std::env::var("OMNIX_ASKPASS_HOPS").unwrap_or_default();
    if hops.is_empty() || !lower.contains("password") {
        return None;
    }
    let nonce = std::env::var("OMNIX_ASKPASS_NONCE").unwrap_or_default();
    for (i, line) in hops.lines().enumerate() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 5 {
            continue;
        }
        let (user, host, alias, kind, value) = (parts[0], parts[1], parts[2], parts[3], parts[4]);
        // "utente@host's password:" (ssh scrive l'host reale); con l'utente si distinguono due
        // gateway sullo stesso host.
        let hit = |h: &str| if user.is_empty() { lower.contains(&format!("@{h}'s")) } else { lower.contains(&format!("{user}@{h}'s")) };
        if !(hit(host) || hit(alias)) {
            continue;
        }
        let marker = std::env::temp_dir().join(format!("omnix-askpass-{nonce}-h{i}"));
        if kind == "-" || marker.exists() {
            let _ = std::fs::remove_file(&marker);
            return Some(None);
        }
        let _ = std::fs::write(&marker, b"");
        let saved = if kind == "O" {
            let (mode, r) = crate::onepass::untag_ref(value);
            crate::onepass::with_access(mode, || crate::creds::op_read(r).ok())
        } else {
            crate::store::cred_read(value)
        };
        return Some(saved);
    }
    None
}

// ------------------------------------------------------------------ tunnel per RDP e VNC

static NONCE: AtomicU32 = AtomicU32::new(1);

/// Variabili d'ambiente per ssh lanciato da Omnix con un gateway: l'askpass è l'eseguibile
/// dell'app (`askpass`), che risponde con [`hop_password`].
pub fn askpass_env(spec: &Spec, askpass: &Path) -> Vec<(&'static str, String)> {
    let nonce = format!("gw-{}-{}", std::process::id(), NONCE.fetch_add(1, Ordering::Relaxed));
    vec![
        ("SSH_ASKPASS", askpass.display().to_string()),
        ("SSH_ASKPASS_REQUIRE", "force".into()),
        ("OMNIX_ASKPASS_HOPS", spec.hops_env()),
        ("OMNIX_ASKPASS_NONCE", nonce),
    ]
}

/// Tunnel `ssh -L` attivo; chiuso (processo terminato) quando viene rilasciato.
pub struct Tunnel {
    child: Child,
    pub port: u16,
}

impl Tunnel {
    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Apre il tunnel verso `host:port` passando dal gateway e aspetta che la porta locale
/// risponda (la password può essere chiesta all'utente: fino a 2 minuti). Bloccante: da usare
/// in un thread. `cmd` è il comando ssh già preparato dall'applicazione (percorso, ambiente,
/// finestra nascosta); `on_spawn` riceve il processo appena avviato.
pub fn open_tunnel_with(spec: &Spec, host: &str, port: u16, mut cmd: Command, on_spawn: impl FnOnce(&Child)) -> Result<Tunnel, String> {
    let conf = spec.write_conf()?;
    let lport = TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).map_err(|e| e.to_string())?;
    let target = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
    cmd.args(["-F", &conf, "-N", "-L", &format!("127.0.0.1:{lport}:{target}:{port}")])
        .args(["-o", "ExitOnForwardFailure=yes", "-o", "ServerAliveInterval=30", "-o", "ConnectTimeout=20"])
        .arg(&spec.alias)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| tf!("Impossibile avviare ssh per il tunnel: {e}", "Could not start ssh for the tunnel: {e}"))?;
    on_spawn(&child);
    // stderr letto a parte (non deve riempirsi): serve per il messaggio d'errore.
    let err = Arc::new(Mutex::new(String::new()));
    if let Some(mut se) = child.stderr.take() {
        let err = err.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 1024];
            while let Ok(n) = se.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if let Ok(mut e) = err.lock() {
                    if e.len() < 16 * 1024 {
                        e.push_str(&String::from_utf8_lossy(&buf[..n]));
                    }
                }
            }
        });
    }
    let addr = SocketAddr::from(([127, 0, 0, 1], lport));
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if let Ok(Some(_)) = child.try_wait() {
            std::thread::sleep(Duration::from_millis(150));
            let text = err.lock().map(|e| e.clone()).unwrap_or_default();
            return Err(ssh_error(&text, &spec.label));
        }
        if TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok() {
            return Ok(Tunnel { child, port: lport });
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            return Err(tf!("Il gateway SSH «{}» non ha aperto il tunnel entro 2 minuti.", "The SSH gateway \"{}\" did not open the tunnel within 2 minutes.", spec.label));
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// Messaggio leggibile dall'output di ssh.
pub fn ssh_error(stderr: &str, label: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with("Warning: Permanently added"))
        .collect();
    let last = lines.last().copied().unwrap_or("");
    let low = stderr.to_lowercase();
    let why = if low.contains("permission denied") {
        t!("accesso rifiutato (utente, password o chiave)", "access denied (username, password or key)").to_string()
    } else if low.contains("could not resolve hostname") {
        t!("nome host non trovato", "host name not found").to_string()
    } else if low.contains("timed out") {
        t!("il server non risponde (timeout)", "the server does not respond (timeout)").to_string()
    } else if low.contains("connection refused") {
        t!("connessione rifiutata", "connection refused").to_string()
    } else if low.contains("host key verification failed") {
        t!("chiave dell'host non confermata", "host key not confirmed").to_string()
    } else if last.is_empty() {
        t!("ssh si è chiuso senza dire perché", "ssh exited without saying why").to_string()
    } else {
        last.to_string()
    };
    tf!("Tunnel SSH via «{label}» non riuscito: {why}.", "SSH tunnel via \"{label}\" failed: {why}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_and_conf() {
        let mut store = Store::default();
        store.gateways.push(Gateway { id: 1, name: "dmz".into(), host: "dmz.example".into(), port: 2222, username: "jump".into(), ..Default::default() });
        store.gateways.push(Gateway { id: 2, name: "bastion".into(), host: "Bastion.Example".into(), username: "ops".into(), via: 1, identity_file: r"C:\keys\id".into(), ..Default::default() });
        let s = spec_for(&store, 2).unwrap().unwrap();
        assert_eq!(s.label, "dmz › bastion");
        assert_eq!(s.alias, "omnix-gw-2");
        assert!(s.conf.contains("Host omnix-gw-2\n  HostName Bastion.Example\n  Port 22\n  User ops\n  IdentityFile \"C:/keys/id\"\n  ProxyJump omnix-gw-1\n"));
        assert!(s.conf.contains("Host omnix-gw-1\n  HostName dmz.example\n  Port 2222\n  User jump\n"));
        assert!(!s.conf.lines().any(|l| l.trim_start().to_lowercase().starts_with("password")));
        assert!(s.hops_env().starts_with("ops\tbastion.example\tomnix-gw-2\t-\t"));
        assert!(spec_for(&store, 0).unwrap().is_none());
        assert!(spec_for(&store, 9).is_err());
        // Anello: 1 -> 2 -> 1.
        store.gateways[0].via = 2;
        assert!(spec_for(&store, 2).is_err());
    }

    #[test]
    fn onepassword_ssh_key_on_a_hop() {
        let mut store = Store::default();
        store.credentials.push(crate::creds::Credential {
            id: 5,
            name: "chiave".into(),
            username: "ops".into(),
            source: CredSource::OnePassword,
            op_ref: "op://v/i".into(),
            op_public_key: crate::sshagent::TEST_KEY.into(),
            ..Default::default()
        });
        store.gateways.push(Gateway { id: 1, name: "bastion".into(), host: "b.example".into(), credential: 5, ..Default::default() });
        let s = spec_for(&store, 1).unwrap().unwrap();
        assert!(s.conf.contains("  User ops\n  IdentityFile \"") && s.conf.contains("  IdentitiesOnly yes\n  IdentityAgent \""), "{}", s.conf);
        assert_eq!(s.agent_keys(), [crate::sshagent::TEST_KEY]);
        // Niente password da leggere in 1Password.
        assert!(!s.has_saved_passwords());
        // Con un file di chiave indicato nel gateway vale quello.
        store.gateways[0].identity_file = "C:/keys/id".into();
        let s = spec_for(&store, 1).unwrap().unwrap();
        assert!(s.conf.contains("IdentityFile \"C:/keys/id\"") && !s.conf.contains("IdentitiesOnly") && s.agent_keys().is_empty());
    }

    #[test]
    fn errors() {
        assert!(ssh_error("ssh: Could not resolve hostname x: No such host is known.\r\n", "g").contains("non trovato") || ssh_error("ssh: Could not resolve hostname x", "g").contains("not found"));
        assert!(ssh_error("jump@h: Permission denied (publickey,password).", "g").contains("g"));
    }
}
