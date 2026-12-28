//! Notices: what the backend tells the operator, and the failures of commands, shown at the bottom right until
//! dismissed (a warning, and an info notice that leads nowhere, goes after [`WARNING_TIME`]). A notice is kept as the
//! backend sent it and worded when it is drawn, so it follows the language. While the pointer is over a notice that
//! fades, its time stands still ([`Clock`]).
//!
//! An info notice may carry a link ([`Link`]) to where its matter is dealt with (a device asking to be let in: the
//! web remote's settings); it stays until dismissed or followed. So does one of the UI's own from [`Shelf::inform`]
//! (an update found at start or installed).

mod layer;
mod text;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use jq_backend::redundancy::{LinkState, Phase, RedundancyState};
use jq_core::Notice;
use jq_core::error::Error;

use crate::dialogs::settings::SettingsTab;

pub use layer::Notices;
pub use text::{notice_key, notice_text};

use crate::errors::error_text;

/// How long a warning, or an info notice that does not stay, is shown.
pub const WARNING_TIME: Duration = Duration::from_secs(8);

/// How many notices are shown at once: the newest one and four before it.
const SHOWN: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warning,
    Error,
}

/// Where an info notice's link leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// The About dialog, which checks for and installs updates.
    About,
    /// The settings, at this tab.
    Settings(SettingsTab),
    /// This folder, in the system's file manager.
    Folder(PathBuf),
}

/// The link of a notice from the backend: its label's key and where it leads.
pub fn notice_link(notice: &Notice) -> Option<(&'static str, Link)> {
    match notice {
        Notice::RemoteJoinRequest { .. } => {
            Some(("notice.remote_join_request_action", Link::Settings(SettingsTab::Remote)))
        }
        Notice::VersionKept { folder, .. } => {
            Some(("notice.version_kept_action", Link::Folder(folder.clone())))
        }
        _ => None,
    }
}

/// What a shown notice says.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    /// From the backend.
    Notice(Notice),
    /// A command's rejection.
    Error(Error),
    /// A notice of the UI's own, by the key of its text and the values
    /// filled into it.
    Text(&'static str, Vec<(&'static str, String)>),
}

/// The time a notice that fades has left: it runs, or stands still while the pointer is over the notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clock {
    /// Goes at this instant.
    Running(Instant),
    /// Has this much left once it runs again.
    Paused(Duration),
}

impl Clock {
    /// How long until the notice goes.
    pub fn left(self, now: Instant) -> Duration {
        match self {
            Clock::Running(until) => until.saturating_duration_since(now),
            Clock::Paused(left) => left,
        }
    }

    /// The part of [`WARNING_TIME`] left, from 1 to 0.
    pub fn fraction(self, now: Instant) -> f32 {
        (self.left(now).as_secs_f32() / WARNING_TIME.as_secs_f32()).clamp(0.0, 1.0)
    }
}

/// A notice on screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub id: u64,
    pub level: Level,
    /// A newer notice with the same key takes its place.
    pub key: String,
    pub message: Message,
    /// A link under the text: its label's key and where it leads.
    pub link: Option<(&'static str, Link)>,
    /// Goes by itself after [`WARNING_TIME`].
    pub fades: bool,
    /// Once started, the time it has left (only for one that fades).
    pub clock: Option<Clock>,
}

impl Shown {
    /// Whether it calls for the operator: an error, or a notice of the backend's that leads to where it is dealt with
    /// (a device asking to be let in). The UI's own news (an update) and a folder to look into can wait.
    fn calls(&self) -> bool {
        let leads = matches!(self.link, Some((_, Link::About | Link::Settings(_))));
        self.level == Level::Error || (matches!(self.message, Message::Notice(_)) && leads)
    }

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

    /// The id of the newest notice so far, also one gone already.
    pub fn last_id(&self) -> u64 {
        self.last_id
    }

    /// Whether a notice newer than `id` is shown that calls for the operator ([`crate::attention`]).
    pub fn calls_since(&self, id: u64) -> bool {
        self.shown.iter().any(|notice| notice.id > id && notice.calls())
    }

    /// Shows a notice in place of one with the same key; the id it got.
    pub fn notify(&mut self, notice: Notice) -> u64 {
        let level = match notice.level() {
            jq_core::Level::Info => Level::Info,
            jq_core::Level::Warning => Level::Warning,
            jq_core::Level::Error => Level::Error,
        };
        let key = notice_key(&notice);
        let link = notice_link(&notice);
        self.show(level, key, Message::Notice(notice), link)
    }

