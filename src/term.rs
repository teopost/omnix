//! Terminale SSH integrato: ssh.exe di Windows (OpenSSH) gira dentro una ConPTY, l'output
//! passa all'emulatore VT di alacritty_terminal e la griglia viene disegnata con GDI su un
//! back buffer. Un thread dedicato legge la pty; la UI ridisegna solo quando arrivano dati
//! (con coalescenza degli aggiornamenti).

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Scroll;
use alacritty_terminal::index::{Column, Direction, Line, Point};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Processor, Rgb};

use crate::termstyle::{CursorKind, TermStyle};
use alacritty_terminal::Term;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::Console::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::session::{notify_main, SessionEvent};
use crate::store::{Connection, Launcher, LocalShell, Persist, Protocol};
use crate::util::*;

const WM_TERM_DIRTY: u32 = WM_APP + 10;
const WM_TERM_EXIT: u32 = WM_APP + 11;
const WM_TERM_TITLE: u32 = WM_APP + 12;
/// Campanella (BEL) dal server.
const WM_TERM_BELL: u32 = WM_APP + 13;
/// Fine dell'output della pty (dopo la chiusura della ConPTY): wParam = generazione.
const WM_TERM_DRAINED: u32 = WM_APP + 14;
/// Fine dei comandi: controllo periodico mentre un comando è in corso.
const TIMER_CMD: usize = 9;
/// Durata minima di un comando perché la sua fine venga notificata.
const CMD_NOTIFY_SECS: u64 = 10;
/// Silenzio dell'output, con il prompt di nuovo sullo schermo, per considerare finito il comando.
const CMD_QUIET_MS: u128 = 1500;
const PAD: i32 = 10;
const TIMER_HOSTKEY: usize = 7;
/// Comandi dopo la connessione: controllo periodico del terminale.
const TIMER_POSTCMD: usize = 8;
/// Silenzio dell'output dopo cui si considera la shell pronta per il comando successivo.
const POSTCMD_QUIET_MS: u128 = 700;
/// Sessione tmux caduta: nuovo tentativo di connessione.
const TIMER_RETRY: usize = 10;
/// Ridimensionamento della ConPTY rimandato (vedi `on_size`).
const TIMER_RESIZE: usize = 11;
const RESIZE_DELAY_MS: u32 = 150;
/// Durante l'aggancio di tmux la ConPTY non si ridimensiona: ssh.exe per Windows, a un
/// ridimensionamento, può ripetere l'output appena ricevuto (Win32-OpenSSH #2275). La richiesta
/// di tmux "che terminale sei?" riceve così due risposte e la seconda finisce nella shell
/// ("1;0c"). Il blocco dura fino a poco dopo l'aggancio, al massimo `RESIZE_HOLD_MAX_SECS`.
const RESIZE_HOLD_AFTER_MS: u128 = 2000;
const RESIZE_HOLD_MAX_SECS: u64 = 15;
/// Primo tentativo dopo la caduta e intervallo dei successivi (come RDP: 15 s per 15 minuti).
const RETRY_FIRST_SECS: u32 = 3;
const RETRY_EVERY_SECS: u32 = 15;
const RETRY_FOR_SECS: u64 = 15 * 60;

/// Stato della sessione tmux nella connessione in corso.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TmuxPhase {
    /// Nessun segno ancora dal server (autenticazione, connessione in corso).
    Waiting,
    /// Sessione nuova creata.
    New,
    /// Agganciata a una sessione esistente.
    Resumed,
    /// tmux non c'è: shell normale.
    Missing,
}

#[derive(Clone, Copy)]
struct SendHandle(isize);
unsafe impl Send for SendHandle {}
unsafe impl Sync for SendHandle {}
impl SendHandle {
    fn h(self) -> HANDLE {
        HANDLE(self.0 as *mut c_void)
    }
}

// ------------------------------------------------------------------ listener eventi VT

#[derive(Clone)]
struct Listener {
    input: Arc<Mutex<Option<SendHandle>>>,
    hwnd: isize,
    title: Arc<Mutex<Option<String>>>,
}

impl EventListener for Listener {
    fn send_event(&self, ev: Event) {
        match ev {
            Event::PtyWrite(s) => write_pipe(&self.input, s.as_bytes()),
            Event::Title(t) => {
                *self.title.lock().unwrap() = Some(t);
                post(self.hwnd, WM_TERM_TITLE, 0);
            }
            Event::ResetTitle => {
                *self.title.lock().unwrap() = None;
                post(self.hwnd, WM_TERM_TITLE, 0);
            }
            Event::Bell => post(self.hwnd, WM_TERM_BELL, 0),
            _ => {}
        }
    }
}

fn post(hwnd: isize, msg: u32, wp: usize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut c_void)), msg, WPARAM(wp), LPARAM(0));
    }
}

fn write_pipe(input: &Mutex<Option<SendHandle>>, mut data: &[u8]) {
    let g = input.lock().unwrap();
    let Some(h) = *g else { return };
    while !data.is_empty() {
        let mut n = 0u32;
        if unsafe { WriteFile(h.h(), Some(data), Some(&mut n), None) }.is_err() || n == 0 {
            break;
        }
        data = &data[n as usize..];
    }
}

struct TermState {
    term: Term<Listener>,
    parser: Processor,
}

// ------------------------------------------------------------------ ConPTY

struct Pty {
    hpc: HPCON,
    process: HANDLE,
    generation: u32,
}

/// ssh.exe da usare. Prima quello di Win32-OpenSSH installato a parte (MSI o winget, in
/// Programmi\OpenSSH): è più recente di quello di Windows e ha correzioni importanti per il
/// terminale (es. risposte doppie con tmux, Win32-OpenSSH #2275). Poi quello di sistema.
pub fn find_ssh() -> String {
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into());
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    [format!("{pf}\\OpenSSH\\ssh.exe"), format!("{sys}\\System32\\OpenSSH\\ssh.exe")]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
        .unwrap_or_else(|| "ssh.exe".into())
}

fn quote_arg(a: &str) -> String {
    if !a.is_empty() && !a.contains([' ', '\t', '"']) {
        return a.to_string();
    }
    let mut s = String::from("\"");
    let mut bs = 0;
    for ch in a.chars() {
        match ch {
            '\\' => bs += 1,
            '"' => {
                s.push_str(&"\\".repeat(bs * 2 + 1));
                s.push('"');
                bs = 0;
            }
            c => {
                s.push_str(&"\\".repeat(bs));
                bs = 0;
                s.push(c);
            }
        }
    }
    s.push_str(&"\\".repeat(bs * 2));
    s.push('"');
    s
}

/// PowerShell 7 installato (pwsh.exe), se c'è.
pub fn pwsh_path() -> Option<String> {
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into());
    let la = std::env::var("LOCALAPPDATA").unwrap_or_default();
    [format!("{pf}\\PowerShell\\7\\pwsh.exe"), format!("{pf}\\PowerShell\\7-preview\\pwsh.exe"), format!("{la}\\Microsoft\\WindowsApps\\pwsh.exe")]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
}

/// Sostituisce le %VARIABILI% d'ambiente che esistono (le altre restano com'erano).
fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) if j > 0 => match std::env::var(&after[..j]) {
                Ok(v) => {
                    out.push_str(&v);
                    rest = &after[j + 1..];
                }
                Err(_) => {
                    out.push('%');
                    rest = after;
                }
            },
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Cartella di partenza di un terminale locale, con ~ e %VARIABILI% espanse (vuota = cartella
/// dell'utente).
pub fn local_dir(c: &Connection) -> String {
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let d = expand_env(c.start_dir.trim());
    if d.is_empty() || d == "~" {
        return home;
    }
    match d.strip_prefix("~\\").or_else(|| d.strip_prefix("~/")) {
        Some(r) => format!("{home}\\{r}"),
        None => d,
    }
}

/// Riga di comando di un terminale locale.
pub fn local_command_line(c: &Connection) -> String {
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    match c.shell {
        LocalShell::PowerShell => format!("{} -NoLogo", quote_arg(&format!("{sys}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"))),
        LocalShell::Pwsh => format!("{} -NoLogo", quote_arg(&pwsh_path().unwrap_or_else(|| "pwsh.exe".into()))),
        LocalShell::Cmd => quote_arg(&format!("{sys}\\System32\\cmd.exe")),
        LocalShell::Wsl => {
            let mut cmd = String::from("wsl.exe");
            if !c.launch.trim().is_empty() {
                cmd.push_str(&format!(" -d {}", quote_arg(c.launch.trim())));
            }
            // WSL accetta sia percorsi Linux sia di Windows; senza cartella, la home Linux.
            let d = c.start_dir.trim();
            let d = if d.is_empty() { "~".to_string() } else if d.starts_with('~') || d.starts_with('/') { d.to_string() } else { local_dir(c) };
            cmd.push_str(&format!(" --cd {}", quote_arg(&d)));
            cmd
        }
        LocalShell::Custom => expand_template(c, &c.launch),
    }
}

/// Riga di comando che apre la connessione nel terminale (ssh, herdr, comando personalizzato o
/// shell locale).
pub fn ssh_command_line(c: &Connection) -> String {
    if c.protocol == Protocol::Local {
        return local_command_line(c);
    }
    match c.launcher {
        Launcher::Ssh => format!("{} {} {}", quote_arg(&find_ssh()), ssh_options(c), quote_arg(&ssh_target(c))),
        Launcher::Herdr => {
            let port = if c.effective_port() != 22 { format!(":{}", c.effective_port()) } else { String::new() };
            let mut cmd = format!("herdr --remote {}", quote_arg(&format!("ssh://{}{port}", ssh_target(c))));
            if !c.launch.trim().is_empty() {
                cmd.push_str(&format!(" --session {}", quote_arg(c.launch.trim())));
            }
            cmd
        }
        Launcher::Custom => expand_template(c, &c.launch),
    }
}

/// Riga di comando SSH passando dal gateway (`-F` configurazione generata, `-J` alias).
pub fn ssh_command_line_via(c: &Connection, conf: &str, alias: &str) -> String {
    format!("{} -F {} -J {} {} {}", quote_arg(&find_ssh()), quote_arg(conf), alias, ssh_options(c), quote_arg(&ssh_target(c)))
}

/// Cosa chiedere al programma della sessione persistente sul server.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PersistCmd {
    /// Riaggancia la sessione (o la crea); senza il programma apre la shell di login.
    Attach,
    /// Termina la sessione.
    Kill,
}

/// Nome della sessione persistente di una connessione: `omnix-<id>`, `omnix-<id>-2` per la
/// seconda scheda aperta sulla stessa connessione, ecc. Solo caratteri sicuri per la shell.
pub fn persist_session_name(c: &Connection, index: usize) -> String {
    let base = if c.id != 0 {
        c.id.to_string()
    } else {
        c.host.trim().chars().map(|ch| if ch.is_ascii_alphanumeric() || ch == '-' || ch == '.' { ch } else { '_' }).collect()
    };
    if index <= 1 {
        format!("omnix-{base}")
    } else {
        format!("omnix-{base}-{index}")
    }
}

/// Righe stampate dal comando remoto prima di avviare tmux o herdr: Omnix le riconosce
/// nell'output (sessione nuova, ripresa, programma assente). Niente apici: finiscono dentro
/// `sh -c '...'`.
pub fn persist_markers(tool: Persist, name: &str) -> [String; 3] {
    let t = tool.tool();
    [
        tf!("[omnix] {t} {}: nuova sessione", "[omnix] {t} {}: new session", name),
        tf!("[omnix] {t} {}: sessione ripresa", "[omnix] {t} {}: session resumed", name),
        tf!(
            "[omnix] {t} non trovato sul server: questa sessione non sopravvive alla disconnessione.",
            "[omnix] {t} not found on the server: this session will not survive a disconnection."
        ),
    ]
}

