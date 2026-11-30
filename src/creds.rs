//! Profili di credenziali riutilizzabili (es. "CONTOSO admin"): la password sta nel Windows
//! Credential Manager oppure in 1Password, letta al momento tramite la CLI `op`
//! (con l'integrazione dell'app desktop: sblocco con Windows Hello, nessun segreto su disco).

use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::store::{cred_delete, cred_read, cred_write};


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
    /// Utente (facoltativo per 1Password: se vuoto si legge dall'elemento).
    pub username: String,
    pub domain: String,
    pub source: CredSource,
    /// Riferimento 1Password, es. "op://<vault>/<item>".
    pub op_ref: String,
    /// Descrizione leggibile dell'elemento 1Password ("Vault › Titolo").
    pub op_label: String,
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

    /// Utente come mostrato all'utente, es. "CONTOSO\\admin" o "CONTOSO\\(da 1Password)".
    pub fn user_label(&self) -> String {
        let user = if self.username.is_empty() && self.source == CredSource::OnePassword {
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
                if self.local_password().is_some() {
                    "Windows Credential Manager".into()
                } else {
                    t!("Locale (password non salvata)", "Local (password not saved)").into()
                }
            }
            CredSource::OnePassword => {
                if self.op_label.is_empty() {
                    "1Password".into()
                } else {
                    format!("1Password  ·  {}", self.op_label)
                }
            }
        }
    }

    pub fn summary(&self) -> String {
        let user = if self.username.is_empty() {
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
        let mut r = Resolved { username: self.username.clone(), domain: self.domain.clone(), password: None };
        match self.source {
            CredSource::Local => {
                if need_password {
                    r.password = self.local_password();
                }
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

pub struct OpItem {
    pub reference: String,
    pub label: String,
    pub username: String,
}

/// Elenco degli elementi di tipo login/server/password visibili all'utente.
pub fn op_list_items() -> Result<Vec<OpItem>, String> {
    let out = op_command()
        .args(["item", "list", "--categories", "Login,Password,Server,Database", "--format", "json"])
        .output()
        .map_err(|e| tf!("CLI 1Password (op) non trovata: {e}", "1Password CLI (op) not found: {e}"))?;
    if !out.status.success() {
        return Err(op_error(&out.stderr));
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let mut items: Vec<OpItem> = v
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|it| {
                    let id = it.get("id")?.as_str()?;
                    let title = it.get("title").and_then(|t| t.as_str()).unwrap_or("");
                    let vault = it.get("vault")?;
                    let vid = vault.get("id")?.as_str()?;
                    let vname = vault.get("name").and_then(|n| n.as_str()).unwrap_or(vid);
                    let user = it.get("additional_information").and_then(|u| u.as_str()).unwrap_or("");
                    Some(OpItem { reference: format!("op://{vid}/{id}"), label: format!("{vname} › {title}"), username: user.to_string() })
                })
                .collect()
        })
        .unwrap_or_default();
    items.sort_by_key(|i| i.label.to_lowercase());
    Ok(items)
}
