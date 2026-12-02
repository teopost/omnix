//! Finestre per 1Password: impostazioni (accesso, vault, indice), abbinamento guidato delle
//! connessioni agli elementi e selettore di un elemento.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::form::*;
use crate::onepass::{self, IndexItem, OpIndex, OpLink, OpMode, Score, Vault};
use crate::store::{Connection, Store};
use crate::util::*;

const ID_MODE: i32 = 600;
const ID_TOKEN: i32 = 601;
const ID_VERIFY: i32 = 602;
const ID_VAULTS: i32 = 603;
const ID_VAULTBTN: i32 = 604;
const ID_AUTO: i32 = 605;
const ID_REINDEX: i32 = 606;
const ID_MATCH: i32 = 607;
const ID_URL: i32 = 608;
const ID_INSECURE: i32 = 609;
const ID_ALLVAULTS: i32 = 610;

const ID_LIST: i32 = 620;
const ID_FILTER: i32 = 621;
const ID_ACCEPT_EXACT: i32 = 622;
const ID_ACCEPT_ALL: i32 = 623;
const ID_CHOOSE: i32 = 624;
const ID_UNLINK: i32 = 625;
const ID_SEARCH: i32 = 630;
const ID_NONE: i32 = 631;

fn set_cue(h: HWND, text: &str) {
    let t = w(text);
    send(h, EM_SETCUEBANNER, 1, t.0.as_ptr() as isize);
}

fn with_wait<T>(f: impl FnOnce() -> T) -> T {
    unsafe {
        let old = SetCursor(Some(LoadCursorW(None, IDC_WAIT).unwrap()));
        let r = f();
        SetCursor(Some(old));
        r
    }
}

/// Cosa chiede l'utente uscendo dalle impostazioni.
pub enum OpAction {
    None,
    Reindex,
    Match,
}

pub fn index_status(index: &OpIndex) -> String {
    if index.updated == 0 {
        return t!("Indice non ancora creato.", "Index not built yet.").into();
    }
    let ago = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0).saturating_sub(index.updated);
    let when = match ago {
        a if a < 120 => t!("adesso", "just now").to_string(),
        a if a < 7200 => tf!("{} minuti fa", "{} minutes ago", a / 60),
        a if a < 172_800 => tf!("{} ore fa", "{} hours ago", a / 3600),
        a => tf!("{} giorni fa", "{} days ago", a / 86_400),
    };
    tf!("Indice: {} elementi, aggiornato {when}.", "Index: {} items, updated {when}.", index.items.len())
}

// ------------------------------------------------------------------ impostazioni

