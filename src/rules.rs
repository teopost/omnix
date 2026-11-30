//! Regole automatiche: "se la connessione soddisfa queste condizioni, usa questa credenziale
//! (e/o questo colore, questa icona)".
//!
//! Le regole non vengono scritte nelle connessioni: si valutano ogni volta. Così le VM che
//! arrivano dal vCenter sono subito a posto, e modificare o cancellare una regola ha effetto
//! immediato ovunque. Un valore impostato a mano sulla connessione vince sempre.

use serde::{Deserialize, Serialize};

use crate::store::{Connection, Protocol};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    #[default]
    Is,
    IsNot,
    Contains,
    NotContains,
    StartsWith,
    EndsWith,
    Empty,
    NotEmpty,
}

impl Op {
    pub const ALL: [Op; 8] = [Op::Is, Op::IsNot, Op::Contains, Op::NotContains, Op::StartsWith, Op::EndsWith, Op::Empty, Op::NotEmpty];

    pub fn label(self) -> &'static str {
        match self {
            Op::Is => t!("è", "is"),
            Op::IsNot => t!("non è", "is not"),
            Op::Contains => t!("contiene", "contains"),
            Op::NotContains => t!("non contiene", "does not contain"),
            Op::StartsWith => t!("inizia con", "starts with"),
            Op::EndsWith => t!("finisce con", "ends with"),
            Op::Empty => t!("è vuoto", "is empty"),
            Op::NotEmpty => t!("non è vuoto", "is not empty"),
        }
    }

    pub fn needs_value(self) -> bool {
        !matches!(self, Op::Empty | Op::NotEmpty)
    }
}

/// Campi fissi su cui si può filtrare (chiave, etichetta italiana). I custom attribute del
/// vCenter usano la chiave "attr:<nome>". Per il testo nella lingua corrente usare
/// `field_label()`.
pub const FIELDS: &[(&str, &str)] = &[
    ("name", "Nome"),
    ("host", "Host"),
    ("domain", "Dominio"),
    ("folder", "Cartella"),
    ("protocol", "Protocollo"),
    ("os", "Sistema operativo"),
    ("origin", "Origine"),
    ("power", "Stato VM"),
    ("onepassword", "Elemento 1Password"),
];

pub const ATTR_PREFIX: &str = "attr:";

/// Etichette inglesi dei campi di `FIELDS`.
const FIELDS_EN: &[(&str, &str)] = &[
    ("name", "Name"),
    ("host", "Host"),
    ("domain", "Domain"),
    ("folder", "Folder"),
    ("protocol", "Protocol"),
    ("os", "Operating system"),
    ("origin", "Source"),
    ("power", "VM state"),
    ("onepassword", "1Password item"),
];

