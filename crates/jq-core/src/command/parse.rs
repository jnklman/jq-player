//! A typed line as a command: the words it has, and which form of [`FORMS`] they fit.

use std::ops::Range;

use jq_show::{EffectRef, EffectType};

use super::grammar::{self, FORMS, Form, Opt, PANELS, Part, TYPES, is_word, squash};
use super::pick::{ItemTerm, Pick, Term, Who};
use super::setting::{Field, Leap, Setting, Verb};
use super::{Command, Expect, NewCue, Problem, Switch, What};
use crate::keys::ControlAction;
use crate::osc;

/// A word of the line and where it stands; what stands in quotes is one word.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Token {
    pub text: String,
    pub at: Range<usize>,
    pub quoted: bool,
    /// Its quotes are not closed.
    pub open: bool,
    /// The text as words are compared ([`squash`]), once for all the forms it is held against.
    squashed: String,
}

/// The words of `line`. In double quotes `\"` is a quote and `\\` a backslash; in single ones everything is as it
/// stands there. A quote left open ends with the line.
pub(super) fn tokens(line: &str) -> Vec<Token> {
    let mut found = Vec::new();
    let mut chars = line.char_indices().peekable();
    while let Some(&(start, first)) = chars.peek() {
        if first.is_whitespace() {
            chars.next();
            continue;
        }
        let quoted = matches!(first, '"' | '\'');
        let (mut text, mut end, mut open) = (String::new(), line.len(), quoted);
        if quoted {
            chars.next();
        }
        while let Some(&(at, c)) = chars.peek() {
            if !quoted && c.is_whitespace() {
                end = at;
                break;
            }
            chars.next();
            match c {
                c if quoted && c == first => {
                    (end, open) = (at + 1, false);
                    break;
                }
                '\\' if first == '"' => text.extend(chars.next().map(|(_, c)| c)),
                c => text.push(c),
            }
        }
        let squashed = squash(&text);
        found.push(Token { text, at: start..end, quoted, open, squashed });
    }
    found
}

/// A page of the soundboard.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum PageName {
    Next,
    Previous,
    /// By its number or its name.
    Named(String),
}

/// What is to become of the show's mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ModeSetting {
    /// On: show mode.
    Mode(Switch),
    Locked(Switch),
}

/// What was typed for the parts of a form.
#[derive(Clone, Debug, Default)]
pub(super) struct Typed {
    pub cues: Option<Pick>,
    /// They were left out: the selected ones.
    pub bare: bool,
    pub items: Option<Vec<ItemTerm>>,
    pub settings: Vec<Setting>,
    /// The property whose value has begun or has yet to come.
    pub open: Option<Field>,
    pub modes: Vec<ModeSetting>,
    pub jump: Option<Leap>,
    /// Seconds it takes.
    pub over: Option<f64>,
    /// Seconds in the cue.
    pub at: Option<f64>,
    pub linked: bool,
    /// After those (`true`) or before them.
    pub place: Option<(bool, Pick)>,
    /// After that item (`true`) or before it, counted from 1.
    pub item_place: Option<(bool, usize)>,
    /// The cue named after `to`.
    pub to: Option<Pick>,
    pub watch: Option<String>,
    pub bus: Option<String>,
    /// What becomes of the bus's mute.
    pub mute: Option<Switch>,
    pub page: Option<PageName>,
    pub panel: Option<ControlAction>,
    pub new: Option<NewCue>,
    /// How many times.
    pub count: Option<u32>,
    /// The word to be explained.
    pub topic: Option<&'static str>,
}

