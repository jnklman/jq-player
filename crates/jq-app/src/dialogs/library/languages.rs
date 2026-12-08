//! The languages a library's texts are written in (`LanguageTabs.svelte` and the language helpers of
//! `lib/library.svelte.ts`), shared by the library editor and the save preset dialog: one tab per language, the chosen
//! one being written; more can be added. Every localized field of the form shows and edits the chosen language.

use jq_library::{Library, Text};

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Role, SharedString, Window, div, rgb};

use crate::i18n::{t, translate};
use crate::library::lang;
use crate::theme::{StyleExt, alpha, color, radius, space, text};
use crate::widgets::{Choice, button, select_or};

/// Languages offered for the texts of a library (`OFFERED_LANGUAGES`): any can be written in, the program shows
/// English and German.
pub const OFFERED_LANGUAGES: [&str; 15] =
    ["en", "de", "fr", "es", "it", "nl", "pl", "cs", "da", "sv", "nb", "fi", "pt", "ja", "zh"];

/// A language by its name in the program's language (`languageName`); its code in capitals if it is not offered.
pub fn language_name(code: &str) -> String {
    if OFFERED_LANGUAGES.contains(&code) {
        translate(&format!("library_edit.lang.{code}"), &[])
    } else {
        code.to_uppercase()
    }
}

/// The languages a library's texts are in (`libraryLanguages`), in the order first met.
pub fn library_languages(library: &Library) -> Vec<String> {
    let mut texts: Vec<&Text> = vec![&library.name, &library.description];
    texts.extend(library.categories.iter().map(|category| &category.name));
    for preset in &library.presets {
        texts.push(&preset.title);
        texts.push(&preset.description);
    }
    let mut codes: Vec<String> = Vec::new();
    for text in texts {
        for code in text.0.keys() {
            if !codes.contains(code) {
                codes.push(code.clone());
            }
        }
    }
    codes
}

/// A localized text with `typed` in `lang`; emptied, that language is left out (`LocalizedField`'s `set`).
pub fn set_text(text: &mut Text, lang: &str, typed: String) {
    if typed.trim().is_empty() {
        text.0.remove(lang);
    } else {
        text.0.insert(lang.to_owned(), typed);
    }
}

/// A form written in several languages.
pub trait Languages: 'static + Sized {
    /// The languages being written, the program's first.
    fn languages(&self) -> &[String];
    /// The one being written now.
    fn lang(&self) -> &str;
    /// Writes in `code` (one of [`Languages::languages`]): every field shows its text in it.
    fn set_lang(&mut self, code: String, window: &mut Window, cx: &mut Context<Self>);
    /// Adds `code` to the languages being written.
    fn add_language(&mut self, code: String);
}

/// The language tabs (`flex flex-wrap items-center gap-1.5`, `role="group"`): the caption, a tab per language
/// (`rounded border px-2 py-0.5 text-xs`, the chosen one `border-primary bg-primary/15`), the select adding one
/// (`h-7 w-40`), and the hint to write English too where the texts are in several languages but not in English.
pub fn language_tabs<V: Languages>(view: &V, cx: &mut Context<V>) -> AnyElement {
    let this = cx.entity().downgrade();
    let current = view.lang().to_owned();
    let tabs: Vec<AnyElement> = view
        .languages()
        .iter()
        .map(|code| {
            let chosen = *code == current;
            let name = language_name(code);
            let code = code.clone();
            let (foreground, hover) =
                if chosen { (color::FG, None) } else { (color::FG_2, Some(color::HOVER)) };
            button(gpui_kit::ElementId::Name(format!("library-lang-{code}").into()), foreground, hover)
                .toggled(chosen)
                .accessibility_label(name.clone())
                .rounded(radius::SM)
                .border_1()
                .border_color(rgb(if chosen { color::PRIMARY } else { color::LINE }))
                .when(chosen, |this| this.bg(alpha(color::PRIMARY, 0.15)))
                .px(space(2.0))
                .py(space(0.5))
                .on_click(cx.listener(move |this, _, window, cx| this.set_lang(code.clone(), window, cx)))
                .child(div().text(text::XS).child(name))
                .into_any_element()
        })
        .collect();
    let more: Vec<Choice<String>> = OFFERED_LANGUAGES
        .iter()
        .filter(|code| !view.languages().iter().any(|known| known == *code))
        .map(|code| Choice::new((*code).to_owned(), language_name(code)))
        .collect();
    let add = (!more.is_empty()).then(|| {
        let label = t!("library_edit.add_language");
        div().w(space(40.0)).child(select_or(
            "library-add-language",
            more,
            None,
            label.clone().into(),
            false,
            label,
            move |code: String, window: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    this.add_language(code.clone());
                    this.set_lang(code, window, cx);
                });
            },
        ))
    });
    let english_hint =
        view.languages().len() > 1 && !view.languages().iter().any(|code| code == "en") && lang() != "en";
    let caption = || div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND));
    div()
        .id("library-languages")
        .role(Role::Group)
        .aria_label(SharedString::from(t!("library_edit.languages")))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(space(1.5))
        .child(caption().mr(space(1.0)).child(t!("library_edit.languages")))
        .children(tabs)
        .children(add)
        .when(english_hint, |this| this.child(caption().child(t!("library_edit.english_hint"))))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_are_named() {
        assert_eq!(language_name("xx"), "XX");
        assert!(!language_name("fr").is_empty());
    }

    #[test]
    fn an_emptied_text_leaves_its_language_out() {
        let mut text = Text([("en".to_owned(), "Mine".to_owned())].into());
        set_text(&mut text, "de", "Meine".into());
        set_text(&mut text, "en", "  ".into());
        assert_eq!(text, Text([("de".to_owned(), "Meine".to_owned())].into()));
    }
}
