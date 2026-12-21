//! Client HTTPS minimale su WinHTTP (nativo di Windows: usa lo store certificati di sistema,
//! proxy automatico, nessuna dipendenza esterna). I cookie di sessione vengono mantenuti
//! automaticamente finché si riusa lo stesso `Http`.

use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::*;

use super::Response;
use crate::platform::win::w;

pub struct Http {
    session: *mut c_void,
    ignore_cert: bool,
}

unsafe impl Send for Http {}


fn err(msg: &str) -> String {
    format!("{msg}: {}", describe(&windows::core::Error::from_thread()))
}

/// Testo di un errore WinHTTP: FormatMessage non conosce i codici di winhttp.dll (12xxx) e
/// restituisce una stringa vuota, quindi i più comuni si traducono qui.
fn describe(e: &windows::core::Error) -> String {
    let code = e.code().0 as u32 & 0xFFFF;
    let known = match code {
        12002 => Some(t!("tempo scaduto", "timed out")),
        12007 => Some(t!("nome host non risolto", "host name not resolved")),
        12029 => Some(t!("impossibile connettersi (host spento, indirizzo o porta errati, firewall)", "cannot connect (host down, wrong address or port, firewall)")),
        12030 => Some(t!("connessione interrotta", "connection aborted")),
        12152 => Some(t!("risposta non valida dal server", "invalid response from server")),
        12175 => Some(t!("errore di sicurezza TLS/certificato", "TLS/certificate security error")),
        _ => None,
    };
    let m = e.message();
    match known {
        Some(k) => k.to_string(),
        None if m.trim().is_empty() => tf!("errore WinHTTP {}", "WinHTTP error {}", code),
        None => m.to_string(),
    }
}

impl Http {
    pub fn new(ignore_cert: bool) -> Result<Http, String> {
        let agent = w("Omnix/1.0");
        let session = unsafe { WinHttpOpen(agent.pcwstr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0) };
        if session.is_null() {
            return Err(err("WinHttpOpen"));
        }
        unsafe {
            let _ = WinHttpSetTimeouts(session, 10_000, 10_000, 30_000, 120_000);
        }
        Ok(Http { session, ignore_cert })
    }

    pub fn request(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &[u8]) -> Result<Response, String> {
        // Scomposizione dell'URL
        let wurl: Vec<u16> = url.encode_utf16().collect();
        let mut host = vec![0u16; 256];
        let mut path = vec![0u16; 2048];
        let mut uc = URL_COMPONENTS {
            dwStructSize: std::mem::size_of::<URL_COMPONENTS>() as u32,
            lpszHostName: windows::core::PWSTR(host.as_mut_ptr()),
            dwHostNameLength: host.len() as u32,
            lpszUrlPath: windows::core::PWSTR(path.as_mut_ptr()),
            dwUrlPathLength: path.len() as u32,
            ..Default::default()
        };
        unsafe { WinHttpCrackUrl(&wurl, 0, &mut uc) }.map_err(|e| tf!("URL non valido ({url}): {}", "Invalid URL ({url}): {}", e.message()))?;
        let host_s = String::from_utf16_lossy(&host[..uc.dwHostNameLength as usize]);
        let path_s = String::from_utf16_lossy(&path[..uc.dwUrlPathLength as usize]);
        let secure = uc.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS;

        unsafe {
            let h = w(&host_s);
            let conn = WinHttpConnect(self.session, h.pcwstr(), uc.nPort, 0);
            if conn.is_null() {
                return Err(err(&tf!("Connessione a {host_s}", "Connection to {host_s}")));
            }
            let verb = w(method);
            let p = w(if path_s.is_empty() { "/" } else { &path_s });
            let req = WinHttpOpenRequest(
                conn,
                verb.pcwstr(),
                p.pcwstr(),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) },
            );
            if req.is_null() {
                let _ = WinHttpCloseHandle(conn);
                return Err(err("WinHttpOpenRequest"));
            }
            let result = (|| {
                if self.ignore_cert && secure {
                    let flags: u32 = SECURITY_FLAG_IGNORE_UNKNOWN_CA
                        | SECURITY_FLAG_IGNORE_CERT_CN_INVALID
                        | SECURITY_FLAG_IGNORE_CERT_DATE_INVALID
                        | SECURITY_FLAG_IGNORE_CERT_WRONG_USAGE;
                    let _ = WinHttpSetOption(Some(req), WINHTTP_OPTION_SECURITY_FLAGS, Some(&flags.to_le_bytes()));
                }
                let hdrs: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
                let whdrs: Vec<u16> = hdrs.encode_utf16().collect();
                WinHttpSendRequest(
                    req,
                    if whdrs.is_empty() { None } else { Some(&whdrs) },
                    if body.is_empty() { None } else { Some(body.as_ptr() as *const c_void) },
                    body.len() as u32,
                    body.len() as u32,
                    0,
                )
                .map_err(|e| {
                    let mut m = tf!("Richiesta a {host_s} fallita: {}", "Request to {host_s} failed: {}", describe(&e));
                    if e.code().0 as u32 & 0xFFFF == 12175 {
                        m.push_str(t!(" (certificato non attendibile: abilita \"Ignora errori certificato\")", " (untrusted certificate: enable \"Ignore certificate errors\")"));
                    }
                    m
                })?;
                WinHttpReceiveResponse(req, std::ptr::null_mut()).map_err(|e| tf!("Risposta da {host_s}: {}", "Response from {host_s}: {}", describe(&e)))?;

                let mut status = 0u32;
                let mut len = 4u32;
                let mut idx = 0u32;
                let _ = WinHttpQueryHeaders(
                    req,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    PCWSTR::null(),
                    Some(&mut status as *mut u32 as *mut c_void),
                    &mut len,
                    &mut idx,
                );

                let mut out = Vec::new();
                loop {
                    let mut avail = 0u32;
                    if WinHttpQueryDataAvailable(req, &mut avail).is_err() || avail == 0 {
                        break;
                    }
                    let start = out.len();
                    out.resize(start + avail as usize, 0);
                    let mut read = 0u32;
                    if WinHttpReadData(req, out[start..].as_mut_ptr() as *mut c_void, avail, &mut read).is_err() {
                        break;
                    }
                    out.truncate(start + read as usize);
                    if read == 0 {
                        break;
                    }
                }
                Ok(Response { status, body: out })
            })();
            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);
            result
        }
    }
}

impl Drop for Http {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.session);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore] // richiede rete: cargo test -- --ignored
    fn https_get() {
        let h = super::Http::new(false).unwrap();
        let r = h.request("GET", "https://www.microsoft.com/robots.txt", &[], &[]).unwrap();
        assert_eq!(r.status, 200);
        assert!(r.text().to_lowercase().contains("user-agent"));
        let r = h.request("POST", "https://httpbin.org/post", &[("Content-Type", "text/xml")], b"<a>1</a>").unwrap();
        assert_eq!(r.status, 200);
        assert!(r.text().contains("<a>1</a>"));
    }
}