/// What can stand at a place in the line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Want {
    /// A word of the grammar, and its key.
    Word(&'static str, &'static str),
    Field(Field, Verb),
    /// A word of a property's value.
    Choice(Field, &'static str),
    Panel(&'static str, ControlAction),
    /// The number of a cue. `one`: not several; `listed`: only of the main list.
    Cue {
        one: bool,
        listed: bool,
    },
    /// The words that stand for cues.
    Named {
        one: bool,
        listed: bool,
    },
    /// Which effect of a kind, from 1.
    Nth(EffectType),
    /// Which band of an equalizer.
    Band(EffectRef),
    /// What is no word of the grammar.
    Value(Expect),
}

impl Want {
    /// The word it is, if it is one.
    fn word(self) -> Option<&'static str> {
        match self {
            Self::Word(word, _) | Self::Choice(_, word) | Self::Panel(word, _) => Some(word),
            Self::Field(field, _) => Some(field.name()),
            _ => None,
        }
    }
}

/// The next word does not fit, or is missing; `Some`: this is why.
pub(super) struct Stop(Option<Problem>);

pub(super) type Read<T> = Result<T, Stop>;

/// Reads words one after the other, and notes what could stand where it stops.
pub(super) struct Reader<'a> {
    words: &'a [Token],
    pub at: usize,
    /// What could stand at `wants_at`, the last place something was looked for.
    wants: Vec<Want>,
    wants_at: usize,
}

