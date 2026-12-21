//! Sessione RDP per l'app Swift con IronRDP (`ironrdp-client`): connessione, NLA/CredSSP,
//! RD Gateway, grafica e ridimensionamento dinamico. Su Windows l'app usa invece mstscax.dll.
//!
//! La configurazione parte dallo stesso file .rdp che si genererebbe per Windows App, più
//! utente e password risolti da omnix-core (Portachiavi, 1Password, regole).

use std::sync::{Arc, Mutex};

use ironrdp::client::config::ConfigBuilder;
use ironrdp::client::output_channel::output_channel;
use ironrdp::client::rdp::{AutoReconnectDecision, RdpClient, RdpInputEvent, RdpInputSender, RdpOutputEvent};
use ironrdp::input::{Database, MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use omnix_core::{t, tf};

use crate::keys;
use crate::remote::*;

pub struct Rdp {
    sender: Arc<Mutex<Option<RdpInputSender>>>,
    db: Mutex<Database>,
    buttons: Mutex<u8>,
    /// Appunti del Mac (NSPasteboard): solo dal thread principale.
    #[cfg(target_os = "macos")]
    clip: Mutex<Option<MainThread<ironrdp_cliprdr_native::MacClipboard>>>,
}

/// Oggetto usato solo dal thread principale (creato, interrogato e rilasciato lì).
#[cfg(target_os = "macos")]
struct MainThread<T>(T);
#[cfg(target_os = "macos")]
unsafe impl<T> Send for MainThread<T> {}

/// Messaggi degli appunti verso la sessione (il mittente arriva quando parte il client).
#[derive(Debug)]
struct ClipProxy(Arc<Mutex<Option<RdpInputSender>>>);

impl ironrdp_cliprdr::backend::ClipboardMessageProxy for ClipProxy {
    fn send_clipboard_message(&self, message: ironrdp_cliprdr::backend::ClipboardMessage) {
        if let Some(s) = self.0.lock().unwrap().as_ref() {
            let _ = s.send_clipboard(message);
        }
    }
}

// ------------------------------------------------------------------ certificati

/// Certificati RDP accettati: host → impronta SHA-256 (per computer, non nel file sincronizzato,
/// come fa il Desktop remoto di Windows).
fn known_certs_path() -> std::path::PathBuf {
    omnix_core::store::Store::local_dir().join("rdp-certificates.json")
}

fn known_certs() -> std::collections::BTreeMap<String, String> {
    std::fs::read(known_certs_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn remember_cert(host: &str, fp: &str) {
    let mut m = known_certs();
    m.insert(host.to_lowercase(), fp.to_string());
    let p = known_certs_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, serde_json::to_vec_pretty(&m).unwrap_or_default());
}

fn fingerprint(der: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(der).iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// Il certificato non è valido per il sistema (autofirmato, nome diverso…): si accetta se è
/// quello già confermato per l'host, altrimenti si chiede all'utente.
fn cert_check(sh: &Arc<Shared>, host: &str, der: &[u8], reason: &str) -> bool {
    let fp = fingerprint(der);
    let known = known_certs().get(&host.to_lowercase()).cloned();
    if known.as_deref() == Some(fp.as_str()) {
        return true;
    }
    // Impostazioni › «Avvisa se l'identità del server non è verificabile» spenta (come su
    // Windows): si accetta senza chiedere, ma un certificato cambiato si segnala sempre.
    if known.is_none() && omnix_core::store::Store::load().ui.rdp_no_server_check {
        return true;
    }
    let q = serde_json::json!({ "host": host, "fingerprint": fp, "reason": reason, "changed": known.is_some() });
    let (ok, remember) = sh.ask_cert(&q.to_string());
    if ok && remember {
        remember_cert(host, &fp);
    }
    ok
}

impl Rdp {
    fn ops(&self, ops: impl IntoIterator<Item = Operation>) {
        let events = self.db.lock().unwrap().apply(ops);
        if events.is_empty() {
            return;
        }
        if let Some(s) = self.sender.lock().unwrap().as_ref() {
            let _ = s.try_send(RdpInputEvent::FastPath(events));
        }
    }

    fn mouse(&self, x: u32, y: u32, buttons: u8) -> Vec<Operation> {
        let mut ops = vec![Operation::MouseMove(MousePosition { x: x.min(u16::MAX as u32) as u16, y: y.min(u16::MAX as u32) as u16 })];
        let mut prev = self.buttons.lock().unwrap();
        for (bit, b) in [(1u8, MouseButton::Left), (2, MouseButton::Middle), (4, MouseButton::Right)] {
            match (*prev & bit != 0, buttons & bit != 0) {
                (false, true) => ops.push(Operation::MouseButtonPressed(b)),
                (true, false) => ops.push(Operation::MouseButtonReleased(b)),
                _ => {}
            }
        }
        *prev = buttons;
        ops
    }
}

impl Backend for Rdp {
    fn key_code(&self, mac: u16, _plain: &str) -> Option<u32> {
        keys::scancode(mac).map(u32::from)
    }
    fn text_as_codes(&self) -> bool {
        true
    }
    fn send_key(&self, code: u32, down: bool) {
        let sc = Scancode::from_u16(code as u16);
        self.ops([if down { Operation::KeyPressed(sc) } else { Operation::KeyReleased(sc) }]);
    }
    fn send_char(&self, c: char) {
        self.ops([Operation::UnicodeKeyPressed(c), Operation::UnicodeKeyReleased(c)]);
    }
    fn pointer(&self, x: u32, y: u32, buttons: u8) {
        let ops = self.mouse(x, y, buttons);
        self.ops(ops);
    }
    fn scroll(&self, x: u32, y: u32, buttons: u8, dy: i32, dx: i32) {
        let mut ops = self.mouse(x, y, buttons);
        if dy != 0 {
            ops.push(Operation::WheelRotations(WheelRotations { is_vertical: true, rotation_units: (dy * 120).clamp(-32000, 32000) as i16 }));
        }
        if dx != 0 {
            ops.push(Operation::WheelRotations(WheelRotations { is_vertical: false, rotation_units: (dx * 120).clamp(-32000, 32000) as i16 }));
        }
        self.ops(ops);
    }
    fn resize(&self, w: u32, h: u32, scale: u32) {
        if w < 200 || h < 200 {
            return;
        }
        // Larghezza pari (richiesta da Display Control).
        let (w, h) = ((w & !1).min(8192) as u16, h.min(8192) as u16);
        if let Some(s) = self.sender.lock().unwrap().as_ref() {
            let _ = s.try_send(RdpInputEvent::Resize { width: w, height: h, scale_factor: scale.clamp(100, 500), physical_size: None });
        }
    }
    fn ctrl_alt_del(&self) {
        let (ctrl, alt, del) = (Scancode::from_u16(0x1D), Scancode::from_u16(0x38), Scancode::from_u16(0xE053));
        self.ops([
            Operation::KeyPressed(ctrl),
            Operation::KeyPressed(alt),
            Operation::KeyPressed(del),
            Operation::KeyReleased(del),
            Operation::KeyReleased(alt),
            Operation::KeyReleased(ctrl),
        ]);
    }
    fn stop(&self) {
        if let Some(s) = self.sender.lock().unwrap().take() {
            s.request_close();
        }
    }
    fn poll(&self) {
        #[cfg(target_os = "macos")]
        if let Some(c) = self.clip.lock().unwrap().as_mut() {
            c.0.poll();
        }
    }
}

/// Da chiamare sul thread principale (gli appunti del Mac nascono e vivono lì).
pub fn start(sh: Arc<Shared>, spec: OpenSpec) -> Rdp {
    let sender = Arc::new(Mutex::new(None));
    let s2 = sender.clone();
    // Gli appunti del Mac si possono creare solo dal thread principale (l'app); altrove (test)
    // la sessione resta senza appunti.
    #[cfg(target_os = "macos")]
    let main = unsafe { libc::pthread_main_np() } == 1;
    #[cfg(target_os = "macos")]
    let (clip, factory) = match main.then(|| ironrdp_cliprdr_native::MacClipboard::new(ClipProxy(sender.clone()))) {
        Some(Ok(c)) => {
            let f = c.backend_factory();
            (Some(MainThread(c)), Some(f))
        }
        _ => (None, None),
    };
    #[cfg(not(target_os = "macos"))]
    let factory: Option<Box<dyn ironrdp_cliprdr::backend::CliprdrBackendFactory + Send>> = {
        let _ = ClipProxy(sender.clone());
        None
    };
    std::thread::spawn(move || {
        if let Err(e) = run(&sh, &s2, spec, factory) {
            if !sh.stopped() {
                sh.emit(EV_CLOSED, &e);
            }
        }
    });
    Rdp {
        sender,
        db: Mutex::new(Database::new()),
        buttons: Mutex::new(0),
        #[cfg(target_os = "macos")]
        clip: Mutex::new(clip),
    }
}

/// Utente e dominio per CredSSP. Un dominio in forma DNS ("horsa.it") non è il nome NetBIOS
/// che NTLM si aspetta: Windows (mstsc) lo risolve da sé, qui si manda il nome nella forma UPN
/// "utente@horsa.it" senza dominio, come FreeRDP. "DOMINIO\\utente" e "utente@dominio" scritti
/// nel nome utente restano come sono.
pub(crate) fn login_identity(user: &str, domain: &str) -> (String, Option<String>) {
    let (u, d) = (user.trim(), domain.trim());
    if d.is_empty() || u.contains('\\') || u.contains('@') {
        (u.to_string(), None)
    } else if d.contains('.') {
        (format!("{u}@{d}"), None)
    } else {
        (u.to_string(), Some(d.to_string()))
    }
}

fn run(
    sh: &Arc<Shared>,
    sender: &Mutex<Option<RdpInputSender>>,
    spec: OpenSpec,
    clipboard: Option<Box<dyn ironrdp_cliprdr::backend::CliprdrBackendFactory + Send>>,
) -> Result<(), String> {
    let (w, h, scale) = (spec.width, spec.height, spec.scale);
    let layout = spec.keyboard_layout;
    let target = crate::remote_target(&spec)?;
    let mut conn = target.conn.clone();
    // Nome dell'host per il certificato (anche quando ci si collega al tunnel locale).
    let cert_host = conn.host.trim().to_string();
    // Gateway SSH: il client si collega al tunnel locale, tenuto aperto finché dura la sessione.
    let _tunnel = match &target.gateway {
        Some(g) => {
            if target.password.as_deref().is_some_and(|p| !p.is_empty()) && !conn.username.trim().is_empty() {
                sh.emit(EV_STATUS, &tf!("Tunnel SSH via {}…", "SSH tunnel via {}…", g.label));
                let t = crate::open_tunnel(g, conn.host.trim(), conn.effective_port())?;
                conn.host = "127.0.0.1".into();
                conn.port = t.port;
                Some(t)
            } else {
                None
            }
        }
        None => None,
    };
    let c = &conn;
    let Some(password) = target.password.clone().filter(|p| !p.is_empty()) else {
        sh.emit(EV_NEED_LOGIN, "");
        return Ok(());
    };
    if c.username.trim().is_empty() {
        sh.emit(EV_NEED_LOGIN, "");
        return Ok(());
    }

    let mut ps = ironrdp_propertyset::PropertySet::new();
    if let Err(errs) = ironrdp_rdpfile::load(&mut ps, &crate::rdp_file(c)) {
        return Err(format!("file .rdp: {}", errs.iter().map(|e| format!("{e:?}")).collect::<Vec<_>>().join("; ")));
    }
    let mut b = ConfigBuilder::from_property_set(&ps).map_err(|e| format!("{e:#}"))?;
    let (user, domain) = login_identity(&c.username, &c.domain);
    b = b.with_username(&user).with_password(password.clone());
    if let Some(d) = &domain {
        b = b.with_domain(d);
    }
    if !c.gateway.trim().is_empty() {
        // Come «usa le stesse credenziali per il gateway» di Windows.
        b = b.with_gateway_username(if c.domain.trim().is_empty() { c.username.trim().to_string() } else { format!("{}\\{}", c.domain.trim(), c.username.trim()) });
        b = b.with_gateway_password(password);
    }
    if w >= 200 && h >= 200 {
        b = b.with_desktop_width((w & !1).min(8192) as u16).with_desktop_height(h.min(8192) as u16);
    }
    if layout != 0 {
        b = b.with_keyboard_layout(layout);
    }
    if scale >= 100 {
        b = b.with_desktop_scale_factor(scale.min(500));
    }
    let host = std::process::Command::new("scutil").arg("--get").arg("ComputerName").output().ok().and_then(|o| String::from_utf8(o.stdout).ok()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    b = b.with_client_name(host.unwrap_or_else(|| "Omnix".into()));
    // Come FreeRDP e ironrdp-viewer: versione del client, cartella fittizia, piattaforma.
    let ver: Vec<u32> = env!("CARGO_PKG_VERSION").split('.').filter_map(|p| p.parse().ok()).collect();
    b = b
        .with_client_build(ver.iter().fold(0, |a, v| a * 10 + v))
        .with_client_dir("C:\\Windows\\System32\\mstscax.dll")
        .with_platform(if cfg!(target_os = "ios") {
            ironrdp::pdu::rdp::capability_sets::MajorPlatformType::IOS
        } else {
            ironrdp::pdu::rdp::capability_sets::MajorPlatformType::MACINTOSH
        });
    // Certificato: valido per il sistema, oppure confermato dall'utente (impronta ricordata).
    let sh_cert = sh.clone();
    b = b.with_certificate_validation(ironrdp_tls::CertificateValidation::Strict).with_certificate_validation_callback(Arc::new(
        move |der: &[u8], _name: &str, reason: &str| cert_check(&sh_cert, &cert_host, der, reason),
    ));
    let config = b.build().map_err(|e| format!("{e:#}"))?;

    if sh.stopped() {
        return Ok(());
    }
    sh.emit(EV_STATUS, &tf!("Connessione a {}…", "Connecting to {}…", c.address()));
    let rt = Arc::new(tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().map_err(|e| e.to_string())?);
    let (out_tx, mut out_rx) = output_channel(64);
    let mut client = RdpClient::new(config, out_tx).with_desktop_updates();
    if let Some(f) = clipboard.filter(|_| c.redirect_clipboard) {
        client = client.with_cliprdr_backend_factory(f);
    }
    *sender.lock().unwrap() = Some(client.input_sender());
    if sh.stopped() {
        return Ok(());
    }
    let rt2 = rt.clone();
    let engine = std::thread::spawn(move || rt2.block_on(client.run()));

    let mut connected = false;
    let mut ended = false;
    rt.block_on(async {
        while let Some(ev) = out_rx.recv().await {
            match ev {
                RdpOutputEvent::Connected => {
                    connected = true;
                    sh.emit(EV_CONNECTED, "");
                }
                RdpOutputEvent::DesktopSize(ds) => {
                    let mut fb = sh.fb.lock().unwrap();
                    if fb.w != ds.width as usize || fb.h != ds.height as usize {
                        fb.resize(ds.width as usize, ds.height as usize);
                    }
                }
                RdpOutputEvent::DesktopUpdate(u) => {
                    let (buf, width, height, r) = u.into_parts();
                    {
                        let mut fb = sh.fb.lock().unwrap();
                        let (fw, fh) = (width.get() as usize, height.get() as usize);
                        if fb.w != fw || fb.h != fh {
                            fb.resize(fw, fh);
                        }
                        let (l, t, rw) = (r.left as usize, r.top as usize, (r.right - r.left) as usize + 1);
                        for (row, line) in buf.chunks_exact(rw).enumerate() {
                            let y = t + row;
                            if y >= fb.h || l + rw > fb.w {
                                break;
                            }
                            let start = (y * fb.w + l) * 4;
                            for (i, p) in line.iter().enumerate() {
                                fb.px[start + i * 4..start + i * 4 + 4].copy_from_slice(&p.to_le_bytes());
                            }
                        }
                    }
                    sh.emit(EV_FRAME, "");
                }
                RdpOutputEvent::Image { buffer, width, height } => {
                    {
                        let mut fb = sh.fb.lock().unwrap();
                        let (fw, fh) = (width.get() as usize, height.get() as usize);
                        if fb.w != fw || fb.h != fh {
                            fb.resize(fw, fh);
                        }
                        for (i, p) in buffer.iter().enumerate().take(fw * fh) {
                            fb.px[i * 4..i * 4 + 4].copy_from_slice(&p.to_le_bytes());
                        }
                    }
                    sh.emit(EV_FRAME, "");
                }
                RdpOutputEvent::ConnectionFailure(e) => {
                    let msg = e.report().to_string();
                    let lower = msg.to_lowercase();
                    if !connected && (lower.contains("logon") || lower.contains("credssp") || lower.contains("authentication") || lower.contains("access denied")) {
                        sh.emit(EV_WRONG_LOGIN, &msg);
                    } else {
                        sh.emit(EV_CLOSED, &msg);
                    }
                    ended = true;
                    break;
                }
                RdpOutputEvent::AutoReconnecting { attempt, maximum_attempts, response, .. } => {
                    let _ = response.send(if sh.stopped() { AutoReconnectDecision::Stop } else { AutoReconnectDecision::Continue });
                    sh.emit(EV_STATUS, &tf!("Riconnessione ({attempt}/{maximum_attempts})…", "Reconnecting ({attempt}/{maximum_attempts})…"));
                }
                RdpOutputEvent::AutoReconnected => sh.emit(EV_CONNECTED, ""),
                RdpOutputEvent::Terminated(r) => {
                    let (ev, msg) = match r {
                        Ok(reason) => (EV_ENDED, tf!("Sessione terminata: {reason}", "Session ended: {reason}")),
                        Err(e) => (EV_CLOSED, e.report().to_string()),
                    };
                    if !sh.stopped() {
                        sh.emit(ev, &msg);
                    }
                    ended = true;
                    break;
                }
                _ => {}
            }
        }
    });
    sender.lock().unwrap().take();
    let _ = engine.join();
    if !sh.stopped() && !ended {
        // Canale chiuso senza un evento di fine.
        sh.emit(EV_CLOSED, t!("Connessione chiusa.", "Connection closed."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::login_identity;

    #[test]
    fn identity() {
        assert_eq!(login_identity("admin.tdr", "horsa.it"), ("admin.tdr@horsa.it".into(), None));
        assert_eq!(login_identity("admin", "HORSA"), ("admin".into(), Some("HORSA".into())));
        assert_eq!(login_identity("admin", ""), ("admin".into(), None));
        assert_eq!(login_identity("HORSA\\admin", "x.it"), ("HORSA\\admin".into(), None));
        assert_eq!(login_identity("a@b.it", "x.it"), ("a@b.it".into(), None));
    }
}
