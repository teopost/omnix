//! Fine supporto (end of support) dei sistemi operativi delle VM.
//!
//! Le date vengono da endoflife.date (API pubblica, senza chiave): si scaricano solo i prodotti
//! che interessano, si tengono in cache in %APPDATA%\Omnix\eos-cache.json e si aggiornano una
//! volta al giorno. Al servizio vanno solo i nomi dei prodotti, mai nomi o indirizzi delle VM.
//!
//! Lo stato (supportato, in scadenza, fuori supporto) non si salva mai: si calcola ogni volta
//! confrontando le date con il giorno corrente, così una VM supportata oggi risulta fuori
//! supporto il giorno dopo la scadenza senza nessuna sincronizzazione.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// Prodotti di endoflife.date che si sanno riconoscere nei nomi dei sistemi operativi di VMware.
pub const PRODUCTS: &[&str] = &[
    "windows-server",
    "windows",
    "rhel",
    "centos",
    "debian",
    "ubuntu",
    "sles",
    "oracle-linux",
    "rocky-linux",
    "almalinux",
    "freebsd",
    "esxi",
];

const API: &str = "https://endoflife.date/api/v1/products/";
/// Età massima della cache prima di riscaricarla.
const MAX_AGE_SECS: u64 = 86_400;
/// Dopo un tentativo fallito si riprova non prima di questo intervallo.
const RETRY_SECS: u64 = 3_600;
/// "In scadenza": fine supporto entro questi giorni.
pub const WARN_DAYS: i64 = 180;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Cycle {
    /// Nome del ciclo in endoflife.date (es. "2012-r2", "8", "22.04").
    pub name: String,
    /// Nome leggibile (es. "Windows Server 2012 R2 (LTSC)").
    pub label: String,
    /// Fine del supporto (aggiornamenti di sicurezza), "AAAA-MM-GG" o vuoto.
    pub eol: String,
    /// Già fuori supporto secondo il servizio (anche senza data).
    pub is_eol: bool,
    /// Fine del supporto esteso a pagamento (ESU, ESM, ELS…), "AAAA-MM-GG" o vuoto.
    pub ext: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Cache {
    /// Ultimo download riuscito (secondi Unix).
    fetched: u64,
    products: BTreeMap<String, Vec<Cycle>>,
}

struct State {
    cache: Cache,
    loaded: bool,
    /// Ultimo tentativo di download (riuscito o no), per non riprovare di continuo.
    tried: u64,
}

static STATE: Mutex<State> = Mutex::new(State { cache: Cache { fetched: 0, products: BTreeMap::new() }, loaded: false, tried: 0 });

fn cache_path() -> std::path::PathBuf {
    crate::store::Store::local_dir().join("eos-cache.json")
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if !st.loaded {
        st.loaded = true;
        if let Ok(text) = std::fs::read_to_string(cache_path()) {
            if let Ok(c) = serde_json::from_str::<Cache>(&text) {
                st.cache = c;
            }
        }
    }
    f(&mut st)
}

/// True se conviene riscaricare le date (cache vecchia o assente, nessun tentativo recente).
/// Segna il tentativo: chi riceve true deve chiamare `refresh` (in un thread).
pub fn begin_refresh() -> bool {
    with_state(|st| {
        let t = now();
        if t.saturating_sub(st.cache.fetched) < MAX_AGE_SECS || t.saturating_sub(st.tried) < RETRY_SECS {
            return false;
        }
        st.tried = t;
        true
    })
}

/// Scarica le date da endoflife.date (bloccante). Restituisce i prodotti aggiornati.
pub fn refresh() -> Result<usize, String> {
    let http = crate::http::Http::new(false)?;
    let mut got: BTreeMap<String, Vec<Cycle>> = BTreeMap::new();
    let mut last_err = String::new();
    for p in PRODUCTS {
        match http.request("GET", &format!("{API}{p}"), &[("Accept", "application/json")], &[]) {
            Ok(r) if r.status == 200 => match parse_product(&r.text()) {
                Ok(c) => {
                    got.insert(p.to_string(), c);
                }
                Err(e) => last_err = e,
            },
            Ok(r) => last_err = format!("endoflife.date: HTTP {} ({p})", r.status),
            Err(e) => last_err = e,
        }
    }
    if got.is_empty() {
        return Err(if last_err.is_empty() { "endoflife.date: nessun dato".into() } else { last_err });
    }
    let n = got.len();
    let snapshot = with_state(|st| {
        // Un prodotto non scaricato questa volta tiene i dati precedenti.
        for (k, v) in got {
            st.cache.products.insert(k, v);
        }
        st.cache.fetched = now();
        st.cache.clone()
    });
    if let Ok(text) = serde_json::to_string(&snapshot) {
        let _ = std::fs::write(cache_path(), text);
    }
    Ok(n)
}

fn parse_product(text: &str) -> Result<Vec<Cycle>, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("endoflife.date: {e}"))?;
    let rel = v["result"]["releases"].as_array().ok_or("endoflife.date: risposta inattesa")?;
    let s = |x: &serde_json::Value| x.as_str().unwrap_or("").to_string();
    Ok(rel
        .iter()
        .map(|r| Cycle { name: s(&r["name"]), label: s(&r["label"]), eol: s(&r["eolFrom"]), is_eol: r["isEol"].as_bool().unwrap_or(false), ext: s(&r["eoesFrom"]) })
        .collect())
}

