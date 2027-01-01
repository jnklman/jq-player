//! What a runner tells one that plays the same show beside it on another computer, so that both do the same: each
//! command after it was handled, with what came of it ([`Told`]), and the playing orders of shuffled playlists as they are
//! drawn. [`crate::Runner::set_telling`] turns it on, [`crate::Runner::take_told`] takes it, and
//! [`crate::Runner::obey`] does it there.
//!
//! The two never stand at exactly the same place: a cue may have ended here and still play there. So a command is not
//! told as it came in but resolved ([`Did`]), and wherever what it does depends on what just runs, the way it went is
//! noted ([`Choice`]) and taken there instead of deciding anew. What cues do by themselves, by their follows and
//! waits, is not told: both do that on their own.
//!
//! It is sent in a self-describing format that holds infinite numbers (MessagePack with names), not JSON.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use jq_engine::VoiceId;
use jq_show::{CueId, EffectId, EffectRef, ExitLoop, PlaylistCue};
use serde::{Deserialize, Serialize};

use crate::order::{Order, Renumbering};
use crate::runner::{Action, Control};

mod snapshot;
pub use snapshot::{Compared, Offset, Repair, Repaired, Snapshot};
use snapshot::{MOST, MOST_STEPS};
pub(crate) use snapshot::{
    Spot, ToldBus, ToldCarry, ToldChain, ToldClock, ToldCursor, ToldCurve, ToldDuck, ToldExit, ToldFade,
    ToldGroup, ToldItem, ToldKind, ToldLoad, ToldMove, ToldNext, ToldOrder, ToldRamp, ToldRange, ToldSend,
    ToldTimecode, ToldTimer, ToldTriggers, ToldVoice, ToldWay, same_gain, same_level,
};

/// One command, or a playing order, as it came out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Told {
    /// Counts up by one, from 1.
    pub number: u64,
    /// When it was handled, counted from the time given to [`crate::Runner::set_telling`].
    pub at: Duration,
    pub(crate) did: Did,
    /// The number of the GO that it was: the same on both, as what belongs to one GO goes by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) go: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) choices: Vec<Choice>,
    /// Where the playhead was afterwards, with what goes with it, if any of that changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) playhead: Option<Playhead>,
}

impl Told {
    /// The cue of a GO on the list.
    pub fn go_cue(&self) -> Option<CueId> {
        match self.did {
            Did::Go { cue, .. } => Some(cue),
            _ => None,
        }
    }

    /// Whether a runner could have told it: it comes from outside, and its counts and steps are reckoned and kept orders with.
    /// (Times and values are brought into their range where they are used.)
    pub(crate) fn is_sane(&self) -> bool {
        let count = |count: u64| count <= MOST;
        let passes = |done: u32| done <= 1 << 30;
        let step = |step: usize| step < MOST_STEPS;
        let voice = |name: &VoiceName| name.1.is_none_or(step);
        let of_did = match &self.did {
            Did::Drawn { start, count: files_in_list, from, files, .. } => {
                count(*start) && [*files_in_list, *from, files.len()].into_iter().all(step)
            }
            Did::Begun(begun) => begun.iter().all(|(_, start)| count(*start)),
            Did::Go { repeat_done, .. } => passes(*repeat_done),
            Did::Oops { go, .. } => count(*go),
            Did::Load { secs, .. } => secs.is_finite(),
            _ => true,
        };
        let of_choices = self.choices.iter().all(|choice| match choice {
            Choice::Begun(_, start) => count(*start),
            Choice::Skipped(_, Skipped::Ends(at) | Skipped::Begins { step: at, .. }) => step(*at),
            Choice::Jump(places) => places
                .iter()
                .all(|place| voice(&place.voice) && place.secs.is_finite() && place.elapsed.is_finite()),
            Choice::Left(left) => left.iter().all(|left| voice(&left.voice) && left.secs.is_finite()),
            // (A level may be −∞.)
            Choice::Value(_, value) => !value.is_nan(),
            Choice::Stopwatch(_, secs, _) => secs.is_finite(),
            Choice::Reverbs(_, running) => step(*running),
            _ => true,
        });
        let of_playhead = self.playhead.is_none_or(|playhead| {
            passes(playhead.repeat_done) && playhead.go.is_none_or(|(go, _)| count(go))
        });
        count(self.number) && self.go.is_none_or(count) && of_did && of_choices && of_playhead
    }

