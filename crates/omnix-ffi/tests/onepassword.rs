//! Verifica dei profili di credenziali e selettore 1Password attraverso `omnix_action`.

use std::ffi::{CStr, CString};

use omnix_ffi::*;
use serde_json::{json, Value};

fn act(v: Value) -> Value {
    let p = omnix_action(CString::new(v.to_string()).unwrap().as_ptr());
    let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    omnix_free(p);
    serde_json::from_str(&s).unwrap()
}

#[test]
fn credential_test_and_op_picker() {
    let home = std::env::temp_dir().join(format!("omnix-ffi-op-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("OMNIX_TEST_SECRETS", "1");
    omnix_set_language(CString::new("en").unwrap().as_ptr());

    // Profilo locale salvato con password: la verifica la trova.
    let id = act(json!({"op":"cred.save","id":0,"name":"admin","username":"root","domain":"ACME","source":"local","password":"s3cret"}))["id"].as_u64().unwrap();
    let r = act(json!({"op":"cred.test","id":id}));
    assert_eq!(r["user"], "ACME\\root", "{r}");
    assert_eq!(r["password_len"], 6, "{r}");
    // Bozza non salvata (altro utente) sullo stesso profilo.
    let r = act(json!({"op":"cred.test","id":id,"username":"admin","domain":""}));
    assert_eq!(r["user"], "admin", "{r}");

    // 1Password senza riferimento: errore chiaro.
    let r = act(json!({"op":"cred.test","id":0,"name":"op","source":"1password","op_ref":""}));
    assert!(r["error"].as_str().unwrap_or("").contains("no linked 1Password item"), "{r}");

    // Il nome dell'elemento scelto si salva con il riferimento.
    act(json!({"op":"cred.save","id":id,"source":"1password","op_ref":"op://v1/i1","op_label":"Infra › admin.tdr"}));
    let list = act(json!({"op":"cred.list"}));
    let c = list["credentials"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap().clone();
    assert_eq!(c["op_label"], "Infra › admin.tdr", "{c}");

    // Senza CLI `op` il selettore lo dice (con le istruzioni sul Mac).
    if !["/opt/homebrew/bin/op", "/usr/local/bin/op", "/usr/bin/op"].iter().any(|p| std::path::Path::new(p).exists()) {
        let r = act(json!({"op":"op.vaults","refresh":true}));
        let e = r["error"].as_str().unwrap_or("");
        assert!(e.contains("(op)"), "{r}");
        if cfg!(target_vendor = "apple") {
            assert!(e.contains("brew install 1password-cli"), "{r}");
        }
    }
    let _ = std::fs::remove_dir_all(&home);
}
