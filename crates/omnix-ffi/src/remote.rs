//! Sessioni grafiche (VNC, RDP) per l'app Swift: un'unica interfaccia C per i due protocolli.
//!
//! Il protocollo gira in un thread di rete; l'immagine dello schermo remoto è un framebuffer
//! BGRX a 32 bit ([`omnix_core::rfb::Fb`]) che Swift copia quando riceve l'evento `FRAME`.
//! Gli eventi arrivano a Swift con una funzione di richiamo chiamata dal thread di rete.

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use omnix_core::rfb::Fb;
use serde::Deserialize;

use crate::keys;

pub const EV_CONNECTED: i32 = 1;
pub const EV_FRAME: i32 = 2;
pub const EV_CLOSED: i32 = 3;
/// Serve la password (VNC).
pub const EV_NEED_PASSWORD: i32 = 4;
pub const EV_WRONG_PASSWORD: i32 = 5;
pub const EV_CLIPBOARD: i32 = 6;
/// Servono utente e password (RDP, Apple ARD).
pub const EV_NEED_LOGIN: i32 = 7;
pub const EV_WRONG_LOGIN: i32 = 8;
/// Messaggio di stato (connessione in corso, riconnessione...).
pub const EV_STATUS: i32 = 9;
/// Certificato del server da confermare (RDP): JSON {host, fingerprint, reason, changed}.
/// Si risponde con omnix_remote_cert.
pub const EV_CERT: i32 = 10;
/// Sessione terminata normalmente dal desktop remoto (disconnessione o logoff fatti lì):
/// come EV_CLOSED, ma senza riconnessione automatica.
pub const EV_ENDED: i32 = 12;

pub type Callback = extern "C" fn(ctx: *mut c_void, event: i32, text: *const c_char);

/// Stato condiviso tra il thread di rete, l'interfaccia e il protocollo.
pub struct Shared {
    pub fb: Mutex<Fb>,
    /// Risposta alla domanda sul certificato: (accettato, da ricordare).
    pub cert: Mutex<Option<(bool, bool)>>,
    pub cert_cv: std::sync::Condvar,
    frame_pending: AtomicBool,
    pub stop: AtomicBool,
    cb: Mutex<Option<(Callback, usize)>>,
}

