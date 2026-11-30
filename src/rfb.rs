//! Protocollo RFB (VNC), lato client: handshake (versioni 3.3/3.7/3.8, sicurezza "nessuna" e
//! "password VNC"), decodifica degli aggiornamenti (Raw, CopyRect, Hextile, ZRLE, cambio di
//! dimensione) e messaggi verso il server (tastiera, mouse, appunti).
//!
//! Il framebuffer è sempre BGRX a 32 bit: lo si chiede al server con SetPixelFormat, così si
//! disegna direttamente con StretchDIBits.

use std::io::{Read, Write};

/// Immagine dello schermo remoto (4 byte per pixel: B, G, R, X).
#[derive(Default)]
pub struct Fb {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
    /// Zona cambiata dall'ultimo disegno (x0, y0, x1, y1), per ridisegnare solo quella.
    pub dirty: Option<(usize, usize, usize, usize)>,
}

impl Fb {
    pub fn resize(&mut self, w: usize, h: usize) {
        self.w = w;
        self.h = h;
        self.px = vec![0; w * h * 4];
        self.dirty = Some((0, 0, w, h));
    }

    fn mark(&mut self, x: usize, y: usize, w: usize, h: usize) {
        let (x1, y1) = ((x + w).min(self.w), (y + h).min(self.h));
        if x >= x1 || y >= y1 {
            return;
        }
        self.dirty = Some(match self.dirty {
            Some((a, b, c, d)) => (a.min(x), b.min(y), c.max(x1), d.max(y1)),
            None => (x, y, x1, y1),
        });
    }

    fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, p: [u8; 4]) {
        for row in y..(y + h).min(self.h) {
            let start = (row * self.w + x.min(self.w)) * 4;
            let end = (row * self.w + (x + w).min(self.w)) * 4;
            for c in self.px[start..end].chunks_exact_mut(4) {
                c.copy_from_slice(&p);
            }
        }
    }

    fn put(&mut self, x: usize, y: usize, p: [u8; 4]) {
        if x < self.w && y < self.h {
            let i = (y * self.w + x) * 4;
            self.px[i..i + 4].copy_from_slice(&p);
        }
    }

    fn copy_rect(&mut self, sx: usize, sy: usize, dx: usize, dy: usize, w: usize, h: usize) {
        if sx + w > self.w || sy + h > self.h || dx + w > self.w || dy + h > self.h {
            return;
        }
        let tmp: Vec<u8> = (0..h).flat_map(|r| self.px[((sy + r) * self.w + sx) * 4..((sy + r) * self.w + sx + w) * 4].to_vec()).collect();
        for r in 0..h {
            let d = ((dy + r) * self.w + dx) * 4;
            self.px[d..d + w * 4].copy_from_slice(&tmp[r * w * 4..(r + 1) * w * 4]);
        }
    }
}

pub type Res<T> = Result<T, String>;

/// Registro diagnostico delle connessioni VNC (%APPDATA%\Omnix\vnc.log, accanto ai dati):
/// versioni, metodi di accesso, esiti ed errori. Mai password o contenuti dello schermo.
pub fn log(line: &str) {
    use std::io::Write as _;
    let dir = crate::store::Store::local_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("vnc.log");
    // Al massimo ~256 KB: poi si ricomincia.
    if std::fs::metadata(&path).map(|m| m.len() > 256 * 1024).unwrap_or(false) {
        let _ = std::fs::remove_file(&path);
    }
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let (h, m, s) = (t.wHour, t.wMinute, t.wSecond);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{h:02}:{m:02}:{s:02} {line}");
    }
}

fn io<T>(r: std::io::Result<T>) -> Res<T> {
    r.map_err(|e| match e.kind() {
        std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted => {
            t!("connessione chiusa dal server", "connection closed by the server").to_string()
        }
        _ => e.to_string(),
    })
}

