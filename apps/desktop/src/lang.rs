//! Interface language. Every text stands in the code in both languages, side by side:
//! `tr` for fixed texts, `tf!` for formatted ones.

use std::cell::Cell;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    English,
    Russian,
}

impl Lang {
    pub const ALL: [Self; 2] = [Self::English, Self::Russian];

    /// Its name in the language itself.
    pub fn name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Russian => "Русский",
        }
    }

    /// Its code in the settings file.
    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Russian => "ru",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.code() == code)
    }
}

thread_local! {
    /// The window, the tray and all their texts live on the main thread.
    static CURRENT: Cell<Lang> = const { Cell::new(Lang::English) };
}

pub fn get() -> Lang {
    CURRENT.get()
}

pub fn set(lang: Lang) {
    CURRENT.set(lang);
}

pub fn tr(english: &'static str, russian: &'static str) -> &'static str {
    match get() {
        Lang::English => english,
        Lang::Russian => russian,
    }
}

/// `format!` with the format string in English, then in Russian; the arguments are shared.
macro_rules! tf {
    ($english:literal, $russian:literal $(, $arg:expr)* $(,)?) => {
        match $crate::lang::get() {
            $crate::lang::Lang::English => format!($english $(, $arg)*),
            $crate::lang::Lang::Russian => format!($russian $(, $arg)*),
        }
    };
}
pub(crate) use tf;
