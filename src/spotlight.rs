//! Ricerca rapida globale (Alt+Spazio) in stile Spotlight: finestra flottante con campo di
//! ricerca e risultati. Invio apre la connessione nella finestra principale o, se è già
//! aperta, porta in primo piano quella sessione; Ctrl+Invio apre comunque una nuova sessione.
//! Maiusc+frecce o Maiusc+clic selezionano più righe (Invio le apre tutte); il tasto destro
//! mostra il menu della connessione nella finestra principale.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{glyph, Align, Canvas, Font, R};
use crate::store::Protocol;
use crate::theme::{self, cref, pal};
use crate::util::*;

/// Inviato alla finestra principale quando si sceglie una connessione: wParam = id,
/// lParam = 1 per aprire una nuova sessione anche se ce n'è già una.
pub const WM_SPOTLIGHT_PICK: u32 = WM_APP + 310;
/// Tasto destro su un risultato: menu contestuale nella finestra principale.
/// wParam = 1 se è uno spazio di lavoro, lParam = Box<Vec<u64>> (connessioni selezionate).
pub const WM_SPOTLIGHT_MENU: u32 = WM_APP + 311;

#[derive(Clone)]
pub struct Entry {
    pub id: u64,
    pub name: String,
    pub host: String,
    pub group: String,
    pub protocol: Protocol,
    /// Testo aggiuntivo su cui cercare (IP, referente, servizi…).
    pub extra: String,
    pub last_used: u64,
    pub dim: bool,
    /// Sessioni già aperte per questa connessione e se almeno una è connessa.
    pub open: usize,
    pub connected: bool,
    /// Spazio di lavoro (id = id dello spazio): si aprono tutte le sue connessioni.
    pub workspace: bool,
    /// Descrizione della connessione (mostrata e cercata).
    pub desc: String,
}

const W: f32 = 640.0;
const SEARCH_H: f32 = 60.0;
const ROW_H: f32 = 52.0;
const MAX_ROWS: usize = 8;
const ID_EDIT: i32 = 10;

struct State {
    main: HWND,
    hwnd: Cell<HWND>,
    edit: Cell<HWND>,
    font: HFONT,
    brush: HBRUSH,
    dpi: u32,
    canvas: RefCell<Canvas>,
    all: Vec<Entry>,
    results: RefCell<Vec<usize>>,
    sel: Cell<usize>,
    /// Inizio della selezione multipla (Maiusc): selezionate le righe tra `anchor` e `sel`.
    anchor: Cell<usize>,
    hover: Cell<Option<usize>>,
}

thread_local! {
    static CURRENT: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}

const CLASS: PCWSTR = windows::core::w!("OmnixSpotlight");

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

/// Punteggio di corrispondenza (0 = esclusa). Tutte le parole cercate devono comparire.
fn score(e: &Entry, q: &str) -> u32 {
    if q.is_empty() {
        return 1;
    }
    let name = e.name.to_lowercase();
    let host = e.host.to_lowercase();
    let group = e.group.to_lowercase();
    let extra = format!("{} {}", e.extra, e.desc).to_lowercase();
    let mut total = 0;
    for word in q.split_whitespace() {
        let s = if name.starts_with(word) {
            100
        } else if name.split(|c: char| !c.is_alphanumeric()).any(|p| p.starts_with(word)) {
            70
        } else if name.contains(word) {
            50
        } else if host.starts_with(word) {
            40
        } else if host.contains(word) {
            30
        } else if group.contains(word) {
            15
        } else if extra.contains(word) {
            10
        } else {
            return 0;
        };
        total += s;
    }
    total
}