    /// The list of playlist `cue` was edited before this was taken, so it is heard of only after that: the steps in it get
    /// the numbers they have now.
    pub(crate) fn renumber(&mut self, cue: CueId, steps: &Renumbering<'_>) {
        let voice = |name: &mut VoiceName| {
            if name.0 == cue {
                name.1 = name.1.map(|step| steps.name(step));
            }
        };
        for choice in &mut self.choices {
            match choice {
                Choice::Skipped(of, Skipped::Ends(step) | Skipped::Begins { step, .. }) if *of == cue => {
                    *step = steps.name(*step);
                }
                Choice::Jump(places) => places.iter_mut().for_each(|place| voice(&mut place.voice)),
                Choice::Left(left) => left.iter_mut().for_each(|left| voice(&mut left.voice)),
                Choice::Value(of, _) => {
                    if let Some(name) = of.voice_mut() {
                        voice(name);
                    }
                }
                _ => {}
            }
        }
    }

    /// The same of what was drawn for the start number `playing` of the playlist, the one that plays.
    pub(crate) fn redraw(&mut self, cue: CueId, playing: u64, steps: &Renumbering<'_>) {
        let Did::Drawn { cue: of, start, count, from, files, .. } = &mut self.did else { return };
        let before = steps.edit.count_before();
        if let Some(order) = steps.now
            && (*of, *start, *count) == (cue, playing, before)
            && before > 0
        {
            let pass = *from / before;
            *files = order.passes(pass, files.len().div_ceil(before));
            (*count, *from) = (order.count(), pass * order.count());
        }
    }

    /// What was done, for who wants to read it; `None` for what no operator has done.
    pub fn commanded(&self) -> Option<Commanded> {
        use Commanded as Is;
        let one = |cues: &[CueId]| cues.first().copied().filter(|_| cues.len() == 1);
        Some(match &self.did {
            Did::Go { cue, .. } => Is::Go(*cue),
            Did::Load { cue, start, .. } => {
                if *start {
                    Is::Start(*cue)
                } else {
                    Is::Load(*cue)
                }
            }
            Did::Panic { .. } => Is::Panic,
            Did::Oops { cue, .. } => Is::Oops(*cue),
            Did::Stop { cues } => one(cues).map_or(Is::Other, Is::Stop),
            Did::Fade { cues, .. } => one(cues).map_or(Is::Other, Is::Fade),
            Did::Control(Control::FadeAll { .. }) => Is::FadeAll,
            Did::Act(action) => match *action {
                Action::StartCue(cue) | Action::RestartCue(cue) => Is::Start(cue),
                Action::PauseCue(cue) => Is::Pause(cue),
                Action::ResumeCue(cue) => Is::Resume(cue),
                Action::PauseAll => Is::PauseAll,
                Action::ResumeAll => Is::ResumeAll,
                Action::StopAll => Is::StopAll,
                Action::ResetShow => Is::ResetShow,
                _ => Is::Other,
            },
            Did::Playhead => Is::Playhead(self.playhead.and_then(|playhead| playhead.cue)),
            Did::Drawn { .. } | Did::Begun(_) => return None,
            _ => Is::Other,
        })
    }
}

/// What an operator has done ([`Told::commanded`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Commanded {
    /// A GO on the list.
    Go(CueId),
    /// A cue was started by itself, from its beginning or from a time.
    Start(CueId),
    Stop(CueId),
    /// Faded out.
    Fade(CueId),
    Pause(CueId),
    Resume(CueId),
    /// Loaded at a time, waiting for its GO.
    Load(CueId),
    /// A GO on this cue was taken back.
    Oops(CueId),
    PauseAll,
    ResumeAll,
    StopAll,
    FadeAll,
    Panic,
    ResetShow,
    /// The playhead was moved to this cue; `None`: behind the last one.
    Playhead(Option<CueId>),
    /// Anything else, such as a level or a jump, or something done to several cues.
    Other,
}

/// Why [`crate::Runner::obey`] could not do all it was told. The rest is done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missed {
    /// The show has no such cue, bus or stopwatch.
    Gone,
    /// Something it was done to does not run here, or not that far.
    NotRunning,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Playhead {
    pub cue: Option<CueId>,
    pub repeat_done: u32,
    /// The GO an oops takes back, and its cue.
    pub go: Option<(u64, CueId)>,
}

