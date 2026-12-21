//! Aspetto dei terminali (SSH e, in futuro, altri protocolli testuali): schemi di colori,
//! font, dimensione, cursore. Impostazione globale con override per singola connessione.

use serde::{Deserialize, Serialize};

/// Impostazioni globali dei terminali.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TermStyle {
    /// Nome dello schema di colori (vedi [`SCHEMES`]).
    pub scheme: String,
    /// Famiglia del font; vuoto = automatico (Cascadia Mono, altrimenti Consolas).
    pub font: String,
    /// Dimensione in punti.
    pub size: f32,
    pub cursor: CursorKind,
    /// Testo in grassetto con i colori brillanti (come i terminali classici).
    pub bold_bright: bool,
    /// Righe di cronologia.
    pub scrollback: u32,
}

/// Dimensione predefinita del carattere: 11 punti su Windows (a 96 dpi), 14 su Mac e iPad
/// (circa la stessa altezza sullo schermo).
pub const DEFAULT_SIZE: f32 = if cfg!(windows) { 11.0 } else { 14.0 };

impl Default for TermStyle {
    fn default() -> Self {
        TermStyle { scheme: SCHEMES[0].name.into(), font: String::new(), size: DEFAULT_SIZE, cursor: CursorKind::Block, bold_bright: true, scrollback: 20000 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CursorKind {
    #[default]
    Block,
    Bar,
    Underline,
}

impl CursorKind {
    pub const ALL: [CursorKind; 3] = [CursorKind::Block, CursorKind::Bar, CursorKind::Underline];
    pub fn label(self) -> &'static str {
        match self {
            CursorKind::Block => t!("Blocco", "Block"),
            CursorKind::Bar => t!("Barra verticale", "Vertical bar"),
            CursorKind::Underline => t!("Sottolineato", "Underline"),
        }
    }
}

/// Personalizzazione di una singola connessione (campi vuoti = impostazione globale).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TermOverride {
    pub scheme: String,
    pub font: String,
    /// 0 = globale.
    pub size: f32,
}

impl TermOverride {
    pub fn is_empty(&self) -> bool {
        self.scheme.is_empty() && self.font.is_empty() && self.size <= 0.0
    }
}

impl TermStyle {
    /// Impostazioni effettive per una connessione.
    pub fn with(&self, o: &TermOverride) -> TermStyle {
        let mut s = self.clone();
        if !o.scheme.is_empty() {
            s.scheme = o.scheme.clone();
        }
        if !o.font.is_empty() {
            s.font = o.font.clone();
        }
        if o.size > 0.0 {
            s.size = o.size;
        }
        s
    }

    pub fn scheme(&self) -> &'static Scheme {
        scheme(&self.scheme)
    }

    /// Font effettivo (quello scelto se installato, altrimenti Cascadia Mono / Consolas).
    pub fn font_face(&self) -> String {
        if !self.font.is_empty() && font_installed(&self.font) {
            return self.font.clone();
        }
        default_font()
    }
}

/// Colori in formato 0xRRGGBB.
pub struct Scheme {
    /// Nome salvato nelle impostazioni (non tradotto: usare `label()` per mostrarlo).
    pub name: &'static str,
    pub fg: u32,
    pub bg: u32,
    pub cursor: u32,
    pub ansi: [u32; 16],
}

impl Scheme {
    /// Nome da mostrare nella lingua corrente (i nomi propri degli schemi restano invariati).
    pub fn label(&self) -> &'static str {
        match self.name {
            "Verde fosforo" => t!("Verde fosforo", "Green phosphor"),
            n => n,
        }
    }
}

pub fn scheme(name: &str) -> &'static Scheme {
    SCHEMES.iter().find(|s| s.name.eq_ignore_ascii_case(name)).unwrap_or(&SCHEMES[0])
}

/// Nomi degli schemi come vengono salvati nelle impostazioni.
pub fn scheme_names() -> Vec<String> {
    SCHEMES.iter().map(|s| s.name.to_string()).collect()
}

/// Nomi degli schemi da mostrare nelle tendine (stesso ordine di [`scheme_names`]).
pub fn scheme_labels() -> Vec<String> {
    SCHEMES.iter().map(|s| s.label().to_string()).collect()
}

pub const SIZES: [f32; 16] = [7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 18.0, 20.0, 22.0, 24.0, 28.0, 32.0];

pub fn size_label(s: f32) -> String {
    if s.fract() == 0.0 { format!("{} pt", s as i32) } else { format!("{s:.1} pt") }
}

