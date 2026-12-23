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

/// Aspetto delle cartelle di una sezione, per percorso ("A/B").
pub type FolderStyles = std::collections::BTreeMap<String, FolderStyle>;

fn inside(path: &str, g: &str) -> bool {
    g.strip_prefix(path).is_some_and(|r| r.is_empty() || r.starts_with('/'))
}

/// Colore della cartella o della più vicina cartella superiore che ne ha uno ("" = radice).
pub fn folder_color(styles: &FolderStyles, path: &str) -> Option<u32> {
    let mut p = path;
    loop {
        if let Some(c) = styles.get(p).and_then(|s| color(&s.color)) {
            return Some(c);
        }
        if p.is_empty() {
            return None;
        }
        p = p.rsplit_once('/').map(|(a, _)| a).unwrap_or("");
    }
}

/// La cartella `path` è diventata `new_path`: colori e icone la seguono (sottocartelle comprese).
pub fn repath_styles(styles: &mut FolderStyles, path: &str, new_path: &str) {
    let keys: Vec<String> = styles.keys().filter(|g| inside(path, g)).cloned().collect();
    // Prima si tolgono tutti: "A" che diventa "A/A" non deve sovrascriversi.
    let moved: Vec<(String, FolderStyle)> = keys.into_iter().filter_map(|g| styles.remove(&g).map(|st| (format!("{new_path}{}", &g[path.len()..]), st))).collect();
    styles.extend(moved);
}

/// La cartella `path` è stata eliminata e il contenuto sale di un livello: si perde il suo
/// aspetto, le sottocartelle tengono il loro.
pub fn lift_styles(styles: &mut FolderStyles, path: &str) {
    let parent = path.rsplit_once('/').map(|(a, _)| a).unwrap_or("");
    let keys: Vec<String> = styles.keys().filter(|g| inside(path, g)).cloned().collect();
    let moved: Vec<(String, FolderStyle)> = keys.into_iter().filter_map(|g| styles.remove(&g).map(|st| (g, st))).collect();
    for (g, st) in moved {
        let rest = g[path.len()..].trim_start_matches('/');
        if !rest.is_empty() {
            let ng = if parent.is_empty() { rest.to_string() } else { format!("{parent}/{rest}") };
            styles.entry(ng).or_insert(st);
        }
    }
}

#[cfg(test)]
mod folder_style_tests {
    use super::*;

    fn styles(v: &[(&str, &str)]) -> FolderStyles {
        v.iter().map(|(p, c)| (p.to_string(), FolderStyle { color: c.to_string(), icon: String::new() })).collect()
    }

    #[test]
    fn styles_follow_the_folder() {
        let mut s = styles(&[("A", "red"), ("A/B", "blue"), ("AB", "green")]);
        repath_styles(&mut s, "A", "C/A");
        assert_eq!(s, styles(&[("C/A", "red"), ("C/A/B", "blue"), ("AB", "green")]));
        // Il nuovo percorso può coincidere con quello di una sua sottocartella.
        let mut s = styles(&[("A", "red"), ("A/A", "blue")]);
        repath_styles(&mut s, "A", "A/A");
        assert_eq!(s, styles(&[("A/A", "red"), ("A/A/A", "blue")]));
    }

    #[test]
    fn styles_after_delete() {
        let mut s = styles(&[("A", "red"), ("A/B", "blue"), ("A/B/C", "green"), ("A/D", "red")]);
        lift_styles(&mut s, "A/B");
        assert_eq!(s, styles(&[("A", "red"), ("A/C", "green"), ("A/D", "red")]));
        lift_styles(&mut s, "A");
        assert_eq!(s, styles(&[("C", "green"), ("D", "red")]));
    }

