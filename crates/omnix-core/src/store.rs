//! Modello delle connessioni, persistenza JSON e password nel Windows Credential Manager.
//!
//! Il file connections.json non contiene mai password: queste stanno nel Credential
//! Manager (protette da DPAPI con le credenziali dell'utente Windows), con target
//! `Omnix:<id>`.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;


#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    #[default]
    Rdp,
    Ssh,
    Vnc,
    /// Terminale locale: una shell di questo PC (PowerShell, cmd, WSL…) in una scheda.
    Local,
}

impl Protocol {
    /// Ordine nelle tendine.
    pub const ALL: [Protocol; 4] = [Protocol::Rdp, Protocol::Ssh, Protocol::Vnc, Protocol::Local];

    pub fn default_port(self) -> u16 {
        match self {
            Protocol::Rdp => 3389,
            Protocol::Ssh => 22,
            Protocol::Vnc => 5900,
            Protocol::Local => 0,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Protocol::Rdp => "RDP",
            Protocol::Ssh => "SSH",
            Protocol::Vnc => "VNC",
            Protocol::Local => t!("Locale", "Local"),
        }
    }
    /// Si collega a un altro computer (host, porta, credenziali, gateway)?
    pub fn is_remote(self) -> bool {
        self != Protocol::Local
    }
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&p| p == self).unwrap_or(0)
    }
    pub fn from_index(i: usize) -> Protocol {
        Self::ALL.get(i).copied().unwrap_or(Protocol::Rdp)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Connection {
    pub id: u64,
    pub name: String,
    /// Cartella nell'albero; sottocartelle separate da '/'.
    pub group: String,
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    pub username: String,
    /// Solo RDP.
    pub domain: String,
    /// Solo RDP: host del Remote Desktop Gateway (vuoto = nessuno).
    pub gateway: String,
    /// Descrizione leggibile mostrata accanto al nome (es. "Datacenter Milano"). La
    /// sincronizzazione vCenter non la tocca.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Gateway SSH da cui passare (0 = collegamento diretto).
    #[serde(skip_serializing_if = "is_zero")]
    pub ssh_gateway: u64,
    /// MAC address per Accendi (Wake-on-LAN), es. "00:11:22:AA:BB:CC" (vuoto = non noto).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mac: String,
    /// Solo RDP: sessione console/admin.
    pub admin: bool,
    /// Solo RDP: redireziona i dischi locali.
    pub redirect_drives: bool,
    /// Solo RDP: redireziona gli appunti (default sì).
    pub redirect_clipboard: bool,
    /// Solo RDP: programma da avviare all'accesso al posto del desktop (es. "mmc.exe dsa.msc");
    /// chiudendolo la sessione termina.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub start_program: String,
    /// Solo RDP: cartella di lavoro del programma all'avvio.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub start_dir: String,
    /// Solo RDP: risoluzione e scala (predefinite: seguono la scheda e lo schermo).
    #[serde(skip_serializing_if = "crate::rdpview::RdpView::is_default")]
    pub rdp_view: crate::rdpview::RdpView,
    /// Solo VNC: colori ridotti (16 bit) per avere meno dati da trasferire.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub vnc_fast: bool,
    /// Solo SSH: file della chiave privata (-i).
    pub identity_file: String,
    /// Solo SSH: argomenti aggiuntivi per ssh.exe.
    pub extra_args: String,
    /// Solo SSH: programma che apre la sessione nel terminale integrato.
    #[serde(skip_serializing_if = "Launcher::is_default")]
    pub launcher: Launcher,
    /// Solo terminale locale: shell da avviare. La cartella di partenza è `start_dir`, i comandi
    /// iniziali `post_commands`; `launch` è la distribuzione (WSL) o la riga di comando
    /// (personalizzata).
    #[serde(skip_serializing_if = "LocalShell::is_default")]
    pub shell: LocalShell,
    /// herdr: nome della sessione (facoltativo); personalizzato: modello del comando.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub launch: String,
    /// Solo SSH: comandi digitati nel terminale dopo il collegamento, uno per riga.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub post_commands: String,
    /// Solo SSH (ssh.exe): sessione persistente sul server (tmux, screen o herdr). Se la connessione
    /// cade ci si riaggancia alla stessa sessione, come con RDP; se il programma manca si apre
    /// la shell normale.
    #[serde(skip_serializing_if = "Persist::is_none")]
    pub persist: Persist,
    /// Vecchio campo "tmux": true (versione di prova), letto e convertito in `persist`.
    #[serde(rename = "tmux", skip_serializing)]
    pub tmux_legacy: bool,
    pub notes: String,
    /// Profilo credenziali (0 = utente/password propri della connessione).
    pub credential: u64,
    /// Credenziale scelta a mano (profilo o utente/password propri): le regole non la
    /// toccano. false = "Automatica": decide la prima regola che corrisponde, altrimenti
    /// `credential`.
    pub credential_manual: bool,
    /// Solo VM di vCenter: host scelto o scritto a mano, la sincronizzazione non lo cambia.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub host_manual: bool,
    /// Origine della connessione, es. "vc:<id sorgente>:<instance uuid>" (vuoto = manuale).
    pub source: String,
    /// Dati della VM se importata da vCenter.
    pub vm: Option<crate::vcenter::VmInfo>,
    /// Ultimo utilizzo (secondi Unix), per i "recenti" della ricerca rapida.
    pub last_used: u64,
    /// Colore personalizzato (chiave di `look::COLORS`; vuoto = quello della cartella).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub color: String,
    /// Icona personalizzata (chiave di `look::ICONS`; vuoto = icona del protocollo).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// Nei Preferiti (sezione in cima al pannello). Solo un segno: la connessione resta dov'è.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub favorite: bool,
    /// Aspetto del terminale specifico della connessione (vuoto = impostazioni globali).
    #[serde(skip_serializing_if = "crate::termstyle::TermOverride::is_empty")]
    pub term: crate::termstyle::TermOverride,
    /// Elemento 1Password con le credenziali di questa connessione.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub op_link: Option<crate::onepass::OpLink>,
}

/// Programma sul server che tiene viva la sessione SSH tra una connessione e l'altra.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Persist {
    #[default]
    None,
    Tmux,
    Screen,
    Herdr,
}