pub fn settings(owner: HWND, store: &mut Store, index: &OpIndex) -> OpAction {
    const W: i32 = 600;
    let cur = store.onepassword.clone();
    let has_token = onepass::token().is_some();
    let mut f = Form::new(owner, t!("1Password", "1Password"), W, 520);
    f.paragraph(
        t!(
            "Collega le connessioni agli elementi di 1Password che contengono le loro credenziali (es. il vault delle VM). Omnix indicizza solo titoli e URL; utente e password si leggono al momento della connessione.",
            "Link connections to the 1Password items holding their credentials (e.g. the VM vault). Omnix indexes only titles and URLs; username and password are read when you connect."
        ),
        Some((crate::gfx::glyph::KEY, crate::theme::pal().accent)),
    );
    f.section(t!("Accesso", "Access"));
    let modes = [t!("App 1Password (Windows Hello)", "1Password app (Windows Hello)"), t!("Service Account (token)", "Service Account (token)"), t!("1Password Connect (server)", "1Password Connect (server)")];
    let mode_idx = match cur.mode {
        OpMode::Desktop => 0,
        OpMode::ServiceAccount => 1,
        OpMode::Connect => 2,
    };
    f.row_combo(t!("Modalità", "Mode"), ID_MODE, &modes, mode_idx, false);
    let url = f.row_edit(t!("Server Connect", "Connect server"), ID_URL, &cur.connect_url, 0);
    set_cue(url, t!("es. https://op-connect.example.com:8080", "e.g. https://op-connect.example.com:8080"));
    f.row_check(t!("Ignora errori del certificato del server (self-signed)", "Ignore server certificate errors (self-signed)"), ID_INSECURE, cur.connect_insecure);
    let tok = f.row_edit_button(t!("Token", "Token"), ID_TOKEN, "", ID_VERIFY);
    send(tok, EM_SETPASSWORDCHAR, '•' as usize, 0);
    set_cue(tok, if has_token { t!("•••••• salvato nel Credential Manager (vuoto = invariato)", "•••••• saved in Credential Manager (empty = unchanged)") } else { t!("token del Service Account (ops_…) o di Connect", "Service Account (ops_…) or Connect token") });
    f.note_line(t!("Il pulsante «…» verifica il token. Il token resta nel Windows Credential Manager, mai nel file delle connessioni.", "The \"…\" button checks the token. It is kept in Windows Credential Manager, never in the connections file."));
    f.section(t!("Vault", "Vaults"));
    let names = |v: &[Vault]| v.iter().map(|x| x.name.clone()).collect::<Vec<_>>().join(", ");
    let ve = f.row_edit_button(t!("Vault", "Vaults"), ID_VAULTS, &names(&cur.vaults), ID_VAULTBTN);
    send(ve, EM_SETREADONLY, 1, 0);
    set_cue(ve, t!("scegli con «…» (es. CORP ITC | Virtual Machines)", "pick with \"…\" (e.g. CORP ITC | Virtual Machines)"));
    f.row_check(t!("Tutti i vault accessibili (senza sceglierli)", "All accessible vaults (no need to pick them)"), ID_ALLVAULTS, cur.all_vaults);
    f.row_check(t!("Usa da solo l'elemento quando la corrispondenza è esatta e unica", "Use the item automatically when the match is exact and unique"), ID_AUTO, cur.auto_match);
    f.note_line(&index_status(index));
    f.button_bar(&[(ID_REINDEX, t!("Aggiorna indice", "Refresh index"), 150), (ID_MATCH, t!("Abbina connessioni…", "Match connections…"), 190)]);
    f.buttons(t!("Salva", "Save"), W);
    f.fit_height(W);
    let apply_mode = |f: &Form, m: usize| {
        f.enable(ID_TOKEN, m >= 1);
        f.enable(ID_VERIFY, m >= 1);
        f.enable(ID_URL, m == 2);
        f.enable(ID_INSECURE, m == 2);
    };
    apply_mode(&f, mode_idx);
    let apply_all = |f: &Form, all: bool| {
        f.enable(ID_VAULTS, !all);
        f.enable(ID_VAULTBTN, !all);
    };
    apply_all(&f, cur.all_vaults);

    let vaults = Rc::new(RefCell::new(cur.vaults.clone()));
    let action = Rc::new(Cell::new(0i32));
    let (v2, a2) = (vaults.clone(), action.clone());
    f.set_command(Box::new(move |f: &Form, id, code| {
        let mode = f.combo_sel(ID_MODE);
        let sa = mode >= 1;
        // Le prove usano i valori scritti nella finestra, non ancora salvati.
        onepass::configure(&onepass::OpSettings {
            mode: [OpMode::Desktop, OpMode::ServiceAccount, OpMode::Connect][mode.min(2)],
            connect_url: f.text(ID_URL),
            connect_insecure: f.checked(ID_INSECURE),
            ..Default::default()
        });
        // Token da usare per le prove: quello scritto, altrimenti quello salvato.
        let token = || {
            let typed = f.text(ID_TOKEN).trim().to_string();
            if typed.is_empty() {
                onepass::token()
            } else {
                Some(typed)
            }
        };
        let list = || -> Result<Vec<Vault>, String> {
            if sa {
                match token() {
                    Some(t) => with_wait(|| onepass::list_vaults(Some(&t))),
                    None => Err(t!("Inserisci prima il token.", "Enter the token first.").into()),
                }
            } else {
                with_wait(|| onepass::list_vaults(None))
            }
        };
        match id {
            ID_MODE if code == CBN_SELCHANGE => apply_mode(f, mode),
            ID_ALLVAULTS => apply_all(f, f.checked(ID_ALLVAULTS)),
            ID_VERIFY => match list() {
                Ok(v) => {
                    message_box(f.hwnd, &tf!("Token valido: {} vault accessibili.", "Token is valid: {} vaults available.", v.len()), "1Password", MB_ICONINFORMATION);
                }
                Err(e) => {
                    message_box(f.hwnd, &e, "1Password", MB_ICONWARNING);
                }
            },
            ID_VAULTBTN => match list() {
                res => {
                    let chosen = v2.borrow().clone();
                    let all = match res {
                        Ok(all) => all,
                        Err(e) if chosen.is_empty() => {
                            message_box(f.hwnd, &e, "1Password", MB_ICONWARNING);
                            return;
                        }
                        // Token non valido o senza accesso: si possono comunque togliere i vault scelti.
                        Err(_) => Vec::new(),
                    };
                    if all.is_empty() && chosen.is_empty() {
                        message_box(f.hwnd, t!("Nessun vault accessibile.", "No vaults available."), "1Password", MB_ICONINFORMATION);
                        return;
                    }
                    // Vault visibili con questo token, più quelli già scelti che non vede (es. dopo
                    // aver cambiato Service Account): così si possono togliere.
                    let mut entries: Vec<(Vault, bool)> = all.iter().map(|v| (v.clone(), true)).collect();
                    for c in &chosen {
                        if !all.iter().any(|v| v.id == c.id) {
                            entries.push((c.clone(), false));
                        }
                    }
                    let mut items: Vec<crate::menu::Item> = entries
                        .iter()
                        .enumerate()
                        .map(|(i, (v, ok))| {
                            let name = if *ok { v.name.clone() } else { tf!("{}  (non accessibile: clic per toglierlo)", "{}  (not accessible: click to remove)", v.name) };
                            crate::menu::Item::new(i as u16 + 1, &name, true, chosen.iter().any(|c| c.id == v.id))
                        })
                        .collect();
                    const CLEAR: u16 = 999;
                    if !chosen.is_empty() {
                        items.push(crate::menu::Item::separator());
                        items.push(crate::menu::Item::new(CLEAR, t!("Togli tutti i vault", "Remove all vaults"), true, false));
                    }
                    let mut pt = POINT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut pt);
                    }
                    if let Some(sel) = crate::menu::popup(f.hwnd, items, pt.x, pt.y, 300.0) {
                        let mut cur = v2.borrow_mut();
                        if sel == CLEAR {
                            cur.clear();
                        } else {
                            let v = entries[sel as usize - 1].0.clone();
                            if let Some(p) = cur.iter().position(|c| c.id == v.id) {
                                cur.remove(p);
                            } else {
                                cur.push(v);
                            }
                        }
                        set_text(f.item(ID_VAULTS), &cur.iter().map(|x| x.name.clone()).collect::<Vec<_>>().join(", "));
                    }
                }
            },
            ID_REINDEX | ID_MATCH | IDOK_ => {
                if v2.borrow().is_empty() && !f.checked(ID_ALLVAULTS) && id != IDOK_ {
                    message_box(f.hwnd, t!("Scegli prima almeno un vault (pulsante «…»).", "Pick at least one vault first (\"…\" button)."), "1Password", MB_ICONINFORMATION);
                    return;
                }
                a2.set(id);
                f.close(IDOK_);
            }
            IDCANCEL_ => f.close(IDCANCEL_),
            _ => {}
        }
    }));
    let combo = f.item(ID_MODE);
    if f.run_modal(owner, combo) != IDOK_ {
        onepass::configure(&cur);
        return OpAction::None;
    }
    let typed = f.text(ID_TOKEN).trim().to_string();
    if !typed.is_empty() {
        onepass::set_token(Some(&typed));
    }
    store.onepassword.mode = [OpMode::Desktop, OpMode::ServiceAccount, OpMode::Connect][f.combo_sel(ID_MODE).min(2)];
    store.onepassword.vaults = vaults.borrow().clone();
    store.onepassword.all_vaults = f.checked(ID_ALLVAULTS);
    store.onepassword.auto_match = f.checked(ID_AUTO);
    store.onepassword.connect_url = f.text(ID_URL).trim().to_string();
    store.onepassword.connect_insecure = f.checked(ID_INSECURE);
    onepass::configure(&store.onepassword);
    match action.get() {
        ID_REINDEX => OpAction::Reindex,
        ID_MATCH => OpAction::Match,
        _ => OpAction::None,
    }
}