impl<'a> Reader<'a> {
    pub fn peek(&self) -> Option<&'a Token> {
        self.words.get(self.at)
    }

    /// The next word, if it is none in quotes.
    pub fn plain(&self) -> Option<&'a str> {
        self.peek().filter(|word| !word.quoted).map(|word| word.text.as_str())
    }

    pub fn want(&mut self, want: Want) {
        if self.wants_at != self.at {
            self.wants.clear();
            self.wants_at = self.at;
        }
        if !self.wants.contains(&want) {
            self.wants.push(want);
        }
    }

    pub fn is(&self, word: &str) -> bool {
        self.peek().is_some_and(|typed| !typed.quoted && is_word(word, &typed.squashed))
    }

    /// Reads the word of `want` if it is next.
    pub fn takes(&mut self, want: Want) -> bool {
        self.want(want);
        let found = want.word().is_some_and(|word| self.is(word));
        self.at += usize::from(found);
        found
    }

    pub fn word(&mut self, word: &'static str, key: &'static str) -> bool {
        self.takes(Want::Word(word, key))
    }

    pub fn fail<T>(&self) -> Read<T> {
        Err(Stop(None))
    }

    pub fn wrong<T>(&self, problem: Problem) -> Read<T> {
        Err(Stop(Some(problem)))
    }

    /// The next word, if it begins as a number does.
    fn bare_number(&self) -> Option<String> {
        self.plain().filter(|word| word.starts_with(|c: char| c.is_ascii_digit())).map(str::to_owned)
    }

    /// Whether cues are next.
    fn at_cues(&self) -> bool {
        self.is("cue") || Who::WORDS.iter().any(|(word, _)| self.is(word))
    }

    /// How a choice goes on: with a range (`None`) or with another one, taken out (`Some(true)`) or not.
    fn joins(&mut self, range: bool) -> Option<Option<bool>> {
        if range && self.word("thru", "thru") {
            return Some(None);
        }
        if self.word("+", "plus") {
            return Some(Some(false));
        }
        self.word("-", "minus").then_some(Some(true))
    }

    /// Cues: `selected`, `running` and `playhead` stand for themselves, numbers follow `cue`, which is said once.
    /// `one`: one is meant, which is checked later.
    pub fn pick(&mut self, one: bool, listed: bool) -> Read<Pick> {
        let mut named = false;
        let mut terms =
            vec![Term { from: self.who(&mut named, true, one, listed)?, to: None, without: false }];
        while let Some(joined) = self.joins(terms.last().is_some_and(|term| term.to.is_none())) {
            let who = self.who(&mut named, false, one, listed)?;
            match (joined, terms.last_mut()) {
                (None, Some(term)) => term.to = Some(who),
                (without, _) => {
                    terms.push(Term { from: who, to: None, without: without.unwrap_or_default() });
                }
            }
        }
        match self.bare_number().filter(|_| named) {
            Some(word) => self.wrong(Problem::AnotherCue { word }),
            None => Ok(Pick(terms)),
        }
    }

    /// One of them; `named`: `cue` was said.
    fn who(&mut self, named: &mut bool, first: bool, one: bool, listed: bool) -> Read<Who> {
        if !*named {
            self.want(Want::Word("cue", "cue"));
        }
        self.want(Want::Named { one, listed });
        let stands = |reader: &Self| Who::WORDS.iter().find(|(word, _)| reader.is(word));
        if let Some((_, who)) = stands(self) {
            self.at += 1;
            return Ok(who.clone());
        }
        if self.is("cue") {
            if *named {
                return self.wrong(Problem::CueTwice);
            }
            self.at += 1;
            *named = true;
            if let Some((word, _)) = stands(self) {
                return self.wrong(Problem::StandsAlone { word });
            }
        } else if !*named {
            return match self.bare_number() {
                Some(word) => self.wrong(Problem::NeedsCue { word }),
                None => self.fail(),
            };
        }
        self.want(Want::Cue { one, listed });
        if !first {
            self.want(Want::Named { one, listed });
        }
        let Some(word) = self.peek().filter(|word| !word.text.is_empty()) else { return self.fail() };
        if !word.quoted {
            if matches!(word.text.as_str(), "+" | "-") {
                return self.fail();
            }
            if let Some(typed) = several(&word.text) {
                return self.wrong(Problem::Several { name: word.text.clone(), typed });
            }
        }
        self.at += 1;
        Ok(Who::Number(word.text.clone()))
    }

    /// A whole number from 1.
    pub fn index(&mut self, expects: Expect) -> Read<usize> {
        self.want(Want::Value(expects));
        let digits = self.plain().filter(|word| word.bytes().all(|byte| byte.is_ascii_digit()));
        match digits.and_then(|word| word.parse::<u32>().ok()).filter(|number| *number > 0) {
            Some(number) => {
                self.at += 1;
                Ok(number as usize)
            }
            None => self.fail(),
        }
    }

    fn items(&mut self) -> Read<Vec<ItemTerm>> {
        if !self.word("item", "item") {
            return self.fail();
        }
        let mut items = vec![ItemTerm { from: self.index(Expect::Item)?, to: None, without: false }];
        while let Some(joined) = self.joins(items.last().is_some_and(|item| item.to.is_none())) {
            let index = self.index(Expect::Item)?;
            match (joined, items.last_mut()) {
                (None, Some(item)) => item.to = Some(index),
                (without, _) => {
                    items.push(ItemTerm { from: index, to: None, without: without.unwrap_or_default() });
                }
            }
        }
        Ok(items)
    }

    /// Reads `opt` if it is next; whether it was.
    fn option(&mut self, opt: Opt, typed: &mut Typed) -> Read<bool> {
        match opt {
            Opt::Over => {
                if self.word("over", "over") {
                    typed.over = Some(self.time(false, Expect::Time)?);
                }
                Ok(typed.over.is_some())
            }
            Opt::At => {
                if self.word("at", "at") {
                    typed.at = Some(self.time(false, Expect::Time)?);
                }
                Ok(typed.at.is_some())
            }
            Opt::Linked => {
                typed.linked = self.word("linked", "linked");
                Ok(typed.linked)
            }
            Opt::Place => {
                let after = self.word("after", "after");
                if after || self.word("before", "before") {
                    self.want(Want::Word("cue", "cue"));
                    self.want(Want::Named { one: false, listed: false });
                    // Alone it is next to the selected cue.
                    let said = self.at_cues() || self.bare_number().is_some();
                    let pick = if said { self.pick(false, false)? } else { Pick::selected() };
                    typed.place = Some((after, pick));
                }
                Ok(typed.place.is_some())
            }
            Opt::ItemPlace => {
                let after = self.word("after", "after");
                if after || self.word("before", "before") {
                    if !self.word("item", "item") {
                        return self.fail();
                    }
                    typed.item_place = Some((after, self.index(Expect::Item)?));
                }
                Ok(typed.item_place.is_some())
            }
        }
    }

    /// What stands in quotes.
    pub fn quoted(&mut self, expects: Expect) -> Read<String> {
        self.want(Want::Value(expects));
        match self.peek() {
            Some(word) if word.quoted => {
                self.at += 1;
                Ok(word.text.clone())
            }
            Some(word) => self.wrong(Problem::Quotes { word: word.text.clone() }),
            None => self.fail(),
        }
    }

    /// One of three words, for on, off and the other way round.
    fn switch(&mut self, words: [(&'static str, &'static str); 3]) -> Read<Switch> {
        for ((word, key), switch) in words.into_iter().zip([Switch::On, Switch::Off, Switch::Toggle]) {
            if self.word(word, key) {
                return Ok(switch);
            }
        }
        self.fail()
    }

    /// What becomes of a mute; on if nothing is said.
    fn mute(&mut self) -> Read<Switch> {
        self.want(Want::Value(Expect::Mute));
        let words = [("on", "mute.on"), ("off", "mute.off"), ("toggle", "mute.toggle")];
        match self.switch(words) {
            // `and` is refused where the command is over.
            Err(_) if self.peek().is_none() || self.is("and") => Ok(Switch::On),
            read => read,
        }
    }

    fn modes(&mut self) -> Read<Vec<ModeSetting>> {
        let mut found: Vec<ModeSetting> = Vec::new();
        loop {
            if let [first] = found[..]
                && let name = if matches!(first, ModeSetting::Mode(_)) { "mode" } else { "locked" }
                && self.is(name)
            {
                return self.wrong(Problem::Twice { name });
            }
            let said = |mode: bool| found.iter().any(|other| matches!(other, ModeSetting::Mode(_)) == mode);
            let mode = !said(true) && self.word("mode", "mode");
            if !mode && (said(false) || !self.word("locked", "locked")) {
                return self.fail();
            }
            found.push(if mode {
                let words = [("show", "mode.show"), ("edit", "mode.edit"), ("toggle", "mode.toggle")];
                ModeSetting::Mode(self.switch(words)?)
            } else {
                let words = [("on", "locked.on"), ("off", "locked.off"), ("toggle", "locked.toggle")];
                ModeSetting::Locked(self.switch(words)?)
            });
            if !self.and()? {
                return Ok(found);
            }
        }
    }

    /// Whether `and` is next, after which another property comes.
    pub fn and(&mut self) -> Read<bool> {
        if !self.word("and", "and") {
            return Ok(false);
        }
        match ["set", "live", "add", "remove"].into_iter().find(|verb| self.is(verb)) {
            Some(verb) => self.wrong(Problem::VerbAgain { verb }),
            None => Ok(true),
        }
    }

    /// Who it is done to, as `form` has it.
    fn cues(&mut self, form: &Form, typed: &mut Typed) -> Read<()> {
        if form.bare() && !self.at_cues() && self.bare_number().is_none() {
            self.want(Want::Word("cue", "cue"));
            self.want(Want::Named { one: form.one, listed: form.listed });
            (typed.cues, typed.bare) = (Some(Pick::selected()), true);
            return Ok(());
        }
        if let Some(verb) = form.verb().filter(|verb| self.is(verb)) {
            return self.wrong(Problem::WithoutCue { verb });
        }
        typed.cues = Some(self.pick(form.one, form.listed)?);
        Ok(())
    }

    fn page(&mut self) -> Read<PageName> {
        if self.word("next", "page.next") {
            return Ok(PageName::Next);
        }
        if self.word("previous", "page.previous") {
            return Ok(PageName::Previous);
        }
        Ok(PageName::Named(match self.bare_number() {
            Some(_) => self.index(Expect::Page)?.to_string(),
            None => self.quoted(Expect::Page)?,
        }))
    }

    /// Reads what `part` of `form` is typed as.
    fn part(&mut self, form: &Form, part: Part, typed: &mut Typed) -> Read<()> {
        let fits = match part {
            Part::Word(word) => self.word(word, form.key),
            Part::Lead(word, key) => self.word(word, key),
            Part::Cues => return self.cues(form, typed),
            Part::Items => {
                typed.items = Some(self.items()?);
                true
            }
            Part::Watch => {
                typed.watch = Some(self.quoted(Expect::Watch)?);
                true
            }
            Part::Bus => {
                typed.bus = Some(self.quoted(Expect::Bus)?);
                true
            }
            Part::Mute => {
                typed.mute = Some(self.mute()?);
                true
            }
            Part::Page => {
                typed.page = Some(self.page()?);
                true
            }
            Part::Panel => {
                let found = PANELS.iter().find(|(word, panel)| self.takes(Want::Panel(word, *panel)));
                typed.panel = found.map(|(_, panel)| *panel);
                found.is_some()
            }
            Part::Type => {
                let found = TYPES.iter().find(|(word, key, _)| self.word(word, key));
                typed.new = found.map(|(.., new)| *new);
                found.is_some()
            }
            Part::Settings(verb) => return self.settings(verb, typed),
            Part::Switch(field) => return self.switched(field, typed),
            Part::Modes => {
                typed.modes = self.modes()?;
                true
            }
            Part::Jump => {
                typed.jump = Some(self.jump(false)?);
                true
            }
            Part::To => {
                let to = self.word("to", "link.to");
                if to {
                    typed.to = Some(self.pick(true, form.listed)?);
                }
                to
            }
            Part::Goal => {
                typed.cues = Some(self.pick(true, form.listed)?);
                true
            }
            Part::Count => {
                self.want(Want::Value(Expect::Count));
                if self.peek().is_some() {
                    typed.count = u32::try_from(self.index(Expect::Count)?).ok();
                }
                true
            }
            Part::Topic => {
                self.want(Want::Value(Expect::Topic));
                typed.topic = self.peek().and_then(|word| grammar::explained(&word.text));
                self.at += usize::from(typed.topic.is_some());
                true
            }
            Part::May(opts) => {
                let mut left = opts.to_vec();
                // Each has a word of its own, so their order does not matter.
                let mut place = 0;
                while let Some(opt) = left.get(place) {
                    if self.option(*opt, typed)? {
                        left.remove(place);
                        place = 0;
                    } else {
                        place += 1;
                    }
                }
                true
            }
            Part::Must(opt) => {
                let found = self.option(opt, typed)?;
                // Next to the selected cues themselves.
                if typed.bare && typed.place.as_ref().is_some_and(|(_, pick)| *pick == Pick::selected()) {
                    return self.wrong(Problem::MoveItself);
                }
                found
            }
        };
        if fits { Ok(()) } else { self.fail() }
    }
}

