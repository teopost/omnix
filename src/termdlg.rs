//! Finestre per l'aspetto dei terminali: impostazioni globali con anteprima e campi
//! di personalizzazione per la singola connessione.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::form::*;
use crate::gfx::{Painter, R};
use crate::termstyle::{monospace_fonts, scheme_labels, scheme_names, size_label, CursorKind, TermOverride, TermStyle, SIZES};


const ID_SCHEME: i32 = 400;
const ID_FONT: i32 = 401;
const ID_SIZE: i32 = 402;
const ID_CURSOR: i32 = 403;
const ID_BOLD: i32 = 404;
const ID_SCROLL: i32 = 405;
const ID_PREVIEW: i32 = 406;
const ID_RESET: i32 = 407;

const SEL_CHANGE: u32 = 1;

/// Indice della dimensione più vicina in [`SIZES`].
fn size_index(size: f32) -> usize {
    SIZES
        .iter()
        .enumerate()
        .min_by(|a, b| (a.1 - size).abs().total_cmp(&(b.1 - size).abs()))
        .map(|(i, _)| i)
        .unwrap_or(0)
}

/// Impostazioni globali dei terminali. Restituisce il nuovo stile se confermato.
pub fn edit_global(owner: HWND, current: &TermStyle) -> Option<TermStyle> {
    const W: i32 = 600;
    let schemes = scheme_names();
    let fonts = monospace_fonts();
    let scheme_items = scheme_labels();
    let mut font_items = vec![tf!("Automatico ({})", "Automatic ({})", crate::termstyle::default_font())];
    font_items.extend(fonts.iter().cloned());
    let size_items: Vec<String> = SIZES.iter().map(|s| size_label(*s)).collect();
    let cursor_items: Vec<String> = CursorKind::ALL.iter().map(|c| c.label().to_string()).collect();

    let mut f = Form::new(owner, t!("Aspetto terminale", "Terminal appearance"), W, 560);
    f.set_y(20);
    f.custom(ID_PREVIEW, 176.0, preview(current.clone()));
    let scheme_sel = schemes.iter().position(|s| s.eq_ignore_ascii_case(&current.scheme)).unwrap_or(0);
    let first = f.row_combo_s(t!("Schema colori", "Color scheme"), ID_SCHEME, &scheme_items, scheme_sel);
    let font_sel = fonts.iter().position(|s| s.eq_ignore_ascii_case(&current.font)).map(|i| i + 1).unwrap_or(0);
    f.row_combo_s("Font", ID_FONT, &font_items, font_sel);
    f.row_combo_s(t!("Dimensione", "Size"), ID_SIZE, &size_items, size_index(current.size));
    let cur_sel = CursorKind::ALL.iter().position(|c| *c == current.cursor).unwrap_or(0);
    f.row_combo_s(t!("Cursore", "Cursor"), ID_CURSOR, &cursor_items, cur_sel);
    let sb = f.row_edit(t!("Righe di cronologia", "Scrollback lines"), ID_SCROLL, &current.scrollback.to_string(), ES_NUMBER as u32);
    let _ = sb;
    f.row_check(t!("Testo in grassetto con colori brillanti", "Show bold text in bright colors"), ID_BOLD, current.bold_bright);
    f.note_line(t!(
        "Vale per tutte le sessioni SSH; ogni connessione può avere schema, font e dimensione propri (Modifica › Opzioni). Ctrl+rotellina nel terminale ingrandisce o riduce temporaneamente il testo.",
        "Applies to all SSH sessions; each connection can have its own scheme, font and size (Edit › Options). Ctrl+mouse wheel in the terminal temporarily zooms the text in or out."
    ));
    f.buttons_custom(&[(ID_RESET, t!("Predefiniti", "Defaults")), (IDOK_, t!("Salva", "Save")), (IDCANCEL_, t!("Annulla", "Cancel"))], W);
    f.fit_height(W);

    let read = {
        let fonts = fonts.clone();
        move |f: &Form| -> TermStyle {
            let font_sel = f.combo_sel(ID_FONT);
            TermStyle {
                scheme: schemes.get(f.combo_sel(ID_SCHEME)).cloned().unwrap_or_default(),
                font: if font_sel == 0 { String::new() } else { fonts.get(font_sel - 1).cloned().unwrap_or_default() },
                size: SIZES.get(f.combo_sel(ID_SIZE)).copied().unwrap_or(TermStyle::default().size),
                cursor: CursorKind::ALL.get(f.combo_sel(ID_CURSOR)).copied().unwrap_or_default(),
                bold_bright: f.checked(ID_BOLD),
                scrollback: f.text(ID_SCROLL).trim().parse().unwrap_or(20000u32).clamp(100, 200_000),
            }
        }
    };
    let result = std::rc::Rc::new(std::cell::RefCell::new(None::<TermStyle>));
    let res = result.clone();
    f.set_command(Box::new(move |f: &Form, id, code| match id {
        ID_SCHEME | ID_FONT | ID_SIZE | ID_CURSOR if code == SEL_CHANGE => f.set_custom(ID_PREVIEW, preview(read(f))),
        ID_BOLD => f.set_custom(ID_PREVIEW, preview(read(f))),
        ID_RESET => {
            let d = TermStyle::default();
            // Si ricrea il form con i valori predefiniti: più semplice che reimpostare ogni campo.
            *res.borrow_mut() = Some(d);
            f.close(ID_RESET);
        }
        IDOK_ => {
            *res.borrow_mut() = Some(read(f));
            f.close(IDOK_);
        }
        IDCANCEL_ => f.close(IDCANCEL_),
        _ => {}
    }));
    let r = f.run_modal(owner, first);
    drop(f);
    let chosen = result.borrow_mut().take();
    match r {
        IDOK_ => chosen,
        ID_RESET => {
            // Riapre la finestra con i valori predefiniti, da confermare con Salva.
            edit_global(owner, &chosen.unwrap_or_default())
        }
        _ => None,
    }
}

