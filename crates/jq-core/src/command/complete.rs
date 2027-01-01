//! What can come next in a command line.

use std::collections::HashSet;

use jq_show::{Bus, Cue, CueId, CueKind, Effect, EffectKind, EffectRef, GroupCue, Show, with_inner};

use super::grammar::{FORMS, Form, Part, SYNTAX, TOPICS, squash};
use super::parse::{Want, is_osc, several, tokens, walk};
use super::pick::{Who, meant};
use super::setting::{
    Field, Given, Kind, SendTo, Setting, Takers, Verb, curve_word, find_bus, names, now, now_of_bus,
};
use super::value::{parts_typed, sends_typed};
use super::{EffectPart, Expect, Problem, Scene, parse, plays_file, unavailable};
use crate::busses::bus_named;
use crate::keys::ControlAction;

/// Cues suggested at most, the words that stand for some included.
const MOST_CUES: usize = 8;

/// What a suggestion stands for.
#[derive(Clone, Debug, PartialEq)]
pub enum Meaning {
    /// A word of the commands; the key of what it does ([`super::keys`]).
    Word(&'static str),
    /// A property.
    Field(Field),
    /// What a property can be.
    Choice(Field, &'static str),
    /// The present value of a property, to be changed.
    Current,
    Cue(CueId),
    /// `selected`, `playhead` or `running`, and the cues it means now.
    Named(Vec<CueId>),
    /// An item of a playlist: its file.
    Item(String),
    Watch,
    Page,
    Bus,
    /// An input of the show.
    Input,
    Device,
    /// A curve of a library, whose name this is.
    Curve(String),
    /// A chain of effects of one.
    Chain(String),
    /// The panel of this action of the keys.
    Panel(ControlAction),
}

/// A word that can come next.
#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    /// The word as it is put into the line (in quotes where it needs them).
    pub insert: String,
    pub meaning: Meaning,
    /// More has to follow.
    pub goes_on: bool,
    /// Why it would be refused at the moment; those come last.
    pub off: Option<Problem>,
}

/// What can come next.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Completion {
    /// Where the word being typed begins; a suggestion replaces the line from here.
    pub start: usize,
    pub suggestions: Vec<Suggestion>,
    /// The value to type here.
    pub expects: Option<Expect>,
    /// The cues the line is about.
    pub cues: Vec<CueId>,
}

/// The word being typed.
#[derive(Default)]
struct Begun {
    /// In lower case.
    text: String,
    squashed: String,
    quoted: bool,
}

impl Begun {
    /// Whether `word` of the grammar begins with it.
    fn begins(&self, word: &str) -> bool {
        !self.quoted && (word.starts_with(&self.text) || squash(word).starts_with(&self.squashed))
    }
}

/// One of each kind of `cues`, by which to tell what can be done with them; a group with one cue that sounds at most,
/// if there is one that plays files.
fn kinds(cues: &[CueId], show: &Show) -> Vec<Cue> {
    let mut seen = HashSet::new();
    let mut kinds = Vec::new();
    for cue in cues.iter().filter_map(|id| show.cue(*id)) {
        let trigger = std::mem::discriminant(&cue.second_trigger);
        let own = (cue.link.is_some(), cue.preset.is_some(), show.is_root(cue.id));
        let fade = match &cue.kind {
            CueKind::Volume(volume) => Some((
                std::mem::discriminant(&volume.action),
                volume.can_fade_sends(),
                volume.fades_level(),
                volume.sends.is_empty(),
            )),
            _ => None,
        };
        let effects = cue.kind.own_chain().map(|chain| EffectRef::all(chain));
        if !seen.insert((cue.kind.type_name(), trigger, own, fade, effects)) {
            continue;
        }
        kinds.push(match &cue.kind {
            CueKind::Group(group) => {
                let inside = cue.descendants().into_iter().filter_map(|id| show.cue(id));
                let sounds = |cue: &&Cue| cue.is_sounding() && !cue.is_group();
                let first = inside.into_iter().filter(sounds).min_by_key(|cue| !plays_file(cue));
                let cues = first.cloned().into_iter().collect();
                let mut small = Cue::new(CueKind::Group(GroupCue { mode: group.mode, cues }));
                (small.id, small.link, small.second_trigger) = (cue.id, cue.link, cue.second_trigger);
                small
            }
            _ => cue.clone(),
        });
    }
    kinds
}

