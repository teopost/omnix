//! Importazione connessioni da CSV (es. export di Remote Desktop Manager / Royal TS).
//! Le colonne vengono riconosciute dal nome dell'intestazione, in modo tollerante.

use crate::store::{Connection, Protocol};

fn parse_line(line: &str, sep: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            c if c == sep && !quoted => out.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    out.push(cur);
    out.into_iter().map(|s| s.trim().to_string()).collect()
}

pub fn import_csv(path: &str) -> Result<Vec<Connection>, String> {
    let raw = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&raw)).to_string();
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let header = lines.next().ok_or(t!("file vuoto", "empty file"))?;
    let sep = if header.matches(';').count() > header.matches(',').count() { ';' } else { ',' };
    let cols: Vec<String> = parse_line(header, sep).into_iter().map(|c| c.to_lowercase().replace([' ', '_'], "")).collect();
    let find = |names: &[&str]| cols.iter().position(|c| names.contains(&c.as_str()));
    let i_name = find(&["name", "nome", "displayname"]);
    let i_group = find(&["group", "folder", "cartella", "path", "groupname"]);
    let i_proto = find(&["protocol", "type", "connectiontype", "kind", "protocollo"]);
    let i_host = find(&["host", "hostname", "computername", "address", "server", "url", "ip"]).ok_or(t!("colonna host mancante", "missing host column"))?;
    let i_port = find(&["port", "porta"]);
    let i_user = find(&["username", "user", "utente", "login"]);
    let i_domain = find(&["domain", "dominio"]);
    let i_notes = find(&["description", "notes", "note", "descrizione"]);

    let mut out = Vec::new();
    for line in lines {
        let f = parse_line(line, sep);
        let get = |i: Option<usize>| i.and_then(|i| f.get(i)).cloned().unwrap_or_default();
        let host = get(Some(i_host));
        if host.is_empty() {
            continue;
        }
        let proto_s = get(i_proto).to_lowercase();
        let port: u16 = get(i_port).parse().unwrap_or(0);
        let proto = if proto_s.contains("vnc") || port == 5900 {
            Protocol::Vnc
        } else if proto_s.contains("ssh") || proto_s.contains("terminal") || port == 22 {
            Protocol::Ssh
        } else {
            Protocol::Rdp
        };
        let mut c = Connection::new(proto);
        c.name = get(i_name);
        c.group = get(i_group).replace('\\', "/");
        c.host = host;
        if port != 0 {
            c.port = port;
        }
        c.username = get(i_user);
        c.domain = get(i_domain);
        c.notes = get(i_notes);
        out.push(c);
    }
    Ok(out)
}


// ---------------------------------------------------------------- Remote Desktop Manager
//
// Export `.rdm` (XML): struttura completa (cartelle, host, utenti, voci credenziali e quali
// connessioni le usano), ma password cifrate da RDM e quindi non leggibili.
// Export CSV (dentro lo zip protetto che crea RDM): password in chiaro, ma senza i collegamenti
// alle voci credenziali. Si usano insieme: il `.rdm` per la struttura, il CSV per le password,
// abbinate per cartella e nome.

/// Connessione letta dall'export.
#[derive(Debug)]
pub struct RdmConn {
    pub conn: Connection,
    /// Password propria (dal CSV).
    pub password: Option<String>,
    /// ID della voce credenziale di RDM che la connessione usa.
    pub cred_ref: Option<String>,
    /// Cartella e nome come in RDM (per abbinare il CSV).
    key: (String, String),
}

/// Voce credenziale di RDM ("Nome utente e password"): diventa un profilo credenziali.
#[derive(Debug)]
pub struct RdmCred {
    pub id: String,
    pub name: String,
    pub username: String,
    pub domain: String,
    pub password: Option<String>,
    key: (String, String),
}

/// Risultato dell'importazione di un export di Remote Desktop Manager.
#[derive(Default, Debug)]
pub struct RdmImport {
    pub connections: Vec<RdmConn>,
    pub credentials: Vec<RdmCred>,
    /// Voci di tipi non gestiti (Web, VNC, VPN, tunnel…): tipo -> quante.
    pub skipped: std::collections::BTreeMap<String, usize>,
    /// Voci con una password salvata in RDM (proprie o delle voci credenziali).
    pub with_password: usize,
}

