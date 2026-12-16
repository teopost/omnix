//! Comandi delle connessioni (menu contestuale › Comandi): comandi personalizzabili eseguiti
//! sul server (ssh senza terminale, o in una nuova scheda) o su questo PC, e l'azione integrata
//! Accendi (Wake-on-LAN).

use std::os::windows::process::CommandExt;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::creds::{CredSource, Credential};
use crate::store::{Connection, Protocol};
use crate::term::AskPass;

/// Risultato di un comando per la finestra principale: lParam = Box<Output>.
pub const WM_CMD_DONE: u32 = WM_APP + 360;

/// Tempo massimo di un comando con il risultato in una finestra.
const TIMEOUT_SECS: u64 = 60;
/// Output massimo mostrato (oltre si tronca).
const MAX_OUTPUT: usize = 512 * 1024;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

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

// ------------------------------------------------------------------ esecuzione

/// Esito di un comando con il risultato in una finestra.
pub struct Output {
    /// Indice del comando in `store.commands` e connessione, per "Riesegui".
    pub cmd_index: usize,
    pub conn_id: u64,
    pub conn_name: String,
    pub cmd_name: String,
    pub command: String,
    pub text: String,
    /// Codice di uscita (None = non avviato o interrotto per il tempo massimo).
    pub code: Option<i32>,
    pub secs: f32,
    /// Errore di avvio o tempo scaduto.
    pub error: Option<String>,
}

fn post(notify: isize, out: Output) {
    unsafe {
        let p = Box::into_raw(Box::new(out));
        if PostMessageW(Some(HWND(notify as *mut _)), WM_CMD_DONE, WPARAM(0), LPARAM(p as isize)).is_err() {
            drop(Box::from_raw(p));
        }
    }
}

/// Testo dell'output: UTF-8 se valido, altrimenti la code page OEM della console (cmd, ping…).
fn decode(b: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(b) {
        return s.to_string();
    }
    use windows::Win32::Globalization::{MultiByteToWideChar, CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS};
    unsafe {
        let n = MultiByteToWideChar(CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, None);
        if n <= 0 {
            return String::from_utf8_lossy(b).into_owned();
        }
        let mut wbuf = vec![0u16; n as usize];
        MultiByteToWideChar(CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, Some(&mut wbuf));
        String::from_utf16_lossy(&wbuf)
    }
}

/// Avvia `cmd`, raccoglie stdout e stderr (insieme, nell'ordine in cui arrivano per ciascuno)
/// e aspetta al massimo `TIMEOUT_SECS`.
fn run_capture(mut cmd: std::process::Command) -> (String, Option<i32>, Option<String>) {
    use std::io::Read;
    use std::process::Stdio;
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (String::new(), None, Some(tf!("Impossibile avviare il comando: {e}", "Could not start the command: {e}"))),
    };
    let reader = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut b);
            }
            b
        })
    };
    let out = reader(child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let err = reader(child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let start = std::time::Instant::now();
    let (code, timeout) = loop {
        match child.try_wait() {
            Ok(Some(st)) => break (st.code(), false),
            Ok(None) if start.elapsed().as_secs() >= TIMEOUT_SECS => {
                let _ = child.kill();
                let _ = child.wait();
                break (None, true);
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(_) => break (None, false),
        }
    };
    let mut text = decode(&out.join().unwrap_or_default());
    let e = decode(&err.join().unwrap_or_default());
    if !e.trim().is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&e);
    }
    if text.len() > MAX_OUTPUT {
        let mut cut = MAX_OUTPUT;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str(t!("\n… (output troncato)", "\n… (output truncated)"));
    }
    let error = timeout.then(|| {
        tf!(
            "Interrotto dopo {TIMEOUT_SECS} secondi: per i comandi che non finiscono da soli usa «in una nuova scheda terminale» o «nel prompt dei comandi».",
            "Stopped after {TIMEOUT_SECS} seconds: for commands that do not end on their own use \"in a new terminal tab\" or \"in a command prompt\"."
        )
    });
    (text, code, error)
}

/// Lavoro per un comando sul server con il risultato in una finestra.
pub struct RemoteJob {
    pub cmd_index: usize,
    pub cmd: Command,
    pub conn: Connection,
    /// Profilo di credenziali della connessione (regole, scelta a mano o elemento 1Password).
    pub cred: Option<Credential>,
    pub gw: Option<crate::gateway::Spec>,
}

