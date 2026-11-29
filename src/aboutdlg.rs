//! Finestra "Informazioni su Omnix": versione, autori, componenti e cartella dati.

use windows::Win32::Foundation::HWND;

use crate::form::*;
use crate::gfx::{glyph, Align, Font, Painter, R};
use crate::theme::pal;

const ID_HEADER: i32 = 500;
const ID_AUTHORS: i32 = 501;
const ID_PARTS: i32 = 502;
const ID_DATA: i32 = 503;
const ID_OPEN: i32 = 510;
const ID_CLOSE: i32 = 511;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Data di compilazione (AAAA-MM-GG), impostata da build.rs.
pub const BUILD_DATE: &str = env!("OMNIX_BUILD_DATE");

/// Righe "etichetta — valore" con icona, nello stile delle schede della Dashboard.
fn rows(p: &Painter, r: R, items: &[(char, &str, String)]) {
    let c = pal();
    p.round(r, 10.0, c.card);
    p.round_stroke(r, 10.0, c.border, 1.0);
    let row_h = (r.h - 12.0) / items.len() as f32;
    for (i, (g, label, value)) in items.iter().enumerate() {
        let y = r.y + 6.0 + i as f32 * row_h;
        if i > 0 {
            p.hline(r.x + 14.0, r.right() - 14.0, y, c.border);
        }
        p.icon(*g, R::new(r.x + 14.0, y, 22.0, row_h), Font::IconSmall, c.text_dim);
        p.text(label, R::new(r.x + 46.0, y, 150.0, row_h), Font::Body, c.text_dim, Align::Left);
        p.text(value, R::new(r.x + 200.0, y, r.w - 214.0, row_h), Font::Body, c.text, Align::Left);
    }
}

pub fn show(owner: HWND, data_path: &str) {
    const W: i32 = 600;
    let mut f = Form::new(owner, t!("Informazioni su Omnix", "About Omnix"), W, 600);

    // Intestazione: logo, nome, descrizione e versione.
    f.custom(
        ID_HEADER,
        96.0,
        Box::new(|p, r| {
            let c = pal();
            p.logo(R::new(r.x, r.y + 8.0, 72.0, 72.0));
            p.text("Omnix", R::new(r.x + 92.0, r.y + 6.0, r.w - 92.0, 34.0), Font::Title, c.text, Align::Left);
            p.text(t!("Gestore di connessioni remote RDP e SSH per Windows", "RDP and SSH remote connection manager for Windows"), R::new(r.x + 92.0, r.y + 40.0, r.w - 92.0, 20.0), Font::Body, c.text_dim, Align::Left);
            let ver = tf!("Versione {VERSION}  ·  build {BUILD_DATE}", "Version {VERSION}  ·  build {BUILD_DATE}");
            let vw = crate::gfx::measure(&ver, Font::SmallBold) + 24.0;
            let pill = R::new(r.x + 92.0, r.y + 66.0, vw, 22.0);
            p.round_a(pill, 11.0, c.accent, 0.16);
            p.text(&ver, pill, Font::SmallBold, c.accent, Align::Center);
        }),
    );

    f.section(t!("Autori", "Authors"));
    f.custom(
        ID_AUTHORS,
        92.0,
        Box::new(|p, r| {
            rows(
                p,
                r,
                &[
                    (glyph::PERSON, t!("Autore", "Author"), "Stefano Teodorani".into()),
                    (glyph::INFO, t!("Sviluppato con", "Built with"), "Claude (Anthropic)".into()),
                ],
            )
        }),
    );

    f.section(t!("Componenti", "Components"));
    f.custom(
        ID_PARTS,
        182.0,
        Box::new(|p, r| {
            rows(
                p,
                r,
                &[
                    (glyph::MONITOR, t!("Desktop remoto", "Remote desktop"), t!("Controllo ActiveX Microsoft RDP (mstscax.dll)", "Microsoft RDP ActiveX control (mstscax.dll)").into()),
                    (glyph::TERMINAL, "SSH", t!("OpenSSH di Windows in ConPTY", "Windows OpenSSH in ConPTY").into()),
                    (glyph::NOTE, t!("Terminale", "Terminal"), "alacritty_terminal".into()),
                    (glyph::PALETTE, t!("Interfaccia", "Interface"), t!("Rust, Win32, Direct2D e DirectWrite", "Rust, Win32, Direct2D and DirectWrite").into()),
                ],
            )
        }),
    );

    f.section(t!("Dati", "Data"));
    let path = data_path.to_string();
    f.custom(
        ID_DATA,
        92.0,
        Box::new(move |p, r| {
            rows(
                p,
                r,
                &[
                    (glyph::FOLDER, t!("Connessioni", "Connections"), path.clone()),
                    (glyph::KEY, t!("Password", "Passwords"), t!("Windows Credential Manager e 1Password", "Windows Credential Manager and 1Password").into()),
                ],
            )
        }),
    );

    f.buttons_custom(&[(ID_CLOSE, t!("Chiudi", "Close")), (ID_OPEN, t!("Apri cartella dati", "Open data folder"))], W);
    f.fit_height(W);
    let data = data_path.to_string();
    f.set_command(Box::new(move |f: &Form, id, _code| match id {
        ID_OPEN => {
            if let Some(dir) = std::path::Path::new(&data).parent() {
                let _ = std::fs::create_dir_all(dir);
                open_folder(&dir.display().to_string());
            }
        }
        ID_CLOSE | IDOK_ | IDCANCEL_ => f.close(IDCANCEL_),
        _ => {}
    }));
    f.run_modal(owner, HWND::default());
}

fn open_folder(dir: &str) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let d = crate::util::w(dir);
    unsafe {
        ShellExecuteW(None, windows::core::w!("open"), d.pcwstr(), None, None, SW_SHOWNORMAL);
    }
}
