//! Aggiornamenti: controlla l'ultima release pubblicata su GitHub e, se è più recente della
//! versione in uso, ne scarica il setup (verificato con lo SHA-256 indicato da GitHub) e lo
//! avvia in modalità silenziosa. Il setup chiude Omnix, lo aggiorna e lo riapre.

use crate::http::Http;

const REPO: &str = "teopost/omnix";

/// Versione in uso (da Cargo.toml). Per provare l'aggiornamento senza pubblicare una release
/// si può fingere una versione più vecchia con la variabile OMNIX_PRETEND_VERSION.
pub fn current() -> &'static str {
    static V: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    V.get_or_init(|| {
        std::env::var("OMNIX_PRETEND_VERSION").ok().filter(|v| parse_version(v).is_some()).unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
    })
}

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    #[allow(dead_code)]
    pub notes: String,
    pub asset_name: String,
    pub asset_url: String,
    pub size: u64,
    /// SHA-256 esadecimale del setup, se GitHub lo fornisce.
    pub sha256: Option<String>,
    /// Pagina della release su GitHub (note di rilascio).
    pub page: String,
}

/// "v1.2.3" / "1.2.3" -> (1, 2, 3); parti mancanti = 0.
pub fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let core = s.split(['-', '+']).next()?;
    let mut it = core.split('.').map(|p| p.parse::<u32>());
    let a = it.next()?.ok()?;
    let b = it.next().unwrap_or(Ok(0)).ok()?;
    let c = it.next().unwrap_or(Ok(0)).ok()?;
    Some((a, b, c))
}

/// `candidate` è più recente di `installed`?
pub fn is_newer(candidate: &str, installed: &str) -> bool {
    match (parse_version(candidate), parse_version(installed)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Ultima release (non bozza né pre-release). `None` se non c'è niente di più recente.
pub fn check() -> Result<Option<Release>, String> {
    let http = Http::new(false)?;
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let r = http.request("GET", &url, &[("Accept", "application/vnd.github+json"), ("X-GitHub-Api-Version", "2022-11-28")], &[])?;
    if r.status == 404 {
        return Ok(None);
    }
    if r.status != 200 {
        return Err(tf!("GitHub ha risposto {}", "GitHub replied {}", r.status));
    }
    let v: serde_json::Value = serde_json::from_slice(&r.body).map_err(|e| e.to_string())?;
    let tag = v["tag_name"].as_str().unwrap_or_default();
    if !is_newer(tag, current()) {
        return Ok(None);
    }
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    let asset = v["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| {
            let n = a["name"].as_str().unwrap_or_default().to_lowercase();
            n.starts_with("omnix-setup") && n.ends_with(".exe")
        })
        .ok_or_else(|| tf!("la release {tag} non contiene il setup", "release {tag} has no setup file"))?;
    let sha256 = asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(|d| d.to_lowercase());
    Ok(Some(Release {
        version,
        notes: v["body"].as_str().unwrap_or_default().to_string(),
        asset_name: asset["name"].as_str().unwrap_or_default().to_string(),
        asset_url: asset["browser_download_url"].as_str().unwrap_or_default().to_string(),
        size: asset["size"].as_u64().unwrap_or(0),
        sha256,
        page: v["html_url"].as_str().filter(|u| u.starts_with("https://github.com/")).map(str::to_string).unwrap_or_else(|| format!("https://github.com/{REPO}/releases/tag/{tag}")),
    }))
}

/// Note della release ridotte a poche righe di testo semplice (per la finestra di domanda).
/// Le note sono bilingui: "- testo italiano" seguito dalla riga rientrata con l'inglese; con
/// `english` si tiene la traduzione, altrimenti l'italiano.
#[allow(dead_code)]
pub fn short_notes(body: &str, max_lines: usize, english: bool) -> String {
    let mut items: Vec<String> = Vec::new();
    for raw in body.lines() {
        let l = raw.trim();
        if l.is_empty() || l.starts_with('#') || l.to_lowercase().starts_with("sha-256") || l.to_lowercase().contains("omnix-setup-") {
            continue;
        }
        let clean = l.replace("**", "").replace('`', "");
        let translation = raw.starts_with("  ") && items.last().is_some_and(|p| p.starts_with("- "));
        match (translation, english) {
            (true, true) => {
                if let Some(last) = items.last_mut() {
                    *last = format!("- {clean}");
                }
            }
            (true, false) => {}
            _ => items.push(clean),
        }
    }
    let lines = items;
    let mut out: Vec<String> = lines.iter().take(max_lines).cloned().collect();
    if lines.len() > max_lines {
        out.push("…".into());
    }
    out.join("\n")
}

fn sha256_hex(data: &[u8]) -> Option<String> {
    use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
    let mut out = [0u8; 32];
    let st = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) };
    st.is_ok().then(|| out.iter().map(|b| format!("{b:02x}")).collect())
}