/// A command, resolved: steps and times from the settings as values, toggles as what they came to, the cue at the
/// playhead by its id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Did {
    /// A GO on this cue of the list.
    Go {
        cue: CueId,
        /// The passes of it before (a GO straight on a cue counts them anew), for an oops to go back to.
        repeat_done: u32,
    },
    /// One that means the same on both.
    Act(Action),
    Control(Control),
    Load {
        cue: CueId,
        secs: f64,
        start: bool,
    },
    /// The load before was let go of for one that was then refused.
    Unload,
    /// Fades all out over this time, or stops it (`None`).
    Panic {
        secs: Option<f64>,
    },
    /// Takes back the GO `go` of `cue`; see `Panic`.
    Oops {
        go: u64,
        cue: CueId,
        secs: Option<f64>,
    },
    Stop {
        cues: Vec<CueId>,
    },
    Fade {
        cues: Vec<CueId>,
        secs: f64,
    },
    /// Moved voices as [`Choice::Jump`] says.
    Jump,
    /// Moved only the playhead.
    Playhead,
    BusEffectOff {
        bus: String,
        effect: EffectId,
        /// Its name if a cue has added it: then its id is another one on each computer.
        added: Option<EffectRef>,
        off: bool,
    },
    /// The saved level of a bus, or the saved switch of one of its effects, took the place of the live one.
    Saved {
        bus: String,
        effect: Option<EffectId>,
    },
    /// Files of the playing order of start number `start` of a playlist, from step `from` on.
    Drawn {
        cue: CueId,
        start: u64,
        /// Files in the list.
        count: usize,
        per_pass: bool,
        from: usize,
        files: Vec<usize>,
    },
    /// How often each playlist has started so far.
    Begun(Vec<(CueId, u64)>),
}

/// A voice: its cue, and the step of a playlist ([`crate::runner`]'s `Item::step`).
pub(crate) type VoiceName = (CueId, Option<usize>);

