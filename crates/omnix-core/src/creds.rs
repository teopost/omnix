//! Profili di credenziali riutilizzabili (es. "CONTOSO admin"): la password sta nel Windows
//! Credential Manager oppure in 1Password, letta al momento tramite la CLI `op`
//! (con l'integrazione dell'app desktop: sblocco con Windows Hello, nessun segreto su disco).

use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::store::{cred_delete, cred_exists, cred_read, cred_write};


#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CredSource {
    #[default]
    Local,
    #[serde(rename = "1password")]
    OnePassword,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Credential {
    pub id: u64,
    pub name: String,
    /// Cartella nel pannello Credenziali ("" = radice, "A/B" = sottocartella).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub folder: String,
    /// Utente (facoltativo per 1Password: se vuoto si legge dall'elemento).
    pub username: String,
    pub domain: String,
    pub source: CredSource,
    /// Riferimento 1Password, es. "op://<vault>/<item>".
    pub op_ref: String,
    /// Descrizione leggibile dell'elemento 1Password ("Vault › Titolo").
    pub op_label: String,
    /// Elemento «Chiave SSH»: la chiave pubblica (vedi `sshagent`). Vuoto = utente e password.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub op_public_key: String,
    /// 1Password: Some(Desktop) = sempre l'app (Windows Hello); altrimenti la modalità attiva
    /// in Impostazioni › 1Password.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub op_access: Option<crate::onepass::OpMode>,
    /// Solo lettura dalle versioni precedenti: "usa l'app" (diventato `op_access`).
    #[serde(skip_serializing)]
    pub op_desktop: bool,
}

/// Credenziali pronte per l'uso.
#[derive(Clone, Debug, Default)]
pub struct Resolved {
    pub username: String,
    pub domain: String,
    pub password: Option<String>,
}

impl Credential {
    pub fn target(&self) -> String {
        format!("omnix:cred:{}", self.id)
    }

    pub fn local_password(&self) -> Option<String> {
        cred_read(&self.target())
    }

    /// Password salvata, senza leggerla.
    pub fn has_local_password(&self) -> bool {
        cred_exists(&self.target())
    }

    pub fn set_local_password(&self, pw: Option<&str>) {
        match pw {
            Some(p) if !p.is_empty() => cred_write(&self.target(), &self.username, p),
            _ => cred_delete(&self.target()),
        }
    }

    /// Riferimento al campo password (per 1Password).
    pub fn op_password_ref(&self) -> String {
        field_ref(&self.op_ref, "password")
    }

    /// Il profilo è una chiave SSH di 1Password: niente password, firma l'agent dell'app.
    pub fn is_ssh_key(&self) -> bool {
        self.source == CredSource::OnePassword && !self.op_public_key.trim().is_empty()
    }

    /// Se il profilo è una chiave SSH, prepara la connessione SSH perché la usi. Da chiamare su
    /// una copia della connessione, prima di costruire la riga di comando.
    pub fn prepare_ssh(&self, conn: &mut crate::store::Connection) -> Result<(), String> {
        if self.is_ssh_key() && conn.protocol == crate::store::Protocol::Ssh {
            crate::sshagent::use_key(conn, &self.op_public_key)?;
        }
        Ok(())
    }

    /// Il profilo chiede sempre l'app 1Password, qualunque sia la modalità attiva.
    pub fn op_app(&self) -> bool {
        self.op_access == Some(crate::onepass::OpMode::Desktop)
    }

    /// Accesso a 1Password effettivo di questo profilo.
    pub fn access(&self) -> crate::onepass::OpMode {
        if self.op_app() {
            crate::onepass::OpMode::Desktop
        } else {
            crate::onepass::active_mode()
        }
    }

    /// Nome utente noto senza interrogare 1Password: quello del profilo o, per un elemento
    /// intero (vault/elemento), quello della cache dei metadati. Serve a SSH, dove la password
    /// la legge poi askpass: così la sessione parte subito.
    pub fn quick_username(&self) -> Option<String> {
        if !self.username.trim().is_empty() {
            return Some(self.username.clone());
        }
        // Una chiave SSH non ha un utente suo.
        if self.source != CredSource::OnePassword || self.is_ssh_key() {
            return None;
        }
        let r = self.op_ref.trim().trim_start_matches("op://").trim_end_matches('/');
        let mut p = r.split('/');
        match (p.next(), p.next(), p.next()) {
            (Some(v), Some(i), None) => crate::onepass::cached_username(self.access(), v, i),
            _ => None,
        }
    }

    /// Riferimento per askpass (SSH): porta con sé l'accesso da usare.
    pub fn askpass_op_ref(&self) -> String {
        crate::onepass::tag_ref(self.access(), &self.op_password_ref())
    }

    /// Utente come mostrato all'utente, es. "CONTOSO\\admin" o "CONTOSO\\(da 1Password)".
    /// Come `user_label`, ma per una chiave SSH senza utente mostra quello della connessione.
    pub fn user_label_for(&self, conn: &crate::store::Connection) -> String {
        if self.is_ssh_key() && self.username.is_empty() && !conn.username.is_empty() {
            return conn.username.clone();
        }
        self.user_label()
    }

    pub fn user_label(&self) -> String {
        let user = if self.username.is_empty() && self.is_ssh_key() {
            t!("(utente della connessione)", "(username of the connection)").to_string()
        } else if self.username.is_empty() && self.source == CredSource::OnePassword {
            t!("(dall'elemento 1Password)", "(from the 1Password item)").to_string()
        } else if self.username.is_empty() {
            "-".to_string()
        } else {
            self.username.clone()
        };
        if self.domain.is_empty() {
            user
        } else {
            format!("{}\\{}", self.domain, user)
        }
    }