/// How several cues written as one word (`1-3`, `1+2`, `1,2`) are typed.
pub(super) fn several(word: &str) -> Option<String> {
    let number = |part: &&str| {
        part.starts_with(|c: char| c.is_ascii_digit())
            && part.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.')
    };
    let joined = |parts: Vec<&str>, with: &str| {
        (parts.len() > 1 && parts.iter().all(number)).then(|| parts.join(with))
    };
    let range = || word.split_once('-').and_then(|(from, to)| joined(vec![from, to], " thru "));
    joined(word.split(['+', ',']).collect(), " + ").or_else(range)
}

/// How far a form goes with the words.
pub(super) struct Walk {
    pub form: &'static Form,
    /// The words that fit.
    pub fitted: usize,
    pub typed: Typed,
    /// Every part has what it needs.
    pub whole: bool,
    /// What is wrong there, if it is known.
    problem: Option<Problem>,
    /// What could stand there.
    pub wants: Vec<Want>,
}

/// Reads `words` as far as they fit `form`.
pub(super) fn walk(form: &'static Form, words: &[Token]) -> Walk {
    let mut reader = Reader { words, at: 0, wants: Vec::new(), wants_at: 0 };
    let mut typed = Typed::default();
    let stop = form.parts.iter().find_map(|part| reader.part(form, *part, &mut typed).err());
    let whole = stop.is_none();
    let mut problem = stop.and_then(|stop| stop.0);
    if whole && reader.is("and") {
        let timed = typed.over.is_some() && !typed.settings.is_empty();
        problem = Some(if timed { Problem::OverLast } else { Problem::AndCommands });
    }
    let wants = if reader.wants_at == reader.at { reader.wants } else { Vec::new() };
    Walk { form, fitted: reader.at, typed, whole, problem, wants }
}