/// Cartella RDM ("Clienti\ACME") -> cartella Omnix ("RDM/Clienti/ACME"): '/' nei nomi
/// diventa '-', perché in Omnix separa le sottocartelle.
fn rdm_group(root: &str, g: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !root.is_empty() {
        parts.push(root.to_string());
    }
    parts.extend(g.split('\\').map(|p| p.trim().replace('/', "-")).filter(|p| !p.is_empty()));
    parts.join("/")
}

/// "DOMINIO\utente" -> ("DOMINIO", "utente"); "utente@dominio" resta com'è.
fn split_domain(user: &str) -> (String, String) {
    match user.split_once('\\') {
        Some((d, u)) if !d.is_empty() && !u.is_empty() => (d.to_string(), u.to_string()),
        _ => (String::new(), user.to_string()),
    }
}

/// "host:3390" -> ("host", 3390); IPv6 senza parentesi e host senza porta restano interi.
fn split_port(url: &str) -> (String, u16) {
    let url = url.trim().trim_start_matches("rdp://").trim_end_matches('/');
    if let Some((h, p)) = url.rsplit_once(':') {
        if !h.contains(':') || h.ends_with(']') {
            if let Ok(p) = p.parse::<u16>() {
                return (h.trim_matches(['[', ']']).to_string(), p);
            }
        }
    }
    (url.to_string(), 0)
}

fn norm_key(group: &str, name: &str) -> (String, String) {
    (group.trim().to_lowercase(), name.trim().to_lowercase())
}

