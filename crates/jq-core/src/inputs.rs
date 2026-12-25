//! The show's live inputs in the engines: which slot each has, what it comes from on this computer, and what is wrong
//! with it.
//!
//! The runner opens no device. It says what the engines need ([`Inputs::routes`]): a [`InputRoute`] for each input and
//! engine, with an id that is never used again. Whoever has the devices compares the ids with those it serves, hands in
//! a reader for each new one ([`crate::Runner::connect_input`]), closes what is no longer listed, and tells how each
//! input is doing ([`crate::Runner::set_input_status`]). A new source, a new engine or an input that was gone for a
//! while give a new route, so there is nothing else to look for.
//!
//! The main engine takes in every input a cue of the show uses, all along, so that a GO finds it running, those still
//! played by a cue that was changed meanwhile, and those of the settings that are tried. A separate preview engine takes
//! in only what the preview plays.
//!
//! A slot belongs to an input for as long as one of these wants it, assigned or not: a voice plays the slot, whatever is
//! connected to it. It goes to another input only once the engine has given back all that was connected, so nothing of
//! the old input, neither its sound nor its reports, is taken for the new one's.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use jq_engine::{Controller, EngineError, InputReader, MAX_INPUTS, db_to_gain};
use jq_i18n::Detail;
use jq_show::{LiveCue, Show, SoundCue};

use crate::settings::{InputPatches, InputSource};

// Every input of a show has a place in the engine.
const _: () = assert!(jq_show::MAX_INPUTS == MAX_INPUTS);

/// How long an input has to be as it is now before the operator is told while a cue plays it.
const TELL_AFTER: Duration = Duration::from_millis(300);
/// Shortest time between two notices of one input while cues play it, however often it drops out.
const TELL_AGAIN: Duration = Duration::from_secs(2);

/// Which engine takes an input in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InputEngine {
    Main,
    /// That of a separate preview device.
    Preview,
}

/// An input an engine needs a reader of ([`crate::Runner::input_routes`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputRoute {
    /// This need alone, never used again.
    pub id: u64,
    /// The input's id in the show.
    pub input: String,
    pub engine: InputEngine,
    /// What it is on this computer.
    pub source: InputSource,
}

/// How an input is doing, as whoever has the devices sees it.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum InputStatus {
    /// Not running yet, and nothing has failed so far.
    #[default]
    Opening,
    Running,
    /// The device or program is not there.
    NotFound(Detail),
    /// It was lost or cannot be opened.
    Failed(Detail),
    /// It runs, but for a while nothing but digital silence has come in.
    Silent,
    /// The same of a program, as that is muted or at 0 in the system's volume mixer.
    Muted,
}

/// Why an input is not heard.
#[derive(Clone, Debug, PartialEq)]
pub enum InputProblem {
    /// The show has no such input, or the cue names none.
    NotInShow,
    /// The show has more inputs than can be played, and this is one too many.
    BeyondLimit,
    /// It is not assigned on this computer.
    NotAssigned,
    NotFound(Detail),
    Failed(Detail),
    /// Muted, not plugged in or turned down ([`InputStatus::Silent`]).
    Silent,
    /// The program is muted or at 0 in the system's volume mixer ([`InputStatus::Muted`]).
    Muted,
    /// It should run, but nothing comes from it.
    NoSignal,
}

/// The live cue as a sound cue of no file, which its voice is started as: the same level, pan, busses, fades
/// and effects, and an end if it has one.
pub(crate) fn as_sound(live: &LiveCue) -> SoundCue {
    SoundCue {
        busses: live.busses.clone(),
        volume_db: live.volume_db,
        pan: live.pan,
        end: live.length(),
        fade_in: live.fade_in,
        fade_out: live.fade_out,
        end_fade: live.end_fade_secs() > 0.0,
        curves: live.curves.clone(),
        effects: live.effects.clone(),
        ..SoundCue::placeholder()
    }
}

/// A slot no input has: a voice on it is silent.
pub(crate) const NO_SLOT: usize = MAX_INPUTS;

