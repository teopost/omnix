//! Menu a comparsa disegnati con Direct2D (angoli arrotondati, ombra, hover, spunte,
//! scorciatoie). Usati per i menu contestuali e come elenco a discesa delle combo.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{glyph, measure, Align, Canvas, Font, R};
use crate::theme::pal;
use crate::util::*;

#[derive(Clone, Default)]
pub struct Item {
    pub id: u16,
    pub text: String,
    pub hint: String,
    pub enabled: bool,
    pub checked: bool,
    pub separator: bool,
    /// Campione di colore (0xRRGGBB) mostrato a sinistra del testo.
    pub swatch: Option<u32>,
    /// Icona mostrata a sinistra del testo (con il colore `swatch`, se presente).
    pub glyph: Option<char>,
    /// Sottomenu: si apre al passaggio del mouse (o con → / Invio).
    pub sub: Vec<Item>,
    /// Voce a scelta multipla: il clic inverte la spunta e manda subito il comando alla
    /// finestra proprietaria (WM_COMMAND), lasciando il menu aperto per sceglierne altre.
    pub keep_open: bool,
}

impl Item {
    /// "Testo\tScorciatoia" -> testo + suggerimento a destra.
    pub fn new(id: u16, text: &str, enabled: bool, checked: bool) -> Item {
        let (t, h) = text.split_once('\t').unwrap_or((text, ""));
        Item { id, text: t.to_string(), hint: h.to_string(), enabled, checked, separator: false, swatch: None, glyph: None, sub: Vec::new(), keep_open: false }
    }
    /// Voce a scelta multipla (vedi `keep_open`).
    pub fn toggle(id: u16, text: &str, checked: bool) -> Item {
        Item { keep_open: true, ..Item::new(id, text, true, checked) }
    }
    pub fn with_swatch(mut self, c: u32) -> Item {
        self.swatch = Some(c);
        self
    }
    pub fn with_glyph(mut self, g: char) -> Item {
        self.glyph = Some(g);
        self
    }
    /// Voce che apre un sottomenu.
    pub fn submenu(text: &str, enabled: bool, sub: Vec<Item>) -> Item {
        Item { text: text.to_string(), enabled, sub, ..Default::default() }
    }
    pub fn separator() -> Item {
        Item { separator: true, ..Default::default() }
    }
}

const ITEM_H: f32 = 32.0;
const SEP_H: f32 = 9.0;
const PAD: f32 = 5.0;
const MAX_VISIBLE: usize = 14;

/// Come si è chiuso un menu.
#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    Picked(u16),
    /// Chiuso senza scelta: torna al menu superiore (se c'è).
    Back,
    /// Chiuso senza scelta: si chiudono anche i menu superiori.
    Dismiss,
}

struct State {
    items: Vec<Item>,
    /// Spunte attuali (le voci a scelta multipla cambiano mentre il menu è aperto).
    checks: Vec<Cell<bool>>,
    owner: HWND,
    canvas: RefCell<Canvas>,
    hover: Cell<Option<usize>>,
    scroll: Cell<f32>,
    result: Cell<Option<u16>>,
    done: Cell<bool>,
    outcome: Cell<Outcome>,
    /// Sottomenu da aprire (indice della voce), chiesto dalla window procedure.
    open_sub: Cell<Option<usize>>,
    /// Un sottomenu è aperto: perdere attivazione e cattura non chiude questo menu.
    child_open: Cell<bool>,
    /// Per un sottomenu: rettangolo (schermo) del menu superiore e della voce che l'ha aperto.
    parent: Option<(RECT, RECT)>,
    /// Tasto del mouse ancora premuto dal clic che ha aperto il menu, con il punto (schermo):
    /// il suo rilascio sul posto non sceglie la voce che ci capita sotto (es. tendina aperta
    /// sopra la combo perché sotto non c'è spazio).
    opening_press: Cell<Option<POINT>>,
    dpi: u32,
    width: f32,
    view_h: f32,
}