impl State {
    fn filter(&self) {
        let q = get_text(self.edit.get()).trim().to_lowercase();
        let mut scored: Vec<(u32, u64, usize)> = self
            .all
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                let s = score(e, &q);
                if s == 0 || (q.is_empty() && e.last_used == 0) {
                    None
                } else {
                    Some((s, e.last_used, i))
                }
            })
            .collect();
        // A parità di punteggio vincono le connessioni usate più di recente.
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(self.all[a.2].name.to_lowercase().cmp(&self.all[b.2].name.to_lowercase())));
        *self.results.borrow_mut() = scored.into_iter().take(MAX_ROWS).map(|t| t.2).collect();
        self.sel.set(0);
        self.anchor.set(0);
        self.relayout();
    }

    /// Righe selezionate (intervallo tra ancora e cursore).
    fn range(&self) -> std::ops::RangeInclusive<usize> {
        let (a, b) = (self.anchor.get(), self.sel.get());
        a.min(b)..=a.max(b)
    }

    /// Sposta il cursore; con `extend` (Maiusc) allarga la selezione, altrimenti la azzera.
    fn move_to(&self, n: usize, extend: bool) {
        self.sel.set(n);
        if !extend {
            self.anchor.set(n);
        }
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd.get()), None, false);
        }
    }

    fn px(&self, v: f32) -> i32 {
        (v * self.dpi as f32 / 96.0).round() as i32
    }

    fn height(&self) -> f32 {
        let n = self.results.borrow().len();
        let q = get_text(self.edit.get());
        let body = if n > 0 { n as f32 * ROW_H + 16.0 } else { 44.0 };
        SEARCH_H + body + if q.trim().is_empty() && n > 0 { 26.0 } else { 0.0 }
    }

    fn relayout(&self) {
        let hwnd = self.hwnd.get();
        unsafe {
            let mut rc = RECT::default();
            let _ = GetWindowRect(hwnd, &mut rc);
            let _ = SetWindowPos(hwnd, None, rc.left, rc.top, self.px(W), self.px(self.height()), SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE);
            // Ridisegno immediato: la parte nuova della finestra non deve mostrare, nemmeno per un
            // attimo, quello che c'è sotto.
            let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_ERASENOW | RDW_UPDATENOW);
        }
    }

    /// `new_session`: apre un'altra sessione anche se la connessione è già aperta.
    /// Con più righe selezionate si aprono tutte.
    fn pick(&self, new_session: bool) {
        let res = self.results.borrow();
        for n in self.range() {
            let Some(&i) = res.get(n) else { continue };
            let id = self.all[i].id;
            let kind = if self.all[i].workspace { 2 } else { new_session as isize };
            unsafe {
                let _ = PostMessageW(Some(self.main), WM_SPOTLIGHT_PICK, WPARAM(id as usize), LPARAM(kind));
            }
        }
        drop(res);
        self.close();
    }

    /// Tasto destro sulla riga `n`: se fa parte della selezione multipla il menu vale per
    /// tutte le connessioni selezionate, altrimenti solo per quella.
    fn menu(&self, n: usize) {
        if !self.range().contains(&n) {
            self.move_to(n, false);
        }
        let res = self.results.borrow();
        let Some(&first) = res.get(n) else { return };
        let ws = self.all[first].workspace;
        let ids: Vec<u64> = if ws {
            vec![self.all[first].id]
        } else {
            let mut v = vec![self.all[first].id];
            for k in self.range() {
                if let Some(&i) = res.get(k) {
                    if !self.all[i].workspace && !v.contains(&self.all[i].id) {
                        v.push(self.all[i].id);
                    }
                }
            }
            v
        };
        drop(res);
        // Prima si chiude la ricerca: il menu appare sulla finestra principale.
        self.close();
        unsafe {
            let _ = PostMessageW(Some(self.main), WM_SPOTLIGHT_MENU, WPARAM(ws as usize), LPARAM(Box::into_raw(Box::new(ids)) as isize));
        }
    }

    fn close(&self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd.get());
        }
    }

    fn rows_top(&self) -> f32 {
        let q = get_text(self.edit.get());
        SEARCH_H + 8.0 + if q.trim().is_empty() && !self.results.borrow().is_empty() { 26.0 } else { 0.0 }
    }

    fn paint(&self) {
        let hwnd = self.hwnd.get();
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut rc);
        }
        let c = pal();
        let q = get_text(self.edit.get());
        self.canvas.borrow_mut().draw(rc.right as u32, rc.bottom as u32, self.dpi, |p| {
            p.clear(c.card);
            p.icon(glyph::SEARCH, R::new(18.0, 0.0, 28.0, SEARCH_H), Font::Icon, c.text_dim);
            p.hline(0.0, W, SEARCH_H - 1.0, c.border);
            let res = self.results.borrow();
            let mut y = self.rows_top();
            if q.trim().is_empty() && !res.is_empty() {
                p.text(t!("USATE DI RECENTE", "RECENTLY USED"), R::new(22.0, SEARCH_H + 6.0, 300.0, 20.0), Font::SmallBold, c.text_faint, Align::Left);
            }
            if res.is_empty() {
                let msg = if q.trim().is_empty() { t!("Scrivi per cercare tra le connessioni", "Type to search your connections") } else { t!("Nessuna connessione trovata", "No connections found") };
                p.text(msg, R::new(22.0, SEARCH_H, W - 44.0, 44.0), Font::Body, c.text_faint, Align::Left);
            }
            for (n, &i) in res.iter().enumerate() {
                let e = &self.all[i];
                let r = R::new(8.0, y, W - 16.0, ROW_H - 4.0);
                if n == self.sel.get() {
                    p.round(r, 8.0, c.selected);
                    p.round(R::new(r.x + 2.0, r.y + 12.0, 3.0, r.h - 24.0), 1.5, c.accent);
                } else if self.range().contains(&n) {
                    p.round(r, 8.0, c.selected);
                } else if self.hover.get() == Some(n) {
                    p.round(r, 8.0, c.hover);
                }
                let col = if e.workspace {
                    c.accent
                } else if e.dim {
                    c.text_faint
                } else {
                    match e.protocol {
                        Protocol::Rdp => c.rdp,
                        Protocol::Ssh => c.ssh,
                        Protocol::Vnc => c.vnc,
                        Protocol::Local => c.local,
                    }
                };
                let b = R::new(r.x + 12.0, r.y + 8.0, 32.0, 32.0);
                p.round_a(b, 9.0, col, 0.16);
                let g = match e.protocol {
                    _ if e.workspace => glyph::GRID,
                    Protocol::Rdp => glyph::MONITOR,
                    Protocol::Ssh => glyph::TERMINAL,
                    Protocol::Vnc => glyph::VNC,
                    Protocol::Local => glyph::LOCAL_TERM,
                };
                p.icon(g, b, Font::Icon, col);
                p.text(&e.name, R::new(r.x + 56.0, r.y + 5.0, r.w - 200.0, 22.0), Font::BodyBold, if e.dim { c.text_dim } else { c.text }, Align::Left);
                let mut sub = if e.group.is_empty() { e.host.clone() } else { format!("{}  ·  {}", e.host, e.group.replace('/', " › ")) };
                if !e.desc.is_empty() {
                    sub = format!("{}  ·  {sub}", e.desc);
                }
                p.text(&sub, R::new(r.x + 56.0, r.y + 25.0, r.w - 120.0, 18.0), Font::Small, c.text_dim, Align::Left);
                let tag = if e.workspace { t!("Spazio", "Space") } else { e.protocol.label() };
                p.text(tag, R::new(r.right() - 60.0, r.y, 48.0, r.h), Font::SmallBold, c.text_faint, Align::Right);
                if e.open > 0 {
                    // Già aperta: pastiglia con pallino di stato accanto al nome.
                    let label = if e.open == 1 { t!("aperta", "open").to_string() } else { tf!("{} aperte", "{} open", e.open) };
                    let nw = crate::gfx::measure(&e.name, Font::BodyBold).min(r.w - 330.0);
                    let lw = crate::gfx::measure(&label, Font::SmallBold) + 26.0;
                    let pill = R::new(r.x + 56.0 + nw + 10.0, r.y + 7.0, lw, 20.0);
                    let dot = if e.connected { c.ok } else { c.warn };
                    p.round_a(pill, 10.0, dot, 0.16);
                    p.circle(pill.x + 10.0, pill.y + pill.h / 2.0, 3.5, dot);
                    p.text(&label, R::new(pill.x + 18.0, pill.y, lw - 22.0, pill.h), Font::SmallBold, dot, Align::Left);
                }
                let count = self.range().count();
                if n == self.sel.get() && count > 1 {
                    p.text(&tf!("Invio apre tutte ({count})", "Enter opens all ({count})"), R::new(r.right() - 290.0, r.y, 220.0, r.h), Font::Small, c.text_faint, Align::Right);
                } else if n == self.sel.get() {
                    if e.open > 0 {
                        p.text(t!("Invio vai  ·  Ctrl+Invio nuova", "Enter go  ·  Ctrl+Enter new"), R::new(r.right() - 290.0, r.y, 220.0, r.h), Font::Small, c.text_faint, Align::Right);
                    } else {
                        p.text(t!("Invio ↵", "Enter ↵"), R::new(r.right() - 140.0, r.y, 70.0, r.h), Font::Small, c.text_faint, Align::Right);
                    }
                }
                y += ROW_H;
            }
        });
    }

    fn row_at(&self, y: f32) -> Option<usize> {
        let top = self.rows_top();
        if y < top {
            return None;
        }
        let n = ((y - top) / ROW_H) as usize;
        if n < self.results.borrow().len() {
            Some(n)
        } else {
            None
        }
    }
}

