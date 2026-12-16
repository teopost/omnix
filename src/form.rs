//! Finestre di dialogo modali disegnate con Direct2D, nello stesso stile della finestra
//! principale. Solo l'inserimento testo usa controlli EDIT nativi (senza bordo, dentro un
//! riquadro disegnato); pulsanti, checkbox, combo, elenchi e titoli sono disegnati a mano.
//!
//! L'API è a "righe" (row_edit, row_combo, …) e le notifiche arrivano alla callback con gli
//! stessi codici dei controlli Win32 (BN_CLICKED, CBN_SELCHANGE, LBN_DBLCLK, EN_CHANGE).

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{glyph, measure_paragraph, Align, Canvas, Font, Painter, R};
use crate::menu;
use crate::theme::{self, cref, pal, ControlKind};
use crate::util::*;

pub const IDOK_: i32 = 1;
pub const IDCANCEL_: i32 = 2;
const BN_CLICKED_: u32 = 0;
const SEL_CHANGE: u32 = 1; // CBN_SELCHANGE / LBN_SELCHANGE
const LBN_DBLCLK_: u32 = 2;

const MARGIN: f32 = 22.0;
const FIELD_H: f32 = 32.0;
const ROW: f32 = 40.0;
const LIST_ROW: f32 = 30.0;

const CLASS: PCWSTR = windows::core::w!("OmnixForm");

