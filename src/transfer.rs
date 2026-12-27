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

pub use omnix_core::transfer::{download_script, free_path, human_size, local_name, scp_args, ssh_exec_args, RemoteDir};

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







/// Gateway e password per un ssh lanciato da Omnix senza terminale (la password la dà askpass).
/// Va chiamata prima di aggiungere gli argomenti della connessione.
pub fn ssh_auth(cmd: &mut std::process::Command, conn: &Connection, askpass: &AskPass, gw: Option<&crate::gateway::Spec>, tag: &str) -> Result<(), String> {
    if let Some(g) = gw {
        let conf = g.write_conf().map_err(|e| tf!("Gateway SSH: {e}", "SSH gateway: {e}"))?;
        cmd.args(["-F", &conf, "-J", &g.alias]);
        cmd.env("OMNIX_ASKPASS_HOPS", g.hops_env());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let nonce = format!("{tag}-{}-{}-{now}", std::process::id(), conn.id);
    cmd.env("SSH_ASKPASS", exe).env("SSH_ASKPASS_REQUIRE", "force").env("OMNIX_ASKPASS_NONCE", nonce);
    match askpass {
        AskPass::Target(t) => {
            cmd.env("OMNIX_ASKPASS_TARGET", t);
        }
        AskPass::Op(r) => {
            cmd.env("OMNIX_ASKPASS_OP", r);
        }
        AskPass::None => {}
    }
    Ok(())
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

// ------------------------------------------------------------------ download (SSH)











/// Cartella Download dell'utente.
pub fn downloads_dir() -> PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Downloads, KNOWN_FOLDER_FLAG(0), None) {
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            if let Some(s) = s {
                return PathBuf::from(s);
            }
        }
    }
    PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join("Downloads")
}





/// Richiesta di riprovare un download (cartella o file non trovati): lParam di
/// `WM_DOWNLOAD_RETRY` alla finestra del terminale, Box<DownloadRetry>.
pub const WM_DOWNLOAD_RETRY: u32 = WM_APP + 331;

pub struct DownloadRetry {
    pub name: String,
    pub dest_dir: PathBuf,
    /// Cartella provata (proposta come valore iniziale).
    pub dir: String,
    /// Cosa non è andato.
    pub why: String,
}

/// Chiede la cartella remota in cui si trova il file (quando Omnix non riesce a saperlo, o
/// dopo un tentativo non riuscito: `why` e la cartella provata in `tried`).
pub fn ask_download_dir(owner: HWND, conn: &Connection, name: &str, why: Option<&str>, tried: Option<&str>) -> Option<String> {
    const W: i32 = 520;
    let default = tried
        .map(|s| s.to_string())
        .or_else(|| LAST_DIR.with(|m| m.borrow().get(&conn.host).cloned()))
        .unwrap_or_else(|| "~".to_string());
    let mut f = Form::new(owner, t!("Scarica dalla macchina remota", "Download from the remote machine"), W, 240);
    let text = match why {
        Some(w) => tf!(
            "{w}\nIn quale cartella di {} si trova «{}»? (es. quella che mostra pwd)",
            "{w}\nWhich folder of {} contains \"{}\"? (e.g. the one shown by pwd)",
            conn.host,
            name
        ),
        None => tf!(
            "In quale cartella di {} si trova «{}»?\nOmnix non riesce a saperlo da solo: scrivi la cartella (es. quella che mostra pwd).",
            "Which folder of {} contains \"{}\"?\nOmnix cannot tell on its own: type the folder (e.g. the one shown by pwd).",
            conn.host,
            name
        ),
    };
    f.paragraph(&text, Some((crate::gfx::glyph::DOWNLOAD, crate::theme::pal().accent)));
    let e = f.row_edit(t!("Cartella remota", "Remote folder"), ID_DIR, &default, 0);
    let cue = w(t!("~ = cartella home dell'utente", "~ = user's home folder"));
    send(e, windows::Win32::UI::Controls::EM_SETCUEBANNER, 1, cue.0.as_ptr() as isize);
    f.buttons(t!("Scarica", "Download"), W);
    f.fit_height(W);
    if f.run_modal(owner, e) != IDOK_ {
        return None;
    }
    let dir = f.text(ID_DIR).trim().to_string();
    let dir = if dir.is_empty() { "~".to_string() } else { dir };
    LAST_DIR.with(|m| m.borrow_mut().insert(conn.host.clone(), dir.clone()));
    Some(dir)
}

