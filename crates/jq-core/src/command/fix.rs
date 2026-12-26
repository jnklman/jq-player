//! What a wrong line was probably meant to be: in another order, without a word, or with a word that OSC or another
//! program has for it.
//! The rewritten lines are only offered; whoever typed the line sends it.

use jq_show::{EffectRef, EffectType};

use super::complete::quoted;
use super::grammar::{FORMS, squash};
use super::parse::{several, tokens};
use super::pick::Who;
use super::setting::{Field, Kind, Verb};
use super::{EffectPart, What, parse};

/// Lines offered at most.
const MOST: usize = 3;

/// Lines of more words are not corrected: nobody types them, and a pasted text would take seconds, as each word is tried
/// in many ways.
const LONGEST: usize = 100;

const EQ: Field = Field::Effect(EffectRef { kind: EffectType::Eq, number: 1 }, EffectPart::Whole);

/// Other names of properties, hyphens left out.
const FIELDS: &[(&str, Field)] = &[
    ("name", Field::Title),
    ("starttime", Field::StartPoint),
    ("endtime", Field::EndPoint),
    ("loopdelay", Field::LoopGap),
    ("second", Field::SecondTrigger),
    ("release", Field::ReleaseTrigger),
    ("othersduck", Field::OthersReduction),
    ("target", Field::Targets),
    ("watch", Field::Stopwatch),
    ("source", Field::Input),
    ("colour", Field::Color),
    ("output", Field::Bus),
    ("outputs", Field::Bus),
    ("busses", Field::Bus),
    ("send", Field::Bus),
    ("sends", Field::Bus),
    ("effect", Field::Effects),
    ("fx", Field::Effects),
    ("chain", Field::Effects),
    ("equalizer", EQ),
    ("equaliser", EQ),
];

/// Other words for `forever`, hyphens left out.
const FOREVER: &[&str] = &["endless", "infinite", "unlimited", "inf"];

/// Other words for what is done to cues, hyphens left out, and how it is typed.
const VERBS: &[(&str, &str)] = &[
    ("startat", "start at"),
    ("loadat", "load at"),
    ("pausetoggle", "toggle-pause"),
    ("position", "jump to"),
    ("mark", "jump to mark"),
    ("nextitem", "jump to next-item"),
    ("keep", "cancel fade"),
    ("cancelfollow", "cancel follow"),
    ("arm", "armed on"),
    ("disarm", "armed off"),
    ("unflag", "flag off"),
    ("goto", "go"),
    ("unmute", "mute off"),
];

/// The words of `line` with the names of busses in quotes: what follows `bus`, `bus-fader` or `bus-effects`, and `+`
/// after such a name, up to a word that can come after it. The step of a send is typed with `at` too, not with `by`.
fn busses_quoted(words: &[&str]) -> String {
    const AFTER: &[&str] = &["at", "by", "and", "live", "mute", "reset", "set", "add", "remove", "+"];
    let mut line: Vec<String> = Vec::new();
    let mut rest = words;
    let mut names = false;
    while let [word, after @ ..] = rest {
        let plain = squash(word);
        line.push((*word).to_owned());
        rest = after;
        names = matches!(plain.as_str(), "bus" | "busfader" | "buseffects") || names && plain != "and";
        let begins = matches!(plain.as_str(), "bus" | "busfader" | "buseffects") || names && plain == "+";
        let end = after.iter().position(|word| AFTER.contains(&squash(word).as_str())).unwrap_or(after.len());
        if !begins || end == 0 || end == 1 && squash(after[0]) == "none" {
            continue;
        }
        if after[0].starts_with(['"', '\'']) {
            line.push(after[0].to_owned());
            rest = &after[1..];
        } else {
            line.push(quoted(&after[..end].join(" ")));
            rest = &after[end..];
        }
        if let [by, step @ ..] = rest
            && squash(by) == "by"
        {
            line.push("at".to_owned());
            rest = step;
        }
    }
    line.join(" ")
}

/// `value` of `field` as it is typed: with quotes around its text or names, or with the word for no end.
fn value_quoted(field: Field, value: &[&str]) -> Option<String> {
    match field.kind() {
        _ if value.is_empty() => None,
        Kind::Time | Kind::Count if FOREVER.contains(&squash(value[0]).as_str()) => {
            Some(line(&[&["forever"], &value[1..]].concat()))
        }
        Kind::Text | Kind::Name | Kind::Curve | Kind::Chain => Some(quoted(&value.join(" "))),
        Kind::Sends => {
            let line = busses_quoted(&[&["bus"], value].concat());
            line.strip_prefix("bus ").map(str::to_owned)
        }
        _ => None,
    }
}

fn field(word: &str) -> Option<Field> {
    let word = squash(word);
    let other = || FIELDS.iter().find(|(name, _)| *name == word).map(|(_, field)| *field);
    Field::all().find(|field| squash(field.name()) == word).or_else(other)
}

/// The words of `parts` as one line.
fn line(parts: &[&str]) -> String {
    parts.iter().map(|part| part.trim()).filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
}

