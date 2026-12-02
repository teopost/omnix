//! Trasferimento file con drag & drop sulle sessioni:
//! - SSH: upload con scp.exe (OpenSSH di Windows) usando le stesse credenziali della sessione;
//! - RDP: i file vanno negli appunti come "copia file", da incollare nella sessione remota
//!   (canale appunti di RDP, come con mstsc).

use std::cell::RefCell;
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::form::*;
use crate::store::Connection;
use crate::term::AskPass;
use crate::util::*;

/// Messaggio di stato per la finestra principale: lParam = Box<StatusMsg>.
pub const WM_STATUS_MSG: u32 = WM_APP + 330;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Busy,
    Ok,
    Error,
}

pub struct StatusMsg {
    pub text: String,
    pub kind: Kind,
}

/// Invia un messaggio alla barra di stato della finestra principale (da qualunque thread).
pub fn post_status(child: isize, text: String, kind: Kind) {
    unsafe {
        let root = GetAncestor(HWND(child as *mut _), GA_ROOT);
        let msg = Box::into_raw(Box::new(StatusMsg { text, kind }));
        if PostMessageW(Some(root), WM_STATUS_MSG, WPARAM(0), LPARAM(msg as isize)).is_err() {
            drop(Box::from_raw(msg));
        }
    }
}

/// Percorsi dei file trascinati (e rilascia l'HDROP).
pub fn dropped_files(wp: WPARAM) -> Vec<PathBuf> {
    let hdrop = HDROP(wp.0 as *mut _);
    let mut out = Vec::new();
    unsafe {
        let n = DragQueryFileW(hdrop, u32::MAX, None);
        for i in 0..n {
            let len = DragQueryFileW(hdrop, i, None) as usize;
            let mut buf = vec![0u16; len + 1];
            DragQueryFileW(hdrop, i, Some(&mut buf));
            out.push(PathBuf::from(from_wide(&buf)));
        }
        DragFinish(hdrop);
    }
    out
}

