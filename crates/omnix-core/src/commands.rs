//! Comandi delle connessioni (menu contestuale › Comandi): modello dei comandi
//! personalizzabili e l'azione integrata Accendi (Wake-on-LAN). L'esecuzione dipende dalla
//! piattaforma e sta nell'applicazione.

use serde::{Deserialize, Serialize};

use crate::store::{Connection, Protocol};

/// Dove gira il comando e come si vede il risultato.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Sul server con ssh (senza terminale), risultato in una finestra.
    #[default]
    RemoteOutput,
    /// Sul server, in una nuova scheda terminale (comandi interattivi: htop, sudo…).
    RemoteTerminal,
    /// Su questo PC, risultato in una finestra.
    LocalOutput,
    /// Su questo PC, in una finestra del prompt dei comandi che resta aperta.
    LocalConsole,
    /// Su questo PC: avvia il programma e basta.
    LocalLaunch,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::RemoteOutput, Kind::RemoteTerminal, Kind::LocalOutput, Kind::LocalConsole, Kind::LocalLaunch];
    pub fn label(self) -> &'static str {
        match self {
            Kind::RemoteOutput => t!("Sul server - risultato in una finestra", "On the server - result in a window"),
            Kind::RemoteTerminal => t!("Sul server - in una nuova scheda terminale", "On the server - in a new terminal tab"),
            Kind::LocalOutput => t!("Su questo PC - risultato in una finestra", "On this PC - result in a window"),
            Kind::LocalConsole => t!("Su questo PC - nel prompt dei comandi", "On this PC - in a command prompt"),
            Kind::LocalLaunch => t!("Su questo PC - avvia il programma", "On this PC - start the program"),
        }
    }
    pub fn remote(self) -> bool {
        matches!(self, Kind::RemoteOutput | Kind::RemoteTerminal)
    }
}

/// Comando personalizzato.
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct Command {
    pub name: String,
    pub kind: Kind,
    /// Testo del comando, con i segnaposto ({host}, {user}…).
    pub template: String,
    /// Protocolli delle connessioni su cui compare (vuoto = tutti).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub protocols: Vec<Protocol>,
    /// Chiede conferma prima di eseguirlo (riavvio, spegnimento…).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub confirm: bool,
}

impl Command {
    fn new(name: &str, kind: Kind, template: &str, protocols: &[Protocol], confirm: bool) -> Command {
        Command { name: name.into(), kind, template: template.into(), protocols: protocols.to_vec(), confirm }
    }

    /// Compare nel menu di questa connessione?
    pub fn applies(&self, c: &Connection) -> bool {
        if c.protocol == Protocol::Local {
            // Sul terminale locale non c'è un computer remoto: niente comandi via SSH né quelli
            // che usano host, porta o utente.
            let remote_ph = ["{target}", "{user}", "{host}", "{port}", "{mac}"].iter().any(|p| self.template.contains(p));
            if self.kind.remote() || remote_ph {
                return false;
            }
        }
        self.protocols.is_empty() || self.protocols.contains(&c.protocol)
    }

    /// Riga dell'elenco nella finestra Comandi.
    pub fn summary(&self) -> String {
        let protos = if self.protocols.is_empty() || self.protocols.len() == Protocol::ALL.len() {
            t!("tutte", "all").to_string()
        } else {
            self.protocols.iter().map(|p| p.label()).collect::<Vec<_>>().join(", ")
        };
        let where_ = if self.kind.remote() { t!("server", "server") } else { t!("PC", "PC") };
        format!("{}\t{where_}  ·  {protos}  ·  {}", self.name, self.template.lines().next().unwrap_or(""))
    }
}

/// Comandi proposti la prima volta (modificabili ed eliminabili).
pub fn defaults() -> Vec<Command> {
    use Kind::*;
    use Protocol::*;
    vec![
        Command::new(t!("Spazio disco", "Disk space"), RemoteOutput, "df -h", &[Ssh], false),
        Command::new(t!("CPU e processi", "CPU and processes"), RemoteOutput, "top -b -n 1 | head -n 30", &[Ssh], false),
        Command::new(t!("Memoria", "Memory"), RemoteOutput, "free -h", &[Ssh], false),
        Command::new(t!("Uptime e carico", "Uptime and load"), RemoteOutput, "uptime", &[Ssh], false),
        Command::new("htop", RemoteTerminal, "htop || top", &[Ssh], false),
        Command::new(t!("Riavvia", "Reboot"), RemoteTerminal, "sudo reboot", &[Ssh], true),
        Command::new("Ping", LocalConsole, "ping -t {host}", &[], false),
        Command::new(t!("Verifica la porta", "Test the port"), LocalOutput, "powershell -NoProfile -Command \"Test-NetConnection {host} -Port {port} | Format-List\"", &[], false),
    ]
}

/// Segnaposto dei comandi.
pub fn placeholder_help() -> &'static str {
    t!(
        "{host}, {user}, {port}, {name} (nome della connessione), {target} = utente@host, {mac}",
        "{host}, {user}, {port}, {name} (connection name), {target} = user@host, {mac}"
    )
}

