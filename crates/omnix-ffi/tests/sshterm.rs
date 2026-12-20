//! Terminale SSH integrato (russh), contro un server vero: attivo con
//! `OMNIX_SSH_TEST=host:porta:utente:chiave_privata`. Collegamento diretto, chiave dell'host
//! ricordata, poi lo stesso server usato anche come gateway (direct-tcpip verso se stesso).
#![cfg(not(windows))]

use std::ffi::{c_void, CStr, CString};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use omnix_ffi::sshterm::{omnix_term_close, omnix_term_hostkey, omnix_term_open, omnix_term_resize, omnix_term_write, Term, EV_DATA, EV_HOSTKEY};
use omnix_ffi::{omnix_action, omnix_free, omnix_save_connection, EV_CLOSED, EV_CONNECTED};
use serde_json::{json, Value};

static EVENTS: Mutex<Vec<(i32, Vec<u8>)>> = Mutex::new(Vec::new());
static HANDLE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

extern "C" fn on_event(_: *mut c_void, ev: i32, data: *const u8, len: usize) {
    let bytes = unsafe { std::slice::from_raw_parts(data, len) }.to_vec();
    if ev == EV_HOSTKEY {
        let h = HANDLE.load(std::sync::atomic::Ordering::SeqCst);
        std::thread::spawn(move || omnix_term_hostkey(h as *mut Term, true, true));
    }
    EVENTS.lock().unwrap().push((ev, bytes));
}

fn call(p: *mut std::ffi::c_char) -> Value {
    let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    omnix_free(p);
    serde_json::from_str(&s).unwrap()
}

fn output() -> String {
    EVENTS.lock().unwrap().iter().filter(|(e, _)| *e == EV_DATA).map(|(_, d)| String::from_utf8_lossy(d).into_owned()).collect()
}

fn wait(f: impl Fn() -> bool, secs: u64) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

fn session(id: u64, expect_hostkey: bool) {
    EVENTS.lock().unwrap().clear();
    let spec = CString::new(json!({"id": id, "cols": 100, "rows": 30}).to_string()).unwrap();
    let h = omnix_term_open(spec.as_ptr(), on_event, std::ptr::null_mut());
    HANDLE.store(h as usize, std::sync::atomic::Ordering::SeqCst);
    let ok = wait(|| EVENTS.lock().unwrap().iter().any(|(e, _)| *e == EV_CONNECTED || *e == EV_CLOSED), 20);
    let evs: Vec<(i32, String)> = EVENTS.lock().unwrap().iter().map(|(e, d)| (*e, String::from_utf8_lossy(d).into_owned())).collect();
    assert!(ok && evs.iter().any(|(e, _)| *e == EV_CONNECTED), "non connesso: {evs:?}");
    assert_eq!(evs.iter().any(|(e, _)| *e == EV_HOSTKEY), expect_hostkey, "{evs:?}");
    omnix_term_resize(h, 120, 40);
    let cmd = b"echo omnix-$((40+2)) $(tput cols)\n";
    omnix_term_write(h, cmd.as_ptr(), cmd.len());
    assert!(wait(|| output().contains("omnix-42 120"), 10), "output: {}", output());
    let exit = b"exit\n";
    omnix_term_write(h, exit.as_ptr(), exit.len());
    assert!(wait(|| EVENTS.lock().unwrap().iter().any(|(e, _)| *e == EV_CLOSED), 10), "chiusura");
    omnix_term_close(h);
}

#[test]
fn ssh_terminal() {
    let Ok(cfg) = std::env::var("OMNIX_SSH_TEST") else {
        eprintln!("OMNIX_SSH_TEST non impostata: test saltato");
        return;
    };
    let p: Vec<&str> = cfg.split(':').collect();
    let (host, port, user, key) = (p[0], p[1].parse::<u16>().unwrap(), p[2], p[3]);
    let home = std::env::temp_dir().join(format!("omnix-ffi-ssh-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("OMNIX_TEST_SECRETS", "1");

    let save = |v: Value| call(omnix_save_connection(CString::new(v.to_string()).unwrap().as_ptr()))["id"].as_u64().unwrap();
    let direct = save(json!({"id":0,"protocol":"ssh","name":"diretto","host":host,"port":port,"username":user,"identity_file":key}));
    session(direct, true);
    // Chiave dell'host ricordata: nessuna domanda.
    session(direct, false);

    // Stesso server come gateway, destinazione 127.0.0.1 vista dal gateway.
    let gw = call(omnix_action(CString::new(json!({"op":"gw.save","id":0,"name":"gw","host":host,"port":port,"username":user,"identity_file":key}).to_string()).unwrap().as_ptr()))["id"].as_u64().unwrap();
    let via = save(json!({"id":0,"protocol":"ssh","name":"via","host":"127.0.0.1","port":port,"username":user,"identity_file":key,"ssh_gateway":gw}));
    session(via, false); // stesso host e porta, chiave già confermata
    let _ = std::fs::remove_dir_all(&home);
}
