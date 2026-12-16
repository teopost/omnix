//! Tema chiaro/scuro: palette, rilevamento del tema di sistema e attivazione della
//! "dark mode" per barra del titolo, menu contestuali e controlli comuni.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::{BOOL, PCSTR, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Controls::SetWindowTheme;

/// Colori in formato 0xRRGGBB.
pub struct Palette {
    pub sidebar: u32,
    pub content: u32,
    pub tabbar: u32,
    pub tab_active: u32,
    pub hover: u32,
    pub selected: u32,
    pub accent: u32,
    pub accent_hover: u32,
    pub on_accent: u32,
    pub text: u32,
    pub text_dim: u32,
    pub text_faint: u32,
    pub border: u32,
    pub card: u32,
    pub input: u32,
    pub rdp: u32,
    pub ssh: u32,
    pub vnc: u32,
    /// Terminale locale.
    pub local: u32,
    pub folder: u32,
    pub ok: u32,
    pub warn: u32,
    pub err: u32,
}

pub const DARK: Palette = Palette {
    sidebar: 0x1B1B20,
    content: 0x131316,
    tabbar: 0x1B1B20,
    tab_active: 0x131316,
    hover: 0x26262D,
    selected: 0x233453,
    accent: 0x4C8DFF,
    accent_hover: 0x6BA1FF,
    on_accent: 0xFFFFFF,
    text: 0xE8E8EC,
    text_dim: 0xA0A0AA,
    text_faint: 0x6C6C76,
    border: 0x2A2A31,
    card: 0x1C1C22,
    input: 0x25252C,
    rdp: 0x4C8DFF,
    ssh: 0x36C47C,
    vnc: 0xB07CF0,
    local: 0xF0A23C,
    folder: 0xE9B44C,
    ok: 0x36C47C,
    warn: 0xF2A73B,
    err: 0xEF5B5B,
};

pub const LIGHT: Palette = Palette {
    sidebar: 0xF2F2F5,
    content: 0xFFFFFF,
    tabbar: 0xF2F2F5,
    tab_active: 0xFFFFFF,
    hover: 0xE4E4EA,
    selected: 0xD9E6FF,
    accent: 0x2463EB,
    accent_hover: 0x3B77F0,
    on_accent: 0xFFFFFF,
    text: 0x1B1B21,
    text_dim: 0x5C5C68,
    text_faint: 0x9A9AA6,
    border: 0xDDDDE3,
    card: 0xF7F7FA,
    input: 0xFFFFFF,
    rdp: 0x2463EB,
    ssh: 0x169C49,
    vnc: 0x8E4EC6,
    local: 0xB86E00,
    folder: 0xD6981C,
    ok: 0x169C49,
    warn: 0xD98A0B,
    err: 0xD93636,
};

static IS_DARK: AtomicBool = AtomicBool::new(true);

pub fn pal() -> &'static Palette {
    if IS_DARK.load(Ordering::Relaxed) {
        &DARK
    } else {
        &LIGHT
    }
}

pub fn is_dark() -> bool {
    IS_DARK.load(Ordering::Relaxed)
}

/// 0xRRGGBB -> COLORREF (0x00BBGGRR) per GDI.
pub fn cref(c: u32) -> COLORREF {
    COLORREF(((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF))
}

/// Il sistema usa il tema scuro per le app?
pub fn system_prefers_dark() -> bool {
    let mut val: u32 = 1;
    let mut size = 4u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            windows::core::w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    r.is_ok() && val == 0
}

/// mode: "dark", "light" oppure "system".
pub fn apply_mode(mode: &str) {
    let dark = match mode {
        "dark" => true,
        "light" => false,
        _ => system_prefers_dark(),
    };
    IS_DARK.store(dark, Ordering::Relaxed);
    set_app_dark_mode(dark);
}

// API non documentate di uxtheme.dll (per ordinale), usate da Explorer, Notepad, Terminal…
type SetPreferredAppModeFn = unsafe extern "system" fn(i32) -> i32;
type FlushMenuThemesFn = unsafe extern "system" fn();
type AllowDarkModeForWindowFn = unsafe extern "system" fn(HWND, BOOL) -> BOOL;

fn uxtheme_proc(ordinal: usize) -> Option<unsafe extern "system" fn() -> isize> {
    unsafe {
        let h = LoadLibraryW(windows::core::w!("uxtheme.dll")).ok()?;
        GetProcAddress(h, PCSTR(ordinal as *const u8))
    }
}

fn set_app_dark_mode(dark: bool) {
    unsafe {
        if let Some(p) = uxtheme_proc(135) {
            let f: SetPreferredAppModeFn = std::mem::transmute(p);
            f(if dark { 2 } else { 3 }); // ForceDark / ForceLight
        }
        if let Some(p) = uxtheme_proc(136) {
            let f: FlushMenuThemesFn = std::mem::transmute(p);
            f();
        }
    }
}

/// Barra del titolo scura/chiara e colore della caption intonato alla sidebar.
pub fn style_window(hwnd: HWND) {
    let p = pal();
    unsafe {
        if let Some(f) = uxtheme_proc(133) {
            let f: AllowDarkModeForWindowFn = std::mem::transmute(f);
            let _ = f(hwnd, BOOL::from(is_dark()));
        }
        let dark = BOOL::from(is_dark());
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const _, 4);
        let cap = cref(p.sidebar);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &cap as *const _ as *const _, 4);
        let txt = cref(p.text);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_TEXT_COLOR, &txt as *const _ as *const _, 4);
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const _, 4);
    }
}

/// Tema visuale dei controlli comuni (scrollbar, pulsanti, edit, combo) secondo il tema.
pub fn style_control(hwnd: HWND, kind: ControlKind) {
    let name = match (is_dark(), kind) {
        (true, ControlKind::Edit) => windows::core::w!("DarkMode_CFD"),
        (false, _) => windows::core::w!("Explorer"),
    };
    unsafe {
        if let Some(f) = uxtheme_proc(133) {
            let f: AllowDarkModeForWindowFn = std::mem::transmute(f);
            let _ = f(hwnd, BOOL::from(is_dark()));
        }
        let _ = SetWindowTheme(hwnd, name, PCWSTR::null());
    }
}

#[derive(Clone, Copy)]
pub enum ControlKind {
    Edit,
}

/// Colore delle connessioni VNC.
pub fn vnc_color() -> u32 {
    pal().vnc
}