/// Mostra la ricerca rapida (o la chiude se è già aperta).
pub fn toggle(main: HWND, entries: Vec<Entry>) {
    let existing = CURRENT.with(|c| c.get());
    if !existing.is_invalid() && unsafe { IsWindow(Some(existing)) }.as_bool() {
        unsafe {
            let _ = DestroyWindow(existing);
        }
        return;
    }
    unsafe {
        // Monitor con il cursore: lì compare la finestra.
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let _ = windows::Win32::UI::HiDpi::GetDpiForMonitor(mon, windows::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        let dpi = dpi_x.max(96);
        let wa = mi.rcWork;

        let face = w("Segoe UI Variable Display");
        let font = CreateFontW(-(20 * dpi as i32 / 96), 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_TT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, face.pcwstr());
        let st = Box::new(State {
            main,
            hwnd: Cell::new(HWND::default()),
            edit: Cell::new(HWND::default()),
            font,
            brush: CreateSolidBrush(cref(pal().card)),
            dpi,
            canvas: RefCell::new(Canvas::new(HWND::default())),
            all: entries,
            results: RefCell::new(Vec::new()),
            sel: Cell::new(0),
            anchor: Cell::new(0),
            hover: Cell::new(None),
        });
        let px = |v: f32| (v * dpi as f32 / 96.0).round() as i32;
        let x = wa.left + ((wa.right - wa.left) - px(W)) / 2;
        let y = wa.top + (wa.bottom - wa.top) / 5;
        let ptr = Box::into_raw(st);
        let title = w(t!("Omnix - Ricerca rapida", "Omnix - Quick search"));
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS,
            title.pcwstr(),
            WS_POPUP | WS_CLIPCHILDREN,
            x,
            y,
            px(W),
            px(SEARCH_H + 44.0),
            None,
            None,
            Some(GetModuleHandleW(None).unwrap().into()),
            Some(ptr as *const c_void),
        ) else {
            drop(Box::from_raw(ptr));
            return;
        };
        let st = &*ptr;
        st.hwnd.set(hwnd);
        *st.canvas.borrow_mut() = Canvas::new(hwnd);
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const _, 4);
        let border = cref(pal().border);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border as *const _ as *const _, 4);
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            windows::core::w!("EDIT"),
            PCWSTR::null(),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            px(56.0),
            px((SEARCH_H - 28.0) / 2.0),
            px(W - 76.0),
            px(28.0),
            Some(hwnd),
            Some(HMENU(ID_EDIT as isize as *mut c_void)),
            Some(GetModuleHandleW(None).unwrap().into()),
            None,
        )
        .unwrap_or_default();
        send(edit, WM_SETFONT, font.0 as usize, 1);
        let cue = w(t!("Cerca connessioni… (nome, host, IP, cartella)", "Search connections… (name, host, IP, folder)"));
        send(edit, EM_SETCUEBANNER, 1, cue.0.as_ptr() as isize);
        theme::style_control(edit, theme::ControlKind::Edit);
        let _ = SetWindowSubclass(edit, Some(edit_subclass), 1, ptr as usize);
        st.edit.set(edit);
        st.filter();
        CURRENT.with(|c| c.set(hwnd));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(edit));
    }
}