/// Legge un export `.rdm` (XML: elementi `<Connection>` con `ConnectionType`, `Name`,
/// `Group`, e i dati RDP in `Url`/`RDP` o SSH in `Terminal`). Le connessioni finiscono sotto
/// la cartella `root`. Le password (cifrate da RDM) non vengono lette: arrivano dal CSV.
pub fn import_rdm(path: &str, root: &str) -> Result<RdmImport, String> {
    let raw = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&raw)).to_string();
    if !text.trim_start().starts_with('<') {
        return Err(t!(
            "il file non è un export .rdm leggibile (forse è protetto da una chiave): in Remote Desktop Manager esporta di nuovo in formato .rdm senza chiave di protezione.",
            "the file is not a readable .rdm export (maybe it is protected with a key): in Remote Desktop Manager export again as .rdm without a protection key."
        )
        .into());
    }
    let doc = roxmltree::Document::parse(&text).map_err(|e| e.to_string())?;
    fn child<'a, 'i>(n: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
        n.children().find(|c| c.has_tag_name(name))
    }
    fn text_of(n: roxmltree::Node, path: &str) -> String {
        let mut cur = Some(n);
        for p in path.split('/') {
            cur = cur.and_then(|c| child(c, p));
        }
        cur.and_then(|c| c.text()).unwrap_or_default().trim().to_string()
    }
    let has = |n: roxmltree::Node, path: &str| {
        let mut cur = Some(n);
        for p in path.split('/') {
            cur = cur.and_then(|c| child(c, p));
        }
        cur.is_some()
    };
    let mut out = RdmImport::default();
    let entries = doc.descendants().filter(|n| n.has_tag_name("Connection") && child(*n, "ConnectionType").is_some());
    for e in entries {
        let kind = text_of(e, "ConnectionType");
        let group_raw = text_of(e, "Group");
        let name = text_of(e, "Name");
        let proto = match kind.as_str() {
            "RDPConfigured" | "RDPFilename" => Protocol::Rdp,
            "SSHShell" | "SSH" | "Putty" => Protocol::Ssh,
            "VNC" => Protocol::Vnc,
            "Credential" => {
                let (dom, user) = split_domain(&text_of(e, "Credentials/UserName"));
                let domain = Some(text_of(e, "Credentials/Domain")).filter(|d| !d.is_empty()).unwrap_or(dom);
                out.with_password += has(e, "Credentials/SafePassword") as usize;
                out.credentials.push(RdmCred { id: text_of(e, "ID"), name: name.clone(), username: user, domain, password: None, key: norm_key(&group_raw, &name) });
                continue;
            }
            "Group" | "Root" => continue,
            _ => {
                *out.skipped.entry(kind).or_default() += 1;
                continue;
            }
        };
        let mut c = Connection::new(proto);
        c.name = name.clone();
        c.group = rdm_group(root, &group_raw);
        c.notes = text_of(e, "Description");
        let (user, has_pw) = match proto {
            Protocol::Rdp => {
                let (h, p) = split_port(&text_of(e, "Url"));
                c.host = h;
                c.port = p;
                c.redirect_drives = text_of(e, "UsesHardDrives").eq_ignore_ascii_case("true");
                c.domain = text_of(e, "RDP/Domain");
                c.start_program = text_of(e, "RDP/AlternateShell");
                c.start_dir = text_of(e, "RDP/ShellWorkingDirectory");
                (text_of(e, "RDP/UserName"), has(e, "RDP/SafePassword"))
            }
            Protocol::Ssh => {
                let t = child(e, "Terminal").or_else(|| child(e, "Putty"));
                let get = |name: &str| t.map(|t| text_of(t, name)).unwrap_or_default();
                c.host = get("Host");
                c.port = get("HostPort").parse::<u16>().ok().filter(|&p| p != 22).unwrap_or(0);
                c.identity_file = get("PrivateKeyFileName");
                (get("Username"), t.is_some_and(|t| child(t, "SafePassword").is_some()))
            }
            Protocol::Vnc => {
                let (h, p) = split_port(&Some(text_of(e, "VNC/Host")).filter(|h| !h.is_empty()).unwrap_or_else(|| text_of(e, "Url")));
                c.host = h;
                c.port = text_of(e, "VNC/Port").parse::<u16>().ok().or(Some(p)).filter(|&p| p != 0 && p != 5900).unwrap_or(0);
                (text_of(e, "VNC/MsUser"), has(e, "VNC/SafePassword") || has(e, "VNC/MsSafePassword"))
            }
            // Da RDM non arrivano terminali locali.
            Protocol::Local => continue,
        };
        if c.host.is_empty() {
            *out.skipped.entry(t!("senza host", "no host").to_string()).or_default() += 1;
            continue;
        }
        // RDP: "DOMINIO\utente" va nei due campi; SSH: l'utente resta com'è.
        let (dom, u) = split_domain(&user);
        if proto == Protocol::Rdp && !dom.is_empty() && c.domain.is_empty() {
            c.domain = dom;
            c.username = u;
        } else {
            c.username = user;
        }
        if c.name.is_empty() {
            c.name = c.host.clone();
        }
        out.with_password += has_pw as usize;
        let cred_ref = Some(text_of(e, "CredentialConnectionID")).filter(|s| !s.is_empty());
        out.connections.push(RdmConn { conn: c, password: None, cred_ref, key: norm_key(&group_raw, &name) });
    }
    // Solo le voci credenziali usate da qualche connessione importata.
    let used: std::collections::HashSet<&str> = out.connections.iter().filter_map(|c| c.cred_ref.as_deref()).collect();
    let used: std::collections::HashSet<String> = used.into_iter().map(String::from).collect();
    out.credentials.retain(|c| used.contains(&c.id));
    if out.connections.is_empty() && out.skipped.is_empty() {
        return Err(t!("nessuna voce di Remote Desktop Manager trovata nel file.", "no Remote Desktop Manager entries found in the file.").into());
    }
    Ok(out)
}

/// Lettura di un CSV con campi tra virgolette che possono contenere separatori e a capo.
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let first = text.lines().next().unwrap_or_default();
    let sep = if first.matches(';').count() > first.matches(',').count() { ';' } else { ',' };
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            c if c == sep && !quoted => row.push(std::mem::take(&mut cur)),
            '\r' if !quoted => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cur));
                if row.iter().any(|f| !f.is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() || !row.is_empty() {
        row.push(cur);
        rows.push(row);
    }
    rows
}

/// Quante password del CSV sono state abbinate.
#[derive(Default, Debug, PartialEq)]
pub struct CsvMatch {
    pub connections: usize,
    pub credentials: usize,
}

