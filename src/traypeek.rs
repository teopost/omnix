//! Anteprima delle sessioni aperte sopra l'icona nell'area di notifica: passando il mouse
//! sull'icona (Omnix ridotta) compaiono le miniature, aggiornate dal vivo; un clic su una
//! miniatura riapre Omnix su quella sessione.

use std::cell::RefCell;
use std::ffi::c_void;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{Align, Canvas, Font, R};
use crate::theme::{cref, pal};
use crate::thumb::Thumb;

/// Clic su una miniatura: wParam = indice della sessione (0 = prima scheda).
pub const WM_PEEK_PICK: u32 = WM_APP + 340;

const CLASS: windows::core::PCWSTR = windows::core::w!("OmnixTrayPeek");
/// Miniature mostrate al massimo.
pub const MAX: usize = 6;
const COLS: usize = 3;
const TW: f32 = 240.0;
const TH: f32 = 150.0;
const LABEL: f32 = 30.0;
const GAP: f32 = 12.0;
const PAD: f32 = 14.0;
const HDR: f32 = 34.0;

pub struct Item {
    pub title: String,
    pub thumb: Option<Thumb>,
    pub color: u32,
    pub glyph: char,
    pub status: u32,
    /// Ha finito un comando o ha suonato il campanello mentre non la guardavi.
    pub attention: bool,
}

struct State {
    main: HWND,
    hwnd: HWND,
    dpi: u32,
    canvas: Canvas,
    items: Vec<Item>,
    /// Sessioni aperte oltre a quelle mostrate.
    more: usize,
    hover: Option<usize>,
}

thread_local! {
    static PEEK: RefCell<Option<State>> = const { RefCell::new(None) };
}

pub fn register_class() {
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap().into(),
            hCursor: LoadCursorW(None, IDC_HAND).unwrap(),
            lpszClassName: CLASS,
            style: CS_DROPSHADOW,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

fn size(n: usize, more: usize) -> (f32, f32) {
    if n == 0 {
        return (300.0, HDR + 58.0);
    }
    let cols = n.min(COLS);
    let rows = n.div_ceil(COLS);
    let w = PAD * 2.0 + cols as f32 * TW + (cols - 1) as f32 * GAP;
    let h = HDR + PAD + rows as f32 * (TH + LABEL) + (rows - 1) as f32 * GAP + if more > 0 { 22.0 } else { 0.0 };
    (w, h)
}

fn cell(i: usize) -> R {
    R::new(PAD + (i % COLS) as f32 * (TW + GAP), HDR + (i / COLS) as f32 * (TH + LABEL + GAP), TW, TH)
}

pub fn is_open() -> bool {
    PEEK.with(|p| p.try_borrow().map(|s| s.is_some()).unwrap_or(true))
}

/// Rettangolo della finestra (coordinate schermo), se aperta.
pub fn rect() -> Option<RECT> {
    let hwnd = PEEK.with(|p| p.try_borrow().ok().and_then(|s| s.as_ref().map(|s| s.hwnd)))?;
    let mut rc = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rc).ok()? };
    Some(rc)
}

/// Apre l'anteprima accanto all'icona `icon` (coordinate schermo).
pub fn show(main: HWND, icon: RECT, items: Vec<Item>, more: usize) {
    close();
    unsafe {
        let center = POINT { x: (icon.left + icon.right) / 2, y: (icon.top + icon.bottom) / 2 };
        let mon = MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = windows::Win32::UI::HiDpi::GetDpiForMonitor(mon, windows::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let dpi = dx.max(96);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            CLASS,
            windows::core::w!("Omnix"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(GetModuleHandleW(None).unwrap().into()),
            None::<*const c_void>,
        ) else {
            return;
        };
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const _, 4);
        let border = cref(pal().border);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border as *const _ as *const _, 4);
        PEEK.with(|p| {
            *p.borrow_mut() = Some(State { main, hwnd, dpi, canvas: Canvas::new(hwnd), items, more, hover: None });
        });
        place(hwnd, icon, mi.rcWork, dpi);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

/// Dimensiona e posiziona la finestra vicino all'icona, dentro l'area di lavoro.
fn place(hwnd: HWND, icon: RECT, wa: RECT, dpi: u32) {
    let (n, more) = PEEK.with(|p| p.borrow().as_ref().map(|s| (s.items.len(), s.more)).unwrap_or((0, 0)));
    let (w, h) = size(n, more);
    let px = |v: f32| (v * dpi as f32 / 96.0).round() as i32;
    let (w, h, m) = (px(w), px(h), px(8.0));
    let cx = (icon.left + icon.right) / 2;
    let cy = (icon.top + icon.bottom) / 2;
    let clamp_x = |x: i32| x.min(wa.right - w - m).max(wa.left + m);
    let clamp_y = |y: i32| y.min(wa.bottom - h - m).max(wa.top + m);
    let (x, y) = if icon.top >= wa.bottom - 2 {
        (clamp_x(cx - w / 2), wa.bottom - h - m) // barra in basso
    } else if icon.bottom <= wa.top + 2 {
        (clamp_x(cx - w / 2), wa.top + m) // barra in alto
    } else if icon.left >= wa.right - 2 {
        (wa.right - w - m, clamp_y(cy - h / 2)) // barra a destra
    } else if icon.right <= wa.left + 2 {
        (wa.left + m, clamp_y(cy - h / 2)) // barra a sinistra
    } else {
        // Icona nell'area di overflow (o posizione sconosciuta): sopra il cursore.
        (clamp_x(cx - w / 2), clamp_y(icon.top - h - m))
    };
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
    }
}