fn total_size(p: &Path) -> u64 {
    match std::fs::metadata(p) {
        Ok(m) if m.is_dir() => std::fs::read_dir(p).map(|rd| rd.flatten().map(|e| total_size(&e.path())).sum()).unwrap_or(0),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

pub fn human_size(b: u64) -> String {
    match b {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.0} KB", b as f64 / 1024.0),
        b => tf!("{b} byte", "{b} bytes"),
    }
}

/// "3 file" / "3 files" (in inglese al singolare "1 file").
fn files_count(n: usize) -> String {
    if n == 1 {
        "1 file".to_string()
    } else {
        tf!("{n} file", "{n} files")
    }
}

fn files_label(files: &[PathBuf]) -> String {
    let names: Vec<String> = files.iter().map(|f| f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).collect();
    if names.len() <= 3 {
        names.join(", ")
    } else {
        tf!("{}, {} e altri {}", "{}, {} and {} more", names[0], names[1], names.len() - 2)
    }
}

thread_local! {
    /// Ultima cartella remota usata per ogni host.
    static LAST_DIR: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

const ID_DIR: i32 = 400;

/// Chiede la cartella remota di destinazione.
pub fn ask_remote_dir(owner: HWND, conn: &Connection, files: &[PathBuf]) -> Option<String> {
    const W: i32 = 520;
    let default = LAST_DIR.with(|m| m.borrow().get(&conn.host).cloned()).unwrap_or_else(|| "~".to_string());
    let size = files.iter().map(|f| total_size(f)).sum::<u64>();
    let target = if conn.username.is_empty() { conn.host.clone() } else { format!("{}@{}", conn.username, conn.host) };
    let mut f = Form::new(owner, t!("Copia file sulla macchina remota", "Copy files to the remote machine"), W, 240);
    f.paragraph(
        &tf!("{} ({}) verso {}:\n{}", "{} ({}) to {}:\n{}", files_count(files.len()), human_size(size), target, files_label(files)),
        Some((crate::gfx::glyph::IMPORT, crate::theme::pal().accent)),
    );
    let e = f.row_edit(t!("Cartella remota", "Remote folder"), ID_DIR, &default, 0);
    let cue = w(t!("~ = cartella home dell'utente", "~ = user's home folder"));
    send(e, windows::Win32::UI::Controls::EM_SETCUEBANNER, 1, cue.0.as_ptr() as isize);
    f.buttons(t!("Copia", "Copy"), W);
    f.fit_height(W);
    if f.run_modal(owner, e) != IDOK_ {
        return None;
    }
    let dir = f.text(ID_DIR).trim().to_string();
    let dir = if dir.is_empty() { "~".to_string() } else { dir };
    LAST_DIR.with(|m| m.borrow_mut().insert(conn.host.clone(), dir.clone()));
    Some(dir)
}

/// Destinazione scp "utente@host:percorso" (percorso relativo alla home se inizia con ~).
fn scp_target(conn: &Connection, dir: &str) -> String {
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
fn scp_options(extra: &str) -> Vec<String> {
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

/// Avvia l'upload in background; esito nella barra di stato.
pub fn scp_upload(notify: HWND, conn: Connection, askpass: AskPass, files: Vec<PathBuf>, dir: String, gw: Option<crate::gateway::Spec>) {
    let notify = notify.0 as isize;
    std::thread::spawn(move || {
        let size: u64 = files.iter().map(|f| total_size(f)).sum();
        let what = if files.len() == 1 { files_label(&files) } else { files_count(files.len()) };
        post_status(notify, tf!("Copia di {what} ({}) su {} in corso…", "Copying {what} ({}) to {}…", human_size(size), conn.host), Kind::Busy);
        let ssh = crate::term::find_ssh();
        let scp = Path::new(&ssh).with_file_name("scp.exe");
        let scp = if scp.exists() { scp.display().to_string() } else { "scp.exe".to_string() };
        let mut cmd = std::process::Command::new(scp);
        cmd.creation_flags(0x0800_0000).stdin(std::process::Stdio::null());
        if let Some(g) = &gw {
            // Gateway SSH: stessa configurazione della sessione.
            if let Ok(conf) = g.write_conf() {
                cmd.args(["-F", &conf, "-J", &g.alias]);
                cmd.env("OMNIX_ASKPASS_HOPS", g.hops_env());
            }
        }
        cmd.args(scp_args(&conn, &files, &dir));
        if let Ok(exe) = std::env::current_exe() {
            let nonce = format!("scp-{}-{}", std::process::id(), conn.id);
            cmd.env("SSH_ASKPASS", exe).env("SSH_ASKPASS_REQUIRE", "force").env("OMNIX_ASKPASS_NONCE", nonce);
            match &askpass {
                AskPass::Target(t) => {
                    cmd.env("OMNIX_ASKPASS_TARGET", t);
                }
                AskPass::Op(r) => {
                    cmd.env("OMNIX_ASKPASS_OP", r);
                }
                AskPass::None => {}
            }
        }
        let t = std::time::Instant::now();
        match cmd.output() {
            Ok(out) if out.status.success() => {
                let d = if dir.trim().is_empty() { "~".to_string() } else { dir.clone() };
                post_status(
                    notify,
                    if crate::i18n::en() {
                        format!("{what} copied to {}:{d}  ({}, {:.1} s)", conn.host, human_size(size), t.elapsed().as_secs_f32())
                    } else {
                        format!("{what} copiat{} su {}:{d}  ({}, {:.1} s)", if files.len() == 1 { "o" } else { "i" }, conn.host, human_size(size), t.elapsed().as_secs_f32())
                    },
                    Kind::Ok,
                );
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr);
                let last = err.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or(t!("errore sconosciuto", "unknown error")).trim().to_string();
                post_status(notify, tf!("Copia su {} non riuscita: {last}", "Copy to {} failed: {last}", conn.host), Kind::Error);
            }
            Err(e) => post_status(notify, tf!("Impossibile avviare scp: {e}", "Could not start scp: {e}"), Kind::Error),
        }
    });
}

/// Mette i file negli appunti come "copia file" (CF_HDROP), da incollare nella sessione RDP.
pub fn files_to_clipboard(hwnd: HWND, files: &[PathBuf]) -> Result<(), String> {
    const CF_HDROP: u32 = 15;
    let mut list: Vec<u16> = Vec::new();
    for f in files {
        list.extend(f.display().to_string().encode_utf16());
        list.push(0);
    }
    list.push(0);
    let header = std::mem::size_of::<DROPFILES>();
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, header + list.len() * 2).map_err(|e| e.message())?;
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            return Err(t!("memoria non disponibile", "out of memory").into());
        }
        let df = &mut *(p as *mut DROPFILES);
        df.pFiles = header as u32;
        df.fWide = true.into();
        std::ptr::copy_nonoverlapping(list.as_ptr() as *const u8, p.add(header), list.len() * 2);
        let _ = GlobalUnlock(h);

        // "Preferred DropEffect" = copia (non spostamento).
        let fmt = RegisterClipboardFormatW(windows::core::w!("Preferred DropEffect"));
        let he = GlobalAlloc(GMEM_MOVEABLE, 4).map_err(|e| e.message())?;
        let pe = GlobalLock(he) as *mut u32;
        if !pe.is_null() {
            *pe = 1; // DROPEFFECT_COPY
            let _ = GlobalUnlock(he);
        }

        OpenClipboard(Some(hwnd)).map_err(|e| e.message())?;
        let _ = EmptyClipboard();
        let r = SetClipboardData(CF_HDROP, Some(HANDLE(h.0)));
        let _ = SetClipboardData(fmt, Some(HANDLE(he.0)));
        let _ = CloseClipboard();
        r.map(|_| ()).map_err(|e| e.message())
    }
}

/// Finestra password per l'askpass quando la connessione non ha una password salvata
/// (es. upload scp): processo separato, quindi registra le classi e il tema.
pub fn askpass_dialog(prompt: &str) -> Option<String> {
    crate::form::register_class();
    crate::menu::register_class();
    crate::theme::apply_mode(&crate::store::Store::load().ui.theme);
    const W: i32 = 460;
    let mut f = Form::new(HWND::default(), t!("Omnix - autenticazione SSH", "Omnix - SSH authentication"), W, 200);
    f.paragraph(prompt.trim(), Some((crate::gfx::glyph::KEY, crate::theme::pal().accent)));
    let e = f.row_edit("Password", ID_DIR, "", ES_PASSWORD as u32);
    f.buttons("OK", W);
    f.fit_height(W);
    unsafe {
        let _ = SetWindowPos(f.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
    }
    if f.run_modal(HWND::default(), e) != IDOK_ {
        return None;
    }
    Some(f.text(ID_DIR))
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
}