/// Aggiunge all'import le password dell'export CSV di RDM (colonne `ConnectionType`, `Name`,
/// `Group`, `Host`, `CredentialPassword`), abbinandole alle voci per cartella e nome.
pub fn apply_rdm_csv(imp: &mut RdmImport, path: &str) -> Result<CsvMatch, String> {
    let raw = std::fs::read(path).map_err(|e| e.to_string())?;
    if raw.starts_with(b"PK") {
        return Err(t!(
            "questo è lo zip creato da RDM: aprilo (es. con 7-Zip, usando la password scelta nell'export) e scegli il file .csv che contiene.",
            "this is the zip created by RDM: open it (e.g. with 7-Zip, using the password chosen for the export) and pick the .csv file inside."
        )
        .into());
    }
    let text = String::from_utf8_lossy(raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&raw)).to_string();
    let rows = parse_csv(&text);
    let (head, data) = rows.split_first().ok_or(t!("file vuoto", "empty file"))?;
    let col = |name: &str| head.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let (Some(i_type), Some(i_name), Some(i_group), Some(i_pw)) = (col("ConnectionType"), col("Name"), col("Group"), col("CredentialPassword")) else {
        return Err(t!(
            "non è un CSV di Remote Desktop Manager con le password (mancano le colonne ConnectionType, Name, Group o CredentialPassword: nell'export spunta \"Credenziali\").",
            "not a Remote Desktop Manager CSV with passwords (ConnectionType, Name, Group or CredentialPassword columns missing: tick \"Credentials\" in the export)."
        )
        .into());
    };
    let i_host = col("Host");
    // Categoria della riga: i nomi dei tipi sono tradotti nella lingua di RDM.
    #[derive(PartialEq)]
    enum Cat {
        Rdp,
        Ssh,
        Vnc,
        Other,
    }
    let cat = |t: &str| {
        let t = t.to_lowercase();
        if t.contains("vnc") {
            Cat::Vnc
        } else if t.contains("rdp") || t.contains("remote desktop") {
            Cat::Rdp
        } else if t.contains("ssh") && !t.contains("tunnel") && !t.contains("key") && !t.contains("chiave") {
            Cat::Ssh
        } else {
            Cat::Other
        }
    };
    let mut rows_by_key: std::collections::HashMap<(String, String), Vec<&Vec<String>>> = std::collections::HashMap::new();
    for r in data {
        let get = |i: usize| r.get(i).map(String::as_str).unwrap_or_default();
        rows_by_key.entry(norm_key(get(i_group), get(i_name))).or_default().push(r);
    }
    let get = |r: &Vec<String>, i: usize| r.get(i).cloned().unwrap_or_default();
    let mut m = CsvMatch::default();
    for c in &mut imp.connections {
        let want = match c.conn.protocol {
            Protocol::Rdp => Cat::Rdp,
            Protocol::Ssh => Cat::Ssh,
            Protocol::Vnc => Cat::Vnc,
            Protocol::Local => continue,
        };
        let Some(cands) = rows_by_key.get(&c.key) else { continue };
        let row = cands
            .iter()
            .filter(|r| cat(&get(r, i_type)) == want)
            .find(|r| i_host.map(|h| get(r, h)).is_none_or(|h| h.is_empty() || h.eq_ignore_ascii_case(&c.conn.host)));
        if let Some(pw) = row.map(|r| get(r, i_pw)).filter(|p| !p.is_empty()) {
            c.password = Some(pw);
            m.connections += 1;
        }
    }
    for cr in &mut imp.credentials {
        let Some(cands) = rows_by_key.get(&cr.key) else { continue };
        if let Some(pw) = cands.iter().filter(|r| cat(&get(r, i_type)) == Cat::Other).map(|r| get(r, i_pw)).find(|p| !p.is_empty()) {
            cr.password = Some(pw);
            m.credentials += 1;
        }
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version="1.0"?>
<RDMExport><Connections>
  <Connection>
    <ConnectionType>Group</ConnectionType><Group>Clienti\ACME</Group><Name>ACME</Name><ID>g1</ID>
  </Connection>
  <Connection>
    <ConnectionType>RDPConfigured</ConnectionType><Group>Clienti\ACME</Group><Name>DC01</Name><ID>r1</ID>
    <Url>dc01.acme.local:3390</Url><Description>controller</Description><UsesHardDrives>true</UsesHardDrives>
    <RDP><UserName>ACME\admin</UserName><SafePassword>xyz</SafePassword></RDP>
  </Connection>
  <Connection>
    <ConnectionType>SSHShell</ConnectionType><Group>Linux/Unix\Web</Group><Name>web-01</Name><ID>s1</ID>
    <CredentialConnectionID>c-1</CredentialConnectionID>
    <Terminal><Host>10.0.0.5</Host><HostPort>2222</HostPort><PrivateKeyFileName>C:\k\id</PrivateKeyFileName></Terminal>
  </Connection>
  <Connection>
    <ConnectionType>Credential</ConnectionType><Group>Credenziali</Group><Name>Root Linux</Name><ID>c-1</ID>
    <Credentials><UserName>root</UserName><SafePassword>abc</SafePassword></Credentials>
  </Connection>
  <Connection>
    <ConnectionType>Credential</ConnectionType><Group>Credenziali</Group><Name>Non usata</Name><ID>c-2</ID>
    <Credentials><UserName>x</UserName></Credentials>
  </Connection>
  <Connection><ConnectionType>WebBrowser</ConnectionType><Group>Web</Group><Name>portale</Name><Url>https://x</Url></Connection>
  <Connection><ConnectionType>SSHShell</ConnectionType><Group>X</Group><Name>vuota</Name><Terminal><HostPort>22</HostPort></Terminal></Connection>
</Connections></RDMExport>"#;

    const CSV: &str = "ConnectionType,SubMode,Name,Group,Description,Host,Port,CredentialUserName,CredentialDomain,CredentialPassword\r\n\
Cartella,0,ACME,Clienti\\ACME,,,,,,\r\n\
Microsoft Remote Desktop (RDP),0,DC01,Clienti\\ACME,\"riga 1\nriga 2, con virgola\",dc01.acme.local,3390,ACME\\admin,,\"p\"\"w,1\"\r\n\
Terminale SSH,0,web-01,Linux/Unix\\Web,,10.0.0.5,2222,,,\r\n\
Nome utente e password,0,Root Linux,Credenziali,,,,root,,s3cret\r\n";

    fn write(name: &str, s: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(name);
        std::fs::write(&p, s).unwrap();
        p
    }

    #[test]
    fn rdm() {
        let p = write("omnix-test.rdm", SAMPLE);
        let mut r = import_rdm(p.to_str().unwrap(), "RDM").unwrap();
        assert_eq!(r.connections.len(), 2);
        let dc = &r.connections[0].conn;
        assert_eq!((dc.protocol, dc.host.as_str(), dc.port), (Protocol::Rdp, "dc01.acme.local", 3390));
        assert_eq!((dc.domain.as_str(), dc.username.as_str()), ("ACME", "admin"));
        assert_eq!(dc.group, "RDM/Clienti/ACME");
        assert_eq!(dc.notes, "controller");
        assert!(dc.redirect_drives);
        let web = &r.connections[1];
        assert_eq!((web.conn.protocol, web.conn.host.as_str(), web.conn.port), (Protocol::Ssh, "10.0.0.5", 2222));
        assert_eq!(web.conn.group, "RDM/Linux-Unix/Web", "'/' nel nome della cartella");
        assert_eq!(web.conn.identity_file, r"C:\k\id");
        assert_eq!(web.cred_ref.as_deref(), Some("c-1"));
        assert_eq!(r.credentials.len(), 1, "solo le credenziali usate");
        assert_eq!((r.credentials[0].name.as_str(), r.credentials[0].username.as_str()), ("Root Linux", "root"));
        assert_eq!(r.skipped.get("WebBrowser"), Some(&1));
        assert_eq!(r.skipped.values().sum::<usize>(), 2, "WebBrowser + SSH senza host");
        assert_eq!(r.with_password, 2, "DC01 + Root Linux (la seconda voce credenziale non ha password)");

        // Password dal CSV (campo con virgolette, virgola e a capo nella descrizione).
        let c = write("omnix-test.csv", CSV);
        let m = apply_rdm_csv(&mut r, c.to_str().unwrap()).unwrap();
        assert_eq!(m, CsvMatch { connections: 1, credentials: 1 });
        assert_eq!(r.connections[0].password.as_deref(), Some("p\"w,1"));
        assert_eq!(r.connections[1].password, None, "web-01 usa la voce credenziale");
        assert_eq!(r.credentials[0].password.as_deref(), Some("s3cret"));

        let z = write("omnix-test.zip", "PK\x03\x04...");
        assert!(apply_rdm_csv(&mut r, z.to_str().unwrap()).is_err(), "zip non estratto");
        let x = write("omnix-test2.csv", "Name,Host\r\na,b\r\n");
        assert!(apply_rdm_csv(&mut r, x.to_str().unwrap()).is_err(), "CSV senza password");
        for f in [&p, &c, &z, &x] {
            let _ = std::fs::remove_file(f);
        }

        let e = write("omnix-test3.rdm", "QkFTRTY0IGNpZnJhdG8=");
        assert!(import_rdm(e.to_str().unwrap(), "RDM").is_err(), "export cifrato");
        let _ = std::fs::remove_file(&e);
    }

    /// Prova su export veri: OMNIX_RDM=file.rdm [OMNIX_RDM_CSV=file.csv]
    /// cargo test -- --ignored rdm_real --nocapture (stampa solo conteggi).
    #[test]
    #[ignore]
    fn rdm_real() {
        let path = std::env::var("OMNIX_RDM").unwrap();
        let mut r = import_rdm(&path, "RDM").unwrap();
        let rdp = r.connections.iter().filter(|c| c.conn.protocol == Protocol::Rdp).count();
        let folders: std::collections::BTreeSet<_> = r.connections.iter().map(|c| c.conn.group.clone()).collect();
        println!("connessioni {} (RDP {rdp}, SSH {}), cartelle {}", r.connections.len(), r.connections.len() - rdp, folders.len());
        println!("credenziali usate {}, connessioni collegate {}", r.credentials.len(), r.connections.iter().filter(|c| c.cred_ref.is_some()).count());
        println!("saltate {:?}, con password in RDM {}", r.skipped, r.with_password);
        if let Ok(csv) = std::env::var("OMNIX_RDM_CSV") {
            let m = apply_rdm_csv(&mut r, &csv).unwrap();
            println!("CSV: password abbinate a {} connessioni e {} credenziali", m.connections, m.credentials);
            let linked_ok = r.connections.iter().filter(|c| {
                c.password.is_some() || c.cred_ref.as_ref().is_some_and(|id| r.credentials.iter().any(|k| &k.id == id && k.password.is_some()))
            });
            println!("connessioni che avranno una password: {}", linked_ok.count());
        }
        assert!(r.connections.iter().all(|c| !c.conn.host.is_empty() && !c.conn.group.contains('\\')));
    }

    #[test]
    fn ports_and_domains() {
        assert_eq!(split_port("srv"), ("srv".into(), 0));
        assert_eq!(split_port("srv:3389"), ("srv".into(), 3389));
        assert_eq!(split_port("[fe80::1]:3390"), ("fe80::1".into(), 3390));
        assert_eq!(split_port("fe80::1"), ("fe80::1".into(), 0));
        assert_eq!(split_domain("DOM\\u"), ("DOM".into(), "u".into()));
        assert_eq!(split_domain("u@dom"), ("".into(), "u@dom".into()));
    }
}

