//! Righe di comando SSH indipendenti dal sistema: sessioni persistenti sul server (tmux,
//! screen, herdr) e, fuori da Windows, gli argomenti di `ssh` per il terminale integrato.

use crate::store::{Connection, Persist};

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

/// "utente@host" (o solo "host").
pub fn ssh_target(c: &Connection) -> String {
    if c.username.trim().is_empty() {
        c.host.trim().to_string()
    } else {
        format!("{}@{}", c.username.trim(), c.host.trim())
    }
}


// ------------------------------------------------------------------ macOS / Linux

/// Argomento tra apici singoli per la shell POSIX (solo se serve).
pub fn sh_quote(a: &str) -> String {
    if !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c)) {
        return a.to_string();
    }
    format!("'{}'", a.replace('\'', r"'\''"))
}

/// `~/…` con la cartella dell'utente (dentro gli apici la shell non lo espande).
fn expand_home(p: &str) -> String {
    match p.strip_prefix("~/") {
        Some(r) => crate::platform::home().join(r).display().to_string(),
        None if p == "~" => crate::platform::home().display().to_string(),
        None => p.to_string(),
    }
}

/// Gateway SSH per la riga di comando: file di configurazione (`-F`) e alias (`-J`).
pub type Via<'a> = Option<(&'a str, &'a str)>;

/// Opzioni di `ssh`: gateway, porta, chiave, keep-alive e argomenti aggiuntivi (questi così come sono).
pub fn unix_ssh_options_via(c: &Connection, via: Via) -> String {
    let mut args: Vec<String> = Vec::new();
    if let Some((conf, alias)) = via {
        args.push(format!("-F {} -J {}", sh_quote(conf), sh_quote(alias)));
    }
    if c.effective_port() != 22 {
        args.push(format!("-p {}", c.effective_port()));
    }
    if !c.identity_file.trim().is_empty() {
        args.push(format!("-i {}", sh_quote(&expand_home(c.identity_file.trim()))));
    }
    args.push("-o ServerAliveInterval=30".into());
    if !c.extra_args.trim().is_empty() {
        args.push(c.extra_args.trim().to_string());
    }
    args.join(" ")
}

/// Opzioni di `ssh` senza gateway.
pub fn unix_ssh_options(c: &Connection) -> String {
    unix_ssh_options_via(c, None)
}

/// Comando sul server (comandi personalizzati): `ssh … utente@host 'comando'`; `tty` per i
/// programmi interattivi in una scheda terminale.
pub fn unix_remote_command(c: &Connection, via: Via, cmd: &str, tty: bool) -> String {
    format!(
        "exec ssh {}{} {} {}",
        unix_ssh_options_via(c, via),
        if tty { " -t" } else { " -o BatchMode=no" },
        sh_quote(&ssh_target(c)),
        sh_quote(cmd)
    )
}

fn unix_template(c: &Connection, t: &str) -> String {
    unix_template_via(c, t, None)
}

fn unix_template_via(c: &Connection, t: &str, via: Via) -> String {
    t.trim()
        .replace("{target}", &sh_quote(&ssh_target(c)))
        .replace("{user}", c.username.trim())
        .replace("{host}", c.host.trim())
        .replace("{port}", &c.effective_port().to_string())
        .replace("{name}", &c.display_name())
        .replace("{ssh}", "ssh")
        .replace("{sshargs}", &unix_ssh_options_via(c, via))
}

/// Riga di comando (per `sh -c`) che apre la connessione nel terminale integrato fuori da
/// Windows. `tab` è il numero della scheda sulla stessa connessione (1 = la prima), per il nome
/// della sessione persistente.
///
/// Il terminale locale usa la shell dell'utente: le shell di Windows (PowerShell, cmd, WSL) non
/// ci sono; resta la riga di comando personalizzata.
pub fn unix_command_line(c: &Connection, tab: usize) -> String {
    unix_command_line_via(c, tab, None)
}

