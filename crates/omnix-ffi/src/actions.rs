//! `omnix_action`: operazioni sui dati per l'app Swift, una sola funzione C con JSON
//! `{"op": "...", ...}` → risultato JSON o `{"error"}`. La logica sta in omnix-core
//! (`tree`, `store`, `creds`), la stessa dell'app Windows.

use std::ffi::c_char;

use serde_json::{json, Value};

use omnix_core::commands::{self, Kind};
use omnix_core::creds::Credential;
use omnix_core::store::{Connection, Gateway, Store, Workspace, WorkspaceItem};
use omnix_core::tree::DeleteMode;
use omnix_core::{look, t, tf};

use crate::{arg, load, out};

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn u(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(Value::as_u64).unwrap_or(0)
}

fn ids(v: &Value) -> Vec<u64> {
    v.get("ids").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default()
}

fn save(store: &Store) -> Result<(), String> {
    store.save().map_err(|e| e.to_string())
}

/// Unisce i campi JSON a un valore serializzabile (gli altri campi restano com'erano).
fn merge<T: serde::Serialize + serde::de::DeserializeOwned>(cur: &T, patch: &Value) -> Result<T, String> {
    let mut v = serde_json::to_value(cur).map_err(|e| e.to_string())?;
    if let (Some(dst), Some(src)) = (v.as_object_mut(), patch.as_object()) {
        for (k, val) in src {
            if k != "id" && k != "op" && k != "password" {
                dst.insert(k.clone(), val.clone());
            }
        }
    }
    serde_json::from_value(v).map_err(|e| e.to_string())
}

/// Cartelle degli elementi (profili o spazi di lavoro) e cartelle create a mano di una sezione.
fn sec_folders<'a>(store: &'a mut Store, sec: &str) -> Result<(Vec<&'a mut String>, &'a mut Vec<String>), String> {
    match sec {
        "cred" => Ok((store.credentials.iter_mut().map(|c| &mut c.folder).filter(|f| !f.is_empty()).collect(), &mut store.cred_folders)),
        "ws" => Ok((store.workspaces.iter_mut().map(|w| &mut w.folder).filter(|f| !f.is_empty()).collect(), &mut store.ws_folders)),
        _ => Err("sezione sconosciuta".into()),
    }
}

/// Colori e icone delle cartelle di una sezione.
fn sec_styles<'a>(store: &'a mut Store, sec: &str) -> &'a mut omnix_core::look::FolderStyles {
    match sec {
        "cred" => &mut store.cred_styles,
        _ => &mut store.ws_styles,
    }
}

fn cred_view(store: &Store, c: &Credential) -> Value {
    json!({
        "id": c.id,
        "name": c.name,
        "folder": c.folder,
        "username": c.username,
        "domain": c.domain,
        "source": c.source,
        "op_ref": c.op_ref,
        "op_label": c.op_label,
        "summary": c.summary(),
        "has_password": c.has_local_password(),
        "used_by": store.connections.iter().filter(|x| x.credential == c.id).count(),
    })
}

fn gw_view(store: &Store, g: &Gateway) -> Value {
    json!({
        "id": g.id,
        "name": g.name,
        "host": g.host,
        "port": g.port,
        "username": g.username,
        "credential": g.credential,
        "identity_file": g.identity_file,
        "via": g.via,
        "has_password": g.has_password(),
        "route": omnix_core::gateway::spec_for(store, g.id).map(|s| s.map(|s| s.label).unwrap_or_default()).unwrap_or_else(|e| e),
        "used_by": store.connections.iter().filter(|c| c.ssh_gateway == g.id).count(),
    })
}

fn ws_view(store: &Store, w: &Workspace) -> Value {
    json!({
        "id": w.id,
        "name": w.name,
        "folder": w.folder,
        "favorite": w.favorite,
        "active": w.active,
        "last_used": w.last_used,
        "items": w.items.iter().map(|i| i.conn).filter(|id| store.get(*id).is_some()).collect::<Vec<_>>(),
    })
}

fn kind_key(k: Kind) -> &'static str {
    match k {
        Kind::RemoteOutput => "remote_output",
        Kind::RemoteTerminal => "remote_terminal",
        Kind::LocalOutput => "local_output",
        Kind::LocalConsole => "local_console",
        Kind::LocalLaunch => "local_launch",
    }
}

/// Comandi locali scritti per Windows (PowerShell, cmd, .exe): fuori da Windows non hanno senso.
fn portable(c: &commands::Command) -> bool {
    if cfg!(windows) || c.kind.remote() {
        return true;
    }
    let t = c.template.to_lowercase();
    !(t.contains("powershell") || t.contains(".exe") || t.starts_with("cmd ") || t.contains("cmd /c"))
}

/// Il comando adattato al sistema (ping -t su Windows = continuo; su macOS -t è il timeout).
fn adapt(template: &str) -> String {
    if cfg!(windows) {
        return template.to_string();
    }
    template.replace("ping -t ", "ping ")
}

