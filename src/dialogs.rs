//! Finestre di dialogo: modifica connessione e richiesta password.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::form::*;
use crate::store::{Connection, Launcher, LocalShell, Protocol};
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
// Terminale locale.
const ID_SHELL: i32 = 141;
const ID_LOCAL_ARG: i32 = 142;
const ID_LOCAL_DIR: i32 = 143;
const ID_LOCAL_DIRBTN: i32 = 144;
const ID_LOCAL_CMDS: i32 = 145;
const TERM_IDS_LOCAL: (i32, i32, i32) = (146, 147, 148);
const ID_LAUNCHER: i32 = 123;
const ID_LAUNCH: i32 = 124;
const ID_POSTCMD: i32 = 125;
const ID_VNC_CLIP: i32 = 128;
const ID_VNC_FAST: i32 = 129;
const ID_TMUX: i32 = 137;
const ID_STARTPROG: i32 = 138;
const ID_STARTDIR: i32 = 139;
const ID_MAC: i32 = 140;
const ID_RDP_RES: i32 = 160;
const ID_RDP_SCALE: i32 = 161;

/// Campi delle opzioni SSH secondo il programma di avvio.
fn apply_launcher(f: &Form, l: Launcher) {
    f.enable(ID_LAUNCH, l != Launcher::Ssh);
    // La sessione persistente la gestisce Omnix solo con ssh.exe (herdr remoto e i comandi
    // personalizzati fanno da sé).
    f.enable(ID_TMUX, l == Launcher::Ssh);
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

/// Scale nella tendina: automatica, quelle proposte e l'eventuale valore già salvato.
fn scale_choices(current: u16) -> Vec<u16> {
    let mut v = vec![0];
    v.extend(crate::rdpview::SCALES);
    if !v.contains(&current) {
        v.push(current);
    }
    v
}

/// Gruppi della finestra di una connessione che dipendono dal protocollo.
#[derive(Clone, Copy)]
struct ProtoGroups {
    rdp: usize,
    rdp_cred: usize,
    ssh: usize,
    vnc: usize,
    /// Host, porta, gateway (Generale) e credenziali: solo verso altri computer.
    remote: usize,
    cred_remote: usize,
    /// Terminale locale: shell e cartella (Generale), credenziali, opzioni.
    local: usize,
    cred_local: usize,
    local_opt: usize,
}

fn apply_proto(f: &Form, p: Protocol, g: ProtoGroups) {
    f.show_group(g.rdp, p == Protocol::Rdp);
    f.show_group(g.rdp_cred, p == Protocol::Rdp);
    f.show_group(g.ssh, p == Protocol::Ssh);
    f.show_group(g.vnc, p == Protocol::Vnc);
    f.show_group(g.remote, p.is_remote());
    f.show_group(g.cred_remote, p.is_remote());
    f.show_group(g.local, !p.is_remote());
    f.show_group(g.cred_local, !p.is_remote());
    f.show_group(g.local_opt, !p.is_remote());
}

/// Campi del terminale locale secondo la shell.
fn apply_shell(f: &Form, sh: LocalShell) {
    f.enable(ID_LOCAL_ARG, matches!(sh, LocalShell::Wsl | LocalShell::Custom));
    let cue = match sh {
        LocalShell::Wsl => t!("distribuzione (vuoto = predefinita), es. Ubuntu", "distribution (empty = default), e.g. Ubuntu"),
        LocalShell::Custom => t!("es. pwsh -NoExit -Command \"git status\"", "e.g. pwsh -NoExit -Command \"git status\""),
        _ => "",
    };
    set_cue(f.item(ID_LOCAL_ARG), cue);
    set_cue(
        f.item(ID_LOCAL_DIR),
        if sh == LocalShell::Wsl { t!("vuoto = home di Linux; anche /percorso o C:\\...", "empty = Linux home; also /path or C:\\...") } else { t!("vuoto = cartella dell'utente, es. C:\\Progetti\\sito", "empty = user folder, e.g. C:\\Projects\\site") },
    );
}

/// Credenziali VNC (il server le chiede e non ce ne sono di salvate, oppure sono state
/// rifiutate). `login`: servono utente e password dell'account (Condivisione schermo di macOS),
/// altrimenti solo la password VNC. Restituisce utente, password e se salvarle.
/// Chiede un nome (es. spazio di lavoro). None = annullato.
pub fn ask_name(owner: HWND, title: &str, label: &str, initial: &str) -> Option<String> {
    ask_text(owner, title, label, initial, false, "")
}

/// Chiede un testo; `allow_empty`: OK anche con il campo vuoto. None = annullato.
pub fn ask_text(owner: HWND, title: &str, label: &str, initial: &str, allow_empty: bool, note: &str) -> Option<String> {
    const W: i32 = 480;
    let mut f = Form::new(owner, title, W, 160);
    let e = f.row_edit(label, ID_NAME, initial, 0);
    if !note.is_empty() {
        f.note_line(note);
    }
    f.buttons("OK", W);
    f.fit_height(W);
    send(e, EM_SETSEL, 0, -1);
    f.set_command(Box::new(move |f: &Form, id, _code| match id {
        IDOK_ => {
            if allow_empty || !f.text(ID_NAME).trim().is_empty() {
                f.close(IDOK_)
            }
        }
        IDCANCEL_ => f.close(IDCANCEL_),
        _ => {}
    }));
    if f.run_modal(owner, e) != IDOK_ {
        return None;
    }
    Some(f.text(ID_NAME).trim().to_string())
}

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

pub(crate) fn browse_key(owner: HWND) -> Option<String> {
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
/// aggiunta la voce "Automatica" (decidono le regole).
pub fn edit_connection(
    owner: HWND,
    title: &str,
    conn: &Connection,
    groups: &[String],
    creds: &(Vec<String>, Vec<u64>),
    term: &crate::termstyle::TermStyle,
    op_items: &std::collections::HashMap<u64, String>,
    gws: &(Vec<String>, Vec<u64>),
    profiles: &[crate::creds::Credential],
    auto_profile: Option<u64>,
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
    let de = f.row_edit(t!("Descrizione", "Description"), ID_DESC, &conn.description, 0);
    set_cue(de, t!("es. Datacenter Milano (mostrata accanto al nome)", "e.g. Milan datacenter (shown next to the name)"));
    let group_refs: Vec<&str> = groups.iter().map(|s| s.as_str()).collect();
    let g = f.row_combo(t!("Cartella", "Folder"), ID_GROUP, &group_refs, 0, true);
    f.set_combo_icons(ID_GROUP, vec![Some(crate::gfx::glyph::FOLDER); group_refs.len()]);
    set_text(g, &conn.group);
    set_cue(g, t!("es. Clienti/ACME (vuoto = radice)", "e.g. Customers/ACME (empty = root)"));
    f.row_combo(
        t!("Protocollo", "Protocol"),
        ID_PROTO,
        &["RDP (Windows)", "SSH (Linux)", t!("VNC (schermo condiviso)", "VNC (shared screen)"), t!("Terminale locale (questo PC)", "Local terminal (this PC)")],
        conn.protocol.index(),
        false,
    );
    {
        use crate::gfx::glyph;
        f.set_combo_icons(ID_PROTO, vec![Some(glyph::MONITOR), Some(glyph::TERMINAL), Some(glyph::VNC), Some(glyph::LOCAL_TERM)]);
    }
    let y_proto = f.y();
    let g_remote = f.begin_group();
    match conn.vm.as_ref().filter(|_| conn.is_synced()) {
        // VM di vCenter: si sceglie tra i suoi indirizzi (più schede di rete) e il nome DNS.
        Some(vm) => {
            let mut hosts: Vec<String> = Vec::new();
            for h in std::iter::once(&conn.host).chain(vm.ips.iter()).chain(std::iter::once(&vm.ip)).chain(std::iter::once(&vm.dns_name)) {
                if !h.trim().is_empty() && !hosts.iter().any(|x| x.eq_ignore_ascii_case(h)) {
                    hosts.push(h.clone());
                }
            }
            let h = f.row_combo("Host", ID_HOST, &hosts.iter().map(|s| s.as_str()).collect::<Vec<_>>(), 0, true);
            // IP o nome DNS.
            f.set_combo_icons(ID_HOST, hosts.iter().map(|h| Some(if h.parse::<std::net::IpAddr>().is_ok() { crate::gfx::glyph::NETWORK } else { crate::gfx::glyph::GLOBE })).collect());
            set_text(h, &conn.host);
            set_cue(h, t!("scegli un indirizzo della VM o scrivi un IP", "pick an address of the VM or type an IP"));
        }
        None => {
            let h = f.row_edit("Host", ID_HOST, &conn.host, 0);
            set_cue(h, t!("nome DNS o indirizzo IP", "DNS name or IP address"));
        }
    }
    f.row_edit(t!("Porta", "Port"), ID_PORT, &conn.effective_port().to_string(), ES_NUMBER as u32);
    f.row_combo_s(t!("Gateway SSH", "SSH gateway"), ID_SSHGW, &gws.0, gws.1.iter().position(|&i| i == conn.ssh_gateway).unwrap_or(0));
    f.set_combo_icons(ID_SSHGW, gws.1.iter().map(|&i| (i != 0).then_some(crate::gfx::glyph::NETWORK)).collect());
    // Per Accendi (Wake-on-LAN); le VM di vCenter si accendono da vCenter.
    if !(conn.is_synced() && conn.vm.is_some()) {
        let m = f.row_edit(t!("Indirizzo MAC", "MAC address"), ID_MAC, &conn.mac, 0);
        set_cue(m, t!("per Accendi (Wake-on-LAN), es. 00:11:22:AA:BB:CC", "for Power on (Wake-on-LAN), e.g. 00:11:22:AA:BB:CC"));
    }
    if conn.vm.is_some() {
        f.note_line(t!(
            "VM sincronizzata: nome, cartella e protocollo li decide la sincronizzazione. L'host scelto o scritto a mano resta; quello letto dalla sorgente torna automatico.",
            "Synced VM: name, folder and protocol are set by the sync. A host picked or typed by hand is kept; choosing the one read from the source makes it automatic again."
        ));
    }
    f.end_group();
    let y_remote = f.y();
    // Terminale locale, al posto di host e porta.
    f.set_y(y_proto);
    let g_local = f.begin_group();
    let shells: Vec<String> = LocalShell::ALL.iter().map(|s| s.label().to_string()).collect();
    f.row_combo_s("Shell", ID_SHELL, &shells, LocalShell::ALL.iter().position(|s| *s == conn.shell).unwrap_or(0));
    let local_arg = if matches!(conn.shell, LocalShell::Wsl | LocalShell::Custom) { conn.launch.as_str() } else { "" };
    f.row_edit(t!("Comando / distro", "Command / distro"), ID_LOCAL_ARG, local_arg, ES_AUTOHSCROLL as u32);
    f.row_edit_button(t!("Cartella di partenza", "Start folder"), ID_LOCAL_DIR, if conn.protocol == Protocol::Local { &conn.start_dir } else { "" }, ID_LOCAL_DIRBTN);
    f.note_line(t!(
        "Si apre in una scheda di Omnix con l'account Windows con cui è avviato Omnix. Nella cartella valgono ~ e le %VARIABILI%; i comandi da eseguire all'avvio sono in Opzioni.",
        "Opens in an Omnix tab with the Windows account Omnix runs as. The folder accepts ~ and %VARIABLES%; the commands to run at start are in Options."
    ));
    f.end_group();
    f.set_y(y_remote.max(f.y()));
    f.end_group();
    bottom = bottom.max(f.y());

    // --- Credenziali
    f.set_y(top);
    let p_cred = f.begin_group();
    let g_cred_local = f.begin_group();
    f.note_line(t!(
        "Il terminale locale non usa credenziali: la shell parte con l'account Windows con cui è avviato Omnix.",
        "The local terminal uses no credentials: the shell starts with the Windows account Omnix runs as."
    ));
    f.end_group();
    f.set_y(top);
    let g_cred_remote = f.begin_group();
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
    // Prima le modalità (automatica, elemento collegato, utente e password qui), con icone
    // proprie; dopo il separatore i profili salvati: 1Password o chiave (locale).
    {
        use crate::gfx::glyph;
        let mut icons = vec![Some(glyph::AUTO), Some(glyph::LINK), Some(glyph::PERSON)];
        icons.extend(creds.1.iter().skip(1).map(|id| Some(if op_items.contains_key(id) { glyph::ONEPASSWORD } else { glyph::KEY })));
        f.set_combo_icons(ID_CRED, icons);
        f.set_combo_separators(ID_CRED, vec![CRED_OP + 1]);
    }
    let op_label = |l: &Option<crate::onepass::OpLink>| l.as_ref().map(|l| l.label()).unwrap_or_default();
    let ope = f.row_edit_button("1Password", ID_OPITEM, &op_label(&conn.op_link), ID_OPBTN);
    send(ope, EM_SETREADONLY, 1, 0);
    set_cue(ope, t!("nessun elemento: «…» per sceglierlo dal vault", "no item: \"…\" to pick it from the vault"));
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
    f.end_group();
    bottom = bottom.max(f.y());
    let _ = y_common;

    // --- Opzioni (dipendono dal protocollo: due sottogruppi sovrapposti)
    f.set_y(top);
    let p_opt = f.begin_group();
    let g_rdp = f.begin_group();
    let gw = f.row_edit("RD Gateway", ID_GATEWAY, &conn.gateway, 0);
    set_cue(gw, t!("nessuno", "none"));
    {
        use crate::rdpview::*;
        let mut res = vec![auto_resolution().to_string()];
        res.extend(RESOLUTIONS.iter().map(|(w, h)| resolution_label(*w, *h)));
        let refs: Vec<&str> = res.iter().map(|s| s.as_str()).collect();
        // Si può anche scrivere un valore a piacere, es. 1366x768.
        let e = f.row_combo(t!("Risoluzione", "Resolution"), ID_RDP_RES, &refs, 0, true);
        set_text(e, &conn.rdp_view.resolution_text());
        set_cue(e, t!("automatica, oppure es. 1366x768", "automatic, or e.g. 1366x768"));
        let sel = scale_choices(conn.rdp_view.scale).iter().position(|s| *s == conn.rdp_view.scale).unwrap_or(0);
        let names: Vec<String> = scale_choices(conn.rdp_view.scale).iter().map(|s| if *s == 0 { auto_scale().to_string() } else { format!("{s}%") }).collect();
        f.row_combo_s(t!("Scala", "Scale"), ID_RDP_SCALE, &names, sel);
    }
    f.row_check(t!("Sessione amministrativa (/admin)", "Administrative session (/admin)"), ID_ADMIN, conn.admin);
    f.row_check(t!("Redireziona i dischi locali", "Redirect local drives"), ID_DRIVES, conn.redirect_drives);
    f.row_check(t!("Redireziona gli appunti", "Redirect clipboard"), ID_CLIP, conn.redirect_clipboard);
    let sp = f.row_edit(t!("Programma all'avvio", "Start program"), ID_STARTPROG, &conn.start_program, ES_AUTOHSCROLL as u32);
    set_cue(sp, t!("desktop (es. mmc.exe dsa.msc)", "desktop (e.g. mmc.exe dsa.msc)"));
    let sd = f.row_edit(t!("Cartella del programma", "Program folder"), ID_STARTDIR, &conn.start_dir, ES_AUTOHSCROLL as u32);
    set_cue(sd, t!("facoltativa", "optional"));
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
    let persists: Vec<String> = crate::store::Persist::ALL.iter().map(|p| p.label().to_string()).collect();
    f.row_combo_s(
        t!("Sessione persistente", "Persistent session"),
        ID_TMUX,
        &persists,
        crate::store::Persist::ALL.iter().position(|p| *p == conn.persist).unwrap_or(0),
    );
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
    let y_ssh = f.y();
    f.set_y(top);
    let g_local_opt = f.begin_group();
    let lc = f.row_multiline(t!("Comandi all'avvio", "Commands at start"), ID_LOCAL_CMDS, if conn.protocol == Protocol::Local { &conn.post_commands } else { "" }, 4);
    set_cue(lc, t!("uno per riga, es. git status", "one per line, e.g. git status"));
    f.note_line(t!(
        "Digitati uno alla volta quando compare il prompt della shell.",
        "Typed one at a time once the shell prompt appears."
    ));
    f.section(t!("ASPETTO DEL TERMINALE", "TERMINAL APPEARANCE"));
    crate::termdlg::add_override_rows(&mut f, TERM_IDS_LOCAL, term, &conn.term);
    f.end_group();
    f.set_y(y_ssh.max(f.y()));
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
    let pg = ProtoGroups { rdp: g_rdp, rdp_cred: g_rdp_cred, ssh: g_ssh, vnc: g_vnc, remote: g_remote, cred_remote: g_cred_remote, local: g_local, cred_local: g_cred_local, local_opt: g_local_opt };
    apply_proto(&f, conn.protocol, pg);
    apply_shell(&f, conn.shell);
    apply_cred(&f, cred_idx);
    // Utente, dominio e password: modificabili solo se si usano quelli della connessione
    // ("Utente e password propri", o "Automatica" quando nessuna regola decide). Negli altri casi
    // mostrano, in grigio e solo come informazione, quelli che verranno usati; i valori propri
    // restano da parte e sono quelli che si salvano.
    let own_vals = std::rc::Rc::new(std::cell::RefCell::new((conn.username.clone(), conn.domain.clone())));
    let showing_own = std::rc::Rc::new(std::cell::Cell::new(true));
    let show_vals = {
        let (own_vals, showing_own) = (own_vals.clone(), showing_own.clone());
        let creds_ids = creds.1.clone();
        let profiles: Vec<crate::creds::Credential> = profiles.to_vec();
        let pw_cue = if has_pw { t!("•••••• salvata (vuoto = invariata)", "•••••• saved (empty = unchanged)") } else { t!("facoltativa", "optional") };
        // `link_key`: l'elemento 1Password collegato è una chiave SSH.
        move |f: &Form, sel: usize, link_key: bool| {
            let profile_id = match sel {
                0 => auto_profile,
                CRED_OP => None,
                n if n == CRED_OP + 1 => None,
                n => creds_ids.get(n - CRED_OP - 1).copied(),
            };
            let own = sel == CRED_OP + 1 || (sel == 0 && auto_profile.is_none());
            // Chiave SSH senza un utente suo: l'utente è quello della connessione.
            let key = match profile_id.and_then(|id| profiles.iter().find(|p| p.id == id)) {
                Some(p) => p.is_ssh_key() && p.username.is_empty(),
                None => sel == CRED_OP && link_key,
            };
            if key {
                if !showing_own.get() {
                    let v = own_vals.borrow();
                    set_text(f.item(ID_USER), &v.0);
                    set_text(f.item(ID_DOMAIN), &v.1);
                    showing_own.set(true);
                }
                set_text(f.item(ID_PASS), "");
                set_cue(f.item(ID_PASS), t!("non serve: chiave SSH di 1Password", "not needed: 1Password SSH key"));
                f.enable(ID_USER, true);
                for id in [ID_PASS, ID_CLEARPASS, ID_DOMAIN] {
                    f.enable(id, false);
                }
                return;
            }
            if own {
                if !showing_own.get() {
                    let v = own_vals.borrow();
                    set_text(f.item(ID_USER), &v.0);
                    set_text(f.item(ID_DOMAIN), &v.1);
                    showing_own.set(true);
                }
                set_cue(f.item(ID_PASS), pw_cue);
                for id in [ID_USER, ID_PASS, ID_CLEARPASS, ID_DOMAIN] {
                    f.enable(id, true);
                }
                return;
            }
            if showing_own.get() {
                *own_vals.borrow_mut() = (f.text(ID_USER), f.text(ID_DOMAIN));
                showing_own.set(false);
            }
            let from_item = t!("(dall'elemento 1Password)", "(from the 1Password item)");
            let (user, domain, cue) = match profile_id.and_then(|id| profiles.iter().find(|p| p.id == id)) {
                Some(p) => {
                    let user = if p.username.is_empty() && p.source == crate::creds::CredSource::OnePassword { from_item.to_string() } else { p.username.clone() };
                    (user, p.domain.clone(), tf!("dal profilo «{}»", "from profile \"{}\"", p.name))
                }
                None => (from_item.to_string(), String::new(), t!("dall'elemento 1Password", "from the 1Password item").to_string()),
            };
            set_text(f.item(ID_USER), &user);
            set_text(f.item(ID_DOMAIN), &domain);
            set_text(f.item(ID_PASS), "");
            set_cue(f.item(ID_PASS), &cue);
            for id in [ID_USER, ID_PASS, ID_CLEARPASS, ID_DOMAIN] {
                f.enable(id, false);
            }
        }
    };
    show_vals(&f, cred_idx, conn.op_link.as_ref().is_some_and(|l| l.is_ssh_key()));
    let op_link = std::rc::Rc::new(std::cell::RefCell::new(conn.op_link.clone()));
    let (op2, conn2) = (op_link.clone(), conn.clone());
    // Campo 1Password: modificabile solo con "Elemento 1Password"; con un profilo 1Password
    // mostra (in grigio) l'elemento del profilo, altrimenti è vuoto.
    let prof_op: Vec<Option<String>> = creds.1.iter().map(|id| op_items.get(id).cloned()).collect();
    let show_op = move |f: &Form, sel: usize, link: &Option<crate::onepass::OpLink>| {
        let (on, text) = if sel == CRED_OP {
            (true, op_label(link))
        } else if sel > CRED_OP {
            (false, prof_op.get(sel - CRED_OP - 1).cloned().flatten().unwrap_or_default())
        } else {
            (false, String::new())
        };
        f.enable(ID_OPITEM, on);
        f.enable(ID_OPBTN, on);
        set_text(f.item(ID_OPITEM), &text);
    };
    show_op(&f, cred_idx, &conn.op_link);
    apply_launcher(&f, conn.launcher);
    if conn.is_synced() {
        for id in [ID_NAME, ID_GROUP, ID_PROTO] {
            f.enable(id, false);
        }
    }

    f.set_command(Box::new(move |f: &Form, id, code| match id {
        ID_PROTO if code == CBN_SELCHANGE => {
            let p = Protocol::from_index(f.combo_sel(ID_PROTO));
            apply_proto(f, p, pg);
            // Aggiorna la porta se era quella predefinita di un altro protocollo.
            let port = f.text(ID_PORT);
            if p.is_remote() && (port.is_empty() || port == "0" || port == "3389" || port == "22" || port == "5900") {
                set_text(f.item(ID_PORT), &p.default_port().to_string());
            }
        }
        ID_CRED if code == CBN_SELCHANGE => {
            let sel = f.combo_sel(ID_CRED);
            apply_cred(f, sel);
            show_vals(f, sel, op2.borrow().as_ref().is_some_and(|l| l.is_ssh_key()));
            // "Elemento 1Password" senza elemento: si apre subito la scelta.
            if sel == CRED_OP && op2.borrow().is_none() {
                let mut c = conn2.clone();
                c.protocol = Protocol::from_index(f.combo_sel(ID_PROTO));
                if let Some(Some(l)) = crate::opdlg::pick_app_item(f.hwnd, &c, None, false) {
                    show_vals(f, sel, l.is_ssh_key());
                    *op2.borrow_mut() = Some(l);
                }
            }
            show_op(f, sel, &op2.borrow());
        }
        ID_OPBTN => {
            let cur = op2.borrow().clone();
            let mut c = conn2.clone();
            c.protocol = Protocol::from_index(f.combo_sel(ID_PROTO));
            if let Some(choice) = crate::opdlg::pick_app_item(f.hwnd, &c, cur.as_ref(), true) {
                set_text(f.item(ID_OPITEM), &op_label(&choice));
                // Collegare un elemento = usarlo; scollegarlo = tornare ad Automatica.
                let sel = match &choice {
                    Some(_) => CRED_OP,
                    None if f.combo_sel(ID_CRED) == CRED_OP => 0,
                    None => f.combo_sel(ID_CRED),
                };
                f.set_combo_sel(ID_CRED, sel);
                apply_cred(f, sel);
                show_vals(f, sel, choice.as_ref().is_some_and(|l| l.is_ssh_key()));
                *op2.borrow_mut() = choice;
                show_op(f, sel, &op2.borrow());
            }
        }
        ID_SHELL if code == CBN_SELCHANGE => apply_shell(f, LocalShell::ALL[f.combo_sel(ID_SHELL).min(LocalShell::ALL.len() - 1)]),
        ID_LOCAL_DIRBTN => {
            if let Some(d) = crate::mainwin::pick_folder(f.hwnd, t!("Cartella di partenza", "Start folder")) {
                set_text(f.item(ID_LOCAL_DIR), &d.display().to_string());
            }
        }
        ID_LAUNCHER if code == CBN_SELCHANGE => apply_launcher(f, Launcher::ALL[f.combo_sel(ID_LAUNCHER).min(2)]),
        ID_KEYBTN => {
            if let Some(path) = browse_key(f.hwnd) {
                set_text(f.item(ID_KEY), &path);
            }
        }
        IDOK_ if Protocol::from_index(f.combo_sel(ID_PROTO)) == Protocol::Local => {
            if LocalShell::ALL[f.combo_sel(ID_SHELL).min(LocalShell::ALL.len() - 1)] == LocalShell::Custom && f.text(ID_LOCAL_ARG).trim().is_empty() {
                f.select_tab(ID_TABS, 0);
                message_box(f.hwnd, t!("Scrivi il comando da avviare (Comando / distro).", "Enter the command to start (Command / distro)."), "Omnix", MB_ICONWARNING);
                return;
            }
            f.close(IDOK_);
        }
        IDOK_ => {
            if f.text(ID_HOST).trim().is_empty() {
                f.select_tab(ID_TABS, 0);
                message_box(f.hwnd, t!("Specifica l'host (nome o indirizzo IP).", "Enter the host (name or IP address)."), "Omnix", MB_ICONWARNING);
                return;
            }
            if Protocol::from_index(f.combo_sel(ID_PROTO)) == Protocol::Rdp && crate::rdpview::parse_resolution(&f.text(ID_RDP_RES)).is_none() {
                f.select_tab(ID_TABS, 2);
                message_box(f.hwnd, t!("La risoluzione non è valida: scrivi larghezza x altezza, es. 1366x768 (da 640x480 a 8192x8192), oppure scegli «Automatica».", "The resolution is not valid: enter width x height, e.g. 1366x768 (from 640x480 to 8192x8192), or choose \"Automatic\"."), "Omnix", MB_ICONWARNING);
                return;
            }
            let mac = f.text(ID_MAC);
            if !mac.trim().is_empty() && crate::commands::parse_mac(&mac).is_none() {
                f.select_tab(ID_TABS, 0);
                message_box(f.hwnd, t!("L'indirizzo MAC non è valido: servono 12 cifre esadecimali, es. 00:11:22:AA:BB:CC.", "The MAC address is not valid: it needs 12 hex digits, e.g. 00:11:22:AA:BB:CC."), "Omnix", MB_ICONWARNING);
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
    } else {
        // VM di vCenter: host cambiato a mano = manuale; l'host di vCenter torna automatico.
        let h = f.text(ID_HOST).trim().to_string();
        if h != conn.host {
            let auto = conn.vm.as_ref().map(|v| if v.host.is_empty() { v.ip.clone() } else { v.host.clone() }).unwrap_or_default();
            c.host_manual = !h.eq_ignore_ascii_case(&auto);
            c.host = h;
        }
    }
    c.port = f.text(ID_PORT).trim().parse().unwrap_or(c.protocol.default_port());
    c.description = f.text(ID_DESC).trim().to_string();
    if !(conn.is_synced() && conn.vm.is_some()) {
        c.mac = crate::commands::parse_mac(&f.text(ID_MAC)).map(|m| crate::commands::format_mac(&m)).unwrap_or_default();
    }
    // Con i valori mostrati solo come informazione si salvano quelli propri messi da parte.
    let (user, domain) = if showing_own.get() { (f.text(ID_USER), f.text(ID_DOMAIN)) } else { own_vals.borrow().clone() };
    c.username = user.trim().to_string();
    c.domain = domain.trim().to_string();
    c.gateway = f.text(ID_GATEWAY).trim().to_string();
    c.ssh_gateway = gws.1.get(f.combo_sel(ID_SSHGW)).copied().unwrap_or(0);
    c.admin = f.checked(ID_ADMIN);
    if let Some((width, height)) = crate::rdpview::parse_resolution(&f.text(ID_RDP_RES)) {
        let scale = scale_choices(conn.rdp_view.scale).get(f.combo_sel(ID_RDP_SCALE)).copied().unwrap_or(0);
        c.rdp_view = crate::rdpview::RdpView { width, height, scale };
    }
    c.redirect_drives = f.checked(ID_DRIVES);
    c.start_program = f.text(ID_STARTPROG).trim().to_string();
    c.start_dir = f.text(ID_STARTDIR).trim().to_string();
    c.redirect_clipboard = f.checked(if c.protocol == Protocol::Vnc { ID_VNC_CLIP } else { ID_CLIP });
    c.vnc_fast = f.checked(ID_VNC_FAST);
    c.identity_file = f.text(ID_KEY).trim().to_string();
    c.extra_args = f.text(ID_EXTRA).trim().to_string();
    c.launcher = Launcher::ALL[f.combo_sel(ID_LAUNCHER).min(2)];
    c.launch = f.text(ID_LAUNCH).trim().to_string();
    c.persist = crate::store::Persist::ALL.get(f.combo_sel(ID_TMUX)).copied().unwrap_or_default();
    c.post_commands = f.text(ID_POSTCMD).replace("\r\n", "\n").trim().to_string();
    c.term = crate::termdlg::read_override(&f, TERM_IDS);
    c.notes = f.text(ID_NOTES).replace("\r\n", "\n");
    if c.protocol == Protocol::Local {
        // Niente host, porta, gateway né credenziali: si tengono i valori di prima (servono
        // se si torna a un protocollo remoto) ma non si toccano password e profili.
        c.host = conn.host.clone();
        c.port = conn.port;
        c.ssh_gateway = 0;
        c.shell = LocalShell::ALL[f.combo_sel(ID_SHELL).min(LocalShell::ALL.len() - 1)];
        c.launch = if matches!(c.shell, LocalShell::Wsl | LocalShell::Custom) { f.text(ID_LOCAL_ARG).trim().to_string() } else { String::new() };
        c.start_dir = f.text(ID_LOCAL_DIR).trim().to_string();
        c.post_commands = f.text(ID_LOCAL_CMDS).replace("\r\n", "\n").trim().to_string();
        c.term = crate::termdlg::read_override(&f, TERM_IDS_LOCAL);
        c.launcher = Launcher::Ssh;
        c.persist = Default::default();
        return Some((c, PasswordChange::Keep));
    }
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
    let pw = if showing_own.get() { f.text(ID_PASS) } else { String::new() };
    let change = if has_pw && showing_own.get() && f.checked(ID_CLEARPASS) {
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
    /// `own_default`: la connessione usa da ora utente e password propri (non più le regole).
    Manual { user: String, password: String, save: bool, own_default: bool },
    /// Profilo di credenziali salvato; `make_default` = associalo alla connessione.
    Profile { id: u64, make_default: bool },
    /// Elemento 1Password; `make_default` = collegalo alla connessione.
    OnePassword { link: crate::onepass::OpLink, make_default: bool },
}

const ID_LOGIN_CRED: i32 = 130;
const ID_DEFAULT: i32 = 131;
const ID_SSHGW: i32 = 132;
const ID_DESC: i32 = 133;
const ID_OWNDEF: i32 = 135;

/// Chiede come accedere a una connessione RDP senza password, con lo stesso campo «Profilo»
/// delle proprietà della connessione: elemento 1Password, utente e password, oppure un profilo
/// di credenziali (1Password e profili eventualmente da rendere predefiniti).
/// `creds`: voci e id dei profili (indice 0 = "inserisci utente e password").
/// `icons`: icona di ogni profilo di `creds` (vedi `setdlg::cred_icons`).
pub fn ask_login(owner: HWND, conn: &Connection, allow_save: bool, creds: &(Vec<String>, Vec<u64>), icons: &[Option<char>]) -> Option<Login> {
    const W: i32 = 520;
    // Voci come nelle proprietà: 0 = automatica (regole), 1 = elemento 1Password,
    // 2 = utente e password propri, 3.. = profili.
    const SEL_AUTO: usize = 0;
    const SEL_OP: usize = 1;
    const SEL_OWN: usize = 2;
    let mut f = Form::new(owner, &tf!("Accesso a {}", "Sign in to {}", conn.display_name()), W, 300);
    let mut items = vec![
        t!("Automatica (regole)", "Automatic (rules)").to_string(),
        t!("Elemento 1Password", "1Password item").to_string(),
        t!("Utente e password propri", "Own username and password").to_string(),
    ];
    items.extend(creds.0.iter().skip(1).cloned());
    f.row_combo_s(t!("Profilo", "Profile"), ID_LOGIN_CRED, &items, SEL_AUTO);
    let mut li = vec![Some(crate::gfx::glyph::AUTO), Some(crate::gfx::glyph::LINK), Some(crate::gfx::glyph::PERSON)];
    li.extend(icons.iter().skip(1).copied());
    f.set_combo_icons(ID_LOGIN_CRED, li);
    f.set_combo_separators(ID_LOGIN_CRED, vec![SEL_OWN]);
    let op_label = |l: &Option<crate::onepass::OpLink>| l.as_ref().map(|l| l.label()).unwrap_or_default();
    let ope = f.row_edit_button("1Password", ID_OPITEM, &op_label(&conn.op_link), ID_OPBTN);
    send(ope, EM_SETREADONLY, 1, 0);
    set_cue(ope, t!("nessun elemento: «…» per sceglierlo dal vault", "no item: \"…\" to pick it from the vault"));
    let top = f.y();
    let g_manual = f.begin_group();
    let user = if conn.domain.is_empty() { conn.username.clone() } else { format!("{}\\{}", conn.domain, conn.username) };
    let u = f.row_edit(t!("Utente", "Username"), ID_USER, &user, 0);
    set_cue(u, t!("DOMINIO\\utente", "DOMAIN\\username"));
    let pw = f.row_edit("Password", ID_PASS, "", ES_PASSWORD as u32);
    if allow_save {
        f.row_check(t!("Salva la password per questa connessione", "Save the password for this connection"), ID_SAVE, false);
    }
    if conn.id != 0 {
        f.row_check(t!("Usa sempre utente e password propri (senza regole)", "Always use own username and password (no rules)"), ID_OWNDEF, true);
    }
    f.end_group();
    let bottom_manual = f.y();
    f.set_y(top);
    let g_profile = f.begin_group();
    if conn.id != 0 {
        f.row_check(t!("Usa come predefinita per questa connessione", "Use as default for this connection"), ID_DEFAULT, true);
        f.note_line(t!(
            "La connessione userà sempre questa scelta (come nelle sue proprietà), anche dopo le sincronizzazioni.",
            "The connection will always use this choice (as in its properties), even after syncs."
        ));
    } else {
        f.note_line(t!("Connessione rapida: la scelta vale solo per questa volta.", "Quick connect: the choice applies only this time."));
    }
    f.end_group();
    f.set_y(bottom_manual.max(f.y()));
    f.buttons(t!("Connetti", "Connect"), W);
    f.fit_height(W);
    let apply = move |f: &Form, sel: usize| {
        // Automatica e credenziali proprie: utente e password (come nelle proprietà).
        let manual = sel == SEL_AUTO || sel == SEL_OWN;
        f.show_group(g_manual, manual);
        f.show_group(g_profile, !manual);
        f.enable(ID_OWNDEF, sel == SEL_OWN);
        f.enable(ID_OPITEM, sel == SEL_OP);
        f.enable(ID_OPBTN, sel == SEL_OP);
    };
    apply(&f, SEL_AUTO);

    let op_sel = std::rc::Rc::new(std::cell::RefCell::new(conn.op_link.clone()));
    let op2 = op_sel.clone();
    let conn2 = conn.clone();
    f.set_command(Box::new(move |f: &Form, id, code| match id {
        ID_LOGIN_CRED if code == CBN_SELCHANGE => {
            let sel = f.combo_sel(ID_LOGIN_CRED);
            apply(f, sel);
            // "Elemento 1Password" senza elemento: si apre subito la scelta (come nelle proprietà).
            if sel == SEL_OP && op2.borrow().is_none() {
                if let Some(Some(l)) = crate::opdlg::pick_app_item(f.hwnd, &conn2, None, false) {
                    set_text(f.item(ID_OPITEM), &l.label());
                    *op2.borrow_mut() = Some(l);
                }
            }
        }
        ID_OPBTN => {
            let cur = op2.borrow().clone();
            if let Some(choice) = crate::opdlg::pick_app_item(f.hwnd, &conn2, cur.as_ref(), true) {
                set_text(f.item(ID_OPITEM), &op_label(&choice));
                *op2.borrow_mut() = choice;
            }
        }
        IDOK_ => {
            if f.combo_sel(ID_LOGIN_CRED) == SEL_OP && op2.borrow().is_none() {
                message_box(f.hwnd, t!("Scegli l'elemento 1Password con il pulsante «…», oppure un altro profilo.", "Pick the 1Password item with the \"…\" button, or another profile."), "Omnix", MB_ICONWARNING);
                return;
            }
            f.close(IDOK_);
        }
        IDCANCEL_ => f.close(IDCANCEL_),
        _ => {}
    }));
    let focus = if user.is_empty() { u } else { pw };
    if f.run_modal(owner, focus) != IDOK_ {
        return None;
    }
    let make_default = conn.id != 0 && f.checked(ID_DEFAULT);
    match f.combo_sel(ID_LOGIN_CRED) {
        SEL_OP => op_sel.borrow().clone().map(|link| Login::OnePassword { link, make_default }),
        sel @ (SEL_AUTO | SEL_OWN) => Some(Login::Manual {
            user: f.text(ID_USER).trim().to_string(),
            password: f.text(ID_PASS),
            save: allow_save && f.checked(ID_SAVE),
            own_default: sel == SEL_OWN && conn.id != 0 && f.checked(ID_OWNDEF),
        }),
        n => creds.1.get(n - 2).map(|&id| Login::Profile { id, make_default }),
    }
}
