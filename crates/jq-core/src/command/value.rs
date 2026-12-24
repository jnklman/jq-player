//! How the values of properties are typed: each kind ([`Kind`]) one way everywhere.

use jq_show::{FadeDomain, FadeShape, Material, SILENCE_DB};

use super::complete::quoted;
use super::parse::{Read, Reader, Typed, Want};
use super::setting::{
    DOMAINS, Field, Given, ITEM_GAINS, Kind, Leap, SHAPES, SendTo, Setting, Verb, both_ways, midi_trigger,
};
use super::{Expect, MAX_SECS, Problem, switched};

/// How often a part can play at most, as typed.
pub(super) const MAX_TIMES: u32 = 999;

/// The words for a pan.
const PANS: &[(&str, f64)] = &[("left", -100.0), ("center", 0.0), ("right", 100.0)];

/// A number, with a point in every language, as the commands' words are.
fn number(text: &str) -> Option<f64> {
    // `parse` knows more: `1e5`, `inf`.
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let fits = digits.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.');
    text.parse::<f64>().ok().filter(|_| fits)
}

/// Seconds as a number, or as `1:30` or `1:02:03`.
fn clock(text: &str) -> Option<f64> {
    let (sign, digits) = match text.strip_prefix('-') {
        Some(digits) => (-1.0, digits),
        None => (1.0, text.strip_prefix('+').unwrap_or(text)),
    };
    let whole =
        |text: &str| text.bytes().all(|byte| byte.is_ascii_digit()).then(|| text.parse::<u32>().ok())?;
    // After a colon two digits, and never a whole minute or hour.
    let rest = |secs: &str| {
        let two = secs.split('.').next().is_some_and(|whole| whole.len() == 2);
        number(secs).filter(|number| two && *number < 60.0)
    };
    let secs = match digits.split(':').collect::<Vec<_>>()[..] {
        [_] => return number(text),
        [minutes, secs] => f64::from(whole(minutes)?) * 60.0 + rest(secs)?,
        [hours, minutes, secs] => {
            let minutes = whole(minutes).filter(|minutes| *minutes < 60)?;
            f64::from(whole(hours)?) * 3600.0 + f64::from(minutes) * 60.0 + rest(secs)?
        }
        _ => return None,
    };
    Some(sign * secs)
}

/// `#rrggbb`, from that or `#rgb`.
fn color(text: &str) -> Option<String> {
    let digits = text.strip_prefix('#')?.to_lowercase();
    if !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    match digits.len() {
        6 => Some(format!("#{digits}")),
        3 => Some(digits.chars().fold("#".to_owned(), |all, digit| format!("{all}{digit}{digit}"))),
        _ => None,
    }
}

/// `text` without `unit` at its end.
fn without<'t>(text: &'t str, unit: &str) -> Option<&'t str> {
    let (number, end) = text.split_at_checked(text.len().checked_sub(unit.len())?)?;
    end.eq_ignore_ascii_case(unit).then_some(number)
}

