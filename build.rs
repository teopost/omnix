fn main() {
    // Manifest: Common Controls v6, DPI awareness PerMonitorV2, UTF-8 code page.
    println!("cargo:rerun-if-changed=app.manifest");
    // Rieseguito a ogni modifica del codice, così la data di build resta aggiornata.
    println!("cargo:rerun-if-changed=src");
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("app.manifest");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());

    resources();

    // Data di compilazione per la finestra Informazioni (AAAA-MM-GG, UTC).
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (y, m, d) = civil_from_days((secs / 86_400) as i64);
    println!("cargo:rustc-env=OMNIX_BUILD_DATE={y:04}-{m:02}-{d:02}");
}

/// Icona dell'eseguibile e informazioni sulla versione (Proprietà › Dettagli), compilate con
/// rc.exe del Windows SDK. Senza SDK si compila lo stesso, senza icona.
fn resources() {
    use std::path::{Path, PathBuf};
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let ico = root.join("assets").join("omnix.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    let Some(rc) = find_rc() else {
        println!("cargo:warning=rc.exe (Windows SDK) non trovato: eseguibile senza icona");
        return;
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ver = env!("CARGO_PKG_VERSION");
    let nums: Vec<u32> = ver.split(['.', '-']).take(3).map(|n| n.parse().unwrap_or(0)).collect();
    let (a, b, c) = (nums.first().copied().unwrap_or(0), nums.get(1).copied().unwrap_or(0), nums.get(2).copied().unwrap_or(0));
    let script = format!(
        r#"#pragma code_page(65001)
1 ICON "{ico}"
1 VERSIONINFO
FILEVERSION {a},{b},{c},0
PRODUCTVERSION {a},{b},{c},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "041004B0"
    BEGIN
      VALUE "CompanyName", "Stefano Teodorani"
      VALUE "FileDescription", "Omnix - connessioni remote RDP e SSH"
      VALUE "FileVersion", "{ver}"
      VALUE "InternalName", "omnix"
      VALUE "LegalCopyright", "Stefano Teodorani, sviluppato con Claude (Anthropic)"
      VALUE "OriginalFilename", "omnix.exe"
      VALUE "ProductName", "Omnix"
      VALUE "ProductVersion", "{ver}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0410, 1200
  END
END
"#,
        ico = ico.display().to_string().replace('\\', "\\\\")
    );
    let rc_file = out.join("omnix.rc");
    let res_file = out.join("omnix.res");
    std::fs::write(&rc_file, script).unwrap();
    let ok = std::process::Command::new(rc)
        .args(["/nologo", "/fo"])
        .arg(&res_file)
        .arg(&rc_file)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        println!("cargo:rustc-link-arg-bins={}", res_file.display());
    } else {
        println!("cargo:warning=rc.exe non è riuscito a compilare le risorse: eseguibile senza icona");
    }
}

/// rc.exe più recente del Windows SDK (x64).
fn find_rc() -> Option<std::path::PathBuf> {
    let base = std::path::Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut found: Vec<std::path::PathBuf> = std::fs::read_dir(base)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path().join("x64").join("rc.exe"))
        .filter(|p| p.exists())
        .collect();
    found.sort();
    found.pop()
}

/// Giorni dal 1970-01-01 -> (anno, mese, giorno) nel calendario gregoriano.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}
