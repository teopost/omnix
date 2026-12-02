//! Sessione VNC in una scheda: un thread legge il protocollo RFB e aggiorna il framebuffer,
//! la finestra lo disegna adattandolo allo spazio disponibile e manda al server tastiera,
//! mouse e appunti.

use std::ffi::c_void;
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::rfb::{self, AuthError, Fb, ServerMsg};
use crate::session::{notify_main, SessionEvent};
use crate::store::Connection;
use crate::util::*;

/// Dal thread di rete: wParam = evento, lParam = Box<String> (messaggio) o 0.
const WM_VNC_EVENT: u32 = WM_APP + 1;
/// Nuovo fotogramma da disegnare (uno solo in coda alla volta).
const WM_VNC_FRAME: u32 = WM_APP + 2;
/// Alla finestra principale: salvare il nome utente (Apple ARD) nella connessione;
/// lParam = Box<(id connessione, utente)>.
pub const WM_VNC_SAVE_USER: u32 = WM_APP + 350;

const EV_CONNECTED: usize = 1;
const EV_RESIZED: usize = 2;
const EV_CLOSED: usize = 3;
const EV_NEED_PASSWORD: usize = 4;
const EV_WRONG_PASSWORD: usize = 5;
/// Come sopra, ma servono utente e password dell'account (Apple ARD).
const EV_NEED_LOGIN: usize = 7;
const EV_WRONG_LOGIN: usize = 8;
const EV_CUT_TEXT: usize = 6;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VncState {
    Connecting,
    Connected,
    Disconnected,
}

/// Dati condivisi con il thread di rete.
struct Shared {
    fb: Mutex<Fb>,
    /// Tempo passato a disegnare (microsecondi) e quante volte, per le statistiche nel registro.
    paint_us: std::sync::atomic::AtomicU64,
    paints: std::sync::atomic::AtomicU64,
    /// Copia dello socket per scrivere dal thread dell'interfaccia.
    tx: Mutex<Option<TcpStream>>,
    frame_pending: AtomicBool,
    stop: AtomicBool,
}

pub struct VncSession {
    pub id: u64,
    pub hwnd: HWND,
    conn: Connection,
    password: Option<String>,
    pub state: VncState,
    message: String,
    desktop: String,
    shared: Option<Arc<Shared>>,
    canvas: Option<crate::gfx::Canvas>,
    /// Schermo remoto in memoria video.
    frame: crate::gfx::FrameCache,
    button: crate::gfx::R,
    /// Pulsanti del mouse premuti (maschera RFB).
    buttons: u8,
    /// Modificatori premuti inviati al server (per rilasciarli quando si perde il focus).
    mods: Vec<u32>,
    /// Ultimo testo ricevuto dagli appunti del server (per non rimandarglielo indietro).
    last_cut: String,
    /// Il WM_CHAR che segue un tasto speciale già inviato (Invio, Tab, Ctrl+Invio…) si ignora.
    skip_char: bool,
    /// Gateway SSH e tunnel locale (aperto dal thread di rete, riusato alle riconnessioni).
    gw: Option<crate::gateway::Spec>,
    tunnel: Arc<Mutex<Option<crate::gateway::Tunnel>>>,
}

const CLASS: PCWSTR = windows::core::w!("OmnixVncHost");