// ------------------------------------------------------------------ selettore di elemento

/// Sceglie un elemento dell'indice (candidati della connessione in cima). Restituisce
/// Some(Some(link)) = collega, Some(None) = scollega, None = annullato.
pub fn pick_item(owner: HWND, index: &OpIndex, conn: Option<&Connection>, current: Option<&OpLink>) -> Option<Option<OpLink>> {
    if index.items.is_empty() {
        message_box(owner, t!("L'indice di 1Password è vuoto: aggiornalo da Impostazioni › 1Password.", "The 1Password index is empty: refresh it from Settings › 1Password."), "1Password", MB_ICONINFORMATION);
        return None;
    }
    // Ordine: candidati (con il livello) e poi tutti gli altri.
    let mut order: Vec<(Option<Score>, &IndexItem)> = Vec::new();
    if let Some(c) = conn {
        for (s, it) in onepass::candidates(c, index) {
            order.push((Some(s), it));
        }
    }
    for it in &index.items {
        if !order.iter().any(|(_, o)| std::ptr::eq(*o, it)) {
            order.push((None, it));
        }
    }
    let label = |(s, it): &(Option<Score>, &IndexItem)| {
        let mark = match s {
            Some(Score::Exact) => "★ ",
            Some(_) => "☆ ",
            None => "",
        };
        let user = if it.username.is_empty() { String::new() } else { format!("{}  ·  ", it.username) };
        format!("{mark}{}\t{user}{}", it.title, it.vault_name)
    };
    let order = Rc::new(order.into_iter().map(|(s, it)| (s, it.clone())).collect::<Vec<_>>());
    let all: Vec<String> = order.iter().map(|(s, it)| label(&(*s, it))).collect();
    const W: i32 = 640;
    let title = match conn {
        Some(c) => tf!("Elemento 1Password - {}", "1Password item - {}", c.display_name()),
        None => t!("Elemento 1Password", "1Password item").into(),
    };
    let mut f = Form::new(owner, &title, W, 520);
    if let Some(l) = current {
        f.note_line(&tf!("Collegato ora: {}", "Currently linked: {}", l.label()));
    }
    let search = f.row_edit(t!("Cerca", "Search"), ID_SEARCH, "", 0);
    set_cue(search, t!("titolo, utente o vault", "title, user or vault"));
    f.row_list(ID_LIST, 320);
    let first = order.iter().position(|(s, _)| s.is_some()).or(Some(0));
    f.list_set(ID_LIST, &all, first);
    f.note_line(t!("★ corrispondenza esatta   ☆ il titolo contiene il nome", "★ exact match   ☆ title contains the name"));
    f.buttons_custom(&[(IDOK_, t!("Collega", "Link")), (ID_NONE, t!("Scollega", "Unlink")), (IDCANCEL_, t!("Annulla", "Cancel"))], W);
    f.fit_height(W);
    let visible = Rc::new(RefCell::new((0..order.len()).collect::<Vec<usize>>()));
    let result = Rc::new(RefCell::new(None::<Option<OpLink>>));
    let (o2, v2, r2) = (order.clone(), visible.clone(), result.clone());
    f.set_command(Box::new(move |f: &Form, id, code| match id {
        ID_SEARCH if code == EN_CHANGE => {
            let q = f.text(ID_SEARCH).to_lowercase();
            let vis: Vec<usize> = (0..o2.len())
                .filter(|&n| {
                    let it = &o2[n].1;
                    q.is_empty() || it.title.to_lowercase().contains(&q) || it.username.to_lowercase().contains(&q) || it.vault_name.to_lowercase().contains(&q)
                })
                .collect();
            let names: Vec<String> = vis.iter().map(|&n| label(&(o2[n].0, &o2[n].1))).collect();
            f.list_set(ID_LIST, &names, if names.is_empty() { None } else { Some(0) });
            *v2.borrow_mut() = vis;
        }
        _ if id == IDOK_ || (id == ID_LIST && code == LBN_DBLCLK) => {
            if let Some(n) = f.list_sel(ID_LIST).and_then(|s| v2.borrow().get(s).copied()) {
                *r2.borrow_mut() = Some(Some(o2[n].1.link()));
                f.close(IDOK_);
            }
        }
        ID_NONE => {
            *r2.borrow_mut() = Some(None);
            f.close(IDOK_);
        }
        IDCANCEL_ => f.close(IDCANCEL_),
        _ => {}
    }));
    f.run_modal(owner, search);
    let r = result.borrow().clone();
    r
}

