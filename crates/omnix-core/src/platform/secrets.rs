//! Password e token: mai nel file delle connessioni.
//!
//! - Windows: Credential Manager (DPAPI), voce generica con target `Omnix:<id>`.
//! - macOS / iPadOS: Portachiavi, password generica con servizio `Omnix` e account = target.
//! - altri sistemi: non ancora supportato (nessuna password salvata).

#[cfg(windows)]
mod imp {
    use windows::core::PWSTR;
    use windows::Win32::Security::Credentials::*;

    use crate::platform::win::w;

    pub fn cred_read(target: &str) -> Option<String> {
        let t = w(target);
        unsafe {
            let mut pcred: *mut CREDENTIALW = std::ptr::null_mut();
            CredReadW(t.pcwstr(), CRED_TYPE_GENERIC, None, &mut pcred).ok()?;
            let cred = &*pcred;
            let blob = std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize);
            let u16s: Vec<u16> = blob.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            let s = String::from_utf16_lossy(&u16s);
            CredFree(pcred as *const _);
            Some(s)
        }
    }

    pub fn cred_write(target: &str, user: &str, secret: &str) {
        let mut t = w(target);
        let mut u = w(user);
        let mut blob: Vec<u8> = secret.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: t.pwstr(),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: if user.is_empty() { PWSTR::null() } else { u.pwstr() },
            ..Default::default()
        };
        unsafe {
            let _ = CredWriteW(&cred, 0);
        }
        blob.iter_mut().for_each(|b| *b = 0);
    }

    pub fn cred_delete(target: &str) {
        let t = w(target);
        unsafe {
            let _ = CredDeleteW(t.pcwstr(), CRED_TYPE_GENERIC, None);
        }
    }
}

#[cfg(target_vendor = "apple")]
mod imp {
    use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

    const SERVICE: &str = "Omnix";

    pub fn cred_read(target: &str) -> Option<String> {
        cred_read_checked(target).ok().flatten()
    }

    /// Come `cred_read`, ma distingue "nessuna password" (Ok(None)) da "il Portachiavi non la
    /// dà" (accesso negato, richiesta annullata...).
    pub fn cred_read_checked(target: &str) -> Result<Option<String>, String> {
        match get_generic_password(SERVICE, target) {
            Ok(b) => Ok(String::from_utf8(b).ok()),
            Err(e) if e.code() == -25300 => Ok(None), // errSecItemNotFound
            Err(e) => Err(crate::tf!(
                "Omnix non ha potuto leggere la password dal Portachiavi ({}, codice {}). Riprova e, quando macOS chiede il permesso, scegli «Consenti sempre».",
                "Omnix could not read the password from the Keychain ({}, code {}). Try again and choose \"Always Allow\" when macOS asks.",
                e.message().unwrap_or_default(),
                e.code()
            )),
        }
    }

    pub fn cred_write(target: &str, _user: &str, secret: &str) {
        let _ = set_generic_password(SERVICE, target, secret.as_bytes());
    }

    pub fn cred_delete(target: &str) {
        let _ = delete_generic_password(SERVICE, target);
    }

    /// C'è una password salvata? Si cercano solo gli attributi della voce, non il contenuto:
    /// macOS non chiede il permesso (che chiederebbe per ogni voce leggendo la password).
    pub fn cred_exists(target: &str) -> bool {
        use security_framework::item::{ItemClass, ItemSearchOptions, Limit};
        ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(SERVICE)
            .account(target)
            .load_attributes(true)
            .limit(Limit::Max(1))
            .search()
            .map(|r| !r.is_empty())
            .unwrap_or(false)
    }
}

#[cfg(not(any(windows, target_vendor = "apple")))]
mod imp {
    pub fn cred_read(_target: &str) -> Option<String> {
        None
    }
    pub fn cred_write(_target: &str, _user: &str, _secret: &str) {}
    pub fn cred_delete(_target: &str) {}
}

/// Archivio in memoria per i test: mai il Portachiavi / Credential Manager vero. Attivo nei
/// test di unità e quando c'è la variabile OMNIX_TEST_SECRETS (test di integrazione).
mod memory {
    use std::collections::HashMap;
    use std::sync::Mutex;

    static MAP: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

    pub fn active() -> bool {
        cfg!(test) || std::env::var_os("OMNIX_TEST_SECRETS").is_some()
    }
    pub fn read(target: &str) -> Option<String> {
        MAP.lock().unwrap().as_ref()?.get(target).cloned()
    }
    pub fn write(target: &str, secret: &str) {
        MAP.lock().unwrap().get_or_insert_with(HashMap::new).insert(target.to_string(), secret.to_string());
    }
    pub fn delete(target: &str) {
        if let Some(m) = MAP.lock().unwrap().as_mut() {
            m.remove(target);
        }
    }
}

pub fn cred_read(target: &str) -> Option<String> {
    if memory::active() {
        return memory::read(target);
    }
    imp::cred_read(target)
}

/// Legge la password segnalando se l'archivio la nega (su macOS il Portachiavi può rifiutare
/// l'accesso); `Ok(None)` = nessuna password salvata.
pub fn cred_read_checked(target: &str) -> Result<Option<String>, String> {
    if memory::active() {
        return Ok(memory::read(target));
    }
    #[cfg(target_vendor = "apple")]
    {
        imp::cred_read_checked(target)
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        Ok(imp::cred_read(target))
    }
}

pub fn cred_write(target: &str, user: &str, secret: &str) {
    if memory::active() {
        return memory::write(target, secret);
    }
    imp::cred_write(target, user, secret)
}

pub fn cred_delete(target: &str) {
    if memory::active() {
        return memory::delete(target);
    }
    imp::cred_delete(target)
}

/// C'è una password salvata, senza leggerla (sul Mac non fa comparire la richiesta del
/// Portachiavi: per elenchi e indicatori).
pub fn cred_exists(target: &str) -> bool {
    if memory::active() {
        return memory::read(target).is_some();
    }
    #[cfg(target_vendor = "apple")]
    {
        imp::cred_exists(target)
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        imp::cred_read(target).is_some()
    }
}

/// Portachiavi vero (macOS): `cargo test -p omnix-core keychain_exists -- --ignored`.
/// Scrive e cancella una voce di prova "omnix:test-exists".
#[cfg(all(test, target_vendor = "apple"))]
mod keychain_test {
    #[test]
    #[ignore]
    fn keychain_exists() {
        let t = "omnix:test-exists";
        super::imp::cred_delete(t);
        assert!(!super::imp::cred_exists(t));
        super::imp::cred_write(t, "", "x");
        assert!(super::imp::cred_exists(t));
        super::imp::cred_delete(t);
        assert!(!super::imp::cred_exists(t));
    }
}