pub fn register_class() {
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap().into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            hbrBackground: HBRUSH(std::ptr::null_mut()),
            lpszClassName: CLASS,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

impl VncSession {
    pub fn new(parent: HWND, id: u64, conn: Connection, password: Option<String>) -> Box<VncSession> {
        let mut s = Box::new(VncSession {
            id,
            hwnd: HWND::default(),
            conn,
            password,
            state: VncState::Disconnected,
            message: String::new(),
            desktop: String::new(),
            shared: None,
            canvas: None,
            frame: crate::gfx::FrameCache::default(),
            button: crate::gfx::R::default(),
            buttons: 0,
            mods: Vec::new(),
            last_cut: String::new(),
            skip_char: false,
            gw: None,
            tunnel: Arc::new(Mutex::new(None)),
        });
        unsafe {
            s.hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                PCWSTR::null(),
                WS_CHILD | WS_CLIPCHILDREN,
                0,
                0,
                100,
                100,
                Some(parent),
                None,
                Some(GetModuleHandleW(None).unwrap().into()),
                Some(&mut *s as *mut VncSession as *const c_void),
            )
            .unwrap_or_default();
        }
        s
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn set_gateway(&mut self, gw: Option<crate::gateway::Spec>) {
        self.gw = gw;
    }

    /// Avvia (o riavvia) la connessione in un thread.
    pub fn connect(&mut self) {
        self.disconnect();
        self.state = VncState::Connecting;
        self.message.clear();
        self.desktop.clear();
        let shared = Arc::new(Shared {
            fb: Mutex::new(Fb::default()),
            paint_us: Default::default(),
            paints: Default::default(),
            tx: Mutex::new(None),
            frame_pending: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        });
        self.shared = Some(shared.clone());
        let host = self.conn.host.clone();
        let port = self.conn.effective_port();
        let password = self.password.clone();
        let user = self.conn.username.clone();
        let fast = self.conn.vnc_fast;
        let hwnd = self.hwnd.0 as isize;
        let gw = self.gw.clone();
        let tunnel = self.tunnel.clone();
        std::thread::spawn(move || {
            // Gateway SSH: ci si collega al capo locale del tunnel (aperto se serve).
            let (host, port) = match gw {
                Some(spec) => {
                    let mut t = tunnel.lock().unwrap();
                    if !t.as_mut().is_some_and(|t| t.alive()) {
                        *t = None;
                        match crate::gateway::open_tunnel(&spec, &host, port) {
                            Ok(tn) => *t = Some(tn),
                            Err(e) => return post(hwnd, EV_CLOSED, e),
                        }
                    }
                    ("127.0.0.1".to_string(), t.as_ref().map(|t| t.port).unwrap_or(port))
                }
                None => (host, port),
            };
            run(hwnd, host, port, user, password, fast, shared)
        });
        self.invalidate();
        notify_main(self.hwnd, self.id, SessionEvent::StateChanged);
    }

    fn disconnect(&mut self) {
        if let Some(sh) = self.shared.take() {
            sh.stop.store(true, Ordering::SeqCst);
            if let Some(s) = sh.tx.lock().unwrap().take() {
                let _ = s.shutdown(std::net::Shutdown::Both);
            }
        }
        self.buttons = 0;
        self.mods.clear();
    }

    pub fn focus(&self) {
        unsafe {
            let _ = SetFocus(Some(self.hwnd));
        }
    }

    pub fn close(&mut self) {
        self.disconnect();
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
        }
    }

    /// Ctrl+Alt+Canc sul computer remoto.
    pub fn send_ctrl_alt_del(&mut self) {
        for (k, d) in [(0xffe3, true), (0xffe9, true), (0xffff, true), (0xffff, false), (0xffe9, false), (0xffe3, false)] {
            self.send(&rfb::key_event(d, k));
        }
    }

    /// Immagine per l'Overview e l'anteprima dall'area di notifica.
    pub fn snapshot(&self) -> Option<crate::thumb::Thumb> {
        let sh = self.shared.as_ref()?;
        let fb = sh.fb.lock().ok()?;
        if fb.w == 0 || fb.h == 0 || self.state != VncState::Connected {
            return None;
        }
        let (w, h) = (fb.w as i32, fb.h as i32);
        crate::thumb::render(w, h, |dc| unsafe {
            let bi = bitmap_info(fb.w, fb.h);
            StretchDIBits(dc, 0, 0, w, h, 0, 0, w, h, Some(fb.px.as_ptr() as *const c_void), &bi, DIB_RGB_COLORS, SRCCOPY);
        })
    }

    fn send(&self, msg: &[u8]) {
        if self.state != VncState::Connected {
            return;
        }
        if let Some(sh) = &self.shared {
            if let Some(s) = sh.tx.lock().unwrap().as_mut() {
                let _ = s.write_all(msg);
            }
        }
    }

    /// Nuovo fotogramma: la zona cambiata si carica in memoria video al prossimo disegno.
    fn invalidate_dirty(&self) {
        if let Some(sh) = &self.shared {
            sh.frame_pending.store(false, Ordering::SeqCst);
        }
        self.invalidate();
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// Rettangolo (pixel della finestra) in cui si disegna lo schermo remoto: adattato se più
    /// grande della finestra, altrimenti 1:1 e centrato.
    fn dest_rect(&self) -> Option<(i32, i32, i32, i32, usize, usize)> {
        let sh = self.shared.as_ref()?;
        let (fw, fh) = {
            let fb = sh.fb.lock().ok()?;
            (fb.w, fb.h)
        };
        if fw == 0 || fh == 0 {
            return None;
        }
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let (cw, ch) = (rc.right.max(1) as f32, rc.bottom.max(1) as f32);
        let scale = (cw / fw as f32).min(ch / fh as f32).min(1.0);
        let (dw, dh) = ((fw as f32 * scale).round() as i32, (fh as f32 * scale).round() as i32);
        Some((((cw as i32) - dw) / 2, ((ch as i32) - dh) / 2, dw.max(1), dh.max(1), fw, fh))
    }

    fn on_mouse(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) {
        let Some((dx, dy, dw, dh, fw, fh)) = self.dest_rect() else { return };
        let (mut x, mut y) = (get_x_lparam(lp), get_y_lparam(lp));
        if msg == WM_MOUSEWHEEL {
            // Le coordinate della rotella sono dello schermo.
            let mut pt = POINT { x, y };
            unsafe {
                let _ = ScreenToClient(self.hwnd, &mut pt);
            }
            (x, y) = (pt.x, pt.y);
        }
        let rx = (((x - dx).max(0) as f32) * fw as f32 / dw as f32) as usize;
        let ry = (((y - dy).max(0) as f32) * fh as f32 / dh as f32) as usize;
        let (rx, ry) = (rx.min(fw - 1), ry.min(fh - 1));
        let flag = |m: u32, bit: u8| if wp.0 as u32 & m != 0 { bit } else { 0 };
        self.buttons = flag(0x0001, 1) | flag(0x0010, 2) | flag(0x0002, 4);
        if msg == WM_MOUSEWHEEL {
            let delta = (wp.0 >> 16) as u16 as i16;
            let bit = if delta > 0 { 8 } else { 16 };
            let base = self.buttons;
            for _ in 0..(delta.unsigned_abs() / 120).max(1) {
                self.send(&rfb::pointer_event(base | bit, rx, ry));
                self.send(&rfb::pointer_event(base, rx, ry));
            }
            return;
        }
        self.send(&rfb::pointer_event(self.buttons, rx, ry));
    }

    fn mod_key(&mut self, keysym: u32, down: bool) {
        if down {
            if !self.mods.contains(&keysym) {
                self.mods.push(keysym);
            }
        } else {
            self.mods.retain(|&k| k != keysym);
        }
        self.send(&rfb::key_event(down, keysym));
    }

    /// Tasto premuto/rilasciato. Restituisce true se gestito (niente WM_CHAR da usare).
    fn on_key(&mut self, vk: u16, lp: LPARAM, down: bool) -> bool {
        let extended = (lp.0 >> 24) & 1 != 0;
        let ks: u32 = match VIRTUAL_KEY(vk) {
            VK_SHIFT => {
                let right = ((lp.0 >> 16) & 0xff) == 0x36;
                self.mod_key(if right { 0xffe2 } else { 0xffe1 }, down);
                return true;
            }
            VK_CONTROL => {
                self.mod_key(if extended { 0xffe4 } else { 0xffe3 }, down);
                return true;
            }
            VK_MENU => {
                self.mod_key(if extended { 0xffea } else { 0xffe9 }, down);
                return true;
            }
            VK_BACK => 0xff08,
            VK_TAB => 0xff09,
            VK_RETURN => if extended { 0xff8d } else { 0xff0d },
            VK_ESCAPE => 0xff1b,
            VK_INSERT => 0xff63,
            VK_DELETE => 0xffff,
            VK_HOME => 0xff50,
            VK_END => 0xff57,
            VK_PRIOR => 0xff55,
            VK_NEXT => 0xff56,
            VK_LEFT => 0xff51,
            VK_UP => 0xff52,
            VK_RIGHT => 0xff53,
            VK_DOWN => 0xff54,
            VK_LWIN => 0xffeb,
            VK_RWIN => 0xffec,
            VK_APPS => 0xff67,
            VK_PAUSE => 0xff13,
            VK_SNAPSHOT => 0xff61,
            VK_CAPITAL => 0xffe5,
            VK_NUMLOCK => 0xff7f,
            VK_SCROLL => 0xff14,
            v if (VK_F1.0..=VK_F12.0).contains(&v.0) => 0xffbe + (v.0 - VK_F1.0) as u32,
            _ => {
                if down {
                    self.skip_char = false;
                }
                return false;
            }
        };
        if down {
            self.skip_char = true;
        }
        self.send(&rfb::key_event(down, ks));
        true
    }

    /// Carattere digitato: si manda come keysym (Latin-1 diretto, Unicode con 0x01000000).
    fn on_char(&mut self, ch: u32) {
        if std::mem::take(&mut self.skip_char) {
            return;
        }
        let ctrl = self.mods.iter().any(|&k| k == 0xffe3 || k == 0xffe4);
        let alt = self.mods.iter().any(|&k| k == 0xffe9 || k == 0xffea);
        let ks = if ch < 0x20 {
            if !ctrl {
                return; // Invio, Tab, Backspace, Esc: già inviati come tasti
            }
            // Ctrl+lettera arriva come carattere di controllo: si rimanda la lettera.
            ch + 0x60
        } else if ch < 0x100 {
            ch
        } else {
            0x0100_0000 | ch
        };
        // AltGr (Ctrl+Alt) produce già il carattere: al server lo si manda senza modificatori.
        let altgr = ctrl && alt && ch >= 0x20;
        let held: Vec<u32> = if altgr { self.mods.clone() } else { Vec::new() };
        for &k in &held {
            self.send(&rfb::key_event(false, k));
        }
        self.send(&rfb::key_event(true, ks));
        self.send(&rfb::key_event(false, ks));
        for &k in &held {
            self.send(&rfb::key_event(true, k));
        }
    }

    /// Focus perso: si rilasciano i modificatori, per non lasciarli "premuti" sul server.
    fn release_all(&mut self) {
        for k in std::mem::take(&mut self.mods) {
            self.send(&rfb::key_event(false, k));
        }
        if self.buttons != 0 {
            self.buttons = 0;
        }
    }

    /// Appunti locali verso il server (quando la sessione prende il focus).
    fn push_clipboard(&mut self) {
        if !self.conn.redirect_clipboard {
            return;
        }
        if let Some(text) = crate::util::clipboard_get(self.hwnd) {
            if !text.is_empty() && text != self.last_cut {
                self.last_cut = text.clone();
                self.send(&rfb::client_cut_text(&text));
            }
        }
    }

    fn on_event(&mut self, ev: usize, msg: String) {
        match ev {
            EV_CONNECTED => {
                self.state = VncState::Connected;
                self.desktop = msg;
                self.canvas = None;
                self.push_clipboard();
            }
            EV_RESIZED => {}
            EV_CUT_TEXT => {
                if self.conn.redirect_clipboard && msg != self.last_cut {
                    self.last_cut = msg.clone();
                    crate::util::clipboard_set(self.hwnd, &msg);
                }
            }
            EV_NEED_PASSWORD | EV_WRONG_PASSWORD | EV_NEED_LOGIN | EV_WRONG_LOGIN => {
                self.disconnect();
                self.state = VncState::Disconnected;
                let wrong = ev == EV_WRONG_PASSWORD || ev == EV_WRONG_LOGIN;
                let login = ev == EV_NEED_LOGIN || ev == EV_WRONG_LOGIN;
                self.message = match (wrong, login) {
                    (true, true) => tf!("Utente o password rifiutati dal Mac. {msg}", "Username or password rejected by the Mac. {msg}"),
                    (true, false) => tf!("Password VNC rifiutata dal server. {msg}", "VNC password rejected by the server. {msg}"),
                    (false, true) => t!("Il server (Condivisione schermo di macOS) chiede utente e password dell'account.", "The server (macOS Screen Sharing) asks for the account username and password.").to_string(),
                    (false, false) => t!("Il server chiede la password VNC.", "The server asks for the VNC password.").to_string(),
                };
                self.invalidate();
                notify_main(self.hwnd, self.id, SessionEvent::StateChanged);
                self.ask_password(wrong, login);
                return;
            }
            _ => {
                self.disconnect();
                self.state = VncState::Disconnected;
                self.message = if msg.is_empty() { t!("Disconnesso.", "Disconnected.").into() } else { msg };
            }
        }
        self.invalidate();
        notify_main(self.hwnd, self.id, SessionEvent::StateChanged);
    }

    /// Chiede la password VNC e riprova (salvandola nel Gestione credenziali se richiesto).
    fn ask_password(&mut self, wrong: bool, login: bool) {
        let owner = unsafe { GetAncestor(self.hwnd, GA_ROOT) };
        let allow_save = self.conn.id != 0;
        if let Some((user, pw, save)) = crate::dialogs::ask_vnc_password(owner, &self.conn, allow_save, wrong, login) {
            if login {
                self.conn.username = user.clone();
            }
            if save {
                self.conn.set_password(Some(&pw));
                if login {
                    // Il nome utente va salvato nella connessione: lo fa la finestra principale.
                    let job = Box::into_raw(Box::new((self.conn.id, user))) as isize;
                    unsafe {
                        if PostMessageW(Some(owner), WM_VNC_SAVE_USER, WPARAM(0), LPARAM(job)).is_err() {
                            drop(Box::from_raw(job as *mut (u64, String)));
                        }
                    }
                }
            }
            self.password = Some(pw);
            self.connect();
        }
    }

    fn paint(&mut self) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(self.hwnd, &mut ps);
            match (self.state, self.dest_rect()) {
                (VncState::Connected, Some((dx, dy, dw, dh, fw, fh))) => self.paint_frame(dx, dy, dw, dh, fw, fh),
                _ => self.paint_card(),
            }
            let _ = EndPaint(self.hwnd, &ps);
        }
    }

    /// Schermo remoto con Direct2D: si carica in memoria video solo la zona cambiata e si
    /// disegna l'immagine intera ridimensionata (doppio buffer, niente sfarfallio).
    fn paint_frame(&mut self, dx: i32, dy: i32, dw: i32, dh: i32, fw: usize, fh: usize) {
        let Some(sh) = self.shared.clone() else { return };
        let t0 = std::time::Instant::now();
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let dpi = dpi_of(self.hwnd);
        let k = 96.0 / dpi as f32;
        let dest = crate::gfx::R::new(dx as f32 * k, dy as f32 * k, dw as f32 * k, dh as f32 * k);
        let mut canvas = self.canvas.take().unwrap_or_else(|| crate::gfx::Canvas::new_immediate(self.hwnd));
        {
            // Caricamento della zona cambiata: l'immagine resta bloccata solo per la copia.
            let mut fb = sh.fb.lock().unwrap();
            let dirty = fb.dirty.take().map(|(a, b, c, d)| (a as u32, b as u32, c as u32, d as u32));
            if fb.w == fw && fb.h == fh {
                canvas.upload_frame(&mut self.frame, (rc.right as u32, rc.bottom as u32), dpi, &fb.px, fw as u32, fh as u32, dirty);
            }
        }
        let frame = &self.frame;
        canvas.draw(rc.right as u32, rc.bottom as u32, dpi, |p| {
            p.clear(0x000000);
            p.frame(frame, dest);
        });
        self.canvas = Some(canvas);
        sh.paint_us.fetch_add(t0.elapsed().as_micros() as u64, Ordering::Relaxed);
        sh.paints.fetch_add(1, Ordering::Relaxed);
    }

    /// Scheda "connessione in corso" / "non connesso" con il pulsante Riconnetti.
    fn paint_card(&mut self) {
        use crate::gfx::{glyph, Align, Canvas, Font, R};
        use crate::theme::pal;
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let dpi = dpi_of(self.hwnd);
        let k = 96.0 / dpi as f32;
        let (w, h) = (rc.right as f32 * k, rc.bottom as f32 * k);
        let mut canvas = self.canvas.take().unwrap_or_else(|| Canvas::new_immediate(self.hwnd));
        let mut button = R::default();
        let disconnected = self.state == VncState::Disconnected;
        let msg = match self.state {
            VncState::Connecting => match &self.gw {
                Some(g) => tf!("Connessione a {} via «{}» in corso…", "Connecting to {} via \"{}\"…", self.conn.host, g.label),
                None => tf!("Connessione a {} in corso…", "Connecting to {}…", self.conn.host),
            },
            _ if self.message.is_empty() => t!("Non connesso.", "Not connected.").to_string(),
            _ => self.message.clone(),
        };
        canvas.draw(rc.right as u32, rc.bottom as u32, dpi, |p| {
            let c = pal();
            p.clear(c.content);
            let card_w = 520.0f32.min(w - 32.0);
            let msg_h = crate::gfx::measure_paragraph(&msg, card_w - 56.0).ceil() + 4.0;
            let card_h = (100.0 + msg_h + 24.0 + 34.0 + 24.0).max(250.0);
            let card = R::new(((w - card_w) / 2.0).max(16.0), ((h - card_h) / 2.5).max(16.0), card_w, card_h);
            p.round(card, 14.0, c.card);
            p.round_stroke(card, 14.0, c.border, 1.0);
            let accent = if disconnected && !self.message.is_empty() { c.warn } else { crate::theme::vnc_color() };
            let badge = R::new(card.x + 28.0, card.y + 28.0, 52.0, 52.0);
            p.round_a(badge, 14.0, accent, 0.16);
            p.icon(glyph::VNC, badge, Font::IconLarge, accent);
            p.text(&self.conn.display_name(), R::new(badge.right() + 16.0, card.y + 30.0, card.w - 124.0, 28.0), Font::H2, c.text, Align::Left);
            p.text(&format!("VNC  ·  {}:{}", self.conn.host, self.conn.effective_port()), R::new(badge.right() + 16.0, card.y + 56.0, card.w - 124.0, 20.0), Font::Small, c.text_dim, Align::Left);
            p.paragraph(&msg, R::new(card.x + 28.0, card.y + 100.0, card.w - 56.0, msg_h), c.text);
            if disconnected {
                button = R::new(card.x + 28.0, card.bottom() - 58.0, 140.0, 34.0);
                p.round(button, 7.0, c.accent);
                p.icon(glyph::REFRESH, R::new(button.x + 14.0, button.y, 16.0, button.h), Font::IconSmall, c.on_accent);
                p.text(t!("Riconnetti", "Reconnect"), R::new(button.x + 38.0, button.y, 96.0, button.h), Font::BodyBold, c.on_accent, Align::Left);
                p.text(t!("oppure premi Invio", "or press Enter"), R::new(button.right() + 14.0, button.y, 200.0, button.h), Font::Small, c.text_faint, Align::Left);
            }
        });
        self.canvas = Some(canvas);
        self.button = button;
    }
}