#[derive(Debug, PartialEq)]
enum Use {
    Free,
    /// The input with this id.
    Input(String),
    /// Its input is no longer wanted; the engine still has something of it.
    Closing,
}

struct Slot {
    used: Use,
    route: Option<InputRoute>,
    /// Readers the engine was given and has not given back.
    readers: u32,
    /// What is connected has to go; the engine was not told yet.
    disconnect: bool,
    /// The gain the engine was told.
    gain: f32,
    /// Whether anything comes, as the engine told last of what is connected now.
    delivers: Option<bool>,
}

/// The input slots of one engine.
struct Table {
    engine: InputEngine,
    slots: Vec<Slot>,
}

fn new_route() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

impl Table {
    fn new(engine: InputEngine) -> Self {
        let slot = || Slot {
            used: Use::Free,
            route: None,
            readers: 0,
            disconnect: false,
            gain: 1.0,
            delivers: None,
        };
        Self { engine, slots: (0..MAX_INPUTS).map(|_| slot()).collect() }
    }

    fn slot_of(&self, input: &str) -> Option<usize> {
        self.slots.iter().position(|slot| matches!(&slot.used, Use::Input(id) if id == input))
    }

    fn input_in(&self, slot: usize) -> Option<&str> {
        match &self.slots.get(slot)?.used {
            Use::Input(id) => Some(id),
            Use::Free | Use::Closing => None,
        }
    }

    /// Gives slots to the inputs `wanted` and takes them from the others. What the engine's queue has no room for still
    /// differs and goes out with the next call. Returns the inputs that got a new source, or lost theirs.
    fn sync(&mut self, wanted: &[&str], patches: &InputPatches, engine: &mut Controller) -> Vec<String> {
        for slot in &mut self.slots {
            if matches!(&slot.used, Use::Input(id) if !wanted.contains(&id.as_str())) {
                (slot.used, slot.route, slot.delivers) = (Use::Closing, None, None);
                slot.disconnect = slot.readers > 0;
            }
            if slot.used == Use::Closing && slot.readers == 0 {
                slot.used = Use::Free;
            }
        }
        for input in wanted {
            if self.slot_of(input).is_none()
                // It gets one as soon as another is given back.
                && let Some(slot) = self.slots.iter_mut().find(|slot| slot.used == Use::Free)
            {
                slot.used = Use::Input((*input).to_owned());
            }
        }
        let mut moved = Vec::new();
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if let Use::Input(id) = &slot.used {
                let patch = patches.get(id);
                let source = patch.map(|patch| &patch.source);
                if source != slot.route.as_ref().map(|route| &route.source) {
                    slot.route = source.map(|source| InputRoute {
                        id: new_route(),
                        input: id.clone(),
                        engine: self.engine,
                        source: source.clone(),
                    });
                    (slot.disconnect, slot.delivers) = (slot.readers > 0, None);
                    moved.push(id.clone());
                }
                let gain = patch.map_or(slot.gain, |patch| db_to_gain(patch.gain() as f32));
                if gain != slot.gain && engine.set_input_gain(index, gain).is_ok() {
                    slot.gain = gain;
                }
            }
            if slot.disconnect && engine.disconnect_input(index).is_ok() {
                slot.disconnect = false;
            }
        }
        moved
    }

    /// Connects `reader` for the route `id`; whether the engine took it.
    fn connect(&mut self, id: u64, reader: InputReader, engine: &mut Controller) -> bool {
        let of = |slot: &Slot| slot.route.as_ref().is_some_and(|route| route.id == id);
        let Some(index) = self.slots.iter().position(of) else { return false };
        let connected: Result<(), EngineError> = engine.connect_input(index, reader);
        if connected.is_ok() {
            let slot = &mut self.slots[index];
            // (It takes the place of what was connected.)
            (slot.readers, slot.disconnect, slot.delivers) = (slot.readers + 1, false, None);
        }
        connected.is_ok()
    }

    /// The engine has given back something that was connected to `slot`.
    fn closed(&mut self, slot: usize) {
        if let Some(slot) = self.slots.get_mut(slot) {
            slot.readers = slot.readers.saturating_sub(1);
        }
    }

    fn delivers(&mut self, slot: usize, live: bool) {
        if let Some(slot) = self.slots.get_mut(slot).filter(|slot| slot.route.is_some() && !slot.disconnect) {
            slot.delivers = Some(live);
        }
    }

    fn routes(&self) -> impl Iterator<Item = &InputRoute> {
        self.slots.iter().filter_map(|slot| slot.route.as_ref())
    }
}

