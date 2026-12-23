//! Finestre di impostazione: gestione credenziali (locali / 1Password) e sorgenti vCenter.

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::creds::{CredSource, Credential};
use crate::onepass::OpMode;
use crate::dialogs::PasswordChange;
use crate::form::*;
use crate::store::Store;
use crate::util::*;
use crate::vcenter::{parse_attr_list, AttrView, GroupBy, MissingAttr, SourceKind, VcenterSource};

const ID_LIST: i32 = 200;
const ID_NEW: i32 = 201;
const ID_EDIT: i32 = 202;
const ID_DEL: i32 = 203;
const ID_SYNC: i32 = 204;
const ID_CLOSE: i32 = 205;

const ID_NAME: i32 = 210;
const ID_KIND: i32 = 211;
const ID_USER: i32 = 212;
const ID_DOMAIN: i32 = 213;
const ID_PASS: i32 = 214;
const ID_OPITEM: i32 = 215;
const ID_OPBROWSE: i32 = 216;
const ID_TEST: i32 = 217;

const ID_URL: i32 = 230;
const ID_VCCRED: i32 = 231;
const ID_IGNCERT: i32 = 232;
const ID_GROUPBY: i32 = 233;
const ID_ROOT: i32 = 234;
const ID_INCLOFF: i32 = 235;
const ID_HIDEOFF: i32 = 256;
const ID_HIDEOFFS: i32 = 257;
const ID_USEIP: i32 = 236;
const ID_NOTES: i32 = 237;
const ID_ONSTART: i32 = 238;
const ID_ATTRS: i32 = 241;
const ID_ATTRBTN: i32 = 242;
const ID_MISSING: i32 = 243;
/// Pulsante "Attributi mostrati…" e finestre degli attributi.
const ID_ATTRVIEW: i32 = 260;
const ID_AV_LIST: i32 = 261;
const ID_AV_EDIT: i32 = 262;
const ID_AV_UP: i32 = 263;
const ID_AV_DOWN: i32 = 264;
const ID_AV_RESET: i32 = 265;
const ID_AV_LABEL: i32 = 266;
const ID_AV_ICON: i32 = 267;
const ID_AV_SHOW: i32 = 268;
const ID_AV_SENS: i32 = 269;
const ID_GHOST: i32 = 250;
const ID_GPORT: i32 = 251;
const ID_GCRED: i32 = 252;
const ID_GKEY: i32 = 253;
const ID_GKEYBTN: i32 = 254;
const ID_GVIA: i32 = 255;

fn set_cue(h: HWND, text: &str) {
    let t = w(text);
    send(h, EM_SETCUEBANNER, 1, t.0.as_ptr() as isize);
}

/// Voci combo "credenziale" e ids corrispondenti (indice 0 = nessuna). Il tipo di profilo si
/// vede dall'icona (`cred_icons`).
pub fn cred_choices(store: &Store, none_label: &str) -> (Vec<String>, Vec<u64>) {
    let mut list: Vec<&Credential> = store.credentials.iter().collect();
    list.sort_by_key(|c| c.name.to_lowercase());
    let mut names = vec![none_label.to_string()];
    let mut ids = vec![0];
    for c in list {
        names.push(c.name.clone());
        ids.push(c.id);
    }
    (names, ids)
}

/// Icona di ogni voce di `cred_choices`: 1Password o chiave (profilo locale); nessuna per la
/// voce 0.
pub fn cred_icons(store: &Store, ids: &[u64]) -> Vec<Option<char>> {
    ids.iter()
        .map(|&id| {
            store.credential(id).map(|c| if c.source == CredSource::OnePassword { crate::gfx::glyph::ONEPASSWORD } else { crate::gfx::glyph::KEY })
        })
        .collect()
}

/// Elemento dei profili 1Password (id profilo -> "Vault › Titolo"), mostrato nella connessione.
pub fn op_profile_items(store: &Store) -> std::collections::HashMap<u64, String> {
    store
        .credentials
        .iter()
        .filter(|c| c.source == CredSource::OnePassword)
        .map(|c| (c.id, if c.op_label.is_empty() { t!("(nessun elemento)", "(no item)").to_string() } else { c.op_label.clone() }))
        .collect()
}

fn index_of(ids: &[u64], id: u64) -> usize {
    ids.iter().position(|&i| i == id).unwrap_or(0)
}

// ------------------------------------------------------------------ credenziali

/// Elenco profili con Nuovo/Modifica/Elimina. Restituisce true se qualcosa è cambiato.
pub fn manage_credentials(owner: HWND, store: &mut Store) -> bool {
    let mut changed = false;
    let mut sel: Option<usize> = None;
    loop {
        let mut list: Vec<Credential> = store.credentials.clone();
        list.sort_by_key(|c| c.name.to_lowercase());
        let items: Vec<String> = list.iter().map(|c| format!("{}\t{}", c.name, c.summary())).collect();

        const W: i32 = 560;
        let mut f = Form::new(owner, t!("Credenziali", "Credentials"), W, 400);
        f.section(t!("Profili di credenziali", "Credential profiles"));
        f.row_list(ID_LIST, 230);
        f.list_set(ID_LIST, &items, sel.or(if items.is_empty() { None } else { Some(0) }));
        f.button_bar(&[(ID_NEW, t!("Nuovo…", "New…"), 100), (ID_EDIT, t!("Modifica…", "Edit…"), 100), (ID_DEL, t!("Elimina", "Delete"), 100)]);
        f.buttons_close(ID_CLOSE, W);
        f.fit_height(W);
        let action = Rc::new(RefCell::new((0, None::<usize>)));
        let a2 = action.clone();
        f.set_command(Box::new(move |f: &Form, id, code| {
            let s = f.list_sel(ID_LIST);
            match id {
                _ if (id == ID_LIST && code == LBN_DBLCLK) || (id == IDOK_ && s.is_some()) => {
                    // Doppio clic o Invio sull'elenco: modifica.
                    *a2.borrow_mut() = (ID_EDIT, s);
                    f.close(IDOK_);
                }
                ID_NEW | ID_EDIT | ID_DEL => {
                    *a2.borrow_mut() = (id, s);
                    f.close(IDOK_);
                }
                ID_CLOSE | IDCANCEL_ => f.close(IDCANCEL_),
                _ => {}
            }
        }));
        let lb = f.item(ID_LIST);
        if f.run_modal(owner, lb) != IDOK_ {
            return changed;
        }
        let (act, s) = *action.borrow();
        sel = s;
        match act {
            ID_NEW => {
                if new_credential(owner, store).is_some() {
                    changed = true;
                }
            }
            ID_EDIT => {
                if let Some(c) = s.and_then(|i| list.get(i)) {
                    if edit_credential_id(owner, store, c.id) {
                        changed = true;
                    }
                }
            }
            ID_DEL => {
                if let Some(c) = s.and_then(|i| list.get(i)) {
                    if delete_credential(owner, store, c.id) {
                        sel = None;
                        changed = true;
                    }
                }
            }
            _ => return changed,
        }
    }
}