// ------------------------------------------------------------------ riconoscimento

/// Prima versione numerica dopo `prefix` (es. "rhel 8.6 (64-bit)" -> "8.6").
fn version_after(g: &str, prefix: &str) -> Option<String> {
    let rest = &g[g.find(prefix)? + prefix.len()..];
    let v: String = rest.trim_start().chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let v = v.trim_end_matches('.').to_string();
    if v.is_empty() { None } else { Some(v) }
}

/// Prodotto e versione di endoflife.date per il sistema operativo riportato da VMware
/// (es. "Microsoft Windows Server 2019 (64-bit)" -> ("windows-server", "2019")).
/// None se non si riesce a capire la versione: la VM risulta "Sconosciuto".
pub fn classify(guest_os: &str) -> Option<(&'static str, String)> {
    let g = guest_os.to_lowercase();
    // "Windows Server 2016 or later": tipo configurato, la versione vera non si sa.
    if g.contains("or later") || g.contains("o successiv") {
        return None;
    }
    if g.contains("windows server") || g.contains("windows small business server") {
        let has = |s: &str| g.contains(s);
        let c = if has("2025") {
            "2025"
        } else if has("2022") {
            "2022"
        } else if has("2019") {
            "2019"
        } else if has("2016") {
            "2016"
        } else if has("2012 r2") {
            "2012-r2"
        } else if has("2012") {
            "2012"
        } else if has("2008 r2") {
            "2008-r2-sp1"
        } else if has("2008") {
            "2008-sp2"
        } else if has("2003") {
            "2003-sp2"
        } else if has("2000") {
            "2000"
        } else {
            return None;
        };
        return Some(("windows-server", c.into()));
    }
    if g.contains("windows") {
        // Windows 10 e 11: serve la build (dai dati dettagliati del guest), altrimenti la data
        // non si può sapere.
        if let Some(c) = windows_client_cycle(&g) {
            return Some(("windows", c));
        }
        let c = if g.contains("windows 8.1") {
            "8.1"
        } else if g.contains("windows 8") {
            "8"
        } else if g.contains("windows 7") {
            "7-sp1"
        } else if g.contains("vista") {
            "6-sp2"
        } else if g.contains("windows xp") {
            "5-sp3"
        } else {
            return None;
        };
        return Some(("windows", c.into()));
    }
    if g.contains("stream") {
        return None;
    }
    let rules: &[(&str, &'static str)] = &[
        ("red hat enterprise linux", "rhel"),
        ("centos", "centos"),
        ("debian gnu/linux", "debian"),
        ("debian", "debian"),
        ("ubuntu linux", "ubuntu"),
        ("ubuntu", "ubuntu"),
        ("suse linux enterprise server", "sles"),
        ("suse linux enterprise", "sles"),
        ("oracle linux", "oracle-linux"),
        ("rocky linux", "rocky-linux"),
        ("almalinux", "almalinux"),
        ("freebsd", "freebsd"),
        ("vmware esxi", "esxi"),
    ];
    for (prefix, product) in rules {
        if g.contains(prefix) {
            let v = version_after(&g, prefix)?;
            // SLES: "15 SP5" -> "15.5" (i cicli di endoflife.date sono per service pack).
            if *product == "sles" && !v.contains('.') {
                if let Some(sp) = version_after(&g, &format!("{v} sp")) {
                    return Some((product, format!("{v}.{sp}")));
                }
            }
            return Some((*product, v));
        }
    }
    None
}

/// Ciclo di Windows 10/11 dalla build ("windows 10 enterprise, 64-bit (build 19045)").
/// Più alternative separate da '|', dalla più precisa: edizione Enterprise/LTSC o no.
fn windows_client_cycle(g: &str) -> Option<String> {
    let build: u32 = version_after(g, "build")?.split('.').next()?.parse().ok()?;
    let release = match build {
        10240 => "10-1507",
        10586 => "10-1511",
        14393 => "10-1607",
        15063 => "10-1703",
        16299 => "10-1709",
        17134 => "10-1803",
        17763 => "10-1809",
        18362 => "10-1903",
        18363 => "10-1909",
        19041 => "10-2004",
        19042 => "10-20h2",
        19043 => "10-21h1",
        19044 => "10-21h2",
        19045 => "10-22h2",
        22000 => "11-21h2",
        22621 => "11-22h2",
        22631 => "11-23h2",
        26100 => "11-24h2",
        26200 => "11-25h2",
        _ => return None,
    };
    let enterprise = g.contains("enterprise") || g.contains("education");
    let ltsc = g.contains("ltsc") || g.contains("ltsb");
    let mut alts = Vec::new();
    if ltsc {
        alts.push(format!("{release}-e-lts"));
    }
    alts.push(format!("{release}-{}", if enterprise { "e" } else { "w" }));
    alts.push(release.to_string());
    Some(alts.join("|"))
}

// ------------------------------------------------------------------ stato

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Expired,
    Expiring,
    Supported,
    Unknown,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Supported => t!("Supportato", "Supported"),
            Status::Expiring => t!("In scadenza", "Expiring"),
            Status::Expired => t!("Fuori supporto", "Out of support"),
            Status::Unknown => t!("Sconosciuto", "Unknown"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Eos {
    pub status: Status,
    /// Fine supporto "AAAA-MM-GG" (vuota se non nota).
    pub eol: String,
    /// Fine del supporto esteso a pagamento, se c'è.
    pub ext: String,
    /// Nome del ciclo secondo endoflife.date.
    pub label: String,
}

impl Eos {
    fn unknown() -> Eos {
        Eos { status: Status::Unknown, eol: String::new(), ext: String::new(), label: String::new() }
    }

    /// Testo breve per tabelle e schede: "fino al 09/01/2029", "dal 10/10/2023 (ESU fino al …)".
    pub fn detail(&self, today: i64) -> String {
        let ext = || if self.ext.is_empty() { String::new() } else { tf!(" (esteso fino al {})", " (extended until {})", it_date(&self.ext)) };
        match self.status {
            Status::Unknown => String::new(),
            Status::Expired if self.eol.is_empty() => t!("fuori supporto", "out of support").to_string() + &ext(),
            Status::Expired => tf!("dal {}", "since {}", it_date(&self.eol)) + &ext(),
            Status::Expiring => {
                let left = days_of(&self.eol).map(|d| d - today).unwrap_or(0);
                tf!("il {} (fra {left} giorni)", "on {} (in {left} days)", it_date(&self.eol)) + &ext()
            }
            Status::Supported if self.eol.is_empty() => t!("nessuna data di fine", "no end date").to_string(),
            Status::Supported => tf!("fino al {}", "until {}", it_date(&self.eol)),
        }
    }

    /// Stato e dettaglio insieme: "Fuori supporto, dal 10/10/2023".
    pub fn text(&self, today: i64) -> String {
        let d = self.detail(today);
        if d.is_empty() { self.status.label().to_string() } else { format!("{}, {d}", self.status.label()) }
    }

    /// Chiave di ordinamento: prima i fuori supporto, poi per data di fine.
    pub fn sort_key(&self) -> (Status, String) {
        (self.status, self.eol.clone())
    }
}

/// Fine supporto del sistema operativo `guest_os` alla data `today` (giorni dal 1970-01-01).
pub fn lookup(guest_os: &str, today: i64) -> Eos {
    let Some((product, version)) = classify(guest_os) else { return Eos::unknown() };
    with_state(|st| match st.cache.products.get(product) {
        Some(cycles) => evaluate(cycles, &version, today),
        None => Eos::unknown(),
    })
}

/// Stato del ciclo `version` fra quelli di un prodotto.
fn evaluate(cycles: &[Cycle], version: &str, today: i64) -> Eos {
    // Alternative (separate da '|'), ognuna esatta e poi accorciata ("22.04.3" -> "22.04", "8.6" -> "8").
    let Some(c) = version.split('|').find_map(|alt| {
        let parts: Vec<&str> = alt.split('.').collect();
        (1..=parts.len()).rev().find_map(|n| {
            let v = parts[..n].join(".");
            cycles.iter().find(|c| c.name == v)
        })
    }) else {
        return Eos::unknown();
    };
    let status = match days_of(&c.eol) {
        Some(d) if d <= today => Status::Expired,
        Some(d) if d - today <= WARN_DAYS => Status::Expiring,
        Some(_) => Status::Supported,
        None if c.is_eol => Status::Expired,
        None => Status::Supported,
    };
    Eos { status, eol: c.eol.clone(), ext: c.ext.clone(), label: c.label.clone() }
}

/// Giorni dal 1970-01-01 di una data "AAAA-MM-GG".
pub fn days_of(date: &str) -> Option<i64> {
    let mut it = date.splitn(3, '-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let d: i64 = it.next()?.get(..2)?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // Algoritmo "days from civil" (calendario gregoriano prolettico).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// "2023-10-10" -> "10/10/2023".
pub fn it_date(date: &str) -> String {
    let p: Vec<&str> = date.splitn(3, '-').collect();
    if p.len() == 3 { format!("{}/{}/{}", p[2], p[1], p[0]) } else { date.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_vmware_names() {
        let c = |s: &str| classify(s).map(|(p, v)| format!("{p} {v}"));
        assert_eq!(c("Microsoft Windows Server 2019 (64-bit)").as_deref(), Some("windows-server 2019"));
        assert_eq!(c("Microsoft Windows Server 2012 (64-bit)").as_deref(), Some("windows-server 2012"));
        assert_eq!(c("Microsoft Windows Server 2012 R2 (64-bit)").as_deref(), Some("windows-server 2012-r2"));
        assert_eq!(c("Microsoft Windows Server 2008 R2 (64-bit)").as_deref(), Some("windows-server 2008-r2-sp1"));
        assert_eq!(c("Microsoft Windows Server 2016 or later (64-bit)"), None);
        assert_eq!(c("Microsoft Windows 10 (64-bit)"), None);
        assert_eq!(c("Windows 10 Enterprise, 64-bit (Build 19045)").as_deref(), Some("windows 10-22h2-e|10-22h2"));
        assert_eq!(c("Windows 11 Pro, 64-bit (Build 22631.4602)").as_deref(), Some("windows 11-23h2-w|11-23h2"));
        assert_eq!(c("Windows 10 Enterprise LTSC 2021, 64-bit (Build 19044)").as_deref(), Some("windows 10-21h2-e-lts|10-21h2-e|10-21h2"));
        assert_eq!(c("Windows Server 2019 Standard, 64-bit (Build 17763.5458)").as_deref(), Some("windows-server 2019"));
        assert_eq!(c("SUSE Linux Enterprise Server 15 SP5").as_deref(), Some("sles 15.5"));
        assert_eq!(c("Microsoft Windows 7 (64-bit)").as_deref(), Some("windows 7-sp1"));
        assert_eq!(c("Ubuntu Linux (64-bit)"), None);
        assert_eq!(c("Ubuntu 22.04.3 LTS").as_deref(), Some("ubuntu 22.04.3"));
        assert_eq!(c("Oracle Linux 8 (64-bit)").as_deref(), Some("oracle-linux 8"));
        assert_eq!(c("CentOS 7 (64-bit)").as_deref(), Some("centos 7"));
        assert_eq!(c("Debian GNU/Linux 12 (64-bit)").as_deref(), Some("debian 12"));
        assert_eq!(c("Red Hat Enterprise Linux 9 (64-bit)").as_deref(), Some("rhel 9"));
        assert_eq!(c("SUSE Linux Enterprise 15 (64-bit)").as_deref(), Some("sles 15"));
        assert_eq!(c("FreeBSD 11 (64-bit)").as_deref(), Some("freebsd 11"));
        assert_eq!(c("Other 5.x Linux (64-bit)"), None);
        assert_eq!(c("VMware Photon OS (64-bit)"), None);
        assert_eq!(c(""), None);
    }

    #[test]
    fn status_depends_on_today() {
        let cycles = vec![
            Cycle { name: "2012".into(), eol: "2023-10-10".into(), ext: "2026-10-13".into(), ..Default::default() },
            Cycle { name: "2016".into(), eol: "2027-01-12".into(), ..Default::default() },
            Cycle { name: "8".into(), eol: "2029-07-01".into(), ..Default::default() },
            Cycle { name: "6".into(), is_eol: true, ..Default::default() },
        ];
        let day = |s: &str| days_of(s).unwrap();
        assert_eq!(evaluate(&cycles, "2012", day("2026-12-17")).status, Status::Expired);
        // La stessa VM cambia stato con il passare dei giorni, senza nessuna sincronizzazione.
        assert_eq!(evaluate(&cycles, "2016", day("2026-01-01")).status, Status::Supported);
        assert_eq!(evaluate(&cycles, "2016", day("2026-12-17")).status, Status::Expiring);
        assert_eq!(evaluate(&cycles, "2016", day("2027-01-11")).status, Status::Expiring);
        assert_eq!(evaluate(&cycles, "2016", day("2027-01-12")).status, Status::Expired);
        assert_eq!(evaluate(&cycles, "8.6", day("2026-12-17")).status, Status::Supported);
        assert_eq!(evaluate(&cycles, "6", day("2026-12-17")).status, Status::Expired);
        assert_eq!(evaluate(&cycles, "15", day("2026-12-17")).status, Status::Unknown);
        let ubuntu = vec![Cycle { name: "22.04".into(), eol: "2027-06-01".into(), ..Default::default() }];
        assert_eq!(evaluate(&ubuntu, "22.04.3", day("2026-12-17")).eol, "2027-06-01");
    }

    #[test]
    fn dates() {
        assert_eq!(days_of("1970-01-01"), Some(0));
        assert_eq!(days_of("2000-03-01"), Some(11_017));
        assert_eq!(days_of("2026-12-17T00:00:00Z"), Some(20_804));
        assert_eq!(days_of(""), None);
        assert_eq!(it_date("2023-10-10"), "10/10/2023");
    }

    #[test]
    fn parses_endoflife_response() {
        let json = r#"{"result":{"releases":[{"name":"2012","label":"Windows Server 2012 (LTSC)","isEol":true,"eolFrom":"2023-10-10","eoesFrom":"2026-10-13"},{"name":"2025","isEol":false,"eolFrom":"2034-11-14","eoesFrom":null}]}}"#;
        let c = parse_product(json).unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].ext, "2026-10-13");
        assert!(c[0].is_eol);
        assert_eq!(c[1].ext, "");
    }

    /// Prova dal vivo con endoflife.date: `cargo test live_endoflife -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_endoflife() {
        println!("prodotti scaricati: {}", refresh().unwrap());
        let today = (now() / 86_400) as i64;
        for os in [
            "Microsoft Windows Server 2025 (64-bit)",
            "Microsoft Windows Server 2022 (64-bit)",
            "Microsoft Windows Server 2019 (64-bit)",
            "Microsoft Windows Server 2016 (64-bit)",
            "Microsoft Windows Server 2012 (64-bit)",
            "Microsoft Windows Server 2008 R2 (64-bit)",
            "Microsoft Windows Server 2016 or later (64-bit)",
            "Ubuntu Linux (64-bit)",
            "Oracle Linux 8 (64-bit)",
            "FreeBSD 11 (64-bit)",
            "SUSE Linux Enterprise 15 (64-bit)",
            "Debian GNU/Linux 12 (64-bit)",
            "CentOS 7 (64-bit)",
            "CentOS 8 (64-bit)",
            "VMware ESXi 5.5",
            "Ubuntu 22.04.3 LTS",
            "Ubuntu 18.04.6 LTS",
            "SUSE Linux Enterprise Server 15 SP5",
            "Windows 10 Enterprise, 64-bit (Build 19045)",
            "Windows 11 Pro, 64-bit (Build 22631)",
        ] {
            println!("{os:50} -> {}", lookup(os, today).text(today));
        }
    }
}