fn is_number(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_digit())
}

fn is_sign(word: Option<&&str>) -> bool {
    matches!(word, Some(&("+" | "-")))
}

/// The lines that `typed`, which is wrong, was probably meant to be, the likeliest first. Each is a command; none if it
/// is right as it is.
pub fn corrections(typed: &str) -> Vec<String> {
    let words = tokens(typed);
    if !(1..=LONGEST).contains(&words.len()) || !matches!(parse(typed), Some(Err(_))) {
        return Vec::new();
    }
    // As they stand there, with their quotes.
    let words: Vec<&str> = words.iter().map(|word| &typed[word.at.clone()]).collect();
    let mut lines = Vec::new();
    offer(typed, [busses_quoted(&words)], &mut lines);
    offer(typed, rewritten(typed, &words), &mut lines);
    lines
}

/// Adds those of `found` to `lines` that are commands and not there yet, up to [`MOST`].
fn offer(typed: &str, found: impl IntoIterator<Item = String>, lines: &mut Vec<String>) {
    for line in found {
        if lines.len() == MOST {
            break;
        }
        // It would be done to the selected cues only because none were named.
        let useless = match parse(&line) {
            Some(Ok(command)) => matches!(command.0, What::Osc(_)),
            _ => true,
        } || ["selected select", "selected move after", "selected move before"]
            .contains(&line.as_str());
        if !useless && line != typed.trim() && !lines.contains(&line) {
            lines.push(line);
        }
    }
}

/// `typed` in other ways; most are no commands.
fn rewritten(typed: &str, words: &[&str]) -> Vec<String> {
    let Some((first, rest)) = words.split_first() else { return Vec::new() };
    let first = squash(first);
    let all = rest.join(" ");
    let next = rest.first().copied().unwrap_or_default();
    let mut found = Vec::new();
    // What is done before whom it is done to, or without that.
    if let Some(verb) = FORMS
        .iter()
        .filter(|form| form.of_cues())
        .filter_map(|form| form.verb())
        .find(|verb| squash(verb) == first)
    {
        if is_number(next) {
            found.push(line(&["cue", &all, verb]));
            if verb == "fade" {
                found.push(line(&["fade-all over", &all]));
            }
            if matches!(verb, "load" | "start") {
                found.push(line(&["playhead", verb, "at", &all]));
            }
        } else {
            let others = if squash(next) == "all" { rest[1..].join(" ") } else { all.clone() };
            found.push(line(&[&format!("{verb}-all"), &others]));
            found.push(line(&["selected", verb, &all]));
            found.push(line(&["show", verb]));
        }
    }
    match (first.as_str(), rest) {
        ("playhead", [goto, to @ ..]) if squash(goto) == "goto" => found.extend(goto_cue(to)),
        ("playhead", [go, to, cue @ ..]) if squash(go) == "move" && squash(to) == "to" => {
            found.extend(goto_cue(cue));
        }
        ("goto", _) => found.extend(goto_cue(rest)),
        ("startat" | "loadat", _) => found.push(line(&["playhead", &first.replace("at", " at"), &all])),
        ("pausetoggle", []) => found.push("toggle-pause-all".to_owned()),
        ("saveas", _) => found.push("show save-as".to_owned()),
        ("save" | "new" | "close" | "renumber", _) => found.push(line(&["show", &first])),
        ("arm" | "disarm" | "unflag", _) => {
            let new = VERBS.iter().find(|(old, _)| *old == first).map_or("", |(_, new)| new);
            let cue = if is_number(next) { "cue" } else { "" };
            found.push(line(&[cue, &all, new]));
        }
        ("fullscreen", []) => found.push("fullscreen toggle".to_owned()),
        ("settings" | "panel", _) => {
            found.extend(["open", "toggle"].map(|verb| line(&[&first, &all, verb])));
        }
        ("add", _) => found.push(line(&["insert", &with_cue(&all)])),
        ("cue", [word, others @ ..]) if Who::WORDS.iter().any(|(who, _)| *who == squash(word)) => {
            found.push(line(&[word, &others.join(" ")]));
        }
        _ => {}
    }
    let named = Who::WORDS.iter().any(|(who, _)| *who == first);
    // `cue` and `bus` with the number or name after them.
    let start = if matches!(first.as_str(), "cue" | "bus") { 2 } else { usize::from(named) };
    for at in start..words.len() {
        let before = at.checked_sub(1).map(|at| squash(words[at])).unwrap_or_default();
        rewrite_at(&words[..at], &before, words[at], &words[at + 1..], &mut found);
    }
    if let Some(typed) = several(next).filter(|_| first == "cue") {
        found.push(line(&["cue", &typed, &rest[1..].join(" ")]));
    }
    found.push(with_cue(typed.trim()));
    found
}

/// `goto` with what `to` names: as it is, or a cue's number.
fn goto_cue(to: &[&str]) -> [String; 2] {
    ["goto", "goto cue"].map(|goto| line(&[goto, &to.join(" ")]))
}