impl Persist {
    pub const ALL: [Persist; 4] = [Persist::None, Persist::Tmux, Persist::Screen, Persist::Herdr];
    pub fn label(self) -> &'static str {
        match self {
            Persist::None => t!("No", "No"),
            Persist::Tmux => "tmux",
            Persist::Screen => "screen",
            Persist::Herdr => "herdr",
        }
    }
    /// Nome del programma (per i messaggi).
    pub fn tool(self) -> &'static str {
        match self {
            Persist::None => "",
            Persist::Tmux => "tmux",
            Persist::Screen => "screen",
            Persist::Herdr => "herdr",
        }
    }
    pub fn is_none(&self) -> bool {
        *self == Persist::None
    }
}

/// Con che cosa si apre una connessione SSH nel terminale integrato.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Launcher {
    /// ssh.exe di Windows (OpenSSH).
    #[default]
    Ssh,
    /// `herdr --remote ssh://utente@host`: interfaccia herdr locale, server herdr remoto.
    Herdr,
    /// Comando a piacere con segnaposto ({target}, {host}, {user}, {port}, {ssh}, {sshargs}…).
    Custom,
}

impl Launcher {
    pub const ALL: [Launcher; 3] = [Launcher::Ssh, Launcher::Herdr, Launcher::Custom];
    pub fn label(self) -> &'static str {
        match self {
            Launcher::Ssh => "OpenSSH (ssh.exe)",
            Launcher::Herdr => t!("herdr remoto (herdr --remote)", "Remote herdr (herdr --remote)"),
            Launcher::Custom => t!("Comando personalizzato", "Custom command"),
        }
    }
    /// Nome breve del programma, per i messaggi.
    pub fn program(self) -> &'static str {
        match self {
            Launcher::Ssh => "ssh",
            Launcher::Herdr => "herdr",
            Launcher::Custom => t!("il comando", "the command"),
        }
    }
    fn is_default(&self) -> bool {
        *self == Launcher::Ssh
    }
}

/// Shell di un terminale locale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LocalShell {
    /// Windows PowerShell 5 (sempre presente).
    #[default]
    PowerShell,
    /// PowerShell 7 (pwsh.exe).
    Pwsh,
    /// Prompt dei comandi.
    Cmd,
    /// Linux con WSL (wsl.exe).
    Wsl,
    /// Riga di comando a scelta (`launch`).
    Custom,
}

impl LocalShell {
    pub const ALL: [LocalShell; 5] = [LocalShell::PowerShell, LocalShell::Pwsh, LocalShell::Cmd, LocalShell::Wsl, LocalShell::Custom];
    pub fn label(self) -> &'static str {
        match self {
            LocalShell::PowerShell => "Windows PowerShell",
            LocalShell::Pwsh => "PowerShell 7 (pwsh)",
            LocalShell::Cmd => t!("Prompt dei comandi (cmd)", "Command Prompt (cmd)"),
            LocalShell::Wsl => "WSL (Linux)",
            LocalShell::Custom => t!("Comando personalizzato", "Custom command"),
        }
    }
    fn is_default(&self) -> bool {
        *self == LocalShell::PowerShell
    }
}