pub fn read_n<R: Read>(r: &mut R, n: usize) -> Res<Vec<u8>> {
    let mut b = vec![0u8; n];
    io(r.read_exact(&mut b))?;
    Ok(b)
}
fn u8_<R: Read>(r: &mut R) -> Res<u8> {
    let mut b = [0u8; 1];
    io(r.read_exact(&mut b))?;
    Ok(b[0])
}
fn u16_<R: Read>(r: &mut R) -> Res<u16> {
    let mut b = [0u8; 2];
    io(r.read_exact(&mut b))?;
    Ok(u16::from_be_bytes(b))
}
fn u32_<R: Read>(r: &mut R) -> Res<u32> {
    let mut b = [0u8; 4];
    io(r.read_exact(&mut b))?;
    Ok(u32::from_be_bytes(b))
}
/// Pixel ricevuto -> BGRX. 4 o 3 byte: B, G, R (formato a 32 bit chiesto al server);
/// 2 byte: RGB565 little endian (colori ridotti).
#[inline]
pub fn conv(b: &[u8], bpp: usize) -> [u8; 4] {
    if bpp == 2 {
        let v = u16::from_le_bytes([b[0], b[1]]) as u32;
        let (r, g, bl) = ((v >> 11) & 31, (v >> 5) & 63, v & 31);
        [(bl * 255 / 31) as u8, (g * 255 / 63) as u8, (r * 255 / 31) as u8, 0]
    } else {
        [b[0], b[1], b[2], 0]
    }
}

fn pixel<R: Read>(r: &mut R, bpp: usize) -> Res<[u8; 4]> {
    let mut b = [0u8; 4];
    io(r.read_exact(&mut b[..bpp]))?;
    Ok(conv(&b, bpp))
}
fn reason<R: Read>(r: &mut R) -> String {
    match u32_(r) {
        Ok(n) if n < 4096 => read_n(r, n as usize).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default(),
        _ => String::new(),
    }
}

/// Esito dell'handshake.
pub struct Init {
    pub w: usize,
    pub h: usize,
    pub name: String,
}

/// Errori dell'handshake che richiedono una scelta dell'utente.
#[derive(Debug, PartialEq)]
pub enum AuthError {
    /// Mancano le credenziali: `user` = serve anche il nome utente (Apple ARD, account del Mac).
    NeedLogin { user: bool },
    /// Credenziali rifiutate (`user`: erano utente e password di Apple ARD).
    WrongPassword { why: String, user: bool },
    Other(String),
}

impl From<String> for AuthError {
    fn from(s: String) -> Self {
        AuthError::Other(s)
    }
}

/// Chiave DES della password VNC: primi 8 byte, con i bit di ogni byte invertiti.
pub fn vnc_key(password: &str) -> [u8; 8] {
    let mut k = [0u8; 8];
    for (i, b) in password.bytes().take(8).enumerate() {
        k[i] = b.reverse_bits();
    }
    k
}

/// Risposta alla sfida di 16 byte dell'autenticazione VNC (DES-ECB con la chiave della password).
pub fn vnc_response(password: &str, challenge: &[u8; 16]) -> Option<[u8; 16]> {
    crate::rfb::des_ecb(&vnc_key(password), challenge)
}

/// DES-ECB tramite la CNG di Windows (BCrypt).
pub fn des_ecb(key: &[u8; 8], data: &[u8; 16]) -> Option<[u8; 16]> {
    use windows::Win32::Security::Cryptography::BCRYPT_DES_ALGORITHM;
    ecb_encrypt(BCRYPT_DES_ALGORITHM, key, data)?.try_into().ok()
}

/// Cifratura a blocchi in modalità ECB (DES o AES) con la CNG di Windows.
fn ecb_encrypt(alg_id: windows::core::PCWSTR, key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    use windows::Win32::Security::Cryptography::*;
    unsafe {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        BCryptOpenAlgorithmProvider(&mut alg, alg_id, None, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0)).ok().ok()?;
        let mode: Vec<u16> = "ChainingModeECB\0".encode_utf16().collect();
        let mode_bytes = std::slice::from_raw_parts(mode.as_ptr() as *const u8, mode.len() * 2);
        let ok = BCryptSetProperty(alg.into(), BCRYPT_CHAINING_MODE, mode_bytes, 0).is_ok();
        let mut out = vec![0u8; data.len()];
        let mut done = false;
        if ok {
            let mut hkey = BCRYPT_KEY_HANDLE::default();
            if BCryptGenerateSymmetricKey(alg, &mut hkey, None, key, 0).is_ok() {
                let mut written = 0u32;
                done = BCryptEncrypt(hkey, Some(data), None, None, Some(&mut out), &mut written, BCRYPT_FLAGS(0)).is_ok() && written as usize == data.len();
                let _ = BCryptDestroyKey(hkey);
            }
        }
        let _ = BCryptCloseAlgorithmProvider(alg, 0);
        done.then_some(out)
    }
}