/// Come [`unix_command_line`], passando dal gateway SSH (`via`). herdr --remote non ha un
/// modo per indicare il salto: con un gateway si usa ssh.
pub fn unix_command_line_via(c: &Connection, tab: usize, via: Via) -> String {
    use crate::store::{Launcher, LocalShell, Protocol};
    if c.protocol == Protocol::Local {
        return match c.shell {
            LocalShell::Custom if !c.launch.trim().is_empty() => unix_template(c, &c.launch),
            _ => r#"exec "${SHELL:-/bin/zsh}" -l"#.into(),
        };
    }
    match c.launcher {
        Launcher::Ssh if !c.persist.is_none() => {
            let name = persist_session_name(c, tab);
            format!(
                "exec ssh {} -t {} {}",
                unix_ssh_options_via(c, via),
                sh_quote(&ssh_target(c)),
                sh_quote(&persist_remote_command(c.persist, &name, PersistCmd::Attach))
            )
        }
        Launcher::Ssh => format!("exec ssh {} {}", unix_ssh_options_via(c, via), sh_quote(&ssh_target(c))),
        Launcher::Herdr if via.is_some() => format!("exec ssh {} {}", unix_ssh_options_via(c, via), sh_quote(&ssh_target(c))),
        Launcher::Herdr => {
            let port = if c.effective_port() != 22 { format!(":{}", c.effective_port()) } else { String::new() };
            let mut cmd = format!("exec herdr --remote {}", sh_quote(&format!("ssh://{}{port}", ssh_target(c))));
            if !c.launch.trim().is_empty() {
                cmd.push_str(&format!(" --session {}", sh_quote(c.launch.trim())));
            }
            cmd
        }
        Launcher::Custom => unix_template_via(c, &c.launch, via),
    }
}

/// Cartella di partenza del terminale locale (vuota = cartella dell'utente).
pub fn unix_start_dir(c: &Connection) -> String {
    let d = c.start_dir.trim();
    if d.is_empty() {
        return crate::platform::home().display().to_string();
    }
    expand_home(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Launcher, Protocol};

    fn conn() -> Connection {
        let mut c = Connection::new(Protocol::Ssh);
        c.id = 7;
        c.host = "srv.example.com".into();
        c.username = "root".into();
        c
    }

    #[test]
    fn via_gateway() {
        let c = conn();
        let l = unix_command_line_via(&c, 1, Some(("/tmp/a b.conf", "omnix-gw-2")));
        assert_eq!(l, "exec ssh -F '/tmp/a b.conf' -J omnix-gw-2 -o ServerAliveInterval=30 root@srv.example.com");
        let r = unix_remote_command(&c, None, "df -h", false);
        assert_eq!(r, "exec ssh -o ServerAliveInterval=30 -o BatchMode=no root@srv.example.com 'df -h'");
    }

    #[test]
    fn quoting() {
        assert_eq!(sh_quote("root@srv"), "root@srv");
        assert_eq!(sh_quote("a b"), "'a b'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
        assert_eq!(sh_quote(""), "''");
    }

    #[test]
    fn plain_ssh() {
        let mut c = conn();
        assert_eq!(unix_command_line(&c, 1), "exec ssh -o ServerAliveInterval=30 root@srv.example.com");
        c.port = 2222;
        c.identity_file = "/keys/id ed".into();
        c.extra_args = "-A".into();
        assert_eq!(unix_command_line(&c, 1), "exec ssh -p 2222 -i '/keys/id ed' -o ServerAliveInterval=30 -A root@srv.example.com");
    }

    #[test]
    fn persistent_tmux() {
        let mut c = conn();
        c.persist = Persist::Tmux;
        let line = unix_command_line(&c, 2);
        assert!(line.starts_with("exec ssh -o ServerAliveInterval=30 -t root@srv.example.com 'sh -c '\\''"), "{line}");
        assert!(line.contains("tmux new-session -A -s omnix-7-2"));
    }

    #[test]
    fn launchers() {
        let mut c = conn();
        c.launcher = Launcher::Herdr;
        c.port = 2200;
        assert_eq!(unix_command_line(&c, 1), "exec herdr --remote ssh://root@srv.example.com:2200");
        c.launcher = Launcher::Custom;
        c.launch = "mosh {target}".into();
        assert_eq!(unix_command_line(&c, 1), "mosh root@srv.example.com");
    }
}