/// What can come next in `line`, at the end of which is typed.
pub fn complete(line: &str, scene: &Scene) -> Completion {
    let mut words = tokens(line);
    if is_osc(&words) {
        return Completion::default();
    }
    // The last word, unless it is over.
    let word = words.pop_if(|word| word.at.end == line.len() && (word.open || !word.quoted));
    let start = word.as_ref().map_or(line.len(), |word| word.at.start);
    let begun = word.map_or_else(Begun::default, |word| {
        let text = word.text.to_lowercase();
        // `fade-` begins with `fade`.
        let squashed = squash(text.strip_suffix('-').filter(|rest| !rest.is_empty()).unwrap_or(&text));
        Begun { text, squashed, quoted: word.quoted }
    });
    let mut completion = Completion { start, ..Completion::default() };
    let selected = !meant(&Who::Selected, scene, false).is_empty();
    let off = |form: &Form, bare: bool| match form.act {
        _ if form.edits && !scene.edit => Some(Problem::ShowMode),
        _ if bare && !selected => Some(Problem::NoneSelected),
        act => act.and_then(|act| unavailable(act, scene)),
    };
    let mut walks: Vec<_> = FORMS.iter().map(|form| walk(form, &words)).collect();
    walks.retain(|walk| walk.fitted == words.len());
    // Without a word the line is not about the selected ones yet.
    walks.retain(|walk| !(walk.typed.bare && words.is_empty() && !selected));
    // Cues are suggested once for all commands: where one of them takes it, several, and those in groups.
    let numbers = walks.iter().flat_map(|walk| &walk.wants).filter_map(|want| match want {
        Want::Cue { one, listed } => Some((*one, *listed)),
        _ => None,
    });
    let numbers = numbers.reduce(|all, next| (all.0 && next.0, all.1 && next.1));
    if let Some((one, listed)) = numbers {
        completion.expects = Some(Expect::Cue);
        completion.cues(one, listed, &begun, scene);
    }
    // What can be done first, so that a word of both counts as available.
    walks.sort_by_key(|walk| off(walk.form, walk.typed.bare).is_some());
    // The cues named are the same for all commands but for `listed`.
    let mut picked: [Option<(Vec<CueId>, Vec<Cue>)>; 2] = [None, None];
    for walk in walks {
        let (form, typed) = (walk.form, &walk.typed);
        let mut of_line = Vec::new();
        if let Some(pick) = &typed.cues {
            let listed = form.only_listed(typed);
            let (cues, kinds) = picked[usize::from(listed)].get_or_insert_with(|| {
                let cues = pick.cues(scene, listed).unwrap_or_default();
                let kinds = kinds(&cues, scene.show);
                (cues, kinds)
            });
            if !cues.is_empty() && !kinds.iter().any(|cue| form.fits(cue)) {
                continue;
            }
            if completion.cues.is_empty() && !words.is_empty() {
                completion.cues.clone_from(cues);
            }
            // As what stands before in the line leaves them.
            let takers = Takers::among(&*kinds);
            let after = |cue: &Cue| {
                let set = |cue: Cue, setting: &Setting| {
                    let setting = setting.resolved(scene).ok();
                    setting.and_then(|setting| setting.on(&cue, scene.show, scene.lengths)).unwrap_or(cue)
                };
                typed.settings.iter().filter(|setting| takers.has(setting.field, cue)).fold(cue.clone(), set)
            };
            // What an item can have does not depend on its playlist.
            if typed.items.is_none() {
                of_line = kinds.iter().map(after).collect();
            }
        }
        let bus = typed.bus.as_ref().and_then(|name| find_bus(scene.show, name).ok());
        let before = completion.suggestions.len();
        // Single effects are taken out, not the chains of the libraries.
        let takes_out = |part: &Part| matches!(part, Part::Settings(Verb::Remove | Verb::BusRemove));
        let scene = match form.parts.iter().any(takes_out) {
            true => &Scene { chains: &[], ..*scene },
            false => scene,
        };
        // More than one thing can be said of an effect.
        let is_said = |field: Field| {
            !matches!(field, Field::Effect(_, EffectPart::Whole))
                && typed.settings.iter().any(|setting| setting.field == field)
        };
        for want in walk.wants {
            if matches!(want, Want::Field(field, _) if is_said(field)) {
                continue;
            }
            // Of a bus there may be nothing left to join.
            if let (Want::Word("and", _), Some(bus)) = (want, bus)
                && let Some(verb) = form.parts.iter().find_map(|part| match part {
                    Part::Settings(verb) => Some(*verb),
                    _ => None,
                })
                && !verb.fields().any(|field| !is_said(field) && now_of_bus(field, bus, scene.show).is_some())
            {
                continue;
            }
            completion.want(want, &of_line, bus, &begun, scene);
        }
        if let Some(problem) = off(form, typed.bare) {
            let new = completion.suggestions.iter_mut().skip(before);
            new.for_each(|suggestion| suggestion.off = Some(problem.clone()));
        }
    }
    for suggestion in &mut completion.suggestions {
        let line = format!("{}{}", &line[..start], suggestion.insert);
        suggestion.goes_on = !matches!(parse(&line), Some(Ok(_)));
    }
    // What is asked for least often, and what would be refused.
    completion.suggestions.sort_by_key(|suggestion| match suggestion.meaning {
        _ if suggestion.off.is_some() => 2,
        // The words of a curve are the same everywhere, so they come before the names of the libraries.
        Meaning::Word("thru" | "plus" | "minus" | "and") | Meaning::Curve(_) | Meaning::Chain(_) => 1,
        _ => 0,
    });
    // Nothing left to suggest for a word typed in full.
    if let [only] = &completion.suggestions[..]
        && !only.goes_on
        && !matches!(only.meaning, Meaning::Cue(_))
        && only.insert == begun.text
    {
        completion.suggestions.clear();
    }
    completion
}