    pub fn source_label(&self) -> String {
        match self.source {
            CredSource::Local => {
                if self.has_local_password() {
                    "Windows Credential Manager".into()
                } else {
                    t!("Locale (password non salvata)", "Local (password not saved)").into()
                }
            }
            CredSource::OnePassword => {
                let via = match self.access() {
                    // La chiave la usa sempre l'agent dell'app.
                    _ if self.is_ssh_key() => t!("  ·  chiave SSH", "  ·  SSH key").to_string(),
                    crate::onepass::OpMode::Desktop => String::new(),
                    m => format!("  ·  {}", m.label()),
                };
                if self.op_label.is_empty() {
                    format!("1Password{via}")
                } else {
                    format!("1Password  ·  {}{via}", self.op_label)
                }
            }
        }
    }

    pub fn summary(&self) -> String {
        let user = if self.username.is_empty() && self.is_ssh_key() {
            t!("chiave SSH", "SSH key").to_string()
        } else if self.username.is_empty() {
            t!("utente da 1Password", "username from 1Password").to_string()
        } else if self.domain.is_empty() {
            self.username.clone()
        } else {
            format!("{}\\{}", self.domain, self.username)
        };
        match self.source {
            CredSource::Local => tf!("{user}  ·  locale", "{user}  ·  local"),
            CredSource::OnePassword => format!(
                "{user}  ·  1Password{}",
                if self.op_label.is_empty() { String::new() } else { format!(" ({})", self.op_label) }
            ),
        }
    }

    /// Risolve utente/dominio/password. Con `need_password = false` evita di leggere il
    /// segreto (utile per SSH, dove la password la chiede ssh.exe tramite askpass).
    pub fn resolve(&self, need_password: bool) -> Result<Resolved, String> {
        crate::onepass::with_access(self.access(), || self.resolve_inner(need_password))
    }

    fn resolve_inner(&self, need_password: bool) -> Result<Resolved, String> {
        let mut r = Resolved { username: self.username.clone(), domain: self.domain.clone(), password: None };
        match self.source {
            CredSource::Local => {
                if need_password {
                    r.password = crate::platform::secrets::cred_read_checked(&self.target())?;
                }
            }
            // Chiave SSH: l'utente è quello del profilo (o della connessione), non c'è password.
            CredSource::OnePassword if self.is_ssh_key() => {}
            CredSource::OnePassword if !need_password && self.quick_username().is_some() => {
                // Solo l'utente, già noto: nessuna chiamata a 1Password.
                r.username = self.quick_username().unwrap_or_default();
            }
            CredSource::OnePassword => {
                if self.op_ref.trim().is_empty() {
                    return Err(tf!("Il profilo \"{}\" non ha un elemento 1Password associato.", "The profile \"{}\" has no linked 1Password item.", self.name));
                }
                if self.op_ref.trim().trim_start_matches("op://").trim_end_matches('/').split('/').count() == 2 {
                    // Elemento intero (vault/elemento): utente e password dai suoi campi, anche se
                    // si chiamano "Nome utente" e simili.
                    let (user, pw) = crate::onepass::read_item(&self.op_ref)?;
                    if r.username.is_empty() {
                        r.username = user;
                    }
                    if need_password {
                        r.password = pw;
                    }
                } else {
                    if r.username.is_empty() {
                        r.username = op_read(&field_ref(&self.op_ref, "username"))?;
                    }
                    if need_password {
                        r.password = Some(op_read(&self.op_password_ref())?);
                    }
                }
            }
        }
        // "DOMINIO\utente" nell'elemento: separa il dominio.
        if let Some((d, u)) = r.username.clone().split_once('\\') {
            if r.domain.is_empty() {
                r.domain = d.to_string();
            }
            r.username = u.to_string();
        }
        Ok(r)
    }
}

/// "op://vault/item" + campo -> "op://vault/item/campo" (se il riferimento ha già un campo,
/// e si chiede la password, lo si usa così com'è).
fn field_ref(base: &str, field: &str) -> String {
    let b = base.trim().trim_end_matches('/');
    let segments = b.trim_start_matches("op://").split('/').count();
    if segments >= 3 {
        if field == "password" {
            b.to_string()
        } else {
            // vault/item/campo: sostituisce il campo.
            let (head, _) = b.rsplit_once('/').unwrap_or((b, ""));
            format!("{head}/{field}")
        }
    } else {
        format!("{b}/{field}")
    }
}

/// `op` con il token del Service Account, se è la modalità in uso.
fn op_command() -> Command {
    crate::onepass::op_command()
}

fn op_error(stderr: &[u8]) -> String {
    let s = String::from_utf8_lossy(stderr);
    let s = s.trim().trim_start_matches("[ERROR]").trim();
    // Rimuove il timestamp iniziale "2026/11/28 18:00:00 ".
    let s = s.splitn(3, ' ').nth(2).filter(|_| s.starts_with("20")).unwrap_or(s);
    format!("1Password: {s}")
}

/// Legge un segreto: `op read op://vault/item/campo`.
pub fn op_read(reference: &str) -> Result<String, String> {
    if crate::onepass::connect_mode() {
        return crate::onepass::connect_read_field(reference);
    }
    let out = op_command()
        .args(["read", "--no-newline", reference])
        .output()
        .map_err(|e| tf!("CLI 1Password (op) non trovata: {e}", "1Password CLI (op) not found: {e}"))?;
    if !out.status.success() {
        return Err(op_error(&out.stderr));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
