//! SSH e VNC attraverso un gateway SSH vero (ProxyJump e tunnel `ssh -L`). Serve un gateway
//! raggiungibile con una chiave e, dietro, un server VNC:
//!
//!   OMNIX_GW_TEST=gwhost:gwport:utente:chiave:vnchost:vncport cargo test -p omnix-ffi --test remote_gateway -- --nocapture
//!
//! `vnchost` è il nome del server visto dal gateway (es. il nome del container nella rete
//! Docker). Senza la variabile il test non fa nulla.

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use omnix_ffi::*;
use serde_json::{json, Value};

static EVENTS: Mutex<Vec<(i32, String)>> = Mutex::new(Vec::new());

extern "C" fn on_event(_ctx: *mut c_void, ev: i32, text: *const c_char) {
    let s = unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned();
    if ev != 2 {
        eprintln!("evento {ev}: {s}");
    }
    EVENTS.lock().unwrap().push((ev, s));
}

fn wait_event(ev: i32, secs: u64) -> Option<String> {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(secs) {
        {
            let g = EVENTS.lock().unwrap();
            if let Some((_, s)) = g.iter().find(|(e, _)| *e == ev) {
                return Some(s.clone());
            }
            if let Some((_, s)) = g.iter().find(|(e, _)| *e == 3) {
                panic!("connessione fallita: {s}");
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

fn call(p: *mut c_char) -> Value {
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
fn through_gateway() {
    let Ok(t) = std::env::var("OMNIX_GW_TEST") else {
        eprintln!("OMNIX_GW_TEST non impostata: test saltato");
        return;
    };
    let p: Vec<&str> = t.split(':').collect();
    let [gw_host, gw_port, user, key, vnc_host, vnc_port] = p[..] else { panic!("formato: gwhost:gwport:utente:chiave:vnchost:vncport") };

    let home = std::env::temp_dir().join(format!("omnix-gw-test-{}", std::process::id()));
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    // Nessuna domanda sulla chiave dell'host (l'askpass sarebbe questo eseguibile di test).
    std::fs::write(home.join(".ssh/config"), "StrictHostKeyChecking no\nUserKnownHostsFile /dev/null\nLogLevel ERROR\nBatchMode yes\n").unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("OMNIX_TEST_SECRETS", "1");
    omnix_set_language(CString::new("en").unwrap().as_ptr());

    let gw = act(json!({"op":"gw.save","id":0,"name":"lab-gw","host":gw_host,"port":gw_port.parse::<u16>().unwrap(),"username":user,"identity_file":key}))["id"].as_u64().unwrap();

    // SSH: ProxyJump verso il gateway stesso (visto da dentro: localhost).
    let id = call(omnix_save_connection(CString::new(json!({"id":0,"protocol":"ssh","name":"inner","host":"localhost","username":user,"identity_file":key,"ssh_gateway":gw}).to_string()).unwrap().as_ptr()))["id"].as_u64().unwrap();
    let s = call(omnix_session(id, 1));
    let cmd = s["command"].as_str().unwrap().to_string();
    eprintln!("{cmd}");
    let out = std::process::Command::new("/bin/sh").arg("-c").arg(format!("{} 'echo omnix-ok-$(hostname)'", cmd.trim_start_matches("exec "))).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    eprintln!("ssh: {text} {}", String::from_utf8_lossy(&out.stderr));
    assert!(text.contains("omnix-ok-"), "ProxyJump non riuscito");

    // VNC dietro al gateway: tunnel locale.
    let id = call(omnix_save_connection(CString::new(json!({"id":0,"protocol":"vnc","name":"desk","host":vnc_host,"port":vnc_port.parse::<u16>().unwrap(),"ssh_gateway":gw}).to_string()).unwrap().as_ptr()))["id"].as_u64().unwrap();
    let spec = CString::new(json!({"id":id,"width":1280,"height":800,"scale":100}).to_string()).unwrap();
    let h = omnix_remote_open(spec.as_ptr(), on_event, std::ptr::null_mut());
    let status = wait_event(9, 10).expect("STATUS del tunnel");
    assert!(status.contains("lab-gw"), "{status}");
    wait_event(1, 60).expect("CONNECTED");
    wait_event(2, 30).expect("FRAME");
    let (mut w, mut hh) = (0u32, 0u32);
    omnix_remote_frame(h, std::ptr::null_mut(), 0, &mut w, &mut hh);
    eprintln!("desktop {w}x{hh} via gateway");
    assert!(w >= 640 && hh >= 480);
    omnix_remote_close(h);
    let _ = std::fs::remove_dir_all(&home);
}