// ------------------------------------------------------------------ abbinamento guidato

#[derive(Clone)]
struct Row {
    id: u64,
    name: String,
    /// Collegamento attuale (modificato nella finestra, salvato alla fine).
    link: Option<OpLink>,
    /// Proposta: elemento con il punteggio più alto, se unico a quel livello.
    proposal: Option<(Score, IndexItem)>,
    /// Numero di candidati.
    cands: usize,
}

impl Row {
    fn status(&self) -> String {
        if let Some(l) = &self.link {
            return tf!("✔ collegato  ·  {}", "✔ linked  ·  {}", l.title);
        }
        match &self.proposal {
            Some((Score::Exact, it)) => tf!("★ esatto  ·  {}", "★ exact  ·  {}", it.title),
            Some((_, it)) => tf!("☆ probabile  ·  {}", "☆ likely  ·  {}", it.title),
            None if self.cands > 1 => tf!("⚠ {} candidati: scegli", "⚠ {} candidates: choose", self.cands),
            None => t!("- nessun elemento", "- no item").into(),
        }
    }
    /// Filtri: 0 = da rivedere, 1 = tutte, 2 = collegate, 3 = senza corrispondenza.
    fn shown(&self, filter: usize) -> bool {
        match filter {
            0 => self.link.is_none() && (self.proposal.is_some() || self.cands > 0),
            2 => self.link.is_some(),
            3 => self.link.is_none() && self.cands == 0,
            _ => true,
        }
    }
}

