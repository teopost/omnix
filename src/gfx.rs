//! Rendering 2D accelerato (Direct2D + DirectWrite) per le parti disegnate a mano
//! dell'interfaccia. Tutte le coordinate sono in DIP (1 DIP = 1 px a 96 DPI).

use std::cell::RefCell;
use std::collections::HashMap;

use windows::core::{Interface, BOOL, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN};
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl R {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> R {
        R { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
    pub fn inset(&self, dx: f32, dy: f32) -> R {
        R::new(self.x + dx, self.y + dy, (self.w - 2.0 * dx).max(0.0), (self.h - 2.0 * dy).max(0.0))
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Font {
    Body,
    BodyBold,
    Small,
    SmallBold,
    H2,
    Title,
    Icon,
    IconSmall,
    IconLarge,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

struct Shared {
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    ui_family: Vec<u16>,
    icon_family: Vec<u16>,
    formats: HashMap<Font, (IDWriteTextFormat, IDWriteInlineObject)>,
}

thread_local! {
    static SHARED: RefCell<Option<Shared>> = const { RefCell::new(None) };
}

fn family_exists(dw: &IDWriteFactory, name: &str) -> bool {
    unsafe {
        let mut coll: Option<IDWriteFontCollection> = None;
        if dw.GetSystemFontCollection(&mut coll, false).is_err() {
            return false;
        }
        let Some(coll) = coll else { return false };
        let n: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let mut idx = 0u32;
        let mut exists = BOOL(0);
        coll.FindFamilyName(PCWSTR(n.as_ptr()), &mut idx, &mut exists).is_ok() && exists.as_bool()
    }
}

fn with_shared<T>(f: impl FnOnce(&mut Shared) -> T) -> T {
    SHARED.with(|s| {
        let mut s = s.borrow_mut();
        if s.is_none() {
            unsafe {
                let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).expect("D2D1CreateFactory");
                let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).expect("DWriteCreateFactory");
                let ui = if family_exists(&dw, "Segoe UI Variable Text") { "Segoe UI Variable Text" } else { "Segoe UI" };
                let icon = if family_exists(&dw, "Segoe Fluent Icons") { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" };
                *s = Some(Shared {
                    d2d,
                    dw,
                    ui_family: ui.encode_utf16().chain(Some(0)).collect(),
                    icon_family: icon.encode_utf16().chain(Some(0)).collect(),
                    formats: HashMap::new(),
                });
            }
        }
        f(s.as_mut().unwrap())
    })
}

fn format(font: Font) -> (IDWriteTextFormat, IDWriteInlineObject) {
    with_shared(|s| {
        if let Some(f) = s.formats.get(&font) {
            return f.clone();
        }
        let (icon, size, weight) = match font {
            Font::Body => (false, 13.0, DWRITE_FONT_WEIGHT_NORMAL),
            Font::BodyBold => (false, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD),
            Font::Small => (false, 11.5, DWRITE_FONT_WEIGHT_NORMAL),
            Font::SmallBold => (false, 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD),
            Font::H2 => (false, 15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD),
            Font::Title => (false, 24.0, DWRITE_FONT_WEIGHT_SEMI_BOLD),
            Font::Icon => (true, 15.0, DWRITE_FONT_WEIGHT_NORMAL),
            Font::IconSmall => (true, 11.0, DWRITE_FONT_WEIGHT_NORMAL),
            Font::IconLarge => (true, 26.0, DWRITE_FONT_WEIGHT_NORMAL),
        };
        let fam = if icon { &s.icon_family } else { &s.ui_family };
        unsafe {
            let tf = s
                .dw
                .CreateTextFormat(
                    PCWSTR(fam.as_ptr()),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    windows::core::w!("it-it"),
                )
                .expect("CreateTextFormat");
            let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let ell = s.dw.CreateEllipsisTrimmingSign(&tf).expect("ellipsis");
            let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            let _ = tf.SetTrimming(&trim, &ell);
            s.formats.insert(font, (tf.clone(), ell.clone()));
            (tf, ell)
        }
    })
}

/// Larghezza del testo in DIP.
pub fn measure(text: &str, font: Font) -> f32 {
    let (tf, _) = format(font);
    let w: Vec<u16> = text.encode_utf16().collect();
    with_shared(|s| unsafe {
        match s.dw.CreateTextLayout(&w, &tf, 10000.0, 100.0) {
            Ok(l) => {
                let mut m = DWRITE_TEXT_METRICS::default();
                let _ = l.GetMetrics(&mut m);
                m.widthIncludingTrailingWhitespace
            }
            Err(_) => 0.0,
        }
    })
}

fn color(c: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((c >> 16) & 0xFF) as f32 / 255.0,
        g: ((c >> 8) & 0xFF) as f32 / 255.0,
        b: (c & 0xFF) as f32 / 255.0,
        a,
    }
}

/// Bitmap in memoria video riusata tra i fotogrammi (vedi `Painter::frame`).
#[derive(Default)]
pub struct FrameCache {
    bmp: Option<ID2D1Bitmap>,
    w: u32,
    h: u32,
    /// Render target a cui appartiene la bitmap (se cambia, va ricreata).
    rt: usize,
}

/// Superficie di disegno legata a una finestra.
pub struct Canvas {
    hwnd: HWND,
    /// Presentazione senza attendere la sincronizzazione verticale (schermo VNC).
    immediate: bool,
    rt: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
}

impl Canvas {
    pub fn new(hwnd: HWND) -> Canvas {
        Canvas { hwnd, immediate: false, rt: None, brush: None }
    }

    /// Come `new`, ma `EndDraw` non aspetta la sincronizzazione verticale (DWM compone comunque
    /// la finestra senza strappi): per contenuti che cambiano di continuo.
    pub fn new_immediate(hwnd: HWND) -> Canvas {
        Canvas { hwnd, immediate: true, rt: None, brush: None }
    }

    /// Carica in memoria video l'immagine `px` (BGRX, w x h): intera se la bitmap è da
    /// (ri)creare, altrimenti solo la zona `dirty`. Va chiamata prima di `draw`, così chi
    /// possiede `px` lo può liberare subito; poi si disegna con `Painter::frame`.
    pub fn upload_frame(&mut self, cache: &mut FrameCache, size: (u32, u32), dpi: u32, px: &[u8], w: u32, h: u32, dirty: Option<(u32, u32, u32, u32)>) {
        if w == 0 || h == 0 || px.len() < (w * h * 4) as usize {
            return;
        }
        self.ensure(size.0.max(1), size.1.max(1), dpi);
        let Some(rt) = &self.rt else { return };
        let rt_id = rt.as_raw() as usize;
        unsafe {
            if cache.bmp.is_none() || cache.w != w || cache.h != h || cache.rt != rt_id {
                let props = D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                    dpiX: 96.0,
                    dpiY: 96.0,
                };
                cache.bmp = rt.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(px.as_ptr() as *const _), w * 4, &props).ok();
                cache.w = w;
                cache.h = h;
                cache.rt = rt_id;
            } else if let (Some(b), Some((x0, y0, x1, y1))) = (&cache.bmp, dirty) {
                let (x1, y1) = (x1.min(w), y1.min(h));
                if x0 < x1 && y0 < y1 {
                    let r = D2D_RECT_U { left: x0, top: y0, right: x1, bottom: y1 };
                    let start = ((y0 * w + x0) * 4) as usize;
                    let _ = b.CopyFromMemory(Some(&r), px[start..].as_ptr() as *const _, w * 4);
                }
            }
        }
    }

    fn ensure(&mut self, w: u32, h: u32, dpi: u32) {
        if self.rt.is_none() {
            with_shared(|s| unsafe {
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_UNKNOWN, alphaMode: D2D1_ALPHA_MODE_UNKNOWN },
                    dpiX: 0.0,
                    dpiY: 0.0,
                    usage: D2D1_RENDER_TARGET_USAGE_NONE,
                    minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
                };
                let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd: self.hwnd,
                    pixelSize: D2D_SIZE_U { width: w, height: h },
                    presentOptions: if self.immediate { D2D1_PRESENT_OPTIONS_IMMEDIATELY } else { D2D1_PRESENT_OPTIONS_NONE },
                };
                if let Ok(rt) = s.d2d.CreateHwndRenderTarget(&props, &hp) {
                    let _ = rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
                    self.brush = rt.CreateSolidColorBrush(&color(0, 1.0), None).ok();
                    self.rt = Some(rt);
                }
            });
        }
        if let Some(rt) = &self.rt {
            unsafe {
                let sz = rt.GetPixelSize();
                if sz.width != w || sz.height != h {
                    let _ = rt.Resize(&D2D_SIZE_U { width: w, height: h });
                }
                rt.SetDpi(dpi as f32, dpi as f32);
            }
        }
    }

    /// Esegue un frame di disegno.
    pub fn draw(&mut self, w: u32, h: u32, dpi: u32, f: impl FnOnce(&Painter)) {
        self.ensure(w.max(1), h.max(1), dpi);
        let (Some(rt), Some(brush)) = (self.rt.clone(), self.brush.clone()) else { return };
        unsafe {
            rt.BeginDraw();
            let p = Painter { rt: rt.clone().cast().unwrap(), brush };
            f(&p);
            if rt.EndDraw(None, None).is_err() {
                // D2DERR_RECREATE_TARGET: device perso, si ricrea al prossimo frame.
                self.rt = None;
                self.brush = None;
            }
        }
    }
}