/// Which way something went that depends on what runs at the moment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Choice {
    Went(GoWay),
    Started(CueId, Started),
    /// A playlist started for the n-th time.
    Begun(CueId, u64),
    /// A toggle paused (else resumed).
    Paused(bool),
    /// A playlist was sent on.
    Skipped(CueId, Skipped),
    /// Where voices were moved to, those of one jump.
    Jump(Vec<Place>),
    /// The voices that one exit made leave loops.
    Left(Vec<Left>),
    /// What a relative step came to.
    Value(ValueOf, f64),
    /// A stopwatch: seconds, and whether it runs.
    Stopwatch(String, f64, bool),
    /// Whether a voice of this cue got a stretcher, of which only so many are given out.
    Stretches(CueId, bool),
    /// How many reverbs there were already when a voice of this cue with some began: there may only be so many.
    Reverbs(CueId, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum GoWay {
    /// Resumed the cue; the playhead stays, as for the next two.
    Resumed,
    /// Its second trigger.
    Second,
    /// Another pass of a repeating cue.
    Pass,
    /// Started the cue (or what a GO on it does), with the playhead moving on.
    On,
}

/// What became of the start of a cue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Started {
    /// It did not run.
    Anew,
    /// It was fading out or just stopped, which was broken off.
    Again,
    /// It was paused and goes on.
    Resumed,
    /// It ran: its second trigger.
    Second,
    /// It ran and goes on doing so.
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Skipped {
    /// The item at this step fades out (or stops), then the gap follows.
    Ends(usize),
    /// This step starts now, paused if the playlist is.
    Begins { step: usize, paused: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Place {
    pub voice: VoiceName,
    /// In cue time.
    pub secs: f64,
    /// It was a jump back, after which loops hold again.
    pub back: bool,
    /// The seconds it counts as having run then: with loops that goes by where it jumped from.
    pub elapsed: f64,
}

/// What a voice was told to leave, and where it was then.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Left {
    pub voice: VoiceName,
    /// Loops it was told to leave by now.
    pub exits: usize,
    /// A counted loop, left early.
    pub cut_short: bool,
    /// The loop and the pass through it.
    pub pass: Option<(usize, u32)>,
    /// In cue time.
    pub secs: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum ValueOf {
    Level(VoiceName),
    Pan(VoiceName),
    Rate(VoiceName),
    Transpose(VoiceName),
    /// The send to this bus.
    Send(VoiceName, String),
    /// The value of the effect the command is about.
    Effect(VoiceName),
    Bus(String),
    BusEffect(String),
}

impl ValueOf {
    /// The same, whatever item of a playlist it is of.
    fn of_cue(&self) -> Self {
        let mut of = self.clone();
        if let Some(voice) = of.voice_mut() {
            voice.1 = None;
        }
        of
    }

    fn voice_mut(&mut self) -> Option<&mut VoiceName> {
        match self {
            Self::Level(voice)
            | Self::Pan(voice)
            | Self::Rate(voice)
            | Self::Transpose(voice)
            | Self::Send(voice, _)
            | Self::Effect(voice) => Some(voice),
            Self::Bus(_) | Self::BusEffect(_) => None,
        }
    }
}

/// A command being handled.
pub(crate) enum Call {
    Tells {
        choices: Vec<Choice>,
        /// Whether a load was taken on (else only the one before let go of).
        loaded: Option<bool>,
    },
    Obeys {
        choices: Vec<Choice>,
        go: Option<u64>,
        missed: Option<Missed>,
    },
}

/// An exit from a loop told by one that was a little further: it waits until the voice is there as well.
pub(crate) struct LateExit {
    pub voice: VoiceId,
    pub exit: ExitLoop,
    pub left: Left,
    /// Then it is done in any case.
    pub until: Instant,
}

/// What a runner keeps for telling or obeying.
#[derive(Default)]
pub(crate) struct Mirror {
    /// Since when times are counted, while it tells.
    pub telling: Option<Instant>,
    pub told: Vec<Told>,
    /// When the last of them was, as [`Told::at`]: they never go back.
    pub at: Duration,
    /// Of the last one told, or obeyed.
    pub number: u64,
    pub call: Option<Call>,
    /// How often each playlist has started.
    pub begun: HashMap<CueId, u64>,
    /// Orders told for starts that are still to come here.
    pub orders: HashMap<(CueId, u64), Order>,
    pub late_exits: Vec<LateExit>,
}

impl Mirror {
    /// Notes which way something went, if it is told.
    pub fn note(&mut self, choice: impl FnOnce() -> Choice) {
        if let Some(Call::Tells { choices, .. }) = &mut self.call {
            choices.push(choice());
        }
    }

    pub fn note_load(&mut self, taken_on: bool) {
        if let Some(Call::Tells { loaded, .. }) = &mut self.call {
            *loaded = Some(taken_on);
        }
    }

    pub fn obeys(&self) -> bool {
        matches!(self.call, Some(Call::Obeys { .. }))
    }

    /// The number of the GO told.
    pub fn go(&self) -> Option<u64> {
        match self.call {
            Some(Call::Obeys { go, .. }) => go,
            _ => None,
        }
    }

    pub fn miss(&mut self, what: Missed) {
        if let Some(Call::Obeys { missed, .. }) = &mut self.call {
            missed.get_or_insert(what);
        }
    }

    /// The first choice told that `which` gives something for; it counts once.
    fn take<T>(&mut self, which: impl Fn(&Choice) -> Option<T>) -> Option<T> {
        let Some(Call::Obeys { choices, .. }) = &mut self.call else { return None };
        let (i, found) = choices.iter().enumerate().find_map(|(i, choice)| Some((i, which(choice)?)))?;
        choices.remove(i);
        Some(found)
    }

    pub fn went(&mut self) -> Option<GoWay> {
        self.take(|choice| if let Choice::Went(way) = choice { Some(*way) } else { None })
    }

    pub fn started(&mut self, cue: CueId) -> Option<Started> {
        self.take(|choice| match choice {
            Choice::Started(of, started) if *of == cue => Some(*started),
            _ => None,
        })
    }

    /// What becomes of `cue`, the target of a start cue: [`Started::Anew`] if it is to be started, which
    /// [`Mirror::started`] says more of.
    pub fn target(&mut self, cue: CueId) -> Option<Started> {
        let Some(Call::Obeys { choices, .. }) = &self.call else { return None };
        let of = choices.iter().find_map(|choice| match choice {
            Choice::Started(of, started) if *of == cue => Some(*started),
            _ => None,
        })?;
        match of {
            Started::Anew | Started::Again => Some(Started::Anew),
            Started::Resumed | Started::Second | Started::Refused => self.started(cue),
        }
    }

    /// What a toggle comes to that would pause here if `own`.
    pub fn pauses(&mut self, own: bool) -> bool {
        self.note(|| Choice::Paused(own));
        let told = self.take(|choice| if let Choice::Paused(pause) = choice { Some(*pause) } else { None });
        told.unwrap_or(own)
    }

    /// While obeying: how `cue` is to be sent on, if at all.
    pub fn skipped(&mut self, cue: CueId) -> Option<Option<Skipped>> {
        self.obeys().then(|| {
            self.take(|choice| match choice {
                Choice::Skipped(of, skipped) if *of == cue => Some(*skipped),
                _ => None,
            })
        })
    }

    /// While obeying: where to jump, maybe nowhere.
    pub fn jump(&mut self) -> Option<Vec<Place>> {
        self.obeys().then(|| {
            let of = |choice: &Choice| if let Choice::Jump(to) = choice { Some(to.clone()) } else { None };
            self.take(of).unwrap_or_default()
        })
    }

    /// While obeying: which voices leave loops, maybe none.
    pub fn left(&mut self) -> Option<Vec<Left>> {
        self.obeys().then(|| {
            let of =
                |choice: &Choice| if let Choice::Left(left) = choice { Some(left.clone()) } else { None };
            self.take(of).unwrap_or_default()
        })
    }

    /// The value something relative comes to that would come to `own` here.
    pub fn value(&mut self, of: impl Fn() -> ValueOf, own: f64) -> f64 {
        if self.call.is_none() {
            return own;
        }
        self.note(|| Choice::Value(of(), own));
        let exact = |is: &ValueOf| *is == of();
        // A playlist may be an item behind here.
        let near = |is: &ValueOf| is.of_cue() == of().of_cue();
        let told = [&exact as &dyn Fn(&ValueOf) -> bool, &near].into_iter().find_map(|fits| {
            self.take(|choice| match choice {
                Choice::Value(is, value) if fits(is) => Some(*value),
                _ => None,
            })
        });
        told.unwrap_or(own)
    }

    /// Whether a voice of `cue` gets a stretcher, which it would here if `own`.
    pub fn stretches(&mut self, cue: CueId, own: bool) -> bool {
        self.note(|| Choice::Stretches(cue, own));
        let told = self.take(|choice| match choice {
            Choice::Stretches(of, gets) if *of == cue => Some(*gets),
            _ => None,
        });
        told.unwrap_or(own)
    }

    /// How many reverbs count as running as a voice of `cue` that has some begins, here `own`.
    pub fn reverbs(&mut self, cue: CueId, own: usize) -> usize {
        self.note(|| Choice::Reverbs(cue, own));
        let told = self.take(|choice| match choice {
            Choice::Reverbs(of, others) if *of == cue => Some(*others),
            _ => None,
        });
        told.unwrap_or(own)
    }

    /// The time (seconds) of a stopwatch and whether it runs, which would be `own` here.
    pub fn stopwatch(&mut self, id: &str, own: (f64, bool)) -> (f64, bool) {
        self.note(|| Choice::Stopwatch(id.to_owned(), own.0, own.1));
        let told = self.take(|choice| match choice {
            Choice::Stopwatch(of, secs, runs) if of == id => Some((*secs, *runs)),
            _ => None,
        });
        told.unwrap_or(own)
    }

    /// Counts a start of playlist `cue`; returns its number.
    pub fn begin(&mut self, cue: CueId) -> u64 {
        let own = self.begun.get(&cue).map_or(1, |begun| begun + 1);
        self.note(|| Choice::Begun(cue, own));
        let told = self.take(|choice| match choice {
            Choice::Begun(of, start) if *of == cue => Some(*start),
            _ => None,
        });
        let start = told.unwrap_or(own);
        self.begun.insert(cue, start);
        start
    }

    /// Notes which playlists a fast-forward has started, from which start on; `before`: how often each had until then.
    pub fn note_begun(&mut self, before: &HashMap<CueId, u64>) {
        let started = self.begun.iter().map(|(cue, starts)| (*cue, *starts, before.get(cue).copied()));
        let started = started.filter(|(_, starts, before)| Some(*starts) != *before);
        let first: Vec<_> = started.map(|(cue, _, before)| (cue, before.unwrap_or_default() + 1)).collect();
        first.into_iter().for_each(|(cue, start)| self.note(|| Choice::Begun(cue, start)));
    }

    /// Before a fast-forward that is told: its playlists start with the numbers they had there.
    pub fn count_as_told(&mut self) {
        while let Some((cue, start)) = self.take(|choice| match choice {
            Choice::Begun(cue, start) => Some((*cue, *start)),
            _ => None,
        }) {
            self.begun.insert(cue, start.saturating_sub(1));
        }
    }

    /// The number of the start of playlist `cue` to come.
    fn next_start(&self, cue: CueId) -> u64 {
        self.begun.get(&cue).map_or(1, |begun| begun + 1)
    }

    /// The order told for the start of playlist `cue` to come, if it fits the list `list`.
    pub fn told_next(&self, cue: CueId, list: &PlaylistCue) -> Option<Order> {
        if self.orders.is_empty() {
            return None;
        }
        self.orders.get(&(cue, self.next_start(cue))).filter(|order| order.fits(list)).cloned()
    }
}
