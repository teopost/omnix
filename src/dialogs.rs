//! Finestre di dialogo: modifica connessione e richiesta password.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::form::*;
use crate::store::{Connection, Launcher, Protocol};
use crate::util::*;

const ID_NAME: i32 = 100;
const ID_GROUP: i32 = 101;
const ID_PROTO: i32 = 102;
const ID_HOST: i32 = 103;
const ID_PORT: i32 = 104;
const ID_USER: i32 = 105;
const ID_PASS: i32 = 106;
const ID_CLEARPASS: i32 = 107;
const ID_DOMAIN: i32 = 108;
const ID_GATEWAY: i32 = 109;
const ID_ADMIN: i32 = 110;
const ID_DRIVES: i32 = 111;
const ID_CLIP: i32 = 112;
const ID_KEY: i32 = 113;
const ID_KEYBTN: i32 = 114;
const ID_EXTRA: i32 = 115;
const ID_NOTES: i32 = 116;
const ID_SAVE: i32 = 117;
const ID_CRED: i32 = 118;
const ID_OPITEM: i32 = 126;
const ID_OPBTN: i32 = 127;
/// Voci della tendina Profilo: 0 = Automatica, 1 = elemento 1Password, 2 = utente e password
/// propri, 3.. = profili.
const CRED_OP: usize = 1;
const ID_TABS: i32 = 119;
const ID_T_SCHEME: i32 = 120;
const ID_T_FONT: i32 = 121;
const ID_T_SIZE: i32 = 122;
const TERM_IDS: (i32, i32, i32) = (ID_T_SCHEME, ID_T_FONT, ID_T_SIZE);
const ID_LAUNCHER: i32 = 123;
const ID_LAUNCH: i32 = 124;
const ID_POSTCMD: i32 = 125;
const ID_VNC_CLIP: i32 = 128;
const ID_VNC_FAST: i32 = 129;

/// Campi delle opzioni SSH secondo il programma di avvio.
fn apply_launcher(f: &Form, l: Launcher) {
    f.enable(ID_LAUNCH, l != Launcher::Ssh);
    // herdr usa la propria connessione SSH (~/.ssh/config): chiave e argomenti non servono.
    for id in [ID_KEY, ID_KEYBTN, ID_EXTRA] {
        f.enable(id, l != Launcher::Herdr);
    }
    let cue = match l {
        Launcher::Ssh => "",
        Launcher::Herdr => t!("sessione herdr (facoltativa)", "herdr session (optional)"),
        Launcher::Custom => t!("es. {ssh} {sshargs} -t {target} tmux new -A -s main", "e.g. {ssh} {sshargs} -t {target} tmux new -A -s main"),
    };
    let t = w(cue);
    send(f.item(ID_LAUNCH), EM_SETCUEBANNER, 1, t.0.as_ptr() as isize);
}

/// Utente e password della connessione servono solo con "Automatica" (come ripiego) e con
/// "Utente e password propri".
fn apply_cred(f: &Form, sel: usize) {
    let own = sel == 0 || sel == CRED_OP + 1;
    for id in [ID_USER, ID_PASS, ID_CLEARPASS, ID_DOMAIN] {
        f.enable(id, own);
    }
}

pub enum PasswordChange {
    Keep,
    Set(String),
    Clear,
}

fn set_cue(h: HWND, text: &str) {
    let t = w(text);
    send(h, EM_SETCUEBANNER, 1, t.0.as_ptr() as isize);
}

fn apply_proto(f: &Form, p: Protocol, g_rdp: usize, g_ssh: usize, g_rdp_cred: usize, g_vnc: usize) {
    f.show_group(g_rdp, p == Protocol::Rdp);
    f.show_group(g_rdp_cred, p == Protocol::Rdp);
    f.show_group(g_ssh, p == Protocol::Ssh);
    f.show_group(g_vnc, p == Protocol::Vnc);
}