/// Sincronizza una sorgente vCenter (rete: può durare). Aggiorna esito e data.
fn vc_sync(id: u64) -> Result<Value, String> {
    let store = load()?;
    let src = store.vcenters.iter().find(|v| v.id == id).cloned().ok_or_else(|| t!("Sorgente vCenter non trovata.", "vCenter source not found.").to_string())?;
    let cred = store.credential(src.credential).cloned().ok_or_else(|| {
        tf!("{} «{}»: nessun profilo di credenziali impostato.", "{} \"{}\": no credential profile set.", src.kind.label(), src.name)
    })?;
    drop(store);
    let result = omnix_core::vcenter::fetch(&src, &cred);
    // Si rilegge: nel frattempo i dati possono essere cambiati.
    let mut store = load()?;
    let out = match result {
        Ok(inv) => {
            let mut src = src.clone();
            src.esxi = inv.esxi;
            let vms = &inv.vms;
            let st = omnix_core::vcenter::apply(&mut store, &src, vms);
            let summary = inv.summary(&st);
            if let Some(v) = store.vcenters.iter_mut().find(|v| v.id == id) {
                v.esxi = inv.esxi;
                v.last_sync = omnix_core::platform::now_label();
                v.last_result = summary.clone();
            }
            save(&store)?;
            Ok(json!({ "summary": tf!("{} «{}» sincronizzato: {} VM, {}", "{} \"{}\" synced: {} VMs, {}", src.kind.label(), src.name, vms.len() - st.skipped, summary) }))
        }
        Err(e) => {
            if let Some(v) = store.vcenters.iter_mut().find(|v| v.id == id) {
                v.last_sync = omnix_core::platform::now_label();
                v.last_result = tf!("errore: {e}", "error: {e}");
            }
            let _ = store.save();
            Err(tf!("Sincronizzazione di «{}» non riuscita: {e}", "Sync of \"{}\" failed: {e}", src.name))
        }
    };
    out
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn onepassword(op: &str, v: &Value) -> Result<Value, String> {
    use omnix_core::onepass;
    let mode = onepass::active_mode();
    let refresh = v.get("refresh").and_then(Value::as_bool).unwrap_or(false);
    match op {
        "op.vaults" => {
            let mut vaults = onepass::cache(mode).vaults;
            if vaults.is_empty() || refresh {
                vaults = onepass::refresh_vaults(mode).map_err(op_hint)?;
            }
            Ok(json!({ "vaults": vaults }))
        }
        "op.items" => {
            let id = s(v, "vault");
            let vault = if id.is_empty() { None } else { onepass::cache(mode).vaults.into_iter().find(|x| x.id == id) };
            let cached = if refresh { None } else { onepass::cache(mode).items_of(vault.as_ref().map(|x| x.id.as_str())) };
            let items = match cached {
                Some(i) => i,
                None => {
                    onepass::refresh_items(mode, vault.as_ref()).map_err(op_hint)?;
                    onepass::cache(mode).items_of(vault.as_ref().map(|x| x.id.as_str())).unwrap_or_default()
                }
            };
            Ok(json!({ "items": items.iter().filter(|i| !i.is_ssh_key()).map(|i| json!({
                "vault": i.vault, "id": i.id, "title": i.title, "vault_name": i.vault_name, "username": i.username,
                "reference": i.link().reference(), "label": i.link().label(),
            })).collect::<Vec<_>>() }))
        }
        // Verifica di un profilo (anche non salvato): utente e se la password si legge.
        _ => {
            let store = load()?;
            let base = store.credential(u(v, "id")).cloned().unwrap_or_default();
            let c = merge(&base, v)?;
            let r = c.resolve(true).map_err(op_hint)?;
            let user = if r.domain.is_empty() { r.username.clone() } else { format!("{}\\{}", r.domain, r.username) };
            Ok(json!({ "user": user, "password_len": r.password.map(|p| p.chars().count()).unwrap_or(0) }))
        }
    }
}

/// Utente o password di una connessione da copiare (come «Copia negli appunti» su Windows):
/// dalla credenziale effettiva (profilo, 1Password, regole) o da quelli propri.
fn conn_copy(id: u64, password: bool) -> Result<Value, String> {
    let store = load()?;
    let c = store.get(id).cloned().ok_or_else(|| tf!("Connessione {} non trovata.", "Connection {} not found.", id))?;
    let cred = store.credential_for(&c).0;
    drop(store);
    let (user, domain, pw) = match cred {
        Some(cr) => {
            let r = cr.resolve(password).map_err(op_hint)?;
            (r.username, r.domain, r.password)
        }
        None => (c.username.clone(), c.domain.clone(), if password { c.password() } else { None }),
    };
    let name = c.display_name();
    if password {
        let pw = pw.filter(|p| !p.is_empty()).ok_or_else(|| tf!("{}: nessuna password salvata.", "{}: no saved password.", name))?;
        Ok(json!({ "text": pw }))
    } else {
        let u = match (domain.is_empty(), user.is_empty()) {
            (_, true) => return Err(tf!("{}: nessun nome utente impostato.", "{}: no username set.", name)),
            (true, false) => user,
            (false, false) => format!("{domain}\\{user}"),
        };
        Ok(json!({ "text": u }))
    }
}

/// Sul Mac la CLI `op` di solito manca: si dice come installarla.
fn op_hint(e: String) -> String {
    if cfg!(target_vendor = "apple") && e.contains("(op)") {
        tf!(
            "{e}\n\nInstalla la CLI di 1Password (brew install 1password-cli) e in 1Password › Impostazioni › Sviluppatore attiva «Integra con la CLI di 1Password».",
            "{e}\n\nInstall the 1Password CLI (brew install 1password-cli) and in 1Password › Settings › Developer enable \"Integrate with 1Password CLI\"."
        )
    } else {
        e
    }
}

fn act(v: &Value) -> Result<Value, String> {
    let op = s(v, "op");
    // Impostazioni che non richiedono il file dati leggibile.
    if op == "data.check" {
        let dir = std::path::PathBuf::from(s(v, "dir"));
        let f = dir.join("connections.json");
        let readable = std::fs::read(&f).ok().map(|b| serde_json::from_slice::<Store>(&b).is_ok());
        return Ok(json!({ "exists": f.exists(), "readable": readable.unwrap_or(false), "current": Store::path().display().to_string() }));
    }
    #[cfg(not(windows))]
    if let Some(r) = crate::sshterm::key_action(op, v) {
        return r;
    }
    if op == "vc.sync" {
        return vc_sync(u(v, "id"));
    }
    // 1Password: vault ed elementi (solo metadati) dalla cache, o riletti con `refresh`.
    // Notifiche di fine comando: riga del cursore → comando digitato / prompt della shell.
    if op == "term.line" {
        use omnix_core::shell::*;
        let line = s(v, "line");
        return Ok(json!({ "command": command_of(line), "prompt": looks_like_prompt(line), "user_prompt": is_user_prompt(line) }));
    }
    if op == "term.finished" {
        let cmd = s(v, "command");
        let short: String = cmd.chars().take(40).collect();
        let ell = if cmd.chars().count() > 40 { "…" } else { "" };
        let d = omnix_core::shell::human_duration(u(v, "secs"));
        return Ok(json!({ "text": tf!("«{short}{ell}» terminato dopo {d}", "\"{short}{ell}\" finished after {d}") }));
    }
    if op == "ssh.upload" || op == "ssh.download" || op == "ssh.persist.kill" {
        return crate::transfer(v);
    }
    if op == "conn.copy" {
        return conn_copy(u(v, "id"), s(v, "what") == "password");
    }
    if op == "op.vaults" || op == "op.items" || op == "cred.test" {
        return onepassword(op, v);
    }
    let mut store = load()?;
    Ok(match op {
        // ---------------------------------------------------------------- cartelle
        "folder.create" => {
            let p = store.create_folder(s(v, "parent"), s(v, "name"))?;
            save(&store)?;
            json!({ "path": p })
        }
        "folder.rename" => {
            let p = store.rename_folder(s(v, "path"), s(v, "name"))?;
            save(&store)?;
            json!({ "path": p })
        }
        "folder.move" => {
            let p = store.move_folder(s(v, "path"), s(v, "target"))?;
            save(&store)?;
            json!({ "path": p })
        }
        "folder.info" => {
            let ids = store.connections_in(s(v, "path"));
            let synced = ids.iter().filter(|id| store.get(**id).is_some_and(|c| c.is_synced())).count();
            json!({ "connections": ids.len(), "synced": synced })
        }
        "folder.delete" => {
            let mode = if s(v, "mode") == "all" { DeleteMode::All } else { DeleteMode::MoveUp };
            let d = store.delete_folder(s(v, "path"), mode);
            save(&store)?;
            json!({ "moved": d.moved, "deleted": d.deleted, "synced_kept": d.synced_kept })
        }
        "folder.style" => {
            store.set_folder_style(s(v, "path"), s(v, "color"), s(v, "icon"));
            save(&store)?;
            json!({ "ok": true })
        }
        // ------------------------------------------- cartelle di credenziali e spazi di lavoro
        // sec = "cred" | "ws". Cartelle = quelle create a mano + quelle dei profili/spazi (con
        // tutti i livelli intermedi), come su Windows.
        "secfolder.list" => {
            let (items, manual) = sec_folders(&mut store, s(v, "sec"))?;
            let mut all: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
            for f in items.iter().map(|f| f.trim_matches('/').to_string()).chain(manual.iter().cloned()) {
                let mut p = f.as_str();
                while !p.is_empty() {
                    all.insert(p.to_string());
                    p = omnix_core::tree::parent_folder(p);
                }
            }
            json!({ "folders": all.into_iter().collect::<Vec<_>>() })
        }
        "secfolder.create" => {
            let name = s(v, "name").trim().replace('/', "-");
            if name.is_empty() {
                return Err(t!("La cartella deve avere un nome.", "The folder needs a name.").into());
            }
            let parent = s(v, "parent").trim_matches('/').to_string();
            let path = if parent.is_empty() { name.clone() } else { format!("{parent}/{name}") };
            let (items, manual) = sec_folders(&mut store, s(v, "sec"))?;
            let exists = manual.iter().any(|f| f.eq_ignore_ascii_case(&path))
                || items.iter().any(|f| { let f = f.trim_matches('/'); f.eq_ignore_ascii_case(&path) || f.to_lowercase().starts_with(&format!("{}/", path.to_lowercase())) });
            if exists {
                return Err(tf!("La cartella «{name}» esiste già.", "The folder \"{name}\" already exists."));
            }
            manual.push(path.clone());
            save(&store)?;
            json!({ "path": path })
        }
        "secfolder.rename" => {
            let path = s(v, "path").trim_matches('/').to_string();
            let name = s(v, "name").trim().replace('/', "-");
            if name.is_empty() {
                return Err(t!("La cartella deve avere un nome.", "The folder needs a name.").into());
            }
            let parent = omnix_core::tree::parent_folder(&path).to_string();
            let new_path = if parent.is_empty() { name.clone() } else { format!("{parent}/{name}") };
            let inside = |g: &str| g == path || g.starts_with(&format!("{path}/"));
            let re = |g: &str| format!("{new_path}{}", &g[path.len()..]);
            let (items, manual) = sec_folders(&mut store, s(v, "sec"))?;
            if !new_path.eq_ignore_ascii_case(&path) && (manual.iter().any(|f| f.eq_ignore_ascii_case(&new_path)) || items.iter().any(|f| f.trim_matches('/').eq_ignore_ascii_case(&new_path))) {
                return Err(tf!("Esiste già una cartella «{name}».", "A folder named \"{name}\" already exists."));
            }
            for f in items.into_iter().chain(manual.iter_mut()) {
                let g = f.trim_matches('/').to_string();
                if inside(&g) {
                    *f = re(&g);
                }
            }
            omnix_core::look::repath_styles(sec_styles(&mut store, s(v, "sec")), &path, &new_path);
            save(&store)?;
            json!({ "path": new_path })
        }
        "secfolder.delete" => {
            // I profili/spazi contenuti non si eliminano: salgono di un livello.
            let path = s(v, "path").trim_matches('/').to_string();
            let parent = omnix_core::tree::parent_folder(&path).to_string();
            let inside = |g: &str| g == path || g.starts_with(&format!("{path}/"));
            let up = |g: &str| {
                let rest = g[path.len()..].trim_start_matches('/');
                match (parent.is_empty(), rest.is_empty()) {
                    (_, true) => parent.clone(),
                    (true, false) => rest.to_string(),
                    (false, false) => format!("{parent}/{rest}"),
                }
            };
            let (items, manual) = sec_folders(&mut store, s(v, "sec"))?;
            let mut moved = 0;
            for f in items {
                let g = f.trim_matches('/').to_string();
                if inside(&g) {
                    *f = up(&g);
                    moved += 1;
                }
            }
            manual.retain(|f| f != &path);
            for f in manual.iter_mut() {
                if inside(f) {
                    *f = up(f);
                }
            }
            manual.retain(|f| !f.is_empty());
            manual.dedup();
            omnix_core::look::lift_styles(sec_styles(&mut store, s(v, "sec")), &path);
            save(&store)?;
            json!({ "moved": moved })
        }
        "secfolder.count" => {
            let path = s(v, "path").trim_matches('/').to_string();
            let (items, _) = sec_folders(&mut store, s(v, "sec"))?;
            let n = items.iter().filter(|f| { let g = f.trim_matches('/'); g == path || g.starts_with(&format!("{path}/")) }).count();
            json!({ "count": n })
        }
        "secfolder.put" => {
            // Sposta profili/spazi (ids) nella cartella `folder` ("" = fuori dalle cartelle).
            let ids: Vec<u64> = v.get("ids").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
            let folder = s(v, "folder").trim_matches('/').to_string();
            match s(v, "sec") {
                "cred" => store.credentials.iter_mut().filter(|c| ids.contains(&c.id)).for_each(|c| c.folder = folder.clone()),
                _ => store.workspaces.iter_mut().filter(|w| ids.contains(&w.id)).for_each(|w| w.folder = folder.clone()),
            }
            save(&store)?;
            json!({ "ok": true })
        }
        // Ordine alfabetico (come «Ordina alfabeticamente» su Windows).
        "sort.alpha" => {
            match s(v, "what") {
                "creds" => store.credentials.sort_by_key(|c| c.name.to_lowercase()),
                "ws" => store.workspaces.sort_by_key(|w| w.name.to_lowercase()),
                "gws" => store.gateways.sort_by_key(|g| g.name.to_lowercase()),
                "favs" => store.fav_order.clear(),
                "folder" => {
                    store.order.remove(s(v, "path"));
                }
                _ => return Err("sort.alpha: what?".into()),
            }
            save(&store)?;
            json!({ "ok": true })
        }
        // ---------------------------------------------------------------- connessioni
        "conn.get" => {
            let c = store.get(u(v, "id")).ok_or_else(|| tf!("Connessione {} non trovata.", "Connection {} not found.", u(v, "id")))?;
            let vm_rows = c.vm.as_ref().map(|vm| vm.detail_rows().into_iter().map(|(k, l, v)| json!({ "key": k, "label": l, "value": v })).collect::<Vec<_>>());
            json!({ "connection": c, "has_password": c.has_password(), "vm_rows": vm_rows })
        }
        "conn.move" => {
            let (moved, synced) = store.move_connections(&ids(v), s(v, "target"));
            save(&store)?;
            json!({ "moved": moved, "synced": synced })
        }
        "conn.duplicate" => {
            let id = store.duplicate_connection(u(v, "id")).ok_or_else(|| t!("Connessione non trovata.", "Connection not found.").to_string())?;
            save(&store)?;
            json!({ "id": id })
        }
        "conn.delete" => {
            let list = ids(v);
            for id in &list {
                store.remove(*id);
            }
            save(&store)?;
            json!({ "deleted": list.len() })
        }
        // ---------------------------------------------------------------- credenziali
        "cred.list" => json!({ "credentials": store.credentials.iter().map(|c| cred_view(&store, c)).collect::<Vec<_>>() }),
        "cred.save" => {
            let id = u(v, "id");
            let mut c = if id == 0 {
                Credential { id: store.alloc_id(), ..Default::default() }
            } else {
                store.credential(id).cloned().ok_or_else(|| t!("Profilo non trovato.", "Profile not found.").to_string())?
            };
            let old_ref = c.op_ref.clone();
            c = merge(&c, v)?;
            if c.op_ref != old_ref && v.get("op_public_key").is_none() {
                // Altro elemento: la chiave pubblica del precedente non vale più.
                c.op_public_key.clear();
            }
            if c.name.trim().is_empty() {
                return Err(t!("Il profilo deve avere un nome.", "The profile needs a name.").into());
            }
            if let Some(pw) = v.get("password").and_then(Value::as_str) {
                c.set_local_password(Some(pw).filter(|p| !p.is_empty()));
            }
            let id = c.id;
            match store.credentials.iter_mut().find(|x| x.id == id) {
                Some(x) => *x = c,
                None => store.credentials.push(c),
            }
            save(&store)?;
            json!({ "id": id })
        }
        "cred.duplicate" => {
            let src = store.credential(u(v, "id")).cloned().ok_or_else(|| t!("Profilo non trovato.", "Profile not found.").to_string())?;
            let mut c = src.clone();
            c.id = store.alloc_id();
            c.name = tf!("{} (copia)", "{} (copy)", src.name);
            if let Some(pw) = src.local_password() {
                c.set_local_password(Some(&pw));
            }
            let id = c.id;
            store.credentials.push(c);
            save(&store)?;
            json!({ "id": id })
        }
        // Più connessioni insieme (menu contestuale): credenziale (0 = automatica), gateway SSH
        // (0 = nessuno), elemento 1Password (null = scollega).
        "conn.bulk" => {
            let list = ids(v);
            let cred = v.get("credential").and_then(Value::as_u64);
            let gw = v.get("ssh_gateway").and_then(Value::as_u64);
            let link = match v.get("op_link") {
                Some(Value::Null) => Some(None),
                Some(l) => Some(Some(serde_json::from_value::<omnix_core::onepass::OpLink>(l.clone()).map_err(|e| e.to_string())?)),
                None => None,
            };
            for c in store.connections.iter_mut().filter(|c| list.contains(&c.id)) {
                if let Some(cid) = cred {
                    c.credential = cid;
                    c.credential_manual = cid != 0;
                    c.op_link = None;
                }
                if let Some(g) = gw {
                    c.ssh_gateway = g;
                }
                if let Some(l) = &link {
                    c.op_link = l.clone();
                    // Come su Windows: elemento collegato = credential_manual falso.
                    c.credential_manual = false;
                    if l.is_some() {
                        c.credential = 0;
                    }
                }
            }
            save(&store)?;
            json!({ "ok": true })
        }
        "cred.delete" => {
            store.remove_credential(u(v, "id"));
            save(&store)?;
            json!({ "ok": true })
        }
        // ---------------------------------------------------------------- gateway SSH
        "gw.list" => json!({ "gateways": store.gateways.iter().map(|g| gw_view(&store, g)).collect::<Vec<_>>() }),
        "gw.save" => {
            let id = u(v, "id");
            let mut g = if id == 0 { Gateway { id: store.alloc_id(), ..Default::default() } } else {
                store.gateway(id).cloned().ok_or_else(|| t!("Gateway non trovato.", "Gateway not found.").to_string())?
            };
            g = merge(&g, v)?;
            if g.name.trim().is_empty() {
                g.name = g.host.trim().to_string();
            }
            if g.host.trim().is_empty() {
                return Err(t!("Il gateway deve avere un host.", "The gateway needs a host.").into());
            }
            if let Some(pw) = v.get("password").and_then(Value::as_str) {
                g.set_password(Some(pw).filter(|p| !p.is_empty()));
            }
            let id = g.id;
            match store.gateways.iter_mut().find(|x| x.id == id) {
                Some(x) => *x = g,
                None => store.gateways.push(g),
            }
            // La catena non deve tornare su se stessa.
            if let Err(e) = omnix_core::gateway::spec_for(&store, id) {
                return Err(e);
            }
            save(&store)?;
            json!({ "id": id })
        }
        "gw.delete" => {
            store.remove_gateway(u(v, "id"));
            save(&store)?;
            json!({ "ok": true })
        }
        // ---------------------------------------------------------------- comandi e Wake-on-LAN
        "cmd.list" => json!({
            "commands": store.commands.iter().map(|c| json!({
                "name": c.name, "kind": kind_key(c.kind), "template": c.template, "protocols": c.protocols, "confirm": c.confirm,
                "portable": portable(c),
            })).collect::<Vec<_>>(),
            "help": commands::placeholder_help(),
            "missing_defaults": commands::defaults().iter().filter(|d| portable(d) && !store.commands.iter().any(|c| c.template.trim() == d.template.trim())).count(),
        }),
        "cmd.save" => {
            let list: Vec<commands::Command> = serde_json::from_value(v.get("commands").cloned().unwrap_or(json!([]))).map_err(|e| e.to_string())?;
            // I comandi solo Windows (nascosti qui) restano in fondo all'elenco.
            let hidden: Vec<commands::Command> = store.commands.iter().filter(|c| !portable(c)).cloned().collect();
            store.commands = list.into_iter().chain(hidden).collect();
            save(&store)?;
            json!({ "ok": true })
        }
        "cmd.restore" => {
            for d in commands::defaults() {
                if portable(&d) && !store.commands.iter().any(|c| c.template.trim() == d.template.trim()) {
                    store.commands.push(d);
                }
            }
            save(&store)?;
            json!({ "ok": true })
        }
        // Comandi del menu di una connessione (indice nell'elenco completo).
        "cmd.for" => {
            let c = crate::find_conn(&store, u(v, "id")).ok_or_else(|| t!("Connessione non trovata.", "Connection not found.").to_string())?;
            json!({
                "commands": store.commands.iter().enumerate().filter(|(_, x)| portable(x) && x.applies(&c))
                    .map(|(i, x)| json!({ "index": i, "name": x.name, "kind": kind_key(x.kind), "confirm": x.confirm })).collect::<Vec<_>>(),
                "wol": commands::wol_applies(&c) && commands::parse_mac(&c.mac).is_some(),
            })
        }
        // Riga di comando (per `sh -c`) che esegue il comando `index` sulla connessione `id`.
        "cmd.prepare" => {
            let c = crate::find_conn(&store, u(v, "id")).ok_or_else(|| t!("Connessione non trovata.", "Connection not found.").to_string())?;
            let cmd = store.commands.get(u(v, "index") as usize).cloned().ok_or_else(|| t!("Comando non trovato.", "Command not found.").to_string())?;
            let text = commands::expand(&c, &adapt(&cmd.template));
            let mut env = serde_json::Map::new();
            let line = if cmd.kind.remote() {
                let mut c2 = c.clone();
                let (cred, _) = store.credential_for(&c);
                if let Some(cr) = &cred {
                    if let Some(u) = cr.quick_username().filter(|u| !u.is_empty()).or_else(|| cr.resolve(false).ok().map(|r| r.username).filter(|u| !u.is_empty())) {
                        c2.username = u;
                    }
                    c2.protocol = omnix_core::store::Protocol::Ssh;
                    cr.prepare_ssh(&mut c2)?;
                    c2.protocol = c.protocol;
                }
                let gw = crate::gateway_for(&store, &c)?;
                let via = match &gw {
                    Some(g) => Some((g.write_conf()?, g.alias.clone())),
                    None => None,
                };
                if let Some(g) = &gw {
                    crate::hops_env_pub(&mut env, g);
                }
                if let Some(a) = crate::askpass_for_pub(&c2, cred.as_ref()) {
                    env.insert("OMNIX_ASKPASS".into(), a.into());
                    env.insert("OMNIX_ASKPASS_NONCE".into(), format!("cmd-{}-{}", std::process::id(), now()).into());
                    env.insert("SSH_ASKPASS_REQUIRE".into(), "force".into());
                }
                omnix_core::ssh::unix_remote_command(&c2, via.as_ref().map(|(f, a)| (f.as_str(), a.as_str())), &text, cmd.kind == Kind::RemoteTerminal)
            } else {
                text.clone()
            };
            json!({ "name": cmd.name, "kind": kind_key(cmd.kind), "command": line, "text": text, "confirm": cmd.confirm, "env": env, "title": format!("{} · {}", cmd.name, c.display_name()) })
        }
        "wol" => {
            let mut done = Vec::new();
            let mut errors = Vec::new();
            for id in ids(v) {
                let Some(c) = crate::find_conn(&store, id) else { continue };
                match commands::wake(&c) {
                    Ok(to) => done.push(format!("{} → {to}", c.display_name())),
                    Err(e) => errors.push(format!("{}: {e}", c.display_name())),
                }
            }
            json!({ "sent": done, "errors": errors })
        }
        // ---------------------------------------------------------------- spazi di lavoro
        "ws.list" => json!({ "workspaces": store.workspaces.iter().map(|w| ws_view(&store, w)).collect::<Vec<_>>() }),
        "ws.save" => {
            let id = u(v, "id");
            let mut w = if id == 0 { Workspace { id: store.alloc_id(), ..Default::default() } } else {
                store.workspaces.iter().find(|w| w.id == id).cloned().ok_or_else(|| t!("Spazio di lavoro non trovato.", "Workspace not found.").to_string())?
            };
            if let Some(n) = v.get("name").and_then(Value::as_str) {
                w.name = n.trim().to_string();
            }
            if let Some(f) = v.get("folder").and_then(Value::as_str) {
                w.folder = omnix_core::tree::norm_group(f);
            }
            if let Some(f) = v.get("favorite").and_then(Value::as_bool) {
                w.favorite = f;
            }
            if let Some(items) = v.get("items").and_then(Value::as_array) {
                w.items = items.iter().filter_map(Value::as_u64).filter(|id| store.get(*id).is_some()).map(|conn| WorkspaceItem { conn, window: None }).collect();
                w.active = u(v, "active");
            }
            if w.name.is_empty() {
                return Err(t!("Lo spazio di lavoro deve avere un nome.", "The workspace needs a name.").into());
            }
            let id = w.id;
            match store.workspaces.iter_mut().find(|x| x.id == id) {
                Some(x) => *x = w,
                None => store.workspaces.push(w),
            }
            save(&store)?;
            json!({ "id": id })
        }
        // Aggiunge o toglie connessioni.
        "ws.toggle" => {
            let id = u(v, "id");
            let conns = ids(v);
            let w = store.workspaces.iter_mut().find(|w| w.id == id).ok_or_else(|| t!("Spazio di lavoro non trovato.", "Workspace not found.").to_string())?;
            let add = conns.iter().any(|c| !w.items.iter().any(|i| i.conn == *c));
            if add {
                for c in conns {
                    if !w.items.iter().any(|i| i.conn == c) {
                        w.items.push(WorkspaceItem { conn: c, window: None });
                    }
                }
            } else {
                w.items.retain(|i| !conns.contains(&i.conn));
            }
            save(&store)?;
            json!({ "added": add })
        }
        "ws.delete" => {
            let id = u(v, "id");
            store.workspaces.retain(|w| w.id != id);
            save(&store)?;
            json!({ "ok": true })
        }
        "ws.used" => {
            if let Some(w) = store.workspaces.iter_mut().find(|w| w.id == u(v, "id")) {
                w.last_used = now();
            }
            save(&store)?;
            json!({ "ok": true })
        }
        // ---------------------------------------------------------------- sessione precedente
        "session.last" => json!({
            "reopen": store.ui.reopen_last,
            "items": store.ui.last_session.iter().map(|i| i.conn).filter(|id| store.get(*id).is_some()).collect::<Vec<_>>(),
            "active": store.ui.last_active,
        }),
        "session.remember" => {
            store.ui.last_session = ids(v).into_iter().filter(|id| !crate::is_adhoc(*id)).map(|conn| WorkspaceItem { conn, window: None }).collect();
            store.ui.last_active = u(v, "active");
            save(&store)?;
            json!({ "ok": true })
        }
        // ---------------------------------------------------------------- connessione rapida
        "quick.parse" => {
            let mut c = Connection::quick(s(v, "text")).ok_or_else(|| t!("Scrivi un host: utente@host per SSH, host per RDP, vnc://host per VNC.",
                "Type a host: user@host for SSH, host for RDP, vnc://host for VNC.").to_string())?;
            if let Some(p) = v.get("protocol").and_then(Value::as_str).filter(|p| !p.is_empty()) {
                let proto: omnix_core::store::Protocol = serde_json::from_value(json!(p)).map_err(|e| e.to_string())?;
                if proto != c.protocol {
                    let port_default = c.port == c.protocol.default_port();
                    c.protocol = proto;
                    if port_default {
                        c.port = proto.default_port();
                    }
                }
            }
            if !c.credential_manual {
                // Senza utente decidono le regole (profilo di credenziali).
                let (cr, _) = store.credential_for(&c);
                c.credential = cr.map(|c| c.id).unwrap_or(0);
                c.credential_manual = c.credential != 0;
            }
            let c = crate::add_adhoc(c);
            json!({ "connection": crate::adhoc_view(&store, &c) })
        }
        // Salva una connessione al volo nel file dati.
        "quick.keep" => {
            let mut c = crate::find_conn(&store, u(v, "id")).ok_or_else(|| t!("Connessione non trovata.", "Connection not found.").to_string())?;
            c.id = store.alloc_id();
            if let Some(g) = v.get("group").and_then(Value::as_str) {
                c.group = omnix_core::tree::norm_group(g);
            }
            let id = c.id;
            store.upsert(c);
            save(&store)?;
            json!({ "id": id })
        }
        // ---------------------------------------------------------------- regole
        "rules.list" => {
            use omnix_core::rules;
            let mut fields: Vec<Value> = rules::FIELDS.iter().map(|(k, _)| json!({ "key": k, "label": rules::field_label(k) })).collect();
            for a in rules::known_attributes(&store.connections) {
                let k = format!("{}{a}", rules::ATTR_PREFIX);
                fields.push(json!({ "key": k, "label": rules::field_label(&k) }));
            }
            json!({
                "rules": store.rules.iter().map(|r| {
                    let mut x = serde_json::to_value(r).unwrap_or(Value::Null);
                    x["title"] = json!(r.title());
                    x["matches"] = json!(store.connections.iter().filter(|c| r.matches(c)).count());
                    x
                }).collect::<Vec<_>>(),
                "fields": fields,
                "ops": rules::Op::ALL.iter().map(|o| json!({ "key": o, "label": o.label(), "needs_value": o.needs_value() })).collect::<Vec<_>>(),
            })
        }
        "rules.values" => {
            let vals = omnix_core::rules::known_values(&store.connections, s(v, "field"));
            json!({ "values": vals.into_iter().take(60).map(|(v, n)| json!({ "value": v, "count": n })).collect::<Vec<_>>() })
        }
        // Connessioni a cui si applica una regola (anteprima nell'editor).
        "rules.preview" => {
            let r: omnix_core::rules::Rule = serde_json::from_value(v.get("rule").cloned().unwrap_or(json!({}))).map_err(|e| e.to_string())?;
            let hits: Vec<String> = store.connections.iter().filter(|c| r.matches(c)).map(|c| c.display_name()).collect();
            json!({ "count": hits.len(), "names": hits.into_iter().take(12).collect::<Vec<_>>(), "title": r.title() })
        }
        "rules.save" => {
            let mut list: Vec<omnix_core::rules::Rule> = serde_json::from_value(v.get("rules").cloned().unwrap_or(json!([]))).map_err(|e| e.to_string())?;
            for r in &mut list {
                if r.id == 0 {
                    r.id = store.alloc_id();
                }
            }
            store.rules = list;
            save(&store)?;
            json!({ "ok": true })
        }
        // ---------------------------------------------------------------- vCenter
        "vc.list" => json!({
            "sources": store.vcenters.iter().map(|s| {
                let mut x = serde_json::to_value(s).unwrap_or(Value::Null);
                x["count"] = json!(store.connections.iter().filter(|c| c.source.starts_with(&format!("vc:{}:", s.id))).count());
                x
            }).collect::<Vec<_>>(),
            "group_by": omnix_core::vcenter::GroupBy::ALL.iter().map(|g| json!({ "key": g, "label": g.label() })).collect::<Vec<_>>(),
            "missing": omnix_core::vcenter::MissingAttr::ALL.iter().map(|g| json!({ "key": g, "label": g.label() })).collect::<Vec<_>>(),
        }),
        "vc.save" => {
            let id = u(v, "id");
            let mut src = if id == 0 { omnix_core::vcenter::VcenterSource { id: store.alloc_id(), ..Default::default() } } else {
                store.vcenters.iter().find(|x| x.id == id).cloned().ok_or_else(|| t!("Sorgente vCenter non trovata.", "vCenter source not found.").to_string())?
            };
            src = merge(&src, v)?;
            if src.url.trim().is_empty() {
                return Err(t!("Indica l'indirizzo del vCenter.", "Enter the vCenter address.").into());
            }
            let id = src.id;
            match store.vcenters.iter_mut().find(|x| x.id == id) {
                Some(x) => *x = src,
                None => store.vcenters.push(src),
            }
            save(&store)?;
            json!({ "id": id })
        }
        // keep = le connessioni importate restano (diventano manuali); altrimenti si eliminano.
        "vc.delete" => {
            let id = u(v, "id");
            let keep = v.get("keep").and_then(Value::as_bool).unwrap_or(true);
            let prefix = format!("vc:{id}:");
            let ids: Vec<u64> = store.connections.iter().filter(|c| c.source.starts_with(&prefix)).map(|c| c.id).collect();
            for cid in ids {
                if !keep {
                    store.remove(cid);
                } else if let Some(c) = store.connections.iter_mut().find(|c| c.id == cid) {
                    c.source.clear();
                }
            }
            store.vcenters.retain(|x| x.id != id);
            save(&store)?;
            json!({ "ok": true })
        }
        // Custom attribute del vCenter (per il raggruppamento): richiede la rete.
        "vc.attributes" => {
            // Anche da una sorgente non ancora salvata o modificata: valgono i dati della maschera.
            let base = store.vcenters.iter().find(|x| x.id == u(v, "id")).cloned().unwrap_or_default();
            let src = merge(&base, v)?;
            if src.url.trim().is_empty() {
                return Err(t!("Indica l'indirizzo del vCenter.", "Enter the vCenter address.").into());
            }
            let cred = store.credential(src.credential).cloned().ok_or_else(|| t!("Scegli un profilo di credenziali.", "Choose a credential profile.").to_string())?;
            json!({ "attributes": omnix_core::vcenter::list_attributes(&src, &cred)? })
        }
        "vc.auto" => json!({ "ids": store.vcenters.iter().filter(|v| v.sync_on_start).map(|v| v.id).collect::<Vec<_>>() }),
        // ---------------------------------------------------------------- importazione
        "import.csv" => {
            let list = omnix_core::import::import_csv(s(v, "path"))?;
            let n = omnix_core::import::merge_csv(&mut store, list);
            save(&store)?;
            json!({ "message": tf!("Importate {n} connessioni.", "Imported {n} connections.") })
        }
        "import.rdm.check" => {
            let r = omnix_core::import::import_rdm(s(v, "path"), "RDM")?;
            json!({ "with_password": r.with_password, "connections": r.connections.len(), "credentials": r.credentials.len() })
        }
        "import.rdm" => {
            let mut r = omnix_core::import::import_rdm(s(v, "path"), "RDM")?;
            let csv = s(v, "csv");
            let matched = if csv.is_empty() { None } else { Some(omnix_core::import::apply_rdm_csv(&mut r, csv)?) };
            let (with_pw, skipped) = (r.with_password, r.skipped.clone());
            let m = omnix_core::import::merge_rdm(&mut store, r);
            save(&store)?;
            json!({ "message": m.message(with_pw, &skipped, matched.as_ref(), t!("Portachiavi", "Keychain")), "added": m.added })
        }
        // ---------------------------------------------------------------- aspetto del terminale
        "term.get" => {
            use omnix_core::termstyle;
            json!({
                "style": store.terminal,
                "schemes": termstyle::SCHEMES.iter().map(|sc| json!({
                    "name": sc.name, "label": sc.label(), "fg": sc.fg, "bg": sc.bg, "cursor": sc.cursor, "ansi": sc.ansi,
                })).collect::<Vec<_>>(),
            })
        }
        "term.set" => {
            store.terminal = merge(&store.terminal, v.get("style").unwrap_or(&json!({})))?;
            save(&store)?;
            json!({ "ok": true })
        }
        // Cartella aperta/chiusa nell'albero (condiviso con Windows: ui.collapsed).
        "ui.collapse" => {
            let key = s(v, "key").to_string();
            let closed = v.get("collapsed").and_then(Value::as_bool).unwrap_or(true);
            store.ui.collapsed.retain(|k| *k != key);
            if closed {
                store.ui.collapsed.push(key);
            }
            save(&store)?;
            json!({ "ok": true })
        }
        // ---------------------------------------------------------------- elenchi per l'interfaccia
        "meta" => json!({
            "colors": look::COLORS.iter().map(|c| json!({ "key": c.key, "name": c.label(), "hex": format!("#{:06X}", c.rgb) })).collect::<Vec<_>>(),
            "icons": look::ICONS.iter().map(|i| json!({ "key": i.key, "name": t!(i.name, i.name_en) })).collect::<Vec<_>>(),
            "credentials": store.credentials.iter().map(|c| json!({ "id": c.id, "name": c.name, "folder": c.folder, "summary": c.summary() })).collect::<Vec<_>>(),
            "gateways": store.gateways.iter().map(|g| json!({ "id": g.id, "name": g.name })).collect::<Vec<_>>(),
        }),
        // ---------------------------------------------------------------- impostazioni
        "settings.get" => {
            let (bdir, keep) = Store::backup_settings();
            json!({
                "lang": store.ui.lang,
                "data_path": Store::path().display().to_string(),
                "custom_dir": Store::custom_dir().map(|p| p.display().to_string()),
                "backup_dir": bdir.map(|p| p.display().to_string()),
                "backup_dir_effective": Store::backup_dir().display().to_string(),
                "backup_keep": keep,
                "reopen_last": store.ui.reopen_last,
                "rdp_drop_manual": store.ui.rdp_drop_manual,
                "rdp_no_server_check": store.ui.rdp_no_server_check,
                "rdp_no_retry": store.ui.rdp_no_retry,
                "notify_off": store.ui.notify_off,
            })
        }
        "settings.set" => {
            if let Some(l) = v.get("lang").and_then(Value::as_str) {
                store.ui.lang = l.to_string();
                save(&store)?;
                crate::apply_language(&store);
            }
            let mut changed = false;
            for (key, field) in [
                ("reopen_last", &mut store.ui.reopen_last),
                ("rdp_drop_manual", &mut store.ui.rdp_drop_manual),
                ("rdp_no_server_check", &mut store.ui.rdp_no_server_check),
                ("rdp_no_retry", &mut store.ui.rdp_no_retry),
                ("notify_off", &mut store.ui.notify_off),
            ] {
                if let Some(b) = v.get(key).and_then(Value::as_bool) {
                    *field = b;
                    changed = true;
                }
            }
            if changed {
                save(&store)?;
            }
            if v.get("backup_keep").is_some() || v.get("backup_dir").is_some() {
                let (cur_dir, cur_keep) = Store::backup_settings();
                let dir = match v.get("backup_dir") {
                    Some(Value::String(d)) if !d.is_empty() => Some(std::path::PathBuf::from(d)),
                    Some(_) => None,
                    None => cur_dir,
                };
                let keep = v.get("backup_keep").and_then(Value::as_u64).map(|k| k.max(1) as usize).unwrap_or(cur_keep);
                Store::set_backup_settings(dir.as_deref(), keep).map_err(|e| e.to_string())?;
            }
            json!({ "ok": true })
        }
        // Sposta i dati in un'altra cartella (None = quella locale). mode: "use" = usa il file
        // già presente là; "replace" = lo sostituisce con i dati attuali (copia in backup).
        "data.move" => {
            let dir = Some(s(v, "dir")).filter(|d| !d.is_empty()).map(std::path::PathBuf::from);
            let new_path = dir.as_ref().map(|d| d.join("connections.json")).unwrap_or_else(Store::default_path);
            if new_path.exists() && s(v, "mode") != "use" {
                let bdir = new_path.with_file_name("backup");
                let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                std::fs::create_dir_all(&bdir).map_err(|e| e.to_string())?;
                std::fs::copy(&new_path, bdir.join(format!("connections-sostituito-{stamp}.json"))).map_err(|e| e.to_string())?;
            }
            if let Some(d) = &dir {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            Store::set_custom_dir(dir.as_deref()).map_err(|e| e.to_string())?;
            if s(v, "mode") != "use" || !new_path.exists() {
                save(&store)?;
            }
            json!({ "data_path": Store::path().display().to_string() })
        }
        other => return Err(format!("operazione sconosciuta: {other}")),
    })
}

/// Esegue un'operazione: `{"op": ..., ...}` → JSON (con "error" se non riesce).
#[no_mangle]
pub extern "C" fn omnix_action(json: *const c_char) -> *mut c_char {
    let v: Value = match serde_json::from_str(&arg(json)) {
        Ok(v) => v,
        Err(e) => return out(json!({ "error": e.to_string() })),
    };
    out(act(&v).unwrap_or_else(|e| json!({ "error": e })))
}
