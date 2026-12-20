//! Importazione e sincronizzazione delle VM da VMware vCenter.
//!
//! Si usa l'API SOAP (vim25, endpoint /sdk) perché, a differenza della REST, restituisce in
//! un'unica chiamata (PropertyCollector + ContainerView) tutte le VM con dati guest, cartelle
//! e custom attribute (company, bu, referente…).

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::creds::Credential;
use crate::http::Http;
use crate::store::{Connection, Protocol, Store};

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
}

impl Default for VcenterSource {
    fn default() -> Self {
        VcenterSource {
            id: 0,
            name: "vCenter".into(),
            url: String::new(),
            credential: 0,
            ignore_cert: false,
            group_by: GroupBy::Folder,
            group_attrs: Vec::new(),
            missing_attr: MissingAttr::Bucket,
            root: "vCenter".into(),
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
    /// Custom attribute (company, bu, referente, servizi, …).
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

/// VM letta da vCenter.
#[derive(Clone, Debug, Default)]
pub struct Vm {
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
        parts.push(clean_folder(&vm.datacenter));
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

/// Utente (DOMINIO\\utente se serve) e password di un profilo, per l'accesso a vCenter.
fn login_of(cred: &Credential) -> Result<(String, String), String> {
    let r = cred.resolve(true)?;
    let user = if !r.domain.is_empty() && !r.username.contains('@') && !r.username.contains('\\') {
        format!("{}\\{}", r.domain, r.username)
    } else {
        r.username.clone()
    };
    match r.password {
        Some(pw) if !pw.is_empty() => Ok((user, pw)),
        _ => Err(tf!(
            "Il profilo «{}» non ha una password salvata: aprilo in Credenziali e inseriscila.",
            "The profile \"{}\" has no saved password: open it in Credentials and enter it.",
            cred.name
        )),
    }
}

/// Scarica l'elenco delle VM (bloccante: da chiamare in un thread).
pub fn fetch(src: &VcenterSource, cred: &Credential) -> Result<Vec<Vm>, String> {
    let (user, pw) = login_of(cred)?;
    fetch_with_login(src, &user, &pw)
}

/// Nomi dei custom attribute definiti nel vCenter (bloccante).
pub fn list_attributes(src: &VcenterSource, cred: &Credential) -> Result<Vec<String>, String> {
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
pub fn fetch_with_login(src: &VcenterSource, user: &str, password: &str) -> Result<Vec<Vm>, String> {
    let session = VcSession::login(src, user, password)?;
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
            let guest_os = if g("guest.guestFullName").is_empty() { g("config.guestFullName") } else { g("guest.guestFullName") };
            vms.push(Vm {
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
    result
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


/// Applica l'elenco delle VM alle connessioni: aggiunge, aggiorna, rimuove.
pub fn apply(store: &mut Store, src: &VcenterSource, vms: &[Vm]) -> SyncStats {
    let mut st = SyncStats::default();
    let mut seen = HashSet::new();
    let prefix = format!("vc:{}:", src.id);
    for vm in vms {
        if vm.template || vm.uuid.is_empty() || (!src.include_powered_off && vm.power_state != "poweredOn") {
            st.skipped += 1;
            continue;
        }
        let key = source_key(src, &vm.uuid);
        seen.insert(key.clone());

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
        let mut parts: Vec<String> = Vec::new();
        if !src.root.trim().is_empty() {
            parts.push(clean_folder(&src.root));
        }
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
            // Il campo "note" può contenere password come le annotazioni: lo si salva solo se
            // l'importazione delle note è abilitata.
            fields: vm.fields.iter().filter(|(k, _)| src.import_notes || k.as_str() != "note").map(|(k, v)| (k.clone(), v.clone())).collect(),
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
            if src.import_notes {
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
    let root = clean_folder(&src.root);
    if !src.root.trim().is_empty() && !seen.is_empty() {
        let style = store.folders.entry(root).or_default();
        if style.icon.is_empty() {
            style.icon = "vmware".into();
        }
    }
    st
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
        let vms = fetch_with_login(&src, &env["VCENTER_USER"], &env["VCENTER_PASSWORD"]).unwrap();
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