/// An input played by running cues, and what the operator knows of it.
struct Played {
    input: String,
    told: Option<InputProblem>,
    told_at: Option<Instant>,
    /// What it is instead by now, and since when.
    now: Option<(Option<InputProblem>, Instant)>,
    /// Told once that it is silent: that comes and goes with a mute key.
    told_silent: bool,
    /// Told once that its program is muted, which says more.
    told_muted: bool,
    /// Told once that it is heard twice: that comes and goes with each pause of the program.
    told_doubled: bool,
}

impl Played {
    /// Notes that the operator is told of `problem`.
    fn tell(&mut self, problem: &Option<InputProblem>) {
        self.told_silent |= is_quiet(problem);
        self.told_muted |= *problem == Some(InputProblem::Muted);
    }
}

/// Whether all is well but for the level.
fn is_quiet(problem: &Option<InputProblem>) -> bool {
    matches!(problem, Some(InputProblem::Silent | InputProblem::Muted))
}

/// Whether the operator would be told the same but for the details.
fn same_kind(a: &Option<InputProblem>, b: &Option<InputProblem>) -> bool {
    a.as_ref().map(std::mem::discriminant) == b.as_ref().map(std::mem::discriminant)
}

/// See the module's documentation.
pub(crate) struct Inputs {
    main: Table,
    preview: Table,
    /// Heard in place of the settings' ([`crate::Runner::hear_inputs`]).
    pub(crate) tried: Option<InputPatches>,
    /// Those of the show's cues ([`Show::used_inputs`]).
    used: Vec<String>,
    status: HashMap<String, InputStatus>,
    /// Programs that also play directly on the output of the show.
    doubled: HashSet<String>,
    played: Vec<Played>,
}

impl Inputs {
    pub(crate) fn new() -> Self {
        Self {
            main: Table::new(InputEngine::Main),
            preview: Table::new(InputEngine::Preview),
            tried: None,
            used: Vec::new(),
            status: HashMap::new(),
            doubled: HashSet::new(),
            played: Vec::new(),
        }
    }

    pub(crate) fn follow_show(&mut self, show: &Show) {
        self.used = show.used_inputs().into_iter().map(str::to_owned).collect();
    }

    /// The preview has another engine: nothing is connected there.
    pub(crate) fn new_preview_engine(&mut self) {
        self.preview = Table::new(InputEngine::Preview);
    }

    /// Takes what is known of the inputs, and what is tried, to a new main engine's.
    pub(crate) fn carry_over(&mut self, next: &mut Self) {
        next.tried = self.tried.take();
        next.status = std::mem::take(&mut self.status);
        next.doubled = std::mem::take(&mut self.doubled);
    }

    /// What the inputs are on this computer, or are tried as.
    fn patches<'a>(&'a self, settings: &'a InputPatches) -> &'a InputPatches {
        self.tried.as_ref().unwrap_or(settings)
    }

