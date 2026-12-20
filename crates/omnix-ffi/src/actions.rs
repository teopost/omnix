//! `omnix_action`: operazioni sui dati per l'app Swift, una sola funzione C con JSON
//! `{"op": "...", ...}` → risultato JSON o `{"error"}`. La logica sta in omnix-core
//! (`tree`, `store`, `creds`), la stessa dell'app Windows.

use std::ffi::c_char;

use serde_json::{json, Value};

use omnix_core::creds::Credential;
use omnix_core::store::Store;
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
        "has_password": c.local_password().is_some(),
        "used_by": store.connections.iter().filter(|x| x.credential == c.id).count(),
    })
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
        // ---------------------------------------------------------------- connessioni
        "conn.get" => {
            let c = store.get(u(v, "id")).ok_or_else(|| tf!("Connessione {} non trovata.", "Connection {} not found.", u(v, "id")))?;
            json!({ "connection": c, "has_password": c.password().is_some() })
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
                let c = Credential { id: store.credentials.iter().map(|c| c.id).max().unwrap_or(0) + 1, ..Default::default() };
                c
            } else {
                store.credential(id).cloned().ok_or_else(|| t!("Profilo non trovato.", "Profile not found.").to_string())?
            };
            c = merge(&c, v)?;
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
        "cred.delete" => {
            store.remove_credential(u(v, "id"));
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
            })
        }
        "settings.set" => {
            if let Some(l) = v.get("lang").and_then(Value::as_str) {
                store.ui.lang = l.to_string();
                save(&store)?;
                crate::apply_language(&store);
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