// ---------------------------------------------------------------- unione con i dati

/// Esito dell'unione di un export RDM con le connessioni esistenti.
#[derive(Default, Debug, Clone)]
pub struct RdmMerge {
    pub added: usize,
    pub rdp: usize,
    pub duplicates: usize,
    pub updated: usize,
    pub profiles: usize,
    pub new_profiles: usize,
    pub profile_passwords: usize,
    pub conn_passwords: usize,
    pub linked: usize,
}

impl RdmMerge {
    /// Riepilogo per l'utente. `vault` = dove finiscono le password ("Portachiavi", "Gestione
    /// credenziali di Windows"); `csv` = abbinamenti del CSV se usato; `with_password` e
    /// `skipped` dall'import.
    pub fn message(&self, imp_with_password: usize, skipped: &std::collections::BTreeMap<String, usize>, csv: Option<&CsvMatch>, vault: &str) -> String {
        let mut msg = if self.added == 0 {
            t!("Nessuna connessione nuova da importare.", "No new connections to import.").to_string()
        } else {
            tf!(
                "Importate {} connessioni ({} RDP, {} SSH) nella cartella «RDM».",
                "Imported {} connections ({} RDP, {} SSH) into the \"RDM\" folder.",
                self.added,
                self.rdp,
                self.added - self.rdp
            )
        };
        if self.duplicates > 0 {
            msg += &tf!(
                "\nGià presenti, non duplicate: {} (completate: {}).",
                "\nAlready present, not duplicated: {} (completed: {}).",
                self.duplicates,
                self.updated
            );
        }
        if self.profiles > 0 {
            msg += &tf!(
                "\nProfili credenziali dalle voci di RDM: {} ({} nuovi), usati da {} connessioni.",
                "\nCredential profiles from RDM entries: {} ({} new), used by {} connections.",
                self.profiles,
                self.new_profiles,
                self.linked
            );
        }
        if let Some(m) = csv {
            msg += &tf!(
                "\nPassword salvate in {vault}: {} delle connessioni, {} dei profili (dal CSV: {} connessioni e {} credenziali abbinate).",
                "\nPasswords saved in {vault}: {} for connections, {} for profiles (from the CSV: {} connections and {} credentials matched).",
                self.conn_passwords,
                self.profile_passwords,
                m.connections,
                m.credentials
            );
        } else if imp_with_password > 0 {
            msg += t!(
                "\n\nPassword non importate: serve l'export CSV di RDM. Puoi rifare l'importazione con il CSV: le connessioni già importate vengono solo completate.",
                "\n\nPasswords not imported: the RDM CSV export is needed. You can import again with the CSV: connections already imported are just completed."
            );
        }
        if !skipped.is_empty() {
            let list: Vec<String> = skipped.iter().map(|(k, n)| format!("{k} {n}")).collect();
            msg += &tf!("\nVoci non importate (tipi non gestiti): {}.", "\nEntries not imported (unsupported types): {}.", list.join(", "));
        }
        msg
    }
}