impl Connection {
    /// Connessione al volo dal testo scritto dall'utente: "utente@host" (SSH), "host" (RDP),
    /// "ssh host", "rdp host", "vnc host" o "vnc://host", con ":porta" facoltativa.
    /// L'utente scritto vale (credenziale manuale); senza utente decidono le regole.
    pub fn quick(text: &str) -> Option<Connection> {
        let t = text.trim();
        let (proto, rest) = if let Some(r) = t.strip_prefix("ssh ").or_else(|| t.strip_prefix("ssh://")) {
            (Protocol::Ssh, r.trim())
        } else if let Some(r) = t.strip_prefix("rdp ").or_else(|| t.strip_prefix("rdp://")) {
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
        if host.is_empty() || host.contains(char::is_whitespace) {
            return None;
        }
        c.host = host;
        c.port = port;
        c.credential_manual = !user.is_empty();
        c.username = user;
        Some(c)
    }

    pub fn new(protocol: Protocol) -> Self {
        let mut c = Connection {
            protocol,
            port: protocol.default_port(),
            redirect_clipboard: true,
            ..Default::default()
        };
        if protocol == Protocol::Local && crate::platform::pwsh_path().is_some() {
            c.shell = LocalShell::Pwsh;
        }
        c
    }

    pub fn effective_port(&self) -> u16 {
        if self.port == 0 {
            self.protocol.default_port()
        } else {
            self.port
        }
    }

    /// Importata da vCenter: nome, cartella, protocollo e host li decide la sincronizzazione.
    pub fn is_synced(&self) -> bool {
        self.source.starts_with("vc:")
    }

    /// Indirizzo da mostrare: "host:porta", oppure la shell per un terminale locale.
    pub fn address(&self) -> String {
        if self.protocol == Protocol::Local {
            return self.shell.label().to_string();
        }
        format!("{}:{}", self.host, self.effective_port())
    }

    pub fn display_name(&self) -> String {
        if self.name.trim().is_empty() {
            if self.protocol == Protocol::Local {
                return t!("Terminale locale", "Local terminal").to_string();
            }
            self.host.clone()
        } else {
            self.name.clone()
        }
    }

    fn cred_target(&self) -> String {
        format!("omnix:{}", self.id)
    }

    pub fn password(&self) -> Option<String> {
        cred_read(&self.cred_target())
    }

    /// Password salvata, senza leggerla.
    pub fn has_password(&self) -> bool {
        cred_exists(&self.cred_target())
    }

    pub fn set_password(&self, pw: Option<&str>) {
        match pw {
            Some(p) if !p.is_empty() => cred_write(&self.cred_target(), &self.username, p),
            _ => cred_delete(&self.cred_target()),
        }
    }

    pub fn cred_target_name(&self) -> String {
        self.cred_target()
    }
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

/// Gateway SSH (jump host): server SSH da cui passare per raggiungere reti non dirette.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Gateway {
    pub id: u64,
    pub name: String,
    pub host: String,
    /// 0 = 22.
    pub port: u16,
    pub username: String,
    /// Profilo di credenziali (0 = utente e password propri).
    pub credential: u64,
    /// File della chiave privata (vuoto = chiavi predefinite / ssh-agent).
    pub identity_file: String,
    /// Gateway da cui passare per raggiungere questo (0 = diretto).
    pub via: u64,
}

impl Gateway {
    pub fn effective_port(&self) -> u16 {
        if self.port == 0 { 22 } else { self.port }
    }
    pub fn target(&self) -> String {
        format!("omnix:gw:{}", self.id)
    }
    pub fn password(&self) -> Option<String> {
        cred_read(&self.target())
    }
    /// Password salvata, senza leggerla.
    pub fn has_password(&self) -> bool {
        cred_exists(&self.target())
    }
    pub fn set_password(&self, pw: Option<&str>) {
        match pw {
            Some(p) if !p.is_empty() => cred_write(&self.target(), &self.username, p),
            _ => cred_delete(&self.target()),
        }
    }
    /// "utente@host:porta".
    pub fn address(&self) -> String {
        let user = if self.username.trim().is_empty() { String::new() } else { format!("{}@", self.username.trim()) };
        let port = if self.effective_port() == 22 { String::new() } else { format!(":{}", self.effective_port()) };
        format!("{user}{}{port}", self.host.trim())
    }
}

/// Connessione di uno spazio di lavoro.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct WorkspaceItem {
    pub conn: u64,
    /// Aperta in una finestra separata: posizione e dimensione (x, y, larghezza, altezza) in pixel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<[i32; 4]>,
}

/// Spazio di lavoro: connessioni da aprire tutte insieme.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Workspace {
    pub id: u64,
    pub name: String,
    pub items: Vec<WorkspaceItem>,
    /// Connessione della scheda attiva (0 = nessuna).
    pub active: u64,
    pub last_used: u64,
    /// Compare anche nei Preferiti.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub favorite: bool,
    /// Cartella nella sezione Spazi di lavoro ("" = radice, "A/B" = sottocartella).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub folder: String,
}

#[derive(Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Store {
    pub next_id: u64,
    pub connections: Vec<Connection>,
    pub credentials: Vec<crate::creds::Credential>,
    pub vcenters: Vec<crate::vcenter::VcenterSource>,
    pub ui: UiState,
    /// Aspetto predefinito dei terminali.
    pub terminal: crate::termstyle::TermStyle,
    /// Colore e icona delle cartelle (chiave: percorso "a/b").
    pub folders: std::collections::BTreeMap<String, crate::look::FolderStyle>,
    /// Regole automatiche (credenziale, colore, icona), in ordine di priorità.
    pub rules: Vec<crate::rules::Rule>,
    /// Accesso a 1Password (app desktop o Service Account) e vault da indicizzare.
    pub onepassword: crate::onepass::OpSettings,
    /// Spazi di lavoro.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<Workspace>,
    /// Gateway SSH.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gateways: Vec<Gateway>,
    /// Ordine scelto a mano nell'albero: per cartella ("" = radice) le voci nell'ordine voluto
    /// ("f:<nome cartella>" o "c:<id connessione>"). Le voci non elencate seguono in ordine
    /// alfabetico.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub order: std::collections::BTreeMap<String, Vec<String>>,
    /// Cartelle create a mano: restano anche vuote (le altre esistono finché contengono
    /// connessioni).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folder_list: Vec<String>,
    /// Cartelle del pannello Credenziali create a mano (restano anche vuote).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cred_folders: Vec<String>,
    /// Cartelle della sezione Spazi di lavoro create a mano (restano anche vuote).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ws_folders: Vec<String>,
    /// Colore e icona delle cartelle del pannello Credenziali (come `folders`).
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub cred_styles: crate::look::FolderStyles,
    /// Colore e icona delle cartelle della sezione Spazi di lavoro (come `folders`).
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub ws_styles: crate::look::FolderStyles,
    /// Ordine dei Preferiti ("c:<id>" connessione, "w:<id>" spazio di lavoro).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fav_order: Vec<String>,
    /// Comandi del menu delle connessioni (menu contestuale › Comandi), nell'ordine del menu.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<crate::commands::Command>,
    /// Versione dei dati, per le migrazioni una tantum.
    pub data_version: u32,
}