/// Comando remoto (una sola stringa, eseguita dalla shell dell'utente sul server).
/// `sh -c` perché funzioni anche con fish o csh; il PATH aggiunge le cartelle dove tmux, screen
/// e herdr stanno spesso e che una shell non di login non ha (herdr si installa in ~/.local/bin). La
/// pausa dopo la riga stampata serve alla ConPTY: se il programma passa subito allo schermo
/// alternativo, la riga non arriva mai a Omnix.
pub fn persist_remote_command(tool: Persist, name: &str, cmd: PersistCmd) -> String {
    let path = r#"PATH="$PATH:$HOME/.local/bin:/usr/local/bin:/opt/homebrew/bin:/snap/bin"; export PATH"#;
    let t = tool.tool();
    let body = match cmd {
        PersistCmd::Attach => {
            let [new, resumed, missing] = persist_markers(tool, name);
            // Sessione già viva? tmux: has-session (nome esatto); herdr: stato "running" nella
            // tabella di `herdr session list` (le sessioni ferme restano in elenco); screen:
            // l'identificativo "pid.nome" esatto in `screen -ls` (screen -r accetta anche nomi
            // solo simili: omnix-5 prenderebbe omnix-5-2).
            let (pre, alive, attach) = match tool {
                Persist::Herdr => (
                    String::new(),
                    format!(r#"herdr session list 2>/dev/null | grep -Eq "^{name}[[:space:]]+running([[:space:]]|$)""#),
                    format!("exec herdr --session {name}"),
                ),
                Persist::Screen => (
                    format!("{}; ", screen_find(name)),
                    r#"[ -n "$s" ]"#.to_string(),
                    format!(r#"if [ -n "$s" ]; then exec screen -D -r "$s"; fi; exec screen -S {name}"#),
                ),
                _ => (String::new(), format!("tmux has-session -t ={name} 2>/dev/null"), format!("exec tmux new-session -A -s {name}")),
            };
            format!(
                r#"{path}; if command -v {t} >/dev/null 2>&1; then {pre}if {alive}; then echo "{resumed}"; else echo "{new}"; fi; sleep 0.3 2>/dev/null || sleep 1; {attach}; fi; echo "{missing}"; exec "${{SHELL:-/bin/sh}}" -l"#
            )
        }
        PersistCmd::Kill => match tool {
            Persist::Herdr => format!("{path}; herdr session stop {name}"),
            Persist::Screen => format!(r#"{path}; {}; [ -n "$s" ] && screen -S "$s" -X quit"#, screen_find(name)),
            _ => format!("{path}; tmux kill-session -t ={name}"),
        },
    };
    format!("sh -c '{body}'")
}

/// Comando sh che mette in `$s` l'identificativo "pid.nome" della sessione screen con quel nome
/// esatto (vuoto se non c'è).
fn screen_find(name: &str) -> String {
    let re = name.replace('.', "\\.");
    format!(r#"s=$(screen -ls 2>/dev/null | grep -Eo "[0-9]+\.{re}([[:space:]]|$)" | head -n 1 | tr -d "[:space:]")"#)
}

/// Riga di comando ssh.exe con la sessione persistente (`-t` per avere il terminale anche con
/// un comando remoto).
pub fn ssh_command_line_persist(c: &Connection, via: Option<(&str, &str)>, tool: Persist, name: &str, cmd: PersistCmd) -> String {
    let gw = via.map(|(conf, alias)| format!("-F {} -J {alias} ", quote_arg(conf))).unwrap_or_default();
    format!(
        "{} {gw}{} -t {} {}",
        quote_arg(&find_ssh()),
        ssh_options(c),
        quote_arg(&ssh_target(c)),
        quote_arg(&persist_remote_command(tool, name, cmd))
    )
}

/// "utente@host" (o solo "host").
fn ssh_target(c: &Connection) -> String {
    if c.username.trim().is_empty() {
        c.host.trim().to_string()
    } else {
        format!("{}@{}", c.username.trim(), c.host.trim())
    }
}

/// Segnaposto dei comandi personalizzati.
pub const TEMPLATE_HELP: &str = "{target} = utente@host, {user}, {host}, {port}, {name}, {ssh} = percorso di ssh.exe, {sshargs} = porta, chiave e argomenti ssh della connessione";

/// `TEMPLATE_HELP` nella lingua corrente (da usare al posto della costante).
pub fn template_help() -> &'static str {
    t!(
        TEMPLATE_HELP,
        "{target} = user@host, {user}, {host}, {port}, {name}, {ssh} = path of ssh.exe, {sshargs} = port, key and ssh arguments of the connection"
    )
}

fn expand_template(c: &Connection, t: &str) -> String {
    t.trim()
        .replace("{target}", &ssh_target(c))
        .replace("{user}", c.username.trim())
        .replace("{host}", c.host.trim())
        .replace("{port}", &c.effective_port().to_string())
        .replace("{name}", &c.display_name())
        .replace("{ssh}", &quote_arg(&find_ssh()))
        .replace("{sshargs}", &ssh_options(c))
}

/// Opzioni di ssh.exe della connessione: porta, chiave, keep-alive e argomenti aggiuntivi.
fn ssh_options(c: &Connection) -> String {
    let mut args: Vec<String> = Vec::new();
    if c.effective_port() != 22 {
        args.push("-p".into());
        args.push(c.effective_port().to_string());
    }
    if !c.identity_file.trim().is_empty() {
        args.push("-i".into());
        args.push(quote_arg(c.identity_file.trim()));
    }
    args.push("-o".into());
    args.push("ServerAliveInterval=30".into());
    if !c.extra_args.trim().is_empty() {
        args.push(c.extra_args.trim().to_string());
    }
    args.join(" ")
}

static ASKPASS_NONCE: AtomicU32 = AtomicU32::new(1);

#[derive(Debug, PartialEq)]
pub struct HostKeyChanged {
    /// Come lo scrive ssh: "192.168.1.10" oppure "[host]:2222".
    pub host: String,
    pub fingerprint: String,
    /// File known_hosts indicato da ssh (se presente).
    pub known_hosts: String,
    /// Riga (1-based) della vecchia chiave nel file, se indicata da ssh.
    pub line: Option<usize>,
}

/// Riconosce l'errore di ssh "REMOTE HOST IDENTIFICATION HAS CHANGED" nell'output.
pub fn parse_host_key_changed(text: &str) -> Option<HostKeyChanged> {
    if !text.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") {
        return None;
    }
    let lines: Vec<&str> = text.lines().map(|l| l.trim_matches(|c: char| c == '\r' || c.is_whitespace())).collect();
    let host = lines
        .iter()
        .find_map(|l| l.split_once("Host key for ").and_then(|(_, r)| r.split_once(" has changed")).map(|(h, _)| h.trim().to_string()))?;
    let fingerprint = lines
        .iter()
        .position(|l| l.contains("key sent by the remote host is"))
        .and_then(|i| lines.get(i + 1))
        .map(|l| l.trim_end_matches('.').to_string())
        .filter(|l| l.starts_with("SHA256:") || l.starts_with("MD5:"))
        .unwrap_or_default();
    let offending = lines
        .iter()
        .find_map(|l| l.split_once("key in ").filter(|_| l.contains("Offending")).map(|(_, r)| r.trim().to_string()));
    let (known_hosts, line) = match offending {
        Some(r) => {
            // "C:\\Users\\x/.ssh/known_hosts:275" -> percorso + numero di riga
            let (p, n) = match r.rsplit_once(':').filter(|(_, n)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
                Some((p, n)) => (p.to_string(), n.parse().ok()),
                None => (r, None),
            };
            (p.replace("\\\\", "\\"), n)
        }
        None => (String::new(), None),
    };
    Some(HostKeyChanged { host, fingerprint, known_hosts, line })
}

/// Rimuove la vecchia chiave dell'host. Si toglie la riga indicata da ssh ("Offending ... :275")
/// dopo aver verificato che appartenga a quell'host; `ssh-keygen -R` resta il ripiego, perché
/// rifiuta di modificare file con righe non valide (che ssh invece ignora).
fn remove_known_host(info: &HostKeyChanged) -> Result<(), String> {
    if let Some(line) = info.line {
        let path = std::path::Path::new(&info.known_hosts);
        if path.exists() {
            let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
            if let Some(updated) = remove_known_hosts_line(&content, line, &info.host) {
                let backup = path.with_file_name(format!("{}.old", path.file_name().unwrap_or_default().to_string_lossy()));
                std::fs::write(&backup, &content).map_err(|e| format!("backup {}: {e}", backup.display()))?;
                std::fs::write(path, updated).map_err(|e| e.to_string())?;
                return Ok(());
            }
        }
    }
    remove_known_host_keygen(info)
}

/// Toglie la riga `line` (1-based) se è una chiave di `host` (anche in forma hashata `|1|`).
pub fn remove_known_hosts_line(content: &str, line: usize, host: &str) -> Option<String> {
    let lines: Vec<&str> = content.split_inclusive('\n').collect();
    let target = lines.get(line.checked_sub(1)?)?;
    let first = target.split_whitespace().next()?;
    if first.starts_with('@') {
        return None; // @cert-authority / @revoked: non si toccano
    }
    let ok = first.starts_with("|1|") || first.split(',').any(|h| h.eq_ignore_ascii_case(host));
    if !ok {
        return None;
    }
    let mut out = String::with_capacity(content.len());
    for (i, l) in lines.iter().enumerate() {
        if i != line - 1 {
            out.push_str(l);
        }
    }
    Some(out)
}

/// `ssh-keygen -R <host> [-f <known_hosts>]` (rimuove solo le chiavi di quell'host).
fn remove_known_host_keygen(info: &HostKeyChanged) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let ssh = find_ssh();
    let keygen = std::path::Path::new(&ssh).with_file_name("ssh-keygen.exe");
    let keygen = if keygen.exists() { keygen.display().to_string() } else { "ssh-keygen.exe".to_string() };
    let mut cmd = std::process::Command::new(keygen);
    cmd.creation_flags(0x0800_0000).arg("-R").arg(&info.host);
    if !info.known_hosts.is_empty() && std::path::Path::new(&info.known_hosts).exists() {
        cmd.arg("-f").arg(&info.known_hosts);
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        let mut e = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if e.is_empty() {
            e = String::from_utf8_lossy(&out.stdout).trim().to_string();
        }
        Err(e)
    }
}

/// Da dove ssh.exe (tramite SSH_ASKPASS) prende la password.
#[derive(Clone, Debug)]
pub enum AskPass {
    /// Nessuna password salvata: la chiede ssh nel terminale.
    None,
    /// Voce del Windows Credential Manager.
    Target(String),
    /// Riferimento 1Password (op://…/password), letto con `op read`.
    Op(String),
}

// ------------------------------------------------------------------ sessione

pub struct TermSession {
    pub id: u64,
    pub hwnd: HWND,
    conn: Connection,
    askpass: AskPass,
    state: Option<Arc<Mutex<TermState>>>,
    input: Arc<Mutex<Option<SendHandle>>>,
    title: Arc<Mutex<Option<String>>>,
    dirty: Arc<AtomicBool>,
    /// Primi KB di output di ssh: servono a riconoscere errori come "host key cambiata".
    early_output: Arc<Mutex<Vec<u8>>>,
    pty: Option<Pty>,
    generation: u32,
    /// Gateway SSH da cui passare (ProxyJump).
    gw: Option<crate::gateway::Spec>,
    running: bool,
    exit_code: Option<u32>,
    /// Aspetto (globale + override della connessione) e zoom temporaneo (Ctrl+rotellina).
    style: TermStyle,
    pal: Palette,
    zoom: f32,
    font: HFONT,
    font_bold: HFONT,
    font_dpi: u32,
    cw: i32,
    ch: i32,
    cols: usize,
    rows: usize,
    focused: bool,
    selecting: bool,
    mouse_btn: Option<u8>,
    /// Nome di file sotto il mouse con Ctrl premuto (riga della griglia, prima e ultima
    /// colonna, testo): sottolineato, con Ctrl+clic apre il menu di download.
    hover: Option<(i32, usize, usize, String)>,
    backbuf: Option<(HDC, HBITMAP, HGDIOBJ, i32, i32)>,
    /// Comandi dopo la connessione ancora da inviare.
    post_queue: std::collections::VecDeque<String>,
    /// Ultimo output ricevuto e numero di aggiornamenti (per capire se la shell ha risposto).
    last_out: Option<std::time::Instant>,
    out_events: u64,
    /// `out_events` al momento dell'ultimo comando inviato.
    post_mark: Option<u64>,
    /// Comando in corso: quando è partito e il testo (per la notifica di fine).
    cmd_start: Option<(std::time::Instant, String)>,
    /// Notifica in attesa di essere letta dalla finestra principale.
    notice: Option<String>,
    last_bell: Option<std::time::Instant>,
    /// Nome della sessione persistente (connessioni con "Sessione persistente") e programma
    /// che la tiene viva sul server.
    tmux: Option<String>,
    tool: Persist,
    tmux_phase: TmuxPhase,
    /// Connessione in corso solo per terminare la sessione tmux (poi la scheda si chiude).
    tmux_kill: bool,
    /// Fine dei tentativi automatici dopo una caduta.
    retry_until: Option<std::time::Instant>,
    retry_pending: bool,
    /// Messaggi di fine sessione: si scrivono quando la ConPTY ha finito di mandare output,
    /// altrimenti il suo ultimo ridisegno li cancella.
    exit_msg: String,
    /// Generazione la cui pty ha già finito di mandare output.
    drained_gen: u32,
    /// Dimensione attuale della ConPTY (può restare indietro rispetto alla griglia).
    pty_size: (usize, usize),
    /// Avvio dell'ultima connessione e momento dell'aggancio a tmux.
    started_at: Option<std::time::Instant>,
    attached_at: Option<std::time::Instant>,
}

const CLASS: PCWSTR = windows::core::w!("OmnixTerminal");

/// Comandi della connessione, uno per riga (righe vuote e commenti "#" ignorati).
pub fn post_command_lines(text: &str) -> Vec<String> {
    text.lines().map(|l| l.trim_end().to_string()).filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')).collect()
}

/// La riga del cursore sembra il prompt della shell ("utente@host:~ $", "root@x:/# ", "PS C:\\> ")?
pub fn looks_like_prompt(line: &str) -> bool {
    let l = line.trim_end();
    !l.is_empty() && !is_user_prompt(l) && ["$", "#", ">", "%", "\u{276f}", "\u{279c}"].iter().any(|p| l.ends_with(p))
}

/// Comando digitato, tolto il prompt davanti ("admin@server:~ $ apt upgrade" -> "apt upgrade").
pub fn command_of(line: &str) -> String {
    // Spazio finale: un prompt senza comando ("utente@host:~ $") dà la stringa vuota.
    let padded = format!("{} ", line.trim());
    let l = padded.as_str();
    for sep in ["$ ", "# ", "> ", "% ", "\u{276f} "] {
        if let Some(i) = l.rfind(sep) {
            return l[i + sep.len()..].trim().to_string();
        }
    }
    l.trim().to_string()
}

/// Cartella corrente dal titolo del terminale come lo imposta bash ("utente@host: /var/log",
/// "utente@host:~/progetti"). None se il titolo non ha questa forma.
pub fn title_dir(title: &str) -> Option<String> {
    let at = title.find('@')?;
    let colon = at + title[at..].find(':')?;
    let host = &title[at + 1..colon];
    if host.is_empty() || host.contains(char::is_whitespace) {
        return None;
    }
    let d = title[colon + 1..].trim();
    if d.starts_with('/') {
        return Some(d.to_string());
    }
    // "~" è la home dell'utente del titolo, che può non essere quello della connessione
    // (es. dopo `su - altro`): diventa "~utente/...".
    let rest = d.strip_prefix('~').filter(|r| r.is_empty() || r.starts_with('/'))?;
    let user = title[..at].rsplit(|c: char| c.is_whitespace() || c == '[').next().unwrap_or("");
    if !user.is_empty() && user.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
        Some(format!("~{user}{rest}"))
    } else {
        Some(d.to_string())
    }
}

