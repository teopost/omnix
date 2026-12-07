//! Impostazioni › Regole…: elenco delle regole automatiche ed editor con anteprima dal vivo.

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::form::*;
use crate::gfx::{Align, Font};
use crate::look::{COLORS, ICONS};
use crate::rules::{self, Cond, Op, Rule, ATTR_PREFIX, FIELDS};
use crate::store::{Connection, Store};
use crate::theme::pal;
use crate::util::*;

const ID_LIST: i32 = 400;
const ID_NEW: i32 = 401;
const ID_EDIT: i32 = 402;
const ID_DEL: i32 = 403;
const ID_UP: i32 = 404;
const ID_DOWN: i32 = 405;
const ID_TOGGLE: i32 = 406;

const ID_NAME: i32 = 420;
const ID_ANY: i32 = 421;
const ID_FIELD: i32 = 430; // +i
const ID_OP: i32 = 440; // +i
const ID_VALUE: i32 = 450; // +i
const ID_PICK: i32 = 460; // +i
const ID_CRED: i32 = 470;
const ID_COLOR: i32 = 471;
const ID_ICON: i32 = 472;
const ID_ADD: i32 = 475;
const ID_SUMMARY: i32 = 480;
const ID_PREVIEW: i32 = 481;

/// Condizioni modificabili per regola, e quante se ne mostrano all'inizio.
const NCOND: usize = 8;
const NCOND_START: usize = 3;

/// Dati che servono all'editor (copiati: le callback dei form vivono più a lungo del prestito).
struct Ctx {
    conns: Vec<Connection>,
    /// (id, nome) dei profili credenziali, in ordine alfabetico.
    creds: Vec<(u64, String)>,
    /// Chiavi dei campi nelle tendine ("" = nessuno) ed etichette corrispondenti.
    field_keys: Vec<String>,
    field_labels: Vec<String>,
    /// Icona dei profili (1Password o chiave), per id.
    cred_icons: std::collections::HashMap<u64, char>,
}

impl Ctx {
    fn new(store: &Store) -> Ctx {
        let mut creds: Vec<(u64, String)> = store.credentials.iter().map(|c| (c.id, c.name.clone())).collect();
        let cred_icons = store.credentials.iter().map(|c| (c.id, if c.source == crate::creds::CredSource::OnePassword { crate::gfx::glyph::ONEPASSWORD } else { crate::gfx::glyph::KEY })).collect();
        creds.sort_by_key(|c| c.1.to_lowercase());
        let mut field_keys = vec![String::new()];
        field_keys.extend(FIELDS.iter().map(|f| f.0.to_string()));
        field_keys.extend(rules::known_attributes(&store.connections).into_iter().map(|a| format!("{ATTR_PREFIX}{a}")));
        // Attributi usati dalle regole ma non più presenti sulle VM: restano selezionabili.
        for k in store.rules.iter().flat_map(|r| r.conds.iter()).map(|c| c.field.clone()) {
            if !k.is_empty() && !field_keys.iter().any(|f| f.eq_ignore_ascii_case(&k)) {
                field_keys.push(k);
            }
        }
        let field_labels = field_keys.iter().map(|k| if k.is_empty() { t!("(nessuna condizione)", "(no condition)").to_string() } else { rules::field_label(k) }).collect();
        Ctx { conns: store.connections.clone(), creds, cred_icons, field_keys, field_labels }
    }

    fn cred_name(&self, id: u64) -> String {
        if id == 0 {
            return t!("credenziali proprie", "own credentials").into();
        }
        self.creds.iter().find(|c| c.0 == id).map(|c| c.1.clone()).unwrap_or_else(|| t!("profilo mancante", "missing profile").into())
    }

    fn actions(&self, r: &Rule) -> String {
        let mut a = Vec::new();
        if r.credential != 0 {
            a.push(tf!("credenziale {}", "credential {}", self.cred_name(r.credential)));
        }
        if let Some(c) = COLORS.iter().find(|c| c.key == r.color) {
            a.push(tf!("colore {}", "color {}", c.label().to_lowercase()));
        }
        if let Some(i) = ICONS.iter().find(|i| i.key == r.icon) {
            a.push(tf!("icona {}", "icon {}", i.label().to_lowercase()));
        }
        if a.is_empty() {
            t!("nessuna azione", "no action").into()
        } else {
            a.join(", ")
        }
    }

