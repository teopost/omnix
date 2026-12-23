//! Finestre per 1Password: modalità d'accesso (app, Service Account, Connect) e selettore di un
//! elemento, letto dal vivo con l'accesso in uso (vedi `onepass::with_access`).

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::form::*;
use crate::onepass::{self, IndexItem, OpLink, OpMode, Score, Vault};
use crate::store::{Connection, Store};
use crate::util::*;

const ID_MODE: i32 = 600;
const ID_TOKEN: i32 = 601;
const ID_VERIFY: i32 = 602;
const ID_URL: i32 = 608;
const ID_INSECURE: i32 = 609;
const ID_CTOKEN: i32 = 611;
const ID_CVERIFY: i32 = 612;

const ID_LIST: i32 = 620;
const ID_VAULT: i32 = 626;
const ID_SEARCH: i32 = 630;
const ID_NONE: i32 = 631;
const ID_REFRESH: i32 = 632;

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

/// Errore di 1Password, con il suggerimento per l'app quando è quella in uso.
pub fn error_box(owner: HWND, e: &str, mode: OpMode) {
    let text = if mode == OpMode::Desktop {
        tf!(
            "{e}\n\nVerifica che l'app 1Password sia aperta e che in Impostazioni › Sviluppatore sia attiva l'integrazione con la CLI.",
            "{e}\n\nMake sure the 1Password app is open and that CLI integration is turned on in Settings › Developer."
        )
    } else {
        e.to_string()
    };
    message_box(owner, &text, "1Password", MB_ICONWARNING);
}

// ------------------------------------------------------------------ impostazioni