/// "3 min 12 s", "45 s", "1 h 05 min".
pub fn human_duration(secs: u64) -> String {
    match secs {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min {:02} s", s / 60, s % 60),
        s => format!("{} h {:02} min", s / 3600, (s % 3600) / 60),
    }
}

/// La riga del cursore è una richiesta a cui deve rispondere l'utente (password, sì/no)?
/// In quel caso i comandi successivi aspettano.
pub fn is_user_prompt(line: &str) -> bool {
    let l = line.trim().to_lowercase();
    if l.is_empty() {
        return true;
    }
    ["password", "passphrase", "passwort", "(yes/no", "[y/n]", "(y/n)", "verification code", "otp"].iter().any(|k| l.contains(k))
        || l.ends_with('?')
}

pub fn register_class() {
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap().into(),
            hCursor: LoadCursorW(None, IDC_IBEAM).unwrap(),
            hbrBackground: HBRUSH(std::ptr::null_mut()),
            lpszClassName: CLASS,
            style: CS_DBLCLKS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

impl TermSession {
    pub fn new(parent: HWND, id: u64, conn: Connection, askpass: AskPass, style: TermStyle) -> Box<TermSession> {
        let pal = Palette::new(&style);
        let mut s = Box::new(TermSession {
            style,
            pal,
            zoom: 0.0,
            id,
            hwnd: HWND::default(),
            conn,
            askpass,
            state: None,
            input: Arc::new(Mutex::new(None)),
            title: Arc::new(Mutex::new(None)),
            dirty: Arc::new(AtomicBool::new(false)),
            early_output: Arc::new(Mutex::new(Vec::new())),
            pty: None,
            generation: 0,
            gw: None,
            running: false,
            exit_code: None,
            tmux: None,
            tool: Persist::None,
            tmux_phase: TmuxPhase::Waiting,
            tmux_kill: false,
            retry_until: None,
            retry_pending: false,
            exit_msg: String::new(),
            drained_gen: 0,
            pty_size: (0, 0),
            started_at: None,
            attached_at: None,
            font: HFONT::default(),
            font_bold: HFONT::default(),
            font_dpi: 0,
            cw: 8,
            ch: 16,
            cols: 80,
            rows: 24,
            focused: false,
            selecting: false,
            mouse_btn: None,
            hover: None,
            backbuf: None,
            post_queue: std::collections::VecDeque::new(),
            last_out: None,
            out_events: 0,
            post_mark: None,
            cmd_start: None,
            notice: None,
            last_bell: None,
        });
        unsafe {
            s.hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                PCWSTR::null(),
                WS_CHILD,
                0,
                0,
                640,
                400,
                Some(parent),
                None,
                Some(GetModuleHandleW(None).unwrap().into()),
                Some(&mut *s as *mut TermSession as *const c_void),
            )
            .unwrap_or_default();
            // Drag & drop di file: upload con scp.
            windows::Win32::UI::Shell::DragAcceptFiles(s.hwnd, true);
        }
        s.ensure_font();
        s
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    fn ensure_font(&mut self) {
        let dpi = dpi_of(self.hwnd);
        if dpi == self.font_dpi && !self.font.is_invalid() {
            return;
        }
        unsafe {
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font.into());
                let _ = DeleteObject(self.font_bold.into());
            }
            let pt = self.font_points();
            let height = -((pt * dpi as f32 / 72.0).round() as i32).max(4);
            let mk = |weight: i32, face: &str| {
                let f = w(face);
                CreateFontW(
                    height,
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_TT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,
                    (FIXED_PITCH.0 | FF_MODERN.0) as u32,
                    f.pcwstr(),
                )
            };
            let face = self.style.font_face();
            self.font = mk(400, &face);
            self.font_bold = mk(700, &face);
            let hdc = GetDC(Some(self.hwnd));
            let old = SelectObject(hdc, self.font.into());
            let mut tm = TEXTMETRICW::default();
            let _ = GetTextMetricsW(hdc, &mut tm);
            let mut sz = SIZE::default();
            let m: Vec<u16> = "M".encode_utf16().collect();
            let _ = GetTextExtentPoint32W(hdc, &m, &mut sz);
            SelectObject(hdc, old);
            ReleaseDC(Some(self.hwnd), hdc);
            self.cw = sz.cx.max(1);
            self.ch = tm.tmHeight.max(1);
        }
        self.font_dpi = dpi;
    }

    fn font_points(&self) -> f32 {
        (self.style.size + self.zoom).clamp(6.0, 48.0)
    }

    fn term_config(&self) -> Config {
        let shape = match self.style.cursor {
            CursorKind::Block => CursorShape::Block,
            CursorKind::Bar => CursorShape::Beam,
            CursorKind::Underline => CursorShape::Underline,
        };
        Config {
            scrolling_history: self.style.scrollback.clamp(100, 200_000) as usize,
            default_cursor_style: alacritty_terminal::vte::ansi::CursorStyle { shape, blinking: false },
            ..Config::default()
        }
    }

    /// Miniatura del terminale (disegnato in memoria: funziona anche con la scheda nascosta).
    pub fn snapshot(&mut self) -> Option<crate::thumb::Thumb> {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        crate::thumb::render(rc.right, rc.bottom, |dc| self.paint(dc))
    }

    /// Applica un nuovo aspetto alla sessione aperta (senza riconnettersi).
    pub fn set_style(&mut self, style: TermStyle) {
        if style == self.style {
            return;
        }
        self.style = style;
        self.pal = Palette::new(&self.style);
        if let Some(st) = &self.state {
            let cfg = self.term_config();
            st.lock().unwrap().term.set_options(cfg);
        }
        self.refont();
    }

    /// Ricrea il font (dimensione/famiglia cambiate) e ricalcola la griglia.
    fn refont(&mut self) {
        self.font_dpi = 0;
        self.ensure_font();
        self.on_size();
    }

    /// Avvia (o riavvia) ssh.exe in una nuova ConPTY.
    pub fn set_gateway(&mut self, gw: Option<crate::gateway::Spec>) {
        self.gw = gw;
    }

    /// Sessione persistente: programma e nome della sessione da usare (None = shell normale).
    pub fn set_persist(&mut self, p: Option<(Persist, String)>) {
        match p.filter(|(t, _)| !t.is_none() && self.conn.launcher == Launcher::Ssh) {
            Some((t, name)) => {
                self.tool = t;
                self.tmux = Some(name);
            }
            None => {
                self.tool = Persist::None;
                self.tmux = None;
            }
        }
    }

    /// Nome della sessione persistente, se la connessione ne usa una.
    pub fn persist_name(&self) -> Option<&str> {
        self.tmux.as_deref()
    }

    /// Testo per la barra di stato: persistenza attiva, programma e sessione (None se la
    /// connessione non è OpenSSH, dove la persistenza non si applica).
    pub fn persist_status(&self) -> Option<String> {
        if self.conn.launcher != Launcher::Ssh || self.conn.protocol == Protocol::Local {
            return None;
        }
        let Some(name) = &self.tmux else { return Some(t!("Persistenza: no", "Persistence: off").to_string()) };
        let tool = self.tool.tool();
        Some(match self.tmux_phase {
            TmuxPhase::Missing => tf!("Persistenza: {tool} non presente sul server", "Persistence: {tool} not found on the server"),
            TmuxPhase::New => tf!("Persistenza: {tool} «{name}» (nuova)", "Persistence: {tool} \"{name}\" (new)"),
            TmuxPhase::Resumed => tf!("Persistenza: {tool} «{name}» (ripresa)", "Persistence: {tool} \"{name}\" (resumed)"),
            TmuxPhase::Waiting => tf!("Persistenza: {tool} «{name}»", "Persistence: {tool} \"{name}\""),
        })
    }

    /// Programma della sessione persistente ("tmux" o "herdr").
    pub fn persist_tool(&self) -> Persist {
        self.tool
    }

    /// Caduta la connessione, in attesa del prossimo tentativo automatico.
    pub fn is_retrying(&self) -> bool {
        self.retry_pending && !self.running
    }

    /// Termina la sessione tmux sul server (stessa autenticazione e gateway della scheda),
    /// poi la scheda si chiude. Se non riesce resta aperta con l'errore.
    pub fn kill_persist(&mut self) {
        if self.tmux.is_none() {
            return;
        }
        self.tmux_kill = true;
        self.retry_until = None;
        self.start();
    }

    /// Dentro tmux lo schermo è sempre quello alternativo: i programmi a schermo intero
    /// (vim, htop) non si distinguono dalla shell.
    fn full_screen_app(&self) -> bool {
        self.mode().contains(TermMode::ALT_SCREEN) && !matches!(self.tmux_phase, TmuxPhase::New | TmuxPhase::Resumed)
    }

    /// Cerca nell'output iniziale le righe stampate prima di tmux.
    fn check_tmux_phase(&mut self) {
        if self.tmux_phase != TmuxPhase::Waiting || self.tmux_kill {
            return;
        }
        let Some(name) = &self.tmux else { return };
        let [new, resumed, missing] = persist_markers(self.tool, name);
        let text = String::from_utf8_lossy(&self.early_output.lock().unwrap()).into_owned();
        let phase = if text.contains(&resumed) {
            TmuxPhase::Resumed
        } else if text.contains(&new) {
            TmuxPhase::New
        } else if text.contains(&missing) {
            TmuxPhase::Missing
        } else if self.mode().contains(TermMode::ALT_SCREEN) {
            // Riga persa ma tmux è partito: agganciata (senza rieseguire i comandi).
            TmuxPhase::Resumed
        } else {
            return;
        };
        self.tmux_phase = phase;
        self.attached_at = Some(std::time::Instant::now());
        if phase == TmuxPhase::Resumed {
            // La sessione ripresa ha già eseguito i comandi dopo la connessione.
            self.post_queue.clear();
        } else if !self.post_queue.is_empty() {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_POSTCMD, 200, None);
            }
        }
        notify_main(self.hwnd, self.id, SessionEvent::StateChanged);
    }

    fn retry_tick(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_RETRY);
        }
        if self.retry_pending && !self.running && self.pty.is_none() {
            self.start();
        }
    }

    pub fn start(&mut self) {
        self.stop_pty();
        self.retry_pending = false;
        self.tmux_phase = TmuxPhase::Waiting;
        self.exit_msg.clear();
        self.started_at = Some(std::time::Instant::now());
        self.attached_at = None;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_RETRY);
        }
        self.ensure_font();
        self.compute_grid();
        self.generation += 1;
        let listener = Listener { input: self.input.clone(), hwnd: self.hwnd.0 as isize, title: self.title.clone() };
        let size = TermSize::new(self.cols, self.rows);
        let term = Term::new(self.term_config(), &size, listener);
        let state = Arc::new(Mutex::new(TermState { term, parser: Processor::new() }));
        self.state = Some(state.clone());
        *self.title.lock().unwrap() = None;

        match self.spawn(state) {
            Ok(()) => {
                self.running = true;
                self.exit_code = None;
                // Comandi dopo la connessione (anche a ogni "Riconnetti"). Con tmux partono
                // solo in una sessione nuova (vedi `check_tmux_phase`).
                self.post_queue = if self.tmux_kill { Default::default() } else { post_command_lines(&self.conn.post_commands).into() };
                self.last_out = None;
                self.post_mark = None;
                if !self.post_queue.is_empty() && self.tmux.is_none() {
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_POSTCMD, 200, None);
                    }
                }
            }
            Err(e) => {
                self.running = false;
                let hint = match self.conn.launcher {
                    Launcher::Ssh => String::new(),
                    Launcher::Herdr => t!(
                        "\r\nVerifica che herdr sia installato su questo PC e raggiungibile dal PATH (herdr.exe).",
                        "\r\nMake sure herdr is installed on this PC and reachable from the PATH (herdr.exe)."
                    )
                    .into(),
                    Launcher::Custom => tf!("\r\nComando: {}", "\r\nCommand: {}", ssh_command_line(&self.conn)),
                };
                self.feed_local(&tf!(
                    "\r\n\x1b[31mImpossibile avviare {}: {e}{hint}\x1b[0m\r\n",
                    "\r\n\x1b[31mCould not start {}: {e}{hint}\x1b[0m\r\n",
                    self.conn.launcher.program()
                ));
            }
        }
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        notify_main(self.hwnd, self.id, SessionEvent::StateChanged);
    }

    fn feed_local(&self, text: &str) {
        if let Some(st) = &self.state {
            let mut g = st.lock().unwrap();
            let TermState { term, parser } = &mut *g;
            parser.advance(term, text.as_bytes());
        }
    }

    fn spawn(&mut self, state: Arc<Mutex<TermState>>) -> windows::core::Result<()> {
        unsafe {
            let mut in_r = HANDLE::default();
            let mut in_w = HANDLE::default();
            let mut out_r = HANDLE::default();
            let mut out_w = HANDLE::default();
            CreatePipe(&mut in_r, &mut in_w, None, 0)?;
            CreatePipe(&mut out_r, &mut out_w, None, 0)?;
            let size = COORD { X: self.cols as i16, Y: self.rows as i16 };
            self.pty_size = (self.cols, self.rows);
            let hpc = CreatePseudoConsole(size, in_r, out_w, 0);
            let _ = CloseHandle(in_r);
            let _ = CloseHandle(out_w);
            let hpc = match hpc {
                Ok(h) => h,
                Err(e) => {
                    let _ = CloseHandle(in_w);
                    let _ = CloseHandle(out_r);
                    return Err(e);
                }
            };

            // Lista attributi con la pseudo console.
            let mut attr_size = 0usize;
            let _ = InitializeProcThreadAttributeList(None, 1, None, &mut attr_size);
            let mut attr_buf = vec![0u8; attr_size];
            let attr_list = LPPROC_THREAD_ATTRIBUTE_LIST(attr_buf.as_mut_ptr() as *mut c_void);
            InitializeProcThreadAttributeList(Some(attr_list), 1, None, &mut attr_size)?;
            const PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE: usize = 0x0002_0016;
            UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                Some(hpc.0 as *const c_void),
                std::mem::size_of::<HPCON>(),
                None,
                None,
            )?;

            let mut si = STARTUPINFOEXW::default();
            si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            si.lpAttributeList = attr_list;

            // Password salvata: la fornisce Omnix stesso come SSH_ASKPASS, letta al volo dal
            // Credential Manager (mai su riga di comando né su disco).
            let mut env_set = Vec::new();
            let source = match &self.askpass {
                AskPass::None => None,
                AskPass::Target(t) => Some(("OMNIX_ASKPASS_TARGET", t.clone())),
                AskPass::Op(r) => Some(("OMNIX_ASKPASS_OP", r.clone())),
            };
            // Gateway SSH: file di configurazione generato e password dei salti.
            let gw = self.gw.as_ref().filter(|_| self.conn.launcher == Launcher::Ssh);
            let gw_conf = gw.and_then(|g| g.write_conf().ok().map(|conf| (conf, g.alias.clone())));
            let hops = gw.filter(|g| g.has_saved_passwords()).map(|g| g.hops_env());
            if source.is_some() || hops.is_some() {
                if let Ok(exe) = std::env::current_exe() {
                    let nonce = format!("{}-{}", std::process::id(), ASKPASS_NONCE.fetch_add(1, Ordering::Relaxed));
                    let mut vars = vec![
                        ("SSH_ASKPASS", exe.display().to_string()),
                        ("SSH_ASKPASS_REQUIRE", "force".to_string()),
                        ("OMNIX_ASKPASS_NONCE", nonce),
                    ];
                    vars.extend(source);
                    if let Some(h) = hops {
                        vars.push(("OMNIX_ASKPASS_HOPS", h));
                    }
                    for (k, v) in vars {
                        std::env::set_var(k, v);
                        env_set.push(k);
                    }
                }
            }
            std::env::set_var("TERM", "xterm-256color");

            let line = match (&self.tmux, &gw_conf) {
                (Some(name), via) => ssh_command_line_persist(
                    &self.conn,
                    via.as_ref().map(|(c, a)| (c.as_str(), a.as_str())),
                    self.tool,
                    name,
                    if self.tmux_kill { PersistCmd::Kill } else { PersistCmd::Attach },
                ),
                (None, Some((conf, alias))) => ssh_command_line_via(&self.conn, conf, alias),
                (None, None) => ssh_command_line(&self.conn),
            };
            let mut cmd = w(&line);
            // Terminale locale: si parte dalla cartella scelta (WSL la riceve con --cd).
            let mut dir_note = None;
            let cwd = (self.conn.protocol == Protocol::Local && self.conn.shell != LocalShell::Wsl).then(|| {
                let d = local_dir(&self.conn);
                if std::path::Path::new(&d).is_dir() {
                    d
                } else {
                    dir_note = Some(d);
                    std::env::var("USERPROFILE").unwrap_or_default()
                }
            });
            let cwd_w = cwd.as_deref().map(w);
            let mut pi = PROCESS_INFORMATION::default();
            let r = CreateProcessW(
                PCWSTR::null(),
                Some(PWSTR(cmd.0.as_mut_ptr())),
                None,
                None,
                false,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                None,
                cwd_w.as_ref().map(|d| d.pcwstr()).unwrap_or(PCWSTR::null()),
                &si.StartupInfo,
                &mut pi,
            );
            for k in env_set {
                std::env::remove_var(k);
            }
            DeleteProcThreadAttributeList(attr_list);
            if let Err(e) = r {
                ClosePseudoConsole(hpc);
                let _ = CloseHandle(in_w);
                let _ = CloseHandle(out_r);
                return Err(e);
            }
            let _ = CloseHandle(pi.hThread);
            if let Some(d) = dir_note {
                self.feed_local(&tf!(
                    "\x1b[33mCartella «{d}» non trovata: si parte dalla cartella dell'utente.\x1b[0m\r\n",
                    "\x1b[33mFolder \"{d}\" not found: starting from the user folder.\x1b[0m\r\n"
                ));
            }

            *self.input.lock().unwrap() = Some(SendHandle(in_w.0 as isize));

            // Thread lettore.
            let out = SendHandle(out_r.0 as isize);
            let dirty = self.dirty.clone();
            let hwnd = self.hwnd.0 as isize;
            let gen = self.generation;
            self.early_output.lock().unwrap().clear();
            let early = self.early_output.clone();
            std::thread::spawn(move || {
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let mut n = 0u32;
                    let ok = ReadFile(out.h(), Some(&mut buf), Some(&mut n), None);
                    if ok.is_err() || n == 0 {
                        break;
                    }
                    {
                        let mut e = early.lock().unwrap();
                        if e.len() < 32 * 1024 {
                            e.extend_from_slice(&buf[..n as usize]);
                        }
                    }
                    {
                        let mut g = state.lock().unwrap();
                        let TermState { term, parser } = &mut *g;
                        parser.advance(term, &buf[..n as usize]);
                    }
                    if !dirty.swap(true, Ordering::AcqRel) {
                        post(hwnd, WM_TERM_DIRTY, 0);
                    }
                }
                let _ = CloseHandle(out.h());
                post(hwnd, WM_TERM_DRAINED, gen as usize);
            });

            // Thread che attende la fine del processo.
            let proc_h = SendHandle(pi.hProcess.0 as isize);
            std::thread::spawn(move || {
                WaitForSingleObject(proc_h.h(), INFINITE);
                post(hwnd, WM_TERM_EXIT, gen as usize);
            });

            self.pty = Some(Pty { hpc, process: pi.hProcess, generation: gen });
            Ok(())
        }
    }

    fn stop_pty(&mut self) {
        if let Some(p) = self.pty.take() {
            unsafe {
                // Prima si termina ssh.exe: ClosePseudoConsole, con un client ancora vivo,
                // gli manda CTRL_CLOSE e aspetta fino a 5 secondi che esca.
                let _ = TerminateProcess(p.process, 1);
                if let Some(h) = self.input.lock().unwrap().take() {
                    let _ = CloseHandle(h.h());
                }
                // La chiusura della pseudo console (e dell'handle del processo) avviene in
                // background: l'interfaccia non deve mai aspettarla.
                let hpc = SendHandle(p.hpc.0 as isize);
                let process = SendHandle(p.process.0 as isize);
                std::thread::spawn(move || {
                    let _ = WaitForSingleObject(process.h(), 2000);
                    ClosePseudoConsole(HPCON(hpc.0 as _));
                    let _ = CloseHandle(process.h());
                });
            }
        }
        self.running = false;
    }

    /// Testo locale di fine sessione (vedi `exit_msg`).
    fn exit_note(&mut self, text: &str) {
        self.exit_msg.push_str(text);
        if self.drained_gen == self.generation {
            self.flush_exit_note();
        }
    }

    fn flush_exit_note(&mut self) {
        if self.exit_msg.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.exit_msg);
        self.feed_local(&text);
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn on_drained(&mut self, gen: u32) {
        if gen == self.generation {
            self.drained_gen = gen;
            if !self.running {
                self.flush_exit_note();
            }
        }
    }

    fn on_exit(&mut self, gen: u32) {
        let Some(p) = &self.pty else { return };
        if p.generation != gen {
            return;
        }
        let mut code = 0u32;
        unsafe {
            let _ = GetExitCodeProcess(p.process, &mut code);
        }
        self.stop_pty();
        self.exit_code = Some(code);
        // Ultimo output arrivato insieme alla fine del processo.
        self.check_tmux_phase();
        // ssh esce con 255 quando cade la connessione (o non si collega); ssh.exe di Windows
        // anche con -1.
        let ssh_error = code == 255 || code == u32::MAX;
        if self.tmux_kill {
            self.tmux_kill = false;
            if !ssh_error {
                // Terminata (o già inesistente): la scheda si chiude.
                notify_main(self.hwnd, self.id, SessionEvent::Ended);
                return;
            }
            let tool = self.tool.tool();
            self.exit_note(&tf!(
                "\r\n\x1b[31m[impossibile terminare la sessione {tool}: connessione non riuscita]\x1b[0m\r\n",
                "\r\n\x1b[31m[could not end the {tool} session: connection failed]\x1b[0m\r\n"
            ));
        } else if self.tmux.is_some() && ssh_error && crate::rdp::auto_reconnect() && self.tmux_phase != TmuxPhase::Missing {
            let now = std::time::Instant::now();
            let attached = matches!(self.tmux_phase, TmuxPhase::New | TmuxPhase::Resumed);
            // Sessione agganciata e poi caduta: nuova finestra di tentativi. Un tentativo
            // fallito (rete ancora giù) continua quella in corso.
            if attached {
                self.retry_until = Some(now + std::time::Duration::from_secs(RETRY_FOR_SECS));
            }
            match self.retry_until {
                Some(until) if now < until => {
                    let secs = if attached { RETRY_FIRST_SECS } else { RETRY_EVERY_SECS };
                    self.retry_pending = true;
                    let tool = self.tool.tool();
                    self.exit_note(&tf!(
                        "\r\n\x1b[0;33m[connessione persa: nuovo tentativo tra {secs} s, la sessione {tool} resta attiva sul server. Invio per riprovare subito]\x1b[0m\r\n",
                        "\r\n\x1b[0;33m[connection lost: retrying in {secs} s, the {tool} session stays alive on the server. Press Enter to retry now]\x1b[0m\r\n"
                    ));
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_RETRY, secs * 1000, None);
                        let _ = InvalidateRect(Some(self.hwnd), None, false);
                    }
                    notify_main(self.hwnd, self.id, SessionEvent::StateChanged);
                    return;
                }
                Some(_) => {
                    self.retry_until = None;
                    self.exit_note(t!(
                        "\r\n\x1b[0;90m[riconnessione automatica interrotta dopo 15 minuti]\x1b[0m",
                        "\r\n\x1b[0;90m[automatic reconnection stopped after 15 minutes]\x1b[0m"
                    ));
                }
                None => {}
            }
        } else {
            self.retry_until = None;
        }
        self.exit_note(&tf!(
            "\r\n\x1b[0;90m[sessione terminata, codice {}. Premi Invio per riconnetterti]\x1b[0m\r\n",
            "\r\n\x1b[0;90m[session ended, exit code {}. Press Enter to reconnect]\x1b[0m\r\n",
            code as i32
        ));
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
            // L'output finale può arrivare un attimo dopo la fine del processo: il controllo
            // degli errori noti (host key cambiata) si fa poco dopo.
            if code != 0 {
                SetTimer(Some(self.hwnd), TIMER_HOSTKEY, 300, None);
            }
        }
        notify_main(self.hwnd, self.id, SessionEvent::StateChanged);
    }

    /// "REMOTE HOST IDENTIFICATION HAS CHANGED": propone di rimuovere la vecchia chiave
    /// da known_hosts e riconnettersi. Mai in automatico: potrebbe essere un attacco MITM.
    fn check_host_key_changed(&mut self) {
        let text = String::from_utf8_lossy(&self.early_output.lock().unwrap()).into_owned();
        let Some(info) = parse_host_key_changed(&text) else { return };
        let owner = unsafe { GetAncestor(self.hwnd, GA_ROOT) };
        let msg = tf!(
            "La chiave SSH di {} è cambiata rispetto a quella salvata.\n\n\
             È normale se la macchina è stata reinstallata, ricreata o ha cambiato chiave; \
             altrimenti potrebbe trattarsi di un attacco (man-in-the-middle).\n\n\
             Nuova impronta: {}\n\n\
             Rimuovere la vecchia chiave e riconnettersi? ssh chiederà poi di accettare quella nuova.",
            "The SSH key of {} has changed from the saved one.\n\n\
             This is normal if the machine was reinstalled, recreated or changed its key; \
             otherwise it could be an attack (man-in-the-middle).\n\n\
             New fingerprint: {}\n\n\
             Remove the old key and reconnect? ssh will then ask you to accept the new one.",
            info.host,
            if info.fingerprint.is_empty() { "-" } else { &info.fingerprint }
        );
        let r = message_box(owner, &msg, t!("Chiave dell'host cambiata", "Host key changed"), MB_YESNO | MB_ICONWARNING);
        if r != IDYES {
            return;
        }
        match remove_known_host(&info) {
            Ok(()) => {
                self.feed_local(&tf!(
                    "\r\n\x1b[0;33m[vecchia chiave di {} rimossa da known_hosts]\x1b[0m\r\n",
                    "\r\n\x1b[0;33m[old key of {} removed from known_hosts]\x1b[0m\r\n",
                    info.host
                ));
                self.start();
            }
            Err(e) => {
                message_box(owner, &tf!("Impossibile aggiornare known_hosts:\n{e}", "Could not update known_hosts:\n{e}"), "Omnix", MB_ICONERROR);
            }
        }
    }

    pub fn focus(&self) {
        unsafe {
            let _ = SetFocus(Some(self.hwnd));
        }
    }

    /// File trascinati sul terminale: chiede la cartella remota e li copia con scp.
    fn on_drop(&mut self, files: Vec<std::path::PathBuf>) {
        if files.is_empty() {
            return;
        }
        let owner = unsafe { GetAncestor(self.hwnd, GA_ROOT) };
        if self.conn.host.trim().is_empty() {
            return;
        }
        let Some(dir) = crate::transfer::ask_remote_dir(owner, &self.conn, &files) else { return };
        crate::transfer::scp_upload(self.hwnd, self.conn.clone(), self.askpass.clone(), files, dir, self.gw.clone());
        self.focus();
    }

    pub fn close(&mut self) {
        unsafe {
            // La scheda sparisce subito; la pulizia segue.
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.stop_pty();
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
        }
    }

    fn compute_grid(&mut self) -> bool {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let cols = (((rc.right - rc.left) - PAD * 2) / self.cw).max(2) as usize;
        let rows = (((rc.bottom - rc.top) - PAD * 2) / self.ch).max(1) as usize;
        let changed = cols != self.cols || rows != self.rows;
        self.cols = cols;
        self.rows = rows;
        changed
    }

    fn on_size(&mut self) {
        if self.compute_grid() {
            if let Some(st) = &self.state {
                st.lock().unwrap().term.resize(TermSize::new(self.cols, self.rows));
            }
            // La ConPTY segue con un attimo di ritardo: una raffica di cambi (layout, pannello
            // che si chiude, trascinamento del bordo) diventa un solo ridimensionamento.
            if self.pty.is_some() {
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_RESIZE, RESIZE_DELAY_MS, None);
                }
            }
        }
        self.drop_backbuf();
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// Applica alla ConPTY la dimensione della griglia, se non si sta agganciando tmux.
    fn resize_tick(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_RESIZE);
        }
        let Some(p) = &self.pty else { return };
        if (self.cols, self.rows) == self.pty_size {
            return;
        }
        let holding = self.tmux.is_some()
            && match (self.attached_at, self.started_at) {
                (Some(a), _) => a.elapsed().as_millis() < RESIZE_HOLD_AFTER_MS,
                (None, Some(s)) => self.tmux_phase == TmuxPhase::Waiting && s.elapsed().as_secs() < RESIZE_HOLD_MAX_SECS,
                (None, None) => false,
            };
        if holding {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_RESIZE, 250, None);
            }
            return;
        }
        unsafe {
            let _ = ResizePseudoConsole(p.hpc, COORD { X: self.cols as i16, Y: self.rows as i16 });
        }
        self.pty_size = (self.cols, self.rows);
    }

    fn write(&self, data: &[u8]) {
        write_pipe(&self.input, data);
    }

    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }

    /// Invio alla shell: se la riga è un prompt con un comando, se ne misura la durata. Nei
    /// programmi a schermo intero (vim, htop, less) non si fa nulla.
    /// `typed`: il comando inviato da Omnix (comandi dopo la connessione); se manca, è quello
    /// digitato, letto dalla riga del cursore.
    fn command_started(&mut self, typed: Option<&str>) {
        if self.full_screen_app() {
            return;
        }
        let line = self.cursor_line();
        let cmd = match typed {
            Some(t) => t.trim().to_string(),
            None => command_of(&line),
        };
        if cmd.is_empty() || (typed.is_none() && is_user_prompt(&line)) {
            return;
        }
        self.cmd_start = Some((std::time::Instant::now(), cmd));
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_CMD, 1000, None);
        }
    }

    /// Comando finito se l'output è fermo da un po' e sullo schermo c'è di nuovo il prompt.
    fn cmd_tick(&mut self) {
        let Some((start, cmd)) = self.cmd_start.clone() else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_CMD);
            }
            return;
        };
        if !self.running {
            self.cmd_start = None;
            return;
        }
        let Some(last) = self.last_out else { return };
        if last < start || last.elapsed().as_millis() < CMD_QUIET_MS || self.full_screen_app() {
            return;
        }
        if !looks_like_prompt(&self.cursor_line()) {
            return;
        }
        self.cmd_start = None;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_CMD);
        }
        let secs = last.duration_since(start).as_secs();
        if secs >= CMD_NOTIFY_SECS {
            let short: String = cmd.chars().take(60).collect();
            let ell = if cmd.chars().count() > 60 { "…" } else { "" };
            self.notice = Some(tf!("«{short}{ell}» terminato dopo {}", "\"{short}{ell}\" finished after {}", human_duration(secs)));
            notify_main(self.hwnd, self.id, SessionEvent::Notice);
        }
    }

    /// Testo della riga dove si trova il cursore (il prompt, di solito).
    fn cursor_line(&self) -> String {
        let Some(st) = &self.state else { return String::new() };
        let g = st.lock().unwrap();
        let grid = g.term.grid();
        let line = grid.cursor.point.line;
        (0..self.cols).map(|c| grid[Point::new(line, Column(c))].c).collect::<String>().trim_end().to_string()
    }

    /// Invia il comando successivo quando la shell ha finito di scrivere e non sta chiedendo
    /// qualcosa all'utente (password di sudo, conferme).
    fn post_tick(&mut self) {
        if !self.running || self.post_queue.is_empty() {
            self.post_queue.clear();
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_POSTCMD);
            }
            return;
        }
        let Some(last) = self.last_out else { return };
        if last.elapsed().as_millis() < POSTCMD_QUIET_MS {
            return;
        }
        // Dopo un comando si aspetta almeno una risposta (eco, nuovo prompt).
        if self.post_mark == Some(self.out_events) {
            return;
        }
        if is_user_prompt(&self.cursor_line()) {
            return;
        }
        let Some(cmd) = self.post_queue.pop_front() else { return };
        self.scroll_to_bottom();
        self.command_started(Some(&cmd));
        self.write(format!("{cmd}\r").as_bytes());
        self.post_mark = Some(self.out_events);
    }

    fn mode(&self) -> TermMode {
        self.state.as_ref().map(|s| *s.lock().unwrap().term.mode()).unwrap_or(TermMode::NONE)
    }

    fn scroll_to_bottom(&self) {
        if let Some(st) = &self.state {
            let mut g = st.lock().unwrap();
            if g.term.grid().display_offset() != 0 {
                g.term.scroll_display(Scroll::Bottom);
            }
        }
    }

    fn send_input(&self, data: &[u8]) {
        self.scroll_to_bottom();
        if let Some(st) = &self.state {
            st.lock().unwrap().term.selection = None;
        }
        self.write(data);
    }

    fn paste(&self) {
        let Some(text) = clipboard_get(self.hwnd) else { return };
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.mode().contains(TermMode::BRACKETED_PASTE) {
            let clean = text.replace('\x1b', "");
            self.send_input(format!("\x1b[200~{clean}\x1b[201~").as_bytes());
        } else {
            self.send_input(text.as_bytes());
        }
    }

    fn copy_selection(&self) -> bool {
        if let Some(st) = &self.state {
            if let Some(s) = st.lock().unwrap().term.selection_to_string() {
                if !s.is_empty() {
                    clipboard_set(self.hwnd, &s);
                    return true;
                }
            }
        }
        false
    }

    // -------------------------------------------------------------- tastiera

    fn on_keydown(&mut self, vk: u16) -> bool {
        let ctrl = key_down(VK_CONTROL);
        let shift = key_down(VK_SHIFT);
        let alt = key_down(VK_MENU);

        if !self.running && vk == VK_RETURN.0 && self.pty.is_none() {
            self.start();
            return true;
        }
        // Scorciatoie locali.
        if ctrl && shift && vk == b'C' as u16 {
            self.copy_selection();
            return true;
        }
        if (ctrl && shift && vk == b'V' as u16) || (shift && vk == VK_INSERT.0) {
            self.paste();
            return true;
        }
        if shift && (vk == VK_PRIOR.0 || vk == VK_NEXT.0) {
            if let Some(st) = &self.state {
                st.lock().unwrap().term.scroll_display(if vk == VK_PRIOR.0 { Scroll::PageUp } else { Scroll::PageDown });
            }
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
            return true;
        }

        let m = self.mode();
        let mods = 1 + (shift as u8) + (alt as u8) * 2 + (ctrl as u8) * 4;
        let app = m.contains(TermMode::APP_CURSOR);
        let csi = |final_: char| -> String {
            if mods > 1 {
                format!("\x1b[1;{mods}{final_}")
            } else if app {
                format!("\x1bO{final_}")
            } else {
                format!("\x1b[{final_}")
            }
        };
        let tilde = |n: u8| -> String {
            if mods > 1 {
                format!("\x1b[{n};{mods}~")
            } else {
                format!("\x1b[{n}~")
            }
        };
        let ss3 = |final_: char| -> String {
            if mods > 1 {
                format!("\x1b[1;{mods}{final_}")
            } else {
                format!("\x1bO{final_}")
            }
        };
        let seq = match VIRTUAL_KEY(vk) {
            VK_UP => csi('A'),
            VK_DOWN => csi('B'),
            VK_RIGHT => csi('C'),
            VK_LEFT => csi('D'),
            VK_HOME => csi('H'),
            VK_END => csi('F'),
            VK_INSERT => tilde(2),
            VK_DELETE => tilde(3),
            VK_PRIOR => tilde(5),
            VK_NEXT => tilde(6),
            VK_F1 => ss3('P'),
            VK_F2 => ss3('Q'),
            VK_F3 => ss3('R'),
            VK_F4 => ss3('S'),
            VK_F5 => tilde(15),
            VK_F6 => tilde(17),
            VK_F7 => tilde(18),
            VK_F8 => tilde(19),
            VK_F9 => tilde(20),
            VK_F10 => tilde(21),
            VK_F11 => tilde(23),
            VK_F12 => tilde(24),
            VK_TAB if shift => "\x1b[Z".to_string(),
            VK_SPACE if ctrl => "\0".to_string(),
            VK_BACK if ctrl => "\x08".to_string(),
            VK_BACK if alt => "\x1b\x7f".to_string(),
            _ => return false,
        };
        self.send_input(seq.as_bytes());
        true
    }

    fn on_char(&mut self, ch: u16, alt: bool, pending_high: &mut u16) {
        let c = match ch {
            0xD800..=0xDBFF => {
                *pending_high = ch;
                return;
            }
            0xDC00..=0xDFFF => {
                let hi = std::mem::take(pending_high);
                if hi == 0 {
                    return;
                }
                char::from_u32(0x10000 + (((hi as u32) - 0xD800) << 10) + ((ch as u32) - 0xDC00))
            }
            _ => char::from_u32(ch as u32),
        };
        let Some(c) = c else { return };
        let mut out = Vec::with_capacity(8);
        if alt {
            out.push(0x1b);
        }
        if c == '\r' {
            self.command_started(None);
        }
        match c {
            '\u{8}' => out.push(0x7f), // Backspace -> DEL come xterm
            '\r' => out.push(b'\r'),
            c => {
                let mut b = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
            }
        }
        self.send_input(&out);
    }

    // -------------------------------------------------------------- mouse

    fn cell_at(&self, x: i32, y: i32) -> (Point, Direction, usize, usize) {
        let col = ((x - PAD).max(0) / self.cw) as usize;
        let row = ((y - PAD).max(0) / self.ch) as usize;
        let col = col.min(self.cols.saturating_sub(1));
        let row = row.min(self.rows.saturating_sub(1));
        let side = if ((x - PAD).max(0) % self.cw) < self.cw / 2 { Direction::Left } else { Direction::Right };
        let offset = self.state.as_ref().map(|s| s.lock().unwrap().term.grid().display_offset()).unwrap_or(0);
        (Point::new(Line(row as i32 - offset as i32), Column(col)), side, col, row)
    }

    fn mouse_report(&self, button: u8, col: usize, row: usize, pressed: bool, motion: bool) -> bool {
        let m = self.mode();
        if !m.intersects(TermMode::MOUSE_MODE) || key_down(VK_SHIFT) {
            return false;
        }
        if motion && !m.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
            return true;
        }
        let mut b = button as u32;
        if motion {
            b += 32;
        }
        if key_down(VK_CONTROL) {
            b += 16;
        }
        if m.contains(TermMode::SGR_MOUSE) {
            let s = format!("\x1b[<{};{};{}{}", b, col + 1, row + 1, if pressed { 'M' } else { 'm' });
            self.write(s.as_bytes());
        } else {
            let b = if pressed { b } else { 3 };
            if col < 223 && row < 223 {
                self.write(&[0x1b, b'[', b'M', (32 + b) as u8, (33 + col) as u8, (33 + row) as u8]);
            }
        }
        true
    }

    /// Parola sotto il punto, intesa come nome o percorso di file: (riga, prima e ultima
    /// colonna, testo). Si ferma a spazi, apici e parentesi; toglie la punteggiatura in fondo
    /// e i segni di `ls -F` (`*`, `/` finale resta: è una cartella).
    fn word_at(&self, pt: Point) -> Option<(i32, usize, usize, String)> {
        let st = self.state.as_ref()?;
        let g = st.lock().unwrap();
        let grid = g.term.grid();
        let cols = {
            use alacritty_terminal::grid::Dimensions;
            self.cols.min(g.term.columns())
        };
        if pt.column.0 >= cols {
            return None;
        }
        let row = &grid[pt.line];
        let cells: Vec<(usize, char)> = (0..cols)
            .filter(|&c| !row[Column(c)].flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER))
            .map(|c| (c, row[Column(c)].c))
            .collect();
        let stop = |ch: char| ch.is_whitespace() || ch == '\0' || "\"'`()<>[]{}|;,".contains(ch);
        let i = cells.iter().rposition(|&(c, _)| c <= pt.column.0)?;
        if stop(cells[i].1) {
            return None;
        }
        let mut a = i;
        while a > 0 && !stop(cells[a - 1].1) {
            a -= 1;
        }
        let mut b = i;
        while b + 1 < cells.len() && !stop(cells[b + 1].1) {
            b += 1;
        }
        while b > a && ":.,*=@".contains(cells[b].1) {
            b -= 1;
        }
        let text: String = cells[a..=b].iter().map(|c| c.1).collect();
        // Il prompt ("utente@host:~$") e la sola punteggiatura non sono file.
        if text.chars().all(|c| !c.is_alphanumeric()) || text.ends_with('$') || text.ends_with('#') {
            return None;
        }
        Some((pt.line.0, cells[a].0, cells[b].0, text))
    }

    /// Aggiorna il nome di file evidenziato (solo con Ctrl premuto e senza selezione in corso).
    fn update_hover(&mut self, pt: Option<Point>) {
        let new = match pt {
            Some(pt) if key_down(VK_CONTROL) && !self.selecting && self.mouse_btn.is_none() && self.can_download() => self.word_at(pt),
            _ => None,
        };
        if new.as_ref().map(|h| (h.0, h.1, h.2)) != self.hover.as_ref().map(|h| (h.0, h.1, h.2)) {
            self.hover = new;
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
                // Cursore a manina (o di nuovo I-beam) senza aspettare un movimento.
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                let _ = SetCursorPos(p.x, p.y);
            }
        }
    }

    /// Ricalcola l'evidenziazione con il mouse dov'è adesso (Ctrl premuto o rilasciato).
    fn refresh_hover(&mut self) {
        let mut p = POINT::default();
        let mut rc = RECT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
            let _ = ScreenToClient(self.hwnd, &mut p);
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let inside = p.x >= 0 && p.y >= 0 && p.x < rc.right && p.y < rc.bottom;
        let pt = inside.then(|| self.cell_at(p.x, p.y).0);
        self.update_hover(pt);
    }

    /// Download possibile: connessione SSH con un host (serve un ssh separato).
    fn can_download(&self) -> bool {
        self.conn.launcher == Launcher::Ssh && !self.conn.host.trim().is_empty()
    }

    /// Ctrl+clic su un nome di file: menu con download e copia del nome.
    fn file_menu(&mut self, name: String, x: i32, y: i32) {
        const DL: u16 = 1;
        const DL_TO: u16 = 2;
        const COPY: u16 = 3;
        use crate::gfx::glyph;
        let items = vec![
            crate::menu::Item::new(0, &name, false, false),
            crate::menu::Item::separator(),
            crate::menu::Item::new(DL, t!("Scarica in Download", "Download to Downloads"), true, false).with_glyph(glyph::DOWNLOAD),
            crate::menu::Item::new(DL_TO, t!("Scarica in…", "Download to…"), true, false).with_glyph(glyph::FOLDER),
            crate::menu::Item::separator(),
            crate::menu::Item::new(COPY, t!("Copia nome", "Copy name"), true, false).with_glyph(glyph::COPY),
        ];
        let mut p = POINT { x, y };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut p);
        }
        let owner = unsafe { GetAncestor(self.hwnd, GA_ROOT) };
        let choice = crate::menu::popup(owner, items, p.x, p.y, 0.0);
        self.hover = None;
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        match choice {
            Some(DL) => self.download(name, crate::transfer::downloads_dir()),
            Some(DL_TO) => {
                if let Some(dir) = crate::mainwin::pick_folder(owner, t!("Scarica in", "Download to")) {
                    self.download(name, dir);
                }
            }
            Some(COPY) => clipboard_set(self.hwnd, &name),
            _ => {}
        }
        self.focus();
    }

    /// Cartella remota del file: percorso assoluto, sessione tmux (la chiede a tmux), titolo del
    /// terminale ("utente@host: /cartella", impostato da bash su Debian, Ubuntu, RHEL...) o,
    /// se non si sa, chiesta all'utente.
    fn download(&mut self, name: String, dest: std::path::PathBuf) {
        use crate::transfer::RemoteDir;
        let dir = if name.starts_with('/') || name.starts_with("~/") {
            RemoteDir::None
        } else if let (Some(t), Persist::Tmux, false) = (&self.tmux, self.tool, self.tmux_phase == TmuxPhase::Missing) {
            RemoteDir::Tmux(t.clone())
        } else if let Some(d) = self.title.lock().unwrap().as_deref().and_then(title_dir) {
            RemoteDir::Dir(d)
        } else {
            let owner = unsafe { GetAncestor(self.hwnd, GA_ROOT) };
            match crate::transfer::ask_download_dir(owner, &self.conn, &name, None, None) {
                Some(d) => RemoteDir::Dir(d),
                None => return,
            }
        };
        crate::transfer::ssh_download(self.hwnd, self.conn.clone(), self.askpass.clone(), self.gw.clone(), name, dir, dest);
    }

    fn on_mouse(&mut self, msg: u32, x: i32, y: i32) {
        let (pt, side, col, row) = self.cell_at(x, y);
        // Ctrl+clic su un nome di file: menu di download (anche con le app che usano il mouse).
        if msg == WM_LBUTTONDOWN && key_down(VK_CONTROL) && !self.selecting && self.can_download() {
            if let Some(w) = self.word_at(pt) {
                self.file_menu(w.3, x, y);
                return;
            }
        }
        if msg == WM_MOUSEMOVE {
            self.update_hover(Some(pt));
        }
        let btn = match msg {
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK => 0,
            WM_MBUTTONDOWN | WM_MBUTTONUP => 1,
            WM_RBUTTONDOWN | WM_RBUTTONUP => 2,
            _ => self.mouse_btn.unwrap_or(3),
        };
        let pressed = matches!(msg, WM_LBUTTONDOWN | WM_MBUTTONDOWN | WM_RBUTTONDOWN | WM_LBUTTONDBLCLK);
        let released = matches!(msg, WM_LBUTTONUP | WM_MBUTTONUP | WM_RBUTTONUP);

        if pressed {
            unsafe {
                let _ = SetFocus(Some(self.hwnd));
                SetCapture(self.hwnd);
            }
        }
        if released {
            unsafe {
                let _ = ReleaseCapture();
            }
        }

        // Applicazioni che vogliono il mouse (mc, htop, vim con mouse=a)...
        if !self.selecting {
            if pressed && self.mouse_report(btn, col, row, true, false) {
                self.mouse_btn = Some(btn);
                return;
            }
            if released && self.mouse_btn.is_some() {
                self.mouse_btn = None;
                self.mouse_report(btn, col, row, false, false);
                return;
            }
            if msg == WM_MOUSEMOVE && self.mouse_btn.is_some() {
                self.mouse_report(btn, col, row, true, true);
                return;
            }
        }

        let Some(st) = self.state.clone() else { return };
        match msg {
            WM_LBUTTONDOWN => {
                st.lock().unwrap().term.selection = Some(Selection::new(SelectionType::Simple, pt, side));
                self.selecting = true;
            }
            WM_LBUTTONDBLCLK => {
                st.lock().unwrap().term.selection = Some(Selection::new(SelectionType::Semantic, pt, side));
                self.selecting = true;
            }
            WM_MOUSEMOVE if self.selecting => {
                if let Some(sel) = st.lock().unwrap().term.selection.as_mut() {
                    sel.update(pt, side);
                }
            }
            WM_LBUTTONUP if self.selecting => {
                self.selecting = false;
                let empty = {
                    let mut g = st.lock().unwrap();
                    if let Some(sel) = g.term.selection.as_mut() {
                        sel.update(pt, side);
                    }
                    let empty = g.term.selection.as_ref().map(|s| s.is_empty()).unwrap_or(true);
                    if empty {
                        g.term.selection = None;
                    }
                    empty
                };
                // Come PuTTY: la selezione viene copiata subito negli appunti.
                if !empty {
                    self.copy_selection();
                }
            }
            WM_RBUTTONUP => {
                // Clic destro: incolla (come PuTTY).
                self.paste();
            }
            _ => return,
        }
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn on_wheel(&mut self, delta: i32, x: i32, y: i32) {
        if key_down(VK_CONTROL) {
            // Zoom temporaneo della sessione.
            let before = self.font_points();
            self.zoom += if delta > 0 { 1.0 } else { -1.0 };
            self.zoom = self.zoom.clamp(6.0 - self.style.size, 48.0 - self.style.size);
            if self.font_points() != before {
                self.refont();
            }
            return;
        }
        let lines = (delta / 40).clamp(-15, 15);
        if lines == 0 {
            return;
        }
        let m = self.mode();
        if m.intersects(TermMode::MOUSE_MODE) && !key_down(VK_SHIFT) {
            let mut p = POINT { x, y };
            unsafe {
                let _ = ScreenToClient(self.hwnd, &mut p);
            }
            let (_, _, col, row) = self.cell_at(p.x, p.y);
            let b = if delta > 0 { 64 } else { 65 };
            for _ in 0..lines.abs().min(5) {
                self.mouse_report(b, col, row, true, false);
            }
            return;
        }
        if m.contains(TermMode::ALT_SCREEN) && m.contains(TermMode::ALTERNATE_SCROLL) {
            let seq = if delta > 0 {
                if m.contains(TermMode::APP_CURSOR) { "\x1bOA" } else { "\x1b[A" }
            } else if m.contains(TermMode::APP_CURSOR) {
                "\x1bOB"
            } else {
                "\x1b[B"
            };
            self.write(seq.repeat(lines.unsigned_abs() as usize).as_bytes());
            return;
        }
        if let Some(st) = &self.state {
            st.lock().unwrap().term.scroll_display(Scroll::Delta(lines));
        }
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    // -------------------------------------------------------------- rendering

    fn drop_backbuf(&mut self) {
        if let Some((dc, bmp, old, _, _)) = self.backbuf.take() {
            unsafe {
                SelectObject(dc, old);
                let _ = DeleteObject(bmp.into());
                let _ = DeleteDC(dc);
            }
        }
    }

    fn paint(&mut self, hdc: HDC) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let (w_, h_) = (rc.right.max(1), rc.bottom.max(1));
        if self.backbuf.as_ref().map(|b| (b.3, b.4)) != Some((w_, h_)) {
            self.drop_backbuf();
            unsafe {
                let dc = CreateCompatibleDC(Some(hdc));
                let bmp = CreateCompatibleBitmap(hdc, w_, h_);
                let old = SelectObject(dc, bmp.into());
                self.backbuf = Some((dc, bmp, old, w_, h_));
            }
        }
        let dc = self.backbuf.as_ref().unwrap().0;
        unsafe {
            let bg = CreateSolidBrush(rgb_ref(self.pal.bg));
            FillRect(dc, &rc, bg);
            let _ = DeleteObject(bg.into());
            SelectObject(dc, self.font.into());
            SetBkMode(dc, OPAQUE);
        }

        if let Some(st) = self.state.clone() {
            let g = st.lock().unwrap();
            self.draw_grid(dc, &g.term);
        }

        unsafe {
            let _ = BitBlt(hdc, 0, 0, w_, h_, Some(dc), 0, 0, SRCCOPY);
        }
    }

    fn draw_grid(&self, dc: HDC, term: &Term<Listener>) {
        let content = term.renderable_content();
        let colors = content.colors;
        let offset = content.display_offset as i32;
        let sel = content.selection;
        let cursor = content.cursor;
        let (cw, ch) = (self.cw, self.ch);

        // Accumulo di run con attributi identici sulla stessa riga.
        struct Run {
            row: i32,
            col: i32,
            fg: u32,
            bg: u32,
            bold: bool,
            underline: bool,
            strike: bool,
            text: Vec<u16>,
            dx: Vec<i32>,
            cells: i32,
        }
        let mut run: Option<Run> = None;
        let flush = |r: &Run| unsafe {
            let x = PAD + r.col * cw;
            let y = PAD + r.row * ch;
            let rect = RECT { left: x, top: y, right: x + r.cells * cw, bottom: y + ch };
            SetTextColor(dc, COLORREF(r.fg));
            SetBkColor(dc, COLORREF(r.bg));
            if r.bold {
                SelectObject(dc, self.font_bold.into());
            }
            let _ = ExtTextOutW(dc, x, y, ETO_OPAQUE | ETO_CLIPPED, Some(&rect), PCWSTR(r.text.as_ptr()), r.text.len() as u32, Some(r.dx.as_ptr()));
            if r.bold {
                SelectObject(dc, self.font.into());
            }
            if r.underline || r.strike {
                let pen = CreatePen(PS_SOLID, 1, COLORREF(r.fg));
                let old = SelectObject(dc, pen.into());
                let ly = if r.underline { y + ch - 2 } else { y + ch / 2 };
                let _ = MoveToEx(dc, x, ly, None);
                let _ = LineTo(dc, rect.right, ly);
                SelectObject(dc, old);
                let _ = DeleteObject(pen.into());
            }
        };

        for indexed in content.display_iter {
            let cell = indexed.cell;
            let point = indexed.point;
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) || cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let row = point.line.0 + offset;
            let col = point.column.0 as i32;
            let mut fg = resolve(cell.fg, colors, true, cell.flags, &self.pal);
            let mut bg = resolve(cell.bg, colors, false, Flags::empty(), &self.pal);
            let selected = sel.map(|s| s.contains(point)).unwrap_or(false);
            if cell.flags.contains(Flags::INVERSE) ^ selected {
                std::mem::swap(&mut fg, &mut bg);
            }
            if cell.flags.contains(Flags::HIDDEN) {
                fg = bg;
            }
            let width = if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
            let bold = cell.flags.contains(Flags::BOLD);
            let underline = cell.flags.intersects(Flags::ALL_UNDERLINES);
            let strike = cell.flags.contains(Flags::STRIKEOUT);
            let c = if cell.c == '\0' { ' ' } else { cell.c };

            let same = run.as_ref().map(|r| {
                r.row == row && r.col + r.cells == col && r.fg == fg && r.bg == bg && r.bold == bold && r.underline == underline && r.strike == strike
            });
            if same != Some(true) {
                if let Some(r) = run.take() {
                    flush(&r);
                }
                run = Some(Run { row, col, fg, bg, bold, underline, strike, text: Vec::with_capacity(128), dx: Vec::with_capacity(128), cells: 0 });
            }
            let r = run.as_mut().unwrap();
            let mut buf = [0u16; 2];
            let units = c.encode_utf16(&mut buf);
            r.text.push(units[0]);
            r.dx.push(cw * width);
            if units.len() > 1 {
                r.text.push(units[1]);
                *r.dx.last_mut().unwrap() = 0;
                let n = r.dx.len();
                r.dx[n - 2] = cw * width;
                r.dx[n - 1] = 0;
            }
            r.cells += width;
        }
        if let Some(r) = run.take() {
            flush(&r);
        }

        // Cursore
        if cursor.shape != CursorShape::Hidden && self.running {
            let row = cursor.point.line.0 + offset;
            if row >= 0 && (row as usize) < self.rows {
                let x = PAD + cursor.point.column.0 as i32 * cw;
                let y = PAD + row * ch;
                let color = colors[NamedColor::Cursor].map(rgb_u32).unwrap_or(rgb_u32(self.pal.cursor));
                unsafe {
                    let br = CreateSolidBrush(COLORREF(color));
                    let r = match (self.focused, cursor.shape) {
                        (true, CursorShape::Beam) => RECT { left: x, top: y, right: x + 2.max(cw / 8), bottom: y + ch },
                        (true, CursorShape::Underline) => RECT { left: x, top: y + ch - 2.max(ch / 8), right: x + cw, bottom: y + ch },
                        (true, _) => RECT { left: x, top: y, right: x + cw, bottom: y + ch },
                        (false, _) => RECT { left: x, top: y, right: x + cw, bottom: y + ch },
                    };
                    if self.focused && cursor.shape != CursorShape::HollowBlock {
                        if cursor.shape == CursorShape::Block {
                            // Blocco pieno con il carattere in inverso.
                            FillRect(dc, &r, br);
                            let grid = term.grid();
                            let cell = &grid[cursor.point];
                            if cell.c != ' ' && cell.c != '\0' {
                                SetTextColor(dc, rgb_ref(self.pal.bg));
                                SetBkMode(dc, TRANSPARENT);
                                let mut buf = [0u16; 2];
                                let u = cell.c.encode_utf16(&mut buf);
                                let _ = ExtTextOutW(dc, x, y, ETO_CLIPPED, Some(&r), PCWSTR(u.as_ptr()), u.len() as u32, None);
                                SetBkMode(dc, OPAQUE);
                            }
                        } else {
                            FillRect(dc, &r, br);
                        }
                    } else {
                        FrameRect(dc, &r, br);
                    }
                    let _ = DeleteObject(br.into());
                }
            }
        }

        // Nome di file sotto il mouse con Ctrl: sottolineato.
        if let Some((line, a, b, _)) = &self.hover {
            let row = line + offset;
            if row >= 0 && (row as usize) < self.rows {
                let y = PAD + row * ch + ch - 1;
                unsafe {
                    let pen = CreatePen(PS_SOLID, 1, rgb_ref(self.pal.fg));
                    let old = SelectObject(dc, pen.into());
                    let _ = MoveToEx(dc, PAD + *a as i32 * cw, y, None);
                    let _ = LineTo(dc, PAD + (*b as i32 + 1) * cw, y);
                    SelectObject(dc, old);
                    let _ = DeleteObject(pen.into());
                }
            }
        }

        // Indicatore di scrollback
        if offset > 0 {
            let txt = format!(" ↑ {offset} ");
            let wt: Vec<u16> = txt.encode_utf16().collect();
            unsafe {
                let mut rc = RECT::default();
                let _ = GetClientRect(self.hwnd, &mut rc);
                SetTextColor(dc, COLORREF(0x00000000));
                SetBkColor(dc, COLORREF(0x0000C0FF));
                let x = rc.right - (wt.len() as i32 + 1) * cw;
                let _ = ExtTextOutW(dc, x, PAD, ETO_OPAQUE, None, PCWSTR(wt.as_ptr()), wt.len() as u32, None);
            }
        }
    }
}