impl Shared {
    /// Manda un evento a Swift (mai dopo omnix_remote_close).
    pub fn emit(&self, ev: i32, text: &str) {
        if ev == EV_FRAME && self.frame_pending.swap(true, Ordering::SeqCst) {
            return; // un fotogramma alla volta in coda
        }
        let g = self.cb.lock().unwrap();
        if let Some((cb, ctx)) = *g {
            let s = CString::new(text.replace('\0', "")).unwrap_or_default();
            cb(ctx as *mut c_void, ev, s.as_ptr());
        }
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Chiede all'utente se accettare il certificato e aspetta la risposta (al massimo 5
    /// minuti; chiudendo la sessione = rifiutato).
    pub fn ask_cert(&self, json: &str) -> (bool, bool) {
        *self.cert.lock().unwrap() = None;
        self.emit(EV_CERT, json);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
        let mut g = self.cert.lock().unwrap();
        loop {
            if let Some(a) = *g {
                return a;
            }
            if self.stopped() || std::time::Instant::now() > deadline {
                return (false, false);
            }
            g = self.cert_cv.wait_timeout(g, std::time::Duration::from_millis(250)).unwrap().0;
        }
    }
}

/// Quello che l'interfaccia chiede al protocollo.
pub trait Backend: Send + Sync {
    /// Codice del tasto per il protocollo (scancode RDP o keysym VNC); `plain` = carattere del
    /// tasto senza modificatori (per le scorciatoie VNC).
    fn key_code(&self, mac: u16, plain: &str) -> Option<u32>;
    fn send_key(&self, code: u32, down: bool);
    /// I tasti di testo vanno come scancode (RDP: layout del server = quello del Mac),
    /// altrimenti come caratteri (VNC: keysym, indipendenti dal layout).
    fn text_as_codes(&self) -> bool {
        false
    }
    /// Carattere digitato (premuto e rilasciato).
    fn send_char(&self, c: char);
    /// Posizione in pixel del desktop remoto; `buttons`: 1 sinistro, 2 centrale, 4 destro.
    fn pointer(&self, x: u32, y: u32, buttons: u8);
    /// Rotelle: scatti verticali (positivo = su) e orizzontali (positivo = destra).
    fn scroll(&self, x: u32, y: u32, buttons: u8, dy: i32, dx: i32);
    fn paste(&self, _text: &str) {}
    fn resize(&self, _w: u32, _h: u32, _scale: u32) {}
    fn ctrl_alt_del(&self);
    fn stop(&self);
    /// Lavoro da fare sul thread principale (appunti del Mac); chiamato spesso dall'app.
    fn poll(&self) {}
}

enum Pressed {
    /// Mandato come carattere: il rilascio non serve.
    Char,
    Code(u32),
}

/// Sessione aperta: stato condiviso, protocollo e tasti premuti.
pub struct Remote {
    pub shared: Arc<Shared>,
    backend: Box<dyn Backend>,
    keys: Mutex<HashMap<u16, Pressed>>,
    /// Modificatori premuti: codice del Mac -> codice del protocollo.
    mods: Mutex<HashMap<u16, u32>>,
    /// Dopo un tasto morto (accento): il carattere composto va come testo.
    dead: AtomicBool,
}

impl Remote {
    fn key(&self, mac: u16, down: bool, text: &str, plain: &str) {
        if keys::is_modifier(mac) {
            let Some(code) = self.backend.key_code(mac, "") else { return };
            if down {
                self.mods.lock().unwrap().insert(mac, code);
            } else {
                self.mods.lock().unwrap().remove(&mac);
            }
            self.backend.send_key(code, down);
            return;
        }
        if !down {
            match self.keys.lock().unwrap().remove(&mac) {
                Some(Pressed::Code(code)) => self.backend.send_key(code, false),
                Some(Pressed::Char) | None => {}
            }
            return;
        }
        let shortcut = {
            let m = self.mods.lock().unwrap();
            m.keys().any(|k| matches!(k, 0x3B | 0x3E | 0x37 | 0x36)) // Ctrl o Cmd
        };
        let mut chars = text.chars();
        let ch = match (chars.next(), chars.next()) {
            (Some(c), None) if !c.is_control() => Some(c),
            _ => None,
        };
        if keys::is_text_key(mac) && !shortcut {
            let Some(c) = ch else {
                // Tasto morto: il carattere composto arriva con il tasto dopo.
                if text.is_empty() {
                    self.dead.store(true, Ordering::SeqCst);
                }
                return;
            };
            let option = self.mods.lock().unwrap().keys().any(|k| matches!(k, 0x3A | 0x3D));
            let dead = self.dead.swap(false, Ordering::SeqCst);
            if self.backend.text_as_codes() && !option && !dead {
                if let Some(code) = self.backend.key_code(mac, plain) {
                    self.backend.send_key(code, true);
                    self.keys.lock().unwrap().insert(mac, Pressed::Code(code));
                    return;
                }
            }
            // Come testo: vale il layout del Mac. Opzione (Alt) si rilascia per il carattere,
            // perché sul Mac serve a comporre (Opzione+ò = @), non come Alt remoto.
            let alts: Vec<u32> = self.mods.lock().unwrap().iter().filter(|(k, _)| matches!(k, 0x3A | 0x3D)).map(|(_, v)| *v).collect();
            for a in &alts {
                self.backend.send_key(*a, false);
            }
            self.backend.send_char(c);
            for a in &alts {
                self.backend.send_key(*a, true);
            }
            self.keys.lock().unwrap().insert(mac, Pressed::Char);
            return;
        }
        if let Some(code) = self.backend.key_code(mac, plain) {
            // Ripetizione automatica: si manda di nuovo la pressione.
            self.backend.send_key(code, true);
            self.keys.lock().unwrap().insert(mac, Pressed::Code(code));
        }
    }

