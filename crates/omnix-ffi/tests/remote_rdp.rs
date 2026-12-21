//! Sessione RDP (IronRDP) attraverso l'interfaccia C contro un server vero. Serve un server:
//!
//!   OMNIX_RDP_TEST=host:porta:utente:password cargo test -p omnix-ffi --test remote_rdp -- --nocapture
//!
//! Per esempio con xrdp in Docker:
//!   docker run -d --name omnix-xrdp -p 127.0.0.1:33890:3389 scottyhardy/docker-remote-desktop
//!   OMNIX_RDP_TEST=127.0.0.1:33890:ubuntu:ubuntu cargo test ...
//! Senza la variabile il test non fa nulla.

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use omnix_ffi::*;
use serde_json::Value;

static EVENTS: Mutex<Vec<(i32, String)>> = Mutex::new(Vec::new());
/// Sessione aperta, per rispondere alla domanda sul certificato.
static HANDLE: std::sync::atomic::AtomicPtr<OmnixRemoteOpaque> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
type OmnixRemoteOpaque = omnix_ffi::Remote;

extern "C" fn on_event(_ctx: *mut c_void, ev: i32, text: *const c_char) {
    let s = unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned();
    if ev == 10 {
        // Certificato autofirmato: accettato e ricordato (la seconda volta non deve chiedere).
        let h = HANDLE.load(std::sync::atomic::Ordering::SeqCst) as usize;
        std::thread::spawn(move || omnix_remote_cert(h as *mut omnix_ffi::Remote, true, true));
    }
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
            if let Some((_, s)) = g.iter().find(|(e, _)| *e == 3 || *e == 8) {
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

#[test]
fn rdp_session() {
    let Ok(t) = std::env::var("OMNIX_RDP_TEST") else {
        eprintln!("OMNIX_RDP_TEST non impostata: test saltato");
        return;
    };
    let parts: Vec<&str> = t.splitn(4, ':').collect();
    let [host, port, user, pw] = parts[..] else { panic!("formato: host:porta:utente:password") };

    let home = std::env::temp_dir().join(format!("omnix-rdp-test-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("OMNIX_TEST_SECRETS", "1");
    let lang = CString::new("en").unwrap();
    omnix_set_language(lang.as_ptr());

    let patch = CString::new(format!(r#"{{"id":0,"protocol":"rdp","name":"test","host":"{host}","port":{port},"username":"{user}"}}"#)).unwrap();
    let id = call(omnix_save_connection(patch.as_ptr()))["id"].as_u64().unwrap();

    // Senza password: la chiede.
    let spec = CString::new(format!(r#"{{"id":{id},"width":1280,"height":800,"scale":100}}"#)).unwrap();
    let h = omnix_remote_open(spec.as_ptr(), on_event, std::ptr::null_mut());
    HANDLE.store(h, std::sync::atomic::Ordering::SeqCst);
    assert!(wait_event(7, 10).is_some(), "NEED_LOGIN atteso");
    omnix_remote_close(h);
    EVENTS.lock().unwrap().clear();

    let spec = CString::new(format!(r#"{{"id":{id},"password":"{pw}","width":1280,"height":800,"scale":100,"keyboard_layout":1033}}"#)).unwrap();
    let h = omnix_remote_open(spec.as_ptr(), on_event, std::ptr::null_mut());
    HANDLE.store(h, std::sync::atomic::Ordering::SeqCst);
    wait_event(1, 30).expect("CONNECTED");
    wait_event(2, 30).expect("FRAME");
    let (mut w, mut hh) = (0u32, 0u32);
    omnix_remote_frame(h, std::ptr::null_mut(), 0, &mut w, &mut hh);
    eprintln!("desktop {w}x{hh}");
    assert!(w >= 640 && hh >= 480);

    // Un po' di input: non deve chiudere la sessione.
    omnix_remote_pointer(h, 100, 100, 0);
    omnix_remote_pointer(h, 100, 100, 1);
    omnix_remote_pointer(h, 100, 100, 0);
    // "ab" digitato nel terminale (scancode).
    for (k, t) in [(0x00u16, "a"), (0x0B, "b")] {
        let t = CString::new(t).unwrap();
        omnix_remote_key(h, k, true, t.as_ptr(), t.as_ptr());
        omnix_remote_key(h, k, false, std::ptr::null(), std::ptr::null());
    }
    omnix_remote_scroll(h, 100, 100, 0, -2, 0);
    std::thread::sleep(Duration::from_secs(3));

    // Immagine non tutta nera dopo l'accesso.
    let mut buf = vec![0u8; (w * hh * 4) as usize];
    assert!(omnix_remote_frame(h, buf.as_mut_ptr(), buf.len(), &mut w, &mut hh));
    let lit = buf.chunks_exact(4).filter(|p| p[0] > 16 || p[1] > 16 || p[2] > 16).count();
    eprintln!("pixel non neri: {lit}");
    assert!(lit > 1000);
    let _ = std::fs::write(home.with_extension("bgra"), &buf);
    assert!(!EVENTS.lock().unwrap().iter().any(|(e, _)| *e == 3), "sessione chiusa");

    omnix_remote_close(h);
    let asked = EVENTS.lock().unwrap().iter().filter(|(e, _)| *e == 10).count();
    eprintln!("domande sul certificato: {asked}");

    // Di nuovo: il certificato è ricordato, nessuna domanda.
    EVENTS.lock().unwrap().clear();
    let h = omnix_remote_open(spec.as_ptr(), on_event, std::ptr::null_mut());
    HANDLE.store(h, std::sync::atomic::Ordering::SeqCst);
    wait_event(1, 30).expect("CONNECTED la seconda volta");
    assert!(!EVENTS.lock().unwrap().iter().any(|(e, _)| *e == 10), "certificato già ricordato: niente domanda");
    omnix_remote_close(h);
    call(omnix_delete_connection(id));
    let _ = std::fs::remove_dir_all(&home);
}