impl Drop for TermSession {
    fn drop(&mut self) {
        self.stop_pty();
        self.drop_backbuf();
        unsafe {
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font.into());
                let _ = DeleteObject(self.font_bold.into());
            }
        }
    }
}

fn key_down(vk: VIRTUAL_KEY) -> bool {
    unsafe { (GetKeyState(vk.0 as i32) as u16 & 0x8000) != 0 }
}

// ------------------------------------------------------------------ colori

// COLORREF = 0x00BBGGRR
fn hex(c: u32) -> Rgb {
    Rgb { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8 }
}
fn rgb_u32(c: Rgb) -> u32 {
    (c.r as u32) | ((c.g as u32) << 8) | ((c.b as u32) << 16)
}
fn rgb_ref(c: Rgb) -> COLORREF {
    COLORREF(rgb_u32(c))
}
fn dim(c: Rgb) -> Rgb {
    Rgb { r: (c.r as u16 * 2 / 3) as u8, g: (c.g as u16 * 2 / 3) as u8, b: (c.b as u16 * 2 / 3) as u8 }
}

/// Colori dello schema in uso, già convertiti.
struct Palette {
    fg: Rgb,
    bg: Rgb,
    cursor: Rgb,
    ansi: [Rgb; 16],
    bold_bright: bool,
}

