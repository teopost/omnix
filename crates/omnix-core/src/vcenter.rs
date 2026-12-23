//! Importazione e sincronizzazione delle VM da VMware vCenter.
//!
//! Si usa l'API SOAP (vim25, endpoint /sdk) perché, a differenza della REST, restituisce in
//! un'unica chiamata (PropertyCollector + ContainerView) tutte le VM con dati guest, cartelle
//! e custom attribute.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::creds::Credential;
use crate::http::Http;
use crate::store::{Connection, Protocol, Store};

/// Tipo di sorgente da cui si importano le VM.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    /// vCenter o host ESXi standalone.
    #[default]
    Vmware,
    /// Proxmox VE, nodo singolo o cluster (vedi `proxmox.rs`).
    Proxmox,
}

impl SourceKind {
    pub fn label(self) -> &'static str {
        match self {
            SourceKind::Vmware => "vCenter",
            SourceKind::Proxmox => "Proxmox",
        }
    }
    fn is_default(&self) -> bool {
        *self == SourceKind::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum GroupBy {
    /// Custom attribute scelti dall'utente (un livello di cartelle per attributo).
    /// Serializzato come "company" per compatibilità con le versioni precedenti.
    #[serde(rename = "company", alias = "attribute")]
    Attribute,
    Datacenter,
    /// Datacenter › cartelle vCenter.
    #[default]
    Folder,
    /// Famiglia › sistema operativo guest (es. Windows › Windows Server 2019).
    Os,
}

impl GroupBy {
    pub const ALL: [GroupBy; 4] = [GroupBy::Folder, GroupBy::Datacenter, GroupBy::Attribute, GroupBy::Os];
    pub fn label(self) -> &'static str {
        match self {
            GroupBy::Attribute => "Custom attribute",
            GroupBy::Datacenter => "Datacenter",
            GroupBy::Folder => t!("Datacenter › cartelle vCenter", "Datacenter › vCenter folders"),
            GroupBy::Os => t!("Sistema operativo", "Operating system"),
        }
    }

    /// Etichetta con i termini della sorgente.
    pub fn label_for(self, kind: SourceKind) -> &'static str {
        match (self, kind) {
            (GroupBy::Datacenter, SourceKind::Proxmox) => "Cluster",
            (GroupBy::Folder, SourceKind::Proxmox) => "Cluster › pool",
            (GroupBy::Attribute, SourceKind::Proxmox) => t!("Attributo (nodo, pool, tag…)", "Attribute (node, pool, tags…)"),
            _ => self.label(),
        }
    }

    /// Voce scelta nella combo (indice fuori intervallo = ultima voce).
    pub fn from_index(i: usize) -> GroupBy {
        GroupBy::ALL[i.min(GroupBy::ALL.len() - 1)]
    }
}

/// Cosa fare con le VM che non hanno il primo attributo di raggruppamento.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MissingAttr {
    /// Cartella "Senza <attributo>".
    #[default]
    Bucket,
    /// Datacenter › cartelle vCenter.
    Folders,
}

impl MissingAttr {
    pub const ALL: [MissingAttr; 2] = [MissingAttr::Bucket, MissingAttr::Folders];
    pub fn label(self) -> &'static str {
        match self {
            // La cartella si chiama "Senza <attributo>" in entrambe le lingue: è un percorso salvato.
            MissingAttr::Bucket => t!("Cartella «Senza <attributo>»", "\"Senza <attribute>\" folder"),
            MissingAttr::Folders => t!("Datacenter › cartelle vCenter", "Datacenter › vCenter folders"),
        }
    }
    pub fn label_for(self, kind: SourceKind) -> &'static str {
        match (self, kind) {
            (MissingAttr::Folders, SourceKind::Proxmox) => "Cluster › pool",
            _ => self.label(),
        }
    }
}

/// Configurazioni salvate prima che gli attributi fossero configurabili: azienda › BU.
fn legacy_group_attrs() -> Vec<String> {
    vec!["company".into(), "business unit".into()]
}

/// Vecchia regola "VM nel dominio `suffix` -> profilo `credential`": si legge solo per
/// convertirla nelle regole automatiche (`rules::Rule`), poi non viene più salvata.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CredRule {
    pub suffix: String,
    pub credential: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct VcenterSource {
    pub id: u64,
    #[serde(skip_serializing_if = "SourceKind::is_default")]
    pub kind: SourceKind,
    pub name: String,
    /// Es. "vcenter.contoso.local" o "https://vcenter.contoso.local".
    pub url: String,
    /// Profilo credenziali per l'accesso a vCenter.
    pub credential: u64,
    pub ignore_cert: bool,
    pub group_by: GroupBy,
    /// Custom attribute per il raggruppamento, in ordine (uno per livello di cartelle).
    #[serde(default = "legacy_group_attrs")]
    pub group_attrs: Vec<String>,
    pub missing_attr: MissingAttr,
    /// Cartella radice nel navigatore (vuoto = nessuna).
    pub root: String,
    pub include_powered_off: bool,
    /// Nasconde nel pannello le VM spente (restano importate: la ricerca le trova ancora).
    pub hide_powered_off: bool,
    /// Con `hide_powered_off`: le nasconde anche dalla ricerca del pannello e da Ctrl+K.
    pub hide_powered_off_search: bool,
    /// Importa le annotazioni delle VM come note (attenzione: possono contenere password).
    pub import_notes: bool,
    /// Usa l'IP invece del nome DNS del guest.
    pub use_ip: bool,
    pub sync_on_start: bool,
    /// Solo lettura dalle versioni precedenti (vedi `Store::migrate_domain_rules`).
    #[serde(skip_serializing)]
    pub rules: Vec<CredRule>,
    #[serde(skip_serializing)]
    pub windows_default: u64,
    #[serde(skip_serializing)]
    pub linux_default: u64,
    pub last_sync: String,
    pub last_result: String,
    /// La sorgente è un host ESXi standalone e non un vCenter (lo dice l'ultima sincronizzazione):
    /// decide l'icona automatica della cartella radice.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub esxi: bool,
    /// Come mostrare i custom attribute (tooltip delle schede, Dashboard), nell'ordine in cui
    /// compaiono. Si riempie da solo con i nomi trovati sincronizzando; l'utente li cambia in
    /// vCenter › Attributi mostrati.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attrs: Vec<AttrView>,
}

/// Presentazione di un custom attribute del vCenter.
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct AttrView {
    /// Nome dell'attributo in minuscolo (come in `VmInfo::fields`).
    pub name: String,
    /// Etichetta mostrata (vuota = il nome con l'iniziale maiuscola).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Chiave di `look::ATTR_ICONS`.
    pub icon: String,
    /// Mostrato nel tooltip delle schede e nella Dashboard.
    pub show: bool,
    /// Il valore non viene salvato nelle connessioni (può contenere password).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sensitive: bool,
}

/// Parole che fanno riconoscere il significato di un attributo dal suo nome, in italiano e in
/// inglese: (icona, parole). L'ordine delle categorie è quello in cui gli attributi compaiono
/// la prima volta; l'utente può cambiare tutto.
const ATTR_HINTS: &[(&str, &[&str])] = &[
    ("work", &["company", "azienda", "customer", "cliente", "organization", "organisation", "organizzazione", "tenant", "societ", "business unit", "department", "reparto", "division", "divisione"]),
    ("person", &["owner", "referente", "responsabile", "contact", "contatto", "manager", "proprietario", "admin"]),
    ("gear", &["service", "servizi", "servizio", "role", "ruolo", "function", "funzione"]),
    ("apps", &["application", "applicazion", "software", "product", "prodotto"]),
    ("key", &["access", "accesso", "domain", "dominio", "login", "account"]),
    ("location", &["site", "sede", "location", "region", "regione", "building", "edificio", "rack"]),
    ("globe", &["environment", "ambiente", "network", "rete", "vlan", "url", "web"]),
    ("shield", &["antivirus", "security", "sicurezza", "edr", "firewall"]),
    ("backup", &["backup", "veeam", "replica", "snapshot"]),
    ("calendar", &["date", "scadenz", "expir", "eol", "eos", "created"]),
    ("mail", &["mail"]),
    ("phone", &["phone", "telefono"]),
    ("tag", &["tag", "label", "categor"]),
];

/// Nomi che fanno pensare a un contenuto riservato: l'attributo parte come sensibile.
const SENSITIVE_HINTS: &[&str] = &["password", "passwd", "pwd", "pass", "secret", "segret", "credential", "credenzial", "note"];

/// Sigle brevi riconosciute solo come parola intera (contenute in altri nomi darebbero falsi positivi).
const SHORT_HINTS: &[(&str, &str)] = &[("bu", "work"), ("ou", "work"), ("app", "apps"), ("env", "globe"), ("pw", "key")];

/// Valori più lunghi di così: l'attributo parte nascosto (testi tecnici o di log).
const LONG_VALUE: usize = 100;

impl AttrView {
    /// Presentazione iniziale di un attributo, dedotta dal nome e dalla lunghezza dei valori.
    pub fn default_for(name: &str, longest_value: usize) -> AttrView {
        let name = name.trim().to_lowercase();
        let sensitive = SENSITIVE_HINTS.iter().any(|h| name.contains(h));
        let (icon, _) = attr_rank(&name);
        AttrView { icon: icon.to_string(), show: !sensitive && longest_value <= LONG_VALUE, sensitive, label: String::new(), name }
    }

    /// Etichetta mostrata: quella scelta, altrimenti il nome con l'iniziale maiuscola (le
    /// sigle fino a 3 lettere tutte maiuscole).
    pub fn display_label(&self) -> String {
        if !self.label.trim().is_empty() {
            return self.label.trim().to_string();
        }
        if self.name.chars().count() <= 3 {
            return self.name.to_uppercase();
        }
        let mut c = self.name.chars();
        match c.next() {
            Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            None => String::new(),
        }
    }
}