/// Scarica `name` (file o cartella, come .tar) in `dest_dir` con un ssh separato, usando le
/// stesse credenziali e lo stesso gateway della sessione. Avanzamento ed esito nella barra di
/// stato.
pub fn ssh_download(notify: HWND, conn: Connection, askpass: AskPass, gw: Option<crate::gateway::Spec>, name: String, dir: RemoteDir, dest_dir: PathBuf) {
    let notify = notify.0 as isize;
    std::thread::spawn(move || {
        use std::io::Read;
        let local = local_name(&name);
        let part = free_path(&dest_dir, &format!("{local}.omnix-part"));
        let file = match std::fs::File::create(&part) {
            Ok(f) => f,
            Err(e) => {
                post_status(notify, tf!("Impossibile scrivere in {}: {e}", "Cannot write to {}: {e}", dest_dir.display()), Kind::Error);
                return;
            }
        };
        post_status(notify, tf!("Scaricamento di {local} da {} in corso…", "Downloading {local} from {}…", conn.host), Kind::Busy);
        let mut cmd = std::process::Command::new(crate::term::find_ssh());
        cmd.creation_flags(0x0800_0000).stdin(std::process::Stdio::null()).stdout(file).stderr(std::process::Stdio::piped());
        if let Some(g) = &gw {
            if let Ok(conf) = g.write_conf() {
                cmd.args(["-F", &conf, "-J", &g.alias]);
                cmd.env("OMNIX_ASKPASS_HOPS", g.hops_env());
            }
        }
        cmd.args(ssh_exec_args(&conn, &download_script(&name, &dir)));
        if let Ok(exe) = std::env::current_exe() {
            let nonce = format!("dl-{}-{}-{}", std::process::id(), conn.id, std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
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
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                post_status(notify, tf!("Impossibile avviare ssh: {e}", "Could not start ssh: {e}"), Kind::Error);
                return;
            }
        };
        let mut stderr = child.stderr.take();
        let err_reader = std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(e) = stderr.as_mut() {
                let _ = e.read_to_string(&mut s);
            }
            s
        });
        // Avanzamento: dimensione del file parziale, ogni secondo.
        let mut last_post = std::time::Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) => {}
                Err(_) => break None,
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
            if last_post.elapsed().as_millis() >= 1000 {
                last_post = std::time::Instant::now();
                let got = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
                if got > 0 {
                    post_status(notify, tf!("Scaricamento di {local} da {} in corso… {}", "Downloading {local} from {}… {}", conn.host, human_size(got)), Kind::Busy);
                }
            }
        };
        let err = err_reader.join().unwrap_or_default();
        let is_dir = err.lines().any(|l| l.trim() == "OMNIX:DIR");
        let size = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        // Diagnostica dell'ultimo download (niente segreti: comando, esito, stderr di ssh).
        {
            let dbg: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
            let _ = std::fs::write(
                std::env::temp_dir().join("omnix-download.log"),
                format!(
                    "ssh: {}\nargs: {:?}\nstatus: {:?}\nbytes: {size}\npart: {}\nstderr:\n{err}\n",
                    cmd.get_program().to_string_lossy(),
                    dbg,
                    status,
                    part.display()
                ),
            );
        }
        match status {
            Some(st) if st.success() => {
                let final_name = if is_dir { format!("{local}.tar") } else { local.clone() };
                let dest = free_path(&dest_dir, &final_name);
                if let Err(e) = std::fs::rename(&part, &dest) {
                    post_status(notify, tf!("Scaricamento riuscito ma impossibile rinominare il file: {e}", "Download succeeded but the file could not be renamed: {e}"), Kind::Error);
                    return;
                }
                // Nome effettivo (può essere "export (2).zip" se il file c'era già).
                let shown = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(final_name);
                post_status(
                    notify,
                    tf!("{} scaricato in {}  ({}, {:.1} s)", "{} downloaded to {}  ({}, {:.1} s)", shown, dest_dir.display(), human_size(size), t.elapsed().as_secs_f32()),
                    Kind::Ok,
                );
            }
            _ => {
                let _ = std::fs::remove_file(&part);
                // Cartella o file non trovati: la finestra del terminale chiede la cartella
                // giusta e riprova.
                let nodir = err.lines().find_map(|l| l.trim().strip_prefix("OMNIX:NODIR")).map(|s| s.trim().to_string());
                let nofile = err.lines().find_map(|l| l.trim().strip_prefix("OMNIX:NOFILE")).map(|s| s.trim().to_string());
                if nodir.is_some() || nofile.is_some() {
                    let tried = match &dir {
                        RemoteDir::Dir(d) => d.clone(),
                        _ => nofile.clone().or(nodir.clone()).unwrap_or_default(),
                    };
                    let why = if nodir.is_some() {
                        tf!("La cartella «{tried}» non esiste su {}.", "Folder \"{tried}\" does not exist on {}.", conn.host)
                    } else {
                        tf!("«{}» non c'è in {}.", "\"{}\" is not in {}.", name, nofile.clone().unwrap_or_default())
                    };
                    post_status(notify, why.clone(), Kind::Error);
                    let retry = Box::into_raw(Box::new(DownloadRetry { name: name.clone(), dest_dir: dest_dir.clone(), dir: tried, why }));
                    unsafe {
                        if PostMessageW(Some(HWND(notify as *mut _)), WM_DOWNLOAD_RETRY, WPARAM(0), LPARAM(retry as isize)).is_err() {
                            drop(Box::from_raw(retry));
                        }
                    }
                    return;
                }
                let last = err.lines().filter(|l| !l.trim().is_empty() && !l.starts_with("OMNIX:")).last().unwrap_or(t!("errore sconosciuto", "unknown error")).trim().to_string();
                post_status(notify, tf!("Scaricamento da {} non riuscito: {last}", "Download from {} failed: {last}", conn.host), Kind::Error);
            }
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

