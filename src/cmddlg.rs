//! Finestre dei comandi delle connessioni: elenco (Impostazioni › Comandi…), editor di un
//! comando e risultato di un comando eseguito.

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::commands::{Command, Kind, Output};
use crate::form::*;
use crate::store::{Protocol, Store};
use crate::theme::pal;
use crate::util::*;

const ID_LIST: i32 = 400;
const ID_NEW: i32 = 401;
const ID_EDIT: i32 = 402;
const ID_DEL: i32 = 403;
const ID_UP: i32 = 404;
const ID_DOWN: i32 = 405;
const ID_DEFAULTS: i32 = 406;

const ID_NAME: i32 = 420;
const ID_KIND: i32 = 421;
const ID_TEMPLATE: i32 = 422;
const ID_CONFIRM: i32 = 423;
/// + indice in `Protocol::ALL`.
const ID_PROTO: i32 = 430;

const ID_TEXT: i32 = 450;

thread_local! {
    /// Dimensione (px) e stato ingrandito della finestra dell'output, per la volta successiva.
    static OUTPUT_SIZE: std::cell::Cell<(Option<(i32, i32)>, bool)> = const { std::cell::Cell::new((None, false)) };
}
const ID_COPY: i32 = 451;
const ID_RERUN: i32 = 452;

/// Elenco dei comandi. Restituisce true se l'utente ha salvato modifiche.
pub fn manage_commands(owner: HWND, store: &mut Store) -> bool {
    let list = Rc::new(RefCell::new(store.commands.clone()));
    let items = |l: &[Command]| -> Vec<String> { l.iter().map(|c| c.summary()).collect() };

    const W: i32 = 720;
    let mut f = Form::new(owner, t!("Comandi", "Commands"), W, 500);
    f.paragraph(
        t!(
            "I comandi compaiono nel menu contestuale delle connessioni (Comandi), nell'ordine di questo elenco. Possono girare sul server, con le stesse credenziali e lo stesso gateway della connessione, oppure su questo PC. Accendi (Wake-on-LAN) è sempre presente: usa il MAC address indicato nella connessione.",
            "Commands appear in the context menu of connections (Commands), in the order of this list. They can run on the server, with the same credentials and gateway as the connection, or on this PC. Power on (Wake-on-LAN) is always there: it uses the MAC address set in the connection."
        ),
        Some((crate::gfx::glyph::TERMINAL, pal().accent)),
    );
    f.row_list(ID_LIST, 260);
    let first = items(&list.borrow());
    f.list_set(ID_LIST, &first, if first.is_empty() { None } else { Some(0) });
    f.button_bar(&[
        (ID_NEW, t!("Nuovo…", "New…"), 100),
        (ID_EDIT, t!("Modifica…", "Edit…"), 100),
        (ID_DEL, t!("Elimina", "Delete"), 90),
        (ID_UP, t!("Su", "Up"), 64),
        (ID_DOWN, t!("Giù", "Down"), 64),
        (ID_DEFAULTS, t!("Aggiungi i predefiniti", "Add the defaults"), 170),
    ]);
    f.buttons(t!("Salva", "Save"), W);
    f.fit_height(W);

    let l2 = list.clone();
    f.set_command(Box::new(move |f: &Form, id, code| {
        let sel = f.list_sel(ID_LIST);
        let refresh = |f: &Form, l: &[Command], sel: Option<usize>| f.list_set(ID_LIST, &items(l), sel);
        match id {
            _ if id == ID_EDIT || (id == ID_LIST && code == LBN_DBLCLK) => {
                let Some(i) = sel else { return };
                let cur = l2.borrow()[i].clone();
                if let Some(c) = edit_command(f.hwnd, Some(&cur)) {
                    l2.borrow_mut()[i] = c;
                    refresh(f, &l2.borrow(), Some(i));
                }
            }
            ID_NEW => {
                if let Some(c) = edit_command(f.hwnd, None) {
                    l2.borrow_mut().push(c);
                    let n = l2.borrow().len() - 1;
                    refresh(f, &l2.borrow(), Some(n));
                }
            }
            ID_DEL => {
                let Some(i) = sel else { return };
                let name = l2.borrow()[i].name.clone();
                if message_box(f.hwnd, &tf!("Eliminare il comando «{name}»?", "Delete the command \"{name}\"?"), "Omnix", MB_YESNO | MB_ICONQUESTION) == IDYES {
                    l2.borrow_mut().remove(i);
                    let n = l2.borrow().len();
                    refresh(f, &l2.borrow(), if n == 0 { None } else { Some(i.min(n - 1)) });
                }
            }
            ID_UP | ID_DOWN => {
                let Some(i) = sel else { return };
                let n = l2.borrow().len();
                let j = if id == ID_UP { i.checked_sub(1) } else { (i + 1 < n).then_some(i + 1) };
                if let Some(j) = j {
                    l2.borrow_mut().swap(i, j);
                    refresh(f, &l2.borrow(), Some(j));
                }
            }
            ID_DEFAULTS => {
                // Solo quelli che mancano (stesso testo del comando).
                let missing: Vec<Command> = crate::commands::defaults().into_iter().filter(|d| !l2.borrow().iter().any(|c| c.template.trim() == d.template.trim())).collect();
                if missing.is_empty() {
                    message_box(f.hwnd, t!("I comandi predefiniti ci sono già tutti.", "All the default commands are already there."), "Omnix", MB_ICONINFORMATION);
                    return;
                }
                l2.borrow_mut().extend(missing);
                let n = l2.borrow().len() - 1;
                refresh(f, &l2.borrow(), Some(n));
            }
            IDOK_ => f.close(IDOK_),
            IDCANCEL_ => f.close(IDCANCEL_),
            _ => {}
        }
    }));
    let lb = f.item(ID_LIST);
    if f.run_modal(owner, lb) != IDOK_ {
        return false;
    }
    let new_list = list.borrow().clone();
    if new_list == store.commands {
        return false;
    }
    store.commands = new_list;
    true
}

