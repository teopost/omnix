//! Sessione RDP integrata: ospita il controllo ActiveX di Microsoft (mstscax.dll, lo stesso
//! motore di mstsc.exe) tramite il container ActiveX di sistema di atl.dll ("AtlAxWin").
//! Tutto è late-bound via IDispatch, quindi funziona con qualsiasi versione del controllo
//! installata sul sistema. Gli eventi (connesso/disconnesso) arrivano da un sink COM minimale.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

use windows::core::{Interface, BSTR, GUID, HRESULT, IUnknown, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Ole::*;
use windows::Win32::System::Variant::*;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::session::{notify_main, SessionEvent};
use crate::store::Connection;
use crate::util::*;

const WM_RDP_EVENT: u32 = WM_APP + 1;
const TIMER_RESIZE: usize = 1;
/// Riconnessione automatica: conto alla rovescia (ogni secondo).
const TIMER_RETRY: usize = 2;
/// Intervallo tra un tentativo e l'altro e durata massima dei tentativi.
const RETRY_EVERY_SECS: u64 = 15;
const RETRY_FOR_SECS: u64 = 15 * 60;

static AUTO_RECONNECT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Riconnessione automatica delle sessioni RDP cadute (es. riavvio della VM).
pub fn set_auto_reconnect(on: bool) {
    AUTO_RECONNECT.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Tentativi automatici in corso.
struct Retry {
    attempt: u32,
    next_at: std::time::Instant,
    until: std::time::Instant,
}

const EV_CONNECTING: usize = 1;
const EV_CONNECTED: usize = 2;
const EV_LOGIN: usize = 3;
const EV_DISCONNECTED: usize = 4;
const EV_FATAL: usize = 5;

/// Versioni del controllo dalla più recente alla più vecchia (MsRdpClient*NotSafeForScripting
/// e affini). Si usa la prima che il sistema riesce a istanziare.
const CLSIDS: &[&str] = &[
    "{3F859AA3-C2D4-4FAA-B0E4-FD0C9C4E5E3A}", // v13
    "{1DF7C823-B2D4-4B54-975A-F2AC5D7CF8B8}", // v12
    "{A0C63C30-F08D-4AB4-907C-34905D770C7D}", // v11
    "{8B918B82-7985-4C24-89DF-C33AD2BBFBCD}", // v10
    "MsTscAx.MsTscAx",
];

// ------------------------------------------------------------------ atl.dll

type AtlAxWinInitFn = unsafe extern "system" fn() -> windows::core::BOOL;
type AtlAxGetControlFn = unsafe extern "system" fn(HWND, *mut *mut c_void) -> HRESULT;

struct Atl {
    get_control: AtlAxGetControlFn,
}

static ATL: OnceLock<Option<Atl>> = OnceLock::new();

fn atl() -> Option<&'static Atl> {
    ATL.get_or_init(|| unsafe {
        let h = LoadLibraryW(w("atl.dll").pcwstr()).ok()?;
        let init: AtlAxWinInitFn = std::mem::transmute(GetProcAddress(h, windows::core::s!("AtlAxWinInit"))?);
        let get: AtlAxGetControlFn = std::mem::transmute(GetProcAddress(h, windows::core::s!("AtlAxGetControl"))?);
        let _ = init();
        Some(Atl { get_control: get })
    })
    .as_ref()
}

// ------------------------------------------------------------------ IDispatch helpers

pub enum Arg<'a> {
    Str(&'a str),
    I32(i32),
    Bool(bool),
}

fn make_variant(a: &Arg) -> VARIANT {
    let mut v = VARIANT::default();
    unsafe {
        let inner = &mut *v.Anonymous.Anonymous;
        match a {
            Arg::Str(s) => {
                inner.vt = VT_BSTR;
                inner.Anonymous.bstrVal = std::mem::ManuallyDrop::new(BSTR::from(*s));
            }
            Arg::I32(i) => {
                inner.vt = VT_I4;
                inner.Anonymous.lVal = *i;
            }
            Arg::Bool(b) => {
                inner.vt = VT_BOOL;
                inner.Anonymous.boolVal = if *b { VARIANT_TRUE } else { VARIANT_FALSE };
            }
        }
    }
    v
}

fn dispid(d: &IDispatch, name: &str) -> windows::core::Result<i32> {
    let n = w(name);
    let names = [n.pcwstr()];
    let mut id = 0i32;
    unsafe { d.GetIDsOfNames(&GUID::zeroed(), names.as_ptr(), 1, 0x0400, &mut id)? };
    Ok(id)
}

fn invoke(d: &IDispatch, name: &str, flags: DISPATCH_FLAGS, args: &[Arg]) -> windows::core::Result<VARIANT> {
    let id = dispid(d, name)?;
    // IDispatch vuole gli argomenti in ordine inverso.
    let mut vars: Vec<VARIANT> = args.iter().rev().map(make_variant).collect();
    let mut named = DISPID_PROPERTYPUT;
    let mut params = DISPPARAMS {
        rgvarg: if vars.is_empty() { std::ptr::null_mut() } else { vars.as_mut_ptr() },
        rgdispidNamedArgs: std::ptr::null_mut(),
        cArgs: vars.len() as u32,
        cNamedArgs: 0,
    };
    if flags == DISPATCH_PROPERTYPUT {
        params.rgdispidNamedArgs = &mut named;
        params.cNamedArgs = 1;
    }
    let mut result = VARIANT::default();
    let r = unsafe { d.Invoke(id, &GUID::zeroed(), 0x0400, flags, &params, Some(&mut result), None, None) };
    for v in vars.iter_mut() {
        unsafe {
            let _ = VariantClear(v);
        }
    }
    r.map(|_| result)
}

pub fn put(d: &IDispatch, name: &str, a: Arg) -> bool {
    let r = invoke(d, name, DISPATCH_PROPERTYPUT, &[a]);
    if let Err(e) = &r {
        log(&format!("put {name}: {e}"));
    }
    match r {
        Ok(mut v) => {
            unsafe {
                let _ = VariantClear(&mut v);
            }
            true
        }
        Err(_) => false,
    }
}

pub fn get_disp(d: &IDispatch, name: &str) -> Option<IDispatch> {
    let mut v = invoke(d, name, DISPATCH_PROPERTYGET, &[]).ok()?;
    let out = unsafe {
        let inner = &*v.Anonymous.Anonymous;
        if inner.vt == VT_DISPATCH {
            (*inner.Anonymous.pdispVal).clone()
        } else if inner.vt == VT_UNKNOWN {
            (*inner.Anonymous.punkVal).as_ref().and_then(|u| u.cast::<IDispatch>().ok())
        } else {
            None
        }
    };
    unsafe {
        let _ = VariantClear(&mut v);
    }
    out
}

fn get_i32(d: &IDispatch, name: &str) -> Option<i32> {
    let mut v = invoke(d, name, DISPATCH_PROPERTYGET, &[]).ok()?;
    let out = unsafe {
        let inner = &*v.Anonymous.Anonymous;
        match inner.vt {
            VT_I4 | VT_INT => Some(inner.Anonymous.lVal),
            VT_UI4 | VT_UINT => Some(inner.Anonymous.ulVal as i32),
            VT_I2 => Some(inner.Anonymous.iVal as i32),
            _ => None,
        }
    };
    unsafe {
        let _ = VariantClear(&mut v);
    }
    out
}

fn call_str(d: &IDispatch, name: &str, args: &[Arg]) -> Option<String> {
    let mut v = invoke(d, name, DISPATCH_METHOD, args).ok()?;
    let out = unsafe {
        let inner = &*v.Anonymous.Anonymous;
        if inner.vt == VT_BSTR {
            Some((*inner.Anonymous.bstrVal).to_string())
        } else {
            None
        }
    };
    unsafe {
        let _ = VariantClear(&mut v);
    }
    out
}

pub fn call(d: &IDispatch, name: &str, args: &[Arg]) -> bool {
    match invoke(d, name, DISPATCH_METHOD, args) {
        Ok(mut v) => {
            unsafe {
                let _ = VariantClear(&mut v);
            }
            true
        }
        Err(_) => false,
    }
}

/// Primo oggetto AdvancedSettingsN disponibile (dal più recente).
fn advanced(d: &IDispatch, base: &str, max: u32) -> Option<IDispatch> {
    for n in (2..=max).rev() {
        if let Some(a) = get_disp(d, &format!("{base}{n}")) {
            return Some(a);
        }
    }
    get_disp(d, base)
}

/// IMsTscNonScriptable: la password si può impostare solo via vtable, non via IDispatch
/// (il controllo la rifiuta sul percorso "scripting").
const IID_IMSTSC_NONSCRIPTABLE: GUID = GUID::from_u128(0xC1E6743A_41C1_4A74_832A_0DD06C1C7A0E);

fn set_password_native(ctrl: &IUnknown, password: &str) -> bool {
    unsafe {
        let mut p: *mut c_void = std::ptr::null_mut();
        let hr = ctrl.query(&IID_IMSTSC_NONSCRIPTABLE, &mut p);
        if hr.is_err() || p.is_null() {
            log(&format!("QI IMsTscNonScriptable: {hr:?}"));
            return false;
        }
        let nonscr = IUnknown::from_raw(p);
        // vtable: [0..2] IUnknown, [3] put_ClearTextPassword(BSTR)
        type PutFn = unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT;
        let vtbl = *(p as *const *const usize);
        let put_pw: PutFn = std::mem::transmute(*vtbl.add(3));
        let b = BSTR::from(password);
        let hr = put_pw(nonscr.as_raw(), b.as_ptr() as *mut c_void);
        log(&format!("put_ClearTextPassword: {hr:?}"));
        hr.is_ok()
    }
}

// ------------------------------------------------------------------ event sink COM

#[derive(Default, Clone, Copy)]
struct EventIds {
    connecting: i32,
    connected: i32,
    login: i32,
    disconnected: i32,
    fatal: i32,
}

#[repr(C)]
struct SinkVtbl {
    query_interface: unsafe extern "system" fn(*mut Sink, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut Sink) -> u32,
    release: unsafe extern "system" fn(*mut Sink) -> u32,
    get_type_info_count: unsafe extern "system" fn(*mut Sink, *mut u32) -> HRESULT,
    get_type_info: unsafe extern "system" fn(*mut Sink, u32, u32, *mut *mut c_void) -> HRESULT,
    get_ids_of_names: unsafe extern "system" fn(*mut Sink, *const GUID, *const PCWSTR, u32, u32, *mut i32) -> HRESULT,
    invoke: unsafe extern "system" fn(
        *mut Sink,
        i32,
        *const GUID,
        u32,
        u16,
        *const DISPPARAMS,
        *mut VARIANT,
        *mut EXCEPINFO,
        *mut u32,
    ) -> HRESULT,
}

#[repr(C)]
struct Sink {
    vtbl: *const SinkVtbl,
    refs: AtomicU32,
    iid: GUID,
    hwnd: HWND,
    ids: EventIds,
}

static SINK_VTBL: SinkVtbl = SinkVtbl {
    query_interface: sink_qi,
    add_ref: sink_addref,
    release: sink_release,
    get_type_info_count: sink_gtic,
    get_type_info: sink_gti,
    get_ids_of_names: sink_gidn,
    invoke: sink_invoke,
};

unsafe extern "system" fn sink_qi(this: *mut Sink, riid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    let r = unsafe { *riid };
    if r == IUnknown::IID || r == IDispatch::IID || r == unsafe { (*this).iid } {
        unsafe {
            *out = this as *mut c_void;
            sink_addref(this);
        }
        S_OK
    } else {
        unsafe { *out = std::ptr::null_mut() };
        E_NOINTERFACE
    }
}
unsafe extern "system" fn sink_addref(this: *mut Sink) -> u32 {
    unsafe { (*this).refs.fetch_add(1, Ordering::SeqCst) + 1 }
}
unsafe extern "system" fn sink_release(this: *mut Sink) -> u32 {
    let n = unsafe { (*this).refs.fetch_sub(1, Ordering::SeqCst) - 1 };
    if n == 0 {
        drop(unsafe { Box::from_raw(this) });
    }
    n
}
unsafe extern "system" fn sink_gtic(_: *mut Sink, n: *mut u32) -> HRESULT {
    unsafe { *n = 0 };
    S_OK
}
unsafe extern "system" fn sink_gti(_: *mut Sink, _: u32, _: u32, _: *mut *mut c_void) -> HRESULT {
    E_NOTIMPL
}
unsafe extern "system" fn sink_gidn(_: *mut Sink, _: *const GUID, _: *const PCWSTR, _: u32, _: u32, _: *mut i32) -> HRESULT {
    E_NOTIMPL
}
unsafe extern "system" fn sink_invoke(
    this: *mut Sink,
    id: i32,
    _riid: *const GUID,
    _lcid: u32,
    _flags: u16,
    params: *const DISPPARAMS,
    _res: *mut VARIANT,
    _exc: *mut EXCEPINFO,
    _argerr: *mut u32,
) -> HRESULT {
    let s = unsafe { &*this };
    let first_i32 = || -> isize {
        unsafe {
            if params.is_null() || (*params).cArgs == 0 {
                return 0;
            }
            let v = &*(*(*params).rgvarg.add(((*params).cArgs - 1) as usize)).Anonymous.Anonymous;
            match v.vt {
                VT_I4 | VT_INT => v.Anonymous.lVal as isize,
                VT_UI4 | VT_UINT => v.Anonymous.ulVal as isize,
                _ => 0,
            }
        }
    };
    let ev = if id == s.ids.disconnected {
        Some((EV_DISCONNECTED, first_i32()))
    } else if id == s.ids.connected {
        Some((EV_CONNECTED, 0))
    } else if id == s.ids.login {
        Some((EV_LOGIN, 0))
    } else if id == s.ids.connecting {
        Some((EV_CONNECTING, 0))
    } else if id == s.ids.fatal {
        Some((EV_FATAL, first_i32()))
    } else {
        None
    };
    if let Some((k, a)) = ev {
        unsafe {
            let _ = PostMessageW(Some(s.hwnd), WM_RDP_EVENT, WPARAM(k), LPARAM(a));
        }
    }
    S_OK
}

/// Trova la connection point degli eventi (quella la cui interfaccia ha "OnDisconnected")
/// e ne ricava i DISPID dalla type library del controllo.
fn find_events(ctrl: &IUnknown) -> Option<(IConnectionPoint, GUID, EventIds)> {
    unsafe {
        let cpc: IConnectionPointContainer = ctrl.cast().ok()?;
        let disp: IDispatch = ctrl.cast().ok()?;
        let ti = disp.GetTypeInfo(0, 0x0400).ok()?;
        let mut tlib: Option<ITypeLib> = None;
        let mut idx = 0u32;
        ti.GetContainingTypeLib(&mut tlib, &mut idx).ok()?;
        let tlib = tlib?;
        let en = cpc.EnumConnectionPoints().ok()?;
        loop {
            let mut cps = [None];
            let mut fetched = 0u32;
            if en.Next(&mut cps, &mut fetched).is_err() || fetched == 0 {
                break;
            }
            let Some(cp) = cps[0].take() else { break };
            let Ok(iid) = cp.GetConnectionInterface() else { continue };
            let Ok(eti) = tlib.GetTypeInfoOfGuid(&iid) else { continue };
            let id_of = |n: &str| -> i32 {
                let ws = w(n);
                let names = [ws.pcwstr()];
                let mut id = i32::MIN;
                if eti.GetIDsOfNames(names.as_ptr(), 1, &mut id).is_err() {
                    i32::MIN
                } else {
                    id
                }
            };
            let ids = EventIds {
                connecting: id_of("OnConnecting"),
                connected: id_of("OnConnected"),
                login: id_of("OnLoginComplete"),
                disconnected: id_of("OnDisconnected"),
                fatal: id_of("OnFatalError"),
            };
            if ids.disconnected != i32::MIN {
                return Some((cp, iid, ids));
            }
        }
        None
    }
}

// ------------------------------------------------------------------ sessione

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RdpState {
    Connecting,
    Connected,
    Disconnected,
}

pub struct RdpSession {
    pub id: u64,
    pub hwnd: HWND, // container
    ax: HWND,       // finestra AtlAxWin
    disp: Option<IDispatch>,
    cp: Option<(IConnectionPoint, u32)>,
    conn: Connection,
    password: Option<String>,
    pub state: RdpState,
    message: String,
    logged_in: bool,
    canvas: Option<crate::gfx::Canvas>,
    button: crate::gfx::R,
    /// Riconnessione automatica in corso e pulsante per interromperla.
    retry: Option<Retry>,
    cancel: crate::gfx::R,
}

const CLASS: PCWSTR = windows::core::w!("OmnixRdpHost");

pub fn register_class() {
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap().into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            hbrBackground: HBRUSH(std::ptr::null_mut()),
            lpszClassName: CLASS,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

impl RdpSession {
    pub fn new(parent: HWND, id: u64, conn: Connection, password: Option<String>) -> Box<RdpSession> {
        let mut s = Box::new(RdpSession {
            id,
            hwnd: HWND::default(),
            ax: HWND::default(),
            disp: None,
            cp: None,
            conn,
            password,
            state: RdpState::Disconnected,
            message: String::new(),
            logged_in: false,
            canvas: None,
            button: crate::gfx::R::default(),
            retry: None,
            cancel: crate::gfx::R::default(),
        });
        unsafe {
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                PCWSTR::null(),
                WS_CHILD | WS_CLIPCHILDREN,
                0,
                0,
                100,
                100,
                Some(parent),
                None,
                Some(GetModuleHandleW(None).unwrap().into()),
                Some(&mut *s as *mut RdpSession as *const c_void),
            )
            .unwrap_or_default();
            s.hwnd = hwnd;
            windows::Win32::UI::Shell::DragAcceptFiles(hwnd, true);
        }
        s
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Crea il controllo ActiveX (se serve), lo configura e avvia la connessione.
    pub fn connect(&mut self) {
        self.destroy_control();
        let Some(atl) = atl() else {
            self.fail(t!("atl.dll non disponibile: impossibile ospitare il controllo RDP.", "atl.dll is not available: cannot host the RDP control."));
            return;
        };
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let (cw, ch) = ((rc.right - rc.left).max(320), (rc.bottom - rc.top).max(240));

        let mut ctrl: Option<IUnknown> = None;
        for clsid in CLSIDS {
            let name = w(clsid);
            let ax = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    windows::core::w!("AtlAxWin"),
                    name.pcwstr(),
                    WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                    0,
                    0,
                    cw,
                    ch,
                    Some(self.hwnd),
                    None,
                    Some(GetModuleHandleW(None).unwrap().into()),
                    None,
                )
            };
            let Ok(ax) = ax else { continue };
            let mut p: *mut c_void = std::ptr::null_mut();
            let hr = unsafe { (atl.get_control)(ax, &mut p) };
            unsafe {
                windows::Win32::UI::Shell::DragAcceptFiles(ax, true);
            }
            if hr.is_ok() && !p.is_null() {
                let unk = unsafe { IUnknown::from_raw(p) };
                // Verifica che l'interfaccia esponga davvero le proprietà che servono.
                let usable = unk
                    .cast::<IDispatch>()
                    .map(|d| dispid(&d, "Server").is_ok() && dispid(&d, "Connect").is_ok())
                    .unwrap_or(false);
                log(&format!("AtlAxWin {clsid}: ok, usable={usable}"));
                if usable {
                    self.ax = ax;
                    ctrl = Some(unk);
                    break;
                }
            } else {
                log(&format!("AtlAxWin {clsid}: {hr:?}"));
            }
            unsafe {
                let _ = DestroyWindow(ax);
            }
        }
        let Some(ctrl) = ctrl else {
            self.fail(t!("Impossibile creare il controllo RDP (mstscax.dll).", "Could not create the RDP control (mstscax.dll)."));
            return;
        };
        let Ok(d) = ctrl.cast::<IDispatch>() else {
            self.fail(t!("Il controllo RDP non espone IDispatch.", "The RDP control does not expose IDispatch."));
            return;
        };

        // Eventi
        if let Some((cp, iid, ids)) = find_events(&ctrl) {
            let sink = Box::into_raw(Box::new(Sink {
                vtbl: &SINK_VTBL,
                refs: AtomicU32::new(1),
                iid,
                hwnd: self.hwnd,
                ids,
            }));
            let unk: IUnknown = unsafe { IUnknown::from_raw(sink as *mut c_void) };
            if let Ok(cookie) = unsafe { cp.Advise(&unk) } {
                self.cp = Some((cp, cookie));
            }
            // `unk` rilascia il nostro riferimento iniziale: ora il sink vive finché la
            // connection point lo tiene.
        }

        if let Some(pw) = &self.password {
            set_password_native(&ctrl, pw);
        }
        let c = &self.conn;
        put(&d, "Server", Arg::Str(c.host.trim()));
        if !c.username.is_empty() {
            put(&d, "UserName", Arg::Str(&c.username));
        }
        if !c.domain.is_empty() {
            put(&d, "Domain", Arg::Str(&c.domain));
        }
        put(&d, "DesktopWidth", Arg::I32(cw));
        put(&d, "DesktopHeight", Arg::I32(ch));
        put(&d, "ColorDepth", Arg::I32(32));
        put(&d, "ConnectingText", Arg::Str(&tf!("Connessione a {}…", "Connecting to {}…", c.host)));

        if let Some(adv) = advanced(&d, "AdvancedSettings", 9) {
            put(&adv, "RDPPort", Arg::I32(c.effective_port() as i32));
            put(&adv, "EnableCredSspSupport", Arg::Bool(true));
            put(&adv, "AuthenticationLevel", Arg::I32(2));
            put(&adv, "EnableAutoReconnect", Arg::Bool(true));
            put(&adv, "MaxReconnectAttempts", Arg::I32(20));
            put(&adv, "SmartSizing", Arg::Bool(false));
            put(&adv, "BitmapPersistence", Arg::I32(1));
            put(&adv, "Compress", Arg::I32(1));
            put(&adv, "GrabFocusOnConnect", Arg::Bool(true));
            put(&adv, "RedirectDrives", Arg::Bool(c.redirect_drives));
            put(&adv, "RedirectClipboard", Arg::Bool(c.redirect_clipboard));
            put(&adv, "RedirectPrinters", Arg::Bool(false));
            put(&adv, "RedirectSmartCards", Arg::Bool(false));
            put(&adv, "AudioRedirectionMode", Arg::I32(0)); // suono sul client
            put(&adv, "PerformanceFlags", Arg::I32(0x0000_0080 | 0x0000_0100)); // font smoothing + composition
            put(&adv, "NetworkConnectionType", Arg::I32(7)); // auto-detect
            put(&adv, "BandwidthDetection", Arg::Bool(true));
            if c.admin {
                if !put(&adv, "ConnectToAdministerServer", Arg::Bool(true)) {
                    put(&adv, "ConnectToServerConsole", Arg::Bool(true));
                }
            }
        }

        if !c.gateway.trim().is_empty() {
            if let Some(t) = advanced(&d, "TransportSettings", 4) {
                put(&t, "GatewayHostname", Arg::Str(c.gateway.trim()));
                put(&t, "GatewayUsageMethod", Arg::I32(1)); // sempre
                put(&t, "GatewayProfileUsageMethod", Arg::I32(1)); // esplicito
                put(&t, "GatewayCredsSource", Arg::I32(0)); // NTLM/password
                put(&t, "GatewayCredSharing", Arg::I32(1)); // stesse credenziali
            }
        }

        self.disp = Some(d);
        self.state = RdpState::Connecting;
        self.logged_in = false;
        self.message.clear();
        if let Some(d) = self.disp.clone() {
            if let Err(e) = invoke(&d, "Connect", DISPATCH_METHOD, &[]) {
                log(&format!("Connect: {e}"));
                self.fail(&tf!("Impossibile avviare la connessione: {} (0x{:08X})", "Could not start the connection: {} (0x{:08X})", e.message(), e.code().0));
                return;
            }
        }
        notify_main(self.hwnd, self.id, SessionEvent::StateChanged);
    }

    /// Connessione chiesta dall'utente (pulsante, Invio, menu): niente più tentativi automatici.
    pub fn manual_connect(&mut self) {
        self.stop_retry();
        self.connect();
    }

    fn stop_retry(&mut self) {
        if self.retry.take().is_some() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_RETRY);
                let _ = InvalidateRect(Some(self.hwnd), None, true);
            }
        }
    }

    /// Ogni secondo: aggiorna il conto alla rovescia e, allo scadere, riprova.
    fn retry_tick(&mut self) {
        let Some(r) = &mut self.retry else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_RETRY);
            }
            return;
        };
        if self.state == RdpState::Disconnected && std::time::Instant::now() >= r.next_at {
            r.attempt += 1;
            self.connect();
        }
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
    }

    fn fail(&mut self, msg: &str) {
        self.state = RdpState::Disconnected;
        self.message = msg.to_string();
        self.destroy_control();
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
        notify_main(self.hwnd, self.id, SessionEvent::StateChanged);
    }

    fn destroy_control(&mut self) {
        if let Some((cp, cookie)) = self.cp.take() {
            unsafe {
                let _ = cp.Unadvise(cookie);
            }
        }
        self.disp = None;
        if !self.ax.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.ax);
            }
            self.ax = HWND::default();
        }
    }

    pub fn disconnect(&mut self) {
        if let Some(d) = &self.disp {
            if self.state != RdpState::Disconnected {
                call(d, "Disconnect", &[]);
            }
        }
    }

    /// File trascinati sulla sessione: vanno negli appunti, da incollare nel desktop remoto
    /// (il canale appunti di RDP trasferisce anche i file, come con mstsc).
    pub fn on_drop(&mut self, files: Vec<std::path::PathBuf>) {
        use crate::transfer::{post_status, Kind};
        if files.is_empty() {
            return;
        }
        let me = self.hwnd.0 as isize;
        if !self.conn.redirect_clipboard {
            post_status(
                me,
                t!(
                    "Per copiare file serve la redirezione degli appunti: attivala in Modifica › Opzioni e riconnettiti.",
                    "Copying files requires clipboard redirection: turn it on in Edit › Options and reconnect."
                )
                .into(),
                Kind::Error,
            );
            return;
        }
        if self.state != RdpState::Connected {
            post_status(me, t!("Sessione RDP non connessa: impossibile copiare i file.", "The RDP session is not connected: cannot copy files.").into(), Kind::Error);
            return;
        }
        match crate::transfer::files_to_clipboard(self.hwnd, &files) {
            Ok(()) => {
                let what = if files.len() == 1 { t!("1 file pronto", "1 file ready").to_string() } else { tf!("{} file pronti", "{} files ready", files.len()) };
                post_status(me, tf!(
                        "{what}: premi Ctrl+V nella sessione remota (Esplora file o desktop) per incollarli.",
                        "{what}: press Ctrl+V in the remote session (File Explorer or desktop) to paste."
                    ), Kind::Ok);
                self.focus();
            }
            Err(e) => post_status(me, tf!("Impossibile preparare i file: {e}", "Could not prepare the files: {e}"), Kind::Error),
        }
    }

    /// Il controllo RDP crea finestre interne proprie: si abilita il drop anche su quelle e
    /// si inoltra WM_DROPFILES al contenitore.
    fn hook_drop_targets(&self) {
        unsafe extern "system" fn enum_cb(child: HWND, lp: LPARAM) -> windows::core::BOOL {
            unsafe {
                windows::Win32::UI::Shell::DragAcceptFiles(child, true);
                let _ = windows::Win32::UI::Shell::SetWindowSubclass(child, Some(drop_forward), 0xD0, lp.0 as usize);
            }
            TRUE
        }
        if self.ax.is_invalid() {
            return;
        }
        unsafe {
            let _ = EnumChildWindows(Some(self.ax), Some(enum_cb), LPARAM(self.hwnd.0 as isize));
        }
    }

    pub fn fullscreen(&mut self) {
        if let Some(d) = &self.disp {
            if self.state == RdpState::Connected {
                put(d, "FullScreen", Arg::Bool(true));
            }
        }
    }

    pub fn focus(&self) {
        unsafe {
            if !self.ax.is_invalid() {
                let child = GetWindow(self.ax, GW_CHILD).unwrap_or(self.ax);
                let _ = SetFocus(Some(child));
            } else {
                let _ = SetFocus(Some(self.hwnd));
            }
        }
    }

    pub fn close(&mut self) {
        self.disconnect();
        self.destroy_control();
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
        }
    }

    fn on_size(&mut self, cw: i32, ch: i32) {
        if !self.ax.is_invalid() {
            unsafe {
                let _ = MoveWindow(self.ax, 0, 0, cw, ch, true);
                // Aggiornamento risoluzione remota con debounce.
                SetTimer(Some(self.hwnd), TIMER_RESIZE, 400, None);
            }
        }
    }

    fn apply_resolution(&mut self) {
        if !self.logged_in {
            return;
        }
        let Some(d) = &self.disp else { return };
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let (cw, ch) = (rc.right - rc.left, rc.bottom - rc.top);
        if cw < 200 || ch < 200 {
            return;
        }
        let dpi = dpi_of(self.hwnd);
        let desktop_scale = ((dpi * 100 / 96) as i32).clamp(100, 500);
        let device_scale = if desktop_scale >= 175 { 180 } else if desktop_scale >= 125 { 140 } else { 100 };
        // Larghezza pari: alcuni server rifiutano dimensioni dispari.
        let cw = cw & !1;
        call(
            d,
            "UpdateSessionDisplaySettings",
            &[
                Arg::I32(cw),
                Arg::I32(ch),
                Arg::I32(0),
                Arg::I32(0),
                Arg::I32(0),
                Arg::I32(desktop_scale),
                Arg::I32(device_scale),
            ],
        );
    }

    fn on_event(&mut self, kind: usize, arg: isize) {
        match kind {
            EV_CONNECTING => self.state = RdpState::Connecting,
            EV_CONNECTED => self.state = RdpState::Connected,
            EV_LOGIN => {
                self.state = RdpState::Connected;
                self.logged_in = true;
                self.stop_retry();
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_RESIZE, 200, None);
                }
                self.hook_drop_targets();
            }
            EV_DISCONNECTED | EV_FATAL => {
                let was_in = self.logged_in;
                let mut msg = String::new();
                let mut ext = 0;
                if kind == EV_FATAL {
                    msg = tf!("Errore fatale del client RDP (codice {arg}).", "Fatal RDP client error (code {arg}).");
                } else if let Some(d) = &self.disp {
                    ext = get_i32(d, "ExtendedDisconnectReason").unwrap_or(0);
                    // Chiusure normali: GetErrorDescription per queste restituisce testi fuorvianti
                    // (es. "Errore interno" dopo Start › Disconnetti nella sessione remota).
                    msg = match ext {
                        1 | 11 => t!("Sessione disconnessa dal computer remoto (Start › Disconnetti).", "Session disconnected from the remote computer (Start › Disconnect).").into(),
                        2 | 12 => t!("Disconnessione dall'account eseguita nel computer remoto.", "Signed out on the remote computer.").into(),
                        3 => t!("Sessione chiusa dal server per inattività.", "Session closed by the server after being idle.").into(),
                        4 => t!("Superato il tempo massimo della sessione impostato sul server.", "The session time limit set on the server was reached.").into(),
                        5 => t!("Un'altra connessione ha preso il posto di questa sessione.", "Another connection took over this session.").into(),
                        _ => call_str(d, "GetErrorDescription", &[Arg::I32(arg as i32), Arg::I32(ext)]).unwrap_or_default(),
                    };
                    // 1 = disconnessione locale, 2 = remota da utente (logoff), 3 = remota da server
                    if msg.trim().is_empty() {
                        msg = match arg {
                            1 => t!("Disconnesso.", "Disconnected.").into(),
                            2 | 3 => t!("Sessione terminata dal server remoto.", "Session ended by the remote server.").into(),
                            _ => tf!("Disconnesso (codice {arg}).", "Disconnected (code {arg})."),
                        };
                    }
                }
                self.state = RdpState::Disconnected;
                self.logged_in = false;
                self.message = msg;
                self.destroy_control();
                // Sessione caduta (non chiusa dall'utente: 1 = disconnessione locale, 2 = logoff):
                // si riprova ogni 15 secondi, es. mentre la VM si riavvia.
                // Anche disconnessione/logoff fatti dentro la sessione e una connessione subentrata.
                let user_ended = kind == EV_DISCONNECTED && (arg == 1 || arg == 2 || matches!(ext, 1..=5 | 11 | 12));
                if AUTO_RECONNECT.load(std::sync::atomic::Ordering::Relaxed) && !user_ended && (was_in || self.retry.is_some()) {
                    let now = std::time::Instant::now();
                    let r = self.retry.get_or_insert(Retry { attempt: 0, next_at: now, until: now + std::time::Duration::from_secs(RETRY_FOR_SECS) });
                    if now < r.until {
                        r.next_at = now + std::time::Duration::from_secs(RETRY_EVERY_SECS);
                        unsafe {
                            SetTimer(Some(self.hwnd), TIMER_RETRY, 1000, None);
                        }
                    } else {
                        self.stop_retry();
                        self.message.push_str(t!("\n\nRiconnessione automatica interrotta dopo 15 minuti.", "\n\nAutomatic reconnection stopped after 15 minutes."));
                    }
                }
                unsafe {
                    let _ = InvalidateRect(Some(self.hwnd), None, true);
                }
            }
            _ => {}
        }
        notify_main(self.hwnd, self.id, SessionEvent::StateChanged);
    }

    fn paint(&mut self) {
        use crate::gfx::{glyph, Align, Canvas, Font, R};
        use crate::theme::pal;
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let dpi = dpi_of(self.hwnd);
        let k = 96.0 / dpi as f32;
        let (w, h) = (rc.right as f32 * k, rc.bottom as f32 * k);
        let mut canvas = self.canvas.take().unwrap_or_else(|| Canvas::new(self.hwnd));
        let mut button = R::default();
        let mut cancel = R::default();
        canvas.draw(rc.right as u32, rc.bottom as u32, dpi, |p| {
            let c = pal();
            p.clear(c.content);
            if !self.ax.is_invalid() {
                return;
            }
            let disconnected = self.state == RdpState::Disconnected;
            let mut msg = match self.state {
                RdpState::Disconnected if self.message.is_empty() => t!("Non connesso.", "Not connected.").to_string(),
                RdpState::Disconnected => self.message.clone(),
                _ => tf!("Connessione a {} in corso…", "Connecting to {}…", self.conn.host),
            };
            if let Some(r) = &self.retry {
                let left = r.next_at.saturating_duration_since(std::time::Instant::now()).as_secs() + 1;
                msg = if disconnected {
                    tf!("{msg}\nNuovo tentativo tra {left} s (tentativo {}).", "{msg}\nRetrying in {left} s (attempt {}).", r.attempt + 1)
                } else {
                    tf!("{msg}  (tentativo {})", "{msg}  (attempt {})", r.attempt)
                };
            }
            // La scheda cresce con il messaggio (i motivi di disconnessione possono essere lunghi).
            let card_w = 520.0f32.min(w - 32.0);
            let msg_h = crate::gfx::measure_paragraph(&msg, card_w - 56.0).ceil() + 4.0;
            let card_h = (100.0 + msg_h + 24.0 + 34.0 + 24.0).max(250.0);
            let card = R::new(((w - card_w) / 2.0).max(16.0), ((h - card_h) / 2.5).max(16.0), card_w, card_h);
            p.round(card, 14.0, c.card);
            p.round_stroke(card, 14.0, c.border, 1.0);
            let accent = if disconnected && !self.message.is_empty() { c.warn } else { c.rdp };
            let badge = R::new(card.x + 28.0, card.y + 28.0, 52.0, 52.0);
            p.round_a(badge, 14.0, accent, 0.16);
            p.icon(glyph::MONITOR, badge, Font::IconLarge, accent);
            p.text(&self.conn.display_name(), R::new(badge.right() + 16.0, card.y + 30.0, card.w - 124.0, 28.0), Font::H2, c.text, Align::Left);
            p.text(
                &format!("RDP  ·  {}:{}", self.conn.host, self.conn.effective_port()),
                R::new(badge.right() + 16.0, card.y + 56.0, card.w - 124.0, 20.0),
                Font::Small,
                c.text_dim,
                Align::Left,
            );
            p.paragraph(&msg, R::new(card.x + 28.0, card.y + 100.0, card.w - 56.0, msg_h), c.text);
            if disconnected {
                button = R::new(card.x + 28.0, card.bottom() - 58.0, 140.0, 34.0);
                p.round(button, 7.0, c.accent);
                p.icon(glyph::REFRESH, R::new(button.x + 14.0, button.y, 16.0, button.h), Font::IconSmall, c.on_accent);
                p.text(t!("Riconnetti", "Reconnect"), R::new(button.x + 38.0, button.y, 96.0, button.h), Font::BodyBold, c.on_accent, Align::Left);
                if self.retry.is_some() {
                    // Interrompe i tentativi automatici.
                    let cr = R::new(button.right() + 10.0, button.y, (crate::gfx::measure(t!("Annulla tentativi", "Stop retrying"), Font::Body) + 32.0).max(150.0), button.h);
                    p.round_stroke(cr, 7.0, c.border, 1.0);
                    p.text(t!("Annulla tentativi", "Stop retrying"), cr, Font::Body, c.text_dim, Align::Center);
                    cancel = cr;
                } else {
                    p.text(t!("oppure premi Invio", "or press Enter"), R::new(button.right() + 14.0, button.y, 200.0, button.h), Font::Small, c.text_faint, Align::Left);
                }
            } else if self.retry.is_some() {
                let cr = R::new(card.x + 28.0, card.bottom() - 58.0, (crate::gfx::measure(t!("Annulla tentativi", "Stop retrying"), Font::Body) + 32.0).max(150.0), 34.0);
                p.round_stroke(cr, 7.0, c.border, 1.0);
                p.text(t!("Annulla tentativi", "Stop retrying"), cr, Font::Body, c.text_dim, Align::Center);
                cancel = cr;
            }
        });
        self.canvas = Some(canvas);
        self.button = button;
        self.cancel = cancel;
    }
}