pub fn register_class() {
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap().into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            lpszClassName: CLASS,
            style: CS_DBLCLKS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

enum Kind {
    Label(String),
    Note(String),
    Section(String),
    Paragraph(String),
    Icon(char, u32),
    Text { hwnd: HWND, multiline: bool },
    /// `icons`: per voce un glifo e/o un colore (pallino, o colore del glifo), nel menu e nel
    /// campo chiuso: vedi `set_combo_icons` / `set_combo_swatches`. `seps`: separatori nel menu
    /// dopo queste voci, vedi `set_combo_separators`.
    Combo { items: Vec<String>, sel: Cell<usize>, edit: HWND, icons: RefCell<Vec<(Option<char>, Option<u32>)>>, seps: RefCell<Vec<usize>> },
    Check { text: String, checked: Cell<bool> },
    Button { text: String, primary: bool },
    /// Schede in stile "pivot" Fluent; ogni scheda mostra un gruppo di widget.
    Tabs { labels: Vec<String>, sel: Cell<usize>, pages: RefCell<Vec<usize>> },
    List { items: RefCell<Vec<String>>, sel: Cell<Option<usize>>, scroll: Cell<f32> },
    /// Area disegnata dal chiamante (es. anteprima).
    Custom(RefCell<Box<dyn Fn(&Painter, R)>>),
}

struct Widget {
    id: i32,
    kind: Kind,
    r: R,
    visible: Cell<bool>,
    enabled: Cell<bool>,
    /// Gruppi (annidati) a cui appartiene: è visibile solo se lo sono tutti.
    groups: Vec<usize>,
    /// Pulsanti in fondo: restano fermi quando il contenuto scorre.
    fixed: bool,
}

impl Widget {
    fn interactive(&self) -> bool {
        matches!(self.kind, Kind::Text { .. } | Kind::Combo { .. } | Kind::Check { .. } | Kind::Button { .. } | Kind::List { .. } | Kind::Tabs { .. })
    }
    fn focusable(&self) -> bool {
        self.visible.get() && self.enabled.get() && self.interactive()
    }
    /// Controllo EDIT nativo associato (casella di testo o combo modificabile).
    fn edit(&self) -> Option<HWND> {
        match &self.kind {
            Kind::Text { hwnd, .. } => Some(*hwnd),
            Kind::Combo { edit, .. } if !edit.is_invalid() => Some(*edit),
            _ => None,
        }
    }
}

pub struct Form {
    pub hwnd: HWND,
    pub dpi: u32,
    font: HFONT,
    input_bg: HBRUSH,
    /// Sfondo dei campi disattivati (come il riquadro disegnato, velato).
    disabled_bg: HBRUSH,
    canvas: RefCell<Canvas>,
    widgets: Vec<Widget>,
    hover: Cell<Option<usize>>,
    mouse: Cell<(f32, f32)>,
    pressed: Cell<Option<usize>>,
    focus: Cell<Option<usize>>,
    groups: Vec<Vec<usize>>,
    group_vis: Vec<Cell<bool>>,
    /// Ordinate (layout) di inizio e fine di ogni gruppo.
    group_span: Vec<(f32, f32)>,
    /// Gruppi "richiudibili": nascosti non occupano spazio (ciò che segue sale).
    group_collapse: Vec<bool>,
    /// Larghezza passata a `fit_height`, per riadattare l'altezza quando cambia il contenuto.
    fit_w: Cell<i32>,
    group_stack: Vec<usize>,
    // Stato condiviso tra il ciclo modale e la window procedure: in Cell, così il
    // compilatore non può presumere che non cambi durante DispatchMessage.
    result: Cell<i32>,
    done: Cell<bool>,
    on_command: RefCell<Option<Box<dyn FnMut(&Form, i32, u32)>>>,
    y: f32,
    width: f32,
    label_w: f32,
    /// Ordinata (layout) da cui iniziano i pulsanti in fondo.
    footer_from: Option<f32>,
    /// Scorrimento corrente e massimo del contenuto (DIP); 0 = la finestra contiene tutto.
    scroll: Cell<f32>,
    max_scroll: Cell<f32>,
    /// Finestra ridimensionabile: indice del widget che si allarga con la finestra (vedi
    /// [`Form::set_resizable`]).
    stretch: Option<usize>,
    /// Spazio in più rispetto alla dimensione iniziale (larghezza, altezza; DIP).
    extra: Cell<(f32, f32)>,
    /// Altezza dell'area client data da `fit_height` e dimensione minima della finestra (px).
    base_h: Cell<f32>,
    min_track: Cell<(i32, i32)>,
}

impl Form {
    /// Crea la finestra (nascosta). `w`/`h` in DIP.
    pub fn new(owner: HWND, title: &str, w_: i32, h_: i32) -> Box<Form> {
        let dpi = if owner.is_invalid() { 96 } else { dpi_of(owner) };
        let mut f = Box::new(Form {
            hwnd: HWND::default(),
            dpi,
            font: HFONT::default(),
            input_bg: unsafe { CreateSolidBrush(cref(pal().input)) },
            disabled_bg: unsafe { CreateSolidBrush(cref(mix(pal().input, pal().content, 0.5))) },
            canvas: RefCell::new(Canvas::new(HWND::default())),
            widgets: Vec::new(),
            hover: Cell::new(None),
            mouse: Cell::new((0.0, 0.0)),
            pressed: Cell::new(None),
            focus: Cell::new(None),
            groups: Vec::new(),
            group_vis: Vec::new(),
            group_span: Vec::new(),
            group_collapse: Vec::new(),
            fit_w: Cell::new(0),
            group_stack: Vec::new(),
            result: Cell::new(IDCANCEL_),
            done: Cell::new(false),
            on_command: RefCell::new(None),
            y: 18.0,
            width: w_ as f32,
            label_w: 132.0,
            footer_from: None,
            scroll: Cell::new(0.0),
            max_scroll: Cell::new(0.0),
            stretch: None,
            extra: Cell::new((0.0, 0.0)),
            base_h: Cell::new(0.0),
            min_track: Cell::new((0, 0)),
        });
        unsafe {
            let face = w("Segoe UI Variable Text");
            f.font = CreateFontW(
                -(13 * dpi as i32 / 96),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_TT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                face.pcwstr(),
            );
            let t = w(title);
            let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
            let ex = WS_EX_DLGMODALFRAME | WS_EX_CONTROLPARENT;
            let mut rc = RECT { left: 0, top: 0, right: f.px(w_ as f32), bottom: f.px(h_ as f32) };
            let _ = windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi(&mut rc, style, false, ex, dpi);
            let (ww, wh) = (rc.right - rc.left, rc.bottom - rc.top);
            let mut orc = RECT::default();
            if owner.is_invalid() {
                orc = RECT { left: 0, top: 0, right: GetSystemMetrics(SM_CXSCREEN), bottom: GetSystemMetrics(SM_CYSCREEN) };
            } else {
                let _ = GetWindowRect(owner, &mut orc);
            }
            let x = orc.left + ((orc.right - orc.left) - ww) / 2;
            let y = orc.top + ((orc.bottom - orc.top) - wh) / 3;
            f.hwnd = CreateWindowExW(
                ex,
                CLASS,
                t.pcwstr(),
                style,
                x,
                y,
                ww,
                wh,
                if owner.is_invalid() { None } else { Some(owner) },
                None,
                Some(GetModuleHandleW(None).unwrap().into()),
                Some(&mut *f as *mut Form as *const c_void),
            )
            .unwrap_or_default();
            *f.canvas.borrow_mut() = Canvas::new(f.hwnd);
            theme::style_window(f.hwnd);
        }
        f
    }

    fn px(&self, v: f32) -> i32 {
        (v * self.dpi as f32 / 96.0).round() as i32
    }

    fn dip(&self, v: i32) -> f32 {
        v as f32 * 96.0 / self.dpi as f32
    }

    fn field_x(&self) -> f32 {
        MARGIN + self.label_w
    }

    fn field_w(&self) -> f32 {
        self.width - self.field_x() - MARGIN
    }

    fn push(&mut self, id: i32, kind: Kind, r: R) -> usize {
        let i = self.widgets.len();
        for &g in &self.group_stack {
            self.groups[g].push(i);
        }
        let fixed = self.footer_from.is_some();
        self.widgets.push(Widget { id, kind, r, visible: Cell::new(true), enabled: Cell::new(true), groups: self.group_stack.clone(), fixed });
        i
    }

    fn create_edit(&self, id: i32, value: &str, style: u32) -> HWND {
        let t = w(value);
        unsafe {
            let h = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                windows::core::w!("EDIT"),
                t.pcwstr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(style),
                0,
                0,
                10,
                10,
                Some(self.hwnd),
                Some(HMENU(id as isize as *mut c_void)),
                Some(GetModuleHandleW(None).unwrap().into()),
                None,
            )
            .unwrap_or_default();
            send(h, WM_SETFONT, self.font.0 as usize, 1);
            theme::style_control(h, ControlKind::Edit);
            h
        }
    }

    /// Rettangolo del controllo EDIT dentro il riquadro disegnato `r`.
    fn edit_rect(r: R, multiline: bool, right_pad: f32) -> R {
        if multiline {
            R::new(r.x + 10.0, r.y + 7.0, r.w - 14.0 - right_pad, r.h - 12.0)
        } else {
            R::new(r.x + 10.0, r.y + (r.h - 19.0) / 2.0, r.w - 20.0 - right_pad, 19.0)
        }
    }

    /// Posiziona il controllo EDIT dentro il riquadro disegnato.
    fn place_edit(&self, h: HWND, r: R, multiline: bool, right_pad: f32) {
        let e = Self::edit_rect(r, multiline, right_pad);
        unsafe {
            let _ = MoveWindow(h, self.px(e.x), self.px(e.y), self.px(e.w), self.px(e.h), false);
        }
    }

    // -------------------------------------------------------------- scorrimento

    /// Spostamento verticale dei pulsanti in fondo quando la finestra è più bassa del contenuto.
    fn shift(&self) -> f32 {
        self.max_scroll.get()
    }

    /// Altezza visibile dell'area che scorre (sopra i pulsanti in fondo).
    fn content_h(&self) -> f32 {
        match self.footer_from {
            Some(f) if self.max_scroll.get() > 0.0 => f - self.collapsed_above(f) - self.shift(),
            _ => f32::MAX,
        }
    }

    /// Rettangolo del widget in coordinate della finestra (tiene conto dello scorrimento).
    fn vr(&self, wd: &Widget) -> R {
        let dy = self.collapsed_above(wd.r.y) + if wd.fixed { self.shift() } else { self.scroll.get() };
        let mut r = R::new(wd.r.x, wd.r.y - dy, wd.r.w, wd.r.h);
        if let Some(si) = self.stretch {
            let (ew, eh) = self.extra.get();
            let s = &self.widgets[si];
            if std::ptr::eq(s, wd) {
                r.w += ew;
                r.h += eh;
            } else if wd.r.y >= s.r.bottom() {
                // Sotto il widget che si allunga: scende; i pulsanti in fondo seguono anche il
                // bordo destro.
                r.y += eh;
                if wd.fixed {
                    r.x += ew;
                }
            }
        }
        r
    }

    /// Il widget è (almeno in parte) nell'area visibile?
    fn in_view(&self, wd: &Widget) -> bool {
        if wd.fixed {
            return true;
        }
        let r = self.vr(wd);
        r.bottom() > 0.0 && r.y < self.content_h()
    }

    fn set_scroll(&self, v: f32) {
        let v = v.clamp(0.0, self.max_scroll.get()).round();
        if v != self.scroll.get() {
            self.scroll.set(v);
            self.sync_edits();
            self.invalidate();
        }
    }

    /// Scorre quanto basta per mostrare il widget `i` (es. raggiunto con Tab).
    fn ensure_visible(&self, i: usize) {
        let wd = &self.widgets[i];
        if wd.fixed || self.max_scroll.get() <= 0.0 {
            return;
        }
        let off = self.collapsed_above(wd.r.y);
        let (top, bottom) = (wd.r.y - off - 8.0, wd.r.bottom() - off + 8.0);
        let view = self.content_h();
        if top < self.scroll.get() {
            self.set_scroll(top);
        } else if bottom > self.scroll.get() + view {
            self.set_scroll(bottom - view);
        }
    }

    /// Posizione, visibilità e ritaglio dei controlli EDIT nativi (seguono lo scorrimento e
    /// non devono sovrapporsi ai pulsanti in fondo).
    fn sync_edits(&self) {
        let limit = self.content_h();
        for wd in &self.widgets {
            let Some(h) = wd.edit() else { continue };
            let (multiline, pad) = match &wd.kind {
                Kind::Text { multiline, .. } => (*multiline, 0.0),
                _ => (false, 26.0),
            };
            let e = Self::edit_rect(self.vr(wd), multiline, pad);
            let show = wd.visible.get() && (wd.fixed || (e.bottom() > 0.0 && e.y < limit));
            unsafe {
                if !show {
                    let _ = ShowWindow(h, SW_HIDE);
                    continue;
                }
                let mut cur = RECT::default();
                let _ = GetWindowRect(h, &mut cur);
                let mut pt = POINT { x: cur.left, y: cur.top };
                let _ = ScreenToClient(self.hwnd, &mut pt);
                let (x, y, cw, ch) = (self.px(e.x), self.px(e.y), self.px(e.w), self.px(e.h));
                if (pt.x, pt.y, cur.right - cur.left, cur.bottom - cur.top) != (x, y, cw, ch) {
                    let _ = SetWindowPos(h, None, x, y, cw, ch, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS);
                }
                if !wd.fixed && (e.y < 0.0 || e.bottom() > limit) {
                    // In parte fuori: si ritaglia la parte visibile.
                    let top = self.px((-e.y).max(0.0));
                    let bottom = self.px((limit - e.y).min(e.h));
                    SetWindowRgn(h, Some(CreateRectRgn(0, top, cw, bottom)), true);
                } else {
                    let mut probe = RECT::default();
                    if GetWindowRgnBox(h, &mut probe) != GDI_REGION_TYPE(0) {
                        SetWindowRgn(h, None, true);
                    }
                }
                let _ = ShowWindow(h, SW_SHOWNA);
                let _ = InvalidateRect(Some(h), None, true);
            }
        }
    }

    fn label(&mut self, text: &str) {
        let r = R::new(MARGIN, self.y, self.label_w - 10.0, FIELD_H);
        self.push(-1, Kind::Label(text.to_string()), r);
    }

    /// Titolo di sezione (maiuscoletto, colore attenuato).
    pub fn section(&mut self, title: &str) {
        if self.y > 30.0 {
            self.y += 10.0;
        }
        let r = R::new(MARGIN, self.y, self.width - MARGIN * 2.0, 20.0);
        self.push(-1, Kind::Section(title.to_uppercase()), r);
        self.y += 28.0;
    }

    /// Riga di testo informativo (attenuato) nella colonna dei campi.
    pub fn note_line(&mut self, text: &str) {
        let h = measure_paragraph(text, self.field_w()).max(18.0);
        let r = R::new(self.field_x(), self.y, self.field_w(), h);
        self.push(-1, Kind::Note(text.to_string()), r);
        self.y += h + 10.0;
    }

    /// Paragrafo a tutta larghezza (con icona opzionale a sinistra).
    pub fn paragraph(&mut self, text: &str, icon: Option<(char, u32)>) {
        let x = if icon.is_some() { MARGIN + 50.0 } else { MARGIN };
        let w_ = self.width - x - MARGIN;
        let h = measure_paragraph(text, w_).max(20.0);
        if let Some((g, c)) = icon {
            self.push(-1, Kind::Icon(g, c), R::new(MARGIN, self.y - 2.0, 36.0, 36.0));
        }
        self.push(-1, Kind::Paragraph(text.to_string()), R::new(x, self.y + 6.0, w_, h + 4.0));
        self.y += h.max(30.0) + 22.0;
    }

    /// Riga "etichetta + casella di testo".
    pub fn row_edit(&mut self, label: &str, id: i32, value: &str, extra: u32) -> HWND {
        self.label(label);
        let h = self.create_edit(id, value, ES_AUTOHSCROLL as u32 | extra);
        let r = R::new(self.field_x(), self.y, self.field_w(), FIELD_H);
        self.place_edit(h, r, false, 0.0);
        self.push(id, Kind::Text { hwnd: h, multiline: false }, r);
        self.y += ROW;
        h
    }

    /// Riga con casella di testo e pulsante "…" a destra.
    pub fn row_edit_button(&mut self, label: &str, id: i32, value: &str, btn_id: i32) -> HWND {
        self.label(label);
        let h = self.create_edit(id, value, ES_AUTOHSCROLL as u32);
        let r = R::new(self.field_x(), self.y, self.field_w() - 44.0, FIELD_H);
        self.place_edit(h, r, false, 0.0);
        self.push(id, Kind::Text { hwnd: h, multiline: false }, r);
        let b = R::new(self.field_x() + self.field_w() - 38.0, self.y, 38.0, FIELD_H);
        self.push(btn_id, Kind::Button { text: "…".into(), primary: false }, b);
        self.y += ROW;
        h
    }

    pub fn row_combo(&mut self, label: &str, id: i32, items: &[&str], sel: usize, editable: bool) -> HWND {
        self.label(label);
        let r = R::new(self.field_x(), self.y, self.field_w(), FIELD_H);
        let edit = if editable {
            let h = self.create_edit(id, "", ES_AUTOHSCROLL as u32);
            self.place_edit(h, r, false, 26.0);
            h
        } else {
            HWND::default()
        };
        let items: Vec<String> = items.iter().map(|s| s.to_string()).collect();
        let sel = sel.min(items.len().saturating_sub(1));
        self.push(id, Kind::Combo { items, sel: Cell::new(sel), edit, icons: Default::default(), seps: Default::default() }, r);
        self.y += ROW;
        if editable {
            edit
        } else {
            self.hwnd
        }
    }

    /// Combo a elenco con voci date (String).
    pub fn row_combo_s(&mut self, label: &str, id: i32, items: &[String], sel: usize) -> HWND {
        let refs: Vec<&str> = items.iter().map(|s| s.as_str()).collect();
        self.row_combo(label, id, &refs, sel, false)
    }

    pub fn row_check(&mut self, text: &str, id: i32, checked: bool) -> HWND {
        let r = R::new(self.field_x(), self.y, self.field_w(), 26.0);
        self.push(id, Kind::Check { text: text.to_string(), checked: Cell::new(checked) }, r);
        self.y += 32.0;
        self.hwnd
    }

    pub fn row_multiline(&mut self, label: &str, id: i32, value: &str, lines: i32) -> HWND {
        self.label(label);
        let hgt = 19.0 * lines as f32 + 16.0;
        let h = self.create_edit(id, &value.replace('\n', "\r\n"), (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32 | WS_VSCROLL.0);
        let r = R::new(self.field_x(), self.y, self.field_w(), hgt);
        self.place_edit(h, r, true, 0.0);
        self.push(id, Kind::Text { hwnd: h, multiline: true }, r);
        self.y += hgt + 10.0;
        h
    }

    /// Testo di sola lettura su più righe a tutta larghezza (senza etichetta), con il font
    /// indicato (es. monospace per l'output di un comando; il chiamante lo distrugge dopo).
    pub fn text_block(&mut self, id: i32, value: &str, lines: i32, font: Option<HFONT>) -> HWND {
        let hgt = 17.0 * lines as f32 + 16.0;
        let style = (ES_MULTILINE | ES_AUTOVSCROLL | ES_AUTOHSCROLL | ES_READONLY) as u32 | WS_VSCROLL.0 | WS_HSCROLL.0;
        let h = self.create_edit(id, &value.replace("\r\n", "\n").replace('\n', "\r\n"), style);
        if let Some(fnt) = font {
            send(h, WM_SETFONT, fnt.0 as usize, 1);
        }
        let r = R::new(MARGIN, self.y, self.width - MARGIN * 2.0, hgt);
        self.place_edit(h, r, true, 0.0);
        self.push(id, Kind::Text { hwnd: h, multiline: true }, r);
        self.y += hgt + 10.0;
        h
    }

    /// Rende la finestra ridimensionabile (bordo e pulsante Ingrandisci): il widget `id` si
    /// allarga e si allunga con la finestra, ciò che sta sotto scende. La dimensione iniziale
    /// (quella di `fit_height`, da chiamare dopo) è anche la minima.
    pub fn set_resizable(&mut self, id: i32) {
        self.stretch = self.widgets.iter().position(|w| w.id == id);
        unsafe {
            let style = GetWindowLongW(self.hwnd, GWL_STYLE) as u32 | WS_THICKFRAME.0 | WS_MAXIMIZEBOX.0;
            SetWindowLongW(self.hwnd, GWL_STYLE, style as i32);
            let _ = SetWindowPos(self.hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
        }
    }

    /// Nuova dimensione dell'area client (finestra ridimensionabile).
    fn on_resize(&self) {
        if self.stretch.is_none() || self.base_h.get() <= 0.0 {
            return;
        }
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        if rc.right <= 0 || rc.bottom <= 0 {
            return;
        }
        let ew = (self.dip(rc.right) - self.width).max(0.0);
        let eh = (self.dip(rc.bottom) - self.base_h.get()).max(0.0);
        if (ew, eh) != self.extra.get() {
            self.extra.set((ew, eh));
            self.sync_edits();
            self.invalidate();
        }
    }

    /// Elenco a tutta larghezza.
    pub fn row_list(&mut self, id: i32, height: i32) -> HWND {
        let r = R::new(MARGIN, self.y, self.width - MARGIN * 2.0, height as f32);
        self.push(id, Kind::List { items: RefCell::new(Vec::new()), sel: Cell::new(None), scroll: Cell::new(0.0) }, r);
        self.y += height as f32 + 12.0;
        self.hwnd
    }

    /// Riga di pulsanti allineati a sinistra (larghezza in DIP per ciascuno).
    pub fn button_bar(&mut self, buttons: &[(i32, &str, i32)]) {
        let mut x = MARGIN;
        for (id, text, w_) in buttons {
            self.push(*id, Kind::Button { text: text.to_string(), primary: false }, R::new(x, self.y, *w_ as f32, FIELD_H));
            x += *w_ as f32 + 8.0;
        }
        self.y += ROW + 2.0;
    }

    /// Pulsante piccolo a sinistra con una nota attenuata accanto (es. "+ Aggiungi condizione").
    pub fn row_button_note(&mut self, id: i32, text: &str, bw: f32, note: &str) {
        let h = 28.0;
        self.push(id, Kind::Button { text: text.to_string(), primary: false }, R::new(MARGIN, self.y, bw, h));
        let nx = MARGIN + bw + 16.0;
        let nw = self.width - nx - MARGIN;
        let nh = measure_paragraph(note, nw).max(18.0);
        self.push(-1, Kind::Note(note.to_string()), R::new(nx, self.y + ((h - nh) / 2.0).max(0.0), nw, nh));
        self.y += h.max(nh) + 12.0;
    }

    /// Riga a tutta larghezza "combo + combo + casella di testo + pulsante …"
    /// (es. condizione di una regola: campo, operatore, valore).
    #[allow(clippy::too_many_arguments)]
    pub fn row_cond(&mut self, a_id: i32, a_items: &[String], a_sel: usize, b_id: i32, b_items: &[String], b_sel: usize, edit_id: i32, value: &str, btn_id: i32) -> HWND {
        let (aw, bw, gap, btn) = (200.0, 140.0, 8.0, 38.0);
        let x = MARGIN;
        let total = self.width - MARGIN * 2.0;
        let ar = R::new(x, self.y, aw, FIELD_H);
        self.push(a_id, Kind::Combo { items: a_items.to_vec(), sel: Cell::new(a_sel.min(a_items.len().saturating_sub(1))), edit: HWND::default(), icons: Default::default(), seps: Default::default() }, ar);
        let br = R::new(x + aw + gap, self.y, bw, FIELD_H);
        self.push(b_id, Kind::Combo { items: b_items.to_vec(), sel: Cell::new(b_sel.min(b_items.len().saturating_sub(1))), edit: HWND::default(), icons: Default::default(), seps: Default::default() }, br);
        let ex = x + aw + bw + gap * 2.0;
        let er = R::new(ex, self.y, total - (ex - x) - btn - 6.0, FIELD_H);
        let h = self.create_edit(edit_id, value, ES_AUTOHSCROLL as u32);
        self.place_edit(h, er, false, 0.0);
        self.push(edit_id, Kind::Text { hwnd: h, multiline: false }, er);
        self.push(btn_id, Kind::Button { text: "…".into(), primary: false }, R::new(x + total - btn, self.y, btn, FIELD_H));
        self.y += ROW;
        h
    }

    /// Pulsanti OK/Annulla in basso a destra.
    pub fn buttons(&mut self, ok_text: &str, total_w: i32) {
        self.footer_from.get_or_insert(self.y);
        self.y += 12.0;
        let w_ = total_w as f32;
        self.push(IDOK_, Kind::Button { text: ok_text.into(), primary: true }, R::new(w_ - MARGIN - 100.0 - 10.0 - 110.0, self.y, 110.0, FIELD_H + 2.0));
        self.push(IDCANCEL_, Kind::Button { text: t!("Annulla", "Cancel").into(), primary: false }, R::new(w_ - MARGIN - 100.0, self.y, 100.0, FIELD_H + 2.0));
        self.y += FIELD_H + 2.0 + MARGIN;
    }

    /// Solo pulsante "Chiudi" in basso a destra.
    pub fn buttons_close(&mut self, id: i32, total_w: i32) {
        self.footer_from.get_or_insert(self.y);
        self.y += 8.0;
        self.push(id, Kind::Button { text: t!("Chiudi", "Close").into(), primary: true }, R::new(total_w as f32 - MARGIN - 100.0, self.y, 100.0, FIELD_H + 2.0));
        self.y += FIELD_H + 2.0 + MARGIN;
    }

    /// Pulsanti personalizzati in basso a destra.
    pub fn buttons_custom(&mut self, buttons: &[(i32, &str)], total_w: i32) {
        self.footer_from.get_or_insert(self.y);
        self.y += 4.0;
        let widths: Vec<f32> = buttons.iter().map(|(_, t)| (crate::gfx::measure(t, Font::BodyBold) + 40.0).max(96.0)).collect();
        let total: f32 = widths.iter().sum::<f32>() + 10.0 * (buttons.len().saturating_sub(1)) as f32;
        let mut x = total_w as f32 - MARGIN - total;
        // Principale: OK se presente, altrimenti il primo.
        let has_ok = buttons.iter().any(|b| b.0 == IDOK_);
        for (i, (id, text)) in buttons.iter().enumerate() {
            let primary = if has_ok { *id == IDOK_ } else { i == 0 };
            self.push(*id, Kind::Button { text: text.to_string(), primary }, R::new(x, self.y, widths[i], FIELD_H + 2.0));
            x += widths[i] + 10.0;
        }
        self.y += FIELD_H + 2.0 + MARGIN;
    }

    /// Glifo per ogni voce di una combo (None = senza icona).
    pub fn set_combo_icons(&self, id: i32, list: Vec<Option<char>>) {
        self.set_combo_deco(id, list, |d, g| d.0 = g);
    }

    /// Colore per ogni voce di una combo: pallino colorato (o colore del glifo, se c'è).
    pub fn set_combo_swatches(&self, id: i32, list: Vec<Option<u32>>) {
        self.set_combo_deco(id, list, |d, c| d.1 = c);
    }

    fn set_combo_deco<T: Copy>(&self, id: i32, list: Vec<T>, set: impl Fn(&mut (Option<char>, Option<u32>), T)) {
        if let Some(Kind::Combo { icons, .. }) = self.find(id).map(|w| &w.kind) {
            let mut d = icons.borrow_mut();
            if d.len() < list.len() {
                d.resize(list.len(), (None, None));
            }
            for (slot, v) in d.iter_mut().zip(list) {
                set(slot, v);
            }
        }
        self.invalidate();
    }

    /// Separatori nel menu di una combo, dopo le voci indicate (es. tra le modalità e i profili).
    pub fn set_combo_separators(&self, id: i32, after: Vec<usize>) {
        if let Some(Kind::Combo { seps, .. }) = self.find(id).map(|w| &w.kind) {
            *seps.borrow_mut() = after;
        }
    }

    /// Imposta la voce selezionata di una combo (senza notifica).
    pub fn set_combo_sel(&self, id: i32, n: usize) {
        if let Some(Kind::Combo { items, sel, .. }) = self.find(id).map(|w| &w.kind) {
            sel.set(n.min(items.len().saturating_sub(1)));
        }
        self.invalidate();
    }

    /// Ridimensiona l'area client all'altezza usata.
    pub fn fit_height(&self, total_w: i32) {
        unsafe {
            let style = WINDOW_STYLE(GetWindowLongW(self.hwnd, GWL_STYLE) as u32);
            let ex = WINDOW_EX_STYLE(GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32);
            // Area di lavoro del monitor (senza barra delle applicazioni).
            let mon = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let work = mi.rcWork;
            let mut frame = RECT::default();
            let _ = windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi(&mut frame, style, false, ex, self.dpi);
            let frame_h = frame.bottom - frame.top;
            self.fit_w.set(total_w);
            let max_client = self.dip((work.bottom - work.top) - frame_h - self.px(24.0));
            let height = self.y - self.collapsed_above(f32::MAX);
            let client = if self.footer_from.is_some() && height > max_client { max_client } else { height };
            self.max_scroll.set((height - client).max(0.0));
            self.scroll.set(self.scroll.get().min(self.max_scroll.get()));
            let mut rc = RECT { left: 0, top: 0, right: self.px(total_w as f32), bottom: self.px(client) };
            let _ = windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi(&mut rc, style, false, ex, self.dpi);
            let (ww, wh) = (rc.right - rc.left, rc.bottom - rc.top);
            // Se esce dallo schermo in basso, la si alza.
            let mut wr = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut wr);
            let top = if wr.top + wh > work.bottom { (work.bottom - wh).max(work.top) } else { wr.top.max(work.top) };
            self.base_h.set(client);
            self.extra.set((0.0, 0.0));
            self.min_track.set((ww, wh));
            let _ = SetWindowPos(self.hwnd, None, wr.left, top, ww, wh, SWP_NOZORDER);
        }
        self.sync_edits();
    }

    pub fn y(&self) -> i32 {
        self.y as i32
    }
    pub fn set_y(&mut self, y: i32) {
        self.y = y as f32;
    }

    /// Da qui in poi i widget creati appartengono a un nuovo gruppo; restituisce l'indice.
    /// I gruppi si possono annidare (es. scheda "Opzioni" > campi RDP).
    pub fn begin_group(&mut self) -> usize {
        self.groups.push(Vec::new());
        self.group_vis.push(Cell::new(true));
        self.group_span.push((self.y, self.y));
        self.group_collapse.push(false);
        let g = self.groups.len() - 1;
        self.group_stack.push(g);
        g
    }
    pub fn end_group(&mut self) {
        if let Some(g) = self.group_stack.pop() {
            self.group_span[g].1 = self.y;
        }
    }

    /// Il gruppo, quando è nascosto, non occupa spazio: i widget sotto salgono e la finestra
    /// si accorcia (es. righe di condizioni aggiunte a richiesta).
    pub fn set_collapsible(&mut self, g: usize) {
        self.group_collapse[g] = true;
    }

    /// Altezza dei gruppi richiusi che stanno sopra l'ordinata (layout) `y`.
    fn collapsed_above(&self, y: f32) -> f32 {
        (0..self.groups.len())
            .filter(|&g| self.group_collapse[g] && !self.group_vis[g].get() && self.group_span[g].1 <= y + 0.5)
            .map(|g| self.group_span[g].1 - self.group_span[g].0)
            .sum()
    }
    pub fn show_group(&self, g: usize, show: bool) {
        self.group_vis[g].set(show);
        for &i in &self.groups[g] {
            let wd = &self.widgets[i];
            let vis = wd.groups.iter().all(|&k| self.group_vis[k].get());
            wd.visible.set(vis);
        }
        if self.group_collapse[g] && self.fit_w.get() > 0 {
            self.fit_height(self.fit_w.get());
        } else {
            self.sync_edits();
        }
        self.invalidate();
    }

    /// Barra di schede a tutta larghezza. Le pagine si collegano con `set_tab_pages`.
    pub fn tabs(&mut self, id: i32, labels: &[&str]) {
        let r = R::new(MARGIN, self.y, self.width - MARGIN * 2.0, 36.0);
        self.push(id, Kind::Tabs { labels: labels.iter().map(|s| s.to_string()).collect(), sel: Cell::new(0), pages: RefCell::new(Vec::new()) }, r);
        self.y += 36.0 + 18.0;
    }

    /// Associa a ogni scheda il gruppo da mostrare e attiva la prima.
    pub fn set_tab_pages(&self, id: i32, pages: Vec<usize>) {
        if let Some(Kind::Tabs { pages: p, .. }) = self.find(id).map(|w| &w.kind) {
            *p.borrow_mut() = pages;
        }
        self.select_tab(id, 0);
    }

    pub fn select_tab(&self, id: i32, n: usize) {
        if let Some(Kind::Tabs { sel, pages, .. }) = self.find(id).map(|w| &w.kind) {
            sel.set(n);
            let pages = pages.borrow().clone();
            for (k, g) in pages.iter().enumerate() {
                if k != n {
                    self.show_group(*g, false);
                }
            }
            if let Some(g) = pages.get(n) {
                self.show_group(*g, true);
            }
        }
        self.invalidate();
    }

    fn tab_rects(&self, wd: &Widget) -> Vec<R> {
        let mut out = Vec::new();
        if let Kind::Tabs { labels, .. } = &wd.kind {
            let r = self.vr(wd);
            let mut x = r.x;
            for l in labels {
                let w_ = crate::gfx::measure(l, Font::BodyBold) + 28.0;
                out.push(R::new(x, r.y, w_, r.h));
                x += w_ + 4.0;
            }
        }
        out
    }

    fn switch_tab(&self, i: usize, n: usize) {
        let wd = &self.widgets[i];
        if let Kind::Tabs { labels, sel, .. } = &wd.kind {
            if n < labels.len() && n != sel.get() {
                self.select_tab(wd.id, n);
                self.notify(wd.id, SEL_CHANGE);
            }
        }
    }

    fn find(&self, id: i32) -> Option<&Widget> {
        self.widgets.iter().find(|w| w.id == id && id >= 0)
    }

    /// HWND del campo di testo con quell'id (o la finestra stessa per gli altri widget).
    pub fn item(&self, id: i32) -> HWND {
        self.find(id).and_then(|w| w.edit()).unwrap_or(self.hwnd)
    }

    pub fn text(&self, id: i32) -> String {
        match self.find(id).map(|w| &w.kind) {
            Some(Kind::Text { hwnd, .. }) => get_text(*hwnd),
            Some(Kind::Combo { edit, items, sel, .. }) => {
                if edit.is_invalid() {
                    items.get(sel.get()).cloned().unwrap_or_default()
                } else {
                    get_text(*edit)
                }
            }
            _ => String::new(),
        }
    }
    pub fn checked(&self, id: i32) -> bool {
        matches!(self.find(id).map(|w| &w.kind), Some(Kind::Check { checked, .. }) if checked.get())
    }
    pub fn combo_sel(&self, id: i32) -> usize {
        match self.find(id).map(|w| &w.kind) {
            Some(Kind::Combo { sel, .. }) => sel.get(),
            _ => 0,
        }
    }
    pub fn enable(&self, id: i32, on: bool) {
        if let Some(wd) = self.find(id) {
            wd.enabled.set(on);
            if let Some(h) = wd.edit() {
                unsafe {
                    let _ = EnableWindow(h, on);
                }
            }
        }
        self.invalidate();
    }
    pub fn list_set(&self, id: i32, items: &[String], sel: Option<usize>) {
        if let Some(Kind::List { items: it, sel: s, scroll }) = self.find(id).map(|w| &w.kind) {
            *it.borrow_mut() = items.to_vec();
            s.set(sel.filter(|&i| i < items.len()));
            scroll.set(0.0);
        }
        self.invalidate();
    }
    pub fn list_sel(&self, id: i32) -> Option<usize> {
        match self.find(id).map(|w| &w.kind) {
            Some(Kind::List { sel, .. }) => sel.get(),
            _ => None,
        }
    }

    /// Callback per le notifiche (id widget, codice).
    pub fn set_command(&self, cb: Box<dyn FnMut(&Form, i32, u32)>) {
        *self.on_command.borrow_mut() = Some(cb);
    }

    pub fn close(&self, result: i32) {
        self.result.set(result);
        self.done.set(true);
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn notify(&self, id: i32, code: u32) {
        let taken = self.on_command.borrow_mut().take();
        if let Some(mut cb) = taken {
            cb(self, id, code);
            let mut slot = self.on_command.borrow_mut();
            if slot.is_none() {
                *slot = Some(cb);
            }
        } else if id == IDOK_ || id == IDCANCEL_ {
            self.close(id);
        }
    }

    // -------------------------------------------------------------- focus e tastiera

    fn focused_index(&self) -> Option<usize> {
        let f = unsafe { GetFocus() };
        if f.is_invalid() {
            return None;
        }
        if let Some(i) = self.widgets.iter().position(|w| w.edit() == Some(f)) {
            return Some(i);
        }
        if f == self.hwnd {
            self.focus.get()
        } else {
            None
        }
    }

    fn set_focus_index(&self, i: usize) {
        self.ensure_visible(i);
        let wd = &self.widgets[i];
        self.focus.set(Some(i));
        unsafe {
            match wd.edit() {
                Some(h) => {
                    let _ = SetFocus(Some(h));
                    send(h, EM_SETSEL, 0, -1);
                }
                None => {
                    let _ = SetFocus(Some(self.hwnd));
                }
            }
        }
        self.invalidate();
    }

    fn tab(&self, back: bool) {
        let order: Vec<usize> = (0..self.widgets.len()).filter(|&i| self.widgets[i].focusable()).collect();
        if order.is_empty() {
            return;
        }
        let cur = self.focused_index().and_then(|c| order.iter().position(|&i| i == c));
        let n = order.len();
        let next = match cur {
            None => 0,
            Some(p) if back => (p + n - 1) % n,
            Some(p) => (p + 1) % n,
        };
        self.set_focus_index(order[next]);
    }

    fn activate(&self, i: usize) {
        let wd = &self.widgets[i];
        if !wd.enabled.get() || !wd.visible.get() {
            return;
        }
        match &wd.kind {
            Kind::Button { .. } => self.notify(wd.id, BN_CLICKED_),
            Kind::Check { checked, .. } => {
                checked.set(!checked.get());
                self.invalidate();
                self.notify(wd.id, BN_CLICKED_);
            }
            Kind::Combo { items, sel, edit, icons, seps } => {
                let (icons, seps) = (icons.borrow(), seps.borrow());
                let mut menu_items: Vec<menu::Item> = Vec::new();
                for (n, t) in items.iter().enumerate() {
                    let it = menu::Item::new(n as u16 + 1, t, true, edit.is_invalid() && n == sel.get());
                    let (g, col) = icons.get(n).copied().unwrap_or((None, None));
                    let it = match g {
                        Some(g) => it.with_glyph(g),
                        None => it,
                    };
                    menu_items.push(match col {
                        Some(c) => it.with_swatch(c),
                        None => it,
                    });
                    if seps.contains(&n) && n + 1 < items.len() {
                        menu_items.push(menu::Item::separator());
                    }
                }
                let vr = self.vr(wd);
                let mut pt = POINT { x: self.px(vr.x), y: self.px(vr.bottom() + 3.0) };
                unsafe {
                    let _ = ClientToScreen(self.hwnd, &mut pt);
                }
                if let Some(id) = menu::popup(self.hwnd, menu_items, pt.x, pt.y, wd.r.w) {
                    let n = (id - 1) as usize;
                    if edit.is_invalid() {
                        if n != sel.get() {
                            sel.set(n);
                            self.invalidate();
                            self.notify(wd.id, SEL_CHANGE);
                        }
                    } else {
                        set_text(*edit, &items[n]);
                    }
                }
                self.set_focus_index(i);
            }
            _ => {}
        }
    }

    /// Tastiera a livello di dialogo: Tab, Invio, Esc. Restituisce true se gestito.
    fn pre_translate(&self, msg: &MSG) -> bool {
        if msg.message != WM_KEYDOWN && msg.message != WM_CHAR {
            return false;
        }
        let is_ours = msg.hwnd == self.hwnd || unsafe { IsChild(self.hwnd, msg.hwnd) }.as_bool();
        if !is_ours {
            return false;
        }
        let multiline = self.widgets.iter().any(|w| matches!(w.kind, Kind::Text { hwnd, multiline: true } if hwnd == msg.hwnd));
        if msg.message == WM_CHAR {
            // Evita il "ding" degli EDIT su Invio/Esc/Tab.
            return matches!(msg.wParam.0, 0x09 | 0x1B) || (msg.wParam.0 == 0x0D && !multiline);
        }
        match VIRTUAL_KEY(msg.wParam.0 as u16) {
            VK_TAB => {
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
                if ctrl {
                    // Ctrl+Tab / Ctrl+Shift+Tab: scheda successiva / precedente.
                    if let Some(i) = self.widgets.iter().position(|w| matches!(w.kind, Kind::Tabs { .. })) {
                        if let Kind::Tabs { labels, sel, .. } = &self.widgets[i].kind {
                            let n = labels.len();
                            let s = if shift { (sel.get() + n - 1) % n } else { (sel.get() + 1) % n };
                            self.switch_tab(i, s);
                        }
                    }
                } else {
                    self.tab(shift);
                }
                true
            }
            VK_ESCAPE => {
                self.notify(IDCANCEL_, BN_CLICKED_);
                true
            }
            VK_RETURN if !multiline => {
                match self.focused_index().map(|i| (i, &self.widgets[i].kind)) {
                    Some((i, Kind::Button { .. })) => self.activate(i),
                    _ => self.notify(IDOK_, BN_CLICKED_),
                }
                true
            }
            _ => false,
        }
    }

    fn on_key(&self, vk: VIRTUAL_KEY) {
        let Some(i) = self.focus.get() else { return };
        let wd = &self.widgets[i];
        match (&wd.kind, vk) {
            (Kind::Button { .. } | Kind::Check { .. }, VK_SPACE) => self.activate(i),
            (Kind::Tabs { labels, sel, .. }, VK_LEFT | VK_RIGHT) => {
                let n = labels.len();
                let s = if vk == VK_RIGHT { (sel.get() + 1) % n } else { (sel.get() + n - 1) % n };
                self.switch_tab(i, s);
            }
            (Kind::Combo { .. }, VK_SPACE | VK_F4) => self.activate(i),
            (Kind::Combo { items, sel, edit, .. }, VK_UP | VK_DOWN) if edit.is_invalid() => {
                let n = items.len();
                if n > 0 {
                    let s = if vk == VK_DOWN { (sel.get() + 1).min(n - 1) } else { sel.get().saturating_sub(1) };
                    if s != sel.get() {
                        sel.set(s);
                        self.invalidate();
                        self.notify(wd.id, SEL_CHANGE);
                    }
                }
            }
            (Kind::List { items, sel, .. }, VK_UP | VK_DOWN | VK_HOME | VK_END) => {
                let n = items.borrow().len();
                if n > 0 {
                    let s = match (vk, sel.get()) {
                        (VK_HOME, _) | (_, None) => 0,
                        (VK_END, _) => n - 1,
                        (VK_DOWN, Some(s)) => (s + 1).min(n - 1),
                        (_, Some(s)) => s.saturating_sub(1),
                    };
                    sel.set(Some(s));
                    self.list_ensure_visible(wd, s);
                    self.invalidate();
                    self.notify(wd.id, SEL_CHANGE);
                }
            }
            _ => {}
        }
    }

    fn list_ensure_visible(&self, wd: &Widget, s: usize) {
        if let Kind::List { scroll, .. } = &wd.kind {
            let top = s as f32 * LIST_ROW;
            let view = wd.r.h - 8.0;
            if top < scroll.get() {
                scroll.set(top);
            } else if top + LIST_ROW > scroll.get() + view {
                scroll.set(top + LIST_ROW - view);
            }
        }
    }

    // -------------------------------------------------------------- mouse

    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        if y >= self.content_h() && !self.widgets.iter().any(|w| w.fixed && w.visible.get() && self.vr(w).contains(x, y)) {
            return None;
        }
        self.widgets.iter().position(|w| w.visible.get() && w.enabled.get() && w.interactive() && self.in_view(w) && self.vr(w).contains(x, y))
    }

    fn on_mouse(&self, msg: u32, x: f32, y: f32) {
        self.mouse.set((x, y));
        let h = self.hit(x, y);
        match msg {
            WM_MOUSEMOVE => {
                let on_tabs = h.map(|i| matches!(self.widgets[i].kind, Kind::Tabs { .. })).unwrap_or(false);
                if h != self.hover.get() || on_tabs {
                    self.hover.set(h);
                    self.invalidate();
                }
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let Some(i) = h else { return };
                let wd = &self.widgets[i];
                match &wd.kind {
                    Kind::Text { hwnd, .. } => unsafe {
                        let _ = SetFocus(Some(*hwnd));
                    },
                    Kind::Button { .. } => {
                        self.pressed.set(Some(i));
                        self.focus.set(Some(i));
                        unsafe {
                            let _ = SetFocus(Some(self.hwnd));
                            SetCapture(self.hwnd);
                        }
                        self.invalidate();
                    }
                    Kind::Check { .. } => {
                        self.focus.set(Some(i));
                        unsafe {
                            let _ = SetFocus(Some(self.hwnd));
                        }
                        self.activate(i);
                    }
                    Kind::Combo { edit, .. } => {
                        // Combo modificabile: clic sul testo = scrivi, clic sulla freccia = elenco.
                        if !edit.is_invalid() && x < wd.r.right() - 30.0 {
                            unsafe {
                                let _ = SetFocus(Some(*edit));
                            }
                        } else {
                            self.focus.set(Some(i));
                            self.activate(i);
                        }
                    }
                    Kind::Tabs { .. } => {
                        self.focus.set(Some(i));
                        unsafe {
                            let _ = SetFocus(Some(self.hwnd));
                        }
                        if let Some(n) = self.tab_rects(wd).iter().position(|r| r.contains(x, y)) {
                            self.switch_tab(i, n);
                        }
                        self.invalidate();
                    }
                    Kind::List { items, sel, scroll } => {
                        self.focus.set(Some(i));
                        unsafe {
                            let _ = SetFocus(Some(self.hwnd));
                        }
                        let row = ((y - self.vr(wd).y - 4.0 + scroll.get()) / LIST_ROW).floor();
                        if row >= 0.0 && (row as usize) < items.borrow().len() {
                            let r = row as usize;
                            let changed = sel.get() != Some(r);
                            sel.set(Some(r));
                            self.invalidate();
                            if changed {
                                self.notify(wd.id, SEL_CHANGE);
                            }
                            if msg == WM_LBUTTONDBLCLK {
                                self.notify(wd.id, LBN_DBLCLK_);
                            }
                        }
                    }
                    _ => {}
                }
            }
            WM_LBUTTONUP => {
                if let Some(p) = self.pressed.take() {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    self.invalidate();
                    if h == Some(p) {
                        self.activate(p);
                    }
                }
            }
            _ => {}
        }
    }

    fn on_wheel(&self, delta: i32, x: f32, y: f32) {
        // Prima l'elenco sotto il mouse, se può ancora scorrere in quella direzione.
        if let Some(wd) = self.widgets.iter().find(|w| w.visible.get() && self.in_view(w) && self.vr(w).contains(x, y)) {
            if let Kind::List { items, scroll, .. } = &wd.kind {
                let max = (items.borrow().len() as f32 * LIST_ROW + 8.0 - wd.r.h).max(0.0);
                let v = (scroll.get() - delta as f32 / 120.0 * LIST_ROW * 3.0).clamp(0.0, max);
                if v != scroll.get() || self.max_scroll.get() <= 0.0 {
                    scroll.set(v);
                    self.invalidate();
                    return;
                }
            }
        }
        if self.max_scroll.get() > 0.0 {
            self.set_scroll(self.scroll.get() - delta as f32 / 120.0 * 72.0);
        }
    }

    // -------------------------------------------------------------- disegno

    fn paint(&self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let focus = self.focused_index();
        self.canvas.borrow_mut().draw(rc.right as u32, rc.bottom as u32, self.dpi, |p| {
            p.clear(pal().content);
            let scrolling = self.max_scroll.get() > 0.0;
            let view = R::new(0.0, 0.0, self.width + self.extra.get().0, if scrolling { self.content_h() } else { 1.0e6 });
            p.clip(view, || {
                for (i, wd) in self.widgets.iter().enumerate() {
                    if wd.visible.get() && !wd.fixed && self.in_view(wd) {
                        self.draw_widget(p, i, wd, focus == Some(i));
                    }
                }
            });
            if scrolling {
                let c = pal();
                // Separatore sopra i pulsanti e indicatore di scorrimento.
                p.hline(0.0, self.width, view.h, c.border);
                let total = view.h + self.max_scroll.get();
                let th = (view.h * view.h / total).max(30.0);
                let ty = 4.0 + (view.h - 8.0 - th) * (self.scroll.get() / self.max_scroll.get());
                p.round(R::new(self.width - 8.0, ty, 4.0, th), 2.0, c.text_faint);
            }
            for (i, wd) in self.widgets.iter().enumerate() {
                if wd.visible.get() && wd.fixed {
                    self.draw_widget(p, i, wd, focus == Some(i));
                }
            }
        });
    }

    /// Area a tutta larghezza disegnata da `draw` (aggiornabile con [`Form::set_custom`]).
    pub fn custom(&mut self, id: i32, height: f32, draw: Box<dyn Fn(&Painter, R)>) {
        let r = R::new(MARGIN, self.y, self.width - 2.0 * MARGIN, height);
        self.push(id, Kind::Custom(RefCell::new(draw)), r);
        self.y += height + 14.0;
    }

    pub fn set_custom(&self, id: i32, draw: Box<dyn Fn(&Painter, R)>) {
        if let Some(Kind::Custom(d)) = self.find(id).map(|w| &w.kind) {
            *d.borrow_mut() = draw;
            self.invalidate();
        }
    }

    fn draw_widget(&self, p: &Painter, i: usize, wd: &Widget, focused: bool) {
        let c = pal();
        let r = self.vr(wd);
        let en = wd.enabled.get();
        let hover = self.hover.get() == Some(i);
        let field = |p: &Painter| {
            p.round(r, 6.0, c.input);
            let (col, w_) = if focused { (c.accent, 1.0) } else if hover && en { (c.text_faint, 1.0) } else { (c.border, 1.0) };
            p.round_stroke(r, 6.0, col, w_);
            if focused {
                // Riga d'accento in basso, come i campi Fluent.
                p.round(R::new(r.x + 1.0, r.bottom() - 2.5, r.w - 2.0, 2.0), 1.0, c.accent);
            }
        };
        match &wd.kind {
            Kind::Label(t) => p.text(t, r, Font::Body, if en { c.text_dim } else { c.text_faint }, Align::Left),
            Kind::Note(t) => p.paragraph(t, r, c.text_faint),
            Kind::Section(t) => p.text(t, r, Font::SmallBold, c.text_faint, Align::Left),
            Kind::Paragraph(t) => p.paragraph(t, r, c.text),
            Kind::Custom(d) => p.clip(r, || (d.borrow())(p, r)),
            Kind::Icon(g, col) => {
                p.round_a(r, 10.0, *col, 0.16);
                p.icon(*g, r, Font::Icon, *col);
            }
            Kind::Text { .. } => {
                field(p);
                if !en {
                    p.round_a(r, 6.0, c.content, 0.5);
                }
            }
            Kind::Combo { items, sel, edit, icons, .. } => {
                field(p);
                if !en && !edit.is_invalid() {
                    // Combo modificabile disattivata: velata come le caselle di testo.
                    p.round_a(r, 6.0, c.content, 0.5);
                }
                if edit.is_invalid() {
                    let t = items.get(sel.get()).map(|s| s.as_str()).unwrap_or("");
                    let mut x = r.x + 12.0;
                    match icons.borrow().get(sel.get()).copied().unwrap_or((None, None)) {
                        (Some(g), col) => {
                            p.icon(g, R::new(x - 2.0, r.y, 22.0, r.h), Font::IconSmall, if en { col.unwrap_or(c.text_dim) } else { c.text_faint });
                            x += 26.0;
                        }
                        (None, Some(col)) => {
                            p.circle(x + 7.0, r.y + r.h / 2.0, 6.0, col);
                            x += 24.0;
                        }
                        (None, None) => {}
                    }
                    p.text(t, R::new(x, r.y, r.right() - 32.0 - x, r.h), Font::Body, if en { c.text } else { c.text_faint }, Align::Left);
                }
                p.icon(glyph::CHEVRON_DOWN, R::new(r.right() - 30.0, r.y, 22.0, r.h), Font::IconSmall, c.text_dim);
            }
            Kind::Check { text, checked } => {
                let b = R::new(r.x, r.y + (r.h - 20.0) / 2.0, 20.0, 20.0);
                if checked.get() {
                    p.round(b, 5.0, if en { c.accent } else { c.text_faint });
                    p.icon(glyph::CHECK, b, Font::IconSmall, c.on_accent);
                } else {
                    p.round(b, 5.0, c.input);
                    p.round_stroke(b, 5.0, if hover { c.text_dim } else { c.text_faint }, 1.2);
                }
                if focused {
                    p.round_stroke(R::new(b.x - 3.0, b.y - 3.0, b.w + 6.0, b.h + 6.0), 7.0, c.accent, 1.2);
                }
                p.text(text, R::new(r.x + 30.0, r.y, r.w - 30.0, r.h), Font::Body, if en { c.text } else { c.text_faint }, Align::Left);
            }
            Kind::Button { text, primary } => {
                let pressed = self.pressed.get() == Some(i) && hover;
                if *primary {
                    let bg = if !en { c.text_faint } else if hover && !pressed { c.accent_hover } else { c.accent };
                    p.round(r, 7.0, bg);
                    if focused {
                        p.round_stroke(R::new(r.x - 3.0, r.y - 3.0, r.w + 6.0, r.h + 6.0), 9.0, c.accent, 1.5);
                    }
                    p.text(text, r, Font::BodyBold, c.on_accent, Align::Center);
                } else {
                    p.round(r, 7.0, if pressed { c.border } else if hover { c.hover } else { c.card });
                    p.round_stroke(r, 7.0, if focused { c.accent } else { c.border }, if focused { 1.5 } else { 1.0 });
                    p.text(text, r, Font::Body, if en { c.text } else { c.text_faint }, Align::Center);
                }
            }
            Kind::Tabs { labels, sel, .. } => {
                p.hline(r.x, r.right(), r.bottom() - 1.0, c.border);
                let (mx, my) = self.mouse.get();
                for (n, (tr, l)) in self.tab_rects(wd).into_iter().zip(labels.iter()).enumerate() {
                    let selected = n == sel.get();
                    let hov = hover && tr.contains(mx, my);
                    if hov && !selected {
                        p.round(R::new(tr.x, tr.y + 2.0, tr.w, tr.h - 8.0), 6.0, c.hover);
                    }
                    let fg = if selected || hov { c.text } else { c.text_dim };
                    p.text(l, R::new(tr.x, tr.y, tr.w, tr.h - 4.0), if selected { Font::BodyBold } else { Font::Body }, fg, Align::Center);
                    if selected {
                        let tw = crate::gfx::measure(l, Font::BodyBold);
                        p.round(R::new(tr.x + (tr.w - tw) / 2.0, r.bottom() - 3.0, tw, 3.0), 1.5, c.accent);
                    }
                }
            }
            Kind::List { items, sel, scroll } => {
                p.round(r, 8.0, c.card);
                p.round_stroke(r, 8.0, if focused { c.accent } else { c.border }, if focused { 1.5 } else { 1.0 });
                let items = items.borrow();
                if items.is_empty() {
                    p.text(t!("Nessun elemento", "No items"), R::new(r.x + 16.0, r.y + 8.0, r.w - 32.0, 26.0), Font::Body, c.text_faint, Align::Left);
                }
                let inner = r.inset(4.0, 4.0);
                p.clip(inner, || {
                    for (n, t) in items.iter().enumerate() {
                        let ry = inner.y + n as f32 * LIST_ROW - scroll.get();
                        if ry + LIST_ROW < inner.y || ry > inner.bottom() {
                            continue;
                        }
                        let rr = R::new(inner.x, ry, inner.w, LIST_ROW - 2.0);
                        if sel.get() == Some(n) {
                            p.round(rr, 5.0, c.selected);
                            p.round(R::new(rr.x + 1.0, rr.y + 7.0, 3.0, rr.h - 14.0), 1.5, c.accent);
                        }
                        // "principale\tsecondario": due colonne, la seconda attenuata.
                        match t.split_once('\t') {
                            Some((a, b)) => {
                                let col = (rr.w * 0.36).clamp(140.0, 300.0);
                                p.text(a, R::new(rr.x + 14.0, rr.y, col - 20.0, rr.h), Font::Body, c.text, Align::Left);
                                p.text(b, R::new(rr.x + 14.0 + col, rr.y, rr.w - col - 24.0, rr.h), Font::Small, c.text_dim, Align::Left);
                            }
                            None => p.text(t, R::new(rr.x + 14.0, rr.y, rr.w - 24.0, rr.h), Font::Body, c.text, Align::Left),
                        }
                    }
                });
                let total = items.len() as f32 * LIST_ROW;
                if total > inner.h {
                    let th = (inner.h * inner.h / total).max(20.0);
                    let ty = inner.y + (inner.h - th) * (scroll.get() / (total - inner.h));
                    p.round(R::new(r.right() - 7.0, ty, 3.0, th), 1.5, c.text_faint);
                }
            }
        }
    }

    /// Ciclo modale: disabilita l'owner, gira finché la form non viene chiusa.
    pub fn run_modal(&self, owner: HWND, focus: HWND) -> i32 {
        unsafe {
            if !owner.is_invalid() {
                let _ = EnableWindow(owner, false);
            }
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            if !focus.is_invalid() && focus != self.hwnd {
                let _ = SetFocus(Some(focus));
                send(focus, EM_SETSEL, 0, -1);
            } else if let Some(i) = self.focus.get().or_else(|| self.widgets.iter().position(|w| w.focusable())) {
                self.set_focus_index(i);
            }
            let mut msg = MSG::default();
            while !self.done.get() {
                if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    PostQuitMessage(msg.wParam.0 as i32);
                    break;
                }
                if self.pre_translate(&msg) {
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // La finestra viene solo nascosta: i valori dei campi vanno letti dopo il ciclo
            // modale. La si distrugge nel Drop.
            if !owner.is_invalid() {
                let _ = EnableWindow(owner, true);
            }
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            if !owner.is_invalid() {
                let _ = SetForegroundWindow(owner);
            }
        }
        self.result.get()
    }
}

impl Drop for Form {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.is_invalid() {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
            let _ = DeleteObject(self.font.into());
            let _ = DeleteObject(self.input_bg.into());
            let _ = DeleteObject(self.disabled_bg.into());
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Form;
        if p.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let f = &*p;
        let xy = || (f.dip(get_x_lparam(lp)), f.dip(get_y_lparam(lp)));
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                f.paint();
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
                let hdc = HDC(wp.0 as *mut c_void);
                let ctl = HWND(lp.0 as *mut c_void);
                let on = IsWindowEnabled(ctl).as_bool();
                SetTextColor(hdc, cref(if on { pal().text } else { pal().text_faint }));
                if on {
                    SetBkColor(hdc, cref(pal().input));
                    LRESULT(f.input_bg.0 as isize)
                } else {
                    SetBkColor(hdc, cref(mix(pal().input, pal().content, 0.5)));
                    LRESULT(f.disabled_bg.0 as isize)
                }
            }
            WM_COMMAND => {
                let id = loword(wp.0) as i32;
                let code = hiword(wp.0) as u32;
                if code == EN_SETFOCUS || code == EN_KILLFOCUS {
                    if code == EN_SETFOCUS {
                        if let Some(i) = f.widgets.iter().position(|w| w.edit() == Some(HWND(lp.0 as *mut c_void))) {
                            f.focus.set(Some(i));
                            f.ensure_visible(i);
                        }
                    }
                    f.invalidate();
                }
                f.notify(id, code);
                LRESULT(0)
            }
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP => {
                let (x, y) = xy();
                f.on_mouse(msg, x, y);
                if msg == WM_MOUSEMOVE {
                    let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut tme);
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                f.hover.set(None);
                f.invalidate();
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let mut pt = POINT { x: get_x_lparam(lp), y: get_y_lparam(lp) };
                let _ = ScreenToClient(hwnd, &mut pt);
                f.on_wheel(hiword(wp.0) as i16 as i32, f.dip(pt.x), f.dip(pt.y));
                LRESULT(0)
            }
            WM_KEYDOWN => {
                f.on_key(VIRTUAL_KEY(wp.0 as u16));
                LRESULT(0)
            }
            WM_SETFOCUS | WM_KILLFOCUS => {
                f.invalidate();
                LRESULT(0)
            }
            WM_SIZE if f.stretch.is_some() => {
                f.on_resize();
                LRESULT(0)
            }
            WM_GETMINMAXINFO if f.stretch.is_some() => {
                let (mw, mh) = f.min_track.get();
                if mw > 0 {
                    let mmi = &mut *(lp.0 as *mut MINMAXINFO);
                    mmi.ptMinTrackSize = POINT { x: mw, y: mh };
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                f.notify(IDCANCEL_, BN_CLICKED_);
                if !f.done.get() {
                    f.close(IDCANCEL_);
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// Miscela di due colori 0xRRGGBB (`t` = quota di `b`).
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |c: u32, sh: u32| ((c >> sh) & 0xFF) as f32;
    let m = |sh: u32| ((ch(a, sh) * (1.0 - t) + ch(b, sh) * t).round() as u32) << sh;
    m(16) | m(8) | m(0)
}

/// Domanda con pulsanti scelti dal chiamante (il primo è il principale). Esc o chiusura
/// della finestra: IDCANCEL se tra i pulsanti, altrimenti l'ultimo.
pub fn choice(owner: HWND, text: &str, title: &str, icon_flag: MESSAGEBOX_STYLE, buttons: &[(i32, &str)]) -> i32 {
    choice_action(owner, text, title, icon_flag, buttons, i32::MIN, Box::new(|| {}))
}

/// Come `choice`, ma il pulsante `action_id` non chiude la finestra: esegue `action`
/// (es. "Novità" apre le note di rilascio nel browser).
pub fn choice_action(owner: HWND, text: &str, title: &str, icon_flag: MESSAGEBOX_STYLE, buttons: &[(i32, &str)], action_id: i32, action: Box<dyn Fn()>) -> i32 {
    const W: i32 = 520;
    let c = pal();
    let icon = if icon_flag == MB_ICONWARNING {
        Some((glyph::WARNING, c.warn))
    } else if icon_flag == MB_ICONERROR {
        Some((glyph::ERROR, c.err))
    } else {
        Some((glyph::QUESTION, c.accent))
    };
    let cancel_id = if buttons.iter().any(|b| b.0 == IDCANCEL.0) { IDCANCEL.0 } else { buttons.last().map(|b| b.0).unwrap_or(IDCANCEL.0) };
    let mut f = Form::new(owner, title, W, 200);
    f.y = 24.0;
    f.paragraph(text, icon);
    f.buttons_custom(buttons, W);
    f.fit_height(W);
    f.set_command(Box::new(move |f: &Form, id, _code| {
        if id == action_id {
            action();
            return;
        }
        f.close(if id == IDCANCEL_ { cancel_id } else { id });
    }));
    if let Some(first) = buttons.first() {
        if let Some(i) = f.widgets.iter().position(|w| matches!(w.kind, Kind::Button { .. }) && w.id == first.0) {
            f.focus.set(Some(i));
        }
    }
    f.run_modal(owner, f.hwnd)
}

/// Finestra di messaggio nello stile dell'applicazione (sostituisce MessageBox).
pub fn message(owner: HWND, text: &str, title: &str, flags: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    const W: i32 = 460;
    let c = pal();
    let icon_bits = flags.0 & 0xF0;
    let icon = if icon_bits == MB_ICONERROR.0 {
        Some((glyph::ERROR, c.err))
    } else if icon_bits == MB_ICONWARNING.0 {
        Some((glyph::WARNING, c.warn))
    } else if icon_bits == MB_ICONQUESTION.0 {
        Some((glyph::QUESTION, c.accent))
    } else if icon_bits == MB_ICONINFORMATION.0 {
        Some((glyph::INFO, c.accent))
    } else {
        None
    };
    let kind = flags.0 & 0x0F;
    let buttons: Vec<(i32, &str)> = if kind == MB_YESNO.0 {
        vec![(IDYES.0, t!("Sì", "Yes")), (IDNO.0, "No")]
    } else if kind == MB_YESNOCANCEL.0 {
        vec![(IDYES.0, t!("Sì", "Yes")), (IDNO.0, "No"), (IDCANCEL.0, t!("Annulla", "Cancel"))]
    } else if kind == MB_OKCANCEL.0 {
        vec![(IDOK.0, "OK"), (IDCANCEL.0, t!("Annulla", "Cancel"))]
    } else {
        vec![(IDOK.0, "OK")]
    };
    let cancel_id = if buttons.iter().any(|b| b.0 == IDCANCEL.0) {
        IDCANCEL.0
    } else if kind == MB_YESNO.0 {
        IDNO.0
    } else {
        IDOK.0
    };
    let mut f = Form::new(owner, title, W, 200);
    f.y = 24.0;
    f.paragraph(text, icon);
    f.buttons_custom(&buttons, W);
    f.fit_height(W);
    let first = buttons[0].0;
    let _ = first;
    f.set_command(Box::new(move |f: &Form, id, _code| {
        // Esc o chiusura della finestra: "Annulla" se c'è, altrimenti "No" / "OK".
        f.close(if id == IDCANCEL_ { cancel_id } else { id });
    }));
    if let Some(i) = f.widgets.iter().position(|w| matches!(w.kind, Kind::Button { .. }) && w.id == first) {
        f.focus.set(Some(i));
    }
    let r = f.run_modal(owner, f.hwnd);
    MESSAGEBOX_RESULT(r)
}

/// Domanda Sì/No con una casella di spunta sotto il testo (es. "Riapri queste sessioni al
/// prossimo avvio"). Restituisce il pulsante scelto (Esc = No) e lo stato della casella.
pub fn confirm_check(owner: HWND, text: &str, title: &str, check_text: &str, checked: bool) -> (MESSAGEBOX_RESULT, bool) {
    const W: i32 = 460;
    const ID_CHECK: i32 = 100;
    let c = pal();
    let buttons = [(IDYES.0, t!("Sì", "Yes")), (IDNO.0, "No")];
    let mut f = Form::new(owner, title, W, 200);
    f.y = 24.0;
    f.paragraph(text, Some((glyph::QUESTION, c.accent)));
    // Casella allineata al testo del paragrafo (che parte dopo l'icona).
    f.label_w = 50.0;
    f.y -= 10.0;
    f.row_check(check_text, ID_CHECK, checked);
    f.y += 6.0;
    f.buttons_custom(&buttons, W);
    f.fit_height(W);
    f.set_command(Box::new(move |f: &Form, id, _code| match id {
        ID_CHECK => {}
        IDCANCEL_ => f.close(IDNO.0),
        _ => f.close(id),
    }));
    if let Some(i) = f.widgets.iter().position(|w| matches!(w.kind, Kind::Button { .. }) && w.id == IDYES.0) {
        f.focus.set(Some(i));
    }
    let r = f.run_modal(owner, f.hwnd);
    (MESSAGEBOX_RESULT(r), f.checked(ID_CHECK))
}