/// 1 = regole automatiche (prima: credenziali per dominio nelle sorgenti vCenter).
/// 2 = credenziali, gateway e spazi di lavoro si mostrano nell'ordine salvato (riordinabile):
///     una volta si mettono in ordine alfabetico, com'erano mostrati prima.
/// 4 = comandi delle connessioni: si aggiungono una volta quelli predefiniti.
const DATA_VERSION: u32 = 5;

/// Stato della finestra salvato tra un avvio e l'altro.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct UiState {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub maximized: bool,
    /// Larghezza del pannello connessioni a 96 DPI.
    pub sidebar: i32,
    /// Cartelle chiuse nell'albero.
    pub collapsed: Vec<String>,
    /// "system", "dark" o "light".
    pub theme: String,
    /// Pannello connessioni nascosto dall'utente.
    pub sidebar_hidden: bool,
    /// Con sessioni aperte il pannello si nasconde e compare dal bordo sinistro, sopra la sessione.
    pub nav_autohide: bool,
    /// Niente notifiche di fine comando / campanella.
    pub notify_off: bool,
    /// Ridotta a icona resta sulla barra delle applicazioni invece di andare solo
    /// nell'area di notifica.
    pub min_to_taskbar: bool,
    /// Niente riconnessione automatica delle sessioni RDP cadute.
    pub rdp_no_retry: bool,
    /// File trascinati su una sessione RDP: niente incolla automatico (solo negli appunti).
    pub rdp_drop_manual: bool,
    /// RDP: niente avviso "Impossibile verificare l'identità del computer remoto"
    /// (certificato autofirmato o host indicato per IP).
    pub rdp_no_server_check: bool,
    /// All'avvio si riaprono le sessioni aperte alla chiusura.
    pub reopen_last: bool,
    /// Sessioni aperte all'ultima chiusura di Omnix ("Ultima sessione").
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub last_session: Vec<WorkspaceItem>,
    pub last_active: u64,
    /// Lingua dell'interfaccia: "it", "en" oppure "" (come Windows).
    pub lang: String,
    /// Niente controllo automatico degli aggiornamenti.
    pub update_off: bool,
    /// Versione per cui l'utente ha risposto "No": non la si ripropone in automatico.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub update_skip: String,
    /// Colonne nascoste nella tabella della Dashboard cartella (chiavi, es. "user", "eos").
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub table_hidden: Vec<String>,
    /// Larghezze scelte a mano per le colonne della tabella (chiave -> pixel a 96 DPI).
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub table_widths: std::collections::BTreeMap<String, f32>,
}

/// Ultimo stato del file dati scritto o letto da noi (data di modifica, dimensione): serve a
/// riconoscere le modifiche arrivate da fuori (sincronizzazione Dropbox/Drive da un altro PC).
static LAST_DISK: std::sync::Mutex<Option<(std::time::SystemTime, u64)>> = std::sync::Mutex::new(None);
/// Cartella dati scelta non raggiungibile all'avvio: per questa volta si usano i dati locali.
static FORCE_LOCAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Impostazioni di questo PC (location.json in %APPDATA%\Omnix, mai sincronizzato).
#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
#[serde(default)]
struct Location {
    /// Cartella con connections.json scelta dall'utente (es. dentro Dropbox o Google Drive).
    #[serde(skip_serializing_if = "String::is_empty")]
    data_dir: String,
    /// Cartella dei backup giornalieri scelta dall'utente (es. dentro OneDrive).
    #[serde(skip_serializing_if = "String::is_empty")]
    backup_dir: String,
    /// Backup giornalieri da tenere (0 = `BACKUP_KEEP`).
    #[serde(skip_serializing_if = "is_zero_usize")]
    backup_keep: usize,
}

fn is_zero_usize(n: &usize) -> bool {
    *n == 0
}

/// Backup giornalieri tenuti se l'utente non sceglie un altro numero.
pub const BACKUP_KEEP: usize = 10;

/// Tiene solo gli ultimi `keep` backup con questo suffisso (i nomi con la data si ordinano
/// da soli; i backup degli altri PC nella stessa cartella non si toccano).
fn prune_backups(dir: &std::path::Path, suffix: &str, keep: usize) {
    let date_len = "connections-AAAA-MM-GG".len();
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|f| {
            f.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.starts_with("connections-") && n.len() == date_len + suffix.len() + ".json".len() && n.ends_with(&format!("{suffix}.json"))
            })
        })
        .collect();
    files.sort();
    while files.len() > keep {
        let _ = std::fs::remove_file(files.remove(0));
    }
}