pub struct Painter {
    rt: ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
}

impl Painter {
    fn b(&self, c: u32, a: f32) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&color(c, a)) };
        &self.brush
    }

    pub fn clear(&self, c: u32) {
        unsafe { self.rt.Clear(Some(&color(c, 1.0))) };
    }

    pub fn fill(&self, r: R, c: u32) {
        self.fill_a(r, c, 1.0);
    }

    pub fn fill_a(&self, r: R, c: u32, a: f32) {
        unsafe { self.rt.FillRectangle(&r.d2d(), self.b(c, a)) };
    }

    pub fn round(&self, r: R, radius: f32, c: u32) {
        self.round_a(r, radius, c, 1.0);
    }

    pub fn round_a(&self, r: R, radius: f32, c: u32, a: f32) {
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        unsafe { self.rt.FillRoundedRectangle(&rr, self.b(c, a)) };
    }

    pub fn round_stroke(&self, r: R, radius: f32, c: u32, width: f32) {
        let r = r.inset(width / 2.0, width / 2.0);
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        unsafe { self.rt.DrawRoundedRectangle(&rr, self.b(c, 1.0), width, None) };
    }

    pub fn circle(&self, cx: f32, cy: f32, radius: f32, c: u32) {
        let e = D2D1_ELLIPSE { point: Vector2 { X: cx, Y: cy }, radiusX: radius, radiusY: radius };
        unsafe { self.rt.FillEllipse(&e, self.b(c, 1.0)) };
    }

    pub fn hline(&self, x0: f32, x1: f32, y: f32, c: u32) {
        unsafe {
            self.rt.DrawLine(Vector2 { X: x0, Y: y + 0.5 }, Vector2 { X: x1, Y: y + 0.5 }, self.b(c, 1.0), 1.0, None);
        }
    }

    pub fn vline(&self, x: f32, y0: f32, y1: f32, c: u32) {
        unsafe {
            self.rt.DrawLine(Vector2 { X: x + 0.5, Y: y0 }, Vector2 { X: x + 0.5, Y: y1 }, self.b(c, 1.0), 1.0, None);
        }
    }

    pub fn text(&self, s: &str, r: R, font: Font, c: u32, align: Align) {
        if s.is_empty() || r.w <= 0.0 {
            return;
        }
        let (tf, _) = format(font);
        let w: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let _ = tf.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            self.rt.DrawText(&w, &tf, &r.d2d(), self.b(c, 1.0), D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    /// Testo su più righe (a capo automatico), allineato in alto.
    pub fn paragraph(&self, s: &str, r: R, c: u32) {
        let w: Vec<u16> = s.encode_utf16().collect();
        with_shared(|sh| unsafe {
            let fam = sh.ui_family.clone();
            if let Ok(tf) = sh.dw.CreateTextFormat(
                PCWSTR(fam.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                13.0,
                windows::core::w!("it-it"),
            ) {
                let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
                let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                self.rt.DrawText(&w, &tf, &r.d2d(), self.b(c, 1.0), D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
            }
        });
    }

    /// Testo su una riga in un font qualsiasi (anteprima del terminale), con origine in alto
    /// a sinistra; restituisce la larghezza disegnata.
    pub fn text_font(&self, s: &str, x: f32, y: f32, family: &str, size: f32, bold: bool, c: u32) -> f32 {
        let w: Vec<u16> = s.encode_utf16().collect();
        let fam: Vec<u16> = family.encode_utf16().chain(std::iter::once(0)).collect();
        with_shared(|sh| unsafe {
            let weight = if bold { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
            let Ok(tf) = sh.dw.CreateTextFormat(PCWSTR(fam.as_ptr()), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, windows::core::w!("it-it")) else {
                return 0.0;
            };
            let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let Ok(layout) = sh.dw.CreateTextLayout(&w, &tf, 10000.0, size * 2.0) else { return 0.0 };
            self.rt.DrawTextLayout(Vector2 { X: x, Y: y }, &layout, self.b(c, 1.0), D2D1_DRAW_TEXT_OPTIONS_CLIP);
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut m);
            m.widthIncludingTrailingWhitespace
        })
    }

    /// Disegna in `dest` l'immagine caricata con `Canvas::upload_frame` (filtro cubico di qualità
    /// se disponibile): l'immagine intera ogni volta, quindi niente bordi tra zone aggiornate
    /// separatamente e niente sfarfallio.
    pub fn frame(&self, cache: &FrameCache, dest: R) {
        let Some(b) = &cache.bmp else { return };
        if cache.rt != self.rt.as_raw() as usize {
            return;
        }
        unsafe {
            match self.rt.cast::<ID2D1DeviceContext>() {
                Ok(dc) => dc.DrawBitmap(b, Some(&dest.d2d()), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None),
                Err(_) => self.rt.DrawBitmap(b, Some(&dest.d2d()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None),
            }
        }
    }

    /// Immagine BGRA (miniature delle sessioni) scalata nel rettangolo.
    pub fn bitmap(&self, t: &crate::thumb::Thumb, dest: R) {
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        unsafe {
            if let Ok(b) = self.rt.CreateBitmap(D2D_SIZE_U { width: t.w, height: t.h }, Some(t.px.as_ptr() as *const _), t.w * 4, &props) {
                self.rt.DrawBitmap(&b, Some(&dest.d2d()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            }
        }
    }

    /// Logo di Omnix (immagine generata da assets/make_logo.py) nel rettangolo quadrato `r`.
    pub fn logo(&self, r: R) {
        static L64: &[u8] = include_bytes!("../assets/logo64.bgra");
        static L128: &[u8] = include_bytes!("../assets/logo128.bgra");
        static L256: &[u8] = include_bytes!("../assets/logo256.bgra");
        // Sorgente un po' più grande della dimensione mostrata (anche a 150% di scala).
        let need = r.w * 1.5;
        let (px, s) = if need <= 64.0 { (L64, 64) } else if need <= 128.0 { (L128, 128) } else { (L256, 256) };
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        unsafe {
            if let Ok(b) = self.rt.CreateBitmap(D2D_SIZE_U { width: s, height: s }, Some(px.as_ptr() as *const _), s * 4, &props) {
                self.rt.DrawBitmap(&b, Some(&r.d2d()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            }
        }
    }

    /// Glifo dell'icon font (Segoe Fluent Icons / MDL2) centrato nel rettangolo.
    pub fn icon(&self, glyph: char, r: R, font: Font, c: u32) {
        if glyph == glyph::VMWARE {
            self.vmware(r, font, c, 3);
            return;
        }
        if glyph == glyph::ESXI {
            self.vmware(r, font, c, 2);
            return;
        }
        if glyph == glyph::PROXMOX {
            self.proxmox(r, font, c);
            return;
        }
        if glyph == glyph::ONEPASSWORD {
            self.onepassword(r, font, c);
            return;
        }
        self.text(&glyph.to_string(), r, font, c, Align::Center);
    }

    /// Simbolo VMware (non c'è nei font di icone): `n` quadrati intrecciati in diagonale (tre
    /// per vCenter, due per un host ESXi), grande come un glifo del font `font` e centrato in `r`.
    fn vmware(&self, r: R, font: Font, c: u32, n: usize) {
        let s: f32 = match font {
            Font::IconSmall => 12.0,
            Font::IconLarge => 28.0,
            _ => 16.0,
        };
        let s = s.min(r.w).min(r.h);
        let (x0, y0) = (r.x + (r.w - s) / 2.0, r.y + (r.h - s) / 2.0);
        let side = if n == 2 { s * 0.68 } else { s * 0.62 };
        let step = (s - side) / (n.max(2) - 1) as f32;
        let width = (s * 0.1).max(1.2);
        for i in 0..n {
            let off = step * i as f32;
            let q = R::new(x0 + off, y0 + off, side, side);
            self.round_stroke(q, s * 0.08, c, width);
        }
    }

    /// Simbolo Proxmox (non c'è nei font di icone): una X tra due punte di freccia, sopra e sotto.
    fn proxmox(&self, r: R, font: Font, c: u32) {
        let s: f32 = match font {
            Font::IconSmall => 12.0,
            Font::IconLarge => 28.0,
            _ => 16.0,
        };
        let s = s.min(r.w).min(r.h);
        let (x0, y0) = (r.x + (r.w - s) / 2.0, r.y + (r.h - s) / 2.0);
        let width = (s * 0.13).max(1.3);
        let line = |a: (f32, f32), b: (f32, f32)| unsafe {
            let at = |p: (f32, f32)| Vector2 { X: x0 + p.0 * s, Y: y0 + p.1 * s };
            self.rt.DrawLine(at(a), at(b), self.b(c, 1.0), width, None);
        };
        line((0.05, 0.12), (0.95, 0.88));
        line((0.95, 0.12), (0.05, 0.88));
        for (edge, tip) in [(0.05, 0.3), (0.95, 0.7)] {
            line((0.28, edge), (0.5, tip));
            line((0.72, edge), (0.5, tip));
        }
    }

    /// Simbolo 1Password (non c'è nei font di icone): anello con la barra verticale al centro.
    fn onepassword(&self, r: R, font: Font, c: u32) {
        let s: f32 = match font {
            Font::IconSmall => 12.0,
            Font::IconLarge => 28.0,
            _ => 16.0,
        };
        let s = s.min(r.w).min(r.h);
        let (x0, y0) = (r.x + (r.w - s) / 2.0, r.y + (r.h - s) / 2.0);
        let width = (s * 0.11).max(1.2);
        let inset = width / 2.0;
        self.round_stroke(R::new(x0 + inset, y0 + inset, s - width, s - width), (s - width) / 2.0, c, width);
        let bw = (s * 0.17).max(2.0);
        self.round(R::new(x0 + (s - bw) / 2.0, y0 + s * 0.25, bw, s * 0.5), bw / 2.0, c);
    }

    /// Disegna `f` spostato di (dx, dy) (es. un pannello che scorre dentro).
    pub fn translate<T>(&self, dx: f32, dy: f32, f: impl FnOnce() -> T) -> T {
        let mut old = Matrix3x2::default();
        unsafe {
            self.rt.GetTransform(&mut old);
            let mut t = old;
            t.M31 += dx;
            t.M32 += dy;
            self.rt.SetTransform(&t);
        }
        let out = f();
        unsafe { self.rt.SetTransform(&old) };
        out
    }

    pub fn clip<T>(&self, r: R, f: impl FnOnce() -> T) -> T {
        unsafe { self.rt.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_ALIASED) };
        let out = f();
        unsafe { self.rt.PopAxisAlignedClip() };
        out
    }
}

/// Glifi Segoe Fluent Icons / MDL2 Assets.
pub mod glyph {
    /// Simbolo VMware, disegnato a mano da `Painter::icon` (carattere privato, fuori dai font).
    pub const VMWARE: char = '\u{F0E01}';
    /// Simbolo 1Password, disegnato a mano da `Painter::icon`.
    pub const ONEPASSWORD: char = '\u{F0E02}';
    /// Simbolo VMware ESXi (due quadrati invece di tre), disegnato a mano da `Painter::icon`.
    pub const ESXI: char = '\u{F0E03}';
    /// Simbolo Proxmox, disegnato a mano da `Painter::icon`.
    pub const PROXMOX: char = '\u{F0E04}';
    pub const MONITOR: char = '\u{E7F4}';
    /// VNC (schermo remoto condiviso).
    pub const VNC: char = '\u{E8AF}';
    pub const TERMINAL: char = '\u{E756}';
    /// Terminale locale ("Code": </>).
    pub const LOCAL_TERM: char = '\u{E943}';
    pub const FOLDER: char = '\u{E8B7}';
    pub const FOLDER_OPEN: char = '\u{E838}';
    pub const CHEVRON_DOWN: char = '\u{E96E}';
    pub const CHEVRON_RIGHT: char = '\u{E970}';
    pub const SEARCH: char = '\u{E721}';
    pub const OPEN_PANE: char = '\u{E8A0}';
    pub const SORT_UP: char = '\u{E70E}';
    pub const SORT_DOWN: char = '\u{E70D}';
    pub const GRID: char = '\u{F0E2}';
    pub const HISTORY: char = '\u{E81C}';
    pub const LIST: char = '\u{E8FD}';
    pub const CLOSE_PANE: char = '\u{E89F}';
    pub const ADD: char = '\u{E710}';
    pub const SETTINGS: char = '\u{E713}';
    pub const CLOSE: char = '\u{E8BB}';
    pub const REFRESH: char = '\u{E72C}';
    pub const NOTE: char = '\u{E70B}';
    pub const HOME: char = '\u{E80F}';
    pub const PLAY: char = '\u{E768}';
    pub const EDIT: char = '\u{E70F}';
    pub const OPEN_EXTERNAL: char = '\u{E8A7}';
    pub const KEY: char = '\u{E8D7}';
    pub const PERSON: char = '\u{E77B}';
    /// Fulmine: credenziale automatica (regole).
    pub const AUTO: char = '\u{E945}';
    pub const LINK: char = '\u{E71B}';
    /// Lucchetto: vault 1Password.
    pub const LOCK: char = '\u{E72E}';
    pub const GLOBE: char = '\u{E774}';
    pub const IMPORT: char = '\u{E8B5}';
    pub const DOWNLOAD: char = '\u{E896}';
    pub const UPLOAD: char = '\u{E898}';
    pub const UP: char = '\u{E74A}';
    pub const DOCUMENT: char = '\u{E8A5}';
    pub const NEW_FOLDER: char = '\u{E8F4}';
    /// Trasferisci file: due frecce opposte.
    pub const TRANSFER: char = '\u{E8AB}';
    pub const CALENDAR: char = '\u{E787}';
    pub const CHECK: char = '\u{E73E}';
    pub const WARNING: char = '\u{E7BA}';
    pub const INFO: char = '\u{E946}';
    pub const QUESTION: char = '\u{E897}';
    pub const ERROR: char = '\u{E783}';
    pub const COPY: char = '\u{E8C8}';
    pub const DELETE: char = '\u{E74D}';
    pub const STAR: char = '\u{E734}';
    pub const UNSTAR: char = '\u{E8D9}';
    pub const PALETTE: char = '\u{E790}';
    pub const PICTURE: char = '\u{E8B9}';
    pub const NETWORK: char = '\u{E839}';
    pub const CLOUD: char = '\u{E753}';
    pub const SYNC: char = '\u{E895}';
    pub const FILTER: char = '\u{E71C}';
    pub const FULLSCREEN: char = '\u{E740}';
    pub const NEW_WINDOW: char = '\u{E78B}';
    pub const EXIT: char = '\u{E7E8}';
    pub const PIN: char = '\u{E718}';
    pub const UNPIN: char = '\u{E77A}';
}

/// Altezza di un paragrafo (a capo automatico) con il font Body alla larghezza data.
pub fn measure_paragraph(text: &str, width: f32) -> f32 {
    let w: Vec<u16> = text.encode_utf16().collect();
    with_shared(|sh| unsafe {
        let fam = sh.ui_family.clone();
        let Ok(tf) = sh.dw.CreateTextFormat(
            PCWSTR(fam.as_ptr()),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            13.0,
            windows::core::w!("it-it"),
        ) else {
            return 20.0;
        };
        let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
        match sh.dw.CreateTextLayout(&w, &tf, width.max(10.0), 10000.0) {
            Ok(l) => {
                let mut m = DWRITE_TEXT_METRICS::default();
                let _ = l.GetMetrics(&mut m);
                m.height
            }
            Err(_) => 20.0,
        }
    })
}
