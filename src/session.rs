//! Astrazione comune alle schede di sessione (RDP, SSH o VNC).

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::rdp::RdpSession;
use crate::term::TermSession;
use crate::vnc::VncSession;

/// Messaggio inviato alla finestra principale: wParam = id sessione, lParam = SessionEvent.
pub const WM_SESSION_EVENT: u32 = WM_APP + 100;

#[repr(isize)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SessionEvent {
    StateChanged = 1,
    Ended = 2,
    /// Qualcosa da notificare (comando lungo terminato, campanella): vedi `take_notice`.
    Notice = 3,
}

pub fn notify_main(child: HWND, id: u64, ev: SessionEvent) {
    unsafe {
        if let Ok(top) = GetAncestor(child, GA_ROOT).ok_or(()) {
            let _ = PostMessageW(Some(top), WM_SESSION_EVENT, WPARAM(id as usize), LPARAM(ev as isize));
        }
    }
}

trait OkOr {
    fn ok_or(self, e: ()) -> Result<HWND, ()>;
}
impl OkOr for HWND {
    fn ok_or(self, e: ()) -> Result<HWND, ()> {
        if self.is_invalid() {
            Err(e)
        } else {
            Ok(self)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Connected,
    Disconnected,
}

pub enum Session {
    Rdp(Box<RdpSession>),
    Ssh(Box<TermSession>),
    Vnc(Box<VncSession>),
}

impl Session {
    pub fn id(&self) -> u64 {
        match self {
            Session::Rdp(s) => s.id,
            Session::Ssh(s) => s.id,
            Session::Vnc(s) => s.id,
        }
    }
    pub fn hwnd(&self) -> HWND {
        match self {
            Session::Rdp(s) => s.hwnd,
            Session::Ssh(s) => s.hwnd,
            Session::Vnc(s) => s.hwnd,
        }
    }
    /// Miniatura per l'Overview: il terminale si disegna anche nascosto; RDP solo se visibile.
    pub fn snapshot(&mut self) -> Option<crate::thumb::Thumb> {
        match self {
            Session::Rdp(s) => crate::thumb::capture_window(s.hwnd),
            Session::Ssh(s) => s.snapshot(),
            Session::Vnc(s) => s.snapshot(),
        }
    }
    pub fn title(&self) -> String {
        self.conn().display_name()
    }
    pub fn conn(&self) -> &crate::store::Connection {
        match self {
            Session::Rdp(s) => s.conn(),
            Session::Ssh(s) => s.conn(),
            Session::Vnc(s) => s.conn(),
        }
    }
    pub fn status(&self) -> Status {
        match self {
            Session::Rdp(s) => match s.state {
                crate::rdp::RdpState::Connecting => Status::Connecting,
                crate::rdp::RdpState::Connected => Status::Connected,
                crate::rdp::RdpState::Disconnected => Status::Disconnected,
            },
            Session::Ssh(s) => {
                if s.is_running() {
                    Status::Connected
                } else if s.is_retrying() {
                    Status::Connecting
                } else {
                    Status::Disconnected
                }
            }
            Session::Vnc(s) => match s.state {
                crate::vnc::VncState::Connecting => Status::Connecting,
                crate::vnc::VncState::Connected => Status::Connected,
                crate::vnc::VncState::Disconnected => Status::Disconnected,
            },
        }
    }
    pub fn repaint(&self) {
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd()), None, true);
        }
    }
    pub fn show(&self, rc: &RECT, visible: bool) {
        unsafe {
            let h = self.hwnd();
            let _ = SetWindowPos(
                h,
                None,
                rc.left,
                rc.top,
                rc.right - rc.left,
                rc.bottom - rc.top,
                SWP_NOZORDER | SWP_NOACTIVATE | if visible { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW },
            );
        }
    }
    /// Persistenza della sessione SSH per la barra di stato (None per RDP e VNC).
    pub fn persist_status(&self) -> Option<String> {
        match self {
            Session::Ssh(s) => s.persist_status(),
            _ => None,
        }
    }
    /// Testo della notifica in sospeso (comando terminato, campanella).
    pub fn take_notice(&mut self) -> Option<String> {
        match self {
            Session::Rdp(_) | Session::Vnc(_) => None,
            Session::Ssh(s) => s.take_notice(),
        }
    }
    pub fn focus(&self) {
        match self {
            Session::Rdp(s) => s.focus(),
            Session::Ssh(s) => s.focus(),
            Session::Vnc(s) => s.focus(),
        }
    }
    pub fn reconnect(&mut self) {
        match self {
            Session::Rdp(s) => s.manual_connect(),
            Session::Ssh(s) => s.start(),
            Session::Vnc(s) => s.connect(),
        }
    }
    pub fn close(&mut self) {
        match self {
            Session::Rdp(s) => s.close(),
            Session::Ssh(s) => s.close(),
            Session::Vnc(s) => s.close(),
        }
    }
}