impl Reader<'_> {
    /// A number with one of `units`, if it has one: stuck on, or a word of its own.
    fn amount(
        &mut self,
        units: &[&'static str],
        read: impl Fn(&str) -> Option<f64>,
    ) -> Option<(f64, Option<&'static str>)> {
        let text = self.plain()?;
        let stuck = |unit: &&'static str| Some((read(without(text, unit)?)?, Some(*unit)));
        if let Some(found) = units.iter().find_map(stuck) {
            self.at += 1;
            return Some(found);
        }
        let value = read(text)?;
        self.at += 1;
        let unit = units.iter().find(|unit| self.plain().is_some_and(|word| word.eq_ignore_ascii_case(unit)));
        self.at += usize::from(unit.is_some());
        Some((value, unit.copied()))
    }

    /// Seconds, or `20ms`; `signed`: also below 0.
    pub fn time(&mut self, signed: bool, expects: Expect) -> Read<f64> {
        self.want(Want::Value(expects));
        let start = self.at;
        let Some((value, unit)) = self.amount(&["ms", "s"], clock) else { return self.fail() };
        let secs = if unit == Some("ms") { value / 1000.0 } else { value };
        let problem = match secs {
            secs if secs < 0.0 && !signed => Problem::BelowZero,
            secs if secs.abs() > MAX_SECS => Problem::TooLong,
            secs => return Ok(secs),
        };
        self.at = start;
        self.wrong(problem)
    }

    fn choice(&mut self, field: Field, word: &'static str) -> bool {
        self.takes(Want::Choice(field, word))
    }

    /// Properties and what they are to be, `and` between them.
    pub fn settings(&mut self, verb: Verb, typed: &mut Typed) -> Read<()> {
        loop {
            let Some(field) = verb.fields().find(|field| self.takes(Want::Field(*field, verb))) else {
                return self.fail();
            };
            if typed.settings.iter().any(|setting| setting.field == field) {
                self.at -= 1;
                return self.wrong(Problem::Twice { name: field.name() });
            }
            typed.open = Some(field);
            let to = self.value(field, verb)?;
            typed.open = None;
            typed.settings.push(Setting { field, to });
            // Nothing can be joined to the one property of a bus.
            if matches!(verb, Verb::BusLive | Verb::BusSet) || !self.and()? {
                break;
            }
        }
        if !matches!(verb, Verb::Live | Verb::BusLive) && self.is("over") {
            self.wrong(Problem::SetOver)
        } else {
            Ok(())
        }
    }

    /// What becomes of `field` in its own command: one of the words for a switch, for the flag also a note, which puts it
    /// up too. On if nothing is said.
    pub fn switched(&mut self, field: Field, typed: &mut Typed) -> Read<()> {
        self.want(Want::Value(switched(field)));
        let mut set = |field, to| typed.settings.push(Setting { field, to });
        for (word, to) in [("on", Given::Word("on")), ("off", Given::Word("off")), ("toggle", Given::Toggle)]
        {
            if self.choice(field, word) {
                set(field, to);
                return Ok(());
            }
        }
        set(field, Given::Word("on"));
        // `and` is refused where the command is over.
        if self.peek().is_none() || self.is("and") {
            return Ok(());
        }
        if field != Field::Flag {
            return self.fail();
        }
        set(Field::FlagNote, text(self.quoted(Expect::Flag)?));
        Ok(())
    }

    fn value(&mut self, field: Field, verb: Verb) -> Read<Given> {
        let kind = field.kind();
        // What is added or taken out is not made from what is there.
        if kind != Kind::Sends || verb == Verb::Set {
            self.want(Want::Value(Expect::Value(field)));
        }
        let empties = match verb {
            Verb::Set => field.takes_none(),
            // As the playlist has it.
            Verb::Items => true,
            _ => false,
        };
        if empties && self.choice(field, "none") {
            return Ok(Given::Word("none"));
        }
        // Of a live cue.
        if field == Field::Duration && self.choice(field, "forever") {
            return Ok(Given::Word("forever"));
        }
        if kind.steps() {
            if self.word("by", "by") {
                return self.step(field).map(Given::Step);
            }
            if let Some(sign @ ("+" | "-")) = self.plain() {
                return self.wrong(Problem::StepSign { down: sign == "-" });
            }
        }
        match verb {
            Verb::Add | Verb::Remove => {
                let those = if kind == Kind::Targets {
                    Given::Picked(self.pick(false, false)?)
                } else {
                    self.whole(field, verb)?
                };
                Ok(Given::Among { add: verb == Verb::Add, those: Box::new(those) })
            }
            _ => self.whole(field, verb),
        }
    }

    fn step(&mut self, field: Field) -> Read<f64> {
        if field.kind().is_time() {
            return self.time(true, Expect::Step(field));
        }
        self.want(Want::Value(Expect::Step(field)));
        self.amount(field.kind().units(), number).map_or_else(|| self.fail(), |(value, _)| Ok(value))
    }

    /// A value that is neither `none` nor a step.
    fn whole(&mut self, field: Field, verb: Verb) -> Read<Given> {
        match field.kind() {
            Kind::Switch => {
                for word in ["on", "off"] {
                    if self.choice(field, word) {
                        return Ok(Given::Word(word));
                    }
                }
                if self.choice(field, "toggle") { Ok(Given::Toggle) } else { self.fail() }
            }
            Kind::Words(words) => match words.iter().find(|word| self.choice(field, word)) {
                Some(word) => Ok(Given::Word(word)),
                None => self.fail(),
            },
            Kind::Count => {
                for word in ["off", "forever"] {
                    if self.choice(field, word) {
                        return Ok(Given::Word(word));
                    }
                }
                self.index(Expect::Value(field)).map(|count| Given::Number(count as f64))
            }
            Kind::Number => match self.peek() {
                Some(word) => {
                    self.at += 1;
                    Ok(text(word.text.trim().to_owned()))
                }
                None => self.fail(),
            },
            Kind::Text => {
                let typed = self.quoted(Expect::Value(field))?;
                if field == Field::Midi && !typed.is_empty() && midi_trigger(&typed).is_none() {
                    self.at -= 1;
                    return self.wrong(Problem::NoTrigger);
                }
                Ok(text(typed))
            }
            Kind::Texts => self.several(|reader| reader.quoted(Expect::Value(field))).map(Given::Texts),
            Kind::Name => self.quoted(Expect::Value(field)).map(Given::Name),
            Kind::Sends => self.sends(field, verb).map(Given::Sends),
            Kind::Curve => self.curve(field),
            Kind::Color => match self.plain().and_then(color) {
                Some(color) => {
                    self.at += 1;
                    Ok(Given::Text(color))
                }
                None => self.fail(),
            },
            Kind::Times => self.several(|reader| reader.time(false, Expect::Value(field))).map(Given::Times),
            Kind::Ranges => self.several(|reader| reader.range(field)).map(Given::Ranges),
            Kind::Parts => self.several(|reader| reader.one_part(field)).map(Given::Parts),
            Kind::Targets => self.targets(field),
            Kind::Jump => self.jump(true).map(Given::Jump),
            Kind::Follow => self.follow(field),
            Kind::Nothing => self.fail(),
            Kind::Time => self.in_range(field, verb, |reader| reader.time(false, Expect::Value(field))),
            Kind::SignedTime => self.in_range(field, verb, |reader| reader.time(true, Expect::Value(field))),
            kind @ (Kind::Pan | Kind::Decibels | Kind::Percent | Kind::Semitones) => {
                if kind == Kind::Pan
                    && let Some((_, pan)) = PANS.iter().find(|(word, _)| self.choice(field, word))
                {
                    return Ok(Given::Number(*pan));
                }
                // An item cannot be so much quieter than its playlist, nor others be ducked so far.
                if field == Field::Volume && verb != Verb::Items && self.choice(field, "-inf") {
                    return Ok(Given::Number(f64::NEG_INFINITY));
                }
                self.in_range(field, verb, |reader| {
                    let found = reader.amount(kind.units(), number);
                    found.map_or_else(|| reader.fail(), |(value, _)| Ok(value))
                })
            }
        }
    }

    /// `"Main" + "Foyer" at -6`.
    fn sends(&mut self, field: Field, verb: Verb) -> Read<Vec<SendTo>> {
        let first = if verb == Verb::Set { Expect::Value(field) } else { Expect::Bus };
        let mut found = vec![self.send(field, verb, first)?];
        while self.word("+", "plus") {
            found.push(self.send(field, verb, Expect::Bus)?);
        }
        Ok(found)
    }

    /// A bus's name and, unless it is taken away, at which level the cue goes there. Which levels fit depends on the cue.
    fn send(&mut self, field: Field, verb: Verb, expects: Expect) -> Read<SendTo> {
        let name = self.quoted(expects)?;
        let mut send = SendTo { id: String::new(), name, level_db: None, step: false };
        if verb == Verb::Remove || !self.word("at", "at.level") {
            return Ok(send);
        }
        self.want(Want::Value(Expect::SendLevel));
        if self.choice(field, "-inf") {
            send.level_db = Some(f64::NEG_INFINITY);
            return Ok(send);
        }
        let Some((db, _)) = self.amount(Kind::Decibels.units(), number) else { return self.fail() };
        send.level_db = Some(db);
        Ok(send)
    }

    /// `db ease-in`; either alone will do. Or the name of a library's curve.
    fn curve(&mut self, field: Field) -> Read<Given> {
        // As they were called when these two were one word.
        let old = match self.plain().map(str::to_lowercase).as_deref() {
            Some("s") => Some((None, FadeShape::SCurve)),
            Some("db-s" | "dbs") => Some((Some(FadeDomain::Decibel), FadeShape::SCurve)),
            _ => None,
        };
        if let Some((domain, shape)) = old {
            self.at += 1;
            return Ok(Given::Curve { domain, shape, preset: None });
        }
        let domain = DOMAINS.iter().find(|(word, _)| self.choice(field, word)).map(|(_, domain)| *domain);
        let both = both_ways(field);
        let mut shapes = SHAPES.iter().filter(|(_, shape)| both || *shape != FadeShape::SlowTop);
        match (domain, shapes.find(|(word, _)| self.choice(field, word))) {
            (None, None) => self.quoted(Expect::Value(field)).map(Given::Name),
            (domain, shape) => {
                let shape = shape.map_or(FadeShape::Linear, |(_, shape)| shape.clone());
                Ok(Given::Curve { domain, shape, preset: None })
            }
        }
    }

    /// The number `read` reads, if `field` can be that.
    fn in_range(&mut self, field: Field, verb: Verb, read: impl Fn(&mut Self) -> Read<f64>) -> Read<Given> {
        let start = self.at;
        let value = read(self)?;
        let of_item = verb == Verb::Items && field == Field::Volume;
        let range = if of_item { Some(ITEM_GAINS) } else { field.range() };
        match range.filter(|(min, max)| !(*min..=*max).contains(&value)) {
            Some((min, max)) => {
                self.at = start;
                self.wrong(Problem::Bounds { field, min, max })
            }
            None => Ok(Given::Number(value)),
        }
    }

    /// What `one` reads, `+` between them.
    fn several<T>(&mut self, one: impl Fn(&mut Self) -> Read<T>) -> Read<Vec<T>> {
        let mut found = vec![one(self)?];
        while self.word("+", "plus") {
            found.push(one(self)?);
        }
        Ok(found)
    }

    /// `10 thru 20`; either may come first.
    fn range(&mut self, field: Field) -> Read<(f64, f64)> {
        let from = self.time(false, Expect::Value(field))?;
        if !self.word("thru", "thru") {
            return self.fail();
        }
        let start = self.at;
        let to = self.time(false, Expect::Value(field))?;
        if from == to {
            self.at = start;
            return self.fail();
        }
        Ok((from.min(to), from.max(to)))
    }

    /// `10 thru 20`, then `x2` if it plays more than once, or `silence 1.5`.
    fn one_part(&mut self, field: Field) -> Read<Material> {
        if self.choice(field, "silence") {
            let start = self.at;
            let secs = self.time(false, Expect::Value(field))?;
            if secs <= 0.0 {
                self.at = start;
                return self.fail();
            }
            return Ok(Material::Silence { silence: secs });
        }
        let (from, to) = self.range(field)?;
        let times = self.times(field)?;
        Ok(Material::File { from, to, times, gain_db: 0.0 })
    }

    /// How often a part plays: `x2`, or `x 2`; once if nothing is said.
    fn times(&mut self, field: Field) -> Read<u32> {
        let count = |digits: &str| {
            let fits = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
            digits.parse::<u32>().ok().filter(|times| fits && (1..=MAX_TIMES).contains(times))
        };
        if let Some(digits) =
            self.plain().and_then(|word| word.strip_prefix(['x', 'X'])).filter(|d| !d.is_empty())
        {
            self.want(Want::Choice(field, "x"));
            self.want(Want::Value(Expect::Value(field)));
            let Some(times) = count(digits) else { return self.fail() };
            self.at += 1;
            return Ok(times);
        }
        if !self.choice(field, "x") {
            return Ok(1);
        }
        self.want(Want::Value(Expect::Value(field)));
        match self.plain().and_then(count) {
            Some(times) => {
                self.at += 1;
                Ok(times)
            }
            None => self.fail(),
        }
    }

    fn targets(&mut self, field: Field) -> Read<Given> {
        for word in ["previous", "all"] {
            if self.choice(field, word) {
                return Ok(Given::Word(word));
            }
        }
        if self.choice(field, "bus") {
            return self.quoted(Expect::Bus).map(Given::Name);
        }
        if self.choice(field, "bus-fader") {
            return self.quoted(Expect::Bus).map(Given::FaderName);
        }
        self.pick(false, false).map(Given::Picked)
    }

    fn follow(&mut self, field: Field) -> Read<Given> {
        for word in ["start", "end"] {
            if !self.choice(field, word) {
                continue;
            }
            if !self.word("by", "by") {
                return Ok(Given::Word(word));
            }
            let start = self.at;
            let secs = self.time(true, Expect::Time)?;
            if word == "start" && secs < 0.0 {
                self.at = start;
                return self.wrong(Problem::BeforeStart);
            }
            return Ok(Given::By(word, secs));
        }
        let words = ["fade-in", "fade-out", "loop-exit", "on", "off"];
        match words.into_iter().find(|word| self.choice(field, word)) {
            Some(word) => Ok(Given::Word(word)),
            None => self.fail(),
        }
    }

    /// `to` a time or a mark, or `by` a time; `set`: for a position cue, which cannot go to all of them.
    pub fn jump(&mut self, set: bool) -> Read<Leap> {
        if self.word("by", "by") {
            return self.time(true, Expect::Time).map(Leap::By);
        }
        if !self.word("to", "to") {
            return self.fail();
        }
        if self.word("mark", "jump.mark") {
            if self.word("next", "jump.next") {
                return Ok(Leap::NextMark);
            }
            if self.word("previous", "jump.previous") {
                return Ok(Leap::PreviousMark);
            }
            return self.index(Expect::Mark).map(Leap::Mark);
        }
        if !set {
            if self.word("end", "jump.end") {
                return Ok(Leap::End);
            }
            if self.word("next-item", "jump.next_item") {
                return Ok(Leap::NextItem);
            }
        }
        self.time(false, Expect::Time).map(Leap::To)
    }
}