/// Esegue il comando sul server con un ssh separato (stesse credenziali e stesso gateway della
/// sessione) in un thread; il risultato arriva con `WM_CMD_DONE`.
pub fn run_remote(notify: HWND, job: RemoteJob) {
    let notify = notify.0 as isize;
    std::thread::spawn(move || {
        let RemoteJob { cmd_index, cmd, mut conn, cred, gw } = job;
        let t = std::time::Instant::now();
        let mut out = Output {
            cmd_index,
            conn_id: conn.id,
            conn_name: conn.display_name(),
            cmd_name: cmd.name.clone(),
            command: String::new(),
            text: String::new(),
            code: None,
            secs: 0.0,
            error: None,
        };
        // Utente dal profilo (1Password: letto adesso, può chiedere Windows Hello).
        if let Some(cr) = &cred {
            match cr.quick_username() {
                Some(u) if !u.is_empty() => conn.username = u,
                _ => match cr.resolve(false) {
                    Ok(r) if !r.username.is_empty() => conn.username = r.username,
                    Ok(_) => {}
                    Err(e) => {
                        out.error = Some(e);
                        post(notify, out);
                        return;
                    }
                },
            }
        }
        // Su RDP/VNC il comando passa comunque da ssh (es. OpenSSH Server su Windows): porta 22.
        if conn.protocol != Protocol::Ssh {
            conn.protocol = Protocol::Ssh;
            conn.port = 0;
        }
        let askpass = askpass_for(&conn, cred.as_ref());
        let command = expand(&conn, &cmd.template);
        out.command = command.clone();
        let mut c = std::process::Command::new(crate::term::find_ssh());
        c.creation_flags(CREATE_NO_WINDOW);
        if let Some(g) = &gw {
            if let Ok(conf) = g.write_conf() {
                c.args(["-F", &conf, "-J", &g.alias]);
                c.env("OMNIX_ASKPASS_HOPS", g.hops_env());
            }
        }
        // Senza terminale: la richiesta dell'host key e la password arrivano da askpass.
        c.args(crate::transfer::ssh_exec_args(&conn, &command));
        if let Ok(exe) = std::env::current_exe() {
            let nonce = format!("cmd-{}-{}-{}", std::process::id(), conn.id, std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
            c.env("SSH_ASKPASS", exe).env("SSH_ASKPASS_REQUIRE", "force").env("OMNIX_ASKPASS_NONCE", nonce);
            match &askpass {
                AskPass::Target(t) => {
                    c.env("OMNIX_ASKPASS_TARGET", t);
                }
                AskPass::Op(r) => {
                    c.env("OMNIX_ASKPASS_OP", r);
                }
                AskPass::None => {}
            }
        }
        let (text, code, error) = run_capture(c);
        out.text = text;
        out.code = code;
        out.error = error;
        // ssh esce con 255 quando non riesce a collegarsi: il motivo è in stderr.
        if code == Some(255) && out.error.is_none() {
            out.error = Some(t!("Collegamento SSH non riuscito.", "SSH connection failed.").to_string());
        }
        out.secs = t.elapsed().as_secs_f32();
        post(notify, out);
    });
}

/// Da dove ssh prende la password (come per l'apertura della sessione SSH).
pub fn askpass_for(c: &Connection, cred: Option<&Credential>) -> AskPass {
    match cred {
        Some(cr) if cr.source == CredSource::OnePassword => AskPass::Op(cr.askpass_op_ref()),
        Some(cr) if cr.local_password().is_some() => AskPass::Target(cr.target()),
        Some(_) => AskPass::None,
        None if c.id != 0 && c.password().is_some() => AskPass::Target(c.cred_target_name()),
        None => AskPass::None,
    }
}

/// Comando su questo PC con il risultato in una finestra (in un thread).
pub fn run_local_output(notify: HWND, cmd_index: usize, cmd: &Command, conn: &Connection) {
    let notify = notify.0 as isize;
    let command = expand(conn, &cmd.template);
    let mut out = Output {
        cmd_index,
        conn_id: conn.id,
        conn_name: conn.display_name(),
        cmd_name: cmd.name.clone(),
        command: command.clone(),
        text: String::new(),
        code: None,
        secs: 0.0,
        error: None,
    };
    std::thread::spawn(move || {
        let t = std::time::Instant::now();
        let mut c = std::process::Command::new("cmd.exe");
        c.creation_flags(CREATE_NO_WINDOW);
        // Output in UTF-8 dove il programma lo rispetta (altrimenti si decodifica come OEM).
        c.raw_arg(format!("/d /s /c \"chcp 65001 >nul & {command}\""));
        let (text, code, error) = run_capture(c);
        out.text = text;
        out.code = code;
        out.error = error;
        out.secs = t.elapsed().as_secs_f32();
        post(notify, out);
    });
}

/// Comando su questo PC in una finestra del prompt dei comandi (resta aperta) o avviato e basta.
pub fn run_local(cmd: &Command, conn: &Connection) -> Result<(), String> {
    let command = expand(conn, &cmd.template);
    let mut c = std::process::Command::new("cmd.exe");
    match cmd.kind {
        Kind::LocalConsole => {
            c.creation_flags(CREATE_NEW_CONSOLE);
            let title = format!("{} - {}", cmd.name, conn.display_name()).replace(['"', '&', '|', '<', '>', '^'], " ");
            c.raw_arg(format!("/d /s /k \"title {title} & {command}\""));
        }
        _ => {
            c.creation_flags(CREATE_NO_WINDOW);
            // "start" stacca il programma: cmd finisce subito anche con un programma a finestra.
            c.raw_arg(format!("/d /s /c \"start \"\" {command}\""));
        }
    }
    c.spawn().map(|_| ()).map_err(|e| tf!("Impossibile avviare il comando: {e}", "Could not start the command: {e}"))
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