/// Suggerimento sotto il campo del comando, secondo dove gira.
fn kind_note(k: Kind) -> String {
    let what = match k {
        Kind::RemoteOutput => t!(
            "Eseguito con ssh senza terminale: va bene per i comandi che stampano qualcosa e finiscono (df -h, free -h, top -b -n 1). sudo funziona solo senza password.",
            "Run with ssh without a terminal: fine for commands that print something and end (df -h, free -h, top -b -n 1). sudo only works without a password."
        ),
        Kind::RemoteTerminal => t!(
            "Si apre una nuova scheda SSH e il comando viene digitato quando la shell è pronta: per i comandi interattivi (htop, vim) o che chiedono la password (sudo).",
            "A new SSH tab opens and the command is typed once the shell is ready: for interactive commands (htop, vim) or ones that ask for a password (sudo)."
        ),
        Kind::LocalOutput => t!(
            "Eseguito con cmd.exe su questo PC; il risultato compare in una finestra (al massimo 60 secondi).",
            "Run with cmd.exe on this PC; the result appears in a window (60 seconds at most)."
        ),
        Kind::LocalConsole => t!(
            "Si apre una finestra del prompt dei comandi che resta aperta: per i comandi che continuano (ping -t).",
            "A command prompt window opens and stays open: for commands that keep going (ping -t)."
        ),
        Kind::LocalLaunch => t!(
            "Avvia il programma e basta (es. winbox.exe {host}, \"C:\\Programmi\\WinSCP\\WinSCP.exe\" sftp://{target}).",
            "Just starts the program (e.g. winbox.exe {host}, \"C:\\Program Files\\WinSCP\\WinSCP.exe\" sftp://{target})."
        ),
    };
    tf!("{what}\nSegnaposto: {}", "{what}\nPlaceholders: {}", crate::commands::placeholder_help())
}