/// Credenziali VNC (il server le chiede e non ce ne sono di salvate, oppure sono state
/// rifiutate). `login`: servono utente e password dell'account (Condivisione schermo di macOS),
/// altrimenti solo la password VNC. Restituisce utente, password e se salvarle.
pub fn ask_vnc_password(owner: HWND, conn: &Connection, allow_save: bool, wrong: bool, login: bool) -> Option<(String, String, bool)> {
    const W: i32 = 460;
    let title = if login { tf!("Accesso al Mac - {}", "Sign in to the Mac - {}", conn.display_name()) } else { tf!("Password VNC - {}", "VNC password - {}", conn.display_name()) };
    let mut f = Form::new(owner, &title, W, 240);
    if wrong {
        f.note_line(if login {
            t!("Utente o password rifiutati: riprova.", "Username or password rejected: try again.")
        } else {
            t!("La password è stata rifiutata dal server: riprova.", "The password was rejected by the server: try again.")
        });
    }
    let u = if login { Some(f.row_edit(t!("Utente del Mac", "Mac username"), ID_USER, &conn.username, 0)) } else { None };
    let pw = f.row_edit("Password", ID_PASS, "", ES_PASSWORD as u32);
    if allow_save {
        f.row_check(t!("Salva la password per questa connessione", "Save the password for this connection"), ID_SAVE, true);
    }
    f.note_line(if login {
        t!("Utente e password dell'account macOS (es. quello con cui accedi al Mac).", "Username and password of the macOS account (e.g. the one you sign in to the Mac with).")
    } else {
        t!("Le password VNC usano al massimo 8 caratteri.", "VNC passwords use at most 8 characters.")
    });
    f.buttons(t!("Connetti", "Connect"), W);
    f.fit_height(W);
    f.set_command(Box::new(move |f: &Form, id, _code| match id {
        IDOK_ => f.close(IDOK_),
        IDCANCEL_ => f.close(IDCANCEL_),
        _ => {}
    }));
    let focus = match u {
        Some(u) if conn.username.is_empty() => u,
        _ => pw,
    };
    if f.run_modal(owner, focus) != IDOK_ {
        return None;
    }
    let user = if login { f.text(ID_USER).trim().to_string() } else { String::new() };
    Some((user, f.text(ID_PASS), allow_save && f.checked(ID_SAVE)))
}

fn browse_key(owner: HWND) -> Option<String> {
    use windows::Win32::UI::Controls::Dialogs::*;
    let mut buf = vec![0u16; 1024];
    let filter: Vec<u16> = t!("Chiavi private\0*.*\0\0", "Private keys\0*.*\0\0").encode_utf16().collect();
    let dir = std::env::var("USERPROFILE").map(|p| format!("{p}\\.ssh")).unwrap_or_default();
    let wdir = w(&dir);
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: windows::core::PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrInitialDir: wdir.pcwstr(),
        Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    unsafe {
        if GetOpenFileNameW(&mut ofn).as_bool() {
            Some(from_wide(&buf))
        } else {
            None
        }
    }
}

