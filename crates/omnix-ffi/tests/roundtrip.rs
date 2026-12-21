//! Percorso completo dell'interfaccia C con una cartella dati temporanea: salva, rilegge,
//! prepara la sessione, elimina.

use std::ffi::{CStr, CString};

use omnix_ffi::*;
use serde_json::Value;

fn call(p: *mut std::ffi::c_char) -> Value {
    let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    omnix_free(p);
    serde_json::from_str(&s).unwrap()
}

#[test]
fn save_load_session_delete() {
    let home = std::env::temp_dir().join(format!("omnix-ffi-test-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("OMNIX_TEST_SECRETS", "1");
    let lang = CString::new("en").unwrap();
    omnix_set_language(lang.as_ptr());

    let patch = CString::new(r#"{"id":0,"protocol":"ssh","name":"web01","group":"Customers/ACME","host":"web01.acme.test","port":2222,"username":"deploy","persist":"tmux"}"#).unwrap();
    let r = call(omnix_save_connection(patch.as_ptr()));
    let id = r["id"].as_u64().expect("id");

    let lib = call(omnix_load());
    assert!(lib["data_path"].as_str().unwrap().starts_with(home.to_str().unwrap()));
    let c = &lib["connections"][0];
    assert_eq!((c["name"].as_str(), c["port"].as_u64(), c["persist"].as_str()), (Some("web01"), Some(2222), Some("tmux")));
    let folders: Vec<&str> = lib["folders"].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap()).collect();
    assert_eq!(folders, ["Customers", "Customers/ACME"]);

    let s = call(omnix_session(id, 1));
    assert_eq!(s["kind"], "terminal");
    let cmd = s["command"].as_str().unwrap();
    assert!(cmd.starts_with("exec ssh -p 2222 -o ServerAliveInterval=30 -t deploy@web01.acme.test"), "{cmd}");
    assert!(cmd.contains(&format!("omnix-{id}")));
    assert!(s["env"].get("OMNIX_ASKPASS").is_none(), "nessuna password salvata");

    // Aggiornare un campo non tocca gli altri.
    let patch = CString::new(format!(r#"{{"id":{id},"favorite":true}}"#)).unwrap();
    call(omnix_save_connection(patch.as_ptr()));
    let lib = call(omnix_load());
    assert_eq!(lib["connections"][0]["favorite"], true);
    assert_eq!(lib["connections"][0]["host"], "web01.acme.test");

    // Cartelle e spostamenti con omnix_action.
    let act = |j: String| call(omnix_action(CString::new(j).unwrap().as_ptr()));
    assert_eq!(act(r#"{"op":"folder.create","parent":"Customers","name":"Lab"}"#.into())["path"], "Customers/Lab");
    assert!(act(r#"{"op":"folder.create","parent":"Customers","name":"Lab"}"#.into())["error"].is_string());
    assert_eq!(act(format!(r#"{{"op":"conn.move","ids":[{id}],"target":"Customers/Lab"}}"#))["moved"], 1);
    assert_eq!(act(r#"{"op":"folder.rename","path":"Customers/Lab","name":"Test"}"#.into())["path"], "Customers/Test");
    act(r#"{"op":"folder.style","path":"Customers/Test","color":"red","icon":""}"#.into());
    let lib = call(omnix_load());
    assert_eq!(lib["connections"][0]["group"], "Customers/Test");
    assert_eq!(lib["connections"][0]["color"], "#E5484D", "colore ereditato dalla cartella");
    let dup = act(format!(r#"{{"op":"conn.duplicate","id":{id}}}"#))["id"].as_u64().unwrap();
    assert_eq!(act(r#"{"op":"folder.info","path":"Customers"}"#.into())["connections"], 2);
    assert_eq!(act(r#"{"op":"folder.delete","path":"Customers/Test","mode":"move_up"}"#.into())["moved"], 2);
    assert_eq!(call(omnix_load())["connections"][0]["group"], "Customers");
    act(format!(r#"{{"op":"conn.delete","ids":[{dup}]}}"#));
    let cred = act(r#"{"op":"cred.save","id":0,"name":"ACME admin","username":"admin","password":"pw"}"#.into())["id"].as_u64().unwrap();
    let creds = act(r#"{"op":"cred.list"}"#.into());
    assert_eq!(creds["credentials"][0]["has_password"], true);
    act(format!(r#"{{"op":"cred.delete","id":{cred}}}"#));
    assert!(act(r#"{"op":"meta"}"#.into())["colors"].as_array().unwrap().len() >= 10);

    let r = call(omnix_delete_connection(id));
    assert_eq!(r["ok"], true);
    assert_eq!(call(omnix_load())["connections"].as_array().unwrap().len(), 0);
    let _ = std::fs::remove_dir_all(&home);
}
