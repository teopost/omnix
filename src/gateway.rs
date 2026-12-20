//! Gateway SSH su Windows: il modello e il tunnel stanno in `omnix_core::gateway`; qui l'avvio
//! di ssh.exe (finestra nascosta, job che chiude i tunnel se Omnix termina).

use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::OnceLock;

pub use omnix_core::gateway::*;

/// Job di Windows che chiude i tunnel anche se Omnix termina in modo anomalo.
fn job() -> Option<windows::Win32::Foundation::HANDLE> {
    use windows::Win32::System::JobObjects::*;
    static JOB: OnceLock<isize> = OnceLock::new();
    let h = *JOB.get_or_init(|| unsafe {
        let Ok(job) = CreateJobObjectW(None, windows::core::PCWSTR::null()) else { return 0 };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let _ = SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as *const std::ffi::c_void, std::mem::size_of_val(&info) as u32);
        job.0 as isize
    });
    (h != 0).then(|| windows::Win32::Foundation::HANDLE(h as *mut std::ffi::c_void))
}

/// Apre il tunnel verso `host:port` passando dal gateway (bloccante: da usare in un thread).
pub fn open_tunnel(spec: &Spec, host: &str, port: u16) -> Result<Tunnel, String> {
    let mut cmd = Command::new(crate::term::find_ssh());
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    if let Ok(exe) = std::env::current_exe() {
        for (k, v) in askpass_env(spec, &exe) {
            cmd.env(k, v);
        }
    }
    open_tunnel_with(spec, host, port, cmd, |child| {
        if let Some(j) = job() {
            unsafe {
                let _ = windows::Win32::System::JobObjects::AssignProcessToJobObject(j, windows::Win32::Foundation::HANDLE(child.as_raw_handle()));
            }
        }
    })
}