    fn list_item(&self, r: &Rule) -> String {
        let n = self.conns.iter().filter(|c| r.matches(c)).count();
        let off = if r.enabled { "" } else { t!("(disattivata)  ", "(disabled)  ") };
        let n = if n == 1 { t!("1 connessione", "1 connection").to_string() } else { tf!("{n} connessioni", "{n} connections") };
        format!("{off}{}\t{n}  ·  {}", r.title(), self.actions(r))
    }
}

/// Elenco delle regole. Restituisce true se l'utente ha salvato modifiche.
pub fn manage_rules(owner: HWND, store: &mut Store) -> bool {
    let ctx = Rc::new(Ctx::new(store));
    let list = Rc::new(RefCell::new(store.rules.clone()));
    let items = |ctx: &Ctx, l: &[Rule]| -> Vec<String> { l.iter().map(|r| ctx.list_item(r)).collect() };

    const W: i32 = 720;
    let mut f = Form::new(owner, t!("Regole", "Rules"), W, 500);
    f.paragraph(
        t!(
            "Le regole assegnano credenziale, colore o icona alle connessioni che soddisfano le condizioni, comprese quelle che arriveranno dal vCenter. Per ogni impostazione vale la prima regola dell'elenco che corrisponde; una credenziale scelta a mano sulla connessione vince sempre.",
            "Rules assign a credential, color or icon to the connections that meet their conditions, including those that will come from vCenter. For each setting the first matching rule in the list applies; a credential chosen by hand on the connection always wins."
        ),
        Some((crate::gfx::glyph::KEY, pal().accent)),
    );
    f.row_list(ID_LIST, 260);
    let first = items(&ctx, &list.borrow());
    f.list_set(ID_LIST, &first, if first.is_empty() { None } else { Some(0) });
    f.button_bar(&[
        (ID_NEW, t!("Nuova…", "New…"), 100),
        (ID_EDIT, t!("Modifica…", "Edit…"), 100),
        (ID_DEL, t!("Elimina", "Delete"), 90),
        (ID_UP, t!("Su", "Up"), 64),
        (ID_DOWN, t!("Giù", "Down"), 64),
        (ID_TOGGLE, t!("Attiva / disattiva", "Enable / disable"), 150),
    ]);
    f.buttons(t!("Salva", "Save"), W);
    f.fit_height(W);

    let (l2, c2) = (list.clone(), ctx.clone());
    f.set_command(Box::new(move |f: &Form, id, code| {
        let sel = f.list_sel(ID_LIST);
        let refresh = |f: &Form, l: &[Rule], sel: Option<usize>| f.list_set(ID_LIST, &items(&c2, l), sel);
        match id {
            _ if id == ID_EDIT || (id == ID_LIST && code == LBN_DBLCLK) => {
                let Some(i) = sel else { return };
                let cur = l2.borrow()[i].clone();
                let all = l2.borrow().clone();
                if let Some(r) = edit_rule(f.hwnd, &c2, &all, Some(i), &cur) {
                    l2.borrow_mut()[i] = r;
                    refresh(f, &l2.borrow(), Some(i));
                }
            }
            ID_NEW => {
                let all = l2.borrow().clone();
                let blank = Rule { conds: vec![Cond::new("domain", Op::Is, "")], ..Default::default() };
                if let Some(r) = edit_rule(f.hwnd, &c2, &all, None, &blank) {
                    l2.borrow_mut().push(r);
                    let n = l2.borrow().len() - 1;
                    refresh(f, &l2.borrow(), Some(n));
                }
            }
            ID_DEL => {
                let Some(i) = sel else { return };
                let title = l2.borrow()[i].title();
                if message_box(f.hwnd, &tf!("Eliminare la regola \"{title}\"?", "Delete the rule \"{title}\"?"), "Omnix", MB_YESNO | MB_ICONQUESTION) == IDYES {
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
            ID_TOGGLE => {
                let Some(i) = sel else { return };
                {
                    let mut l = l2.borrow_mut();
                    l[i].enabled = !l[i].enabled;
                }
                refresh(f, &l2.borrow(), Some(i));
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
    let mut new_rules = list.borrow().clone();
    for r in new_rules.iter_mut().filter(|r| r.id == 0) {
        r.id = store.alloc_id();
    }
    if new_rules == store.rules {
        return false;
    }
    store.rules = new_rules;
    true
}

/// Editor di una regola. `idx` = posizione nell'elenco (None = nuova, va in fondo).
fn edit_rule(owner: HWND, ctx: &Rc<Ctx>, all: &[Rule], idx: Option<usize>, rule: &Rule) -> Option<Rule> {
    const W: i32 = 720;
    let title = if idx.is_none() { t!("Nuova regola", "New rule").to_string() } else { tf!("Regola - {}", "Rule - {}", rule.title()) };
    let mut f = Form::new(owner, &title, W, 700);

    let name = f.row_edit(t!("Nome", "Name"), ID_NAME, &rule.name, 0);
    send(name, EM_SETCUEBANNER, 1, w(t!("vuoto = descrizione automatica", "empty = automatic description")).0.as_ptr() as isize);

    f.section(t!("Se", "If"));
    f.row_combo(t!("Condizioni", "Conditions"), ID_ANY, &[t!("devono essere vere tutte", "all must be true"), t!("ne basta una", "any one is enough")], rule.any as usize, false);
    let ops: Vec<String> = Op::ALL.iter().map(|o| o.label().to_string()).collect();
    // Ogni riga è un gruppo richiudibile: all'inizio se ne vedono 3 (o quelle già usate).
    let mut rows = Vec::new();
    for i in 0..NCOND {
        let g = f.begin_group();
        f.set_collapsible(g);
        rows.push(g);
        let c = rule.conds.get(i).cloned().unwrap_or_default();
        let fsel = ctx.field_keys.iter().position(|k| k.eq_ignore_ascii_case(&c.field)).unwrap_or(0);
        let osel = Op::ALL.iter().position(|o| *o == c.op).unwrap_or(0);
        let e = f.row_cond(ID_FIELD + i as i32, &ctx.field_labels, fsel, ID_OP + i as i32, &ops, osel, ID_VALUE + i as i32, &c.value, ID_PICK + i as i32);
        send(e, EM_SETCUEBANNER, 1, w(t!("valore (… per scegliere)", "value (… to choose)")).0.as_ptr() as isize);
        f.end_group();
    }
    f.row_button_note(
        ID_ADD,
        t!("+ Condizione", "+ Condition"),
        120.0,
        t!(
            "«è» su Dominio e Cartella include sottodomini e sottocartelle. Nessuna condizione = tutte le connessioni.",
            "\"is\" on Domain and Folder includes subdomains and subfolders. No conditions = all connections."
        ),
    );

    f.section(t!("Allora", "Then"));
    let mut cred_items = vec![t!("(non cambiare)", "(don't change)").to_string()];
    cred_items.extend(ctx.creds.iter().map(|c| c.1.clone()));
    let cred_sel = ctx.creds.iter().position(|c| c.0 == rule.credential).map(|p| p + 1).unwrap_or(0);
    f.row_combo_s(t!("Credenziale", "Credential"), ID_CRED, &cred_items, cred_sel);
    let mut ci = vec![None];
    ci.extend(ctx.creds.iter().map(|c| ctx.cred_icons.get(&c.0).copied()));
    f.set_combo_icons(ID_CRED, ci);
    let mut color_items = vec![t!("(non cambiare)", "(don't change)").to_string()];
    color_items.extend(COLORS.iter().map(|c| c.label().to_string()));
    f.row_combo_s(t!("Colore", "Color"), ID_COLOR, &color_items, COLORS.iter().position(|c| c.key == rule.color).map(|p| p + 1).unwrap_or(0));
    let mut sw = vec![None];
    sw.extend(COLORS.iter().map(|c| Some(c.rgb)));
    f.set_combo_swatches(ID_COLOR, sw);
    let mut icon_items = vec![t!("(non cambiare)", "(don't change)").to_string()];
    icon_items.extend(ICONS.iter().map(|i| i.label().to_string()));
    f.row_combo_s(t!("Icona", "Icon"), ID_ICON, &icon_items, ICONS.iter().position(|i| i.key == rule.icon).map(|p| p + 1).unwrap_or(0));
    let mut gi = vec![None];
    gi.extend(ICONS.iter().map(|i| Some(i.glyph)));
    f.set_combo_icons(ID_ICON, gi);

    f.section(t!("Anteprima", "Preview"));
    f.custom(ID_SUMMARY, 20.0, Box::new(|_, _| {}));
    f.row_list(ID_PREVIEW, 140);
    f.buttons(t!("Salva", "Save"), W);
    let shown = rule.conds.len().clamp(NCOND_START, NCOND);
    for &g in &rows[shown..] {
        f.show_group(g, false);
    }
    f.fit_height(W);
    f.enable(ID_ADD, shown < NCOND);
    let shown = Rc::new(std::cell::Cell::new(shown));

    let base = rule.clone();
    let read = {
        let ctx = ctx.clone();
        let base = base.clone();
        move |f: &Form| -> Rule {
            let mut r = base.clone();
            r.name = f.text(ID_NAME).trim().to_string();
            r.any = f.combo_sel(ID_ANY) == 1;
            r.conds = (0..NCOND)
                .map(|i| Cond {
                    field: ctx.field_keys.get(f.combo_sel(ID_FIELD + i as i32)).cloned().unwrap_or_default(),
                    op: Op::ALL[f.combo_sel(ID_OP + i as i32).min(Op::ALL.len() - 1)],
                    value: f.text(ID_VALUE + i as i32).trim().to_string(),
                })
                .filter(|c| !c.field.is_empty())
                .collect();
            r.credential = match f.combo_sel(ID_CRED) {
                0 => 0,
                n => ctx.creds.get(n - 1).map(|c| c.0).unwrap_or(0),
            };
            r.color = match f.combo_sel(ID_COLOR) {
                0 => String::new(),
                n => COLORS.get(n - 1).map(|c| c.key.to_string()).unwrap_or_default(),
            };
            r.icon = match f.combo_sel(ID_ICON) {
                0 => String::new(),
                n => ICONS.get(n - 1).map(|i| i.key.to_string()).unwrap_or_default(),
            };
            r
        }
    };
    let before: Vec<Rule> = all.to_vec();
    let update = {
        let ctx = ctx.clone();
        let read = read.clone();
        move |f: &Form| {
            // Campi e operatori che non servono: disattivati.
            for i in 0..NCOND as i32 {
                let has_field = f.combo_sel(ID_FIELD + i) != 0;
                let needs_value = Op::ALL[f.combo_sel(ID_OP + i).min(Op::ALL.len() - 1)].needs_value();
                f.enable(ID_OP + i, has_field);
                f.enable(ID_VALUE + i, has_field && needs_value);
                f.enable(ID_PICK + i, has_field && needs_value);
            }
            let r = read(f);
            let mut after = before.clone();
            let pos = match idx {
                Some(i) => {
                    after[i] = r;
                    i
                }
                None => {
                    after.push(r);
                    after.len() - 1
                }
            };
            let (summary, items) = preview(&ctx, &before, &after, pos);
            f.set_custom(ID_SUMMARY, Box::new(move |p, rr| p.text(&summary, rr, Font::Body, pal().text_dim, Align::Left)));
            f.list_set(ID_PREVIEW, &items, None);
        }
    };
    update(&f);

    let (ctx2, upd2, read2) = (ctx.clone(), update.clone(), read.clone());
    f.set_command(Box::new(move |f: &Form, id, code| match id {
        ID_ADD => {
            let n = shown.get();
            if n < NCOND {
                f.show_group(rows[n], true);
                shown.set(n + 1);
                f.enable(ID_ADD, n + 1 < NCOND);
            }
        }
        _ if (ID_PICK..ID_PICK + NCOND as i32).contains(&id) => {
            let i = id - ID_PICK;
            let Some(field) = ctx2.field_keys.get(f.combo_sel(ID_FIELD + i)) else { return };
            if pick_value(f, &ctx2.conns, field, ID_VALUE + i) {
                upd2(f);
            }
        }
        _ if code == EN_CHANGE || (code == CBN_SELCHANGE && id != ID_PREVIEW) => upd2(f),
        IDOK_ => {
            let r = read2(f);
            if !r.has_action() {
                message_box(f.hwnd, t!("Scegli almeno cosa deve impostare la regola (credenziale, colore o icona).", "Choose at least what the rule should set (credential, color or icon)."), "Omnix", MB_ICONWARNING);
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
    Some(read(&f))
}

/// Testo riassuntivo e righe dell'anteprima: connessioni che corrispondono e cosa cambia.
fn preview(ctx: &Ctx, before: &[Rule], after: &[Rule], pos: usize) -> (String, Vec<String>) {
    let r = &after[pos];
    let mut conns: Vec<&Connection> = ctx.conns.iter().filter(|c| r.matches(c)).collect();
    conns.sort_by_key(|c| c.display_name().to_lowercase());
    let (mut changed, mut manual, mut earlier) = (0, 0, 0);
    let items: Vec<String> = conns
        .iter()
        .map(|c| {
            let old = rules::credential(before, c).0;
            let (new, by) = rules::credential(after, c);
            let detail = if r.credential == 0 || !r.enabled {
                c.host.clone()
            } else if c.credential_manual {
                manual += 1;
                tf!("{}  (scelta a mano, non cambia)", "{}  (chosen by hand, unchanged)", ctx.cred_name(old))
            } else if !by.is_some_and(|b| std::ptr::eq(b, r)) {
                earlier += 1;
                tf!("{}  (da una regola precedente)", "{}  (from an earlier rule)", ctx.cred_name(new))
            } else if old != new {
                changed += 1;
                format!("{} → {}", ctx.cred_name(old), ctx.cred_name(new))
            } else {
                ctx.cred_name(new)
            };
            format!("{}\t{}", c.display_name(), detail)
        })
        .collect();
    let mut s = match conns.len() {
        0 => t!("Nessuna connessione corrisponde", "No connections match").to_string(),
        1 => t!("1 connessione corrisponde", "1 connection matches").to_string(),
        n => tf!("{n} connessioni corrispondono", "{n} connections match"),
    };
    if !r.enabled {
        s.push_str(t!("  ·  regola disattivata: per ora non ha effetto", "  ·  rule disabled: it has no effect for now"));
    } else if r.credential != 0 {
        let plural = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
        if changed > 0 {
            s.push_str(&format!("  ·  {}", plural(changed, t!("cambia credenziale", "changes credential"), t!("cambiano credenziale", "change credential"))));
        }
        if manual > 0 {
            s.push_str(&format!("  ·  {}", plural(manual, t!("scelta a mano", "chosen by hand"), t!("scelte a mano", "chosen by hand"))));
        }
        if earlier > 0 {
            s.push_str(&format!("  ·  {}", plural(earlier, t!("decisa da una regola precedente", "set by an earlier rule"), t!("decise da una regola precedente", "set by an earlier rule"))));
        }
    }
    (s, items)
}

/// Menu con i valori esistenti del campo; quello scelto va nella casella `edit_id`.
fn pick_value(f: &Form, conns: &[Connection], field: &str, edit_id: i32) -> bool {
    if field.is_empty() {
        return false;
    }
    let values = rules::known_values(conns, field);
    if values.is_empty() {
        message_box(f.hwnd, t!("Nessuna connessione ha un valore per questo campo.", "No connection has a value for this field."), "Omnix", MB_ICONINFORMATION);
        return false;
    }
    let shown: Vec<&(String, usize)> = values.iter().take(40).collect();
    let items: Vec<crate::menu::Item> = shown.iter().enumerate().map(|(n, (v, k))| crate::menu::Item::new(n as u16 + 1, &format!("{v}\t{k}"), true, false)).collect();
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    let Some(sel) = crate::menu::popup(f.hwnd, items, pt.x, pt.y, 320.0) else { return false };
    set_text(f.item(edit_id), &shown[sel as usize - 1].0);
    true
}