/// Whether the line is an OSC message.
pub(super) fn is_osc(words: &[Token]) -> bool {
    words.first().is_some_and(|word| word.text.starts_with('/') && !word.quoted)
}

/// The command of a line, or what is wrong with it and where. `None`: nothing is typed. A line that begins with `/` is
/// an OSC message as plain text ([`osc::decode_text`]).
pub fn parse(line: &str) -> Option<Result<Command, (Problem, Range<usize>)>> {
    let words = tokens(line);
    let end = words.last()?.at.end;
    if is_osc(&words) {
        return osc::decode_text(line.as_bytes()).pop().map(|message| Ok(Command(What::Osc(message))));
    }
    let mut walks: Vec<Walk> = FORMS.iter().map(|form| walk(form, &words)).collect();
    if let Some(at) = walks.iter().position(|walk| walk.whole && walk.fitted == words.len()) {
        let Walk { form, typed, .. } = walks.swap_remove(at);
        return Some(Ok(Command(What::Form { form, typed: Box::new(typed) })));
    }
    // Those that go furthest say what is wrong.
    let furthest = walks.iter().map(|walk| walk.fitted).max()?;
    walks.retain(|walk| walk.fitted == furthest);
    let next = words.get(furthest);
    let at = next.map_or(end..end, |word| word.at.clone());
    if let Some(problem) = walks.iter().find_map(|walk| walk.problem.clone()) {
        return Some(Err((problem, at)));
    }
    let wants: Vec<Want> = walks.iter().flat_map(|walk| walk.wants.iter().copied()).collect();
    let expects = wants.iter().find_map(|want| match want {
        Want::Value(expects) => Some(*expects),
        Want::Cue { .. } => Some(Expect::Cue),
        Want::Field(..) => Some(Expect::Property),
        _ => None,
    });
    let Some(word) = next else {
        return Some(Err((Problem::Incomplete { expects: expects.unwrap_or(Expect::Action) }, at)));
    };
    let similar = similar(&word.text, wants.iter().filter_map(|want| want.word()).filter(|_| !word.quoted));
    let word = word.text.clone();
    let problem = match expects {
        _ if similar.is_some() => Problem::Unknown { word, similar },
        _ if walks.iter().any(|walk| walk.whole) => Problem::Unexpected { word },
        Some(expects) => Problem::Value { word, expects },
        None => Problem::Unknown { word, similar: None },
    };
    Some(Err((problem, at)))
}

/// The word of `known` that `typed` was probably meant to be: one or two letters away, fewer than half of them.
fn similar(typed: &str, known: impl Iterator<Item = &'static str>) -> Option<&'static str> {
    let typed = squash(typed);
    let away = known.map(|word| (distance(&typed, &squash(word)), word));
    let (away, word) = away.min_by_key(|(away, _)| *away)?;
    (away <= 2 && away * 2 < typed.chars().count()).then_some(word)
}

/// How many letters have to be put in, taken out or changed to get from `a` to `b`.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let changed = corner + usize::from(x != *y);
            corner = row[j + 1];
            row[j + 1] = changed.min(row[j] + 1).min(corner + 1);
        }
    }
    row[b.len()]
}
