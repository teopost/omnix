//! Chiavi SSH custodite da 1Password.
//!
//! Omnix conosce solo la chiave **pubblica** dell'elemento «Chiave SSH»: la scrive in un file
//! `.pub` e la passa a ssh con `IdentitiesOnly`, così ssh chiede proprio quella chiave all'agent
//! SSH dell'app 1Password, che firma dopo la conferma dell'utente. La chiave privata non esce mai
//! da 1Password e Omnix non la legge.

use std::io::{Read, Write};
use std::path::PathBuf;

use crate::store::{Connection, Store};

/// Pipe dell'agent su Windows: la stessa dell'agent di OpenSSH, che 1Password sostituisce.
#[cfg(windows)]
const PIPE: &str = r"\\.\pipe\openssh-ssh-agent";

const REQUEST_IDENTITIES: u8 = 11;
const IDENTITIES_ANSWER: u8 = 12;

/// "tipo base64" di una chiave pubblica OpenSSH (senza commento). None se non lo è o se il tipo
/// non è tra quelli dell'agent di 1Password (Ed25519 e RSA).
pub fn normalize_public_key(text: &str) -> Option<String> {
    let mut p = text.split_whitespace();
    let (kind, data) = (p.next()?, p.next()?);
    if !matches!(kind, "ssh-ed25519" | "ssh-rsa") {
        return None;
    }
    let blob = base64_decode(data)?;
    // Il tipo è ripetuto all'inizio dei dati (stringa SSH: lunghezza e testo).
    (read_string(&blob, 0)?.0 == kind.as_bytes()).then(|| format!("{kind} {data}"))
}

/// Chiave pubblica tra i campi dell'elemento (JSON di `op item get` o di Connect).
pub fn public_key_from_item(v: &serde_json::Value) -> Option<String> {
    v.get("fields")?.as_array()?.iter().filter_map(|f| f.get("value")?.as_str()).find_map(normalize_public_key)
}

/// File `.pub` di una chiave: un nome per chiave, solo su questo PC.
pub fn public_key_path(key: &str) -> PathBuf {
    // FNV-1a: serve solo un nome stabile e diverso per ogni chiave.
    let h = key.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    Store::local_dir().join("ssh").join("keys").join(format!("1password-{h:016x}.pub"))
}

/// Scrive il file `.pub` (se manca o è diverso) e ne restituisce il percorso.
pub fn write_public_key(key: &str) -> Result<PathBuf, String> {
    let key = normalize_public_key(key).ok_or_else(|| t!("Chiave pubblica SSH non valida.", "Invalid SSH public key.").to_string())?;
    let p = public_key_path(&key);
    let text = format!("{key} 1password\n");
    if std::fs::read_to_string(&p).ok().as_deref() != Some(text.as_str()) {
        let err = |e: std::io::Error| tf!("Impossibile scrivere {}: {e}", "Could not write {}: {e}", p.display());
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(err)?;
        }
        std::fs::write(&p, text).map_err(err)?;
    }
    Ok(p)
}

/// Valore di `IdentityAgent` per ssh, senza spazi (alcune opzioni passano divise per spazi).
#[cfg(windows)]
pub fn identity_agent() -> String {
    // Con le barre rovesciate ssh interpreterebbe le sequenze di escape.
    PIPE.replace('\\', "/")
}

#[cfg(unix)]
fn socket_path() -> PathBuf {
    let home = crate::platform::home();
    if cfg!(target_os = "macos") {
        home.join("Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock")
    } else {
        home.join(".1password/agent.sock")
    }
}

/// Valore di `IdentityAgent` per ssh. Su macOS il percorso vero contiene uno spazio: si passa da
/// un collegamento simbolico.
#[cfg(unix)]
pub fn identity_agent() -> String {
    let real = socket_path();
    if !real.to_string_lossy().contains(' ') {
        return real.display().to_string();
    }
    let dir = std::env::temp_dir().join("omnix-ssh");
    let link = dir.join("1password-agent.sock");
    if std::fs::read_link(&link).ok().as_deref() != Some(real.as_path()) {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::remove_file(&link);
        let _ = std::os::unix::fs::symlink(&real, &link);
    }
    link.display().to_string()
}

