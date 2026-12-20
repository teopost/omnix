//! Client HTTPS minimale. Su Windows usa WinHTTP (store certificati e proxy di sistema);
//! altrove `ureq` con il verificatore dei certificati del sistema. I cookie di sessione restano
//! finché si riusa lo stesso `Http`.

#[cfg(windows)]
#[path = "http_win.rs"]
mod imp;

#[cfg(not(windows))]
#[path = "http_ureq.rs"]
mod imp;

pub use imp::Http;

pub struct Response {
    pub status: u32,
    pub body: Vec<u8>,
}

impl Response {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}