/// Parts as they are typed: `0 thru 16 + 24 thru 40 x2 + silence 1.5`.
pub(super) fn parts_typed(parts: &[Material]) -> String {
    let secs = |secs: f64| {
        let text = format!("{:.3}", (secs * 1000.0).round() / 1000.0);
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    };
    let part = |part: &Material| match *part {
        Material::Silence { silence } => format!("silence {}", secs(silence)),
        Material::File { from, to, times: 1, .. } => format!("{} thru {}", secs(from), secs(to)),
        Material::File { from, to, times, .. } => format!("{} thru {} x{times}", secs(from), secs(to)),
    };
    parts.iter().map(part).collect::<Vec<_>>().join(" + ")
}

/// Where a cue goes as it is typed: `"Main" + "Foyer" at -6`.
pub(super) fn sends_typed(sends: &[SendTo]) -> String {
    let send = |send: &SendTo| match send.level_db {
        None | Some(0.0) => quoted(&send.name),
        Some(db) if db <= SILENCE_DB && !send.step => format!("{} at -inf", quoted(&send.name)),
        Some(db) => format!("{} at {db}", quoted(&send.name)),
    };
    sends.iter().map(send).collect::<Vec<_>>().join(" + ")
}

/// Nothing in quotes is nothing.
fn text(typed: String) -> Given {
    if typed.is_empty() { Given::Word("none") } else { Given::Text(typed) }
}
