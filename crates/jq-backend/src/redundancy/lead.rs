//! As the one that leads: which versions the show goes through, and what the backup is told of it and of what is done.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use jq_core::{LocalSettings, SharedSettings, Told};

use super::message::{Message, Offer, SentShow};
use super::packer::Mark;
use super::state::NotReady;
use super::versions::Version;
use super::{Phase, Redundancy, file_name, mark, now_ms};
use crate::session::Session;

/// How long a show must not have been edited before it counts as a version, while nobody waits for it.
const QUIET: Duration = Duration::from_secs(1);
/// How often it is looked whether the show is saved.
const SAVED_LOOK: Duration = Duration::from_millis(250);

/// The open show and the version it has.
pub struct Tracked {
    /// As last seen, and since when.
    seen: Mark,
    since: Instant,
    packed: Option<(Mark, SentShow)>,
}

impl Tracked {
    /// The show just came from the other computer.
    pub fn received(mark: Mark, sent: SentShow) -> Self {
        Self { seen: mark, since: Instant::now(), packed: Some((mark, sent)) }
    }

    /// The show as sent, if it is not older than `mark`.
    pub fn packed(&self, mark: Mark) -> Option<&(Mark, SentShow)> {
        self.packed.as_ref().filter(|(at, _)| at.serial == mark.serial && at.revision >= mark.revision)
    }
}

/// Something to be told, in its order.
enum Item {
    /// The show, at least as it was then.
    Show(Mark),
    Settings(Box<SharedSettings>),
    Told(Box<Told>),
}

/// The backup, as the one that leads sees it.
#[derive(Default)]
pub struct Follower {
    /// The user has chosen this computer's show.
    chosen: bool,
    /// What was offered: the show with this number, or none, or that it is not decided.
    offered: Option<Offered>,
    /// It asks for the show offered.
    pub wants: bool,
    /// What the backup has.
    pub given: Option<Mark>,
    /// It wants to begin with what runs now.
    pub begins: bool,
    /// It is told all from now on.
    begun: bool,
    /// When it was last told what runs, and whether it wants to know that at once.
    pub reported: Option<Instant>,
    pub wants_report: bool,
    queue: VecDeque<Item>,
    /// The newest version in the queue or sent.
    queued: Option<Mark>,
    settings: Option<LocalSettings>,
    /// Whether the show is saved, as told, and when that was looked at last.
    unsaved: Option<bool>,
    saved_mark: Option<(u64, u64)>,
    saved_look: Option<Instant>,
    pub lacks: Option<Vec<NotReady>>,
    /// It knows which files the show needs.
    media: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Offered {
    NoShow,
    Undecided,
    Show(u64),
}

impl Follower {
    /// The backup is offered another show, or this one anew. What it lacks still counts: it tells that only if it changes.
    pub fn anew(before: Option<&mut Self>) -> Self {
        Self { lacks: before.and_then(|before| before.lacks.take()), ..Self::default() }
    }

    /// The same, as this computer's show was chosen in place of the backup's newer one.
    pub fn chosen(before: Option<&mut Self>) -> Self {
        Self { chosen: true, ..Self::anew(before) }
    }

    /// Whether the backup has the show as it is at `mark`.
    pub fn has(&self, mark: Mark) -> bool {
        self.begun && self.given == Some(mark)
    }

    /// The backup has the show as it is, and gets all that runs: what was still to be told is in that, but for settings.
    pub fn begin(&mut self) -> Vec<Message> {
        (self.begun, self.begins) = (true, false);
        self.queued = self.given;
        let settings =
            |item| if let Item::Settings(shared) = item { Some(Message::Settings(shared)) } else { None };
        std::mem::take(&mut self.queue).into_iter().filter_map(settings).collect()
    }

    /// It has the show as it is at `mark`, and nothing is still to be told.
    pub fn has_all(&self, mark: Mark) -> bool {
        self.has(mark) && self.queue.is_empty()
    }