/// `line` with `cue` before the numbers that follow `after`, `before` and `to`.
fn with_cue(line: &str) -> String {
    let mut words: Vec<&str> = Vec::new();
    for word in line.split_whitespace() {
        let asks =
            words.last().is_some_and(|last| matches!(squash(last).as_str(), "after" | "before" | "to"));
        if asks && is_number(word) {
            words.push("cue");
        }
        words.push(word);
    }
    words.join(" ")
}

/// What sets `property`, which has a command of its own, to `value`; nothing for other properties.
fn own_command(property: &str, value: &[&str]) -> Vec<String> {
    let all = value.join(" ");
    let first = value.first().map(|word| squash(word)).unwrap_or_default();
    let note = || vec![line(&["flag", &all]), line(&["flag", &quoted(&all)])];
    match (squash(property).as_str(), first.as_str()) {
        ("armed", "0") => vec!["armed off".to_owned()],
        ("armed", "1") => vec!["armed on".to_owned()],
        ("armed", _) => vec![line(&["armed", &all])],
        ("flag", "" | "on" | "off" | "toggle") => vec![line(&["flag", &all])],
        // Quotes or another property in it: no plain note.
        ("flag" | "flagnote", _) if !all.contains(['"', '\'']) && !value.contains(&"and") => note(),
        ("flag" | "flagnote", _) => vec![line(&["flag", &all])],
        _ => Vec::new(),
    }
}

/// The line anew from `word` on, which stands between `head` and `rest`.
fn rewrite_at(head: &[&str], before: &str, word: &str, rest: &[&str], found: &mut Vec<String>) {
    let (head, all) = (head.join(" "), rest.join(" "));
    let verb = squash(word);
    let said = |word: &str| head.split_whitespace().any(|other| squash(other) == word);
    let verbs = ["set", "live", "add", "remove"];
    let own = match rest {
        [property, value @ ..] if verb == "set" => own_command(property, value),
        _ if !verbs.contains(&before) => own_command(word, rest),
        _ => Vec::new(),
    };
    found.extend(own.iter().map(|own| line(&[&head, own])));
    if let Some(field) = field(word).filter(|_| !verbs.contains(&before) && !said("set") && !said("live")) {
        let name = field.name();
        if let [value, secs] = rest
            && !is_sign(Some(value))
            && Verb::Live.fields().any(|live| live == field)
        {
            found.push(line(&[&head, "live", name, value, "over", secs]));
        }
        if let [sign @ ("+" | "-"), step @ ..] = rest {
            let sign = if *sign == "-" { "-" } else { "" };
            found.push(line(&[&head, "set", name, &format!("by {sign}{}", step.join(" "))]));
        }
        found.push(line(&[&head, "set", name, &all]));
        found.extend(value_quoted(field, rest).map(|value| line(&[&head, "set", name, &value])));
    }
    match (verb.as_str(), rest) {
        ("set" | "live", [property, sign @ ("+" | "-"), step @ ..]) => {
            let sign = if *sign == "-" { "-" } else { "" };
            found.push(line(&[&head, &verb, property, &format!("by {sign}{}", step.join(" "))]));
        }
        // `reverb wet + 5`.
        ("set" | "live", [effect, part, ..])
            if matches!(field(effect), Some(Field::Effect(..))) && squash(part) != "by" =>
        {
            if let Some(at) = rest.iter().position(|word| is_sign(Some(word))) {
                let sign = if rest[at] == "-" { "-" } else { "" };
                let step = format!("by {sign}{}", rest[at + 1..].join(" "));
                found.push(line(&[&head, &verb, &rest[..at].join(" "), &step]));
            }
            let name = field(effect).map_or("", Field::name);
            found.push(line(&[&head, &verb, name, &rest[1..].join(" ")]));
        }
        ("set" | "add" | "remove", [property, value @ ..]) if !value.is_empty() => {
            if let Some(field) = field(property) {
                let set = |value: &str| line(&[&head, &verb, field.name(), value]);
                // One in quotes already is wrong for another reason.
                if !matches!(value, [only] if only.starts_with(['"', '\''])) {
                    found.extend(value_quoted(field, value).as_deref().map(set));
                }
                found.push(set(&value.join(" ")));
            }
        }
        _ => {}
    }
    if matches!(verb.as_str(), "set" | "live") {
        let mut words: Vec<&str> = Vec::new();
        for word in rest {
            let again = words.last().is_some_and(|last| squash(last) == "and");
            if !(again && matches!(squash(word).as_str(), "set" | "live")) {
                words.push(word);
            }
        }
        found.push(line(&[&head, &verb, &words.join(" ")]));
        if verb == "set" && rest.iter().any(|word| squash(word) == "over") {
            found.push(line(&[&head, "live", &all]));
        }
    }
    if !verbs.contains(&before) && !head.is_empty() {
        for (_, new) in VERBS.iter().filter(|(old, _)| *old == verb) {
            found.push(line(&[&head, new, &all]));
        }
        if matches!(verb.as_str(), "fade" | "reset") && !rest.is_empty() {
            found.push(line(&[&head, word, "over", &all]));
        }
    }
}