    /// Brings the engines in line with what is wanted. `playing`: the inputs of running cues; `previewed`: that of the
    /// preview; `preview`: its engine, if it has one of its own.
    pub(crate) fn sync<'a>(
        &mut self,
        settings: &InputPatches,
        playing: impl Iterator<Item = &'a str>,
        previewed: Option<&'a str>,
        engine: &mut Controller,
        preview: Option<&mut Controller>,
    ) {
        let playing: Vec<&str> = playing.collect();
        let tried = self.tried.iter().flat_map(|tried| tried.keys()).map(String::as_str);
        let here = previewed.filter(|_| preview.is_none());
        let mut wanted: Vec<&str> = Vec::new();
        let used = self.used.iter().map(String::as_str);
        for input in playing.into_iter().chain(used).chain(here).chain(tried) {
            if !input.is_empty() && !wanted.contains(&input) {
                wanted.push(input);
            }
        }
        let patches = self.tried.as_ref().unwrap_or(settings);
        for input in self.main.sync(&wanted, patches, engine) {
            // What was told of the source before.
            self.status.remove(&input);
            self.doubled.remove(&input);
        }
        self.status.retain(|input, _| wanted.contains(&input.as_str()));
        self.doubled.retain(|input| wanted.contains(&input.as_str()));
        if let Some(preview) = preview {
            self.preview.sync(previewed.as_slice(), patches, preview);
        }
    }

    pub(crate) fn routes(&self) -> impl Iterator<Item = &InputRoute> {
        self.main.routes().chain(self.preview.routes())
    }

    pub(crate) fn connect(
        &mut self,
        route: u64,
        reader: InputReader,
        engine: &mut Controller,
        preview: Option<&mut Controller>,
    ) -> bool {
        let previewed = self.preview.routes().any(|of| of.id == route);
        match (previewed, preview) {
            (true, Some(preview)) => self.preview.connect(route, reader, preview),
            _ => self.main.connect(route, reader, engine),
        }
    }

    /// The slot a voice of `input` plays; [`NO_SLOT`] if it has none.
    pub(crate) fn slot(&self, input: &str, engine: InputEngine) -> usize {
        self.table(engine).slot_of(input).unwrap_or(NO_SLOT)
    }

    fn table(&self, engine: InputEngine) -> &Table {
        match engine {
            InputEngine::Main => &self.main,
            InputEngine::Preview => &self.preview,
        }
    }

    fn table_mut(&mut self, engine: InputEngine) -> &mut Table {
        match engine {
            InputEngine::Main => &mut self.main,
            InputEngine::Preview => &mut self.preview,
        }
    }

    /// The engine has given back a reader.
    pub(crate) fn closed(&mut self, engine: InputEngine, slot: usize) {
        self.table_mut(engine).closed(slot);
    }

    /// The engine tells whether anything comes in `slot`.
    pub(crate) fn delivers(&mut self, engine: InputEngine, slot: usize, live: bool) {
        self.table_mut(engine).delivers(slot, live);
    }

    /// The input the main engine's report of `slot` is about.
    pub(crate) fn metered(&self, slot: usize) -> Option<&str> {
        self.main.input_in(slot)
    }

    /// Whether the main engine takes it in.
    pub(crate) fn has(&self, input: &str) -> bool {
        self.main.slot_of(input).is_some_and(|slot| self.main.slots[slot].route.is_some())
    }

    pub(crate) fn set_status(&mut self, input: &str, status: InputStatus) -> bool {
        // (One that is not wanted any more: the devices are told later than the show changes.)
        if !self.has(input) || *self.status.get(input).unwrap_or(&InputStatus::Opening) == status {
            return false;
        }
        self.status.insert(input.to_owned(), status);
        true
    }

    pub(crate) fn set_doubled(&mut self, input: &str, doubled: bool) {
        if !doubled {
            self.doubled.remove(input);
        } else if self.has(input) && !self.doubled.contains(input) {
            self.doubled.insert(input.to_owned());
        }
    }

    /// What is wrong with an input that is played, whether or not the show still has it, as far as the settings and the
    /// devices tell.
    fn device_problem(&self, input: &str, settings: &InputPatches) -> Option<InputProblem> {
        if !self.patches(settings).contains_key(input) {
            return Some(InputProblem::NotAssigned);
        }
        match self.status.get(input)? {
            InputStatus::Opening | InputStatus::Running => None,
            InputStatus::NotFound(error) => Some(InputProblem::NotFound(error.clone())),
            InputStatus::Failed(error) => Some(InputProblem::Failed(error.clone())),
            InputStatus::Silent => Some(InputProblem::Silent),
            InputStatus::Muted => Some(InputProblem::Muted),
        }
    }

    /// Whether the input is another program.
    pub(crate) fn is_program(&self, input: &str, settings: &InputPatches) -> bool {
        let patch = self.patches(settings).get(input);
        patch.is_some_and(|patch| matches!(patch.source, InputSource::Program { .. }))
    }

    /// [`Inputs::device_problem`], and what the show says of it.
    pub(crate) fn problem(&self, show: &Show, input: &str, settings: &InputPatches) -> Option<InputProblem> {
        if show.input(input).is_none() {
            return Some(InputProblem::NotInShow);
        }
        if !show.playable_inputs().contains(&input) {
            return Some(InputProblem::BeyondLimit);
        }
        self.device_problem(input, settings)
    }

    /// What is wrong with an input that is played, also that nothing comes from it.
    pub(crate) fn heard_problem(&self, input: &str, settings: &InputPatches) -> Option<InputProblem> {
        let Some(slot) = self.main.slot_of(input) else { return Some(InputProblem::NotInShow) };
        self.device_problem(input, settings)
            .or_else(|| (self.main.slots[slot].delivers == Some(false)).then_some(InputProblem::NoSignal))
    }

    /// It runs, and something comes from it.
    fn is_heard(&self, input: &str) -> bool {
        let delivers = self.main.slot_of(input).and_then(|slot| self.main.slots[slot].delivers);
        delivers == Some(true) && self.status.get(input) == Some(&InputStatus::Running)
    }

    /// A cue that plays `input` started, and the operator was told of `problem`, if there is one.
    pub(crate) fn started(&mut self, input: &str, problem: Option<InputProblem>, now: Instant) {
        let index = self.played.iter().position(|played| played.input == input).unwrap_or_else(|| {
            self.played.push(Played {
                input: input.to_owned(),
                told: None,
                told_at: None,
                now: None,
                told_silent: false,
                told_muted: false,
                told_doubled: false,
            });
            self.played.len() - 1
        });
        let played = &mut self.played[index];
        played.tell(&problem);
        played.told_at = problem.is_some().then_some(now).or(played.told_at);
        (played.told, played.now) = (problem, None);
    }

    /// What has changed for the inputs of the running cues (`playing`) and is to be told now: the input's id, and what
    /// is wrong with it; `None`: it is back.
    pub(crate) fn news(
        &mut self,
        playing: &[&str],
        settings: &InputPatches,
        now: Instant,
    ) -> Vec<(String, Option<InputProblem>)> {
        if self.played.is_empty() && playing.is_empty() {
            return Vec::new();
        }
        let mut all = std::mem::take(&mut self.played);
        all.retain(|played| playing.contains(&played.input.as_str()));
        let mut news = Vec::new();
        for played in &mut all {
            let problem = self.heard_problem(&played.input, settings);
            // Another reason of the same kind (the next attempt to open it) is no news, and it is back only once it is
            // heard, not while it is opened again.
            let opening = problem.is_none() && played.told.is_some() && !self.is_heard(&played.input);
            if same_kind(&problem, &played.told) || opening {
                played.now = None;
                continue;
            }
            let since = match &played.now {
                Some((as_now, since)) if same_kind(as_now, &problem) => *since,
                _ => {
                    played.now = Some((problem, now));
                    continue;
                }
            };
            let soon = played.told_at.is_some_and(|at| now.saturating_duration_since(at) < TELL_AGAIN);
            if now.saturating_duration_since(since) < TELL_AFTER || soon {
                continue;
            }
            let known = match &problem {
                None => is_quiet(&played.told),
                Some(InputProblem::Silent) => played.told_silent,
                Some(InputProblem::Muted) => played.told_muted,
                Some(_) => false,
            };
            played.tell(&problem);
            (played.told, played.now) = (problem.clone(), None);
            if !known {
                played.told_at = Some(now);
                news.push((played.input.clone(), problem));
            }
        }
        self.played = all;
        news
    }

    /// Which of the inputs of the running cues (`playing`) are heard twice, and that was not told yet since a cue plays
    /// them.
    pub(crate) fn newly_doubled(&mut self, playing: &[&str]) -> Vec<String> {
        let mut found = Vec::new();
        for played in &mut self.played {
            let input = played.input.as_str();
            if !played.told_doubled && self.doubled.contains(input) && playing.contains(&input) {
                played.told_doubled = true;
                found.push(played.input.clone());
            }
        }
        found
    }
}