// ------------------------------------------------------------------ gateway SSH

/// Il gateway `cand` passa (direttamente o no) da `id`: sceglierlo come "Passa da" di `id`
/// creerebbe un anello.
fn passes_through(store: &Store, cand: u64, id: u64) -> bool {
    let mut cur = cand;
    for _ in 0..16 {
        if cur == 0 {
            return false;
        }
        if cur == id {
            return true;
        }
        cur = store.gateway(cur).map(|g| g.via).unwrap_or(0);
    }
    true
}

/// Editor di un gateway SSH.
pub fn edit_gateway(owner: HWND, store: &Store, g: &crate::store::Gateway, is_new: bool) -> Option<(crate::store::Gateway, PasswordChange)> {
    const W: i32 = 540;
    let title = if is_new { t!("Nuovo gateway SSH", "New SSH gateway").to_string() } else { tf!("Gateway SSH - {}", "SSH gateway - {}", g.name) };
    let mut f = Form::new(owner, &title, W, 480);
    let has_pw = !is_new && g.password().is_some();
    f.section("Gateway");
    let name = f.row_edit(t!("Nome", "Name"), ID_NAME, &g.name, 0);
    set_cue(name, t!("es. bastion-01", "e.g. bastion-01"));
    let h = f.row_edit("Host", ID_GHOST, &g.host, 0);
    set_cue(h, t!("server SSH raggiungibile da qui", "SSH server reachable from here"));
    f.row_edit(t!("Porta", "Port"), ID_GPORT, &g.effective_port().to_string(), ES_NUMBER as u32);
    f.section(t!("Accesso", "Sign-in"));
    let creds = cred_choices(store, t!("Utente e password qui sotto", "Username and password below"));
    f.row_combo_s(t!("Credenziale", "Credential"), ID_GCRED, &creds.0, index_of(&creds.1, g.credential));
    f.set_combo_icons(ID_GCRED, cred_icons(store, &creds.1));
    let u = f.row_edit(t!("Utente", "Username"), ID_USER, &g.username, 0);
    set_cue(u, t!("vuoto = quello della credenziale", "empty = the credential's"));
    let pw = f.row_edit("Password", ID_PASS, "", ES_PASSWORD as u32);
    set_cue(pw, if has_pw { t!("•••••• salvata (vuoto = invariata)", "•••••• saved (empty = unchanged)") } else { t!("vuoto = chiesta alla connessione", "empty = asked when connecting") });
    let k = f.row_edit_button(t!("Chiave privata", "Private key"), ID_GKEY, &g.identity_file, ID_GKEYBTN);
    set_cue(k, t!("vuoto = chiavi predefinite / ssh-agent", "empty = default keys / ssh-agent"));
    f.section(t!("Catena", "Chain"));
    let mut via_names = vec![t!("Nessuno (collegamento diretto)", "None (direct connection)").to_string()];
    let mut via_ids = vec![0u64];
    let mut others: Vec<&crate::store::Gateway> = store.gateways.iter().filter(|o| o.id != g.id && (is_new || !passes_through(store, o.id, g.id))).collect();
    others.sort_by_key(|o| o.name.to_lowercase());
    for o in others {
        via_names.push(format!("{}  ({})", o.name, o.address()));
        via_ids.push(o.id);
    }
    f.row_combo_s(t!("Passa da", "Go through"), ID_GVIA, &via_names, index_of(&via_ids, g.via));
    f.set_combo_icons(ID_GVIA, via_ids.iter().map(|&i| (i != 0).then_some(crate::gfx::glyph::NETWORK)).collect());
    f.note_line(t!(
        "Le connessioni che usano questo gateway passano da qui: SSH con ProxyJump, RDP e VNC con un tunnel locale aperto in automatico. «Passa da» serve se anche il gateway si raggiunge solo da un altro gateway.",
        "Connections that use this gateway go through it: SSH with ProxyJump, RDP and VNC with a local tunnel opened automatically. \"Go through\" is for when the gateway itself is only reachable from another gateway."
    ));
    f.buttons(t!("Salva", "Save"), W);
    f.fit_height(W);
    f.set_command(Box::new(move |f: &Form, id, _code| match id {
        IDOK_ => {
            if f.text(ID_NAME).trim().is_empty() || f.text(ID_GHOST).trim().is_empty() {
                message_box(f.hwnd, t!("Servono un nome e un host.", "A name and a host are required."), "Omnix", MB_ICONWARNING);
                return;
            }
            f.close(IDOK_);
        }
        IDCANCEL_ => f.close(IDCANCEL_),
        ID_GKEYBTN => {
            if let Some(p) = crate::dialogs::browse_key(f.hwnd) {
                set_text(f.item(ID_GKEY), &p);
            }
        }
        _ => {}
    }));
    if f.run_modal(owner, name) != IDOK_ {
        return None;
    }
    let mut out = g.clone();
    out.name = f.text(ID_NAME).trim().to_string();
    out.host = f.text(ID_GHOST).trim().to_string();
    out.port = f.text(ID_GPORT).trim().parse().unwrap_or(22);
    out.credential = creds.1.get(f.combo_sel(ID_GCRED)).copied().unwrap_or(0);
    out.username = f.text(ID_USER).trim().to_string();
    out.identity_file = f.text(ID_GKEY).trim().to_string();
    out.via = via_ids.get(f.combo_sel(ID_GVIA)).copied().unwrap_or(0);
    let typed = f.text(ID_PASS);
    let pw = if typed.is_empty() { PasswordChange::Keep } else { PasswordChange::Set(typed) };
    Some((out, pw))
}

/// Nuovo gateway SSH: id creato.
pub fn new_gateway(owner: HWND, store: &mut Store) -> Option<u64> {
    let g = crate::store::Gateway { name: t!("Nuovo gateway", "New gateway").into(), port: 22, ..Default::default() };
    let (mut g, pw) = edit_gateway(owner, store, &g, true)?;
    g.id = store.alloc_id();
    if let PasswordChange::Set(p) = &pw {
        g.set_password(Some(p));
    }
    let id = g.id;
    store.gateways.push(g);
    Some(id)
}

pub fn edit_gateway_id(owner: HWND, store: &mut Store, id: u64) -> bool {
    let Some(g) = store.gateway(id).cloned() else { return false };
    let Some((g2, pw)) = edit_gateway(owner, store, &g, false) else { return false };
    if let PasswordChange::Set(p) = &pw {
        g2.set_password(Some(p));
    }
    if let Some(e) = store.gateways.iter_mut().find(|e| e.id == id) {
        *e = g2;
    }
    true
}