    /// Shows a warning of the UI's own, the text of `key` with `args`; the same text again takes its place.
    pub fn warn_with(&mut self, key: &'static str, args: Vec<(&'static str, String)>) -> u64 {
        self.show_text(Level::Warning, key, args)
    }

    /// Shows an info notice of the UI's own that fades like a warning (a library installed), the text of `key` with
    /// `args`; the same text again takes its place.
    pub fn note(&mut self, key: &'static str, args: Vec<(&'static str, String)>) -> u64 {
        self.show_text(Level::Info, key, args)
    }

    /// Shows an info notice of the UI's own that stays until dismissed, the text of `key` with `args` and perhaps a
    /// link with its label's key. There is one at a time: a newer one (an update found, then installed) takes its
    /// place.
    pub fn inform(
        &mut self,
        key: &'static str,
        args: Vec<(&'static str, String)>,
        link: Option<(&'static str, Link)>,
    ) -> u64 {
        let id = self.show(Level::Info, "info".to_owned(), Message::Text(key, args), link);
        if let Some(shown) = self.shown.last_mut() {
            shown.fades = false;
        }
        id
    }

    /// Shows an error of the UI's own, the text of `key` with `args`; the same text again takes its place.
    pub fn fail_with(&mut self, key: &'static str, args: Vec<(&'static str, String)>) -> u64 {
        self.show_text(Level::Error, key, args)
    }

    fn show_text(&mut self, level: Level, key: &'static str, args: Vec<(&'static str, String)>) -> u64 {
        let id = args.iter().map(|(name, value)| format!("{name}={value}")).collect::<Vec<_>>().join(",");
        self.show(level, format!("text:{key}:{id}"), Message::Text(key, args), None)
    }

    /// Shows the rejection of a command; the same one again takes its place.
    pub fn fail(&mut self, error: Error) -> u64 {
        self.show(Level::Error, format!("error:{error:?}"), Message::Error(error), None)
    }

    /// An error stays, and so does a notice with a link: it waits for the operator to go there.
    fn show(
        &mut self,
        level: Level,
        key: String,
        message: Message,
        link: Option<(&'static str, Link)>,
    ) -> u64 {
        self.last_id += 1;
        let id = self.last_id;
        self.shown.retain(|other| other.key != key);
        let skip = (self.shown.len() + 1).saturating_sub(SHOWN);
        self.shown.drain(..skip);
        let fades = level != Level::Error && link.is_none();
        self.shown.push(Shown { id, level, key, message, link, fades, clock: None });
        id
    }

    fn fading(&mut self, id: u64) -> Option<&mut Shown> {
        self.shown.iter_mut().find(|notice| notice.id == id && notice.fades)
    }

    /// Starts the time of a notice that fades; how long it has.
    pub fn start(&mut self, id: u64, now: Instant) -> Option<Duration> {
        let notice = self.fading(id)?;
        notice.clock = Some(Clock::Running(now + WARNING_TIME));
        Some(WARNING_TIME)
    }

    /// Stops the time of a notice while the pointer is over it.
    pub fn pause(&mut self, id: u64, now: Instant) {
        if let Some(Shown { clock: Some(clock @ Clock::Running(_)), .. }) = self.fading(id) {
            *clock = Clock::Paused(clock.left(now));
        }
    }

    /// Lets a paused notice's time run on; how long it has left.
    pub fn resume(&mut self, id: u64, now: Instant) -> Option<Duration> {
        let Some(Shown { clock: Some(clock @ Clock::Paused(_)), .. }) = self.fading(id) else {
            return None;
        };
        let left = clock.left(now);
        *clock = Clock::Running(now + left);
        Some(left)
    }

    /// Whether a notice's time is up (not while paused).
    pub fn due(&self, id: u64, now: Instant) -> bool {
        self.shown.iter().any(|notice| {
            notice.id == id && matches!(notice.clock, Some(Clock::Running(until)) if until <= now)
        })
    }

    pub fn dismiss(&mut self, id: u64) {
        self.shown.retain(|notice| notice.id != id);
    }

    /// Takes away what stays until dismissed but is not so any more: that the other computer has taken over, that it cannot
    /// connect, and that the copy of its show is missing. (Only as that ends: a notice may be here before the state it belongs to.)
    pub fn settle(&mut self, before: &RedundancyState, now: &RedundancyState) {
        let fails = |state: &RedundancyState| matches!(state.link, LinkState::NotListening(_));
        let follows = |state: &RedundancyState| state.phase == Phase::Following;
        // (It is still so once this one follows as the backup.)
        let leads_again = !before.phase.leads() && now.phase.leads();
        let reachable = fails(before) && !fails(now);
        let has_copy = !follows(before) && follows(now);
        self.shown.retain(|shown| match &shown.message {
            Message::Notice(Notice::StoodDown { .. }) => !leads_again,
            Message::Notice(Notice::RedundancyListenFailed { .. }) => !reachable,
            Message::Notice(Notice::CopyGone { .. }) => !has_copy,
            _ => true,
        });
    }
}