/// Icona suggerita e posizione (categoria, parola) per l'ordine iniziale.
fn attr_rank(name: &str) -> (&'static str, (usize, usize)) {
    for (ci, (icon, words)) in ATTR_HINTS.iter().enumerate() {
        if let Some(wi) = words.iter().position(|w| name.contains(w)) {
            return (icon, (ci, wi));
        }
    }
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).collect();
    if let Some((_, icon)) = SHORT_HINTS.iter().find(|(w, _)| words.contains(w)) {
        let ci = ATTR_HINTS.iter().position(|(i, _)| i == icon).unwrap_or(ATTR_HINTS.len());
        return (icon, (ci, usize::MAX));
    }
    ("note", (ATTR_HINTS.len(), 0))
}

impl VcenterSource {
    /// Presentazione dell'attributo `name`: quella salvata o, se non c'è ancora, quella iniziale.
    pub fn attr_view(&self, name: &str, longest_value: usize) -> AttrView {
        let n = name.trim().to_lowercase();
        self.attrs.iter().find(|a| a.name == n).cloned().unwrap_or_else(|| AttrView::default_for(&n, longest_value))
    }

    pub fn attr_sensitive(&self, name: &str) -> bool {
        self.attr_view(name, 0).sensitive
    }

    /// Aggiunge gli attributi non ancora configurati (nome, valore più lungo), con la
    /// presentazione iniziale: in fondo, ordinati per significato. Restituisce true se ne ha aggiunti.
    pub fn merge_attrs(&mut self, found: &BTreeMap<String, usize>) -> bool {
        let mut new: Vec<AttrView> = found
            .iter()
            .filter(|(n, _)| !self.attrs.iter().any(|a| &a.name == *n))
            .map(|(n, len)| AttrView::default_for(n, *len))
            .collect();
        if new.is_empty() {
            return false;
        }
        new.sort_by(|a, b| attr_rank(&a.name).1.cmp(&attr_rank(&b.name).1).then_with(|| a.name.cmp(&b.name)));
        self.attrs.extend(new);
        true
    }
}

/// Attributi (nome, valore più lungo) presenti nelle VM.
pub fn attr_names<'a>(fields: impl Iterator<Item = &'a BTreeMap<String, String>>) -> BTreeMap<String, usize> {
    let mut out: BTreeMap<String, usize> = BTreeMap::new();
    for f in fields {
        for (k, v) in f {
            let e = out.entry(k.clone()).or_default();
            *e = (*e).max(v.chars().count());
        }
    }
    out
}

/// Sorgente vCenter da cui arriva la connessione.
pub fn source_of<'a>(sources: &'a [VcenterSource], c: &Connection) -> Option<&'a VcenterSource> {
    let rest = c.source.strip_prefix("vc:")?;
    let id: u64 = rest.split(':').next()?.parse().ok()?;
    sources.iter().find(|s| s.id == id)
}

impl VcenterSource {
    /// Cartella radice in cui vanno le VM di questa sorgente: quella impostata, altrimenti il
    /// nome della sorgente. Ogni vCenter o host ESXi ha la sua (vedi `root_taken`).
    /// Icona automatica della cartella radice: ESXi standalone o vCenter.
    pub fn root_icon(&self) -> &'static str {
        if self.kind == SourceKind::Proxmox {
            "proxmox"
        } else if self.esxi {
            "esxi"
        } else {
            "vmware"
        }
    }

    /// Mette l'icona automatica sulla cartella radice, se non ne ha una scelta a mano. L'altra
    /// icona automatica (vmware <-> esxi) si considera automatica e si aggiorna.
    pub fn apply_root_icon(&self, folders: &mut BTreeMap<String, crate::look::FolderStyle>) -> bool {
        let want = self.root_icon();
        let style = folders.entry(self.root_folder()).or_default();
        if style.icon.is_empty() || (style.icon != want && ["vmware", "esxi", "proxmox"].contains(&style.icon.as_str())) {
            style.icon = want.into();
            return true;
        }
        false
    }

    /// Sorgente nuova del tipo indicato, con le impostazioni iniziali.
    pub fn new_of(kind: SourceKind) -> VcenterSource {
        let mut s = VcenterSource { kind, name: kind.label().into(), ..Default::default() };
        if kind == SourceKind::Proxmox {
            // Pronto per il cambio veloce: il nodo è il raggruppamento tipico di Proxmox.
            s.group_attrs = vec!["node".into()];
        }
        s
    }

    pub fn root_folder(&self) -> String {
        let r = if self.root.trim().is_empty() { self.name.trim() } else { self.root.trim() };
        clean_folder(if r.is_empty() { "vCenter" } else { r })
    }
}

/// Altra sorgente (diversa da `id`) che usa già la cartella radice `root`.
pub fn root_taken<'a>(sources: &'a [VcenterSource], id: u64, root: &str) -> Option<&'a VcenterSource> {
    sources.iter().find(|s| s.id != id && s.root_folder().eq_ignore_ascii_case(root))
}

impl Default for VcenterSource {
    fn default() -> Self {
        VcenterSource {
            id: 0,
            kind: SourceKind::Vmware,
            name: "vCenter".into(),
            url: String::new(),
            credential: 0,
            ignore_cert: false,
            group_by: GroupBy::Folder,
            group_attrs: Vec::new(),
            missing_attr: MissingAttr::Bucket,
            root: String::new(),
            include_powered_off: true,
            hide_powered_off: false,
            hide_powered_off_search: false,
            import_notes: false,
            use_ip: true,
            sync_on_start: false,
            rules: Vec::new(),
            windows_default: 0,
            linux_default: 0,
            last_sync: String::new(),
            last_result: String::new(),
            esxi: false,
            attrs: Vec::new(),
        }
    }
}

/// Informazioni della VM conservate sulla connessione (mostrate nella Dashboard).
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct VmInfo {
    pub vcenter: String,
    pub vm_name: String,
    pub datacenter: String,
    pub folder: String,
    pub power_state: String,
    pub guest_os: String,
    pub dns_name: String,
    pub ip: String,
    /// Host deciso dalla sincronizzazione (IP o nome DNS): sceglierlo nella connessione
    /// torna alla scelta automatica.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub host: String,
    /// Tutti gli IPv4 della VM (più schede di rete), per scegliere l'host nella connessione.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ips: Vec<String>,
    /// Custom attribute (nome in minuscolo -> valore), esclusi quelli sensibili.
    pub fields: BTreeMap<String, String>,
}

impl VmInfo {
    /// VM spenta di una sorgente che chiede di nasconderle (`search` = durante una ricerca).
    pub fn hidden_off(conn: &crate::store::Connection, sources: &[VcenterSource], search: bool) -> bool {
        conn.vm.as_ref().map(|v| !v.powered_on()).unwrap_or(false)
            && sources.iter().any(|s| {
                s.hide_powered_off && (!search || s.hide_powered_off_search) && conn.source.starts_with(&format!("vc:{}:", s.id))
            })
    }

    pub fn powered_on(&self) -> bool {
        self.power_state == "poweredOn"
    }

    /// Righe del riquadro «VCENTER» della pagina della connessione (come su Windows): VM,
    /// stato, sistema, rete, datacenter, poi i campi principali (azienda, BU, referente,
    /// servizi, accesso remoto, dominio) e gli altri campi brevi. `(chiave, etichetta, valore)`.
    pub fn detail_rows(&self) -> Vec<(String, String, String)> {
        let mut r: Vec<(String, String, String)> = vec![
            ("vm".into(), "VM".into(), format!("{}  ({})", self.vm_name, self.vcenter)),
            ("state".into(), t!("Stato", "State").into(), if self.powered_on() { t!("Accesa", "Powered on").into() } else if self.power_state == "suspended" { t!("Sospesa", "Suspended").into() } else { t!("Spenta", "Powered off").into() }),
            ("os".into(), t!("Sistema", "System").into(), if self.guest_os.is_empty() { "-".into() } else { self.guest_os.clone() }),
            ("network".into(), t!("Rete", "Network").into(), [self.dns_name.as_str(), self.ip.as_str()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join("  ·  ")),
            ("datacenter".into(), "Datacenter".into(), if self.folder.is_empty() { self.datacenter.clone() } else { format!("{}  ›  {}", self.datacenter, self.folder.replace('/', " › ")) }),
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
            if let Some(v) = self.fields.get(k) {
                r.push((format!("field:{k}"), label(k), v.replace('\n', " ")));
            }
        }
        for (k, v) in &self.fields {
            if !MAIN.contains(&k.as_str()) && !["note", "xdconfig", "veeam"].contains(&k.as_str()) && v.len() < 160 {
                r.push((format!("field:{k}"), label(k), v.replace('\n', " ")));
            }
        }
        r
    }
}

/// Quanto manca nei dati letti di una VM: ciò che non si è potuto leggere non sostituisce quello
/// già noto (vedi `keep_known`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Partial {
    #[default]
    No,
    /// Mancano i dati del guest (nome host, IP, versione del sistema): VM spenta o agent fermo.
    Guest,
    /// Solo i dati dell'elenco: configurazione non leggibile o nodo irraggiungibile.
    All,
}

/// VM letta da vCenter o da Proxmox.
#[derive(Clone, Debug, Default)]
pub struct Vm {
    pub partial: Partial,
    pub uuid: String,
    pub name: String,
    pub template: bool,
    pub power_state: String,
    pub host_name: String,
    pub ip: String,
    /// Tutti gli IPv4 delle schede di rete (guest.net), compreso `ip`.
    pub ips: Vec<String>,
    pub guest_family: String,
    pub guest_os: String,
    pub annotation: String,
    pub datacenter: String,
    pub folder: String,
    pub fields: BTreeMap<String, String>,
}