pub fn delete_gateway(owner: HWND, store: &mut Store, id: u64) -> bool {
    let Some(g) = store.gateway(id).cloned() else { return false };
    let used = store.connections.iter().filter(|c| c.ssh_gateway == id).count();
    let chained = store.gateways.iter().filter(|o| o.via == id).count();
    let mut msg = tf!("Eliminare il gateway SSH «{}»?", "Delete the SSH gateway \"{}\"?", g.name);
    if used > 0 {
        msg.push_str(&tf!("\n\n{used} connessioni torneranno a collegarsi direttamente.", "\n\n{used} connections will go back to connecting directly."));
    }
    if chained > 0 {
        msg.push_str(&tf!("\n{chained} gateway smetteranno di passare da questo.", "\n{chained} gateways will stop going through this one."));
    }
    if message_box(owner, &msg, "Omnix", MB_YESNO | MB_ICONQUESTION) != IDYES {
        return false;
    }
    store.remove_gateway(id);
    true
}

/// Nuovo profilo di credenziali (editor): id del profilo creato.
pub fn new_credential(owner: HWND, store: &mut Store) -> Option<u64> {
    let c = Credential { name: t!("Nuovo profilo", "New profile").into(), ..Default::default() };
    let (mut c, pw) = edit_credential(owner, &c, true)?;
    c.id = store.alloc_id();
    if let PasswordChange::Set(p) = &pw {
        c.set_local_password(Some(p));
    }
    let id = c.id;
    store.credentials.push(c);
    Some(id)
}

/// Modifica il profilo `id`: true se è cambiato.
pub fn edit_credential_id(owner: HWND, store: &mut Store, id: u64) -> bool {
    let Some(c) = store.credential(id).cloned() else { return false };
    let Some((c2, pw)) = edit_credential(owner, &c, false) else { return false };
    match pw {
        PasswordChange::Set(p) => c2.set_local_password(Some(&p)),
        PasswordChange::Clear => c2.set_local_password(None),
        PasswordChange::Keep => {}
    }
    if c2.source == CredSource::OnePassword {
        c2.set_local_password(None);
    }
    if let Some(e) = store.credentials.iter_mut().find(|e| e.id == c2.id) {
        *e = c2;
    }
    true
}

/// Elimina il profilo `id` dopo la conferma: true se eliminato.
pub fn delete_credential(owner: HWND, store: &mut Store, id: u64) -> bool {
    delete_credentials(owner, store, &[id])
}

/// Elimina uno o più profili credenziali (una sola conferma con gli effetti di tutti).
pub fn delete_credentials(owner: HWND, store: &mut Store, ids: &[u64]) -> bool {
    let list: Vec<Credential> = ids.iter().filter_map(|id| store.credential(*id).cloned()).collect();
    if list.is_empty() {
        return false;
    }
    let has = |id: u64| list.iter().any(|c| c.id == id);
    let used = store.connections.iter().filter(|x| has(store.effective_credential(x).0)).count();
    let rules = store.rules.iter().filter(|r| has(r.credential)).count();
    let mut msg = if list.len() == 1 {
        tf!("Eliminare il profilo \"{}\"?", "Delete the profile \"{}\"?", list[0].name)
    } else {
        let mut names: Vec<String> = list.iter().take(12).map(|c| format!("- {}", c.name)).collect();
        if list.len() > 12 {
            names.push(tf!("- e altri {}", "- and {} more", list.len() - 12));
        }
        tf!("Eliminare {} profili credenziali?\n\n{}", "Delete {} credential profiles?\n\n{}", list.len(), names.join("\n"))
    };
    let one = list.len() == 1;
    if used == 1 {
        msg.push_str(if one {
            t!("\n\nÈ usato da 1 connessione, che tornerà a credenziali proprie.", "\n\nIt is used by 1 connection, which will go back to its own credentials.")
        } else {
            t!("\n\nSono usati da 1 connessione, che tornerà a credenziali proprie.", "\n\nThey are used by 1 connection, which will go back to its own credentials.")
        });
    } else if used > 1 {
        msg.push_str(&if one {
            tf!("\n\nÈ usato da {used} connessioni, che torneranno a credenziali proprie.", "\n\nIt is used by {used} connections, which will go back to their own credentials.")
        } else {
            tf!("\n\nSono usati da {used} connessioni, che torneranno a credenziali proprie.", "\n\nThey are used by {used} connections, which will go back to their own credentials.")
        });
    }
    if rules == 1 {
        msg.push_str(t!("\n1 regola smetterà di assegnare una credenziale.", "\n1 rule will stop assigning a credential."));
    } else if rules > 1 {
        msg.push_str(&tf!("\n{rules} regole smetteranno di assegnare una credenziale.", "\n{rules} rules will stop assigning a credential."));
    }
    // Accesso API delle sorgenti vCenter: senza credenziale la sincronizzazione si ferma.
    let vcs: Vec<String> = store.vcenters.iter().filter(|v| has(v.credential)).map(|v| v.name.clone()).collect();
    if !vcs.is_empty() {
        msg.push_str(&tf!(
            "\n\nATTENZIONE: è l'accesso API della sorgente «{}». Senza credenziale la sincronizzazione smetterà di funzionare finché non ne scegli un'altra (Sorgenti vCenter e Proxmox).",
            "\n\nWARNING: it is the API access of the source \"{}\". Without a credential the sync will stop working until you choose another one (vCenter and Proxmox sources).",
            vcs.join("», «")
        ));
    }
    let gws = store.gateways.iter().filter(|g| has(g.credential)).count();
    if gws > 0 {
        msg.push_str(&tf!("\n{gws} gateway SSH passeranno a utente e password propri.", "\n{gws} SSH gateways will switch to their own username and password."));
    }
    let flags = if vcs.is_empty() { MB_YESNO | MB_ICONQUESTION } else { MB_YESNO | MB_ICONWARNING };
    if message_box(owner, &msg, "Omnix", flags) != IDYES {
        return false;
    }
    for c in &list {
        store.remove_credential(c.id);
    }
    true
}

/// Suggerimento del campo Utente di un profilo 1Password (`key` = elemento «Chiave SSH»).
fn op_user_cue(key: bool) -> &'static str {
    if key {
        t!("vuoto = utente della connessione", "empty = username of the connection")
    } else {
        t!("vuoto = dall'elemento 1Password", "empty = from the 1Password item")
    }
}

