//! Sessione VNC attraverso l'interfaccia C, contro un finto server RFB locale: handshake,
//! immagine, mouse, tastiera, appunti e richiesta della password.

use std::ffi::{c_char, c_void, CStr, CString};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use omnix_ffi::*;
use serde_json::Value;

static EVENTS: Mutex<Vec<(i32, String)>> = Mutex::new(Vec::new());

extern "C" fn on_event(_ctx: *mut c_void, ev: i32, text: *const c_char) {
    let s = unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned();
    EVENTS.lock().unwrap().push((ev, s));
}

fn wait_event(ev: i32) -> String {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(5) {
        if let Some((_, s)) = EVENTS.lock().unwrap().iter().find(|(e, _)| *e == ev) {
            return s.clone();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("evento {ev} non arrivato: {:?}", EVENTS.lock().unwrap());
}

fn call(p: *mut c_char) -> Value {
    let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    omnix_free(p);
    serde_json::from_str(&s).unwrap()
}

/// Finto server: sicurezza `sec` (1 nessuna, 2 password VNC), schermo 4x2, un aggiornamento
/// Raw e un testo negli appunti; registra tutto quello che riceve dal client.
fn fake_server(sec: u8) -> (u16, Arc<Mutex<Vec<u8>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let got = Arc::new(Mutex::new(Vec::new()));
    let got2 = got.clone();
    std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        s.write_all(b"RFB 003.008\n").unwrap();
        let mut ver = [0u8; 12];
        s.read_exact(&mut ver).unwrap();
        s.write_all(&[1, sec]).unwrap();
        let mut pick = [0u8; 1];
        s.read_exact(&mut pick).unwrap();
        if sec == 2 {
            s.write_all(&[7u8; 16]).unwrap(); // sfida
            let mut resp = [0u8; 16];
            if s.read_exact(&mut resp).is_err() {
                return; // il client si è fermato a chiedere la password
            }
        }
        s.write_all(&0u32.to_be_bytes()).unwrap();
        let mut ci = [0u8; 1];
        s.read_exact(&mut ci).unwrap();
        let mut init = vec![0, 4, 0, 2];
        init.extend_from_slice(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
        init.extend_from_slice(&4u32.to_be_bytes());
        init.extend_from_slice(b"fake");
        s.write_all(&init).unwrap();
        // Aggiornamento: un rettangolo Raw 4x2 (BGRX), poi gli appunti.
        let mut up = vec![0u8, 0, 0, 1, 0, 0, 0, 0, 0, 4, 0, 2, 0, 0, 0, 0];
        for i in 0..8u8 {
            up.extend_from_slice(&[i, 10 + i, 20 + i, 0xff]);
        }
        s.write_all(&up).unwrap();
        let mut cut = vec![3u8, 0, 0, 0];
        cut.extend_from_slice(&5u32.to_be_bytes());
        cut.extend_from_slice(b"hello");
        s.write_all(&cut).unwrap();
        let mut buf = [0u8; 4096];
        while let Ok(n) = s.read(&mut buf) {
            if n == 0 {
                break;
            }
            got2.lock().unwrap().extend_from_slice(&buf[..n]);
        }
    });
    (port, got)
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn key_msg(down: bool, ks: u32) -> Vec<u8> {
    let mut m = vec![4u8, down as u8, 0, 0];
    m.extend_from_slice(&ks.to_be_bytes());
    m
}

#[test]
fn vnc_session() {
    let home = std::env::temp_dir().join(format!("omnix-vnc-test-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("OMNIX_TEST_SECRETS", "1");
    let lang = CString::new("en").unwrap();
    omnix_set_language(lang.as_ptr());

    // --- nessuna password: immagine, appunti, input
    let (port, got) = fake_server(1);
    let patch = CString::new(format!(r#"{{"id":0,"protocol":"vnc","name":"fake","host":"127.0.0.1","port":{port}}}"#)).unwrap();
    let id = call(omnix_save_connection(patch.as_ptr()))["id"].as_u64().unwrap();
    let spec = CString::new(format!(r#"{{"id":{id}}}"#)).unwrap();
    let h = omnix_remote_open(spec.as_ptr(), on_event, std::ptr::null_mut());
    assert_eq!(wait_event(1), "fake");
    wait_event(2);
    assert_eq!(wait_event(6), "hello");

    let (mut w, mut hh) = (0u32, 0u32);
    assert!(!omnix_remote_frame(h, std::ptr::null_mut(), 0, &mut w, &mut hh));
    assert_eq!((w, hh), (4, 2));
    let mut buf = vec![0u8; 32];
    assert!(omnix_remote_frame(h, buf.as_mut_ptr(), buf.len(), &mut w, &mut hh));
    assert_eq!(&buf[..8], &[0, 10, 20, 0, 1, 11, 21, 0]);

    omnix_remote_pointer(h, 3, 1, 1);
    let a = CString::new("a").unwrap();
    omnix_remote_key(h, 0x00, true, a.as_ptr(), a.as_ptr());
    omnix_remote_key(h, 0x00, false, std::ptr::null(), std::ptr::null());
    // Ctrl+C: scorciatoia, si manda il keysym del tasto (c), non il carattere di controllo.
    let etx = CString::new("\u{3}").unwrap();
    let c = CString::new("c").unwrap();
    omnix_remote_key(h, 0x3B, true, std::ptr::null(), std::ptr::null());
    omnix_remote_key(h, 0x08, true, etx.as_ptr(), c.as_ptr());
    omnix_remote_key(h, 0x08, false, std::ptr::null(), std::ptr::null());
    omnix_remote_key(h, 0x3B, false, std::ptr::null(), std::ptr::null());
    let text = CString::new("ciao").unwrap();
    omnix_remote_paste(h, text.as_ptr());
    std::thread::sleep(Duration::from_millis(200));
    {
        let g = got.lock().unwrap();
        assert!(contains(&g, &[5, 1, 0, 3, 0, 1]), "puntatore");
        assert!(contains(&g, &[key_msg(true, 0x61), key_msg(false, 0x61)].concat()), "carattere a");
        assert!(contains(&g, &[key_msg(true, 0xffe3), key_msg(true, 0x63), key_msg(false, 0x63), key_msg(false, 0xffe3)].concat()), "Ctrl+C");
        assert!(contains(&g, &[6, 0, 0, 0, 0, 0, 0, 4, b'c', b'i', b'a', b'o']), "appunti");
    }
    omnix_remote_close(h);

    // --- password VNC richiesta e non salvata
    EVENTS.lock().unwrap().clear();
    let (port, _) = fake_server(2);
    let patch = CString::new(format!(r#"{{"id":{id},"port":{port}}}"#)).unwrap();
    call(omnix_save_connection(patch.as_ptr()));
    let h = omnix_remote_open(spec.as_ptr(), on_event, std::ptr::null_mut());
    wait_event(4);
    omnix_remote_close(h);

    // Con la password scritta dall'utente si entra.
    EVENTS.lock().unwrap().clear();
    let (port, _) = fake_server(2);
    let patch = CString::new(format!(r#"{{"id":{id},"port":{port}}}"#)).unwrap();
    call(omnix_save_connection(patch.as_ptr()));
    let spec_pw = CString::new(format!(r#"{{"id":{id},"password":"secret"}}"#)).unwrap();
    let h = omnix_remote_open(spec_pw.as_ptr(), on_event, std::ptr::null_mut());
    assert_eq!(wait_event(1), "fake");
    omnix_remote_close(h);

    call(omnix_delete_connection(id));
    let _ = std::fs::remove_dir_all(&home);
}