impl State {
    /// Sceglie la voce `i`. Restituisce false se il menu resta aperto (scelta multipla).
    fn pick(&self, hwnd: HWND, i: usize) -> bool {
        let it = &self.items[i];
        if !it.keep_open {
            self.result.set(Some(it.id));
            return true;
        }
        self.checks[i].set(!self.checks[i].get());
        unsafe {
            let _ = PostMessageW(Some(self.owner), WM_COMMAND, WPARAM(it.id as usize), LPARAM(0));
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        false
    }

    fn rows(&self) -> Vec<(usize, R)> {
        let mut y = PAD - self.scroll.get();
        let mut out = Vec::new();
        for (i, it) in self.items.iter().enumerate() {
            let h = if it.separator { SEP_H } else { ITEM_H };
            out.push((i, R::new(PAD, y, self.width - PAD * 2.0, h)));
            y += h;
        }
        out
    }

    fn content_h(&self) -> f32 {
        self.items.iter().map(|i| if i.separator { SEP_H } else { ITEM_H }).sum::<f32>() + PAD * 2.0
    }

    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        if y < 0.0 || y > self.view_h {
            return None;
        }
        self.rows().into_iter().find(|(i, r)| !self.items[*i].separator && r.contains(x, y)).map(|(i, _)| i)
    }

    fn move_hover(&self, dir: i32) {
        let n = self.items.len() as i32;
        let mut i = self.hover.get().map(|h| h as i32).unwrap_or(if dir > 0 { -1 } else { n });
        for _ in 0..n {
            i = (i + dir).rem_euclid(n);
            let it = &self.items[i as usize];
            if !it.separator && it.enabled {
                self.hover.set(Some(i as usize));
                self.ensure_visible(i as usize);
                return;
            }
        }
    }

    fn ensure_visible(&self, i: usize) {
        if let Some((_, r)) = self.rows().into_iter().find(|(j, _)| *j == i) {
            let top = r.y + self.scroll.get();
            if r.y < PAD {
                self.scroll.set((top - PAD).max(0.0));
            } else if r.bottom() > self.view_h - PAD {
                self.scroll.set(top + r.h - self.view_h + PAD);
            }
        }
    }

    fn paint(&self, hwnd: HWND) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut rc);
        }
        let c = pal();
        let check_col = self.items.iter().any(|i| i.checked || i.keep_open);
        let deco_col = self.items.iter().any(|i| i.swatch.is_some() || i.glyph.is_some());
        self.canvas.borrow_mut().draw(rc.right as u32, rc.bottom as u32, self.dpi, |p| {
            p.clear(c.card);
            p.clip(R::new(0.0, 0.0, self.width, self.view_h), || {
                for (i, r) in self.rows() {
                    if r.bottom() < 0.0 || r.y > self.view_h {
                        continue;
                    }
                    let it = &self.items[i];
                    if it.separator {
                        p.hline(r.x + 8.0, r.right() - 8.0, r.y + SEP_H / 2.0, c.border);
                        continue;
                    }
                    if self.hover.get() == Some(i) && it.enabled {
                        p.round(r, 5.0, c.hover);
                    }
                    let fg = if it.enabled { c.text } else { c.text_faint };
                    let mut x = r.x + 12.0;
                    if check_col {
                        if self.checks[i].get() {
                            p.round(R::new(r.x + 3.0, r.y + 9.0, 3.0, r.h - 18.0), 1.5, c.accent);
                            p.icon(glyph::CHECK, R::new(x, r.y, 16.0, r.h), Font::IconSmall, c.accent);
                        }
                        x += 24.0;
                    }
                    if deco_col {
                        let dr = R::new(x, r.y, 20.0, r.h);
                        match (it.glyph, it.swatch) {
                            (Some(g), col) => p.icon(g, dr, Font::Icon, col.unwrap_or(c.text_dim)),
                            (None, Some(col)) => p.circle(x + 8.0, r.y + r.h / 2.0, 6.5, col),
                            (None, None) => {}
                        }
                        x += 28.0;
                    }
                    if !it.sub.is_empty() {
                        p.icon(glyph::CHEVRON_RIGHT, R::new(r.right() - 26.0, r.y, 18.0, r.h), Font::IconSmall, c.text_dim);
                    }
                    let hint_w = if it.hint.is_empty() { 0.0 } else { measure(&it.hint, Font::Small) + 8.0 };
                    p.text(&it.text, R::new(x, r.y, r.right() - x - hint_w - 12.0, r.h), Font::Body, fg, Align::Left);
                    if !it.hint.is_empty() {
                        p.text(&it.hint, R::new(r.right() - hint_w - 12.0, r.y, hint_w, r.h), Font::Small, c.text_faint, Align::Right);
                    }
                }
            });
            let total = self.content_h();
            if total > self.view_h {
                let th = (self.view_h * self.view_h / total).max(20.0);
                let ty = (self.view_h - th) * (self.scroll.get() / (total - self.view_h));
                p.round(R::new(self.width - 5.0, ty + 2.0, 3.0, th - 4.0), 1.5, c.text_faint);
            }
        });
    }
}