/// Editor di un profilo credenziali.
pub fn edit_credential(owner: HWND, cred: &Credential, is_new: bool) -> Option<(Credential, PasswordChange)> {
    const W: i32 = 520;
    let title = if is_new { t!("Nuovo profilo credenziali", "New credential profile").to_string() } else { tf!("Profilo - {}", "Profile - {}", cred.name) };
    let mut f = Form::new(owner, &title, W, 400);
    let has_pw = !is_new && cred.local_password().is_some();

    f.section(t!("Profilo", "Profile"));
    let name = f.row_edit(t!("Nome", "Name"), ID_NAME, &cred.name, 0);
    set_cue(name, t!("es. CONTOSO admin", "e.g. CONTOSO admin"));
    // Origine: 0 = locale, 1 = 1Password con la modalità attiva, 2 = 1Password sempre con l'app.
    // La terza voce serve solo se la modalità attiva non è già l'app.
    let mut kinds = vec![t!("Locale (Windows Credential Manager)", "Local (Windows Credential Manager)").to_string(), "1Password".to_string()];
    if crate::onepass::active_mode() != OpMode::Desktop || cred.op_app() {
        kinds[1] = tf!("1Password ({})", "1Password ({})", crate::onepass::active_mode().label());
        kinds.push(t!("1Password, sempre con l'app (Windows Hello)", "1Password, always with the app (Windows Hello)").to_string());
    }
    let kind0 = match cred.source {
        CredSource::Local => 0,
        CredSource::OnePassword if cred.op_app() && kinds.len() > 2 => 2,
        CredSource::OnePassword => 1,
    };
    f.row_combo_s(t!("Origine", "Source"), ID_KIND, &kinds, kind0);
    {
        use crate::gfx::glyph;
        f.set_combo_icons(ID_KIND, vec![Some(glyph::KEY), Some(glyph::ONEPASSWORD), Some(glyph::ONEPASSWORD)]);
    }
    f.section("Account");
    let u = f.row_edit(t!("Utente", "Username"), ID_USER, &cred.username, 0);
    set_cue(u, if cred.source == CredSource::OnePassword { op_user_cue(cred.is_ssh_key()) } else { t!("utente", "username") });
    let d = f.row_edit(t!("Dominio", "Domain"), ID_DOMAIN, &cred.domain, 0);
    set_cue(d, t!("es. CONTOSO (facoltativo)", "e.g. CONTOSO (optional)"));
    let y0 = f.y();
    let g_local = f.begin_group();
    let pw = f.row_edit("Password", ID_PASS, "", ES_PASSWORD as u32);
    set_cue(pw, if has_pw { t!("•••••• salvata (vuoto = invariata)", "•••••• saved (empty = unchanged)") } else { "password" });
    f.end_group();
    let y1 = f.y();
    f.set_y(y0);
    let g_op = f.begin_group();
    let op = f.row_edit_button(t!("Elemento", "Item"), ID_OPITEM, &cred.op_label, ID_OPBROWSE);
    send(op, EM_SETREADONLY, 1, 0);
    set_cue(op, t!("scegli con … (vault ed elemento)", "choose with … (vault and item)"));
    f.end_group();
    f.set_y(y1.max(f.y()));
    f.button_bar(&[(ID_TEST, t!("Verifica", "Test"), 100)]);
    f.buttons(t!("Salva", "Save"), W);
    f.fit_height(W);
    let show = move |f: &Form, op: bool| {
        f.show_group(g_local, !op);
        f.show_group(g_op, op);
    };
    show(&f, cred.source == CredSource::OnePassword);

    let op_sel = Rc::new(RefCell::new((cred.op_ref.clone(), cred.op_label.clone(), cred.op_public_key.clone())));
    let op2 = op_sel.clone();
    let base = cred.clone();
    let build = move |f: &Form, op: &(String, String, String)| -> Credential {
        let mut c = base.clone();
        c.name = f.text(ID_NAME).trim().to_string();
        c.source = if f.combo_sel(ID_KIND) >= 1 { CredSource::OnePassword } else { CredSource::Local };
        c.username = f.text(ID_USER).trim().to_string();
        c.domain = f.text(ID_DOMAIN).trim().to_string();
        c.op_ref = op.0.clone();
        c.op_label = op.1.clone();
        c.op_public_key = op.2.clone();
        c.op_access = (f.combo_sel(ID_KIND) == 2).then_some(OpMode::Desktop);
        c
    };
    let access = |f: &Form| if f.combo_sel(ID_KIND) == 2 { OpMode::Desktop } else { crate::onepass::active_mode() };
    let build2 = build.clone();
    f.set_command(Box::new(move |f: &Form, id, code| match id {
        ID_KIND if code == CBN_SELCHANGE => {
            let op = f.combo_sel(ID_KIND) >= 1;
            show(f, op);
            set_cue(f.item(ID_USER), if op { op_user_cue(!op2.borrow().2.is_empty()) } else { t!("utente", "username") });
        }
        ID_OPBROWSE => {
            // Il selettore parte dal vault dell'elemento attuale (op://vault/elemento).
            let cur = op2.borrow().0.trim().trim_start_matches("op://").split('/').next().unwrap_or("").to_string();
            let vault = (!cur.is_empty()).then_some(cur.as_str());
            let pick = crate::onepass::with_access(access(f), || crate::opdlg::pick_item(f.hwnd, None, None, vault, false));
            if let Some(Some(link)) = pick {
                let (r, l) = (link.reference(), link.label());
                set_text(f.item(ID_OPITEM), &l);
                set_cue(f.item(ID_USER), op_user_cue(link.is_ssh_key()));
                *op2.borrow_mut() = (r, l, link.public_key);
            }
        }
        ID_TEST => {
            let c = build2(f, &op2.borrow());
            if c.is_ssh_key() {
                // Nessuna password da leggere: si controlla che l'agent offra la chiave.
                let state = with_wait_cursor(|| crate::sshagent::key_state(&c.op_public_key));
                let (text, icon) = match (state.problem(), state) {
                    (Some(p), _) => (p, MB_ICONWARNING),
                    (None, crate::sshagent::KeyState::Ready) => (t!("L'agent SSH di 1Password è attivo e offre questa chiave.", "The 1Password SSH agent is running and offers this key."), MB_ICONINFORMATION),
                    _ => (t!("L'agent SSH non ha risposto in tempo: sblocca 1Password e riprova.", "The SSH agent did not answer in time: unlock 1Password and try again."), MB_ICONWARNING),
                };
                message_box(f.hwnd, text, t!("Verifica credenziali", "Test credentials"), icon);
                return;
            }
            let typed = f.text(ID_PASS);
            let res = if c.source == CredSource::Local && !typed.is_empty() {
                Ok(crate::creds::Resolved { username: c.username.clone(), domain: c.domain.clone(), password: Some(typed) })
            } else {
                with_wait_cursor(|| c.resolve(true))
            };
            match res {
                Ok(r) => {
                    let user = if r.domain.is_empty() { r.username.clone() } else { format!("{}\\{}", r.domain, r.username) };
                    let pw = match &r.password {
                        Some(p) if !p.is_empty() => tf!("password disponibile ({} caratteri)", "password available ({} characters)", p.chars().count()),
                        _ => t!("nessuna password salvata", "no saved password").to_string(),
                    };
                    message_box(f.hwnd, &tf!("Utente: {}\n{}", "Username: {}\n{}", if user.is_empty() { "-".into() } else { user }, pw), t!("Verifica credenziali", "Test credentials"), MB_ICONINFORMATION);
                }
                Err(e) => {
                    message_box(f.hwnd, &e, t!("Verifica credenziali", "Test credentials"), MB_ICONWARNING);
                }
            }
        }
        IDOK_ => {
            if f.text(ID_NAME).trim().is_empty() {
                message_box(f.hwnd, t!("Dai un nome al profilo.", "Give the profile a name."), "Omnix", MB_ICONWARNING);
                return;
            }
            if f.combo_sel(ID_KIND) >= 1 && op2.borrow().0.is_empty() {
                message_box(f.hwnd, t!("Scegli l'elemento di 1Password con il pulsante \"…\".", "Choose the 1Password item with the \"…\" button."), "Omnix", MB_ICONWARNING);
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
    let c = build(&f, &op_sel.borrow());
    let typed = f.text(ID_PASS);
    let change = if c.source == CredSource::OnePassword {
        PasswordChange::Clear
    } else if !typed.is_empty() {
        PasswordChange::Set(typed)
    } else {
        PasswordChange::Keep
    };
    Some((c, change))
}

pub fn with_wait_cursor<T>(f: impl FnOnce() -> T) -> T {
    unsafe {
        let old = SetCursor(Some(LoadCursorW(None, IDC_WAIT).unwrap()));
        let r = f();
        SetCursor(Some(old));
        r
    }
}

// ------------------------------------------------------------------ vCenter

pub enum VcAction {
    None,
    Sync(u64),
}

/// Elenco delle sorgenti vCenter. Restituisce (modificato, azione richiesta).
pub fn manage_vcenters(owner: HWND, store: &mut Store) -> (bool, VcAction) {
    let mut changed = false;
    let mut sel: Option<usize> = None;
    loop {
        let list = store.vcenters.clone();
        let items: Vec<String> = list
            .iter()
            .map(|v| {
                let last = if v.last_sync.is_empty() { t!("mai sincronizzato", "never synced").to_string() } else { format!("{}: {}", v.last_sync, v.last_result) };
                format!("{}\t{}  ·  {}  ·  {}", v.name, v.kind.label(), v.url, last)
            })
            .collect();
        const W: i32 = 640;
        let mut f = Form::new(owner, t!("Sorgenti vCenter e Proxmox", "vCenter and Proxmox sources"), W, 360);
        f.section(t!("Sorgenti configurate", "Configured sources"));
        f.row_list(ID_LIST, 170);
        f.list_set(ID_LIST, &items, sel.or(if items.is_empty() { None } else { Some(0) }));
        let new_kind = Rc::new(std::cell::Cell::new(SourceKind::Vmware));
        let k2 = new_kind.clone();
        f.button_bar(&[(ID_NEW, t!("Aggiungi…", "Add…"), 100), (ID_EDIT, t!("Modifica…", "Edit…"), 100), (ID_DEL, t!("Elimina", "Delete"), 100), (ID_SYNC, t!("Sincronizza ora", "Sync now"), 130)]);
        f.buttons_close(ID_CLOSE, W);
        f.fit_height(W);
        let action = Rc::new(RefCell::new((0, None::<usize>)));
        let a2 = action.clone();
        f.set_command(Box::new(move |f: &Form, id, code| {
            let s = f.list_sel(ID_LIST);
            match id {
                _ if (id == ID_LIST && code == LBN_DBLCLK) || (id == IDOK_ && s.is_some()) => {
                    // Doppio clic o Invio sull'elenco: modifica.
                    *a2.borrow_mut() = (ID_EDIT, s);
                    f.close(IDOK_);
                }
                ID_NEW | ID_EDIT | ID_DEL | ID_SYNC => {
                    if id == ID_NEW {
                        match pick_kind(f.hwnd) {
                            Some(k) => k2.set(k),
                            None => return,
                        }
                    }
                    *a2.borrow_mut() = (id, s);
                    f.close(IDOK_);
                }
                ID_CLOSE | IDCANCEL_ => f.close(IDCANCEL_),
                _ => {}
            }
        }));
        let lb = f.item(ID_LIST);
        if f.run_modal(owner, lb) != IDOK_ {
            return (changed, VcAction::None);
        }
        let (act, s) = *action.borrow();
        sel = s;
        match act {
            ID_NEW => {
                if let Some(mut v) = edit_vcenter(owner, store, &VcenterSource::new_of(new_kind.get()), true) {
                    v.id = store.alloc_id();
                    let id = v.id;
                    store.vcenters.push(v);
                    changed = true;
                    if message_box(owner, t!("Sincronizzare adesso questa sorgente?", "Sync this source now?"), "Omnix", MB_YESNO | MB_ICONQUESTION) == IDYES {
                        return (changed, VcAction::Sync(id));
                    }
                }
            }
            ID_EDIT => {
                if let Some(v) = s.and_then(|i| list.get(i)) {
                    if let Some(v2) = edit_vcenter(owner, store, v, false) {
                        if let Some(e) = store.vcenters.iter_mut().find(|e| e.id == v2.id) {
                            *e = v2;
                        }
                        changed = true;
                    }
                }
            }
            ID_DEL => {
                if let Some(v) = s.and_then(|i| list.get(i)) {
                    let prefix = format!("vc:{}:", v.id);
                    let n = store.connections.iter().filter(|c| c.source.starts_with(&prefix)).count();
                    let r = message_box(
                        owner,
                        &tf!(
                            "Eliminare la sorgente \"{}\"?\n\nSì = elimina anche le {n} connessioni importate\nNo = mantieni le connessioni (diventano manuali)",
                            "Delete the source \"{}\"?\n\nYes = also delete the {n} imported connections\nNo = keep the connections (they become manual)",
                            v.name
                        ),
                        "Omnix",
                        MB_YESNOCANCEL | MB_ICONQUESTION,
                    );
                    if r == IDYES || r == IDNO {
                        let ids: Vec<u64> = store.connections.iter().filter(|c| c.source.starts_with(&prefix)).map(|c| c.id).collect();
                        for id in ids {
                            if r == IDYES {
                                store.remove(id);
                            } else if let Some(c) = store.connections.iter_mut().find(|c| c.id == id) {
                                c.source.clear();
                            }
                        }
                        store.vcenters.retain(|x| x.id != v.id);
                        sel = None;
                        changed = true;
                    }
                }
            }
            ID_SYNC => {
                if let Some(v) = s.and_then(|i| list.get(i)) {
                    return (changed, VcAction::Sync(v.id));
                }
            }
            _ => return (changed, VcAction::None),
        }
    }
}

/// Menu per scegliere il tipo della nuova sorgente.
fn pick_kind(owner: HWND) -> Option<SourceKind> {
    use crate::gfx::glyph;
    let items = vec![
        crate::menu::Item::new(1, t!("vCenter o host ESXi", "vCenter or ESXi host"), true, false).with_glyph(glyph::VMWARE),
        crate::menu::Item::new(2, "Proxmox VE", true, false).with_glyph(glyph::PROXMOX),
    ];
    let mut pt = windows::Win32::Foundation::POINT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt);
    }
    crate::menu::popup(owner, items, pt.x, pt.y, 200.0).map(|i| if i == 2 { SourceKind::Proxmox } else { SourceKind::Vmware })
}

pub fn edit_vcenter(owner: HWND, store: &Store, src: &VcenterSource, is_new: bool) -> Option<VcenterSource> {
    const W: i32 = 560;
    let title = if is_new { tf!("Aggiungi {}", "Add {}", src.kind.label()) } else { format!("{} - {}", src.kind.label(), src.name) };
    let kind = src.kind;
    let pve = kind == SourceKind::Proxmox;
    let mut f = Form::new(owner, &title, W, 600);
    let (cnames, cids) = cred_choices(store, t!("(scegli un profilo)", "(choose a profile)"));

    f.section(t!("Connessione", "Connection"));
    let name = f.row_edit(t!("Nome", "Name"), ID_NAME, &src.name, 0);
    let url = f.row_edit(t!("Indirizzo", "Address"), ID_URL, &src.url, 0);
    set_cue(
        url,
        if pve { t!("es. pve.contoso.local (porta 8006 se non indicata)", "e.g. pve.contoso.local (port 8006 if not given)") } else { t!("es. vcenter.contoso.local", "e.g. vcenter.contoso.local") },
    );
    f.row_combo_s(t!("Credenziale", "Credential"), ID_VCCRED, &cnames, index_of(&cids, src.credential));
    f.set_combo_icons(ID_VCCRED, cred_icons(store, &cids));
    f.row_check(t!("Ignora errori del certificato (self-signed)", "Ignore certificate errors (self-signed)"), ID_IGNCERT, src.ignore_cert);
    if pve {
        f.note_line(t!(
            "Profilo: utente e realm (es. root e pam nel campo Dominio), oppure un token API: utente «omnix@pve!token» e il segreto come password.",
            "Profile: user and realm (e.g. root, with pam in the Domain field), or an API token: username \"omnix@pve!token\" and the secret as password."
        ));
    }

    f.section(t!("Importazione", "Import"));
    let groups: Vec<String> = GroupBy::ALL.iter().map(|g| g.label_for(kind).to_string()).collect();
    f.row_combo_s(t!("Raggruppa per", "Group by"), ID_GROUPBY, &groups, GroupBy::ALL.iter().position(|g| *g == src.group_by).unwrap_or(0));
    let attrs = f.row_edit_button(t!("Attributi", "Attributes"), ID_ATTRS, &src.group_attrs.join(", "), ID_ATTRBTN);
    set_cue(attrs, if pve { t!("uno per livello, es. pool, node", "one per level, e.g. pool, node") } else { t!("uno per livello, es. company, business unit", "one per level, e.g. company, business unit") });
    let missing: Vec<String> = MissingAttr::ALL.iter().map(|m| m.label_for(kind).to_string()).collect();
    f.row_combo_s(t!("Se l'attributo manca", "If the attribute is missing"), ID_MISSING, &missing, MissingAttr::ALL.iter().position(|m| *m == src.missing_attr).unwrap_or(0));
    let root = f.row_edit(t!("Cartella radice", "Root folder"), ID_ROOT, &src.root, 0);
    set_cue(root, t!("vuoto = nome della sorgente", "empty = source name"));
    f.row_check(t!("Includi le VM spente", "Include powered-off VMs"), ID_INCLOFF, src.include_powered_off);
    f.row_check(t!("Nascondi le VM spente nel pannello", "Hide powered-off VMs in the panel"), ID_HIDEOFF, src.hide_powered_off);
    f.row_check(t!("Nascondile anche dalla ricerca e da Ctrl+K", "Hide them from search and Ctrl+K too"), ID_HIDEOFFS, src.hide_powered_off_search);
    f.row_check(t!("Connetti per indirizzo IP invece che per nome DNS", "Connect by IP address instead of DNS name"), ID_USEIP, src.use_ip);
    f.row_check(t!("Importa le annotazioni come note (rischio password)", "Import annotations as notes (password risk)"), ID_NOTES, src.import_notes);
    f.row_check(t!("Sincronizza all'avvio di Omnix", "Sync when Omnix starts"), ID_ONSTART, src.sync_on_start);

    f.section(t!("Custom attribute", "Custom attributes"));
    f.row_button_note(
        ID_ATTRVIEW,
        t!("Attributi mostrati…", "Shown attributes…"),
        170.0,
        t!(
            "Icona, etichetta e ordine degli attributi nel tooltip delle schede e nella Dashboard. Quelli sensibili non vengono salvati.",
            "Icon, label and order of the attributes in the tab tooltip and in the Dashboard. Sensitive ones are not saved."
        ),
    );

    f.section(t!("Credenziali delle VM", "VM credentials"));
    f.note_line(t!(
        "Le credenziali delle connessioni si assegnano con Impostazioni › Regole…, anche in base agli attributi della sorgente.",
        "Connection credentials are assigned with Settings › Rules…, also based on the source attributes."
    ));
    f.buttons(t!("Salva", "Save"), W);
    f.fit_height(W);
    apply_groupby(&f);
    apply_hideoff(&f);

    let all_creds = store.credentials.clone();
    let cids2 = cids.clone();
    let base = src.clone();
    // Attributi: quelli configurati più quelli presenti nelle VM già importate.
    let prefix = format!("vc:{}:", src.id);
    let found = crate::vcenter::attr_names(store.connections.iter().filter(|c| c.source.starts_with(&prefix)).filter_map(|c| c.vm.as_ref()).map(|v| &v.fields));
    let mut start = src.clone();
    start.merge_attrs(&found);
    let attrs = Rc::new(RefCell::new(start.attrs));
    let attrs2 = attrs.clone();
    // Copie per il controllo della cartella radice (il gestore dei comandi è 'static).
    let (others, probe_src) = (store.vcenters.clone(), src.clone());
    f.set_command(Box::new(move |f: &Form, id, code| match id {
        ID_ATTRVIEW => edit_attr_views(f.hwnd, &attrs2, &found),
        ID_GROUPBY if code == 1 => apply_groupby(f),
        ID_INCLOFF | ID_HIDEOFF => apply_hideoff(f),
        ID_ATTRBTN => pick_attribute(f, &base, &all_creds, &cids2),
        IDOK_ => {
            if f.text(ID_URL).trim().is_empty() {
                message_box(f.hwnd, t!("Specifica l'indirizzo del server.", "Enter the server address."), "Omnix", MB_ICONWARNING);
                return;
            }
            if GroupBy::from_index(f.combo_sel(ID_GROUPBY)) == GroupBy::Attribute && parse_attr_list(&f.text(ID_ATTRS)).is_empty() {
                message_box(
                    f.hwnd,
                    t!(
                        "Indica almeno un attributo per il raggruppamento (pulsante … per sceglierli).",
                        "Enter at least one attribute for grouping (… button to choose them)."
                    ),
                    "Omnix",
                    MB_ICONWARNING,
                );
                return;
            }
            let mut probe = probe_src.clone();
            probe.name = f.text(ID_NAME).trim().to_string();
            probe.root = f.text(ID_ROOT).trim().to_string();
            let root = probe.root_folder();
            if let Some(other) = crate::vcenter::root_taken(&others, probe.id, &root) {
                message_box(
                    f.hwnd,
                    &tf!(
                        "La cartella radice \"{root}\" è già usata da \"{}\". Ogni sorgente deve avere la sua: cambia il nome o la cartella radice.",
                        "The root folder \"{root}\" is already used by \"{}\". Each source needs its own: change the name or the root folder.",
                        other.name
                    ),
                    "Omnix",
                    MB_ICONWARNING,
                );
                return;
            }
            if f.combo_sel(ID_VCCRED) == 0 {
                message_box(
                    f.hwnd,
                    t!(
                        "Scegli il profilo di credenziali per accedere al server (crealo da Impostazioni › Credenziali).",
                        "Choose the credential profile used to access the server (create it in Settings › Credentials)."
                    ),
                    "Omnix",
                    MB_ICONWARNING,
                );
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
    let mut v = src.clone();
    v.name = f.text(ID_NAME).trim().to_string();
    if v.name.is_empty() {
        v.name = kind.label().into();
    }
    v.url = f.text(ID_URL).trim().to_string();
    v.credential = cids[f.combo_sel(ID_VCCRED)];
    v.ignore_cert = f.checked(ID_IGNCERT);
    v.group_by = GroupBy::from_index(f.combo_sel(ID_GROUPBY));
    v.group_attrs = parse_attr_list(&f.text(ID_ATTRS));
    v.missing_attr = MissingAttr::ALL[f.combo_sel(ID_MISSING).min(1)];
    v.root = f.text(ID_ROOT).trim().to_string();
    v.include_powered_off = f.checked(ID_INCLOFF);
    v.hide_powered_off = f.checked(ID_HIDEOFF);
    v.hide_powered_off_search = f.checked(ID_HIDEOFFS);
    v.use_ip = f.checked(ID_USEIP);
    v.import_notes = f.checked(ID_NOTES);
    v.sync_on_start = f.checked(ID_ONSTART);
    v.attrs = attrs.borrow().clone();
    Some(v)
}

/// Riga dell'elenco degli attributi.
fn attr_line(a: &AttrView) -> String {
    let icon = crate::look::ATTR_ICONS.iter().find(|i| i.key == a.icon).map(|i| i.label()).unwrap_or("");
    let state = if a.sensitive {
        t!("sensibile, non salvato", "sensitive, not saved")
    } else if a.show {
        t!("mostrato", "shown")
    } else {
        t!("nascosto", "hidden")
    };
    format!("{}   ·   {}   ·   {icon}   ·   {state}", a.display_label(), a.name)
}

/// Elenco degli attributi della sorgente: ordine, icona, etichetta, visibilità.
fn edit_attr_views(owner: HWND, attrs: &Rc<RefCell<Vec<AttrView>>>, found: &std::collections::BTreeMap<String, usize>) {
    const W: i32 = 680;
    let list = Rc::new(RefCell::new(attrs.borrow().clone()));
    let lines = |l: &[AttrView]| -> Vec<String> { l.iter().map(attr_line).collect() };
    let mut f = Form::new(owner, t!("Attributi mostrati", "Shown attributes"), W, 520);
    f.paragraph(
        t!(
            "Come compaiono gli attributi delle VM nel tooltip delle schede e nella Dashboard, in questo ordine. L'elenco si completa da solo a ogni sincronizzazione: gli attributi nuovi ricevono un'icona in base al nome, e quelli con nomi come note o password partono come sensibili (il valore non viene salvato in Omnix).",
            "How the VM attributes appear in the tab tooltip and in the Dashboard, in this order. The list fills in by itself at every sync: new attributes get an icon based on their name, and those named like note or password start as sensitive (the value is not saved in Omnix)."
        ),
        Some((crate::gfx::glyph::LIST, crate::theme::pal().accent)),
    );
    f.row_list(ID_AV_LIST, 300);
    let first = lines(&list.borrow());
    f.list_set(ID_AV_LIST, &first, if first.is_empty() { None } else { Some(0) });
    f.button_bar(&[
        (ID_AV_EDIT, t!("Modifica…", "Edit…"), 110),
        (ID_AV_UP, t!("Su", "Up"), 64),
        (ID_AV_DOWN, t!("Giù", "Down"), 64),
        (ID_AV_RESET, t!("Ripristina i valori iniziali", "Restore the defaults"), 210),
    ]);
    f.buttons("OK", W);
    f.fit_height(W);
    let l2 = list.clone();
    let found = found.clone();
    f.set_command(Box::new(move |f: &Form, id, code| {
        let sel = f.list_sel(ID_AV_LIST);
        let refresh = |f: &Form, l: &[AttrView], sel: Option<usize>| f.list_set(ID_AV_LIST, &lines(l), sel);
        match id {
            _ if id == ID_AV_EDIT || (id == ID_AV_LIST && code == LBN_DBLCLK) => {
                let Some(i) = sel else { return };
                let cur = l2.borrow()[i].clone();
                if let Some(a) = edit_attr_view(f.hwnd, &cur) {
                    l2.borrow_mut()[i] = a;
                    refresh(f, &l2.borrow(), Some(i));
                }
            }
            ID_AV_UP | ID_AV_DOWN => {
                let Some(i) = sel else { return };
                let n = l2.borrow().len();
                let j = if id == ID_AV_UP { i.checked_sub(1) } else { (i + 1 < n).then_some(i + 1) };
                if let Some(j) = j {
                    l2.borrow_mut().swap(i, j);
                    refresh(f, &l2.borrow(), Some(j));
                }
            }
            ID_AV_RESET => {
                let q = t!(
                    "Rimettere icone, etichette, ordine e visibilità come li sceglie Omnix in base ai nomi degli attributi?",
                    "Reset icons, labels, order and visibility to what Omnix picks from the attribute names?"
                );
                if message_box(f.hwnd, q, "Omnix", MB_YESNO | MB_ICONQUESTION) != IDYES {
                    return;
                }
                let mut names = found.clone();
                for a in l2.borrow().iter() {
                    names.entry(a.name.clone()).or_insert(0);
                }
                let mut fresh = VcenterSource::default();
                fresh.merge_attrs(&names);
                *l2.borrow_mut() = fresh.attrs;
                let n = l2.borrow().len();
                refresh(f, &l2.borrow(), if n == 0 { None } else { Some(0) });
            }
            IDOK_ => f.close(IDOK_),
            IDCANCEL_ => f.close(IDCANCEL_),
            _ => {}
        }
    }));
    let lb = f.item(ID_AV_LIST);
    if f.run_modal(owner, lb) == IDOK_ {
        *attrs.borrow_mut() = list.borrow().clone();
    }
}

/// Un attributo: etichetta, icona, mostrato, sensibile.
fn edit_attr_view(owner: HWND, a: &AttrView) -> Option<AttrView> {
    const W: i32 = 560;
    let mut f = Form::new(owner, &tf!("Attributo «{}»", "Attribute \"{}\"", a.name), W, 400);
    let auto = AttrView { label: String::new(), ..a.clone() }.display_label();
    let label = f.row_edit(t!("Etichetta", "Label"), ID_AV_LABEL, &a.label, 0);
    set_cue(label, &tf!("vuota = {auto}", "empty = {auto}"));
    let icons = crate::look::ATTR_ICONS;
    let names: Vec<String> = icons.iter().map(|i| i.label().to_string()).collect();
    f.row_combo_s(t!("Icona", "Icon"), ID_AV_ICON, &names, icons.iter().position(|i| i.key == a.icon).unwrap_or(0));
    f.set_combo_icons(ID_AV_ICON, icons.iter().map(|i| Some(i.glyph)).collect());
    f.row_check(t!("Mostra nel tooltip delle schede e nella Dashboard", "Show in the tab tooltip and in the Dashboard"), ID_AV_SHOW, a.show && !a.sensitive);
    f.row_check(t!("Sensibile: non salvare il valore in Omnix", "Sensitive: do not save the value in Omnix"), ID_AV_SENS, a.sensitive);
    f.note_line(t!(
        "Per gli attributi che possono contenere password. Vale dalla prossima sincronizzazione; non si può usare nelle regole.",
        "For attributes that may contain passwords. Applies from the next sync; it cannot be used in rules."
    ));
    f.buttons("OK", W);
    f.fit_height(W);
    let apply = |f: &Form| f.enable(ID_AV_SHOW, !f.checked(ID_AV_SENS));
    apply(&f);
    f.set_command(Box::new(move |f: &Form, id, _| match id {
        ID_AV_SENS => apply(f),
        IDOK_ => f.close(IDOK_),
        IDCANCEL_ => f.close(IDCANCEL_),
        _ => {}
    }));
    if f.run_modal(owner, label) != IDOK_ {
        return None;
    }
    let sensitive = f.checked(ID_AV_SENS);
    Some(AttrView {
        name: a.name.clone(),
        label: f.text(ID_AV_LABEL).trim().to_string(),
        icon: icons.get(f.combo_sel(ID_AV_ICON)).map(|i| i.key.to_string()).unwrap_or_else(|| "note".into()),
        show: !sensitive && f.checked(ID_AV_SHOW),
        sensitive,
    })
}

/// "Nascondi" ha senso solo se le VM spente si importano; "anche dalla ricerca" solo se si nascondono.
fn apply_hideoff(f: &Form) {
    let incl = f.checked(ID_INCLOFF);
    f.enable(ID_HIDEOFF, incl);
    f.enable(ID_HIDEOFFS, incl && f.checked(ID_HIDEOFF));
}

/// Attributi e "se manca" hanno senso solo con il raggruppamento per custom attribute.
fn apply_groupby(f: &Form) {
    let on = GroupBy::from_index(f.combo_sel(ID_GROUPBY)) == GroupBy::Attribute;
    for id in [ID_ATTRS, ID_ATTRBTN, ID_MISSING] {
        f.enable(id, on);
    }
}

/// Legge dal vCenter i custom attribute definiti e aggiunge/toglie quello scelto dall'elenco.
fn pick_attribute(f: &Form, base: &VcenterSource, creds: &[Credential], cids: &[u64]) {
    let mut src = base.clone();
    src.url = f.text(ID_URL).trim().to_string();
    src.ignore_cert = f.checked(ID_IGNCERT);
    let cred_id = cids.get(f.combo_sel(ID_VCCRED)).copied().unwrap_or(0);
    // Gli attributi di Proxmox sono fissi: non serve collegarsi.
    let pve = src.kind == SourceKind::Proxmox;
    let no_cred = Credential::default();
    let Some(cred) = creds.iter().find(|c| c.id == cred_id).or(pve.then_some(&no_cred)) else {
        message_box(f.hwnd, t!("Scegli prima indirizzo e credenziale del vCenter: gli attributi vengono letti da lì.", "First choose the vCenter address and credential: the attributes are read from there."), "Omnix", MB_ICONINFORMATION);
        return;
    };
    if src.url.is_empty() && !pve {
        message_box(f.hwnd, t!("Specifica prima l'indirizzo del vCenter.", "First enter the vCenter address."), "Omnix", MB_ICONINFORMATION);
        return;
    }
    let names = match with_wait_cursor(|| crate::vcenter::list_attributes(&src, cred)) {
        Ok(n) if n.is_empty() => {
            message_box(f.hwnd, t!("Questo vCenter non ha custom attribute definiti: usa il raggruppamento per cartelle vCenter.", "This vCenter has no custom attributes defined: group by vCenter folders instead."), "Omnix", MB_ICONINFORMATION);
            return;
        }
        Ok(n) => n,
        Err(e) => {
            message_box(f.hwnd, &tf!("Impossibile leggere gli attributi dal vCenter:\n{e}", "Unable to read the attributes from vCenter:\n{e}"), "Omnix", MB_ICONWARNING);
            return;
        }
    };
    let mut current = parse_attr_list(&f.text(ID_ATTRS));
    let items: Vec<crate::menu::Item> = names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let pos = current.iter().position(|c| c.eq_ignore_ascii_case(n));
            let hint = pos.map(|p| tf!("\tlivello {}", "\tlevel {}", p + 1)).unwrap_or_default();
            crate::menu::Item::new(i as u16 + 1, &format!("{n}{hint}"), true, pos.is_some())
        })
        .collect();
    let mut pt = windows::Win32::Foundation::POINT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt);
    }
    let Some(sel) = crate::menu::popup(f.hwnd, items, pt.x, pt.y, 260.0) else { return };
    let name = names[sel as usize - 1].clone();
    // Clic su un attributo già presente: lo si toglie; altrimenti si aggiunge come livello successivo.
    if let Some(p) = current.iter().position(|c| c.eq_ignore_ascii_case(&name)) {
        current.remove(p);
    } else {
        current.push(name);
    }
    set_text(f.item(ID_ATTRS), &current.join(", "));
}