/// Editor di un comando (None = nuovo).
fn edit_command(owner: HWND, cmd: Option<&Command>) -> Option<Command> {
    const W: i32 = 620;
    let blank = Command { protocols: vec![Protocol::Ssh], ..Default::default() };
    let cmd = cmd.unwrap_or(&blank);
    let title = if cmd.name.is_empty() { t!("Nuovo comando", "New command").to_string() } else { tf!("Comando - {}", "Command - {}", cmd.name) };
    let mut f = Form::new(owner, &title, W, 520);
    let name = f.row_edit(t!("Nome", "Name"), ID_NAME, &cmd.name, 0);
    send(name, EM_SETCUEBANNER, 1, w(t!("es. Spazio disco (voce del menu)", "e.g. Disk space (menu item)")).0.as_ptr() as isize);
    let kinds: Vec<String> = Kind::ALL.iter().map(|k| k.label().to_string()).collect();
    f.row_combo_s(t!("Dove", "Where"), ID_KIND, &kinds, Kind::ALL.iter().position(|k| *k == cmd.kind).unwrap_or(0));
    {
        use crate::gfx::glyph;
        f.set_combo_icons(ID_KIND, vec![Some(glyph::TERMINAL), Some(glyph::TERMINAL), Some(glyph::MONITOR), Some(glyph::MONITOR), Some(glyph::MONITOR)]);
        f.set_combo_separators(ID_KIND, vec![2]);
    }
    let te = f.row_multiline(t!("Comando", "Command"), ID_TEMPLATE, &cmd.template, 3);
    send(te, EM_SETCUEBANNER, 1, w(t!("es. df -h", "e.g. df -h")).0.as_ptr() as isize);
    // Nota che cambia con "Dove": spazio per la più lunga.
    const ID_NOTE: i32 = 424;
    let note_w = W as f32 - 44.0;
    let note_h = Kind::ALL.iter().map(|k| crate::gfx::measure_paragraph(&kind_note(*k), note_w)).fold(0.0, f32::max) + 4.0;
    f.custom(ID_NOTE, note_h, Box::new(|_, _| {}));
    f.section(t!("Compare nel menu delle connessioni", "Shown in the menu of connections"));
    for (i, p) in Protocol::ALL.iter().enumerate() {
        let on = cmd.protocols.is_empty() || cmd.protocols.contains(p);
        f.row_check(p.label(), ID_PROTO + i as i32, on);
    }
    f.row_check(t!("Chiedi conferma prima di eseguirlo", "Ask for confirmation before running it"), ID_CONFIRM, cmd.confirm);
    f.buttons(t!("Salva", "Save"), W);
    f.fit_height(W);
    let set_note = |f: &Form| {
        let text = kind_note(Kind::ALL[f.combo_sel(ID_KIND).min(Kind::ALL.len() - 1)]);
        f.set_custom(ID_NOTE, Box::new(move |p, r| p.paragraph(&text, r, pal().text_faint)));
    };
    set_note(&f);

    f.set_command(Box::new(move |f: &Form, id, code| match id {
        ID_KIND if code == CBN_SELCHANGE => set_note(f),
        IDOK_ => {
            if f.text(ID_NAME).trim().is_empty() {
                message_box(f.hwnd, t!("Scrivi il nome del comando (la voce del menu).", "Enter the name of the command (the menu item)."), "Omnix", MB_ICONWARNING);
                return;
            }
            if f.text(ID_TEMPLATE).trim().is_empty() {
                message_box(f.hwnd, t!("Scrivi il comando da eseguire.", "Enter the command to run."), "Omnix", MB_ICONWARNING);
                return;
            }
            if !(0..Protocol::ALL.len()).any(|i| f.checked(ID_PROTO + i as i32)) {
                message_box(f.hwnd, t!("Scegli almeno un tipo di connessione su cui mostrarlo.", "Pick at least one type of connection to show it on."), "Omnix", MB_ICONWARNING);
                return;
            }
            f.close(IDOK_);
        }
        IDCANCEL_ => f.close(IDCANCEL_),
        _ => {}
    }));
    if f.run_modal(owner, name) != IDOK_ {
        return None;
    }
    let protocols: Vec<Protocol> = Protocol::ALL.iter().enumerate().filter(|(i, _)| f.checked(ID_PROTO + *i as i32)).map(|(_, p)| *p).collect();
    Some(Command {
        name: f.text(ID_NAME).trim().to_string(),
        kind: Kind::ALL[f.combo_sel(ID_KIND).min(Kind::ALL.len() - 1)],
        template: f.text(ID_TEMPLATE).replace("\r\n", "\n").trim().to_string(),
        // Tutti = vuoto (vale anche per protocolli aggiunti in futuro).
        protocols: if protocols.len() == Protocol::ALL.len() { Vec::new() } else { protocols },
        confirm: f.checked(ID_CONFIRM),
    })
}

