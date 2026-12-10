//! The UI's texts: the catalogs `locales/{en,de}.txt`, read by `build.rs` (the web remote's page takes the texts it
//! uses from them too). The language is the backend's (`jq_i18n::language`, set from the settings in this process);
//! the window is drawn again when it changes. English is the fallback for a missing text; a key missing everywhere
//! shows as the key.
//!
//! `t!("key")`, `t!("key", name = value, …)`; a text with `.one`/`.other` forms takes `count = n`.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;

use jq_i18n::Lang;

mod catalogs {
    include!(concat!(env!("OUT_DIR"), "/catalogs.rs"));
}

fn entries(lang: Lang) -> &'static [(&'static str, &'static str)] {
    match lang {
        Lang::En => catalogs::EN,
        Lang::De => catalogs::DE,
    }
}

type Catalog = HashMap<&'static str, &'static str>;

fn catalog(lang: Lang) -> &'static Catalog {
    static CATALOGS: OnceLock<Vec<Catalog>> = OnceLock::new();
    let all = CATALOGS
        .get_or_init(|| Lang::ALL.iter().map(|&lang| entries(lang).iter().copied().collect()).collect());
    let at = Lang::ALL.iter().position(|&other| other == lang).unwrap_or(0);
    &all[at]
}

fn lookup(lang: Lang, key: &str) -> Option<&'static str> {
    catalog(lang).get(key).or_else(|| catalog(Lang::FALLBACK).get(key)).copied()
}

/// The text of `key` in `lang` with the arguments filled in.
pub fn translate_in(lang: Lang, key: &str, args: &[(&str, &dyn Display)]) -> String {
    jq_i18n::render(|key| lookup(lang, key), key, args)
}

/// The language the UI's texts are in right now (in a test what `testing::speak` says).
pub fn language() -> Lang {
    #[cfg(test)]
    if let Some(lang) = testing::spoken() {
        return lang;
    }
    jq_i18n::language()
}

/// The text of `key` in the current language.
pub fn translate(key: &str, args: &[(&str, &dyn Display)]) -> String {
    translate_in(language(), key, args)
}

/// The UI text of a key in the current language; see the module documentation.
macro_rules! t {
    ($key:literal $(,)?) => {
        $crate::i18n::translate($key, &[])
    };
    ($key:literal, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::i18n::translate($key, &[$((stringify!($name), &$value as &dyn ::std::fmt::Display)),+])
    };
}
pub(crate) use t;

#[cfg(test)]
pub mod testing {
    use std::cell::Cell;

    use gpui_kit::{Context, Render, TestAppContext, VisualTestContext, Window};
    use jq_i18n::Lang;

    thread_local! {
        static SPOKEN: Cell<Option<Lang>> = const { Cell::new(None) };
    }

    /// The UI's language for the rest of this test alone: the program's is shared with the tests running beside it.
    pub fn speak(lang: Lang) {
        SPOKEN.set(Some(lang));
    }

    pub fn spoken() -> Option<Lang> {
        SPOKEN.get()
    }

    /// What a screen reader is told of the window as it is drawn now: every name, placeholder, description and value.
    fn texts(cx: &mut VisualTestContext) -> Vec<String> {
        for _ in 0..2 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
        let tree = cx.update(|window, _| window.debug_a11y_tree_json()).expect("a tree");
        let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
        let mut texts = Vec::new();
        for node in tree["nodes"].as_object().unwrap().values() {
            for part in ["label", "placeholder", "description", "value", "tooltip"] {
                if let Some(text) = node["aria"][part].as_str() {
                    texts.push(format!("{part}: {text}"));
                }
            }
        }
        texts.sort();
        texts
    }

    /// The view `build` makes, made in English and then shown in German, reads as one made in German: no text is kept
    /// from when a field was made. Returns the texts.
    pub fn follows_the_language<V: Render>(
        cx: &mut TestAppContext,
        build: impl Fn(&mut Window, &mut Context<V>) -> V,
    ) -> Vec<String> {
        let mut made_in = |made: Lang| {
            speak(made);
            let (_view, cx) = cx.add_window_view(|window, cx| build(window, cx));
            cx.simulate_accessibility_activation();
            let before = texts(cx);
            speak(Lang::De);
            (before, texts(cx))
        };
        let (english, switched) = made_in(Lang::En);
        let (_, german) = made_in(Lang::De);
        assert_ne!(english, german);
        assert_eq!(switched, german);
        german
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_come_from_the_catalogs() {
        assert_eq!(translate_in(Lang::En, "common.cancel", &[]), "Cancel");
        assert_eq!(translate_in(Lang::De, "common.cancel", &[]), "Abbrechen");
    }

    #[test]
    fn arguments_and_plural_forms() {
        assert_eq!(translate_in(Lang::En, "leave.running", &[("count", &1)]), "One cue is still running.");
        assert_eq!(translate_in(Lang::En, "leave.running", &[("count", &3)]), "3 cues are still running.");
        assert_eq!(translate_in(Lang::En, "shows.copy_name", &[("name", &"Show")]), "Show copy");
    }

    #[test]
    fn escapes_are_resolved() {
        let text = translate_in(Lang::En, "header.audio_lost", &[("reason", &"")]);
        assert!(text.contains('\n') && !text.contains("\\n"), "{text:?}");
        let narrow = entries(Lang::De).iter().any(|(_, text)| text.contains('\u{202f}'));
        assert!(narrow, "the narrow no-break spaces of de.txt arrive as characters");
    }

    #[test]
    fn every_language_has_every_key() {
        for lang in Lang::ALL {
            assert_eq!(catalog(lang).len(), catalog(Lang::FALLBACK).len(), "{lang:?}");
        }
    }

    /// Every `t!("key", …)` in the sources names a text of `en.txt` (a plural one by its base).
    #[test]
    fn every_key_used_in_the_sources_exists() {
        fn collect(dir: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect(&path, files);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    files.push(path);
                }
            }
        }
        let mut files = Vec::new();
        collect(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let en = catalog(Lang::En);
        let mut used = 0;
        for file in files.iter().filter(|file| !file.ends_with("i18n.rs")) {
            let source = std::fs::read_to_string(file).unwrap();
            for (at, _) in source.match_indices("t!(\"") {
                // Not the end of another macro's name (`format!("…`).
                if source[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let key = source[at + 4..].split('"').next().unwrap();
                used += 1;
                let known = en.contains_key(key) || en.contains_key(format!("{key}.other").as_str());
                assert!(known, "`{key}` ({}) is missing in en.txt", file.display());
            }
        }
        assert!(used > 0);
    }

    #[test]
    fn an_unknown_key_shows_as_itself() {
        assert_eq!(translate_in(Lang::De, "no.such.key", &[]), "no.such.key");
    }
}