pub const SCHEMES: &[Scheme] = &[
    Scheme {
        name: "Omnix",
        fg: 0xCCCCCC,
        bg: 0x131316,
        cursor: 0xCCCCCC,
        ansi: [
            0x0C0C0C, 0xC50F1F, 0x13A10E, 0xC19C00, 0x0037DA, 0x881798, 0x3A96DD, 0xCCCCCC, //
            0x767676, 0xE74856, 0x16C60C, 0xF9F1A5, 0x3B78FF, 0xB4009E, 0x61D6D6, 0xF2F2F2,
        ],
    },
    Scheme {
        name: "Campbell",
        fg: 0xCCCCCC,
        bg: 0x0C0C0C,
        cursor: 0xFFFFFF,
        ansi: [
            0x0C0C0C, 0xC50F1F, 0x13A10E, 0xC19C00, 0x0037DA, 0x881798, 0x3A96DD, 0xCCCCCC, //
            0x767676, 0xE74856, 0x16C60C, 0xF9F1A5, 0x3B78FF, 0xB4009E, 0x61D6D6, 0xF2F2F2,
        ],
    },
    Scheme {
        name: "One Half Dark",
        fg: 0xDCDFE4,
        bg: 0x282C34,
        cursor: 0xA3B3CC,
        ansi: [
            0x282C34, 0xE06C75, 0x98C379, 0xE5C07B, 0x61AFEF, 0xC678DD, 0x56B6C2, 0xDCDFE4, //
            0x5A6374, 0xE06C75, 0x98C379, 0xE5C07B, 0x61AFEF, 0xC678DD, 0x56B6C2, 0xDCDFE4,
        ],
    },
    Scheme {
        name: "One Half Light",
        fg: 0x383A42,
        bg: 0xFAFAFA,
        cursor: 0x4F525D,
        ansi: [
            0x383A42, 0xE45649, 0x50A14F, 0xC18301, 0x0184BC, 0xA626A4, 0x0997B3, 0xFAFAFA, //
            0x4F525D, 0xDF6C75, 0x98C379, 0xE4C07A, 0x61AFEF, 0xC577DD, 0x56B5C1, 0xFFFFFF,
        ],
    },
    Scheme {
        name: "Solarized Dark",
        fg: 0x839496,
        bg: 0x002B36,
        cursor: 0x93A1A1,
        ansi: [
            0x073642, 0xDC322F, 0x859900, 0xB58900, 0x268BD2, 0xD33682, 0x2AA198, 0xEEE8D5, //
            0x002B36, 0xCB4B16, 0x586E75, 0x657B83, 0x839496, 0x6C71C4, 0x93A1A1, 0xFDF6E3,
        ],
    },
    Scheme {
        name: "Solarized Light",
        fg: 0x657B83,
        bg: 0xFDF6E3,
        cursor: 0x586E75,
        ansi: [
            0x073642, 0xDC322F, 0x859900, 0xB58900, 0x268BD2, 0xD33682, 0x2AA198, 0xEEE8D5, //
            0x002B36, 0xCB4B16, 0x586E75, 0x657B83, 0x839496, 0x6C71C4, 0x93A1A1, 0xFDF6E3,
        ],
    },
    Scheme {
        name: "Dracula",
        fg: 0xF8F8F2,
        bg: 0x282A36,
        cursor: 0xF8F8F2,
        ansi: [
            0x21222C, 0xFF5555, 0x50FA7B, 0xF1FA8C, 0xBD93F9, 0xFF79C6, 0x8BE9FD, 0xF8F8F2, //
            0x6272A4, 0xFF6E6E, 0x69FF94, 0xFFFFA5, 0xD6ACFF, 0xFF92DF, 0xA4FFFF, 0xFFFFFF,
        ],
    },
    Scheme {
        name: "Nord",
        fg: 0xD8DEE9,
        bg: 0x2E3440,
        cursor: 0xD8DEE9,
        ansi: [
            0x3B4252, 0xBF616A, 0xA3BE8C, 0xEBCB8B, 0x81A1C1, 0xB48EAD, 0x88C0D0, 0xE5E9F0, //
            0x4C566A, 0xBF616A, 0xA3BE8C, 0xEBCB8B, 0x81A1C1, 0xB48EAD, 0x8FBCBB, 0xECEFF4,
        ],
    },
    Scheme {
        name: "Gruvbox Dark",
        fg: 0xEBDBB2,
        bg: 0x282828,
        cursor: 0xEBDBB2,
        ansi: [
            0x282828, 0xCC241D, 0x98971A, 0xD79921, 0x458588, 0xB16286, 0x689D6A, 0xA89984, //
            0x928374, 0xFB4934, 0xB8BB26, 0xFABD2F, 0x83A598, 0xD3869B, 0x8EC07C, 0xEBDBB2,
        ],
    },
    Scheme {
        name: "Monokai",
        fg: 0xF8F8F2,
        bg: 0x272822,
        cursor: 0xF8F8F0,
        ansi: [
            0x272822, 0xF92672, 0xA6E22E, 0xF4BF75, 0x66D9EF, 0xAE81FF, 0xA1EFE4, 0xF8F8F2, //
            0x75715E, 0xF92672, 0xA6E22E, 0xF4BF75, 0x66D9EF, 0xAE81FF, 0xA1EFE4, 0xF9F8F5,
        ],
    },
    Scheme {
        name: "Tokyo Night",
        fg: 0xC0CAF5,
        bg: 0x1A1B26,
        cursor: 0xC0CAF5,
        ansi: [
            0x15161E, 0xF7768E, 0x9ECE6A, 0xE0AF68, 0x7AA2F7, 0xBB9AF7, 0x7DCFFF, 0xA9B1D6, //
            0x414868, 0xF7768E, 0x9ECE6A, 0xE0AF68, 0x7AA2F7, 0xBB9AF7, 0x7DCFFF, 0xC0CAF5,
        ],
    },
    Scheme {
        name: "Catppuccin Mocha",
        fg: 0xCDD6F4,
        bg: 0x1E1E2E,
        cursor: 0xF5E0DC,
        ansi: [
            0x45475A, 0xF38BA8, 0xA6E3A1, 0xF9E2AF, 0x89B4FA, 0xF5C2E7, 0x94E2D5, 0xBAC2DE, //
            0x585B70, 0xF38BA8, 0xA6E3A1, 0xF9E2AF, 0x89B4FA, 0xF5C2E7, 0x94E2D5, 0xA6ADC8,
        ],
    },
    Scheme {
        name: "Verde fosforo",
        fg: 0x33FF66,
        bg: 0x0A0F0A,
        cursor: 0x33FF66,
        ansi: [
            0x0A0F0A, 0x2E8B57, 0x33FF66, 0x9ACD32, 0x228B22, 0x3CB371, 0x66CDAA, 0x33FF66, //
            0x1E4D2B, 0x50C878, 0x7CFC00, 0xADFF2F, 0x32CD32, 0x90EE90, 0x98FB98, 0xCCFFCC,
        ],
    },
];

