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
        let proto = if proto_s.contains("ssh") || proto_s.contains("terminal") || port == 22 { Protocol::Ssh } else { Protocol::Rdp };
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
