//! Icona dell'applicazione per finestra, barra delle applicazioni e area di notifica.

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::util::w;

/// Icona `size` x `size` pixel: quella dell'eseguibile (assets/omnix.ico, risorsa 1), oppure
/// una generata al volo se l'eseguibile è stato compilato senza risorse.
pub fn app_icon(size: i32) -> HICON {
    unsafe {
        if let Ok(hinst) = windows::Win32::System::LibraryLoader::GetModuleHandleW(None) {
            if let Ok(h) = LoadImageW(Some(hinst.into()), windows::core::PCWSTR(1 as *const u16), IMAGE_ICON, size, size, LR_DEFAULTCOLOR) {
                return HICON(h.0);
            }
        }
        fallback_icon(size)
    }
}

/// Icona di riserva (quadrato arrotondato blu con "O").
fn fallback_icon(size: i32) -> HICON {
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap_or_default();
        let old = SelectObject(dc, color.into());

        // Sfondo trasparente, quadrato arrotondato blu, testo bianco.
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (size * size) as usize);
        px.iter_mut().for_each(|p| *p = 0);
        let blue = CreateSolidBrush(COLORREF(0x00FF8D4C)); // #4C8DFF (BGR)
        let pen = CreatePen(PS_NULL, 0, COLORREF(0));
        let ob = SelectObject(dc, blue.into());
        let op = SelectObject(dc, pen.into());
        let rad = size / 3;
        let _ = RoundRect(dc, 0, 0, size + 1, size + 1, rad, rad);
        SelectObject(dc, ob);
        SelectObject(dc, op);
        let _ = DeleteObject(blue.into());
        let _ = DeleteObject(pen.into());

        let face = w("Segoe UI");
        let font = CreateFontW(-(size * 11 / 20), 0, 0, 0, 700, 0, 0, 0, DEFAULT_CHARSET, OUT_TT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, face.pcwstr());
        let of = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00FFFFFF));
        let mut rc = RECT { left: 0, top: -size / 16, right: size, bottom: size };
        let mut txt: Vec<u16> = "O".encode_utf16().collect();
        DrawTextW(dc, &mut txt, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        SelectObject(dc, of);
        let _ = DeleteObject(font.into());

        // GDI non scrive l'alpha: i pixel disegnati diventano opachi.
        for p in px.iter_mut() {
            if *p & 0x00FF_FFFF != 0 {
                *p |= 0xFF00_0000;
            }
        }
        SelectObject(dc, old);
        let mask = CreateBitmap(size, size, 1, 1, None);
        let info = ICONINFO { fIcon: TRUE, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info).unwrap_or_default();
        let _ = DeleteObject(mask.into());
        let _ = DeleteObject(color.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        icon
    }
}
