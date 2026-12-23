//! Comandi delle connessioni (menu contestuale › Comandi): comandi personalizzabili eseguiti
//! sul server (ssh senza terminale, o in una nuova scheda) o su questo PC, e l'azione integrata
//! Accendi (Wake-on-LAN).

use std::os::windows::process::CommandExt;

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

pub use omnix_core::commands::*;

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
        if let Some(Err(e)) = cred.as_ref().map(|cr| cr.prepare_ssh(&mut conn)) {
            out.error = Some(e);
            post(notify, out);
            return;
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
        // Chiave SSH: firma l'agent di 1Password, non c'è password da leggere.
        Some(cr) if cr.is_ssh_key() => AskPass::None,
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