impl Palette {
    fn new(st: &TermStyle) -> Palette {
        let sc = st.scheme();
        Palette { fg: hex(sc.fg), bg: hex(sc.bg), cursor: hex(sc.cursor), ansi: sc.ansi.map(hex), bold_bright: st.bold_bright }
    }
}

fn indexed(i: u8, pal: &Palette) -> Rgb {
    match i {
        0..=15 => pal.ansi[i as usize],
        16..=231 => {
            let i = i - 16;
            let v = |x: u8| if x == 0 { 0 } else { 55 + x * 40 };
            Rgb { r: v(i / 36), g: v((i / 6) % 6), b: v(i % 6) }
        }
        _ => {
            let g = 8 + (i - 232) * 10;
            Rgb { r: g, g, b: g }
        }
    }
}

fn resolve(c: Color, colors: &alacritty_terminal::term::color::Colors, is_fg: bool, flags: Flags, pal: &Palette) -> u32 {
    let brighten = is_fg && pal.bold_bright && flags.contains(Flags::BOLD);
    let rgb = match c {
        Color::Spec(rgb) => rgb,
        Color::Indexed(i) => {
            let i = if brighten && i < 8 { i + 8 } else { i };
            colors[i as usize].unwrap_or_else(|| indexed(i, pal))
        }
        Color::Named(n) => {
            let idx = n as usize;
            if let Some(c) = colors[idx] {
                c
            } else {
                match n {
                    NamedColor::Foreground | NamedColor::BrightForeground => pal.fg,
                    NamedColor::Background => pal.bg,
                    NamedColor::DimForeground => dim(pal.fg),
                    NamedColor::Cursor => pal.cursor,
                    _ if idx < 16 => {
                        let i = if brighten && idx < 8 { idx + 8 } else { idx };
                        pal.ansi[i]
                    }
                    // Dim*: versione attenuata dei colori base.
                    _ if (259..267).contains(&idx) => dim(pal.ansi[idx - 259]),
                    _ => pal.fg,
                }
            }
        }
    };
    let rgb = if is_fg && flags.contains(Flags::DIM) { dim(rgb) } else { rgb };
    rgb_u32(rgb)
}