/// Fa usare a ssh, per questa connessione, la chiave `key` tramite l'agent. Le opzioni scritte
/// dall'utente vengono prima e quindi vincono.
pub fn use_key(conn: &mut Connection, key: &str) -> Result<(), String> {
    conn.identity_file = write_public_key(key)?.display().to_string();
    let opts = format!("-o IdentitiesOnly=yes -o IdentityAgent={}", identity_agent());
    if !conn.extra_args.contains(&opts) {
        conn.extra_args = format!("{} {opts}", conn.extra_args.trim()).trim().to_string();
    }
    Ok(())
}

// ------------------------------------------------------------------ verifica dell'agent

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyState {
    /// L'agent offre la chiave.
    Ready,
    /// Nessun agent in ascolto.
    NoAgent,
    /// L'agent risponde ma non offre questa chiave.
    Missing,
    /// L'agent non ha risposto in tempo (es. aspetta lo sblocco): non si può dire.
    Unknown,
}

impl KeyState {
    /// Cosa fare perché la chiave funzioni (None = niente da segnalare).
    pub fn problem(self) -> Option<&'static str> {
        match self {
            KeyState::Ready | KeyState::Unknown => None,
            KeyState::NoAgent => Some(t!(
                "L'agent SSH di 1Password non risponde: apri 1Password e attivalo in Impostazioni › Sviluppatore. Su Windows il servizio «OpenSSH Authentication Agent» deve essere disabilitato.",
                "The 1Password SSH agent is not responding: open 1Password and turn it on in Settings › Developer. On Windows the \"OpenSSH Authentication Agent\" service must be disabled."
            )),
            KeyState::Missing => Some(t!(
                "L'agent SSH non offre questa chiave. Di norma 1Password offre solo quelle del vault personale: per le altre aggiungi il vault nel file agent.toml (1Password › Impostazioni › Sviluppatore). Se è attivo il servizio «OpenSSH Authentication Agent» di Windows, disabilitalo.",
                "The SSH agent does not offer this key. By default 1Password only offers keys from the personal vault: for others add the vault to the agent.toml file (1Password › Settings › Developer). If the Windows \"OpenSSH Authentication Agent\" service is running, disable it."
            )),
        }
    }
}

/// Chiede all'agent se ha la chiave (aspetta al massimo 3 secondi). Non chiede firme: non serve
/// l'approvazione dell'utente.
pub fn key_state(key: &str) -> KeyState {
    let Some(want) = normalize_public_key(key).and_then(|k| base64_decode(k.split(' ').nth(1)?)) else { return KeyState::Missing };
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(match connect() {
            Ok(mut s) => match list_keys(&mut s) {
                Ok(keys) if keys.contains(&want) => KeyState::Ready,
                Ok(_) => KeyState::Missing,
                Err(_) => KeyState::Unknown,
            },
            Err(_) => KeyState::NoAgent,
        });
    });
    rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap_or(KeyState::Unknown)
}

#[cfg(windows)]
fn connect() -> std::io::Result<std::fs::File> {
    const ERROR_PIPE_BUSY: i32 = 231;
    // Le prove usano un agent finto su una pipe loro.
    let pipe = if cfg!(test) { std::env::var("OMNIX_TEST_PIPE").unwrap_or(PIPE.into()) } else { PIPE.to_string() };
    let mut tries = 0;
    loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(&pipe) {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && tries < 20 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            r => return r,
        }
    }
}

#[cfg(unix)]
fn connect() -> std::io::Result<std::os::unix::net::UnixStream> {
    std::os::unix::net::UnixStream::connect(socket_path())
}

/// Chiavi pubbliche (dati binari) offerte dall'agent.
fn list_keys(s: &mut (impl Read + Write)) -> std::io::Result<Vec<Vec<u8>>> {
    let bad = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    s.write_all(&[0, 0, 0, 1, REQUEST_IDENTITIES])?;
    s.flush()?;
    let mut len = [0u8; 4];
    s.read_exact(&mut len)?;
    let len = u32::from_be_bytes(len) as usize;
    if len == 0 || len > 1 << 20 {
        return Err(bad());
    }
    let mut msg = vec![0u8; len];
    s.read_exact(&mut msg)?;
    parse_identities(&msg).ok_or_else(bad)
}