    /// Puts what has changed into the queue: the show and the settings before what was done, which may go by them.
    fn gather(&mut self, session: &mut Session) {
        let now = mark(session);
        if self.queued != Some(now) {
            match self.queue.back_mut() {
                Some(Item::Show(at)) => *at = now,
                _ => self.queue.push_back(Item::Show(now)),
            }
            self.queued = Some(now);
        }
        if self.settings.as_ref() != Some(session.settings()) {
            let settings = session.settings().clone();
            let shared = SharedSettings::of(&settings);
            if self.settings.as_ref().map(SharedSettings::of).as_ref() != Some(&shared) {
                self.queue.push_back(Item::Settings(Box::new(shared)));
            }
            self.settings = Some(settings);
        }
        let told = session.runner.take_told();
        self.queue.extend(told.into_iter().map(|told| Item::Told(Box::new(told))));
    }

    /// Whether the show has changes that are not saved, if that is news.
    fn saved_news(&mut self, session: &Session, now: Instant) -> Option<bool> {
        let mark = session.saved_mark();
        let due = self.saved_look.is_none_or(|last| now.saturating_duration_since(last) >= SAVED_LOOK);
        if self.saved_mark == Some(mark) || !due {
            return None;
        }
        (self.saved_mark, self.saved_look) = (Some(mark), Some(now));
        let unsaved = session.is_unsaved();
        (self.unsaved.replace(unsaved) != Some(unsaved)).then_some(unsaved)
    }
}

impl Redundancy {
    /// Tells the other computer what was done since the last call. For every pass of the show thread, after the runner's
    /// tick.
    pub fn tell(&mut self, session: Option<&mut Session>) {
        let now = Instant::now();
        self.take_packed(session.as_deref());
        let Some(session) = session else {
            self.tracked = None;
            if let Some(follower) = &mut self.follower
                && follower.offered != Some(Offered::NoShow)
            {
                *follower = Follower { offered: Some(Offered::NoShow), ..Follower::anew(Some(follower)) };
                self.newer = None;
                self.send(Message::Offer(Offer::NoShow));
            }
            return;
        };
        let leads = self.course.phase == Phase::Leading;
        let has_follower = self.follower.is_some() && leads;
        self.track(session, has_follower, now);
        if !has_follower {
            if leads {
                self.tell_media(session, None);
            }
            if session.runner.is_telling() {
                session.runner.set_telling(None);
            }
            return;
        }
        let Some(mut follower) = self.follower.take() else { return };
        self.lead(&mut follower, session, now);
        self.follower = Some(follower);
    }

    fn lead(&mut self, follower: &mut Follower, session: &mut Session, now: Instant) {
        let at = mark(session);
        if session.is_undecided() {
            if follower.offered != Some(Offered::Undecided) {
                *follower = Follower { offered: Some(Offered::Undecided), ..Follower::anew(Some(follower)) };
                self.send(Message::Offer(Offer::Undecided));
            }
            return;
        }
        if follower.offered != Some(Offered::Show(at.serial)) {
            // Another show, or none was offered yet.
            let Some((packed, _)) = self.tracked.as_ref().and_then(|tracked| tracked.packed(at)) else {
                return;
            };
            let (packed, id) = (*packed, session.show().id.to_string());
            let chosen = follower.chosen;
            let settings = session.settings().clone();
            *follower = Follower {
                offered: Some(Offered::Show(at.serial)),
                given: Some(packed),
                settings: Some(settings.clone()),
                ..Follower::anew(Some(follower))
            };
            self.newer = None;
            session.runner.set_telling(None);
            self.send(Message::Settings(Box::new(SharedSettings::of(&settings))));
            let versions = self.file.show(&id).history.versions().to_vec();
            self.send(Message::Offer(Offer::Show { id, versions, chosen }));
            return;
        }
        self.tell_media(session, Some(&mut follower.media));
        if follower.wants {
            if let Some((packed, sent)) = self.tracked.as_ref().and_then(|tracked| tracked.packed(at)) {
                follower.wants = false;
                follower.given = Some(*packed);
                self.send(Message::Show(Box::new(sent.clone())));
            }
            return;
        }
        if follower.begins {
            self.begin(follower, session, at, now);
        }
        if !follower.begun {
            return;
        }
        follower.gather(session);
        self.drain(follower);
        self.tell_report(follower, session, at, now);
        if let Some(unsaved) = follower.saved_news(session, now) {
            if !unsaved {
                self.note_original(session);
            }
            self.send(Message::Unsaved(unsaved));
        }
    }