impl Store {
    /// Cartella di Omnix sul PC (%APPDATA%\Omnix): posizione dei dati, cache e registri locali.
    pub fn local_dir() -> PathBuf {
        crate::platform::local_dir()
    }

    /// Modalità portable: connections.json accanto all'eseguibile.
    pub fn portable_path() -> Option<PathBuf> {
        let p = std::env::current_exe().ok()?.with_file_name("connections.json");
        p.exists().then_some(p)
    }

    fn read_location() -> Location {
        std::fs::read(Self::local_dir().join("location.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Scrive location.json (e lo toglie se non resta nessuna scelta).
    fn write_location(l: &Location) -> std::io::Result<()> {
        let f = Self::local_dir().join("location.json");
        if *l == Location::default() {
            return match std::fs::remove_file(f) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        std::fs::create_dir_all(Self::local_dir())?;
        std::fs::write(f, serde_json::to_vec_pretty(l)?)
    }

    /// Cartella dati scelta dall'utente (vuota = quella predefinita in %APPDATA%).
    pub fn custom_dir() -> Option<PathBuf> {
        Some(PathBuf::from(Self::read_location().data_dir.trim())).filter(|p| !p.as_os_str().is_empty())
    }

    /// Imposta (o, con None, toglie) la cartella dati scelta dall'utente.
    pub fn set_custom_dir(dir: Option<&std::path::Path>) -> std::io::Result<()> {
        let mut l = Self::read_location();
        l.data_dir = dir.map(|d| d.display().to_string()).unwrap_or_default();
        Self::write_location(&l)
    }

    /// Cartella dei backup scelta dall'utente (None = sottocartella "backup" accanto ai dati)
    /// e numero di backup giornalieri da tenere.
    pub fn backup_settings() -> (Option<PathBuf>, usize) {
        let l = Self::read_location();
        let dir = Some(PathBuf::from(l.backup_dir.trim())).filter(|p| !p.as_os_str().is_empty());
        (dir, if l.backup_keep == 0 { BACKUP_KEEP } else { l.backup_keep })
    }

    pub fn set_backup_settings(dir: Option<&std::path::Path>, keep: usize) -> std::io::Result<()> {
        let mut l = Self::read_location();
        l.backup_dir = dir.map(|d| d.display().to_string()).unwrap_or_default();
        l.backup_keep = if keep == BACKUP_KEEP { 0 } else { keep };
        Self::write_location(&l)
    }

    /// Cartella in cui finiscono i backup giornalieri.
    pub fn backup_dir() -> PathBuf {
        Self::backup_settings().0.unwrap_or_else(|| Self::path().parent().map(|d| d.join("backup")).unwrap_or_else(|| PathBuf::from("backup")))
    }

    /// Per questa sessione si usano i dati locali (cartella scelta non raggiungibile).
    pub fn use_local_for_session() {
        FORCE_LOCAL.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn default_path() -> PathBuf {
        Self::local_dir().join("connections.json")
    }

    pub fn path() -> PathBuf {
        // 1. accanto all'exe (portable); 2. cartella scelta dall'utente; 3. %APPDATA%\Omnix.
        if let Some(p) = Self::portable_path() {
            return p;
        }
        if !FORCE_LOCAL.load(std::sync::atomic::Ordering::SeqCst) {
            if let Some(d) = Self::custom_dir() {
                return d.join("connections.json");
            }
        }
        Self::default_path()
    }

    fn record_disk(p: &std::path::Path) {
        let m = std::fs::metadata(p).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
        *LAST_DISK.lock().unwrap() = m;
    }

    /// Il file dati è stato cambiato da fuori (es. sincronizzato da un altro PC)?
    pub fn changed_on_disk() -> bool {
        let Some(now) = std::fs::metadata(Self::path()).ok().and_then(|m| Some((m.modified().ok()?, m.len()))) else {
            return false;
        };
        *LAST_DISK.lock().unwrap() != Some(now)
    }

    /// Legge i dati; errore se il file c'è ma non si riesce a leggere (es. sincronizzazione in
    /// corso): meglio non partire vuoti e poi sovrascriverlo.
    pub fn load_checked() -> Result<Store, String> {
        let p = Self::path();
        let mut s: Store = match std::fs::read(&p) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", p.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Store::default(),
            Err(e) => return Err(format!("{}: {e}", p.display())),
        };
        Self::record_disk(&p);
        s.fixup();
        Ok(s)
    }

    pub fn load() -> Store {
        Self::load_checked().unwrap_or_default()
    }

    fn fixup(&mut self) {
        let s = self;
        let max = s
            .connections
            .iter()
            .map(|c| c.id)
            .chain(s.credentials.iter().map(|c| c.id))
            .chain(s.vcenters.iter().map(|v| v.id))
            .chain(s.rules.iter().map(|r| r.id))
            .max()
            .unwrap_or(0);
        if s.next_id <= max {
            s.next_id = max + 1;
        }
        for c in &mut s.connections {
            if std::mem::take(&mut c.tmux_legacy) && c.persist.is_none() {
                c.persist = Persist::Tmux;
            }
            // Elemento 1Password collegato salvato dal Mac (≤ 0.1.9) con credential_manual vero.
            if c.op_link.is_some() {
                c.credential_manual = false;
            }
        }
        let upgraded = s.upgrade();
        if s.vcenter_root_icons() || upgraded {
            let _ = s.save();
        }
    }

    /// Migrazioni dei dati salvati da versioni precedenti. Restituisce true se ha cambiato qualcosa.
    pub fn upgrade(&mut self) -> bool {
        if self.data_version >= DATA_VERSION {
            return false;
        }
        if self.data_version < 1 {
            self.migrate_domain_rules();
        }
        if self.data_version < 2 {
            self.credentials.sort_by_key(|c| c.name.to_lowercase());
            self.gateways.sort_by_key(|g| g.name.to_lowercase());
            self.workspaces.sort_by_key(|w| w.name.to_lowercase());
        }
        if self.data_version < 3 {
            self.migrate_op_access();
        }
        if self.data_version < 4 && self.commands.is_empty() {
            self.commands = crate::commands::defaults();
        }
        if self.data_version < 5 {
            self.migrate_vcenter_roots();
        }
        self.data_version = DATA_VERSION;
        true
    }

    /// Icona VMware sulle cartelle radice delle sorgenti vCenter/ESXi che non ne hanno una scelta
    /// a mano. Restituisce true se ha cambiato qualcosa.
    pub fn vcenter_root_icons(&mut self) -> bool {
        let mut changed = false;
        for v in &self.vcenters {
            changed |= v.apply_root_icon(&mut self.folders);
        }
        changed
    }

    /// Ogni sorgente vCenter/ESXi ha la sua cartella radice. Una radice vuota (prima voleva dire
    /// "VM direttamente nella radice") o già usata da una sorgente precedente diventa il nome
    /// della sorgente; le VM già importate si spostano subito nella nuova cartella.
    fn migrate_vcenter_roots(&mut self) {
        for i in 0..self.vcenters.len() {
            let old = if self.vcenters[i].root.trim().is_empty() { String::new() } else { self.vcenters[i].root_folder() };
            let clash = !old.is_empty() && crate::vcenter::root_taken(&self.vcenters[..i], u64::MAX, &old).is_some();
            if !old.is_empty() && !clash {
                continue;
            }
            self.vcenters[i].root = String::new();
            let mut root = self.vcenters[i].root_folder();
            let mut n = 2;
            while crate::vcenter::root_taken(&self.vcenters[..i], u64::MAX, &root).is_some() {
                root = format!("{} {n}", self.vcenters[i].root_folder());
                n += 1;
            }
            self.vcenters[i].root = root.clone();
            let prefix = format!("vc:{}:", self.vcenters[i].id);
            for c in self.connections.iter_mut().filter(|c| c.source.starts_with(&prefix)) {
                let rest = if old.is_empty() { Some(c.group.as_str()) } else { c.group.strip_prefix(&old).map(|r| r.trim_start_matches('/')) };
                if let Some(rest) = rest {
                    c.group = if rest.is_empty() { root.clone() } else { format!("{root}/{rest}") };
                }
            }
        }
    }

    /// "Usa l'app 1Password" dei profili diventa `op_access`; il token di Connect passa nella
    /// sua voce (Service Account e Connect ora si possono configurare entrambi).
    fn migrate_op_access(&mut self) {
        let mode = self.onepassword.mode;
        for c in self.credentials.iter_mut().filter(|c| c.op_desktop && mode != crate::onepass::OpMode::Desktop) {
            c.op_access = Some(crate::onepass::OpMode::Desktop);
        }
        crate::onepass::migrate_token(mode);
    }

    /// Le "credenziali automatiche per dominio" delle sorgenti vCenter diventano regole.
    /// Le connessioni importate tornano ad "Automatica" (decidono le regole); quelle create a
    /// mano diventano "scelte a mano", così si comportano esattamente come prima.
    fn migrate_domain_rules(&mut self) {
        use crate::rules::{Cond, Op, Rule};
        let many = self.vcenters.len() > 1;
        let mut new_rules = Vec::new();
        for v in &self.vcenters {
            let origin = |conds: &mut Vec<Cond>| {
                if many {
                    conds.push(Cond::new("origin", Op::Is, &v.name));
                }
            };
            let cred_name = |id: u64| self.credential(id).map(|c| c.name.clone()).unwrap_or_else(|| "profilo".into());
            for r in v.rules.iter().filter(|r| r.credential != 0) {
                let suffix = r.suffix.trim().trim_start_matches('.').to_string();
                if suffix.is_empty() {
                    continue;
                }
                let mut conds = Vec::new();
                origin(&mut conds);
                conds.push(Cond::new("domain", Op::Is, &suffix));
                new_rules.push(Rule { name: format!("{suffix} → {}", cred_name(r.credential)), conds, credential: r.credential, ..Default::default() });
            }
            for (id, proto, what) in [(v.windows_default, "RDP", "Altri Windows"), (v.linux_default, "SSH", "Linux e altri")] {
                if id == 0 {
                    continue;
                }
                let mut conds = Vec::new();
                origin(&mut conds);
                conds.push(Cond::new("protocol", Op::Is, proto));
                let suffix = if many { format!(" ({})", v.name) } else { String::new() };
                new_rules.push(Rule { name: format!("{what}{suffix} → {}", cred_name(id)), conds, credential: id, ..Default::default() });
            }
        }
        for mut r in new_rules {
            r.id = self.alloc_id();
            self.rules.push(r);
        }
        for v in self.vcenters.iter_mut() {
            v.rules.clear();
            v.windows_default = 0;
            v.linux_default = 0;
        }
        for c in self.connections.iter_mut().filter(|c| !c.credential_manual) {
            if c.source.is_empty() {
                c.credential_manual = true;
            } else {
                c.credential = 0;
            }
        }
    }

    /// Credenziale effettiva della connessione e regola che la fornisce.
    pub fn effective_credential(&self, c: &Connection) -> (u64, Option<&crate::rules::Rule>) {
        crate::rules::credential(&self.rules, c)
    }

    /// Credenziale effettiva della connessione e da dove viene. Ordine: elemento 1Password
    /// collegato, scelta a mano, regole, utente e password della connessione (None).
    pub fn credential_for(&self, c: &Connection) -> (Option<crate::creds::Credential>, String) {
        // Prima l'elemento 1Password collegato: le versioni Mac fino alla 0.1.9 lo salvavano
        // con credential_manual vero (e credenziale 0), che altrimenti lo nasconderebbe.
        if let Some(l) = &c.op_link {
            return (Some(l.credential()), t!("elemento 1Password collegato", "linked 1Password item").into());
        }
        if c.credential_manual {
            return (self.credential(c.credential).cloned(), String::new());
        }
        match self.effective_credential(c) {
            (id, Some(r)) => (self.credential(id).cloned(), tf!("regola «{}»", "rule \"{}\"", r.title())),
            (id, None) => (self.credential(id).cloned(), String::new()),
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path();
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Self::daily_backup(&p, false);
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, &p)?;
        Self::record_disk(&p);
        Ok(())
    }

    /// Prima del primo salvataggio di ogni giorno copia il file attuale nella cartella dei
    /// backup (`backup` accanto ai dati, o quella scelta dall'utente) come
    /// `connections-AAAA-MM-GG.json` e tiene solo gli ultimi. In una cartella scelta
    /// dall'utente (es. OneDrive, magari condivisa da più PC) il nome porta anche il PC:
    /// `connections-AAAA-MM-GG-PC.json`. Se quella cartella non è raggiungibile il backup va
    /// comunque nella cartella predefinita. Con `force` sostituisce quello di oggi.
    /// Restituisce il file scritto.
    pub fn daily_backup(p: &std::path::Path, force: bool) -> Option<PathBuf> {
        if !p.exists() {
            return None;
        }
        let (custom, keep) = Self::backup_settings();
        let default = p.parent()?.join("backup");
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let (y, m, d) = civil_from_days((secs / 86_400) as i64);
        let pc = std::env::var("COMPUTERNAME").unwrap_or_default().replace(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_', "");
        let mut targets: Vec<(PathBuf, String)> = Vec::new();
        if let Some(c) = custom {
            targets.push((c, if pc.is_empty() { String::new() } else { format!("-{pc}") }));
        }
        targets.push((default, String::new()));
        for (dir, suffix) in targets {
            let dest = dir.join(format!("connections-{y:04}-{m:02}-{d:02}{suffix}.json"));
            if dest.exists() && !force {
                return None;
            }
            if std::fs::create_dir_all(&dir).is_err() || std::fs::copy(p, &dest).is_err() {
                continue;
            }
            prune_backups(&dir, &suffix, keep.max(1));
            return Some(dest);
        }
        None
    }

    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        id
    }

    pub fn get(&self, id: u64) -> Option<&Connection> {
        self.connections.iter().find(|c| c.id == id)
    }

    pub fn upsert(&mut self, c: Connection) {
        if let Some(e) = self.connections.iter_mut().find(|e| e.id == c.id) {
            *e = c;
        } else {
            self.connections.push(c);
        }
    }

    pub fn credential(&self, id: u64) -> Option<&crate::creds::Credential> {
        if id == 0 {
            return None;
        }
        self.credentials.iter().find(|c| c.id == id)
    }

    pub fn gateway(&self, id: u64) -> Option<&Gateway> {
        if id == 0 {
            return None;
        }
        self.gateways.iter().find(|g| g.id == id)
    }

    /// Elimina un gateway: le connessioni e i gateway che lo usavano tornano diretti.
    pub fn remove_gateway(&mut self, id: u64) {
        if let Some(g) = self.gateway(id) {
            g.set_password(None);
        }
        self.gateways.retain(|g| g.id != id);
        for g in self.gateways.iter_mut().filter(|g| g.via == id) {
            g.via = 0;
        }
        for c in self.connections.iter_mut().filter(|c| c.ssh_gateway == id) {
            c.ssh_gateway = 0;
        }
    }

    pub fn remove_credential(&mut self, id: u64) {
        if let Some(c) = self.credential(id) {
            c.set_local_password(None);
        }
        self.credentials.retain(|c| c.id != id);
        for c in self.connections.iter_mut().filter(|c| c.credential == id) {
            c.credential = 0;
        }
        for v in self.vcenters.iter_mut().filter(|v| v.credential == id) {
            v.credential = 0;
        }
        for g in self.gateways.iter_mut().filter(|g| g.credential == id) {
            g.credential = 0;
        }
        for r in self.rules.iter_mut().filter(|r| r.credential == id) {
            r.credential = 0;
        }
    }

    pub fn remove(&mut self, id: u64) {
        if let Some(c) = self.get(id) {
            c.set_password(None);
        }
        self.connections.retain(|c| c.id != id);
        for w in &mut self.workspaces {
            w.items.retain(|i| i.conn != id);
        }
        self.ui.last_session.retain(|i| i.conn != id);
    }
}

pub use crate::platform::secrets::{cred_delete, cred_exists, cred_read, cred_write};

/// Giorni dal 1970-01-01 -> (anno, mese, giorno) nel calendario gregoriano.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod date_tests {
    #[test]
    fn civil_dates() {
        assert_eq!(super::civil_from_days(0), (1970, 1, 1));
        assert_eq!(super::civil_from_days(20_787), (2026, 11, 30));
        assert_eq!(super::civil_from_days(11_016), (2000, 2, 29));
    }

    #[test]
    fn prune_keeps_latest_per_pc() {
        let dir = std::env::temp_dir().join(format!("omnix-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let names = [
            "connections-2026-12-01-PC1.json",
            "connections-2026-12-02-PC1.json",
            "connections-2026-12-03-PC1.json",
            "connections-2026-12-01-PC2.json",
            "connections-2026-12-01.json",
            "altro.json",
        ];
        for n in names {
            std::fs::write(dir.join(n), "{}").unwrap();
        }
        super::prune_backups(&dir, "-PC1", 2);
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(
            left,
            ["altro.json", "connections-2026-12-01-PC2.json", "connections-2026-12-01.json", "connections-2026-12-02-PC1.json", "connections-2026-12-03-PC1.json"]
        );
        // Senza suffisso: solo i backup "senza PC" (ne resta 1 su 1).
        super::prune_backups(&dir, "", 0);
        assert!(!dir.join("connections-2026-12-01.json").exists());
        assert!(dir.join("connections-2026-12-01-PC2.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod persist_tests {
    use super::*;

    #[test]
    fn op_access_from_old_mode() {
        use crate::creds::{CredSource, Credential};
        use crate::onepass::OpMode;
        let mut s: Store = serde_json::from_str(
            r#"{"data_version":2,"onepassword":{"mode":"service_account","vaults":[{"id":"v","name":"VM"}],"auto_match":true},
                "credentials":[{"id":1,"name":"team","source":"1password","op_ref":"op://v/i"},
                               {"id":2,"name":"mio","source":"1password","op_ref":"op://p/j","op_desktop":true},
                               {"id":3,"name":"locale"}]}"#,
        )
        .unwrap();
        assert!(s.upgrade());
        let acc = |id: u64| s.credentials.iter().find(|c| c.id == id).unwrap().op_access;
        assert_eq!(acc(1), None, "segue la modalità attiva");
        assert_eq!(acc(2), Some(OpMode::Desktop), "chi chiedeva l'app la tiene");
        assert_eq!(acc(3), None);
        assert_eq!(s.onepassword.mode, OpMode::ServiceAccount);
        // Salvato: modalità sì, vault e abbinamento automatico no.
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains("auto_match") && json.contains("\"mode\"") && !json.contains("op_desktop"));
        let c = Credential { source: CredSource::OnePassword, op_access: Some(OpMode::Desktop), ..Default::default() };
        assert_eq!(c.access(), OpMode::Desktop);
    }

    /// Il vecchio "tmux": true diventa "persist": "tmux" e non viene più salvato.
    #[test]
    fn legacy_tmux_flag() {
        let json = format!(r#"{{"data_version": {DATA_VERSION}, "connections": [{{"id": 7, "tmux": true}}, {{"id": 8, "persist": "herdr"}}, {{"id": 9}}, {{"id": 10, "persist": "screen"}}]}}"#);
        let mut s: Store = serde_json::from_str(&json).unwrap();
        s.fixup();
        let p: Vec<Persist> = s.connections.iter().map(|c| c.persist).collect();
        assert_eq!(p, [Persist::Tmux, Persist::Herdr, Persist::None, Persist::Screen]);
        let out = serde_json::to_string(&s.connections).unwrap();
        assert!(out.contains(r#""persist":"tmux""#) && !out.contains(r#""tmux":"#));
    }
}

#[cfg(test)]
mod op_link_tests {
    use super::*;

    /// Elemento 1Password collegato con credential_manual vero (salvato dal Mac ≤ 0.1.9): vince
    /// l'elemento, non "nessuna credenziale".
    #[test]
    fn linked_item_wins_over_manual_flag() {
        let store = Store::default();
        let link: crate::onepass::OpLink = serde_json::from_value(serde_json::json!({"vault":"v","item":"i","title":"T"})).unwrap();
        let c = Connection { credential_manual: true, credential: 0, op_link: Some(link), ..Default::default() };
        let (cred, why) = store.credential_for(&c);
        assert!(cred.is_some_and(|cr| cr.op_ref.contains("v/i")), "{why}");
    }
}
