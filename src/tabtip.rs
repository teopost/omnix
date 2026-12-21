//! Tooltip delle schede delle sessioni: fermando il mouse su una scheda compare una scheda
//! informativa con indirizzo, utente, descrizione e attributi della VM (Servizi, Referente...).
//! È una finestra a sé perché deve stare sopra le sessioni (finestre figlie RDP e terminale).

use std::cell::RefCell;
use std::ffi::c_void;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{Align, Canvas, Font, R};
use crate::theme::{cref, pal};

const CLASS: windows::core::PCWSTR = windows::core::w!("OmnixTabTip");
const PAD: f32 = 12.0;
const HEAD_H: f32 = 24.0;
const SUB_H: f32 = 18.0;
const ROW_H: f32 = 21.0;
const ICON_W: f32 = 22.0;
const MAX_VALUE_W: f32 = 420.0;

pub struct Tip {
    pub title: String,
    pub glyph: char,
    pub color: u32,
    /// Protocollo, indirizzo, utente.
    pub sub: String,
    /// (icona, etichetta, valore)
    pub rows: Vec<(char, String, String)>,
}

struct State {
    hwnd: HWND,
    dpi: u32,
    canvas: Canvas,
    tip: Tip,
    label_w: f32,
}

thread_local! {
    static TIP: RefCell<Option<State>> = const { RefCell::new(None) };
}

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

/// Larghezza e altezza (DIP) e larghezza della colonna delle etichette.
fn measure(tip: &Tip) -> (f32, f32, f32) {
    let label_w = tip.rows.iter().map(|r| crate::gfx::measure(&r.1, Font::Small)).fold(0.0, f32::max).ceil() + 12.0;
    let value_w = tip.rows.iter().map(|r| crate::gfx::measure(&r.2, Font::Body)).fold(0.0, f32::max).ceil().min(MAX_VALUE_W);
    let head_w = (ICON_W + 6.0 + crate::gfx::measure(&tip.title, Font::BodyBold)).max(crate::gfx::measure(&tip.sub, Font::Small)).ceil().min(MAX_VALUE_W + 160.0);
    let rows_w = if tip.rows.is_empty() { 0.0 } else { ICON_W + label_w + value_w };
    let w = PAD * 2.0 + head_w.max(rows_w).max(200.0);
    let mut h = PAD + HEAD_H + if tip.sub.is_empty() { 0.0 } else { SUB_H } + PAD;
    if !tip.rows.is_empty() {
        h += 9.0 + tip.rows.len() as f32 * ROW_H;
    }
    (w, h, label_w)
}

/// Mostra il tooltip sotto `anchor` (rettangolo della scheda, coordinate schermo).
pub fn show(owner: HWND, anchor: RECT, tip: Tip) {
    close();
    unsafe {
        let dpi = GetDpiForWindow(owner).max(96);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOPMOST,
            CLASS,
            windows::core::w!("Omnix"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            Some(owner),
            None,
            Some(GetModuleHandleW(None).unwrap().into()),
            None::<*const c_void>,
        ) else {
            return;
        };
        let corner = DWMWCP_ROUNDSMALL;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const _, 4);
        let border = cref(pal().border);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border as *const _ as *const _, 4);
        let (w, h, label_w) = measure(&tip);
        let px = |v: f32| (v * dpi as f32 / 96.0).round() as i32;
        let (w, h, m) = (px(w), px(h), px(6.0));
        let mon = MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let wa = mi.rcWork;
        let x = anchor.left.min(wa.right - w - m).max(wa.left + m);
        let mut y = anchor.bottom + px(4.0);
        if y + h > wa.bottom - m {
            y = (anchor.top - h - px(4.0)).max(wa.top + m);
        }
        TIP.with(|t| {
            *t.borrow_mut() = Some(State { hwnd, dpi, canvas: Canvas::new(hwnd), tip, label_w });
        });
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

pub fn close() {
    let st = TIP.with(|t| t.try_borrow_mut().ok().and_then(|mut b| b.take()));
    if let Some(st) = st {
        unsafe {
            let _ = DestroyWindow(st.hwnd);
        }
    }
}

fn paint(st: &mut State) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(st.hwnd, &mut rc);
    }
    let w = rc.right as f32 * 96.0 / st.dpi as f32;
    let (tip, label_w) = (&st.tip, st.label_w);
    st.canvas.draw(rc.right as u32, rc.bottom as u32, st.dpi, |p| {
        let c = pal();
        p.clear(c.card);
        let inner = w - PAD * 2.0;
        let mut y = PAD;
        p.icon(tip.glyph, R::new(PAD, y, 20.0, HEAD_H), Font::Icon, tip.color);
        p.text(&crate::traypeek::fit(&tip.title, Font::BodyBold, inner - ICON_W - 6.0), R::new(PAD + ICON_W + 6.0, y, inner - ICON_W - 6.0, HEAD_H), Font::BodyBold, c.text, Align::Left);
        y += HEAD_H;
        if !tip.sub.is_empty() {
            p.text(&crate::traypeek::fit(&tip.sub, Font::Small, inner), R::new(PAD, y, inner, SUB_H), Font::Small, c.text_dim, Align::Left);
            y += SUB_H;
        }
        if tip.rows.is_empty() {
            return;
        }
        y += 4.0;
        p.hline(PAD, w - PAD, y, c.border);
        y += 5.0;
        let vx = PAD + ICON_W + label_w;
        let vw = w - PAD - vx;
        for (g, label, value) in &tip.rows {
            p.icon(*g, R::new(PAD, y, 16.0, ROW_H), Font::IconSmall, c.text_faint);
            p.text(label, R::new(PAD + ICON_W, y, label_w, ROW_H), Font::Small, c.text_dim, Align::Left);
            p.text(&crate::traypeek::fit(value, Font::Body, vw), R::new(vx, y, vw, ROW_H), Font::Body, c.text, Align::Left);
            y += ROW_H;
        }
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                TIP.with(|t| {
                    if let Ok(mut b) = t.try_borrow_mut() {
                        if let Some(st) = b.as_mut().filter(|s| s.hwnd == hwnd) {
                            paint(st);
                        }
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
