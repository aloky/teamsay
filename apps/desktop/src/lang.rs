//! Interface language. English and Russian stand in the code side by side: `tr` for fixed
//! texts, `tf!` for formatted ones. The other languages are in `texts.txt`, found by the
//! English text.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt::Display;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    English,
    Russian,
    German,
    Spanish,
    French,
    Portuguese,
    Turkish,
    Ukrainian,
    Kazakh,
    Kyrgyz,
}

impl Lang {
    pub const ALL: [Self; 10] = [
        Self::English,
        Self::Russian,
        Self::German,
        Self::Spanish,
        Self::French,
        Self::Portuguese,
        Self::Turkish,
        Self::Ukrainian,
        Self::Kazakh,
        Self::Kyrgyz,
    ];

    /// Its name in the language itself and its code in the settings file and `texts.txt`.
    fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::English => ("English", "en"),
            Self::Russian => ("Русский", "ru"),
            Self::German => ("Deutsch", "de"),
            Self::Spanish => ("Español", "es"),
            Self::French => ("Français", "fr"),
            Self::Portuguese => ("Português", "pt"),
            Self::Turkish => ("Türkçe", "tr"),
            Self::Ukrainian => ("Українська", "uk"),
            Self::Kazakh => ("Қазақша", "kk"),
            Self::Kyrgyz => ("Кыргызча", "ky"),
        }
    }

    pub fn name(self) -> &'static str {
        self.names().0
    }

    pub fn code(self) -> &'static str {
        self.names().1
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.code() == code)
    }
}

type Texts = HashMap<&'static str, &'static str>;

/// The texts of one language from `texts.txt`.
fn texts(lang: Lang) -> Texts {
    let mut english = "";
    let mut found = Texts::new();
    for line in include_str!("texts.txt").lines() {
        match line.split_once(' ') {
            Some(("=", text)) => english = text,
            Some((code, text)) if code == lang.code() => {
                found.insert(english, text);
            }
            _ => {}
        }
    }
    found
}

thread_local! {
    /// The window, the tray and all their texts live on the main thread.
    static CURRENT: Cell<Lang> = const { Cell::new(Lang::English) };
    /// Only the chosen language is kept in memory.
    static TEXTS: RefCell<Texts> = RefCell::default();
}

pub fn get() -> Lang {
    CURRENT.get()
}

pub fn set(lang: Lang) {
    if CURRENT.replace(lang) != lang {
        TEXTS.set(texts(lang));
    }
}

fn translated(english: &'static str) -> &'static str {
    TEXTS.with_borrow(|t| t.get(english).copied().unwrap_or(english))
}

pub fn tr(english: &'static str, russian: &'static str) -> &'static str {
    match get() {
        Lang::English => english,
        Lang::Russian => russian,
        _ => translated(english),
    }
}

/// `format!` for a text from the file: `{}` in order, `{name}` by name.
pub fn fill(
    english: &'static str,
    in_order: &[&dyn Display],
    named: &[(&str, &dyn Display)],
) -> String {
    let mut rest = translated(english);
    let mut in_order = in_order.iter();
    let mut out = String::new();
    while let Some((before, name, after)) = rest.split_once('{').and_then(|(before, r)| {
        let (name, after) = r.split_once('}')?;
        Some((before, name, after))
    }) {
        out += before;
        let value = if name.is_empty() {
            in_order.next()
        } else {
            named.iter().find(|(n, _)| *n == name).map(|(_, v)| v)
        };
        debug_assert!(value.is_some(), "{english:?}: no value for {{{name}}}");
        if let Some(v) = value {
            out += &v.to_string();
        }
        rest = after;
    }
    out + rest
}

/// `format!` with the text in English and in Russian. Values for `{}` follow the texts, the
/// names used in them stand after a semicolon: `tf!("{} is {name}", "…", x; name)`.
macro_rules! tf {
    ($english:literal, $russian:literal $(, $arg:expr)* $(; $($name:ident),+)? $(,)?) => {
        match $crate::lang::get() {
            $crate::lang::Lang::English => format!($english $(, $arg)* $($(, $name = $name)+)?),
            $crate::lang::Lang::Russian => format!($russian $(, $arg)* $($(, $name = $name)+)?),
            _ => $crate::lang::fill(
                $english,
                &[$(&$arg),*],
                &[$($((stringify!($name), &$name)),+)?],
            ),
        }
    };
}
pub(crate) use tf;

#[cfg(test)]
mod tests {
    use super::*;

    /// The string literal at the start of `code`, and what follows it.
    fn literal(code: &str) -> Option<(String, &str)> {
        let code = code.trim_start().strip_prefix('"')?;
        let mut text = String::new();
        let mut chars = code.char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => return Some((text, &code[i + 1..])),
                '\\' => match chars.next()?.1 {
                    // A text over several lines.
                    '\n' | '\r' => {
                        let after = chars.as_str().trim_start();
                        let at = code.len() - after.len();
                        while chars.offset() < at {
                            chars.next();
                        }
                    }
                    c => text.push(c),
                },
                c => text.push(c),
            }
        }
        None
    }

    fn placeholders(text: &str) -> Vec<&str> {
        let mut found: Vec<_> = text
            .split('{')
            .skip(1)
            .filter_map(|t| t.split_once('}').map(|(name, _)| name))
            .collect();
        found.sort_unstable();
        found
    }

    #[test]
    fn every_text_is_translated() {
        let code = [
            include_str!("app.rs"),
            include_str!("start.rs"),
            include_str!("lobbies.rs"),
            include_str!("looks.rs"),
            include_str!("safety.rs"),
            include_str!("settings.rs"),
            include_str!("toasts.rs"),
            include_str!("server_update.rs"),
            include_str!("view.rs"),
            include_str!("widgets.rs"),
            include_str!("tray.rs"),
        ]
        .concat();
        let mut used = std::collections::HashSet::new();
        for start in ["tr(", "tf!("] {
            for (i, _) in code.match_indices(start) {
                if code[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let Some((text, after)) = literal(&code[i + start.len()..]) else {
                    continue;
                };
                // Names have to be listed, or only English and Russian would get them.
                let call = literal(after.trim_start_matches(','))
                    .and_then(|(_, a)| a.split_once(')'))
                    .map_or("", |_| after);
                for name in placeholders(&text).iter().filter(|n| !n.is_empty()) {
                    let listed = call
                        .split_once(';')
                        .is_some_and(|(_, l)| l[..l.find(')').unwrap()].contains(name));
                    assert!(listed, "{name} is not listed after {text:?}");
                }
                used.insert(text);
            }
        }
        assert!(used.len() > 200);
        for lang in &Lang::ALL[2..] {
            let texts = texts(*lang);
            for english in &used {
                let text = texts
                    .get(english.as_str())
                    .unwrap_or_else(|| panic!("{lang:?}: no {english:?}"));
                assert_eq!(
                    placeholders(english),
                    placeholders(text),
                    "{lang:?}: {text}"
                );
            }
            assert_eq!(texts.len(), used.len(), "{lang:?}: unused texts");
        }
    }

    #[test]
    fn values_get_into_translated_texts() {
        set(Lang::German);
        let name = "Neu";
        assert_eq!(
            tf!("Channel “{}” is now “{name}”", "{} {name}", "Alt"; name),
            "Kanal „Alt“ heißt jetzt „Neu“"
        );
        assert_eq!(tr("Cancel", ""), "Abbrechen");
        set(Lang::English);
    }
}