// ------------------------------------------------------------------ window proc

thread_local! {
    static HIGH_SURROGATE: std::cell::Cell<u16> = const { std::cell::Cell::new(0) };
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TermSession;
        if p.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let s = &mut *p;
        match msg {
            WM_TERM_DIRTY => {
                s.dirty.store(false, Ordering::Release);
                s.last_out = Some(std::time::Instant::now());
                s.out_events += 1;
                s.check_tmux_phase();
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_TERM_EXIT => {
                s.on_exit(wp.0 as u32);
                LRESULT(0)
            }
            WM_TERM_DRAINED => {
                s.on_drained(wp.0 as u32);
                LRESULT(0)
            }
            WM_TERM_TITLE => LRESULT(0),
            crate::transfer::WM_DOWNLOAD_RETRY => {
                let r = Box::from_raw(lp.0 as *mut crate::transfer::DownloadRetry);
                let owner = GetAncestor(hwnd, GA_ROOT);
                if let Some(d) = crate::transfer::ask_download_dir(owner, &s.conn, &r.name, Some(&r.why), Some(&r.dir)) {
                    crate::transfer::ssh_download(hwnd, s.conn.clone(), s.askpass.clone(), s.gw.clone(), r.name.clone(), crate::transfer::RemoteDir::Dir(d), r.dest_dir.clone());
                }
                s.focus();
                LRESULT(0)
            }
            WM_DROPFILES => {
                let files = crate::transfer::dropped_files(wp);
                s.on_drop(files);
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_RESIZE => {
                s.resize_tick();
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_RETRY => {
                s.retry_tick();
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_CMD => {
                s.cmd_tick();
                LRESULT(0)
            }
            WM_TERM_BELL => {
                // Al massimo una notifica ogni 5 secondi (una raffica di BEL non deve spammare).
                if s.last_bell.map(|t| t.elapsed().as_secs() >= 5).unwrap_or(true) {
                    s.last_bell = Some(std::time::Instant::now());
                    s.notice = Some(t!("campanella dal terminale", "terminal bell").into());
                    notify_main(hwnd, s.id, SessionEvent::Notice);
                }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_POSTCMD => {
                s.post_tick();
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_HOSTKEY => {
                let _ = KillTimer(Some(hwnd), TIMER_HOSTKEY);
                s.check_host_key_changed();
                LRESULT(0)
            }
            WM_SIZE => {
                s.on_size();
                LRESULT(0)
            }
            WM_DPICHANGED_AFTERPARENT => {
                s.ensure_font();
                s.on_size();
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                s.paint(hdc);
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_SETCURSOR if s.hover.is_some() && (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
                if let Ok(c) = LoadCursorW(None, IDC_HAND) {
                    SetCursor(Some(c));
                }
                LRESULT(1)
            }
            WM_KEYUP | WM_SYSKEYUP if wp.0 as u16 == VK_CONTROL.0 => {
                s.update_hover(None);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_SETFOCUS | WM_KILLFOCUS => {
                if msg == WM_KILLFOCUS {
                    s.update_hover(None);
                }
                s.focused = msg == WM_SETFOCUS;
                if s.mode().contains(TermMode::FOCUS_IN_OUT) {
                    s.write(if s.focused { b"\x1b[I" } else { b"\x1b[O" });
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_GETDLGCODE => LRESULT((DLGC_WANTALLKEYS | DLGC_WANTCHARS | DLGC_WANTARROWS | DLGC_WANTTAB) as isize),
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                if wp.0 as u16 == VK_CONTROL.0 && lp.0 & (1 << 30) == 0 {
                    // Ctrl appena premuto: evidenzia subito il nome di file sotto il mouse.
                    s.refresh_hover();
                }
                if s.on_keydown(wp.0 as u16) {
                    return LRESULT(0);
                }
                if msg == WM_SYSKEYDOWN && wp.0 as u16 == VK_F4.0 {
                    return DefWindowProcW(hwnd, msg, wp, lp);
                }
                LRESULT(0)
            }
            WM_CHAR | WM_SYSCHAR => {
                HIGH_SURROGATE.with(|h| {
                    let mut v = h.get();
                    s.on_char(wp.0 as u16, msg == WM_SYSCHAR, &mut v);
                    h.set(v);
                });
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_RBUTTONDOWN
            | WM_RBUTTONUP | WM_MOUSEMOVE => {
                s.on_mouse(msg, get_x_lparam(lp), get_y_lparam(lp));
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                s.on_wheel(hiword(wp.0) as i16 as i32, get_x_lparam(lp), get_y_lparam(lp));
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

// ------------------------------------------------------------------ modalità askpass

/// Eseguito quando Omnix.exe viene lanciato da ssh.exe come SSH_ASKPASS.
/// Restituisce su stdout la password salvata (una sola volta per sessione, per non
/// bloccare l'account in caso di password errata) oppure chiede conferma per gli host key.
pub fn askpass_main() -> i32 {
    use std::io::Write;
    // Processo separato: la lingua dell'interfaccia va riletta dalle impostazioni.
    let store = crate::store::Store::load();
    crate::i18n::apply(&store.ui.lang);
    crate::onepass::configure(&store.onepassword);
    let prompt = std::env::args().nth(1).unwrap_or_default();
    let lower = prompt.to_lowercase();
    if lower.contains("yes/no") || lower.contains("fingerprint") {
        let r = native_message_box(
            HWND::default(),
            &prompt,
            t!("Omnix - verifica host SSH", "Omnix - SSH host verification"),
            MB_YESNO | MB_ICONQUESTION | MB_TOPMOST | MB_SETFOREGROUND,
        );
        let ans = if r == IDYES { "yes" } else { "no" };
        let _ = writeln!(std::io::stdout(), "{ans}");
        return 0;
    }
    // Password dei gateway SSH: si riconosce il salto dal testo "utente@host's password:".
    let hops = std::env::var("OMNIX_ASKPASS_HOPS").unwrap_or_default();
    if !hops.is_empty() && lower.contains("password") {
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
            // Nessuna password salvata, oppure quella salvata è stata rifiutata: la si chiede.
            let saved = if kind == "-" || marker.exists() {
                let _ = std::fs::remove_file(&marker);
                None
            } else {
                let _ = std::fs::write(&marker, b"");
                if kind == "O" {
                    let (mode, r) = crate::onepass::untag_ref(value);
                    crate::onepass::with_access(mode, || crate::creds::op_read(r).ok())
                } else { crate::store::cred_read(value) }
            };
            return match saved.or_else(|| crate::transfer::askpass_dialog(&prompt)) {
                Some(pw) => {
                    let _ = writeln!(std::io::stdout(), "{pw}");
                    0
                }
                None => 1,
            };
        }
    }
    let target = std::env::var("OMNIX_ASKPASS_TARGET").unwrap_or_default();
    let op_ref = std::env::var("OMNIX_ASKPASS_OP").unwrap_or_default();
    // Accesso a 1Password del profilo (app, Service Account o Connect).
    let (access, op_ref) = {
        let (m, r) = crate::onepass::untag_ref(&op_ref);
        (m, r.to_string())
    };
    if target.is_empty() && op_ref.is_empty() {
        // Nessuna password salvata (es. upload scp): la si chiede con una finestra.
        return match crate::transfer::askpass_dialog(&prompt) {
            Some(pw) => {
                let _ = writeln!(std::io::stdout(), "{pw}");
                0
            }
            None => 1,
        };
    }
    let nonce = std::env::var("OMNIX_ASKPASS_NONCE").unwrap_or_default();
    let marker = std::env::temp_dir().join(format!("omnix-askpass-{nonce}"));
    if marker.exists() {
        // Seconda richiesta: la password salvata non è stata accettata.
        let _ = std::fs::remove_file(&marker);
        return 1;
    }
    let _ = std::fs::write(&marker, b"");
    let pw = if !op_ref.is_empty() {
        // "op://vault/elemento/password"; se il campo non si chiama così, lo si cerca tra quelli
        // dell'elemento ("password", campo nascosto…).
        crate::onepass::with_access(access, || {
            crate::creds::op_read(&op_ref).ok().or_else(|| {
                let base = op_ref.trim_end_matches('/').rsplit_once('/').map(|(b, _)| b.to_string()).unwrap_or_default();
                crate::onepass::read_item(&base).ok().and_then(|(_, pw)| pw)
            })
        })
    } else {
        crate::store::cred_read(&target)
    };
    match pw {
        Some(pw) => {
            let _ = writeln!(std::io::stdout(), "{pw}");
            0
        }
        None => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_terminal() {
        let home = std::env::var("USERPROFILE").unwrap();
        let mut c = Connection::new(Protocol::Local);
        c.shell = LocalShell::Cmd;
        assert!(local_command_line(&c).to_lowercase().ends_with("cmd.exe"));
        assert_eq!(local_dir(&c), home);
        c.start_dir = "~\\src".into();
        assert_eq!(local_dir(&c), format!("{home}\\src"));
        c.start_dir = "%USERPROFILE%\\x %NON_ESISTE_OMNIX%".into();
        assert_eq!(local_dir(&c), format!("{home}\\x %NON_ESISTE_OMNIX%"));
        c.shell = LocalShell::Wsl;
        c.launch = "Ubuntu".into();
        c.start_dir = "/var/www".into();
        assert_eq!(local_command_line(&c), "wsl.exe -d Ubuntu --cd /var/www");
        c.start_dir.clear();
        c.launch.clear();
        assert_eq!(local_command_line(&c), "wsl.exe --cd ~");
        c.shell = LocalShell::Custom;
        c.launch = "pwsh -NoExit -Command \"git status\"".into();
        assert_eq!(ssh_command_line(&c), c.launch);
        assert_eq!(c.address(), LocalShell::Custom.label());
    }

    #[test]
    fn dir_from_title() {
        assert_eq!(title_dir("root@srv: /var/backup").as_deref(), Some("/var/backup"));
        assert_eq!(title_dir("admin@web01:~/progetti").as_deref(), Some("~admin/progetti"));
        assert_eq!(title_dir("admin@web01: ~").as_deref(), Some("~admin"));
        assert_eq!(title_dir("legalarchive@la01-prd:~/LA").as_deref(), Some("~legalarchive/LA"));
        assert_eq!(title_dir("admin@web01:~x"), None);
        assert_eq!(title_dir("vim export.txt"), None);
        assert_eq!(title_dir("omnix-42"), None);
    }

    const SAMPLE: &str = "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\r\n\
@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\r\n\
@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\r\n\
IT IS POSSIBLE THAT SOMEONE IS DOING SOMETHING NASTY!\r\n\
The fingerprint for the ED25519 key sent by the remote host is\r\n\
SHA256:oSXU6vyl/y9cVL2t/vGNapEstCA1LaNQ/NmVRtMKtP0.\r\n\
Please contact your system administrator.\r\n\
Add correct host key in C:\\\\Users\\\\user/.ssh/known_hosts to get rid of this message.\r\n\
Offending ED25519 key in C:\\\\Users\\\\user/.ssh/known_hosts:275\r\n\
Host key for 192.168.1.10 has changed and you have requested strict checking.\r\n\
Host key verification failed.\r\n";

    #[test]
    fn command_detection() {
        assert!(looks_like_prompt("admin@server:~ $ "));
        assert!(looks_like_prompt("root@server:/opt/apps#"));
        assert!(!looks_like_prompt("Downloading 45%  [=====>    ]"));
        assert!(!looks_like_prompt("[sudo] password for admin:"));
        assert!(!looks_like_prompt(""));
        assert_eq!(command_of("admin@server:~ $ sudo apt upgrade -y"), "sudo apt upgrade -y");
        assert_eq!(command_of("root@server:/opt/apps# make all"), "make all");
        assert_eq!(command_of("admin@server:~ $"), "");
        assert_eq!(human_duration(45), "45 s");
        assert_eq!(human_duration(192), "3 min 12 s");
        assert_eq!(human_duration(3900), "1 h 05 min");
    }

    #[test]
    fn post_commands() {
        assert_eq!(post_command_lines("sudo su - root\r\n\n  # commento\ncd /opt/apps  \n"), ["sudo su - root", "cd /opt/apps"]);
        assert!(is_user_prompt("[sudo] password for admin:"));
        assert!(is_user_prompt("Are you sure you want to continue connecting (yes/no/[fingerprint])?"));
        assert!(is_user_prompt("Enter passphrase for key 'id_ed25519':"));
        assert!(is_user_prompt(""));
        assert!(!is_user_prompt("admin@server:~ $"));
        assert!(!is_user_prompt("root@server:~#"));
    }

    #[test]
    fn launcher_command_lines() {
        use crate::store::Protocol;
        let mut c = Connection::new(Protocol::Ssh);
        c.name = "Server".into();
        c.host = "192.168.1.10".into();
        c.username = "admin".into();
        let ssh = find_ssh();
        assert!(ssh_command_line(&c).ends_with("-o ServerAliveInterval=30 admin@192.168.1.10"));
        c.launcher = Launcher::Herdr;
        assert_eq!(ssh_command_line(&c), "herdr --remote ssh://admin@192.168.1.10");
        c.port = 2222;
        c.launch = "lavoro".into();
        assert_eq!(ssh_command_line(&c), "herdr --remote ssh://admin@192.168.1.10:2222 --session lavoro");
        c.launcher = Launcher::Custom;
        c.launch = "{ssh} {sshargs} -t {target} tmux new -A -s {name}".into();
        assert_eq!(ssh_command_line(&c), format!("{} -p 2222 -o ServerAliveInterval=30 -t admin@192.168.1.10 tmux new -A -s Server", quote_arg(&ssh)));
        // Il valore predefinito non viene salvato (file compatibili con le versioni precedenti).
        c.launcher = Launcher::Ssh;
        c.launch.clear();
        let v = serde_json::to_value(&c).unwrap();
        assert!(v.get("launcher").is_none() && v.get("launch").is_none());
    }

    #[test]
    fn parses_conpty_output() {
        let raw = "\u{1b}[?25l\u{1b}[2J\u{1b}[m\u{1b}[H@@@@\r\n@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\r\nThe fingerprint for the ED25519 key sent by the remote host is\r\nSHA256:oSXU6vyl/y9cVL2t/vGNapEstCA1LaNQ/NmVRtMKtP0.\r\nOffending ED25519 key in C:\\\\Users\\\\user/.ssh/known_hosts:275\r\nHost key for 192.168.1.10 has changed and you have requested strict checking.\r\nHost key verification failed.\r\n\u{1b}]0;C:\\Windows\\System32\\OpenSSH\\ssh.exe\u{7}\u{1b}[?25h";
        let i = parse_host_key_changed(raw).unwrap();
        assert_eq!(i.host, "192.168.1.10");
        assert_eq!(i.known_hosts, "C:\\Users\\user/.ssh/known_hosts");
    }

    #[test]
    fn removes_offending_line() {
        let kh = "10.0.0.1 ssh-rsa AAA\nbroken-fragment\n192.168.1.10 ssh-ed25519 OLD\n10.0.0.2,192.168.1.10 ssh-rsa X\n";
        let out = remove_known_hosts_line(kh, 3, "192.168.1.10").unwrap();
        assert_eq!(out, "10.0.0.1 ssh-rsa AAA\nbroken-fragment\n10.0.0.2,192.168.1.10 ssh-rsa X\n");
        assert!(remove_known_hosts_line(kh, 1, "192.168.1.10").is_none());
        assert!(remove_known_hosts_line(kh, 99, "192.168.1.10").is_none());
        let out = remove_known_hosts_line(kh, 4, "192.168.1.10").unwrap();
        assert!(!out.contains("10.0.0.2"));
        let p = remove_known_hosts_line("[h]:2222 ssh-rsa A\r\n", 1, "[h]:2222").unwrap();
        assert_eq!(p, "");
    }

    #[test]
    fn parses_host_key_changed() {
        let i = parse_host_key_changed(SAMPLE).unwrap();
        assert_eq!(i.host, "192.168.1.10");
        assert_eq!(i.fingerprint, "SHA256:oSXU6vyl/y9cVL2t/vGNapEstCA1LaNQ/NmVRtMKtP0");
        assert_eq!(i.known_hosts, "C:\\Users\\user/.ssh/known_hosts");
        assert_eq!(i.line, Some(275));
        assert!(parse_host_key_changed("Permission denied (publickey).").is_none());
        let p = SAMPLE.replace("Host key for 192.168.1.10 has", "Host key for [10.0.0.5]:2222 has");
        assert_eq!(parse_host_key_changed(&p).unwrap().host, "[10.0.0.5]:2222");
    }

    #[test]
    fn persist_command() {
        let mut c = Connection::new(crate::store::Protocol::Ssh);
        c.id = 42;
        c.host = "10.0.0.5".into();
        c.username = "admin".into();
        assert_eq!(persist_session_name(&c, 1), "omnix-42");
        assert_eq!(persist_session_name(&c, 2), "omnix-42-2");
        c.id = 0;
        assert_eq!(persist_session_name(&c, 1), "omnix-10.0.0.5");
        c.id = 42;
        for tool in [Persist::Tmux, Persist::Screen, Persist::Herdr] {
            let r = persist_remote_command(tool, "omnix-42", PersistCmd::Attach);
            assert!(r.starts_with("sh -c '") && r.ends_with('\''));
            // Dentro sh -c '...' non ci devono essere altri apici.
            assert_eq!(r.matches('\'').count(), 2);
            for m in persist_markers(tool, "omnix-42") {
                assert!(!m.contains(['\'', '"', '$', '`', '\\']));
            }
        }
        let r = persist_remote_command(Persist::Tmux, "omnix-42", PersistCmd::Attach);
        assert!(r.contains("has-session -t =omnix-42") && r.contains("exec tmux new-session -A -s omnix-42"));
        assert!(persist_remote_command(Persist::Tmux, "omnix-42", PersistCmd::Kill).contains("tmux kill-session -t =omnix-42"));
        let r = persist_remote_command(Persist::Herdr, "omnix-42", PersistCmd::Attach);
        assert!(r.contains("command -v herdr") && r.contains("exec herdr --session omnix-42") && r.contains("$HOME/.local/bin"));
        assert!(persist_remote_command(Persist::Herdr, "omnix-42", PersistCmd::Kill).ends_with("herdr session stop omnix-42'"));
        let r = persist_remote_command(Persist::Screen, "omnix-42", PersistCmd::Attach);
        assert!(r.contains(r#"exec screen -D -r "$s""#) && r.contains("exec screen -S omnix-42"));
        assert!(persist_remote_command(Persist::Screen, "omnix-42", PersistCmd::Kill).contains(r#"screen -S "$s" -X quit"#));
        let line = ssh_command_line_persist(&c, None, Persist::Tmux, "omnix-42", PersistCmd::Attach);
        assert!(line.contains(" -t admin@10.0.0.5 \"sh -c '"));
        let via = ssh_command_line_persist(&c, Some(("C:\\x\\gw.conf", "omnix-gw-1")), Persist::Herdr, "omnix-42", PersistCmd::Kill);
        assert!(via.contains(" -F C:\\x\\gw.conf -J omnix-gw-1 "));
    }
}