/// Unisce un export RDM ai dati: le voci credenziali diventano profili (riusati se uguali), le
/// connessioni già presenti (stesso nome, host e porta) vengono solo completate con password e
/// profilo, senza toccare le scelte fatte a mano. Le password vanno nel portachiavi del sistema.
pub fn merge_rdm(store: &mut crate::store::Store, r: RdmImport) -> RdmMerge {
    use std::collections::HashMap;
    let mut m = RdmMerge { profiles: r.credentials.len(), ..Default::default() };
    let mut profile_of: HashMap<String, u64> = HashMap::new();
    for rc in &r.credentials {
        let existing = store.credentials.iter().find(|c| {
            c.name.eq_ignore_ascii_case(&rc.name) && c.username.eq_ignore_ascii_case(&rc.username) && c.domain.eq_ignore_ascii_case(&rc.domain)
        });
        let cred = match existing {
            Some(c) => c.clone(),
            None => {
                let c = crate::creds::Credential { id: store.alloc_id(), name: rc.name.clone(), username: rc.username.clone(), domain: rc.domain.clone(), ..Default::default() };
                store.credentials.push(c.clone());
                m.new_profiles += 1;
                c
            }
        };
        if let Some(pw) = &rc.password {
            if cred.source == crate::creds::CredSource::Local && cred.local_password().as_deref() != Some(pw.as_str()) {
                cred.set_local_password(Some(pw));
                m.profile_passwords += 1;
            }
        }
        profile_of.insert(rc.id.clone(), cred.id);
    }

    let key = |c: &Connection| (c.protocol == Protocol::Rdp, c.name.to_lowercase(), c.host.to_lowercase(), c.effective_port());
    let mut have: HashMap<_, u64> = store.connections.iter().map(|c| (key(c), c.id)).collect();
    for rc in r.connections {
        let profile = rc.cred_ref.as_ref().and_then(|id| profile_of.get(id)).copied();
        if let Some(&id) = have.get(&key(&rc.conn)) {
            m.duplicates += 1;
            let Some(c) = store.connections.iter_mut().find(|c| c.id == id) else { continue };
            let mut changed = false;
            if let Some(pw) = &rc.password {
                if c.password().is_none() {
                    c.set_password(Some(pw));
                    m.conn_passwords += 1;
                    changed = true;
                }
            }
            if let Some(pid) = profile {
                if !c.credential_manual && c.op_link.is_none() {
                    c.credential = pid;
                    c.credential_manual = true;
                    m.linked += 1;
                    changed = true;
                }
            }
            m.updated += changed as usize;
            continue;
        }
        let mut c = rc.conn;
        c.id = store.alloc_id();
        if let Some(pid) = profile {
            c.credential = pid;
            c.credential_manual = true;
            m.linked += 1;
        }
        if let Some(pw) = &rc.password {
            c.set_password(Some(pw));
            m.conn_passwords += 1;
        }
        m.rdp += (c.protocol == Protocol::Rdp) as usize;
        have.insert(key(&c), c.id);
        store.upsert(c);
        m.added += 1;
    }
    m
}

/// Aggiunge le connessioni lette da un CSV: restituisce quante.
pub fn merge_csv(store: &mut crate::store::Store, list: Vec<Connection>) -> usize {
    let n = list.len();
    for mut c in list {
        c.id = store.alloc_id();
        store.upsert(c);
    }
    n
}