fn md5(data: &[u8]) -> Option<[u8; 16]> {
    use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_MD5_ALG_HANDLE};
    let mut out = [0u8; 16];
    unsafe { BCryptHash(BCRYPT_MD5_ALG_HANDLE, None, data, &mut out) }.is_ok().then_some(out)
}

fn random(buf: &mut [u8]) -> bool {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    unsafe { BCryptGenRandom(None, buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.is_ok()
}

/// Numero big-endian riportato a `len` byte (zeri a sinistra).
fn be_padded(n: &num_bigint::BigUint, len: usize) -> Vec<u8> {
    let b = n.to_bytes_be();
    let mut out = vec![0u8; len.saturating_sub(b.len())];
    out.extend_from_slice(&b[b.len().saturating_sub(len)..]);
    out
}

/// Autenticazione Apple Remote Desktop (tipo 30, Condivisione schermo di macOS): scambio
/// Diffie-Hellman, chiave AES-128 = MD5 del segreto condiviso, utente e password dell'account
/// del Mac cifrati in un blocco di 128 byte (64 + 64, terminati da zero, resto casuale).
/// `priv_key` serve solo ai test (altrimenti casuale).
pub fn ard_response(gen: u16, prime: &[u8], server_pub: &[u8], user: &str, password: &str, priv_key: Option<&[u8]>) -> Option<Vec<u8>> {
    use num_bigint::BigUint;
    let len = prime.len();
    let p = BigUint::from_bytes_be(prime);
    let mut priv_bytes = vec![0u8; len];
    match priv_key {
        Some(k) => priv_bytes = k.to_vec(),
        None => {
            if !random(&mut priv_bytes) {
                return None;
            }
        }
    }
    let x = BigUint::from_bytes_be(&priv_bytes) % &p;
    let client_pub = BigUint::from(gen).modpow(&x, &p);
    let shared = BigUint::from_bytes_be(server_pub).modpow(&x, &p);
    let key = md5(&be_padded(&shared, len))?;
    let mut creds = [0u8; 128];
    if priv_key.is_none() && !random(&mut creds) {
        return None;
    }
    let u = user.as_bytes();
    let pw = password.as_bytes();
    let (un, pn) = (u.len().min(63), pw.len().min(63));
    creds[..un].copy_from_slice(&u[..un]);
    creds[un] = 0;
    creds[64..64 + pn].copy_from_slice(&pw[..pn]);
    creds[64 + pn] = 0;
    use windows::Win32::Security::Cryptography::BCRYPT_AES_ALGORITHM;
    let mut out = ecb_encrypt(BCRYPT_AES_ALGORITHM, &key, &creds)?;
    out.extend(be_padded(&client_pub, len));
    Some(out)
}

/// Handshake completo fino a ServerInit, poi formato dei pixel e codifiche.
/// `fast`: colori ridotti (16 bit, RGB565): circa metà dei dati.
pub fn handshake<S: Read + Write>(s: &mut S, user: Option<&str>, password: Option<&str>, fast: bool) -> Result<Init, AuthError> {
    let ver = read_n(s, 12)?;
    let v = String::from_utf8_lossy(&ver).to_string();
    if !v.starts_with("RFB ") {
        return Err(AuthError::Other(t!("il server non parla il protocollo VNC (RFB)", "the server does not speak the VNC (RFB) protocol").into()));
    }
    let major: u32 = v[4..7].parse().unwrap_or(3);
    let minor: u32 = v[8..11].parse().unwrap_or(3);
    // 3.8 e successive -> 3.8; 3.7 -> 3.7; il resto (3.3-3.6, es. UltraVNC 3.4/3.6) -> 3.3.
    let minor = if major > 3 || minor >= 8 { 8 } else if minor == 7 { 7 } else { 3 };
    log(&format!("server {:?} -> uso RFB 3.{minor}", v.trim()));
    io(s.write_all(format!("RFB 003.00{minor}\n").as_bytes()))?;

    let sec: u8 = if minor == 3 {
        match u32_(s)? {
            0 => return Err(AuthError::Other(tf!("connessione rifiutata: {}", "connection refused: {}", reason(s)))),
            t => t as u8,
        }
    } else {
        let n = u8_(s)?;
        if n == 0 {
            return Err(AuthError::Other(tf!("connessione rifiutata: {}", "connection refused: {}", reason(s))));
        }
        let types = read_n(s, n as usize)?;
        log(&format!("metodi di accesso offerti: {}", types.iter().map(|t| format!("{t} ({})", sec_name(*t))).collect::<Vec<_>>().join(", ")));
        // Preferenze: nessuna, password VNC, Apple ARD (utente e password del Mac).
        let pick = if types.contains(&1) {
            1
        } else if types.contains(&2) {
            2
        } else if types.contains(&30) {
            30
        } else {
            let list: Vec<String> = types.iter().map(|t| sec_name(*t)).collect();
            return Err(AuthError::Other(tf!(
                "tipo di sicurezza non supportato ({}): sul server abilita l'autenticazione con password VNC.",
                "unsupported security type ({}): enable VNC password authentication on the server.",
                list.join(", ")
            )));
        };
        log(&format!("metodo scelto: {pick} ({}); utente {}, password {}", sec_name(pick), if user.is_some_and(|u| !u.is_empty()) { "presente" } else { "assente" }, if password.is_some_and(|p| !p.is_empty()) { "presente" } else { "assente" }));
        io(s.write_all(&[pick]))?;
        pick
    };
    match sec {
        1 => {}
        2 => {
            let Some(pw) = password.filter(|p| !p.is_empty()) else {
                return Err(AuthError::NeedLogin { user: false });
            };
            let ch: [u8; 16] = read_n(s, 16)?.try_into().unwrap();
            let resp = vnc_response(pw, &ch).ok_or(AuthError::Other("DES non disponibile".into()))?;
            io(s.write_all(&resp))?;
        }
        30 => {
            let gen = u16_(s)?;
            let len = u16_(s)? as usize;
            if !(16..=1024).contains(&len) {
                return Err(AuthError::Other("Apple ARD: parametri non validi".into()));
            }
            let prime = read_n(s, len)?;
            let server_pub = read_n(s, len)?;
            let (Some(u), Some(pw)) = (user.filter(|u| !u.is_empty()), password.filter(|p| !p.is_empty())) else {
                return Err(AuthError::NeedLogin { user: true });
            };
            let resp = ard_response(gen, &prime, &server_pub, u, pw, None).ok_or(AuthError::Other("Apple ARD: cifratura non riuscita".into()))?;
            io(s.write_all(&resp))?;
        }
        t => {
            return Err(AuthError::Other(tf!("tipo di sicurezza non supportato: {}", "unsupported security type: {}", sec_name(t))));
        }
    }
    // SecurityResult: in 3.8 sempre, prima solo dopo la password.
    if minor == 8 || sec != 1 {
        let result = u32_(s)?;
        log(&format!("esito dell'accesso: {result} ({})", if result == 0 { "OK" } else { "rifiutato" }));
        if result != 0 {
            let why = if minor == 8 { reason(s) } else { String::new() };
            log(&format!("motivo indicato dal server: {why:?}"));
            return Err(if sec == 1 { AuthError::Other(why) } else { AuthError::WrongPassword { why, user: sec == 30 } });
        }
    }
    io(s.write_all(&[1]))?; // ClientInit: sessione condivisa
    let w = u16_(s)? as usize;
    let h = u16_(s)? as usize;
    let _server_pf = read_n(s, 16)?;
    let n = u32_(s)? as usize;
    let name = String::from_utf8_lossy(&read_n(s, n.min(1 << 16))?).into_owned();
    log(&format!("schermo {w}x{h}, nome {name:?}"));

    // SetPixelFormat: 32 bpp, profondità 24, little endian, true colour, R<<16 G<<8 B;
    // con i colori ridotti 16 bpp RGB565.
    let pf = if fast { [16u8, 16, 0, 1, 0, 31, 0, 63, 0, 31, 11, 5, 0, 0, 0, 0] } else { [32u8, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0] };
    log(&format!("formato dei pixel: {}", if fast { "16 bit (colori ridotti)" } else { "32 bit" }));
    let mut m = vec![0u8, 0, 0, 0];
    m.extend_from_slice(&pf);
    io(s.write_all(&m))?;
    // SetEncodings: ZRLE, Hextile, CopyRect, Raw, DesktopSize (pseudo).
    let encs: [i32; 5] = [16, 5, 1, 0, -223];
    let mut m = vec![2u8, 0];
    m.extend_from_slice(&(encs.len() as u16).to_be_bytes());
    for e in encs {
        m.extend_from_slice(&e.to_be_bytes());
    }
    io(s.write_all(&m))?;
    Ok(Init { w, h, name })
}

fn sec_name(t: u8) -> String {
    match t {
        0 => "invalid".into(),
        1 => "None".into(),
        2 => "VNC".into(),
        5 => "RA2".into(),
        6 => "RA2ne".into(),
        16 => "Tight".into(),
        18 => "TLS".into(),
        19 => "VeNCrypt".into(),
        30 => "Apple ARD".into(),
        113 | 114 => "UltraVNC MS-Logon".into(),
        n => format!("#{n}"),
    }
}

/// Richiesta di aggiornamento dello schermo.
pub fn update_request(incremental: bool, w: usize, h: usize) -> Vec<u8> {
    let mut m = vec![3u8, incremental as u8, 0, 0, 0, 0];
    m.extend_from_slice(&(w.min(65535) as u16).to_be_bytes());
    m.extend_from_slice(&(h.min(65535) as u16).to_be_bytes());
    m
}

pub fn key_event(down: bool, keysym: u32) -> Vec<u8> {
    let mut m = vec![4u8, down as u8, 0, 0];
    m.extend_from_slice(&keysym.to_be_bytes());
    m
}

pub fn pointer_event(buttons: u8, x: usize, y: usize) -> Vec<u8> {
    let mut m = vec![5u8, buttons];
    m.extend_from_slice(&(x.min(65535) as u16).to_be_bytes());
    m.extend_from_slice(&(y.min(65535) as u16).to_be_bytes());
    m
}

/// Testo verso gli appunti del server (Latin-1: i caratteri fuori sono sostituiti da '?').
pub fn client_cut_text(text: &str) -> Vec<u8> {
    let bytes: Vec<u8> = text.replace("\r\n", "\n").chars().map(|c| if (c as u32) < 256 { c as u8 } else { b'?' }).collect();
    let mut m = vec![6u8, 0, 0, 0];
    m.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    m.extend_from_slice(&bytes);
    m
}

/// Messaggio ricevuto dal server.
#[derive(Debug, PartialEq)]
pub enum ServerMsg {
    /// Aggiornamento applicato al framebuffer (`resized`: è cambiata la dimensione).
    Update { resized: bool },
    Bell,
    CutText(String),
    Other,
}

/// Stato di decodifica che dura per tutta la connessione (lo stream zlib di ZRLE).
pub struct Decoder {
    zrle: Box<miniz_oxide::inflate::stream::InflateState>,
    /// Byte per pixel nel formato chiesto al server (4, oppure 2 con i colori ridotti).
    bpp: usize,
}

impl Default for Decoder {
    fn default() -> Self {
        Decoder::new(false)
    }
}

impl Decoder {
    pub fn new(fast: bool) -> Self {
        Decoder { zrle: miniz_oxide::inflate::stream::InflateState::new_boxed(miniz_oxide::DataFormat::Zlib), bpp: if fast { 2 } else { 4 } }
    }
}

impl Decoder {
    /// Legge un messaggio del server e, se è un aggiornamento, lo applica a `fb`.
    /// `on_update` viene chiamata appena inizia un aggiornamento, prima di decodificarlo: lì si
    /// chiede già il successivo, così rete, server e decodifica lavorano in parallelo.
    pub fn read_msg<R: Read>(&mut self, r: &mut R, fb: &std::sync::Mutex<Fb>, on_update: &mut dyn FnMut()) -> Res<ServerMsg> {
        match u8_(r)? {
            0 => {
                u8_(r)?;
                let n = u16_(r)?;
                on_update();
                let mut resized = false;
                for _ in 0..n {
                    let x = u16_(r)? as usize;
                    let y = u16_(r)? as usize;
                    let w = u16_(r)? as usize;
                    let h = u16_(r)? as usize;
                    let enc = u32_(r)? as i32;
                    if enc != -223 {
                        fb.lock().unwrap().mark(x, y, w, h);
                    }
                    match enc {
                        0 => {
                            let bpp = self.bpp;
                            let data = read_n(r, w * h * bpp)?;
                            let mut f = fb.lock().unwrap();
                            for row in 0..h {
                                if y + row >= f.h || x >= f.w {
                                    continue;
                                }
                                let cols = w.min(f.w - x);
                                let d = ((y + row) * f.w + x) * 4;
                                if bpp == 4 {
                                    f.px[d..d + cols * 4].copy_from_slice(&data[row * w * 4..row * w * 4 + cols * 4]);
                                    for p in f.px[d..d + cols * 4].chunks_exact_mut(4) {
                                        p[3] = 0;
                                    }
                                } else {
                                    for c in 0..cols {
                                        let s = (row * w + c) * bpp;
                                        f.px[d + c * 4..d + c * 4 + 4].copy_from_slice(&conv(&data[s..s + bpp], bpp));
                                    }
                                }
                            }
                        }
                        1 => {
                            let sx = u16_(r)? as usize;
                            let sy = u16_(r)? as usize;
                            fb.lock().unwrap().copy_rect(sx, sy, x, y, w, h);
                        }
                        5 => self.hextile(r, fb, x, y, w, h)?,
                        16 => {
                            let len = u32_(r)? as usize;
                            let data = read_n(r, len)?;
                            let raw = self.inflate(&data)?;
                            zrle(&raw, &mut fb.lock().unwrap(), x, y, w, h, if self.bpp == 4 { 3 } else { self.bpp })?;
                        }
                        -223 => {
                            fb.lock().unwrap().resize(w, h);
                            resized = true;
                        }
                        e => return Err(tf!("codifica non supportata dal client: {e}", "encoding not supported by the client: {e}")),
                    }
                }
                Ok(ServerMsg::Update { resized })
            }
            1 => {
                // SetColorMapEntries (non usato con true colour): si salta.
                u8_(r)?;
                u16_(r)?;
                let n = u16_(r)? as usize;
                read_n(r, n * 6)?;
                Ok(ServerMsg::Other)
            }
            2 => Ok(ServerMsg::Bell),
            3 => {
                read_n(r, 3)?;
                let n = u32_(r)? as usize;
                let b = read_n(r, n.min(16 << 20))?;
                Ok(ServerMsg::CutText(b.iter().map(|&c| c as char).collect::<String>().replace('\n', "\r\n")))
            }
            t => Err(tf!("messaggio del server sconosciuto ({t})", "unknown server message ({t})")),
        }
    }

    fn hextile<R: Read>(&mut self, r: &mut R, fb: &std::sync::Mutex<Fb>, x0: usize, y0: usize, w: usize, h: usize) -> Res<()> {
        let (mut bg, mut fg) = ([0u8; 4], [0u8; 4]);
        let mut ty = y0;
        while ty < y0 + h {
            let th = 16.min(y0 + h - ty);
            let mut tx = x0;
            while tx < x0 + w {
                let tw = 16.min(x0 + w - tx);
                let sub = u8_(r)?;
                let bpp = self.bpp;
                if sub & 1 != 0 {
                    let data = read_n(r, tw * th * bpp)?;
                    let mut f = fb.lock().unwrap();
                    for row in 0..th {
                        for col in 0..tw {
                            let i = (row * tw + col) * bpp;
                            f.put(tx + col, ty + row, conv(&data[i..i + bpp], bpp));
                        }
                    }
                } else {
                    if sub & 2 != 0 {
                        bg = pixel(r, bpp)?;
                    }
                    if sub & 4 != 0 {
                        fg = pixel(r, bpp)?;
                    }
                    fb.lock().unwrap().fill(tx, ty, tw, th, bg);
                    if sub & 8 != 0 {
                        let n = u8_(r)?;
                        let coloured = sub & 16 != 0;
                        let mut f = fb.lock().unwrap();
                        for _ in 0..n {
                            let c = if coloured {
                                pixel(r, bpp)?
                            } else {
                                fg
                            };
                            let xy = u8_(r)?;
                            let wh = u8_(r)?;
                            let (sx, sy) = ((xy >> 4) as usize, (xy & 15) as usize);
                            let (sw, sh) = ((wh >> 4) as usize + 1, (wh & 15) as usize + 1);
                            f.fill(tx + sx, ty + sy, sw.min(tw.saturating_sub(sx)), sh.min(th.saturating_sub(sy)), c);
                        }
                    }
                }
                tx += 16;
            }
            ty += 16;
        }
        Ok(())
    }

    /// Decompressione nello stream zlib unico della connessione (ZRLE).
    fn inflate(&mut self, data: &[u8]) -> Res<Vec<u8>> {
        use miniz_oxide::inflate::stream::inflate;
        use miniz_oxide::{MZFlush, MZStatus};
        let mut out = Vec::with_capacity(data.len() * 4);
        let mut buf = vec![0u8; 64 * 1024];
        let mut input = data;
        loop {
            let res = inflate(&mut self.zrle, input, &mut buf, MZFlush::Sync);
            out.extend_from_slice(&buf[..res.bytes_written]);
            input = &input[res.bytes_consumed..];
            match res.status {
                Ok(MZStatus::Ok) | Ok(MZStatus::StreamEnd) => {}
                Err(miniz_oxide::MZError::Buf) => {}
                Err(e) => return Err(format!("zlib: {e:?}")),
                _ => {}
            }
            if input.is_empty() && res.bytes_written < buf.len() {
                break;
            }
            if res.bytes_consumed == 0 && res.bytes_written == 0 {
                break;
            }
        }
        Ok(out)
    }
}

/// Decodifica ZRLE (tile 64x64; CPIXEL di `cpp` byte: 3 = B, G, R; 2 = RGB565).
pub fn zrle(raw: &[u8], fb: &mut Fb, x0: usize, y0: usize, w: usize, h: usize, cpp: usize) -> Res<()> {
    let bad = || t!("dati ZRLE non validi", "invalid ZRLE data").to_string();
    let mut p = 0usize;
    let mut take = |n: usize| -> Res<&[u8]> {
        if p + n > raw.len() {
            return Err(bad());
        }
        let s = &raw[p..p + n];
        p += n;
        Ok(s)
    };
    let mut ty = y0;
    while ty < y0 + h {
        let th = 64.min(y0 + h - ty);
        let mut tx = x0;
        while tx < x0 + w {
            let tw = 64.min(x0 + w - tx);
            let sub = take(1)?[0];
            let cp = |b: &[u8]| conv(b, cpp);
            match sub {
                0 => {
                    let d = take(tw * th * cpp)?;
                    for i in 0..tw * th {
                        fb.put(tx + i % tw, ty + i / tw, cp(&d[i * cpp..]));
                    }
                }
                1 => {
                    let c = cp(take(cpp)?);
                    fb.fill(tx, ty, tw, th, c);
                }
                2..=16 => {
                    let n = sub as usize;
                    let pal: Vec<[u8; 4]> = take(n * cpp)?.chunks_exact(cpp).map(cp).collect();
                    let bits = if n == 2 { 1 } else if n <= 4 { 2 } else { 4 };
                    let row_bytes = (tw * bits).div_ceil(8);
                    let d = take(row_bytes * th)?;
                    for row in 0..th {
                        for col in 0..tw {
                            let bit = col * bits;
                            let byte = d[row * row_bytes + bit / 8];
                            let idx = (byte >> (8 - bits - bit % 8)) & ((1 << bits) - 1);
                            fb.put(tx + col, ty + row, *pal.get(idx as usize).ok_or_else(bad)?);
                        }
                    }
                }
                128 | 130..=255 => {
                    let pal: Vec<[u8; 4]> = if sub == 128 { Vec::new() } else { take((sub as usize - 128) * cpp)?.chunks_exact(cpp).map(cp).collect() };
                    let total = tw * th;
                    let mut i = 0;
                    while i < total {
                        let (c, run) = if sub == 128 {
                            let c = cp(take(cpp)?);
                            (c, true)
                        } else {
                            let b = take(1)?[0];
                            (*pal.get((b & 127) as usize).ok_or_else(bad)?, b & 128 != 0)
                        };
                        let mut len = 1;
                        if run {
                            loop {
                                let b = take(1)?[0];
                                len += b as usize;
                                if b != 255 {
                                    break;
                                }
                            }
                        }
                        for _ in 0..len.min(total - i) {
                            fb.put(tx + i % tw, ty + i / tw, c);
                            i += 1;
                        }
                    }
                }
                _ => return Err(bad()),
            }
            tx += 64;
        }
        ty += 64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn des_vnc() {
        // Vettore noto: chiave tutta 0x01 (pari a sé stessa con i bit invertiti? no: 0x80),
        // verificato con OpenSSL: DES-ECB(key=8080808080808080, 0000...) .
        let k = vnc_key("\u{1}\u{1}\u{1}\u{1}\u{1}\u{1}\u{1}\u{1}");
        assert_eq!(k, [0x80; 8]);
        let out = des_ecb(&[0x01; 8], &[0u8; 16]).unwrap();
        // DES con chiave debole 0101010101010101 su blocco zero: 8CA64DE9C1B123A7 (vettore standard).
        assert_eq!(&out[..8], &[0x8C, 0xA6, 0x4D, 0xE9, 0xC1, 0xB1, 0x23, 0xA7]);
        assert_eq!(&out[..8], &out[8..]);
    }

    #[test]
    fn zrle_tiles() {
        let mut fb = Fb::default();
        fb.resize(4, 2);
        // tile solido rosso (CPIXEL B,G,R)
        zrle(&[1, 0, 0, 255], &mut fb, 0, 0, 4, 2, 3).unwrap();
        assert_eq!(&fb.px[0..4], &[0, 0, 255, 0]);
        // palette 2 colori, 1 bit per pixel: riga 1 = 1010, riga 2 = 0101
        zrle(&[2, 0, 0, 0, 255, 255, 255, 0b1010_0000, 0b0101_0000], &mut fb, 0, 0, 4, 2, 3).unwrap();
        assert_eq!(&fb.px[0..4], &[255, 255, 255, 0]);
        assert_eq!(&fb.px[4..8], &[0, 0, 0, 0]);
        // RLE semplice: 8 pixel verdi (run 7 + 1)
        zrle(&[128, 0, 255, 0, 7], &mut fb, 0, 0, 4, 2, 3).unwrap();
        assert!(fb.px.chunks(4).all(|p| p == [0, 255, 0, 0]));
        // palette RLE: indice 0 in run di 3, poi 5 pixel di indice 1
        zrle(&[130, 1, 2, 3, 4, 5, 6, 0x80, 2, 0x81, 4], &mut fb, 0, 0, 4, 2, 3).unwrap();
        assert_eq!(&fb.px[0..4], &[1, 2, 3, 0]);
        assert_eq!(&fb.px[12..16], &[4, 5, 6, 0]);
        assert!(zrle(&[2, 0], &mut fb, 0, 0, 4, 2, 3).is_err(), "dati troncati");
    }

    #[test]
    fn messages() {
        assert_eq!(key_event(true, 0xff0d), vec![4, 1, 0, 0, 0, 0, 0xff, 0x0d]);
        assert_eq!(pointer_event(1, 300, 2), vec![5, 1, 1, 44, 0, 2]);
        assert_eq!(client_cut_text("a€\r\nb"), vec![6, 0, 0, 0, 0, 0, 0, 4, b'a', b'?', b'\n', b'b']);
        assert_eq!(update_request(true, 800, 600), vec![3, 1, 0, 0, 0, 0, 3, 32, 2, 88]);
        // RGB565: bianco, rosso puro, verde puro
        assert_eq!(conv(&0xFFFFu16.to_le_bytes(), 2), [255, 255, 255, 0]);
        assert_eq!(conv(&0xF800u16.to_le_bytes(), 2), [0, 0, 255, 0]);
        assert_eq!(conv(&0x07E0u16.to_le_bytes(), 2), [0, 255, 0, 0]);
    }
}