/// Valore di un custom attribute (nomi confrontati senza distinzione di maiuscole).
pub fn field<'a>(fields: &'a BTreeMap<String, String>, name: &str) -> Option<&'a String> {
    let name = name.trim().to_lowercase();
    fields.get(&name).filter(|v| !v.trim().is_empty())
}

/// "company, business unit" -> ["company", "business unit"]
pub fn parse_attr_list(s: &str) -> Vec<String> {
    s.split([',', ';', '›', '>']).map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect()
}

/// Cartelle (sotto la radice) in cui va una VM.
pub fn group_parts(src: &VcenterSource, vm: &Vm) -> Vec<String> {
    let folders = |parts: &mut Vec<String>| {
        // Un ESXi standalone ha un unico datacenter fisso, "ha-datacenter": livello inutile.
        if vm.datacenter != "ha-datacenter" {
            parts.push(clean_folder(&vm.datacenter));
        }
        parts.extend(vm.folder.split('/').filter(|f| !f.is_empty()).map(clean_folder));
    };
    let mut parts = Vec::new();
    match src.group_by {
        GroupBy::Attribute if !src.group_attrs.is_empty() => {
            let first = &src.group_attrs[0];
            match field(&vm.fields, first) {
                Some(v) => {
                    parts.push(clean_folder(v));
                    // Livelli successivi: ci si ferma al primo attributo vuoto.
                    for a in &src.group_attrs[1..] {
                        match field(&vm.fields, a) {
                            Some(v) => parts.push(clean_folder(v)),
                            None => break,
                        }
                    }
                }
                None => match src.missing_attr {
                    MissingAttr::Bucket => parts.push(clean_folder(&format!("Senza {}", first.trim()))),
                    MissingAttr::Folders => folders(&mut parts),
                },
            }
        }
        GroupBy::Datacenter => parts.push(clean_folder(&vm.datacenter)),
        GroupBy::Os => parts.extend(os_parts(vm)),
        GroupBy::Folder | GroupBy::Attribute => folders(&mut parts),
    }
    parts
}

/// Famiglia e nome breve del sistema operativo guest:
/// "Microsoft Windows Server 2019 (64-bit)" -> ["Windows", "Windows Server 2019"].
/// I nomi delle cartelle sono percorsi salvati: restano uguali in entrambe le lingue.
fn os_parts(vm: &Vm) -> Vec<String> {
    let full = vm.guest_os.trim();
    if full.is_empty() {
        return vec!["SO non rilevato".into()];
    }
    let mut name = full.strip_prefix("Microsoft ").unwrap_or(full).to_string();
    for suffix in [" (64-bit)", " (32-bit)"] {
        if let Some(n) = name.strip_suffix(suffix) {
            name = n.to_string();
        }
    }
    let low = full.to_lowercase();
    let family = if vm.is_windows() {
        "Windows"
    } else if vm.guest_family == "linuxGuest"
        || ["linux", "ubuntu", "debian", "centos", "red hat", "suse", "photon", "rocky", "alma"].iter().any(|k| low.contains(k))
    {
        "Linux"
    } else if low.contains("bsd") {
        "BSD"
    } else {
        "Altro"
    };
    vec![family.into(), clean_folder(&name)]
}

impl Vm {
    /// Indirizzi della VM: il primo è il principale.
    pub fn set_ips(&mut self, ips: Vec<String>) {
        self.ip = ips.first().cloned().unwrap_or_default();
        self.ips = ips;
    }

    pub fn is_windows(&self) -> bool {
        self.guest_family == "windowsGuest" || self.guest_os.to_lowercase().contains("windows")
    }
}

// ------------------------------------------------------------------ SOAP

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

struct Soap {
    http: Http,
    url: String,
}

impl Soap {
    fn call(&self, body: &str) -> Result<String, String> {
        let env = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><soapenv:Envelope xmlns:soapenv=\"http://schemas.xmlsoap.org/soap/envelope/\" xmlns:urn=\"urn:vim25\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"><soapenv:Body>{body}</soapenv:Body></soapenv:Envelope>"
        );
        let r = self.http.request(
            "POST",
            &self.url,
            &[("Content-Type", "text/xml; charset=utf-8"), ("SOAPAction", "\"urn:vim25/6.7\"")],
            env.as_bytes(),
        )?;
        let text = r.text();
        if r.status != 200 {
            let fault = roxmltree::Document::parse(&text)
                .ok()
                .and_then(|d| d.descendants().find(|n| n.tag_name().name() == "faultstring").and_then(|n| n.text().map(|t| t.to_string())));
            return Err(match fault {
                Some(f) => format!("vCenter: {f}"),
                None => tf!("vCenter ha risposto HTTP {}", "vCenter responded with HTTP {}", r.status),
            });
        }
        Ok(text)
    }
}

fn child<'a, 'i>(n: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
    n.children().find(|c| c.tag_name().name() == name)
}

fn child_text(n: roxmltree::Node, name: &str) -> String {
    child(n, name).and_then(|c| c.text()).unwrap_or("").to_string()
}

/// Oggetto restituito da RetrievePropertiesEx: moref, tipo, proprietà (nodi XML serializzati
/// come testo o, per i valori complessi, come coppie chiave/valore).
#[derive(Default, Debug)]
struct ObjProps {
    moref: String,
    kind: String,
    props: HashMap<String, String>,
    /// customValue: chiave campo -> valore.
    custom: Vec<(String, String)>,
    parent_kind: String,
}

fn parse_objects(xml: &str, out: &mut Vec<ObjProps>) -> Result<Option<String>, String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| tf!("XML non valido da vCenter: {e}", "Invalid XML from vCenter: {e}"))?;
    let Some(ret) = doc.descendants().find(|n| n.tag_name().name() == "returnval") else {
        return Ok(None);
    };
    for o in ret.children().filter(|c| c.tag_name().name() == "objects") {
        let mut p = ObjProps::default();
        if let Some(obj) = child(o, "obj") {
            p.moref = obj.text().unwrap_or("").to_string();
            p.kind = obj.attribute("type").unwrap_or("").to_string();
        }
        for ps in o.children().filter(|c| c.tag_name().name() == "propSet") {
            let name = child_text(ps, "name");
            let Some(val) = child(ps, "val") else { continue };
            if name == "customValue" {
                for cv in val.children().filter(|c| c.is_element()) {
                    p.custom.push((child_text(cv, "key"), child_text(cv, "value")));
                }
            } else if name == "guest.net" {
                // ArrayOfGuestNicInfo: gli ipAddress diretti di ogni scheda, separati da virgola.
                let ips: Vec<&str> = val
                    .children()
                    .filter(|c| c.is_element())
                    .flat_map(|nic| nic.children().filter(|c| c.tag_name().name() == "ipAddress").filter_map(|c| c.text()))
                    .collect();
                p.props.insert(name, ips.join(","));
            } else if name == "config.extraConfig" {
                // ArrayOfOptionValue: serve solo la descrizione dettagliata del guest.
                if let Some(ov) = val.children().filter(|c| c.is_element()).find(|ov| child_text(*ov, "key") == DETAILED_KEY) {
                    p.props.insert("detailed".into(), child_text(ov, "value"));
                }
            } else if name == "field" {
                for f in val.children().filter(|c| c.is_element()) {
                    p.custom.push((child_text(f, "key"), child_text(f, "name")));
                }
            } else {
                if name == "parent" {
                    p.parent_kind = val.attribute("type").unwrap_or("").to_string();
                }
                p.props.insert(name, val.text().unwrap_or("").to_string());
            }
        }
        out.push(p);
    }
    Ok(child(ret, "token").and_then(|t| t.text()).map(|t| t.to_string()))
}

/// Chiave delle impostazioni avanzate della VM in cui i VMware Tools (11.2+, vSphere 7.0 U1+)
/// scrivono il sistema operativo esatto: "prettyName='Ubuntu 22.04.3 LTS' distroVersion='22.04' …".
const DETAILED_KEY: &str = "guestInfo.detailed.data";

/// Un campo di guestInfo.detailed.data (formato chiave='valore' separati da spazi).
pub fn detailed_field(data: &str, key: &str) -> Option<String> {
    let pat = format!("{key}='");
    let mut from = 0;
    while let Some(i) = data[from..].find(&pat) {
        let start = from + i;
        // La chiave deve iniziare una parola (non "xprettyName=").
        if start == 0 || data[..start].ends_with(' ') {
            let rest = &data[start + pat.len()..];
            let v = &rest[..rest.find('\'').unwrap_or(rest.len())];
            let v = v.trim();
            return if v.is_empty() { None } else { Some(v.to_string()) };
        }
        from = start + pat.len();
    }
    None
}

/// Sistema operativo esatto dai dati dettagliati del guest; per Windows si aggiunge la build
/// se manca nel nome ("Windows 10 Enterprise" -> "Windows 10 Enterprise (Build 19045)").
pub fn detailed_os(data: &str) -> Option<String> {
    let pretty = detailed_field(data, "prettyName")?;
    if pretty.to_lowercase().contains("windows") && !pretty.to_lowercase().contains("build") {
        if let Some(b) = detailed_field(data, "buildNumber") {
            return Some(format!("{pretty} (Build {b})"));
        }
    }
    Some(pretty)
}

