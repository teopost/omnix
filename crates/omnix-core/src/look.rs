//! Colori e icone personalizzati di cartelle e connessioni (ereditati dalla cartella).

use serde::{Deserialize, Serialize};

/// Aspetto di una cartella del navigatore.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderStyle {
    pub color: String,
    pub icon: String,
}

impl FolderStyle {
    pub fn is_empty(&self) -> bool {
        self.color.is_empty() && self.icon.is_empty()
    }
}

pub struct ColorDef {
    pub key: &'static str,
    /// Nome italiano (usare `label()` per il testo nella lingua corrente).
    pub name: &'static str,
    pub name_en: &'static str,
    /// 0xRRGGBB, leggibile sia sul tema chiaro sia su quello scuro.
    pub rgb: u32,
}

pub const COLORS: &[ColorDef] = &[
    ColorDef { key: "red", name: "Rosso", name_en: "Red", rgb: 0xE5484D },
    ColorDef { key: "orange", name: "Arancione", name_en: "Orange", rgb: 0xF76B15 },
    ColorDef { key: "amber", name: "Ambra", name_en: "Amber", rgb: 0xD69E00 },
    ColorDef { key: "green", name: "Verde", name_en: "Green", rgb: 0x30A46C },
    ColorDef { key: "teal", name: "Turchese", name_en: "Teal", rgb: 0x12A594 },
    ColorDef { key: "blue", name: "Blu", name_en: "Blue", rgb: 0x3E63DD },
    ColorDef { key: "violet", name: "Viola", name_en: "Violet", rgb: 0x8E4EC6 },
    ColorDef { key: "pink", name: "Rosa", name_en: "Pink", rgb: 0xD6409F },
    ColorDef { key: "brown", name: "Marrone", name_en: "Brown", rgb: 0xA07553 },
    ColorDef { key: "gray", name: "Grigio", name_en: "Gray", rgb: 0x8B8D98 },
];

pub struct IconDef {
    pub key: &'static str,
    /// Nome italiano (usare `label()` per il testo nella lingua corrente).
    pub name: &'static str,
    pub name_en: &'static str,
    /// Glifo di Segoe Fluent Icons / MDL2 Assets.
    pub glyph: char,
}

impl ColorDef {
    /// Nome del colore nella lingua corrente.
    pub fn label(&self) -> &'static str {
        t!(self.name, self.name_en)
    }
}

/// Glifo del logo VMware (nel font di Omnix).
pub const VMWARE_GLYPH: char = '\u{F0E01}';

pub const ICONS: &[IconDef] = &[
    IconDef { key: "monitor", name: "Monitor", name_en: "Monitor", glyph: '\u{E7F4}' },
    IconDef { key: "terminal", name: "Terminale", name_en: "Terminal", glyph: '\u{E756}' },
    IconDef { key: "server", name: "Server", name_en: "Server", glyph: '\u{E977}' },
    IconDef { key: "database", name: "Database", name_en: "Database", glyph: '\u{EE94}' },
    IconDef { key: "network", name: "Rete", name_en: "Network", glyph: '\u{E839}' },
    IconDef { key: "cloud", name: "Cloud", name_en: "Cloud", glyph: '\u{E753}' },
    IconDef { key: "vmware", name: "VMware", name_en: "VMware", glyph: VMWARE_GLYPH },
    IconDef { key: "globe", name: "Web", name_en: "Web", glyph: '\u{E774}' },
    IconDef { key: "home", name: "Casa", name_en: "Home", glyph: '\u{E80F}' },
    IconDef { key: "work", name: "Lavoro", name_en: "Work", glyph: '\u{E821}' },
    IconDef { key: "people", name: "Cliente", name_en: "Customer", glyph: '\u{E716}' },
    IconDef { key: "lightning", name: "Produzione", name_en: "Production", glyph: '\u{E945}' },
    IconDef { key: "lab", name: "Test / sviluppo", name_en: "Test / development", glyph: '\u{EC7A}' },
    IconDef { key: "shield", name: "Sicurezza", name_en: "Security", glyph: '\u{EA18}' },
    IconDef { key: "key", name: "Chiave", name_en: "Key", glyph: '\u{E8D7}' },
    IconDef { key: "star", name: "Preferito", name_en: "Favorite", glyph: '\u{E734}' },
    IconDef { key: "warning", name: "Attenzione", name_en: "Warning", glyph: '\u{E7BA}' },
    IconDef { key: "folder", name: "Cartella", name_en: "Folder", glyph: '\u{E8B7}' },
];

impl IconDef {
    /// Nome dell'icona nella lingua corrente.
    pub fn label(&self) -> &'static str {
        t!(self.name, self.name_en)
    }
}

pub fn color(key: &str) -> Option<u32> {
    COLORS.iter().find(|c| c.key == key).map(|c| c.rgb)
}

pub fn icon(key: &str) -> Option<char> {
    ICONS.iter().find(|i| i.key == key).map(|i| i.glyph)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup() {
        assert_eq!(color("red"), Some(0xE5484D));
        assert_eq!(color(""), None);
        assert_eq!(icon("home"), Some('\u{E80F}'));
        let keys: std::collections::HashSet<_> = ICONS.iter().map(|i| i.key).collect();
        assert_eq!(keys.len(), ICONS.len(), "chiavi icone duplicate");
        assert!(COLORS.len() < 50 && ICONS.len() < 50, "gli id dei menu ne riservano 50");
    }
}