/// Tabella di revisione: per ogni connessione l'elemento proposto. Restituisce true se ha salvato.
pub fn match_wizard(owner: HWND, store: &mut Store, index: &OpIndex) -> bool {
    if index.items.is_empty() {
        message_box(owner, t!("L'indice di 1Password è vuoto: aggiornalo prima (Impostazioni › 1Password › Aggiorna indice).", "The 1Password index is empty: refresh it first (Settings › 1Password › Refresh index)."), "1Password", MB_ICONINFORMATION);
        return false;
    }
    let mut rows: Vec<Row> = store
        .connections
        .iter()
        .map(|c| {
            let cands = onepass::candidates(c, index);
            let top = cands.first().map(|(s, _)| *s);
            let at_top: Vec<&(Score, &IndexItem)> = cands.iter().filter(|(s, _)| Some(*s) == top).collect();
            let proposal = (at_top.len() == 1).then(|| (at_top[0].0, at_top[0].1.clone()));
            Row { id: c.id, name: c.display_name(), link: c.op_link.clone(), proposal, cands: cands.len() }
        })
        .collect();
    rows.sort_by_key(|r| r.name.to_lowercase());
    let rows = Rc::new(RefCell::new(rows));
    let filter = Rc::new(Cell::new(0usize));
    let view = Rc::new(RefCell::new(Vec::<usize>::new()));
    let refresh = {
        let (rows, filter, view) = (rows.clone(), filter.clone(), view.clone());
        move |f: &Form, keep: Option<usize>| {
            let rs = rows.borrow();
            let vis: Vec<usize> = (0..rs.len()).filter(|&i| rs[i].shown(filter.get())).collect();
            let items: Vec<String> = vis.iter().map(|&i| format!("{}\t{}", rs[i].name, rs[i].status())).collect();
            let sel = keep.and_then(|k| vis.iter().position(|&i| i >= k)).or(if items.is_empty() { None } else { Some(0) });
            f.list_set(ID_LIST, &items, sel);
            *view.borrow_mut() = vis;
        }
    };
    const W: i32 = 760;
    let mut f = Form::new(owner, t!("Abbina connessioni a 1Password", "Match connections to 1Password"), W, 600);
    f.paragraph(
        t!(
            "Per ogni connessione Omnix propone l'elemento il cui titolo o URL corrisponde a nome VM, host o IP. ★ esatto: titolo o URL uguale; ☆ probabile: il titolo inizia o contiene il nome; ⚠ più elementi (es. utenze diverse): scegli tu.",
            "For each connection Omnix proposes the item whose title or URL matches the VM name, host or IP. ★ exact: same title or URL; ☆ likely: the title starts with or contains the name; ⚠ several items (e.g. different accounts): you choose."
        ),
        None,
    );
    let filters = [t!("Da rivedere", "To review"), t!("Tutte", "All"), t!("Collegate", "Linked"), t!("Senza corrispondenza", "No match")];
    f.row_combo(t!("Mostra", "Show"), ID_FILTER, &filters, 0, false);
    f.row_list(ID_LIST, 340);
    f.button_bar(&[
        (ID_ACCEPT_EXACT, t!("Collega gli esatti", "Link exact"), 160),
        (ID_ACCEPT_ALL, t!("Collega tutte le proposte", "Link all proposals"), 210),
        (ID_CHOOSE, t!("Scegli…", "Choose…"), 100),
        (ID_UNLINK, t!("Scollega", "Unlink"), 100),
    ]);
    f.buttons(t!("Salva", "Save"), W);
    f.fit_height(W);
    refresh(&f, None);

    let conns: Rc<HashMap<u64, Connection>> = Rc::new(store.connections.iter().map(|c| (c.id, c.clone())).collect());
    let idx = Rc::new(index.clone());
    let (rows2, filter2, view2, refresh2) = (rows.clone(), filter.clone(), view.clone(), refresh.clone());
    f.set_command(Box::new(move |f: &Form, id, code| {
        let sel = f.list_sel(ID_LIST).and_then(|s| view2.borrow().get(s).copied());
        match id {
            ID_FILTER if code == CBN_SELCHANGE => {
                filter2.set(f.combo_sel(ID_FILTER));
                refresh2(f, None);
            }
            ID_ACCEPT_EXACT | ID_ACCEPT_ALL => {
                let mut n = 0;
                for r in rows2.borrow_mut().iter_mut().filter(|r| r.link.is_none()) {
                    if let Some((s, it)) = &r.proposal {
                        if id == ID_ACCEPT_ALL || *s == Score::Exact {
                            r.link = Some(it.link());
                            n += 1;
                        }
                    }
                }
                refresh2(f, sel);
                message_box(f.hwnd, &tf!("{n} connessioni collegate (si salvano con «Salva»).", "{n} connections linked (saved with \"Save\")."), "1Password", MB_ICONINFORMATION);
            }
            _ if id == ID_CHOOSE || (id == ID_LIST && code == LBN_DBLCLK) => {
                let Some(i) = sel else { return };
                let (cid, cur) = {
                    let rs = rows2.borrow();
                    (rs[i].id, rs[i].link.clone())
                };
                if let Some(choice) = pick_item(f.hwnd, &idx, conns.get(&cid), cur.as_ref()) {
                    rows2.borrow_mut()[i].link = choice;
                    refresh2(f, Some(i));
                }
            }
            ID_UNLINK => {
                let Some(i) = sel else { return };
                rows2.borrow_mut()[i].link = None;
                refresh2(f, Some(i));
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
    let mut changed = false;
    for r in rows.borrow().iter() {
        if let Some(c) = store.connections.iter_mut().find(|c| c.id == r.id) {
            if c.op_link != r.link {
                c.op_link = r.link.clone();
                changed = true;
            }
        }
    }
    changed
}
