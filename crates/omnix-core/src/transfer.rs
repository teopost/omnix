//! Trasferimento file sulle sessioni SSH (comune a Windows e Mac): argomenti di scp per
//! l'upload, script remoto e argomenti di ssh per il download, nomi dei file locali.

use std::path::{Path, PathBuf};

use crate::store::Connection;

pub fn human_size(b: u64) -> String {
    match b {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.0} KB", b as f64 / 1024.0),
        b => tf!("{b} byte", "{b} bytes"),
    }
}

/// Dimensione di un file o, per una cartella, di tutto il contenuto.
pub fn total_size(p: &Path) -> u64 {
    match std::fs::metadata(p) {
        Ok(m) if m.is_dir() => std::fs::read_dir(p).map(|rd| rd.flatten().map(|e| total_size(&e.path())).sum()).unwrap_or(0),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

/// Destinazione scp "utente@host:percorso" (percorso relativo alla home se inizia con ~).
pub fn scp_target(conn: &Connection, dir: &str) -> String {
    let d = dir.trim();
    let path = if d == "~" || d == "~/" || d.is_empty() {
        String::new()
    } else if let Some(rest) = d.strip_prefix("~/") {
        rest.to_string()
    } else {
        d.to_string()
    };
    let path = if !path.is_empty() && !path.ends_with('/') { format!("{path}/") } else { path };
    let user = if conn.username.trim().is_empty() { String::new() } else { format!("{}@", conn.username.trim()) };
    format!("{user}{}:{path}", conn.host.trim())
}

/// Opzioni di ssh che valgono anche per scp (dagli "argomenti ssh" della connessione).
pub fn scp_options(extra: &str) -> Vec<String> {
    let tokens: Vec<&str> = extra.split_whitespace().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        match tokens[i] {
            "-o" | "-J" | "-F" | "-i" if i + 1 < tokens.len() => {
                out.push(tokens[i].to_string());
                out.push(tokens[i + 1].to_string());
                i += 2;
            }
            "-4" | "-6" | "-C" => {
                out.push(tokens[i].to_string());
                i += 1;
            }
            _ => i += 1,
        }
    }
    out
}

pub fn scp_args(conn: &Connection, files: &[PathBuf], dir: &str) -> Vec<String> {
    let mut args = Vec::new();
    if conn.effective_port() != 22 {
        args.push("-P".into());
        args.push(conn.effective_port().to_string());
    }
    if !conn.identity_file.trim().is_empty() {
        args.push("-i".into());
        args.push(conn.identity_file.trim().to_string());
    }
    args.push("-o".into());
    args.push("ServerAliveInterval=30".into());
    args.extend(scp_options(&conn.extra_args));
    if files.iter().any(|f| f.is_dir()) {
        args.push("-r".into());
    }
    args.extend(files.iter().map(|f| f.display().to_string()));
    args.push(scp_target(conn, dir));
    args
}

/// Dove cercare il file da scaricare, se il nome non è un percorso assoluto.
#[derive(Clone, Debug, PartialEq)]
pub enum RemoteDir {
    /// Nome già assoluto (o relativo alla home): nessuna cartella.
    None,
    /// Cartella corrente della sessione tmux con questo nome (chiesta a tmux sul server).
    Tmux(String),
    /// Cartella nota (dal titolo del terminale o scritta dall'utente).
    Dir(String),
}

/// Stringa tra apici singoli per sh.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Percorso per sh: "~" e "~/..." diventano relativi a $HOME (la tilde tra apici non si
/// espande); "~utente/..." resta con la tilde fuori dagli apici (home di quell'utente).
pub fn sh_path(p: &str) -> String {
    if p == "~" {
        "\"$HOME\"".to_string()
    } else if let Some(rest) = p.strip_prefix("~/") {
        format!("\"$HOME\"/{}", sh_quote(rest))
    } else if let Some(r) = p.strip_prefix('~') {
        let (user, rest) = r.split_once('/').unwrap_or((r, ""));
        if !user.is_empty() && user.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
            if rest.is_empty() { format!("~{user}") } else { format!("~{user}/{}", sh_quote(rest)) }
        } else {
            sh_quote(p)
        }
    } else {
        sh_quote(p)
    }
}