/// Anteprima del terminale con lo stile indicato.
pub fn preview(st: TermStyle) -> Box<dyn Fn(&Painter, R)> {
    let face = st.font_face();
    Box::new(move |p: &Painter, r: R| {
        let sc = st.scheme();
        p.round(r, 8.0, sc.bg);
        // Dimensione reale, limitata perché l'anteprima resti leggibile nella finestra.
        let size = (st.size * 96.0 / 72.0).min(19.0);
        let lh = (size * 1.32).round();
        let x0 = r.x + 14.0;
        let mut y = r.y + 12.0;
        let bold_c = |i: usize| if st.bold_bright && i < 8 { sc.ansi[i + 8] } else { sc.ansi[i] };
        let lines: Vec<Vec<(&str, u32, bool)>> = vec![
            vec![("admin@server", bold_c(2), true), (":", sc.fg, false), ("~/app", bold_c(4), true), ("$ ", sc.fg, false), ("ls -l", sc.fg, false)],
            vec![("drwxr-xr-x 5 admin    4096 ", sc.fg, false), ("config", bold_c(4), true)],
            vec![("-rwxr-xr-x 1 admin    8192 ", sc.fg, false), ("deploy.sh", bold_c(2), true)],
            vec![("-rw-r--r-- 1 admin     812 README.md", sc.fg, false)],
            vec![(t!("ERRORE", "ERROR"), sc.ansi[1], true), (t!(" connessione rifiutata  ", " connection refused  "), sc.fg, false), (t!("avviso", "warning"), sc.ansi[3], false), (t!(" disco 91%", " disk 91%"), sc.fg, false)],
        ];
        for line in &lines {
            let mut x = x0;
            for (t, c, b) in line {
                x += p.text_font(t, x, y, &face, size, *b, *c);
            }
            y += lh;
        }
        // Prompt con cursore
        let mut x = x0;
        x += p.text_font("admin@server", x, y, &face, size, true, bold_c(2));
        x += p.text_font(":~$ ", x, y, &face, size, false, sc.fg);
        let cw = p.text_font(" ", x, y, &face, size, false, sc.fg).max(4.0);
        let cr = match st.cursor {
            CursorKind::Block => R::new(x, y + 1.0, cw, lh - 2.0),
            CursorKind::Bar => R::new(x, y + 1.0, 2.0, lh - 2.0),
            CursorKind::Underline => R::new(x, y + lh - 3.0, cw, 2.0),
        };
        p.fill(cr, sc.cursor);
        // I 16 colori della palette
        let sw = ((r.w - 28.0) / 16.0).floor();
        let sy = r.bottom() - 22.0;
        for (i, c) in sc.ansi.iter().enumerate() {
            p.round(R::new(x0 + i as f32 * sw, sy, sw - 3.0, 10.0), 2.0, *c);
        }
    })
}

/// Voci "Predefinito" + valori per i campi di personalizzazione di una connessione.
/// `schemes` contiene i nomi da mostrare (tradotti); per confrontare con i valori salvati
/// usare [`scheme_names`] con indice - 1.
pub struct OverrideChoices {
    pub schemes: Vec<String>,
    pub fonts: Vec<String>,
}

impl OverrideChoices {
    pub fn new(global: &TermStyle) -> OverrideChoices {
        let mut schemes = vec![tf!("Predefinito ({})", "Default ({})", global.scheme().label())];
        schemes.extend(scheme_labels());
        let mut fonts = vec![tf!("Predefinito ({})", "Default ({})", global.font_face())];
        fonts.extend(monospace_fonts());
        OverrideChoices { schemes, fonts }
    }
}

pub fn size_choices(global: &TermStyle) -> Vec<String> {
    let mut v = vec![tf!("Predefinita ({})", "Default ({})", size_label(global.size))];
    v.extend(SIZES.iter().map(|s| size_label(*s)));
    v
}

/// Aggiunge al form i campi di personalizzazione della connessione.
pub fn add_override_rows(f: &mut Form, ids: (i32, i32, i32), global: &TermStyle, o: &TermOverride) {
    let ch = OverrideChoices::new(global);
    let sizes = size_choices(global);
    let s_sel = scheme_names().iter().position(|s| s.eq_ignore_ascii_case(&o.scheme)).map(|i| i + 1).unwrap_or(0);
    let f_sel = ch.fonts.iter().skip(1).position(|s| s.eq_ignore_ascii_case(&o.font)).map(|i| i + 1).unwrap_or(0);
    let z_sel = if o.size > 0.0 { size_index(o.size) + 1 } else { 0 };
    f.row_combo_s(t!("Colori", "Colors"), ids.0, &ch.schemes, s_sel);
    f.row_combo_s("Font", ids.1, &ch.fonts, f_sel);
    f.row_combo_s(t!("Dimensione", "Size"), ids.2, &sizes, z_sel);
}

/// Legge i campi aggiunti da [`add_override_rows`].
pub fn read_override(f: &Form, ids: (i32, i32, i32)) -> TermOverride {
    let schemes = scheme_names();
    let fonts = monospace_fonts();
    let s = f.combo_sel(ids.0);
    let fo = f.combo_sel(ids.1);
    let z = f.combo_sel(ids.2);
    TermOverride {
        scheme: if s == 0 { String::new() } else { schemes.get(s - 1).cloned().unwrap_or_default() },
        font: if fo == 0 { String::new() } else { fonts.get(fo - 1).cloned().unwrap_or_default() },
        size: if z == 0 { 0.0 } else { SIZES.get(z - 1).copied().unwrap_or(0.0) },
    }
}
