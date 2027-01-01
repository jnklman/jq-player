//! Lines grown from what is suggested, broken ones and noise: nothing may panic, what is suggested and offered has to be
//! what the grammar takes, and what a line announces is what it does.

use super::*;

/// Words that are no suggestion: values, signs, quotes and what is easily typed wrong.
const VALUES: &[&str] = &[
    "0",
    "1",
    "2",
    "-3",
    "5",
    "+5",
    "1.5",
    "1,5",
    "-0",
    "0.001",
    "99999999",
    "-99999999",
    "1:30",
    "1:02:03.5",
    "01:00:00:29",
    "time-of-day",
    "0:90",
    "-1:30",
    ":",
    "1:",
    "-inf",
    "inf",
    "−∞",
    "nan",
    "1e9",
    ".5",
    "5.",
    "10%",
    "3s",
    "-6dB",
    "440Hz",
    "1k",
    "1-3",
    "1+3",
    "1thru3",
    "\"",
    "'",
    "\"a b\"",
    "'/x 1'",
    "'/x'",
    "\"\"",
    "''",
    "\"Main\"",
    "Main",
    "\"Foyer\"",
    "ä",
    "ß\"",
    "“Main”",
    "„x“",
    "–5",
    "—",
    "\u{202f}",
    "\u{0}",
    "🎧",
    "*",
    "+",
    "-",
    "thru",
    "cue",
    "scene",
    "sound",
    "list",
    "group",
    "fade",
    "fx",
    "live",
    "b",
    "inner",
    "/go",
    "/cue/1/go",
    "%",
    "x2",
    "x",
    "(",
    ")",
    ",",
    ";",
    "none",
    "all",
    "by",
    "to",
    "at",
    "over",
    "and",
    "after",
    "before",
    "of",
    "on",
    "\"Slow burn\"",
    "\"Cave\"",
    "340282350000000000000000000000000000000000",
    HUGE,
];

/// More than single precision holds.
const HUGE: &str = "9999999999999999999999999999999999999999";

struct Dice(fastrand::Rng);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0.usize(..sides)
    }

    fn pick<'a, T: ?Sized>(&mut self, of: &[&'a T]) -> &'a T {
        of[self.roll(of.len())]
    }

    fn char_at(&mut self, line: &str) -> usize {
        let places: Vec<usize> = line.char_indices().map(|(at, _)| at).chain([line.len()]).collect();
        places[self.roll(places.len())]
    }

    /// `line` with one thing wrong or other in it.
    fn broken(&mut self, line: &str) -> String {
        let (from, to) = (self.char_at(line), self.char_at(line));
        let (from, to) = (from.min(to), from.max(to));
        match self.roll(7) {
            0 => format!("{}{}", &line[..from], &line[to..]),
            1 => format!("{}{}{}", &line[..from], self.pick(VALUES), &line[from..]),
            2 => line[..to].to_owned(),
            3 => {
                let mut words: Vec<&str> = line.split(' ').collect();
                let (one, other) = (self.roll(words.len()), self.roll(words.len()));
                words.swap(one, other);
                words.join(" ")
            }
            4 => {
                let mut words: Vec<&str> = line.split(' ').collect();
                let at = self.roll(words.len());
                words[at] = self.pick(VALUES);
                words.join(" ")
            }
            5 => {
                let other = LINES[self.roll(LINES.len())].1;
                format!("{} {}", &line[..to], &other[self.char_at(other)..])
            }
            _ => format!("{}{}{}", &line[..to], &line[from..to], &line[to..]),
        }
    }
}

fn finite(given: &Given) -> bool {
    match given {
        Given::Number(number) => number.is_finite() || *number == f64::NEG_INFINITY,
        Given::By(_, number) | Given::Step(number) => number.is_finite(),
        Given::Times(times) => times.iter().all(|time| time.is_finite()),
        Given::Ranges(ranges) => ranges.iter().all(|(from, to)| from.is_finite() && to.is_finite()),
        Given::Jump(Leap::To(secs) | Leap::By(secs)) => secs.is_finite(),
        _ => true,
    }
}

/// Everything that is done with a line as it is typed; the plan if it does something.
fn try_line(line: &str, scene: &Scene) -> Option<Plan> {
    let parsed = parse(line);
    present(line, scene);
    for offered in corrections(line) {
        assert!(matches!(parse(&offered), Some(Ok(_))), "{line:?} → {offered:?}");
    }
    match parsed? {
        Ok(command) => {
            let plan = command.check(scene).ok()?;
            assert!(plan.changes.iter().all(|change| finite(&change.setting.to)), "{line:?}: {plan:?}");
            assert!(plan.over.is_none_or(|secs| (0.0..=MAX_SECS).contains(&secs)), "{line:?}");
            assert!(plan.at.is_none_or(|secs| (0.0..=MAX_SECS).contains(&secs)), "{line:?}");
            assert!(!format!("{:?}", plan.incoming).contains("NaN"), "{line:?}: {plan:?}");
            Some(plan)
        }
        Err((_, at)) => {
            assert!(line.get(at.clone()).is_some(), "{line:?}: {at:?}");
            None
        }
    }
}

