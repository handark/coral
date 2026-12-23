//! Coral's texts in every language it speaks.
//!
//! They live in `locales/<language>.yml`, one file per language with the
//! same names in all of them; the tests fail when one is missing.
//!
//! - `t!("menu.file")` is the text as `&'static str`.
//! - `t!("about.version", version = v)` fills `%{version}` in.
//! - `tn!("palette.count", n)` picks `palette.count.one` or `.other` and
//!   fills `%{n}` in.
//!
//! To add a language: a new file in `locales`, a variant in [`Lang`] and
//! its number formats below.

use std::cell::Cell;
use std::fmt::Display;
use std::sync::atomic::{AtomicU8, Ordering};

rust_i18n::i18n!("locales", fallback = "en");

/// A language Coral speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Lang {
    En,
    Es,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::En, Lang::Es];

    /// Its file in `locales` and its value in config.toml.
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Es => "es",
        }
    }

    /// Its name in the language itself, for the settings window.
    pub fn name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Es => "Español",
        }
    }

    /// `es-CO`, `es_419` or `ES` → Spanish.
    fn from_tag(tag: &str) -> Option<Self> {
        let code = tag.split(['-', '_', '.']).next()?.to_ascii_lowercase();
        Self::ALL.into_iter().find(|l| l.code() == code)
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(Lang::En as u8);

thread_local! {
    static ONLY_HERE: Cell<Option<Lang>> = const { Cell::new(None) };
}

/// The language in use.
pub fn current() -> Lang {
    ONLY_HERE.get().unwrap_or_else(|| {
        if CURRENT.load(Ordering::Relaxed) == Lang::Es as u8 {
            Lang::Es
        } else {
            Lang::En
        }
    })
}

/// Uses `lang` from now on in the whole program.
pub fn set(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

/// Uses `lang` in this thread only, so tests that run side by side can each
/// have theirs.
pub fn set_for_thread(lang: Lang) {
    ONLY_HERE.set(Some(lang));
}

/// The Mac's language: the first of its preferred ones that Coral speaks,
/// or English.
pub fn system() -> Lang {
    first_known(sys_locale::get_locales())
}

fn first_known(tags: impl Iterator<Item = String>) -> Lang {
    tags.filter_map(|t| Lang::from_tag(&t))
        .next()
        .unwrap_or(Lang::En)
}

/// The text called `key`. Use `t!`, except when the key is in a table.
pub fn text(key: &'static str) -> &'static str {
    match _rust_i18n_try_translate(current().code(), key) {
        Some(std::borrow::Cow::Borrowed(s)) => s,
        // Not with this catalog, which is compiled in; keep it correct.
        Some(std::borrow::Cow::Owned(s)) => Box::leak(s.into_boxed_str()),
        None => key,
    }
}

/// The text called `key` with its `%{names}` filled in. Use `t!`.
pub fn fill(key: &'static str, values: &[(&str, &dyn Display)]) -> String {
    let (names, values): (Vec<&str>, Vec<String>) =
        values.iter().map(|(n, v)| (*n, v.to_string())).unzip();
    rust_i18n::replace_patterns(text(key), &names, &values)
}

#[macro_export]
macro_rules! t {
    ($key:literal) => {
        $crate::text($key)
    };
    ($key:literal, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::fill($key, &[$((stringify!($name), &$value)),+])
    };
}

/// Text that changes with a count. `%{n}` is the count, with its thousands
/// marked.
#[macro_export]
macro_rules! tn {
    ($key:literal, $n:expr $(, $name:ident = $value:expr)* $(,)?) => {{
        let n: usize = $n;
        $crate::fill(
            if n == 1 { concat!($key, ".one") } else { concat!($key, ".other") },
            &[("n", &$crate::thousands(n)) $(, (stringify!($name), &$value))*],
        )
    }};
}

/// «a, b y c» / “a, b, and c”.
pub fn join(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [a] => a.clone(),
        [first, last] => t!("list.two", first = first, last = last),
        [first @ .., last] => t!("list.many", first = first.join(", "), last = last),
    }
}

/// `1.5` as people write it: «1,5» in Spanish.
pub fn decimal(number: &str) -> String {
    match current() {
        Lang::En => number.to_owned(),
        Lang::Es => number.replace('.', ","),
    }
}

/// «0,02 $» / “$0.02”, from a number already rounded.
pub fn dollars(number: &str) -> String {
    match current() {
        Lang::En => format!("${number}"),
        Lang::Es => format!("{} $", decimal(number)),
    }
}

/// «94 %» / “94%”.
pub fn percent(number: &str) -> String {
    match current() {
        Lang::En => format!("{number}%"),
        Lang::Es => format!("{} %", decimal(number)),
    }
}

/// 12480 → «12 480» (thin space) / “12,480”.
pub fn thousands(n: usize) -> String {
    let mark = match current() {
        Lang::En => ',',
        Lang::Es => '\u{202f}',
    };
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 * 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(mark);
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    fn catalog(lang: Lang) -> BTreeMap<String, String> {
        _rust_i18n_backend()
            .messages_for_locale(lang.code())
            .unwrap()
            .into_iter()
            .filter(|(k, _)| k != "_version")
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect()
    }

    /// The `%{names}` in a text.
    fn names(text: &str) -> BTreeSet<&str> {
        text.split("%{")
            .skip(1)
            .filter_map(|r| r.split('}').next())
            .collect()
    }

    #[test]
    fn every_language_has_every_text() {
        let en = catalog(Lang::En);
        assert!(en.len() > 500);
        for lang in Lang::ALL {
            let other = catalog(lang);
            let missing: Vec<_> = en.keys().filter(|k| !other.contains_key(*k)).collect();
            let extra: Vec<_> = other.keys().filter(|k| !en.contains_key(*k)).collect();
            assert!(missing.is_empty(), "{lang:?} lacks {missing:?}");
            assert!(extra.is_empty(), "only {lang:?} has {extra:?}");
            for (k, text) in &other {
                assert!(!text.trim().is_empty(), "{lang:?} {k} is empty");
                // «1 comando» needs no %{n}.
                if !k.ends_with(".one") {
                    assert_eq!(names(text), names(&en[k]), "{lang:?} {k}");
                }
            }
        }
    }

    /// Quoted texts of a source file, without comments nor tests.
    fn literals(src: &str) -> Vec<String> {
        let mut out = Vec::new();
        let src = src.split("#[cfg(test)]\nmod ").next().unwrap_or(src);
        for line in src.lines().filter(|l| !l.trim_start().starts_with("//")) {
            let line = line.replace("\\\"", "");
            out.extend(line.split('"').skip(1).step_by(2).map(str::to_owned));
        }
        out
    }

    fn sources() -> Vec<(String, String)> {
        fn walk(dir: &Path, out: &mut Vec<(String, String)>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let text = std::fs::read_to_string(&p).unwrap();
                    out.push((p.display().to_string(), text));
                }
            }
        }
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut out = Vec::new();
        for c in std::fs::read_dir(crates).unwrap().flatten() {
            let src = c.path().join("src");
            if src.is_dir() && c.file_name() != "coral_i18n" {
                walk(&src, &mut out);
            }
        }
        out
    }

    #[test]
    fn the_code_and_the_catalog_name_the_same_texts() {
        let en = catalog(Lang::En);
        let groups: BTreeSet<&str> = en.keys().filter_map(|k| k.split('.').next()).collect();
        let is_key = |s: &str| {
            s.split_once('.').is_some_and(|(g, rest)| {
                groups.contains(g)
                    && s != "favorites.json"
                    && !matches!(rest, "toml" | "rs")
                    && rest
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c == '_' || c == '.')
            })
        };
        // `list.*` is used in this file.
        let mut used: BTreeSet<String> = en
            .keys()
            .filter(|k| k.starts_with("list."))
            .cloned()
            .collect();
        for (file, text) in sources() {
            for key in literals(&text).into_iter().filter(|s| is_key(s)) {
                let plural = [format!("{key}.one"), format!("{key}.other")];
                if en.contains_key(&key) {
                    used.insert(key);
                } else if plural.iter().all(|k| en.contains_key(k)) {
                    used.extend(plural);
                } else {
                    panic!("{file}: no text is called {key}");
                }
            }
        }
        let unused: Vec<_> = en.keys().filter(|k| !used.contains(*k)).collect();
        assert!(unused.is_empty(), "nothing uses {unused:?}");
    }

    /// Text written in the code would stay in one language.
    #[test]
    fn no_spanish_is_left_in_the_code() {
        // What people type to ask for a folder, letters without accents, and
        // a name.
        let fine = ["predict.rs", "fuzzy.rs"];
        for (file, text) in sources() {
            if fine.iter().any(|f| file.ends_with(f)) {
                continue;
            }
            for s in literals(&text) {
                let word = |w: &str| s.split(|c: char| !c.is_alphabetic()).any(|x| x == w);
                let spanish = s.contains(['á', 'é', 'í', 'ó', 'ú', 'ñ', '¿', '¡', '«'])
                    || ["de", "el", "la", "con", "por", "un", "una", "cerrar"]
                        .into_iter()
                        .any(word);
                assert!(!spanish || s == "José Luis Orozco", "{file}: {s}");
            }
        }
    }

    #[test]
    fn the_mac_chooses_the_first_language_coral_speaks() {
        let pick = |tags: &[&str]| first_known(tags.iter().map(|t| t.to_string()));
        assert_eq!(pick(&["es-CO"]), Lang::Es);
        assert_eq!(pick(&["es_419", "en-US"]), Lang::Es);
        assert_eq!(pick(&["en-GB", "es-ES"]), Lang::En);
        assert_eq!(pick(&["fr-FR", "es-ES"]), Lang::Es);
        assert_eq!(pick(&["fr-FR"]), Lang::En);
        assert_eq!(pick(&["est-EE"]), Lang::En);
        assert_eq!(pick(&[]), Lang::En);
    }

    #[test]
    fn texts_counts_lists_and_numbers_in_each_language() {
        let list = |n: usize| {
            join(
                &["a", "b", "c"][..n]
                    .iter()
                    .map(|s| s.to_string())
                    .collect::<Vec<_>>(),
            )
        };
        set_for_thread(Lang::Es);
        assert_eq!(t!("menu.file"), "Archivo");
        assert_eq!(tn!("history.count", 1), "1 comando");
        assert_eq!(tn!("history.count", 12480), "12\u{202f}480 comandos");
        assert_eq!((list(1), list(2)), ("a".into(), "a y b".into()));
        assert_eq!(list(3), "a, b y c");
        assert_eq!(
            (dollars("1.50"), percent("94")),
            ("1,50 $".into(), "94 %".into())
        );
        set_for_thread(Lang::En);
        assert_eq!(t!("menu.file"), "File");
        assert_eq!(tn!("history.count", 1), "1 command");
        assert_eq!(tn!("history.count", 1234567), "1,234,567 commands");
        assert_eq!((list(2), list(3)), ("a and b".into(), "a, b, and c".into()));
        assert_eq!(
            (dollars("1.50"), percent("94")),
            ("$1.50".into(), "94%".into())
        );
    }
}
