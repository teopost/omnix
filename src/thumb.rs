//! Miniature delle sessioni per la scheda Overview.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::*;

/// Immagine BGRA (alfa ignorato), già ridotta.
#[derive(Clone)]
pub struct Thumb {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

/// Larghezza massima conservata: basta per le miniature anche zoomate.
const MAX_W: i32 = 640;

/// Riduce il contenuto di `src` (w×h) e ne estrae i pixel.
pub fn from_dc(src: HDC, w: i32, h: i32) -> Option<Thumb> {
    if w <= 0 || h <= 0 {
        return None;
    }
    let (tw, th) = if w > MAX_W { (MAX_W, (h as i64 * MAX_W as i64 / w as i64).max(1) as i32) } else { (w, h) };
    unsafe {
        let dc = CreateCompatibleDC(Some(src));
        let bmp = CreateCompatibleBitmap(src, tw, th);
        let old = SelectObject(dc, bmp.into());
        SetStretchBltMode(dc, HALFTONE);
        let _ = SetBrushOrgEx(dc, 0, 0, None);
        let _ = StretchBlt(dc, 0, 0, tw, th, Some(src), 0, 0, w, h, SRCCOPY);
        SelectObject(dc, old);
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: tw,
                biHeight: -th, // dall'alto in basso
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; (tw * th * 4) as usize];
        let n = GetDIBits(dc, bmp, 0, th as u32, Some(px.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(dc);
        if n == 0 {
            return None;
        }
        Some(Thumb { w: tw as u32, h: th as u32, px })
    }
}

/// Cattura una finestra visibile (anche contenuti DirectX, come il controllo RDP).
pub fn capture_window(hwnd: HWND) -> Option<Thumb> {
    unsafe {
        if !windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd).as_bool() {
            return None;
        }
        let mut rc = RECT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
        let (w, h) = (rc.right, rc.bottom);
        if w <= 0 || h <= 0 {
            return None;
        }
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(dc, bmp.into());
        // PW_CLIENTONLY | PW_RENDERFULLCONTENT
        let ok = windows::Win32::Storage::Xps::PrintWindow(hwnd, dc, windows::Win32::Storage::Xps::PRINT_WINDOW_FLAGS(1 | 2)).as_bool();
        let t = if ok { from_dc(dc, w, h) } else { None };
        SelectObject(dc, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        t
    }
}

/// Disegna con `paint` su una bitmap in memoria w×h e ne fa la miniatura (finestre nascoste).
pub fn render(w: i32, h: i32, paint: impl FnOnce(HDC)) -> Option<Thumb> {
    if w <= 0 || h <= 0 {
        return None;
    }
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(dc, bmp.into());
        paint(dc);
        let t = from_dc(dc, w, h);
        SelectObject(dc, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        t
    }
}
