//! Sessione VNC per l'app Swift: thread di rete con il protocollo di `omnix_core::rfb`
//! (lo stesso dell'app Windows).

use std::io::Write;
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use omnix_core::rfb::{self, AuthError, ServerMsg};
use omnix_core::tf;

use crate::keys;
use crate::remote::*;

pub struct Vnc {
    tx: Arc<Mutex<Option<TcpStream>>>,
    /// Ultima posizione del puntatore (per la rotella).
    last: Mutex<(u32, u32)>,
}

impl Vnc {
    fn send(&self, msg: &[u8]) {
        if let Some(s) = self.tx.lock().unwrap().as_mut() {
            let _ = s.write_all(msg);
        }
    }
}

impl Backend for Vnc {
    fn key_code(&self, mac: u16, plain: &str) -> Option<u32> {
        keys::keysym(mac).or_else(|| plain.chars().next().map(|c| keys::char_keysym(c.to_lowercase().next().unwrap_or(c))))
    }
    fn send_key(&self, code: u32, down: bool) {
        self.send(&rfb::key_event(down, code));
    }
    fn send_char(&self, c: char) {
        let k = keys::char_keysym(c);
        let mut m = rfb::key_event(true, k);
        m.extend(rfb::key_event(false, k));
        self.send(&m);
    }
    fn pointer(&self, x: u32, y: u32, buttons: u8) {
        *self.last.lock().unwrap() = (x, y);
        self.send(&rfb::pointer_event(buttons, x as usize, y as usize));
    }
    fn scroll(&self, x: u32, y: u32, buttons: u8, dy: i32, dx: i32) {
        // Rotella = pulsanti 4/5 (su/giù) e 6/7 (sinistra/destra), premuti e rilasciati.
        let mut m = Vec::new();
        let mut click = |bit: u8, n: i32| {
            for _ in 0..n.unsigned_abs().min(20) {
                m.extend(rfb::pointer_event(buttons | bit, x as usize, y as usize));
                m.extend(rfb::pointer_event(buttons, x as usize, y as usize));
            }
        };
        click(if dy > 0 { 8 } else { 16 }, dy);
        click(if dx > 0 { 64 } else { 32 }, dx);
        self.send(&m);
    }
    fn paste(&self, text: &str) {
        self.send(&rfb::client_cut_text(text));
    }
    fn ctrl_alt_del(&self) {
        let ks = [0xffe3, 0xffe9, 0xffff];
        let mut m = Vec::new();
        for k in ks {
            m.extend(rfb::key_event(true, k));
        }
        for k in ks.iter().rev() {
            m.extend(rfb::key_event(false, *k));
        }
        self.send(&m);
    }
    fn stop(&self) {
        if let Some(s) = self.tx.lock().unwrap().take() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

pub fn start(sh: Arc<Shared>, spec: OpenSpec) -> Vnc {
    let tx = Arc::new(Mutex::new(None));
    let tx2 = tx.clone();
    std::thread::spawn(move || {
        let target = match crate::remote_target(&spec) {
            Ok(t) => t,
            Err(e) => return sh.emit(EV_CLOSED, &e),
        };
        let c = &target.conn;
        let (mut host, mut port) = (c.host.trim().to_string(), c.effective_port());
        // Gateway SSH: tunnel locale, tenuto aperto finché dura la sessione.
        let _tunnel = match &target.gateway {
            Some(g) => {
                sh.emit(EV_STATUS, &tf!("Tunnel SSH via {}…", "SSH tunnel via {}…", g.label));
                match crate::open_tunnel(g, &host, port) {
                    Ok(t) => {
                        (host, port) = ("127.0.0.1".into(), t.port);
                        Some(t)
                    }
                    Err(e) => return sh.emit(EV_CLOSED, &e),
                }
            }
            None => None,
        };
        run(&sh, &tx2, host, port, c.username.trim().to_string(), target.password, c.vnc_fast);
    });
    Vnc { tx, last: Mutex::new((0, 0)) }
}

fn run(sh: &Shared, tx: &Mutex<Option<TcpStream>>, host: String, port: u16, user: String, password: Option<String>, fast: bool) {
    rfb::log(&format!("--- connessione a {host}:{port} (macOS)"));
    let addr = match (host.as_str(), port).to_socket_addrs().map(|mut a| a.next()) {
        Ok(Some(a)) => a,
        _ => return sh.emit(EV_CLOSED, &tf!("Host \"{host}\" non trovato.", "Host \"{host}\" not found.")),
    };
    let mut s = match TcpStream::connect_timeout(&addr, Duration::from_secs(10)) {
        Ok(s) => s,
        Err(e) => return sh.emit(EV_CLOSED, &tf!("Impossibile collegarsi a {host}:{port}: {e}", "Cannot connect to {host}:{port}: {e}")),
    };
    if sh.stopped() {
        return;
    }
    let _ = s.set_nodelay(true);
    let _ = s.set_read_timeout(Some(Duration::from_secs(20)));
    let init = match rfb::handshake(&mut s, Some(user.as_str()), password.as_deref(), fast) {
        Ok(i) => i,
        Err(AuthError::NeedLogin { user: false }) => return sh.emit(EV_NEED_PASSWORD, ""),
        Err(AuthError::NeedLogin { user: true }) => return sh.emit(EV_NEED_LOGIN, ""),
        Err(AuthError::WrongPassword { why, user: false }) => return sh.emit(EV_WRONG_PASSWORD, &why),
        Err(AuthError::WrongPassword { why, user: true }) => return sh.emit(EV_WRONG_LOGIN, &why),
        Err(AuthError::Other(e)) => return sh.emit(EV_CLOSED, &e),
    };
    if sh.stopped() {
        return;
    }
    let _ = s.set_read_timeout(None);
    sh.fb.lock().unwrap().resize(init.w, init.h);
    *tx.lock().unwrap() = s.try_clone().ok();
    sh.emit(EV_CONNECTED, &init.name);
    let mut reader = std::io::BufReader::with_capacity(256 * 1024, s);
    let mut dec = rfb::Decoder::new(fast);
    let request = |incremental: bool| {
        let (w, h) = {
            let fb = sh.fb.lock().unwrap();
            (fb.w, fb.h)
        };
        if let Some(t) = tx.lock().unwrap().as_mut() {
            let _ = t.write_all(&rfb::update_request(incremental, w, h));
        }
    };
    request(false);
    loop {
        if sh.stopped() {
            return;
        }
        match dec.read_msg(&mut reader, &sh.fb, &mut || request(true)) {
            Ok(ServerMsg::Update { resized }) => {
                if resized {
                    request(false);
                }
                sh.emit(EV_FRAME, "");
            }
            Ok(ServerMsg::CutText(t)) => sh.emit(EV_CLIPBOARD, &t.replace("\r\n", "\n")),
            Ok(_) => {}
            Err(e) => {
                if !sh.stopped() {
                    sh.emit(EV_CLOSED, &e);
                }
                return;
            }
        }
    }
}