pub fn expand(c: &Connection, t: &str) -> String {
    let target = if c.username.trim().is_empty() { c.host.trim().to_string() } else { format!("{}@{}", c.username.trim(), c.host.trim()) };
    t.trim()
        .replace("{target}", &target)
        .replace("{user}", c.username.trim())
        .replace("{host}", c.host.trim())
        .replace("{port}", &c.effective_port().to_string())
        .replace("{name}", &c.display_name())
        .replace("{mac}", &c.mac)
}

// ------------------------------------------------------------------ Wake-on-LAN

/// MAC address in qualunque forma comune (00:11:22:33:44:55, 00-11-…, 0011.2233.4455,
/// 001122334455).
pub fn parse_mac(s: &str) -> Option<[u8; 6]> {
    let hex: String = s.chars().filter(|c| !matches!(c, ':' | '-' | '.' | ' ')).collect();
    if hex.len() != 12 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut mac = [0u8; 6];
    for (i, b) in mac.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(mac)
}

/// Forma con cui si salva il MAC: "00:11:22:AA:BB:CC".
pub fn format_mac(mac: &[u8; 6]) -> String {
    mac.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// Pacchetto magico: 6 byte 0xFF e poi il MAC ripetuto 16 volte.
pub fn magic_packet(mac: &[u8; 6]) -> [u8; 102] {
    let mut p = [0xFFu8; 102];
    for i in 0..16 {
        p[6 + i * 6..12 + i * 6].copy_from_slice(mac);
    }
    p
}

/// Indirizzi a cui mandare il pacchetto: il broadcast della rete locale e, se l'host è un IPv4
/// (o si risolve in uno), il broadcast della sua rete /24 (attraversa i router che lo permettono).
fn wol_targets(host: &str) -> Vec<std::net::SocketAddr> {
    use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs};
    let mut v: Vec<SocketAddr> = vec![SocketAddr::from((Ipv4Addr::BROADCAST, 9))];
    let ip = host.trim().parse::<Ipv4Addr>().ok().or_else(|| {
        (host.trim(), 9).to_socket_addrs().ok()?.find_map(|a| match a {
            SocketAddr::V4(a) => Some(*a.ip()),
            _ => None,
        })
    });
    if let Some(ip) = ip {
        let o = ip.octets();
        let b = Ipv4Addr::new(o[0], o[1], o[2], 255);
        if !ip.is_loopback() && b != Ipv4Addr::BROADCAST {
            v.push(SocketAddr::from((b, 9)));
        }
    }
    v
}

/// Manda il pacchetto magico per la connessione. Restituisce gli indirizzi usati.
pub fn wake(c: &Connection) -> Result<String, String> {
    let mac = parse_mac(&c.mac).ok_or_else(|| tf!("MAC address non valido: «{}»", "Invalid MAC address: \"{}\"", c.mac))?;
    let sock = std::net::UdpSocket::bind(("0.0.0.0", 0)).map_err(|e| e.to_string())?;
    sock.set_broadcast(true).map_err(|e| e.to_string())?;
    let packet = magic_packet(&mac);
    let mut sent = Vec::new();
    let mut last_err = None;
    for t in wol_targets(&c.host) {
        match sock.send_to(&packet, t) {
            Ok(_) => sent.push(t.ip().to_string()),
            Err(e) => last_err = Some(e.to_string()),
        }
    }
    if sent.is_empty() {
        return Err(last_err.unwrap_or_default());
    }
    Ok(sent.join(", "))
}

/// Il Wake-on-LAN ha senso per la connessione? (Non per le VM di vCenter.)
pub fn wol_applies(c: &Connection) -> bool {
    c.protocol.is_remote() && !(c.is_synced() && c.vm.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_forms() {
        let m = [0x00, 0x11, 0x22, 0xAA, 0xBB, 0xCC];
        for s in ["00:11:22:aa:bb:cc", "00-11-22-AA-BB-CC", "0011.22aa.bbcc", "001122AABBCC", " 00 11 22 aa bb cc "] {
            assert_eq!(parse_mac(s), Some(m), "{s}");
        }
        assert_eq!(parse_mac("00:11:22:aa:bb"), None);
        assert_eq!(parse_mac("00:11:22:aa:bb:zz"), None);
        assert_eq!(format_mac(&m), "00:11:22:AA:BB:CC");
    }

    #[test]
    fn packet() {
        let m = [1, 2, 3, 4, 5, 6];
        let p = magic_packet(&m);
        assert!(p[..6].iter().all(|&b| b == 0xFF));
        for i in 0..16 {
            assert_eq!(&p[6 + i * 6..12 + i * 6], &m);
        }
    }

    #[test]
    fn placeholders() {
        let mut c = Connection::new(Protocol::Ssh);
        c.host = "srv".into();
        c.username = "root".into();
        c.mac = "00:11:22:33:44:55".into();
        assert_eq!(expand(&c, "ssh {target} -p {port} # {mac}"), "ssh root@srv -p 22 # 00:11:22:33:44:55");
    }

    #[test]
    fn broadcast_targets() {
        let t = wol_targets("192.168.10.50");
        assert_eq!(t.len(), 2);
        assert_eq!(t[1].to_string(), "192.168.10.255:9");
    }
}