/// What is suggested after `line` can stand there: with `goes_on` more has to follow, without it the line is over. One
/// that is not marked as refused is not.
fn try_suggestions(line: &str, scene: &Scene) -> Vec<String> {
    let completion = complete(line, scene);
    let before = &line[..completion.start];
    let mut next = Vec::new();
    for suggestion in completion.suggestions {
        let whole = format!("{before}{}", suggestion.insert);
        match parse(&whole) {
            Some(Ok(_)) => {}
            Some(Err((_, at))) if suggestion.goes_on && at.start >= whole.len() => {}
            // `reverb` after another `reverb`: more of it can follow.
            Some(Err((Problem::Twice { .. }, _)))
                if matches!(suggestion.meaning, Meaning::Field(Field::Effect(..))) => {}
            other => panic!("{line:?} + {suggestion:?}: {other:?}"),
        }
        next.push(whole);
    }
    next
}

fn storm(seed: u64, lines: usize) {
    let mut dice = Dice(fastrand::Rng::with_seed(seed));
    let mut show = all_types();
    let curves = library_curves();
    for _ in 0..lines {
        if dice.roll(200) == 0 {
            show = all_types();
        }
        let now = Now {
            running: (0..show.cues.len()).filter(|_| dice.roll(3) == 0).collect(),
            selected: (0..show.cues.len()).filter(|_| dice.roll(8) == 0).collect(),
            playhead: (dice.roll(3) > 0).then(|| dice.roll(show.cues.len())),
            edit: dice.roll(6) > 0,
            undo: true,
            clipboard: dice.roll(2) == 0,
            curves: curves.clone(),
            chains: super::effects::with_chains().chains,
        };
        let mut line = String::new();
        if dice.roll(3) == 0 {
            line = LINES[dice.roll(LINES.len())].1.to_owned();
        }
        let mut plans = Vec::new();
        for _ in 0..2 + dice.roll(12) {
            let plan = now.with(&show, |scene| {
                let plan = try_line(&line, scene);
                let next = try_suggestions(&line, scene);
                line = if next.is_empty() || dice.roll(3) == 0 {
                    format!("{line} {}", dice.pick(VALUES))
                } else {
                    next[dice.roll(next.len())].clone()
                };
                if dice.roll(3) > 0 {
                    line.push(' ');
                }
                plan
            });
            plans.extend(plan);
            if dice.roll(6) == 0 {
                line = dice.broken(&line);
            }
        }
        if let Some(plan) = plans.last() {
            apply(&mut show, plan);
        }
    }
}

/// Does what `plan` says to the show, which has to be as announced.
fn apply(show: &mut Show, plan: &Plan) {
    match &plan.edit {
        Some(Edit::Set(settings)) => {
            for cue in changed(settings, &plan.cues, show, &|_, _| Some(FILE_SECS)) {
                let id = cue.id;
                *show.cue_mut(id).unwrap() = cue;
            }
        }
        Some(Edit::Items(cue)) => *show.cue_mut(cue.id).unwrap() = (**cue).clone(),
        Some(Edit::Bus { bus, level_db, effects }) => {
            let bus = show.busses.iter_mut().find(|own| own.id == *bus).unwrap();
            bus.level_db = level_db.unwrap_or(bus.level_db);
            bus.effects = effects.clone().unwrap_or(std::mem::take(&mut bus.effects));
        }
        _ => return,
    }
    if let (Some(Edit::Set(_)), Some(last)) = (&plan.edit, plan.changes.last()) {
        let taken = plan.cues.iter().filter(|cue| !last.skipped.contains(cue));
        let is = setting::shared(taken.map(|cue| now(last.setting.field, show.cue(*cue).unwrap(), show)));
        assert_eq!(is, last.to, "{last:?}");
    }
    let json = serde_json::to_string(&show).unwrap();
    let read: Show = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{e}: {plan:?}"));
    assert!(read == *show, "not stored as it is: {plan:?}");
}

/// `STORM_SEEDS=from..to` tries others and more of them.
#[test]
fn any_line_is_taken_or_refused() {
    let seeds = std::env::var("STORM_SEEDS").ok();
    let seeds = seeds.as_deref().and_then(|seeds| seeds.split_once("..")).unwrap_or(("0", "4"));
    for seed in seeds.0.parse().unwrap()..seeds.1.parse().unwrap() {
        storm(seed, 50);
    }
}
