//! Riconoscimento del prompt della shell e dei comandi digitati (notifiche di fine comando),
//! comune a Windows e Mac.

/// La riga del cursore sembra il prompt della shell ("utente@host:~ $", "root@x:/# ", "PS C:\\> ")?
pub fn looks_like_prompt(line: &str) -> bool {
    let l = line.trim_end();
    !l.is_empty() && !is_user_prompt(l) && ["$", "#", ">", "%", "\u{276f}", "\u{279c}"].iter().any(|p| l.ends_with(p))
}

/// Comando digitato, tolto il prompt davanti ("admin@server:~ $ apt upgrade" -> "apt upgrade").
pub fn command_of(line: &str) -> String {
    // Spazio finale: un prompt senza comando ("utente@host:~ $") dà la stringa vuota.
    let padded = format!("{} ", line.trim());
    let l = padded.as_str();
    for sep in ["$ ", "# ", "> ", "% ", "\u{276f} "] {
        if let Some(i) = l.rfind(sep) {
            return l[i + sep.len()..].trim().to_string();
        }
    }
    l.trim().to_string()
}

/// "3 min 12 s", "45 s", "1 h 05 min".
pub fn human_duration(secs: u64) -> String {
    match secs {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min {:02} s", s / 60, s % 60),
        s => format!("{} h {:02} min", s / 3600, (s % 3600) / 60),
    }
}

/// La riga del cursore è una richiesta a cui deve rispondere l'utente (password, sì/no)?
/// In quel caso i comandi successivi aspettano.
pub fn is_user_prompt(line: &str) -> bool {
    let l = line.trim().to_lowercase();
    if l.is_empty() {
        return true;
    }
    ["password", "passphrase", "passwort", "(yes/no", "[y/n]", "(y/n)", "verification code", "otp"].iter().any(|k| l.contains(k))
        || l.ends_with('?')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_and_commands() {
        assert!(looks_like_prompt("admin@server:~ $ "));
        assert!(looks_like_prompt("root@server:/opt/apps#"));
        assert!(!looks_like_prompt("Downloading 45%  [=====>    ]"));
        assert!(!looks_like_prompt("[sudo] password for admin:"));
        assert_eq!(command_of("admin@server:~ $ apt upgrade"), "apt upgrade");
        assert_eq!(command_of("admin@server:~ $"), "");
        assert!(is_user_prompt("Password:"));
        assert_eq!(human_duration(75), "1 min 15 s");
    }
}
