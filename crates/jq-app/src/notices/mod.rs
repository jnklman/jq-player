//! Notices: what the backend tells the operator, and the failures of commands, shown at the bottom right until
//! dismissed (a warning goes after [`WARNING_TIME`]). A notice is kept as the backend sent it and worded when it is
//! drawn, so it follows the language.
//!
//! An info notice of the UI's own ([`Shelf::inform`], the update found at start) stays until dismissed and carries a
//! link ([`Link`]) to where its matter is dealt with.

mod layer;
mod text;

use std::time::Duration;

use jq_backend::error::Error;
use jq_core::Notice;

pub use layer::Notices;
pub use text::{notice_key, notice_text};

use crate::errors::error_text;

/// How long a warning stays (`setTimeout(…, 8000)`).
pub const WARNING_TIME: Duration = Duration::from_secs(8);

/// How many notices are shown at once: the newest one and four before it (`slice(-4)`).
const SHOWN: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warning,
    Error,
}

/// Where an info notice's link leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// The About dialog, which checks for and installs updates.
    About,
}

/// What a shown notice says.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    /// From the backend.
    Notice(Notice),
    /// A command's rejection.
    Error(Error),
    /// A warning or error of the UI's own (`notify({ level, message })`), by the key of its text and the values
    /// filled into it.
    Text(&'static str, Vec<(&'static str, String)>),
}

/// A notice on screen (`ShownNotice`).
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub id: u64,
    pub level: Level,
    /// A newer notice with the same key takes its place.
    pub key: String,
    pub message: Message,
    /// A link under the text: its label's key and where it leads.
    pub link: Option<(&'static str, Link)>,
}

impl Shown {
    /// The text, in the current language.
    pub fn text(&self) -> String {
        match &self.message {
            Message::Notice(notice) => notice_text(notice),
            Message::Error(error) => error_text(error),
            Message::Text(key, args) => {
                let args: Vec<(&str, &dyn std::fmt::Display)> =
                    args.iter().map(|(name, value)| (*name, value as &dyn std::fmt::Display)).collect();
                crate::i18n::translate(key, &args)
            }
        }
    }
}

/// The notices on screen, oldest first.
#[derive(Default)]
pub struct Shelf {
    shown: Vec<Shown>,
    last_id: u64,
}

impl Shelf {
    pub fn shown(&self) -> &[Shown] {
        &self.shown
    }

    /// Shows a notice in place of one with the same key (`notify`); the id it got.
    pub fn notify(&mut self, notice: Notice) -> u64 {
        let level = match notice.level() {
            jq_core::Level::Warning => Level::Warning,
            jq_core::Level::Error => Level::Error,
        };
        let key = notice_key(&notice);
        self.show(level, key, Message::Notice(notice))
    }

    /// Shows a warning of the UI's own, the text of `key` (the same one again takes its place).
    pub fn warn(&mut self, key: &'static str) -> u64 {
        self.warn_with(key, Vec::new())
    }

    /// [`Shelf::warn`] with values filled into the text; the same text again takes its place.
    pub fn warn_with(&mut self, key: &'static str, args: Vec<(&'static str, String)>) -> u64 {
        self.show_text(Level::Warning, key, args)
    }

    /// Shows an info notice of the UI's own, the text of `key` with `args` and a link labelled by the text of
    /// `label` (the same key again takes its place, whatever it says).
    pub fn inform(
        &mut self,
        key: &'static str,
        args: Vec<(&'static str, String)>,
        link: Option<(&'static str, Link)>,
    ) -> u64 {
        let id = self.show(Level::Info, format!("info:{key}"), Message::Text(key, args));
        if let Some(shown) = self.shown.last_mut() {
            shown.link = link;
        }
        id
    }

    /// Shows an error of the UI's own, the text of `key` with `args`; the same text again takes its place.
    pub fn fail_with(&mut self, key: &'static str, args: Vec<(&'static str, String)>) -> u64 {
        self.show_text(Level::Error, key, args)
    }

    fn show_text(&mut self, level: Level, key: &'static str, args: Vec<(&'static str, String)>) -> u64 {
        let id = args.iter().map(|(name, value)| format!("{name}={value}")).collect::<Vec<_>>().join(",");
        self.show(level, format!("text:{key}:{id}"), Message::Text(key, args))
    }

    /// Shows the rejection of a command (`attempt`'s `show`); the same one again takes its place.
    pub fn fail(&mut self, error: Error) -> u64 {
        self.show(Level::Error, format!("error:{error:?}"), Message::Error(error))
    }

    fn show(&mut self, level: Level, key: String, message: Message) -> u64 {
        self.last_id += 1;
        let id = self.last_id;
        self.shown.retain(|other| other.key != key);
        let skip = (self.shown.len() + 1).saturating_sub(SHOWN);
        self.shown.drain(..skip);
        self.shown.push(Shown { id, level, key, message, link: None });
        id
    }

    pub fn dismiss(&mut self, id: u64) {
        self.shown.retain(|notice| notice.id != id);
    }
}

#[cfg(test)]
mod tests {
    use jq_backend::error::AppError;

    use super::*;

    fn warning(file: &str) -> Notice {
        Notice::FileMissing { file: file.into() }
    }

    #[test]
    fn a_newer_notice_with_the_same_key_replaces_the_shown_one() {
        let mut shelf = Shelf::default();
        shelf.notify(warning("a.wav"));
        shelf.notify(Notice::FileBack { file: "a.wav".into() });
        assert_eq!(shelf.shown().len(), 1);
        shelf.notify(warning("b.wav"));
        assert_eq!(shelf.shown().len(), 2);
        let id = shelf.notify(Notice::TooManyVoices);
        shelf.notify(Notice::TooManyVoices);
        assert_eq!(shelf.shown().len(), 3);
        assert_ne!(shelf.shown().last().map(|notice| notice.id), Some(id));
    }

    #[test]
    fn at_most_five_stay_and_the_oldest_go() {
        let mut shelf = Shelf::default();
        for i in 0..7 {
            shelf.notify(warning(&format!("{i}.wav")));
        }
        assert_eq!(shelf.shown().len(), 5);
        assert!(shelf.shown()[0].text().contains("2.wav"));
        assert!(shelf.shown()[4].text().contains("6.wav"));
    }

    #[test]
    fn levels_and_dismissal() {
        let mut shelf = Shelf::default();
        let id = shelf.notify(warning("a.wav"));
        let failed = shelf.fail(AppError::NoShow.into());
        assert_eq!(shelf.shown()[0].level, Level::Warning);
        assert_eq!(shelf.shown()[1].level, Level::Error);
        assert_eq!(shelf.shown()[1].text(), crate::i18n::translate("error.no_show", &[]));
        shelf.dismiss(id);
        assert_eq!(shelf.shown().len(), 1);
        shelf.dismiss(failed);
        assert!(shelf.shown().is_empty());
    }
}