    /// Sends what is in the queue, up to a show that is still being packed.
    fn drain(&mut self, follower: &mut Follower) {
        while let Some(item) = follower.queue.front() {
            if let Item::Show(at) = item {
                // Edits that follow each other fast go as one, once the line is free. (Not if something waits behind.)
                let waits =
                    follower.queue.len() == 1 && self.link.as_ref().is_some_and(|link| link.backlog() > 0);
                let Some((packed, sent)) = self.tracked.as_ref().and_then(|tracked| tracked.packed(*at))
                else {
                    return;
                };
                if waits {
                    return;
                }
                if follower.given != Some(*packed) {
                    follower.given = Some(*packed);
                    self.send(Message::Show(Box::new(sent.clone())));
                }
                follower.queue.pop_front();
                continue;
            }
            match follower.queue.pop_front() {
                Some(Item::Settings(shared)) => self.send(Message::Settings(shared)),
                Some(Item::Told(told)) => self.send(Message::Told(told)),
                Some(Item::Show(_)) | None => return,
            }
        }
    }

    /// Notes which version the open show is, once it is packed: at once for a backup (`urgent`), else when it has not been
    /// edited for a moment.
    fn track(&mut self, session: &Session, urgent: bool, now: Instant) {
        let id = session.show().id.to_string();
        if self.course.phase == Phase::Alone && !self.file.known.shows.contains_key(&id) {
            return;
        }
        let at = mark(session);
        let tracked = match &mut self.tracked {
            Some(tracked) if tracked.seen.serial == at.serial => tracked,
            tracked => tracked.insert(Tracked { seen: at, since: now, packed: None }),
        };
        if tracked.seen != at {
            (tracked.seen, tracked.since) = (at, now);
        }
        let waits = !urgent && now.saturating_duration_since(tracked.since) < QUIET;
        if tracked.packed(at).is_none() && !waits && !self.packer.is_busy() {
            self.packer.pack(at, session.show().clone());
        }
    }

    /// Takes a show that was packed meanwhile: that is a version of its own.
    fn take_packed(&mut self, session: Option<&Session>) {
        let Some(packed) = self.packer.take() else { return };
        let (Some(session), Some(tracked)) = (session, &mut self.tracked) else { return };
        // Another show was opened, or received, meanwhile.
        let older = tracked.packed.as_ref().is_some_and(|(at, _)| at.revision >= packed.mark.revision);
        if tracked.seen.serial != packed.mark.serial || session.serial() != packed.mark.serial || older {
            return;
        }
        let id = session.show().id.to_string();
        let known = self.file.show(&id);
        match tracked.packed {
            None => known.history.open(&packed.hash, self.course.term, now_ms()),
            Some(_) => known.history.edit(&packed.hash, self.course.term, now_ms()),
        }
        let version = known.history.present().cloned().unwrap_or(Version {
            term: self.course.term,
            edits: 0,
            hash: packed.hash,
            at: 0,
        });
        let sent = SentShow {
            id,
            version,
            json: packed.json,
            file: file_name(&session.edited_file()),
            media_dir: session.media_dir().to_string_lossy().into(),
        };
        tracked.packed = Some((packed.mark, sent));
        self.file.show(&session.show().id.to_string()).used = now_ms();
        self.note_original(session);
        self.file.save();
    }
}