/// `text` in quotes: single ones where double ones stand in it.
pub(super) fn quoted(text: &str) -> String {
    if text.contains(['"', '\\']) && !text.contains('\'') {
        return format!("'{text}'");
    }
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A cue's number as it is typed after `cue`.
fn cue_number(number: &str) -> String {
    let odd = number.contains(|c: char| c.is_whitespace())
        || number.starts_with(['"', '\''])
        || matches!(number, "+" | "-")
        || several(number).is_some()
        || Who::WORDS.iter().any(|(word, _)| squash(word) == squash(number));
    if odd { quoted(number) } else { number.to_owned() }
}

/// The chains of effects a line is about: those of `cues` and of what is in them, of an effect cue its state and
/// those of its targets, or that of `bus`.
fn chains(cues: &[Cue], bus: Option<&Bus>, show: &Show) -> Vec<Vec<Effect>> {
    let of = |cue: &Cue| match &cue.kind {
        CueKind::Effect(effect) => {
            let state = [&effect.chain].into_iter().chain(show.target_chains(cue));
            state.map(|chain| chain.to_vec()).collect()
        }
        CueKind::Group(group) => chains(&group.cues, None, show),
        kind => kind.effects().map(<[Effect]>::to_vec).into_iter().collect(),
    };
    cues.iter().flat_map(of).chain(bus.map(|bus| bus.effects.to_vec())).collect()
}

impl Completion {
    fn add(&mut self, insert: String, meaning: Meaning) {
        if !self.suggestions.iter().any(|other| other.insert == insert) {
            self.suggestions.push(Suggestion { insert, meaning, goes_on: false, off: None });
        }
    }

    fn word(&mut self, word: &str, meaning: Meaning, begun: &Begun) {
        if begun.begins(word) {
            self.add(word.to_owned(), meaning);
        }
    }

    /// Something that stands in quotes.
    fn name(&mut self, name: &str, meaning: Meaning, begun: &Begun) {
        if !name.is_empty() && !name.contains('\n') && name.to_lowercase().starts_with(&begun.text) {
            self.add(quoted(name), meaning);
        }
    }

    /// What can stand for `want`; `cues`: one of each kind of those the line is about, `bus`: the one it is about.
    fn want(&mut self, want: Want, cues: &[Cue], bus: Option<&Bus>, begun: &Begun, scene: &Scene) {
        let show = scene.show;
        match want {
            Want::Word(word, key) => self.word(word, Meaning::Word(key), begun),
            Want::Panel(word, panel) => self.word(word, Meaning::Panel(panel), begun),
            Want::Field(field, verb) => {
                let has = |cue: &Cue| match verb {
                    Verb::Items => true,
                    _ => now(field, cue, show).is_some(),
                };
                let fits = match bus {
                    Some(bus) => now_of_bus(field, bus, show).is_some(),
                    None => cues.is_empty() || cues.iter().any(has),
                };
                if fits {
                    self.word(field.name(), Meaning::Field(field), begun);
                }
            }
            Want::Nth(kind) => {
                let count = |chain: &Vec<Effect>| chain.iter().filter(|own| own.kind.of() == kind).count();
                let most = chains(cues, bus, show).iter().map(count).max().unwrap_or_default();
                for number in 2..=most {
                    let field = Field::Effect(EffectRef { kind, number: number as u32 }, EffectPart::Whole);
                    self.word(&number.to_string(), Meaning::Field(field), begun);
                }
            }
            Want::Band(effect) => {
                let bands = |chain: &Vec<Effect>| match effect.find(chain).map(|effect| &effect.kind) {
                    Some(EffectKind::Eq(eq)) => eq.bands.len(),
                    _ => 0,
                };
                let most = chains(cues, bus, show).iter().map(bands).max().unwrap_or_default();
                for band in 1..=most {
                    let field = Field::Effect(effect, EffectPart::BandOn(band));
                    self.word(&band.to_string(), Meaning::Field(field), begun);
                }
            }
            Want::Choice(field, word) => {
                let curve = (field.kind() == Kind::Curve).then(|| curve_word(word)).flatten();
                // Which bus does not matter.
                let (id, name) = Default::default();
                let to = match word {
                    "bus" if field == Field::Targets => Given::Named { id, name },
                    "bus-fader" => Given::Fader { id, name },
                    "bus-effects" => Given::BusEffects { id, name },
                    // No step is silence.
                    "-inf" if field == Field::Bus => {
                        let send = SendTo { id, name, level_db: Some(f64::NEG_INFINITY), step: false };
                        Given::Among { add: true, those: Box::new(Given::Sends(vec![send])) }
                    }
                    word => curve.unwrap_or(Given::Word(word)),
                };
                let takers = Takers::among(cues);
                let fits = |cue: &Cue| {
                    let setting = Setting { field, to: to.clone() };
                    takers.has(field, cue) && setting.on(cue, show, scene.lengths).is_some()
                };
                // Only the words of a list of them depend on the cue, and some others.
                let depends = matches!(
                    field.kind(),
                    Kind::Words(_)
                        | Kind::Timecode
                        | Kind::Curve
                        | Kind::Follow
                        | Kind::Count
                        | Kind::Targets
                        | Kind::Sends
                ) || matches!(field, Field::Volume | Field::Effect(..)) && word == "none"
                    || field == Field::Duration;
                if !depends || cues.is_empty() || cues.iter().any(fits) {
                    self.word(word, Meaning::Choice(field, word), begun);
                }
            }
            // Suggested before.
            Want::Cue { .. } => {}
            Want::Named { one, listed } => {
                for (word, who) in Who::WORDS {
                    let cues = meant(who, scene, listed);
                    if !cues.is_empty() && (cues.len() == 1 || !one) {
                        self.word(word, Meaning::Named(cues), begun);
                    }
                }
            }
            Want::Value(expects) => {
                self.expects = self.expects.or(Some(expects));
                self.value(expects, begun, scene);
            }
        }
    }

    fn value(&mut self, expects: Expect, begun: &Begun, scene: &Scene) {
        let show = scene.show;
        match expects {
            Expect::Watch => {
                show.stopwatches.iter().for_each(|watch| self.name(&watch.name, Meaning::Watch, begun));
            }
            Expect::Page => {
                show.soundboard.iter().for_each(|page| self.name(&page.name, Meaning::Page, begun))
            }
            Expect::Bus => {
                show.busses.iter().for_each(|bus| self.name(&bus.name, Meaning::Bus, begun));
            }
            Expect::Topic => {
                for (topic, key) in TOPICS {
                    self.word(topic, Meaning::Word(key), begun);
                }
                // Each word once, with the first command it belongs to.
                for form in FORMS {
                    self.word(form.words().last().unwrap_or_default(), Meaning::Word(form.key), begun);
                }
                for field in Verb::Set.fields() {
                    self.word(field.name(), Meaning::Field(field), begun);
                }
                for (word, _, key) in SYNTAX.iter().filter(|(word, ..)| !word.is_empty()) {
                    self.word(word, Meaning::Word(key), begun);
                }
            }
            Expect::Flag => self.current(Field::FlagNote, begun, show),
            Expect::Item => {
                let cue = if let [cue] = self.cues[..] { show.cue(cue) } else { None };
                let Some(CueKind::Playlist(playlist)) = cue.map(|cue| &cue.kind) else { return };
                let items = playlist.items.iter().enumerate().map(|(at, item)| ((at + 1).to_string(), item));
                for (number, item) in items.filter(|(number, _)| begun.begins(number)).take(MOST_CUES) {
                    self.add(number, Meaning::Item(item.file.clone()));
                }
            }
            Expect::Value(field) => {
                let meaning = match field {
                    Field::Bus | Field::Effect(_, EffectPart::SideChain) => Some(Meaning::Bus),
                    Field::Input => Some(Meaning::Input),
                    Field::Device => Some(Meaning::Device),
                    Field::Stopwatch => Some(Meaning::Watch),
                    _ => None,
                };
                if let Some(meaning) = meaning {
                    names(field, show).into_iter().for_each(|name| self.name(name, meaning.clone(), begun));
                }
                if field.kind() == Kind::Curve {
                    for curve in scene.curves {
                        self.name(&curve.typed(scene.curves), Meaning::Curve(curve.library.clone()), begun);
                    }
                }
                if field.kind() == Kind::Chain {
                    for chain in scene.chains {
                        self.name(&chain.typed(scene.chains), Meaning::Chain(chain.library.clone()), begun);
                    }
                }
                self.current(field, begun, show);
            }
            _ => {}
        }
    }

    /// The present text of the one cue, to be changed rather than typed anew.
    fn current(&mut self, field: Field, begun: &Begun, show: &Show) {
        let [cue] = self.cues[..] else { return };
        match (field.kind(), show.cue(cue).and_then(|cue| now(field, cue, show))) {
            (Kind::Text, Some(Given::Text(now))) => self.name(&now, Meaning::Current, begun),
            (Kind::Color | Kind::Timecode, Some(Given::Text(now))) => {
                self.word(&now, Meaning::Current, begun)
            }
            (Kind::Number, Some(Given::Text(now))) if now.to_lowercase().starts_with(&begun.text) => {
                self.add(cue_number(&now), Meaning::Current);
            }
            (Kind::Texts, Some(Given::Texts(now))) if begun.text.is_empty() => {
                let all: Vec<String> = now.iter().map(|text| quoted(text)).collect();
                self.add(all.join(" + "), Meaning::Current);
            }
            // Only if it means the same again: not with a bus that is gone, nor the second of two of one name.
            (Kind::Sends, Some(Given::Sends(now)))
                if begun.text.is_empty()
                    && now.iter().all(|to| bus_named(show, &to.name).is_some_and(|bus| bus.id == to.id)) =>
            {
                self.add(sends_typed(&now), Meaning::Current);
            }
            (Kind::Parts, Some(Given::Parts(now))) if begun.text.is_empty() => {
                self.add(parts_typed(&now), Meaning::Current);
            }
            _ => {}
        }
    }

    /// The cues by number and title: one typed in full, then those beginning with it, then the titles that have it;
    /// among equals the running ones first, then those from the playhead on.
    fn cues(&mut self, one: bool, listed: bool, begun: &Begun, scene: &Scene) {
        // (Not those of buttons and triggers: commands are only for the cue list.)
        let listed_cues = &scene.show.cues;
        let all: Vec<&Cue> = if listed { listed_cues.iter().collect() } else { with_inner(listed_cues) };
        let at_playhead =
            scene.playhead.and_then(|id| all.iter().position(|cue| cue.id == id)).unwrap_or_default();
        let typed = &begun.text;
        let rank = |cue: &Cue| {
            let (number, title) = (cue.number.to_lowercase(), cue.title.to_lowercase());
            match () {
                () if number == *typed => Some(0),
                () if number.starts_with(typed) => Some(1),
                () if title.starts_with(typed) => Some(2),
                () if title.contains(typed) => Some(3),
                () => None,
            }
        };
        let mut numbers = HashSet::new();
        let mut found: Vec<_> = (all.iter().enumerate())
            // A number stands for the first cue that has it.
            .filter(|(_, cue)| !cue.number.is_empty() && numbers.insert(&cue.number) && !cue.is_scene())
            .filter_map(|(at, cue)| Some(((rank(cue)?, !(scene.runs)(cue.id), at < at_playhead, at), *cue)))
            .collect();
        found.sort_by_key(|(rank, _)| *rank);
        for (_, cue) in found.into_iter().take(MOST_CUES) {
            self.add(cue_number(&cue.number), Meaning::Cue(cue.id));
        }
        if !one && typed.is_empty() {
            self.add("*".to_owned(), Meaning::Word("syntax.pattern"));
        }
    }
}