/// Aggiorna le miniature (e le dimensioni, se è cambiato il numero di sessioni).
pub fn update(icon: RECT, items: Vec<Item>, more: usize) {
    let Some((hwnd, dpi, resized)) = PEEK.with(|p| {
        let mut b = p.try_borrow_mut().ok()?;
        let s = b.as_mut()?;
        let resized = s.items.len() != items.len() || (s.more > 0) != (more > 0);
        s.items = items;
        s.more = more;
        if s.hover.is_some_and(|h| h >= s.items.len()) {
            s.hover = None;
        }
        Some((s.hwnd, s.dpi, resized))
    }) else {
        return;
    };
    unsafe {
        if resized {
            let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            place(hwnd, icon, mi.rcWork, dpi);
        }
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

pub fn close() {
    let st = PEEK.with(|p| p.try_borrow_mut().ok().and_then(|mut b| b.take()));
    if let Some(st) = st {
        unsafe {
            let _ = DestroyWindow(st.hwnd);
        }
    }
}

/// Accorcia `s` con "…" finché sta in `w`.
pub fn fit(s: &str, font: Font, w: f32) -> String {
    if crate::gfx::measure(s, font) <= w {
        return s.to_string();
    }
    let mut chars: Vec<char> = s.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let t: String = chars.iter().collect::<String>() + "…";
        if crate::gfx::measure(&t, font) <= w {
            return t;
        }
    }
    String::new()
}

fn paint(st: &mut State) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(st.hwnd, &mut rc);
    }
    let w = rc.right as f32 * 96.0 / st.dpi as f32;
    let (items, more, hover) = (&st.items, st.more, st.hover);
    st.canvas.draw(rc.right as u32, rc.bottom as u32, st.dpi, |p| {
        let c = pal();
        p.clear(c.card);
        p.logo(R::new(PAD, 9.0, 18.0, 18.0));
        p.text("Omnix", R::new(PAD + 26.0, 4.0, 120.0, 28.0), Font::BodyBold, c.text, Align::Left);
        let n = items.len() + more;
        let count = match n {
            0 => String::new(),
            1 => t!("1 sessione aperta", "1 open session").to_string(),
            n => tf!("{n} sessioni aperte", "{n} open sessions"),
        };
        p.text(&count, R::new(w - PAD - 200.0, 4.0, 200.0, 28.0), Font::Small, c.text_dim, Align::Right);
        if items.is_empty() {
            p.text(t!("Nessuna sessione aperta", "No open sessions"), R::new(PAD, HDR + 2.0, w - PAD * 2.0, 22.0), Font::Body, c.text_dim, Align::Left);
            p.text(t!("Alt+Spazio per la ricerca rapida", "Alt+Space for quick search"), R::new(PAD, HDR + 24.0, w - PAD * 2.0, 20.0), Font::Small, c.text_faint, Align::Left);
            return;
        }
        for (i, it) in items.iter().enumerate() {
            let card = cell(i);
            let hov = hover == Some(i);
            p.round(card, 8.0, c.sidebar);
            match &it.thumb {
                Some(t) => {
                    let scale = (card.w / t.w as f32).min(card.h / t.h as f32);
                    let (tw, th) = (t.w as f32 * scale, t.h as f32 * scale);
                    p.clip(card, || p.bitmap(t, R::new(card.x + (card.w - tw) / 2.0, card.y + (card.h - th) / 2.0, tw, th)));
                }
                None => p.icon(it.glyph, card, Font::IconLarge, c.text_faint),
            }
            p.round_stroke(card, 8.0, if hov { c.accent } else { c.border }, if hov { 2.0 } else { 1.0 });
            if it.attention {
                p.circle(card.right() - 12.0, card.y + 12.0, 6.0, c.accent);
            }
            let ly = card.bottom() + 4.0;
            p.circle(card.x + 6.0, ly + LABEL / 2.0 - 2.0, 4.0, it.status);
            p.icon(it.glyph, R::new(card.x + 14.0, ly, 20.0, LABEL - 4.0), Font::IconSmall, it.color);
            let tw = card.w - 40.0;
            p.text(&fit(&it.title, Font::Body, tw), R::new(card.x + 38.0, ly, tw, LABEL - 4.0), Font::Body, if hov { c.accent } else { c.text }, Align::Left);
        }
        if more > 0 {
            let y = cell(items.len() - 1).bottom() + LABEL + 2.0;
            p.text(&tf!("+ altre {more} in Omnix", "+ {more} more in Omnix"), R::new(PAD, y, w - PAD * 2.0, 20.0), Font::Small, c.text_dim, Align::Right);
        }
    });
}

fn hit(st: &State, x: f32, y: f32) -> Option<usize> {
    (0..st.items.len()).find(|&i| {
        let r = cell(i);
        R::new(r.x, r.y, r.w, r.h + LABEL).contains(x, y)
    })
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                PEEK.with(|p| {
                    if let Ok(mut b) = p.try_borrow_mut() {
                        if let Some(st) = b.as_mut().filter(|s| s.hwnd == hwnd) {
                            paint(st);
                        }
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_MOUSEMOVE | WM_LBUTTONUP => {
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32);
                let picked = PEEK.with(|p| {
                    let mut b = p.try_borrow_mut().ok()?;
                    let st = b.as_mut()?;
                    let k = 96.0 / st.dpi as f32;
                    let h = hit(st, x * k, y * k);
                    if msg == WM_LBUTTONUP {
                        return h.map(|i| (st.main, i));
                    }
                    if h != st.hover {
                        st.hover = h;
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    None
                });
                if let Some((main, i)) = picked {
                    let _ = PostMessageW(Some(main), WM_PEEK_PICK, WPARAM(i), LPARAM(0));
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
