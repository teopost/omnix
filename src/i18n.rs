//! Lingua dell'interfaccia: italiano o inglese.
//!
//! I testi restano accanto al codice che li usa, con la traduzione inglese a fianco:
//!
//! ```ignore
//! p.text(t!("Connetti", "Connect"), ...);
//! let msg = tf!("Eliminare «{}»?", "Delete \"{}\"?", name);
//! ```
//!
//! `t!` sceglie tra due stringhe, `tf!` è un `format!` con un modello per lingua. La lingua si
//! cambia al volo (Impostazioni › Lingua): i testi vengono riletti al disegno successivo.

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    It,
    En,
}

static LANG: AtomicU8 = AtomicU8::new(0);

// Nei test la lingua è per thread: i test girano in parallelo e non devono influenzarsi.
#[cfg(test)]
thread_local! {
    static TEST_LANG: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

fn raw() -> u8 {
    #[cfg(test)]
    {
        TEST_LANG.with(|l| l.get())
    }
    #[cfg(not(test))]
    {
        LANG.load(Ordering::Relaxed)
    }
}

#[allow(dead_code)]
pub fn lang() -> Lang {
    if raw() == 1 {
        Lang::En
    } else {
        Lang::It
    }
}

/// true se l'interfaccia è in inglese.
#[inline]
pub fn en() -> bool {
    raw() == 1
}

pub fn set(l: Lang) {
    let v = if l == Lang::En { 1 } else { 0 };
    #[cfg(test)]
    TEST_LANG.with(|c| c.set(v));
    LANG.store(v, Ordering::Relaxed);
}

/// Lingua dell'interfaccia di Windows: italiano se è italiano, altrimenti inglese.
pub fn system() -> Lang {
    let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    // LANG_ITALIAN = 0x10 (lingua primaria nei 10 bit bassi).
    if id & 0x3FF == 0x10 {
        Lang::It
    } else {
        Lang::En
    }
}

/// Applica l'impostazione salvata: "it", "en" oppure "" (come Windows).
pub fn apply(setting: &str) {
    set(match setting {
        "it" => Lang::It,
        "en" => Lang::En,
        _ => system(),
    });
}

/// Testo nella lingua corrente: `t!("italiano", "english")`.
#[macro_export]
macro_rules! t {
    ($it:expr, $en:expr $(,)?) => {
        if $crate::i18n::en() {
            $en
        } else {
            $it
        }
    };
}

/// `format!` nella lingua corrente: `tf!("Ciao {}", "Hello {}", nome)`.
#[macro_export]
macro_rules! tf {
    ($it:literal, $en:literal $(, $args:expr)* $(,)?) => {
        if $crate::i18n::en() {
            format!($en $(, $args)*)
        } else {
            format!($it $(, $args)*)
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_language() {
        set(Lang::En);
        let n = 3;
        assert_eq!(t!("Salva", "Save"), "Save");
        assert_eq!(tf!("{n} connessioni", "{n} connections"), "3 connections");
        assert_eq!(tf!("Ciao {}", "Hello {}", "Omnix"), "Hello Omnix");
        set(Lang::It);
        assert_eq!(t!("Salva", "Save"), "Salva");
        assert_eq!(tf!("{n} connessioni", "{n} connections"), "3 connessioni");
        assert_eq!(lang(), Lang::It);
    }
}
