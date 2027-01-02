//! How the values of properties are typed: each kind ([`Kind`]) one way everywhere.

use jq_show::{
    Address, EffectRef, EffectType, FadeShape, ItemOverrides, MAX_BANDS, Material, SILENCE_DB, color_value,
};

use super::complete::quoted;
use super::parse::{Read, Reader, Typed, Want};
use super::setting::{
    ChainPart, DOMAINS, Field, Given, Kind, Leap, READY, SHAPES, SendTo, Setting, TIME_OF_DAY, Verb,
    both_ways, midi_trigger,
};
use super::{Expect, MAX_SECS, Problem, switched};
use crate::effects::typed::{EffectPart, number_in};

/// How often a part can play at most, as typed.
pub(super) const MAX_TIMES: u32 = 999;

/// The words for a pan.
const PANS: &[(&str, f64)] = &[("left", -100.0), ("center", 0.0), ("right", 100.0)];

/// A number, with a point in every language, as the commands' words are.
fn number(text: &str) -> Option<f64> {
    // `parse` knows more: `1e5`, `inf`.
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let fits = digits.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.');
    // What plays is told in single precision; no number typed is infinite there.
    text.parse::<f64>().ok().filter(|number| fits && (*number as f32).is_finite())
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
    color_value(text).filter(|_| text.starts_with('#')).map(|value| format!("#{value:06x}"))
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
            typed.open = Some(field);
            let field = match field {
                Field::Effect(effect, _) => self.part_of_effect(effect.kind, verb, typed)?,
                field => field,
            };
            if typed.settings.iter().any(|setting| setting.field == field) {
                self.at -= 1;
                return self.wrong(Problem::Twice { name: field.name() });
            }
            typed.open = Some(field);
            let to = self.value(field, verb)?;
            typed.open = None;
            typed.settings.push(Setting { field, to });
            if !self.and()? {
                break;
            }
        }
        if !matches!(verb, Verb::Live | Verb::BusLive) && self.is("over") {
            self.wrong(Problem::SetOver)
        } else {
            Ok(())
        }
    }

    /// What follows the name of a kind of effect: which one of them, if it is not the first, and what of it, if it is not
    /// just whether it is on: `2 wet`, `band 3 gain`.
    fn part_of_effect(&mut self, kind: EffectType, verb: Verb, typed: &mut Typed) -> Read<Field> {
        self.want(Want::Nth(kind));
        let effect = EffectRef { kind, number: self.nth() };
        typed.open = Some(Field::Effect(effect, EffectPart::Whole));
        let band = if kind == EffectType::Eq && self.word("band", "effect.band") {
            self.want(Want::Band(effect));
            let start = self.at;
            let band = self.index(Expect::Band)?;
            if band > MAX_BANDS {
                self.at = start;
                return self.fail();
            }
            Some(band)
        } else {
            None
        };
        // What plays can only be moved, not made anew.
        let live = matches!(verb, Verb::Live | Verb::BusLive);
        let fits = |part: &EffectPart| !live || matches!(part, EffectPart::Value(_));
        let parts = EffectPart::all(kind, band.unwrap_or_default());
        for part in parts.into_iter().filter(|part| part.band() == band && !part.name().is_empty()) {
            let field = Field::Effect(effect, part);
            if fits(&part) && self.takes(Want::Field(field, verb)) {
                typed.open = Some(field);
                return Ok(field);
            }
        }
        // By another name it has.
        let word = self.plain().map(str::to_lowercase).unwrap_or_default();
        if let Some(part) = EffectPart::named(kind, band, &word).filter(fits) {
            self.at += 1;
            typed.open = Some(Field::Effect(effect, part));
            return Ok(Field::Effect(effect, part));
        }
        let whole = band.map_or(EffectPart::Whole, EffectPart::BandOn);
        if live && band.is_some() {
            return self.fail();
        }
        typed.open = Some(Field::Effect(effect, whole));
        Ok(Field::Effect(effect, whole))
    }

    /// Which of its kind an effect is: the first if no number is next.
    fn nth(&mut self) -> u32 {
        let number = self.plain().and_then(number_in);
        self.at += usize::from(number.is_some());
        number.unwrap_or(1) as u32
    }

    /// `reverb + telephone + "My chain"`; what is taken out (`taken`) are single effects: `reverb 2 + eq`.
    fn chain(&mut self, field: Field, taken: bool) -> Read<Given> {
        let one = |reader: &mut Self| {
            if let Some(kind) = EffectType::ALL.into_iter().find(|kind| reader.choice(field, kind.name())) {
                if taken {
                    reader.want(Want::Nth(kind));
                }
                let number = if taken { reader.nth() } else { 1 };
                return Ok(ChainPart::Effect(EffectRef { kind, number }));
            }
            if taken {
                return reader.fail();
            }
            if let Some((_, key)) = READY.iter().find(|(word, _)| reader.choice(field, word)) {
                return Ok(ChainPart::Ready(key));
            }
            let name = reader.quoted(Expect::Value(field))?;
            Ok(ChainPart::Own { name, chain: None })
        };
        self.several(one).map(Given::Chain)
    }

    /// A number of a kind that has units, in the one it is kept in.
    fn with_unit(&mut self, kind: Kind) -> Read<f64> {
        match self.amount(kind.units(), number) {
            Some((value, Some("khz" | "k"))) => Ok(value * 1000.0),
            Some((value, _)) => Ok(value),
            None => self.fail(),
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
            Verb::BusSet => field.empties(),
            _ => false,
        };
        if empties && self.choice(field, "none") {
            return Ok(Given::Word("none"));
        }
        // Of a live or a timecode cue.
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
            Verb::Add | Verb::Remove | Verb::BusAdd | Verb::BusRemove => {
                let add = matches!(verb, Verb::Add | Verb::BusAdd);
                let those = if kind == Kind::Targets {
                    Given::Picked(self.pick(false, false)?)
                } else {
                    self.whole(field, verb)?
                };
                Ok(Given::Among { add, those: Box::new(those) })
            }
            _ => self.whole(field, verb),
        }
    }

    fn step(&mut self, field: Field) -> Read<f64> {
        if field.kind().is_time() {
            return self.time(true, Expect::Step(field));
        }
        self.want(Want::Value(Expect::Step(field)));
        self.with_unit(field.kind())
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
            Kind::Chain => self.chain(field, matches!(verb, Verb::Remove | Verb::BusRemove)),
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
            Kind::Timecode => {
                if self.choice(field, TIME_OF_DAY) {
                    return Ok(Given::Word(TIME_OF_DAY));
                }
                match self.plain().and_then(|word| word.parse::<Address>().ok()) {
                    Some(address) => {
                        self.at += 1;
                        Ok(text(address.to_string()))
                    }
                    None => self.fail(),
                }
            }
            Kind::Follow => self.follow(field),
            Kind::Nothing => self.fail(),
            Kind::Time => self.in_range(field, verb, |reader| reader.time(false, Expect::Value(field))),
            Kind::SignedTime => self.in_range(field, verb, |reader| reader.time(true, Expect::Value(field))),
            kind @ (Kind::Pan
            | Kind::Decibels
            | Kind::Percent
            | Kind::Semitones
            | Kind::Frequency
            | Kind::Bits
            | Kind::Factor) => {
                if kind == Kind::Pan
                    && let Some((_, pan)) = PANS.iter().find(|(word, _)| self.choice(field, word))
                {
                    return Ok(Given::Number(*pan));
                }
                // An item cannot be so much quieter than its playlist, nor others be ducked so far.
                if field.ends_in_silence() && verb != Verb::Items && self.choice(field, "-inf") {
                    return Ok(Given::Number(f64::NEG_INFINITY));
                }
                self.in_range(field, verb, |reader| reader.with_unit(kind))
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
        let range = if of_item { Some(ItemOverrides::GAIN_RANGE.into_inner()) } else { field.range() };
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

    /// `10 thru 20`, then `reversed` if it plays backwards and `x2` if more than once, or `silence 1.5`.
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
        let reversed = self.choice(field, "reversed");
        let times = self.times(field)?;
        Ok(Material::File { from, to, times, gain_db: 0.0, reversed })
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
        if self.choice(field, "bus-effects") {
            return self.quoted(Expect::Bus).map(Given::BusEffectsName);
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
        if self.word("by", "jump.by") {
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
        Material::File { from, to, times, reversed, .. } => {
            let way = if reversed { " reversed" } else { "" };
            let times = if times == 1 { String::new() } else { format!(" x{times}") };
            format!("{} thru {}{way}{times}", secs(from), secs(to))
        }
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