/// Modalità d'accesso attiva, token del Service Account e server Connect. Si possono compilare
/// sia Service Account sia Connect, ma si usa solo la modalità scelta. Restituisce true se ha
/// salvato.
pub fn settings(owner: HWND, store: &mut Store) -> bool {
    const W: i32 = 600;
    let cur = store.onepassword.clone();
    let has_sa = onepass::token(OpMode::ServiceAccount).is_some();
    let has_ct = onepass::token(OpMode::Connect).is_some();
    let mut f = Form::new(owner, t!("1Password", "1Password"), W, 520);
    f.paragraph(
        t!(
            "Come Omnix legge da 1Password le credenziali dei profili. Con l'app 1Password di questo PC (sblocco con Windows Hello) non serve altro. Si modificano solo i campi della modalità scelta; quelli dell'altra restano salvati. Un profilo può comunque chiedere sempre l'app (campo «Accesso» del profilo).",
            "How Omnix reads profile credentials from 1Password. With the 1Password app on this PC (unlocked with Windows Hello) nothing else is needed. Only the fields of the selected mode can be edited; the other mode's values stay saved. A profile can still always ask for the app (its \"Access\" field)."
        ),
        Some((crate::gfx::glyph::KEY, crate::theme::pal().accent)),
    );
    let modes: Vec<String> = OpMode::ALL.iter().map(|m| m.label().to_string()).collect();
    f.row_combo_s(t!("Modalità attiva", "Active mode"), ID_MODE, &modes, OpMode::ALL.iter().position(|m| *m == cur.mode).unwrap_or(0));
    {
        use crate::gfx::glyph;
        f.set_combo_icons(ID_MODE, vec![Some(glyph::ONEPASSWORD), Some(glyph::KEY), Some(glyph::CLOUD)]);
    }
    f.section(t!("Service Account", "Service Account"));
    let tok = f.row_edit_button(t!("Token", "Token"), ID_TOKEN, "", ID_VERIFY);
    send(tok, EM_SETPASSWORDCHAR, '•' as usize, 0);
    set_cue(tok, if has_sa { t!("•••••• salvato (vuoto = invariato)", "•••••• saved (empty = unchanged)") } else { t!("token ops_… (sola lettura sui vault del team)", "ops_… token (read-only on the team vaults)") });
    f.section(t!("1Password Connect", "1Password Connect"));
    let url = f.row_edit(t!("Server", "Server"), ID_URL, &cur.connect_url, 0);
    set_cue(url, t!("es. https://op-connect.example.com:8080", "e.g. https://op-connect.example.com:8080"));
    let ct = f.row_edit_button(t!("Token", "Token"), ID_CTOKEN, "", ID_CVERIFY);
    send(ct, EM_SETPASSWORDCHAR, '•' as usize, 0);
    set_cue(ct, if has_ct { t!("•••••• salvato (vuoto = invariato)", "•••••• saved (empty = unchanged)") } else { t!("token del server Connect", "Connect server token") });
    f.row_check(t!("Ignora errori del certificato del server (self-signed)", "Ignore server certificate errors (self-signed)"), ID_INSECURE, cur.connect_insecure);
    f.note_line(t!(
        "I pulsanti «…» verificano il token. I token restano nel Windows Credential Manager, mai nel file delle connessioni.",
        "The \"…\" buttons check the token. Tokens are kept in Windows Credential Manager, never in the connections file."
    ));
    f.buttons(t!("Salva", "Save"), W);
    f.fit_height(W);
    // Modificabili solo i campi della modalità scelta (i valori dell'altra restano salvati).
    let apply_mode = |f: &Form| {
        let m = OpMode::ALL[f.combo_sel(ID_MODE).min(2)];
        for id in [ID_TOKEN, ID_VERIFY] {
            f.enable(id, m == OpMode::ServiceAccount);
        }
        for id in [ID_URL, ID_CTOKEN, ID_CVERIFY, ID_INSECURE] {
            f.enable(id, m == OpMode::Connect);
        }
    };
    apply_mode(&f);

    f.set_command(Box::new(move |f: &Form, id, code| {
        // Token da provare: quello scritto, altrimenti quello salvato.
        let typed_or_saved = |field: i32, mode: OpMode| {
            let typed = f.text(field).trim().to_string();
            if typed.is_empty() {
                onepass::token(mode)
            } else {
                Some(typed)
            }
        };
        match id {
            ID_MODE if code == CBN_SELCHANGE => apply_mode(f),
            ID_VERIFY | ID_CVERIFY => {
                let (mode, field) = if id == ID_VERIFY { (OpMode::ServiceAccount, ID_TOKEN) } else { (OpMode::Connect, ID_CTOKEN) };
                let Some(token) = typed_or_saved(field, mode) else {
                    message_box(f.hwnd, t!("Inserisci prima il token.", "Enter the token first."), "1Password", MB_ICONINFORMATION);
                    return;
                };
                // Si prova l'indirizzo scritto, non ancora salvato.
                onepass::configure(&onepass::OpSettings { connect_url: f.text(ID_URL), connect_insecure: f.checked(ID_INSECURE), ..Default::default() });
                match with_wait(|| onepass::with_access(mode, || onepass::list_vaults(Some(&token)))) {
                    Ok(v) => {
                        message_box(f.hwnd, &tf!("Token valido: {} vault accessibili.", "Token is valid: {} vaults available.", v.len()), "1Password", MB_ICONINFORMATION);
                    }
                    Err(e) => error_box(f.hwnd, &e, mode),
                }
            }
            IDOK_ => f.close(IDOK_),
            IDCANCEL_ => f.close(IDCANCEL_),
            _ => {}
        }
    }));
    let first = f.item(ID_MODE);
    if f.run_modal(owner, first) != IDOK_ {
        onepass::configure(&cur);
        return false;
    }
    for (field, mode) in [(ID_TOKEN, OpMode::ServiceAccount), (ID_CTOKEN, OpMode::Connect)] {
        let typed = f.text(field).trim().to_string();
        if !typed.is_empty() {
            onepass::set_token(mode, Some(&typed));
            // Altro token: può vedere altri vault.
            onepass::clear_cache(mode);
        }
    }
    if f.text(ID_URL).trim() != cur.connect_url.trim() {
        onepass::clear_cache(OpMode::Connect);
    }
    store.onepassword.mode = OpMode::ALL[f.combo_sel(ID_MODE).min(2)];
    store.onepassword.connect_url = f.text(ID_URL).trim().to_string();
    store.onepassword.connect_insecure = f.checked(ID_INSECURE);
    onepass::configure(&store.onepassword);
    true
}

// ------------------------------------------------------------------ selettore di elemento

/// Elemento da collegare direttamente a una connessione: si legge sempre con l'app.
pub fn pick_app_item(owner: HWND, conn: &Connection, current: Option<&OpLink>, unlink: bool) -> Option<Option<OpLink>> {
    onepass::with_access(OpMode::Desktop, || pick_item(owner, Some(conn), current, None, unlink))
}