    #[test]
    fn color_is_inherited() {
        let s = styles(&[("A", "red"), ("A/B/C", "blue")]);
        assert!(color("red").is_some() && color("blue").is_some());
        assert_eq!(folder_color(&s, "A/B"), color("red"));
        assert_eq!(folder_color(&s, "A/B/C/D"), color("blue"));
        assert_eq!(folder_color(&s, "AB"), None);
        assert_eq!(folder_color(&s, ""), None);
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
/// Glifo di VMware ESXi (due quadrati invece di tre, nel font di Omnix).
pub const ESXI_GLYPH: char = '\u{F0E03}';
/// Glifo di Proxmox (disegnato, come i due sopra).
pub const PROXMOX_GLYPH: char = '\u{F0E04}';

pub const ICONS: &[IconDef] = &[
    IconDef { key: "monitor", name: "Monitor", name_en: "Monitor", glyph: '\u{E7F4}' },
    IconDef { key: "terminal", name: "Terminale", name_en: "Terminal", glyph: '\u{E756}' },
    IconDef { key: "server", name: "Server", name_en: "Server", glyph: '\u{E977}' },
    IconDef { key: "database", name: "Database", name_en: "Database", glyph: '\u{EE94}' },
    IconDef { key: "network", name: "Rete", name_en: "Network", glyph: '\u{E839}' },
    IconDef { key: "cloud", name: "Cloud", name_en: "Cloud", glyph: '\u{E753}' },
    IconDef { key: "vmware", name: "VMware", name_en: "VMware", glyph: VMWARE_GLYPH },
    IconDef { key: "esxi", name: "VMware ESXi", name_en: "VMware ESXi", glyph: ESXI_GLYPH },
    IconDef { key: "proxmox", name: "Proxmox", name_en: "Proxmox", glyph: PROXMOX_GLYPH },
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

/// Icone per i custom attribute del vCenter (tooltip delle schede, Dashboard).
pub const ATTR_ICONS: &[IconDef] = &[
    IconDef { key: "note", name: "Nota", name_en: "Note", glyph: '\u{E70B}' },
    IconDef { key: "work", name: "Azienda / lavoro", name_en: "Company / work", glyph: '\u{E821}' },
    IconDef { key: "person", name: "Persona", name_en: "Person", glyph: '\u{E77B}' },
    IconDef { key: "people", name: "Gruppo di persone", name_en: "People", glyph: '\u{E716}' },
    IconDef { key: "gear", name: "Servizio / ruolo", name_en: "Service / role", glyph: '\u{E713}' },
    IconDef { key: "apps", name: "Applicazione", name_en: "Application", glyph: '\u{E71D}' },
    IconDef { key: "key", name: "Accesso / dominio", name_en: "Access / domain", glyph: '\u{E8D7}' },
    IconDef { key: "location", name: "Sede / luogo", name_en: "Site / location", glyph: '\u{E707}' },
    IconDef { key: "globe", name: "Rete / ambiente", name_en: "Network / environment", glyph: '\u{E774}' },
    IconDef { key: "server", name: "Server", name_en: "Server", glyph: '\u{E977}' },
    IconDef { key: "database", name: "Database", name_en: "Database", glyph: '\u{EE94}' },
    IconDef { key: "shield", name: "Sicurezza", name_en: "Security", glyph: '\u{EA18}' },
    IconDef { key: "backup", name: "Backup / copia", name_en: "Backup / copy", glyph: '\u{E895}' },
    IconDef { key: "calendar", name: "Data / scadenza", name_en: "Date / expiry", glyph: '\u{E787}' },
    IconDef { key: "mail", name: "Email", name_en: "Email", glyph: '\u{E715}' },
    IconDef { key: "phone", name: "Telefono", name_en: "Phone", glyph: '\u{E717}' },
    IconDef { key: "tag", name: "Etichetta", name_en: "Tag", glyph: '\u{E8EC}' },
    IconDef { key: "warning", name: "Attenzione", name_en: "Warning", glyph: '\u{E7BA}' },
    IconDef { key: "info", name: "Informazione", name_en: "Information", glyph: '\u{E946}' },
];

/// Glifo di un'icona degli attributi (sconosciuta = nota).
pub fn attr_icon(key: &str) -> char {
    ATTR_ICONS.iter().find(|i| i.key == key).map(|i| i.glyph).unwrap_or('\u{E70B}')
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