/// Etichetta di un campo nella lingua corrente.
pub fn field_label(key: &str) -> String {
    if let Some(a) = key.strip_prefix(ATTR_PREFIX) {
        return tf!("Attributo «{a}»", "Attribute \"{a}\"");
    }
    let table = t!(FIELDS, FIELDS_EN);
    table.iter().find(|f| f.0 == key).map(|f| f.1.to_string()).unwrap_or_else(|| key.to_string())
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct Cond {
    pub field: String,
    pub op: Op,
    pub value: String,
}

impl Cond {
    pub fn new(field: &str, op: Op, value: &str) -> Cond {
        Cond { field: field.into(), op, value: value.into() }
    }

    /// Condizione compilata a metà (campo mancante o valore vuoto): viene ignorata.
    pub fn is_complete(&self) -> bool {
        !self.field.is_empty() && (!self.op.needs_value() || !self.value.trim().is_empty())
    }

    pub fn matches(&self, c: &Connection) -> bool {
        let v = value_of(c, &self.field).to_lowercase();
        let want = self.value.trim().to_lowercase();
        // Su dominio e cartella "è" comprende anche sottodomini e sottocartelle.
        let is = |v: &str| match self.field.as_str() {
            "domain" => {
                let w = want.trim_start_matches('.');
                v == w || v.ends_with(&format!(".{w}"))
            }
            "folder" => {
                let w = want.trim_matches('/');
                v == w || v.starts_with(&format!("{w}/"))
            }
            _ => v == want,
        };
        match self.op {
            Op::Is => is(&v),
            Op::IsNot => !is(&v),
            Op::Contains => v.contains(&want),
            Op::NotContains => !v.contains(&want),
            Op::StartsWith => v.starts_with(&want),
            Op::EndsWith => v.ends_with(&want),
            Op::Empty => v.trim().is_empty(),
            Op::NotEmpty => !v.trim().is_empty(),
        }
    }

    pub fn describe(&self) -> String {
        if self.op.needs_value() {
            tf!("{} {} «{}»", "{} {} \"{}\"", field_label(&self.field), self.op.label(), self.value.trim())
        } else {
            format!("{} {}", field_label(&self.field), self.op.label())
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Rule {
    pub id: u64,
    pub name: String,
    pub enabled: bool,
    /// true = basta una condizione; false = servono tutte.
    pub any: bool,
    pub conds: Vec<Cond>,
    /// Profilo credenziali da usare (0 = la regola non tocca la credenziale).
    pub credential: u64,
    /// Chiave di `look::COLORS` (vuoto = invariato).
    pub color: String,
    /// Chiave di `look::ICONS` (vuoto = invariata).
    pub icon: String,
}

impl Default for Rule {
    fn default() -> Self {
        Rule { id: 0, name: String::new(), enabled: true, any: false, conds: Vec::new(), credential: 0, color: String::new(), icon: String::new() }
    }
}

impl Rule {
    /// Una regola senza condizioni (complete) vale per tutte le connessioni.
    pub fn matches(&self, c: &Connection) -> bool {
        let mut conds = self.conds.iter().filter(|k| k.is_complete()).peekable();
        if conds.peek().is_none() {
            return true;
        }
        if self.any {
            conds.any(|k| k.matches(c))
        } else {
            conds.all(|k| k.matches(c))
        }
    }

    /// Nome, o una descrizione delle condizioni se non ne ha uno.
    pub fn title(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.trim().to_string();
        }
        let conds: Vec<String> = self.conds.iter().filter(|c| c.is_complete()).map(|c| c.describe()).collect();
        if conds.is_empty() {
            t!("Tutte le connessioni", "All connections").into()
        } else {
            conds.join(if self.any { t!(" o ", " or ") } else { t!(" e ", " and ") })
        }
    }

    pub fn has_action(&self) -> bool {
        self.credential != 0 || !self.color.is_empty() || !self.icon.is_empty()
    }
}

/// Valore di un campo della connessione, come testo.
pub fn value_of(c: &Connection, field: &str) -> String {
    if let Some(a) = field.strip_prefix(ATTR_PREFIX) {
        return c.vm.as_ref().and_then(|vm| crate::vcenter::field(&vm.fields, a)).cloned().unwrap_or_default();
    }
    match field {
        "name" => c.display_name(),
        "host" => c.host.clone(),
        "domain" => domain_of(c),
        "folder" => c.group.clone(),
        "protocol" => match c.protocol {
            Protocol::Rdp => "RDP".into(),
            Protocol::Ssh => "SSH".into(),
        },
        "os" => c.vm.as_ref().map(|v| v.guest_os.clone()).unwrap_or_default(),
        "origin" => c.vm.as_ref().map(|v| v.vcenter.clone()).filter(|v| !v.is_empty()).unwrap_or_else(|| "Manuale".into()),
        "onepassword" => c.op_link.as_ref().map(|l| l.title.clone()).unwrap_or_default(),
        "power" => match &c.vm {
            Some(vm) if vm.powered_on() => "accesa".into(),
            Some(_) => "spenta".into(),
            None => String::new(),
        },
        _ => String::new(),
    }
}

/// Dominio DNS: dal nome DNS del guest se la VM viene dal vCenter, altrimenti dall'host.
fn domain_of(c: &Connection) -> String {
    let name = c.vm.as_ref().map(|v| v.dns_name.as_str()).filter(|n| !n.is_empty()).unwrap_or(&c.host);
    if name.parse::<std::net::IpAddr>().is_ok() {
        return String::new();
    }
    name.split_once('.').map(|(_, d)| d.to_lowercase()).unwrap_or_default()
}

/// Prima regola attiva che corrisponde e imposta qualcosa secondo `pick`.
fn first<'a, T>(rules: &'a [Rule], c: &Connection, pick: impl Fn(&'a Rule) -> Option<T>) -> Option<(T, &'a Rule)> {
    rules.iter().filter(|r| r.enabled).find_map(|r| pick(r).filter(|_| r.matches(c)).map(|v| (v, r)))
}

/// Credenziale effettiva e regola che la fornisce (None = scelta sulla connessione).
pub fn credential<'a>(rules: &'a [Rule], c: &Connection) -> (u64, Option<&'a Rule>) {
    if c.credential_manual {
        return (c.credential, None);
    }
    match first(rules, c, |r| (r.credential != 0).then_some(r.credential)) {
        Some((id, r)) => (id, Some(r)),
        None => (c.credential, None),
    }
}

pub fn color<'a>(rules: &'a [Rule], c: &Connection) -> Option<&'a str> {
    first(rules, c, |r| (!r.color.is_empty()).then_some(r.color.as_str())).map(|(v, _)| v)
}