fn parse_identities(msg: &[u8]) -> Option<Vec<Vec<u8>>> {
    if *msg.first()? != IDENTITIES_ANSWER {
        return None;
    }
    let n = u32::from_be_bytes(msg.get(1..5)?.try_into().ok()?);
    let mut at = 5;
    let mut out = Vec::new();
    for _ in 0..n {
        let (blob, next) = read_string(msg, at)?;
        let (_comment, next) = read_string(msg, next)?;
        out.push(blob.to_vec());
        at = next;
    }
    Some(out)
}

/// Stringa del protocollo SSH (lunghezza a 32 bit e dati) in `at`: dati e posizione successiva.
fn read_string(b: &[u8], at: usize) -> Option<(&[u8], usize)> {
    let start = at.checked_add(4)?;
    let len = u32::from_be_bytes(b.get(at..start)?.try_into().ok()?) as usize;
    let end = start.checked_add(len)?;
    Some((b.get(start..end)?, end))
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.trim_end_matches('=');
    if s.is_empty() || s.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
pub(crate) const TEST_KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f";

#[cfg(test)]
mod tests {
    use super::*;

    fn ssh_string(b: &[u8]) -> Vec<u8> {
        let mut v = (b.len() as u32).to_be_bytes().to_vec();
        v.extend(b);
        v
    }

    #[test]
    fn reads_public_keys() {
        assert_eq!(normalize_public_key(&format!("  {TEST_KEY} nome@pc \n")).as_deref(), Some(TEST_KEY));
        // Tipo non gestito, dati di un altro tipo, base64 rovinato, chiave privata.
        assert_eq!(normalize_public_key(&TEST_KEY.replace("ssh-ed25519", "ecdsa-sha2-nistp256")), None);
        assert_eq!(normalize_public_key(&TEST_KEY.replace("ssh-ed25519", "ssh-rsa")), None);
        assert_eq!(normalize_public_key("ssh-ed25519 AA$A"), None);
        assert_eq!(normalize_public_key("-----BEGIN OPENSSH PRIVATE KEY-----"), None);
        assert_eq!(base64_decode("aGVsbG8="), Some(b"hello".to_vec()));
    }

    #[test]
    fn finds_the_key_in_the_item() {
        let v = serde_json::json!({ "category": "SSH_KEY", "fields": [
            { "id": "notesPlain", "label": "notesPlain" },
            { "id": "private_key", "type": "SSHKEY", "label": "private key" },
            { "id": "public_key", "type": "STRING", "label": "public key", "value": TEST_KEY },
            { "id": "fingerprint", "type": "STRING", "label": "fingerprint", "value": "SHA256:abc" },
        ]});
        assert_eq!(public_key_from_item(&v).as_deref(), Some(TEST_KEY));
        assert_eq!(public_key_from_item(&serde_json::json!({ "fields": [{ "value": "x y" }] })), None);
    }

    /// Prova con un agent vero: OMNIX_TEST_PIPE = pipe, OMNIX_TEST_KEY = chiave che deve offrire.
    #[test]
    #[ignore]
    fn live_agent() {
        let key = std::env::var("OMNIX_TEST_KEY").unwrap();
        assert_eq!(key_state(&key), KeyState::Ready);
        assert_eq!(key_state(TEST_KEY), KeyState::Missing);
    }

    #[test]
    fn parses_the_agent_answer() {
        let blob = base64_decode(TEST_KEY.split(' ').nth(1).unwrap()).unwrap();
        let mut msg = vec![IDENTITIES_ANSWER, 0, 0, 0, 2];
        for (b, c) in [(b"altra".as_slice(), b"a".as_slice()), (&blob, b"b")] {
            msg.extend(ssh_string(b));
            msg.extend(ssh_string(c));
        }
        assert_eq!(parse_identities(&msg), Some(vec![b"altra".to_vec(), blob]));
        // Risposta troncata o di errore.
        assert_eq!(parse_identities(&msg[..msg.len() - 1]), None);
        assert_eq!(parse_identities(&[5]), None);
        assert_eq!(parse_identities(&[IDENTITIES_ANSWER, 0, 0, 0, 0]), Some(vec![]));
        assert_eq!(parse_identities(&[IDENTITIES_ANSWER, 0, 0, 0, 1, 0xff, 0xff, 0xff, 0xff]), None);
    }
}
