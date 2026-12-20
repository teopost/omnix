//! Gateway SSH, comandi, spazi di lavoro, connessione rapida e sessione precedente attraverso
//! `omnix_action` e `omnix_session`, con una cartella dati temporanea.

use std::ffi::{CStr, CString};

use omnix_ffi::*;
use serde_json::{json, Value};

fn call(p: *mut std::ffi::c_char) -> Value {
    let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    omnix_free(p);
    serde_json::from_str(&s).unwrap()
}

fn act(v: Value) -> Value {
    let r = call(omnix_action(CString::new(v.to_string()).unwrap().as_ptr()));
    assert!(r.get("error").is_none(), "{v} → {r}");
    r
}

#[test]
fn gateways_commands_workspaces_quick() {
    let home = std::env::temp_dir().join(format!("omnix-ffi-features-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("OMNIX_TEST_SECRETS", "1");
    omnix_set_language(CString::new("en").unwrap().as_ptr());

    // Gateway a due salti: dmz → bastion.
    let dmz = act(json!({"op":"gw.save","id":0,"name":"dmz","host":"dmz.example","port":2222,"username":"jump","password":"pw1"}))["id"].as_u64().unwrap();
    let bastion = act(json!({"op":"gw.save","id":0,"name":"bastion","host":"bastion.example","username":"ops","via":dmz}))["id"].as_u64().unwrap();
    let gws = act(json!({"op":"gw.list"}));
    let b = gws["gateways"].as_array().unwrap().iter().find(|g| g["id"] == bastion).unwrap();
    assert_eq!(b["route"], "dmz › bastion");
    let d = gws["gateways"].as_array().unwrap().iter().find(|g| g["id"] == dmz).unwrap();
    assert_eq!(d["has_password"], true);
    // Anello rifiutato.
    let r = call(omnix_action(CString::new(json!({"op":"gw.save","id":dmz,"via":bastion}).to_string()).unwrap().as_ptr()));
    assert!(r.get("error").is_some());

    let id = call(omnix_save_connection(CString::new(json!({"id":0,"protocol":"ssh","name":"db","host":"db.internal","username":"root","ssh_gateway":bastion,"mac":"00:11:22:33:44:55"}).to_string()).unwrap().as_ptr()))["id"].as_u64().unwrap();
    let s = call(omnix_session(id, 1));
    let cmd = s["command"].as_str().unwrap();
    assert!(cmd.starts_with("exec ssh -F ") && cmd.contains(&format!("-J omnix-gw-{bastion}")) && cmd.ends_with("root@db.internal"), "{cmd}");
    assert_eq!(s["via"], "dmz › bastion");
    let hops = s["env"]["OMNIX_ASKPASS_HOPS"].as_str().unwrap();
    assert!(hops.contains("ops\tbastion.example") && hops.contains("jump\tdmz.example\tomnix-gw"), "{hops}");
    assert!(s["env"]["OMNIX_ASKPASS_NONCE"].is_string());
    // ssh accetta il file generato: ProxyJump verso il gateway, e il gateway passa dal primo.
    if std::path::Path::new("/usr/bin/ssh").exists() {
        let conf = cmd.split_whitespace().nth(3).unwrap().trim_matches('\'');
        let g = std::process::Command::new("/usr/bin/ssh").args(["-G", "-F", conf, "-J", &format!("omnix-gw-{bastion}"), "root@db.internal"]).output().unwrap();
        let out = String::from_utf8_lossy(&g.stdout).to_lowercase();
        assert!(g.status.success() && out.contains(&format!("proxyjump omnix-gw-{bastion}")), "{out}");
        let g = std::process::Command::new("/usr/bin/ssh").args(["-G", "-F", conf, &format!("omnix-gw-{bastion}")]).output().unwrap();
        let out = String::from_utf8_lossy(&g.stdout).to_lowercase();
        assert!(out.contains("hostname bastion.example") && out.contains("user ops") && out.contains(&format!("proxyjump omnix-gw-{dmz}")), "{out}");
    }

    // Comandi: quelli per Windows nascosti, ping adattato, ssh con il gateway.
    let list = act(json!({"op":"cmd.for","id":id}));
    assert_eq!(list["wol"], true);
    let cmds = list["commands"].as_array().unwrap();
    assert!(cmds.iter().all(|c| !c["name"].as_str().unwrap().contains("port")), "{cmds:?}");
    let df = cmds.iter().find(|c| c["kind"] == "remote_output").unwrap();
    let p = act(json!({"op":"cmd.prepare","id":id,"index":df["index"]}));
    assert!(p["command"].as_str().unwrap().contains(&format!("-J omnix-gw-{bastion}")), "{p}");
    assert!(p["command"].as_str().unwrap().ends_with("root@db.internal 'df -h'"), "{p}");
    let ping = cmds.iter().find(|c| c["name"] == "Ping").unwrap();
    assert_eq!(act(json!({"op":"cmd.prepare","id":id,"index":ping["index"]}))["command"], "ping db.internal");
    // Salvataggio dell'elenco: i comandi solo Windows restano.
    let all = act(json!({"op":"cmd.list"}));
    let visible: Vec<Value> = all["commands"].as_array().unwrap().iter().filter(|c| c["portable"] == true).cloned().collect();
    let total = all["commands"].as_array().unwrap().len();
    act(json!({"op":"cmd.save","commands":visible[..visible.len()-1]}));
    assert_eq!(act(json!({"op":"cmd.list"}))["commands"].as_array().unwrap().len(), total - 1);
    act(json!({"op":"cmd.restore"}));
    assert_eq!(act(json!({"op":"cmd.list"}))["commands"].as_array().unwrap().len(), total);

    // Spazi di lavoro e sessione precedente.
    let ws = act(json!({"op":"ws.save","id":0,"name":"Nightly","items":[id, 9999],"active":id}))["id"].as_u64().unwrap();
    let l = act(json!({"op":"ws.list"}));
    assert_eq!(l["workspaces"][0]["items"], json!([id]));
    assert_eq!(act(json!({"op":"ws.toggle","id":ws,"ids":[id]}))["added"], false);
    assert_eq!(act(json!({"op":"ws.list"}))["workspaces"][0]["items"], json!([]));
    act(json!({"op":"settings.set","reopen_last":true}));
    act(json!({"op":"session.remember","ids":[id],"active":id}));
    let last = act(json!({"op":"session.last"}));
    assert_eq!((last["reopen"].as_bool(), last["items"].clone()), (Some(true), json!([id])));

    // Connessione rapida: non salvata finché non la si tiene.
    let q = act(json!({"op":"quick.parse","text":"admin@10.0.0.5:2200"}));
    let qid = q["connection"]["id"].as_u64().unwrap();
    assert_eq!((q["connection"]["protocol"].as_str(), q["connection"]["port"].as_u64()), (Some("ssh"), Some(2200)));
    let s = call(omnix_session(qid, 1));
    assert!(s["command"].as_str().unwrap().contains("admin@10.0.0.5"), "{s}");
    let n = call(omnix_load())["connections"].as_array().unwrap().len();
    let kept = act(json!({"op":"quick.keep","id":qid,"group":"Lab"}))["id"].as_u64().unwrap();
    assert!(kept < 1 << 60);
    assert_eq!(call(omnix_load())["connections"].as_array().unwrap().len(), n + 1);
    let v = act(json!({"op":"quick.parse","text":"10.0.0.9","protocol":"vnc"}));
    assert_eq!(v["connection"]["port"], 5900);

    // Eliminando il gateway la connessione torna diretta.
    act(json!({"op":"gw.delete","id":bastion}));
    let s = call(omnix_session(id, 1));
    assert!(!s["command"].as_str().unwrap().contains("-J"));

    let _ = std::fs::remove_dir_all(&home);
}