impl Drop for VncSession {
    fn drop(&mut self) {
        self.disconnect();
    }
}

fn bitmap_info(w: usize, h: usize) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn post(hwnd: isize, ev: usize, msg: String) {
    if ev == EV_CLOSED || ev == EV_WRONG_PASSWORD || ev == EV_WRONG_LOGIN || ev == EV_NEED_PASSWORD || ev == EV_NEED_LOGIN {
        rfb::log(&format!("evento {ev}: {msg}"));
    }
    let b = Box::into_raw(Box::new(msg)) as isize;
    unsafe {
        if PostMessageW(Some(HWND(hwnd as *mut c_void)), WM_VNC_EVENT, WPARAM(ev), LPARAM(b)).is_err() {
            drop(Box::from_raw(b as *mut String));
        }
    }
}

/// Thread di rete: connessione, handshake e ciclo di aggiornamenti.
fn run(hwnd: isize, host: String, port: u16, user: String, password: Option<String>, fast: bool, sh: Arc<Shared>) {
    rfb::log(&format!("--- connessione a {host}:{port}"));
    let addr = match (host.as_str(), port).to_socket_addrs().map(|mut a| a.next()) {
        Ok(Some(a)) => a,
        _ => return post(hwnd, EV_CLOSED, tf!("Host \"{host}\" non trovato.", "Host \"{host}\" not found.")),
    };
    let mut s = match TcpStream::connect_timeout(&addr, Duration::from_secs(10)) {
        Ok(s) => s,
        Err(e) => return post(hwnd, EV_CLOSED, tf!("Impossibile collegarsi a {host}:{port}: {e}", "Cannot connect to {host}:{port}: {e}")),
    };
    let _ = s.set_nodelay(true);
    let _ = s.set_read_timeout(Some(Duration::from_secs(20)));
    let init = match rfb::handshake(&mut s, Some(user.as_str()), password.as_deref(), fast) {
        Ok(i) => i,
        Err(AuthError::NeedLogin { user: false }) => return post(hwnd, EV_NEED_PASSWORD, String::new()),
        Err(AuthError::NeedLogin { user: true }) => return post(hwnd, EV_NEED_LOGIN, String::new()),
        Err(AuthError::WrongPassword { why, user: false }) => return post(hwnd, EV_WRONG_PASSWORD, why),
        Err(AuthError::WrongPassword { why, user: true }) => return post(hwnd, EV_WRONG_LOGIN, why),
        Err(AuthError::Other(e)) => return post(hwnd, EV_CLOSED, e),
    };
    if sh.stop.load(Ordering::SeqCst) {
        return;
    }
    let _ = s.set_read_timeout(None);
    sh.fb.lock().unwrap().resize(init.w, init.h);
    *sh.tx.lock().unwrap() = s.try_clone().ok();
    post(hwnd, EV_CONNECTED, init.name);
    let bytes = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let mut reader = std::io::BufReader::with_capacity(256 * 1024, Counting { inner: s, n: bytes.clone() });
    let mut dec = rfb::Decoder::new(fast);
    // Statistiche ogni 10 secondi nel registro.
    let mut stat_t = std::time::Instant::now();
    let (mut updates, mut decode_us) = (0u64, 0u64);
    let request = |incremental: bool| {
        let (w, h) = {
            let fb = sh.fb.lock().unwrap();
            (fb.w, fb.h)
        };
        if let Some(t) = sh.tx.lock().unwrap().as_mut() {
            let _ = t.write_all(&rfb::update_request(incremental, w, h));
        }
    };
    request(false);
    loop {
        if sh.stop.load(Ordering::SeqCst) {
            return;
        }
        let mut started: Option<std::time::Instant> = None;
        let msg = dec.read_msg(&mut reader, &sh.fb, &mut || {
            started = Some(std::time::Instant::now());
            request(true);
        });
        match msg {
            Ok(ServerMsg::Update { resized }) => {
                if let Some(t) = started {
                    decode_us += t.elapsed().as_micros() as u64;
                }
                updates += 1;
                if resized {
                    post(hwnd, EV_RESIZED, String::new());
                    request(false);
                }
                if !sh.frame_pending.swap(true, Ordering::SeqCst) {
                    unsafe {
                        let _ = PostMessageW(Some(HWND(hwnd as *mut c_void)), WM_VNC_FRAME, WPARAM(0), LPARAM(0));
                    }
                }
                let secs = stat_t.elapsed().as_secs_f64();
                if secs >= 10.0 {
                    let kb = bytes.swap(0, Ordering::Relaxed) as f64 / 1024.0;
                    let paints = sh.paints.swap(0, Ordering::Relaxed);
                    let paint_us = sh.paint_us.swap(0, Ordering::Relaxed);
                    let (w, h) = {
                        let fb = sh.fb.lock().unwrap();
                        (fb.w, fb.h)
                    };
                    rfb::log(&format!(
                        "statistiche {w}x{h}: {:.1} aggiornamenti/s, {:.0} KB/s, ricezione+decodifica {:.1} ms per aggiornamento, disegno {:.1} ms ({} volte)",
                        updates as f64 / secs,
                        kb / secs,
                        decode_us as f64 / 1000.0 / updates.max(1) as f64,
                        paint_us as f64 / 1000.0 / paints.max(1) as f64,
                        paints
                    ));
                    stat_t = std::time::Instant::now();
                    updates = 0;
                    decode_us = 0;
                }
            }
            Ok(ServerMsg::CutText(t)) => post(hwnd, EV_CUT_TEXT, t),
            Ok(_) => {}
            Err(e) => {
                if !sh.stop.load(Ordering::SeqCst) {
                    post(hwnd, EV_CLOSED, e);
                }
                return;
            }
        }
    }
}