#[cfg(test)]
mod tests {
    use jq_core::error::AppError;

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
    fn what_is_over_between_the_two_computers_goes() {
        let of = |phase, link| RedundancyState { phase, link, ..RedundancyState::default() };
        let leads = of(Phase::Leading, LinkState::Connected);
        let stood_down = of(Phase::StoodDown, LinkState::Connected);
        let mut shelf = Shelf::default();
        shelf.notify(Notice::StoodDown { name: "FOH-2".into() });
        // The state from before it, and its own.
        shelf.settle(&leads, &leads);
        shelf.settle(&leads, &stood_down);
        assert_eq!(shelf.shown().len(), 1);
        let joins = of(Phase::Preparing, LinkState::Connecting);
        shelf.settle(&stood_down, &joins);
        assert_eq!(shelf.shown().len(), 1, "it is told, though this one follows by itself");
        shelf.settle(&joins, &leads);
        assert!(shelf.shown().is_empty());

        let error = jq_i18n::Detail::Text("in use".into());
        let deaf = of(Phase::Leading, LinkState::NotListening(error.clone()));
        shelf.notify(Notice::RedundancyListenFailed { port: 47_650, error });
        shelf.settle(&deaf, &deaf);
        assert_eq!(shelf.shown().len(), 1);
        shelf.settle(&deaf, &of(Phase::Alone, LinkState::Off));
        assert!(shelf.shown().is_empty());

        let alone = of(Phase::Preparing, LinkState::Connecting);
        shelf.notify(Notice::CopyGone { show: "Hamlet".into() });
        shelf.settle(&alone, &alone);
        assert_eq!(shelf.shown().len(), 1);
        shelf.settle(&alone, &of(Phase::Following, LinkState::Connected));
        assert!(shelf.shown().is_empty());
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

    /// Errors and a device asking to be let in call for the operator while shown; warnings and news don't.
    #[test]
    fn errors_and_requests_call_for_the_operator() {
        let mut shelf = Shelf::default();
        shelf.notify(warning("a.wav"));
        shelf.inform("update.installed", vec![("version", "9.9.9".into())], Some(("x", Link::About)));
        assert!(!shelf.calls_since(0));
        let join = shelf.notify(Notice::RemoteJoinRequest { name: "Phone".into() });
        assert!(shelf.calls_since(0));
        assert!(!shelf.calls_since(shelf.last_id()), "seen");
        shelf.dismiss(join);
        assert!(!shelf.calls_since(0), "dealt with");
        shelf.fail(AppError::NoShow.into());
        assert!(shelf.calls_since(join));
    }

    /// The pointer over a notice stops its time; it runs on from where it stood.
    #[test]
    fn a_paused_clock_keeps_its_time() {
        let mut shelf = Shelf::default();
        let id = shelf.notify(warning("a.wav"));
        let error = shelf.fail(AppError::NoShow.into());
        let start = Instant::now();
        assert_eq!(shelf.start(error, start), None, "an error has no clock");
        assert_eq!(shelf.start(id, start), Some(WARNING_TIME));
        let second = Duration::from_secs(1);
        shelf.pause(id, start + 3 * second);
        assert!(!shelf.due(id, start + 60 * second), "paused, it does not go");
        let clock = shelf.shown()[0].clock.unwrap();
        assert_eq!(clock.left(start + 60 * second), WARNING_TIME - 3 * second);
        assert_eq!(shelf.resume(id, start + 60 * second), Some(WARNING_TIME - 3 * second));
        assert_eq!(shelf.resume(id, start + 61 * second), None, "it runs already");
        assert!(!shelf.due(id, start + 64 * second));
        assert!(shelf.due(id, start + 65 * second));
        let clock = shelf.shown()[0].clock.unwrap();
        assert_eq!(clock.fraction(start + 60 * second), (WARNING_TIME - 3 * second).as_secs_f32() / 8.0);
    }

    /// News is an info notice; it fades unless it leads somewhere, as a device asking to be let in does.
    #[test]
    fn info_fades_unless_it_has_a_link() {
        let mut shelf = Shelf::default();
        shelf.notify(Notice::FileBack { file: "a.wav".into() });
        shelf.notify(Notice::RemoteJoinRequest { name: "Phone".into() });
        let [back, join] = shelf.shown() else { panic!("two notices") };
        assert_eq!((back.level, back.fades, back.link.clone()), (Level::Info, true, None));
        assert_eq!(join.level, Level::Info);
        assert!(!join.fades);
        assert_eq!(join.link.as_ref().map(|(_, to)| to), Some(&Link::Settings(SettingsTab::Remote)));
        assert!(!join.text().contains('→'), "the link says where, not the text: {}", join.text());
        shelf.note("library.installed", vec![("name", "Rain".into())]);
        assert!(shelf.shown()[2].fades);
        shelf.inform("update.installed", vec![("version", "9.9.9".into())], None);
        assert!(!shelf.shown()[3].fades);
    }
}