/// Legge guestInfo.detailed.data per le VM indicate (morefs), a blocchi.
fn retrieve_detailed(soap: &Soap, pc: &str, morefs: &[String]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for chunk in morefs.chunks(100) {
        let objs: String = chunk.iter().map(|m| format!("<urn:objectSet><urn:obj type=\"VirtualMachine\">{}</urn:obj></urn:objectSet>", esc(m))).collect();
        let body = format!(
            "<urn:RetrievePropertiesEx><urn:_this type=\"PropertyCollector\">{pc}</urn:_this><urn:specSet><urn:propSet><urn:type>VirtualMachine</urn:type><urn:pathSet>config.extraConfig</urn:pathSet></urn:propSet>{objs}</urn:specSet><urn:options><urn:maxObjects>100</urn:maxObjects></urn:options></urn:RetrievePropertiesEx>"
        );
        // Facoltativo: se fallisce (permessi, versione) restano i nomi generici di VMware.
        let Ok(xml) = soap.call(&body) else { continue };
        let mut list = Vec::new();
        let mut token = parse_objects(&xml, &mut list).ok().flatten();
        while let Some(t) = token {
            let body = format!(
                "<urn:ContinueRetrievePropertiesEx><urn:_this type=\"PropertyCollector\">{pc}</urn:_this><urn:token>{}</urn:token></urn:ContinueRetrievePropertiesEx>",
                esc(&t)
            );
            token = match soap.call(&body) {
                Ok(xml) => parse_objects(&xml, &mut list).ok().flatten(),
                Err(_) => None,
            };
        }
        for o in list {
            if let Some(d) = o.props.get("detailed") {
                out.insert(o.moref, d.clone());
            }
        }
    }
    out
}

fn retrieve(soap: &Soap, pc: &str, view: &str, types: &[(&str, &[&str])]) -> Result<Vec<ObjProps>, String> {
    let prop_sets: String = types
        .iter()
        .map(|(t, paths)| {
            let ps: String = paths.iter().map(|p| format!("<urn:pathSet>{p}</urn:pathSet>")).collect();
            format!("<urn:propSet><urn:type>{t}</urn:type>{ps}</urn:propSet>")
        })
        .collect();
    let body = format!(
        "<urn:RetrievePropertiesEx><urn:_this type=\"PropertyCollector\">{pc}</urn:_this><urn:specSet>{prop_sets}<urn:objectSet><urn:obj type=\"ContainerView\">{view}</urn:obj><urn:skip>true</urn:skip><urn:selectSet xsi:type=\"urn:TraversalSpec\"><urn:name>traverseEntities</urn:name><urn:type>ContainerView</urn:type><urn:path>view</urn:path><urn:skip>false</urn:skip></urn:selectSet></urn:objectSet></urn:specSet><urn:options><urn:maxObjects>500</urn:maxObjects></urn:options></urn:RetrievePropertiesEx>"
    );
    let mut out = Vec::new();
    let mut token = parse_objects(&soap.call(&body)?, &mut out)?;
    while let Some(t) = token {
        let body = format!(
            "<urn:ContinueRetrievePropertiesEx><urn:_this type=\"PropertyCollector\">{pc}</urn:_this><urn:token>{}</urn:token></urn:ContinueRetrievePropertiesEx>",
            esc(&t)
        );
        token = parse_objects(&soap.call(&body)?, &mut out)?;
    }
    Ok(out)
}

fn create_view(soap: &Soap, view_mgr: &str, root: &str, types: &[&str]) -> Result<String, String> {
    let ts: String = types.iter().map(|t| format!("<urn:type>{t}</urn:type>")).collect();
    let xml = soap.call(&format!(
        "<urn:CreateContainerView><urn:_this type=\"ViewManager\">{view_mgr}</urn:_this><urn:container type=\"Folder\">{root}</urn:container>{ts}<urn:recursive>true</urn:recursive></urn:CreateContainerView>"
    ))?;
    let doc = roxmltree::Document::parse(&xml).map_err(|e| e.to_string())?;
    doc.descendants()
        .find(|n| n.tag_name().name() == "returnval")
        .and_then(|n| n.text())
        .map(|s| s.to_string())
        .ok_or_else(|| t!("CreateContainerView: risposta inattesa", "CreateContainerView: unexpected response").into())
}

pub fn normalize_url(url: &str) -> String {
    let u = url.trim().trim_end_matches('/');
    let u = if u.starts_with("http://") || u.starts_with("https://") { u.to_string() } else { format!("https://{u}") };
    if u.ends_with("/sdk") {
        u
    } else {
        format!("{u}/sdk")
    }
}

/// Profilo risolto, con la password.
fn resolved(cred: &Credential) -> Result<crate::creds::Resolved, String> {
    let r = cred.resolve(true)?;
    if r.password.as_deref().unwrap_or("").is_empty() {
        return Err(tf!(
            "Il profilo «{}» non ha una password salvata: aprilo in Credenziali e inseriscila.",
            "The profile \"{}\" has no saved password: open it in Credentials and enter it.",
            cred.name
        ));
    }
    Ok(r)
}

/// Utente (DOMINIO\\utente se serve) e password di un profilo, per l'accesso a vCenter.
fn login_of(cred: &Credential) -> Result<(String, String), String> {
    let r = resolved(cred)?;
    let user = if !r.domain.is_empty() && !r.username.contains('@') && !r.username.contains('\\') {
        format!("{}\\{}", r.domain, r.username)
    } else {
        r.username.clone()
    };
    Ok((user, r.password.unwrap_or_default()))
}

/// Scarica l'elenco delle VM (bloccante: da chiamare in un thread).
pub fn fetch(src: &VcenterSource, cred: &Credential) -> Result<Inventory, String> {
    if src.kind == SourceKind::Proxmox {
        return crate::proxmox::fetch(src, &resolved(cred)?);
    }
    let (user, pw) = login_of(cred)?;
    fetch_with_login(src, &user, &pw)
}

/// Nomi dei custom attribute definiti nel vCenter (bloccante).
pub fn list_attributes(src: &VcenterSource, cred: &Credential) -> Result<Vec<String>, String> {
    if src.kind == SourceKind::Proxmox {
        return Ok(crate::proxmox::ATTRIBUTES.iter().map(|a| a.to_string()).collect());
    }
    let (user, pw) = login_of(cred)?;
    let s = VcSession::login(src, &user, &pw)?;
    let r = s.field_names();
    s.logout();
    // Si nascondono gli attributi interni di VMware ("com.vmware.…", "AutoDeploy.MachineIdentity").
    let mut names: Vec<String> = r?.into_values().filter(|n| n.contains(' ') || !n.contains('.')).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    Ok(names)
}

/// Sessione vim25 autenticata.
struct VcSession {
    soap: Soap,
    root: String,
    pc: String,
    view_mgr: String,
    session_mgr: String,
    cfm: String,
    /// apiType "HostAgent": host ESXi standalone (un vCenter risponde "VirtualCenter").
    esxi: bool,
}

impl VcSession {
    fn login(src: &VcenterSource, user: &str, password: &str) -> Result<VcSession, String> {
        if src.url.trim().is_empty() {
            return Err(t!("Indirizzo del vCenter non impostato.", "vCenter address not set.").into());
        }
        let soap = Soap { http: Http::new(src.ignore_cert)?, url: normalize_url(&src.url) };
        let xml = soap.call("<urn:RetrieveServiceContent><urn:_this type=\"ServiceInstance\">ServiceInstance</urn:_this></urn:RetrieveServiceContent>")?;
        let doc = roxmltree::Document::parse(&xml).map_err(|e| e.to_string())?;
        let rv = doc.descendants().find(|n| n.tag_name().name() == "returnval").ok_or(t!("ServiceContent mancante", "ServiceContent missing"))?;
        let s = VcSession {
            root: child_text(rv, "rootFolder"),
            pc: child_text(rv, "propertyCollector"),
            view_mgr: child_text(rv, "viewManager"),
            session_mgr: child_text(rv, "sessionManager"),
            cfm: child_text(rv, "customFieldsManager"),
            esxi: rv.descendants().any(|n| n.tag_name().name() == "apiType" && n.text() == Some("HostAgent")),
            soap,
        };
        drop(doc);
        s.soap
            .call(&format!(
                "<urn:Login><urn:_this type=\"SessionManager\">{}</urn:_this><urn:userName>{}</urn:userName><urn:password>{}</urn:password></urn:Login>",
                s.session_mgr,
                esc(user),
                esc(password)
            ))
            .map_err(|e| if e.contains("incorrect user name or password") || e.contains("InvalidLogin") { tf!("Accesso a vCenter rifiutato per {user}: credenziali errate.", "vCenter sign-in refused for {user}: wrong credentials.") } else { e })?;
        Ok(s)
    }

    fn logout(&self) {
        let _ = self.soap.call(&format!("<urn:Logout><urn:_this type=\"SessionManager\">{}</urn:_this></urn:Logout>", self.session_mgr));
    }

    /// Custom attribute: chiave -> nome.
    fn field_names(&self) -> Result<HashMap<String, String>, String> {
        let mut field_names = HashMap::new();
        if self.cfm.is_empty() {
            return Ok(field_names);
        }
        let xml = self.soap.call(&format!(
            "<urn:RetrievePropertiesEx><urn:_this type=\"PropertyCollector\">{}</urn:_this><urn:specSet><urn:propSet><urn:type>CustomFieldsManager</urn:type><urn:pathSet>field</urn:pathSet></urn:propSet><urn:objectSet><urn:obj type=\"CustomFieldsManager\">{}</urn:obj></urn:objectSet></urn:specSet><urn:options></urn:options></urn:RetrievePropertiesEx>",
            self.pc, self.cfm
        ))?;
        let mut objs = Vec::new();
        parse_objects(&xml, &mut objs)?;
        for o in objs {
            for (k, n) in o.custom {
                field_names.insert(k, n);
            }
        }
        Ok(field_names)
    }
}