/// Mostra l'editor; restituisce la connessione modificata e cosa fare della password.
/// `creds`: voci e id dei profili credenziali (indice 0 = credenziali proprie); davanti viene
/// aggiunta la voce "Automatica", descritta da `auto_hint` (cosa decidono le regole).
pub fn edit_connection(
    owner: HWND,
    title: &str,
    conn: &Connection,
    groups: &[String],
    creds: &(Vec<String>, Vec<u64>),
    auto_hint: &str,
    term: &crate::termstyle::TermStyle,
    op_index: &crate::onepass::OpIndex,
) -> Option<(Connection, PasswordChange)> {
    const W: i32 = 560;
    let mut f = Form::new(owner, title, W, 480);
    let has_pw = conn.id != 0 && conn.password().is_some();

    f.tabs(ID_TABS, &[t!("Generale", "General"), t!("Credenziali", "Credentials"), t!("Opzioni", "Options"), t!("Note", "Notes")]);
    let top = f.y();
    let mut bottom = top;

    // --- Generale
    let p_gen = f.begin_group();
    let name = f.row_edit(t!("Nome", "Name"), ID_NAME, &conn.name, 0);
    let group_refs: Vec<&str> = groups.iter().map(|s| s.as_str()).collect();
    let g = f.row_combo(t!("Cartella", "Folder"), ID_GROUP, &group_refs, 0, true);
    set_text(g, &conn.group);
    set_cue(g, t!("es. Clienti/ACME (vuoto = radice)", "e.g. Customers/ACME (empty = root)"));
    f.row_combo(t!("Protocollo", "Protocol"), ID_PROTO, &["RDP (Windows)", "SSH (Linux)", t!("VNC (schermo condiviso)", "VNC (shared screen)")], conn.protocol.index(), false);
    let h = f.row_edit("Host", ID_HOST, &conn.host, 0);
    set_cue(h, t!("nome DNS o indirizzo IP", "DNS name or IP address"));
    f.row_edit(t!("Porta", "Port"), ID_PORT, &conn.effective_port().to_string(), ES_NUMBER as u32);
    if conn.vm.is_some() {
        f.note_line(t!(
            "Importata da vCenter: nome, cartella, protocollo e host li decide la sincronizzazione (Sorgenti vCenter › Raggruppa per).",
            "Imported from vCenter: name, folder, protocol and host are set by the sync (vCenter sources › Group by)."
        ));
    }
    f.end_group();
    bottom = bottom.max(f.y());

    // --- Credenziali
    f.set_y(top);
    let p_cred = f.begin_group();
    // 0 = Automatica (regole), 1 = elemento 1Password, 2 = credenziali proprie, 3.. = profili.
    let mut cred_items = vec![t!("Automatica (regole)", "Automatic (rules)").to_string(), t!("Elemento 1Password", "1Password item").to_string()];
    cred_items.extend(creds.0.iter().cloned());
    let cred_idx = if conn.credential_manual {
        CRED_OP + 1 + creds.1.iter().position(|&i| i == conn.credential).unwrap_or(0)
    } else if conn.op_link.is_some() {
        CRED_OP
    } else {
        0
    };
    f.row_combo_s(t!("Profilo", "Profile"), ID_CRED, &cred_items, cred_idx);
    let op_label = |l: &Option<crate::onepass::OpLink>| l.as_ref().map(|l| l.label()).unwrap_or_default();
    let ope = f.row_edit_button("1Password", ID_OPITEM, &op_label(&conn.op_link), ID_OPBTN);
    send(ope, EM_SETREADONLY, 1, 0);
    set_cue(ope, t!("nessun elemento: «…» per sceglierlo dal vault", "no item: \"…\" to pick it from the vault"));
    f.note_line(&tf!("Automatica: {auto_hint}", "Automatic: {auto_hint}"));
    let u = f.row_edit(t!("Utente", "Username"), ID_USER, &conn.username, 0);
    set_cue(u, t!("utente", "username"));
    let pw = f.row_edit("Password", ID_PASS, "", ES_PASSWORD as u32);
    set_cue(pw, if has_pw { t!("•••••• salvata (vuoto = invariata)", "•••••• saved (empty = unchanged)") } else { t!("facoltativa", "optional") });
    if has_pw {
        f.row_check(t!("Rimuovi la password salvata", "Remove the saved password"), ID_CLEARPASS, false);
    }
    let y_common = f.y();
    let g_rdp_cred = f.begin_group();
    let d = f.row_edit(t!("Dominio", "Domain"), ID_DOMAIN, &conn.domain, 0);
    set_cue(d, t!("es. CONTOSO (facoltativo)", "e.g. CONTOSO (optional)"));
    f.end_group();
    f.end_group();
    bottom = bottom.max(f.y());
    let _ = y_common;

    // --- Opzioni (dipendono dal protocollo: due sottogruppi sovrapposti)
    f.set_y(top);
    let p_opt = f.begin_group();
    let g_rdp = f.begin_group();
    let gw = f.row_edit("RD Gateway", ID_GATEWAY, &conn.gateway, 0);
    set_cue(gw, t!("nessuno", "none"));
    f.row_check(t!("Sessione amministrativa (/admin)", "Administrative session (/admin)"), ID_ADMIN, conn.admin);
    f.row_check(t!("Redireziona i dischi locali", "Redirect local drives"), ID_DRIVES, conn.redirect_drives);
    f.row_check(t!("Redireziona gli appunti", "Redirect clipboard"), ID_CLIP, conn.redirect_clipboard);
    f.end_group();
    let y_rdp = f.y();
    f.set_y(top);
    let g_vnc = f.begin_group();
    f.row_check(t!("Condividi gli appunti", "Share the clipboard"), ID_VNC_CLIP, conn.redirect_clipboard);
    f.row_check(t!("Colori ridotti (più veloce)", "Reduced colours (faster)"), ID_VNC_FAST, conn.vnc_fast);
    f.note_line(t!(
        "Appunti: il testo copiato sul computer remoto arriva negli appunti di Windows e quello copiato qui viene mandato al server quando la sessione prende il focus. Colori ridotti: 16 bit invece di 32, circa metà dei dati (utile su reti lente o con schermi molto grandi).",
        "Clipboard: text copied on the remote computer reaches the Windows clipboard, and text copied here is sent to the server when the session gets the focus. Reduced colours: 16 bit instead of 32, about half the data (useful on slow networks or very large screens)."
    ));
    f.end_group();
    let y_vnc = f.y();
    f.set_y(top);
    let g_ssh = f.begin_group();
    let launchers: Vec<String> = Launcher::ALL.iter().map(|l| l.label().to_string()).collect();
    f.row_combo_s(t!("Avvia con", "Start with"), ID_LAUNCHER, &launchers, Launcher::ALL.iter().position(|l| *l == conn.launcher).unwrap_or(0));
    f.row_edit(t!("Sessione / comando", "Session / command"), ID_LAUNCH, &conn.launch, 0);
    f.note_line(&tf!(
        "herdr: interfaccia herdr su questo PC, sessioni sul server (herdr installato su entrambi; usa chiavi o ssh-agent e ~/.ssh/config). Personalizzato: {}.",
        "herdr: herdr interface on this PC, sessions on the server (herdr installed on both; uses keys or ssh-agent and ~/.ssh/config). Custom: {}.",
        crate::term::template_help()
    ));
    let key = f.row_edit_button(t!("Chiave privata", "Private key"), ID_KEY, &conn.identity_file, ID_KEYBTN);
    set_cue(key, t!("predefinita / ssh-agent", "default / ssh-agent"));
    let extra = f.row_edit(t!("Argomenti ssh", "ssh arguments"), ID_EXTRA, &conn.extra_args, 0);
    set_cue(extra, t!("es. -J bastion -L 8080:localhost:80", "e.g. -J bastion -L 8080:localhost:80"));
    let post = f.row_multiline(t!("Comandi dopo la connessione", "Commands after connecting"), ID_POSTCMD, &conn.post_commands, 3);
    set_cue(post, t!("uno per riga, es. sudo su - root", "one per line, e.g. sudo su - root"));
    f.note_line(t!(
        "Digitati uno alla volta quando la shell è pronta; se compare una richiesta di password (es. sudo) si aspetta che tu la inserisca.",
        "Typed one at a time once the shell is ready; if a password prompt appears (e.g. sudo), Omnix waits for you to enter it."
    ));
    f.section(t!("ASPETTO DEL TERMINALE", "TERMINAL APPEARANCE"));
    crate::termdlg::add_override_rows(&mut f, TERM_IDS, term, &conn.term);
    f.end_group();
    f.end_group();
    bottom = bottom.max(y_rdp).max(y_vnc).max(f.y());

    // --- Note
    f.set_y(top);
    let p_notes = f.begin_group();
    f.row_multiline(t!("Note", "Notes"), ID_NOTES, &conn.notes, 7);
    f.end_group();
    bottom = bottom.max(f.y());

    f.set_y(bottom);
    f.buttons(t!("Salva", "Save"), W);
    f.fit_height(W);
    f.set_tab_pages(ID_TABS, vec![p_gen, p_cred, p_opt, p_notes]);
    apply_proto(&f, conn.protocol, g_rdp, g_ssh, g_rdp_cred, g_vnc);
    apply_cred(&f, cred_idx);
    let op_link = std::rc::Rc::new(std::cell::RefCell::new(conn.op_link.clone()));
    let (op2, idx2, conn2) = (op_link.clone(), op_index.clone(), conn.clone());
    apply_launcher(&f, conn.launcher);
    if conn.is_synced() {
        for id in [ID_NAME, ID_GROUP, ID_PROTO, ID_HOST] {
            f.enable(id, false);
        }
    }

    f.set_command(Box::new(move |f: &Form, id, code| match id {
        ID_PROTO if code == CBN_SELCHANGE => {
            let p = Protocol::from_index(f.combo_sel(ID_PROTO));
            apply_proto(f, p, g_rdp, g_ssh, g_rdp_cred, g_vnc);
            // Aggiorna la porta se era quella predefinita di un altro protocollo.
            let port = f.text(ID_PORT);
            if port.is_empty() || port == "3389" || port == "22" || port == "5900" {
                set_text(f.item(ID_PORT), &p.default_port().to_string());
            }
        }
        ID_CRED if code == CBN_SELCHANGE => {
            let sel = f.combo_sel(ID_CRED);
            apply_cred(f, sel);
            // "Elemento 1Password" senza elemento: si apre subito la scelta.
            if sel == CRED_OP && op2.borrow().is_none() {
                if let Some(Some(l)) = crate::opdlg::pick_item(f.hwnd, &idx2, Some(&conn2), None) {
                    set_text(f.item(ID_OPITEM), &l.label());
                    *op2.borrow_mut() = Some(l);
                }
            }
        }
        ID_OPBTN => {
            let cur = op2.borrow().clone();
            if let Some(choice) = crate::opdlg::pick_item(f.hwnd, &idx2, Some(&conn2), cur.as_ref()) {
                set_text(f.item(ID_OPITEM), &op_label(&choice));
                // Collegare un elemento = usarlo; scollegarlo = tornare ad Automatica.
                let sel = match &choice {
                    Some(_) => CRED_OP,
                    None if f.combo_sel(ID_CRED) == CRED_OP => 0,
                    None => f.combo_sel(ID_CRED),
                };
                f.set_combo_sel(ID_CRED, sel);
                apply_cred(f, sel);
                *op2.borrow_mut() = choice;
            }
        }
        ID_LAUNCHER if code == CBN_SELCHANGE => apply_launcher(f, Launcher::ALL[f.combo_sel(ID_LAUNCHER).min(2)]),
        ID_KEYBTN => {
            if let Some(path) = browse_key(f.hwnd) {
                set_text(f.item(ID_KEY), &path);
            }
        }
        IDOK_ => {
            if f.text(ID_HOST).trim().is_empty() {
                f.select_tab(ID_TABS, 0);
                message_box(f.hwnd, t!("Specifica l'host (nome o indirizzo IP).", "Enter the host (name or IP address)."), "Omnix", MB_ICONWARNING);
                return;
            }
            if f.combo_sel(ID_CRED) == CRED_OP && op2.borrow().is_none() {
                f.select_tab(ID_TABS, 1);
                message_box(f.hwnd, t!("Scegli l'elemento 1Password con il pulsante «…», oppure un altro profilo.", "Pick the 1Password item with the \"…\" button, or another profile."), "Omnix", MB_ICONWARNING);
                return;
            }
            if f.combo_sel(ID_PROTO) == 1 && Launcher::ALL[f.combo_sel(ID_LAUNCHER).min(2)] == Launcher::Custom && f.text(ID_LAUNCH).trim().is_empty() {
                f.select_tab(ID_TABS, 2);
                message_box(f.hwnd, t!("Scrivi il comando da avviare (Opzioni › Sessione / comando).", "Enter the command to start (Options › Session / command)."), "Omnix", MB_ICONWARNING);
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
    let mut c = conn.clone();
    if !conn.is_synced() {
        c.name = f.text(ID_NAME).trim().to_string();
        c.group = f.text(ID_GROUP).trim().trim_matches('/').to_string();
        c.protocol = Protocol::from_index(f.combo_sel(ID_PROTO));
        c.host = f.text(ID_HOST).trim().to_string();
    }
    c.port = f.text(ID_PORT).trim().parse().unwrap_or(c.protocol.default_port());
    c.username = f.text(ID_USER).trim().to_string();
    c.domain = f.text(ID_DOMAIN).trim().to_string();
    c.gateway = f.text(ID_GATEWAY).trim().to_string();
    c.admin = f.checked(ID_ADMIN);
    c.redirect_drives = f.checked(ID_DRIVES);
    c.redirect_clipboard = f.checked(if c.protocol == Protocol::Vnc { ID_VNC_CLIP } else { ID_CLIP });
    c.vnc_fast = f.checked(ID_VNC_FAST);
    c.identity_file = f.text(ID_KEY).trim().to_string();
    c.extra_args = f.text(ID_EXTRA).trim().to_string();
    c.launcher = Launcher::ALL[f.combo_sel(ID_LAUNCHER).min(2)];
    c.launch = f.text(ID_LAUNCH).trim().to_string();
    c.post_commands = f.text(ID_POSTCMD).replace("\r\n", "\n").trim().to_string();
    c.term = crate::termdlg::read_override(&f, TERM_IDS);
    c.notes = f.text(ID_NOTES).replace("\r\n", "\n");
    match f.combo_sel(ID_CRED) {
        // Automatica: decide la prima regola che corrisponde, altrimenti utente e password qui.
        0 => {
            c.credential_manual = false;
            c.credential = 0;
            c.op_link = None;
        }
        // Elemento 1Password collegato.
        CRED_OP => {
            c.credential_manual = false;
            c.credential = 0;
            c.op_link = op_link.borrow().clone();
        }
        n => {
            c.credential_manual = true;
            c.credential = creds.1.get(n - CRED_OP - 1).copied().unwrap_or(0);
            c.op_link = None;
        }
    }
    let pw = f.text(ID_PASS);
    let change = if has_pw && f.checked(ID_CLEARPASS) {
        PasswordChange::Clear
    } else if !pw.is_empty() {
        PasswordChange::Set(pw)
    } else {
        PasswordChange::Keep
    };
    Some((c, change))
}

/// Esito della richiesta di accesso.
pub enum Login {
    /// Utente e password inseriti a mano.
    Manual { user: String, password: String, save: bool },
    /// Profilo di credenziali salvato; `make_default` = associalo alla connessione.
    Profile { id: u64, make_default: bool },
}

const ID_LOGIN_CRED: i32 = 130;
const ID_DEFAULT: i32 = 131;

/// Chiede come accedere a una connessione RDP senza password: credenziale salvata
/// (eventualmente da rendere predefinita) oppure utente e password.
/// `creds`: voci e id dei profili (indice 0 = "inserisci utente e password").
pub fn ask_login(owner: HWND, conn: &Connection, allow_save: bool, creds: &(Vec<String>, Vec<u64>)) -> Option<Login> {
    const W: i32 = 480;
    let mut f = Form::new(owner, &tf!("Accesso a {}", "Sign in to {}", conn.display_name()), W, 260);
    let has_profiles = creds.1.len() > 1;
    if has_profiles {
        f.row_combo_s(t!("Credenziale", "Credential"), ID_LOGIN_CRED, &creds.0, 0);
    }
    let top = f.y();
    let g_manual = f.begin_group();
    let user = if conn.domain.is_empty() { conn.username.clone() } else { format!("{}\\{}", conn.domain, conn.username) };
    let u = f.row_edit(t!("Utente", "Username"), ID_USER, &user, 0);
    set_cue(u, t!("DOMINIO\\utente", "DOMAIN\\username"));
    let pw = f.row_edit("Password", ID_PASS, "", ES_PASSWORD as u32);
    if allow_save {
        f.row_check(t!("Salva la password per questa connessione", "Save the password for this connection"), ID_SAVE, false);
    }
    f.end_group();
    let bottom_manual = f.y();
    f.set_y(top);
    let g_profile = f.begin_group();
    if conn.id != 0 {
        f.row_check(t!("Usa come predefinita per questa connessione", "Use as default for this connection"), ID_DEFAULT, false);
        f.note_line(t!("La connessione userà sempre questo profilo, anche dopo le sincronizzazioni vCenter.", "The connection will always use this profile, even after vCenter syncs."));
    } else {
        f.note_line(t!("Connessione rapida: il profilo viene usato solo per questa volta.", "Quick connect: the profile is used only this time."));
    }
    f.end_group();
    f.set_y(bottom_manual.max(f.y()));
    f.buttons(t!("Connetti", "Connect"), W);
    f.fit_height(W);
    f.show_group(g_profile, false);

    f.set_command(Box::new(move |f: &Form, id, code| match id {
        ID_LOGIN_CRED if code == CBN_SELCHANGE => {
            let profile = f.combo_sel(ID_LOGIN_CRED) != 0;
            f.show_group(g_manual, !profile);
            f.show_group(g_profile, profile);
        }
        IDOK_ => f.close(IDOK_),
        IDCANCEL_ => f.close(IDCANCEL_),
        _ => {}
    }));
    let focus = if user.is_empty() { u } else { pw };
    if f.run_modal(owner, focus) != IDOK_ {
        return None;
    }
    let sel = if has_profiles { f.combo_sel(ID_LOGIN_CRED) } else { 0 };
    if sel != 0 {
        return Some(Login::Profile { id: creds.1[sel], make_default: conn.id != 0 && f.checked(ID_DEFAULT) });
    }
    Some(Login::Manual { user: f.text(ID_USER).trim().to_string(), password: f.text(ID_PASS), save: allow_save && f.checked(ID_SAVE) })
}