impl Drop for RdpSession {
    fn drop(&mut self) {
        self.destroy_control();
    }
}

unsafe extern "system" fn drop_forward(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, container: usize) -> LRESULT {
    unsafe {
        if msg == WM_DROPFILES {
            SendMessageW(HWND(container as *mut c_void), WM_DROPFILES, Some(wp), Some(LPARAM(0)));
            return LRESULT(0);
        }
        windows::Win32::UI::Shell::DefSubclassProc(hwnd, msg, wp, lp)
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut RdpSession;
        if p.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let s = &mut *p;
        match msg {
            WM_SIZE => {
                s.on_size(loword(lp.0 as usize) as i32, hiword(lp.0 as usize) as i32);
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_RETRY => {
                s.retry_tick();
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_RESIZE => {
                let _ = KillTimer(Some(hwnd), TIMER_RESIZE);
                s.apply_resolution();
                LRESULT(0)
            }
            WM_RDP_EVENT => {
                s.on_event(wp.0, lp.0);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                s.paint();
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK | WM_LBUTTONDOWN => {
                let _ = SetFocus(Some(hwnd));
                let k = 96.0 / dpi_of(hwnd) as f32;
                let (x, y) = (get_x_lparam(lp) as f32 * k, get_y_lparam(lp) as f32 * k);
                if s.retry.is_some() && s.cancel.contains(x, y) {
                    s.stop_retry();
                } else if s.state == RdpState::Disconnected && (msg == WM_LBUTTONDBLCLK || s.button.contains(x, y)) {
                    s.manual_connect();
                }
                LRESULT(0)
            }
            WM_KEYDOWN if wp.0 == 0x0D => {
                if s.state == RdpState::Disconnected {
                    s.manual_connect();
                }
                LRESULT(0)
            }
            WM_DROPFILES => {
                let files = crate::transfer::dropped_files(wp);
                s.on_drop(files);
                LRESULT(0)
            }
            WM_GETDLGCODE => LRESULT(DLGC_WANTALLKEYS as isize),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