/// Come `fetch`, con utente e password già risolti.
pub fn fetch_with_login(src: &VcenterSource, user: &str, password: &str) -> Result<Inventory, String> {
    let session = VcSession::login(src, user, password)?;
    let esxi = session.esxi;
    let (soap, root, pc, view_mgr) = (&session.soap, &session.root, &session.pc, &session.view_mgr);

    let result = (|| {
        // Nomi dei custom attribute
        let field_names = session.field_names()?;

        // Cartelle e datacenter, per ricostruire i percorsi
        let fview = create_view(soap, view_mgr, root, &["Folder", "Datacenter"])?;
        let containers = retrieve(soap, pc, &fview, &[("Folder", &["name", "parent"]), ("Datacenter", &["name", "parent"])])?;
        let mut tree: HashMap<String, (String, String, String)> = HashMap::new(); // moref -> (kind, name, parent)
        for c in containers {
            tree.insert(c.moref.clone(), (c.kind.clone(), c.props.get("name").cloned().unwrap_or_default(), c.props.get("parent").cloned().unwrap_or_default()));
        }

        // VM
        let vview = create_view(soap, view_mgr, root, &["VirtualMachine"])?;
        let objs = retrieve(
            soap,
            pc,
            &vview,
            &[(
                "VirtualMachine",
                &[
                    "name",
                    "parent",
                    "config.instanceUuid",
                    "config.template",
                    "config.annotation",
                    "config.guestFullName",
                    "runtime.powerState",
                    "guest.hostName",
                    "guest.ipAddress",
                    "guest.net",
                    "guest.guestFamily",
                    "guest.guestFullName",
                    "customValue",
                ],
            )],
        )?;
        // Sistema operativo esatto (guestInfo.detailed.data) solo per le VM di cui il nome
        // generico di VMware non basta a sapere la fine supporto (es. "Ubuntu Linux (64-bit)").
        let generic = |o: &ObjProps| {
            let p = |k: &str| o.props.get(k).map(|s| s.as_str()).unwrap_or("");
            let os = if p("guest.guestFullName").is_empty() { p("config.guestFullName") } else { p("guest.guestFullName") };
            crate::eos::classify(os).is_none()
        };
        let want: Vec<String> = objs.iter().filter(|o| generic(o)).map(|o| o.moref.clone()).collect();
        let detailed = if want.is_empty() { HashMap::new() } else { retrieve_detailed(soap, pc, &want) };
        let mut vms = Vec::with_capacity(objs.len());
        for o in objs {
            let g = |k: &str| o.props.get(k).cloned().unwrap_or_default();
            // Risale le cartelle fino al datacenter.
            let mut folders = Vec::new();
            let mut datacenter = String::new();
            let mut cur = g("parent");
            let mut guard = 0;
            while let Some((kind, name, parent)) = tree.get(&cur) {
                if kind == "Datacenter" {
                    datacenter = name.clone();
                    break;
                }
                folders.push(name.clone());
                cur = parent.clone();
                guard += 1;
                if guard > 64 {
                    break;
                }
            }
            folders.reverse();
            // La prima cartella sotto il datacenter è la "vm" nascosta.
            if folders.first().map(|f| f == "vm").unwrap_or(false) {
                folders.remove(0);
            }
            let mut fields = BTreeMap::new();
            for (k, v) in &o.custom {
                if let Some(n) = field_names.get(k) {
                    if !v.trim().is_empty() {
                        fields.insert(n.to_lowercase(), v.trim().to_string());
                    }
                }
            }
            let mut guest_os = if g("guest.guestFullName").is_empty() { g("config.guestFullName") } else { g("guest.guestFullName") };
            if let Some(os) = detailed.get(&o.moref).and_then(|d| detailed_os(d)) {
                guest_os = os;
            }
            vms.push(Vm {
                partial: Partial::No,
                uuid: g("config.instanceUuid"),
                name: g("name"),
                template: g("config.template") == "true",
                power_state: g("runtime.powerState"),
                host_name: g("guest.hostName"),
                ip: g("guest.ipAddress"),
                ips: g("guest.net")
                    .split(',')
                    .map(|s| s.trim())
                    .filter(|s| s.parse::<std::net::Ipv4Addr>().map(|a| !a.is_link_local() && !a.is_loopback()).unwrap_or(false))
                    .map(|s| s.to_string())
                    .collect(),
                guest_family: g("guest.guestFamily"),
                guest_os,
                annotation: g("config.annotation"),
                datacenter,
                folder: folders.join("/"),
                fields,
            });
        }
        Ok(vms)
    })();

    session.logout();
    result.map(|vms| Inventory { vms, esxi, warning: None })
}

/// Risultato di una lettura: le VM e il tipo di sorgente.
pub struct Inventory {
    pub vms: Vec<Vm>,
    /// Host ESXi standalone invece di un vCenter.
    pub esxi: bool,
    /// Lettura riuscita ma con dati mancanti: da aggiungere al risultato mostrato.
    pub warning: Option<String>,
}

impl Inventory {
    /// Riepilogo della sincronizzazione, con l'eventuale avviso.
    pub fn summary(&self, st: &SyncStats) -> String {
        match &self.warning {
            Some(w) => format!("{} - {w}", st.summary()),
            None => st.summary(),
        }
    }
}

// ------------------------------------------------------------------ sincronizzazione

#[derive(Default, Debug)]
pub struct SyncStats {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub skipped: usize,
}

impl SyncStats {
    pub fn summary(&self) -> String {
        tf!("{} nuove, {} aggiornate, {} rimosse", "{} new, {} updated, {} removed", self.added, self.updated, self.removed)
    }
}

fn clean_folder(s: &str) -> String {
    s.replace('/', "-").trim().to_string()
}

fn source_key(src: &VcenterSource, uuid: &str) -> String {
    format!("vc:{}:{}", src.id, uuid)
}

/// Indirizzi della VM, il principale per primo.
fn vm_addrs(vm: &Vm) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for ip in std::iter::once(&vm.ip).chain(vm.ips.iter()) {
        if !ip.is_empty() && !v.contains(ip) {
            v.push(ip.clone());
        }
    }
    v
}

/// Completa una lettura parziale con quello che si sapeva già della VM.
fn keep_known(vm: &Vm, conn: &Connection) -> Vm {
    let mut v = vm.clone();
    let Some(prev) = &conn.vm else { return v };
    if vm.partial == Partial::All {
        v.guest_os = prev.guest_os.clone();
        v.guest_family = if conn.protocol == Protocol::Rdp { "windowsGuest".into() } else { vm.guest_family.clone() };
        if vm.power_state == "unknown" {
            v.power_state = prev.power_state.clone();
        }
    } else if vm.host_name.is_empty() && !prev.dns_name.is_empty() && !prev.guest_os.is_empty() {
        // Versione esatta letta in passato dal guest, se il tipo di sistema è ancora quello.
        let known = Vm { guest_os: prev.guest_os.clone(), ..Default::default() };
        if known.is_windows() == vm.is_windows() {
            v.guest_os = known.guest_os;
        }
    }
    if v.host_name.is_empty() {
        v.host_name = prev.dns_name.clone();
    }
    if v.ip.is_empty() {
        v.ip = prev.ip.clone();
        v.ips = prev.ips.clone();
    }
    v
}

/// Applica l'elenco delle VM alle connessioni: aggiunge, aggiorna, rimuove.
pub fn apply(store: &mut Store, src: &VcenterSource, vms: &[Vm]) -> SyncStats {
    let mut st = SyncStats::default();
    let mut seen = HashSet::new();
    let prefix = format!("vc:{}:", src.id);
    for vm in vms {
        if vm.template || vm.uuid.is_empty() || (!src.include_powered_off && !["poweredOn", "unknown"].contains(&vm.power_state.as_str())) {
            st.skipped += 1;
            continue;
        }
        let key = source_key(src, &vm.uuid);
        seen.insert(key.clone());
        let known = if vm.partial == Partial::No { None } else { store.connections.iter().find(|c| c.source == key).map(|c| keep_known(vm, c)) };
        let vm = known.as_ref().unwrap_or(vm);

        let proto = if vm.is_windows() { Protocol::Rdp } else { Protocol::Ssh };
        let dns_ok = vm.host_name.contains('.') && !vm.host_name.starts_with("localhost");
        let ip = vm_addrs(vm).into_iter().next().unwrap_or_default();
        let host = if src.use_ip && !ip.is_empty() {
            ip.clone()
        } else if dns_ok {
            vm.host_name.clone()
        } else if !ip.is_empty() {
            ip.clone()
        } else if !vm.host_name.is_empty() && !vm.host_name.starts_with("localhost") {
            vm.host_name.clone()
        } else {
            vm.name.clone()
        };
        let mut parts = vec![src.root_folder()];
        parts.extend(group_parts(src, vm));
        let info = VmInfo {
            vcenter: src.name.clone(),
            vm_name: vm.name.clone(),
            datacenter: vm.datacenter.clone(),
            folder: vm.folder.clone(),
            power_state: vm.power_state.clone(),
            guest_os: vm.guest_os.clone(),
            dns_name: vm.host_name.clone(),
            // L'IP scelto dalla sincronizzazione: se l'host è diverso l'ha cambiato l'utente.
            ip: ip.clone(),
            ips: vm_addrs(vm),
            host: host.clone(),
            // Gli attributi sensibili (es. note con password) non si salvano.
            fields: vm.fields.iter().filter(|(k, _)| !src.attr_sensitive(k)).map(|(k, v)| (k.clone(), v.clone())).collect(),
        };

        if let Some(c) = store.connections.iter_mut().find(|c| c.source == key) {
            let before = serde_json::to_string(c).unwrap_or_default();
            c.name = vm.name.clone();
            // Connessione per IP ma vCenter non lo riporta (VM spenta, VMware Tools fermi): si
            // tiene l'ultimo IP noto invece di tornare al nome.
            let keep_ip = src.use_ip && ip.is_empty() && c.host.parse::<std::net::IpAddr>().is_ok();
            // Host scelto o scritto a mano nella connessione: non si tocca.
            if !keep_ip && !c.host_manual {
                c.host = host;
            }
            if c.protocol != proto {
                c.protocol = proto;
                c.port = proto.default_port();
            }
            c.group = parts.join("/");
            c.vm = Some(info);
            if src.import_notes && vm.partial != Partial::All {
                c.notes = vm.annotation.clone();
            }
            if serde_json::to_string(c).unwrap_or_default() != before {
                st.updated += 1;
            }
        } else {
            let mut c = Connection::new(proto);
            c.id = store.alloc_id();
            c.name = vm.name.clone();
            c.host = host;
            c.group = parts.join("/");
            c.source = key;
            c.vm = Some(info);
            // Credenziale "Automatica": la decidono le regole.
            if src.import_notes {
                c.notes = vm.annotation.clone();
            }
            store.connections.push(c);
            st.added += 1;
        }
    }
    let gone: Vec<u64> = store
        .connections
        .iter()
        .filter(|c| c.source.starts_with(&prefix) && !seen.contains(&c.source))
        .map(|c| c.id)
        .collect();
    for id in gone {
        store.remove(id);
        st.removed += 1;
    }
    // Cartella radice dell'import con l'icona VMware (se non ne ha già una scelta a mano).
    src.apply_root_icon(&mut store.folders);
    // Attributi nuovi (anche quelli sensibili, che non si salvano nelle connessioni): entrano
    // nella configurazione con la presentazione iniziale.
    if let Some(s) = store.vcenters.iter_mut().find(|s| s.id == src.id) {
        s.merge_attrs(&attr_names(vms.iter().map(|v| &v.fields)));
    }
    st
}