const CLASS: PCWSTR = windows::core::w!("OmnixMenu");

pub fn register_class() {
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap().into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            lpszClassName: CLASS,
            style: CS_DROPSHADOW,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

/// Mostra il menu alla posizione (pixel schermo) e restituisce l'id scelto.
/// `min_width` in DIP (es. la larghezza della combo).
pub fn popup(owner: HWND, items: Vec<Item>, x: i32, y: i32, min_width: f32) -> Option<u16> {
    match popup_inner(owner, items, x, y, min_width, None) {
        Outcome::Picked(id) => Some(id),
        _ => None,
    }
}

fn popup_inner(owner: HWND, items: Vec<Item>, x: i32, y: i32, min_width: f32, parent: Option<(RECT, RECT)>) -> Outcome {
    if items.is_empty() {
        return Outcome::Dismiss;
    }
    let dpi = dpi_of(owner);
    let check_col = items.iter().any(|i| i.checked || i.keep_open);
    let width = items
        .iter()
        .filter(|i| !i.separator)
        .map(|i| measure(&i.text, Font::Body) + if i.hint.is_empty() { 0.0 } else { measure(&i.hint, Font::Small) + 32.0 })
        .fold(0.0f32, f32::max)
        + 40.0
        + PAD * 2.0
        + if check_col { 24.0 } else { 0.0 }
        + if items.iter().any(|i| i.swatch.is_some() || i.glyph.is_some()) { 28.0 } else { 0.0 }
        + if items.iter().any(|i| !i.sub.is_empty()) { 24.0 } else { 0.0 };
    // Testi lunghi (es. nomi dei vault 1Password): fino a 760 DIP prima di troncare.
    let width = width.max(min_width).max(180.0).min(760.0);
    let checks = items.iter().map(|i| Cell::new(i.checked)).collect();
    let st = Box::new(State {
        items,
        checks,
        owner,
        canvas: RefCell::new(Canvas::new(HWND::default())),
        hover: Cell::new(None),
        scroll: Cell::new(0.0),
        result: Cell::new(None),
        done: Cell::new(false),
        outcome: Cell::new(Outcome::Dismiss),
        open_sub: Cell::new(None),
        child_open: Cell::new(false),
        parent,
        opening_press: Cell::new(None),
        dpi,
        width,
        view_h: 0.0,
    });
    let full_h = st.content_h();
    let px = |v: f32| (v * dpi as f32 / 96.0).round() as i32;
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let have_mon = unsafe { GetMonitorInfoW(MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() };
    // Le tendine (combo) scorrono dopo MAX_VISIBLE voci; i menu si mostrano interi finché
    // stanno nello schermo (es. le impostazioni aperte dall'ingranaggio in alto).
    let max_h = if min_width > 0.0 || !have_mon {
        MAX_VISIBLE as f32 * ITEM_H + PAD * 2.0
    } else {
        ((mi.rcWork.bottom - mi.rcWork.top - px(16.0)) as f32 * 96.0 / dpi as f32).max(ITEM_H * 4.0)
    };
    let view_h = full_h.min(max_h);
    let mut st = st;
    st.view_h = view_h;
    let (w_px, h_px) = (px(width), px(view_h));

    // Dentro l'area di lavoro del monitor.
    let (mut x, mut y) = (x, y);
    {
        if have_mon {
            let wa = mi.rcWork;
            if x + w_px > wa.right {
                // Un sottomenu che non sta a destra va a sinistra del menu superiore.
                x = match parent {
                    Some((pr, _)) => (pr.left - w_px).max(wa.left),
                    None => (wa.right - w_px).max(wa.left),
                };
            }
            if y + h_px > wa.bottom {
                y = (y - h_px).max(wa.top);
            }
        }
    }

    // Clic che ha aperto il menu ancora in corso (pulsante sinistro premuto).
    if unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0 {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        st.opening_press.set(Some(pt));
    }

    // Se è il menu di una combo, evidenzia la voce selezionata.
    if let Some(i) = st.items.iter().position(|i| i.checked && !i.keep_open) {
        st.hover.set(Some(i));
        st.ensure_visible(i);
    }

    let ptr = Box::into_raw(st);
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS,
            PCWSTR::null(),
            WS_POPUP,
            x,
            y,
            w_px,
            h_px,
            Some(owner),
            None,
            Some(GetModuleHandleW(None).unwrap().into()),
            Some(ptr as *const c_void),
        );
        let Ok(hwnd) = hwnd else {
            drop(Box::from_raw(ptr));
            return Outcome::Dismiss;
        };
        *(*ptr).canvas.borrow_mut() = Canvas::new(hwnd);
        let corner = DWMWCP_ROUNDSMALL;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const _, 4);
        let border = crate::theme::cref(pal().border);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border as *const _ as *const _, 4);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
        SetCapture(hwnd);

        let st = &*ptr;
        let mut msg = MSG::default();
        while !st.done.get() {
            if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                PostQuitMessage(msg.wParam.0 as i32);
                break;
            }
            // Tastiera: sempre al menu.
            if (msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN || msg.message == WM_CHAR) && msg.hwnd != hwnd {
                msg.hwnd = hwnd;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            if let Some(i) = st.open_sub.take() {
                // Sottomenu: a destra della voce, con un proprio ciclo modale.
                let mut wr = RECT::default();
                let _ = GetWindowRect(hwnd, &mut wr);
                let row = st.rows().into_iter().find(|(j, _)| *j == i).map(|(_, r)| r).unwrap_or_default();
                let anchor = RECT { left: wr.left, top: wr.top + px(row.y), right: wr.right, bottom: wr.top + px(row.bottom()) };
                st.child_open.set(true);
                let sub = st.items[i].sub.clone();
                let out = popup_inner(hwnd, sub, wr.right - px(4.0), anchor.top - px(PAD), 0.0, Some((wr, anchor)));
                st.child_open.set(false);
                match out {
                    Outcome::Picked(id) => {
                        st.result.set(Some(id));
                        st.outcome.set(Outcome::Picked(id));
                        st.done.set(true);
                    }
                    Outcome::Dismiss => st.done.set(true),
                    Outcome::Back => {
                        let _ = SetForegroundWindow(hwnd);
                        let _ = SetFocus(Some(hwnd));
                        SetCapture(hwnd);
                        // Aggiorna l'evidenziazione con la posizione attuale del mouse.
                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        let k = 96.0 / dpi as f32;
                        let h = st.hit((pt.x - wr.left) as f32 * k, (pt.y - wr.top) as f32 * k).filter(|&j| st.items[j].enabled);
                        if h.is_some() && h != Some(i) {
                            st.hover.set(h);
                            if h.map(|j| !st.items[j].sub.is_empty()).unwrap_or(false) {
                                st.open_sub.set(h);
                            }
                        }
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            if GetCapture() != hwnd && !st.done.get() && !st.child_open.get() {
                // Capture persa (altra finestra attivata): chiude.
                st.done.set(true);
            }
        }
        let _ = ReleaseCapture();
        let outcome = match st.result.get() {
            Some(id) => Outcome::Picked(id),
            None => st.outcome.get(),
        };
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(hwnd);
        drop(Box::from_raw(ptr));
        let _ = SetForegroundWindow(owner);
        outcome
    }
}

/// Punto del mouse (coordinate client del menu) in coordinate schermo.
fn to_screen(hwnd: HWND, lp: LPARAM) -> POINT {
    let mut pt = POINT { x: get_x_lparam(lp), y: get_y_lparam(lp) };
    unsafe {
        let _ = ClientToScreen(hwnd, &mut pt);
    }
    pt
}

fn rect_has(r: &RECT, p: POINT) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
        if p.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let st = &*p;
        let k = 96.0 / st.dpi as f32;
        let xy = || (get_x_lparam(lp) as f32 * k, get_y_lparam(lp) as f32 * k);
        let inside = |x: f32, y: f32| x >= 0.0 && y >= 0.0 && x < st.width && y < st.view_h;
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                st.paint(hwnd);
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = xy();
                // Sottomenu: il mouse torna sul menu superiore, su un'altra voce -> si chiude.
                if !inside(x, y) {
                    if let Some((pr, anchor)) = &st.parent {
                        let pt = to_screen(hwnd, lp);
                        if rect_has(pr, pt) && !rect_has(anchor, pt) {
                            st.outcome.set(Outcome::Back);
                            st.done.set(true);
                            return LRESULT(0);
                        }
                    }
                }
                let h = st.hit(x, y).filter(|&i| st.items[i].enabled);
                if h != st.hover.get() && (h.is_some() || inside(x, y)) {
                    st.hover.set(h);
                    if let Some(i) = h.filter(|&i| !st.items[i].sub.is_empty()) {
                        st.open_sub.set(Some(i));
                    }
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                st.opening_press.set(None);
                let (x, y) = xy();
                if !inside(x, y) {
                    let back = st.parent.as_ref().map(|(pr, _)| rect_has(pr, to_screen(hwnd, lp))).unwrap_or(false);
                    st.outcome.set(if back { Outcome::Back } else { Outcome::Dismiss });
                    st.done.set(true);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                // Rilascio del clic di apertura senza essersi spostati: la tendina resta aperta.
                // Trascinando su una voce e rilasciando, invece, la si sceglie (come i menu di
                // Windows).
                if let Some(start) = st.opening_press.take() {
                    let pt = to_screen(hwnd, lp);
                    let slop = (4 * st.dpi / 96) as i32;
                    if (pt.x - start.x).abs() <= slop && (pt.y - start.y).abs() <= slop {
                        return LRESULT(0);
                    }
                }
                let (x, y) = xy();
                if let Some(i) = st.hit(x, y) {
                    if st.items[i].enabled {
                        if st.items[i].sub.is_empty() {
                            if st.pick(hwnd, i) {
                                st.done.set(true);
                            }
                        } else {
                            st.open_sub.set(Some(i));
                        }
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = hiword(wp.0) as i16 as f32 / 120.0;
                let max = (st.content_h() - st.view_h).max(0.0);
                st.scroll.set((st.scroll.get() - delta * ITEM_H * 3.0).clamp(0.0, max));
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let hover_sub = st.hover.get().filter(|&i| st.items[i].enabled && !st.items[i].sub.is_empty());
                match VIRTUAL_KEY(wp.0 as u16) {
                    VK_ESCAPE | VK_LEFT => {
                        st.outcome.set(Outcome::Back);
                        st.done.set(true);
                    }
                    VK_MENU => st.done.set(true),
                    VK_DOWN => st.move_hover(1),
                    VK_UP => st.move_hover(-1),
                    VK_RIGHT => {
                        if let Some(i) = hover_sub {
                            st.open_sub.set(Some(i));
                        }
                    }
                    VK_RETURN | VK_SPACE => {
                        if let Some(i) = hover_sub {
                            st.open_sub.set(Some(i));
                        } else {
                            let keep = st.hover.get().filter(|&i| st.items[i].enabled).is_some_and(|i| !st.pick(hwnd, i));
                            if !keep {
                                st.done.set(true);
                            }
                        }
                    }
                    _ => {}
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_ACTIVATE if loword(wp.0) as u32 == WA_INACTIVE => {
                if !st.child_open.get() {
                    st.done.set(true);
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                if !st.child_open.get() && st.open_sub.get().is_none() {
                    st.done.set(true);
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
