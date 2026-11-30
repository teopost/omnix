//! Finestre di impostazione: gestione credenziali (locali / 1Password) e sorgenti vCenter.

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::creds::{op_list_items, CredSource, Credential};
use crate::dialogs::PasswordChange;
use crate::form::*;
use crate::store::Store;
use crate::util::*;
use crate::vcenter::{parse_attr_list, GroupBy, MissingAttr, VcenterSource};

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
const ID_SEARCH: i32 = 218;

const ID_URL: i32 = 230;
const ID_VCCRED: i32 = 231;
const ID_IGNCERT: i32 = 232;
const ID_GROUPBY: i32 = 233;
const ID_ROOT: i32 = 234;
const ID_INCLOFF: i32 = 235;
const ID_USEIP: i32 = 236;
const ID_NOTES: i32 = 237;
const ID_ONSTART: i32 = 238;
const ID_ATTRS: i32 = 241;
const ID_ATTRBTN: i32 = 242;
const ID_MISSING: i32 = 243;

fn set_cue(h: HWND, text: &str) {
    let t = w(text);
    send(h, EM_SETCUEBANNER, 1, t.0.as_ptr() as isize);
}

/// Voci combo "credenziale" e ids corrispondenti (indice 0 = nessuna).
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
                let c = Credential { name: t!("Nuovo profilo", "New profile").into(), ..Default::default() };
                if let Some((mut c, pw)) = edit_credential(owner, &c, true) {
                    c.id = store.alloc_id();
                    if let PasswordChange::Set(p) = &pw {
                        c.set_local_password(Some(p));
                    }
                    store.credentials.push(c);
                    changed = true;
                }
            }
            ID_EDIT => {
                if let Some(c) = s.and_then(|i| list.get(i)) {
                    if let Some((c2, pw)) = edit_credential(owner, c, false) {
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
                        changed = true;
                    }
                }
            }
            ID_DEL => {
                if let Some(c) = s.and_then(|i| list.get(i)) {
                    let used = store.connections.iter().filter(|x| store.effective_credential(x).0 == c.id).count();
                    let rules = store.rules.iter().filter(|r| r.credential == c.id).count();
                    let mut msg = tf!("Eliminare il profilo \"{}\"?", "Delete the profile \"{}\"?", c.name);
                    if used == 1 {
                        msg.push_str(t!("\n\nÈ usato da 1 connessione, che tornerà a credenziali proprie.", "\n\nIt is used by 1 connection, which will go back to its own credentials."));
                    } else if used > 1 {
                        msg.push_str(&tf!("\n\nÈ usato da {used} connessioni, che torneranno a credenziali proprie.", "\n\nIt is used by {used} connections, which will go back to their own credentials."));
                    }
                    if rules == 1 {
                        msg.push_str(t!("\n1 regola smetterà di assegnare una credenziale.", "\n1 rule will stop assigning a credential."));
                    } else if rules > 1 {
                        msg.push_str(&tf!("\n{rules} regole smetteranno di assegnare una credenziale.", "\n{rules} rules will stop assigning a credential."));
                    }
                    if message_box(owner, &msg, "Omnix", MB_YESNO | MB_ICONQUESTION) == IDYES {
                        store.remove_credential(c.id);
                        sel = None;
                        changed = true;
                    }
                }
            }
            _ => return changed,
        }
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
    f.row_combo(t!("Origine", "Source"), ID_KIND, &[t!("Locale (Windows Credential Manager)", "Local (Windows Credential Manager)"), "1Password"], if cred.source == CredSource::OnePassword { 1 } else { 0 }, false);
    f.section("Account");
    let u = f.row_edit(t!("Utente", "Username"), ID_USER, &cred.username, 0);
    set_cue(u, if cred.source == CredSource::OnePassword { t!("vuoto = dall'elemento 1Password", "empty = from the 1Password item") } else { t!("utente", "username") });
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
    set_cue(op, t!("scegli con … dall'elenco di 1Password", "choose with … from the 1Password list"));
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

    let op_sel = Rc::new(RefCell::new((cred.op_ref.clone(), cred.op_label.clone())));
    let op2 = op_sel.clone();
    let base = cred.clone();
    let build = move |f: &Form, op: &(String, String)| -> Credential {
        let mut c = base.clone();
        c.name = f.text(ID_NAME).trim().to_string();
        c.source = if f.combo_sel(ID_KIND) == 1 { CredSource::OnePassword } else { CredSource::Local };
        c.username = f.text(ID_USER).trim().to_string();
        c.domain = f.text(ID_DOMAIN).trim().to_string();
        c.op_ref = op.0.clone();
        c.op_label = op.1.clone();
        c
    };
    let build2 = build.clone();
    f.set_command(Box::new(move |f: &Form, id, code| match id {
        ID_KIND if code == CBN_SELCHANGE => {
            let op = f.combo_sel(ID_KIND) == 1;
            show(f, op);
            set_cue(f.item(ID_USER), if op { t!("vuoto = dall'elemento 1Password", "empty = from the 1Password item") } else { t!("utente", "username") });
        }
        ID_OPBROWSE => {
            if let Some((r, l)) = pick_op_item(f.hwnd) {
                set_text(f.item(ID_OPITEM), &l);
                *op2.borrow_mut() = (r, l);
            }
        }
        ID_TEST => {
            let c = build2(f, &op2.borrow());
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
            if f.combo_sel(ID_KIND) == 1 && op2.borrow().0.is_empty() {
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

fn with_wait_cursor<T>(f: impl FnOnce() -> T) -> T {
    unsafe {
        let old = SetCursor(Some(LoadCursorW(None, IDC_WAIT).unwrap()));
        let r = f();
        SetCursor(Some(old));
        r
    }
}

/// Selettore di un elemento 1Password (elenco filtrabile).
pub fn pick_op_item(owner: HWND) -> Option<(String, String)> {
    let items = match with_wait_cursor(op_list_items) {
        Ok(i) => i,
        Err(e) => {
            message_box(
                owner,
                &tf!(
                    "{e}\n\nVerifica che l'app 1Password sia aperta e che in Impostazioni › Sviluppatore sia attiva l'integrazione con la CLI.",
                    "{e}\n\nMake sure the 1Password app is open and that CLI integration is turned on in Settings › Developer."
                ),
                "1Password",
                MB_ICONWARNING,
            );
            return None;
        }
    };
    let items = Rc::new(items);
    let label = |i: &crate::creds::OpItem| if i.username.is_empty() { i.label.clone() } else { format!("{}    ({})", i.label, i.username) };
    const W: i32 = 560;
    let mut f = Form::new(owner, t!("Scegli elemento 1Password", "Choose 1Password item"), W, 420);
    f.section(&if items.len() == 1 { t!("1 elemento", "1 item").to_string() } else { tf!("{} elementi", "{} items", items.len()) });
    let search = f.row_edit(t!("Cerca", "Search"), ID_SEARCH, "", 0);
    f.row_list(ID_LIST, 300);
    let all: Vec<String> = items.iter().map(label).collect();
    f.list_set(ID_LIST, &all, if all.is_empty() { None } else { Some(0) });
    f.buttons(t!("Scegli", "Choose"), W);
    f.fit_height(W);
    let visible = Rc::new(RefCell::new((0..items.len()).collect::<Vec<usize>>()));
    let chosen = Rc::new(RefCell::new(None::<usize>));
    let (v2, it2, c2) = (visible.clone(), items.clone(), chosen.clone());
    f.set_command(Box::new(move |f: &Form, id, code| match id {
        ID_SEARCH if code == EN_CHANGE => {
            let q = f.text(ID_SEARCH).to_lowercase();
            let vis: Vec<usize> = it2
                .iter()
                .enumerate()
                .filter(|(_, i)| q.is_empty() || i.label.to_lowercase().contains(&q) || i.username.to_lowercase().contains(&q))
                .map(|(n, _)| n)
                .collect();
            let names: Vec<String> = vis.iter().map(|&n| label(&it2[n])).collect();
            f.list_set(ID_LIST, &names, if names.is_empty() { None } else { Some(0) });
            *v2.borrow_mut() = vis;
        }
        _ if id == IDOK_ || (id == ID_LIST && code == LBN_DBLCLK) => {
            // Il valore va letto prima che la finestra venga distrutta.
            let pick = f.list_sel(ID_LIST).and_then(|s| v2.borrow().get(s).copied());
            if pick.is_some() {
                *c2.borrow_mut() = pick;
                f.close(IDOK_);
            }
        }
        IDCANCEL_ => f.close(IDCANCEL_),
        _ => {}
    }));
    if f.run_modal(owner, search) != IDOK_ {
        return None;
    }
    let n = (*chosen.borrow())?;
    Some((items[n].reference.clone(), items[n].label.clone()))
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
                format!("{}\t{}  ·  {}", v.name, v.url, last)
            })
            .collect();
        const W: i32 = 640;
        let mut f = Form::new(owner, t!("Sorgenti vCenter", "vCenter sources"), W, 360);
        f.section(t!("vCenter configurati", "Configured vCenters"));
        f.row_list(ID_LIST, 170);
        f.list_set(ID_LIST, &items, sel.or(if items.is_empty() { None } else { Some(0) }));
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
                if let Some(mut v) = edit_vcenter(owner, store, &VcenterSource::default(), true) {
                    v.id = store.alloc_id();
                    let id = v.id;
                    store.vcenters.push(v);
                    changed = true;
                    if message_box(owner, t!("Sincronizzare adesso questo vCenter?", "Sync this vCenter now?"), "Omnix", MB_YESNO | MB_ICONQUESTION) == IDYES {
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

pub fn edit_vcenter(owner: HWND, store: &Store, src: &VcenterSource, is_new: bool) -> Option<VcenterSource> {
    const W: i32 = 560;
    let title = if is_new { t!("Aggiungi vCenter", "Add vCenter").to_string() } else { format!("vCenter - {}", src.name) };
    let mut f = Form::new(owner, &title, W, 600);
    let (cnames, cids) = cred_choices(store, t!("(scegli un profilo)", "(choose a profile)"));

    f.section(t!("Connessione", "Connection"));
    let name = f.row_edit(t!("Nome", "Name"), ID_NAME, &src.name, 0);
    let url = f.row_edit(t!("Indirizzo", "Address"), ID_URL, &src.url, 0);
    set_cue(url, t!("es. vcenter.contoso.local", "e.g. vcenter.contoso.local"));
    f.row_combo_s(t!("Credenziale", "Credential"), ID_VCCRED, &cnames, index_of(&cids, src.credential));
    f.row_check(t!("Ignora errori del certificato (self-signed)", "Ignore certificate errors (self-signed)"), ID_IGNCERT, src.ignore_cert);

    f.section(t!("Importazione", "Import"));
    let groups: Vec<String> = GroupBy::ALL.iter().map(|g| g.label().to_string()).collect();
    f.row_combo_s(t!("Raggruppa per", "Group by"), ID_GROUPBY, &groups, GroupBy::ALL.iter().position(|g| *g == src.group_by).unwrap_or(0));
    let attrs = f.row_edit_button(t!("Attributi", "Attributes"), ID_ATTRS, &src.group_attrs.join(", "), ID_ATTRBTN);
    set_cue(attrs, t!("uno per livello, es. company, business unit", "one per level, e.g. company, business unit"));
    let missing: Vec<String> = MissingAttr::ALL.iter().map(|m| m.label().to_string()).collect();
    f.row_combo_s(t!("Se l'attributo manca", "If the attribute is missing"), ID_MISSING, &missing, MissingAttr::ALL.iter().position(|m| *m == src.missing_attr).unwrap_or(0));
    let root = f.row_edit(t!("Cartella radice", "Root folder"), ID_ROOT, &src.root, 0);
    set_cue(root, t!("vuoto = direttamente nella radice", "empty = directly in the root"));
    f.row_check(t!("Includi le VM spente", "Include powered-off VMs"), ID_INCLOFF, src.include_powered_off);
    f.row_check(t!("Connetti per indirizzo IP invece che per nome DNS", "Connect by IP address instead of DNS name"), ID_USEIP, src.use_ip);
    f.row_check(t!("Importa le annotazioni come note (rischio password)", "Import annotations as notes (password risk)"), ID_NOTES, src.import_notes);
    f.row_check(t!("Sincronizza all'avvio di Omnix", "Sync when Omnix starts"), ID_ONSTART, src.sync_on_start);

    f.section(t!("Credenziali delle VM", "VM credentials"));
    f.note_line(t!(
        "Le credenziali delle connessioni si assegnano con Impostazioni › Regole…, anche in base ai custom attribute del vCenter.",
        "Connection credentials are assigned with Settings › Rules…, also based on vCenter custom attributes."
    ));
    f.buttons(t!("Salva", "Save"), W);
    f.fit_height(W);
    apply_groupby(&f);

    let all_creds = store.credentials.clone();
    let cids2 = cids.clone();
    let base = src.clone();
    f.set_command(Box::new(move |f: &Form, id, code| match id {
        ID_GROUPBY if code == 1 => apply_groupby(f),
        ID_ATTRBTN => pick_attribute(f, &base, &all_creds, &cids2),
        IDOK_ => {
            if f.text(ID_URL).trim().is_empty() {
                message_box(f.hwnd, t!("Specifica l'indirizzo del vCenter.", "Enter the vCenter address."), "Omnix", MB_ICONWARNING);
                return;
            }
            if GroupBy::ALL[f.combo_sel(ID_GROUPBY).min(2)] == GroupBy::Attribute && parse_attr_list(&f.text(ID_ATTRS)).is_empty() {
                message_box(
                    f.hwnd,
                    t!(
                        "Indica almeno un custom attribute per il raggruppamento (pulsante … per sceglierli dal vCenter).",
                        "Enter at least one custom attribute for grouping (… button to choose them from vCenter)."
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
                        "Scegli il profilo di credenziali per accedere al vCenter (crealo da Impostazioni › Credenziali).",
                        "Choose the credential profile used to access vCenter (create it in Settings › Credentials)."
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
        v.name = "vCenter".into();
    }
    v.url = f.text(ID_URL).trim().to_string();
    v.credential = cids[f.combo_sel(ID_VCCRED)];
    v.ignore_cert = f.checked(ID_IGNCERT);
    v.group_by = GroupBy::ALL[f.combo_sel(ID_GROUPBY).min(2)];
    v.group_attrs = parse_attr_list(&f.text(ID_ATTRS));
    v.missing_attr = MissingAttr::ALL[f.combo_sel(ID_MISSING).min(1)];
    v.root = f.text(ID_ROOT).trim().to_string();
    v.include_powered_off = f.checked(ID_INCLOFF);
    v.use_ip = f.checked(ID_USEIP);
    v.import_notes = f.checked(ID_NOTES);
    v.sync_on_start = f.checked(ID_ONSTART);
    Some(v)
}

/// Attributi e "se manca" hanno senso solo con il raggruppamento per custom attribute.
fn apply_groupby(f: &Form) {
    let on = GroupBy::ALL[f.combo_sel(ID_GROUPBY).min(2)] == GroupBy::Attribute;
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
    let Some(cred) = creds.iter().find(|c| c.id == cred_id) else {
        message_box(f.hwnd, t!("Scegli prima indirizzo e credenziale del vCenter: gli attributi vengono letti da lì.", "First choose the vCenter address and credential: the attributes are read from there."), "Omnix", MB_ICONINFORMATION);
        return;
    };
    if src.url.is_empty() {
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