/// Rimette nelle cartelle le VM già importate secondo il criterio attuale della sorgente, senza
/// rileggere il vCenter. Restituisce false se serve comunque una sincronizzazione: il criterio usa
/// un attributo sensibile, che nelle connessioni non è salvato.
pub fn regroup(store: &mut Store, source: u64) -> bool {
    let Some(src) = store.vcenters.iter().find(|s| s.id == source).cloned() else { return true };
    if src.group_by == GroupBy::Attribute && src.group_attrs.iter().any(|a| src.attr_sensitive(a)) {
        return false;
    }
    let prefix = format!("vc:{}:", src.id);
    for c in store.connections.iter_mut().filter(|c| c.source.starts_with(&prefix)) {
        let Some(info) = &c.vm else { continue };
        let vm = Vm {
            datacenter: info.datacenter.clone(),
            folder: info.folder.clone(),
            guest_os: info.guest_os.clone(),
            fields: info.fields.clone(),
            ..Default::default()
        };
        let mut parts = vec![src.root_folder()];
        parts.extend(group_parts(&src, &vm));
        c.group = parts.join("/");
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROPS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<soapenv:Envelope xmlns:soapenv="http://schemas.xmlsoap.org/soap/envelope/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
<soapenv:Body><RetrievePropertiesExResponse xmlns="urn:vim25"><returnval>
<token>abc123</token>
<objects><obj type="VirtualMachine">vm-101</obj>
 <propSet><name>name</name><val xsi:type="xsd:string">DC01</val></propSet>
 <propSet><name>parent</name><val type="Folder" xsi:type="ManagedObjectReference">group-v5</val></propSet>
 <propSet><name>config.instanceUuid</name><val xsi:type="xsd:string">503c0860-7751</val></propSet>
 <propSet><name>config.template</name><val xsi:type="xsd:boolean">false</val></propSet>
 <propSet><name>runtime.powerState</name><val xsi:type="VirtualMachinePowerState">poweredOn</val></propSet>
 <propSet><name>guest.hostName</name><val xsi:type="xsd:string">DC01.contoso.local</val></propSet>
 <propSet><name>guest.guestFamily</name><val xsi:type="xsd:string">windowsGuest</val></propSet>
 <propSet><name>customValue</name><val xsi:type="ArrayOfCustomFieldValue">
   <CustomFieldValue xsi:type="CustomFieldStringValue"><key>101</key><value>Contoso S.p.A.</value></CustomFieldValue>
   <CustomFieldValue xsi:type="CustomFieldStringValue"><key>102</key><value>ITC</value></CustomFieldValue>
 </val></propSet>
</objects>
</returnval></RetrievePropertiesExResponse></soapenv:Body></soapenv:Envelope>"#;

    #[test]
    fn parses_retrieve_properties() {
        let mut out = Vec::new();
        let token = parse_objects(PROPS_XML, &mut out).unwrap();
        assert_eq!(token.as_deref(), Some("abc123"));
        assert_eq!(out.len(), 1);
        let o = &out[0];
        assert_eq!(o.moref, "vm-101");
        assert_eq!(o.kind, "VirtualMachine");
        assert_eq!(o.props["name"], "DC01");
        assert_eq!(o.props["parent"], "group-v5");
        assert_eq!(o.parent_kind, "Folder");
        assert_eq!(o.props["guest.hostName"], "DC01.contoso.local");
        assert_eq!(o.custom, vec![("101".into(), "Contoso S.p.A.".into()), ("102".into(), "ITC".into())]);
    }

    fn vm(name: &str, host: &str, family: &str, power: &str) -> Vm {
        let mut fields = BTreeMap::new();
        fields.insert("company".into(), "Contoso S.p.A.".into());
        fields.insert("business unit".into(), "TECH".into());
        fields.insert("note".into(), "Pass: segreta".into());
        Vm {
            uuid: format!("uuid-{name}"),
            name: name.into(),
            power_state: power.into(),
            host_name: host.into(),
            ip: "10.0.1.1".into(),
            guest_family: family.into(),
            guest_os: if family == "windowsGuest" { "Microsoft Windows Server 2016".into() } else { "Ubuntu Linux".into() },
            datacenter: "DC_MAIN".into(),
            fields,
            ..Default::default()
        }
    }

    fn source() -> VcenterSource {
        VcenterSource {
            id: 7,
            group_by: GroupBy::Attribute,
            group_attrs: vec!["company".into(), "business unit".into()],
            use_ip: false,
            ..Default::default()
        }
    }

    #[test]
    fn host_by_ip() {
        let s = VcenterSource { use_ip: true, ..source() };
        assert!(VcenterSource::default().use_ip, "nuovi vCenter: connessione per IP");
        let mut store = Store::default();
        let mut vms = vec![vm("DC01", "DC01.contoso.local", "windowsGuest", "poweredOn")];
        apply(&mut store, &s, &vms);
        assert_eq!(store.connections[0].host, "10.0.1.1");
        // VM spenta, IP non riportato: resta l'ultimo noto.
        vms[0].ip.clear();
        apply(&mut store, &s, &vms);
        assert_eq!(store.connections[0].host, "10.0.1.1");
        // IP cambiato: aggiornato.
        vms[0].ip = "10.0.1.2".into();
        apply(&mut store, &s, &vms);
        assert_eq!(store.connections[0].host, "10.0.1.2");
    }

    #[test]
    fn multiple_nics() {
        let s = VcenterSource { use_ip: true, ..source() };
        let mut store = Store::default();
        let mut vms = vec![vm("SOFT", "SOFT.contoso.local", "windowsGuest", "poweredOn")];
        vms[0].ip = "172.26.127.4".into();
        vms[0].ips = vec!["172.26.127.4".into(), "10.0.89.11".into()];
        apply(&mut store, &s, &vms);
        assert_eq!(store.connections[0].host, "172.26.127.4");
        let v = store.connections[0].vm.clone().unwrap();
        assert_eq!(v.ips, vec!["172.26.127.4", "10.0.89.11"]);
        assert_eq!(v.host, "172.26.127.4");
        // Host scelto a mano (anche un IP che la VM non riporta): la sincronizzazione lo lascia.
        store.connections[0].host = "10.9.9.9".into();
        store.connections[0].host_manual = true;
        apply(&mut store, &s, &vms);
        assert_eq!(store.connections[0].host, "10.9.9.9");
        // Senza scelta manuale si segue vCenter.
        store.connections[0].host_manual = false;
        apply(&mut store, &s, &vms);
        assert_eq!(store.connections[0].host, "172.26.127.4");
    }

    #[test]
    fn regroup_without_sync() {
        let mut store = Store::default();
        store.vcenters.push(source());
        let mut v = vm("DC01", "DC01.contoso.local", "windowsGuest", "poweredOn");
        v.folder = "Server/Produzione".into();
        let vms = vec![v, vm("web", "web.contoso.local", "linuxGuest", "poweredOn")];
        apply(&mut store, &source(), &vms);
        let mut manual = Connection::new(Protocol::Ssh);
        manual.group = "Mie".into();
        store.connections.push(manual);
        // Stesso risultato della sincronizzazione, per ogni criterio.
        for g in GroupBy::ALL {
            store.vcenters[0].group_by = g;
            assert!(regroup(&mut store, 7));
            let got: Vec<String> = store.connections.iter().map(|c| c.group.clone()).collect();
            let src = store.vcenters[0].clone();
            apply(&mut store, &src, &vms);
            assert_eq!(got, store.connections.iter().map(|c| c.group.clone()).collect::<Vec<_>>());
            assert_eq!(got[2], "Mie");
        }
        // Attributo sensibile: il valore non è salvato, serve la sincronizzazione.
        store.vcenters[0].group_by = GroupBy::Attribute;
        store.vcenters[0].group_attrs = vec!["note".into()];
        let before = store.connections[0].group.clone();
        assert!(!regroup(&mut store, 7));
        assert_eq!(store.connections[0].group, before);
    }

    #[test]
    fn grouping_is_configurable() {
        let mut s = source();
        let mut v = vm("x", "x.contoso.local", "windowsGuest", "poweredOn");
        v.folder = "Server/Produzione".into();
        assert_eq!(group_parts(&s, &v), ["Contoso S.p.A.", "TECH"]);
        // Nomi senza distinzione di maiuscole, un solo livello.
        s.group_attrs = vec!["Company".into()];
        assert_eq!(group_parts(&s, &v), ["Contoso S.p.A."]);
        // Attributo assente: cartella "Senza ..." oppure cartelle vCenter.
        s.group_attrs = vec!["Cliente".into(), "company".into()];
        assert_eq!(group_parts(&s, &v), ["Senza Cliente"]);
        s.missing_attr = MissingAttr::Folders;
        assert_eq!(group_parts(&s, &v), ["DC_MAIN", "Server", "Produzione"]);
        // Livello successivo mancante: ci si ferma lì.
        s.group_attrs = vec!["company".into(), "referente".into(), "business unit".into()];
        assert_eq!(group_parts(&s, &v), ["Contoso S.p.A."]);
        // Senza attributi configurati: cartelle vCenter.
        s.group_attrs.clear();
        assert_eq!(group_parts(&s, &v), ["DC_MAIN", "Server", "Produzione"]);
        s.group_by = GroupBy::Datacenter;
        assert_eq!(group_parts(&s, &v), ["DC_MAIN"]);
        // Sistema operativo: famiglia › nome senza "Microsoft" e senza "(64-bit)".
        s.group_by = GroupBy::Os;
        v.guest_os = "Microsoft Windows Server 2019 (64-bit)".into();
        assert_eq!(group_parts(&s, &v), ["Windows", "Windows Server 2019"]);
        // VM spenta: famiglia non riportata, la si ricava dal nome.
        v.guest_family.clear();
        v.guest_os = "Ubuntu Linux (64-bit)".into();
        assert_eq!(group_parts(&s, &v), ["Linux", "Ubuntu Linux"]);
        v.guest_os = "FreeBSD 11 (64-bit)".into();
        assert_eq!(group_parts(&s, &v), ["BSD", "FreeBSD 11"]);
        v.guest_os = "FortiAnalyzer-VM64 v7.0.16".into();
        assert_eq!(group_parts(&s, &v), ["Altro", "FortiAnalyzer-VM64 v7.0.16"]);
        v.guest_os.clear();
        assert_eq!(group_parts(&s, &v), ["SO non rilevato"]);
        assert_eq!(serde_json::to_value(GroupBy::Os).unwrap(), "os");
        assert_eq!(parse_attr_list(" company,  business unit ,"), ["company", "business unit"]);
    }

    #[test]
    fn legacy_config_keeps_company_bu() {
        // Configurazione salvata dalle versioni precedenti: "company" senza group_attrs.
        let old: VcenterSource = serde_json::from_str(r#"{"id":1,"url":"vc","group_by":"company"}"#).unwrap();
        assert_eq!(old.group_by, GroupBy::Attribute);
        assert_eq!(old.group_attrs, ["company", "business unit"]);
        assert_eq!(serde_json::to_value(&old).unwrap()["group_by"], "company");
        // Nuove sorgenti: cartelle vCenter, nessun attributo specifico di un'azienda.
        let new = VcenterSource::default();
        assert_eq!(new.group_by, GroupBy::Folder);
        assert!(new.group_attrs.is_empty());
    }

    #[test]
    fn legacy_domain_rules_become_rules() {
        // Configurazione salvata con le vecchie credenziali per dominio.
        let json = r#"{"next_id":10,"credentials":[{"id":100,"name":"CONTOSO admin"},{"id":102,"name":"Win"}],
            "vcenters":[{"id":7,"name":"Main vCenter","url":"vc","rules":[{"suffix":".contoso.local","credential":100},{"suffix":"","credential":0}],"windows_default":102}],
            "connections":[
                {"id":1,"name":"dc","host":"dc.contoso.local","source":"vc:7:a","credential":100,"vm":{"vcenter":"Main vCenter","dns_name":"dc.contoso.local"}},
                {"id":2,"name":"fs","host":"fs.cliente.it","protocol":"rdp","source":"vc:7:b","credential":555,"credential_manual":true},
                {"id":3,"name":"mia","host":"mia.contoso.local","username":"io"}
            ]}"#;
        let mut store: Store = serde_json::from_str(json).unwrap();
        assert!(store.upgrade());
        assert!(!store.upgrade(), "una volta sola");
        assert_eq!(store.rules.len(), 2);
        assert_eq!(store.rules[0].name, "contoso.local → CONTOSO admin");
        assert_eq!(store.rules[1].name, "Altri Windows → Win");
        let get = |id: u64| store.connections.iter().find(|c| c.id == id).unwrap();
        // Importata: torna automatica e la regola dà la stessa credenziale di prima.
        assert!(!get(1).credential_manual);
        assert_eq!(get(1).credential, 0);
        assert_eq!(store.effective_credential(get(1)).0, 100);
        // Scelta a mano: invariata.
        assert_eq!(store.effective_credential(get(2)).0, 555);
        // Creata a mano con utente proprio: resta così anche se è in contoso.local.
        assert!(get(3).credential_manual);
        assert_eq!(store.effective_credential(get(3)), (0, None));
        // Le vecchie regole non vengono più salvate.
        let saved = serde_json::to_value(&store).unwrap();
        assert!(saved["vcenters"][0].get("rules").is_none());
        assert!(saved["vcenters"][0].get("windows_default").is_none());
    }

    #[test]
    fn sync_root_icon() {
        let s = source();
        let mut store = Store::default();
        let vms = vec![vm("DC01", "DC01.contoso.local", "windowsGuest", "poweredOn")];
        apply(&mut store, &s, &vms);
        assert_eq!(store.folders["vCenter"].icon, "vmware", "cartella radice con l'icona VMware");
        // Icona scelta a mano per la radice: non va sovrascritta.
        store.folders.get_mut("vCenter").unwrap().icon = "cloud".into();
        apply(&mut store, &s, &vms);
        assert_eq!(store.folders["vCenter"].icon, "cloud");
    }

    #[test]
    fn attr_defaults() {
        let a = AttrView::default_for("Referente", 10);
        assert_eq!((a.icon.as_str(), a.show, a.sensitive), ("person", true, false));
        assert_eq!(AttrView::default_for("Owner", 5).icon, "person");
        assert_eq!(AttrView::default_for("Customer", 5).icon, "work");
        assert_eq!(AttrView::default_for("bu", 3).icon, "work");
        assert_eq!(AttrView::default_for("bu", 3).display_label(), "BU");
        assert_eq!(AttrView::default_for("servizi", 3).display_label(), "Servizi");
        assert_eq!(AttrView::default_for("robusto", 3).icon, "note", "le sigle valgono solo come parola intera");
        let n = AttrView::default_for("note", 5);
        assert!(n.sensitive && !n.show, "note parte sensibile");
        assert!(AttrView::default_for("Admin password", 5).sensitive);
        assert!(!AttrView::default_for("veeam", 150).show, "valori lunghi: nascosto");

        let mut s = VcenterSource::default();
        let found: BTreeMap<String, usize> = [("servizi", 10), ("company", 10), ("referente", 5), ("dominio", 8), ("antivirus", 5)].iter().map(|(k, v)| (k.to_string(), *v)).collect();
        assert!(s.merge_attrs(&found));
        let names: Vec<&str> = s.attrs.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["company", "referente", "servizi", "dominio", "antivirus"]);
        // Configurazione dell'utente: non si tocca, i nuovi vanno in fondo.
        s.attrs[0].icon = "tag".into();
        let more: BTreeMap<String, usize> = [("company", 10), ("owner", 5)].iter().map(|(k, v)| (k.to_string(), *v)).collect();
        assert!(s.merge_attrs(&more));
        assert_eq!(s.attrs[0].icon, "tag");
        assert_eq!(s.attrs.last().unwrap().name, "owner");
        assert!(!s.merge_attrs(&more));
    }

    #[test]
    fn sync_add_update_remove() {
        let s = source();
        let mut store = Store::default();
        let vms = vec![
            vm("DC01", "DC01.contoso.local", "windowsGuest", "poweredOn"),
            vm("MONITOR", "localhost.localdomain", "linuxGuest", "poweredOn"),
            vm("SPENTA", "spenta.contoso.local", "windowsGuest", "poweredOff"),
        ];
        let st = apply(&mut store, &s, &vms);
        assert_eq!((st.added, st.updated, st.removed), (3, 0, 0));
        let dc = store.connections.iter().find(|c| c.name == "DC01").unwrap();
        assert_eq!(dc.protocol, Protocol::Rdp);
        assert_eq!(dc.host, "DC01.contoso.local");
        assert_eq!(dc.group, "vCenter/Contoso S.p.A./TECH");
        assert_eq!((dc.credential, dc.credential_manual), (0, false), "credenziale automatica");
        assert!(!dc.vm.as_ref().unwrap().fields.contains_key("note"), "il campo note non va salvato");
        let q = store.connections.iter().find(|c| c.name == "MONITOR").unwrap();
        assert_eq!(q.protocol, Protocol::Ssh);
        assert_eq!(q.host, "10.0.1.1", "localhost.localdomain non è un nome utile: si usa l'IP");

        // Credenziale scelta a mano: non va sovrascritta. IP cambiato: aggiornato.
        let id = dc.id;
        store.connections.iter_mut().find(|c| c.id == id).unwrap().credential = 555;
        store.connections.iter_mut().find(|c| c.id == id).unwrap().credential_manual = true;
        let mut vms2 = vms.clone();
        vms2[0].host_name = "DC01-NEW.contoso.local".into();
        vms2.remove(1); // MONITOR cancellata da vCenter
        let st = apply(&mut store, &s, &vms2);
        assert_eq!((st.added, st.updated, st.removed), (0, 1, 1));
        let dc = store.connections.iter().find(|c| c.id == id).unwrap();
        assert_eq!(dc.host, "DC01-NEW.contoso.local");
        assert_eq!(dc.credential, 555);
        assert!(store.connections.iter().all(|c| c.name != "MONITOR"));

        // Le connessioni manuali non vengono mai toccate.
        let mut manual = Connection::new(Protocol::Ssh);
        manual.id = 999;
        manual.name = "manuale".into();
        store.connections.push(manual);
        apply(&mut store, &s, &[]);
        assert_eq!(store.connections.len(), 1);
        assert_eq!(store.connections[0].name, "manuale");
    }

    #[test]
    fn url_normalization() {
        assert_eq!(normalize_url("vcenter.contoso.local"), "https://vcenter.contoso.local/sdk");
        assert_eq!(normalize_url("https://vc.local/"), "https://vc.local/sdk");
        assert_eq!(normalize_url("https://vc.local/sdk"), "https://vc.local/sdk");
    }

    /// Prova reale contro un vCenter. Legge le credenziali da un file .env (VCENTER_HOST,
    /// VCENTER_USER, VCENTER_PASSWORD, VCENTER_INSECURE) indicato da OMNIX_VC_ENV.
    /// cargo test live_vcenter -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_vcenter() {
        let path = std::env::var("OMNIX_VC_ENV").expect("OMNIX_VC_ENV");
        let env: HashMap<String, String> = std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter_map(|l| l.split_once('=').map(|(k, v)| (k.trim().to_string(), v.trim().trim_matches('"').to_string())))
            .collect();
        let src = VcenterSource {
            id: 1,
            url: env["VCENTER_HOST"].clone(),
            ignore_cert: env.get("VCENTER_INSECURE").map(|v| v == "true").unwrap_or(false),
            ..Default::default()
        };
        let t = std::time::Instant::now();
        let vms = fetch_with_login(&src, &env["VCENTER_USER"], &env["VCENTER_PASSWORD"]).unwrap().vms;
        println!("VM lette: {} in {:?}", vms.len(), t.elapsed());
        let s = VcSession::login(&src, &env["VCENTER_USER"], &env["VCENTER_PASSWORD"]).unwrap();
        let mut names: Vec<String> = s.field_names().unwrap().into_values().collect();
        s.logout();
        names.sort();
        println!("attributi definiti: {names:?}");
        let templates = vms.iter().filter(|v| v.template).count();
        let on = vms.iter().filter(|v| v.power_state == "poweredOn").count();
        let win = vms.iter().filter(|v| !v.template && v.is_windows()).count();
        let with_company = vms.iter().filter(|v| v.fields.contains_key("company")).count();
        let in_domain = vms.iter().filter(|v| v.host_name.to_lowercase().ends_with(".contoso.local")).count();
        let mut dcs: Vec<&str> = vms.iter().map(|v| v.datacenter.as_str()).collect();
        dcs.sort();
        dcs.dedup();
        println!("template {templates}, accese {on}, windows {win}, con company {with_company}, in contoso.local {in_domain}");
        println!("datacenter: {dcs:?}");
        let mut fields: Vec<&String> = vms.iter().flat_map(|v| v.fields.keys()).collect();
        fields.sort();
        fields.dedup();
        println!("custom attribute: {fields:?}");
        for v in vms.iter().filter(|v| !v.template).take(6) {
            println!(
                "  {:<22} {:<10} {:<34} {:<15} dc={:<8} folder={:<30} company={:?} bu={:?}",
                v.name, v.power_state, v.host_name, v.ip, v.datacenter, v.folder, v.fields.get("company"), v.fields.get("bu")
            );
        }
        let mut store = Store::default();
        let st = apply(&mut store, &src, &vms);
        println!("sync: {}", st.summary());
        let mut groups: Vec<&str> = store.connections.iter().map(|c| c.group.as_str()).collect();
        groups.sort();
        groups.dedup();
        println!("cartelle create: {}", groups.len());
        for g in groups.iter().take(15) {
            println!("  {g}  ({})", store.connections.iter().filter(|c| c.group == *g).count());
        }
        let st2 = apply(&mut store, &src, &vms);
        println!("seconda sync (deve essere tutto invariato): {}", st2.summary());
        assert_eq!((st2.added, st2.updated, st2.removed), (0, 0, 0));
        assert!(vms.len() > 0);
    }

    #[test]
    fn each_source_has_its_own_root() {
        let mut store = Store::default();
        store.data_version = 4;
        store.vcenters = vec![
            VcenterSource { id: 1, name: "HO vCenter".into(), root: "vCenter".into(), ..Default::default() },
            VcenterSource { id: 2, name: "ESXi Settimo".into(), root: "vCenter".into(), ..Default::default() },
            VcenterSource { id: 3, name: "Lab".into(), root: String::new(), ..Default::default() },
        ];
        let mut c = Connection::new(Protocol::Rdp);
        c.source = "vc:2:abc".into();
        c.group = "vCenter/ha-datacenter".into();
        store.connections.push(c);
        let mut d = Connection::new(Protocol::Ssh);
        d.source = "vc:3:def".into();
        d.group = "Linux".into();
        store.connections.push(d);
        store.upgrade();
        assert_eq!(store.vcenters[0].root, "vCenter");
        assert_eq!(store.vcenters[1].root, "ESXi Settimo");
        assert_eq!(store.vcenters[2].root, "Lab");
        assert_eq!(store.connections[0].group, "ESXi Settimo/ha-datacenter");
        assert_eq!(store.connections[1].group, "Lab/Linux");
        assert_eq!(root_taken(&store.vcenters, 9, "vcenter").map(|s| s.id), Some(1));
        assert!(root_taken(&store.vcenters, 1, "vCenter").is_none());
        // Icona automatica: ESXi standalone o vCenter; quella scelta a mano resta.
        let mut esx = store.vcenters[1].clone();
        assert!(store.vcenter_root_icons() || store.folders["ESXi Settimo"].icon == "vmware");
        esx.esxi = true;
        assert!(esx.apply_root_icon(&mut store.folders));
        assert_eq!(store.folders["ESXi Settimo"].icon, "esxi");
        store.folders.get_mut("ESXi Settimo").unwrap().icon = "cloud".into();
        assert!(!esx.apply_root_icon(&mut store.folders));
        assert_eq!(store.folders["ESXi Settimo"].icon, "cloud");
        // Radice vuota: si usa il nome della sorgente.
        assert_eq!(VcenterSource { name: "Nodo 2".into(), ..Default::default() }.root_folder(), "Nodo 2");
    }

    #[test]
    fn detailed_guest_data() {
        let d = "architecture='X86' bitness='64' distroName='Ubuntu' distroVersion='22.04' familyName='Linux' kernelVersion='5.15.0-91-generic' prettyName='Ubuntu 22.04.3 LTS'";
        assert_eq!(detailed_field(d, "distroVersion").as_deref(), Some("22.04"));
        assert_eq!(detailed_os(d).as_deref(), Some("Ubuntu 22.04.3 LTS"));
        let w = "architecture='X86' bitness='64' buildNumber='19045' distroName='Windows' familyName='Windows' prettyName='Windows 10 Enterprise, 64-bit'";
        assert_eq!(detailed_os(w).as_deref(), Some("Windows 10 Enterprise, 64-bit (Build 19045)"));
        assert_eq!(detailed_os("familyName='Linux'"), None);
        // Dentro <value> la stringa arriva con le entità XML già risolte da roxmltree.
        let xml = r#"<?xml version="1.0"?><soapenv:Envelope xmlns:soapenv="http://schemas.xmlsoap.org/soap/envelope/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><soapenv:Body><RetrievePropertiesExResponse xmlns="urn:vim25"><returnval><objects><obj type="VirtualMachine">vm-7</obj><propSet><name>config.extraConfig</name><val xsi:type="ArrayOfOptionValue"><OptionValue xsi:type="OptionValue"><key>svga.present</key><value xsi:type="xsd:string">TRUE</value></OptionValue><OptionValue xsi:type="OptionValue"><key>guestInfo.detailed.data</key><value xsi:type="xsd:string">prettyName=&apos;Ubuntu 20.04.6 LTS&apos;</value></OptionValue></val></propSet></objects></returnval></RetrievePropertiesExResponse></soapenv:Body></soapenv:Envelope>"#;
        let mut out = Vec::new();
        parse_objects(xml, &mut out).unwrap();
        assert_eq!(out[0].props.get("detailed").map(|s| s.as_str()), Some("prettyName='Ubuntu 20.04.6 LTS'"));
    }
}

#[cfg(test)]
mod detail_rows_tests {
    use super::*;

    #[test]
    fn main_fields_first_and_long_ones_hidden() {
        let mut vm = VmInfo { vcenter: "vCenter".into(), vm_name: "HO-HD02".into(), power_state: "poweredOff".into(), ip: "10.0.0.1".into(), ..Default::default() };
        vm.fields.insert("antivirus".into(), "CrowdStrike".into());
        vm.fields.insert("company".into(), "Horsa".into());
        vm.fields.insert("veeam".into(), "Last backup".into());
        let r = vm.detail_rows();
        let labels: Vec<&str> = r.iter().map(|x| x.1.as_str()).collect();
        assert_eq!(r[1].2, t!("Spenta", "Powered off"));
        let company = labels.iter().position(|l| *l == t!("Azienda", "Company")).unwrap();
        let av = labels.iter().position(|l| *l == "Antivirus").unwrap();
        assert!(company < av);
        assert!(!r.iter().any(|x| x.2 == "Last backup"), "veeam escluso come su Windows");
    }
}