/// Script remoto: si sposta nella cartella giusta e manda il file su stdout (una cartella come
/// archivio tar). Gli esiti si riconoscono dalle righe "OMNIX:" su stderr.
pub fn download_script(name: &str, dir: &RemoteDir) -> String {
    let mut s = String::from(r#"PATH="$PATH:/usr/local/bin:/opt/homebrew/bin:/snap/bin"; export PATH; cd 2>/dev/null; "#);
    match dir {
        RemoteDir::None => {}
        RemoteDir::Tmux(t) => {
            s.push_str(&format!(r#"p=$(tmux display-message -p -t {} '#{{pane_current_path}}' 2>/dev/null); [ -n "$p" ] && cd "$p"; "#, sh_quote(&format!("={t}"))));
        }
        RemoteDir::Dir(d) => {
            s.push_str(&format!(r#"cd {} 2>/dev/null || {{ echo "OMNIX:NODIR $(pwd)" >&2; exit 3; }}; "#, sh_path(d)));
        }
    }
    s.push_str(&format!(
        r#"f={}; if [ -d "$f" ]; then echo "OMNIX:DIR" >&2; exec tar cf - -- "$f"; fi; if [ ! -r "$f" ]; then echo "OMNIX:NOFILE $(pwd)" >&2; exit 4; fi; exec cat -- "$f""#,
        sh_path(name.trim_end_matches('/'))
    ));
    format!("sh -c {}", sh_quote(&s))
}

/// Argomenti di ssh.exe per eseguire un comando sulla macchina della connessione (senza terminale).
pub fn ssh_exec_args(conn: &Connection, command: &str) -> Vec<String> {
    let mut args: Vec<String> = ["-T", "-o", "ServerAliveInterval=30", "-o", "LogLevel=ERROR"].iter().map(|s| s.to_string()).collect();
    if conn.effective_port() != 22 {
        args.push("-p".into());
        args.push(conn.effective_port().to_string());
    }
    if !conn.identity_file.trim().is_empty() {
        args.push("-i".into());
        args.push(conn.identity_file.trim().to_string());
    }
    args.extend(scp_options(&conn.extra_args));
    let user = if conn.username.trim().is_empty() { String::new() } else { format!("{}@", conn.username.trim()) };
    args.push(format!("{user}{}", conn.host.trim()));
    args.push(command.to_string());
    args
}

/// Percorso libero in `dir`: "nome.ext", poi "nome (2).ext", ecc.
pub fn free_path(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match name.rfind('.').filter(|&i| i > 0) {
        Some(i) => (&name[..i], &name[i..]),
        None => (name, ""),
    };
    (2..).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| !p.exists()).unwrap()
}

/// Nome del file locale per un nome remoto (ultima parte del percorso, caratteri non validi
/// su Windows sostituiti).
pub fn local_name(remote: &str) -> String {
    let base = remote.trim_end_matches('/').rsplit('/').next().unwrap_or(remote);
    let clean: String = base.chars().map(|c| if "<>:\"\\|?*".contains(c) || (c as u32) < 32 { '_' } else { c }).collect();
    if clean.is_empty() || clean == "~" || clean == "." || clean == ".." { "download".into() } else { clean }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Protocol;

    #[test]
    fn scp_command_line() {
        let mut c = Connection::new(Protocol::Ssh);
        c.host = "10.0.0.5".into();
        c.username = "root".into();
        c.port = 2222;
        c.extra_args = "-J bastion -L 8080:localhost:80 -o StrictHostKeyChecking=no".into();
        let files = vec![PathBuf::from(r"C:\tmp\a.txt")];
        let a = scp_args(&c, &files, "~");
        assert_eq!(a[0..2], ["-P".to_string(), "2222".to_string()]);
        assert!(a.windows(2).any(|w| w == ["-J", "bastion"]));
        assert!(a.windows(2).any(|w| w == ["-o", "StrictHostKeyChecking=no"]));
        assert!(!a.iter().any(|s| s == "-L"), "-L non vale per scp");
        assert_eq!(a.last().unwrap(), "root@10.0.0.5:");
        assert_eq!(scp_target(&c, "~/upload"), "root@10.0.0.5:upload/");
        assert_eq!(scp_target(&c, "/var/tmp"), "root@10.0.0.5:/var/tmp/");
        assert_eq!(human_size(1536), "2 KB");
    }

    #[test]
    fn download_command() {
        let s = download_script("export.zip", &RemoteDir::Dir("/var/backup".into()));
        assert!(s.starts_with("sh -c '"));
        assert!(s.contains(r#"cd '\''/var/backup'\''"#), "{s}");
        assert!(s.contains(r#"f='\''export.zip'\''"#), "{s}");
        let s = download_script("~/a b's.zip", &RemoteDir::Tmux("omnix-42".into()));
        assert!(s.contains(r#"-t '\''=omnix-42'\''"#), "{s}");
        assert!(s.contains(r#"f="$HOME"/'\''a b'\''\'\'''\''s.zip'\''"#), "{s}");
        assert_eq!(sh_path("~legalarchive/LA"), "~legalarchive/'LA'");
        assert_eq!(sh_path("~bob"), "~bob");
        assert_eq!(sh_path("~$(x)/a"), "'~$(x)/a'");
        let mut c = Connection::new(Protocol::Ssh);
        c.host = "srv".into();
        c.username = "root".into();
        let a = ssh_exec_args(&c, "cmd");
        assert_eq!(a[a.len() - 2..], ["root@srv".to_string(), "cmd".to_string()]);
        assert_eq!(local_name("/var/log/app.log"), "app.log");
        assert_eq!(local_name("dir/"), "dir");
        assert_eq!(local_name("a:b"), "a_b");
    }
}