/// Sceglie un elemento 1Password con l'accesso in uso (`with_access` del chiamante). Vault ed
/// elementi vengono dalla cache: la finestra si apre subito e intanto un thread la aggiorna
/// (l'elenco si rinfresca da solo, senza perdere selezione e ricerca). Si legge subito da
/// 1Password solo se la cache non ha ancora quei dati, o con «Aggiorna». `vault` preseleziona
/// un vault; con `conn` i candidati della connessione stanno in cima. Restituisce
/// Some(Some(link)) = scelto, Some(None) = scollega (solo con `unlink`), None = annullato.
pub fn pick_item(owner: HWND, conn: Option<&Connection>, current: Option<&OpLink>, vault: Option<&str>, unlink: bool) -> Option<Option<OpLink>> {
    let mode = onepass::current_access();
    let mut vaults = onepass::cache(mode).vaults;
    if vaults.is_empty() {
        vaults = match with_wait(|| onepass::refresh_vaults(mode)) {
            Ok(v) => v,
            Err(e) => {
                error_box(owner, &e, mode);
                return None;
            }
        };
    }
    // 0 = tutti i vault, n = vaults[n - 1].
    let want = vault.or(current.map(|l| l.vault.as_str()));
    let start = want.and_then(|id| vaults.iter().position(|v| v.id == id)).map(|i| i + 1).unwrap_or(0);
    let vaults = Rc::new(vaults);
    let vault_at = {
        let vaults = vaults.clone();
        move |n: usize| -> Option<Vault> {
            if n == 0 {
                None
            } else {
                vaults.get(n - 1).cloned()
            }
        }
    };
    // Elementi del vault n: dalla cache; letti adesso (con la clessidra) se mancano o con `force`.
    let items_of = {
        let vault_at = vault_at.clone();
        move |owner: HWND, n: usize, force: bool| -> Vec<IndexItem> {
            let v = vault_at(n);
            let id = v.as_ref().map(|v| v.id.clone());
            if !force {
                if let Some(i) = onepass::cache(mode).items_of(id.as_deref()) {
                    return i;
                }
            }
            let r = with_wait(|| match &v {
                Some(v) => onepass::refresh_items(mode, Some(v)).map(|_| ()),
                None if force => onepass::refresh_all(mode),
                None => onepass::refresh_items(mode, None).map(|_| ()),
            });
            if let Err(e) = r {
                error_box(owner, &e, mode);
            }
            onepass::cache(mode).items_of(id.as_deref()).unwrap_or_default()
        }
    };
    // Ordine: candidati della connessione (con il livello), poi tutti gli altri.
    let conn = conn.cloned();
    let ordered = {
        let conn = conn.clone();
        move |items: &[IndexItem]| -> Vec<(Option<Score>, IndexItem)> {
            // Le chiavi SSH servono solo a SSH: altrove si cercano utente e password.
            let no_keys = conn.as_ref().is_some_and(|c| c.protocol != crate::store::Protocol::Ssh);
            let items: Vec<IndexItem> = items.iter().filter(|i| !(no_keys && i.is_ssh_key())).cloned().collect();
            let items = items.as_slice();
            let mut order: Vec<(Option<Score>, IndexItem)> = Vec::new();
            if let Some(c) = &conn {
                for (s, it) in onepass::candidates(c, items) {
                    order.push((Some(s), it.clone()));
                }
            }
            for it in items {
                if !order.iter().any(|(_, o)| o.id == it.id && o.vault == it.vault) {
                    order.push((None, it.clone()));
                }
            }
            order
        }
    };
    let label = |s: &Option<Score>, it: &IndexItem| {
        let mark = match s {
            Some(Score::Exact) => "★ ",
            Some(_) => "☆ ",
            None => "",
        };
        let user = if it.is_ssh_key() {
            t!("chiave SSH  ·  ", "SSH key  ·  ").to_string()
        } else if it.username.is_empty() {
            String::new()
        } else {
            format!("{}  ·  ", it.username)
        };
        format!("{mark}{}\t{user}{}", it.title, it.vault_name)
    };

    // Larga: utente e nome del vault (es. "CORP ITC | Virtual Machines") stanno interi.
    const W: i32 = 900;
    let title = match &conn {
        Some(c) => tf!("Elemento 1Password - {}", "1Password item - {}", c.display_name()),
        None => t!("Elemento 1Password", "1Password item").into(),
    };
    let mut f = Form::new(owner, &title, W, 560);
    if let Some(l) = current {
        f.note_line(&tf!("Scelto ora: {}", "Currently chosen: {}", l.label()));
    }
    if mode != OpMode::Desktop {
        f.note_line(&tf!("Accesso: {}", "Access: {}", mode.label()));
    }
    let mut vault_names: Vec<String> = vec![t!("Tutti i vault", "All vaults").to_string()];
    vault_names.extend(vaults.iter().map(|v| v.name.clone()));
    f.row_combo_s("Vault", ID_VAULT, &vault_names, start);
    let mut vi = vec![Some(crate::gfx::glyph::GRID)];
    vi.extend(vaults.iter().map(|_| Some(crate::gfx::glyph::LOCK)));
    f.set_combo_icons(ID_VAULT, vi);
    let search = f.row_edit(t!("Cerca", "Search"), ID_SEARCH, "", 0);
    set_cue(search, t!("titolo, utente, vault o «ssh»", "title, user, vault or \"ssh\""));
    f.row_list(ID_LIST, 320);
    if conn.is_some() {
        f.note_line(t!("★ corrispondenza esatta   ☆ il titolo contiene il nome", "★ exact match   ☆ title contains the name"));
    }
    let mut buttons = vec![(IDOK_, t!("Scegli", "Choose"))];
    if unlink {
        buttons.push((ID_NONE, t!("Scollega", "Unlink")));
    }
    buttons.push((ID_REFRESH, t!("Aggiorna", "Refresh")));
    buttons.push((IDCANCEL_, t!("Annulla", "Cancel")));
    f.buttons_custom(&buttons, W);
    f.fit_height(W);

    type Order = Rc<RefCell<Vec<(Option<Score>, IndexItem)>>>;
    let order: Order = Rc::new(RefCell::new(ordered(&items_of(owner, start, false))));
    let visible = Rc::new(RefCell::new(Vec::<usize>::new()));
    // Riempie l'elenco con la ricerca attuale; `keep` = elemento (vault, id) da tenere selezionato.
    let refill = {
        let (order, visible) = (order.clone(), visible.clone());
        move |f: &Form, keep: Option<(String, String)>| {
            let q = f.text(ID_SEARCH).to_lowercase();
            let o = order.borrow();
            let vis: Vec<usize> = (0..o.len())
                .filter(|&n| {
                    let it = &o[n].1;
                    q.is_empty() || it.title.to_lowercase().contains(&q) || it.username.to_lowercase().contains(&q) || it.vault_name.to_lowercase().contains(&q) || (it.is_ssh_key() && t!("chiave ssh", "ssh key").contains(&q))
                })
                .collect();
            let names: Vec<String> = vis.iter().map(|&n| label(&o[n].0, &o[n].1)).collect();
            let kept = keep.and_then(|(v, id)| vis.iter().position(|&n| o[n].1.vault == v && o[n].1.id == id));
            let first = kept.or_else(|| vis.iter().position(|&n| o[n].0.is_some())).or(if names.is_empty() { None } else { Some(0) });
            f.list_set(ID_LIST, &names, first);
            *visible.borrow_mut() = vis;
        }
    };
    refill(&f, current.map(|l| (l.vault.clone(), l.item.clone())));
    let result = Rc::new(RefCell::new(None::<Option<OpLink>>));
    let (o2, v2, r2) = (order.clone(), visible.clone(), result.clone());
    let selected = |f: &Form, o: &Order, v: &Rc<RefCell<Vec<usize>>>| -> Option<(String, String)> {
        let n = f.list_sel(ID_LIST).and_then(|s| v.borrow().get(s).copied())?;
        let it = &o.borrow()[n].1;
        Some((it.vault.clone(), it.id.clone()))
    };
    f.set_command(Box::new(move |f: &Form, id, code| match id {
        ID_VAULT if code == CBN_SELCHANGE => {
            *o2.borrow_mut() = ordered(&items_of(f.hwnd, f.combo_sel(ID_VAULT), false));
            refill(f, None);
        }
        ID_SEARCH if code == EN_CHANGE => refill(f, None),
        // Aggiornamento in background finito: si ricarica dalla cache, senza farlo notare.
        _ if id == onepass::CACHE_NOTIFY as i32 => {
            let v = vault_at(f.combo_sel(ID_VAULT));
            if let Some(items) = onepass::cache(mode).items_of(v.as_ref().map(|v| v.id.as_str())) {
                let keep = selected(f, &o2, &v2);
                *o2.borrow_mut() = ordered(&items);
                refill(f, keep);
            }
        }
        // «Aggiorna»: rilettura subito, con la clessidra.
        ID_REFRESH => {
            let keep = selected(f, &o2, &v2);
            *o2.borrow_mut() = ordered(&items_of(f.hwnd, f.combo_sel(ID_VAULT), true));
            refill(f, keep);
        }
        _ if id == IDOK_ || (id == ID_LIST && code == LBN_DBLCLK) => {
            if let Some(n) = f.list_sel(ID_LIST).and_then(|s| v2.borrow().get(s).copied()) {
                let it = o2.borrow()[n].1.clone();
                let mut link = it.link();
                if it.is_ssh_key() {
                    // Serve solo la chiave pubblica; la privata resta in 1Password.
                    match with_wait(|| onepass::read_public_key(&it.vault, &it.id)) {
                        Ok(k) => link.public_key = k,
                        Err(e) => {
                            error_box(f.hwnd, &e, mode);
                            return;
                        }
                    }
                    if let Some(p) = with_wait(|| crate::sshagent::key_state(&link.public_key)).problem() {
                        message_box(f.hwnd, &tf!("Chiave SSH scelta, ma per usarla manca un passaggio.\n\n{p}", "SSH key chosen, but one more step is needed to use it.\n\n{p}"), "1Password", MB_ICONWARNING);
                    }
                }
                *r2.borrow_mut() = Some(Some(link));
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
    let me = f.hwnd.0 as isize;
    onepass::listen(me);
    onepass::refresh_in_background(mode, 120);
    f.run_modal(owner, search);
    onepass::unlisten(me);
    let r = result.borrow().clone();
    r
}
