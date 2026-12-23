//! Risoluzione e scala delle sessioni RDP: modello, valori proposti e calcoli.

use serde::{Deserialize, Serialize};

/// Risoluzioni proposte nelle tendine e nei menu.
pub const RESOLUTIONS: [(u16, u16); 7] = [(1280, 720), (1280, 1024), (1600, 900), (1920, 1080), (1920, 1200), (2560, 1440), (3840, 2160)];

/// Scale proposte (percentuale).
pub const SCALES: [u16; 6] = [100, 125, 150, 175, 200, 250];

const MIN: (u16, u16) = (640, 480);
const MAX: u16 = 8192;

/// Risoluzione e scala chieste al server. Zero = automatica.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RdpView {
    pub width: u16,
    pub height: u16,
    /// Scala di testi e icone in percentuale (0 = quella dello schermo).
    pub scale: u16,
}

pub fn auto_resolution() -> &'static str {
    t!("Automatica (come la scheda)", "Automatic (fits the tab)")
}

pub fn auto_scale() -> &'static str {
    t!("Automatica (come lo schermo)", "Automatic (same as the display)")
}

pub fn resolution_label(w: u16, h: u16) -> String {
    format!("{w} × {h}")
}

/// Legge una risoluzione scritta a mano: "1920x1080", "1920 × 1080", "1920*1080". Vuoto o
/// "automatica" = (0, 0). None se non è valida (da 640×480 a 8192×8192).
pub fn parse_resolution(text: &str) -> Option<(u16, u16)> {
    let t = text.trim().to_lowercase();
    if t.is_empty() || t.starts_with("auto") {
        return Some((0, 0));
    }
    let (w, h) = t.split_once(['x', '×', '*'])?;
    let (w, h): (u16, u16) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    // Larghezza pari: alcuni server rifiutano dimensioni dispari.
    ((MIN.0..=MAX).contains(&w) && (MIN.1..=MAX).contains(&h)).then_some((w & !1, h))
}

impl RdpView {
    pub fn is_default(&self) -> bool {
        *self == RdpView::default()
    }

    /// Risoluzione fissa, se scelta (None = segue la scheda).
    pub fn fixed(&self) -> Option<(i32, i32)> {
        (self.width >= MIN.0 && self.height >= MIN.1 && self.width <= MAX && self.height <= MAX).then_some(((self.width & !1) as i32, self.height as i32))
    }

    pub fn resolution_text(&self) -> String {
        match self.fixed() {
            Some((w, h)) => resolution_label(w as u16, h as u16),
            None => auto_resolution().to_string(),
        }
    }

    /// Scala per il desktop remoto (100-500) e per il dispositivo (100, 140 o 180, i soli valori
    /// ammessi dal protocollo), dato il DPI dello schermo locale.
    pub fn scale_factors(&self, dpi: u32) -> (i32, i32) {
        let desktop = if self.scale == 0 { (dpi * 100 / 96) as i32 } else { self.scale as i32 }.clamp(100, 500);
        let device = if desktop >= 175 { 180 } else if desktop >= 125 { 140 } else { 100 };
        (desktop, device)
    }

    /// Righe del file .rdp per i client esterni (vuoto = predefinite del client).
    pub fn rdp_file_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some((w, h)) = self.fixed() {
            out.push("screen mode id:i:1".to_string());
            out.push(format!("desktopwidth:i:{w}"));
            out.push(format!("desktopheight:i:{h}"));
            out.push("smart sizing:i:1".to_string());
            out.push("dynamic resolution:i:0".to_string());
        }
        if self.scale != 0 {
            out.push(format!("desktopscalefactor:i:{}", self.scale_factors(96).0));
        }
        out
    }
}

/// Dove mostrare un desktop remoto `remote` in un'area `area`: ridotto in proporzione se non ci
/// sta, altrimenti a grandezza naturale; sempre centrato. Restituisce (x, y, larghezza, altezza).
pub fn fit(remote: (i32, i32), area: (i32, i32)) -> (i32, i32, i32, i32) {
    let (rw, rh) = (remote.0.max(1) as f64, remote.1.max(1) as f64);
    let (aw, ah) = (area.0.max(1) as f64, area.1.max(1) as f64);
    let k = (aw / rw).min(ah / rh).min(1.0);
    let (w, h) = (((rw * k).round() as i32).max(1), ((rh * k).round() as i32).max(1));
    ((area.0 - w).max(0) / 2, (area.1 - h).max(0) / 2, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_resolutions() {
        assert_eq!(parse_resolution("1920x1080"), Some((1920, 1080)));
        assert_eq!(parse_resolution(" 1366 X 768 "), Some((1366, 768)));
        assert_eq!(parse_resolution("1367*768"), Some((1366, 768)));
        for (w, h) in RESOLUTIONS {
            assert_eq!(parse_resolution(&resolution_label(w, h)), Some((w, h)));
        }
        assert_eq!(parse_resolution(""), Some((0, 0)));
        assert_eq!(parse_resolution(auto_resolution()), Some((0, 0)));
        for bad in ["1920", "x1080", "abc", "100x100", "9000x1000", "1920x1080x2", "-1x700"] {
            assert_eq!(parse_resolution(bad), None, "{bad}");
        }
    }

    #[test]
    fn fits_without_enlarging() {
        // Ci sta: grandezza naturale, al centro.
        assert_eq!(fit((1280, 720), (1920, 1080)), (320, 180, 1280, 720));
        // Troppo grande: ridotto, proporzioni mantenute.
        assert_eq!(fit((3840, 2160), (1920, 1200)), (0, 60, 1920, 1080));
        assert_eq!(fit((1280, 1024), (1000, 512)), (180, 0, 640, 512));
        assert_eq!(fit((1920, 1080), (0, 0)), (0, 0, 1, 1));
    }

    #[test]
    fn scale_and_file() {
        let auto = RdpView::default();
        assert_eq!(auto.scale_factors(96), (100, 100));
        assert_eq!(auto.scale_factors(144), (150, 140));
        assert!(auto.is_default() && auto.fixed().is_none() && auto.rdp_file_lines().is_empty());
        let v = RdpView { width: 1920, height: 1080, scale: 200 };
        assert_eq!(v.scale_factors(96), (200, 180));
        let l = v.rdp_file_lines();
        assert!(l.contains(&"desktopwidth:i:1920".to_string()) && l.contains(&"desktopscalefactor:i:200".to_string()));
        // Valori fuori limite nel file dati: come automatica.
        assert_eq!(RdpView { width: 10, height: 10, scale: 0 }.fixed(), None);
    }

    #[test]
    fn saved_only_when_set() {
        let mut c = crate::store::Connection::new(crate::store::Protocol::Rdp);
        assert!(!serde_json::to_string(&c).unwrap().contains("rdp_view"));
        c.rdp_view = RdpView { width: 1600, height: 900, scale: 125 };
        let back: crate::store::Connection = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.rdp_view, c.rdp_view);
    }
}