// ------------------------------------------------------------------ font

#[cfg(windows)]
pub fn default_font() -> String {
    if font_installed("Cascadia Mono") { "Cascadia Mono".into() } else { "Consolas".into() }
}

#[cfg(not(windows))]
pub fn default_font() -> String {
    "Menlo".into()
}

pub fn font_installed(face: &str) -> bool {
    monospace_fonts().iter().any(|f| f.eq_ignore_ascii_case(face))
}

/// Font a larghezza fissa (fuori da Windows li elenca l'interfaccia nativa).
#[cfg(not(windows))]
pub fn monospace_fonts() -> Vec<String> {
    ["Menlo", "Monaco", "SF Mono", "Courier New"].iter().map(|s| s.to_string()).collect()
}

/// Font a larghezza fissa installati (ordinati, senza le varianti verticali "@").
#[cfg(windows)]
pub fn monospace_fonts() -> Vec<String> {
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::Graphics::Gdi::*;
    thread_local! {
        static CACHE: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
    }
    if let Some(v) = CACHE.with(|c| c.borrow().clone()) {
        return v;
    }
    unsafe extern "system" fn cb(lf: *const LOGFONTW, _: *const TEXTMETRICW, ty: u32, lp: LPARAM) -> i32 {
        unsafe {
            let lf = &*lf;
            let fixed = (lf.lfPitchAndFamily & 0x03) == FIXED_PITCH.0 as u8;
            let truetype = ty & TRUETYPE_FONTTYPE != 0;
            if fixed && truetype {
                let n = lf.lfFaceName.iter().position(|&c| c == 0).unwrap_or(lf.lfFaceName.len());
                let name = String::from_utf16_lossy(&lf.lfFaceName[..n]);
                if !name.starts_with('@') {
                    (*(lp.0 as *mut Vec<String>)).push(name);
                }
            }
        }
        1
    }
    let mut out: Vec<String> = Vec::new();
    unsafe {
        let hdc = GetDC(None);
        let lf = LOGFONTW { lfCharSet: DEFAULT_CHARSET, ..Default::default() };
        EnumFontFamiliesExW(hdc, &lf, Some(cb), LPARAM(&mut out as *mut Vec<String> as isize), 0);
        ReleaseDC(None, hdc);
    }
    out.sort_by_key(|s| s.to_lowercase());
    out.dedup();
    CACHE.with(|c| *c.borrow_mut() = Some(out.clone()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_and_lookup() {
        let g = TermStyle::default();
        assert_eq!(g.scheme().name, "Omnix");
        let o = TermOverride { scheme: "Dracula".into(), font: String::new(), size: 14.0 };
        let e = g.with(&o);
        assert_eq!(e.scheme().name, "Dracula");
        assert_eq!(e.size, 14.0);
        assert_eq!(e.font, "");
        assert!(TermOverride::default().is_empty());
        assert_eq!(scheme("inesistente").name, "Omnix");
        let j = serde_json::to_string(&g).unwrap();
        let back: TermStyle = serde_json::from_str(&j).unwrap();
        assert_eq!(back, g);
        let partial: TermStyle = serde_json::from_str(r#"{"size":12}"#).unwrap();
        assert_eq!(partial.scrollback, 20000);
        assert_eq!(partial.size, 12.0);
    }

    #[test]
    fn labels_in_english() {
        crate::i18n::set(crate::i18n::Lang::En);
        assert_eq!(scheme("Verde fosforo").label(), "Green phosphor");
        assert_eq!(scheme("Dracula").label(), "Dracula");
        assert_eq!(CursorKind::Bar.label(), "Vertical bar");
        assert_eq!(scheme_labels().len(), scheme_names().len());
        crate::i18n::set(crate::i18n::Lang::It);
        assert_eq!(scheme("Verde fosforo").label(), "Verde fosforo");
    }
}