    /// Rilascia tutto (la vista perde il fuoco: i tasti rilasciati altrove non arrivano).
    fn release_all(&self) {
        let pressed: Vec<Pressed> = self.keys.lock().unwrap().drain().map(|(_, p)| p).collect();
        for p in pressed {
            if let Pressed::Code(c) = p {
                self.backend.send_key(c, false);
            }
        }
        let mods: Vec<u32> = self.mods.lock().unwrap().drain().map(|(_, c)| c).collect();
        for c in mods {
            self.backend.send_key(c, false);
        }
    }
}

/// Parametri di omnix_remote_open.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct OpenSpec {
    pub id: u64,
    /// Credenziali scritte dall'utente (dopo EV_NEED_*/EV_WRONG_*): sostituiscono quelle salvate.
    pub user: Option<String>,
    pub password: Option<String>,
    /// Salva la password scritta nel Portachiavi (password propria della connessione).
    pub save: bool,
    /// Dimensione iniziale del desktop (RDP), in pixel, e scala in percentuale.
    pub width: u32,
    pub height: u32,
    pub scale: u32,
    /// Layout di tastiera del Mac come identificativo Windows (0x410 = italiano), per RDP.
    pub keyboard_layout: u32,
}

fn shared(cb: Callback, ctx: *mut c_void) -> Arc<Shared> {
    Arc::new(Shared {
        fb: Mutex::new(Fb::default()),
        cert: Mutex::new(None),
        cert_cv: std::sync::Condvar::new(),
        frame_pending: AtomicBool::new(false),
        stop: AtomicBool::new(false),
        cb: Mutex::new(Some((cb, ctx as usize))),
    })
}

/// Apre una sessione VNC o RDP sulla connessione `spec.id`. Restituisce sempre un handle (gli
/// errori arrivano come EV_CLOSED); va chiuso con omnix_remote_close.
#[no_mangle]
pub extern "C" fn omnix_remote_open(spec: *const c_char, cb: Callback, ctx: *mut c_void) -> *mut Remote {
    let sh = shared(cb, ctx);
    let spec: OpenSpec = serde_json::from_str(&crate::arg(spec)).unwrap_or_default();
    let backend: Box<dyn Backend> = match crate::remote_protocol(spec.id) {
        Some(omnix_core::store::Protocol::Vnc) => Box::new(crate::vnc::start(sh.clone(), spec)),
        #[cfg(not(windows))]
        Some(omnix_core::store::Protocol::Rdp) => Box::new(crate::rdp::start(sh.clone(), spec)),
        _ => {
            let sh2 = sh.clone();
            std::thread::spawn(move || sh2.emit(EV_CLOSED, omnix_core::t!("Connessione non trovata.", "Connection not found.")));
            Box::new(Nothing)
        }
    };
    Box::into_raw(Box::new(Remote { shared: sh, backend, keys: Mutex::default(), mods: Mutex::default(), dead: AtomicBool::new(false) }))
}

struct Nothing;
impl Backend for Nothing {
    fn key_code(&self, _: u16, _: &str) -> Option<u32> {
        None
    }
    fn send_key(&self, _: u32, _: bool) {}
    fn send_char(&self, _: char) {}
    fn pointer(&self, _: u32, _: u32, _: u8) {}
    fn scroll(&self, _: u32, _: u32, _: u8, _: i32, _: i32) {}
    fn ctrl_alt_del(&self) {}
    fn stop(&self) {}
}

fn with<T>(h: *mut Remote, f: impl FnOnce(&Remote) -> T) -> Option<T> {
    if h.is_null() {
        return None;
    }
    Some(f(unsafe { &*h }))
}