/// Finestra con il risultato di un comando. Restituisce true se l'utente vuole rieseguirlo.
pub fn show_output(owner: HWND, out: &Output) -> bool {
    const W: i32 = 820;
    let mut f = Form::new(owner, &format!("{} - {}", out.cmd_name, out.conn_name), W, 600);
    let secs = format!("{:.1} s", out.secs);
    let (status, icon, color) = match (&out.error, out.code) {
        (Some(e), _) => (e.clone(), crate::gfx::glyph::WARNING, pal().err),
        (None, Some(0)) => (tf!("Completato  ·  {secs}", "Completed  ·  {secs}"), crate::gfx::glyph::CHECK, pal().ok),
        (None, Some(c)) => (tf!("Terminato con codice {c}  ·  {secs}", "Ended with code {c}  ·  {secs}"), crate::gfx::glyph::WARNING, pal().warn),
        (None, None) => (tf!("Terminato  ·  {secs}", "Ended  ·  {secs}"), crate::gfx::glyph::INFO, pal().accent),
    };
    let head = if out.command.is_empty() { status } else { format!("{status}\n{}", out.command) };
    f.paragraph(&head, Some((icon, color)));
    let font = unsafe {
        let face = w(&crate::termstyle::default_font());
        let dpi = dpi_of(owner);
        CreateFontW(-(13 * dpi as i32 / 96), 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_TT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, face.pcwstr())
    };
    let text = if out.text.trim().is_empty() { t!("(nessun output)", "(no output)").to_string() } else { out.text.trim_end().to_string() };
    let te = f.text_block(ID_TEXT, &text, 24, Some(font));
    f.buttons_custom(&[(ID_COPY, t!("Copia", "Copy")), (ID_RERUN, t!("Riesegui", "Run again")), (IDOK_, t!("Chiudi", "Close"))], W);
    f.set_resizable(ID_TEXT);
    f.fit_height(W);
    // Si riapre con la dimensione lasciata l'ultima volta (o ingrandita).
    let (last, maximized) = OUTPUT_SIZE.with(|c| c.get());
    unsafe {
        if let Some((lw, lh)) = last {
            let mut wr = windows::Win32::Foundation::RECT::default();
            let _ = GetWindowRect(f.hwnd, &mut wr);
            let (cx, cy) = ((wr.left + wr.right) / 2, (wr.top + wr.bottom) / 2);
            let _ = SetWindowPos(f.hwnd, None, cx - lw / 2, (cy - lh / 2).max(0), lw, lh, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        if maximized {
            let _ = ShowWindow(f.hwnd, SW_MAXIMIZE);
        }
    }
    let copy = text.clone();
    f.set_command(Box::new(move |f: &Form, id, _code| match id {
        ID_COPY => clipboard_set(f.hwnd, &copy),
        ID_RERUN => f.close(ID_RERUN),
        IDOK_ | IDCANCEL_ => f.close(IDOK_),
        _ => {}
    }));
    // run_modal seleziona tutto il campo che riceve il focus: qui si toglie la selezione
    // (il messaggio arriva quando il ciclo modale è partito).
    unsafe {
        let _ = PostMessageW(Some(te), EM_SETSEL, windows::Win32::Foundation::WPARAM(0), windows::Win32::Foundation::LPARAM(0));
    }
    let r = f.run_modal(owner, te);
    unsafe {
        let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        if GetWindowPlacement(f.hwnd, &mut wp).is_ok() {
            let n = wp.rcNormalPosition;
            OUTPUT_SIZE.with(|c| c.set((Some((n.right - n.left, n.bottom - n.top)), wp.showCmd == SW_SHOWMAXIMIZED.0 as u32)));
        }
    }
    drop(f);
    unsafe {
        let _ = DeleteObject(font.into());
    }
    r == ID_RERUN
}
