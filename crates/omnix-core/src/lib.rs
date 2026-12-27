//! Omnix core: modello delle connessioni, regole, credenziali, vCenter, 1Password e
//! importazione. Non dipende dall'interfaccia: lo usano l'applicazione Windows (Win32) e
//! quella per macOS/iPadOS (SwiftUI, tramite `omnix-ffi`).
//!
//! Ciò che dipende dal sistema operativo (portachiavi, cartelle, lingua, processi) sta in
//! [`platform`].

#[macro_use]
pub mod i18n;
pub mod commands;
pub mod creds;
pub mod eos;
pub mod gateway;
pub mod http;
pub mod import;
pub mod look;
pub mod onepass;
pub mod platform;
pub mod proxmox;
pub mod rdpview;
pub mod sshagent;
pub mod rfb;
pub mod rules;
pub mod sftp;
pub mod shell;
pub mod ssh;
pub mod store;
pub mod termstyle;
pub mod transfer;
pub mod tree;
pub mod vcenter;