/// Chiude la sessione: dopo questa chiamata il richiamo non viene più chiamato.
#[no_mangle]
pub extern "C" fn omnix_remote_close(h: *mut Remote) {
    if h.is_null() {
        return;
    }
    let r = unsafe { Box::from_raw(h) };
    *r.shared.cb.lock().unwrap() = None;
    r.shared.stop.store(true, Ordering::SeqCst);
    r.backend.stop();
}

/// Copia l'immagine dello schermo (BGRX, `w * 4` byte per riga) in `buf` se c'è posto
/// (`cap` byte). Scrive sempre la dimensione; false se l'immagine è vuota o non ci sta.
#[no_mangle]
pub extern "C" fn omnix_remote_frame(h: *mut Remote, buf: *mut u8, cap: usize, w: *mut u32, hh: *mut u32) -> bool {
    with(h, |r| {
        r.shared.frame_pending.store(false, Ordering::SeqCst);
        let mut fb = r.shared.fb.lock().unwrap();
        unsafe {
            if !w.is_null() {
                *w = fb.w as u32;
            }
            if !hh.is_null() {
                *hh = fb.h as u32;
            }
        }
        let n = fb.px.len();
        if n == 0 || buf.is_null() || cap < n {
            return false;
        }
        unsafe { std::ptr::copy_nonoverlapping(fb.px.as_ptr(), buf, n) };
        fb.dirty = None;
        true
    })
    .unwrap_or(false)
}

/// Tasto del Mac (`keyCode`), premuto o rilasciato. `text` = caratteri prodotti
/// (`characters`), `plain` = senza modificatori (`charactersIgnoringModifiers`).
#[no_mangle]
pub extern "C" fn omnix_remote_key(h: *mut Remote, mac_key: u16, down: bool, text: *const c_char, plain: *const c_char) {
    with(h, |r| r.key(mac_key, down, &crate::arg(text), &crate::arg(plain)));
}

/// Testo da inserire così com'è (metodo di input, emoji...).
#[no_mangle]
pub extern "C" fn omnix_remote_text(h: *mut Remote, text: *const c_char) {
    with(h, |r| crate::arg(text).chars().filter(|c| !c.is_control()).for_each(|c| r.backend.send_char(c)));
}

#[no_mangle]
pub extern "C" fn omnix_remote_release_all(h: *mut Remote) {
    with(h, |r| r.release_all());
}

#[no_mangle]
pub extern "C" fn omnix_remote_pointer(h: *mut Remote, x: u32, y: u32, buttons: u8) {
    with(h, |r| r.backend.pointer(x, y, buttons));
}

#[no_mangle]
pub extern "C" fn omnix_remote_scroll(h: *mut Remote, x: u32, y: u32, buttons: u8, dy: i32, dx: i32) {
    with(h, |r| r.backend.scroll(x, y, buttons, dy, dx));
}

/// Appunti del Mac verso il desktop remoto.
#[no_mangle]
pub extern "C" fn omnix_remote_paste(h: *mut Remote, text: *const c_char) {
    with(h, |r| r.backend.paste(&crate::arg(text)));
}

/// Nuova dimensione della vista (RDP: il desktop remoto si adatta, se il server lo permette).
#[no_mangle]
pub extern "C" fn omnix_remote_resize(h: *mut Remote, w: u32, hh: u32, scale: u32) {
    with(h, |r| r.backend.resize(w, hh, scale));
}

/// Risposta alla domanda sul certificato (EV_CERT).
#[no_mangle]
pub extern "C" fn omnix_remote_cert(h: *mut Remote, accept: bool, remember: bool) {
    with(h, |r| {
        *r.shared.cert.lock().unwrap() = Some((accept, remember));
        r.shared.cert_cv.notify_all();
    });
}

/// Da chiamare sul thread principale a intervalli brevi (appunti RDP del Mac).
#[no_mangle]
pub extern "C" fn omnix_remote_poll(h: *mut Remote) {
    with(h, |r| r.backend.poll());
}

#[no_mangle]
pub extern "C" fn omnix_remote_ctrl_alt_del(h: *mut Remote) {
    with(h, |r| r.backend.ctrl_alt_del());
}