/// Lettore che conta i byte ricevuti (statistiche).
struct Counting {
    inner: TcpStream,
    n: Arc<std::sync::atomic::AtomicU64>,
}

impl std::io::Read for Counting {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let r = self.inner.read(buf)?;
        self.n.fetch_add(r as u64, Ordering::Relaxed);
        Ok(r)
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut VncSession;
        if p.is_null() {
            if msg == WM_VNC_EVENT && lp.0 != 0 {
                drop(Box::from_raw(lp.0 as *mut String));
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let s = &mut *p;
        match msg {
            WM_VNC_EVENT => {
                let text = if lp.0 != 0 { *Box::from_raw(lp.0 as *mut String) } else { String::new() };
                s.on_event(wp.0, text);
                LRESULT(0)
            }
            WM_VNC_FRAME => {
                s.invalidate_dirty();
                LRESULT(0)
            }
            WM_SIZE => {
                s.invalidate();
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                s.paint();
                LRESULT(0)
            }
            WM_SETFOCUS => {
                if s.state == VncState::Connected {
                    s.push_clipboard();
                }
                LRESULT(0)
            }
            WM_KILLFOCUS => {
                s.release_all();
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                let _ = SetFocus(Some(hwnd));
                if s.state == VncState::Connected {
                    SetCapture(hwnd);
                    s.on_mouse(msg, wp, lp);
                } else if msg == WM_LBUTTONDOWN || msg == WM_LBUTTONDBLCLK {
                    let k = 96.0 / dpi_of(hwnd) as f32;
                    let (x, y) = (get_x_lparam(lp) as f32 * k, get_y_lparam(lp) as f32 * k);
                    if s.state == VncState::Disconnected && (msg == WM_LBUTTONDBLCLK || s.button.contains(x, y)) {
                        s.connect();
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_MOUSEMOVE | WM_MOUSEWHEEL => {
                if s.state == VncState::Connected {
                    s.on_mouse(msg, wp, lp);
                    if msg != WM_MOUSEMOVE && msg != WM_MOUSEWHEEL && wp.0 & 0x13 == 0 {
                        let _ = ReleaseCapture();
                    }
                }
                LRESULT(0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
                let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                if s.state != VncState::Connected {
                    if down && wp.0 == 0x0D && s.state == VncState::Disconnected {
                        s.connect();
                    }
                    return LRESULT(0);
                }
                // Alt+F4 resta a Windows; i tasti dei caratteri arrivano poi come WM_CHAR.
                if msg == WM_SYSKEYDOWN && wp.0 == 0x73 {
                    return DefWindowProcW(hwnd, msg, wp, lp);
                }
                s.on_key(wp.0 as u16, lp, down);
                LRESULT(0)
            }
            WM_CHAR | WM_SYSCHAR => {
                if s.state == VncState::Connected {
                    s.on_char(wp.0 as u32);
                }
                LRESULT(0)
            }
            WM_GETDLGCODE => LRESULT(DLGC_WANTALLKEYS as isize),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