unsafe extern "system" fn edit_subclass(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, data: usize) -> LRESULT {
    unsafe {
        let st = &*(data as *const State);
        match msg {
            WM_KEYDOWN => match VIRTUAL_KEY(wp.0 as u16) {
                VK_DOWN | VK_UP => {
                    let n = st.results.borrow().len();
                    let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                    if n > 0 {
                        let cur = st.sel.get();
                        let down = VIRTUAL_KEY(wp.0 as u16) == VK_DOWN;
                        // Con Maiusc la selezione si allarga senza ricominciare dall'altro capo.
                        let next = match (down, shift) {
                            (true, true) => (cur + 1).min(n - 1),
                            (false, true) => cur.saturating_sub(1),
                            (true, false) => (cur + 1) % n,
                            (false, false) => (cur + n - 1) % n,
                        };
                        st.move_to(next, shift);
                    }
                    return LRESULT(0);
                }
                VK_RETURN => {
                    st.pick(GetKeyState(VK_CONTROL.0 as i32) < 0);
                    return LRESULT(0);
                }
                VK_ESCAPE => {
                    st.close();
                    return LRESULT(0);
                }
                _ => {}
            },
            // Invio, Esc e Ctrl+Invio (che arriva come LF): niente "ding" né caratteri.
            WM_CHAR if wp.0 == 0x0D || wp.0 == 0x0A || wp.0 == 0x1B => return LRESULT(0),
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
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
        match msg {
            WM_ERASEBKGND => {
                // Sfondo del colore della scheda (lo stesso del disegno D2D): niente residui sotto.
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                FillRect(HDC(wp.0 as *mut c_void), &rc, st.brush);
                LRESULT(1)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                st.paint();
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wp.0 as *mut c_void);
                SetTextColor(hdc, cref(pal().text));
                SetBkColor(hdc, cref(pal().card));
                LRESULT(st.brush.0 as isize)
            }
            WM_COMMAND => {
                if loword(wp.0) as i32 == ID_EDIT && hiword(wp.0) as u32 == EN_CHANGE {
                    st.filter();
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let h = st.row_at(get_y_lparam(lp) as f32 * k);
                if h != st.hover.get() {
                    st.hover.set(h);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                if let Some(n) = st.row_at(get_y_lparam(lp) as f32 * k) {
                    if wp.0 & 0x0004 != 0 {
                        // MK_SHIFT: Maiusc+clic allarga la selezione, non apre.
                        st.move_to(n, true);
                        let _ = SetFocus(Some(st.edit.get()));
                    } else {
                        st.move_to(n, false);
                        st.pick(wp.0 & 0x0008 != 0); // MK_CONTROL: Ctrl+clic = nuova sessione
                    }
                } else {
                    let _ = SetFocus(Some(st.edit.get()));
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                if let Some(n) = st.row_at(get_y_lparam(lp) as f32 * k) {
                    st.menu(n);
                }
                LRESULT(0)
            }
            WM_ACTIVATE if loword(wp.0) as u32 == WA_INACTIVE => {
                // Clic altrove: si chiude, come Spotlight.
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_NCDESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                CURRENT.with(|c| c.set(HWND::default()));
                let st = Box::from_raw(p as *mut State);
                let _ = DeleteObject(st.font.into());
                let _ = DeleteObject(st.brush.into());
                drop(st);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
