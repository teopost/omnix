//! Ciò che cambia da un sistema operativo all'altro: dove stanno i dati, dove stanno le
//! password, la lingua del sistema e come si avviano i programmi esterni.

use std::path::PathBuf;

#[cfg(windows)]
pub mod win;

pub mod crypto;
pub mod secrets;

/// Ora locale (ore, minuti, secondi), per i registri diagnostici.
pub fn local_time_hms() -> (u16, u16, u16) {
    #[cfg(windows)]
    {
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        (t.wHour, t.wMinute, t.wSecond)
    }
    #[cfg(not(windows))]
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        (tm.tm_hour as u16, tm.tm_min as u16, tm.tm_sec as u16)
    }
}

/// Data e ora locali "gg/mm/aaaa hh:mm" (ultima sincronizzazione, ecc.).
pub fn now_label() -> String {
    #[cfg(windows)]
    {
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        format!("{:02}/{:02}/{} {:02}:{:02}", t.wDay, t.wMonth, t.wYear, t.wHour, t.wMinute)
    }
    #[cfg(not(windows))]
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        format!("{:02}/{:02}/{} {:02}:{:02}", tm.tm_mday, tm.tm_mon + 1, tm.tm_year + 1900, tm.tm_hour, tm.tm_min)
    }
}

/// Cartella di Omnix su questo computer: dati (se non se ne sceglie un'altra), cache e registri.
/// - Windows: `%APPDATA%\Omnix`
/// - macOS / iPadOS: `~/Library/Application Support/Omnix` (sull'iPad, nel contenitore dell'app)
/// - altri: `$XDG_CONFIG_HOME/omnix` o `~/.config/omnix`
pub fn local_dir() -> PathBuf {
    #[cfg(windows)]
    {
        let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        base.join("Omnix")
    }
    #[cfg(target_vendor = "apple")]
    {
        home().join("Library").join("Application Support").join("Omnix")
    }
    #[cfg(not(any(windows, target_vendor = "apple")))]
    {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config")).join("omnix")
    }
}

/// Cartella dell'utente.
pub fn home() -> PathBuf {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// La lingua del sistema è l'italiano? (Su macOS/iPadOS l'app la imposta da `Locale`.)
pub fn system_language_is_italian() -> bool {
    #[cfg(windows)]
    {
        let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
        // LANG_ITALIAN = 0x10 (lingua primaria nei 10 bit bassi).
        id & 0x3FF == 0x10
    }
    #[cfg(not(windows))]
    {
        ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|v| std::env::var(v).ok()).find(|v| !v.is_empty()).is_some_and(|v| v.starts_with("it"))
    }
}

/// PowerShell 7 installato (pwsh.exe), se c'è. Solo Windows.
pub fn pwsh_path() -> Option<String> {
    #[cfg(windows)]
    {
        let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into());
        let la = std::env::var("LOCALAPPDATA").unwrap_or_default();
        [format!("{pf}\\PowerShell\\7\\pwsh.exe"), format!("{pf}\\PowerShell\\7-preview\\pwsh.exe"), format!("{la}\\Microsoft\\WindowsApps\\pwsh.exe")]
            .into_iter()
            .find(|p| std::path::Path::new(p).exists())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// CLI di 1Password (`op`). Le app macOS non ereditano il PATH della shell: si cercano le
/// cartelle di Homebrew.
pub fn op_path() -> String {
    #[cfg(not(windows))]
    for p in ["/opt/homebrew/bin/op", "/usr/local/bin/op", "/usr/bin/op"] {
        if std::path::Path::new(p).exists() {
            return p.into();
        }
    }
    "op".into()
}

/// Programmi esterni avviati senza finestra di console (conta solo su Windows).
pub trait CommandExt {
    fn no_window(&mut self) -> &mut Self;
}

impl CommandExt for std::process::Command {
    fn no_window(&mut self) -> &mut Self {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            self.creation_flags(CREATE_NO_WINDOW);
        }
        self
    }
}

/// Percorso corto 8.3 (senza spazi) su Windows, se il disco lo supporta; altrove il percorso.
pub fn short_path(p: &std::path::Path) -> String {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Storage::FileSystem::GetShortPathNameW;
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut buf = vec![0u16; 1024];
        let n = unsafe { GetShortPathNameW(windows::core::PCWSTR(wide.as_ptr()), Some(&mut buf)) } as usize;
        if n > 0 && n < buf.len() {
            return String::from_utf16_lossy(&buf[..n]);
        }
    }
    p.display().to_string()
}
