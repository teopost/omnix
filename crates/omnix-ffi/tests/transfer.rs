//! Upload (scp) e download (ssh + script remoto) con i comandi di `ssh.upload`/`ssh.download`,
//! contro un sshd vero: `OMNIX_SSH_TEST=host:porta:utente:chiave_privata` (altrimenti saltato).
#![cfg(not(windows))]

use std::ffi::{CStr, CString};
use std::process::{Command, Stdio};

use omnix_ffi::{omnix_action, omnix_free, omnix_save_connection};
use serde_json::{json, Value};

fn call(p: *mut std::ffi::c_char) -> Value {
    let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    omnix_free(p);
    serde_json::from_str(&s).unwrap()
}

fn act(v: Value) -> Value {
    call(omnix_action(CString::new(v.to_string()).unwrap().as_ptr()))
}

fn run(spec: &Value, stdout: Stdio) -> std::process::Output {
    let mut c = Command::new(spec["program"].as_str().unwrap());
    c.args(spec["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()));
    for (k, v) in spec["env"].as_object().unwrap() {
        c.env(k, v.as_str().unwrap());
    }
    c.stdin(Stdio::null()).stdout(stdout).stderr(Stdio::piped()).output().unwrap()
}

#[test]
fn upload_and_download() {
    let Ok(cfg) = std::env::var("OMNIX_SSH_TEST") else {
        eprintln!("OMNIX_SSH_TEST non impostata: test saltato");
        return;
    };
    let p: Vec<&str> = cfg.split(':').collect();
    let (host, port, user, key) = (p[0], p[1], p[2], p[3]);
    let home = std::env::temp_dir().join(format!("omnix-ffi-xfer-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("OMNIX_TEST_SECRETS", "1");
    let id = call(omnix_save_connection(
        CString::new(json!({"protocol":"ssh","name":"x","host":host,"port":port.parse::<u16>().unwrap(),"username":user,"identity_file":key,
            "extra_args":"-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null"}).to_string()).unwrap().as_ptr(),
    ))["id"].as_u64().unwrap();

    // Cartella remota di prova (il server è questa macchina).
    let remote = home.join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    let local = home.join("a file.txt");
    std::fs::write(&local, b"ciao omnix\n").unwrap();
    let dir = home.join("cartella");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("b.txt"), b"b").unwrap();

    let up = act(json!({"op":"ssh.upload","id":id,"files":[local.display().to_string(), dir.display().to_string()],"dir":remote.display().to_string()}));
    assert_eq!(up["program"], "/usr/bin/scp", "{up}");
    let o = run(&up, Stdio::null());
    assert!(o.status.success(), "scp: {}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(std::fs::read(remote.join("a file.txt")).unwrap(), b"ciao omnix\n");
    assert_eq!(std::fs::read(remote.join("cartella/b.txt")).unwrap(), b"b");

    // Download: cartella dal titolo del terminale, poi cartella scritta, poi file mancante.
    let title = format!("{user}@srv: {}", remote.display());
    let dl = act(json!({"op":"ssh.download","id":id,"name":"a file.txt","title":title}));
    assert_eq!(dl["local_name"], "a file.txt", "{dl}");
    let o = run(&dl, Stdio::piped());
    assert!(o.status.success(), "ssh: {}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(o.stdout, b"ciao omnix\n");

    let dl = act(json!({"op":"ssh.download","id":id,"name":"cartella","dir":remote.display().to_string()}));
    let o = run(&dl, Stdio::piped());
    assert!(String::from_utf8_lossy(&o.stderr).contains("OMNIX:DIR"));
    assert!(o.stdout.len() >= 1024, "tar atteso");

    assert_eq!(act(json!({"op":"ssh.download","id":id,"name":"x.txt","title":"senza cartella"}))["need_dir"], true);
    let dl = act(json!({"op":"ssh.download","id":id,"name":"manca.txt","dir":remote.display().to_string()}));
    let o = run(&dl, Stdio::piped());
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("OMNIX:NOFILE"));

    // Sessione persistente (screen): informazioni nella sessione e «Termina e chiudi».
    let pid = call(omnix_save_connection(
        CString::new(json!({"protocol":"ssh","name":"p","host":host,"port":port.parse::<u16>().unwrap(),"username":user,"identity_file":key,"persist":"screen",
            "extra_args":"-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null"}).to_string()).unwrap().as_ptr(),
    ))["id"].as_u64().unwrap();
    let spec = call(omnix_ffi::omnix_session(pid, 2));
    let name = spec["persist"]["name"].as_str().unwrap().to_string();
    assert_eq!(name, format!("omnix-{pid}-2"), "{spec}");
    assert_eq!(spec["persist"]["markers"].as_array().unwrap().len(), 3);
    assert!(spec["command"].as_str().unwrap().contains(&name));
    assert!(Command::new("screen").args(["-dmS", &name, "sleep", "300"]).status().unwrap().success());
    let alive = || String::from_utf8_lossy(&Command::new("screen").arg("-ls").output().unwrap().stdout).contains(&format!(".{name}"));
    assert!(alive());
    let k = act(json!({"op":"ssh.persist.kill","id":pid,"tab":2}));
    assert_eq!(k["name"], name.as_str());
    let o = run(&k, Stdio::null());
    assert!(o.status.success(), "kill: {}", String::from_utf8_lossy(&o.stderr));
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!alive(), "sessione screen ancora attiva");
    let _ = std::fs::remove_dir_all(&home);
}