/// Scarica il setup in %TEMP% e ne controlla dimensione e SHA-256.
pub fn download(rel: &Release) -> Result<std::path::PathBuf, String> {
    let http = Http::new(false)?;
    let r = http.request("GET", &rel.asset_url, &[], &[])?;
    if r.status != 200 {
        return Err(tf!("download non riuscito (HTTP {})", "download failed (HTTP {})", r.status));
    }
    if rel.size > 0 && r.body.len() as u64 != rel.size {
        return Err(tf!("file scaricato incompleto ({} di {} byte)", "incomplete download ({} of {} bytes)", r.body.len(), rel.size));
    }
    if let Some(want) = &rel.sha256 {
        let got = sha256_hex(&r.body).unwrap_or_default();
        if &got != want {
            return Err(t!("il file scaricato non corrisponde allo SHA-256 pubblicato su GitHub: aggiornamento annullato.", "the downloaded file does not match the SHA-256 published on GitHub: update cancelled.").into());
        }
    }
    let name: String = rel.asset_name.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).collect();
    let path = std::env::temp_dir().join(if name.is_empty() { "Omnix-Setup.exe".to_string() } else { name });
    std::fs::write(&path, &r.body).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Installazione per tutti gli utenti (Omnix in Program Files): il setup richiede l'elevazione.
pub fn installed_for_all_users() -> bool {
    let exe = std::env::current_exe().map(|p| p.display().to_string().to_lowercase()).unwrap_or_default();
    ["programfiles", "programfiles(x86)", "programw6432"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .any(|d| !d.is_empty() && exe.starts_with(&d.to_lowercase()))
}

/// Avvia il setup scaricato in modalità silenziosa: nella stessa modalità dell'installazione
/// in uso (per tutti gli utenti se Omnix sta in Program Files) e con la riapertura di Omnix.
/// Per tutti gli utenti l'elevazione (UAC) la chiede Omnix, con la propria finestra ancora
/// aperta: chiesta dal setup in background, la richiesta di Windows finiva nella barra delle
/// applicazioni e l'aggiornamento sembrava perdersi. Se l'utente la rifiuta Omnix resta aperto.
pub fn run_installer(owner: windows::Win32::Foundation::HWND, setup: &std::path::Path) -> Result<(), String> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let all_users = installed_for_all_users();
    // Registro del setup in %TEMP%\Omnix-update.log: se l'aggiornamento non va a buon fine
    // si capisce perché. /FORCECLOSEAPPLICATIONS: altre copie di Omnix ancora aperte (es.
    // nell'area di notifica) bloccherebbero la sostituzione dell'eseguibile.
    let log = std::env::temp_dir().join("Omnix-update.log");
    let args = format!(
        "/SILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS /FORCECLOSEAPPLICATIONS {} /relaunch={} /LOG=\"{}\"",
        if all_users { "/ALLUSERS" } else { "/CURRENTUSER" },
        // 2: setup già elevato, Omnix si riapre tramite Esplora risorse (non elevato).
        if all_users { 2 } else { 1 },
        log.display()
    );
    let f = crate::util::w(&setup.display().to_string());
    let a = crate::util::w(&args);
    let verb = if all_users { windows::core::w!("runas") } else { windows::core::w!("open") };
    let owner = (!owner.is_invalid()).then_some(owner);
    let h = unsafe { ShellExecuteW(owner, verb, f.pcwstr(), a.pcwstr(), windows::core::PCWSTR::null(), SW_SHOWNORMAL) };
    // 5 = accesso negato: richiesta UAC rifiutata.
    if all_users && h.0 as isize == 5 {
        return Err(t!(
            "Omnix è installato per tutti gli utenti (Programmi): per aggiornarlo serve la conferma di un amministratore, che è stata annullata. Se non hai un account amministratore, chiedi a chi gestisce il PC oppure reinstalla Omnix solo per il tuo utente: gli aggiornamenti successivi non chiederanno più nulla.",
            "Omnix is installed for all users (Program Files): updating it needs an administrator's confirmation, which was cancelled. If you do not have an administrator account, ask whoever manages the PC or reinstall Omnix for your user only: later updates will not ask anything."
        )
        .into());
    }
    if h.0 as isize <= 32 {
        return Err(tf!("impossibile avviare il setup (codice {})", "could not start the setup (code {})", h.0 as isize));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.1.2"), Some((0, 1, 2)));
        assert_eq!(parse_version("1.2"), Some((1, 2, 0)));
        assert_eq!(parse_version("v2.0.0-beta.1"), Some((2, 0, 0)));
        assert_eq!(parse_version("abc"), None);
        assert!(is_newer("v0.1.3", "0.1.2"));
        assert!(is_newer("v0.2.0", "0.1.9"));
        assert!(is_newer("v0.1.10", "0.1.9"), "confronto numerico, non alfabetico");
        assert!(!is_newer("v0.1.2", "0.1.2"));
        assert!(!is_newer("v0.1.1", "0.1.2"));
        assert!(!is_newer("latest", "0.1.2"));
    }

    /// Rete vera: OMNIX_PRETEND_VERSION=0.0.1 cargo test -- --ignored update_real --nocapture
    #[test]
    #[ignore]
    fn update_real() {
        let rel = check().unwrap().expect("nessuna versione più recente");
        println!("ultima: {} ({}, {} byte, sha256 {})", rel.version, rel.asset_name, rel.size, rel.sha256.is_some());
        let p = download(&rel).unwrap();
        println!("scaricato e verificato: {}", p.display());
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn notes_and_hash() {
        let body = "## Installazione\n\nScarica **Omnix-Setup-0.1.2.exe**\n\n## Novità\n\n- Prima `cosa`\n  First thing\n- Seconda\n  Second\n\nSHA-256 `x`: `y`";
        assert_eq!(short_notes(body, 5, false), "- Prima cosa\n- Seconda");
        assert_eq!(short_notes(body, 5, true), "- First thing\n- Second");
        assert_eq!(short_notes(body, 1, false), "- Prima cosa\n…");
        assert_eq!(sha256_hex(b"abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