pub fn icon<'a>(rules: &'a [Rule], c: &Connection) -> Option<&'a str> {
    first(rules, c, |r| (!r.icon.is_empty()).then_some(r.icon.as_str())).map(|(v, _)| v)
}

/// Nomi dei custom attribute presenti sulle connessioni (per le tendine dell'editor).
pub fn known_attributes(conns: &[Connection]) -> Vec<String> {
    let mut v: Vec<String> = conns.iter().filter_map(|c| c.vm.as_ref()).flat_map(|vm| vm.fields.keys().cloned()).filter(|k| k != "note").collect();
    v.sort();
    v.dedup();
    v
}

/// Valori distinti di un campo, dal più frequente.
pub fn known_values(conns: &[Connection], field: &str) -> Vec<(String, usize)> {
    let mut m: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for c in conns {
        let v = value_of(c, field);
        if !v.trim().is_empty() {
            *m.entry(v).or_default() += 1;
        }
    }
    let mut v: Vec<(String, usize)> = m.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vcenter::VmInfo;

    fn vm_conn(name: &str, dns: &str, proto: Protocol, company: &str) -> Connection {
        let mut c = Connection::new(proto);
        c.name = name.into();
        c.host = dns.into();
        c.group = "vCenter/Contoso/TECH".into();
        c.source = format!("vc:2:{name}");
        let mut vm = VmInfo { vcenter: "Main vCenter".into(), dns_name: dns.into(), power_state: "poweredOn".into(), guest_os: "Microsoft Windows Server 2019".into(), ..Default::default() };
        if !company.is_empty() {
            vm.fields.insert("company".into(), company.into());
        }
        c.vm = Some(vm);
        c
    }

    #[test]
    fn conditions() {
        let c = vm_conn("DC01", "DC01.contoso.local", Protocol::Rdp, "Contoso S.p.A.");
        assert!(Cond::new("domain", Op::Is, "contoso.local").matches(&c));
        assert!(Cond::new("domain", Op::Is, ".CONTOSO.local").matches(&c));
        assert!(Cond::new("domain", Op::Is, "local").matches(&c), "sottodominio");
        assert!(!Cond::new("domain", Op::Is, "orsa.local").matches(&c), "non è un sottodominio");
        assert!(Cond::new("folder", Op::Is, "vCenter/Contoso").matches(&c));
        assert!(!Cond::new("folder", Op::Is, "vCenter/Hors").matches(&c));
        assert!(Cond::new("attr:Company", Op::StartsWith, "contoso").matches(&c));
        assert!(Cond::new("attr:bu", Op::Empty, "").matches(&c));
        assert!(Cond::new("protocol", Op::Is, "rdp").matches(&c));
        assert!(Cond::new("os", Op::Contains, "windows").matches(&c));
        assert!(Cond::new("origin", Op::Is, "Main vCenter").matches(&c));
        assert!(Cond::new("power", Op::Is, "accesa").matches(&c));
        let mut ip = Connection::new(Protocol::Ssh);
        ip.host = "10.0.0.1".into();
        assert_eq!(value_of(&ip, "domain"), "");
        assert_eq!(value_of(&ip, "origin"), "Manuale");
    }

    #[test]
    fn labels_follow_language() {
        let r = Rule { any: true, conds: vec![Cond::new("domain", Op::Is, "contoso.local"), Cond::new("attr:bu", Op::Empty, "")], ..Default::default() };
        assert_eq!(r.title(), "Dominio è «contoso.local» o Attributo «bu» è vuoto");
        crate::i18n::set(crate::i18n::Lang::En);
        assert_eq!(r.title(), "Domain is \"contoso.local\" or Attribute \"bu\" is empty");
        assert_eq!(field_label("power"), "VM state");
        assert_eq!(Rule::default().title(), "All connections");
        assert_eq!(FIELDS.len(), FIELDS_EN.len());
        assert!(FIELDS.iter().zip(FIELDS_EN).all(|(a, b)| a.0 == b.0));
        // I valori confrontati dalle condizioni non cambiano con la lingua.
        let mut ip = Connection::new(Protocol::Ssh);
        ip.host = "10.0.0.1".into();
        assert_eq!(value_of(&ip, "origin"), "Manuale");
        crate::i18n::set(crate::i18n::Lang::It);
    }

    #[test]
    fn resolution_order() {
        let rules = vec![
            Rule { id: 1, conds: vec![Cond::new("domain", Op::Is, "contoso.local")], credential: 100, ..Default::default() },
            Rule { id: 2, conds: vec![Cond::new("protocol", Op::Is, "RDP")], credential: 102, color: "red".into(), ..Default::default() },
            Rule { id: 3, enabled: false, credential: 999, ..Default::default() },
        ];
        let dc = vm_conn("dc", "dc.contoso.local", Protocol::Rdp, "");
        let other = vm_conn("x", "x.cliente.it", Protocol::Rdp, "");
        let linux = vm_conn("l", "l.cliente.it", Protocol::Ssh, "");
        assert_eq!(credential(&rules, &dc).0, 100);
        assert_eq!(credential(&rules, &dc).1.map(|r| r.id), Some(1));
        assert_eq!(credential(&rules, &other).0, 102);
        // Nessuna regola (la terza è disattivata): resta quella della connessione.
        assert_eq!(credential(&rules, &linux), (0, None));
        // La regola 1 non imposta il colore: lo prende dalla 2.
        assert_eq!(color(&rules, &dc), Some("red"));
        assert_eq!(icon(&rules, &dc), None);
        // Valore impostato a mano: vince sempre.
        let mut manual = dc.clone();
        manual.credential_manual = true;
        manual.credential = 0;
        assert_eq!(credential(&rules, &manual), (0, None));
        // "Almeno una" e regole senza condizioni.
        let any = Rule { any: true, conds: vec![Cond::new("name", Op::Is, "zzz"), Cond::new("name", Op::Is, "l")], ..Default::default() };
        assert!(any.matches(&linux) && !any.matches(&dc));
        let all = Rule { conds: vec![Cond::new("name", Op::Is, "")], ..Default::default() };
        assert!(all.matches(&dc), "condizioni incomplete ignorate: vale per tutte");
    }
}
